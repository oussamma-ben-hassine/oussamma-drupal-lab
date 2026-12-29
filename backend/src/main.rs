mod notify;
mod assistant;
mod auth;
mod catalog;
mod coolify;
mod crypto;
mod db;
mod instances;
mod llm;
mod models;
mod planner;
mod sync;

use std::{
    net::SocketAddr,
    path::PathBuf,
    sync::{Arc, Mutex},
    time::Duration,
};

use axum::{
    extract::State,
    routing::{get, post, put},
    Json, Router,
};
use chrono::Utc;
use serde_json::json;
use tokio::sync::RwLock;
use tower_http::{
    compression::CompressionLayer,
    cors::{Any, CorsLayer},
    services::{ServeDir, ServeFile},
    trace::TraceLayer,
};
use tracing::{info, warn};

use crate::{
    db::{init_database, load_catalog_meta, load_lab_settings, AppState},
    models::SyncedEcosystemConfig,
};

async fn health_handler(State(state): State<AppState>) -> Json<serde_json::Value> {
    let db_ok = state
        .db
        .lock()
        .ok()
        .and_then(|c| c.query_row("SELECT 1", [], |r| r.get::<_, i64>(0)).ok())
        .is_some();
    Json(json!({
        "status": if db_ok { "ok" } else { "degraded" },
        "service": "lab.oussamma.tn",
        "database": if db_ok { "connected" } else { "error" },
        "timestamp": Utc::now().to_rfc3339(),
    }))
}

fn hours_since(iso_opt: Option<&str>) -> Option<i64> {
    iso_opt
        .and_then(|s| chrono::DateTime::parse_from_rfc3339(s).ok())
        .map(|dt| (Utc::now() - dt.with_timezone(&Utc)).num_hours())
}

fn spawn_background_jobs(state: AppState) {
    let cleanup_state = state.clone();
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_secs(12)).await;
        let mut interval = tokio::time::interval(Duration::from_secs(60));
        interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            interval.tick().await;
            instances::cleanup_expired_instances(&cleanup_state).await;
        }
    });

    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_secs(12)).await;
        let mut interval = tokio::time::interval(Duration::from_secs(900));
        loop {
            interval.tick().await;
            let (should_refresh, ai_enrich) = {
                let Ok(conn) = state.db.lock() else {
                    continue;
                };
                let settings = load_lab_settings(&conn);
                let meta = load_catalog_meta(&conn);
                let due = match hours_since(meta.updated_at.as_deref()) {
                    Some(h) => h >= settings.catalog_refresh_hours.max(1),
                    None => true,
                };
                (settings.catalog_auto_refresh && due, settings.catalog_ai_enrich)
            };
            if should_refresh {
                info!("Running scheduled Drupal catalog refresh (ai_enrich={ai_enrich})...");
                if let Err(e) = catalog::refresh_catalog_internal(&state, ai_enrich).await {
                    warn!("Scheduled catalog refresh failed: {e}");
                }
            }
        }
    });
}

