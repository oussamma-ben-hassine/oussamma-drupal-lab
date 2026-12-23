use std::collections::{BTreeMap, BTreeSet};

use axum::{
    extract::{Path, State},
    http::StatusCode,
    Json,
};
use chrono::Utc;
use regex::Regex;
use rusqlite::params;
use serde::Deserialize;
use serde_json::json;
use tracing::{info, warn};

use crate::{
    auth::{api_error, db_err, ApiResult, AuthUser, SuperAdmin},
    db::{list_distributions, load_catalog_meta, save_catalog_meta, AppState},
    llm::{call_synced_llm, extract_json},
    models::{CatalogMeta, CoreBranch, CoreRelease, Distribution, PhpRuntime},
    sync::resolve_ecosystem_config,
};

fn default_branches() -> Vec<CoreBranch> {
    vec![
        CoreBranch {
            major: "12".to_string(),
            latest: "12.0".to_string(),
            php_min: "8.5".to_string(),
            php_recommended: "8.5".to_string(),
            supported: true,
            released_at: String::new(),
            notes: "Branche la plus récente (PHP 8.5). Idéale pour la veille core.".to_string(),
        },
        CoreBranch {
            major: "11".to_string(),
            latest: "11.5".to_string(),
            php_min: "8.3".to_string(),
            php_recommended: "8.4".to_string(),
            supported: true,
            released_at: String::new(),
            notes: "Branche stable principale avec Recipes & Single Directory Components.".to_string(),
        },
        CoreBranch {
            major: "10".to_string(),
            latest: "10.6".to_string(),
            php_min: "8.1".to_string(),
            php_recommended: "8.3".to_string(),
            supported: true,
            released_at: String::new(),
            notes: "Branche LTS de transition pour modules contrib anciens.".to_string(),
        },
    ]
}

fn default_runtimes() -> Vec<PhpRuntime> {
    vec![
        PhpRuntime { php: "8.5".to_string(), image: "drupal:12-php8.5-apache".to_string() },
        PhpRuntime { php: "8.4".to_string(), image: "drupal:11-php8.4-apache".to_string() },
        PhpRuntime { php: "8.3".to_string(), image: "drupal:10-php8.3-apache".to_string() },
    ]
}

fn xml_tag(block: &str, tag: &str) -> String {
    let open = format!("<{tag}>");
    let close = format!("</{tag}>");
    if let Some(s) = block.find(&open) {
        let rest = &block[s + open.len()..];
        if let Some(e) = rest.find(&close) {
            return rest[..e].trim().to_string();
        }
    }
    String::new()
}

fn parse_release_history_xml(xml: &str) -> (Vec<CoreRelease>, BTreeMap<String, (String, String)>) {
    let re = Regex::new(r"(?s)<release>(.*?)</release>").expect("valid regex");
    let mut releases = Vec::new();
    let mut latest_by_major: BTreeMap<String, (String, String)> = BTreeMap::new();

    for cap in re.captures_iter(xml) {
        let block = &cap[1];
        let version = xml_tag(block, "version");
        if version.is_empty() {
            continue;
        }
        let status = xml_tag(block, "status");
        if !status.is_empty() && status != "published" {
            continue;
        }
        let date_ts: i64 = xml_tag(block, "date").parse().unwrap_or(0);
        let date = chrono::DateTime::from_timestamp(date_ts, 0)
            .map(|d| d.format("%Y-%m-%d").to_string())
            .unwrap_or_default();
        let release_url = xml_tag(block, "release_link");
        let security = block.contains("Security update");

        let is_prerelease = version.contains('-');
        if !is_prerelease {
            if let Some(major) = version.split('.').next() {
                latest_by_major
                    .entry(major.to_string())
                    .or_insert_with(|| (version.clone(), date.clone()));
            }
        }
        if releases.len() < 15 {
            releases.push(CoreRelease {
                version,
                date,
                security,
                release_url,
                ai_summary: String::new(),
            });
        }
    }
    (releases, latest_by_major)
}

