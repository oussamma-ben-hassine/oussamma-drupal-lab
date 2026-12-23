use axum::{extract::State, Json};
use chrono::Utc;
use rusqlite::{params, OptionalExtension};
use serde::Deserialize;
use serde_json::json;

use crate::{
    auth::{api_error, db_err, redirect_uri_for_slug, ApiResult, AuthUser, SuperAdmin},
    crypto,
    db::{load_lab_settings, save_lab_settings, AppState},
    models::{AiConfig, DesignConfig, PublicSsoProvider, SyncedEcosystemConfig},
};

#[derive(Debug, Deserialize)]
struct ParentBootstrapPartial {
    #[serde(default)]
    design: DesignConfig,
}

#[derive(Debug, Deserialize)]
struct ParentEcosystemSync {
    synced_at: Option<String>,
    superadmin_email: Option<String>,
    design: Option<DesignConfig>,
    ai_config: Option<AiConfig>,
}

fn load_login_client(state: &AppState) -> (String, String) {
    if let Ok(conn) = state.db.lock() {
        if let Ok(Some(row)) = conn
            .query_row(
                "SELECT client_id, client_secret FROM sso_providers WHERE slug = 'oussamma'",
                [],
                |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)),
            )
            .optional()
        {
            return row;
        }
    }
    (String::new(), String::new())
}

/// Credentials used for /api/admin/ecosystem-sync on oussamma.tn.
/// oussamma.tn only accepts an OIDC client restricted to `super-admin` : since the Lab login
/// client is open to every role, a dedicated "sync" client can be configured. Falls back to
/// the login client (works if that client is super-admin only).
fn load_sync_client(state: &AppState) -> (String, String) {
    let settings = state.db.lock().ok().map(|c| load_lab_settings(&c));
    if let Some(s) = settings {
        if !s.sync_client_id.trim().is_empty() {
            let secret = crypto::decrypt(&state.jwt_secret, &s.sync_client_secret).unwrap_or_default();
            if !secret.is_empty() {
                return (s.sync_client_id, secret);
            }
        }
    }
    load_login_client(state)
}

/// Pulls the theme + AI (LLM) configuration from oussamma.tn (60 s cache).
pub async fn resolve_ecosystem_config(state: &AppState, force_refresh: bool) -> SyncedEcosystemConfig {
    let now_ts = Utc::now().timestamp();
    if !force_refresh {
        let guard = state.cached_sync.read().await;
        if guard.1 > 0 && now_ts - guard.1 < 60 {
            return guard.0.clone();
        }
    }
    let base = state.oussamma_base_url.trim_end_matches('/');
    let (cid, csec) = load_sync_client(state);

    if !cid.trim().is_empty() && !csec.trim().is_empty() {
        if let Ok(resp) = state
            .http_client
            .get(format!("{base}/api/admin/ecosystem-sync"))
            .header("X-Oidc-Client-Id", cid.trim())
            .header("X-Oidc-Client-Secret", csec.trim())
            .timeout(std::time::Duration::from_secs(6))
            .send()
            .await
        {
            if resp.status().is_success() {
                if let Ok(parsed) = resp.json::<ParentEcosystemSync>().await {
                    let cfg = SyncedEcosystemConfig {
                        connected: true,
                        source: "oussamma.tn/api/admin/ecosystem-sync (Thème + IA)".to_string(),
                        synced_at: parsed.synced_at.or_else(|| Some(Utc::now().to_rfc3339())),
                        superadmin_email: parsed
                            .superadmin_email
                            .filter(|s| !s.trim().is_empty())
                            .unwrap_or_else(|| state.superadmin_email.clone()),
                        design: parsed.design.unwrap_or_default(),
                        ai_config: parsed.ai_config.unwrap_or_default(),
                    };
                    *state.cached_sync.write().await = (cfg.clone(), now_ts);
                    return cfg;
                }
            }
        }
    }

    if let Ok(resp) = state
        .http_client
        .get(format!("{base}/api/bootstrap"))
        .timeout(std::time::Duration::from_secs(5))
        .send()
        .await
    {
        if resp.status().is_success() {
            if let Ok(parsed) = resp.json::<ParentBootstrapPartial>().await {
                let cfg = SyncedEcosystemConfig {
                    connected: true,
                    source: "oussamma.tn/api/bootstrap (Thème seulement — configurez le client de synchronisation pour l'IA)".to_string(),
                    synced_at: Some(Utc::now().to_rfc3339()),
                    superadmin_email: state.superadmin_email.clone(),
                    design: parsed.design,
                    ai_config: AiConfig::default(),
                };
                *state.cached_sync.write().await = (cfg.clone(), now_ts);
                return cfg;
            }
        }
    }

    let guard = state.cached_sync.read().await;
    if guard.1 > 0 {
        return guard.0.clone();
    }
    SyncedEcosystemConfig {
        connected: false,
        source: "Mode local (oussamma.tn injoignable)".to_string(),
        synced_at: None,
        superadmin_email: state.superadmin_email.clone(),
        design: DesignConfig::default(),
        ai_config: AiConfig::default(),
    }
}

