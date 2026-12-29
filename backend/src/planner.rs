use axum::{extract::State, http::StatusCode, Json};
use base64::{engine::general_purpose::STANDARD, Engine as _};
use serde::Deserialize;
use serde_json::json;

use crate::{
    auth::{api_error, db_err, ApiResult, AuthUser},
    db::{list_distributions, load_catalog_meta, load_lab_settings, AppState},
    llm::{call_synced_llm, extract_json, json_str_vec},
    models::{CatalogMeta, Distribution, InstallPlan},
    sync::resolve_ecosystem_config,
};

/// Picks the best matching official `drupal:<tag>-apache` Docker image for the plan.
pub fn pick_docker_image(plan: &InstallPlan, meta: &CatalogMeta) -> String {
    let php_clean = plan
        .php_version
        .split_whitespace()
        .next()
        .unwrap_or("8.4")
        .trim();

    // Try matching a runtime from Docker Hub that matches PHP and (if core) major version
    let major = plan
        .composer_constraint
        .trim_start_matches('^')
        .trim_start_matches('~')
        .split('.')
        .next()
        .unwrap_or("");

    for r in &meta.runtimes {
        if r.image.contains(&format!("php{php_clean}-apache")) {
            if major.is_empty() || r.image.contains(&format!(":{major}-")) || r.image.contains(&format!(":{major}.")) {
                return r.image.clone();
            }
        }
    }
    for r in &meta.runtimes {
        if r.image.contains(&format!("php{php_clean}-apache")) {
            return r.image.clone();
        }
    }
    format!("drupal:php{php_clean}-apache")
}

fn sh_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', "'\\''"))
}

