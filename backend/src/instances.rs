use axum::{
    extract::{Path, State},
    http::StatusCode,
    Json,
};
use chrono::{Duration, Utc};
use rusqlite::params;
use serde::Deserialize;
use serde_json::json;
use tracing::{info, warn};

use crate::{
    auth::{api_error, db_err, random_alnum, ApiError, ApiResult, AuthUser},
    coolify::{extract_drupal_subservice, CoolifyClient},
    db::{
        load_catalog_meta, load_instance, load_instance_db_password, load_lab_settings,
        row_to_instance, save_lab_settings, AppState, INSTANCE_COLUMNS,
    },
    models::{CommandRun, InstallPlan, Instance, User},
    planner::{build_docker_compose, build_install_script},
};

fn can_access(user: &User, inst: &Instance) -> bool {
    user.is_superadmin || inst.owner_id == user.id
}

fn load_owned_instance(state: &AppState, user: &User, id: i64) -> Result<Instance, ApiError> {
    let conn = state.db.lock().map_err(db_err)?;
    let inst = load_instance(&conn, id)
        .map_err(db_err)?
        .ok_or_else(|| api_error(StatusCode::NOT_FOUND, "Instance introuvable."))?;
    if !can_access(user, &inst) {
        return Err(api_error(StatusCode::FORBIDDEN, "Accès refusé à cette instance."));
    }
    Ok(inst)
}

fn sanitize_slug(raw: &str) -> String {
    let base: String = raw
        .to_lowercase()
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect::<String>()
        .split('-')
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join("-");
    let trimmed = base.chars().take(28).collect::<String>();
    if trimmed.is_empty() {
        format!("lab-{}", random_alnum(5).to_lowercase())
    } else {
        format!("{trimmed}-{}", random_alnum(4).to_lowercase())
    }
}

pub async fn list_instances_handler(
    State(state): State<AppState>,
    auth: AuthUser,
) -> ApiResult<Vec<Instance>> {
    let conn = state.db.lock().map_err(db_err)?;
    let (sql, param_val): (String, Option<i64>) = if auth.user.is_superadmin {
        (
            format!(
                "SELECT {INSTANCE_COLUMNS} FROM instances i LEFT JOIN users u ON u.id = i.owner_id ORDER BY i.created_at DESC"
            ),
            None,
        )
    } else {
        (
            format!(
                "SELECT {INSTANCE_COLUMNS} FROM instances i LEFT JOIN users u ON u.id = i.owner_id WHERE i.owner_id = ?1 ORDER BY i.created_at DESC"
            ),
            Some(auth.user.id),
        )
    };
    let mut stmt = conn.prepare(&sql).map_err(db_err)?;
    let list = match param_val {
        Some(uid) => stmt
            .query_map(params![uid], row_to_instance)
            .map_err(db_err)?
            .filter_map(Result::ok)
            .collect(),
        None => stmt
            .query_map([], row_to_instance)
            .map_err(db_err)?
            .filter_map(Result::ok)
            .collect(),
    };
    Ok(Json(list))
}

#[derive(Debug, Deserialize)]
pub struct CreateInstancePayload {
    pub name: String,
    pub plan: InstallPlan,
    #[serde(default)]
    pub ttl_hours: Option<i64>,
    #[serde(default = "default_true")]
    pub deploy_now: bool,
    #[serde(default)]
    pub notes: String,
    #[serde(default)]
    pub admin_user: Option<String>,
    #[serde(default)]
    pub admin_password: Option<String>,
}
fn default_true() -> bool {
    true
}

