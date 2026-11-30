//! Alibaba Cloud Model Studio `qwen-audio-3.0-asr-flash-streaming` (task-based WebSocket
//! protocol shared with Fun-ASR realtime: `run-task` / `result-generated` / `finish-task`).
//!
//! Unlike the older `qwen3-asr-flash-realtime` client, this endpoint lives on a per-workspace
//! host, so the connection needs both a region and the user's Workspace ID. Both arrive in
//! `SttConfig::provider_region` as `"<region>/<workspace id>"` (see [`region_setting`]).

use std::{collections::HashSet, time::Duration};

use async_trait::async_trait;
use futures_util::{SinkExt, StreamExt};
use tokio_tungstenite::{
    connect_async,
    tungstenite::{Error as WsError, Message},
};
use uuid::Uuid;

use crate::error::AppError;

use super::aliyun_qwen3_asr::{
    ALIYUN_QWEN3_ASR_REGION_CHINA_MAINLAND, ALIYUN_QWEN3_ASR_REGION_INTERNATIONAL,
};
use super::{SttConfig, SttProvider, TranscriptEvent};

type WsStream =
    tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

pub const ALIYUN_QWEN_AUDIO_PROVIDER: &str = "aliyun-qwen-audio";
/// Strongest ordinary hot word weight (1 to 5).
const HOTWORD_WEIGHT: u32 = 5;
pub const ALIYUN_QWEN_AUDIO_MODEL: &str = "qwen-audio-3.0-asr-flash-streaming";
/// 100 ms of 16 kHz 16-bit mono PCM.
const AUDIO_CHUNK_BYTES: usize = 3200;
const TASK_START_TIMEOUT: Duration = Duration::from_secs(5);
const FINISH_RESPONSE_TIMEOUT: Duration = Duration::from_secs(8);

/// Packs the region and Workspace ID for `SttConfig::provider_region`.
pub fn region_setting(region: &str, workspace_id: &str) -> String {
    format!("{}/{}", region.trim(), workspace_id.trim())
}

/// Accepts the bare Workspace ID and also a pasted API host or WebSocket URL (with or without
/// `<...>` placeholders), and returns just the ID.
fn workspace_label(input: &str) -> &str {
    let input = input.trim();
    let input = input.split_once("://").map_or(input, |(_, rest)| rest);
    let input = input.split('/').next().unwrap_or_default();
    let input = input.trim_matches(|c| c == '<' || c == '>' || c == ' ');
    let label = input.split('.').next().unwrap_or_default();
    label.trim_matches(|c| c == '<' || c == '>')
}

/// Parses a [`region_setting`] value into `(canonical_region, region_host, workspace_id)`.
pub(crate) fn parse_region_workspace(
    region_setting: Option<&str>,
) -> Result<(&'static str, &'static str, &str), AppError> {
    let (region, workspace) = region_setting
        .unwrap_or_default()
        .split_once('/')
        .unwrap_or((region_setting.unwrap_or_default(), ""));
    // `split_once` keeps everything after the first '/', so a pasted URL stays intact.
    let workspace = workspace_label(workspace);
    if workspace.is_empty() {
        return Err(AppError::Config(
            "Qwen-Audio streaming needs your Workspace ID. Enter it in the speech settings."
                .to_string(),
        ));
    }
    if !workspace
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
    {
        return Err(AppError::Config(
            "The Workspace ID may only contain letters, digits, '-' and '_'.".to_string(),
        ));
    }
    let (canonical_region, region_host) = match region.trim() {
        ALIYUN_QWEN3_ASR_REGION_INTERNATIONAL => {
            (ALIYUN_QWEN3_ASR_REGION_INTERNATIONAL, "ap-southeast-1")
        }
        ALIYUN_QWEN3_ASR_REGION_CHINA_MAINLAND | "" => {
            (ALIYUN_QWEN3_ASR_REGION_CHINA_MAINLAND, "cn-beijing")
        }
        other => {
            return Err(AppError::Config(format!(
                "Unknown Qwen-Audio region: {other}"
            )))
        }
    };
    Ok((canonical_region, region_host, workspace))
}

/// Builds the WebSocket URL from a [`region_setting`] value.
pub fn endpoint_url(region_setting: Option<&str>) -> Result<String, AppError> {
    let (_, region_host, workspace) = parse_region_workspace(region_setting)?;
    Ok(format!(
        "wss://{workspace}.{region_host}.maas.aliyuncs.com/api-ws/v1/inference"
    ))
}

