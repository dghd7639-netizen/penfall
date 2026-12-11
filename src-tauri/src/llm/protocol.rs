use reqwest::RequestBuilder;
use serde_json::{json, Value};
use std::time::Duration;

const ANTHROPIC_API_HOST: &str = "api.anthropic.com";
const OPENAI_API_HOST: &str = "api.openai.com";
const ANTHROPIC_VERSION: &str = "2023-06-01";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LlmApiKind {
    OpenAiCompatible,
    AnthropicMessages,
}

#[derive(Debug, Default, PartialEq, Eq)]
pub struct StreamEvent {
    pub text: Option<String>,
    pub reasoning: Option<String>,
    pub error: Option<String>,
    pub done: bool,
}

pub fn detect_api_kind(provider: &str, base_url: &str) -> LlmApiKind {
    let provider = provider.trim().to_ascii_lowercase();
    let host = url::Url::parse(base_url.trim())
        .ok()
        .and_then(|url| url.host_str().map(str::to_ascii_lowercase));

    if matches!(provider.as_str(), "claude" | "anthropic")
        && host.as_deref() == Some(ANTHROPIC_API_HOST)
    {
        LlmApiKind::AnthropicMessages
    } else {
        LlmApiKind::OpenAiCompatible
    }
}

fn parse_http_url(base_url: &str) -> Result<url::Url, String> {
    let mut url = url::Url::parse(base_url.trim())
        .map_err(|error| format!("Invalid LLM base URL: {error}"))?;
    if !matches!(url.scheme(), "http" | "https") {
        return Err("LLM base URL must use http or https scheme".to_string());
    }
    if !url.username().is_empty() || url.password().is_some() {
        return Err("LLM base URL must not include credentials".to_string());
    }
    if url.fragment().is_some() {
        return Err("LLM base URL must not include a fragment".to_string());
    }
    url.set_fragment(None);
    Ok(url)
}

fn replace_or_append_path(url: &mut url::Url, current_suffix: &str, target_suffix: &str) {
    let path = url.path().trim_end_matches('/');
    let root = path.strip_suffix(current_suffix).unwrap_or(path);
    url.set_path(&format!("{root}{target_suffix}"));
}

fn anthropic_api_root(path: &str) -> String {
    let path = path.trim_end_matches('/');
    if let Some(root) = path.strip_suffix("/messages") {
        return root.to_string();
    }
    if let Some(root) = path.strip_suffix("/models") {
        return root.to_string();
    }
    if path.is_empty() {
        "/v1".to_string()
    } else {
        path.to_string()
    }
}

pub fn chat_endpoint(provider: &str, base_url: &str) -> Result<String, String> {
    let kind = detect_api_kind(provider, base_url);
    let mut url = parse_http_url(base_url)?;
    match kind {
        LlmApiKind::AnthropicMessages => {
            let root = anthropic_api_root(url.path());
            url.set_path(&format!("{root}/messages"));
        }
        LlmApiKind::OpenAiCompatible => {
            let path = url.path().trim_end_matches('/');
            if !path.ends_with("/chat/completions") {
                url.set_path(&format!("{path}/chat/completions"));
            }
        }
    }
    Ok(url.to_string())
}

pub fn models_endpoint(provider: &str, base_url: &str) -> Result<String, String> {
    let kind = detect_api_kind(provider, base_url);
    let mut url = parse_http_url(base_url)?;
    match kind {
        LlmApiKind::AnthropicMessages => {
            let root = anthropic_api_root(url.path());
            url.set_path(&format!("{root}/models"));
        }
        LlmApiKind::OpenAiCompatible => {
            replace_or_append_path(&mut url, "/chat/completions", "/models");
        }
    }
    Ok(url.to_string())
}

fn is_direct_openai(provider: &str, base_url: &str) -> bool {
    provider.trim().eq_ignore_ascii_case("openai")
        && url::Url::parse(base_url.trim())
            .ok()
            .and_then(|url| url.host_str().map(str::to_ascii_lowercase))
            .as_deref()
            == Some(OPENAI_API_HOST)
}