/// Generates the self-contained bash bootstrap script that runs inside the Drupal container.
pub fn build_install_script(
    plan: &InstallPlan,
    admin_user: &str,
    admin_pass: &str,
    db_pass: &str,
    public_url: &str,
) -> String {
    let pkg = if plan.composer_package.trim().is_empty() {
        "drupal/recommended-project".to_string()
    } else {
        plan.composer_package.trim().to_string()
    };
    let pkg_arg = if plan.composer_constraint.trim().is_empty() {
        pkg.clone()
    } else {
        format!("{pkg}:{}", plan.composer_constraint.trim())
    };
    let version = &plan.composer_constraint;
    let (create_flags, pin_core) = if pkg == "drupal/recommended-project"
        && version.starts_with(|c: char| c.is_ascii_digit())
        && version.split('.').count() == 3
        && version.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-'))
    {
        (" --no-install", format!("composer require --no-update --no-interaction {} {} {}",
            sh_quote(&format!("drupal/core-recommended:{version}")),
            sh_quote(&format!("drupal/core-composer-scaffold:{version}")),
            sh_quote(&format!("drupal/core-project-message:{version}"))))
    } else {
        ("", String::new())
    };
    let profile = if plan.profile.trim().is_empty() {
        "standard".to_string()
    } else {
        plan.profile.trim().to_string()
    };
    let site_name = if plan.site_name.trim().is_empty() {
        "Drupal Lab".to_string()
    } else {
        plan.site_name.trim().to_string()
    };
    let locale = if plan.locale.trim().is_empty() {
        "fr".to_string()
    } else {
        plan.locale.trim().to_string()
    };

    let db_wait = match plan.database.as_str() {
        "mariadb" => "for i in $(seq 1 40); do php -r 'exit(@fsockopen(\"db\",3306)?0:1);' && break; echo '[drupal-lab] En attente de MariaDB...'; sleep 2; done".to_string(),
        "postgres" => "for i in $(seq 1 40); do php -r 'exit(@fsockopen(\"db\",5432)?0:1);' && break; echo '[drupal-lab] En attente de PostgreSQL...'; sleep 2; done".to_string(),
        _ => "echo '[drupal-lab] Mode SQLite (aucun serveur DB externe)'".to_string(),
    };

    let db_url = match plan.database.as_str() {
        "mariadb" => format!("mysql://drupal:{db_pass}@db:3306/drupal"),
        "postgres" => format!("pgsql://drupal:{db_pass}@db:5432/drupal"),
        _ => "sqlite://localhost//var/www/drupal/.lab-db/drupal.sqlite?module=sqlite".to_string(),
    };

    let (db_directory, db_permissions) = match plan.database.as_str() {
        "mariadb" | "postgres" => ("", ""),
        _ => (
            r#"mkdir -p "$APP_DIR/.lab-db""#,
            r#"chown -R www-data:www-data "$APP_DIR/.lab-db""#,
        ),
    };

    let req_pkgs = plan
        .composer_require
        .iter()
        .map(|p| sh_quote(p))
        .collect::<Vec<_>>()
        .join(" ");
    let extra_require = if req_pkgs.is_empty() {
        String::new()
    } else {
        format!("echo '[drupal-lab] Installation des paquets Composer...'\ncomposer require {req_pkgs} --no-interaction\n")
    };

    let pre_cmds = plan
        .pre_commands
        .iter()
        .map(|c| format!("echo '[drupal-lab] pre: {}'\n{c}", c.replace('\'', "")))
        .collect::<Vec<_>>()
        .join("\n");

    let mod_list = plan
        .modules
        .iter()
        .map(|m| sh_quote(m))
        .collect::<Vec<_>>()
        .join(" ");
    let enable_mods = if mod_list.is_empty() {
        String::new()
    } else {
        format!("echo '[drupal-lab] Activation des modules...'\nvendor/bin/drush en {mod_list} -y\n")
    };

    let recipes_cmds = plan
        .recipes
        .iter()
        .map(|r| {
            format!(
                "echo '[drupal-lab] Application recipe {}'\nphp \"$WEBROOT/core/scripts/drupal\" recipe {}",
                r.replace('\'', ""),
                sh_quote(r)
            )
        })
        .collect::<Vec<_>>()
        .join("\n");

    let drush_cmds = plan
        .drush_commands
        .iter()
        .map(|c| {
            let clean = c.trim().strip_prefix("drush ").unwrap_or(c.trim());
            format!("echo '[drupal-lab] drush {clean}'\nvendor/bin/drush {clean}")
        })
        .collect::<Vec<_>>()
        .join("\n");

    format!(
        r#"#!/bin/bash
set -e
export COMPOSER_ALLOW_SUPERUSER=1
export COMPOSER_MEMORY_LIMIT=-1

APP_DIR="/var/www/drupal"
mkdir -p "$APP_DIR"

if [ ! -f "$APP_DIR/composer.json" ]; then
  echo {pkg_message}
  composer create-project {pkg_arg_q} "$APP_DIR" --no-interaction{create_flags}
fi

cd "$APP_DIR"
WEBROOT="web"
[ -d "$APP_DIR/docroot" ] && [ ! -d "$APP_DIR/web" ] && WEBROOT="docroot"

if [ ! -x "$APP_DIR/vendor/bin/drush" ]; then
  {pin_core}
  echo "[drupal-lab] Installation de Drush..."
  # Drush 15 replaced the drush executable used by this bootstrap.
  composer require 'drush/drush:<15' --no-interaction
fi

if [ ! -f "$APP_DIR/.lab-installed" ]; then
  {extra_require}
  {pre_cmds}
  {db_wait}
  {db_directory}
  echo {profile_message}
  vendor/bin/drush site:install {profile_q} \
    --db-url={db_url_q} \
    --site-name={site_name_q} \
    --account-name={admin_user_q} \
    --account-pass={admin_pass_q} \
    --locale={locale_q} \
    -y
  {enable_mods}
  {recipes_cmds}
  {drush_cmds}
  vendor/bin/drush cr || true
  touch "$APP_DIR/.lab-installed"
  echo "[drupal-lab] Installation terminée ! URL: {public_url}"
fi

mkdir -p "$APP_DIR/$WEBROOT/sites/default/files"
chown -R www-data:www-data "$APP_DIR/$WEBROOT/sites/default/files"
{db_permissions}
if [ -f "$APP_DIR/$WEBROOT/sites/default/settings.php" ]; then
  chown www-data:www-data "$APP_DIR/$WEBROOT/sites/default/settings.php"
fi

rm -rf /var/www/html
ln -s "$APP_DIR/$WEBROOT" /var/www/html
echo "ServerName localhost" > /etc/apache2/conf-available/servername.conf
a2enconf servername >/dev/null 2>&1 || true

exec apache2-foreground
"#,
        pkg_message = sh_quote(&format!("[drupal-lab] Création du projet Composer : {pkg_arg}")),
        pkg_arg_q = sh_quote(&pkg_arg),
        pin_core = pin_core,
        extra_require = extra_require,
        pre_cmds = pre_cmds,
        db_wait = db_wait,
        profile_message = sh_quote(&format!("[drupal-lab] Installation du site Drupal (profil: {profile})...")),
        profile_q = sh_quote(&profile),
        db_url_q = sh_quote(&db_url),
        site_name_q = sh_quote(&site_name),
        admin_user_q = sh_quote(admin_user),
        admin_pass_q = sh_quote(admin_pass),
        locale_q = sh_quote(&locale),
        enable_mods = enable_mods,
        recipes_cmds = recipes_cmds,
        drush_cmds = drush_cmds,
        public_url = public_url,
    )
}