async fn fetch_docker_hub_runtimes(client: &reqwest::Client) -> Vec<PhpRuntime> {
    let mut tags: Vec<String> = Vec::new();
    for page in 1..=2 {
        let url = format!(
            "https://hub.docker.com/v2/repositories/library/drupal/tags?page_size=100&page={page}&ordering=last_updated"
        );
        if let Ok(resp) = client.get(&url).timeout(std::time::Duration::from_secs(10)).send().await {
            if let Ok(val) = resp.json::<serde_json::Value>().await {
                if let Some(arr) = val["results"].as_array() {
                    for it in arr {
                        if let Some(name) = it["name"].as_str() {
                            tags.push(name.to_string());
                        }
                    }
                }
            }
        }
    }

    // Match tags like "11-php8.4-apache", "12-php8.5-apache", "11.5-php8.4-apache"
    let re = Regex::new(r"^(\d+(?:\.\d+)?)-php(\d+\.\d+)-apache$").expect("regex");
    let mut by_key: BTreeMap<String, String> = BTreeMap::new();
    let mut php_versions: BTreeSet<String> = BTreeSet::new();

    for t in &tags {
        if let Some(cap) = re.captures(t) {
            let drupal_ver = &cap[1];
            let php = &cap[2];
            php_versions.insert(php.to_string());
            by_key.insert(format!("{drupal_ver}:{php}"), format!("drupal:{t}"));
        }
    }

    if php_versions.is_empty() {
        return default_runtimes();
    }

    let mut out = Vec::new();
    for (k, image) in by_key {
        let parts: Vec<&str> = k.split(':').collect();
        if parts.len() == 2 && !parts[0].contains('.') {
            out.push(PhpRuntime {
                php: format!("{} (Drupal {})", parts[1], parts[0]),
                image,
            });
        }
    }
    if out.is_empty() {
        default_runtimes()
    } else {
        out.reverse();
        out
    }
}

async fn fetch_packagist_info(
    client: &reqwest::Client,
    package: &str,
) -> Option<(String, String, String)> {
    let url = format!("https://repo.packagist.org/p2/{package}.json");
    let resp = client
        .get(&url)
        .timeout(std::time::Duration::from_secs(10))
        .send()
        .await
        .ok()?;
    if !resp.status().is_success() {
        return None;
    }
    let val: serde_json::Value = resp.json().await.ok()?;
    let releases = val["packages"][package].as_array()?;
    let chosen = releases
        .iter()
        .find(|r| {
            let v = r["version"].as_str().unwrap_or("");
            !v.contains("dev") && !v.contains("alpha") && !v.contains("beta") && !v.contains("RC")
        })
        .or_else(|| releases.first())?;

    let version = chosen["version"].as_str().unwrap_or("").to_string();
    let php_req = chosen["require"]["php"].as_str().unwrap_or("").to_string();
    let core_req = chosen["require"]["drupal/core"]
        .as_str()
        .or_else(|| chosen["require"]["drupal/core-recommended"].as_str())
        .unwrap_or("")
        .to_string();
    Some((version, php_req, core_req))
}