pub async fn bootstrap_handler(State(state): State<AppState>) -> ApiResult<serde_json::Value> {
    let synced = resolve_ecosystem_config(&state, false).await;
    let (providers, base_domain) = {
        let conn = state.db.lock().map_err(db_err)?;
        let mut stmt = conn
            .prepare("SELECT slug, name, client_id FROM sso_providers WHERE is_active = 1 ORDER BY id ASC")
            .map_err(db_err)?;
        let providers = stmt
            .query_map([], |r| {
                let cid: String = r.get(2)?;
                Ok(PublicSsoProvider {
                    slug: r.get(0)?,
                    name: r.get(1)?,
                    configured: !cid.trim().is_empty(),
                })
            })
            .map_err(db_err)?
            .filter_map(Result::ok)
            .collect::<Vec<_>>();
        (providers, load_lab_settings(&conn).base_domain)
    };
    Ok(Json(json!({
        "app_name": "lab.oussamma.tn",
        "oussamma_base_url": state.oussamma_base_url,
        "design": synced.design,
        "sso_providers": providers,
        "allow_dev_sandbox": state.allow_dev_sandbox,
        "base_domain": base_domain,
    })))
}

/// AI availability for the current user (members may be restricted by the Super-Admin).
pub async fn ai_status_handler(State(state): State<AppState>, auth: AuthUser) -> ApiResult<serde_json::Value> {
    let synced = resolve_ecosystem_config(&state, false).await;
    let members_ok = state
        .db
        .lock()
        .map(|c| load_lab_settings(&c).members_can_use_ai)
        .unwrap_or(true);
    let allowed = auth.user.is_superadmin || members_ok;
    Ok(Json(json!({
        "available": synced.ai_config.enabled && allowed,
        "allowed": allowed,
        "provider": synced.ai_config.provider,
        "model": synced.ai_config.model,
    })))
}

pub async fn ecosystem_status_handler(
    State(state): State<AppState>,
    _admin: SuperAdmin,
) -> ApiResult<serde_json::Value> {
    let synced = resolve_ecosystem_config(&state, true).await;
    let (cid, _) = load_login_client(&state);
    let settings = state.db.lock().map(|c| load_lab_settings(&c)).map_err(db_err)?;
    Ok(Json(json!({
        "connected": synced.connected,
        "source": synced.source,
        "synced_at": synced.synced_at,
        "oussamma_base_url": state.oussamma_base_url,
        "oidc_configured": !cid.trim().is_empty(),
        "oidc_client_id": cid,
        "sync_client_id": settings.sync_client_id,
        "sync_client_configured": !settings.sync_client_secret.is_empty(),
        "redirect_uri": redirect_uri_for_slug(&state, "oussamma"),
        "design": synced.design,
        "ai": {
            "enabled": synced.ai_config.enabled,
            "provider": synced.ai_config.provider,
            "model": synced.ai_config.model,
            "has_key": !synced.ai_config.api_key.trim().is_empty(),
        },
    })))
}

#[derive(Debug, Deserialize)]
pub struct UpdateOidcPayload {
    #[serde(default)]
    pub client_id: Option<String>,
    #[serde(default)]
    pub client_secret: Option<String>,
    #[serde(default)]
    pub sync_client_id: Option<String>,
    #[serde(default)]
    pub sync_client_secret: Option<String>,
}

pub async fn update_oidc_handler(
    State(state): State<AppState>,
    _admin: SuperAdmin,
    Json(p): Json<UpdateOidcPayload>,
) -> ApiResult<serde_json::Value> {
    {
        let conn = state.db.lock().map_err(db_err)?;
        if let Some(cid) = p.client_id.as_deref() {
            conn.execute(
                "UPDATE sso_providers SET client_id = ?1 WHERE slug = 'oussamma'",
                params![cid.trim()],
            )
            .map_err(db_err)?;
        }
        if let Some(sec) = p.client_secret.as_deref().filter(|s| !s.trim().is_empty()) {
            conn.execute(
                "UPDATE sso_providers SET client_secret = ?1 WHERE slug = 'oussamma'",
                params![sec.trim()],
            )
            .map_err(db_err)?;
        }
        let mut s = load_lab_settings(&conn);
        if let Some(cid) = p.sync_client_id.as_deref() {
            s.sync_client_id = cid.trim().to_string();
            if cid.trim().is_empty() {
                s.sync_client_secret.clear();
            }
        }
        if let Some(sec) = p.sync_client_secret.as_deref().filter(|x| !x.trim().is_empty()) {
            s.sync_client_secret = crypto::encrypt(&state.jwt_secret, sec.trim());
        }
        save_lab_settings(&conn, &s).map_err(|e| api_error(axum::http::StatusCode::INTERNAL_SERVER_ERROR, e))?;
    }
    state.cached_sync.write().await.1 = 0;
    Ok(Json(json!({ "ok": true })))
}
