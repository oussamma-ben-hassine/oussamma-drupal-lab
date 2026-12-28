use serde_json::json;
use std::sync::OnceLock;

fn notify_client() -> &'static reqwest::Client {
    static CLIENT: OnceLock<reqwest::Client> = OnceLock::new();
    CLIENT.get_or_init(|| {
        reqwest::Client::builder()
            .timeout(std::time::Duration::from_secs(6))
            .build()
            .unwrap_or_else(|_| reqwest::Client::new())
    })
}

pub fn extract_ip(headers: &axum::http::HeaderMap) -> String {
    for key in ["cf-connecting-ip", "x-real-ip", "x-forwarded-for"] {
        if let Some(val) = headers.get(key).and_then(|v| v.to_str().ok()) {
            let first = val.split(',').next().unwrap_or("").trim();
            if !first.is_empty() {
                return first.to_string();
            }
        }
    }
    "inconnue".to_string()
}

pub fn event_label_and_priority(action: &str) -> (&'static str, &'static str) {
    let a = action.to_lowercase();
    if a.contains("register") || a.contains("signup") || a.contains("create_user") {
        if a.contains("honeypot") || a.contains("rate_limit") || a.contains("blocked") {
            ("Tentative d'inscription suspecte", "urgent")
        } else {
            ("Création de compte", "high")
        }
    } else if a.contains("login_failed") || a.contains("login_blocked") {
        ("Échec de connexion", "high")
    } else if a.contains("login") || a.contains("sso") {
        ("Connexion", "normal")
    } else if a.contains("logout") {
        ("Déconnexion", "low")
    } else if a.contains("delete") || a.contains("revoke") {
        ("Action sensible", "high")
    } else {
        ("Action", "normal")
    }
}

/// Sends a non-blocking Super-Admin audit notification to https://notif.oussamma.tn/api/v1/notify
/// (delivered directly to the Android APK client and configured channels).
/// Silently skipped if NOTIFY_API_KEY is not configured.
pub fn notify_superadmin_event(
    app_slug: &str,
    actor_email: &str,
    ip_address: &str,
    action: &str,
    details: &str,
) {
    let api_key = match std::env::var("NOTIFY_API_KEY") {
        Ok(k) if !k.trim().is_empty() => k.trim().to_string(),
        _ => return,
    };
    let api_url = std::env::var("NOTIFY_API_URL")
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "https://notif.oussamma.tn/api/v1/notify".to_string());

    let (label, priority) = event_label_and_priority(action);
    let ip = if ip_address.trim().is_empty() {
        "inconnue"
    } else {
        ip_address.trim()
    };
    let email = if actor_email.trim().is_empty() {
        "anonyme"
    } else {
        actor_email.trim()
    };
    let title = format!("[{app_slug}] {label}");
    let mut body = format!("Compte : {email}\nIP : {ip}\nÉvénement : {action}");
    if !details.trim().is_empty() {
        body.push_str(&format!("\nDétail : {}", details.trim()));
    }

    let payload = json!({
        "title": title,
        "body": body,
        "priority": priority,
        "source": app_slug,
        "event_type": action,
        "tags": ["security", "audit", app_slug],
        "metadata": {
            "ip": ip,
            "email": email,
            "app": app_slug,
            "action": action,
            "details": details.trim(),
        }
    });

    if let Ok(handle) = tokio::runtime::Handle::try_current() {
        handle.spawn(async move {
            let _ = notify_client()
                .post(&api_url)
                .header("X-API-Key", api_key)
                .json(&payload)
                .send()
                .await;
        });
    }
}