#[derive(Debug, PartialEq)]
enum ServerEvent {
    TaskStarted,
    TaskFinished,
    Sentence {
        id: Option<i64>,
        text: String,
        ended: bool,
    },
    Failed(String),
    Ignored,
}

fn parse_server_message(text: &str) -> Result<ServerEvent, AppError> {
    let value: serde_json::Value =
        serde_json::from_str(text).map_err(|error| AppError::Config(error.to_string()))?;
    match value["header"]["event"].as_str().unwrap_or_default() {
        "task-started" => Ok(ServerEvent::TaskStarted),
        "task-finished" => Ok(ServerEvent::TaskFinished),
        "task-failed" => {
            let code = value["header"]["error_code"].as_str().unwrap_or("UNKNOWN");
            let message = value["header"]["error_message"]
                .as_str()
                .unwrap_or("Unknown Qwen-Audio streaming error");
            Ok(ServerEvent::Failed(format!("{code}: {message}")))
        }
        "result-generated" => {
            let sentence = &value["payload"]["output"]["sentence"];
            if sentence["heartbeat"].as_bool() == Some(true) {
                return Ok(ServerEvent::Ignored);
            }
            let text = sentence["text"].as_str().unwrap_or_default().to_string();
            if text.trim().is_empty() {
                return Ok(ServerEvent::Ignored);
            }
            Ok(ServerEvent::Sentence {
                id: sentence["sentence_id"].as_i64(),
                text,
                ended: sentence["sentence_end"].as_bool().unwrap_or(false),
            })
        }
        _ => Ok(ServerEvent::Ignored),
    }
}

fn map_connect_error(error: WsError) -> AppError {
    match error {
        WsError::Http(response) if response.status() == 401 || response.status() == 403 => {
            AppError::Auth("Qwen-Audio streaming authentication failed. Check the API key, the Workspace ID and the selected region.".to_string())
        }
        WsError::Http(response) => AppError::Api {
            status: response.status().as_u16(),
            body: response.status().to_string(),
        },
        other => AppError::Network(other.to_string()),
    }
}

pub struct AliyunQwenAudioProvider {
    ws: Option<WsStream>,
    task_id: String,
    pending_audio: Vec<u8>,
    sent_audio_bytes: usize,
    finished_sentence_ids: HashSet<i64>,
    rejected_vocabulary: bool,
    #[cfg(test)]
    url_override: Option<String>,
}

impl Default for AliyunQwenAudioProvider {
    fn default() -> Self {
        Self::new()
    }
}

impl AliyunQwenAudioProvider {
    pub fn new() -> Self {
        Self {
            ws: None,
            task_id: String::new(),
            pending_audio: Vec::with_capacity(AUDIO_CHUNK_BYTES),
            sent_audio_bytes: 0,
            finished_sentence_ids: HashSet::new(),
            rejected_vocabulary: false,
            #[cfg(test)]
            url_override: None,
        }
    }

    pub async fn close_probe(&mut self) {
        if let Some(mut ws) = self.ws.take() {
            let _ = ws.close(None).await;
        }
    }

    fn build_request(url: &str, api_key: &str) -> Result<http::Request<()>, AppError> {
        let uri = url
            .parse::<http::Uri>()
            .map_err(|error| AppError::Config(error.to_string()))?;
        let host = uri
            .authority()
            .map(http::uri::Authority::as_str)
            .ok_or_else(|| AppError::Config("Qwen-Audio endpoint has no host".to_string()))?;
        http::Request::builder()
            .uri(uri.clone())
            .header("Authorization", format!("Bearer {api_key}"))
            .header("User-Agent", "OpenTypeless/1")
            .header("Host", host)
            .header("Connection", "Upgrade")
            .header("Upgrade", "websocket")
            .header("Sec-WebSocket-Version", "13")
            .header(
                "Sec-WebSocket-Key",
                tokio_tungstenite::tungstenite::handshake::client::generate_key(),
            )
            .body(())
            .map_err(|error| AppError::Config(error.to_string()))
    }

