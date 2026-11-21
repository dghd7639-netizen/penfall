use crate::credentials::{resolve_config_secret, SystemCredentialVault};
use crate::storage;
use crate::stt;
use crate::stt::SttProvider;
use crate::SessionTokenStore;
use crate::{api_base_url, with_desktop_client_version};
use tauri::Emitter;

#[tauri::command]
pub async fn get_stt_recording_capability(
    state: tauri::State<'_, storage::ConfigManager>,
    provider: String,
    mode: stt::capabilities::RecordingLimitMode,
    custom_seconds: u32,
) -> Result<stt::capabilities::ResolvedRecordingLimit, String> {
    let mut config = state.load().await.map_err(|error| error.to_string())?;
    config.stt_provider = provider;
    config.recording_limit_mode = mode;
    config.custom_recording_limit_seconds = custom_seconds;
    Ok(stt::capabilities::resolve_recording_limit(
        &config,
        None,
        chrono::Utc::now().timestamp(),
    ))
}

#[tauri::command]
pub async fn cache_managed_stt_capability(
    app: tauri::AppHandle,
    state: tauri::State<'_, storage::ConfigManager>,
    account_snapshot: stt::capabilities::AuthenticatedAccountSnapshot,
    expected_user_id: String,
) -> Result<stt::capabilities::ResolvedRecordingLimit, String> {
    let now = chrono::Utc::now().timestamp();
    let managed_state = stt::capabilities::managed_state_from_authenticated_snapshot(
        account_snapshot,
        &expected_user_id,
        now,
    )?;
    let mut config = state.load().await.map_err(|error| error.to_string())?;
    let previous_max_seconds = config.max_recording_seconds;
    config.managed_stt_capability_state = managed_state;
    config.recompute_recording_limit_mirror();
    state
        .save(&config)
        .await
        .map_err(|error| error.to_string())?;
    if config.max_recording_seconds != previous_max_seconds {
        let _ = app.emit(
            "config:patch",
            serde_json::json!({ "max_recording_seconds": config.max_recording_seconds }),
        );
    }
    Ok(stt::capabilities::resolve_recording_limit(
        &config, None, now,
    ))
}

#[tauri::command]
pub async fn clear_managed_stt_capability(
    app: tauri::AppHandle,
    state: tauri::State<'_, storage::ConfigManager>,
) -> Result<(), String> {
    let mut config = state.load().await.map_err(|error| error.to_string())?;
    if config.managed_stt_capability_state.is_none() {
        return Ok(());
    }
    let previous_max_seconds = config.max_recording_seconds;
    config.managed_stt_capability_state = None;
    config.recompute_recording_limit_mirror();
    state
        .save(&config)
        .await
        .map_err(|error| error.to_string())?;
    if config.max_recording_seconds != previous_max_seconds {
        let _ = app.emit(
            "config:patch",
            serde_json::json!({ "max_recording_seconds": config.max_recording_seconds }),
        );
    }
    Ok(())
}

async fn check_volcengine_doubao_connection(
    api_key: &str,
    resource_id: Option<String>,
) -> Result<(), String> {
    let mut provider = stt::volcengine::VolcengineDoubaoProvider::new();
    let config = stt::SttConfig {
        api_key: api_key.to_string(),
        language: Some("zh".to_string()),
        smart_format: true,
        sample_rate: 16000,
        resource_id,
        operation_id: None,
        managed_audio: None,
        provider_region: None,
        model: None,
        model_dir: None,
        hotwords: Vec::new(),
        vocabulary_id: None,
    };
    provider.connect(&config).await.map_err(|e| e.to_string())?;
    let _ = provider.disconnect().await;
    Ok(())
}

async fn check_aliyun_qwen_audio_connection(
    api_key: &str,
    provider_region: Option<String>,
) -> Result<(), String> {
    let mut provider = stt::aliyun_qwen_audio::AliyunQwenAudioProvider::new();
    let config = stt::SttConfig {
        api_key: api_key.to_string(),
        language: Some("zh".to_string()),
        smart_format: true,
        sample_rate: 16_000,
        resource_id: None,
        operation_id: None,
        managed_audio: None,
        provider_region,
        model: None,
        model_dir: None,
        hotwords: Vec::new(),
        vocabulary_id: None,
    };
    provider
        .connect(&config)
        .await
        .map_err(|error| error.to_string())?;
    provider
        .disconnect()
        .await
        .map_err(|error| error.to_string())?;
    Ok(())
}

