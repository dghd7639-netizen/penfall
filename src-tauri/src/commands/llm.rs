use crate::credentials::{resolve_config_secret, SystemCredentialVault};
use crate::SessionTokenStore;
use crate::{api_base_url, with_desktop_client_version};

#[tauri::command]
pub fn get_llm_model_capability(
    provider: String,
    base_url: String,
    model: String,
) -> crate::llm::model_capabilities::ModelCapability {
    crate::llm::model_capabilities::model_capability(
        &provider,
        &base_url,
        &model,
        crate::llm::prompt::CONTEXT_PROMPT_VERSION,
    )
}

fn synthetic_operation_id() -> String {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();

    format!(
        "{:08x}-{:04x}-{:04x}-{:04x}-{:012x}",
        (now >> 96) as u32,
        (now >> 80) as u16,
        (now >> 64) as u16,
        (now >> 48) as u16,
        now & 0x0000_ffff_ffff_ffff_ffffu128
    )
}

fn has_managed_cloud_access(body: &serde_json::Value) -> bool {
    if matches!(
        body["licenseStatus"].as_str(),
        Some("refunded") | Some("deactivated")
    ) {
        return false;
    }

    let source = body["source"].as_str().unwrap_or_default();
    let plan = body["plan"].as_str().unwrap_or_default();
    let cloud_words_limit = body["cloudWordsLimit"].as_i64().unwrap_or_default();
    let display_words_limit = body["displayWordsLimit"].as_i64().unwrap_or_default();
    if source == "appsumo" {
        return cloud_words_limit > 0 && body["licenseStatus"].as_str() == Some("active");
    }
    if source == "lifetime" {
        return cloud_words_limit > 0 || display_words_limit > 0 || plan == "lifetime_starter";
    }
    if source == "creem" && (cloud_words_limit > 0 || display_words_limit > 0) {
        return true;
    }

    matches!(plan, "pro" | "lifetime_starter")
}

#[tauri::command]
pub async fn test_llm_connection(
    api_key: String,
    provider: String,
    base_url: String,
    model: String,
    token_store: tauri::State<'_, SessionTokenStore>,
    client: tauri::State<'_, reqwest::Client>,
) -> Result<bool, String> {
    if provider.is_empty() {
        return Ok(false);
    }

    // Cloud provider: verify session token + managed cloud entitlement via API.
    if provider == "cloud" {
        let token = token_store
            .0
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        if token.is_empty() {
            return Ok(false);
        }
        let api_base = api_base_url();
        let resp = with_desktop_client_version(
            client.get(format!("{}/api/subscription/status", api_base)),
        )
        .header("Authorization", format!("Bearer {}", token))
        .timeout(std::time::Duration::from_secs(10))
        .send()
        .await
        .map_err(|e| e.to_string())?;
        if !resp.status().is_success() {
            return Ok(false);
        }
        let body: serde_json::Value = resp.json().await.map_err(|e| e.to_string())?;
        return Ok(has_managed_cloud_access(&body));
    }

    let api_key = resolve_config_secret(&api_key, "llm", &provider, &SystemCredentialVault)
        .map_err(|e| e.to_string())?;

    if base_url.is_empty() || !crate::llm::has_usable_provider_credentials(&provider, &api_key) {
        return Ok(false);
    }

    // Validate base_url is a proper HTTP(S) URL
    let parsed = url::Url::parse(&base_url).map_err(|e| format!("Invalid base URL: {e}"))?;
    if parsed.scheme() != "https" && parsed.scheme() != "http" {
        return Err("Base URL must use http or https scheme".to_string());
    }

    let url = crate::llm::protocol::chat_endpoint(&provider, &base_url)?;
    let body = crate::llm::protocol::build_chat_body(
        &provider,
        &base_url,
        &model,
        vec![serde_json::json!({"role": "user", "content": "hi"})],
        1,
        0.3,
        false,
    );

    let client = crate::llm::client_for(&base_url, &client);
    let request = client.post(&url).header("Content-Type", "application/json");
    let resp = crate::llm::protocol::apply_auth_headers(request, &provider, &base_url, &api_key)
        .json(&body)
        .timeout(crate::llm::protocol::request_timeout(
            &provider, &base_url, &model,
        ))
        .send()
        .await
        .map_err(|e| e.to_string())?;

    Ok(resp.status().is_success())
}

