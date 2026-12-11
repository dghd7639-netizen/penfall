use async_trait::async_trait;
use futures_util::StreamExt;
use reqwest::{Client, RequestBuilder, Response};
use std::time::{Duration, Instant};

use crate::error::AppError;

use super::{
    prompt, protocol, ChunkCallback, LlmConfig, LlmProvider, PolishRequest, PolishResponse,
};

pub struct OpenAiProvider {
    client: Client,
}

impl Default for OpenAiProvider {
    fn default() -> Self {
        Self::new()
    }
}

impl OpenAiProvider {
    pub fn new() -> Self {
        Self {
            client: Client::builder()
                .connect_timeout(super::CONNECT_TIMEOUT)
                .build()
                .unwrap_or_default(),
        }
    }

    pub fn with_client(client: Client) -> Self {
        Self { client }
    }
}

#[async_trait]
impl LlmProvider for OpenAiProvider {
    async fn polish(
        &self,
        config: &LlmConfig,
        req: &PolishRequest,
        on_chunk: Option<&ChunkCallback>,
    ) -> Result<PolishResponse, AppError> {
        let has_selected_text = req
            .selected_text
            .as_ref()
            .is_some_and(|s| !s.trim().is_empty());

        let system_prompt = prompt::build_context_system_prompt(prompt::ContextPromptOptions {
            context: &req.context,
            dictionary: &req.dictionary,
            correction_rules: &req.correction_rules,
            polish_style: &req.polish_style,
            personal_style_prompt: "",
            mapped_scene_prompt: &req.mapped_scene_prompt,
            active_scene_prompt: &req.active_scene_prompt,
            polish_custom_prompt: &req.polish_custom_prompt,
            translate_enabled: req.translate_enabled,
            target_lang: &req.target_lang,
            has_selected_text,
            voice_intent: Some(&req.voice_intent),
            transcript: &req.raw_text,
            selected_text: req.selected_text.as_deref().unwrap_or_default(),
        });

        let mut messages = vec![serde_json::json!({ "role": "system", "content": system_prompt })];
        if has_selected_text {
            messages.push(serde_json::json!({
                "role": "user",
                "content": format!("<selected_text>\n{}\n</selected_text>", req.selected_text.as_ref().unwrap())
            }));
        }
        messages.push(serde_json::json!({
            "role": "user",
            "content": format!("<transcription>\n{}\n</transcription>", req.raw_text)
        }));

        let api_kind = protocol::detect_api_kind(&config.provider, &config.base_url);
        let endpoint = protocol::chat_endpoint(&config.provider, &config.base_url)
            .map_err(AppError::Config)?;
        let mut body = protocol::build_chat_body(
            &config.provider,
            &config.base_url,
            &config.model,
            messages,
            config.max_tokens,
            config.temperature,
            on_chunk.is_some(),
        );

        // GLM-4.7/4.5/5 default to thinking mode, but without explicitly enabling it
        // the API may return content in reasoning_content only, leaving content empty.
        // Explicitly enable thinking so both fields are properly populated.
        // Thinking mode also requires temperature >= 0.6 (recommended 1.0).
        if config.model.starts_with("glm-") {
            if let Some(obj) = body.as_object_mut() {
                obj.insert(
                    "thinking".to_string(),
                    serde_json::json!({"type": "enabled"}),
                );
                obj.insert("temperature".to_string(), serde_json::json!(1.0));
                obj.insert("top_p".to_string(), serde_json::json!(0.95));
            }
        }

        let budget = protocol::request_timeout(&config.provider, &config.base_url, &config.model)
            + protocol::transcript_time_budget(&req.raw_text);
        let response = send_with_retry(budget, || {
            let request = self
                .client
                .post(&endpoint)
                .header("Content-Type", "application/json");
            protocol::apply_auth_headers(
                request,
                &config.provider,
                &config.base_url,
                &config.api_key,
            )
            .json(&body)
        })
        .await?;

        if let Some(callback) = on_chunk {
            // Streaming mode
            let mut full_text = String::new();
            let mut reasoning_chars = 0usize;
            let mut stream = response.bytes_stream();

            let mut buffer = String::new();
            let mut stream_done = false;
            while !stream_done {
                let Some(chunk) = stream.next().await else {
                    break;
                };
                let chunk = chunk?;
                buffer.push_str(&String::from_utf8_lossy(&chunk));

                // Process SSE lines
                while let Some(line_end) = buffer.find('\n') {
                    let line = buffer[..line_end].trim().to_string();
                    buffer = buffer[line_end + 1..].to_string();

                    if let Some(data) = line.strip_prefix("data: ") {
                        if data == "[DONE]" {
                            stream_done = true;
                            break;
                        }
                        if let Ok(v) = serde_json::from_str::<serde_json::Value>(data) {
                            let event = protocol::parse_stream_event(api_kind, &v);
                            if let Some(error) = event.error {
                                return Err(AppError::Config(error));
                            }
                            if let Some(content) = event.text {
                                if !content.is_empty() {
                                    full_text.push_str(&content);
                                    callback(&content);
                                }
                            }

                            // Only counted for diagnostics: reasoning_content is the
                            // model's thinking, never the polished text.
                            if let Some(rc) = event.reasoning {
                                reasoning_chars += rc.chars().count();
                            }
                            stream_done = event.done;
                        }
                    }
                }
            }

            if full_text.trim().is_empty() {
                // Typically a reasoning model that spent the whole token budget
                // thinking. Fail so the pipeline outputs the raw transcript instead.
                tracing::warn!(
                    "LLM streaming returned no content ({} chars of reasoning_content)",
                    reasoning_chars
                );
                return Err(empty_answer_error(reasoning_chars));
            }

            Ok(PolishResponse {
                polished_text: full_text,
            })
        } else {
            // Non-streaming mode
            let v: serde_json::Value = response.json().await?;
            let text = protocol::response_text(api_kind, &v);

            if text.trim().is_empty() {
                let reasoning_chars = protocol::response_reasoning(api_kind, &v).chars().count();
                tracing::warn!(
                    "LLM non-streaming returned no content ({} chars of reasoning_content)",
                    reasoning_chars
                );
                return Err(empty_answer_error(reasoning_chars));
            }

            Ok(PolishResponse {
                polished_text: text,
            })
        }
    }