pub async fn create_instance_handler(
    State(state): State<AppState>,
    auth: AuthUser,
    Json(p): Json<CreateInstancePayload>,
) -> ApiResult<Instance> {
    let name = p.name.trim().to_string();
    if name.is_empty() {
        return Err(api_error(StatusCode::BAD_REQUEST, "Le nom de l'instance est requis."));
    }

    let _lifecycle = state.instance_lifecycle.lock().await;
    let (_settings, meta, slug, url, admin_user, admin_pass, db_pass, expires_at, install_script, compose, plan_json) = {
        let conn = state.db.lock().map_err(db_err)?;
        let settings = load_lab_settings(&conn);
        if !auth.user.is_superadmin && !settings.members_can_create {
            return Err(api_error(
                StatusCode::FORBIDDEN,
                "La création d'instances est temporairement réservée au Super-Admin.",
            ));
        }

        let total_count: i64 = conn
            .query_row("SELECT COUNT(*) FROM instances", [], |r| r.get(0))
            .unwrap_or(0);
        if !auth.user.is_superadmin && total_count >= settings.max_instances_total {
            return Err(api_error(
                StatusCode::TOO_MANY_REQUESTS,
                format!("Quota global atteint ({} instances actives max).", settings.max_instances_total),
            ));
        }

        let user_count: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM instances WHERE owner_id = ?1",
                params![auth.user.id],
                |r| r.get(0),
            )
            .unwrap_or(0);
        if !auth.user.is_superadmin && user_count >= settings.max_instances_per_user {
            return Err(api_error(
                StatusCode::TOO_MANY_REQUESTS,
                format!("Quota personnel atteint ({} instances max).", settings.max_instances_per_user),
            ));
        }

        let meta = load_catalog_meta(&conn);
        let slug = sanitize_slug(&name);
        let domain = if settings.base_domain.trim().is_empty() {
            "lab.oussamma.tn"
        } else {
            settings.base_domain.trim()
        };
        let url = format!("https://{slug}.{domain}");
        let admin_user = p
            .admin_user
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("admin")
            .to_string();
        let admin_pass = p
            .admin_password
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToOwned::to_owned)
            .unwrap_or_else(|| random_alnum(14));
        let db_pass = random_alnum(20);
        let ttl = p
            .ttl_hours
            .unwrap_or(settings.default_ttl_hours)
            .clamp(1, settings.max_ttl_hours.max(1));
        let expires_at = if p.ttl_hours == Some(0) && auth.user.is_superadmin {
            None
        } else {
            Some((Utc::now() + Duration::hours(ttl)).to_rfc3339())
        };

        let script = build_install_script(&p.plan, &admin_user, &admin_pass, &db_pass, &url);
        let compose = build_docker_compose(&p.plan, &meta, &script, &db_pass);
        let plan_json = serde_json::to_string(&p.plan).unwrap_or_else(|_| "{}".to_string());
        (settings, meta, slug, url, admin_user, admin_pass, db_pass, expires_at, script, compose, plan_json)
    };
    let _ = meta;

    let now = Utc::now().to_rfc3339();
    let initial_status = if p.deploy_now { "deploying" } else { "draft" };
    let inst_id = {
        let conn = state.db.lock().map_err(db_err)?;
        conn.execute(
            "INSERT INTO instances (owner_id, name, slug, url, status, coolify_service_uuid, plan_json,
                install_script, compose, admin_user, admin_password, db_password, expires_at, notes, last_error, created_at, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5, '', ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, '', ?14, ?14)",
            params![
                auth.user.id,
                name,
                slug,
                url,
                initial_status,
                plan_json,
                install_script,
                compose,
                admin_user,
                admin_pass,
                db_pass,
                expires_at,
                p.notes.trim(),
                now,
            ],
        )
        .map_err(db_err)?;
        conn.last_insert_rowid()
    };

    if p.deploy_now {
        match CoolifyClient::from_state(&state) {
            Ok((client, mut live_settings)) => {
                if let Err(e) = client.ensure_targets(&mut live_settings).await {
                    if let Ok(conn) = state.db.lock() {
                        let _ = conn.execute(
                            "UPDATE instances SET status = 'error', last_error = ?1, updated_at = ?2 WHERE id = ?3",
                            params![e, Utc::now().to_rfc3339(), inst_id],
                        );
                    }
                } else {
                    if let Ok(conn) = state.db.lock() {
                        let _ = save_lab_settings(&conn, &live_settings);
                    }
                    let desc = format!("Drupal Lab ({}) - {}", p.plan.composer_package, auth.user.email);
                    match client
                        .create_compose_service(&live_settings, &slug, &desc, &compose, &url)
                        .await
                    {
                        Ok(uuid) => {
                            if let Ok(conn) = state.db.lock() {
                                let _ = conn.execute(
                                    "UPDATE instances SET coolify_service_uuid = ?1, status = 'deploying', last_error = '', updated_at = ?2 WHERE id = ?3",
                                    params![uuid, Utc::now().to_rfc3339(), inst_id],
                                );
                            }
                        }
                        Err(e) => {
                            if let Ok(conn) = state.db.lock() {
                                let _ = conn.execute(
                                    "UPDATE instances SET status = 'error', last_error = ?1, updated_at = ?2 WHERE id = ?3",
                                    params![e, Utc::now().to_rfc3339(), inst_id],
                                );
                            }
                        }
                    }
                }
            }
            Err((_, err_json)) => {
                let msg = err_json.0["error"].as_str().unwrap_or("Coolify non configuré").to_string();
                if let Ok(conn) = state.db.lock() {
                    let _ = conn.execute(
                        "UPDATE instances SET status = 'draft', last_error = ?1, updated_at = ?2 WHERE id = ?3",
                        params![msg, Utc::now().to_rfc3339(), inst_id],
                    );
                }
            }
        }
    }

    let conn = state.db.lock().map_err(db_err)?;
    let inst = load_instance(&conn, inst_id)
        .map_err(db_err)?
        .ok_or_else(|| api_error(StatusCode::INTERNAL_SERVER_ERROR, "Instance créée introuvable"))?;
    Ok(Json(inst))
}

