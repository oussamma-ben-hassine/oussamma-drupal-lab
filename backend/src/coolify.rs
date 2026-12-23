use axum::{extract::State, http::StatusCode, Json};
use base64::{engine::general_purpose::STANDARD, Engine as _};
use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::{
    auth::{api_error, db_err, ApiError, ApiResult, SuperAdmin},
    crypto,
    db::{list_users, load_lab_settings, save_lab_settings, AppState},
    models::LabSettings,
};

pub struct CoolifyClient {
    pub base_url: String,
    pub token: String,
    pub http: reqwest::Client,
}

impl CoolifyClient {
    pub fn from_state(state: &AppState) -> Result<(Self, LabSettings), ApiError> {
        let settings = state.db.lock().map(|c| load_lab_settings(&c)).map_err(db_err)?;
        let token = crypto::decrypt(&state.jwt_secret, &settings.coolify_token_enc).unwrap_or_default();
        if settings.coolify_url.trim().is_empty() || token.trim().is_empty() {
            return Err(api_error(
                StatusCode::BAD_REQUEST,
                "Coolify non configuré. Le Super-Admin doit renseigner l'URL et la clé API Coolify dans Configuration.",
            ));
        }
        Ok((
            Self {
                base_url: settings.coolify_url.trim().trim_end_matches('/').to_string(),
                token,
                http: state.http_client.clone(),
            },
            settings,
        ))
    }

    fn url(&self, path: &str) -> String {
        format!("{}/api/v1{}", self.base_url, path)
    }

    async fn get_json(&self, path: &str) -> Result<serde_json::Value, String> {
        let resp = self
            .http
            .get(self.url(path))
            .bearer_auth(&self.token)
            .timeout(std::time::Duration::from_secs(15))
            .send()
            .await
            .map_err(|e| format!("Coolify connexion: {e}"))?;
        let status = resp.status();
        let text = resp.text().await.unwrap_or_default();
        if !status.is_success() {
            return Err(format!("Coolify HTTP {status}: {text}"));
        }
        serde_json::from_str(&text).map_err(|_| text)
    }

    async fn post_json(&self, path: &str, body: &serde_json::Value) -> Result<serde_json::Value, String> {
        let resp = self
            .http
            .post(self.url(path))
            .bearer_auth(&self.token)
            .json(body)
            .timeout(std::time::Duration::from_secs(25))
            .send()
            .await
            .map_err(|e| format!("Coolify connexion: {e}"))?;
        let status = resp.status();
        let text = resp.text().await.unwrap_or_default();
        if !status.is_success() {
            return Err(format!("Coolify HTTP {status}: {text}"));
        }
        if text.trim().is_empty() {
            return Ok(json!({ "ok": true }));
        }
        serde_json::from_str(&text).or_else(|_| Ok(json!({ "raw": text })))
    }

    async fn delete_req(&self, path: &str) -> Result<serde_json::Value, String> {
        let resp = self
            .http
            .delete(self.url(path))
            .bearer_auth(&self.token)
            .timeout(std::time::Duration::from_secs(20))
            .send()
            .await
            .map_err(|e| format!("Coolify connexion: {e}"))?;
        let status = resp.status();
        let text = resp.text().await.unwrap_or_default();
        if !status.is_success() && status != StatusCode::NOT_FOUND {
            return Err(format!("Coolify HTTP {status}: {text}"));
        }
        Ok(serde_json::from_str(&text).unwrap_or_else(|_| json!({ "ok": true })))
    }

    pub async fn version(&self) -> Result<String, String> {
        let resp = self
            .http
            .get(self.url("/version"))
            .bearer_auth(&self.token)
            .timeout(std::time::Duration::from_secs(10))
            .send()
            .await
            .map_err(|e| format!("Coolify connexion: {e}"))?;
        if !resp.status().is_success() {
            return Err(format!("Coolify HTTP {}", resp.status()));
        }
        Ok(resp.text().await.unwrap_or_default().trim().to_string())
    }

    pub async fn list_servers(&self) -> Result<serde_json::Value, String> {
        self.get_json("/servers").await
    }

    pub async fn list_projects(&self) -> Result<serde_json::Value, String> {
        self.get_json("/projects").await
    }