/// Generates a Coolify-ready docker-compose.yml. The bootstrap script is base64-encoded
/// so Coolify never alters `$VAR` inside the bash script.
pub fn build_docker_compose(
    plan: &InstallPlan,
    meta: &CatalogMeta,
    install_script: &str,
    db_pass: &str,
) -> String {
    let image = pick_docker_image(plan, meta);
    let script_b64 = STANDARD.encode(install_script.as_bytes());

    let (depends, db_service, db_volume) = match plan.database.as_str() {
        "mariadb" => (
            "    depends_on:\n      - db\n",
            format!(
                r#"  db:
    image: mariadb:11
    restart: unless-stopped
    environment:
      - MARIADB_DATABASE=drupal
      - MARIADB_USER=drupal
      - MARIADB_PASSWORD={db_pass}
      - MARIADB_ROOT_PASSWORD={db_pass}
    volumes:
      - db_data:/var/lib/mysql
"#
            ),
            "  db_data:\n",
        ),
        "postgres" => (
            "    depends_on:\n      - db\n",
            format!(
                r#"  db:
    image: postgres:16-alpine
    restart: unless-stopped
    environment:
      - POSTGRES_DB=drupal
      - POSTGRES_USER=drupal
      - POSTGRES_PASSWORD={db_pass}
    volumes:
      - db_data:/var/lib/postgresql/data
"#
            ),
            "  db_data:\n",
        ),
        _ => ("", String::new(), ""),
    };

    format!(
        r#"services:
  drupal:
    image: {image}
    restart: unless-stopped
    expose:
      - "80"
    entrypoint: ["/bin/bash", "-c"]
    command: ["echo {script_b64} | base64 -d > /tmp/lab-init.sh && exec bash /tmp/lab-init.sh"]
    volumes:
      - drupal_data:/var/www/drupal
{depends}{db_service}volumes:
  drupal_data:
{db_volume}"#
    )
}

#[derive(Debug, Deserialize)]
pub struct ResolvePlanPayload {
    #[serde(default)]
    pub prompt: String,
    #[serde(default)]
    pub flavor: Option<String>,
    #[serde(default)]
    pub distribution_slug: Option<String>,
    #[serde(default)]
    pub core_major: Option<String>,
    #[serde(default)]
    pub core_version: Option<String>,
    #[serde(default)]
    pub php_version: Option<String>,
    #[serde(default)]
    pub database: Option<String>,
    #[serde(default)]
    pub site_name: Option<String>,
    #[serde(default)]
    pub locale: Option<String>,
}

fn deterministic_plan(p: &ResolvePlanPayload, meta: &CatalogMeta, dists: &[Distribution]) -> InstallPlan {
    let flavor = p.flavor.clone().unwrap_or_else(|| {
        if p.distribution_slug.as_deref().unwrap_or("").is_empty() {
            "core".to_string()
        } else {
            "distribution".to_string()
        }
    });

    if flavor == "distribution" {
        if let Some(slug) = p.distribution_slug.as_deref() {
            if let Some(d) = dists.iter().find(|x| x.slug == slug) {
                let php = p.php_version.clone().unwrap_or_else(|| {
                    if d.php_min.contains("8.4") {
                        "8.4".to_string()
                    } else if d.php_min.contains("8.5") {
                        "8.5".to_string()
                    } else {
                        "8.3".to_string()
                    }
                });
                return InstallPlan {
                    flavor: "distribution".to_string(),
                    distribution_slug: d.slug.clone(),
                    composer_package: d.package.clone(),
                    composer_constraint: d.constraint.clone(),
                    php_version: php,
                    database: p.database.clone().unwrap_or_else(|| "mariadb".to_string()),
                    profile: if d.default_profile.is_empty() {
                        "standard".to_string()
                    } else {
                        d.default_profile.clone()
                    },
                    site_name: p.site_name.clone().unwrap_or_else(|| d.name.clone()),
                    locale: p.locale.clone().unwrap_or_else(|| "fr".to_string()),
                    explanation: format!(
                        "Plan généré pour la distribution {} ({}). {}",
                        d.name, d.package, d.install_notes
                    ),
                    ..Default::default()
                };
            }
        }
    }

    let major = p.core_major.as_deref().unwrap_or("11");
    let branch = meta.branches.iter().find(|b| b.major == major);
    let constraint = p.core_version.clone().unwrap_or_else(|| format!("^{major}"));
    let php = p.php_version.clone().unwrap_or_else(|| {
        branch
            .map(|b| b.php_recommended.clone())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| match major {
                "12" => "8.5",
                "10" => "8.3",
                _ => "8.4",
            }.to_string())
    });

    InstallPlan {
        flavor: "core".to_string(),
        composer_package: "drupal/recommended-project".to_string(),
        composer_constraint: constraint.clone(),
        php_version: php,
        database: p.database.clone().unwrap_or_else(|| "mariadb".to_string()),
        profile: "standard".to_string(),
        site_name: p
            .site_name
            .clone()
            .unwrap_or_else(|| format!("Drupal {major} Lab")),
        locale: p.locale.clone().unwrap_or_else(|| "fr".to_string()),
        explanation: format!(
            "Installation standard via drupal/recommended-project:{constraint}."
        ),
        ..Default::default()
    }
}