/// Refreshes Drupal core versions, Docker tags, Packagist distributions, and enriches with AI.
pub async fn refresh_catalog_internal(state: &AppState, run_ai: bool) -> Result<CatalogMeta, String> {
    let _lock = state.catalog_busy.lock().await;
    let mut report: Vec<String> = Vec::new();
    let prev_meta = state
        .db
        .lock()
        .map(|c| load_catalog_meta(&c))
        .unwrap_or_default();

    // 1. Drupal.org release history
    let mut releases = prev_meta.releases.clone();
    let mut branches = if prev_meta.branches.is_empty() {
        default_branches()
    } else {
        prev_meta.branches.clone()
    };

    match state
        .http_client
        .get("https://updates.drupal.org/release-history/drupal/current")
        .timeout(std::time::Duration::from_secs(15))
        .send()
        .await
    {
        Ok(resp) if resp.status().is_success() => {
            if let Ok(xml) = resp.text().await {
                let (parsed_rel, by_major) = parse_release_history_xml(&xml);
                if !parsed_rel.is_empty() {
                    // Preserve existing AI summaries for identical versions
                    let old_summaries: BTreeMap<String, String> = prev_meta
                        .releases
                        .into_iter()
                        .filter(|r| !r.ai_summary.is_empty())
                        .map(|r| (r.version, r.ai_summary))
                        .collect();
                    releases = parsed_rel
                        .into_iter()
                        .map(|mut r| {
                            if let Some(s) = old_summaries.get(&r.version) {
                                r.ai_summary = s.clone();
                            }
                            r
                        })
                        .collect();
                    report.push(format!("drupal.org : {} releases récupérées", releases.len()));
                }
                for (major, (ver, dt)) in by_major {
                    if let Some(b) = branches.iter_mut().find(|x| x.major == major) {
                        b.latest = ver;
                        b.released_at = dt;
                    } else if major.parse::<u32>().unwrap_or(0) >= 10 {
                        branches.push(CoreBranch {
                            major: major.clone(),
                            latest: ver,
                            php_min: "8.3".to_string(),
                            php_recommended: "8.4".to_string(),
                            supported: true,
                            released_at: dt,
                            notes: String::new(),
                        });
                    }
                }
            }
        }
        Ok(r) => report.push(format!("drupal.org HTTP {}", r.status())),
        Err(e) => report.push(format!("drupal.org erreur: {e}")),
    }

    // 2. Packagist drupal/core-recommended (often ahead of XML for latest minor/major)
    if let Some((core_ver, php_req, _)) =
        fetch_packagist_info(&state.http_client, "drupal/core-recommended").await
    {
        report.push(format!("Packagist core-recommended : {core_ver} (PHP {php_req})"));
        if let Some(major) = core_ver.split('.').next() {
            if let Some(b) = branches.iter_mut().find(|x| x.major == major) {
                b.latest = core_ver.clone();
            } else if major.parse::<u32>().unwrap_or(0) >= 10 {
                branches.insert(
                    0,
                    CoreBranch {
                        major: major.to_string(),
                        latest: core_ver,
                        php_min: "8.4".to_string(),
                        php_recommended: "8.5".to_string(),
                        supported: true,
                        released_at: Utc::now().format("%Y-%m-%d").to_string(),
                        notes: String::new(),
                    },
                );
            }
        }
    }

    branches.sort_by(|a, b| {
        b.major
            .parse::<u32>()
            .unwrap_or(0)
            .cmp(&a.major.parse::<u32>().unwrap_or(0))
    });

    // 3. Docker Hub tags
    let runtimes = fetch_docker_hub_runtimes(&state.http_client).await;
    report.push(format!("Docker Hub : {} runtimes PHP/Apache détectés", runtimes.len()));

    // 4. Packagist for every distribution in DB
    let dists = state
        .db
        .lock()
        .map(|c| list_distributions(&c, false).unwrap_or_default())
        .unwrap_or_default();
    let now = Utc::now().to_rfc3339();
    for d in &dists {
        if let Some((ver, php_req, core_req)) = fetch_packagist_info(&state.http_client, &d.package).await {
            if let Ok(conn) = state.db.lock() {
                let _ = conn.execute(
                    "UPDATE distributions SET latest_version = ?1, php_min = CASE WHEN ?2 != '' THEN ?2 ELSE php_min END, core_constraint = ?3, updated_at = ?4 WHERE id = ?5",
                    params![ver, php_req, core_req, now, d.id],
                );
            }
            report.push(format!("Distribution {} : {}", d.name, ver));
        }
    }

    let mut meta = CatalogMeta {
        branches,
        releases,
        runtimes,
        ai_overview: prev_meta.ai_overview,
        updated_at: Some(Utc::now().to_rfc3339()),
        last_report: report,
    };

    // 5. AI Enrichment using synced LLM from oussamma.tn Backoffice
    if run_ai {
        let eco = resolve_ecosystem_config(state, false).await;
        if eco.ai_config.enabled {
            let current_dists = state
                .db
                .lock()
                .map(|c| list_distributions(&c, false).unwrap_or_default())
                .unwrap_or_default();
            match enrich_with_ai(&state.http_client, &eco.ai_config, &mut meta, &current_dists).await {
                Ok(ai_notes) => {
                    for (slug, desc, notes, profile, php_min) in ai_notes.distribution_updates {
                        if let Ok(conn) = state.db.lock() {
                            let _ = conn.execute(
                                "UPDATE distributions SET
                                    description = CASE WHEN ?1 != '' THEN ?1 ELSE description END,
                                    install_notes = CASE WHEN ?2 != '' THEN ?2 ELSE install_notes END,
                                    default_profile = CASE WHEN ?3 != '' THEN ?3 ELSE default_profile END,
                                    php_min = CASE WHEN ?4 != '' THEN ?4 ELSE php_min END,
                                    updated_at = ?5
                                 WHERE slug = ?6",
                                params![desc, notes, profile, php_min, Utc::now().to_rfc3339(), slug],
                            );
                        }
                    }
                    for nd in ai_notes.suggested_distributions {
                        if nd.slug.is_empty() || nd.package.is_empty() || nd.name.is_empty() {
                            continue;
                        }
                        if let Ok(conn) = state.db.lock() {
                            let _ = conn.execute(
                                "INSERT OR IGNORE INTO distributions
                                 (slug, name, package, description, install_notes, php_min, default_profile, source, enabled, updated_at)
                                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, 'ai', 1, ?8)",
                                params![
                                    nd.slug,
                                    nd.name,
                                    nd.package,
                                    nd.description,
                                    nd.install_notes,
                                    nd.php_min,
                                    nd.default_profile,
                                    Utc::now().to_rfc3339()
                                ],
                            );
                        }
                    }
                    meta.last_report.push("IA oussamma.tn : catalogue & notes d'installation mis à jour".to_string());
                }
                Err(e) => {
                    warn!("AI catalog enrichment failed: {e}");
                    meta.last_report.push(format!("IA enrichissement ignoré: {e}"));
                }
            }
        } else {
            meta.last_report.push("IA non activée dans le Backoffice oussamma.tn".to_string());
        }
    }

    if let Ok(conn) = state.db.lock() {
        save_catalog_meta(&conn, &meta)?;
    }
    info!("Drupal catalog refreshed: {:?}", meta.last_report);
    Ok(meta)
}

