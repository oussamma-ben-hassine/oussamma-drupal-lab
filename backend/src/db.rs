use std::sync::{Arc, Mutex};

use chrono::Utc;
use rusqlite::{params, Connection, OptionalExtension};
use serde::{de::DeserializeOwned, Serialize};
use tokio::sync::RwLock;

use crate::models::{
    CatalogMeta, Distribution, InstallPlan, Instance, LabSettings, SyncedEcosystemConfig, User,
};

#[derive(Clone)]
pub struct AppState {
    pub db: Arc<Mutex<Connection>>,
    pub jwt_secret: String,
    pub public_base_url: String,
    pub oussamma_base_url: String,
    pub superadmin_email: String,
    pub allow_dev_sandbox: bool,
    pub http_client: reqwest::Client,
    pub cached_sync: Arc<RwLock<(SyncedEcosystemConfig, i64)>>,
    pub instance_lifecycle: Arc<tokio::sync::Mutex<()>>,
    pub catalog_busy: Arc<tokio::sync::Mutex<()>>,
}

pub fn init_database(
    db_path: &str,
    oussamma_base_url: &str,
    oussamma_client_id: &str,
    oussamma_client_secret: &str,
) -> Result<Connection, String> {
    if let Some(parent) = std::path::Path::new(db_path).parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent).map_err(|e| format!("mkdir db error: {e}"))?;
        }
    }

    let conn = Connection::open(db_path).map_err(|e| format!("SQLite open error: {e}"))?;
    conn.execute_batch(
        "
        PRAGMA journal_mode = WAL;
        PRAGMA foreign_keys = ON;
        PRAGMA synchronous = NORMAL;

        CREATE TABLE IF NOT EXISTS settings (
            key TEXT PRIMARY KEY,
            value_json TEXT NOT NULL,
            updated_at TEXT NOT NULL
        );

        CREATE TABLE IF NOT EXISTS users (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            email TEXT NOT NULL UNIQUE,
            display_name TEXT NOT NULL,
            avatar_url TEXT NOT NULL DEFAULT '',
            sso_provider TEXT NOT NULL DEFAULT 'oussamma',
            sso_subject TEXT NOT NULL DEFAULT '',
            roles_json TEXT NOT NULL DEFAULT '[]',
            created_at TEXT NOT NULL,
            last_login_at TEXT NOT NULL
        );

        CREATE TABLE IF NOT EXISTS sso_providers (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            slug TEXT NOT NULL UNIQUE,
            name TEXT NOT NULL,
            issuer_url TEXT NOT NULL DEFAULT '',
            authorize_url TEXT NOT NULL DEFAULT '',
            token_url TEXT NOT NULL DEFAULT '',
            userinfo_url TEXT NOT NULL DEFAULT '',
            client_id TEXT NOT NULL DEFAULT '',
            client_secret TEXT NOT NULL DEFAULT '',
            scopes TEXT NOT NULL DEFAULT 'openid profile email roles',
            is_active INTEGER NOT NULL DEFAULT 1,
            created_at TEXT NOT NULL
        );

        CREATE TABLE IF NOT EXISTS oidc_states (
            state TEXT PRIMARY KEY,
            provider_slug TEXT NOT NULL,
            code_verifier TEXT NOT NULL,
            nonce TEXT NOT NULL,
            created_at TEXT NOT NULL
        );

        CREATE TABLE IF NOT EXISTS distributions (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            slug TEXT NOT NULL UNIQUE,
            name TEXT NOT NULL,
            package TEXT NOT NULL UNIQUE,
            version_constraint TEXT NOT NULL DEFAULT '',
            description TEXT NOT NULL DEFAULT '',
            install_notes TEXT NOT NULL DEFAULT '',
            php_min TEXT NOT NULL DEFAULT '',
            latest_version TEXT NOT NULL DEFAULT '',
            core_constraint TEXT NOT NULL DEFAULT '',
            default_profile TEXT NOT NULL DEFAULT '',
            source TEXT NOT NULL DEFAULT 'seed',
            enabled INTEGER NOT NULL DEFAULT 1,
            updated_at TEXT NOT NULL
        );

        CREATE TABLE IF NOT EXISTS instances (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            owner_id INTEGER NOT NULL REFERENCES users(id) ON DELETE CASCADE,
            name TEXT NOT NULL,
            slug TEXT NOT NULL UNIQUE,
            url TEXT NOT NULL DEFAULT '',
            status TEXT NOT NULL DEFAULT 'draft',
            coolify_service_uuid TEXT NOT NULL DEFAULT '',
            plan_json TEXT NOT NULL DEFAULT '{}',
            install_script TEXT NOT NULL DEFAULT '',
            compose TEXT NOT NULL DEFAULT '',
            admin_user TEXT NOT NULL DEFAULT 'admin',
            admin_password TEXT NOT NULL DEFAULT '',
            db_password TEXT NOT NULL DEFAULT '',
            expires_at TEXT,
            notes TEXT NOT NULL DEFAULT '',
            last_error TEXT NOT NULL DEFAULT '',
            created_at TEXT NOT NULL,
            updated_at TEXT NOT NULL
        );

        CREATE TABLE IF NOT EXISTS command_runs (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            instance_id INTEGER NOT NULL REFERENCES instances(id) ON DELETE CASCADE,
            command TEXT NOT NULL,
            status TEXT NOT NULL DEFAULT 'queued',
            output TEXT NOT NULL DEFAULT '',
            coolify_task_uuid TEXT NOT NULL DEFAULT '',
            created_at TEXT NOT NULL
        );

        CREATE TABLE IF NOT EXISTS assistant_messages (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            user_id INTEGER NOT NULL REFERENCES users(id) ON DELETE CASCADE,
            instance_id INTEGER,
            role TEXT NOT NULL,
            content TEXT NOT NULL,
            created_at TEXT NOT NULL
        );
        ",
    )
    .map_err(|e| format!("Schema error: {e}"))?;

    let now = Utc::now().to_rfc3339();

    // Primary SSO provider : oussamma.tn (all roles may sign in ; config is Super-Admin only)
    let has_provider: Option<i64> = conn
        .query_row("SELECT id FROM sso_providers WHERE slug = 'oussamma'", [], |r| r.get(0))
        .optional()
        .map_err(|e| e.to_string())?;
    let issuer = oussamma_base_url.trim_end_matches('/').to_string();
    if has_provider.is_none() {
        conn.execute(
            "INSERT INTO sso_providers (slug, name, issuer_url, authorize_url, token_url, userinfo_url, client_id, client_secret, scopes, is_active, created_at)
             VALUES ('oussamma', 'oussamma.tn', ?1, ?2, ?3, ?4, ?5, ?6, 'openid profile email roles', 1, ?7)",
            params![
                issuer,
                format!("{issuer}/oauth/authorize"),
                format!("{issuer}/oauth/token"),
                format!("{issuer}/oauth/userinfo"),
                oussamma_client_id,
                oussamma_client_secret,
                now
            ],
        )
        .map_err(|e| e.to_string())?;
    } else if !oussamma_client_id.trim().is_empty() {
        // Env vars win only when the DB has no credentials yet (UI-edited values are kept).
        conn.execute(
            "UPDATE sso_providers SET client_id = ?1, client_secret = ?2 WHERE slug = 'oussamma' AND client_id = ''",
            params![oussamma_client_id, oussamma_client_secret],
        )
        .map_err(|e| e.to_string())?;
    }

    seed_distributions(&conn)?;

    Ok(conn)
}

