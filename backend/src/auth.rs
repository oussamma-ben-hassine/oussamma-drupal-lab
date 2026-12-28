use axum::{
    extract::{FromRequestParts, Path, Query, State},
    http::{header, request::Parts, StatusCode},
    response::{IntoResponse, Redirect, Response},
    Json,
};
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine as _};
use chrono::{Duration, Utc};
use jsonwebtoken::{decode, encode, DecodingKey, EncodingKey, Header, Validation};
use rand_core::{OsRng, RngCore};
use rusqlite::{params, OptionalExtension};
use serde::{Deserialize, Serialize};
use serde_json::json;
use sha2::{Digest, Sha256};

use crate::{
    db::{load_user_by_id, AppState},
    models::{SsoProvider, User},
};

pub type ApiError = (StatusCode, Json<serde_json::Value>);
pub type ApiResult<T> = Result<Json<T>, ApiError>;

pub fn api_error(status: StatusCode, message: impl Into<String>) -> ApiError {
    (status, Json(json!({ "error": message.into() })))
}

pub fn db_err<E: ToString>(e: E) -> ApiError {
    api_error(StatusCode::INTERNAL_SERVER_ERROR, e.to_string())
}

#[derive(Debug, Serialize, Deserialize)]
pub struct SessionClaims {
    pub sub: i64,
    pub email: String,
    pub exp: usize,
    pub iat: usize,
}

pub fn create_session_jwt(user_id: i64, email: &str, secret: &str) -> Result<String, String> {
    let now = Utc::now();
    let claims = SessionClaims {
        sub: user_id,
        email: email.to_string(),
        exp: (now + Duration::days(7)).timestamp() as usize,
        iat: now.timestamp() as usize,
    };
    encode(
        &Header::default(),
        &claims,
        &EncodingKey::from_secret(secret.as_bytes()),
    )
    .map_err(|e| e.to_string())
}

/// Any authenticated oussamma.tn account (all roles may use the Lab).
pub struct AuthUser {
    pub user: User,
}

impl FromRequestParts<AppState> for AuthUser {
    type Rejection = ApiError;

    async fn from_request_parts(parts: &mut Parts, state: &AppState) -> Result<Self, Self::Rejection> {
        let token = parts
            .headers
            .get(header::AUTHORIZATION)
            .and_then(|v| v.to_str().ok())
            .and_then(|s| s.strip_prefix("Bearer "))
            .map(ToOwned::to_owned)
            .ok_or_else(|| api_error(StatusCode::UNAUTHORIZED, "Connexion SSO oussamma.tn requise."))?;

        let decoded = decode::<SessionClaims>(
            &token,
            &DecodingKey::from_secret(state.jwt_secret.as_bytes()),
            &Validation::default(),
        )
        .map_err(|_| api_error(StatusCode::UNAUTHORIZED, "Session expirée ou invalide."))?;

        let conn = state
            .db
            .lock()
            .map_err(|_| api_error(StatusCode::INTERNAL_SERVER_ERROR, "DB lock error"))?;
        let user = load_user_by_id(&conn, decoded.claims.sub)
            .map_err(db_err)?
            .ok_or_else(|| api_error(StatusCode::UNAUTHORIZED, "Utilisateur introuvable."))?;
        Ok(AuthUser { user })
    }
}

/// Super-Admin only (all configuration endpoints).
pub struct SuperAdmin {
    pub user: User,
}

impl FromRequestParts<AppState> for SuperAdmin {
    type Rejection = ApiError;

    async fn from_request_parts(parts: &mut Parts, state: &AppState) -> Result<Self, Self::Rejection> {
        let AuthUser { user } = AuthUser::from_request_parts(parts, state).await?;
        if !user.is_superadmin {
            return Err(api_error(
                StatusCode::FORBIDDEN,
                "Configuration réservée au Super-Admin oussamma.tn.",
            ));
        }
        Ok(SuperAdmin { user })
    }
}

fn load_provider_by_slug(conn: &rusqlite::Connection, slug: &str) -> Result<Option<SsoProvider>, String> {
    conn.query_row(
        "SELECT id, slug, name, issuer_url, authorize_url, token_url, userinfo_url,
                client_id, client_secret, scopes, is_active
         FROM sso_providers WHERE slug = ?1",
        params![slug],
        |r| {
            Ok(SsoProvider {
                id: r.get(0)?,
                slug: r.get(1)?,
                name: r.get(2)?,
                issuer_url: r.get(3)?,
                authorize_url: r.get(4)?,
                token_url: r.get(5)?,
                userinfo_url: r.get(6)?,
                client_id: r.get(7)?,
                client_secret: r.get(8)?,
                scopes: r.get(9)?,
                is_active: r.get::<_, i64>(10)? != 0,
            })
        },
    )
    .optional()
    .map_err(|e| e.to_string())
}