fn build_fetch_models_request(
    client: &reqwest::Client,
    provider: &str,
    base_url: &str,
    api_key: &str,
    url: &str,
) -> reqwest::RequestBuilder {
    crate::llm::protocol::apply_auth_headers(client.get(url), provider, base_url, api_key)
}

#[tauri::command]
pub async fn fetch_llm_models(
    api_key: String,
    provider: String,
    base_url: String,
    client: tauri::State<'_, reqwest::Client>,
) -> Result<Vec<String>, String> {
    if base_url.is_empty() {
        return Ok(vec![]);
    }
    if !crate::llm::has_usable_provider_credentials(&provider, &api_key) {
        return Err("Enter the API key first.".to_string());
    }

    // Validate base_url is a proper HTTP(S) URL
    let parsed = url::Url::parse(&base_url).map_err(|e| format!("Invalid base URL: {e}"))?;
    if parsed.scheme() != "https" && parsed.scheme() != "http" {
        return Err("Base URL must use http or https scheme".to_string());
    }

    let url = crate::llm::protocol::models_endpoint(&provider, &base_url)?;

    let client = crate::llm::client_for(&base_url, &client);
    let resp = build_fetch_models_request(&client, &provider, &base_url, &api_key, &url)
        .timeout(std::time::Duration::from_secs(10))
        .send()
        .await
        .map_err(|e| e.to_string())?;

    if !resp.status().is_success() {
        return Err(format!(
            "The provider's model list request failed (HTTP {}).",
            resp.status().as_u16()
        ));
    }

    let body: serde_json::Value = resp.json().await.map_err(|e| e.to_string())?;

    let models = language_models_from_list(&body);
    if models.is_empty() {
        return Err("The provider returned no models.".to_string());
    }
    Ok(models)
}

/// Name fragments of models that cannot answer a chat request: embeddings,
/// rerankers, speech, image and video generators, moderation.
const NON_LANGUAGE_MODEL_MARKERS: &[&str] = &[
    "embed",
    "rerank",
    "moderation",
    "whisper",
    "tts",
    "transcribe",
    "speech",
    "realtime",
    "dall-e",
    "dalle",
    "image",
    "imagen",
    "sora",
    "veo",
    "stable-diffusion",
    "flux",
    "bge-",
];

/// The model names of a provider's `/models` reply that can chat, exactly as
/// the provider spells them and sorted. A provider that describes its models
/// (OpenRouter's output modalities, Gemini's generation methods) is believed;
/// otherwise the name decides. When that would leave nothing, the whole list is
/// returned so a wrong guess never hides every model.
///
/// OpenAI-compatible replies are `{ data: [{ id }] }`, Ollama's are
/// `{ models: [{ name }] }`.
fn language_models_from_list(body: &serde_json::Value) -> Vec<String> {
    let (items, key) = match (
        body.get("data").and_then(|d| d.as_array()),
        body.get("models").and_then(|d| d.as_array()),
    ) {
        (Some(items), _) => (items, "id"),
        (None, Some(items)) => (items, "name"),
        (None, None) => return Vec::new(),
    };

    let mut all: Vec<(String, bool)> = items
        .iter()
        .filter_map(|item| {
            let name = item.get(key).and_then(|v| v.as_str())?;
            Some((name.to_string(), is_language_model(item, name)))
        })
        .collect();
    all.sort();
    all.dedup();

    let language: Vec<String> = all
        .iter()
        .filter(|(_, is_language)| *is_language)
        .map(|(name, _)| name.clone())
        .collect();
    if language.is_empty() {
        all.into_iter().map(|(name, _)| name).collect()
    } else {
        language
    }
}