pub async fn resolve_plan_handler(
    State(state): State<AppState>,
    auth: AuthUser,
    Json(p): Json<ResolvePlanPayload>,
) -> ApiResult<serde_json::Value> {
    let (meta, dists, members_ai) = {
        let conn = state.db.lock().map_err(db_err)?;
        (
            load_catalog_meta(&conn),
            list_distributions(&conn, true).map_err(db_err)?,
            load_lab_settings(&conn).members_can_use_ai,
        )
    };

    if let Some(version) = &p.core_version {
        let in_catalog = meta.releases.iter().any(|r| r.version == *version);
        let matches_branch = version.split('.').next() == p.core_major.as_deref();
        if !in_catalog || !matches_branch || p.flavor.as_deref() != Some("core") {
            return Err(api_error(StatusCode::BAD_REQUEST, "Version Drupal absente de la branche sélectionnée."));
        }
    }

    let mut plan = deterministic_plan(&p, &meta, &dists);
    let use_ai = auth.user.is_superadmin || members_ai;
    let guided_install = p.prompt.trim().is_empty() || p.core_version.is_some();

    if use_ai {
        let eco = resolve_ecosystem_config(&state, false).await;
        if eco.ai_config.enabled && guided_install {
            let sys = "Prépare le profil d’installation pour ce laboratoire Drupal. Respecte le paquet et la version sélectionnés. Pour Drupal Core, choisis uniquement standard ou minimal. Réponds en JSON avec profile et explanation. Pour une distribution, conserve son profil.";
            let user = json!({ "plan": plan, "demande": p.prompt }).to_string();
            let response = tokio::time::timeout(
                std::time::Duration::from_secs(20),
                call_synced_llm(&state.http_client, &eco.ai_config, sys, &user),
            )
            .await;
            match response {
                Ok(Ok(raw)) => {
                    if let Some(result) = extract_json(&raw) {
                        if plan.flavor == "core" {
                            if let Some(profile @ ("standard" | "minimal")) = result["profile"].as_str() {
                                plan.profile = profile.to_owned();
                            }
                        }
                        if let Some(explanation) = result["explanation"].as_str().filter(|s| !s.trim().is_empty()) {
                            plan.explanation = explanation.to_owned();
                            plan.ai_resolved = true;
                        }
                    }
                    if !plan.ai_resolved {
                        plan.warnings.push("Réponse IA inexploitable. Plan standard utilisé.".to_string());
                    }
                }
                _ => plan.warnings.push("Résolution IA indisponible. Plan standard utilisé.".to_string()),
            }
        } else if eco.ai_config.enabled {
            let sys = "Tu es un architecte Drupal & DevOps Docker. L'utilisateur décrit un environnement Drupal à déployer dans un conteneur `drupal:<tag>-apache` sur Coolify. Tu résous EXACTEMENT la façon de l'installer (paquet Composer, contrainte de version, PHP, DB, profil, modules contrib Composer, recipes, pré-commandes et commandes Drush) en tenant compte des versions et distributions du catalogue. Réponds UNIQUEMENT en JSON valide.";
            let catalog_ctx = json!({
                "branches": meta.branches,
                "runtimes": meta.runtimes,
                "distributions": dists.iter().map(|d| json!({
                    "slug": d.slug, "name": d.name, "package": d.package,
                    "latest_version": d.latest_version, "php_min": d.php_min,
                    "default_profile": d.default_profile, "install_notes": d.install_notes
                })).collect::<Vec<_>>(),
            });
            let user = format!(
                "Demande utilisateur : {}\nPréférences UI : {}\nCatalogue live :\n{}\n\n\
                Réponds avec un JSON exact :\n\
                {{\n\
                  \"flavor\": \"core\" | \"distribution\",\n\
                  \"distribution_slug\": \"... ou vide\",\n\
                  \"composer_package\": \"drupal/recommended-project ou vendor/project\",\n\
                  \"composer_constraint\": \"^11 ou ^12 ou vide pour dernière\",\n\
                  \"php_version\": \"8.3\" | \"8.4\" | \"8.5\",\n\
                  \"database\": \"mariadb\" | \"postgres\" | \"sqlite\",\n\
                  \"profile\": \"standard\" | \"minimal\" | \"drupal_cms_installer\" | \"...\",\n\
                  \"site_name\": \"...\",\n\
                  \"locale\": \"fr\" | \"en\",\n\
                  \"composer_require\": [\"drupal/webform\", \"drupal/gin\"],\n\
                  \"modules\": [\"webform\", \"gin\"],\n\
                  \"recipes\": [\"recipes/...\"],\n\
                  \"pre_commands\": [],\n\
                  \"drush_commands\": [\"config:set system.theme admin gin -y\"],\n\
                  \"warnings\": [\"Point d'attention éventuel\"],\n\
                  \"explanation\": \"Explication claire en français de la stratégie d'installation choisie\"\n\
                }}",
                p.prompt.trim(),
                serde_json::to_string(&plan).unwrap_or_default(),
                serde_json::to_string(&catalog_ctx).unwrap_or_default(),
            );

            match call_synced_llm(&state.http_client, &eco.ai_config, sys, &user).await {
                Ok(raw) => {
                    if let Some(v) = extract_json(&raw) {
                        if let Some(s) = v["flavor"].as_str() {
                            plan.flavor = s.to_string();
                        }
                        if let Some(s) = v["distribution_slug"].as_str() {
                            plan.distribution_slug = s.to_string();
                        }
                        if let Some(s) = v["composer_package"].as_str().filter(|x| !x.is_empty()) {
                            plan.composer_package = s.to_string();
                        }
                        if let Some(s) = v["composer_constraint"].as_str() {
                            plan.composer_constraint = s.to_string();
                        }
                        if let Some(s) = v["php_version"].as_str().filter(|x| !x.is_empty()) {
                            plan.php_version = s.to_string();
                        }
                        if let Some(s) = v["database"].as_str().filter(|x| matches!(*x, "mariadb" | "postgres" | "sqlite")) {
                            plan.database = s.to_string();
                        }
                        if let Some(s) = v["profile"].as_str().filter(|x| !x.is_empty()) {
                            plan.profile = s.to_string();
                        }
                        if let Some(s) = v["site_name"].as_str().filter(|x| !x.is_empty()) {
                            plan.site_name = s.to_string();
                        }
                        if let Some(s) = v["locale"].as_str().filter(|x| !x.is_empty()) {
                            plan.locale = s.to_string();
                        }
                        plan.composer_require = json_str_vec(&v["composer_require"]);
                        plan.modules = json_str_vec(&v["modules"]);
                        plan.recipes = json_str_vec(&v["recipes"]);
                        plan.pre_commands = json_str_vec(&v["pre_commands"]);
                        plan.drush_commands = json_str_vec(&v["drush_commands"]);
                        plan.warnings = json_str_vec(&v["warnings"]);
                        if let Some(s) = v["explanation"].as_str().filter(|x| !x.is_empty()) {
                            plan.explanation = s.to_string();
                        }
                        plan.ai_resolved = true;
                    }
                }
                Err(e) => {
                    plan.warnings.push(format!("Résolution IA indisponible ({e}) — plan standard utilisé."));
                }
            }
        } else {
            plan.warnings.push("LLM désactivé dans le Backoffice oussamma.tn — plan standard utilisé.".to_string());
        }
    }

    let script = build_install_script(&plan, "admin", "<auto>", "<auto>", "https://exemple.lab.oussamma.tn");
    let compose = build_docker_compose(&plan, &meta, &script, "<auto>");
    let image = pick_docker_image(&plan, &meta);

    Ok(Json(json!({
        "plan": plan,
        "image": image,
        "install_script": script,
        "compose": compose,
    })))
}