fn is_reasoning_model_without_sampling_controls(model: &str) -> bool {
    let model = model.trim().to_ascii_lowercase();
    model.starts_with("gpt-5")
        || model == "o1"
        || model.starts_with("o1-")
        || model == "o3"
        || model.starts_with("o3-")
        || model == "o4"
        || model.starts_with("o4-")
}

/// Pick a fast, non-blocking reasoning effort for thinking-capable models.
///
/// Polishing voice transcripts should not spend the token budget on long
/// internal chains of thought (which can exhaust `max_tokens` and return empty
/// `content`).
fn default_reasoning_effort(model: &str) -> Option<&'static str> {
    let model = model.trim().to_ascii_lowercase();
    let has_prefix = model.contains('/');
    let name = model.rsplit('/').next().unwrap_or_default();

    if let Some(version) = name.strip_prefix("gemini-") {
        let major = version
            .split(|ch: char| !ch.is_ascii_digit())
            .next()
            .unwrap_or_default()
            .trim_start_matches('0');
        if !name.contains("image") && (major.len() > 1 || matches!(major.as_bytes(), [b'3'..=b'9']))
        {
            return Some("low");
        }
        return None;
    }

    if name == "deepseek-flash" || name.starts_with("deepseek-v4") {
        return Some(if name.ends_with("-free") {
            "low"
        } else {
            "none"
        });
    }

    if has_prefix && (name.starts_with("glm-5.3") || name.starts_with("glm-5.4")) {
        return Some("low");
    }

    None
}

/// The whole budget for one polish, connection retries included. Running out
/// of it is never retried: the pipeline falls back to the raw text instead.
pub fn request_timeout(provider: &str, base_url: &str, model: &str) -> Duration {
    if detect_api_kind(provider, base_url) == LlmApiKind::AnthropicMessages
        || is_reasoning_model_without_sampling_controls(model)
    {
        Duration::from_secs(60)
    } else {
        Duration::from_secs(30)
    }
}

/// The request timeout also covers streaming the reply, so a long dictation
/// (up to ten minutes) gets extra time for the model to write the text back.
pub fn transcript_time_budget(transcript: &str) -> Duration {
    // Well below the model's output speed, so only a stalled reply times out.
    const CHARS_PER_SECOND: u64 = 50;
    Duration::from_secs(transcript.chars().count() as u64 / CHARS_PER_SECOND)
}

fn normalize_anthropic_model(model: &str) -> String {
    let model = model
        .trim()
        .strip_prefix("anthropic/")
        .unwrap_or(model.trim());
    match model {
        "claude-sonnet-4" => "claude-sonnet-4-0".to_string(),
        "claude-opus-4" => "claude-opus-4-0".to_string(),
        _ => model.to_string(),
    }
}

pub fn build_chat_body(
    provider: &str,
    base_url: &str,
    model: &str,
    messages: Vec<Value>,
    max_tokens: u32,
    temperature: f64,
    stream: bool,
) -> Value {
    match detect_api_kind(provider, base_url) {
        LlmApiKind::AnthropicMessages => {
            let mut system_parts = Vec::new();
            let mut anthropic_messages = Vec::new();
            for message in messages {
                if message["role"].as_str() == Some("system") {
                    if let Some(content) = message["content"].as_str() {
                        if !content.trim().is_empty() {
                            system_parts.push(content.to_string());
                        }
                    }
                } else {
                    anthropic_messages.push(message);
                }
            }

            let mut body = json!({
                "model": normalize_anthropic_model(model),
                "messages": anthropic_messages,
                "max_tokens": max_tokens,
                "temperature": temperature.clamp(0.0, 1.0),
                "stream": stream
            });
            if !system_parts.is_empty() {
                body.as_object_mut().unwrap().insert(
                    "system".to_string(),
                    Value::String(system_parts.join("\n\n")),
                );
            }
            body
        }
        LlmApiKind::OpenAiCompatible => {
            let mut body = json!({
                "model": model,
                "messages": messages,
                "stream": stream
            });
            let object = body.as_object_mut().unwrap();
            if is_direct_openai(provider, base_url) {
                object.insert("max_completion_tokens".to_string(), json!(max_tokens));
                if !is_reasoning_model_without_sampling_controls(model) {
                    object.insert("temperature".to_string(), json!(temperature));
                }
            } else {
                object.insert("max_tokens".to_string(), json!(max_tokens));
                object.insert("temperature".to_string(), json!(temperature));
            }
            if let Some(effort) = default_reasoning_effort(model) {
                object.insert("reasoning_effort".to_string(), json!(effort));
            }
            body
        }
    }
}