    fn run_task_message(
        &self,
        sample_rate: u32,
        model: Option<&str>,
        hotwords: &[String],
        vocabulary_id: Option<&str>,
    ) -> serde_json::Value {
        let model = model
            .filter(|m| !m.is_empty())
            .unwrap_or(ALIYUN_QWEN_AUDIO_MODEL);
        let mut message = serde_json::json!({
            "header": {
                "action": "run-task",
                "task_id": self.task_id,
                "streaming": "duplex"
            },
            "payload": {
                "task_group": "audio",
                "task": "asr",
                "function": "recognition",
                "model": model,
                "parameters": {
                    "format": "pcm",
                    "sample_rate": sample_rate
                },
                "input": {}
            }
        });
        // Instant hot words are a Qwen-Audio 3.x setting; Fun-ASR and Paraformer share this
        // message but only take a list created in advance.
        if model.starts_with("qwen-audio-3.") && !hotwords.is_empty() {
            let vocabulary: serde_json::Map<String, serde_json::Value> = hotwords
                .iter()
                .map(|word| (word.clone(), serde_json::json!(HOTWORD_WEIGHT)))
                .collect();
            message["payload"]["parameters"]["vocabulary"] = vocabulary.into();
        } else if super::aliyun_vocabulary::uses_vocabulary_list(Some(model)) {
            if let Some(id) = vocabulary_id.filter(|id| !id.is_empty()) {
                message["payload"]["parameters"]["vocabulary_id"] = id.into();
            }
        }
        message
    }

    fn finish_task_message(&self) -> serde_json::Value {
        serde_json::json!({
            "header": {
                "action": "finish-task",
                "task_id": self.task_id,
                "streaming": "duplex"
            },
            "payload": { "input": {} }
        })
    }

    async fn send_text(ws: &mut WsStream, value: serde_json::Value) -> Result<(), AppError> {
        ws.send(Message::Text(value.to_string()))
            .await
            .map_err(|error| AppError::Network(error.to_string()))
    }

    /// A rejected task may close the socket, so every attempt starts with a fresh connection.
    async fn start_task(
        &mut self,
        url: &str,
        api_key: &str,
        config: &SttConfig,
        vocabulary_id: Option<&str>,
    ) -> Result<Option<String>, AppError> {
        let request = Self::build_request(url, api_key)?;
        let (mut ws, _) = connect_async(request).await.map_err(map_connect_error)?;
        self.task_id = Uuid::new_v4().simple().to_string();
        let run_task = self.run_task_message(
            config.sample_rate,
            config.model.as_deref(),
            &config.hotwords,
            vocabulary_id,
        );
        Self::send_text(&mut ws, run_task).await?;

        loop {
            let next = tokio::time::timeout(TASK_START_TIMEOUT, ws.next())
                .await
                .map_err(|_| {
                    AppError::Network("Qwen-Audio streaming task start timed out".to_string())
                })?;
            match next {
                Some(Ok(Message::Text(text))) => match parse_server_message(&text)? {
                    ServerEvent::TaskStarted => {
                        self.ws = Some(ws);
                        return Ok(None);
                    }
                    ServerEvent::Failed(message) => return Ok(Some(message)),
                    _ => {}
                },
                Some(Ok(Message::Close(_))) | None => {
                    return Err(AppError::Network(
                        "Qwen-Audio streaming closed before the task started".to_string(),
                    ));
                }
                Some(Err(error)) => return Err(AppError::Network(error.to_string())),
                _ => {}
            }
        }
    }

    async fn send_audio_frame(&mut self, audio: Vec<u8>) -> Result<(), AppError> {
        self.sent_audio_bytes += audio.len();
        let ws = self.ws.as_mut().ok_or_else(|| {
            AppError::Network("Qwen-Audio streaming is not connected".to_string())
        })?;
        ws.send(Message::Binary(audio))
            .await
            .map_err(|error| AppError::Network(error.to_string()))
    }

    /// Records a finished sentence once; `false` when it was already delivered.
    fn mark_finished(&mut self, id: Option<i64>) -> bool {
        id.is_none_or(|id| self.finished_sentence_ids.insert(id))
    }
}