struct AiCatalogOutput {
    distribution_updates: Vec<(String, String, String, String, String)>,
    suggested_distributions: Vec<SuggestedDist>,
}

#[derive(Deserialize, Default)]
struct SuggestedDist {
    #[serde(default)]
    slug: String,
    #[serde(default)]
    name: String,
    #[serde(default)]
    package: String,
    #[serde(default)]
    description: String,
    #[serde(default)]
    install_notes: String,
    #[serde(default)]
    php_min: String,
    #[serde(default)]
    default_profile: String,
}

async fn enrich_with_ai(
    client: &reqwest::Client,
    ai_cfg: &crate::models::AiConfig,
    meta: &mut CatalogMeta,
    dists: &[Distribution],
) -> Result<AiCatalogOutput, String> {
    let sys = "Tu es un expert Drupal & DevOps Docker. Tu mets à jour un catalogue de versions et distributions Drupal pour un laboratoire de veille technique. Réponds UNIQUEMENT en JSON valide (sans texte autour).";
    let snapshot = json!({
        "branches": meta.branches,
        "latest_releases": meta.releases.iter().take(6).collect::<Vec<_>>(),
        "docker_runtimes": meta.runtimes,
        "distributions": dists.iter().map(|d| json!({
            "slug": d.slug,
            "name": d.name,
            "package": d.package,
            "latest_version": d.latest_version,
            "php_min": d.php_min,
            "core_constraint": d.core_constraint,
            "default_profile": d.default_profile,
        })).collect::<Vec<_>>(),
    });

    let user = format!(
        "À partir de ces données live (drupal.org, Packagist, Docker Hub), produis un JSON avec cette structure exacte :\n\
        {{\n\
          \"ai_overview\": \"Résumé concis en français (3-4 phrases) : branche recommandée aujourd'hui, nouveautés récentes, vigilance sécurité/PHP.\",\n\
          \"branches\": [{{ \"major\": \"11\", \"php_min\": \"8.3\", \"php_recommended\": \"8.4\", \"supported\": true, \"notes\": \"...\" }}],\n\
          \"release_summaries\": {{ \"11.5.0\": \"Résumé court en français\" }},\n\
          \"distribution_updates\": [{{ \"slug\": \"drupal-cms\", \"description\": \"...\", \"install_notes\": \"Conseils concrets Composer/Drush/mémoire/PHP\", \"default_profile\": \"drupal_cms_installer\", \"php_min\": \"8.3\" }}],\n\
          \"suggested_distributions\": [{{ \"slug\": \"...\", \"name\": \"...\", \"package\": \"vendor/project\", \"description\": \"...\", \"install_notes\": \"...\", \"php_min\": \"8.3\", \"default_profile\": \"standard\" }}]\n\
        }}\n\
        Ne propose dans suggested_distributions que de vraies distributions/templates Composer connus sur Packagist absents de la liste (max 2, ou tableau vide).\n\nDonnées:\n{}",
        serde_json::to_string_pretty(&snapshot).unwrap_or_default()
    );

    let raw = call_synced_llm(client, ai_cfg, sys, &user).await?;
    let val = extract_json(&raw).ok_or_else(|| "Réponse IA non-JSON".to_string())?;

    if let Some(ov) = val["ai_overview"].as_str() {
        if !ov.trim().is_empty() {
            meta.ai_overview = ov.trim().to_string();
        }
    }
    if let Some(arr) = val["branches"].as_array() {
        for b_upd in arr {
            let maj = b_upd["major"].as_str().unwrap_or("");
            if let Some(b) = meta.branches.iter_mut().find(|x| x.major == maj) {
                if let Some(pm) = b_upd["php_min"].as_str().filter(|s| !s.is_empty()) {
                    b.php_min = pm.to_string();
                }
                if let Some(pr) = b_upd["php_recommended"].as_str().filter(|s| !s.is_empty()) {
                    b.php_recommended = pr.to_string();
                }
                if let Some(sup) = b_upd["supported"].as_bool() {
                    b.supported = sup;
                }
                if let Some(n) = b_upd["notes"].as_str().filter(|s| !s.is_empty()) {
                    b.notes = n.to_string();
                }
            }
        }
    }
    if let Some(obj) = val["release_summaries"].as_object() {
        for r in &mut meta.releases {
            if let Some(s) = obj.get(&r.version).and_then(|v| v.as_str()) {
                r.ai_summary = s.to_string();
            }
        }
    }

    let mut dist_updates = Vec::new();
    if let Some(arr) = val["distribution_updates"].as_array() {
        for u in arr {
            let slug = u["slug"].as_str().unwrap_or("").to_string();
            if !slug.is_empty() {
                dist_updates.push((
                    slug,
                    u["description"].as_str().unwrap_or("").to_string(),
                    u["install_notes"].as_str().unwrap_or("").to_string(),
                    u["default_profile"].as_str().unwrap_or("").to_string(),
                    u["php_min"].as_str().unwrap_or("").to_string(),
                ));
            }
        }
    }
    let suggested: Vec<SuggestedDist> =
        serde_json::from_value(val["suggested_distributions"].clone()).unwrap_or_default();

    Ok(AiCatalogOutput {
        distribution_updates: dist_updates,
        suggested_distributions: suggested,
    })
}