    fn name(&self) -> &str {
        "OpenAI"
    }
}

/// Sends the polish request, retrying only when the model never saw it.
///
/// Connection failures (refused, DNS, the client's connect timeout) and 5xx
/// replies are retried with 1s/2s backoff. A timeout while waiting for the reply
/// is not: some gateways send no headers until the whole answer is ready, and
/// asking again would only make the user wait several times as long before the
/// pipeline falls back to the raw text. All attempts, including streaming the
/// reply, share one `budget`.
async fn send_with_retry(
    budget: Duration,
    build: impl Fn() -> RequestBuilder,
) -> Result<Response, AppError> {
    const MAX_ATTEMPTS: u32 = 3;
    let deadline = Instant::now() + budget;
    let mut attempt = 1u32;
    loop {
        let remaining = deadline.saturating_duration_since(Instant::now());
        let error = match build().timeout(remaining).send().await {
            Ok(resp) if resp.status().is_success() => return Ok(resp),
            Ok(resp) if resp.status().is_server_error() => {
                tracing::warn!(
                    "LLM server error {} (attempt {attempt}/{MAX_ATTEMPTS})",
                    resp.status()
                );
                api_error(resp).await
            }
            Ok(resp) => return Err(api_error(resp).await),
            // Checked before is_timeout: a connect timeout is both.
            Err(e) if e.is_connect() => {
                tracing::warn!("LLM connection failed (attempt {attempt}/{MAX_ATTEMPTS})");
                e.into()
            }
            Err(e) if e.is_timeout() => {
                tracing::warn!(
                    "LLM reply timed out after {:.1}s, not retrying",
                    budget.as_secs_f64()
                );
                return Err(AppError::Timeout(budget));
            }
            Err(e) => return Err(e.into()),
        };
        let backoff = Duration::from_secs(1 << (attempt - 1));
        if attempt >= MAX_ATTEMPTS || Instant::now() + backoff >= deadline {
            return Err(error);
        }
        attempt += 1;
        tokio::time::sleep(backoff).await;
    }
}

async fn api_error(resp: Response) -> AppError {
    let status = resp.status();
    let text = resp.text().await.unwrap_or_default();
    AppError::Api {
        status: status.as_u16(),
        body: shortened_error_body(&text),
    }
}