pub async fn get_instance_handler(
    State(state): State<AppState>,
    auth: AuthUser,
    Path(id): Path<i64>,
) -> ApiResult<serde_json::Value> {
    let inst = load_owned_instance(&state, &auth.user, id)?;
    let conn = state.db.lock().map_err(db_err)?;
    let mut stmt = conn
        .prepare(
            "SELECT id, instance_id, command, status, output, created_at
             FROM command_runs WHERE instance_id = ?1 ORDER BY id DESC LIMIT 30",
        )
        .map_err(db_err)?;
    let runs: Vec<CommandRun> = stmt
        .query_map(params![id], |r| {
            Ok(CommandRun {
                id: r.get(0)?,
                instance_id: r.get(1)?,
                command: r.get(2)?,
                status: r.get(3)?,
                output: r.get(4)?,
                created_at: r.get(5)?,
            })
        })
        .map_err(db_err)?
        .filter_map(Result::ok)
        .collect();
    Ok(Json(json!({ "instance": inst, "commands": runs })))
}

#[derive(Debug, Deserialize)]
pub struct ActionPayload {
    pub action: String,
}

pub async fn instance_action_handler(
    State(state): State<AppState>,
    auth: AuthUser,
    Path(id): Path<i64>,
    Json(p): Json<ActionPayload>,
) -> ApiResult<Instance> {
    let _lifecycle = state.instance_lifecycle.lock().await;
    let inst = load_owned_instance(&state, &auth.user, id)?;
    let (client, mut settings) = CoolifyClient::from_state(&state)?;

    match p.action.as_str() {
        "deploy" => {
            if inst.coolify_service_uuid.is_empty() {
                client
                    .ensure_targets(&mut settings)
                    .await
                    .map_err(|e| api_error(StatusCode::BAD_GATEWAY, e))?;
                if let Ok(conn) = state.db.lock() {
                    let _ = save_lab_settings(&conn, &settings);
                }
                let desc = format!("Drupal Lab ({}) - {}", inst.plan.composer_package, inst.owner_email);
                match client
                    .create_compose_service(&settings, &inst.slug, &desc, &inst.compose, &inst.url)
                    .await
                {
                    Ok(uuid) => {
                        let conn = state.db.lock().map_err(db_err)?;
                        let _ = conn.execute(
                            "UPDATE instances SET coolify_service_uuid = ?1, status = 'deploying', last_error = '', updated_at = ?2 WHERE id = ?3",
                            params![uuid, Utc::now().to_rfc3339(), id],
                        );
                    }
                    Err(e) => {
                        let conn = state.db.lock().map_err(db_err)?;
                        let _ = conn.execute(
                            "UPDATE instances SET status = 'error', last_error = ?1, updated_at = ?2 WHERE id = ?3",
                            params![e, Utc::now().to_rfc3339(), id],
                        );
                        return Err(api_error(StatusCode::BAD_GATEWAY, e));
                    }
                }
            } else {
                client
                    .service_action(&inst.coolify_service_uuid, "restart")
                    .await
                    .map_err(|e| api_error(StatusCode::BAD_GATEWAY, e))?;
                let conn = state.db.lock().map_err(db_err)?;
                let _ = conn.execute(
                    "UPDATE instances SET status = 'deploying', last_error = '', updated_at = ?1 WHERE id = ?2",
                    params![Utc::now().to_rfc3339(), id],
                );
            }
        }
        "start" | "stop" | "restart" => {
            if inst.coolify_service_uuid.is_empty() {
                return Err(api_error(StatusCode::BAD_REQUEST, "Service pas encore déployé sur Coolify."));
            }
            client
                .service_action(&inst.coolify_service_uuid, &p.action)
                .await
                .map_err(|e| api_error(StatusCode::BAD_GATEWAY, e))?;
            let next_status = match p.action.as_str() {
                "stop" => "stopped",
                _ => "running",
            };
            let conn = state.db.lock().map_err(db_err)?;
            let _ = conn.execute(
                "UPDATE instances SET status = ?1, updated_at = ?2 WHERE id = ?3",
                params![next_status, Utc::now().to_rfc3339(), id],
            );
        }
        "sync" => {
            if !inst.coolify_service_uuid.is_empty() {
                let svc = client
                    .get_service(&inst.coolify_service_uuid)
                    .await
                    .map_err(|e| api_error(StatusCode::BAD_GATEWAY, e))?;
                let (_, live_status) = extract_drupal_subservice(&svc);
                let normalized = if live_status.contains("running") {
                    "running"
                } else if live_status.contains("exited") || live_status.contains("stopped") {
                    "stopped"
                } else {
                    &live_status
                };
                let conn = state.db.lock().map_err(db_err)?;
                let _ = conn.execute(
                    "UPDATE instances SET status = ?1, updated_at = ?2 WHERE id = ?3",
                    params![normalized, Utc::now().to_rfc3339(), id],
                );
            }
        }
        other => {
            return Err(api_error(StatusCode::BAD_REQUEST, format!("Action inconnue: {other}")));
        }
    }

    let conn = state.db.lock().map_err(db_err)?;
    let updated = load_instance(&conn, id)
        .map_err(db_err)?
        .ok_or_else(|| api_error(StatusCode::NOT_FOUND, "Instance introuvable"))?;
    Ok(Json(updated))
}