async fn check_aliyun_qwen3_connection(
    api_key: &str,
    region: Option<String>,
) -> Result<(), String> {
    let mut provider = stt::aliyun_qwen3_asr::AliyunQwen3AsrProvider::new();
    let config = stt::SttConfig {
        api_key: api_key.to_string(),
        language: Some("zh".to_string()),
        smart_format: true,
        sample_rate: 16_000,
        resource_id: None,
        operation_id: None,
        managed_audio: None,
        provider_region: region,
        model: None,
        model_dir: None,
        hotwords: Vec::new(),
        vocabulary_id: None,
    };
    provider
        .connect(&config)
        .await
        .map_err(|error| error.to_string())?;
    provider
        .disconnect()
        .await
        .map_err(|error| error.to_string())?;
    Ok(())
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

fn resolve_whisper_test_config(
    provider: &str,
    custom_base_url: Option<String>,
    custom_model: Option<String>,
) -> Result<stt::whisper_compat::WhisperCompatConfig, String> {
    if provider == stt::config::CUSTOM_WHISPER_PROVIDER {
        return stt::config::build_custom_whisper_config(
            custom_base_url.as_deref().unwrap_or_default(),
            custom_model.as_deref().unwrap_or_default(),
        );
    }

    stt::config::build_known_whisper_config(provider)
        .ok_or_else(|| format!("Unknown STT provider: {}", provider))
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SttProviderDiagnosticIssue {
    pub code: String,
    pub message: String,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SttProviderDiagnostics {
    pub provider: String,
    pub kind: String,
    pub endpoint: Option<String>,
    pub model: Option<String>,
    pub requires_api_key: bool,
    pub api_key_configured: bool,
    pub ready: bool,
    pub issues: Vec<SttProviderDiagnosticIssue>,
}

fn diagnostic_issue(code: &str, message: impl Into<String>) -> SttProviderDiagnosticIssue {
    SttProviderDiagnosticIssue {
        code: code.to_string(),
        message: message.into(),
    }
}

fn build_remote_stt_diagnostics(
    provider: &str,
    api_key: &str,
    provider_region: Option<&str>,
) -> SttProviderDiagnostics {
    let whisper_config = stt::config::build_known_whisper_config(provider);
    let (endpoint, model) = if let Some(cfg) = whisper_config {
        (Some(cfg.endpoint), Some(cfg.model))
    } else {
        match provider {
            "deepgram" => (Some("https://api.deepgram.com/v1/listen".to_string()), None),
            "assemblyai" => (
                Some("https://api.assemblyai.com/v2/transcript".to_string()),
                None,
            ),
            stt::volcengine::VOLCENGINE_DOUBAO_PROVIDER => (
                Some("wss://openspeech.bytedance.com/api/v3/sauc/bigmodel".to_string()),
                None,
            ),
            stt::aliyun_qwen3_asr::ALIYUN_QWEN3_ASR_PROVIDER => (
                Some(stt::aliyun_qwen3_asr::qwen_realtime_url(provider_region).to_string()),
                Some("qwen3-asr-flash-realtime".to_string()),
            ),
            stt::aliyun_qwen_audio::ALIYUN_QWEN_AUDIO_PROVIDER => (
                stt::aliyun_qwen_audio::endpoint_url(provider_region).ok(),
                Some(stt::aliyun_qwen_audio::ALIYUN_QWEN_AUDIO_MODEL.to_string()),
            ),
            _ => (None, None),
        }
    };

    let api_key_configured = !api_key.trim().is_empty();
    let mut issues = Vec::new();
    if !api_key_configured {
        issues.push(diagnostic_issue(
            "missing_api_key",
            "API key is required for this STT provider",
        ));
    }

    SttProviderDiagnostics {
        provider: provider.to_string(),
        kind: "byokRemote".to_string(),
        endpoint,
        model,
        requires_api_key: true,
        api_key_configured,
        ready: issues.is_empty(),
        issues,
    }
}

fn build_apple_speech_diagnostics(
    provider: &str,
    availability: stt::apple_speech::AppleSpeechAvailability,
) -> SttProviderDiagnostics {
    SttProviderDiagnostics {
        provider: provider.to_string(),
        kind: "builtinLocal".to_string(),
        endpoint: None,
        model: Some(
            availability
                .locale
                .as_ref()
                .map(|locale| format!("Apple Speech ({locale})"))
                .unwrap_or_else(|| "Apple Speech".to_string()),
        ),
        requires_api_key: false,
        api_key_configured: false,
        ready: availability.ready,
        issues: match (availability.issue_code, availability.issue_message) {
            (Some(code), Some(message)) => vec![diagnostic_issue(&code, message)],
            (Some(code), None) => vec![diagnostic_issue(&code, code.clone())],
            _ => Vec::new(),
        },
    }
}

fn build_stt_provider_diagnostics(
    provider: &str,
    api_key: &str,
    custom_base_url: Option<&str>,
    custom_model: Option<&str>,
    provider_region: Option<&str>,
) -> SttProviderDiagnostics {
    match provider {
        "" => SttProviderDiagnostics {
            provider: provider.to_string(),
            kind: "unknown".to_string(),
            endpoint: None,
            model: None,
            requires_api_key: false,
            api_key_configured: false,
            ready: false,
            issues: vec![diagnostic_issue(
                "missing_provider",
                "No STT provider selected",
            )],
        },
        "cloud" => SttProviderDiagnostics {
            provider: provider.to_string(),
            kind: "cloudManaged".to_string(),
            endpoint: None,
            model: None,
            requires_api_key: false,
            api_key_configured: false,
            ready: true,
            issues: Vec::new(),
        },
        stt::config::LOCAL_SENSEVOICE_PROVIDER => SttProviderDiagnostics {
            provider: provider.to_string(),
            kind: "builtinLocal".to_string(),
            endpoint: None,
            model: Some("SenseVoice Small".to_string()),
            requires_api_key: false,
            api_key_configured: false,
            ready: false,
            issues: vec![diagnostic_issue(
                "local_model_not_ready",
                if cfg!(target_os = "macos") {
                    "Local recognition model is not downloaded"
                } else {
                    "Local recognition is macOS-only"
                },
            )],
        },
        stt::config::APPLE_SPEECH_PROVIDER => build_apple_speech_diagnostics(
            provider,
            stt::apple_speech::apple_speech_availability(None),
        ),
        stt::config::CUSTOM_WHISPER_PROVIDER => {
            let api_key_configured = !api_key.trim().is_empty();
            match stt::config::build_custom_whisper_config(
                custom_base_url.unwrap_or_default(),
                custom_model.unwrap_or_default(),
            ) {
                Ok(cfg) => SttProviderDiagnostics {
                    provider: provider.to_string(),
                    kind: "localCompatible".to_string(),
                    endpoint: Some(cfg.endpoint),
                    model: Some(cfg.model),
                    requires_api_key: cfg.api_key_required,
                    api_key_configured,
                    ready: true,
                    issues: Vec::new(),
                },
                Err(err) => SttProviderDiagnostics {
                    provider: provider.to_string(),
                    kind: "localCompatible".to_string(),
                    endpoint: None,
                    model: custom_model
                        .map(str::trim)
                        .filter(|value| !value.is_empty())
                        .map(ToString::to_string),
                    requires_api_key: false,
                    api_key_configured,
                    ready: false,
                    issues: vec![diagnostic_issue("invalid_custom_whisper_config", err)],
                },
            }
        }
        "deepgram"
        | "assemblyai"
        | stt::volcengine::VOLCENGINE_DOUBAO_PROVIDER
        | stt::aliyun_qwen3_asr::ALIYUN_QWEN3_ASR_PROVIDER
        | stt::aliyun_qwen_audio::ALIYUN_QWEN_AUDIO_PROVIDER => {
            build_remote_stt_diagnostics(provider, api_key, provider_region)
        }
        _ if stt::config::build_known_whisper_config(provider).is_some() => {
            build_remote_stt_diagnostics(provider, api_key, provider_region)
        }
        _ => SttProviderDiagnostics {
            provider: provider.to_string(),
            kind: "unknown".to_string(),
            endpoint: None,
            model: None,
            requires_api_key: false,
            api_key_configured: !api_key.trim().is_empty(),
            ready: false,
            issues: vec![diagnostic_issue(
                "unknown_provider",
                format!("Unknown STT provider: {}", provider),
            )],
        },
    }
}

async fn check_openai_whisper_model(client: &reqwest::Client, api_key: &str) -> Result<(), String> {
    let resp = client
        .get("https://api.openai.com/v1/models/whisper-1")
        .header("Authorization", format!("Bearer {}", api_key))
        .timeout(std::time::Duration::from_secs(10))
        .send()
        .await
        .map_err(|e| e.to_string())?;

    if !resp.status().is_success() {
        return Err(format!("HTTP {}", resp.status()));
    }

    Ok(())
}

fn searchable_whisper_config(
    provider: &str,
    base_url: Option<&str>,
    model: &str,
) -> Result<stt::whisper_compat::WhisperCompatConfig, String> {
    match provider {
        "openai-whisper" | "groq-whisper" | "siliconflow" => {
            let mut cfg =
                stt::config::build_known_whisper_config(provider).ok_or("Unknown provider")?;
            cfg.model = model.to_string();
            Ok(cfg)
        }
        stt::config::CUSTOM_WHISPER_PROVIDER => {
            stt::config::build_custom_whisper_config(base_url.unwrap_or_default(), model)
        }
        _ => Err("Model search is not supported for this provider".to_string()),
    }
}

fn stt_models_endpoint(endpoint: &str) -> Result<String, String> {
    let mut url = url::Url::parse(endpoint).map_err(|_| "Invalid endpoint".to_string())?;
    let base = url
        .path()
        .strip_suffix("/audio/transcriptions")
        .ok_or("Invalid transcription endpoint")?;
    url.set_path(&format!("{base}/models"));
    Ok(url.to_string())
}

fn speech_models_from_list(body: &serde_json::Value) -> Vec<String> {
    let Some(items) = body.get("data").and_then(|v| v.as_array()) else {
        return vec![];
    };
    let mut all = Vec::new();
    let mut speech = Vec::new();
    for item in items {
        let Some(id) = item
            .get("id")
            .and_then(|v| v.as_str())
            .filter(|id| !id.is_empty())
        else {
            continue;
        };
        all.push(id.to_string());
        let metadata = item
            .get("pipeline_tag")
            .or_else(|| item.get("type"))
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_ascii_lowercase();
        let name = id.to_ascii_lowercase();
        let exclude = [
            "embed",
            "rerank",
            "tts",
            "text-to-speech",
            "image",
            "chat",
            "moderation",
        ]
        .iter()
        .any(|m| name.contains(m));
        let is_speech = if metadata.contains("automatic-speech-recognition")
            || metadata.contains("transcription")
            || metadata == "asr"
        {
            true
        } else if [
            "text-generation",
            "text-to-speech",
            "embedding",
            "image-generation",
        ]
        .iter()
        .any(|m| metadata.contains(m))
        {
            false
        } else {
            !exclude
                && [
                    "whisper",
                    "transcribe",
                    "transcription",
                    "asr",
                    "paraformer",
                    "sensevoice",
                ]
                .iter()
                .any(|m| name.contains(m))
        };
        if is_speech {
            speech.push(id.to_string());
        }
    }
    let mut result = if speech.is_empty() { all } else { speech };
    result.sort();
    result.dedup();
    result
}

async fn fetch_speech_models(
    client: &reqwest::Client,
    api_key: &str,
    endpoint: &str,
) -> Result<Vec<String>, String> {
    let url = stt_models_endpoint(endpoint)?;
    let client = crate::llm::client_for(&url, client);
    let mut request = client.get(&url).timeout(std::time::Duration::from_secs(10));
    if !api_key.trim().is_empty() {
        request = request.bearer_auth(api_key);
    }
    let response = request
        .send()
        .await
        .map_err(|_| "Model list request failed".to_string())?;
    if !response.status().is_success() {
        return Err(format!("HTTP {}", response.status()));
    }
    let body = response
        .json()
        .await
        .map_err(|_| "Invalid model list response".to_string())?;
    let models = speech_models_from_list(&body);
    if models.is_empty() {
        return Err("The provider returned no models".to_string());
    }
    Ok(models)
}

async fn probe_whisper_model(
    client: &reqwest::Client,
    api_key: &str,
    cfg: &stt::whisper_compat::WhisperCompatConfig,
) -> Result<u32, String> {
    let wav = stt::whisper_compat::WhisperCompatProvider::build_wav(&[0u8; 3200], 16000);
    let file = reqwest::multipart::Part::bytes(wav)
        .file_name("test.wav")
        .mime_str("audio/wav")
        .map_err(|_| "Invalid test audio".to_string())?;
    let mut form = reqwest::multipart::Form::new()
        .text("model", cfg.model.clone())
        .part("file", file);
    for (key, value) in &cfg.extra_fields {
        form = form.text(key.clone(), value.clone());
    }
    let client = crate::llm::client_for(&cfg.endpoint, client);
    let mut request = client
        .post(&cfg.endpoint)
        .multipart(form)
        .timeout(std::time::Duration::from_secs(15));
    if !api_key.trim().is_empty() {
        request = request.bearer_auth(api_key);
    }
    let started = std::time::Instant::now();
    let response = request
        .send()
        .await
        .map_err(|_| "Model connection failed".to_string())?;
    if !response.status().is_success() {
        return Err(format!("HTTP {}", response.status()));
    }
    Ok(started.elapsed().as_millis() as u32)
}

fn aliyun_model_family(model: &str) -> Option<&'static str> {
    fn matches_family(model: &str, base: &str) -> bool {
        model == base
            || model
                .strip_prefix(base)
                .and_then(|suffix| suffix.strip_prefix('-'))
                .is_some_and(|suffix| {
                    !suffix.is_empty()
                        && suffix.starts_with(|c: char| c.is_ascii_digit())
                        && suffix.ends_with(|c: char| c.is_ascii_digit())
                        && suffix.chars().all(|c| c.is_ascii_digit() || c == '-')
                })
    }
    let paraformer = model
        .strip_prefix("paraformer-realtime-v")
        .is_some_and(|version| !version.is_empty() && version.chars().all(|c| c.is_ascii_digit()));
    if matches_family(model, "qwen3-asr-flash-realtime") {
        Some(stt::aliyun_qwen3_asr::ALIYUN_QWEN3_ASR_PROVIDER)
    } else if paraformer
        || [
            "qwen-audio-3.0-asr-flash-streaming",
            "qwen-audio-3.1-asr-flash-streaming",
            "fun-asr-realtime",
        ]
        .iter()
        .any(|base| matches_family(model, base))
    {
        Some(stt::aliyun_qwen_audio::ALIYUN_QWEN_AUDIO_PROVIDER)
    } else {
        None
    }
}

pub(crate) fn validate_aliyun_model_region(
    model: Option<&str>,
    region: Option<&str>,
) -> Result<(), String> {
    let model = model.unwrap_or_default();
    let region = region
        .unwrap_or_default()
        .split('/')
        .next()
        .unwrap_or_default();
    if region == "international"
        && model.starts_with("paraformer-realtime-v")
        && aliyun_model_family(model).is_some()
    {
        return Err("Paraformer is only available in the China (Beijing) region".to_string());
    }
    Ok(())
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct AliyunSttModel {
    id: String,
    supported: bool,
    provider: Option<&'static str>,
    reason: Option<&'static str>,
}

#[derive(serde::Serialize)]
#[serde(untagged)]
pub enum SttModelList {
    Aliyun(Vec<AliyunSttModel>),
    Whisper(Vec<String>),
}

fn classify_aliyun_models(
    mut ids: Vec<String>,
    region: &str,
) -> Result<Vec<AliyunSttModel>, String> {
    if ids.is_empty() {
        return Err("The provider returned no models".to_string());
    }
    ids.sort();
    ids.dedup();
    let mut models: Vec<_> = ids
        .into_iter()
        .map(|id| {
            let provider = aliyun_model_family(&id);
            let reason = validate_aliyun_model_region(Some(&id), Some(region))
                .err()
                .map(|_| "beijing_only");
            AliyunSttModel {
                id,
                supported: provider.is_some() && reason.is_none(),
                provider,
                reason,
            }
        })
        .collect();
    models.sort_by(|a, b| b.supported.cmp(&a.supported).then_with(|| a.id.cmp(&b.id)));
    Ok(models)
}

fn aliyun_models_endpoint(region: &str, workspace: &str) -> Result<String, String> {
    match region {
        "international" => Ok("https://dashscope-intl.aliyuncs.com/api/v1/models".to_string()),
        "china-mainland" => {
            let setting = stt::aliyun_qwen_audio::region_setting(region, workspace);
            let ws_url = stt::aliyun_qwen_audio::endpoint_url(Some(&setting))
                .map_err(|_| "Workspace ID is required or invalid".to_string())?;
            let mut url = url::Url::parse(&ws_url).map_err(|_| "Invalid workspace".to_string())?;
            url.set_scheme("https")
                .map_err(|_| "Invalid workspace".to_string())?;
            url.set_path("/api/v1/models");
            Ok(url.to_string())
        }
        _ => Err("Unknown Alibaba Cloud region".to_string()),
    }
}

async fn fetch_aliyun_models(
    client: &reqwest::Client,
    key: &str,
    endpoint: &str,
    region: &str,
) -> Result<Vec<AliyunSttModel>, String> {
    let client = crate::llm::client_for(endpoint, client);
    let mut page = 1u32;
    let mut received = 0usize;
    let mut result = Vec::new();
    loop {
        let response = client
            .get(endpoint)
            .bearer_auth(key)
            .query(&[
                ("capabilities", "ASR"),
                ("capabilities", "Realtime-ASR"),
                ("page_no", &page.to_string()),
                ("page_size", "100"),
            ])
            .timeout(std::time::Duration::from_secs(10))
            .send()
            .await
            .map_err(|_| "Model list request failed".to_string())?;
        if !response.status().is_success() {
            return Err(format!("HTTP {}", response.status()));
        }
        let body: serde_json::Value = response
            .json()
            .await
            .map_err(|_| "Invalid model list response".to_string())?;
        let output = body.get("output").ok_or("Invalid model list response")?;
        let total = output
            .get("total")
            .and_then(|v| v.as_u64())
            .ok_or("Invalid model list total")? as usize;
        let items = output
            .get("models")
            .and_then(|v| v.as_array())
            .ok_or("Invalid model list response")?;
        if items.is_empty() && received < total {
            return Err("Incomplete model list".to_string());
        }
        received += items.len();
        for item in items {
            if let Some(model) = item
                .get("model")
                .and_then(|v| v.as_str())
                .filter(|m| !m.is_empty())
            {
                result.push(model.to_string());
            }
        }
        if received >= total {
            break;
        }
        page = page
            .checked_add(1)
            .filter(|p| *p <= 1000)
            .ok_or("Model list is too large")?;
    }
    classify_aliyun_models(result, region)
}

async fn probe_aliyun_model(
    key: &str,
    model: &str,
    region: &str,
    workspace: &str,
) -> Result<u32, String> {
    let family = aliyun_model_family(model).ok_or("Unsupported Alibaba model")?;
    validate_aliyun_model_region(Some(model), Some(region))?;
    let config = stt::SttConfig {
        api_key: key.to_string(),
        provider_region: Some(
            if family == stt::aliyun_qwen_audio::ALIYUN_QWEN_AUDIO_PROVIDER {
                stt::aliyun_qwen_audio::region_setting(region, workspace)
            } else {
                region.to_string()
            },
        ),
        model: Some(model.to_string()),
        ..Default::default()
    };
    let started = std::time::Instant::now();
    if family == stt::aliyun_qwen_audio::ALIYUN_QWEN_AUDIO_PROVIDER {
        if workspace.trim().is_empty() {
            return Err("Workspace ID is required for Qwen-Audio".to_string());
        }
        let mut provider = stt::aliyun_qwen_audio::AliyunQwenAudioProvider::new();
        provider
            .connect(&config)
            .await
            .map_err(|_| "Alibaba model session failed".to_string())?;
        let ms = started.elapsed().as_millis() as u32;
        provider.close_probe().await;
        Ok(ms)
    } else {
        let mut provider = stt::aliyun_qwen3_asr::AliyunQwen3AsrProvider::new();
        provider
            .connect(&config)
            .await
            .map_err(|_| "Alibaba model session failed".to_string())?;
        let ms = started.elapsed().as_millis() as u32;
        provider.close_probe().await;
        Ok(ms)
    }
}

#[tauri::command]
pub async fn fetch_stt_models(
    api_key: String,
    provider: String,
    base_url: Option<String>,
    region: Option<String>,
    workspace: Option<String>,
    client: tauri::State<'_, reqwest::Client>,
) -> Result<SttModelList, String> {
    let started = std::time::Instant::now();
    let result = fetch_stt_models_inner(
        api_key,
        &provider,
        base_url,
        region.as_deref(),
        workspace,
        &client,
    )
    .await;
    // The settings page shows this result; the log keeps it for later diagnosis.
    tracing::info!(
        "{}",
        model_search_log_line(
            &provider,
            region.as_deref().unwrap_or_default(),
            &result,
            started.elapsed()
        )
    );
    result
}

async fn fetch_stt_models_inner(
    api_key: String,
    provider: &str,
    base_url: Option<String>,
    region: Option<&str>,
    workspace: Option<String>,
    client: &reqwest::Client,
) -> Result<SttModelList, String> {
    let provider = provider.to_string();
    let region = region.map(str::to_string);
    if matches!(provider.as_str(), "aliyun-qwen3-asr" | "aliyun-qwen-audio") {
        let endpoint = aliyun_models_endpoint(
            region.as_deref().unwrap_or_default(),
            workspace.as_deref().unwrap_or_default(),
        )?;
        let key = resolve_config_secret(&api_key, "stt", &provider, &SystemCredentialVault)
            .map_err(|e| e.to_string())?;
        if key.is_empty() {
            return Err("Enter the API key first".to_string());
        }
        return fetch_aliyun_models(
            client,
            &key,
            &endpoint,
            region.as_deref().unwrap_or_default(),
        )
        .await
        .map(SttModelList::Aliyun);
    }
    let cfg = searchable_whisper_config(&provider, base_url.as_deref(), "model")?;
    let key = resolve_config_secret(&api_key, "stt", &provider, &SystemCredentialVault)
        .map_err(|e| e.to_string())?;
    if cfg.api_key_required && key.is_empty() {
        return Err("Enter the API key first".to_string());
    }
    fetch_speech_models(client, &key, &cfg.endpoint)
        .await
        .map(SttModelList::Whisper)
}

/// One line per model search: what was searched, how many models came back
/// (which ones the app can use) and how long it took. Holds no key, no
/// Workspace ID and no address.
fn model_search_log_line(
    provider: &str,
    region: &str,
    result: &Result<SttModelList, String>,
    elapsed: std::time::Duration,
) -> String {
    let ms = elapsed.as_millis();
    match result {
        Ok(SttModelList::Aliyun(models)) => {
            let ids = |supported: bool| {
                models
                    .iter()
                    .filter(|m| m.supported == supported)
                    .map(|m| m.id.as_str())
                    .collect::<Vec<_>>()
                    .join(", ")
            };
            format!(
                "STT model search passed in {ms}ms (provider={provider} region={region}): {} models; supported=[{}]; unsupported=[{}]",
                models.len(),
                ids(true),
                ids(false)
            )
        }
        Ok(SttModelList::Whisper(models)) => format!(
            "STT model search passed in {ms}ms (provider={provider}): {} models [{}]",
            models.len(),
            models.join(", ")
        ),
        Err(error) => {
            format!("STT model search failed after {ms}ms (provider={provider} region={region}): {error}")
        }
    }
}

/// One line per model check, same rules as [`model_search_log_line`].
fn model_probe_log_line(
    provider: &str,
    model: &str,
    result: &Result<u32, String>,
    elapsed: std::time::Duration,
) -> String {
    match result {
        Ok(ms) => format!("STT model check passed in {ms}ms (provider={provider} model={model})"),
        Err(error) => format!(
            "STT model check failed after {}ms (provider={provider} model={model}): {error}",
            elapsed.as_millis()
        ),
    }
}

#[tauri::command]
pub async fn probe_stt_model(
    api_key: String,
    provider: String,
    model: String,
    base_url: Option<String>,
    region: Option<String>,
    workspace: Option<String>,
    client: tauri::State<'_, reqwest::Client>,
) -> Result<u32, String> {
    let started = std::time::Instant::now();
    let result = probe_stt_model_inner(
        api_key,
        &provider,
        &model,
        base_url,
        region.as_deref(),
        workspace,
        &client,
    )
    .await;
    tracing::info!(
        "{}",
        model_probe_log_line(&provider, &model, &result, started.elapsed())
    );
    result
}

async fn probe_stt_model_inner(
    api_key: String,
    provider: &str,
    model: &str,
    base_url: Option<String>,
    region: Option<&str>,
    workspace: Option<String>,
    client: &reqwest::Client,
) -> Result<u32, String> {
    let provider = provider.to_string();
    let model = model.to_string();
    let region = region.map(str::to_string);
    if matches!(provider.as_str(), "aliyun-qwen3-asr" | "aliyun-qwen-audio") {
        let key = resolve_config_secret(&api_key, "stt", &provider, &SystemCredentialVault)
            .map_err(|e| e.to_string())?;
        if key.is_empty() {
            return Err("Enter the API key first".to_string());
        }
        return probe_aliyun_model(
            &key,
            &model,
            region.as_deref().unwrap_or_default(),
            workspace.as_deref().unwrap_or_default(),
        )
        .await;
    }
    if model.trim().is_empty() {
        return Err("Model is required".to_string());
    }
    let cfg = searchable_whisper_config(&provider, base_url.as_deref(), &model)?;
    let key = resolve_config_secret(&api_key, "stt", &provider, &SystemCredentialVault)
        .map_err(|e| e.to_string())?;
    if cfg.api_key_required && key.is_empty() {
        return Err("Enter the API key first".to_string());
    }
    probe_whisper_model(client, &key, &cfg).await
}

#[tauri::command]
pub fn get_stt_provider_diagnostics(
    api_key: String,
    provider: String,
    custom_base_url: Option<String>,
    custom_model: Option<String>,
    provider_region: Option<String>,
) -> Result<SttProviderDiagnostics, String> {
    let resolved_api_key = if provider == "cloud" {
        String::new()
    } else {
        resolve_config_secret(&api_key, "stt", &provider, &SystemCredentialVault)
            .map_err(|e| e.to_string())?
    };

    Ok(build_stt_provider_diagnostics(
        &provider,
        &resolved_api_key,
        custom_base_url.as_deref(),
        custom_model.as_deref(),
        provider_region.as_deref(),
    ))
}

#[tauri::command]
// Keep these as explicit IPC fields so older desktop callers remain wire-compatible.
#[allow(clippy::too_many_arguments)]
pub async fn test_stt_connection(
    api_key: String,
    provider: String,
    custom_base_url: Option<String>,
    custom_model: Option<String>,
    volcengine_resource_id: Option<String>,
    provider_region: Option<String>,
    token_store: tauri::State<'_, SessionTokenStore>,
    client: tauri::State<'_, reqwest::Client>,
    #[cfg(target_os = "macos")] models: tauri::State<'_, crate::local_models::LocalModels>,
) -> Result<bool, String> {
    if provider == stt::config::LOCAL_SENSEVOICE_PROVIDER {
        #[cfg(target_os = "macos")]
        {
            // For the local provider `custom_model` names the local model to test.
            let manager = models.get(Some(stt::local_sensevoice::model_id_for(
                custom_model.as_deref(),
            )))?;
            if manager.status() != crate::local_models::LocalModelState::Ready {
                return Err("Local recognition model is not downloaded".into());
            }
            stt::local_sensevoice::test_model(&manager.model_dir()).await?;
            return Ok(true);
        }
        #[cfg(not(target_os = "macos"))]
        return Err("Local recognition is macOS-only".into());
    }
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

    let api_key = resolve_config_secret(&api_key, "stt", &provider, &SystemCredentialVault)
        .map_err(|e| e.to_string())?;

    if stt::config::stt_provider_requires_api_key(&provider) && api_key.is_empty() {
        return Ok(false);
    }

    match provider.as_str() {
        "deepgram" => {
            let resp = client
                .get("https://api.deepgram.com/v1/projects")
                .header("Authorization", format!("Token {}", api_key))
                .timeout(std::time::Duration::from_secs(10))
                .send()
                .await
                .map_err(|e| e.to_string())?;
            Ok(resp.status().is_success())
        }
        "assemblyai" => {
            let resp = client
                .get("https://api.assemblyai.com/v2/transcript?limit=1")
                .header("Authorization", api_key)
                .timeout(std::time::Duration::from_secs(10))
                .send()
                .await
                .map_err(|e| e.to_string())?;
            Ok(resp.status().is_success())
        }
        stt::volcengine::VOLCENGINE_DOUBAO_PROVIDER => Ok(check_volcengine_doubao_connection(
            &api_key,
            volcengine_resource_id,
        )
        .await
        .is_ok()),
        stt::aliyun_qwen3_asr::ALIYUN_QWEN3_ASR_PROVIDER => {
            Ok(check_aliyun_qwen3_connection(&api_key, provider_region)
                .await
                .is_ok())
        }
        stt::aliyun_qwen_audio::ALIYUN_QWEN_AUDIO_PROVIDER => Ok(
            check_aliyun_qwen_audio_connection(&api_key, provider_region)
                .await
                .is_ok(),
        ),
        stt::config::APPLE_SPEECH_PROVIDER => {
            let authorization = stt::apple_speech::request_apple_speech_authorization()
                .map_err(|e| e.to_string())?;
            if authorization != stt::apple_speech::AppleSpeechAuthorizationStatus::Authorized {
                return Ok(false);
            }
            Ok(stt::apple_speech::apple_speech_availability(None).ready)
        }
        "openai-whisper" => Ok(check_openai_whisper_model(&client, &api_key).await.is_ok()),
        _ => {
            let cfg = resolve_whisper_test_config(&provider, custom_base_url, custom_model)?;

            let silent_pcm = vec![0u8; 3200]; // 0.1s at 16kHz 16-bit mono
            let wav = stt::whisper_compat::WhisperCompatProvider::build_wav(&silent_pcm, 16000);

            let file_part = reqwest::multipart::Part::bytes(wav)
                .file_name("test.wav")
                .mime_str("audio/wav")
                .map_err(|e| e.to_string())?;
            let mut form = reqwest::multipart::Form::new()
                .text("model", cfg.model.clone())
                .part("file", file_part);
            for (key, value) in &cfg.extra_fields {
                form = form.text(key.clone(), value.clone());
            }

            let mut request = client
                .post(&cfg.endpoint)
                .multipart(form)
                .timeout(std::time::Duration::from_secs(15));

            if !api_key.trim().is_empty() {
                request = request.header("Authorization", format!("Bearer {}", api_key));
            }

            let resp = request.send().await.map_err(|e| e.to_string())?;
            Ok(resp.status().is_success())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolves_custom_whisper_test_config() {
        let cfg = resolve_whisper_test_config(
            stt::config::CUSTOM_WHISPER_PROVIDER,
            Some("http://localhost:8000/v1".to_string()),
            Some("Systran/faster-whisper-large-v3".to_string()),
        )
        .unwrap();
        assert_eq!(
            cfg.endpoint,
            "http://localhost:8000/v1/audio/transcriptions"
        );
        assert!(!cfg.api_key_required);
    }

    #[test]
    fn custom_whisper_test_config_requires_model() {
        let err = resolve_whisper_test_config(
            stt::config::CUSTOM_WHISPER_PROVIDER,
            Some("http://localhost:8000/v1".to_string()),
            Some(" ".to_string()),
        )
        .unwrap_err();
        assert!(err.contains("Model is required"));
    }

    #[test]
    fn custom_whisper_diagnostics_exposes_local_endpoint() {
        let diagnostics = build_stt_provider_diagnostics(
            stt::config::CUSTOM_WHISPER_PROVIDER,
            "",
            Some("http://localhost:8000/v1"),
            Some("Systran/faster-whisper-large-v3"),
            None,
        );

        assert_eq!(diagnostics.provider, stt::config::CUSTOM_WHISPER_PROVIDER);
        assert_eq!(diagnostics.kind, "localCompatible");
        assert_eq!(
            diagnostics.endpoint.as_deref(),
            Some("http://localhost:8000/v1/audio/transcriptions")
        );
        assert_eq!(
            diagnostics.model.as_deref(),
            Some("Systran/faster-whisper-large-v3")
        );
        assert!(!diagnostics.requires_api_key);
        assert!(diagnostics.ready);
        assert!(diagnostics.issues.is_empty());
    }

    #[test]
    fn custom_whisper_diagnostics_reports_invalid_config() {
        let diagnostics = build_stt_provider_diagnostics(
            stt::config::CUSTOM_WHISPER_PROVIDER,
            "",
            Some("file:///tmp/server"),
            Some(" "),
            None,
        );

        assert_eq!(diagnostics.kind, "localCompatible");
        assert!(!diagnostics.ready);
        assert_eq!(diagnostics.issues.len(), 1);
        assert_eq!(diagnostics.issues[0].code, "invalid_custom_whisper_config");
    }

    #[test]
    fn remote_stt_diagnostics_requires_api_key() {
        let diagnostics = build_stt_provider_diagnostics("deepgram", "", None, None, None);

        assert_eq!(diagnostics.kind, "byokRemote");
        assert!(diagnostics.requires_api_key);
        assert!(!diagnostics.ready);
        assert_eq!(diagnostics.issues.len(), 1);
        assert_eq!(diagnostics.issues[0].code, "missing_api_key");
    }

    #[test]
    fn aliyun_qwen3_diagnostics_exposes_realtime_endpoint() {
        let diagnostics = build_stt_provider_diagnostics(
            "aliyun-qwen3-asr",
            "",
            None,
            None,
            Some(stt::aliyun_qwen3_asr::ALIYUN_QWEN3_ASR_REGION_INTERNATIONAL),
        );

        assert_eq!(diagnostics.kind, "byokRemote");
        assert_eq!(
            diagnostics.endpoint.as_deref(),
            Some(stt::aliyun_qwen3_asr::ALIYUN_QWEN3_ASR_INTERNATIONAL_URL)
        );
        assert_eq!(
            diagnostics.model.as_deref(),
            Some("qwen3-asr-flash-realtime")
        );
        assert_eq!(diagnostics.issues[0].code, "missing_api_key");
    }

    #[test]
    fn apple_speech_diagnostics_are_platform_gated_builtin_local() {
        let diagnostics = build_stt_provider_diagnostics("apple-speech", "", None, None, None);

        assert_eq!(diagnostics.provider, "apple-speech");
        assert_eq!(diagnostics.kind, "builtinLocal");
        assert!(!diagnostics.requires_api_key);
        assert!(!diagnostics.api_key_configured);
        assert_eq!(diagnostics.endpoint, None);
        assert_eq!(diagnostics.model.as_deref(), Some("Apple Speech"));

        #[cfg(target_os = "macos")]
        {
            if diagnostics.ready {
                assert!(diagnostics.issues.is_empty());
            } else {
                assert!(!diagnostics.issues.is_empty());
            }
        }

        #[cfg(not(target_os = "macos"))]
        {
            assert!(!diagnostics.ready);
            assert_eq!(diagnostics.issues[0].code, "unsupported_platform");
        }
    }

    #[test]
    fn apple_speech_diagnostics_reports_authorization_issue() {
        let diagnostics = build_apple_speech_diagnostics(
            "apple-speech",
            stt::apple_speech::AppleSpeechAvailability::from_parts(
                true,
                stt::apple_speech::AppleSpeechAuthorizationStatus::Denied,
                Some("en-US".to_string()),
                None,
            ),
        );

        assert!(!diagnostics.ready);
        assert_eq!(diagnostics.kind, "builtinLocal");
        assert_eq!(diagnostics.issues.len(), 1);
        assert_eq!(diagnostics.issues[0].code, "speech_permission_denied");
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
}

#[tauri::command]
// Keep these as explicit IPC fields so older desktop callers remain wire-compatible.
#[allow(clippy::too_many_arguments)]
pub async fn bench_stt_connection(
    api_key: String,
    provider: String,
    custom_base_url: Option<String>,
    custom_model: Option<String>,
    volcengine_resource_id: Option<String>,
    provider_region: Option<String>,
    token_store: tauri::State<'_, SessionTokenStore>,
    client: tauri::State<'_, reqwest::Client>,
    #[cfg(target_os = "macos")] models: tauri::State<'_, crate::local_models::LocalModels>,
) -> Result<u32, String> {
    if provider == stt::config::LOCAL_SENSEVOICE_PROVIDER {
        #[cfg(target_os = "macos")]
        {
            let manager = models.get(Some(stt::local_sensevoice::model_id_for(
                custom_model.as_deref(),
            )))?;
            if manager.status() != crate::local_models::LocalModelState::Ready {
                return Err("Local recognition model is not downloaded".into());
            }
            let elapsed = stt::local_sensevoice::test_model(&manager.model_dir()).await?;
            return Ok(elapsed);
        }
        #[cfg(not(target_os = "macos"))]
        return Err("Local recognition is macOS-only".into());
    }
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
        let t0 = std::time::Instant::now();
        let resp = with_desktop_client_version(
            client.get(format!("{}/api/subscription/status", api_base)),
        )
        .header("Authorization", format!("Bearer {}", token))
        .timeout(std::time::Duration::from_secs(10))
        .send()
        .await
        .map_err(|e| e.to_string())?;
        let elapsed = t0.elapsed().as_millis() as u32;
        if !resp.status().is_success() {
            return Err("Request failed".to_string());
        }
        let body: serde_json::Value = resp.json().await.map_err(|e| e.to_string())?;
        if !has_managed_cloud_access(&body) {
            return Err("Cloud plan required".to_string());
        }
        return Ok(elapsed);
    }

    let api_key = resolve_config_secret(&api_key, "stt", &provider, &SystemCredentialVault)
        .map_err(|e| e.to_string())?;

    if stt::config::stt_provider_requires_api_key(&provider) && api_key.is_empty() {
        return Err("API key is empty".to_string());
    }

    if matches!(
        provider.as_str(),
        "openai-whisper" | "groq-whisper" | "siliconflow"
    ) {
        if let Some(model) = custom_model.as_deref().filter(|m| !m.trim().is_empty()) {
            let cfg = searchable_whisper_config(&provider, None, model)?;
            return probe_whisper_model(&client, &api_key, &cfg).await;
        }
    }

    match provider.as_str() {
        "deepgram" => {
            let t0 = std::time::Instant::now();
            let resp = client
                .get("https://api.deepgram.com/v1/projects")
                .header("Authorization", format!("Token {}", api_key))
                .timeout(std::time::Duration::from_secs(10))
                .send()
                .await
                .map_err(|e| e.to_string())?;
            let elapsed = t0.elapsed().as_millis() as u32;
            if !resp.status().is_success() {
                return Err(format!("HTTP {}", resp.status()));
            }
            Ok(elapsed)
        }
        "assemblyai" => {
            let t0 = std::time::Instant::now();
            let resp = client
                .get("https://api.assemblyai.com/v2/transcript?limit=1")
                .header("Authorization", api_key)
                .timeout(std::time::Duration::from_secs(10))
                .send()
                .await
                .map_err(|e| e.to_string())?;
            let elapsed = t0.elapsed().as_millis() as u32;
            if !resp.status().is_success() {
                return Err(format!("HTTP {}", resp.status()));
            }
            Ok(elapsed)
        }
        stt::volcengine::VOLCENGINE_DOUBAO_PROVIDER => {
            let t0 = std::time::Instant::now();
            check_volcengine_doubao_connection(&api_key, volcengine_resource_id).await?;
            Ok(t0.elapsed().as_millis() as u32)
        }
        stt::aliyun_qwen3_asr::ALIYUN_QWEN3_ASR_PROVIDER => {
            let t0 = std::time::Instant::now();
            check_aliyun_qwen3_connection(&api_key, provider_region).await?;
            Ok(t0.elapsed().as_millis() as u32)
        }
        stt::aliyun_qwen_audio::ALIYUN_QWEN_AUDIO_PROVIDER => {
            let t0 = std::time::Instant::now();
            check_aliyun_qwen_audio_connection(&api_key, provider_region).await?;
            Ok(t0.elapsed().as_millis() as u32)
        }
        stt::config::APPLE_SPEECH_PROVIDER => {
            if stt::apple_speech::is_available_on_current_platform() {
                Ok(0)
            } else {
                Err("Apple Speech is only available on macOS".to_string())
            }
        }
        "openai-whisper" => {
            let t0 = std::time::Instant::now();
            check_openai_whisper_model(&client, &api_key).await?;
            Ok(t0.elapsed().as_millis() as u32)
        }
        _ => {
            let cfg = resolve_whisper_test_config(&provider, custom_base_url, custom_model)?;

            let silent_pcm = vec![0u8; 3200]; // 0.1s at 16kHz 16-bit mono
            let wav = stt::whisper_compat::WhisperCompatProvider::build_wav(&silent_pcm, 16000);

            let file_part = reqwest::multipart::Part::bytes(wav)
                .file_name("test.wav")
                .mime_str("audio/wav")
                .map_err(|e| e.to_string())?;
            let mut form = reqwest::multipart::Form::new()
                .text("model", cfg.model.clone())
                .part("file", file_part);
            for (key, value) in &cfg.extra_fields {
                form = form.text(key.clone(), value.clone());
            }

            let t0 = std::time::Instant::now();
            let mut request = client
                .post(&cfg.endpoint)
                .multipart(form)
                .timeout(std::time::Duration::from_secs(15));

            if !api_key.trim().is_empty() {
                request = request.header("Authorization", format!("Bearer {}", api_key));
            }

            let resp = request.send().await.map_err(|e| e.to_string())?;
            let elapsed = t0.elapsed().as_millis() as u32;
            if !resp.status().is_success() {
                return Err(format!("HTTP {}", resp.status()));
            }
            Ok(elapsed)
        }
    }
}

#[cfg(test)]
mod speech_model_search_tests {
    use super::*;

    #[test]
    fn aliyun_family_filter_is_conservative() {
        for id in [
            "qwen3-asr-flash-realtime",
            "qwen3-asr-flash-realtime-2026-01-02",
            "qwen3-asr-flash-realtime-20260102",
        ] {
            assert_eq!(aliyun_model_family(id), Some("aliyun-qwen3-asr"));
        }
        for id in [
            "qwen-audio-3.0-asr-flash-streaming",
            "qwen-audio-3.1-asr-flash-streaming-20260102",
            "fun-asr-realtime",
            "fun-asr-realtime-2026-02-28",
            "fun-asr-realtime-20260228",
            "paraformer-realtime-v1",
            "paraformer-realtime-v2",
        ] {
            assert_eq!(aliyun_model_family(id), Some("aliyun-qwen-audio"));
        }
        for id in [
            "qwen3-asr-flash-realtime-filetrans",
            "qwen3-asr-flash-realtime-2026-omni",
            "qwen-audio-3.2-asr-flash-streaming",
            "paraformer-realtime-8k-v2",
            "paraformer-realtime-8k-v1",
            "paraformer-v2",
            "paraformer-realtime-v2-extra",
            "paraformer-realtime",
            "paraformer-realtime-v",
            "fun-asr",
            "fun-asr-mtl",
            "fun-asr-filetrans",
            "fun-asr-realtime-filetrans",
            "fun-asr-flash-8k-realtime",
            "fun-asr-flash-8k-realtime-2026-01-28",
            "fun-asr-realtime-8k",
            "fun-asr-realtime-2026-02-28-8k",
            "fun-asr-realtime-2026-02-28-omni",
            "qwen-omni",
            "qwen-audio-3.0-asr-flash-filetrans",
        ] {
            assert_eq!(aliyun_model_family(id), None, "{id}");
        }
    }

    #[test]
    fn paraformer_support_depends_on_region() {
        let ids = vec![
            "paraformer-realtime-v2".into(),
            "fun-asr-realtime".into(),
            "paraformer-realtime-8k-v2".into(),
        ];
        let mainland = classify_aliyun_models(ids.clone(), "china-mainland").unwrap();
        let para = mainland
            .iter()
            .find(|m| m.id == "paraformer-realtime-v2")
            .unwrap();
        assert!(para.supported && para.reason.is_none());
        let international = classify_aliyun_models(ids, "international").unwrap();
        let para = international
            .iter()
            .find(|m| m.id == "paraformer-realtime-v2")
            .unwrap();
        assert!(!para.supported && para.reason == Some("beijing_only"));
        assert_eq!(
            validate_aliyun_model_region(Some(&para.id), Some("international/ws-test"))
                .unwrap_err(),
            "Paraformer is only available in the China (Beijing) region"
        );
        assert!(validate_aliyun_model_region(
            Some("fun-asr-realtime"),
            Some("international/ws-test")
        )
        .is_ok());
    }

    #[test]
    fn international_list_never_adds_models_the_service_did_not_return() {
        let list =
            classify_aliyun_models(vec!["fun-asr-realtime".into()], "international").unwrap();
        assert_eq!(
            list.iter().map(|m| m.id.as_str()).collect::<Vec<_>>(),
            vec!["fun-asr-realtime"]
        );
        assert!(classify_aliyun_models(vec![], "international").is_err());
    }

    #[tokio::test]
    async fn paraformer_probe_rejects_international_before_network() {
        let error = probe_aliyun_model(
            "fake-key",
            "paraformer-realtime-v2",
            "international",
            "ws-test",
        )
        .await
        .unwrap_err();
        assert_eq!(
            error,
            "Paraformer is only available in the China (Beijing) region"
        );
    }

    #[test]
    fn aliyun_list_endpoints_require_workspace_for_mainland() {
        assert_eq!(
            aliyun_models_endpoint("international", "").unwrap(),
            "https://dashscope-intl.aliyuncs.com/api/v1/models"
        );
        assert_eq!(
            aliyun_models_endpoint("china-mainland", "ws-123").unwrap(),
            "https://ws-123.cn-beijing.maas.aliyuncs.com/api/v1/models"
        );
        assert!(aliyun_models_endpoint("china-mainland", "").is_err());
        assert!(aliyun_models_endpoint("china-mainland", "bad!id").is_err());
        assert!(aliyun_models_endpoint("hong-kong", "ws-123").is_err());
    }

    #[test]
    fn model_search_and_check_log_lines_hold_no_key_workspace_or_address() {
        let list = SttModelList::Aliyun(
            classify_aliyun_models(
                vec![
                    "qwen3-asr-flash-realtime".into(),
                    "paraformer-v2".into(),
                    "fun-asr-realtime".into(),
                ],
                "china-mainland",
            )
            .unwrap(),
        );
        let line = model_search_log_line(
            "aliyun-qwen-audio",
            "china-mainland",
            &Ok(list),
            std::time::Duration::from_millis(321),
        );
        assert_eq!(
            line,
            "STT model search passed in 321ms (provider=aliyun-qwen-audio region=china-mainland): 3 models; supported=[fun-asr-realtime, qwen3-asr-flash-realtime]; unsupported=[paraformer-v2]"
        );
        assert_eq!(
            model_search_log_line(
                "openai-whisper",
                "",
                &Ok(SttModelList::Whisper(vec!["whisper-1".into()])),
                std::time::Duration::from_millis(5)
            ),
            "STT model search passed in 5ms (provider=openai-whisper): 1 models [whisper-1]"
        );
        assert_eq!(
            model_search_log_line(
                "aliyun-qwen3-asr",
                "international",
                &Err("HTTP 401 Unauthorized".to_string()),
                std::time::Duration::from_millis(40)
            ),
            "STT model search failed after 40ms (provider=aliyun-qwen3-asr region=international): HTTP 401 Unauthorized"
        );
        assert_eq!(
            model_probe_log_line(
                "aliyun-qwen-audio",
                "fun-asr-realtime",
                &Ok(212),
                std::time::Duration::from_millis(215)
            ),
            "STT model check passed in 212ms (provider=aliyun-qwen-audio model=fun-asr-realtime)"
        );
        assert_eq!(
            model_probe_log_line(
                "aliyun-qwen-audio",
                "fun-asr-realtime",
                &Err("Alibaba model session failed".to_string()),
                std::time::Duration::from_millis(5003)
            ),
            "STT model check failed after 5003ms (provider=aliyun-qwen-audio model=fun-asr-realtime): Alibaba model session failed"
        );
    }

    #[test]
    fn stt_model_list_serializes_by_provider_without_changing_whisper_shape() {
        let aliyun = SttModelList::Aliyun(
            classify_aliyun_models(
                vec!["fun-asr".into(), "qwen3-asr-flash-realtime".into()],
                "china-mainland",
            )
            .unwrap(),
        );
        assert_eq!(
            serde_json::to_value(aliyun).unwrap(),
            serde_json::json!([
                {"id": "qwen3-asr-flash-realtime", "supported": true, "provider": "aliyun-qwen3-asr", "reason": null},
                {"id": "fun-asr", "supported": false, "provider": null, "reason": null}
            ])
        );
        assert_eq!(
            serde_json::to_value(SttModelList::Whisper(vec!["whisper-1".into()])).unwrap(),
            serde_json::json!(["whisper-1"])
        );
    }

    #[test]
    fn aliyun_list_preserves_unsupported_only_and_rejects_empty() {
        let list = classify_aliyun_models(
            vec!["paraformer".into(), "fun-asr".into(), "fun-asr".into()],
            "china-mainland",
        )
        .unwrap();
        assert_eq!(
            list.iter().map(|m| m.id.as_str()).collect::<Vec<_>>(),
            vec!["fun-asr", "paraformer"]
        );
        assert!(list.iter().all(|m| !m.supported && m.provider.is_none()));
        assert!(classify_aliyun_models(vec![], "china-mainland").is_err());
    }

    #[tokio::test]
    async fn aliyun_list_paginates_and_filters_using_mock_server() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            for page in 1..=2 {
                let (mut socket, _) = listener.accept().await.unwrap();
                let mut bytes = vec![0u8; 8192];
                let n = socket.read(&mut bytes).await.unwrap();
                let request = String::from_utf8_lossy(&bytes[..n]);
                assert!(request.contains("capabilities=ASR&capabilities=Realtime-ASR"));
                assert!(request.contains(&format!("page_no={page}")));
                let body = if page == 1 {
                    r#"{"output":{"total":5,"models":[{"model":"fun-asr"},{"model":"qwen3-asr-flash-realtime-20261001"},{"model":"paraformer"}]}}"#
                } else {
                    r#"{"output":{"total":5,"models":[{"model":"qwen-audio-3.0-asr-flash-streaming"},{"model":"fun-asr"}]}}"#
                };
                let response = format!(
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    body.len(),
                    body
                );
                socket.write_all(response.as_bytes()).await.unwrap();
            }
        });
        let result = fetch_aliyun_models(
            &reqwest::Client::new(),
            "fake-key",
            &format!("http://{addr}/api/v1/models"),
            "china-mainland",
        )
        .await
        .unwrap();
        assert_eq!(
            result,
            vec![
                AliyunSttModel {
                    id: "qwen-audio-3.0-asr-flash-streaming".into(),
                    supported: true,
                    provider: Some("aliyun-qwen-audio"),
                    reason: None
                },
                AliyunSttModel {
                    id: "qwen3-asr-flash-realtime-20261001".into(),
                    supported: true,
                    provider: Some("aliyun-qwen3-asr"),
                    reason: None
                },
                AliyunSttModel {
                    id: "fun-asr".into(),
                    supported: false,
                    provider: None,
                    reason: None
                },
                AliyunSttModel {
                    id: "paraformer".into(),
                    supported: false,
                    provider: None,
                    reason: None
                },
            ]
        );
        server.await.unwrap();
    }

    #[test]
    fn filters_speech_models_and_respects_metadata_with_fallback() {
        let body = serde_json::json!({"data": [
            {"id":"gpt-chat"}, {"id":"whisper-1"},
            {"id":"Vendor/Model", "pipeline_tag":"automatic-speech-recognition"},
            {"id":"whisper-tts", "type":"text-to-speech"},
            {"id":"SenseVoiceSmall"}
        ]});
        assert_eq!(
            speech_models_from_list(&body),
            vec!["SenseVoiceSmall", "Vendor/Model", "whisper-1"]
        );
        assert_eq!(
            speech_models_from_list(&serde_json::json!({"data":[{"id":"unknown"}]})),
            vec!["unknown"]
        );
        assert!(speech_models_from_list(&serde_json::json!({})).is_empty());
    }

    #[test]
    fn derives_models_url_and_rejects_unsupported_providers() {
        let cfg = searchable_whisper_config(
            "custom-whisper",
            Some("http://localhost:8000/v1/audio/transcriptions?version=1"),
            "model",
        )
        .unwrap();
        assert_eq!(
            stt_models_endpoint(&cfg.endpoint).unwrap(),
            "http://localhost:8000/v1/models?version=1"
        );
        assert!(searchable_whisper_config("deepgram", None, "model").is_err());
        assert!(searchable_whisper_config(
            "custom-whisper",
            Some("https://user:secret@example.com"),
            "model"
        )
        .is_err());
    }

    #[tokio::test]
    async fn fetch_and_probe_send_only_synthetic_audio_to_mock_server() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        use tokio::net::TcpListener;

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let mut requests = Vec::new();
            for index in 0..2 {
                let (mut socket, _) = listener.accept().await.unwrap();
                let mut request = Vec::new();
                loop {
                    let mut buffer = [0u8; 4096];
                    let n = socket.read(&mut buffer).await.unwrap();
                    if n == 0 {
                        break;
                    }
                    request.extend_from_slice(&buffer[..n]);
                    if let Some(end) = request.windows(4).position(|w| w == b"\r\n\r\n") {
                        let headers = String::from_utf8_lossy(&request[..end]);
                        let length = headers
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
                }
                let body = if index == 0 {
                    r#"{"data":[{"id":"Vendor/asr"},{"id":"chat"}]}"#
                } else {
                    r#"{"text":""}"#
                };
                let response = format!("HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}", body.len(), body);
                socket.write_all(response.as_bytes()).await.unwrap();
                requests.push(request);
            }
            requests
        });
        let cfg = searchable_whisper_config(
            "custom-whisper",
            Some(&format!("http://{address}/v1")),
            "Vendor/asr",
        )
        .unwrap();
        let client = reqwest::Client::new();
        assert_eq!(
            fetch_speech_models(&client, "fake-key", &cfg.endpoint)
                .await
                .unwrap(),
            vec!["Vendor/asr"]
        );
        probe_whisper_model(&client, "fake-key", &cfg)
            .await
            .unwrap();
        let requests = server.await.unwrap();
        assert!(requests[0].starts_with(b"GET /v1/models HTTP/1.1"));
        assert!(requests[1].starts_with(b"POST /v1/audio/transcriptions HTTP/1.1"));
        assert!(requests[1]
            .windows(b"Vendor/asr".len())
            .any(|w| w == b"Vendor/asr"));
        let wav = stt::whisper_compat::WhisperCompatProvider::build_wav(&[0u8; 3200], 16000);
        assert!(requests[1].windows(wav.len()).any(|w| w == wav));
    }

    #[test]
    fn selected_model_is_provider_specific_and_defaults_are_preserved() {
        let mut config = storage::AppConfig {
            stt_provider: "groq-whisper".into(),
            ..Default::default()
        };
        assert_eq!(
            stt::config::selected_whisper_config(&config).unwrap().model,
            "whisper-large-v3-turbo"
        );
        config
            .stt_models
            .insert("groq-whisper".into(), "exact/Model".into());
        assert_eq!(
            stt::config::selected_whisper_config(&config).unwrap().model,
            "exact/Model"
        );
        config.stt_provider = "openai-whisper".into();
        assert_eq!(
            stt::config::selected_whisper_config(&config).unwrap().model,
            "whisper-1"
        );
    }
}