    /// Auto-selects the first Coolify server and finds or creates the `drupal-lab` project
    /// whenever `coolify_server_uuid` or `coolify_project_uuid` is empty.
    pub async fn ensure_targets(&self, settings: &mut LabSettings) -> Result<bool, String> {
        let mut changed = false;

        if settings.coolify_server_uuid.trim().is_empty() {
            let servers = self.list_servers().await?;
            let picked = servers
                .as_array()
                .and_then(|arr| {
                    arr.iter()
                        .find(|s| s["name"].as_str() == Some("localhost"))
                        .or_else(|| arr.first())
                })
                .and_then(|s| s["uuid"].as_str())
                .unwrap_or("")
                .to_string();
            if picked.is_empty() {
                return Err("Aucun serveur trouvé dans Coolify.".to_string());
            }
            settings.coolify_server_uuid = picked;
            changed = true;
        }

        if settings.coolify_project_uuid.trim().is_empty() {
            let projects = self.list_projects().await?;
            let existing = projects
                .as_array()
                .and_then(|arr| {
                    arr.iter().find(|p| {
                        p["name"]
                            .as_str()
                            .map(|n| n.eq_ignore_ascii_case("drupal-lab"))
                            .unwrap_or(false)
                    })
                })
                .and_then(|p| p["uuid"].as_str())
                .map(ToOwned::to_owned);

            let project_uuid = if let Some(uuid) = existing {
                uuid
            } else {
                let created = self
                    .post_json(
                        "/projects",
                        &json!({
                            "name": "drupal-lab",
                            "description": "Sandboxes Drupal Lab (auto)"
                        }),
                    )
                    .await?;
                created["uuid"]
                    .as_str()
                    .map(ToOwned::to_owned)
                    .ok_or_else(|| format!("Impossible de créer le projet drupal-lab sur Coolify: {created}"))?
            };
            settings.coolify_project_uuid = project_uuid;
            if settings.coolify_environment_name.trim().is_empty() {
                settings.coolify_environment_name = "production".to_string();
            }
            changed = true;
        }

        Ok(changed)
    }

    pub async fn create_compose_service(
        &self,
        settings: &LabSettings,
        name: &str,
        description: &str,
        compose_yaml: &str,
        public_url: &str,
    ) -> Result<String, String> {
        if settings.coolify_server_uuid.trim().is_empty() || settings.coolify_project_uuid.trim().is_empty() {
            return Err("Serveur ou projet Coolify cible manquant.".to_string());
        }
        let safe_desc: String = description
            .chars()
            .map(|c| {
                if c.is_alphanumeric()
                    || matches!(c, ' ' | '-' | '_' | '.' | ',' | '!' | '?' | '(' | ')' | '\'' | '"' | '+' | '=' | '*' | '/' | '@' | '&')
                {
                    c
                } else {
                    '-'
                }
            })
            .collect();
        let encoded = STANDARD.encode(compose_yaml.as_bytes());
        let mut body = json!({
            "name": name,
            "description": safe_desc,
            "project_uuid": settings.coolify_project_uuid.trim(),
            "environment_name": if settings.coolify_environment_name.trim().is_empty() { "production" } else { settings.coolify_environment_name.trim() },
            "server_uuid": settings.coolify_server_uuid.trim(),
            "docker_compose_raw": encoded,
            "instant_deploy": true,
            "connect_to_docker_network": true,
            "force_domain_override": true,
            "urls": [{ "name": "drupal", "url": public_url }],
        });
        if !settings.coolify_destination_uuid.trim().is_empty() {
            body["destination_uuid"] = json!(settings.coolify_destination_uuid.trim());
        }
        let res = self.post_json("/services", &body).await?;
        res["uuid"]
            .as_str()
            .map(ToOwned::to_owned)
            .ok_or_else(|| format!("UUID service absent de la réponse Coolify: {res}"))
    }

    pub async fn get_service(&self, uuid: &str) -> Result<serde_json::Value, String> {
        self.get_json(&format!("/services/{uuid}")).await
    }

    pub async fn service_action(&self, uuid: &str, action: &str) -> Result<serde_json::Value, String> {
        self.post_json(&format!("/services/{uuid}/{action}"), &json!({})).await
    }