pub fn random_b64(len: usize) -> String {
    let mut bytes = vec![0u8; len];
    OsRng.fill_bytes(&mut bytes);
    URL_SAFE_NO_PAD.encode(bytes)
}

/// Random alphanumeric string (safe for passwords inside shell / YAML / URLs).
pub fn random_alnum(len: usize) -> String {
    const CHARS: &[u8] = b"abcdefghijkmnpqrstuvwxyzABCDEFGHJKLMNPQRSTUVWXYZ23456789";
    let mut bytes = vec![0u8; len];
    OsRng.fill_bytes(&mut bytes);
    bytes
        .iter()
        .map(|b| CHARS[(*b as usize) % CHARS.len()] as char)
        .collect()
}

#[derive(Debug, Deserialize)]
struct OidcDiscoveryDoc {
    authorization_endpoint: Option<String>,
    token_endpoint: Option<String>,
    userinfo_endpoint: Option<String>,
}

async fn resolve_oidc_endpoints(
    client: &reqwest::Client,
    provider: &SsoProvider,
) -> Result<(String, String, String), String> {
    if !provider.authorize_url.is_empty() && !provider.token_url.is_empty() {
        return Ok((
            provider.authorize_url.clone(),
            provider.token_url.clone(),
            provider.userinfo_url.clone(),
        ));
    }
    if provider.issuer_url.is_empty() {
        return Err("Issuer URL OIDC manquante.".to_string());
    }
    let disc_url = format!(
        "{}/.well-known/openid-configuration",
        provider.issuer_url.trim_end_matches('/')
    );
    let doc: OidcDiscoveryDoc = client
        .get(&disc_url)
        .send()
        .await
        .map_err(|e| format!("Discovery error: {e}"))?
        .json()
        .await
        .map_err(|e| format!("Discovery JSON error: {e}"))?;
    Ok((
        doc.authorization_endpoint.unwrap_or_default(),
        doc.token_endpoint.unwrap_or_default(),
        doc.userinfo_endpoint.unwrap_or_default(),
    ))
}

pub fn redirect_uri_for_slug(state: &AppState, slug: &str) -> String {
    if slug == "oussamma" {
        if let Ok(custom) = std::env::var("OUSSAMMA_SSO_REDIRECT_URI") {
            let trimmed = custom.trim();
            if !trimmed.is_empty() {
                return trimmed.to_string();
            }
        }
        return format!("{}/callback", state.public_base_url.trim_end_matches('/'));
    }
    format!(
        "{}/api/auth/sso/{}/callback",
        state.public_base_url.trim_end_matches('/'),
        slug
    )
}

pub async fn sso_start_handler(State(state): State<AppState>, Path(slug): Path<String>) -> Response {
    let provider = {
        let Ok(conn) = state.db.lock() else {
            return Redirect::to("/?sso_error=db_error").into_response();
        };
        load_provider_by_slug(&conn, &slug).ok().flatten()
    };
    let Some(prov) = provider else {
        return Redirect::to("/?sso_error=provider_not_found").into_response();
    };
    if !prov.is_active || prov.client_id.trim().is_empty() {
        return Redirect::to("/?sso_error=provider_not_configured").into_response();
    }
    let Ok((auth_url, _, _)) = resolve_oidc_endpoints(&state.http_client, &prov).await else {
        return Redirect::to("/?sso_error=oidc_discovery_failed").into_response();
    };

    let oidc_state = random_b64(24);
    let code_verifier = random_b64(32);
    let nonce = random_b64(16);
    let code_challenge = URL_SAFE_NO_PAD.encode(Sha256::digest(code_verifier.as_bytes()));

    {
        let Ok(conn) = state.db.lock() else {
            return Redirect::to("/?sso_error=db_error").into_response();
        };
        let _ = conn.execute(
            "DELETE FROM oidc_states WHERE created_at < ?1",
            params![(Utc::now() - Duration::hours(1)).to_rfc3339()],
        );
        let _ = conn.execute(
            "INSERT INTO oidc_states (state, provider_slug, code_verifier, nonce, created_at) VALUES (?1, ?2, ?3, ?4, ?5)",
            params![oidc_state, slug, code_verifier, nonce, Utc::now().to_rfc3339()],
        );
    }

    let redirect_uri = redirect_uri_for_slug(&state, &slug);
    let sep = if auth_url.contains('?') { '&' } else { '?' };
    let target = format!(
        "{}{}response_type=code&client_id={}&redirect_uri={}&scope={}&state={}&nonce={}&code_challenge={}&code_challenge_method=S256",
        auth_url,
        sep,
        urlencoding::encode(&prov.client_id),
        urlencoding::encode(&redirect_uri),
        urlencoding::encode(&prov.scopes),
        urlencoding::encode(&oidc_state),
        urlencoding::encode(&nonce),
        urlencoding::encode(&code_challenge),
    );
    Redirect::temporary(&target).into_response()
}