fn seed_distributions(conn: &Connection) -> Result<(), String> {
    let now = Utc::now().to_rfc3339();
    let seeds: [(&str, &str, &str, &str, &str, &str); 5] = [
        (
            "drupal-cms",
            "Drupal CMS",
            "drupal/cms",
            "drupal_cms_installer",
            "Distribution officielle « prête à l'emploi » (ex-Starshot) basée sur les Recipes : SEO, accessibilité, IA, médias, formulaires.",
            "Installation via composer create-project drupal/cms puis drush site:install (profil drupal_cms_installer). Les recipes optionnelles peuvent être appliquées ensuite avec drush recipe.",
        ),
        (
            "varbase",
            "Varbase",
            "vardot/varbase-project",
            "varbase",
            "Distribution Vardot orientée sites éditoriaux/entreprise : SEO, médias, layout builder, workflow.",
            "composer create-project vardot/varbase-project puis drush site:install varbase. Demande beaucoup de mémoire pendant composer (COMPOSER_MEMORY_LIMIT=-1).",
        ),
        (
            "open-social",
            "Open Social",
            "goalgorilla/social_template",
            "social",
            "Distribution pour communautés / intranets : groupes, événements, profils, fil d'activité.",
            "composer create-project goalgorilla/social_template puis drush site:install social. Peut nécessiter une version de PHP précise : vérifier php_min.",
        ),
        (
            "thunder",
            "Thunder",
            "thunder/thunder-project",
            "thunder",
            "Distribution média/presse (Burda) : paragraphes, médias, workflow éditorial.",
            "composer create-project thunder/thunder-project puis drush site:install thunder.",
        ),
        (
            "localgov",
            "LocalGov Drupal",
            "localgovdrupal/localgov-project",
            "localgov",
            "Distribution pour collectivités / services publics (UK) : services, guides, annuaires, alertes.",
            "composer create-project localgovdrupal/localgov-project puis drush site:install localgov.",
        ),
    ];
    for (slug, name, package, profile, desc, notes) in seeds {
        conn.execute(
            "INSERT OR IGNORE INTO distributions (slug, name, package, default_profile, description, install_notes, source, enabled, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, 'seed', 1, ?7)",
            params![slug, name, package, profile, desc, notes, now],
        )
        .map_err(|e| e.to_string())?;
    }
    Ok(())
}