// =============================================================================
// HTTP Handlers
// =============================================================================

pub async fn get_catalog_handler(
    State(state): State<AppState>,
    auth: AuthUser,
) -> ApiResult<serde_json::Value> {
    let conn = state.db.lock().map_err(db_err)?;
    let mut meta = load_catalog_meta(&conn);
    if meta.branches.is_empty() {
        meta.branches = default_branches();
    }
    if meta.runtimes.is_empty() {
        meta.runtimes = default_runtimes();
    }
    let distributions = list_distributions(&conn, !auth.user.is_superadmin).map_err(db_err)?;
    Ok(Json(json!({
        "branches": meta.branches,
        "releases": meta.releases,
        "runtimes": meta.runtimes,
        "ai_overview": meta.ai_overview,
        "updated_at": meta.updated_at,
        "last_report": meta.last_report,
        "distributions": distributions,
    })))
}

#[derive(Debug, Deserialize, Default)]
pub struct RefreshPayload {
    #[serde(default = "default_true_opt")]
    pub ai_enrich: bool,
}
fn default_true_opt() -> bool {
    true
}

pub async fn refresh_catalog_handler(
    State(state): State<AppState>,
    _admin: SuperAdmin,
    payload: Option<Json<RefreshPayload>>,
) -> ApiResult<CatalogMeta> {
    let ai = payload.map(|p| p.0.ai_enrich).unwrap_or(true);
    let meta = refresh_catalog_internal(&state, ai)
        .await
        .map_err(|e| api_error(StatusCode::BAD_GATEWAY, e))?;
    Ok(Json(meta))
}