pub async fn instance_logs_handler(
    State(state): State<AppState>,
    auth: AuthUser,
    Path(id): Path<i64>,
) -> ApiResult<serde_json::Value> {
    let inst = load_owned_instance(&state, &auth.user, id)?;
    if inst.coolify_service_uuid.is_empty() {
        return Ok(Json(json!({ "logs": "Instance non déployée sur Coolify." })));
    }
    let (client, _) = CoolifyClient::from_state(&state)?;
    let svc = client
        .get_service(&inst.coolify_service_uuid)
        .await
        .map_err(|e| api_error(StatusCode::BAD_GATEWAY, e))?;
    let (sub_name, live_status) = extract_drupal_subservice(&svc);
    let logs = client
        .get_logs(&inst.coolify_service_uuid, &sub_name, 200)
        .await
        .unwrap_or_else(|e| format!("Impossible de lire les logs ({sub_name}): {e}"));
    Ok(Json(json!({ "logs": logs, "sub_service": sub_name, "live_status": live_status })))
}

pub async fn instance_progress_handler(
    State(state): State<AppState>,
    auth: AuthUser,
    Path(id): Path<i64>,
) -> ApiResult<serde_json::Value> {
    let inst = load_owned_instance(&state, &auth.user, id)?;
    if inst.coolify_service_uuid.is_empty() {
        return Ok(Json(json!({
            "status": inst.status,
            "percent": if inst.status == "error" { 0 } else { 5 },
            "stage": if inst.status == "error" { "Erreur de déploiement" } else { "Brouillon (non déployé)" },
            "ready": false,
            "logs_tail": ""
        })));
    }

    let Ok((client, _)) = CoolifyClient::from_state(&state) else {
        return Ok(Json(json!({
            "status": inst.status,
            "percent": 10,
            "stage": "Coolify non joignable",
            "ready": false,
            "logs_tail": ""
        })));
    };

    let svc = match client.get_service(&inst.coolify_service_uuid).await {
        Ok(s) => s,
        Err(e) => {
            return Ok(Json(json!({
                "status": inst.status,
                "percent": 15,
                "stage": format!("Création de la stack Coolify... ({e})"),
                "ready": false,
                "logs_tail": ""
            })));
        }
    };

    let (sub_name, live_status) = extract_drupal_subservice(&svc);
    let logs = client
        .get_logs(&inst.coolify_service_uuid, &sub_name, 100)
        .await
        .unwrap_or_default();

    let (mut percent, mut stage, mut ready) = (20_u8, "Démarrage du conteneur Docker...".to_string(), false);

    if logs.contains("Création du projet Composer") {
        percent = 30;
        stage = "Téléchargement de Drupal via Composer...".to_string();
    }
    if logs.contains("Installation de Drush") {
        percent = 50;
        stage = "Installation de Drush...".to_string();
    }
    if logs.contains("Installation des paquets Composer") || logs.contains("En attente de MariaDB") || logs.contains("En attente de PostgreSQL") || logs.contains("Mode SQLite") {
        percent = 65;
        stage = "Préparation base de données & paquets...".to_string();
    }
    if logs.contains("Installation du site Drupal") {
        percent = 80;
        stage = "Initialisation Drupal & compte administrateur...".to_string();
    }
    if logs.contains("Activation des modules") || logs.contains("Application recipe") {
        percent = 92;
        stage = "Activation des modules & recipes...".to_string();
    }
    if logs.contains("Installation terminée !") || logs.contains("apache2") && logs.contains("resuming normal operations") {
        percent = 100;
        stage = "Instance Drupal prête !".to_string();
        ready = true;
    }

    let next_status = if ready || (live_status.contains("running") && logs.contains("apache2")) {
        ready = true;
        percent = 100;
        stage = "Instance Drupal prête !".to_string();
        "running"
    } else if live_status.contains("exited") && !logs.is_empty() && !ready {
        "error"
    } else {
        "deploying"
    };

    if next_status != inst.status {
        if let Ok(conn) = state.db.lock() {
            let _ = conn.execute(
                "UPDATE instances SET status = ?1, updated_at = ?2 WHERE id = ?3",
                params![next_status, Utc::now().to_rfc3339(), id],
            );
        }
    }

    let tail: String = logs
        .lines()
        .rev()
        .take(12)
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .collect::<Vec<_>>()
        .join("\n");

    Ok(Json(json!({
        "status": next_status,
        "percent": percent,
        "stage": stage,
        "ready": ready,
        "logs_tail": tail,
    })))
}