pub async fn sso_root_callback_handler(
    state: State<AppState>,
    headers: axum::http::HeaderMap,
    q: Query<SsoCallbackQuery>,
) -> Response {
    sso_callback_handler(state, headers, Path("oussamma".to_string()), q).await
}

#[derive(Debug, Deserialize)]
pub struct SsoCallbackQuery {
    pub code: Option<String>,
    pub state: Option<String>,
    pub error: Option<String>,
}

#[derive(Debug, Deserialize)]
struct OidcTokenResponse {
    access_token: Option<String>,
    id_token: Option<String>,
}

#[derive(Debug, Deserialize)]
struct OidcUserInfo {
    sub: Option<String>,
    email: Option<String>,
    name: Option<String>,
    preferred_username: Option<String>,
    picture: Option<String>,
    roles: Option<Vec<String>>,
}

pub async fn sso_callback_handler(
    State(state): State<AppState>,
    headers: axum::http::HeaderMap,
    Path(slug): Path<String>,
    Query(q): Query<SsoCallbackQuery>,
) -> Response {
    if let Some(err) = q.error {
        return Redirect::to(&format!("/?sso_error={}", urlencoding::encode(&err))).into_response();
    }
    let code = q.code.unwrap_or_default();
    let st = q.state.unwrap_or_default();
    if code.is_empty() || st.is_empty() {
        return Redirect::to("/?sso_error=missing_code_or_state").into_response();
    }

    let (prov, code_verifier) = {
        let Ok(conn) = state.db.lock() else {
            return Redirect::to("/?sso_error=db_error").into_response();
        };
        let row: Option<(String, String)> = conn
            .query_row(
                "SELECT provider_slug, code_verifier FROM oidc_states WHERE state = ?1",
                params![st],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()
            .unwrap_or(None);
        let _ = conn.execute("DELETE FROM oidc_states WHERE state = ?1", params![st]);
        let Some((p_slug, verifier)) = row else {
            return Redirect::to("/?sso_error=invalid_state").into_response();
        };
        if p_slug != slug {
            return Redirect::to("/?sso_error=state_mismatch").into_response();
        }
        let Some(p) = load_provider_by_slug(&conn, &slug).ok().flatten() else {
            return Redirect::to("/?sso_error=provider_not_found").into_response();
        };
        (p, verifier)
    };

    let Ok((_, token_url, userinfo_url)) = resolve_oidc_endpoints(&state.http_client, &prov).await else {
        return Redirect::to("/?sso_error=oidc_discovery_failed").into_response();
    };
    let redirect_uri = redirect_uri_for_slug(&state, &slug);

    let Ok(tok_resp) = state
        .http_client
        .post(&token_url)
        .form(&[
            ("grant_type", "authorization_code"),
            ("code", &code),
            ("redirect_uri", &redirect_uri),
            ("client_id", &prov.client_id),
            ("client_secret", &prov.client_secret),
            ("code_verifier", &code_verifier),
        ])
        .send()
        .await
    else {
        return Redirect::to("/?sso_error=token_exchange_failed").into_response();
    };
    if !tok_resp.status().is_success() {
        return Redirect::to("/?sso_error=token_rejected").into_response();
    }
    let Ok(tok_json) = tok_resp.json::<OidcTokenResponse>().await else {
        return Redirect::to("/?sso_error=invalid_token_json").into_response();
    };

    let mut user_info: Option<OidcUserInfo> = None;
    if let Some(access_tok) = tok_json.access_token.as_deref() {
        if !userinfo_url.is_empty() {
            if let Ok(ui_resp) = state.http_client.get(&userinfo_url).bearer_auth(access_tok).send().await {
                if ui_resp.status().is_success() {
                    user_info = ui_resp.json::<OidcUserInfo>().await.ok();
                }
            }
        }
    }
    if user_info.is_none() {
        if let Some(id_tok) = tok_json.id_token.as_deref() {
            let parts: Vec<&str> = id_tok.split('.').collect();
            if parts.len() == 3 {
                if let Ok(bytes) = URL_SAFE_NO_PAD.decode(parts[1]) {
                    user_info = serde_json::from_slice::<OidcUserInfo>(&bytes).ok();
                }
            }
        }
    }
    let Some(ui) = user_info else {
        return Redirect::to("/?sso_error=userinfo_failed").into_response();
    };

    let roles = ui.roles.unwrap_or_else(|| vec!["member".to_string()]);
    let email = ui.email.unwrap_or_default().trim().to_lowercase();
    if email.is_empty() {
        return Redirect::to("/?sso_error=missing_email_claim").into_response();
    }
    let display_name = ui
        .name
        .or(ui.preferred_username)
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| email.clone());
    let avatar_url = ui.picture.unwrap_or_default();
    let sso_subject = ui.sub.unwrap_or_else(|| email.clone());

    let jwt = {
        let Ok(conn) = state.db.lock() else {
            return Redirect::to("/?sso_error=db_error").into_response();
        };
        match upsert_user(&conn, &email, &display_name, &avatar_url, &slug, &sso_subject, &roles) {
            Ok(uid) => create_session_jwt(uid, &email, &state.jwt_secret).ok(),
            Err(_) => None,
        }
    };
    let Some(token) = jwt else {
        return Redirect::to("/?sso_error=session_create_failed").into_response();
    };
    let ip = crate::notify::extract_ip(&headers);
    crate::notify::notify_superadmin_event("lab.oussamma.tn", &email, &ip, "auth.sso_login", "Connexion SSO");
    Redirect::temporary(&format!("/?sso_token={}", urlencoding::encode(&token))).into_response()
}