fn is_language_model(item: &serde_json::Value, name: &str) -> bool {
    // OpenRouter: "architecture": { "output_modalities": ["text"] }
    if let Some(outputs) = item
        .pointer("/architecture/output_modalities")
        .and_then(|v| v.as_array())
    {
        return outputs.iter().any(|m| m.as_str() == Some("text"));
    }
    // Gemini: "supportedGenerationMethods": ["generateContent", ...]
    if let Some(methods) = item
        .get("supportedGenerationMethods")
        .and_then(|v| v.as_array())
    {
        return methods
            .iter()
            .any(|m| m.as_str() == Some("generateContent"));
    }
    let lower = name.to_ascii_lowercase();
    !NON_LANGUAGE_MODEL_MARKERS
        .iter()
        .any(|marker| lower.contains(marker))
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_connection_test_logs_status_error_and_time_without_the_key() {
        let passed = super::connection_test_log_line(
            "openai",
            "http://localhost:10100/v1",
            "gemini-flash",
            &Ok((200, 312)),
            std::time::Duration::from_millis(315),
        );
        assert_eq!(
            passed,
            "LLM connection test passed: HTTP 200 in 312ms (provider=openai base_url=http://localhost:10100/v1 model=gemini-flash)"
        );

        let failed = super::connection_test_log_line(
            "openai",
            "http://localhost:10100/v1",
            "gemini-flash",
            &Err("HTTP 502 Bad Gateway: upstream closed".to_string()),
            std::time::Duration::from_millis(30_004),
        );
        assert_eq!(
            failed,
            "LLM connection test failed after 30004ms (provider=openai base_url=http://localhost:10100/v1 model=gemini-flash): HTTP 502 Bad Gateway"
        );
        assert_eq!(
            super::loggable_test_error("error sending request for url (http://x/?key=private)"),
            "request failed"
        );
    }

    #[test]
    fn a_connection_test_log_line_never_holds_credentials_from_the_url() {
        let line = super::connection_test_log_line(
            "openai",
            "https://me:sk-secret@llm.example.com/v1?key=sk-other#frag",
            "m",
            &Ok((200, 5)),
            std::time::Duration::from_millis(5),
        );
        assert!(
            line.contains("base_url=https://llm.example.com/v1 "),
            "{line}"
        );
        assert!(!line.contains("sk-"), "{line}");
        assert_eq!(super::loggable_url("not a url"), "(invalid URL)");
    }

    use super::*;

    #[test]
    fn the_model_list_keeps_language_models_with_the_providers_own_names() {
        let body = serde_json::json!({ "data": [
            { "id": "text-embedding-3-small" },
            { "id": "gpt-4o-mini" },
            { "id": "whisper-1" },
            { "id": "Qwen/Qwen2.5-7B-Instruct" },
            { "id": "gpt-image-1" },
            { "id": "gpt-4o-mini" },
            { "id": "BAAI/bge-reranker-v2-m3" },
        ]});

        assert_eq!(
            language_models_from_list(&body),
            vec!["Qwen/Qwen2.5-7B-Instruct", "gpt-4o-mini"]
        );
    }

    #[test]
    fn the_model_list_reads_ollama_names() {
        let body = serde_json::json!({ "models": [
            { "name": "nomic-embed-text:latest" },
            { "name": "llama3.2:latest" },
        ]});

        assert_eq!(language_models_from_list(&body), vec!["llama3.2:latest"]);
    }

    #[test]
    fn a_providers_own_description_beats_the_name() {
        let body = serde_json::json!({ "data": [
            { "id": "acme/image-reader", "architecture": { "output_modalities": ["text"] } },
            { "id": "acme/pic-maker", "architecture": { "output_modalities": ["image"] } },
            { "id": "models/gemini-2.5-flash", "supportedGenerationMethods": ["generateContent"] },
            { "id": "models/text-embedding-004", "supportedGenerationMethods": ["embedContent"] },
        ]});

        assert_eq!(
            language_models_from_list(&body),
            vec!["acme/image-reader", "models/gemini-2.5-flash"]
        );
    }

    #[test]
    fn a_list_without_any_language_model_is_returned_whole() {
        let body = serde_json::json!({ "data": [
            { "id": "my-embedder" },
            { "id": "my-reranker" },
        ]});

        assert_eq!(
            language_models_from_list(&body),
            vec!["my-embedder", "my-reranker"]
        );
        assert!(language_models_from_list(&serde_json::json!({})).is_empty());
    }

    #[test]
    fn managed_cloud_access_requires_active_appsumo_license() {
        let active = serde_json::json!({
            "plan": "appsumo_tier1",
            "source": "appsumo",
            "cloudWordsLimit": 200000,
            "licenseStatus": "active"
        });
        let pending = serde_json::json!({
            "plan": "appsumo_tier1",
            "source": "appsumo",
            "cloudWordsLimit": 200000,
            "licenseStatus": "pending"
        });
        let missing = serde_json::json!({
            "plan": "appsumo_tier1",
            "source": "appsumo",
            "cloudWordsLimit": 200000
        });

        assert!(has_managed_cloud_access(&active));
        assert!(!has_managed_cloud_access(&pending));
        assert!(!has_managed_cloud_access(&missing));
    }

    #[test]
    fn managed_cloud_access_allows_direct_lifetime_license() {
        let lifetime_legacy_quota = serde_json::json!({
            "plan": "lifetime_starter",
            "source": "lifetime",
            "cloudWordsLimit": 0,
            "licenseStatus": "active"
        });
        let lifetime_cloud_words = serde_json::json!({
            "plan": "lifetime_starter",
            "source": "lifetime",
            "cloudWordsLimit": 100000
        });

        assert!(has_managed_cloud_access(&lifetime_legacy_quota));
        assert!(has_managed_cloud_access(&lifetime_cloud_words));
    }

    #[test]
    fn model_request_omits_authorization_for_keyless_ollama() {
        let request = build_fetch_models_request(
            &reqwest::Client::new(),
            "ollama",
            "http://localhost:11434/v1",
            "",
            "http://localhost:11434/v1/models",
        )
        .build()
        .unwrap();

        assert!(request.headers().get("Authorization").is_none());
    }

    #[test]
    fn model_request_keeps_authorization_for_keyed_providers() {
        let request = build_fetch_models_request(
            &reqwest::Client::new(),
            "openai",
            "https://api.openai.com/v1",
            "sk-test",
            "https://api.openai.com/v1/models",
        )
        .build()
        .unwrap();

        assert_eq!(
            request.headers().get("Authorization").unwrap(),
            "Bearer sk-test"
        );
    }
}