#[tokio::main]
async fn main() {
    let _ = dotenvy::dotenv();

    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| "oussamma_drupal_lab=info,tower_http=info".into()),
        )
        .init();

    let port: u16 = std::env::var("PORT")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(8096);
    let public_base_url =
        std::env::var("PUBLIC_BASE_URL").unwrap_or_else(|_| format!("http://localhost:{port}"));
    let oussamma_base_url =
        std::env::var("OUSSAMMA_BASE_URL").unwrap_or_else(|_| "https://oussamma.tn".to_string());
    let jwt_secret = std::env::var("JWT_SECRET")
        .unwrap_or_else(|_| "change-me-lab-oussamma-jwt-secret-key-min-32-chars".to_string());
    let db_path = std::env::var("DATABASE_PATH").unwrap_or_else(|_| "./data/lab.db".to_string());
    let frontend_dist =
        std::env::var("FRONTEND_DIST").unwrap_or_else(|_| "../frontend/dist".to_string());
    let oussamma_client_id = std::env::var("OUSSAMMA_SSO_CLIENT_ID").unwrap_or_default();
    let oussamma_client_secret = std::env::var("OUSSAMMA_SSO_CLIENT_SECRET").unwrap_or_default();
    let superadmin_email =
        std::env::var("SUPERADMIN_EMAIL").unwrap_or_else(|_| "oussama@oussamma.tn".to_string());
    let allow_dev_sandbox = std::env::var("ALLOW_DEV_SANDBOX")
        .map(|v| v == "true" || v == "1")
        .unwrap_or(false);

    let conn = init_database(
        &db_path,
        &oussamma_base_url,
        &oussamma_client_id,
        &oussamma_client_secret,
    )
    .expect("Failed to initialize SQLite database");

    let http_client = reqwest::Client::builder()
        .timeout(Duration::from_secs(25))
        .build()
        .expect("Failed to build HTTP client");

    let state = AppState {
        db: Arc::new(Mutex::new(conn)),
        jwt_secret,
        public_base_url,
        oussamma_base_url,
        superadmin_email,
        allow_dev_sandbox,
        http_client,
        cached_sync: Arc::new(RwLock::new((SyncedEcosystemConfig::default(), 0))),
        instance_lifecycle: Arc::new(tokio::sync::Mutex::new(())),
        catalog_busy: Arc::new(tokio::sync::Mutex::new(())),
    };

    spawn_background_jobs(state.clone());

    let api_router = Router::new()
        .route("/health", get(health_handler))
        .route("/bootstrap", get(sync::bootstrap_handler))
        // SSO (all oussamma.tn accounts allowed)
        .route("/auth/sso/{slug}/start", get(auth::sso_start_handler))
        .route("/auth/sso/{slug}/callback", get(auth::sso_callback_handler))
        .route("/auth/sandbox", post(auth::dev_sandbox_login_handler))
        .route("/me", get(auth::me_handler))
        .route("/ai/status", get(sync::ai_status_handler))
        // Catalog (versions, distributions, PHP runtimes)
        .route("/catalog", get(catalog::get_catalog_handler))
        .route("/catalog/refresh", post(catalog::refresh_catalog_handler))
        .route("/catalog/distributions", post(catalog::create_distribution_handler))
        .route(
            "/catalog/distributions/{id}",
            put(catalog::update_distribution_handler).delete(catalog::delete_distribution_handler),
        )
        // Instances & AI Install Resolver
        .route("/instances/resolve-plan", post(planner::resolve_plan_handler))
        .route(
            "/instances",
            get(instances::list_instances_handler).post(instances::create_instance_handler),
        )
        .route(
            "/instances/{id}",
            get(instances::get_instance_handler)
                .put(instances::update_instance_handler)
                .delete(instances::delete_instance_handler),
        )
        .route("/instances/{id}/action", post(instances::instance_action_handler))
        .route("/instances/{id}/logs", get(instances::instance_logs_handler))
        .route("/instances/{id}/progress", get(instances::instance_progress_handler))
        .route("/instances/{id}/exec", post(instances::run_command_handler))
        .route(
            "/instances/{id}/commands/{run_id}",
            get(instances::poll_command_handler),
        )
        // System & Drush AI Assistant
        .route("/assistant/cheatsheet", get(assistant::cheatsheet_handler))
        .route(
            "/assistant/history",
            get(assistant::get_history_handler).delete(assistant::clear_history_handler),
        )
        .route("/assistant/chat", post(assistant::chat_handler))
        // Super-Admin Configuration ONLY
        .route("/admin/ecosystem/status", get(sync::ecosystem_status_handler))
        .route("/admin/oidc", put(sync::update_oidc_handler))
        .route(
            "/admin/settings",
            get(coolify::get_settings_handler).put(coolify::update_settings_handler),
        )
        .route("/admin/coolify/test", post(coolify::test_coolify_handler))
        .route("/admin/users", get(coolify::list_users_handler));

    let static_path = PathBuf::from(&frontend_dist);
    let index_file = static_path.join("index.html");
    let spa_service = ServeDir::new(&static_path).not_found_service(ServeFile::new(index_file));

    let cors = CorsLayer::new()
        .allow_origin(Any)
        .allow_methods(Any)
        .allow_headers(Any);

    let app = Router::new()
        .route("/callback", get(auth::sso_root_callback_handler))
        .nest("/api", api_router)
        .fallback_service(spa_service)
        .layer(CompressionLayer::new())
        .layer(cors)
        .layer(TraceLayer::new_for_http())
        .with_state(state);

    let addr = SocketAddr::from(([0, 0, 0, 0], port));
    info!("Drupal Lab (lab.oussamma.tn) listening on http://{addr}");
    let listener = tokio::net::TcpListener::bind(addr)
        .await
        .expect("Failed to bind TCP port");
    axum::serve(listener, app).await.expect("Server error");
}