pub fn get_setting<T: DeserializeOwned>(conn: &Connection, key: &str) -> Result<Option<T>, String> {
    let raw: Option<String> = conn
        .query_row(
            "SELECT value_json FROM settings WHERE key = ?1",
            params![key],
            |r| r.get(0),
        )
        .optional()
        .map_err(|e| e.to_string())?;
    match raw {
        Some(s) => serde_json::from_str(&s).map(Some).map_err(|e| e.to_string()),
        None => Ok(None),
    }
}

pub fn set_setting<T: Serialize>(conn: &Connection, key: &str, value: &T) -> Result<(), String> {
    let json = serde_json::to_string(value).map_err(|e| e.to_string())?;
    conn.execute(
        "INSERT INTO settings (key, value_json, updated_at) VALUES (?1, ?2, ?3)
         ON CONFLICT(key) DO UPDATE SET value_json = excluded.value_json, updated_at = excluded.updated_at",
        params![key, json, Utc::now().to_rfc3339()],
    )
    .map_err(|e| e.to_string())?;
    Ok(())
}

/// LabSettings are stored as raw JSON (including the secret fields that are skipped on serialize).
pub fn load_lab_settings(conn: &Connection) -> LabSettings {
    let raw: Option<String> = conn
        .query_row(
            "SELECT value_json FROM settings WHERE key = 'lab_settings'",
            [],
            |r| r.get(0),
        )
        .optional()
        .ok()
        .flatten();
    raw.and_then(|s| serde_json::from_str::<LabSettings>(&s).ok())
        .unwrap_or_default()
}

pub fn save_lab_settings(conn: &Connection, s: &LabSettings) -> Result<(), String> {
    // Serialize manually so that skip_serializing secret fields are persisted too.
    let mut v = serde_json::to_value(s).map_err(|e| e.to_string())?;
    v["coolify_token_enc"] = serde_json::Value::String(s.coolify_token_enc.clone());
    v["sync_client_secret"] = serde_json::Value::String(s.sync_client_secret.clone());
    set_setting(conn, "lab_settings", &v)
}

pub fn load_catalog_meta(conn: &Connection) -> CatalogMeta {
    get_setting::<CatalogMeta>(conn, "catalog_meta")
        .ok()
        .flatten()
        .unwrap_or_default()
}

pub fn save_catalog_meta(conn: &Connection, m: &CatalogMeta) -> Result<(), String> {
    set_setting(conn, "catalog_meta", m)
}

fn row_to_user(r: &rusqlite::Row<'_>) -> rusqlite::Result<User> {
    let roles_json: String = r.get(5)?;
    let roles: Vec<String> = serde_json::from_str(&roles_json).unwrap_or_default();
    let is_superadmin = roles.iter().any(|x| x == "super-admin");
    Ok(User {
        id: r.get(0)?,
        email: r.get(1)?,
        display_name: r.get(2)?,
        avatar_url: r.get(3)?,
        sso_provider: r.get(4)?,
        roles,
        is_superadmin,
        created_at: r.get(6)?,
        last_login_at: r.get(7)?,
    })
}