#[tauri::command]
pub async fn bench_llm_connection(
    api_key: String,
    provider: String,
    base_url: String,
    model: String,
    token_store: tauri::State<'_, SessionTokenStore>,
    client: tauri::State<'_, reqwest::Client>,
) -> Result<u32, String> {
    let started = std::time::Instant::now();
    let result = run_llm_connection_test(
        api_key,
        provider.clone(),
        base_url.clone(),
        model.clone(),
        &token_store,
        &client,
    )
    .await;
    // The settings button shows this result; the log keeps it for later diagnosis.
    tracing::info!(
        "{}",
        connection_test_log_line(&provider, &base_url, &model, &result, started.elapsed())
    );
    result.map(|(_, elapsed_ms)| elapsed_ms)
}

/// One line per connection test: what was tested, the outcome and how long it
/// took. Holds no key and no dictated text.
fn connection_test_log_line(
    provider: &str,
    base_url: &str,
    model: &str,
    result: &Result<(u16, u32), String>,
    elapsed: std::time::Duration,
) -> String {
    let target = format!(
        "provider={provider} base_url={} model={model}",
        loggable_url(base_url)
    );
    match result {
        Ok((status, elapsed_ms)) => {
            format!("LLM connection test passed: HTTP {status} in {elapsed_ms}ms ({target})")
        }
        Err(error) => format!(
            "LLM connection test failed after {}ms ({target}): {}",
            elapsed.as_millis(),
            loggable_test_error(error)
        ),
    }
}

/// The button shows the full error, but its text can carry the gateway's response body,
/// so the log keeps only the HTTP status or a coarse kind.
fn loggable_test_error(error: &str) -> &str {
    if error.starts_with("HTTP ") {
        error.split_once(": ").map_or(error, |(status, _)| status)
    } else if error.contains("timed out") {
        "timeout"
    } else if error.starts_with("Invalid base URL") || error.starts_with("Base URL") {
        "invalid base URL"
    } else {
        "request failed"
    }
}

