use serde_json::json;

use crate::models::AiConfig;

/// Calls the live LLM configured in oussamma.tn Backoffice (Gemini, OpenAI, Mistral, Ollama, LiteLLM).
pub async fn call_synced_llm(
    client: &reqwest::Client,
    cfg: &AiConfig,
    system_prompt: &str,
    user_prompt: &str,
) -> Result<String, String> {
    if !cfg.enabled {
        return Err("LLM désactivé dans la configuration IA du Backoffice oussamma.tn".to_string());
    }
    let timeout = std::time::Duration::from_secs(120);

    match cfg.provider.as_str() {
        "gemini" => {
            if cfg.api_key.trim().is_empty() {
                return Err("Clé API Gemini manquante".to_string());
            }
            let url = format!(
                "https://generativelanguage.googleapis.com/v1beta/models/{}:generateContent?key={}",
                cfg.model.trim(),
                cfg.api_key.trim()
            );
            let body = json!({
                "systemInstruction": { "parts": [{ "text": system_prompt }] },
                "contents": [{ "role": "user", "parts": [{ "text": user_prompt }] }],
                "generationConfig": { "temperature": 0.15 }
            });
            let res = client
                .post(url)
                .json(&body)
                .timeout(timeout)
                .send()
                .await
                .map_err(|e| e.to_string())?;
            if !res.status().is_success() {
                return Err(format!("Gemini HTTP {}", res.status()));
            }
            let val: serde_json::Value = res.json().await.map_err(|e| e.to_string())?;
            val["candidates"][0]["content"]["parts"][0]["text"]
                .as_str()
                .map(ToOwned::to_owned)
                .ok_or_else(|| "Réponse Gemini vide".to_string())
        }
        "openai" | "mistral" | "ollama" | "litellm" => {
            if matches!(cfg.provider.as_str(), "openai" | "mistral") && cfg.api_key.trim().is_empty() {
                return Err(format!("Clé API {} manquante", cfg.provider));
            }
            let default_url = match cfg.provider.as_str() {
                "mistral" => "https://api.mistral.ai/v1/chat/completions",
                "ollama" => "http://localhost:11434/v1/chat/completions",
                "litellm" => "http://litellm:4000/v1/chat/completions",
                _ => "https://api.openai.com/v1/chat/completions",
            };
            let raw_url = cfg.endpoint_url.trim().trim_end_matches('/');
            let url = if raw_url.is_empty() {
                default_url.to_string()
            } else if !raw_url.ends_with("/chat/completions")
                && matches!(cfg.provider.as_str(), "litellm" | "ollama")
            {
                if raw_url.ends_with("/v1") {
                    format!("{raw_url}/chat/completions")
                } else {
                    format!("{raw_url}/v1/chat/completions")
                }
            } else {
                raw_url.to_string()
            };
            let body = json!({
                "model": cfg.model.trim(),
                "temperature": 0.15,
                "messages": [
                    { "role": "system", "content": system_prompt },
                    { "role": "user", "content": user_prompt }
                ]
            });
            let mut req = client.post(url).json(&body).timeout(timeout);
            if !cfg.api_key.trim().is_empty() {
                req = req.bearer_auth(cfg.api_key.trim());
            }
            let res = req.send().await.map_err(|e| e.to_string())?;
            if !res.status().is_success() {
                return Err(format!("LLM HTTP {}", res.status()));
            }
            let val: serde_json::Value = res.json().await.map_err(|e| e.to_string())?;
            val["choices"][0]["message"]["content"]
                .as_str()
                .map(ToOwned::to_owned)
                .ok_or_else(|| "Réponse LLM vide".to_string())
        }
        other => Err(format!("Fournisseur LLM '{other}' non supporté")),
    }
}

/// Extracts the first JSON object from an LLM answer (handles ```json fences and chatter).
pub fn extract_json(raw: &str) -> Option<serde_json::Value> {
    let trimmed = raw.trim();
    if let Ok(v) = serde_json::from_str::<serde_json::Value>(trimmed) {
        return Some(v);
    }
    let start = trimmed.find('{')?;
    let end = trimmed.rfind('}')?;
    if end <= start {
        return None;
    }
    serde_json::from_str(&trimmed[start..=end]).ok()
}

pub fn json_str_vec(v: &serde_json::Value) -> Vec<String> {
    v.as_array()
        .map(|a| {
            a.iter()
                .filter_map(|x| x.as_str().map(|s| s.trim().to_string()))
                .filter(|s| !s.is_empty())
                .collect()
        })
        .unwrap_or_default()
}