#[derive(Debug, Deserialize)]
pub struct ExecCommandPayload {
    pub command: String,
}

pub async fn run_command_handler(
    State(state): State<AppState>,
    auth: AuthUser,
    Path(id): Path<i64>,
    Json(p): Json<ExecCommandPayload>,
) -> ApiResult<CommandRun> {
    let inst = load_owned_instance(&state, &auth.user, id)?;
    let cmd = p.command.trim().to_string();
    if cmd.is_empty() {
        return Err(api_error(StatusCode::BAD_REQUEST, "Commande vide."));
    }
    if inst.coolify_service_uuid.is_empty() {
        return Err(api_error(StatusCode::BAD_REQUEST, "Instance non déployée sur Coolify."));
    }

    let (client, _) = CoolifyClient::from_state(&state)?;
    let svc = client
        .get_service(&inst.coolify_service_uuid)
        .await
        .map_err(|e| api_error(StatusCode::BAD_GATEWAY, e))?;
    let (sub_name, _) = extract_drupal_subservice(&svc);

    let full_cmd = format!("cd /var/www/drupal && {cmd}");
    let (task_uuid, output, status) = client
        .run_command(&inst.coolify_service_uuid, &sub_name, &full_cmd)
        .await
        .map_err(|e| api_error(StatusCode::BAD_GATEWAY, e))?;

    let now = Utc::now().to_rfc3339();
    let conn = state.db.lock().map_err(db_err)?;
    conn.execute(
        "INSERT INTO command_runs (instance_id, command, status, output, coolify_task_uuid, created_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
        params![id, cmd, status, output, task_uuid, now],
    )
    .map_err(db_err)?;
    let run_id = conn.last_insert_rowid();
    Ok(Json(CommandRun {
        id: run_id,
        instance_id: id,
        command: cmd,
        status,
        output,
        created_at: now,
    }))
}

