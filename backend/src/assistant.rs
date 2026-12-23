use axum::{extract::State, http::StatusCode, Json};
use chrono::Utc;
use rusqlite::params;
use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::{
    auth::{api_error, db_err, ApiResult, AuthUser},
    db::{load_instance, load_lab_settings, AppState},
    llm::{call_synced_llm, extract_json},
    sync::resolve_ecosystem_config,
};

#[derive(Debug, Serialize, Deserialize)]
pub struct AssistantMessage {
    pub id: i64,
    pub role: String,
    pub content: String,
    pub instance_id: Option<i64>,
    pub created_at: String,
}

#[derive(Debug, Serialize, Deserialize, Default)]
pub struct SuggestedCommand {
    #[serde(default)]
    pub label: String,
    #[serde(default)]
    pub command: String,
    #[serde(default)]
    pub description: String,
}

pub async fn get_history_handler(
    State(state): State<AppState>,
    auth: AuthUser,
) -> ApiResult<Vec<AssistantMessage>> {
    let conn = state.db.lock().map_err(db_err)?;
    let mut stmt = conn
        .prepare(
            "SELECT id, role, content, instance_id, created_at
             FROM assistant_messages WHERE user_id = ?1 ORDER BY id ASC LIMIT 60",
        )
        .map_err(db_err)?;
    let rows = stmt
        .query_map(params![auth.user.id], |r| {
            Ok(AssistantMessage {
                id: r.get(0)?,
                role: r.get(1)?,
                content: r.get(2)?,
                instance_id: r.get(3)?,
                created_at: r.get(4)?,
            })
        })
        .map_err(db_err)?
        .filter_map(Result::ok)
        .collect();
    Ok(Json(rows))
}

pub async fn clear_history_handler(
    State(state): State<AppState>,
    auth: AuthUser,
) -> ApiResult<serde_json::Value> {
    let conn = state.db.lock().map_err(db_err)?;
    conn.execute(
        "DELETE FROM assistant_messages WHERE user_id = ?1",
        params![auth.user.id],
    )
    .map_err(db_err)?;
    Ok(Json(json!({ "ok": true })))
}

#[derive(Debug, Deserialize)]
pub struct ChatPayload {
    pub message: String,
    #[serde(default)]
    pub instance_id: Option<i64>,
}