#[async_trait]
impl SttProvider for AliyunQwenAudioProvider {
    async fn connect(&mut self, config: &SttConfig) -> Result<(), AppError> {
        crate::commands::stt::validate_aliyun_model_region(
            config.model.as_deref(),
            config.provider_region.as_deref(),
        )
        .map_err(AppError::Config)?;
        let api_key = config.api_key.trim();
        if api_key.is_empty() {
            return Err(AppError::Auth(
                "Qwen-Audio streaming API key is empty".to_string(),
            ));
        }
        let url = endpoint_url(config.provider_region.as_deref())?;
        #[cfg(test)]
        let url = self.url_override.clone().unwrap_or(url);
        self.ws = None;
        self.pending_audio.clear();
        self.sent_audio_bytes = 0;
        self.finished_sentence_ids.clear();
        self.rejected_vocabulary = false;

        let vocabulary_id = config.vocabulary_id.as_deref().filter(|id| {
            !id.is_empty()
                && super::aliyun_vocabulary::uses_vocabulary_list(config.model.as_deref())
        });
        if let Some(message) = self
            .start_task(&url, api_key, config, vocabulary_id)
            .await?
        {
            if vocabulary_id.is_none() {
                return Err(AppError::Config(message));
            }
            self.rejected_vocabulary = true;
            tracing::info!("Aliyun hot word list rejected during startup; retrying without it");
            if let Some(message) = self.start_task(&url, api_key, config, None).await? {
                return Err(AppError::Config(message));
            }
        }
        tracing::info!("Aliyun Qwen-Audio streaming task started");
        Ok(())
    }

    fn rejected_vocabulary(&self) -> bool {
        self.rejected_vocabulary
    }

    async fn send_audio(&mut self, chunk: &[u8]) -> Result<(), AppError> {
        self.pending_audio.extend_from_slice(chunk);
        while self.pending_audio.len() >= AUDIO_CHUNK_BYTES {
            let audio: Vec<u8> = self.pending_audio.drain(..AUDIO_CHUNK_BYTES).collect();
            self.send_audio_frame(audio).await?;
        }
        Ok(())
    }

    async fn recv_transcript(&mut self) -> Result<Option<TranscriptEvent>, AppError> {
        let Some(ws) = self.ws.as_mut() else {
            // Closed: never resolve, so the caller keeps serving audio and abort.
            return std::future::pending().await;
        };
        match ws.next().await {
            Some(Ok(Message::Text(text))) => match parse_server_message(&text)? {
                ServerEvent::Sentence { id, text, ended } => {
                    if ended {
                        if !self.mark_finished(id) {
                            return Ok(None);
                        }
                        Ok(Some(TranscriptEvent::Final {
                            text,
                            confidence: 1.0,
                        }))
                    } else {
                        Ok(Some(TranscriptEvent::Partial { text }))
                    }
                }
                ServerEvent::Failed(message) => Ok(Some(TranscriptEvent::Error { message })),
                _ => Ok(None),
            },
            Some(Ok(Message::Close(frame))) => {
                tracing::warn!("Qwen-Audio server closed the session mid-recording: {frame:?}");
                self.ws = None;
                Ok(None)
            }
            None => {
                tracing::warn!("Qwen-Audio stream ended mid-recording");
                self.ws = None;
                Ok(None)
            }
            Some(Err(error)) => Ok(Some(TranscriptEvent::Error {
                message: error.to_string(),
            })),
            _ => Ok(None),
        }
    }

    async fn disconnect(&mut self) -> Result<Option<String>, AppError> {
        if !self.pending_audio.is_empty() {
            let audio = std::mem::take(&mut self.pending_audio);
            self.send_audio_frame(audio).await?;
        }
        let Some(mut ws) = self.ws.take() else {
            tracing::warn!("Qwen-Audio disconnect without a connection");
            return Ok(None);
        };
        let started = tokio::time::Instant::now();
        tracing::info!(
            "Qwen-Audio finishing: {:.1}s of audio sent, {} sentence(s) finished so far",
            self.sent_audio_bytes as f64 / 32_000.0,
            self.finished_sentence_ids.len()
        );
        Self::send_text(&mut ws, self.finish_task_message()).await?;

        let deadline = started + FINISH_RESPONSE_TIMEOUT;
        let mut final_texts = Vec::new();
        // The last unfinished sentence, kept when its final never arrives.
        let mut live: Option<String> = None;
        while tokio::time::Instant::now() < deadline {
            let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
            match tokio::time::timeout(remaining, ws.next()).await {
                Ok(Some(Ok(Message::Text(text)))) => match parse_server_message(&text)? {
                    ServerEvent::TaskFinished => break,
                    ServerEvent::Sentence { id, text, ended } => {
                        if ended {
                            live = None;
                            if self.mark_finished(id) {
                                final_texts.push(text);
                            }
                        } else {
                            live = Some(text);
                        }
                    }
                    ServerEvent::Failed(message) => return Err(AppError::Config(message)),
                    _ => {}
                },
                Ok(Some(Ok(Message::Close(frame)))) => {
                    tracing::warn!("Qwen-Audio closed before task-finished: {frame:?}");
                    break;
                }
                Ok(None) => {
                    tracing::warn!("Qwen-Audio stream ended before task-finished");
                    break;
                }
                Err(_) => {
                    tracing::warn!(
                        "Qwen-Audio gave no task-finished within {}s",
                        FINISH_RESPONSE_TIMEOUT.as_secs()
                    );
                    break;
                }
                Ok(Some(Ok(_))) => {}
                Ok(Some(Err(error))) => return Err(AppError::Network(error.to_string())),
            }
        }
        let _ = ws.close(None).await;
        if let Some(text) = live {
            tracing::warn!("Qwen-Audio kept the live text of a sentence that never got a final");
            final_texts.push(text);
        }
        tracing::info!(
            "Aliyun Qwen-Audio disconnected after {}ms with {} final segment(s)",
            started.elapsed().as_millis(),
            final_texts.len()
        );
        Ok((!final_texts.is_empty()).then(|| final_texts.join(" ")))
    }