    pub async fn delete_service(&self, uuid: &str) -> Result<serde_json::Value, String> {
        self.delete_req(&format!(
            "/services/{uuid}?delete_configurations=true&delete_volumes=true&delete_connected_networks=true"
        ))
        .await
    }

    pub async fn get_logs(&self, uuid: &str, sub_service: &str, lines: usize) -> Result<String, String> {
        let path = format!(
            "/services/{uuid}/logs?sub_service_name={}&lines={lines}&show_timestamps=true",
            urlencoding::encode(sub_service)
        );
        let val = self.get_json(&path).await?;
        Ok(val["logs"].as_str().unwrap_or("").to_string())
    }

    /// Creates a one-off scheduled task on the service and executes it immediately.
    /// Returns (task_uuid, initial_output, status).
    pub async fn run_command(
        &self,
        uuid: &str,
        container_name: &str,
        command: &str,
    ) -> Result<(String, String, String), String> {
        let task_name = format!("lab-cmd-{}", chrono::Utc::now().timestamp());
        let create_body = json!({
            "name": task_name,
            "command": command,
            "frequency": "0 0 31 2 *",
            "container": container_name,
            "timeout": 300,
            "use_shell": true,
            "enabled": true,
        });
        let created = self
            .post_json(&format!("/services/{uuid}/scheduled-tasks"), &create_body)
            .await?;
        let task_uuid = created["uuid"]
            .as_str()
            .or_else(|| created["scheduled_task"]["uuid"].as_str())
            .unwrap_or("")
            .to_string();
        if task_uuid.is_empty() {
            return Err(format!("Impossible de créer la tâche Coolify: {created}"));
        }

        self.post_json(
            &format!("/services/{uuid}/scheduled-tasks/{task_uuid}/execute"),
            &json!({}),
        )
        .await?;

        // Poll up to ~10 seconds for quick commands (drush cr, status, etc.)
        for _ in 0..5 {
            tokio::time::sleep(std::time::Duration::from_secs(2)).await;
            if let Ok(execs) = self
                .get_json(&format!("/services/{uuid}/scheduled-tasks/{task_uuid}/executions"))
                .await
            {
                if let Some(first) = execs.as_array().and_then(|a| a.first()) {
                    let st = first["status"].as_str().unwrap_or("running");
                    if st != "running" {
                        let msg = first["message"].as_str().unwrap_or("").to_string();
                        let _ = self
                            .delete_req(&format!("/services/{uuid}/scheduled-tasks/{task_uuid}"))
                            .await;
                        return Ok((task_uuid, msg, st.to_string()));
                    }
                }
            }
        }
        Ok((task_uuid, String::new(), "running".to_string()))
    }

    pub async fn poll_task_execution(&self, uuid: &str, task_uuid: &str) -> Result<(String, String), String> {
        let execs = self
            .get_json(&format!("/services/{uuid}/scheduled-tasks/{task_uuid}/executions"))
            .await?;
        if let Some(first) = execs.as_array().and_then(|a| a.first()) {
            let st = first["status"].as_str().unwrap_or("running").to_string();
            let msg = first["message"].as_str().unwrap_or("").to_string();
            if st != "running" {
                let _ = self
                    .delete_req(&format!("/services/{uuid}/scheduled-tasks/{task_uuid}"))
                    .await;
            }
            return Ok((st, msg));
        }
        Ok(("running".to_string(), String::new()))
    }
}

/// Extracts the Drupal application sub-service name & live status from `GET /services/{uuid}`.
pub fn extract_drupal_subservice(service_json: &serde_json::Value) -> (String, String) {
    if let Some(apps) = service_json["applications"].as_array() {
        for app in apps {
            let name = app["name"].as_str().unwrap_or("");
            if name == "drupal" || name.contains("drupal") {
                let status = app["status"].as_str().unwrap_or("unknown").to_string();
                return (name.to_string(), status);
            }
        }
        if let Some(first) = apps.first() {
            return (
                first["name"].as_str().unwrap_or("drupal").to_string(),
                first["status"].as_str().unwrap_or("unknown").to_string(),
            );
        }
    }
    (
        "drupal".to_string(),
        service_json["status"].as_str().unwrap_or("unknown").to_string(),
    )
}