/// The base URL as logged: without a user name, password, query or fragment,
/// any of which can carry a pasted key.
fn loggable_url(url: &str) -> String {
    match url::Url::parse(url) {
        Ok(mut parsed) => {
            let _ = parsed.set_username("");
            let _ = parsed.set_password(None);
            parsed.set_query(None);
            parsed.set_fragment(None);
            parsed.to_string()
        }
        Err(_) => "(invalid URL)".to_string(),
    }
}

/// Sends a one-token request to the chosen model. Returns the HTTP status and
/// the request time on success.
async fn run_llm_connection_test(
    api_key: String,
    provider: String,
    base_url: String,
    model: String,
    token_store: &SessionTokenStore,
    client: &reqwest::Client,
) -> Result<(u16, u32), String> {
    if provider.is_empty() {
        return Err("No provider specified".to_string());
    }

    if provider == "cloud" {
        let token = token_store
            .0
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        if token.is_empty() {
            return Err("Not signed in".to_string());
        }
        let api_base = api_base_url();
        let operation_id = synthetic_operation_id();
        let body = serde_json::json!({
            "messages": [{"role": "user", "content": "hi"}],
            "stream": false,
            "context": {
                "operationId": operation_id.clone(),
                "stageKey": format!("{operation_id}:llm"),
                "requestType": "connection_benchmark",
                "clientVersion": crate::desktop_client_version(),
                "rawTextChars": 2,
                "selectedTextChars": 0,
                "hasSelectedText": false,
                "translateEnabled": false
            }
        });
        let t0 = std::time::Instant::now();
        let resp = with_desktop_client_version(client.post(format!("{}/api/proxy/llm", api_base)))
            .header("Authorization", format!("Bearer {}", token))
            .header("Content-Type", "application/json")
            .json(&body)
            .timeout(std::time::Duration::from_secs(30))
            .send()
            .await
            .map_err(|e| e.to_string())?;
        let elapsed = t0.elapsed().as_millis() as u32;
        if !resp.status().is_success() {
            return Err(format!("HTTP {}", resp.status()));
        }
        return Ok((resp.status().as_u16(), elapsed));
    }

    let api_key = resolve_config_secret(&api_key, "llm", &provider, &SystemCredentialVault)
        .map_err(|e| e.to_string())?;

    if base_url.is_empty() || !crate::llm::has_usable_provider_credentials(&provider, &api_key) {
        return Err("API key or base URL is empty".to_string());
    }

    let parsed = url::Url::parse(&base_url).map_err(|e| format!("Invalid base URL: {e}"))?;
    if parsed.scheme() != "https" && parsed.scheme() != "http" {
        return Err("Base URL must use http or https scheme".to_string());
    }

    let url = crate::llm::protocol::chat_endpoint(&provider, &base_url)?;
    let body = crate::llm::protocol::build_chat_body(
        &provider,
        &base_url,
        &model,
        vec![serde_json::json!({"role": "user", "content": "hi"})],
        1,
        0.3,
        false,
    );

    let t0 = std::time::Instant::now();
    let client = crate::llm::client_for(&base_url, client);
    let request = client.post(&url).header("Content-Type", "application/json");
    let resp = crate::llm::protocol::apply_auth_headers(request, &provider, &base_url, &api_key)
        .json(&body)
        .timeout(crate::llm::protocol::request_timeout(
            &provider, &base_url, &model,
        ))
        .send()
        .await
        .map_err(|e| e.to_string())?;
    let elapsed = t0.elapsed().as_millis() as u32;

    if !resp.status().is_success() {
        let status = resp.status();
        let details: String = resp
            .text()
            .await
            .unwrap_or_default()
            .chars()
            .take(200)
            .collect();
        return Err(if details.is_empty() {
            format!("HTTP {status}")
        } else {
            format!("HTTP {status}: {details}")
        });
    }

    Ok((resp.status().as_u16(), elapsed))
}
