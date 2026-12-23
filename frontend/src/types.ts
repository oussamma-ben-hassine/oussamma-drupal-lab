export interface DesignConfig {
  active_theme: string;
  custom_accent: string;
  font_style: string;
}

export interface PublicSsoProvider {
  slug: string;
  name: string;
  configured: boolean;
}

export interface BootstrapResponse {
  app_name: string;
  oussamma_base_url: string;
  design: DesignConfig;
  sso_providers: PublicSsoProvider[];
  allow_dev_sandbox: boolean;
  base_domain: string;
}

export interface User {
  id: number;
  email: string;
  display_name: string;
  avatar_url: string;
  sso_provider: string;
  roles: string[];
  is_superadmin: boolean;
  created_at: string;
  last_login_at: string;
}

export interface AiStatus {
  available: boolean;
  allowed: boolean;
  provider: string;
  model: string;
}

export interface CoreBranch {
  major: string;
  latest: string;
  php_min: string;
  php_recommended: string;
  supported: boolean;
  released_at: string;
  notes: string;
}

export interface CoreRelease {
  version: string;
  date: string;
  security: boolean;
  release_url: string;
  ai_summary: string;
}

export interface Distribution {
  id: number;
  slug: string;
  name: string;
  package: string;
  constraint: string;
  description: string;
  install_notes: string;
  php_min: string;
  latest_version: string;
  core_constraint: string;
  default_profile: string;
  source: string;
  enabled: boolean;
  updated_at: string;
}

export interface PhpRuntime {
  php: string;
  image: string;
}

export interface CatalogResponse {
  branches: CoreBranch[];
  releases: CoreRelease[];
  runtimes: PhpRuntime[];
  ai_overview: string;
  updated_at: string | null;
  last_report: string[];
  distributions: Distribution[];
}

export interface InstallPlan {
  flavor: string;
  distribution_slug: string;
  composer_package: string;
  composer_constraint: string;
  php_version: string;
  database: 'mariadb' | 'postgres' | 'sqlite' | string;
  profile: string;
  site_name: string;
  locale: string;
  composer_require: string[];
  modules: string[];
  recipes: string[];
  pre_commands: string[];
  drush_commands: string[];
  warnings: string[];
  explanation: string;
  ai_resolved: boolean;
}

export interface ResolvedPlanResponse {
  plan: InstallPlan;
  image: string;
  install_script: string;
  compose: string;
}

export interface Instance {
  id: number;
  owner_id: number;
  owner_email: string;
  name: string;
  slug: string;
  url: string;
  status: string;
  coolify_service_uuid: string;
  plan: InstallPlan;
  install_script: string;
  compose: string;
  admin_user: string;
  admin_password: string;
  expires_at: string | null;
  notes: string;
  last_error: string;
  created_at: string;
  updated_at: string;
}

export interface InstanceProgress {
  status: string;
  percent: number;
  stage: string;
  ready: boolean;
  logs_tail: string;
}

export interface CommandRun {
  id: number;
  instance_id: number;
  command: string;
  status: string;
  output: string;
  created_at: string;
}

export interface AssistantMessage {
  id: number;
  role: 'user' | 'assistant' | string;
  content: string;
  instance_id: number | null;
  created_at: string;
}

export interface SuggestedCommand {
  label: string;
  command: string;
  description: string;
}

export interface CheatsheetCategory {
  title: string;
  items: SuggestedCommand[];
}

export interface LabSettings {
  coolify_url: string;
  coolify_token_configured: boolean;
  coolify_server_uuid: string;
  coolify_project_uuid: string;
  coolify_environment_name: string;
  coolify_destination_uuid: string;
  base_domain: string;
  default_ttl_hours: number;
  max_ttl_hours: number;
  max_instances_per_user: number;
  max_instances_total: number;
  members_can_create: boolean;
  members_can_use_ai: boolean;
  catalog_auto_refresh: boolean;
  catalog_refresh_hours: number;
  catalog_ai_enrich: boolean;
}

export interface EcosystemStatus {
  connected: boolean;
  source: string;
  synced_at: string | null;
  oussamma_base_url: string;
  oidc_configured: boolean;
  oidc_client_id: string;
  sync_client_id: string;
  sync_client_configured: boolean;
  redirect_uri: string;
  design: DesignConfig;
  ai: {
    enabled: boolean;
    provider: string;
    model: string;
    has_key: boolean;
  };
}