pub async fn chat_handler(
    State(state): State<AppState>,
    auth: AuthUser,
    Json(p): Json<ChatPayload>,
) -> ApiResult<serde_json::Value> {
    let msg = p.message.trim().to_string();
    if msg.is_empty() {
        return Err(api_error(StatusCode::BAD_REQUEST, "Message vide."));
    }

    let (members_ai, inst_ctx) = {
        let conn = state.db.lock().map_err(db_err)?;
        let members_ai = load_lab_settings(&conn).members_can_use_ai;
        let inst_ctx = if let Some(iid) = p.instance_id {
            if let Ok(Some(inst)) = load_instance(&conn, iid) {
                if auth.user.is_superadmin || inst.owner_id == auth.user.id {
                    Some(json!({
                        "id": inst.id,
                        "name": inst.name,
                        "url": inst.url,
                        "status": inst.status,
                        "plan": inst.plan,
                        "last_error": inst.last_error,
                    }))
                } else {
                    None
                }
            } else {
                None
            }
        } else {
            None
        };
        (members_ai, inst_ctx)
    };

    if !auth.user.is_superadmin && !members_ai {
        return Err(api_error(
            StatusCode::FORBIDDEN,
            "L'assistant IA est désactivé pour les membres par le Super-Admin.",
        ));
    }

    let eco = resolve_ecosystem_config(&state, false).await;
    if !eco.ai_config.enabled {
        return Err(api_error(
            StatusCode::SERVICE_UNAVAILABLE,
            "L'IA du Backoffice oussamma.tn n'est pas activée ou pas synchronisée.",
        ));
    }

    let sys = "Tu es l'assistant technique de Drupal Lab (lab.oussamma.tn). Tu aides un développeur Drupal avec les commandes système Linux/Docker/Apache, Composer, Drush, Recipes, permissions de fichiers et dépannage Coolify. Les projets Drupal tournent dans `/var/www/drupal` sur une image officielle `drupal:<tag>-apache`. Réponds en français, de manière concise et actionnable. Si possible, réponds en JSON valide : {\"reply\": \"...markdown...\", \"suggested_commands\": [{\"label\": \"...\", \"command\": \"...\", \"description\": \"...\"}]}. Sinon réponds en markdown clair.";

    let user_prompt = if let Some(ctx) = inst_ctx {
        format!(
            "Contexte de l'instance sélectionnée :\n{}\n\nQuestion :\n{}",
            serde_json::to_string_pretty(&ctx).unwrap_or_default(),
            msg
        )
    } else {
        msg.clone()
    };

    let raw = call_synced_llm(&state.http_client, &eco.ai_config, sys, &user_prompt)
        .await
        .map_err(|e| api_error(StatusCode::BAD_GATEWAY, e))?;

    let (reply, commands): (String, Vec<SuggestedCommand>) = if let Some(v) = extract_json(&raw) {
        let r = v["reply"]
            .as_str()
            .filter(|s| !s.trim().is_empty())
            .unwrap_or(&raw)
            .to_string();
        let cmds: Vec<SuggestedCommand> =
            serde_json::from_value(v["suggested_commands"].clone()).unwrap_or_default();
        (r, cmds)
    } else {
        (raw, Vec::new())
    };

    let now = Utc::now().to_rfc3339();
    {
        let conn = state.db.lock().map_err(db_err)?;
        let _ = conn.execute(
            "INSERT INTO assistant_messages (user_id, instance_id, role, content, created_at) VALUES (?1, ?2, 'user', ?3, ?4)",
            params![auth.user.id, p.instance_id, msg, now],
        );
        let _ = conn.execute(
            "INSERT INTO assistant_messages (user_id, instance_id, role, content, created_at) VALUES (?1, ?2, 'assistant', ?3, ?4)",
            params![auth.user.id, p.instance_id, reply, now],
        );
    }

    Ok(Json(json!({
        "reply": reply,
        "suggested_commands": commands,
    })))
}

pub async fn cheatsheet_handler(_auth: AuthUser) -> Json<serde_json::Value> {
    Json(json!({
        "categories": [
            {
                "title": "Drush essentiels",
                "items": [
                    { "label": "Vider le cache", "command": "vendor/bin/drush cr", "description": "Cache rebuild complet (Drupal 10/11/12)." },
                    { "label": "Lien de connexion admin", "command": "vendor/bin/drush uli", "description": "Génère un lien one-time login administrateur." },
                    { "label": "Mises à jour DB", "command": "vendor/bin/drush updb -y", "description": "Applique les hook_update_N() après mise à jour." },
                    { "label": "État du site", "command": "vendor/bin/drush status", "description": "Affiche versions Drupal, PHP, DB et chemins." },
                    { "label": "Export config", "command": "vendor/bin/drush cex -y", "description": "Exporte la configuration active en YAML." }
                ]
            },
            {
                "title": "Composer & Recipes",
                "items": [
                    { "label": "Mises à jour dispo", "command": "COMPOSER_MEMORY_LIMIT=-1 composer outdated 'drupal/*'", "description": "Liste les paquets Drupal pouvant être mis à jour." },
                    { "label": "Installer un module", "command": "COMPOSER_MEMORY_LIMIT=-1 composer require drupal/webform && vendor/bin/drush en webform -y", "description": "Télécharge via Composer et active le module." },
                    { "label": "Appliquer une Recipe", "command": "php web/core/scripts/drupal recipe web/recipes/custom", "description": "Applique une Drupal Recipe (10.3+ / 11 / 12)." }
                ]
            },
            {
                "title": "Système, PHP & Permissions",
                "items": [
                    { "label": "Corriger permissions files", "command": "chown -R www-data:www-data web/sites/default/files && chmod -R 775 web/sites/default/files", "description": "Corrige les droits d'écriture Apache/PHP." },
                    { "label": "Extensions PHP & version", "command": "php -v && php -m", "description": "Vérifie la version PHP et les extensions chargées." },
                    { "label": "Logs Watchdog récents", "command": "vendor/bin/drush ws --count=20", "description": "Affiche les 20 dernières erreurs Drupal." }
                ]
            }
        ]
    }))
}