pub fn apply_auth_headers(
    request: RequestBuilder,
    provider: &str,
    base_url: &str,
    api_key: &str,
) -> RequestBuilder {
    let api_key = api_key.trim();
    match detect_api_kind(provider, base_url) {
        LlmApiKind::AnthropicMessages => request
            .header("x-api-key", api_key)
            .header("anthropic-version", ANTHROPIC_VERSION),
        LlmApiKind::OpenAiCompatible => {
            if super::provider_requires_api_key(provider) || !api_key.is_empty() {
                request.header("Authorization", format!("Bearer {api_key}"))
            } else {
                request
            }
        }
    }
}

pub fn response_text(kind: LlmApiKind, body: &Value) -> String {
    match kind {
        LlmApiKind::AnthropicMessages => body["content"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|block| block["type"].as_str() == Some("text"))
            .filter_map(|block| block["text"].as_str())
            .collect::<Vec<_>>()
            .join(""),
        // reasoning_content is the model's thinking, not its answer, so it is
        // never used as the reply even when content is empty.
        LlmApiKind::OpenAiCompatible => body["choices"][0]["message"]["content"]
            .as_str()
            .unwrap_or("")
            .to_string(),
    }
}

/// The thinking a reasoning model returned next to its answer, for diagnostics only.
pub fn response_reasoning(kind: LlmApiKind, body: &Value) -> String {
    match kind {
        LlmApiKind::AnthropicMessages => String::new(),
        LlmApiKind::OpenAiCompatible => body["choices"][0]["message"]["reasoning_content"]
            .as_str()
            .unwrap_or("")
            .to_string(),
    }
}