/// Keeps about 200 bytes of the body, plus any quota wording or reset time from the part
/// that was cut, so a long body still counts as a quota error with its reset time.
fn shortened_error_body(text: &str) -> String {
    // Truncate at a valid UTF-8 char boundary to avoid panic on multi-byte chars
    let truncate_at = text
        .char_indices()
        .take_while(|&(i, _)| i < 200)
        .last()
        .map(|(i, c)| i + c.len_utf8())
        .unwrap_or(text.len());
    let mut body = text[..truncate_at].to_string();
    if let Some(markers) = super::polish_fallback::quota_markers(&text[truncate_at..]) {
        body.push_str(" … ");
        body.push_str(&markers);
    }
    body
}

fn empty_answer_error(reasoning_chars: usize) -> AppError {
    if reasoning_chars > 0 {
        AppError::Config(format!(
            "the model only returned its reasoning ({reasoning_chars} chars) and no polished text; \
             use a non-reasoning model or lower its reasoning effort"
        ))
    } else {
        AppError::Config("the model returned no polished text".to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::{Arc, Mutex};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::{TcpListener, TcpStream};

    #[test]
    fn quota_wording_after_the_cut_still_counts_as_quota() {
        use crate::llm::polish_fallback::{
            polish_error_summary, polish_failure_kind, PolishFailureKind,
        };
        let text = format!(
            r#"{{"request_id":"{}","error":{{"type":"insufficient_quota","message":"Resets in 2h5m."}}}}"#,
            "x".repeat(300)
        );
        let error = AppError::Api {
            status: 429,
            body: shortened_error_body(&text),
        };
        assert_eq!(polish_failure_kind(&error), PolishFailureKind::Quota);
        assert_eq!(
            polish_error_summary(&error),
            "Quota (HTTP 429, resets in 2h5m)"
        );
        // A short body is kept as it is.
        assert_eq!(shortened_error_body("rate limited"), "rate limited");
    }

    /// Reads the headers and the JSON body (sent with Content-Length).
    async fn read_request(socket: &mut TcpStream) -> String {
        let mut request = Vec::new();
        let mut buf = [0u8; 4096];
        loop {
            let n = socket.read(&mut buf).await.unwrap();
            request.extend_from_slice(&buf[..n]);
            let text = String::from_utf8_lossy(&request);
            if let Some(end) = text.find("\r\n\r\n") {
                let length = text[..end]
                    .lines()
                    .find_map(|line| {
                        line.to_ascii_lowercase()
                            .strip_prefix("content-length:")
                            .map(|v| v.trim().parse::<usize>().unwrap())
                    })
                    .unwrap_or(0);
                if request.len() >= end + 4 + length {
                    break;
                }
            }
            if n == 0 {
                break;
            }
        }
        String::from_utf8(request).unwrap()
    }

    /// Serves one OpenAI-compatible streaming reply made of the given SSE events.
    async fn serve_stream(events: &[serde_json::Value]) -> String {
        let mut body = String::new();
        for event in events {
            body.push_str(&format!("data: {event}\n\n"));
        }
        body.push_str("data: [DONE]\n\n");

        let (url, _) = serve_response("200 OK", "text/event-stream", body).await;
        url
    }

    async fn serve_response(
        status: &'static str,
        content_type: &'static str,
        body: String,
    ) -> (String, tokio::task::JoinHandle<String>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let request = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            let request = read_request(&mut socket).await;
            let response = format!(
                "HTTP/1.1 {status}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                body.len(),
                body
            );
            socket.write_all(response.as_bytes()).await.unwrap();
            socket.shutdown().await.ok();
            request
        });
        (format!("http://{addr}/v1/chat/completions"), request)
    }

    fn config(base_url: String) -> LlmConfig {
        LlmConfig {
            provider: "openai-compatible".to_string(),
            api_key: String::new(),
            model: "gpt-5.5".to_string(),
            base_url,
            max_tokens: 4096,
            temperature: 0.3,
        }
    }

    fn request() -> PolishRequest {
        PolishRequest {
            raw_text: "把定时任务模型改成 Gemini".to_string(),
            context: crate::app_detector::types::ContextProfile::general_native().summary(),
            dictionary: Vec::new(),
            correction_rules: Vec::new(),
            polish_style: "clean".to_string(),
            mapped_scene_prompt: String::new(),
            active_scene_prompt: String::new(),
            polish_custom_prompt: String::new(),
            translate_enabled: false,
            target_lang: String::new(),
            selected_text: None,
            operation_id: None,
            voice_intent: crate::voice_intent::VoiceIntent {
                kind: crate::voice_intent::VoiceIntentKind::DictateInsert,
                placement: crate::voice_intent::VoiceOutputPlacement::InsertAtCursor,
                confidence: 1.0,
                search_provider: None,
                payload: None,
                grammar_locale: None,
                fallback_reason: None,
            },
        }
    }

    const FAKE_BACKUP_TOKEN: &str = "fake-backup-token";
    async fn polish_against_two_servers(
        backup_status: &'static str,
        backup_body: &str,
    ) -> Result<PolishResponse, AppError> {
        use crate::llm::polish_fallback::{finish_primary_attempt, usable_backup};
        use crate::llm::{client_for, create_provider};

        let (primary_url, primary_request) = serve_response(
            "429 Too Many Requests",
            "application/json",
            r#"{"error":{"message":"Antigravity quota reached"}}"#.to_string(),
        )
        .await;
        let (backup_url, backup_request) =
            serve_response(backup_status, "application/json", backup_body.to_string()).await;
        let primary = config(primary_url);
        let backup = LlmConfig {
            provider: "openai".into(),
            model: "backup-model".into(),
            base_url: backup_url,
            api_key: FAKE_BACKUP_TOKEN.into(),
            ..primary.clone()
        };
        let req = request();
        let client = Client::new();
        let provider = create_provider(
            &primary.provider,
            Some(client_for(&primary.base_url, &client)),
        );
        let on_chunk: ChunkCallback = Box::new(|_| panic!("a 429 has no chunks"));
        let primary_result = provider.polish(&primary, &req, Some(&on_chunk)).await;
        assert!(matches!(
            primary_result,
            Err(AppError::Api { status: 429, .. })
        ));
        let result = finish_primary_attempt(
            primary_result,
            usable_backup(Some(&backup), false, false),
            &req,
            &client,
        )
        .await;

        let primary_http = primary_request.await.unwrap();
        let backup_http = tokio::time::timeout(Duration::from_secs(2), backup_request)
            .await
            .expect("backup server must receive the request")
            .unwrap();
        let (_, primary_body) = primary_http.split_once("\r\n\r\n").unwrap();
        let (headers, backup_body) = backup_http.split_once("\r\n\r\n").unwrap();
        let primary_json: serde_json::Value = serde_json::from_str(primary_body).unwrap();
        let backup_json: serde_json::Value = serde_json::from_str(backup_body).unwrap();
        assert!(headers
            .to_ascii_lowercase()
            .contains(&format!("authorization: bearer {FAKE_BACKUP_TOKEN}")));
        assert_eq!(backup_json["model"], "backup-model");
        assert_eq!(backup_json["stream"], false);
        assert_eq!(backup_json["messages"], primary_json["messages"]);
        result
    }

    #[tokio::test]
    async fn polish_uses_backup_answer_after_primary_quota() {
        let result = polish_against_two_servers(
            "200 OK",
            r#"{"choices":[{"message":{"content":"备用模型的润色结果"}}]}"#,
        )
        .await
        .unwrap();
        assert_eq!(result.polished_text, "备用模型的润色结果");
    }

    #[tokio::test]
    async fn polish_returns_backup_error_when_both_servers_fail() {
        let error =
            polish_against_two_servers("401 Unauthorized", r#"{"error":"invalid backup key"}"#)
                .await
                .unwrap_err();
        assert!(
            matches!(error, AppError::Api { status: 401, body } if body.contains("invalid backup key"))
        );
    }

    async fn polish_streaming(events: &[serde_json::Value]) -> (Result<String, AppError>, String) {
        let url = serve_stream(events).await;
        let typed = Arc::new(Mutex::new(String::new()));
        let sink = typed.clone();
        let on_chunk: ChunkCallback = Box::new(move |chunk| sink.lock().unwrap().push_str(chunk));
        let result = OpenAiProvider::new()
            .polish(&config(url), &request(), Some(&on_chunk))
            .await
            .map(|response| response.polished_text);
        let typed = typed.lock().unwrap().clone();
        (result, typed)
    }

    #[tokio::test]
    async fn streamed_reasoning_without_an_answer_fails_instead_of_being_typed() {
        let thinking = serde_json::json!({
            "choices": [{"delta": {"reasoning_content": "We need answer only polished text. Need parse."}}]
        });
        let (result, typed) = polish_streaming(&[thinking.clone(), thinking]).await;

        let error = result.expect_err("reasoning alone must not count as polished text");
        assert!(error.to_string().contains("only returned its reasoning"));
        assert_eq!(typed, "", "nothing may reach the target app");
    }

    #[tokio::test]
    async fn streamed_answer_after_reasoning_returns_only_the_answer() {
        let (result, typed) = polish_streaming(&[
            serde_json::json!({"choices": [{"delta": {"reasoning_content": "Need parse."}}]}),
            serde_json::json!({"choices": [{"delta": {"content": "把定时任务模型"}}]}),
            serde_json::json!({"choices": [{"delta": {"content": "改成 Gemini"}}]}),
        ])
        .await;

        assert_eq!(result.unwrap(), "把定时任务模型改成 Gemini");
        assert_eq!(typed, "把定时任务模型改成 Gemini");
    }

    /// Built the way the app builds it for a local gateway. A plain `Client::new()` would send
    /// the request through the machine's system proxy (reqwest ignores the macOS exceptions
    /// list), and a proxy such as Clash answers for a closed port only after a delay or not at
    /// all, so these tests would depend on the machine they run on.
    fn chat_request(url: &str) -> RequestBuilder {
        crate::llm::client_for(url, &Client::new())
            .post(url)
            .json(&serde_json::json!({"model": "gpt-5.5", "messages": []}))
    }

    /// An address nothing listens on, so connecting is refused.
    async fn closed_port() -> std::net::SocketAddr {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        listener.local_addr().unwrap()
    }

    #[tokio::test]
    async fn a_reply_that_never_comes_is_asked_for_only_once() {
        // Like a gateway that sends no headers until the whole answer is ready.
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!(
            "http://{}/v1/chat/completions",
            listener.local_addr().unwrap()
        );
        let requests = Arc::new(AtomicUsize::new(0));
        let counter = requests.clone();
        tokio::spawn(async move {
            let mut open = Vec::new();
            loop {
                let (mut socket, _) = listener.accept().await.unwrap();
                read_request(&mut socket).await;
                counter.fetch_add(1, Ordering::SeqCst);
                open.push(socket);
            }
        });

        let budget = Duration::from_millis(500);
        let started = Instant::now();
        let error = send_with_retry(budget, || chat_request(&url))
            .await
            .expect_err("a reply that never comes must fail");

        assert!(
            matches!(error, AppError::Timeout(d) if d == budget),
            "{error}"
        );
        assert!(started.elapsed() < budget + Duration::from_millis(500));
        assert_eq!(
            requests.load(Ordering::SeqCst),
            1,
            "the model must be asked once"
        );
    }

    #[tokio::test]
    async fn a_refused_connection_is_retried_until_the_gateway_is_up() {
        let addr = closed_port().await;
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(300)).await;
            let listener = TcpListener::bind(addr).await.unwrap();
            let (mut socket, _) = listener.accept().await.unwrap();
            read_request(&mut socket).await;
            socket
                .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{}")
                .await
                .unwrap();
            socket.shutdown().await.ok();
        });

        let url = format!("http://{addr}/v1/chat/completions");
        let response = send_with_retry(Duration::from_secs(5), || chat_request(&url))
            .await
            .expect("the second attempt reaches the gateway");
        assert_eq!(response.status(), 200);
    }

    #[tokio::test]
    async fn connection_retries_stop_within_the_budget() {
        let url = format!("http://{}/v1/chat/completions", closed_port().await);
        let budget = Duration::from_millis(1500);
        let started = Instant::now();
        let error = send_with_retry(budget, || chat_request(&url))
            .await
            .expect_err("nothing listens");

        assert!(matches!(error, AppError::Network(_)), "{error}");
        // One 1s backoff fits in the budget, the 2s one does not.
        assert!(started.elapsed() < budget);
    }
}