pub async fn poll_command_handler(
    State(state): State<AppState>,
    auth: AuthUser,
    Path((id, run_id)): Path<(i64, i64)>,
) -> ApiResult<CommandRun> {
    let inst = load_owned_instance(&state, &auth.user, id)?;
    let (mut run, task_uuid) = {
        let conn = state.db.lock().map_err(db_err)?;
        conn.query_row(
            "SELECT id, instance_id, command, status, output, coolify_task_uuid, created_at
             FROM command_runs WHERE id = ?1 AND instance_id = ?2",
            params![run_id, id],
            |r| {
                Ok((
                    CommandRun {
                        id: r.get(0)?,
                        instance_id: r.get(1)?,
                        command: r.get(2)?,
                        status: r.get(3)?,
                        output: r.get(4)?,
                        created_at: r.get(6)?,
                    },
                    r.get::<_, String>(5)?,
                ))
            },
        )
        .map_err(|_| api_error(StatusCode::NOT_FOUND, "Exécution introuvable"))?
    };

    if run.status == "running" && !task_uuid.is_empty() && !inst.coolify_service_uuid.is_empty() {
        if let Ok((client, _)) = CoolifyClient::from_state(&state) {
            if let Ok((st, out)) = client
                .poll_task_execution(&inst.coolify_service_uuid, &task_uuid)
                .await
            {
                run.status = st.clone();
                run.output = out.clone();
                if let Ok(conn) = state.db.lock() {
                    let _ = conn.execute(
                        "UPDATE command_runs SET status = ?1, output = ?2 WHERE id = ?3",
                        params![st, out, run_id],
                    );
                }
            }
        }
    }
    Ok(Json(run))
}

#[derive(Debug, Deserialize)]
pub struct UpdateInstancePayload {
    pub notes: Option<String>,
    pub extend_hours: Option<i64>,
}