#[derive(Debug, Deserialize)]
pub struct DistributionPayload {
    pub slug: Option<String>,
    pub name: String,
    pub package: String,
    #[serde(default)]
    pub constraint: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub install_notes: String,
    #[serde(default)]
    pub php_min: String,
    #[serde(default)]
    pub default_profile: String,
    #[serde(default = "default_true_opt")]
    pub enabled: bool,
}

pub async fn create_distribution_handler(
    State(state): State<AppState>,
    _admin: SuperAdmin,
    Json(p): Json<DistributionPayload>,
) -> ApiResult<serde_json::Value> {
    let slug = p
        .slug
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| {
            p.name
                .to_lowercase()
                .chars()
                .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
                .collect::<String>()
                .trim_matches('-')
                .to_string()
        });
    let conn = state.db.lock().map_err(db_err)?;
    conn.execute(
        "INSERT INTO distributions (slug, name, package, version_constraint, description, install_notes, php_min, default_profile, source, enabled, updated_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, 'custom', ?9, ?10)",
        params![
            slug,
            p.name.trim(),
            p.package.trim(),
            p.constraint.trim(),
            p.description.trim(),
            p.install_notes.trim(),
            p.php_min.trim(),
            p.default_profile.trim(),
            if p.enabled { 1 } else { 0 },
            Utc::now().to_rfc3339(),
        ],
    )
    .map_err(|e| api_error(StatusCode::BAD_REQUEST, e.to_string()))?;
    Ok(Json(json!({ "ok": true, "id": conn.last_insert_rowid() })))
}

pub async fn update_distribution_handler(
    State(state): State<AppState>,
    _admin: SuperAdmin,
    Path(id): Path<i64>,
    Json(p): Json<DistributionPayload>,
) -> ApiResult<serde_json::Value> {
    let conn = state.db.lock().map_err(db_err)?;
    conn.execute(
        "UPDATE distributions SET name = ?1, package = ?2, version_constraint = ?3, description = ?4,
         install_notes = ?5, php_min = ?6, default_profile = ?7, enabled = ?8, updated_at = ?9 WHERE id = ?10",
        params![
            p.name.trim(),
            p.package.trim(),
            p.constraint.trim(),
            p.description.trim(),
            p.install_notes.trim(),
            p.php_min.trim(),
            p.default_profile.trim(),
            if p.enabled { 1 } else { 0 },
            Utc::now().to_rfc3339(),
            id,
        ],
    )
    .map_err(db_err)?;
    Ok(Json(json!({ "ok": true })))
}

pub async fn delete_distribution_handler(
    State(state): State<AppState>,
    _admin: SuperAdmin,
    Path(id): Path<i64>,
) -> ApiResult<serde_json::Value> {
    let conn = state.db.lock().map_err(db_err)?;
    conn.execute("DELETE FROM distributions WHERE id = ?1", params![id])
        .map_err(db_err)?;
    Ok(Json(json!({ "ok": true })))
}