pub fn load_user_by_id(conn: &Connection, id: i64) -> Result<Option<User>, String> {
    conn.query_row(
        "SELECT id, email, display_name, avatar_url, sso_provider, roles_json, created_at, last_login_at
         FROM users WHERE id = ?1",
        params![id],
        row_to_user,
    )
    .optional()
    .map_err(|e| e.to_string())
}

pub fn list_users(conn: &Connection) -> Result<Vec<User>, String> {
    let mut stmt = conn
        .prepare(
            "SELECT id, email, display_name, avatar_url, sso_provider, roles_json, created_at, last_login_at
             FROM users ORDER BY last_login_at DESC",
        )
        .map_err(|e| e.to_string())?;
    let rows = stmt
        .query_map([], row_to_user)
        .map_err(|e| e.to_string())?
        .filter_map(Result::ok)
        .collect();
    Ok(rows)
}

pub fn list_distributions(conn: &Connection, only_enabled: bool) -> Result<Vec<Distribution>, String> {
    let sql = format!(
        "SELECT id, slug, name, package, version_constraint, description, install_notes, php_min,
                latest_version, core_constraint, default_profile, source, enabled, updated_at
         FROM distributions {} ORDER BY (source = 'seed') DESC, name ASC",
        if only_enabled { "WHERE enabled = 1" } else { "" }
    );
    let mut stmt = conn.prepare(&sql).map_err(|e| e.to_string())?;
    let rows = stmt
        .query_map([], |r| {
            Ok(Distribution {
                id: r.get(0)?,
                slug: r.get(1)?,
                name: r.get(2)?,
                package: r.get(3)?,
                constraint: r.get(4)?,
                description: r.get(5)?,
                install_notes: r.get(6)?,
                php_min: r.get(7)?,
                latest_version: r.get(8)?,
                core_constraint: r.get(9)?,
                default_profile: r.get(10)?,
                source: r.get(11)?,
                enabled: r.get::<_, i64>(12)? != 0,
                updated_at: r.get(13)?,
            })
        })
        .map_err(|e| e.to_string())?
        .filter_map(Result::ok)
        .collect();
    Ok(rows)
}

pub const INSTANCE_COLUMNS: &str = "i.id, i.owner_id, COALESCE(u.email, ''), i.name, i.slug, i.url, i.status,
    i.coolify_service_uuid, i.plan_json, i.install_script, i.compose, i.admin_user, i.admin_password,
    i.expires_at, i.notes, i.last_error, i.created_at, i.updated_at";

pub fn row_to_instance(r: &rusqlite::Row<'_>) -> rusqlite::Result<Instance> {
    let plan_json: String = r.get(8)?;
    let plan: InstallPlan = serde_json::from_str(&plan_json).unwrap_or_default();
    Ok(Instance {
        id: r.get(0)?,
        owner_id: r.get(1)?,
        owner_email: r.get(2)?,
        name: r.get(3)?,
        slug: r.get(4)?,
        url: r.get(5)?,
        status: r.get(6)?,
        coolify_service_uuid: r.get(7)?,
        plan,
        install_script: r.get(9)?,
        compose: r.get(10)?,
        admin_user: r.get(11)?,
        admin_password: r.get(12)?,
        expires_at: r.get(13)?,
        notes: r.get(14)?,
        last_error: r.get(15)?,
        created_at: r.get(16)?,
        updated_at: r.get(17)?,
    })
}

pub fn load_instance(conn: &Connection, id: i64) -> Result<Option<Instance>, String> {
    conn.query_row(
        &format!(
            "SELECT {INSTANCE_COLUMNS} FROM instances i LEFT JOIN users u ON u.id = i.owner_id WHERE i.id = ?1"
        ),
        params![id],
        row_to_instance,
    )
    .optional()
    .map_err(|e| e.to_string())
}

pub fn load_instance_db_password(conn: &Connection, id: i64) -> String {
    conn.query_row(
        "SELECT db_password FROM instances WHERE id = ?1",
        params![id],
        |r| r.get(0),
    )
    .unwrap_or_default()
}