pub async fn update_instance_handler(
    State(state): State<AppState>,
    auth: AuthUser,
    Path(id): Path<i64>,
    Json(p): Json<UpdateInstancePayload>,
) -> ApiResult<Instance> {
    let _lifecycle = state.instance_lifecycle.lock().await;
    let inst = load_owned_instance(&state, &auth.user, id)?;
    let conn = state.db.lock().map_err(db_err)?;
    let now = Utc::now();
    let mut expires_at = inst.expires_at;
    if let Some(hours) = p.extend_hours {
        let current = expires_at.as_deref()
            .and_then(|value| chrono::DateTime::parse_from_rfc3339(value).ok())
            .map(|value| value.with_timezone(&Utc))
            .filter(|value| *value > now)
            .ok_or_else(|| api_error(StatusCode::CONFLICT, "Seule une instance temporaire encore active peut être prolongée."))?;
        let limit_hours = load_lab_settings(&conn).max_ttl_hours.max(1);
        let limit = now + Duration::hours(limit_hours);
        let proposed = (current + Duration::hours(hours.clamp(1, limit_hours))).min(limit);
        if proposed <= current {
            return Err(api_error(StatusCode::CONFLICT, "La durée maximale a déjà été atteinte."));
        }
        expires_at = Some(proposed.to_rfc3339());
    }
    conn.execute(
        "UPDATE instances SET notes = COALESCE(?1, notes), expires_at = ?2, updated_at = ?3 WHERE id = ?4",
        params![p.notes, expires_at, now.to_rfc3339(), id],
    )
    .map_err(db_err)?;
    let updated = load_instance(&conn, id)
        .map_err(db_err)?
        .ok_or_else(|| api_error(StatusCode::NOT_FOUND, "Instance introuvable"))?;
    Ok(Json(updated))
}

async fn remove_instance(state: &AppState, id: i64, uuid: &str) -> ApiResult<serde_json::Value> {
    if !uuid.is_empty() {
        let (client, _) = CoolifyClient::from_state(state)?;
        client.delete_service(uuid).await.map_err(|e| api_error(StatusCode::BAD_GATEWAY, e))?;
    }
    let conn = state.db.lock().map_err(db_err)?;
    conn.execute("DELETE FROM instances WHERE id = ?1", params![id])
        .map_err(db_err)?;
    Ok(Json(json!({ "ok": true })))
}

pub async fn delete_instance_handler(
    State(state): State<AppState>,
    auth: AuthUser,
    Path(id): Path<i64>,
) -> ApiResult<serde_json::Value> {
    let _lifecycle = state.instance_lifecycle.lock().await;
    let inst = load_owned_instance(&state, &auth.user, id)?;
    remove_instance(&state, id, &inst.coolify_service_uuid).await
}

#[allow(dead_code)]
fn _keep_db_pw_helper(conn: &rusqlite::Connection, id: i64) -> String {
    load_instance_db_password(conn, id)
}

/// Called by the background scheduler to remove expired sandboxes automatically.
pub async fn cleanup_expired_instances(state: &AppState) {
    let _lifecycle = state.instance_lifecycle.lock().await;
    let now = Utc::now().to_rfc3339();
    let expired: Vec<(i64, String, String)> = {
        let Ok(conn) = state.db.lock() else {
            return;
        };
        let Ok(mut stmt) = conn.prepare(
            "SELECT id, slug, coolify_service_uuid FROM instances
             WHERE expires_at IS NOT NULL AND expires_at != '' AND expires_at <= ?1",
        ) else {
            return;
        };
        stmt.query_map(params![now], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
            .ok()
            .map(|it| it.filter_map(Result::ok).collect())
            .unwrap_or_default()
    };

    for (id, slug, uuid) in expired {
        info!("Expiring sandbox instance #{id} ({slug})...");
        if let Err((status, _)) = remove_instance(state, id, &uuid).await {
            warn!("Cleanup for sandbox #{id} failed ({status}); will retry.");
        }
    }
}