pub fn parse_stream_event(kind: LlmApiKind, body: &Value) -> StreamEvent {
    match kind {
        LlmApiKind::AnthropicMessages => {
            if body["type"].as_str() == Some("error") {
                return StreamEvent {
                    error: body["error"]["message"].as_str().map(str::to_string),
                    ..StreamEvent::default()
                };
            }
            if body["type"].as_str() == Some("message_stop") {
                return StreamEvent {
                    done: true,
                    ..StreamEvent::default()
                };
            }
            if body["type"].as_str() == Some("content_block_delta")
                && body["delta"]["type"].as_str() == Some("text_delta")
            {
                return StreamEvent {
                    text: body["delta"]["text"].as_str().map(str::to_string),
                    ..StreamEvent::default()
                };
            }
            StreamEvent::default()
        }
        LlmApiKind::OpenAiCompatible => {
            let delta = &body["choices"][0]["delta"];
            StreamEvent {
                text: delta["content"].as_str().map(str::to_string),
                reasoning: delta["reasoning_content"].as_str().map(str::to_string),
                ..StreamEvent::default()
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn messages() -> Vec<Value> {
        vec![
            json!({"role": "system", "content": "Be concise."}),
            json!({"role": "user", "content": "Hello"}),
        ]
    }

    #[test]
    fn native_anthropic_uses_messages_endpoint_without_double_appending() {
        for base_url in [
            "https://api.anthropic.com",
            "https://api.anthropic.com/v1",
            "https://api.anthropic.com/v1/messages",
        ] {
            assert_eq!(
                chat_endpoint("claude", base_url).unwrap(),
                "https://api.anthropic.com/v1/messages"
            );
        }
        assert_eq!(
            models_endpoint("claude", "https://api.anthropic.com/v1/messages").unwrap(),
            "https://api.anthropic.com/v1/models"
        );
    }

    #[test]
    fn claude_on_openrouter_stays_openai_compatible() {
        assert_eq!(
            detect_api_kind("claude", "https://openrouter.ai/api/v1"),
            LlmApiKind::OpenAiCompatible
        );
        assert_eq!(
            chat_endpoint("claude", "https://openrouter.ai/api/v1").unwrap(),
            "https://openrouter.ai/api/v1/chat/completions"
        );
    }

    #[test]
    fn native_anthropic_body_moves_system_prompt_and_normalizes_old_default_model() {
        let body = build_chat_body(
            "claude",
            "https://api.anthropic.com/v1/messages",
            "anthropic/claude-sonnet-4",
            messages(),
            256,
            0.3,
            true,
        );

        assert_eq!(body["model"], "claude-sonnet-4-0");
        assert_eq!(body["system"], "Be concise.");
        assert_eq!(body["messages"].as_array().unwrap().len(), 1);
        assert_eq!(body["max_tokens"], 256);
        assert!(body.get("max_completion_tokens").is_none());
        assert!(body.get("reasoning_effort").is_none());
    }

    #[test]
    fn direct_openai_gpt5_uses_compatible_token_field_and_omits_temperature() {
        let body = build_chat_body(
            "openai",
            "https://api.openai.com/v1",
            "gpt-5",
            messages(),
            4096,
            0.3,
            false,
        );

        assert_eq!(body["max_completion_tokens"], 4096);
        assert!(body.get("max_tokens").is_none());
        assert!(body.get("temperature").is_none());
        assert!(body.get("reasoning_effort").is_none());
    }

    #[test]
    fn openai_compatible_proxies_keep_legacy_fields_for_compatibility() {
        let body = build_chat_body(
            "openrouter",
            "https://openrouter.ai/api/v1",
            "openai/gpt-5",
            messages(),
            4096,
            0.3,
            false,
        );

        assert_eq!(body["max_tokens"], 4096);
        assert_eq!(body["temperature"], 0.3);
        assert!(body.get("max_completion_tokens").is_none());
    }

    #[test]
    fn gemini_gateway_body_adds_low_reasoning_and_keeps_sampling_fields() {
        let body = build_chat_body(
            "openai",
            "http://127.0.0.1:3425/v1",
            "agy-cli/gemini-4-hydrogen",
            messages(),
            4096,
            0.3,
            true,
        );

        assert_eq!(body["reasoning_effort"], "low");
        assert_eq!(body["max_tokens"], 4096);
        assert_eq!(body["temperature"], 0.3);
    }

    #[test]
    fn google_compatible_body_adds_low_reasoning_for_gemini_3_and_newer() {
        for model in [
            "gemini-3-flash",
            "google/gemini-3-pro-preview",
            "  gateway/google/GEMINI-10-FLASH  ",
        ] {
            let body = build_chat_body(
                "openai",
                "https://generativelanguage.googleapis.com/v1beta/openai/",
                model,
                messages(),
                256,
                0.3,
                false,
            );

            assert_eq!(body["reasoning_effort"], "low", "{model}");
            assert_eq!(body["model"], model);
        }
    }

    #[test]
    fn deepseek_flash_and_v4_models_use_non_blocking_reasoning_effort() {
        for model in [
            "deepseek/deepseek-flash",
            "deepseek/deepseek-v4-flash",
            "workbuddy/deepseek-v4.1-flash",
            "deepseek/deepseek-v4-pro",
            "workbuddy/deepseek-v4-pro",
            "auto/deepseek-v4-pro",
        ] {
            let body = build_chat_body(
                "openai",
                "http://127.0.0.1:3425/v1",
                model,
                messages(),
                4096,
                0.3,
                false,
            );

            assert_eq!(body["reasoning_effort"], "none", "{model}");
            assert_eq!(body["max_tokens"], 4096);
            assert_eq!(body["temperature"], 0.3);
        }

        let free = build_chat_body(
            "openai",
            "http://127.0.0.1:3425/v1",
            "opencode-zen-free/deepseek-v4.1-flash-free",
            messages(),
            4096,
            0.3,
            false,
        );
        assert_eq!(free["reasoning_effort"], "low");
    }

    #[test]
    fn gateway_glm53_and_54_models_use_low_reasoning_effort() {
        for model in [
            "workbuddy/glm-5.3-flash",
            "auto/glm-5.3-flash",
            "workbuddy/glm-5.3",
            "workbuddy/glm-5.4",
        ] {
            let body = build_chat_body(
                "openai",
                "http://127.0.0.1:3425/v1",
                model,
                messages(),
                4096,
                0.3,
                false,
            );

            assert_eq!(body["reasoning_effort"], "low", "{model}");
        }
    }

    #[test]
    fn openai_compatible_body_omits_reasoning_for_other_models() {
        for model in [
            "deepseek-chat",
            "deepseek-reasoner",
            "glm-5.3-flash",
            "workbuddy/glm-5.2",
            "qwen-flash",
            "gemini-2.5-pro",
            "gemini-2.0-flash",
            "gemini-1.5-pro",
            "gemini-exp-1206",
            "agy-cli/gemini-3.1-flash-image",
        ] {
            let body = build_chat_body(
                "openai",
                "http://127.0.0.1:3425/v1",
                model,
                messages(),
                256,
                0.3,
                false,
            );

            assert!(body.get("reasoning_effort").is_none(), "{model}");
        }
    }

    #[test]
    fn slow_reasoning_apis_get_a_longer_timeout_without_a_new_setting() {
        assert_eq!(
            request_timeout("openai", "https://api.openai.com/v1", "gpt-5"),
            Duration::from_secs(60)
        );
        assert_eq!(
            request_timeout(
                "claude",
                "https://api.anthropic.com/v1",
                "claude-sonnet-4-0"
            ),
            Duration::from_secs(60)
        );
        assert_eq!(
            request_timeout(
                "openrouter",
                "https://openrouter.ai/api/v1",
                "gemini-2.5-flash"
            ),
            Duration::from_secs(30)
        );
    }

    #[test]
    fn long_transcripts_get_time_to_stream_their_polished_text() {
        assert_eq!(transcript_time_budget("今天天气不错"), Duration::ZERO);
        // About ten minutes of dictation.
        assert_eq!(
            transcript_time_budget(&"字".repeat(3000)),
            Duration::from_secs(60)
        );
    }

    #[test]
    fn auth_headers_match_native_anthropic_and_openai_protocols() {
        let anthropic = apply_auth_headers(
            reqwest::Client::new().post("https://api.anthropic.com/v1/messages"),
            "claude",
            "https://api.anthropic.com/v1",
            "anthropic-key",
        )
        .build()
        .unwrap();
        assert_eq!(anthropic.headers()["x-api-key"], "anthropic-key");
        assert_eq!(anthropic.headers()["anthropic-version"], ANTHROPIC_VERSION);
        assert!(anthropic.headers().get("Authorization").is_none());

        let openai = apply_auth_headers(
            reqwest::Client::new().post("https://api.openai.com/v1/chat/completions"),
            "openai",
            "https://api.openai.com/v1",
            "openai-key",
        )
        .build()
        .unwrap();
        assert_eq!(openai.headers()["Authorization"], "Bearer openai-key");
    }

    #[test]
    fn response_parsers_support_anthropic_json_and_streaming_events() {
        let response = json!({
            "content": [
                {"type": "text", "text": "Hello"},
                {"type": "text", "text": " world"}
            ]
        });
        assert_eq!(
            response_text(LlmApiKind::AnthropicMessages, &response),
            "Hello world"
        );

        let event = parse_stream_event(
            LlmApiKind::AnthropicMessages,
            &json!({
                "type": "content_block_delta",
                "delta": {"type": "text_delta", "text": "Hello"}
            }),
        );
        assert_eq!(event.text.as_deref(), Some("Hello"));
        assert!(!event.done);
    }

    #[test]
    fn reasoning_content_is_never_returned_as_the_answer() {
        let thinking = "We need answer only polished text. Need parse.";
        let response = json!({
            "choices": [{"message": {"content": "", "reasoning_content": thinking}}]
        });
        assert_eq!(response_text(LlmApiKind::OpenAiCompatible, &response), "");
        assert_eq!(
            response_reasoning(LlmApiKind::OpenAiCompatible, &response),
            thinking
        );

        let event = parse_stream_event(
            LlmApiKind::OpenAiCompatible,
            &json!({"choices": [{"delta": {"reasoning_content": thinking}}]}),
        );
        assert_eq!(event.text, None);
        assert_eq!(event.reasoning.as_deref(), Some(thinking));
    }
}