    fn name(&self) -> &str {
        "Aliyun Qwen-Audio Streaming ASR"
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::net::TcpListener;
    use tokio_tungstenite::accept_async;

    #[test]
    fn builds_the_workspace_endpoint_for_each_region() {
        assert_eq!(
            endpoint_url(Some(&region_setting("china-mainland", " ws-abc123 "))).unwrap(),
            "wss://ws-abc123.cn-beijing.maas.aliyuncs.com/api-ws/v1/inference"
        );
        assert_eq!(
            endpoint_url(Some(&region_setting("international", "ws-abc123"))).unwrap(),
            "wss://ws-abc123.ap-southeast-1.maas.aliyuncs.com/api-ws/v1/inference"
        );
    }

    #[test]
    fn extracts_the_id_from_a_pasted_host_or_url() {
        let expected = "wss://llm-abc.cn-beijing.maas.aliyuncs.com/api-ws/v1/inference";
        for pasted in [
            "llm-abc",
            "llm-abc.cn-beijing.maas.aliyuncs.com",
            "wss://llm-abc.cn-beijing.maas.aliyuncs.com/api-ws/v1/inference",
            "wss://<llm-abc>.cn-beijing.maas.aliyuncs.com/api-ws/v1/inference",
        ] {
            assert_eq!(
                endpoint_url(Some(&format!("china-mainland/{pasted}"))).unwrap(),
                expected,
                "{pasted}"
            );
        }
    }

    #[test]
    fn rejects_a_missing_or_unsafe_workspace_id() {
        assert!(endpoint_url(None).is_err());
        assert!(endpoint_url(Some("china-mainland/")).is_err());
        assert!(endpoint_url(Some("china-mainland/a b")).is_err());
        assert!(endpoint_url(Some("china-mainland/wss://")).is_err());
        assert!(endpoint_url(Some("mars/ws-1")).is_err());
    }

    #[test]
    fn parses_task_events() {
        assert_eq!(
            parse_server_message(r#"{"header":{"event":"task-started"},"payload":{}}"#).unwrap(),
            ServerEvent::TaskStarted
        );
        assert_eq!(
            parse_server_message(
                r#"{"header":{"event":"result-generated"},"payload":{"output":{"sentence":{"text":"你好","sentence_end":true,"sentence_id":2}}}}"#
            )
            .unwrap(),
            ServerEvent::Sentence {
                id: Some(2),
                text: "你好".to_string(),
                ended: true
            }
        );
        assert_eq!(
            parse_server_message(
                r#"{"header":{"event":"task-failed","error_code":"CLIENT_ERROR","error_message":"bad"}}"#
            )
            .unwrap(),
            ServerEvent::Failed("CLIENT_ERROR: bad".to_string())
        );
    }

    #[test]
    fn parses_documented_fun_asr_results_and_ignores_heartbeat() {
        // Alibaba's result-generated final and sentence-start examples.
        let final_event = r#"{
          "header":{"task_id":"2bf83b9a-baeb-4fda-8d9a-xxxxxxxxxxxx","event":"result-generated","attributes":{}},
          "payload":{"output":{"sentence":{"begin_time":170,"end_time":920,"text":"OK, got it.","heartbeat":false,"sentence_end":true,"sentence_id":1,"words":[{"begin_time":170,"end_time":295,"text":"OK","punctuation":","},{"begin_time":295,"end_time":503,"text":"got","punctuation":""},{"begin_time":503,"end_time":711,"text":"it","punctuation":""},{"begin_time":711,"end_time":920,"text":"","punctuation":"."}]}},"usage":{"duration":3}}
        }"#;
        assert_eq!(
            parse_server_message(final_event).unwrap(),
            ServerEvent::Sentence {
                id: Some(1),
                text: "OK, got it.".into(),
                ended: true
            }
        );
        let begin = r#"{"header":{"event":"result-generated"},"payload":{"output":{"sentence":{"begin_time":0,"end_time":null,"text":"","sentence_begin":true,"sentence_end":false,"sentence_id":1,"words":[]}},"usage":null}}"#;
        assert_eq!(parse_server_message(begin).unwrap(), ServerEvent::Ignored);
        let partial = r#"{"header":{"event":"result-generated"},"payload":{"output":{"sentence":{"text":"hello","sentence_end":false,"sentence_id":1,"words":[]}},"usage":null}}"#;
        assert_eq!(
            parse_server_message(partial).unwrap(),
            ServerEvent::Sentence {
                id: Some(1),
                text: "hello".into(),
                ended: false
            }
        );
        let heartbeat = r#"{"header":{"event":"result-generated"},"payload":{"output":{"sentence":{"text":"ignored","heartbeat":true,"sentence_end":true,"sentence_id":0}}}}"#;
        assert_eq!(
            parse_server_message(heartbeat).unwrap(),
            ServerEvent::Ignored
        );
    }

    #[test]
    fn parses_documented_paraformer_result_without_sentence_id() {
        let event = r#"{"header":{"task_id":"2bf83b9a-baeb-4fda-8d9a-xxxxxxxxxxxx","event":"result-generated","attributes":{}},"payload":{"output":{"sentence":{"begin_time":170,"end_time":null,"text":"好，我知道了","heartbeat":false,"sentence_end":true,"words":[{"begin_time":170,"end_time":295,"text":"好","punctuation":"，"}]}},"usage":{"duration":3}}}"#;
        assert_eq!(
            parse_server_message(event).unwrap(),
            ServerEvent::Sentence {
                id: None,
                text: "好，我知道了".into(),
                ended: true
            }
        );
        let partial = r#"{"header":{"event":"result-generated"},"payload":{"output":{"sentence":{"text":"好","heartbeat":false,"sentence_end":false}}}}"#;
        assert_eq!(
            parse_server_message(partial).unwrap(),
            ServerEvent::Sentence {
                id: None,
                text: "好".into(),
                ended: false
            }
        );
    }

    #[tokio::test]
    async fn paraformer_international_fails_before_connecting() {
        let mut provider = AliyunQwenAudioProvider::new();
        let config = SttConfig {
            api_key: "fake-key".into(),
            provider_region: Some(region_setting("international", "ws-test")),
            model: Some("paraformer-realtime-v2".into()),
            ..Default::default()
        };
        let error = provider.connect(&config).await.unwrap_err();
        assert!(
            matches!(&error, AppError::Config(message) if message == "Paraformer is only available in the China (Beijing) region")
        );
    }

    #[test]
    fn instant_hot_words_go_to_qwen_audio_only() {
        let provider = AliyunQwenAudioProvider::new();
        let hotwords = ["hermes".to_string()];
        let message = provider.run_task_message(
            16_000,
            Some("qwen-audio-3.1-asr-flash-streaming"),
            &hotwords,
            Some("vocab-1"),
        );
        assert_eq!(
            message["payload"]["parameters"]["vocabulary"]["hermes"],
            HOTWORD_WEIGHT
        );
        assert!(message["payload"]["parameters"]["vocabulary_id"].is_null());
        let fun_asr =
            provider.run_task_message(16_000, Some("fun-asr-realtime"), &hotwords, Some("vocab-1"));
        assert!(fun_asr["payload"]["parameters"]["vocabulary"].is_null());
        assert_eq!(fun_asr["payload"]["parameters"]["vocabulary_id"], "vocab-1");
        let fun_asr_no_id =
            provider.run_task_message(16_000, Some("fun-asr-realtime"), &hotwords, None);
        assert!(fun_asr_no_id["payload"]["parameters"]["vocabulary"].is_null());
        assert!(fun_asr_no_id["payload"]["parameters"]["vocabulary_id"].is_null());
        let paraformer = provider.run_task_message(
            16_000,
            Some("paraformer-realtime-v2"),
            &hotwords,
            Some("vocab-2"),
        );
        assert!(paraformer["payload"]["parameters"]["vocabulary"].is_null());
        assert_eq!(
            paraformer["payload"]["parameters"]["vocabulary_id"],
            "vocab-2"
        );
        let none = provider.run_task_message(16_000, None, &[], None);
        assert!(none["payload"]["parameters"]["vocabulary"].is_null());
        assert!(none["payload"]["parameters"]["vocabulary_id"].is_null());
    }

    #[test]
    fn run_task_names_the_streaming_model() {
        let mut provider = AliyunQwenAudioProvider::new();
        provider.task_id = "task-1".to_string();
        let message = provider.run_task_message(16_000, None, &[], None);
        assert_eq!(message["header"]["action"], "run-task");
        assert_eq!(message["payload"]["model"], ALIYUN_QWEN_AUDIO_MODEL);
        let chosen = provider.run_task_message(
            16_000,
            Some("qwen-audio-3.1-asr-flash-streaming"),
            &[],
            None,
        );
        assert_eq!(
            chosen["payload"]["model"],
            "qwen-audio-3.1-asr-flash-streaming"
        );
        assert_eq!(message["payload"]["parameters"]["format"], "pcm");
        assert_eq!(message["payload"]["parameters"]["sample_rate"], 16_000);
    }

    #[tokio::test]
    async fn model_probe_waits_for_task_ack_without_audio() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let (stream, _) = listener.accept().await.unwrap();
            let mut ws = accept_async(stream).await.unwrap();
            let run = ws.next().await.unwrap().unwrap().into_text().unwrap();
            assert_eq!(
                serde_json::from_str::<serde_json::Value>(&run).unwrap()["payload"]["model"],
                "fun-asr-realtime-2026-02-28"
            );
            ws.send(Message::Text(
                r#"{"header":{"event":"task-started"},"payload":{}}"#.into(),
            ))
            .await
            .unwrap();
            assert!(matches!(ws.next().await, Some(Ok(Message::Close(_)))));
        });
        let mut provider = AliyunQwenAudioProvider::new();
        provider.url_override = Some(format!("ws://{addr}"));
        let config = SttConfig {
            api_key: "fake-key".into(),
            provider_region: Some(region_setting("china-mainland", "ws-test")),
            model: Some("fun-asr-realtime-2026-02-28".into()),
            ..Default::default()
        };
        provider.connect(&config).await.unwrap();
        provider.close_probe().await;
        server.await.unwrap();
    }

    #[tokio::test]
    async fn rejected_vocabulary_id_retries_run_task_without_the_id() {
        const FAKE_API_KEY: &str = "fake-aliyun-key";
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let (stream, _) = listener.accept().await.unwrap();
            let mut ws = accept_async(stream).await.unwrap();
            let first = ws.next().await.unwrap().unwrap().into_text().unwrap();
            let first: serde_json::Value = serde_json::from_str(&first).unwrap();
            assert_eq!(first["header"]["action"], "run-task");
            assert_eq!(
                first["payload"]["parameters"]["vocabulary_id"],
                "stale-vocabulary"
            );

            ws.send(Message::Text(
                r#"{"header":{"event":"task-failed","error_code":"InvalidVocabularyId","error_message":"not found"}}"#.into(),
            ))
            .await
            .unwrap();

            drop(ws);
            let (stream, _) = tokio::time::timeout(Duration::from_secs(2), listener.accept())
                .await
                .expect("the rejected vocabulary task should be retried")
                .unwrap();
            let mut ws = accept_async(stream).await.unwrap();
            let retry = ws.next().await.unwrap().unwrap().into_text().unwrap();
            let retry: serde_json::Value = serde_json::from_str(&retry).unwrap();
            assert_eq!(retry["header"]["action"], "run-task");
            assert_ne!(retry["header"]["task_id"], first["header"]["task_id"]);
            assert!(retry["payload"]["parameters"]["vocabulary_id"].is_null());
            ws.send(Message::Text(
                r#"{"header":{"event":"task-started"},"payload":{}}"#.into(),
            ))
            .await
            .unwrap();
            assert!(matches!(ws.next().await, Some(Ok(Message::Close(_)))));
        });

        let mut provider = AliyunQwenAudioProvider::new();
        provider.url_override = Some(format!("ws://{addr}"));
        let config = SttConfig {
            api_key: FAKE_API_KEY.into(),
            provider_region: Some(region_setting("china-mainland", "ws-test")),
            model: Some("fun-asr-realtime".into()),
            vocabulary_id: Some("stale-vocabulary".into()),
            ..Default::default()
        };
        provider.connect(&config).await.unwrap();
        assert!(provider.rejected_vocabulary());
        provider.close_probe().await;
        server.await.unwrap();
    }

    #[tokio::test]
    async fn paraformer_probe_waits_for_task_ack_without_audio() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let (stream, _) = listener.accept().await.unwrap();
            let mut ws = accept_async(stream).await.unwrap();
            let run = ws.next().await.unwrap().unwrap().into_text().unwrap();
            assert_eq!(
                serde_json::from_str::<serde_json::Value>(&run).unwrap()["payload"]["model"],
                "paraformer-realtime-v2"
            );
            ws.send(Message::Text(
                r#"{"header":{"event":"task-started"},"payload":{}}"#.into(),
            ))
            .await
            .unwrap();
            assert!(matches!(ws.next().await, Some(Ok(Message::Close(_)))));
        });
        let mut provider = AliyunQwenAudioProvider::new();
        provider.url_override = Some(format!("ws://{addr}"));
        let config = SttConfig {
            api_key: "fake-key".into(),
            provider_region: Some(region_setting("china-mainland", "ws-test")),
            model: Some("paraformer-realtime-v2".into()),
            ..Default::default()
        };
        provider.connect(&config).await.unwrap();
        provider.close_probe().await;
        server.await.unwrap();
    }

    #[tokio::test]
    async fn streams_audio_and_collects_final_sentences() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let (stream, _) = listener.accept().await.unwrap();
            let mut ws = accept_async(stream).await.unwrap();
            let Some(Ok(Message::Text(run_task))) = ws.next().await else {
                panic!("expected run-task");
            };
            let run_task: serde_json::Value = serde_json::from_str(&run_task).unwrap();
            assert_eq!(run_task["header"]["action"], "run-task");
            ws.send(Message::Text(
                r#"{"header":{"event":"task-started"},"payload":{}}"#.to_string(),
            ))
            .await
            .unwrap();

            let Some(Ok(Message::Binary(audio))) = ws.next().await else {
                panic!("expected audio");
            };
            assert_eq!(audio.len(), AUDIO_CHUNK_BYTES);
            let Some(Ok(Message::Text(finish))) = ws.next().await else {
                panic!("expected finish-task");
            };
            assert!(finish.contains("finish-task"));
            for message in [
                r#"{"header":{"event":"result-generated"},"payload":{"output":{"sentence":{"text":"你好","sentence_end":true,"sentence_id":1}}}}"#,
                r#"{"header":{"event":"result-generated"},"payload":{"output":{"sentence":{"text":"世界","sentence_end":true,"sentence_id":2}}}}"#,
                r#"{"header":{"event":"task-finished"},"payload":{"output":{},"usage":null}}"#,
            ] {
                ws.send(Message::Text(message.to_string())).await.unwrap();
            }
        });

        let mut provider = AliyunQwenAudioProvider::new();
        let request = AliyunQwenAudioProvider::build_request(&format!("ws://{addr}"), "k").unwrap();
        let (ws, _) = connect_async(request).await.unwrap();
        provider.ws = Some(ws);
        provider.task_id = "t".to_string();
        let run_task = provider.run_task_message(16_000, None, &[], None);
        AliyunQwenAudioProvider::send_text(provider.ws.as_mut().unwrap(), run_task)
            .await
            .unwrap();
        loop {
            let Some(Ok(Message::Text(text))) = provider.ws.as_mut().unwrap().next().await else {
                panic!("expected task-started");
            };
            if parse_server_message(&text).unwrap() == ServerEvent::TaskStarted {
                break;
            }
        }
        provider
            .send_audio(&vec![0u8; AUDIO_CHUNK_BYTES])
            .await
            .unwrap();
        let text = provider.disconnect().await.unwrap();
        assert_eq!(text.as_deref(), Some("你好 世界"));
        server.await.unwrap();
    }
}
