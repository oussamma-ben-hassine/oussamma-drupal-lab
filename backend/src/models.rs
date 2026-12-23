use serde::{Deserialize, Serialize};

// =============================================================================
// Theme & AI config synced from oussamma.tn
// =============================================================================

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DesignConfig {
    #[serde(default = "default_theme", alias = "theme")]
    pub active_theme: String,
    #[serde(default = "default_accent")]
    pub custom_accent: String,
    #[serde(default = "default_font_pairing", alias = "font_pairing")]
    pub font_style: String,
}

fn default_theme() -> String {
    "obsidian-brass".to_string()
}
fn default_accent() -> String {
    "#d98a36".to_string()
}
fn default_font_pairing() -> String {
    "editorial".to_string()
}

impl Default for DesignConfig {
    fn default() -> Self {
        Self {
            active_theme: default_theme(),
            custom_accent: default_accent(),
            font_style: default_font_pairing(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AiConfig {
    #[serde(default)]
    pub enabled: bool,
    #[serde(default = "default_ai_provider")]
    pub provider: String,
    #[serde(default = "default_ai_model")]
    pub model: String,
    #[serde(default)]
    pub api_key: String,
    #[serde(default)]
    pub endpoint_url: String,
    #[serde(default = "default_temp")]
    pub temperature: f32,
    #[serde(default)]
    pub system_prompt: String,
}

fn default_ai_provider() -> String {
    "openai".to_string()
}
fn default_ai_model() -> String {
    "gpt-4o-mini".to_string()
}
fn default_temp() -> f32 {
    0.2
}

impl Default for AiConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            provider: default_ai_provider(),
            model: default_ai_model(),
            api_key: String::new(),
            endpoint_url: String::new(),
            temperature: default_temp(),
            system_prompt: String::new(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct SyncedEcosystemConfig {
    pub connected: bool,
    pub source: String,
    pub synced_at: Option<String>,
    pub superadmin_email: String,
    pub design: DesignConfig,
    pub ai_config: AiConfig,
}

// =============================================================================
// Auth & SSO
// =============================================================================

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct User {
    pub id: i64,
    pub email: String,
    pub display_name: String,
    pub avatar_url: String,
    pub sso_provider: String,
    pub roles: Vec<String>,
    pub is_superadmin: bool,
    pub created_at: String,
    pub last_login_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SsoProvider {
    pub id: i64,
    pub slug: String,
    pub name: String,
    pub issuer_url: String,
    pub authorize_url: String,
    pub token_url: String,
    pub userinfo_url: String,
    pub client_id: String,
    pub client_secret: String,
    pub scopes: String,
    pub is_active: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PublicSsoProvider {
    pub slug: String,
    pub name: String,
    pub configured: bool,
}

// =============================================================================
// Super-Admin Lab settings
// =============================================================================

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LabSettings {
    #[serde(default = "default_coolify_url")]
    pub coolify_url: String,
    /// AES-GCM encrypted Coolify API token (never sent to the browser).
    #[serde(default, skip_serializing)]
    pub coolify_token_enc: String,
    #[serde(default)]
    pub coolify_server_uuid: String,
    #[serde(default)]
    pub coolify_project_uuid: String,
    #[serde(default = "default_env_name")]
    pub coolify_environment_name: String,
    #[serde(default)]
    pub coolify_destination_uuid: String,
    #[serde(default = "default_base_domain")]
    pub base_domain: String,
    #[serde(default = "default_ttl")]
    pub default_ttl_hours: i64,
    #[serde(default = "default_max_ttl")]
    pub max_ttl_hours: i64,
    #[serde(default = "default_max_per_user")]
    pub max_instances_per_user: i64,
    #[serde(default = "default_max_total")]
    pub max_instances_total: i64,
    #[serde(default = "default_true")]
    pub members_can_create: bool,
    #[serde(default = "default_true")]
    pub members_can_use_ai: bool,
    #[serde(default = "default_true")]
    pub catalog_auto_refresh: bool,
    #[serde(default = "default_catalog_hours")]
    pub catalog_refresh_hours: i64,
    #[serde(default = "default_true")]
    pub catalog_ai_enrich: bool,
    #[serde(default)]
    pub sync_client_id: String,
    #[serde(default, skip_serializing)]
    pub sync_client_secret: String,
}

fn default_coolify_url() -> String {
    std::env::var("COOLIFY_URL").unwrap_or_else(|_| "https://coolify.oussamma.tn".to_string())
}
fn default_env_name() -> String {
    "production".to_string()
}
fn default_base_domain() -> String {
    std::env::var("LAB_BASE_DOMAIN").unwrap_or_else(|_| "lab.oussamma.tn".to_string())
}
fn default_ttl() -> i64 {
    48
}
fn default_max_ttl() -> i64 {
    24 * 14
}
fn default_max_per_user() -> i64 {
    3
}
fn default_max_total() -> i64 {
    12
}
fn default_true() -> bool {
    true
}
fn default_catalog_hours() -> i64 {
    24
}

impl Default for LabSettings {
    fn default() -> Self {
        serde_json::from_str("{}").expect("default LabSettings")
    }
}

// =============================================================================
// Catalog : versions, distributions, PHP runtimes
// =============================================================================

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct CoreBranch {
    pub major: String,
    pub latest: String,
    pub php_min: String,
    pub php_recommended: String,
    pub supported: bool,
    #[serde(default)]
    pub released_at: String,
    #[serde(default)]
    pub notes: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct CoreRelease {
    pub version: String,
    pub date: String,
    pub security: bool,
    #[serde(default)]
    pub release_url: String,
    #[serde(default)]
    pub ai_summary: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct Distribution {
    pub id: i64,
    pub slug: String,
    pub name: String,
    pub package: String,
    pub constraint: String,
    pub description: String,
    pub install_notes: String,
    pub php_min: String,
    pub latest_version: String,
    pub core_constraint: String,
    pub default_profile: String,
    pub source: String,
    pub enabled: bool,
    pub updated_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct PhpRuntime {
    pub php: String,
    pub image: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct CatalogMeta {
    #[serde(default)]
    pub branches: Vec<CoreBranch>,
    #[serde(default)]
    pub releases: Vec<CoreRelease>,
    #[serde(default)]
    pub runtimes: Vec<PhpRuntime>,
    #[serde(default)]
    pub ai_overview: String,
    #[serde(default)]
    pub updated_at: Option<String>,
    #[serde(default)]
    pub last_report: Vec<String>,
}

// =============================================================================
// Install plan & instances
// =============================================================================

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct InstallPlan {
    /// "core" | "distribution"
    #[serde(default = "default_flavor")]
    pub flavor: String,
    #[serde(default)]
    pub distribution_slug: String,
    #[serde(default = "default_package")]
    pub composer_package: String,
    #[serde(default)]
    pub composer_constraint: String,
    #[serde(default = "default_php")]
    pub php_version: String,
    /// "mariadb" | "postgres" | "sqlite"
    #[serde(default = "default_db")]
    pub database: String,
    #[serde(default = "default_profile")]
    pub profile: String,
    #[serde(default)]
    pub site_name: String,
    #[serde(default = "default_locale")]
    pub locale: String,
    #[serde(default)]
    pub composer_require: Vec<String>,
    #[serde(default)]
    pub modules: Vec<String>,
    #[serde(default)]
    pub recipes: Vec<String>,
    #[serde(default)]
    pub pre_commands: Vec<String>,
    #[serde(default)]
    pub drush_commands: Vec<String>,
    #[serde(default)]
    pub warnings: Vec<String>,
    #[serde(default)]
    pub explanation: String,
    #[serde(default)]
    pub ai_resolved: bool,
}

fn default_flavor() -> String {
    "core".to_string()
}
fn default_package() -> String {
    "drupal/recommended-project".to_string()
}
fn default_php() -> String {
    "8.4".to_string()
}
fn default_db() -> String {
    "mariadb".to_string()
}
fn default_profile() -> String {
    "standard".to_string()
}
fn default_locale() -> String {
    "fr".to_string()
}

impl Default for InstallPlan {
    fn default() -> Self {
        serde_json::from_str("{}").expect("default InstallPlan")
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Instance {
    pub id: i64,
    pub owner_id: i64,
    pub owner_email: String,
    pub name: String,
    pub slug: String,
    pub url: String,
    pub status: String,
    pub coolify_service_uuid: String,
    pub plan: InstallPlan,
    pub install_script: String,
    pub compose: String,
    pub admin_user: String,
    pub admin_password: String,
    pub expires_at: Option<String>,
    pub notes: String,
    pub last_error: String,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CommandRun {
    pub id: i64,
    pub instance_id: i64,
    pub command: String,
    pub status: String,
    pub output: String,
    pub created_at: String,
}