// =============================================================================
// Super-Admin Configuration Endpoints
// =============================================================================

#[derive(Debug, Serialize)]
pub struct PublicLabSettings {
    pub coolify_url: String,
    pub coolify_token_configured: bool,
    pub coolify_server_uuid: String,
    pub coolify_project_uuid: String,
    pub coolify_environment_name: String,
    pub coolify_destination_uuid: String,
    pub base_domain: String,
    pub default_ttl_hours: i64,
    pub max_ttl_hours: i64,
    pub max_instances_per_user: i64,
    pub max_instances_total: i64,
    pub members_can_create: bool,
    pub members_can_use_ai: bool,
    pub catalog_auto_refresh: bool,
    pub catalog_refresh_hours: i64,
    pub catalog_ai_enrich: bool,
}

impl From<&LabSettings> for PublicLabSettings {
    fn from(s: &LabSettings) -> Self {
        Self {
            coolify_url: s.coolify_url.clone(),
            coolify_token_configured: !s.coolify_token_enc.is_empty(),
            coolify_server_uuid: s.coolify_server_uuid.clone(),
            coolify_project_uuid: s.coolify_project_uuid.clone(),
            coolify_environment_name: s.coolify_environment_name.clone(),
            coolify_destination_uuid: s.coolify_destination_uuid.clone(),
            base_domain: s.base_domain.clone(),
            default_ttl_hours: s.default_ttl_hours,
            max_ttl_hours: s.max_ttl_hours,
            max_instances_per_user: s.max_instances_per_user,
            max_instances_total: s.max_instances_total,
            members_can_create: s.members_can_create,
            members_can_use_ai: s.members_can_use_ai,
            catalog_auto_refresh: s.catalog_auto_refresh,
            catalog_refresh_hours: s.catalog_refresh_hours,
            catalog_ai_enrich: s.catalog_ai_enrich,
        }
    }
}

pub async fn get_settings_handler(
    State(state): State<AppState>,
    _admin: SuperAdmin,
) -> ApiResult<PublicLabSettings> {
    let conn = state.db.lock().map_err(db_err)?;
    let s = load_lab_settings(&conn);
    Ok(Json(PublicLabSettings::from(&s)))
}

#[derive(Debug, Deserialize)]
pub struct UpdateSettingsPayload {
    pub coolify_url: Option<String>,
    pub coolify_api_token: Option<String>,
    pub coolify_server_uuid: Option<String>,
    pub coolify_project_uuid: Option<String>,
    pub coolify_environment_name: Option<String>,
    pub coolify_destination_uuid: Option<String>,
    pub base_domain: Option<String>,
    pub default_ttl_hours: Option<i64>,
    pub max_ttl_hours: Option<i64>,
    pub max_instances_per_user: Option<i64>,
    pub max_instances_total: Option<i64>,
    pub members_can_create: Option<bool>,
    pub members_can_use_ai: Option<bool>,
    pub catalog_auto_refresh: Option<bool>,
    pub catalog_refresh_hours: Option<i64>,
    pub catalog_ai_enrich: Option<bool>,
}