pub fn upsert_user(
    conn: &rusqlite::Connection,
    email: &str,
    display_name: &str,
    avatar_url: &str,
    provider_slug: &str,
    sso_subject: &str,
    roles: &[String],
) -> Result<i64, String> {
    let now = Utc::now().to_rfc3339();
    let roles_json = serde_json::to_string(roles).unwrap_or_else(|_| "[]".to_string());
    let existing_id: Option<i64> = conn
        .query_row("SELECT id FROM users WHERE email = ?1", params![email], |r| r.get(0))
        .optional()
        .map_err(|e| e.to_string())?;
    if let Some(uid) = existing_id {
        conn.execute(
            "UPDATE users SET display_name = ?1, avatar_url = ?2, sso_provider = ?3, sso_subject = ?4, roles_json = ?5, last_login_at = ?6 WHERE id = ?7",
            params![display_name, avatar_url, provider_slug, sso_subject, roles_json, now, uid],
        )
        .map_err(|e| e.to_string())?;
        Ok(uid)
    } else {
        conn.execute(
            "INSERT INTO users (email, display_name, avatar_url, sso_provider, sso_subject, roles_json, created_at, last_login_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?7)",
            params![email, display_name, avatar_url, provider_slug, sso_subject, roles_json, now],
        )
        .map_err(|e| e.to_string())?;
        Ok(conn.last_insert_rowid())
    }
}

#[derive(Debug, Deserialize, Default)]
pub struct SandboxPayload {
    #[serde(default)]
    pub role: Option<String>,
}

/// Local development login (disabled in production via ALLOW_DEV_SANDBOX=false).
pub async fn dev_sandbox_login_handler(
    State(state): State<AppState>,
    payload: Option<Json<SandboxPayload>>,
) -> ApiResult<serde_json::Value> {
    if !state.allow_dev_sandbox {
        return Err(api_error(StatusCode::FORBIDDEN, "Le mode Sandbox local est désactivé en production."));
    }
    let role = payload
        .and_then(|p| p.0.role)
        .unwrap_or_else(|| "super-admin".to_string());
    let (email, name) = if role == "super-admin" {
        (state.superadmin_email.to_lowercase(), "Oussama Ben Hassine".to_string())
    } else {
        ("membre.demo@oussamma.tn".to_string(), "Membre Démo".to_string())
    };
    let roles = vec![role.clone()];
    let conn = state
        .db
        .lock()
        .map_err(|_| api_error(StatusCode::INTERNAL_SERVER_ERROR, "DB lock error"))?;
    let uid = upsert_user(&conn, &email, &name, "", "sandbox", &format!("sandbox-{role}"), &roles)
        .map_err(db_err)?;
    let user = load_user_by_id(&conn, uid)
        .map_err(db_err)?
        .ok_or_else(|| api_error(StatusCode::INTERNAL_SERVER_ERROR, "User missing"))?;
    let token = create_session_jwt(uid, &email, &state.jwt_secret).map_err(db_err)?;
    Ok(Json(json!({ "token": token, "user": user })))
}

pub async fn me_handler(auth: AuthUser) -> Json<User> {
    Json(auth.user)
}