pub async fn update_settings_handler(
    State(state): State<AppState>,
    _admin: SuperAdmin,
    Json(p): Json<UpdateSettingsPayload>,
) -> ApiResult<PublicLabSettings> {
    let s = {
        let conn = state.db.lock().map_err(db_err)?;
        let mut s = load_lab_settings(&conn);
        if let Some(v) = p.coolify_url {
            s.coolify_url = v.trim().trim_end_matches('/').to_string();
        }
        if let Some(tok) = p.coolify_api_token {
            let trimmed = tok.trim();
            if !trimmed.is_empty() {
                s.coolify_token_enc = crypto::encrypt(&state.jwt_secret, trimmed);
            }
        }
        if let Some(v) = p.coolify_server_uuid {
            s.coolify_server_uuid = v.trim().to_string();
        }
        if let Some(v) = p.coolify_project_uuid {
            s.coolify_project_uuid = v.trim().to_string();
        }
        if let Some(v) = p.coolify_environment_name {
            s.coolify_environment_name = v.trim().to_string();
        }
        if let Some(v) = p.coolify_destination_uuid {
            s.coolify_destination_uuid = v.trim().to_string();
        }
        if let Some(v) = p.base_domain {
            s.base_domain = v.trim().trim_start_matches("*.").to_string();
        }
        if let Some(v) = p.default_ttl_hours {
            s.default_ttl_hours = v.clamp(1, 24 * 60);
        }
        if let Some(v) = p.max_ttl_hours {
            s.max_ttl_hours = v.clamp(1, 24 * 90);
        }
        if let Some(v) = p.max_instances_per_user {
            s.max_instances_per_user = v.clamp(1, 50);
        }
        if let Some(v) = p.max_instances_total {
            s.max_instances_total = v.clamp(1, 100);
        }
        if let Some(v) = p.members_can_create {
            s.members_can_create = v;
        }
        if let Some(v) = p.members_can_use_ai {
            s.members_can_use_ai = v;
        }
        if let Some(v) = p.catalog_auto_refresh {
            s.catalog_auto_refresh = v;
        }
        if let Some(v) = p.catalog_refresh_hours {
            s.catalog_refresh_hours = v.clamp(1, 168);
        }
        if let Some(v) = p.catalog_ai_enrich {
            s.catalog_ai_enrich = v;
        }
        save_lab_settings(&conn, &s).map_err(|e| api_error(StatusCode::INTERNAL_SERVER_ERROR, e))?;
        s
    };

    if !s.coolify_token_enc.is_empty()
        && (s.coolify_server_uuid.trim().is_empty() || s.coolify_project_uuid.trim().is_empty())
    {
        if let Ok((client, mut loaded)) = CoolifyClient::from_state(&state) {
            if let Ok(true) = client.ensure_targets(&mut loaded).await {
                if let Ok(conn) = state.db.lock() {
                    let _ = save_lab_settings(&conn, &loaded);
                }
                return Ok(Json(PublicLabSettings::from(&loaded)));
            }
        }
    }

    Ok(Json(PublicLabSettings::from(&s)))
}

#[derive(Debug, Deserialize, Default)]
pub struct TestCoolifyPayload {
    #[serde(default)]
    pub coolify_url: Option<String>,
    #[serde(default)]
    pub coolify_api_token: Option<String>,
}

/// Tests Coolify connectivity (optionally with unsaved credentials from the form) and lists servers + projects.
pub async fn test_coolify_handler(
    State(state): State<AppState>,
    _admin: SuperAdmin,
    payload: Option<Json<TestCoolifyPayload>>,
) -> ApiResult<serde_json::Value> {
    let settings = state.db.lock().map(|c| load_lab_settings(&c)).map_err(db_err)?;
    let p = payload.map(|x| x.0).unwrap_or_default();
    let url = p
        .coolify_url
        .filter(|s| !s.trim().is_empty())
        .unwrap_or(settings.coolify_url);
    let token = p
        .coolify_api_token
        .filter(|s| !s.trim().is_empty())
        .or_else(|| crypto::decrypt(&state.jwt_secret, &settings.coolify_token_enc))
        .unwrap_or_default();

    if url.trim().is_empty() || token.trim().is_empty() {
        return Err(api_error(
            StatusCode::BAD_REQUEST,
            "Renseignez l'URL Coolify et la clé API.",
        ));
    }

    let client = CoolifyClient {
        base_url: url.trim().trim_end_matches('/').to_string(),
        token: token.trim().to_string(),
        http: state.http_client.clone(),
    };

    let version = client
        .version()
        .await
        .map_err(|e| api_error(StatusCode::BAD_GATEWAY, e))?;
    let servers = client.list_servers().await.unwrap_or_else(|_| json!([]));
    let projects = client.list_projects().await.unwrap_or_else(|_| json!([]));

    Ok(Json(json!({
        "ok": true,
        "version": version,
        "servers": servers,
        "projects": projects,
    })))
}

pub async fn list_users_handler(
    State(state): State<AppState>,
    _admin: SuperAdmin,
) -> ApiResult<Vec<crate::models::User>> {
    let conn = state.db.lock().map_err(db_err)?;
    list_users(&conn).map(Json).map_err(db_err)
}
