use anyhow::Result;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicU8, Ordering};
use std::sync::{Arc, Mutex};
use tauri::Emitter;
use tauri::Manager;
use tokio::sync::{mpsc, Notify};

use crate::app_detector;
use crate::app_detector::types::{RecordingContext, TargetAppGuard};
use crate::audio::{AudioCaptureHandle, AudioConfig};
use crate::credentials::{
    resolve_llm_config_secret, resolve_stt_config_secret, CredentialSecretReader,
    SystemCredentialVault,
};
use crate::llm::polish_fallback::{
    finish_primary_attempt, polish_error_summary, polish_failure_kind, polish_with_backup,
    require_polished_text, resolve_backup_config, usable_backup, BackupReason, PolishFailureKind,
    QuotaCooldowns,
};
use crate::llm::{self, LlmConfig, PolishRequest};
use crate::output;
use crate::storage;
use crate::stt::{self, SttConfig, TranscriptEvent};
use crate::SessionTokenStore;

// ─── Timing constants ───

/// On macOS, verify whether the process has been granted Accessibility (Assistive Access)
/// permission. enigo uses CGEventPost under the hood, which requires this permission;
/// without it all synthesised key events are silently dropped by the OS.
/// Returns true on all non-macOS platforms (no permission needed).
pub fn is_accessibility_trusted() -> bool {
    #[cfg(target_os = "macos")]
    {
        #[link(name = "ApplicationServices", kind = "framework")]
        extern "C" {
            fn AXIsProcessTrusted() -> u8;
        }
        unsafe { AXIsProcessTrusted() != 0 }
    }
    #[cfg(not(target_os = "macos"))]
    {
        true
    }
}

/// On macOS, request Accessibility permission and open the system Privacy pane.
/// Returns true if permission is already granted or on non-macOS platforms.
pub fn request_accessibility_permission() -> bool {
    #[cfg(target_os = "macos")]
    {
        if is_accessibility_trusted() {
            return true;
        }

        let trusted_after_prompt = request_accessibility_permission_prompt();

        if let Err(e) = std::process::Command::new("/usr/bin/open")
            .arg("x-apple.systempreferences:com.apple.preference.security?Privacy_Accessibility")
            .spawn()
        {
            tracing::warn!("Failed to open macOS Accessibility settings: {}", e);
        }

        trusted_after_prompt
    }
    #[cfg(not(target_os = "macos"))]
    {
        true
    }
}

#[cfg(target_os = "macos")]
fn request_accessibility_permission_prompt() -> bool {
    use std::ffi::c_void;
    use std::ptr;

    type Boolean = u8;
    type CFDictionaryRef = *const c_void;
    type CFStringRef = *const c_void;
    type CFBooleanRef = *const c_void;

    #[link(name = "ApplicationServices", kind = "framework")]
    extern "C" {
        fn AXIsProcessTrustedWithOptions(options: CFDictionaryRef) -> Boolean;
        static kAXTrustedCheckOptionPrompt: CFStringRef;
    }

    #[link(name = "CoreFoundation", kind = "framework")]
    extern "C" {
        static kCFBooleanTrue: CFBooleanRef;
        fn CFDictionaryCreate(
            allocator: *const c_void,
            keys: *const *const c_void,
            values: *const *const c_void,
            num_values: isize,
            key_callbacks: *const c_void,
            value_callbacks: *const c_void,
        ) -> CFDictionaryRef;
        fn CFRelease(cf: *const c_void);
    }

    unsafe {
        let keys = [kAXTrustedCheckOptionPrompt];
        let values = [kCFBooleanTrue];
        let options = CFDictionaryCreate(
            ptr::null(),
            keys.as_ptr(),
            values.as_ptr(),
            1,
            ptr::null(),
            ptr::null(),
        );

        if options.is_null() {
            return false;
        }

        let trusted = AXIsProcessTrustedWithOptions(options) != 0;
        CFRelease(options);
        trusted
    }
}

/// Delay before capturing selected text to ensure hotkey modifiers are released.
const SELECTED_TEXT_CAPTURE_DELAY_MS: u64 = 60;
/// Interval for polling audio volume during recording.
const VOLUME_POLL_INTERVAL_MS: u64 = 50;
/// Timeout for STT finalization after recording stops.
const STT_FINALIZE_TIMEOUT_SECS: u64 = 120;

fn generate_cloud_operation_id() -> String {
    static COUNTER: AtomicU64 = AtomicU64::new(1);
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let counter = COUNTER.fetch_add(1, Ordering::Relaxed) as u128;
    let mixed = now ^ (counter << 64);

    format!(
        "{:08x}-{:04x}-{:04x}-{:04x}-{:012x}",
        (mixed >> 96) as u32,
        (mixed >> 80) as u16,
        (mixed >> 64) as u16,
        (mixed >> 48) as u16,
        mixed & 0x0000_ffff_ffff_ffff_ffffu128
    )
}

#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum PipelineState {
    Idle,
    Preparing,
    Recording,
    Transcribing,
    Polishing,
    Outputting,
    AskRecording,
    AskThinking,
}

impl PipelineState {
    fn as_u8(self) -> u8 {
        match self {
            Self::Idle => 0,
            Self::Preparing => 1,
            Self::Recording => 2,
            Self::Transcribing => 3,
            Self::Polishing => 4,
            Self::Outputting => 5,
            Self::AskRecording => 6,
            Self::AskThinking => 7,
        }
    }

    fn from_u8(v: u8) -> Self {
        match v {
            1 => Self::Preparing,
            2 => Self::Recording,
            3 => Self::Transcribing,
            4 => Self::Polishing,
            5 => Self::Outputting,
            6 => Self::AskRecording,
            7 => Self::AskThinking,
            _ => Self::Idle,
        }
    }
}

#[derive(Clone)]
struct SttTaskControl {
    id: u64,
    done: Arc<Notify>,
    abort: Arc<Notify>,
}

fn should_finalize_stt_task(
    abort_flag: &AtomicBool,
    active_session_id: &AtomicU64,
    task_session_id: u64,
) -> bool {
    !abort_flag.load(Ordering::SeqCst)
        && active_session_id.load(Ordering::SeqCst) == task_session_id
}

/// STT closes every pause-delimited segment with "。" and segments are joined
/// with a space. Those periods mark pauses, not sentence ends, so they are
/// dropped before polishing and the model re-punctuates by meaning.
fn soften_pause_periods(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '。' && chars.peek().is_some_and(|next| next.is_whitespace()) {
            continue;
        }
        out.push(c);
    }
    out
}

/// Match polished text's ending when a clean dictation skips the model.
fn strip_terminal_period(text: &str) -> &str {
    let mut ending = text.trim_end().chars();
    let period = ending.next_back();
    let before_period = ending.as_str();
    let removable = match period {
        Some('。') => !before_period.ends_with('。'),
        Some('.') => {
            !before_period.ends_with(char::is_numeric) && !ending.rev().take(4).any(|c| c == '.')
        }
        _ => false,
    };

    if removable && !before_period.trim().is_empty() {
        before_period
    } else {
        text
    }
}

/// Whether a clean short dictation may be typed without the model. Anything
/// that changes even clean text needs the model: translation, scenes, a custom
/// prompt, script conversion, the Professional rewrite, or email formatting.
fn clean_dictation_may_skip_polish(
    config: &storage::AppConfig,
    family: crate::app_detector::types::ContextFamily,
) -> bool {
    !config.translate_enabled
        && config.active_scene.is_none()
        && config.polish_custom_prompt.trim().is_empty()
        && config.polish_chinese_script == "preserve"
        && config.polish_style != "professional"
        && !(config.context_adaptation_enabled
            && family == crate::app_detector::types::ContextFamily::Email)
}

/// Plain dictation typed at the cursor: not Ask, not a spoken command, nothing selected and no
/// translation. Only this kind of output has its closing period dropped.
fn is_plain_dictation(
    config: &storage::AppConfig,
    voice_mode: crate::voice_intent::VoiceMode,
    intent_kind: crate::voice_intent::VoiceIntentKind,
    selected_text: Option<&str>,
) -> bool {
    voice_mode == crate::voice_intent::VoiceMode::Dictate
        && intent_kind == crate::voice_intent::VoiceIntentKind::DictateInsert
        && !selected_text_has_content(selected_text)
        && !config.translate_enabled
}

/// The prompt forbids a closing period, but some models add one anyway. Plain dictation drops
/// it as the skip-polish path does; commands, Ask and translation keep the model's text.
fn polished_dictation_ending(polished: &str, plain_dictation: bool) -> &str {
    if plain_dictation {
        strip_terminal_period(polished)
    } else {
        polished
    }
}

/// What the "skip polish when clean" gate decided. It is decided before any credential is read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CleanDictationGate {
    /// Polish is off, the setting is off, or this is not a clean-skippable dictation.
    NotChecked,
    /// Clean enough to type as recognized: no model, so no credential is needed.
    Clean,
    NeedsPolish(crate::polish_gate::PolishReason),
}

fn clean_dictation_gate(
    config: &storage::AppConfig,
    family: crate::app_detector::types::ContextFamily,
    plain_dictation: bool,
    text: &str,
    terms: &crate::term_matcher::TermMatcher,
    correction_rules: &[llm::CorrectionRule],
) -> CleanDictationGate {
    if !(config.polish_enabled
        && config.skip_polish_when_clean
        && plain_dictation
        && clean_dictation_may_skip_polish(config, family))
    {
        return CleanDictationGate::NotChecked;
    }
    let mut correction_patterns: Vec<&str> = terms
        .terms_with_aliases()
        .flat_map(|(_, aliases)| aliases.iter().map(String::as_str))
        .collect();
    correction_patterns.extend(
        correction_rules
            .iter()
            .filter(|rule| rule.enabled)
            .take(100)
            .map(|rule| rule.pattern.as_str()),
    );
    match crate::polish_gate::polish_reason(&crate::polish_gate::PolishGateInput {
        text,
        max_chars: config.skip_polish_max_chars as usize,
        structured_style: config.polish_style == "structured",
        correction_patterns: &correction_patterns,
        recognizer_writes_punctuation: crate::local_models::recognizer_writes_punctuation(
            &config.stt_provider,
            config
                .stt_models
                .get(&config.stt_provider)
                .map(String::as_str),
        ),
        terms: Some(terms),
    }) {
        None => CleanDictationGate::Clean,
        Some(reason) => CleanDictationGate::NeedsPolish(reason),
    }
}

/// The primary model's key, or `None` when a clean dictation skips the model. The vault is not
/// read in that case: the first keychain read after a reinstall once took 5 s for a sentence
/// that never needed a key. With polish off the key is not needed either.
fn polish_api_key<V: CredentialSecretReader>(
    config: &storage::AppConfig,
    session_token: String,
    gate: CleanDictationGate,
    vault: &V,
) -> Option<String> {
    if gate == CleanDictationGate::Clean {
        return None;
    }
    if config.llm_provider == "cloud" {
        return Some(session_token);
    }
    if !config.polish_enabled {
        return Some(String::new());
    }
    Some(match resolve_llm_config_secret(config, vault) {
        Ok(secret) => secret,
        Err(error) => {
            tracing::warn!("Failed to read LLM credential: {error}");
            String::new()
        }
    })
}

fn uses_vault_polish_key(config: &storage::AppConfig) -> bool {
    config.polish_enabled
        && config.llm_provider != "cloud"
        && crate::llm::provider_requires_api_key(&config.llm_provider)
        && config.llm_api_key.trim().is_empty()
}

/// Where to open a connection ahead of the next dictation, if anywhere.
#[derive(Debug, Clone, PartialEq, Eq)]
enum SttPreWarm {
    Warm {
        endpoint: String,
        managed_cloud: bool,
    },
    /// Runs on this Mac, or the endpoint cannot be derived from the settings yet (a custom URL
    /// that does not parse, a missing Alibaba Workspace ID).
    NothingToWarm,
    /// A provider id this function has no entry for.
    Unknown,
}

/// Alibaba's realtime endpoints are WebSockets; a HEAD request needs the same host over https.
fn https_for_websocket(url: &str) -> String {
    match url.strip_prefix("wss://") {
        Some(rest) => format!("https://{rest}"),
        None => url.to_string(),
    }
}

fn stt_pre_warm_target(config: &storage::AppConfig) -> SttPreWarm {
    let warm = |endpoint: &str| SttPreWarm::Warm {
        endpoint: endpoint.to_string(),
        managed_cloud: false,
    };
    match config.stt_provider.as_str() {
        "cloud" => SttPreWarm::Warm {
            endpoint: format!("{}/api/proxy/stt", crate::api_base_url()),
            managed_cloud: true,
        },
        "glm-asr" => warm("https://open.bigmodel.cn/api/paas/v4/audio/transcriptions"),
        "openai-whisper" => warm("https://api.openai.com/v1/audio/transcriptions"),
        "groq-whisper" => warm("https://api.groq.com/openai/v1/audio/transcriptions"),
        "siliconflow" => warm("https://api.siliconflow.cn/v1/audio/transcriptions"),
        "deepgram" => warm("https://api.deepgram.com/v1/listen"),
        "assemblyai" => warm("https://api.assemblyai.com/v2/transcript"),
        stt::volcengine::VOLCENGINE_DOUBAO_PROVIDER => {
            warm("https://openspeech.bytedance.com/api/v3/sauc/bigmodel_async")
        }
        // The same host the realtime client connects to for the configured region.
        stt::aliyun_qwen3_asr::ALIYUN_QWEN3_ASR_PROVIDER => {
            let region = stt::provider_region_setting(config);
            warm(&https_for_websocket(
                stt::aliyun_qwen3_asr::qwen_realtime_url(region.as_deref()),
            ))
        }
        // Qwen-Audio / Fun-ASR connect to a host named after the user's Workspace ID.
        stt::aliyun_qwen_audio::ALIYUN_QWEN_AUDIO_PROVIDER => {
            let region = stt::provider_region_setting(config);
            stt::aliyun_qwen_audio::endpoint_url(region.as_deref())
                .map(|url| warm(&https_for_websocket(&url)))
                .unwrap_or(SttPreWarm::NothingToWarm)
        }
        stt::config::LOCAL_SENSEVOICE_PROVIDER | stt::config::APPLE_SPEECH_PROVIDER => {
            SttPreWarm::NothingToWarm
        }
        stt::config::CUSTOM_WHISPER_PROVIDER => {
            stt::config::normalize_custom_whisper_endpoint(&config.stt_custom_base_url)
                .map(|endpoint| warm(&endpoint))
                .unwrap_or(SttPreWarm::NothingToWarm)
        }
        _ => SttPreWarm::Unknown,
    }
}

/// Error texts can carry server bodies, so the log keeps only where startup failed.
fn recording_startup_failure_category<A>(
    error: &crate::audio::RecordingStartupError<A, crate::error::AppError>,
) -> String {
    use crate::error::AppError;
    let stt_kind = |error: &AppError| match error {
        AppError::Network(_) => "network".to_string(),
        AppError::Timeout(_) => "timeout".to_string(),
        AppError::Api { status, .. } => format!("HTTP {status}"),
        AppError::Auth(_) => "auth".to_string(),
        AppError::Quota(_) | AppError::LlmQuota(_) => "quota".to_string(),
        AppError::Output(_) => "output".to_string(),
        AppError::Config(_) => "config".to_string(),
        AppError::CloudSessionInvalid => "cloud session".to_string(),
    };
    match error {
        crate::audio::RecordingStartupError::Audio(_) => "audio".to_string(),
        crate::audio::RecordingStartupError::Stt(error) => format!("stt ({})", stt_kind(error)),
        crate::audio::RecordingStartupError::Timeout => "timeout".to_string(),
    }
}

fn has_polish_route(polish_enabled: bool, primary_usable: bool, backup_usable: bool) -> bool {
    polish_enabled && (primary_usable || backup_usable)
}

/// The text to offer for copying: the result when there is one, otherwise the
/// raw transcript (polish failed and nothing was generated). A spoken command
/// ("make this formal") is not text to paste, so it is not offered.
fn rescue_text<'a>(
    final_text: &'a str,
    raw_text: &'a str,
    spoken_command: bool,
) -> Option<&'a str> {
    if !final_text.trim().is_empty() {
        Some(final_text)
    } else if spoken_command {
        None
    } else {
        Some(raw_text)
    }
}

/// What came back from speech recognition.
enum SttWait {
    Transcript(String),
    /// Recognition failed (or timed out) while speech was detected.
    /// Carries the user-facing error plus any partial text received before failure.
    Failed {
        error: crate::error::UserError,
        partial: Option<String>,
    },
    Nothing,
}

fn local_fallback_stt_config(model_dir: String, model_id: &str, hotwords: &[String]) -> SttConfig {
    SttConfig {
        api_key: String::new(),
        language: None,
        smart_format: true,
        sample_rate: 16_000,
        resource_id: None,
        operation_id: None,
        managed_audio: None,
        provider_region: None,
        model_dir: Some(model_dir),
        model: Some(model_id.to_string()),
        hotwords: hotwords.to_vec(),
        vocabulary_id: None,
    }
}

fn is_streaming_stt_provider(provider_id: &str) -> bool {
    matches!(
        provider_id,
        "deepgram"
            | "assemblyai"
            | stt::aliyun_qwen3_asr::ALIYUN_QWEN3_ASR_PROVIDER
            | stt::aliyun_qwen_audio::ALIYUN_QWEN_AUDIO_PROVIDER
            | stt::volcengine::VOLCENGINE_DOUBAO_PROVIDER
            | stt::apple_speech::APPLE_SPEECH_PROVIDER
    )
}

async fn transcribe_pcm_with_provider(
    provider: &mut dyn stt::SttProvider,
    stt_config: &SttConfig,
    pcm: &[u8],
    chunk_pace: std::time::Duration,
) -> std::result::Result<String, crate::error::AppError> {
    const REPLAY_CHUNK_BYTES: usize = 3200; // 100ms of 16 kHz 16-bit mono PCM
    if pcm.len() < 2 {
        return Ok(String::new());
    }
    provider.connect(stt_config).await?;
    let mut accumulated = String::new();

    for chunk in pcm.chunks(REPLAY_CHUNK_BYTES) {
        provider.send_audio(chunk).await?;
        if !chunk_pace.is_zero() {
            let deadline = tokio::time::Instant::now() + chunk_pace;
            loop {
                tokio::select! {
                    biased;
                    event = provider.recv_transcript() => {
                        match event {
                            Ok(Some(TranscriptEvent::Final { text, .. })) => {
                                if !text.is_empty() {
                                    accumulated.push_str(&text);
                                    accumulated.push(' ');
                                }
                            }
                            Ok(Some(TranscriptEvent::Error { message })) => {
                                return Err(crate::error::AppError::Config(message));
                            }
                            Ok(_) => {}
                            Err(error) => return Err(error),
                        }
                    }
                    _ = tokio::time::sleep_until(deadline) => break,
                }
            }
        }
    }

    if let Some(trailing) = provider.disconnect().await? {
        accumulated.push_str(&trailing);
    }
    Ok(accumulated.trim().to_string())
}

async fn transcribe_pcm_local(
    model_dir: String,
    model_id: &str,
    pcm: &[u8],
    hotwords: &[String],
) -> std::result::Result<String, crate::error::AppError> {
    let mut provider = stt::create_provider(stt::config::LOCAL_SENSEVOICE_PROVIDER, None, None)?;
    let stt_config = local_fallback_stt_config(model_dir, model_id, hotwords);
    transcribe_pcm_with_provider(
        provider.as_mut(),
        &stt_config,
        pcm,
        std::time::Duration::ZERO,
    )
    .await
}

fn no_speech_user_error() -> crate::error::UserError {
    crate::error::UserError {
        code: "stt_no_speech_detected".to_string(),
        details: None,
        retry_count: 0,
    }
}

fn llm_polish_user_error(error: &crate::error::AppError) -> crate::error::UserError {
    if matches!(error, crate::error::AppError::LlmQuota(_)) {
        return error.to_user_error();
    }

    crate::error::UserError {
        code: "llm_failed".to_string(),
        details: Some(error.to_string()),
        retry_count: 0,
    }
}

fn output_user_error(error: &anyhow::Error) -> crate::error::UserError {
    let details = error.to_string();
    let is_accessibility_error = details.contains("ACCESSIBILITY_REQUIRED");

    crate::error::UserError {
        code: if is_accessibility_error {
            "accessibility_required"
        } else {
            "output_failed"
        }
        .to_string(),
        details: if is_accessibility_error {
            None
        } else {
            Some(details)
        },
        retry_count: 0,
    }
}

fn accessibility_required_user_error() -> crate::error::UserError {
    crate::error::UserError {
        code: "accessibility_required".to_string(),
        details: None,
        retry_count: 0,
    }
}

fn strategy_uses_automated_input(strategy: output::InsertionStrategy) -> bool {
    matches!(
        strategy,
        output::InsertionStrategy::Auto
            | output::InsertionStrategy::Keyboard
            | output::InsertionStrategy::ClipboardPaste
            | output::InsertionStrategy::WindowsSendInput
    )
}

fn effective_strategy_for_accessibility(
    strategy: output::InsertionStrategy,
    accessibility_trusted: bool,
) -> (output::InsertionStrategy, Option<crate::error::UserError>) {
    if !accessibility_trusted && strategy_uses_automated_input(strategy) {
        return (
            output::InsertionStrategy::ClipboardCopyOnly,
            Some(accessibility_required_user_error()),
        );
    }

    (strategy, None)
}

fn streaming_insert_user_error(details: Option<String>) -> crate::error::UserError {
    crate::error::UserError {
        code: "output_streaming_partial".to_string(),
        details,
        retry_count: 0,
    }
}

fn selected_text_has_content(selected_text: Option<&str>) -> bool {
    selected_text.is_some_and(|text| !text.trim().is_empty())
}

fn selected_text_command_requires_llm(selected_text: Option<&str>) -> bool {
    selected_text_has_content(selected_text)
}

fn voice_intent_requires_generated_output(kind: crate::voice_intent::VoiceIntentKind) -> bool {
    !matches!(
        kind,
        crate::voice_intent::VoiceIntentKind::DictateInsert
            | crate::voice_intent::VoiceIntentKind::Search
    )
}

fn history_provider_kind(config: &storage::AppConfig) -> storage::HistoryProviderKind {
    let provider = if config.polish_enabled {
        config.llm_provider.as_str()
    } else {
        config.stt_provider.as_str()
    };
    if provider == "cloud" {
        return storage::HistoryProviderKind::ManagedCloud;
    }
    if provider == "ollama"
        || provider == "apple-speech"
        || provider == stt::config::LOCAL_SENSEVOICE_PROVIDER
        || (provider == "custom-whisper"
            && (config.stt_custom_base_url.contains("localhost")
                || config.stt_custom_base_url.contains("127.0.0.1")))
    {
        return storage::HistoryProviderKind::Local;
    }
    storage::HistoryProviderKind::Byok
}

fn route_pipeline_voice_intent(
    mode: crate::voice_intent::VoiceMode,
    raw_text: &str,
    selected_text: Option<&str>,
    config: &storage::AppConfig,
) -> crate::voice_intent::VoiceIntent {
    let speech_language = if config.stt_language == "multi" {
        crate::voice_intent::SpeechLanguageMode::Automatic
    } else {
        crate::voice_intent::SpeechLanguageMode::Explicit(&config.stt_language)
    };
    crate::voice_intent::VoiceIntentRouter::route(crate::voice_intent::VoiceRouteRequest {
        mode,
        utterance: raw_text,
        has_selected_text: selected_text_has_content(selected_text),
        speech_language,
        flags: config.voice_routing_flags,
    })
}

fn streaming_insert_strategy_for_config(
    config: &storage::AppConfig,
    native_identity: Option<&str>,
    has_selected_text: bool,
    accessibility_trusted: bool,
    keyboard_available: bool,
) -> Option<output::InsertionStrategy> {
    if !config.streaming_insert_enabled || has_selected_text || !accessibility_trusted {
        return None;
    }

    let strategy = output::InsertionStrategy::from_config_value(&config.insertion_strategy)
        .for_target(native_identity)
        .direct_streaming_strategy()?;
    if strategy == output::InsertionStrategy::Keyboard && !keyboard_available {
        return None;
    }

    Some(strategy)
}

fn streaming_insert_strategy_for_runtime(
    config: &storage::AppConfig,
    selected_text: Option<&str>,
    target_guard: &TargetAppGuard,
) -> Option<output::InsertionStrategy> {
    let keyboard_available = output::keyboard::check_keyboard_available().is_ok();
    streaming_insert_strategy_for_config(
        config,
        target_guard.native_identity.as_deref(),
        selected_text_has_content(selected_text),
        is_accessibility_trusted(),
        keyboard_available,
    )
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct ActiveSceneHistoryDiagnostics {
    id: Option<String>,
    source: Option<String>,
    name: Option<String>,
    prompt_chars: Option<i64>,
    prompt_truncated: bool,
}

fn active_scene_history_diagnostics(
    active_scene: Option<&storage::ActiveScene>,
) -> ActiveSceneHistoryDiagnostics {
    match active_scene {
        Some(scene) => {
            let sanitized_prompt = scene.prompt_template.replace('\0', "").trim().to_string();
            let prompt_chars = sanitized_prompt.chars().count();
            ActiveSceneHistoryDiagnostics {
                id: Some(scene.id.clone()),
                source: Some(scene.source.clone()),
                name: Some(scene.name.clone()),
                prompt_chars: Some(prompt_chars.min(storage::SCENE_PROMPT_MAX_CHARS) as i64),
                prompt_truncated: prompt_chars > storage::SCENE_PROMPT_MAX_CHARS,
            }
        }
        None => ActiveSceneHistoryDiagnostics {
            id: None,
            source: None,
            name: None,
            prompt_chars: None,
            prompt_truncated: false,
        },
    }
}

#[derive(Debug, Clone)]
struct StreamingInsertReport {
    strategy: output::InsertionStrategy,
    inserted_text: String,
    attempted_chunks: usize,
    failed: bool,
    target_lost: bool,
    error_message: Option<String>,
}

impl StreamingInsertReport {
    fn new(strategy: output::InsertionStrategy) -> Self {
        Self {
            strategy,
            inserted_text: String::new(),
            attempted_chunks: 0,
            failed: false,
            target_lost: false,
            error_message: None,
        }
    }

    fn chars_inserted(&self) -> usize {
        self.inserted_text.chars().count()
    }

    fn has_inserted_text(&self) -> bool {
        !self.inserted_text.is_empty()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum StreamingRecoveryAction {
    AlreadyComplete,
    InsertSuffix { suffix: String },
    CopyFullToClipboard { reason: String },
    CopyPartialToClipboard { reason: String },
    NoRecoveryNeeded,
}

fn streaming_recovery_action(
    report: &StreamingInsertReport,
    polished_text: Option<&str>,
    llm_succeeded: bool,
    target_still_trusted: bool,
) -> StreamingRecoveryAction {
    if !report.has_inserted_text() {
        return StreamingRecoveryAction::NoRecoveryNeeded;
    }

    if !llm_succeeded {
        return StreamingRecoveryAction::CopyPartialToClipboard {
            reason: "LLM failed after partial streaming insert".to_string(),
        };
    }

    let Some(polished_text) = polished_text else {
        return StreamingRecoveryAction::CopyFullToClipboard {
            reason: "missing polished text after successful LLM response".to_string(),
        };
    };

    if report.inserted_text == polished_text {
        return StreamingRecoveryAction::AlreadyComplete;
    }

    if polished_text.starts_with(&report.inserted_text) {
        if !target_still_trusted {
            return StreamingRecoveryAction::CopyFullToClipboard {
                reason: "target app changed after partial streaming insert".to_string(),
            };
        }

        let suffix: String = polished_text
            .chars()
            .skip(report.inserted_text.chars().count())
            .collect();
        return StreamingRecoveryAction::InsertSuffix { suffix };
    }

    StreamingRecoveryAction::CopyFullToClipboard {
        reason: "streaming prefix did not match final output".to_string(),
    }
}

struct StreamingInsertWorker {
    sender: mpsc::UnboundedSender<String>,
    handle: tokio::task::JoinHandle<StreamingInsertReport>,
}

impl StreamingInsertWorker {
    async fn finish(self) -> Option<StreamingInsertReport> {
        drop(self.sender);
        match self.handle.await {
            Ok(report) => Some(report),
            Err(error) => {
                tracing::warn!("Streaming insert worker failed to join: {error}");
                None
            }
        }
    }
}

fn spawn_streaming_insert_worker(
    app_handle: tauri::AppHandle,
    abort_flag: Arc<AtomicBool>,
    context_detector: app_detector::ContextDetectorHandle,
    strategy: output::InsertionStrategy,
    windows_sendinput_options: output::windows_sendinput::WindowsSendInputOptions,
    expected_target_guard: TargetAppGuard,
    expected_target_label: String,
) -> StreamingInsertWorker {
    let (sender, receiver) = mpsc::unbounded_channel();
    let handle = tokio::spawn(run_streaming_insert_worker(
        StreamingInsertWorkerContext {
            app_handle,
            abort_flag,
            context_detector,
            strategy,
            windows_sendinput_options,
            expected_target_guard,
            expected_target_label,
        },
        receiver,
    ));
    StreamingInsertWorker { sender, handle }
}

struct StreamingInsertWorkerContext {
    app_handle: tauri::AppHandle,
    abort_flag: Arc<AtomicBool>,
    context_detector: app_detector::ContextDetectorHandle,
    strategy: output::InsertionStrategy,
    windows_sendinput_options: output::windows_sendinput::WindowsSendInputOptions,
    expected_target_guard: TargetAppGuard,
    expected_target_label: String,
}

async fn run_streaming_insert_worker(
    context: StreamingInsertWorkerContext,
    mut receiver: mpsc::UnboundedReceiver<String>,
) -> StreamingInsertReport {
    let StreamingInsertWorkerContext {
        app_handle,
        abort_flag,
        context_detector,
        strategy,
        windows_sendinput_options,
        expected_target_guard,
        expected_target_label,
    } = context;
    let mut report = StreamingInsertReport::new(strategy);

    while let Some(chunk) = receiver.recv().await {
        if abort_flag.load(Ordering::SeqCst) {
            break;
        }
        if chunk.is_empty() {
            continue;
        }

        if !context_detector.target_still_matches(&expected_target_guard) {
            report.failed = true;
            report.target_lost = true;
            report.error_message = Some(format!(
                "Target app changed while streaming output for '{}'",
                expected_target_label
            ));
            break;
        }

        report.attempted_chunks += 1;
        match output::output_stream_chunk(&app_handle, &chunk, strategy, windows_sendinput_options)
            .await
        {
            Ok(insert_result)
                if insert_result.status == output::InsertStatus::Inserted
                    && insert_result.chars_inserted == chunk.chars().count() =>
            {
                report.inserted_text.push_str(&chunk);
            }
            Ok(insert_result) if insert_result.chars_inserted > 0 => {
                let partial_text: String =
                    chunk.chars().take(insert_result.chars_inserted).collect();
                report.inserted_text.push_str(&partial_text);
                report.failed = true;
                report.error_message = insert_result.message.or_else(|| {
                    Some(format!(
                        "Streaming insert stopped with status {:?}",
                        insert_result.status
                    ))
                });
                break;
            }
            Ok(insert_result) => {
                report.failed = true;
                report.error_message = insert_result.message.or_else(|| {
                    Some(format!(
                        "Streaming insert stopped with status {:?}",
                        insert_result.status
                    ))
                });
                break;
            }
            Err(error) => {
                report.failed = true;
                report.error_message = Some(error);
                break;
            }
        }
    }

    report
}

fn take_matching_stt_error(
    stt_error: &Mutex<Option<(u64, crate::error::UserError)>>,
    session_id: u64,
) -> Option<crate::error::UserError> {
    let mut guard = stt_error.lock().unwrap_or_else(|e| e.into_inner());
    if guard
        .as_ref()
        .is_some_and(|(latched_session_id, _)| *latched_session_id == session_id)
    {
        return guard.take().map(|(_, error)| error);
    }
    None
}

fn latch_stt_task_error_if_active(
    abort_flag: &AtomicBool,
    active_session_id: &AtomicU64,
    stt_error: &Mutex<Option<(u64, crate::error::UserError)>>,
    task_session_id: u64,
    error: &crate::error::AppError,
) -> Option<crate::error::UserError> {
    if !should_finalize_stt_task(abort_flag, active_session_id, task_session_id) {
        return None;
    }
    let user_error = error.to_user_error();
    *stt_error.lock().unwrap_or_else(|e| e.into_inner()) =
        Some((task_session_id, user_error.clone()));
    Some(user_error)
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct PipelineStartOptions {
    pub force_translate: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TranslationOperationPhase {
    Capturing,
    Finalizing,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct TranslationOperationState {
    target: String,
    phase: TranslationOperationPhase,
}

impl TranslationOperationState {
    fn new(target: String) -> Self {
        Self {
            target,
            phase: TranslationOperationPhase::Capturing,
        }
    }

    fn switch_target(&mut self, target: String) -> std::result::Result<String, &'static str> {
        if self.phase != TranslationOperationPhase::Capturing {
            return Err("translation_operation_finished");
        }
        Ok(std::mem::replace(&mut self.target, target))
    }

    fn finalize(&mut self) -> String {
        self.phase = TranslationOperationPhase::Finalizing;
        self.target.clone()
    }
}

fn apply_pipeline_start_options(
    mut config: storage::AppConfig,
    options: PipelineStartOptions,
) -> storage::AppConfig {
    if options.force_translate {
        config.translate_enabled = true;
    }
    config
}

#[derive(Clone)]
pub struct PipelineHandle {
    app_handle: tauri::AppHandle,
    context_detector: app_detector::ContextDetectorHandle,
    state: Arc<AtomicU8>,
    audio_handle: Arc<Mutex<Option<AudioCaptureHandle>>>,
    audio_volume: Arc<Mutex<f32>>,
    accumulated_text: Arc<Mutex<String>>,
    /// Buffered 16 kHz mono PCM for the current recording session (used for raw
    /// saving, automatic local STT fallback on cloud failures, and audio retry).
    session_pcm: Arc<Mutex<Vec<u8>>>,
    /// In-memory snapshot of the last failed recording (5-minute TTL) so users
    /// can retry recognition without re-speaking.
    audio_recovery: Arc<crate::audio::recovery::AudioRecoveryStore>,
    stt_session: Arc<Mutex<Option<SttTaskControl>>>,
    stt_error: Arc<Mutex<Option<(u64, crate::error::UserError)>>>,
    active_stt_session_id: Arc<AtomicU64>,
    active_deadline_session_id: Arc<AtomicU64>,
    abort_flag: Arc<AtomicBool>,
    preloaded_config: Arc<Mutex<Option<storage::AppConfig>>>,
    preloaded_app_ctx: Arc<Mutex<Option<RecordingContext>>>,
    /// Where the cursor was as recording started, read in the background so the
    /// start is not held up; replaces the cached target once it is in.
    pending_recording_target: Arc<Mutex<Option<tokio::task::JoinHandle<Option<TargetAppGuard>>>>>,
    preloaded_dictionary: Arc<Mutex<Option<Vec<storage::DictionaryEntry>>>>,
    preloaded_hotwords: Arc<Mutex<Vec<String>>>,
    preloaded_correction_rules: Arc<Mutex<Option<Vec<llm::CorrectionRule>>>>,
    preloaded_selected_text: Arc<Mutex<Option<String>>>,
    preloaded_voice_mode: Arc<Mutex<Option<crate::voice_intent::VoiceMode>>>,
    cloud_operation_id: Arc<Mutex<Option<String>>>,
    recording_start: Arc<Mutex<Option<std::time::Instant>>>,
    active_translation_operation: Arc<Mutex<Option<TranslationOperationState>>>,
    /// Set when output during the current stop() did not land in the target app.
    output_trouble: Arc<AtomicBool>,
    shared_client: reqwest::Client,
    polish_quota_cooldowns: Arc<Mutex<QuotaCooldowns>>,
    /// Serializes start()/stop() so that stop() waits for start() to finish
    /// its setup before reading shared state (preloaded_config, audio_handle, etc.).
    /// Without this, a quick press-release in hold mode causes stop() to run
    /// while start() is still connecting to STT, finding empty fields.
    pipeline_lock: Arc<tokio::sync::Mutex<()>>,
}

struct PolishTextInput<'a> {
    raw_text: &'a str,
    voice_mode: crate::voice_intent::VoiceMode,
    config: &'a storage::AppConfig,
    app_ctx: &'a RecordingContext,
    dictionary_words: Vec<storage::DictionaryEntry>,
    correction_rules: Vec<llm::CorrectionRule>,
    selected_text: Option<String>,
    session_token: String,
    operation_id: Option<String>,
    voice_intent: crate::voice_intent::VoiceIntent,
    popup_fallback_enabled: bool,
}

#[derive(Debug, Clone)]
struct PolishTextOutcome {
    final_text: String,
    llm_elapsed: std::time::Duration,
    /// Time spent reading the primary model's key from the system vault; zero when no key was read.
    credential_elapsed: std::time::Duration,
    /// The dictation came out clean and was typed without a model call.
    polish_skipped: bool,
    history_output_status: Option<String>,
    history_output_error: Option<String>,
    voice_execution: Option<crate::voice_intent::executor::VoiceExecutionResult>,
}

pub(crate) struct AskVoiceDraftOutcome {
    pub text: String,
    pub execution: crate::voice_intent::executor::VoiceExecutionResult,
}

struct HistoryOutputMetadata {
    status: Option<String>,
    error: Option<String>,
}

struct PipelineVoiceExecutionBackend<'a> {
    pipeline: &'a PipelineHandle,
    app_name: &'a str,
    question: &'a str,
    intent_kind: crate::voice_intent::VoiceIntentKind,
    target_guard: &'a TargetAppGuard,
    config: &'a storage::AppConfig,
    already_copied: bool,
    popup_fallback_enabled: bool,
    /// Only Ask drafts restore focus from the Ask window; dictation must leave it open.
    hide_ask_window_on_restore: bool,
}

#[async_trait::async_trait]
impl crate::voice_intent::executor::VoiceExecutionBackend for PipelineVoiceExecutionBackend<'_> {
    fn target_matches(&mut self, guard: &TargetAppGuard) -> bool {
        self.pipeline
            .context_detector
            .target_still_matches_now(guard)
    }

    async fn restore_target(
        &mut self,
        guard: &TargetAppGuard,
    ) -> std::result::Result<bool, String> {
        if self.hide_ask_window_on_restore {
            if let Some(window) = self.pipeline.app_handle.get_webview_window("ask") {
                let _ = window.hide();
            }
        }
        let detector = self.pipeline.context_detector.clone();
        let guard = guard.clone();
        tokio::task::spawn_blocking(move || detector.restore_target_application(&guard))
            .await
            .map_err(|error| error.to_string())
    }

    async fn insert_at_cursor(&mut self, text: &str) -> std::result::Result<(), String> {
        let result = self
            .pipeline
            .output_text(text, self.app_name, self.target_guard, self.config)
            .await
            .map_err(|error| error.to_string())?;
        if result.status == output::InsertStatus::Inserted {
            Ok(())
        } else if result.status == output::InsertStatus::CopiedFallback {
            self.already_copied = true;
            Err("output copied instead of inserted".to_string())
        } else {
            Err("output was not inserted".to_string())
        }
    }

    async fn replace_selection(&mut self, text: &str) -> std::result::Result<(), String> {
        self.insert_at_cursor(text).await
    }

    async fn popup_answer(&mut self, text: &str) -> std::result::Result<(), String> {
        if !self.popup_fallback_enabled {
            return Err("popup fallback is owned by the Ask caller".to_string());
        }
        crate::commands::ask::show_answer_window_with_metadata(
            &self.pipeline.app_handle,
            self.question.to_string(),
            text.to_string(),
            self.intent_kind,
            true,
            false,
        )
    }

    async fn copy_to_clipboard(&mut self, text: &str) -> std::result::Result<(), String> {
        if self.already_copied {
            return Ok(());
        }
        let mut copy_config = self.config.clone();
        copy_config.insertion_strategy = "clipboardCopyOnly".to_string();
        let result = self
            .pipeline
            .output_text(
                text,
                self.app_name,
                &TargetAppGuard::default(),
                &copy_config,
            )
            .await
            .map_err(|error| error.to_string())?;
        if result.status == output::InsertStatus::CopiedFallback {
            self.already_copied = true;
            Ok(())
        } else {
            Err("clipboard copy did not complete".to_string())
        }
    }

    async fn open_search(
        &mut self,
        _url: &crate::voice_intent::search::SearchUrl,
    ) -> std::result::Result<(), String> {
        Err("search is not available in the dictation pipeline".to_string())
    }
}

impl PolishTextOutcome {
    fn normal(final_text: String, llm_elapsed: std::time::Duration) -> Self {
        Self {
            final_text,
            llm_elapsed,
            credential_elapsed: std::time::Duration::ZERO,
            polish_skipped: false,
            history_output_status: None,
            history_output_error: None,
            voice_execution: None,
        }
    }

    fn with_history_status(
        final_text: String,
        llm_elapsed: std::time::Duration,
        status: &'static str,
        error: impl Into<String>,
    ) -> Self {
        Self {
            final_text,
            llm_elapsed,
            credential_elapsed: std::time::Duration::ZERO,
            polish_skipped: false,
            history_output_status: Some(status.to_string()),
            history_output_error: Some(error.into()),
            voice_execution: None,
        }
    }

    fn with_execution(
        final_text: String,
        llm_elapsed: std::time::Duration,
        execution: crate::voice_intent::executor::VoiceExecutionResult,
        history_output_status: Option<String>,
        history_output_error: Option<String>,
    ) -> Self {
        Self {
            final_text,
            llm_elapsed,
            credential_elapsed: std::time::Duration::ZERO,
            polish_skipped: false,
            history_output_status,
            history_output_error,
            voice_execution: Some(execution),
        }
    }

    fn skipped(final_text: String) -> Self {
        Self {
            polish_skipped: true,
            ..Self::normal(final_text, std::time::Duration::ZERO)
        }
    }
}

impl PipelineHandle {
    pub fn new(
        app_handle: tauri::AppHandle,
        shared_client: reqwest::Client,
        context_detector: app_detector::ContextDetectorHandle,
    ) -> Self {
        Self {
            app_handle,
            context_detector,
            state: Arc::new(AtomicU8::new(PipelineState::Idle.as_u8())),
            audio_handle: Arc::new(Mutex::new(None)),
            audio_volume: Arc::new(Mutex::new(0.0)),
            accumulated_text: Arc::new(Mutex::new(String::new())),
            session_pcm: Arc::new(Mutex::new(Vec::new())),
            audio_recovery: Arc::new(crate::audio::recovery::AudioRecoveryStore::new()),
            stt_session: Arc::new(Mutex::new(None)),
            stt_error: Arc::new(Mutex::new(None)),
            active_stt_session_id: Arc::new(AtomicU64::new(0)),
            active_deadline_session_id: Arc::new(AtomicU64::new(0)),
            abort_flag: Arc::new(AtomicBool::new(false)),
            preloaded_config: Arc::new(Mutex::new(None)),
            preloaded_app_ctx: Arc::new(Mutex::new(None)),
            pending_recording_target: Arc::new(Mutex::new(None)),
            preloaded_dictionary: Arc::new(Mutex::new(None)),
            preloaded_hotwords: Arc::new(Mutex::new(Vec::new())),
            preloaded_correction_rules: Arc::new(Mutex::new(None)),
            preloaded_selected_text: Arc::new(Mutex::new(None)),
            preloaded_voice_mode: Arc::new(Mutex::new(None)),
            cloud_operation_id: Arc::new(Mutex::new(None)),
            recording_start: Arc::new(Mutex::new(None)),
            active_translation_operation: Arc::new(Mutex::new(None)),
            output_trouble: Arc::new(AtomicBool::new(false)),
            shared_client,
            polish_quota_cooldowns: Arc::new(Mutex::new(QuotaCooldowns::default())),
            pipeline_lock: Arc::new(tokio::sync::Mutex::new(())),
        }
    }

    fn take_recording_duration_ms(&self) -> Option<i64> {
        self.recording_start
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take()
            .map(|start| start.elapsed().as_millis() as i64)
    }

    /// Shows the text in a copyable capsule after a dictation that did not make
    /// it into the target app as expected.
    fn offer_rescue(&self, text: &str) {
        let text = text.trim();
        if text.is_empty() {
            return;
        }
        tracing::info!("Offering {} chars to copy by hand", text.chars().count());
        let _ = self.app_handle.emit("pipeline:rescue", text);
    }

    fn set_state(&self, new_state: PipelineState) {
        self.state.store(new_state.as_u8(), Ordering::SeqCst);
        if new_state == PipelineState::Idle {
            *self
                .active_translation_operation
                .lock()
                .unwrap_or_else(|error| error.into_inner()) = None;
            let _ = self.app_handle.emit(
                "pipeline:voice_mode",
                Option::<crate::voice_intent::VoiceMode>::None,
            );
        }
        let _ = self.app_handle.emit("pipeline:state", new_state);

        // Update tray tooltip + menu to reflect pipeline state
        if let Some(tray_handle) = self.app_handle.try_state::<crate::TrayHandle>() {
            let tooltip = match new_state {
                PipelineState::Preparing => "Penfall - Preparing...",
                PipelineState::Recording => "Penfall - Recording...",
                PipelineState::Transcribing => "Penfall - Transcribing...",
                PipelineState::Polishing => "Penfall - Polishing...",
                PipelineState::Outputting => "Penfall - Outputting...",
                PipelineState::AskRecording => "Penfall - Ask...",
                PipelineState::AskThinking => "Penfall - Answering...",
                PipelineState::Idle => "Penfall",
            };
            if let Ok(t) = tray_handle.tray.lock() {
                let _ = t.set_tooltip(Some(tooltip));
            }
        }
        crate::refresh_tray(&self.app_handle);
    }

    pub fn current_state(&self) -> PipelineState {
        PipelineState::from_u8(self.state.load(Ordering::SeqCst))
    }

    pub(crate) fn switch_active_translation_target(
        &self,
        target: String,
    ) -> std::result::Result<String, String> {
        if self.current_state() != PipelineState::Recording {
            return Err("translation_operation_finished".to_string());
        }
        let mut operation = self
            .active_translation_operation
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        operation
            .as_mut()
            .ok_or_else(|| "translation_not_recording".to_string())?
            .switch_target(target)
            .map_err(str::to_string)
    }

    /// Immediately abort the pipeline regardless of current state.
    /// Stops audio capture, forces state to Idle, and signals any
    /// ongoing stop() to exit early via abort_flag.
    pub fn abort(&self) {
        tracing::info!(
            "Pipeline abort requested (current state: {:?})",
            self.current_state()
        );

        // Set abort flag so any running stop() exits early
        self.abort_flag.store(true, Ordering::SeqCst);
        self.active_stt_session_id.fetch_add(1, Ordering::SeqCst);
        self.active_deadline_session_id.store(0, Ordering::SeqCst);
        crate::audio::output_control::end_recording_session();
        if let Some(picker) = self
            .app_handle
            .try_state::<crate::vault::VaultPickerState>()
        {
            picker.dismiss(&self.app_handle, None);
        }

        // Stop audio capture (closes channel → STT task terminates naturally)
        {
            let mut handle = self.audio_handle.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(ref mut h) = *handle {
                h.stop();
            }
            *handle = None;
        }
        if let Some(control) = self
            .stt_session
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
        {
            control.abort.notify_one();
            control.done.notify_one();
        }

        // Clear accumulated text and buffered session audio
        self.accumulated_text
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clear();
        self.session_pcm
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clear();
        *self.stt_error.lock().unwrap_or_else(|e| e.into_inner()) = None;
        *self
            .cloud_operation_id
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = None;

        // Force state to Idle — emits pipeline:state event to sync frontend
        self.set_state(PipelineState::Idle);
    }

    fn clear_stt_session(&self, session_id: u64) {
        let mut session = self.stt_session.lock().unwrap_or_else(|e| e.into_inner());
        if session.as_ref().map(|control| control.id) == Some(session_id) {
            *session = None;
        }
    }

    /// Capture selected text from the foreground app by simulating Ctrl+C / Cmd+C.
    /// Must be called when no hotkey modifier keys are physically held down.
    /// Called from async context via block_in_place, so std::thread::sleep is acceptable.
    fn capture_selected_text(&self) -> Option<String> {
        crate::selection::capture_selected_text()
    }

    async fn load_config(&self) -> storage::AppConfig {
        self.app_handle
            .state::<storage::ConfigManager>()
            .load()
            .await
            .unwrap_or_default()
    }

    pub async fn start(&self) -> Result<()> {
        self.start_with_options(PipelineStartOptions::default())
            .await
    }

    pub async fn start_with_options(&self, options: PipelineStartOptions) -> Result<()> {
        // Hold pipeline_lock for the entire setup so stop() cannot read
        // partially-initialised state (preloaded_config, audio_handle, etc.).
        let _guard = self.pipeline_lock.lock().await;

        // Reset abort flag for new recording
        self.abort_flag.store(false, Ordering::SeqCst);
        if let Some(monitor) = self
            .app_handle
            .try_state::<crate::audio::monitor::MicMonitorState>()
        {
            monitor.stop();
        }
        crate::correction_learning::stop_watching();
        crate::correction_learning::prepare_frontmost_app();

        // Atomic CAS: only one caller can transition Idle → Preparing. Recording is emitted only
        // after audio capture is ready, so the capsule does not tell users to speak too early.
        if self
            .state
            .compare_exchange(
                PipelineState::Idle.as_u8(),
                PipelineState::Preparing.as_u8(),
                Ordering::SeqCst,
                Ordering::SeqCst,
            )
            .is_err()
        {
            return Ok(());
        }
        self.set_state(PipelineState::Preparing);
        if let Some(picker) = self
            .app_handle
            .try_state::<crate::vault::VaultPickerState>()
        {
            picker.dismiss(&self.app_handle, None);
        }
        // Read where the cursor is before the user can move on; the cached
        // reading is up to a second old.
        *self
            .pending_recording_target
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = Some(tokio::task::spawn_blocking(
            app_detector::capture_recording_target,
        ));

        // Clear accumulated text and buffered session audio
        self.accumulated_text
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clear();
        self.session_pcm
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clear();
        *self.stt_error.lock().unwrap_or_else(|e| e.into_inner()) = None;

        // P0-2: Load config BEFORE starting audio capture — fail fast on missing API key
        let mut config_data = apply_pipeline_start_options(self.load_config().await, options);
        let voice_mode = if options.force_translate {
            crate::voice_intent::VoiceMode::Translate
        } else {
            crate::voice_intent::VoiceMode::Dictate
        };
        *self
            .preloaded_voice_mode
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = Some(voice_mode);
        *self
            .preloaded_config
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = Some(config_data.clone());
        *self
            .preloaded_app_ctx
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = Some(
            self.context_detector
                .snapshot_for_recording_enabled(config_data.context_adaptation_enabled),
        );
        let dictionary_store = self.app_handle.state::<storage::DictionaryStore>();
        let dict_entries = dictionary_store.entries().await;
        let hotwords = crate::term_matcher::hotwords(&dict_entries);
        *self
            .preloaded_hotwords
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = hotwords.clone();
        let correction_rules = dictionary_store
            .enabled_correction_rules()
            .await
            .into_iter()
            .map(|rule| llm::CorrectionRule {
                id: rule.id,
                pattern: rule.pattern,
                replacement: rule.replacement,
                enabled: rule.enabled,
            })
            .collect::<Vec<_>>();
        *self
            .preloaded_dictionary
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = Some(dict_entries);
        *self
            .preloaded_correction_rules
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = Some(correction_rules);

        let stt_api_key = if config_data.stt_provider == "cloud" {
            self.app_handle
                .state::<SessionTokenStore>()
                .0
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .clone()
        } else {
            match resolve_stt_config_secret(&config_data, &SystemCredentialVault) {
                Ok(secret) => secret,
                Err(error) => {
                    tracing::warn!("Failed to read STT credential: {error}");
                    let _ = self.app_handle.emit(
                        "pipeline:error",
                        "Failed to read STT credential from the system vault.",
                    );
                    *self
                        .preloaded_config
                        .lock()
                        .unwrap_or_else(|e| e.into_inner()) = None;
                    *self
                        .preloaded_app_ctx
                        .lock()
                        .unwrap_or_else(|e| e.into_inner()) = None;
                    *self
                        .preloaded_dictionary
                        .lock()
                        .unwrap_or_else(|e| e.into_inner()) = None;
                    *self
                        .preloaded_correction_rules
                        .lock()
                        .unwrap_or_else(|e| e.into_inner()) = None;
                    self.set_state(PipelineState::Idle);
                    return Ok(());
                }
            }
        };

        tracing::debug!(
            "Pipeline using config: stt_provider={}, stt_key_len={}, stt_lang={}",
            config_data.stt_provider,
            stt_api_key.len(),
            config_data.stt_language
        );

        // Guard: empty API key - bail before starting audio when provider requires one.
        if stt::config::stt_provider_requires_api_key(&config_data.stt_provider)
            && stt_api_key.is_empty()
        {
            let _ = self.app_handle.emit(
                "pipeline:error",
                "STT API key is not configured. Please set it in Settings -> Speech Recognition.",
            );
            *self
                .preloaded_config
                .lock()
                .unwrap_or_else(|e| e.into_inner()) = None;
            *self
                .preloaded_app_ctx
                .lock()
                .unwrap_or_else(|e| e.into_inner()) = None;
            *self
                .preloaded_dictionary
                .lock()
                .unwrap_or_else(|e| e.into_inner()) = None;
            *self
                .preloaded_correction_rules
                .lock()
                .unwrap_or_else(|e| e.into_inner()) = None;
            self.set_state(PipelineState::Idle);
            return Ok(());
        }

        let custom_whisper_config =
            if config_data.stt_provider == stt::config::CUSTOM_WHISPER_PROVIDER {
                match stt::config::build_custom_whisper_config(
                    &config_data.stt_custom_base_url,
                    &config_data.stt_custom_model,
                ) {
                    Ok(cfg) => Some(cfg),
                    Err(e) => {
                        let _ = self.app_handle.emit("pipeline:error", e);
                        *self
                            .preloaded_config
                            .lock()
                            .unwrap_or_else(|e| e.into_inner()) = None;
                        *self
                            .preloaded_app_ctx
                            .lock()
                            .unwrap_or_else(|e| e.into_inner()) = None;
                        *self
                            .preloaded_dictionary
                            .lock()
                            .unwrap_or_else(|e| e.into_inner()) = None;
                        *self
                            .preloaded_correction_rules
                            .lock()
                            .unwrap_or_else(|e| e.into_inner()) = None;
                        self.set_state(PipelineState::Idle);
                        return Ok(());
                    }
                }
            } else {
                stt::config::selected_whisper_config(&config_data)
            };

        // Prepare STT configuration before starting the shared audio/STT readiness phase.
        let cloud_operation_id = generate_cloud_operation_id();
        *self
            .cloud_operation_id
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = Some(cloud_operation_id.clone());

        let vocabulary_id =
            stt::aliyun_vocabulary::cached_vocabulary_id_for_config(&self.app_handle, &config_data);
        let stt_config = SttConfig {
            api_key: stt_api_key,
            language: if config_data.stt_language == "multi" {
                None
            } else {
                Some(config_data.stt_language.clone())
            },
            smart_format: true,
            sample_rate: 16000,
            resource_id: if config_data.stt_provider == stt::volcengine::VOLCENGINE_DOUBAO_PROVIDER
            {
                Some(config_data.stt_volcengine_resource_id.clone())
            } else {
                None
            },
            operation_id: Some(cloud_operation_id),
            managed_audio: stt::capabilities::managed_audio_encoding_config(
                &config_data,
                chrono::Utc::now().timestamp(),
            ),
            provider_region: stt::provider_region_setting(&config_data),
            model_dir: crate::local_models::model_dir_for(
                &self.app_handle,
                &config_data.stt_provider,
                config_data
                    .stt_models
                    .get(&config_data.stt_provider)
                    .map(String::as_str),
            ),
            model: config_data
                .stt_models
                .get(&config_data.stt_provider)
                .cloned(),
            hotwords,
            vocabulary_id,
        };
        let managed_cloud_session_token =
            (config_data.stt_provider == "cloud").then(|| stt_config.api_key.clone());
        if let Some(session_token) = managed_cloud_session_token.clone() {
            stt::cloud::warm_managed_cloud_on_intent(self.shared_client.clone(), session_token);
        }

        let mut provider = match stt::create_provider(
            &config_data.stt_provider,
            custom_whisper_config,
            Some(self.shared_client.clone()),
        ) {
            Ok(provider) => provider,
            Err(e) => {
                tracing::error!("STT provider creation failed: {}", e);
                let _ = self
                    .app_handle
                    .emit("pipeline:error", format!("STT configuration failed: {e}"));
                *self
                    .preloaded_config
                    .lock()
                    .unwrap_or_else(|e| e.into_inner()) = None;
                *self
                    .preloaded_app_ctx
                    .lock()
                    .unwrap_or_else(|e| e.into_inner()) = None;
                *self
                    .preloaded_dictionary
                    .lock()
                    .unwrap_or_else(|e| e.into_inner()) = None;
                *self
                    .preloaded_correction_rules
                    .lock()
                    .unwrap_or_else(|e| e.into_inner()) = None;
                self.set_state(PipelineState::Idle);
                return Ok(());
            }
        };
        // Start the platform audio backend before connecting STT. Both readiness
        // operations are then polled concurrently, so speech captured while a
        // network provider connects remains queued instead of being clipped.
        let config = AudioConfig::default();
        let raw_audio_sample_rate = config.sample_rate;
        let save_raw_audio = config_data.save_raw_audio;
        let (mut handle, mut audio_rx) = match AudioCaptureHandle::start(config) {
            Ok(result) => result,
            Err(e) => {
                tracing::error!("Audio capture failed: {}", e);
                let _ = self
                    .app_handle
                    .emit("pipeline:error", format!("Audio capture failed: {e}"));
                *self
                    .preloaded_config
                    .lock()
                    .unwrap_or_else(|e| e.into_inner()) = None;
                *self
                    .preloaded_app_ctx
                    .lock()
                    .unwrap_or_else(|e| e.into_inner()) = None;
                *self
                    .preloaded_dictionary
                    .lock()
                    .unwrap_or_else(|e| e.into_inner()) = None;
                *self
                    .preloaded_correction_rules
                    .lock()
                    .unwrap_or_else(|e| e.into_inner()) = None;
                self.set_state(PipelineState::Idle);
                return Ok(());
            }
        };
        let preferred_local_model = config_data
            .stt_models
            .get(stt::config::LOCAL_SENSEVOICE_PROVIDER)
            .cloned();
        let startup_fallback_local =
            if config_data.stt_provider != stt::config::LOCAL_SENSEVOICE_PROVIDER {
                crate::local_models::ready_fallback_model(
                    &self.app_handle,
                    preferred_local_model.as_deref(),
                )
            } else {
                None
            };
        let mut used_startup_local_model: Option<String> = None;
        let output_session_token = crate::audio::output_control::begin_recording_session();
        let startup_result = crate::audio::await_recording_startup(
            async {
                let ready = handle.wait_until_ready().await;
                if ready.is_ok() {
                    crate::audio::cue::play_record_start_then(move || {
                        crate::audio::output_control::engage_for_session(output_session_token);
                    });
                }
                ready
            },
            async {
                match provider.connect(&stt_config).await {
                    Ok(()) => Ok(()),
                    Err(primary_err) => {
                        if let Some((fallback_id, fallback_dir)) = startup_fallback_local {
                            tracing::warn!(
                                "Primary STT ({}) startup failed ({}); switching to local model {}",
                                config_data.stt_provider,
                                primary_err,
                                fallback_id
                            );
                            let fallback_config = local_fallback_stt_config(
                                fallback_dir,
                                fallback_id,
                                &stt_config.hotwords,
                            );
                            match stt::create_provider(
                                stt::config::LOCAL_SENSEVOICE_PROVIDER,
                                None,
                                None,
                            ) {
                                Ok(mut local_provider) => {
                                    match local_provider.connect(&fallback_config).await {
                                        Ok(()) => {
                                            provider = local_provider;
                                            used_startup_local_model =
                                                Some(fallback_id.to_string());
                                            return Ok(());
                                        }
                                        Err(local_err) => {
                                            tracing::warn!(
                                                "Local STT fallback ({}) startup also failed: {}",
                                                fallback_id,
                                                local_err
                                            );
                                        }
                                    }
                                }
                                Err(local_err) => {
                                    tracing::warn!(
                                        "Failed to create local STT fallback provider: {}",
                                        local_err
                                    );
                                }
                            }
                        }
                        Err(primary_err)
                    }
                }
            },
        )
        .await;
        if used_startup_local_model.is_none() {
            stt::aliyun_vocabulary::forget_rejected_vocabulary(
                &self.app_handle,
                &stt_config,
                provider.rejected_vocabulary(),
            );
        }
        let capture_ready_at = match startup_result {
            Ok(capture_ready_at) => capture_ready_at,
            Err(error) => {
                tracing::error!(
                    "Recording startup failed: {}",
                    recording_startup_failure_category(&error)
                );
                let message = match error {
                    crate::audio::RecordingStartupError::Audio(error) => {
                        format!("Audio capture failed: {error}")
                    }
                    crate::audio::RecordingStartupError::Stt(error) => {
                        format!("STT connection failed: {error}")
                    }
                    crate::audio::RecordingStartupError::Timeout => {
                        "Recording startup timed out after 30 seconds. Please try again."
                            .to_string()
                    }
                };
                handle.stop();
                crate::audio::output_control::end_recording_session();
                let _ = self.app_handle.emit("pipeline:error", message);
                *self
                    .preloaded_config
                    .lock()
                    .unwrap_or_else(|e| e.into_inner()) = None;
                *self
                    .preloaded_app_ctx
                    .lock()
                    .unwrap_or_else(|e| e.into_inner()) = None;
                *self
                    .preloaded_dictionary
                    .lock()
                    .unwrap_or_else(|e| e.into_inner()) = None;
                *self
                    .preloaded_correction_rules
                    .lock()
                    .unwrap_or_else(|e| e.into_inner()) = None;
                self.set_state(PipelineState::Idle);
                return Ok(());
            }
        };
        if let Some(fallback_id) = used_startup_local_model {
            config_data.stt_provider = stt::config::LOCAL_SENSEVOICE_PROVIDER.to_string();
            config_data.stt_models.insert(
                stt::config::LOCAL_SENSEVOICE_PROVIDER.to_string(),
                fallback_id,
            );
            *self
                .preloaded_config
                .lock()
                .unwrap_or_else(|e| e.into_inner()) = Some(config_data.clone());
            let _ = self.app_handle.emit(
                "pipeline:warning",
                &crate::error::UserError {
                    code: "stt_local_fallback".to_string(),
                    details: None,
                    retry_count: 0,
                },
            );
        }

        // Store the audio handle's volume reference.
        // Check abort_flag first — if abort() was called while we were connecting
        // to STT, don't store the handle (it would be orphaned with nobody to stop it).
        if self.abort_flag.load(Ordering::SeqCst) {
            tracing::info!("Pipeline aborted during setup, discarding audio capture");
            crate::audio::output_control::end_recording_session();
            // handle drops here, stopping the capture thread
            *self
                .preloaded_config
                .lock()
                .unwrap_or_else(|e| e.into_inner()) = None;
            *self
                .preloaded_app_ctx
                .lock()
                .unwrap_or_else(|e| e.into_inner()) = None;
            *self
                .preloaded_dictionary
                .lock()
                .unwrap_or_else(|e| e.into_inner()) = None;
            *self
                .preloaded_correction_rules
                .lock()
                .unwrap_or_else(|e| e.into_inner()) = None;
            self.set_state(PipelineState::Idle);
            return Ok(());
        }
        let audio_vol = handle.get_volume();
        *self.audio_volume.lock().unwrap_or_else(|e| e.into_inner()) = audio_vol;
        *self.audio_handle.lock().unwrap_or_else(|e| e.into_inner()) = Some(handle);
        if self.abort_flag.load(Ordering::SeqCst) {
            tracing::info!("Pipeline aborted after storing audio capture, stopping capture");
            crate::audio::output_control::end_recording_session();
            {
                let mut handle = self.audio_handle.lock().unwrap_or_else(|e| e.into_inner());
                if let Some(ref mut h) = *handle {
                    h.stop();
                }
                *handle = None;
            }
            *self
                .preloaded_config
                .lock()
                .unwrap_or_else(|e| e.into_inner()) = None;
            *self
                .preloaded_app_ctx
                .lock()
                .unwrap_or_else(|e| e.into_inner()) = None;
            *self
                .preloaded_dictionary
                .lock()
                .unwrap_or_else(|e| e.into_inner()) = None;
            *self
                .preloaded_correction_rules
                .lock()
                .unwrap_or_else(|e| e.into_inner()) = None;
            self.set_state(PipelineState::Idle);
            return Ok(());
        }

        let session_id = self.active_stt_session_id.fetch_add(1, Ordering::SeqCst) + 1;
        let resolved_limit = stt::capabilities::resolve_recording_limit(
            &config_data,
            None,
            chrono::Utc::now().timestamp(),
        );
        let effective_max_seconds = provider
            .recording_limit_override_seconds()
            .map_or(resolved_limit.effective_max_seconds, |override_seconds| {
                resolved_limit.effective_max_seconds.min(override_seconds)
            });
        let deadline_explanation_key = provider
            .recording_limit_override_explanation_key()
            .unwrap_or(&resolved_limit.capability.explanation_key)
            .to_string();
        let recording_deadline = crate::recording_deadline::RecordingDeadline::new(
            session_id,
            crate::recording_deadline::RecordingKind::Dictation,
            capture_ready_at,
            effective_max_seconds,
        );
        self.active_deadline_session_id
            .store(session_id, Ordering::SeqCst);
        if let Some(session_token) = managed_cloud_session_token {
            let warmup_client = self.shared_client.clone();
            let warmup_active_session_id = self.active_deadline_session_id.clone();
            tokio::spawn(async move {
                for elapsed_seconds in [240u64, 480] {
                    if elapsed_seconds >= u64::from(effective_max_seconds) {
                        break;
                    }
                    tokio::time::sleep_until(tokio::time::Instant::from_std(
                        capture_ready_at.monotonic
                            + std::time::Duration::from_secs(elapsed_seconds),
                    ))
                    .await;
                    if warmup_active_session_id.load(Ordering::SeqCst) != session_id {
                        break;
                    }
                    stt::cloud::warm_managed_cloud_on_intent(
                        warmup_client.clone(),
                        session_token.clone(),
                    );
                }
            });
        }
        *self
            .recording_start
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = Some(capture_ready_at.monotonic);
        *self
            .active_translation_operation
            .lock()
            .unwrap_or_else(|error| error.into_inner()) = options
            .force_translate
            .then(|| TranslationOperationState::new(config_data.translation.active_target.clone()));
        self.set_state(PipelineState::Recording);
        let _ = self.app_handle.emit("pipeline:voice_mode", voice_mode);
        let _ = self
            .app_handle
            .emit("recording:deadline", recording_deadline.event);

        // Volume monitoring task
        let app_handle = self.app_handle.clone();
        let audio_handle_ref = self.audio_handle.clone();
        let state_ref = self.state.clone();
        tokio::spawn(async move {
            loop {
                tokio::time::sleep(std::time::Duration::from_millis(VOLUME_POLL_INTERVAL_MS)).await;
                let current = PipelineState::from_u8(state_ref.load(Ordering::SeqCst));
                if current != PipelineState::Recording {
                    break;
                }
                let vol = audio_handle_ref
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .as_ref()
                    .map(|h| h.get_volume())
                    .unwrap_or(0.0);
                let _ = app_handle.emit("audio:volume", vol);
            }
        });

        // Selected text will be captured in stop() after hotkey is released,
        // so Ctrl+C simulation won't conflict with held keys.
        *self
            .preloaded_selected_text
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = None;

        // STT streaming task — provider is already connected
        let app_handle = self.app_handle.clone();
        let accumulated = self.accumulated_text.clone();
        let stt_control = SttTaskControl {
            id: session_id,
            done: Arc::new(Notify::new()),
            abort: Arc::new(Notify::new()),
        };
        *self.stt_session.lock().unwrap_or_else(|e| e.into_inner()) = Some(stt_control.clone());
        let abort_flag_ref = self.abort_flag.clone();
        let active_session_id_ref = self.active_stt_session_id.clone();
        let stt_error_ref = self.stt_error.clone();
        let session_pcm_ref = self.session_pcm.clone();

        tokio::spawn(async move {
            // Forward audio to STT and receive transcripts while always buffering
            // 16 kHz mono PCM so cloud failures can fall back locally or be retried.
            let mut provider_failed = false;
            let save_diagnostic_wav = |pcm: Vec<u8>, handle: tauri::AppHandle| {
                if !save_raw_audio || pcm.is_empty() {
                    return;
                }
                tokio::task::spawn_blocking(move || match handle.path().app_data_dir() {
                    Ok(data_dir) => {
                        let dir = crate::audio::recording::recordings_dir(&data_dir);
                        match crate::audio::recording::save_raw_recording(
                            &dir,
                            &pcm,
                            raw_audio_sample_rate,
                        ) {
                            Ok(path) => {
                                tracing::info!("Saved raw recording to {}", path.display())
                            }
                            Err(error) => {
                                tracing::warn!("Failed to save raw recording: {}", error)
                            }
                        }
                    }
                    Err(error) => {
                        tracing::warn!(
                            "Failed to resolve app data dir for raw recording: {}",
                            error
                        )
                    }
                });
            };

            loop {
                if !should_finalize_stt_task(
                    abort_flag_ref.as_ref(),
                    active_session_id_ref.as_ref(),
                    stt_control.id,
                ) {
                    break;
                }

                if provider_failed {
                    // Keep capturing remaining speech into session_pcm until the user
                    // stops recording so local fallback or retry gets the full audio.
                    tokio::select! {
                        _ = stt_control.abort.notified() => {
                            tracing::info!("STT task received abort signal while buffering recovery audio");
                            break;
                        }
                        chunk = audio_rx.recv() => {
                            match chunk {
                                Some(data) => {
                                    let mut pcm = session_pcm_ref.lock().unwrap_or_else(|e| e.into_inner());
                                    crate::audio::recording::append_pcm_capped(&mut pcm, &data);
                                }
                                None => {
                                    if save_raw_audio {
                                        let pcm_copy = session_pcm_ref.lock().unwrap_or_else(|e| e.into_inner()).clone();
                                        save_diagnostic_wav(pcm_copy, app_handle.clone());
                                    }
                                    break;
                                }
                            }
                        }
                    }
                    continue;
                }

                tokio::select! {
                    _ = stt_control.abort.notified() => {
                        tracing::info!("STT task received abort signal");
                        break;
                    }
                    chunk = audio_rx.recv() => {
                        match chunk {
                            Some(data) => {
                                {
                                    let mut pcm = session_pcm_ref.lock().unwrap_or_else(|e| e.into_inner());
                                    crate::audio::recording::append_pcm_capped(&mut pcm, &data);
                                }
                                if let Err(error) = provider.send_audio(&data).await {
                                    tracing::error!("STT send audio error: {}", error);
                                    crate::error::emit_cloud_session_invalid(&app_handle, &error);
                                    let _ = latch_stt_task_error_if_active(
                                        abort_flag_ref.as_ref(),
                                        active_session_id_ref.as_ref(),
                                        stt_error_ref.as_ref(),
                                        stt_control.id,
                                        &error,
                                    );
                                    provider_failed = true;
                                }
                            }
                            None => {
                                // Audio channel closed — disconnect and capture final transcript
                                if !should_finalize_stt_task(
                                    abort_flag_ref.as_ref(),
                                    active_session_id_ref.as_ref(),
                                    stt_control.id,
                                ) {
                                    break;
                                }

                                if save_raw_audio {
                                    let pcm_copy = session_pcm_ref.lock().unwrap_or_else(|e| e.into_inner()).clone();
                                    save_diagnostic_wav(pcm_copy, app_handle.clone());
                                }

                                let disconnect_result = tokio::select! {
                                    _ = stt_control.abort.notified() => None,
                                    result = provider.disconnect() => Some(result),
                                };

                                match disconnect_result {
                                    Some(Ok(Some(text))) => {
                                        if should_finalize_stt_task(
                                            abort_flag_ref.as_ref(),
                                            active_session_id_ref.as_ref(),
                                            stt_control.id,
                                        ) {
                                            let mut acc = accumulated.lock().unwrap_or_else(|e| e.into_inner());
                                            acc.push_str(&text);
                                            let current = acc.clone();
                                            drop(acc);
                                            let _ = app_handle.emit("stt:final", &current);
                                        }
                                    }
                                    Some(Ok(None)) => {}
                                    Some(Err(e)) => {
                                        tracing::error!("STT disconnect error: {}", e);
                                        if should_finalize_stt_task(
                                            abort_flag_ref.as_ref(),
                                            active_session_id_ref.as_ref(),
                                            stt_control.id,
                                        ) {
                                            crate::error::emit_cloud_session_invalid(
                                                &app_handle,
                                                &e,
                                            );
                                            let user_error = e.to_user_error();
                                            *stt_error_ref.lock().unwrap_or_else(|e| e.into_inner()) =
                                                Some((stt_control.id, user_error));
                                        }
                                    }
                                    None => {}
                                }
                                break;
                            }
                        }
                    }
                    transcript = provider.recv_transcript() => {
                        match transcript {
                            Ok(Some(TranscriptEvent::Partial { text })) => {
                                if should_finalize_stt_task(
                                    abort_flag_ref.as_ref(),
                                    active_session_id_ref.as_ref(),
                                    stt_control.id,
                                ) {
                                    let _ = app_handle.emit("stt:partial", &text);
                                }
                            }
                            Ok(Some(TranscriptEvent::Final { text, .. })) => {
                                if should_finalize_stt_task(
                                    abort_flag_ref.as_ref(),
                                    active_session_id_ref.as_ref(),
                                    stt_control.id,
                                ) {
                                    let mut acc = accumulated.lock().unwrap_or_else(|e| e.into_inner());
                                    acc.push_str(&text);
                                    acc.push(' ');
                                    let current = acc.clone();
                                    drop(acc);
                                    let _ = app_handle.emit("stt:final", &current);
                                }
                            }
                            Ok(Some(TranscriptEvent::Error { message })) => {
                                tracing::error!("STT error: {}", message);
                                if should_finalize_stt_task(
                                    abort_flag_ref.as_ref(),
                                    active_session_id_ref.as_ref(),
                                    stt_control.id,
                                ) {
                                    let user_error =
                                        crate::error::AppError::Config(message.clone()).to_user_error();
                                    *stt_error_ref.lock().unwrap_or_else(|e| e.into_inner()) =
                                        Some((stt_control.id, user_error));
                                }
                                provider_failed = true;
                            }
                            Err(e) => {
                                tracing::error!("STT recv error: {}", e);
                                if should_finalize_stt_task(
                                    abort_flag_ref.as_ref(),
                                    active_session_id_ref.as_ref(),
                                    stt_control.id,
                                ) {
                                    crate::error::emit_cloud_session_invalid(&app_handle, &e);
                                    let user_error = e.to_user_error();
                                    *stt_error_ref.lock().unwrap_or_else(|e| e.into_inner()) =
                                        Some((stt_control.id, user_error));
                                }
                                provider_failed = true;
                            }
                            _ => {}
                        }
                    }
                }
            }

            // Signal that STT processing is complete
            stt_control.done.notify_one();
        });

        let deadline_pipeline = self.clone();
        let deadline_app = self.app_handle.clone();
        let active_deadline_session_id = self.active_deadline_session_id.clone();
        let deadline_provider_id = resolved_limit.capability.provider_id;
        tokio::spawn(async move {
            let reached = crate::recording_deadline::drive_recording_deadline(
                recording_deadline,
                || active_deadline_session_id.load(Ordering::SeqCst) == session_id,
                |signal| match signal {
                    crate::recording_deadline::RecordingDeadlineSignal::Warning {
                        seconds_remaining,
                    } => {
                        let _ = deadline_app.emit(
                            "recording:deadline-warning",
                            serde_json::json!({
                                "sessionId": session_id,
                                "recordingKind": "dictation",
                                "secondsRemaining": seconds_remaining,
                                "effectiveMaxSeconds": effective_max_seconds,
                                "providerId": deadline_provider_id.as_str(),
                                "explanationKey": deadline_explanation_key.as_str(),
                            }),
                        );
                    }
                    crate::recording_deadline::RecordingDeadlineSignal::Reached => {
                        let _ = deadline_app.emit(
                            "recording:deadline-reached",
                            serde_json::json!({
                                "sessionId": session_id,
                                "recordingKind": "dictation",
                                "effectiveMaxSeconds": effective_max_seconds,
                                "providerId": deadline_provider_id.as_str(),
                                "explanationKey": deadline_explanation_key.as_str(),
                            }),
                        );
                    }
                },
            )
            .await;
            if reached {
                if let Err(error) = deadline_pipeline.stop().await {
                    tracing::error!("Failed to stop recording at the provider deadline: {error}");
                }
            }
        });

        Ok(())
    }

    pub async fn stop(&self) -> Result<()> {
        // Acquire pipeline_lock so we wait for start() to finish its setup
        // (load config, initialize audio and connect STT) before reading shared state.
        // Released before the long stt_done wait so start() isn't blocked 120s.
        let guard = self.pipeline_lock.lock().await;

        // Atomic CAS: only one caller can transition Recording → Transcribing
        if self
            .state
            .compare_exchange(
                PipelineState::Recording.as_u8(),
                PipelineState::Transcribing.as_u8(),
                Ordering::SeqCst,
                Ordering::SeqCst,
            )
            .is_err()
        {
            return Ok(());
        }
        crate::audio::output_control::end_recording_session();
        crate::audio::cue::play_record_end();
        self.active_deadline_session_id.store(0, Ordering::SeqCst);
        let _ = self
            .app_handle
            .emit("pipeline:state", PipelineState::Transcribing);
        let finalized_translation_target = self
            .active_translation_operation
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .as_mut()
            .map(TranslationOperationState::finalize);
        // Update tray for transcribing state
        if let Some(tray_handle) = self.app_handle.try_state::<crate::TrayHandle>() {
            if let Ok(t) = tray_handle.tray.lock() {
                let _ = t.set_tooltip(Some("Penfall - Transcribing..."));
            }
        }
        crate::refresh_tray(&self.app_handle);

        let stop_start = std::time::Instant::now();

        // Capture selected text now — hotkey is released so Ctrl+C won't conflict.
        // Small delay to ensure hotkey modifiers are fully released (especially in toggle mode).
        let config_data = self
            .preloaded_config
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
            .unwrap_or_default();
        let selected_text = if config_data.selected_text_enabled {
            tokio::time::sleep(std::time::Duration::from_millis(
                SELECTED_TEXT_CAPTURE_DELAY_MS,
            ))
            .await;
            tokio::task::block_in_place(|| self.capture_selected_text())
        } else {
            None
        };
        tracing::info!(
            "Selected text result: len={}",
            selected_text.as_deref().map(|s| s.len()).unwrap_or(0)
        );
        *self
            .preloaded_selected_text
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = selected_text;

        // Stop audio capture (this drops the channel, signaling STT task to stop)
        let heard_voice = {
            let mut handle = self.audio_handle.lock().unwrap_or_else(|e| e.into_inner());
            let heard_voice = handle.as_ref().is_none_or(|h| h.heard_voice());
            if let Some(ref mut h) = *handle {
                h.stop();
            }
            *handle = None;
            heard_voice
        };
        let stt_control = self
            .stt_session
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();

        // P2-1: Pre-build LLM resources while waiting for STT
        let preloaded_config = self
            .preloaded_config
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take();
        let mut config = match preloaded_config {
            Some(c) => c,
            None => self.load_config().await,
        };
        if let Some(ref target) = finalized_translation_target {
            config.translation.active_target = target.clone();
            config.target_lang = target.clone();
        }
        let mut app_ctx = self
            .preloaded_app_ctx
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take()
            .unwrap_or_else(|| {
                self.context_detector
                    .snapshot_for_recording_enabled(config.context_adaptation_enabled)
            });
        let pending_target = self
            .pending_recording_target
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take();
        if let Some(handle) = pending_target {
            if let Ok(Some(target)) = handle.await {
                app_ctx.target_guard = target;
            }
        }
        let dictionary_words = self
            .preloaded_dictionary
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take()
            .unwrap_or_default();
        let hotwords = std::mem::take(
            &mut *self
                .preloaded_hotwords
                .lock()
                .unwrap_or_else(|e| e.into_inner()),
        );
        let correction_rules = self
            .preloaded_correction_rules
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take()
            .unwrap_or_default();
        let selected_text = self
            .preloaded_selected_text
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take();
        let operation_id = self
            .cloud_operation_id
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take();
        let voice_mode = self
            .preloaded_voice_mode
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take()
            .unwrap_or(crate::voice_intent::VoiceMode::Dictate);

        // Extract session token before releasing guard (for cloud LLM)
        let session_token = if config.llm_provider == "cloud" {
            self.app_handle
                .state::<SessionTokenStore>()
                .0
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .clone()
        } else {
            String::new()
        };

        // All shared state has been taken — release the lock so a new start()
        // isn't blocked by the long stt_done wait that follows.
        drop(guard);

        // ── Phase 1: Wait for STT ──────────────────────────────────────
        let raw_text = match self.wait_for_stt(stt_control.clone(), heard_voice).await? {
            SttWait::Transcript(text) => {
                self.session_pcm
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .clear();
                self.audio_recovery.clear();
                let _ = self.app_handle.emit("pipeline:audio_recovery_cleared", ());
                text
            }
            SttWait::Failed { error, partial } => {
                let buffered_pcm = std::mem::take(
                    &mut *self.session_pcm.lock().unwrap_or_else(|e| e.into_inner()),
                );
                let preferred_local = config
                    .stt_models
                    .get(stt::config::LOCAL_SENSEVOICE_PROVIDER)
                    .cloned();
                let fallback_local = if !buffered_pcm.is_empty()
                    && config.stt_provider != stt::config::LOCAL_SENSEVOICE_PROVIDER
                {
                    crate::local_models::ready_fallback_model(
                        &self.app_handle,
                        preferred_local.as_deref(),
                    )
                } else {
                    None
                };

                let mut recovered_text: Option<String> = None;
                if let Some((fallback_id, fallback_dir)) = fallback_local {
                    tracing::warn!(
                        "STT failed ({}); attempting automatic local fallback ({})",
                        error.code,
                        fallback_id
                    );
                    match transcribe_pcm_local(fallback_dir, fallback_id, &buffered_pcm, &hotwords)
                        .await
                    {
                        Ok(text) if !text.trim().is_empty() => {
                            config.stt_provider =
                                stt::config::LOCAL_SENSEVOICE_PROVIDER.to_string();
                            config.stt_models.insert(
                                stt::config::LOCAL_SENSEVOICE_PROVIDER.to_string(),
                                fallback_id.to_string(),
                            );
                            self.audio_recovery.clear();
                            let _ = self.app_handle.emit("pipeline:audio_recovery_cleared", ());
                            let _ = self.app_handle.emit(
                                "pipeline:warning",
                                &crate::error::UserError {
                                    code: "stt_local_fallback".to_string(),
                                    details: None,
                                    retry_count: 0,
                                },
                            );
                            recovered_text = Some(text);
                        }
                        Ok(_) => {
                            tracing::warn!("Local STT fallback returned empty transcript");
                        }
                        Err(local_err) => {
                            tracing::warn!("Local STT fallback failed: {}", local_err);
                        }
                    }
                }

                if let Some(text) = recovered_text {
                    text
                } else {
                    let duration_ms = self.take_recording_duration_ms();
                    let _ = self.app_handle.emit("pipeline:error", &error);

                    if !buffered_pcm.is_empty() {
                        let audio_ms = duration_ms
                            .and_then(|d| u64::try_from(d).ok())
                            .filter(|&d| d > 0)
                            .unwrap_or_else(|| {
                                crate::audio::recovery::pcm_duration_ms(buffered_pcm.len(), 16_000)
                            });
                        let has_local_fallback = crate::local_models::ready_fallback_model(
                            &self.app_handle,
                            preferred_local.as_deref(),
                        )
                        .is_some();
                        let snapshot = crate::audio::recovery::AudioRecoverySnapshot {
                            pcm: buffered_pcm,
                            sample_rate: 16_000,
                            duration_ms: audio_ms,
                            captured_at: std::time::Instant::now(),
                            app_ctx: app_ctx.clone(),
                            voice_mode,
                            selected_text: selected_text.clone(),
                            dictionary_words: dictionary_words.clone(),
                            correction_rules: correction_rules.clone(),
                            hotwords: hotwords.clone(),
                            partial_text: partial.clone(),
                            reason: error.details.clone().or_else(|| Some(error.code.clone())),
                            translation_target: finalized_translation_target.clone(),
                        };
                        let notice = snapshot.notice(has_local_fallback);
                        self.audio_recovery.save(snapshot);
                        let _ = self.app_handle.emit("pipeline:audio_recovery", &notice);
                    } else if let Some(ref partial_text) = partial {
                        self.offer_rescue(partial_text);
                    }

                    if let Some(ref partial_text) = partial {
                        self.save_history(
                            partial_text,
                            partial_text,
                            &app_ctx,
                            duration_ms,
                            &config,
                            HistoryOutputMetadata {
                                status: Some("fallback".to_string()),
                                error: Some(
                                    "Speech recognition failed; kept the partial transcript without typing it"
                                        .to_string(),
                                ),
                            },
                        )
                        .await;
                    }
                    if let Some(control) = &stt_control {
                        self.clear_stt_session(control.id);
                    }
                    self.set_state(PipelineState::Idle);
                    return Ok(());
                }
            }
            SttWait::Nothing => {
                self.session_pcm
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .clear();
                if let Some(control) = &stt_control {
                    self.clear_stt_session(control.id);
                }
                return Ok(());
            } // aborted, failed with nothing heard, or no speech detected
        };
        let voice_intent =
            route_pipeline_voice_intent(voice_mode, &raw_text, selected_text.as_deref(), &config);
        let stt_elapsed = stop_start.elapsed();
        tracing::info!(
            "[Pipeline Timing] STT finalize: {}ms",
            stt_elapsed.as_millis()
        );

        // Check abort before entering LLM polish and output
        if self.abort_flag.load(Ordering::SeqCst) {
            tracing::info!("Pipeline aborted before LLM/output");
            if let Some(control) = &stt_control {
                self.clear_stt_session(control.id);
            }
            return Ok(());
        }

        // Intercept voice triggers for the local accounts & passwords vault BEFORE
        // LLM polish, history persistence, or correction learning.
        if voice_mode == crate::voice_intent::VoiceMode::Dictate
            && !selected_text_has_content(selected_text.as_deref())
            && crate::vault::try_intercept_dictation(
                &self.app_handle,
                &raw_text,
                &config,
                &app_ctx.target_guard,
                &app_ctx.profile.app_label,
                &self.context_detector,
            )
        {
            if let Some(control) = &stt_control {
                self.clear_stt_session(control.id);
            }
            self.set_state(PipelineState::Idle);
            return Ok(());
        }

        // ── Phase 2: LLM polish + output ───────────────────────────────
        let spoken_command = selected_text_has_content(selected_text.as_deref())
            || voice_intent_requires_generated_output(voice_intent.kind);
        self.output_trouble.store(false, Ordering::SeqCst);
        let polish_outcome = self
            .polish_text(PolishTextInput {
                raw_text: &raw_text,
                voice_mode,
                config: &config,
                app_ctx: &app_ctx,
                dictionary_words,
                correction_rules,
                selected_text,
                session_token,
                operation_id,
                voice_intent,
                popup_fallback_enabled: true,
            })
            .await;
        let final_text = polish_outcome.final_text;
        let llm_elapsed = polish_outcome.llm_elapsed;
        let credential_elapsed = polish_outcome.credential_elapsed;
        // Any fallback (polish failed, text only copied, output failed) leaves the
        // text where the user can copy it, falling back to the raw transcript.
        let output_trouble = self.output_trouble.swap(false, Ordering::SeqCst);
        if polish_outcome.history_output_status.is_some() || output_trouble {
            if let Some(text) = rescue_text(&final_text, &raw_text, spoken_command) {
                self.offer_rescue(text);
            }
        }

        // ── Phase 3: Timing, history, cleanup ──────────────────────────
        let total_elapsed = stop_start.elapsed();

        let duration_ms = self.take_recording_duration_ms();

        tracing::info!(
            "[Pipeline Timing] Total stop(): {}ms (STT: {}ms, Key: {}ms, LLM: {}ms, Output+Save: {}ms)",
            total_elapsed.as_millis(),
            stt_elapsed.as_millis(),
            credential_elapsed.as_millis(),
            llm_elapsed.as_millis(),
            total_elapsed
                .saturating_sub(stt_elapsed)
                .saturating_sub(credential_elapsed)
                .saturating_sub(llm_elapsed)
                .as_millis(),
        );

        // Emit timing to frontend
        let _ = self.app_handle.emit(
            "pipeline:timing",
            serde_json::json!({
                "stt_ms": stt_elapsed.as_millis() as u64,
                "llm_ms": llm_elapsed.as_millis() as u64,
                "total_ms": total_elapsed.as_millis() as u64,
                "recording_ms": duration_ms,
                "polish_skipped": polish_outcome.polish_skipped,
            }),
        );

        let _ = self.app_handle.emit("pipeline:context", app_ctx.summary());

        // Save to history
        self.save_history(
            &raw_text,
            &final_text,
            &app_ctx,
            duration_ms,
            &config,
            HistoryOutputMetadata {
                status: polish_outcome.history_output_status,
                error: polish_outcome.history_output_error,
            },
        )
        .await;

        if let Some(control) = &stt_control {
            self.clear_stt_session(control.id);
        }
        self.set_state(PipelineState::Idle);
        Ok(())
    }

    /// Re-run recognition on the last failed recording preserved in memory.
    pub async fn retry_last_audio(&self, use_local: bool) -> Result<()> {
        let guard = self.pipeline_lock.lock().await;
        if self
            .state
            .compare_exchange(
                PipelineState::Idle.as_u8(),
                PipelineState::Transcribing.as_u8(),
                Ordering::SeqCst,
                Ordering::SeqCst,
            )
            .is_err()
        {
            return Ok(());
        }
        let Some(snapshot) = self.audio_recovery.peek_valid(std::time::Instant::now()) else {
            let _ = self.app_handle.emit("pipeline:audio_recovery_cleared", ());
            self.set_state(PipelineState::Idle);
            return Ok(());
        };
        self.abort_flag.store(false, Ordering::SeqCst);
        self.set_state(PipelineState::Transcribing);

        let mut config = self.load_config().await;
        if let Some(target) = snapshot.translation_target.clone() {
            config.translate_enabled = true;
            config.translation.active_target = target.clone();
            config.target_lang = target;
        }
        let session_token = if config.llm_provider == "cloud" {
            self.app_handle
                .state::<SessionTokenStore>()
                .0
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .clone()
        } else {
            String::new()
        };
        drop(guard);

        let retry_start = std::time::Instant::now();
        let preferred_local = config
            .stt_models
            .get(stt::config::LOCAL_SENSEVOICE_PROVIDER)
            .cloned();

        let stt_result: std::result::Result<(String, Option<String>), crate::error::AppError> =
            if use_local {
                match crate::local_models::ready_fallback_model(
                    &self.app_handle,
                    preferred_local.as_deref(),
                ) {
                    Some((model_id, model_dir)) => {
                        transcribe_pcm_local(model_dir, model_id, &snapshot.pcm, &snapshot.hotwords)
                            .await
                            .map(|text| (text, Some(model_id.to_string())))
                    }
                    None => Err(crate::error::AppError::Config(
                        "Local recognition model is not downloaded".to_string(),
                    )),
                }
            } else {
                let primary_result = self
                    .transcribe_snapshot_with_config(&snapshot, &config)
                    .await;
                match primary_result {
                    Ok(text) if !text.trim().is_empty() => Ok((text, None)),
                    primary_err => {
                        if config.stt_provider != stt::config::LOCAL_SENSEVOICE_PROVIDER {
                            if let Some((model_id, model_dir)) =
                                crate::local_models::ready_fallback_model(
                                    &self.app_handle,
                                    preferred_local.as_deref(),
                                )
                            {
                                tracing::warn!(
                                    "Retry primary STT failed; falling back to local model {}",
                                    model_id
                                );
                                match transcribe_pcm_local(
                                    model_dir,
                                    model_id,
                                    &snapshot.pcm,
                                    &snapshot.hotwords,
                                )
                                .await
                                {
                                    Ok(text) if !text.trim().is_empty() => {
                                        let _ = self.app_handle.emit(
                                            "pipeline:warning",
                                            &crate::error::UserError {
                                                code: "stt_local_fallback".to_string(),
                                                details: None,
                                                retry_count: 0,
                                            },
                                        );
                                        Ok((text, Some(model_id.to_string())))
                                    }
                                    _ => primary_err.map(|t| (t, None)),
                                }
                            } else {
                                primary_err.map(|t| (t, None))
                            }
                        } else {
                            primary_err.map(|t| (t, None))
                        }
                    }
                }
            };

        let (raw_text, local_model_used) = match stt_result {
            Ok((text, local_model)) if !text.trim().is_empty() => (text, local_model),
            Ok(_) => {
                let _ = self
                    .app_handle
                    .emit("pipeline:error", no_speech_user_error());
                self.audio_recovery.clear();
                let _ = self.app_handle.emit("pipeline:audio_recovery_cleared", ());
                self.set_state(PipelineState::Idle);
                return Ok(());
            }
            Err(error) => {
                let user_error = error.to_user_error();
                let _ = self.app_handle.emit("pipeline:error", &user_error);
                let has_local_fallback = crate::local_models::ready_fallback_model(
                    &self.app_handle,
                    preferred_local.as_deref(),
                )
                .is_some();
                let mut notice = snapshot.notice(has_local_fallback);
                notice.reason = user_error.details.or(Some(user_error.code));
                let _ = self.app_handle.emit("pipeline:audio_recovery", &notice);
                self.set_state(PipelineState::Idle);
                return Ok(());
            }
        };

        if let Some(model_id) = local_model_used {
            config.stt_provider = stt::config::LOCAL_SENSEVOICE_PROVIDER.to_string();
            config
                .stt_models
                .insert(stt::config::LOCAL_SENSEVOICE_PROVIDER.to_string(), model_id);
        }
        self.audio_recovery.clear();
        let _ = self.app_handle.emit("pipeline:audio_recovery_cleared", ());

        let stt_elapsed = retry_start.elapsed();
        if self.abort_flag.load(Ordering::SeqCst) {
            self.set_state(PipelineState::Idle);
            return Ok(());
        }

        let voice_intent = route_pipeline_voice_intent(
            snapshot.voice_mode,
            &raw_text,
            snapshot.selected_text.as_deref(),
            &config,
        );
        let spoken_command = selected_text_has_content(snapshot.selected_text.as_deref())
            || voice_intent_requires_generated_output(voice_intent.kind);
        self.output_trouble.store(false, Ordering::SeqCst);
        let polish_outcome = self
            .polish_text(PolishTextInput {
                raw_text: &raw_text,
                voice_mode: snapshot.voice_mode,
                config: &config,
                app_ctx: &snapshot.app_ctx,
                dictionary_words: snapshot.dictionary_words,
                correction_rules: snapshot.correction_rules,
                selected_text: snapshot.selected_text,
                session_token,
                operation_id: Some(generate_cloud_operation_id()),
                voice_intent,
                popup_fallback_enabled: true,
            })
            .await;
        let final_text = polish_outcome.final_text;
        let output_trouble = self.output_trouble.swap(false, Ordering::SeqCst);
        if polish_outcome.history_output_status.is_some() || output_trouble {
            if let Some(text) = rescue_text(&final_text, &raw_text, spoken_command) {
                self.offer_rescue(text);
            }
        }
        let total_elapsed = retry_start.elapsed();
        let _ = self.app_handle.emit(
            "pipeline:timing",
            serde_json::json!({
                "stt_ms": stt_elapsed.as_millis() as u64,
                "llm_ms": polish_outcome.llm_elapsed.as_millis() as u64,
                "total_ms": total_elapsed.as_millis() as u64,
                "recording_ms": snapshot.duration_ms as i64,
                "polish_skipped": polish_outcome.polish_skipped,
            }),
        );
        let _ = self
            .app_handle
            .emit("pipeline:context", snapshot.app_ctx.summary());
        self.save_history(
            &raw_text,
            &final_text,
            &snapshot.app_ctx,
            Some(snapshot.duration_ms as i64),
            &config,
            HistoryOutputMetadata {
                status: polish_outcome.history_output_status,
                error: polish_outcome.history_output_error,
            },
        )
        .await;
        self.set_state(PipelineState::Idle);
        Ok(())
    }

    async fn transcribe_snapshot_with_config(
        &self,
        snapshot: &crate::audio::recovery::AudioRecoverySnapshot,
        config: &storage::AppConfig,
    ) -> std::result::Result<String, crate::error::AppError> {
        let stt_api_key = if config.stt_provider == "cloud" {
            self.app_handle
                .state::<SessionTokenStore>()
                .0
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .clone()
        } else {
            resolve_stt_config_secret(config, &SystemCredentialVault)
                .map_err(|e| crate::error::AppError::Config(e.to_string()))?
        };
        if stt::config::stt_provider_requires_api_key(&config.stt_provider)
            && stt_api_key.is_empty()
        {
            return Err(crate::error::AppError::Config(
                "STT API key is not configured".to_string(),
            ));
        }
        let custom_whisper_config = if config.stt_provider == stt::config::CUSTOM_WHISPER_PROVIDER {
            Some(
                stt::config::build_custom_whisper_config(
                    &config.stt_custom_base_url,
                    &config.stt_custom_model,
                )
                .map_err(crate::error::AppError::Config)?,
            )
        } else {
            stt::config::selected_whisper_config(config)
        };
        let vocabulary_id =
            stt::aliyun_vocabulary::cached_vocabulary_id_for_config(&self.app_handle, config);
        let stt_config = SttConfig {
            api_key: stt_api_key,
            language: if config.stt_language == "multi" {
                None
            } else {
                Some(config.stt_language.clone())
            },
            smart_format: true,
            sample_rate: snapshot.sample_rate,
            resource_id: if config.stt_provider == stt::volcengine::VOLCENGINE_DOUBAO_PROVIDER {
                Some(config.stt_volcengine_resource_id.clone())
            } else {
                None
            },
            operation_id: Some(generate_cloud_operation_id()),
            managed_audio: stt::capabilities::managed_audio_encoding_config(
                config,
                chrono::Utc::now().timestamp(),
            ),
            provider_region: stt::provider_region_setting(config),
            model_dir: crate::local_models::model_dir_for(
                &self.app_handle,
                &config.stt_provider,
                config
                    .stt_models
                    .get(&config.stt_provider)
                    .map(String::as_str),
            ),
            model: config.stt_models.get(&config.stt_provider).cloned(),
            hotwords: snapshot.hotwords.clone(),
            vocabulary_id,
        };
        let mut provider = stt::create_provider(
            &config.stt_provider,
            custom_whisper_config,
            Some(self.shared_client.clone()),
        )?;
        let pace = if is_streaming_stt_provider(&config.stt_provider) {
            std::time::Duration::from_millis(20)
        } else {
            std::time::Duration::ZERO
        };
        transcribe_pcm_with_provider(provider.as_mut(), &stt_config, &snapshot.pcm, pace).await
    }

    pub fn dismiss_last_audio(&self) {
        self.audio_recovery.clear();
        let _ = self.app_handle.emit("pipeline:audio_recovery_cleared", ());
    }

    /// Wait for the STT task to complete and return what it recognized.
    async fn wait_for_stt(
        &self,
        stt_control: Option<SttTaskControl>,
        heard_voice: bool,
    ) -> Result<SttWait> {
        let mut timed_out = false;
        if let Some(control) = &stt_control {
            tokio::select! {
                _ = control.done.notified() => {
                    tracing::debug!("STT task completed");
                }
                _ = tokio::time::sleep(std::time::Duration::from_secs(STT_FINALIZE_TIMEOUT_SECS)) => {
                    tracing::warn!("STT timed out after {}s", STT_FINALIZE_TIMEOUT_SECS);
                    timed_out = true;
                }
            }

            if !should_finalize_stt_task(
                self.abort_flag.as_ref(),
                self.active_stt_session_id.as_ref(),
                control.id,
            ) {
                tracing::info!("Ignoring stale or aborted STT task");
                return Ok(SttWait::Nothing);
            }
            if let Some(error) = take_matching_stt_error(&self.stt_error, control.id) {
                let partial = self
                    .accumulated_text
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .trim()
                    .to_string();
                if heard_voice {
                    return Ok(SttWait::Failed {
                        error,
                        partial: (!partial.is_empty()).then_some(partial),
                    });
                }
                let _ = self.app_handle.emit("pipeline:error", error);
                self.set_state(PipelineState::Idle);
                return Ok(SttWait::Nothing);
            }
            if timed_out && heard_voice {
                let partial = self
                    .accumulated_text
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .trim()
                    .to_string();
                return Ok(SttWait::Failed {
                    error: crate::error::UserError {
                        code: "stt_timeout".to_string(),
                        details: None,
                        retry_count: 0,
                    },
                    partial: (!partial.is_empty()).then_some(partial),
                });
            }
        } else {
            tracing::warn!("No STT session was available to wait for");
        }

        if self.abort_flag.load(Ordering::SeqCst) {
            tracing::info!("Pipeline aborted after STT wait");
            return Ok(SttWait::Nothing);
        }

        let raw_text = self
            .accumulated_text
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .trim()
            .to_string();

        if !heard_voice && !raw_text.is_empty() {
            tracing::info!("Discarding transcript: the microphone picked up no voice");
        }
        if raw_text.is_empty() || !heard_voice {
            tracing::info!(
                "Reporting no speech (transcript {} chars, heard voice: {})",
                raw_text.chars().count(),
                heard_voice
            );
            let _ = self
                .app_handle
                .emit("pipeline:error", no_speech_user_error());
            self.set_state(PipelineState::Idle);
            return Ok(SttWait::Nothing);
        }

        Ok(SttWait::Transcript(raw_text))
    }

    /// Polish raw text when needed and output the result.
    async fn polish_text(&self, input: PolishTextInput<'_>) -> PolishTextOutcome {
        // Carried out of the body so every one of its return paths reports the key read time.
        let mut credential_elapsed = std::time::Duration::ZERO;
        let mut outcome = self.polish_text_inner(input, &mut credential_elapsed).await;
        outcome.credential_elapsed = credential_elapsed;
        outcome
    }

    async fn polish_text_inner(
        &self,
        input: PolishTextInput<'_>,
        credential_elapsed: &mut std::time::Duration,
    ) -> PolishTextOutcome {
        let PolishTextInput {
            raw_text,
            voice_mode,
            config,
            app_ctx,
            dictionary_words,
            correction_rules,
            selected_text,
            session_token,
            operation_id,
            voice_intent,
            popup_fallback_enabled,
        } = input;
        let provider_plan =
            crate::voice_intent::plan_voice_provider_work(voice_mode, raw_text, &voice_intent);
        let Some(provider_text) = provider_plan.provider_input.as_deref() else {
            let message = "Search must bypass the language model and use the safe search executor.";
            let _ = self.app_handle.emit(
                "pipeline:error",
                crate::error::UserError {
                    code: "voice_route_failed".to_string(),
                    details: Some(message.to_string()),
                    retry_count: 0,
                },
            );
            return PolishTextOutcome::with_history_status(
                String::new(),
                std::time::Duration::ZERO,
                "fallback",
                message,
            );
        };
        let correction_rules =
            crate::correction_learning::effective_rules(correction_rules, &dictionary_words);
        // Known mishearings of the user's terms are fixed here, so they do not depend on a model
        // call: this also covers polish being off, skipped or failing.
        let terms = crate::term_matcher::TermMatcher::new(
            &dictionary_words,
            correction_rules
                .iter()
                .filter(|rule| rule.enabled)
                .map(|rule| (rule.pattern.as_str(), rule.replacement.as_str())),
        );
        let corrected_text = terms.apply(provider_text);
        if corrected_text != provider_text {
            tracing::info!("Replaced known mishearings of custom terms");
        }
        let provider_text = corrected_text.as_str();
        // Decided before any credential is read: a clean dictation that skips polish must not wait
        // on the keychain (no primary or backup key is read on that path).
        let plain_dictation = is_plain_dictation(
            config,
            voice_mode,
            voice_intent.kind,
            selected_text.as_deref(),
        );
        let gate = clean_dictation_gate(
            config,
            app_ctx.profile.family,
            plain_dictation,
            provider_text,
            &terms,
            &correction_rules,
        );
        let credential_start = std::time::Instant::now();
        let llm_api_key = polish_api_key(config, session_token, gate, &SystemCredentialVault);
        if gate != CleanDictationGate::Clean && uses_vault_polish_key(config) {
            // Keep credential lookup time out of Output+Save.
            *credential_elapsed = credential_start.elapsed();
            tracing::info!(
                "[Pipeline Timing] Polish key read: {}ms",
                credential_elapsed.as_millis()
            );
        }
        let Some(llm_api_key) = llm_api_key else {
            tracing::info!(
                "Skipping polish: {} chars came out clean",
                provider_text.chars().count()
            );
            let text = match crate::polish_gate::question_and_statement(provider_text) {
                Some((question, statement)) => format!("{question}？{statement}"),
                None => strip_terminal_period(provider_text).to_string(),
            };
            self.output_unpolished(&text, app_ctx, config).await;
            return PolishTextOutcome::skipped(text);
        };

        // Check if polish is enabled and API key / token is available
        let primary_usable =
            llm::has_usable_provider_credentials(&config.llm_provider, &llm_api_key);
        // Ask also calls polish_text for drafts. Keep those requests on its configured model.
        let fallback_allowed = voice_mode != crate::voice_intent::VoiceMode::Ask;
        let load_backup = || resolve_backup_config(config, &SystemCredentialVault);
        let backup_without_primary = if config.polish_enabled && fallback_allowed && !primary_usable
        {
            load_backup()
        } else {
            None
        };
        let missing_key_backup = usable_backup(
            backup_without_primary.as_ref(),
            self.abort_flag.load(Ordering::SeqCst),
            false,
        );
        // With no backup, Cloud still reports the existing sign-in error itself.
        let can_try_primary = primary_usable || config.llm_provider == "cloud";
        if !has_polish_route(
            config.polish_enabled,
            can_try_primary,
            missing_key_backup.is_some(),
        ) {
            if selected_text_command_requires_llm(selected_text.as_deref())
                || voice_intent_requires_generated_output(voice_intent.kind)
            {
                let message = if !config.polish_enabled {
                    "This voice command needs AI polish. Enable AI polish before drafting, translating, or editing."
                } else {
                    "This voice command needs a configured LLM provider or Cloud sign-in."
                };
                if let Err(error) =
                    crate::commands::ask::show_error_window(&self.app_handle, message.to_string())
                {
                    tracing::warn!("Failed to show selected-text no-LLM Ask error window: {error}");
                    let _ = self.app_handle.emit(
                        "pipeline:error",
                        crate::error::UserError {
                            code: "llm_failed".to_string(),
                            details: Some(message.to_string()),
                            retry_count: 0,
                        },
                    );
                }
                return PolishTextOutcome::with_history_status(
                    String::new(),
                    std::time::Duration::ZERO,
                    "fallback",
                    message,
                );
            }

            // A cancel while the backup key was read must not type the raw text.
            if self.abort_flag.load(Ordering::SeqCst) {
                tracing::info!("Pipeline aborted before raw output, skipping output");
                return PolishTextOutcome::normal(String::new(), std::time::Duration::ZERO);
            }
            tracing::info!("Skipping polish: no enabled model route");
            self.output_unpolished(provider_text, app_ctx, config).await;
            return PolishTextOutcome::normal(provider_text.to_string(), std::time::Duration::ZERO);
        }

        if let CleanDictationGate::NeedsPolish(reason) = gate {
            tracing::info!("Polishing because of {reason:?}");
        }

        self.set_state(PipelineState::Polishing);
        let llm_start = std::time::Instant::now();

        let llm_config = LlmConfig {
            provider: config.llm_provider.clone(),
            api_key: llm_api_key,
            model: config.llm_model.clone(),
            base_url: config.llm_base_url.clone(),
            max_tokens: 4096,
            temperature: 0.3,
        };
        let cooling_down = primary_usable
            && fallback_allowed
            && config.llm_fallback_enabled
            && self
                .polish_quota_cooldowns
                .lock()
                .unwrap_or_else(|error| error.into_inner())
                .contains(&llm_config, llm_start);
        let backup_during_cooldown = cooling_down.then(load_backup).flatten();
        let cooldown_backup = usable_backup(
            backup_during_cooldown.as_ref(),
            self.abort_flag.load(Ordering::SeqCst),
            false,
        );

        let selected_text_for_execution = selected_text.clone();
        let mapped_scene_prompt = storage::automatic_scene_prompt(
            config,
            app_ctx.profile.family,
            app_ctx.mapped_scene_id.as_deref(),
        )
        .unwrap_or_default();
        let req = PolishRequest {
            raw_text: soften_pause_periods(provider_text),
            context: app_ctx.summary(),
            dictionary: dictionary_words,
            correction_rules,
            polish_style: config.polish_style.clone(),
            mapped_scene_prompt,
            active_scene_prompt: config
                .active_scene
                .as_ref()
                .map(|scene| scene.prompt_template.clone())
                .unwrap_or_default(),
            polish_custom_prompt: config.polish_custom_prompt.clone(),
            translate_enabled: config.translate_enabled,
            target_lang: config.translation.active_target.clone(),
            selected_text,
            operation_id,
            voice_intent: voice_intent.clone(),
        };

        let direct_backup = missing_key_backup
            .map(|backup| (backup, BackupReason::MissingPrimaryCredentials))
            .or_else(|| cooldown_backup.map(|backup| (backup, BackupReason::QuotaCooldown)));
        let (polish_result, streaming_report) = if let Some((backup, reason)) = direct_backup {
            (
                polish_with_backup(backup, &req, &self.shared_client, reason).await,
                None,
            )
        } else {
            let provider = llm::create_provider(
                &config.llm_provider,
                Some(llm::client_for(&config.llm_base_url, &self.shared_client)),
            );

            let streaming_strategy = provider_plan
                .allow_streaming
                .then(|| {
                    streaming_insert_strategy_for_runtime(
                        config,
                        req.selected_text.as_deref(),
                        &app_ctx.target_guard,
                    )
                })
                .flatten();
            let streaming_worker = streaming_strategy.map(|strategy| {
                spawn_streaming_insert_worker(
                    self.app_handle.clone(),
                    self.abort_flag.clone(),
                    self.context_detector.clone(),
                    strategy,
                    output::windows_sendinput::WindowsSendInputOptions {
                        newline_mode:
                            output::windows_sendinput::WindowsSendInputNewlineMode::from_config_value(
                                &config.windows_sendinput_newline_mode,
                            ),
                    },
                    app_ctx.target_guard.clone(),
                    app_ctx.profile.app_label.clone(),
                )
            });
            let streaming_sender = streaming_worker
                .as_ref()
                .map(|worker| worker.sender.clone());

            // The callback remains synchronous for the LLM stream. UI updates happen
            // immediately; optional target-app insertion is drained by a worker.
            let app_handle = self.app_handle.clone();
            let on_chunk: llm::ChunkCallback = Box::new(move |chunk: &str| {
                let _ = app_handle.emit("llm:chunk", chunk);
                if let Some(sender) = streaming_sender.as_ref() {
                    let _ = sender.send(chunk.to_string());
                }
            });

            let primary_result = provider.polish(&llm_config, &req, Some(&on_chunk)).await;
            drop(on_chunk);
            let report = match streaming_worker {
                Some(worker) => worker.finish().await,
                None => None,
            };
            let typed_while_streaming = report.as_ref().is_some_and(|r| r.has_inserted_text());
            let primary_result = if fallback_allowed && !typed_while_streaming {
                primary_result.and_then(|response| require_polished_text(response, provider_text))
            } else {
                primary_result
            };
            let backup_after_failure;
            let backup = if let Err(error) = &primary_result {
                let kind = polish_failure_kind(error);
                if fallback_allowed && kind == PolishFailureKind::Quota {
                    self.polish_quota_cooldowns
                        .lock()
                        .unwrap_or_else(|error| error.into_inner())
                        .record_quota(&llm_config, std::time::Instant::now());
                }
                backup_after_failure = fallback_allowed.then(load_backup).flatten();
                let backup = usable_backup(
                    backup_after_failure.as_ref(),
                    self.abort_flag.load(Ordering::SeqCst),
                    typed_while_streaming,
                );
                if backup.is_some() {
                    crate::error::emit_cloud_session_invalid(&self.app_handle, error);
                }
                backup
            } else {
                None
            };
            (
                finish_primary_attempt(primary_result, backup, &req, &self.shared_client).await,
                report,
            )
        };
        // Text already typed by streaming insert has to match the result, so
        // only a result that is still to be typed is tidied.
        let typed_while_streaming = streaming_report
            .as_ref()
            .is_some_and(|report| report.has_inserted_text());
        let replaced_selection = (voice_intent.placement
            == crate::voice_intent::VoiceOutputPlacement::ReplaceSelection)
            .then_some(selected_text_for_execution.as_deref())
            .flatten()
            .filter(|selection| !selection.trim().is_empty());
        // The transcript of a spoken command is an instruction, not text to type.
        let transcript_is_text = !voice_intent_requires_generated_output(voice_intent.kind)
            && !selected_text_has_content(selected_text_for_execution.as_deref());
        let polish_result = polish_result.map(|mut response| {
            if !typed_while_streaming {
                let cleaned =
                    llm::cleanup::clean_polished_text(&response.polished_text, provider_text);
                response.polished_text = if cleaned.is_empty() {
                    // Nothing but leftover markup: a dictation still has its
                    // transcript to type; a command is left with no answer.
                    if transcript_is_text {
                        provider_text.to_string()
                    } else {
                        cleaned
                    }
                } else if let Some(selection) = replaced_selection {
                    llm::cleanup::with_whitespace_of(selection, &cleaned)
                } else {
                    cleaned
                };
                response.polished_text =
                    polished_dictation_ending(&response.polished_text, plain_dictation).to_string();
            }
            response
        });

        let elapsed = llm_start.elapsed();
        tracing::info!("[Pipeline Timing] LLM polish: {}ms", elapsed.as_millis());

        match polish_result {
            Ok(response) => {
                tracing::info!(
                    "Polished {} transcript chars into {} chars",
                    raw_text.chars().count(),
                    response.polished_text.chars().count()
                );
                if let Some(report) = streaming_report.as_ref() {
                    if report.has_inserted_text() {
                        let mut streaming_history_status: Option<(&'static str, String)> = None;
                        match streaming_recovery_action(
                            report,
                            Some(&response.polished_text),
                            true,
                            !report.failed && !report.target_lost,
                        ) {
                            StreamingRecoveryAction::AlreadyComplete => {
                                self.emit_streaming_insert_result(
                                    report,
                                    &app_ctx.profile.app_label,
                                );
                            }
                            StreamingRecoveryAction::InsertSuffix { suffix } => {
                                let mut recovered_report = report.clone();
                                if !suffix.is_empty() {
                                    match output::output_stream_chunk(
                                        &self.app_handle,
                                        &suffix,
                                        report.strategy,
                                        output::windows_sendinput::WindowsSendInputOptions {
                                            newline_mode: output::windows_sendinput::WindowsSendInputNewlineMode::from_config_value(
                                                &config.windows_sendinput_newline_mode,
                                            ),
                                        },
                                    )
                                    .await
                                    {
                                        Ok(insert_result)
                                            if insert_result.status == output::InsertStatus::Inserted
                                                && insert_result.chars_inserted
                                                    == suffix.chars().count() =>
                                        {
                                            recovered_report.inserted_text =
                                                response.polished_text.clone();
                                            recovered_report.failed = false;
                                            recovered_report.error_message = None;
                                            recovered_report.attempted_chunks =
                                                recovered_report.attempted_chunks.saturating_add(1);
                                            self.emit_streaming_insert_result(
                                                &recovered_report,
                                                &app_ctx.profile.app_label,
                                            );
                                        }
                                        Ok(insert_result) => {
                                            let reason = format!(
                                                "streaming suffix insert stopped with status {:?}",
                                                insert_result.status
                                            );
                                            recovered_report.failed = true;
                                            recovered_report.error_message = Some(reason.clone());
                                            streaming_history_status =
                                                Some(("clipboard_fallback", reason.clone()));
                                            self.emit_streaming_insert_result(
                                                &recovered_report,
                                                &app_ctx.profile.app_label,
                                            );
                                            self.copy_streaming_recovery_to_clipboard(
                                                &response.polished_text,
                                                reason,
                                                &app_ctx.profile.app_label,
                                                config,
                                            )
                                            .await;
                                        }
                                        Err(error) => {
                                            recovered_report.failed = true;
                                            recovered_report.error_message = Some(error.clone());
                                            streaming_history_status =
                                                Some(("clipboard_fallback", error.clone()));
                                            self.emit_streaming_insert_result(
                                                &recovered_report,
                                                &app_ctx.profile.app_label,
                                            );
                                            self.copy_streaming_recovery_to_clipboard(
                                                &response.polished_text,
                                                error,
                                                &app_ctx.profile.app_label,
                                                config,
                                            )
                                            .await;
                                        }
                                    }
                                } else {
                                    self.emit_streaming_insert_result(
                                        &recovered_report,
                                        &app_ctx.profile.app_label,
                                    );
                                }
                            }
                            StreamingRecoveryAction::CopyFullToClipboard { reason } => {
                                let mut partial_report = report.clone();
                                partial_report.failed = true;
                                partial_report.error_message = Some(reason.clone());
                                streaming_history_status =
                                    Some(("clipboard_fallback", reason.clone()));
                                self.emit_streaming_insert_result(
                                    &partial_report,
                                    &app_ctx.profile.app_label,
                                );
                                self.copy_streaming_recovery_to_clipboard(
                                    &response.polished_text,
                                    reason,
                                    &app_ctx.profile.app_label,
                                    config,
                                )
                                .await;
                            }
                            StreamingRecoveryAction::CopyPartialToClipboard { reason } => {
                                let mut partial_report = report.clone();
                                partial_report.failed = true;
                                partial_report.error_message = Some(reason.clone());
                                streaming_history_status = Some(("partial", reason.clone()));
                                self.emit_streaming_insert_result(
                                    &partial_report,
                                    &app_ctx.profile.app_label,
                                );
                                self.copy_streaming_recovery_to_clipboard(
                                    &partial_report.inserted_text,
                                    reason,
                                    &app_ctx.profile.app_label,
                                    config,
                                )
                                .await;
                            }
                            StreamingRecoveryAction::NoRecoveryNeeded => {}
                        }
                        if let Some((status, error)) = streaming_history_status {
                            return PolishTextOutcome::with_history_status(
                                response.polished_text,
                                elapsed,
                                status,
                                error,
                            );
                        }
                        return PolishTextOutcome::normal(response.polished_text, elapsed);
                    }
                    if report.target_lost {
                        let reason = report.error_message.clone().unwrap_or_else(|| {
                            "target app changed before streaming insert".to_string()
                        });
                        self.copy_streaming_recovery_to_clipboard(
                            &response.polished_text,
                            reason,
                            &app_ctx.profile.app_label,
                            config,
                        )
                        .await;
                        return PolishTextOutcome::with_history_status(
                            response.polished_text,
                            elapsed,
                            "clipboard_fallback",
                            "Target app changed before streaming insert; copied full result to clipboard",
                        );
                    }
                    if report.failed {
                        tracing::warn!(
                            "Streaming insert failed before typing; falling back to one-shot output"
                        );
                    }
                }

                // Check abort after LLM returns — skip output if cancelled during polish.
                if self.abort_flag.load(Ordering::SeqCst) {
                    tracing::info!("Pipeline aborted after LLM polish, skipping output");
                    return PolishTextOutcome::normal(raw_text.to_string(), elapsed);
                }

                let selected_text_available = if voice_intent.placement
                    == crate::voice_intent::VoiceOutputPlacement::ReplaceSelection
                {
                    selected_text_for_execution
                        .as_deref()
                        .is_some_and(|original| {
                            tokio::task::block_in_place(crate::selection::capture_selected_text)
                                .is_some_and(|current| current.trim() == original.trim())
                        })
                } else {
                    selected_text_has_content(selected_text_for_execution.as_deref())
                };
                let mut backend = PipelineVoiceExecutionBackend {
                    pipeline: self,
                    app_name: &app_ctx.profile.app_label,
                    question: raw_text,
                    intent_kind: voice_intent.kind,
                    target_guard: &app_ctx.target_guard,
                    config,
                    already_copied: false,
                    popup_fallback_enabled,
                    hide_ask_window_on_restore: provider_plan.restore_target_before_insert,
                };
                let execution = crate::voice_intent::executor::execute_voice_intent(
                    crate::voice_intent::executor::VoiceExecutionRequest {
                        intent: &voice_intent,
                        generated_output: &response.polished_text,
                        target_guard: &app_ctx.target_guard,
                        selected_text_available,
                        restore_target_before_insert: provider_plan.restore_target_before_insert,
                        flags: config.voice_routing_flags,
                    },
                    &mut backend,
                )
                .await;
                let _ = self.app_handle.emit("pipeline:voice_execution", &execution);

                let (history_status, history_error) = match execution.status {
                    crate::voice_intent::executor::VoiceExecutionStatus::Completed => (None, None),
                    crate::voice_intent::executor::VoiceExecutionStatus::CopiedFallback => (
                        Some("clipboard_fallback".to_string()),
                        Some(format!(
                            "Voice output fallback: {:?}",
                            execution.fallback_reason
                        )),
                    ),
                    crate::voice_intent::executor::VoiceExecutionStatus::PopupFallback
                    | crate::voice_intent::executor::VoiceExecutionStatus::Prevented
                    | crate::voice_intent::executor::VoiceExecutionStatus::Failed => (
                        Some("fallback".to_string()),
                        Some(format!(
                            "Voice output fallback: {:?}",
                            execution.fallback_reason
                        )),
                    ),
                };
                PolishTextOutcome::with_execution(
                    response.polished_text,
                    elapsed,
                    execution,
                    history_status,
                    history_error,
                )
            }
            Err(e) => {
                crate::error::emit_cloud_session_invalid(&self.app_handle, &e);
                if let Some(report) = streaming_report.as_ref() {
                    if report.has_inserted_text() {
                        tracing::error!(
                            "LLM polish failed after partial streaming insert: {}",
                            polish_error_summary(&e)
                        );
                        let _ = self
                            .app_handle
                            .emit("pipeline:error", llm_polish_user_error(&e));
                        let mut partial_report = report.clone();
                        partial_report.failed = true;
                        partial_report.error_message = Some(format!("LLM polish failed: {}", e));
                        self.emit_streaming_insert_result(
                            &partial_report,
                            &app_ctx.profile.app_label,
                        );
                        if let StreamingRecoveryAction::CopyPartialToClipboard { reason } =
                            streaming_recovery_action(&partial_report, None, false, false)
                        {
                            self.copy_streaming_recovery_to_clipboard(
                                &partial_report.inserted_text,
                                reason,
                                &app_ctx.profile.app_label,
                                config,
                            )
                            .await;
                        }
                        return PolishTextOutcome::with_history_status(
                            partial_report.inserted_text,
                            elapsed,
                            "partial",
                            format!("LLM polish failed after partial streaming insert: {e}"),
                        );
                    }
                }

                // Check abort after LLM error — skip fallback output if cancelled.
                if self.abort_flag.load(Ordering::SeqCst) {
                    tracing::info!("Pipeline aborted after LLM error, skipping output");
                    return PolishTextOutcome::normal(String::new(), elapsed);
                }
                tracing::error!("LLM polish failed: {}", polish_error_summary(&e));
                let _ = self
                    .app_handle
                    .emit("pipeline:error", llm_polish_user_error(&e));
                if selected_text_has_content(selected_text_for_execution.as_deref())
                    || voice_intent_requires_generated_output(voice_intent.kind)
                {
                    return PolishTextOutcome::with_history_status(
                        String::new(),
                        elapsed,
                        "fallback",
                        "LLM generation failed; no application text was changed",
                    );
                }
                if let Err(e) = self
                    .output_text(
                        provider_text,
                        &app_ctx.profile.app_label,
                        &app_ctx.target_guard,
                        config,
                    )
                    .await
                {
                    tracing::error!("Output failed: {}", e);
                    let _ = self
                        .app_handle
                        .emit("pipeline:error", output_user_error(&e));
                }
                PolishTextOutcome::with_history_status(
                    provider_text.to_string(),
                    elapsed,
                    "fallback",
                    format!("LLM polish failed; output raw text: {e}"),
                )
            }
        }
    }

    pub(crate) async fn run_ask_draft(
        &self,
        config: &storage::AppConfig,
        app_ctx: &RecordingContext,
        utterance: &str,
        operation_id: &str,
        voice_intent: crate::voice_intent::VoiceIntent,
    ) -> std::result::Result<AskVoiceDraftOutcome, String> {
        if voice_intent.kind != crate::voice_intent::VoiceIntentKind::DraftInsert {
            return Err("Ask draft execution requires a draft intent".to_string());
        }
        if self.current_state() != PipelineState::Idle {
            return Err("Another voice operation is already active".to_string());
        }
        self.abort_flag.store(false, Ordering::SeqCst);

        let dictionary_store = self.app_handle.state::<storage::DictionaryStore>();
        let dictionary_words = dictionary_store.entries().await;
        let correction_rules = dictionary_store
            .enabled_correction_rules()
            .await
            .into_iter()
            .map(|rule| llm::CorrectionRule {
                id: rule.id,
                pattern: rule.pattern,
                replacement: rule.replacement,
                enabled: rule.enabled,
            })
            .collect::<Vec<_>>();
        let session_token = if config.llm_provider == "cloud" {
            self.app_handle
                .state::<SessionTokenStore>()
                .0
                .lock()
                .unwrap_or_else(|error| error.into_inner())
                .clone()
        } else {
            String::new()
        };

        let outcome = self
            .polish_text(PolishTextInput {
                raw_text: utterance,
                voice_mode: crate::voice_intent::VoiceMode::Ask,
                config,
                app_ctx,
                dictionary_words,
                correction_rules,
                selected_text: None,
                session_token,
                operation_id: Some(operation_id.to_string()),
                voice_intent,
                popup_fallback_enabled: false,
            })
            .await;
        self.set_state(PipelineState::Idle);

        let execution = outcome.voice_execution.ok_or_else(|| {
            "Draft was not generated; no application text was changed".to_string()
        })?;
        if outcome.final_text.trim().is_empty() {
            return Err("Draft generation returned empty output".to_string());
        }
        Ok(AskVoiceDraftOutcome {
            text: outcome.final_text,
            execution,
        })
    }

    /// Save the transcription to history.
    async fn save_history(
        &self,
        raw_text: &str,
        final_text: &str,
        app_ctx: &RecordingContext,
        duration_ms: Option<i64>,
        config: &storage::AppConfig,
        output: HistoryOutputMetadata,
    ) {
        let policy = config.history_retention_policy();
        if !policy.enabled {
            tracing::debug!("History save skipped because history is disabled");
            return;
        }

        let now = chrono::Local::now().format("%Y-%m-%dT%H:%M:%S").to_string();
        let scene_diagnostics = active_scene_history_diagnostics(config.active_scene.as_ref());
        let entry = storage::HistoryEntry {
            id: 0, // auto-increment
            created_at: now,
            context_profile_id: app_ctx.profile.id.clone(),
            context_label: app_ctx.profile.app_label.clone(),
            context_icon_key: app_ctx.profile.icon_key.clone(),
            context_family: app_ctx.profile.family,
            browser_access_status: app_ctx.browser_access_status,
            provider_kind: history_provider_kind(config),
            raw_text: raw_text.to_string(),
            polished_text: final_text.to_string(),
            language: None,
            duration_ms,
            active_scene_id: scene_diagnostics.id,
            active_scene_source: scene_diagnostics.source,
            active_scene_name: scene_diagnostics.name,
            active_scene_prompt_chars: scene_diagnostics.prompt_chars,
            active_scene_prompt_truncated: scene_diagnostics.prompt_truncated,
            output_status: output.status,
            output_error: output.error,
        };
        if let Err(e) = self
            .app_handle
            .state::<storage::HistoryStore>()
            .add_with_policy(entry, &policy)
            .await
        {
            tracing::error!("Failed to save history: {}", e);
        }
    }

    fn emit_streaming_insert_result(&self, report: &StreamingInsertReport, app_name: &str) {
        let chars_inserted = report.chars_inserted();
        let mut insert_result = if report.failed {
            output::InsertResult::partially_inserted(report.strategy, chars_inserted)
        } else {
            output::InsertResult::inserted(report.strategy, chars_inserted)
        };

        let warning = report
            .failed
            .then(|| streaming_insert_user_error(report.error_message.clone()));
        if let Some(user_error) = warning.as_ref() {
            insert_result = insert_result.with_warning(user_error);
        }

        tracing::info!(
            "Streaming insert completed with failed={}, chunks={}, chars_inserted={}",
            report.failed,
            report.attempted_chunks,
            chars_inserted
        );
        let _ = self
            .app_handle
            .emit("pipeline:insert_result", &insert_result);
        if let Some(user_error) = warning {
            let _ = self.app_handle.emit("pipeline:warning", &user_error);
        }
        let _ = self.app_handle.emit("pipeline:target_app", app_name);
    }

    async fn copy_streaming_recovery_to_clipboard(
        &self,
        text: &str,
        reason: String,
        app_name: &str,
        config: &storage::AppConfig,
    ) {
        self.copy_text_to_clipboard_with_warning(
            text,
            app_name,
            config,
            streaming_insert_user_error(Some(format!("Full result copied to clipboard: {reason}"))),
        )
        .await;
    }

    async fn copy_text_to_clipboard_with_warning(
        &self,
        text: &str,
        app_name: &str,
        config: &storage::AppConfig,
        warning: crate::error::UserError,
    ) {
        let clipboard_options = output::clipboard::ClipboardOutputOptions {
            restore_after_paste: false,
            paste_shortcut: output::clipboard::PasteShortcut::from_config_value(
                &config.paste_shortcut,
            ),
            auto_paste: false,
        };

        match output::output_with_strategy(
            &self.app_handle,
            text,
            output::InsertionStrategy::ClipboardCopyOnly,
            clipboard_options,
            output::windows_sendinput::WindowsSendInputOptions {
                newline_mode:
                    output::windows_sendinput::WindowsSendInputNewlineMode::from_config_value(
                        &config.windows_sendinput_newline_mode,
                    ),
            },
        )
        .await
        {
            Ok(mut outcome) => {
                outcome.insert_result = outcome.insert_result.with_warning(&warning);
                let _ = self
                    .app_handle
                    .emit("pipeline:insert_result", &outcome.insert_result);
                let _ = self.app_handle.emit("pipeline:warning", &warning);
                let _ = self.app_handle.emit("pipeline:target_app", app_name);
            }
            Err(error) => {
                tracing::error!("Failed to copy streaming recovery text to clipboard: {error}");
                let error = anyhow::anyhow!(error);
                let _ = self
                    .app_handle
                    .emit("pipeline:error", output_user_error(&error));
            }
        }
    }

    async fn output_unpolished(
        &self,
        text: &str,
        app_ctx: &RecordingContext,
        config: &storage::AppConfig,
    ) {
        if let Err(e) = self
            .output_text(
                text,
                &app_ctx.profile.app_label,
                &app_ctx.target_guard,
                config,
            )
            .await
        {
            tracing::error!("Output failed: {}", e);
            let _ = self
                .app_handle
                .emit("pipeline:error", output_user_error(&e));
        }
    }

    async fn output_text(
        &self,
        text: &str,
        app_name: &str,
        target_guard: &TargetAppGuard,
        config: &storage::AppConfig,
    ) -> Result<output::InsertResult> {
        self.set_state(PipelineState::Outputting);

        let configured_strategy =
            output::InsertionStrategy::from_config_value(&config.insertion_strategy)
                .for_target(target_guard.native_identity.as_deref());
        let accessibility_trusted = is_accessibility_trusted();
        // The user may have switched apps while speaking; go back to the one they
        // started in. Only if that fails is the text left on the clipboard instead.
        // Text that will only be copied anyway is no reason to take focus back.
        let will_type = strategy_uses_automated_input(configured_strategy) && accessibility_trusted;
        let target_restored = target_guard.is_empty() || !will_type || {
            let detector = self.context_detector.clone();
            let guard = target_guard.clone();
            tokio::task::spawn_blocking(move || detector.restore_target_application(&guard))
                .await
                .unwrap_or(false)
        };
        let target_warning = (!target_restored).then(|| crate::error::UserError {
            code: "output_target_changed".to_string(),
            details: Some(
                "The target app changed before output; the full text was copied instead."
                    .to_string(),
            ),
            retry_count: 0,
        });
        let requested_strategy = if target_warning.is_some() {
            output::InsertionStrategy::ClipboardCopyOnly
        } else {
            configured_strategy
        };
        let (strategy, accessibility_warning) =
            effective_strategy_for_accessibility(requested_strategy, accessibility_trusted);

        // Linux: check keyboard availability before attempting
        let effective_strategy = if strategy.needs_keyboard_access() {
            if let Err(reason) = output::keyboard::check_keyboard_available() {
                if reason == "wayland_unsupported" {
                    tracing::warn!(
                        "Keyboard output not supported on Wayland, falling back to clipboard"
                    );
                    let ue = crate::error::UserError {
                        code: "output_wayland_unsupported".to_string(),
                        details: None,
                        retry_count: 0,
                    };
                    let _ = self.app_handle.emit("pipeline:warning", &ue);
                    output::InsertionStrategy::ClipboardPaste
                } else {
                    tracing::warn!("xdotool not found, keyboard output may fail: {}", reason);
                    strategy
                }
            } else {
                strategy
            }
        } else {
            strategy
        };

        let clipboard_options = output::clipboard::ClipboardOutputOptions {
            restore_after_paste: config.restore_clipboard_after_paste,
            paste_shortcut: output::clipboard::PasteShortcut::from_config_value(
                &config.paste_shortcut,
            ),
            auto_paste: true,
        };

        let mut output_outcome = match output::output_with_strategy(
            &self.app_handle,
            text,
            effective_strategy,
            clipboard_options,
            output::windows_sendinput::WindowsSendInputOptions {
                newline_mode:
                    output::windows_sendinput::WindowsSendInputNewlineMode::from_config_value(
                        &config.windows_sendinput_newline_mode,
                    ),
            },
        )
        .await
        {
            Ok(outcome) => outcome,
            Err(e) => {
                self.output_trouble.store(true, Ordering::SeqCst);
                anyhow::bail!("{}", e)
            }
        };

        if let Some(user_error) = target_warning.or(accessibility_warning) {
            output_outcome.insert_result = output_outcome.insert_result.with_warning(&user_error);
            output_outcome.warning.get_or_insert(user_error);
        }

        tracing::info!(
            "Output completed with status={:?}, strategy={:?}, chars_inserted={}",
            output_outcome.insert_result.status,
            output_outcome.insert_result.strategy_used,
            output_outcome.insert_result.chars_inserted
        );
        let insert_result = output_outcome.insert_result.clone();
        // A copy is the expected result when the user chose copy-only output.
        let chose_copy_only = configured_strategy == output::InsertionStrategy::ClipboardCopyOnly;
        if insert_result.status != output::InsertStatus::Inserted && !chose_copy_only {
            self.output_trouble.store(true, Ordering::SeqCst);
        }
        if insert_result.status == output::InsertStatus::Inserted {
            crate::correction_learning::watch_after_insert(
                self.app_handle.clone(),
                text.to_string(),
            );
        }
        let _ = self
            .app_handle
            .emit("pipeline:insert_result", &insert_result);

        if let Some(user_error) = output_outcome.warning {
            tracing::info!("Output completed with warning: {}", user_error.code);
            let _ = self.app_handle.emit("pipeline:warning", &user_error);
        }

        let _ = self.app_handle.emit("pipeline:target_app", app_name);
        Ok(insert_result)
    }

    async fn pre_warm_endpoint(&self, endpoint: &str, managed_cloud: bool) {
        // The log keeps neither the URL nor the host: an Alibaba host carries the Workspace ID.
        tracing::debug!("Pre-warming an HTTP connection to a provider");
        let request = llm::client_for(endpoint, &self.shared_client).head(endpoint);
        let request = if managed_cloud {
            crate::with_desktop_client_version(request)
        } else {
            request
        };
        if let Err(error) = request
            .timeout(std::time::Duration::from_secs(5))
            .send()
            .await
        {
            tracing::debug!(
                "HTTP connection pre-warm did not complete: {}",
                error.without_url()
            );
        }
    }

    /// Pre-warm the active STT and LLM connections and the stored polish credential at startup.
    pub async fn pre_warm(&self) {
        let config = self.load_config().await;

        let stt_endpoint = match stt_pre_warm_target(&config) {
            SttPreWarm::Warm {
                endpoint,
                managed_cloud,
            } => Some((endpoint, managed_cloud)),
            SttPreWarm::NothingToWarm => None,
            SttPreWarm::Unknown => {
                tracing::debug!(
                    "Unknown STT provider '{}', skipping pre-warm",
                    config.stt_provider
                );
                None
            }
        };

        let llm_endpoint = if config.polish_enabled {
            if config.llm_provider == "cloud" {
                let base = crate::api_base_url();
                Some((format!("{}/api/proxy/llm", base), true))
            } else {
                crate::llm::protocol::chat_endpoint(&config.llm_provider, &config.llm_base_url)
                    .ok()
                    .map(|endpoint| (endpoint, false))
            }
        } else {
            None
        };

        let warm_stt = async {
            if let Some((endpoint, managed_cloud)) = stt_endpoint {
                self.pre_warm_endpoint(&endpoint, managed_cloud).await;
            }
        };
        let warm_llm = async {
            if let Some((endpoint, managed_cloud)) = llm_endpoint {
                self.pre_warm_endpoint(&endpoint, managed_cloud).await;
            }
        };
        let warm_credential = async {
            if !uses_vault_polish_key(&config) {
                return;
            }
            let started = std::time::Instant::now();
            let provider = config.llm_provider.clone();
            let read = tokio::task::spawn_blocking(move || {
                SystemCredentialVault.warm_secret("llm", &provider)
            })
            .await;
            match read {
                Ok(Ok(crate::credentials::WarmSecretResult::Warmed)) => tracing::debug!(
                    "Polish credential warm-up finished in {}ms",
                    started.elapsed().as_millis()
                ),
                Ok(Ok(crate::credentials::WarmSecretResult::Missing)) => {
                    tracing::debug!("Polish credential warm-up skipped: no stored credential")
                }
                Ok(Ok(crate::credentials::WarmSecretResult::DeferredAuthorization)) => {
                    tracing::debug!(
                        "Polish credential warm-up deferred until first authorized read"
                    )
                }
                Ok(Err(error)) => tracing::debug!("Polish credential warm-up deferred: {error}"),
                Err(error) => tracing::debug!("Polish credential warm-up failed: {error}"),
            }
        };
        tokio::join!(warm_stt, warm_llm, warm_credential);
        tracing::debug!("Provider connection pre-warm complete");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicBool, AtomicU64};

    #[test]
    fn polish_can_proceed_with_only_backup_credentials() {
        assert!(has_polish_route(true, false, true));
        assert!(!has_polish_route(true, false, false));
        assert!(!has_polish_route(false, false, true));
        assert!(has_polish_route(true, true, false));
    }

    #[test]
    fn preparing_state_serializes_for_frontend() {
        assert_eq!(
            serde_json::to_value(PipelineState::Preparing).unwrap(),
            serde_json::json!("preparing")
        );
        assert_eq!(
            PipelineState::from_u8(PipelineState::Preparing.as_u8()),
            PipelineState::Preparing
        );
    }

    #[test]
    fn ask_states_serialize_for_frontend() {
        assert_eq!(
            serde_json::to_value(PipelineState::AskRecording).unwrap(),
            serde_json::json!("ask_recording")
        );
        assert_eq!(
            serde_json::to_value(PipelineState::AskThinking).unwrap(),
            serde_json::json!("ask_thinking")
        );
        assert_eq!(
            PipelineState::from_u8(PipelineState::AskRecording.as_u8()),
            PipelineState::AskRecording
        );
    }

    #[test]
    fn output_user_error_preserves_accessibility_required() {
        let err = anyhow::anyhow!("Output failed: ACCESSIBILITY_REQUIRED");
        let user_error = output_user_error(&err);

        assert_eq!(user_error.code, "accessibility_required");
        assert_eq!(user_error.details, None);
    }

    #[test]
    fn output_user_error_keeps_non_permission_details() {
        let err = anyhow::anyhow!("Both keyboard and clipboard output failed");
        let user_error = output_user_error(&err);

        assert_eq!(user_error.code, "output_failed");
        assert_eq!(
            user_error.details.as_deref(),
            Some("Both keyboard and clipboard output failed")
        );
    }

    #[test]
    fn accessibility_fallback_copies_when_auto_requires_accessibility() {
        let (strategy, warning) =
            effective_strategy_for_accessibility(output::InsertionStrategy::Auto, false);

        assert_eq!(strategy, output::InsertionStrategy::ClipboardCopyOnly);
        assert_eq!(
            warning.as_ref().map(|warning| warning.code.as_str()),
            Some("accessibility_required")
        );
    }

    #[test]
    fn accessibility_fallback_copies_when_clipboard_paste_requires_accessibility() {
        let (strategy, warning) =
            effective_strategy_for_accessibility(output::InsertionStrategy::ClipboardPaste, false);

        assert_eq!(strategy, output::InsertionStrategy::ClipboardCopyOnly);
        assert_eq!(
            warning.as_ref().map(|warning| warning.code.as_str()),
            Some("accessibility_required")
        );
    }

    #[test]
    fn accessibility_fallback_keeps_strategy_when_accessibility_is_trusted() {
        let (strategy, warning) =
            effective_strategy_for_accessibility(output::InsertionStrategy::Keyboard, true);

        assert_eq!(strategy, output::InsertionStrategy::Keyboard);
        assert!(warning.is_none());
    }

    #[test]
    fn accessibility_fallback_keeps_copy_only_without_accessibility() {
        let (strategy, warning) = effective_strategy_for_accessibility(
            output::InsertionStrategy::ClipboardCopyOnly,
            false,
        );

        assert_eq!(strategy, output::InsertionStrategy::ClipboardCopyOnly);
        assert!(warning.is_none());
    }

    #[test]
    fn streaming_insert_strategy_defaults_to_disabled() {
        let config = storage::AppConfig::default();

        assert_eq!(
            streaming_insert_strategy_for_config(&config, None, false, true, true),
            None
        );
    }

    #[test]
    fn streaming_insert_strategy_uses_keyboard_for_auto_when_safe() {
        let mut config = storage::AppConfig {
            streaming_insert_enabled: true,
            ..storage::AppConfig::default()
        };
        config.insertion_strategy = "auto".to_string();

        assert_eq!(
            streaming_insert_strategy_for_config(&config, None, false, true, true),
            Some(output::InsertionStrategy::Keyboard)
        );
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn streaming_insert_waits_for_the_full_reply_in_wechat_auto_mode() {
        let mut config = storage::AppConfig {
            insertion_strategy: "auto".to_string(),
            streaming_insert_enabled: true,
            ..storage::AppConfig::default()
        };
        let wechat = Some("com.tencent.xinWeChat");
        assert_eq!(
            streaming_insert_strategy_for_config(&config, wechat, false, true, true),
            None
        );
        config.insertion_strategy = "keyboard".to_string();
        assert_eq!(
            streaming_insert_strategy_for_config(&config, wechat, false, true, true),
            Some(output::InsertionStrategy::Keyboard)
        );
    }

    #[test]
    fn streaming_insert_strategy_rejects_selected_text_and_clipboard_paths() {
        let mut config = storage::AppConfig {
            streaming_insert_enabled: true,
            ..storage::AppConfig::default()
        };

        assert_eq!(
            streaming_insert_strategy_for_config(&config, None, true, true, true),
            None
        );

        config.insertion_strategy = "clipboardPaste".to_string();
        assert_eq!(
            streaming_insert_strategy_for_config(&config, None, false, true, true),
            None
        );
    }

    #[test]
    fn streaming_insert_strategy_requires_accessibility_and_keyboard_availability() {
        let config = storage::AppConfig {
            streaming_insert_enabled: true,
            ..storage::AppConfig::default()
        };

        assert_eq!(
            streaming_insert_strategy_for_config(&config, None, false, false, true),
            None
        );
        assert_eq!(
            streaming_insert_strategy_for_config(&config, None, false, true, false),
            None
        );
    }

    #[test]
    fn streaming_insert_strategy_allows_windows_sendinput_without_keyboard_check() {
        let mut config = storage::AppConfig {
            streaming_insert_enabled: true,
            ..storage::AppConfig::default()
        };
        config.insertion_strategy = "windowsSendInput".to_string();

        assert_eq!(
            streaming_insert_strategy_for_config(&config, None, false, true, false),
            Some(output::InsertionStrategy::WindowsSendInput)
        );
    }

    fn streaming_report_for_test(inserted_text: &str, failed: bool) -> StreamingInsertReport {
        StreamingInsertReport {
            strategy: output::InsertionStrategy::Keyboard,
            inserted_text: inserted_text.to_string(),
            attempted_chunks: 1,
            failed,
            target_lost: false,
            error_message: failed.then(|| "streaming failed".to_string()),
        }
    }

    #[test]
    fn streaming_target_guard_blocks_process_changes() {
        let expected = TargetAppGuard {
            process_id: Some(42),
            native_identity: Some("com.example.notes".to_string()),
            ..TargetAppGuard::default()
        };
        assert!(expected.matches(&expected));
        assert!(!expected.matches(&TargetAppGuard {
            process_id: Some(99),
            native_identity: Some("com.example.browser".to_string()),
            ..TargetAppGuard::default()
        }));
    }

    #[test]
    fn streaming_recovery_copies_full_when_target_is_not_trusted() {
        let report = streaming_report_for_test("Hello", true);

        assert_eq!(
            streaming_recovery_action(&report, Some("Hello world"), true, false),
            StreamingRecoveryAction::CopyFullToClipboard {
                reason: "target app changed after partial streaming insert".to_string()
            }
        );
    }

    #[test]
    fn streaming_recovery_uses_char_safe_suffix_for_cjk_text() {
        let report = streaming_report_for_test("你好", true);

        assert_eq!(
            streaming_recovery_action(&report, Some("你好，世界"), true, true),
            StreamingRecoveryAction::InsertSuffix {
                suffix: "，世界".to_string()
            }
        );
    }

    #[test]
    fn streaming_recovery_copies_partial_when_llm_fails_after_insert() {
        let report = streaming_report_for_test("partial", true);

        assert_eq!(
            streaming_recovery_action(&report, None, false, false),
            StreamingRecoveryAction::CopyPartialToClipboard {
                reason: "LLM failed after partial streaming insert".to_string()
            }
        );
    }

    #[test]
    fn pipeline_start_options_force_translation_for_current_run_only() {
        let config = storage::AppConfig {
            translate_enabled: false,
            target_lang: "ja".to_string(),
            translation: storage::TranslationConfig {
                targets: vec!["ja".to_string()],
                active_target: "ja".to_string(),
            },
            ..storage::AppConfig::default()
        };

        let next_config = apply_pipeline_start_options(
            config.clone(),
            PipelineStartOptions {
                force_translate: true,
            },
        );

        assert!(next_config.translate_enabled);
        assert_eq!(next_config.target_lang, "ja");
        assert!(!config.translate_enabled);
    }

    #[test]
    fn switch_translation_target_updates_capture_without_restart_and_freezes_at_finalization() {
        let mut operation = TranslationOperationState::new("ja".to_string());
        let previous = operation.switch_target("fr".to_string()).unwrap();
        assert_eq!(previous, "ja");
        assert_eq!(operation.phase, TranslationOperationPhase::Capturing);
        assert_eq!(operation.finalize(), "fr");
        assert_eq!(operation.phase, TranslationOperationPhase::Finalizing);
        assert_eq!(
            operation.switch_target("de".to_string()),
            Err("translation_operation_finished")
        );
        assert_eq!(operation.target, "fr");
    }

    #[test]
    fn selected_text_output_policy_copies_non_destructive_questions() {
        let mut config = storage::AppConfig {
            stt_language: "zh-Hans".to_string(),
            ..Default::default()
        };
        let chinese = route_pipeline_voice_intent(
            crate::voice_intent::VoiceMode::Dictate,
            "这段是什么意思",
            Some("selected text"),
            &config,
        );
        assert_eq!(
            chinese.placement,
            crate::voice_intent::VoiceOutputPlacement::PopupAnswer
        );
        config.stt_language = "en".to_string();
        let english = route_pipeline_voice_intent(
            crate::voice_intent::VoiceMode::Dictate,
            "summarize this",
            Some("selected text"),
            &config,
        );
        assert_eq!(
            english.placement,
            crate::voice_intent::VoiceOutputPlacement::PopupAnswer
        );
    }

    #[test]
    fn selected_text_output_policy_replaces_for_explicit_editing() {
        let mut config = storage::AppConfig {
            stt_language: "zh-Hans".to_string(),
            ..Default::default()
        };
        let rewrite = route_pipeline_voice_intent(
            crate::voice_intent::VoiceMode::Dictate,
            "润色这段",
            Some("selected text"),
            &config,
        );
        assert_eq!(
            rewrite.placement,
            crate::voice_intent::VoiceOutputPlacement::ReplaceSelection
        );
        config.stt_language = "en".to_string();
        let translation = route_pipeline_voice_intent(
            crate::voice_intent::VoiceMode::Dictate,
            "translate this to English",
            Some("selected text"),
            &config,
        );
        assert_eq!(
            translation.placement,
            crate::voice_intent::VoiceOutputPlacement::ReplaceSelection
        );
    }

    #[test]
    fn selected_text_without_llm_polish_blocks_raw_instruction_output() {
        assert!(selected_text_command_requires_llm(Some("selected text")));
        assert!(!selected_text_command_requires_llm(None));
        assert!(!selected_text_command_requires_llm(Some(" \n\t ")));
    }

    #[test]
    fn shared_voice_router_pipeline_keeps_discussed_commands_nondestructive() {
        let config = storage::AppConfig {
            stt_language: "en".to_string(),
            ..Default::default()
        };

        let ordinary = route_pipeline_voice_intent(
            crate::voice_intent::VoiceMode::Dictate,
            "I need to draft tomorrow",
            None,
            &config,
        );
        assert_eq!(
            ordinary.kind,
            crate::voice_intent::VoiceIntentKind::DictateInsert
        );

        let selected = route_pipeline_voice_intent(
            crate::voice_intent::VoiceMode::Dictate,
            "do not rewrite this",
            Some("selected text"),
            &config,
        );
        assert_eq!(
            selected.kind,
            crate::voice_intent::VoiceIntentKind::AskSelection
        );
        assert_eq!(
            selected.placement,
            crate::voice_intent::VoiceOutputPlacement::PopupAnswer
        );
    }

    #[test]
    fn stt_task_should_not_finalize_when_abort_flag_is_set() {
        let abort_flag = AtomicBool::new(true);
        let active_session_id = AtomicU64::new(7);

        assert!(!should_finalize_stt_task(
            &abort_flag,
            &active_session_id,
            7
        ));
    }

    #[test]
    fn stt_task_should_not_finalize_when_session_is_stale() {
        let abort_flag = AtomicBool::new(false);
        let active_session_id = AtomicU64::new(8);

        assert!(!should_finalize_stt_task(
            &abort_flag,
            &active_session_id,
            7
        ));
    }

    #[test]
    fn stt_task_should_finalize_when_session_is_active_and_not_aborted() {
        let abort_flag = AtomicBool::new(false);
        let active_session_id = AtomicU64::new(7);

        assert!(should_finalize_stt_task(&abort_flag, &active_session_id, 7));
    }

    #[test]
    fn session_error_latch_returns_matching_error() {
        let latch = Mutex::new(Some((
            7,
            crate::error::UserError {
                code: "stt_quota_exceeded".to_string(),
                details: Some("quota".to_string()),
                retry_count: 0,
            },
        )));

        let err = take_matching_stt_error(&latch, 7).unwrap();
        assert_eq!(err.code, "stt_quota_exceeded");
        assert!(latch.lock().unwrap().is_none());
    }

    #[test]
    fn session_error_latch_ignores_stale_error() {
        let latch = Mutex::new(Some((
            6,
            crate::error::UserError {
                code: "stt_quota_exceeded".to_string(),
                details: Some("quota".to_string()),
                retry_count: 0,
            },
        )));

        assert!(take_matching_stt_error(&latch, 7).is_none());
        assert!(latch.lock().unwrap().is_some());
    }

    #[test]
    fn send_audio_error_is_latched_only_for_the_active_session() {
        let abort_flag = AtomicBool::new(false);
        let active_session_id = AtomicU64::new(7);
        let latch = Mutex::new(None);
        let error = crate::error::AppError::Network("socket closed".to_string());

        let user_error =
            latch_stt_task_error_if_active(&abort_flag, &active_session_id, &latch, 7, &error)
                .expect("active send failure should be surfaced");

        assert_eq!(user_error.code, "stt_timeout");
        assert_eq!(
            take_matching_stt_error(&latch, 7)
                .expect("matching error should be consumable")
                .code,
            "stt_timeout"
        );

        assert!(
            latch_stt_task_error_if_active(&abort_flag, &active_session_id, &latch, 6, &error,)
                .is_none()
        );
    }

    #[test]
    fn pause_periods_between_segments_are_dropped_before_polishing() {
        assert_eq!(
            soften_pause_periods("当我点击。 说完话之后，然后我点击。 结束。"),
            "当我点击 说完话之后，然后我点击 结束。"
        );
        assert_eq!(
            soften_pause_periods("你能明白吗？ 明白的话告诉我。"),
            "你能明白吗？ 明白的话告诉我。"
        );
        assert_eq!(soften_pause_periods("第一句。第二句。"), "第一句。第二句。");
    }

    #[test]
    fn terminal_period_is_dropped_from_clean_dictations() {
        for (text, expected) in [
            ("可以。", "可以"),
            ("好的。 ", "好的"),
            ("want to.", "want to"),
            ("a.甲乙丙丁.", "a.甲乙丙丁"),
        ] {
            assert_eq!(strip_terminal_period(text), expected, "{text:?}");
        }
    }

    #[test]
    fn other_endings_are_kept_in_clean_dictations() {
        for text in [
            "你明白吗？",
            "没问题!",
            "太好了！",
            "等一下… ",
            "等一下...",
            "版本3.",
            "U.S.",
            "e.g. ",
            "a.甲乙丙.",
            "。",
            ".",
            "好的。。",
        ] {
            assert_eq!(strip_terminal_period(text), text, "{text:?}");
        }
    }

    #[test]
    fn plain_dictation_is_only_typed_dictation_without_selection_or_translation() {
        use crate::voice_intent::{VoiceIntentKind as Kind, VoiceMode as Mode};
        let config = storage::AppConfig::default();
        let plain = is_plain_dictation;
        assert!(plain(&config, Mode::Dictate, Kind::DictateInsert, None));
        assert!(plain(
            &config,
            Mode::Dictate,
            Kind::DictateInsert,
            Some("  ")
        ));
        assert!(!plain(
            &config,
            Mode::Dictate,
            Kind::DictateInsert,
            Some("selected")
        ));
        assert!(!plain(&config, Mode::Ask, Kind::DictateInsert, None));
        assert!(!plain(
            &config,
            Mode::Translate,
            Kind::TranslateInsert,
            None
        ));
        for kind in [
            Kind::DraftInsert,
            Kind::RewriteSelection,
            Kind::TranslateInsert,
            Kind::TranslateSelection,
            Kind::AskSelection,
            Kind::OpenQuestion,
            Kind::Search,
        ] {
            assert!(!plain(&config, Mode::Dictate, kind, None), "{kind:?}");
        }
        let translating = storage::AppConfig {
            translate_enabled: true,
            ..storage::AppConfig::default()
        };
        assert!(!plain(
            &translating,
            Mode::Dictate,
            Kind::DictateInsert,
            None
        ));
    }

    #[test]
    fn polished_plain_dictation_loses_only_its_final_period() {
        for (polished, expected) in [
            ("好的，明天见。", "好的，明天见"),
            ("We will meet tomorrow.", "We will meet tomorrow"),
            ("先说结论，再说原因。 ", "先说结论，再说原因"),
            // A list: only the very end is affected.
            (
                "1. 买牛奶。\n2. 去洗衣服。\n3. 写代码。",
                "1. 买牛奶。\n2. 去洗衣服。\n3. 写代码",
            ),
            ("第一段。\n\n第二段。", "第一段。\n\n第二段"),
        ] {
            assert_eq!(polished_dictation_ending(polished, true), expected);
        }
    }

    #[test]
    fn polished_plain_dictation_keeps_other_endings() {
        for text in [
            "真的吗？",
            "太好了！",
            "等一下…",
            "等一下...",
            "版本3.",
            "U.S.",
            "1. 买牛奶\n2. 写代码",
            "好的。。",
        ] {
            assert_eq!(polished_dictation_ending(text, true), text, "{text:?}");
        }
    }

    #[test]
    fn commands_ask_and_translation_keep_the_models_final_period() {
        // plain_dictation is false for all of these; see
        // plain_dictation_is_only_typed_dictation_without_selection_or_translation.
        for text in ["好的，明天见。", "Dear Sam,\n\nSee you tomorrow."] {
            assert_eq!(polished_dictation_ending(text, false), text);
        }
    }

    struct CountingVault {
        reads: std::cell::Cell<usize>,
        secret: Result<Option<String>, &'static str>,
    }

    impl CountingVault {
        fn holding(secret: &str) -> Self {
            Self {
                reads: std::cell::Cell::new(0),
                secret: Ok(Some(secret.to_string())),
            }
        }
    }

    impl CredentialSecretReader for CountingVault {
        fn get_secret(&self, _: &str, _: &str) -> anyhow::Result<Option<String>> {
            self.reads.set(self.reads.get() + 1);
            self.secret.clone().map_err(|error| anyhow::anyhow!(error))
        }
    }

    #[test]
    fn a_clean_dictation_that_skips_polish_never_reads_the_vault() {
        let config = storage::AppConfig {
            llm_provider: "qwen".to_string(),
            ..storage::AppConfig::default()
        };
        let vault = CountingVault::holding("sk-test");
        assert_eq!(
            polish_api_key(&config, String::new(), CleanDictationGate::Clean, &vault),
            None
        );
        assert_eq!(vault.reads.get(), 0);
    }

    #[test]
    fn launch_warms_the_polish_key_only_when_it_will_be_read() {
        let config = |polish_enabled: bool, provider: &str| storage::AppConfig {
            polish_enabled,
            llm_provider: provider.to_string(),
            ..storage::AppConfig::default()
        };
        assert!(uses_vault_polish_key(&config(true, "qwen")));
        assert!(!uses_vault_polish_key(&config(false, "qwen")));
        assert!(!uses_vault_polish_key(&config(true, "cloud")));
        assert!(!uses_vault_polish_key(&config(false, "cloud")));
        assert!(!uses_vault_polish_key(&config(true, "ollama")));
        let legacy_config = storage::AppConfig {
            llm_api_key: "legacy-key".to_string(),
            ..config(true, "qwen")
        };
        assert!(!uses_vault_polish_key(&legacy_config));
    }

    #[test]
    fn polish_reads_the_vault_once_when_a_model_may_be_called() {
        let config = storage::AppConfig {
            llm_provider: "qwen".to_string(),
            ..storage::AppConfig::default()
        };
        for gate in [
            CleanDictationGate::NotChecked,
            CleanDictationGate::NeedsPolish(crate::polish_gate::PolishReason::Filler),
        ] {
            let vault = CountingVault::holding("sk-test");
            assert_eq!(
                polish_api_key(&config, String::new(), gate, &vault).as_deref(),
                Some("sk-test")
            );
            assert_eq!(vault.reads.get(), 1);
        }
        let failing = CountingVault {
            reads: std::cell::Cell::new(0),
            secret: Err("keychain locked"),
        };
        assert_eq!(
            polish_api_key(
                &config,
                String::new(),
                CleanDictationGate::NotChecked,
                &failing
            )
            .as_deref(),
            Some("")
        );
    }

    #[test]
    fn polish_off_and_cloud_need_no_vault_read() {
        let off = storage::AppConfig {
            llm_provider: "qwen".to_string(),
            polish_enabled: false,
            ..storage::AppConfig::default()
        };
        let vault = CountingVault::holding("sk-test");
        assert_eq!(
            polish_api_key(
                &off,
                "token".to_string(),
                CleanDictationGate::NotChecked,
                &vault
            )
            .as_deref(),
            Some("")
        );
        let cloud = storage::AppConfig {
            llm_provider: "cloud".to_string(),
            ..storage::AppConfig::default()
        };
        assert_eq!(
            polish_api_key(
                &cloud,
                "token".to_string(),
                CleanDictationGate::NotChecked,
                &vault
            )
            .as_deref(),
            Some("token")
        );
        assert_eq!(vault.reads.get(), 0);
    }

    fn pre_warm_for(provider: &str, edit: impl FnOnce(&mut storage::AppConfig)) -> SttPreWarm {
        let mut config = storage::AppConfig {
            stt_provider: provider.to_string(),
            ..storage::AppConfig::default()
        };
        edit(&mut config);
        stt_pre_warm_target(&config)
    }

    fn warm_endpoint(provider: &str, edit: impl FnOnce(&mut storage::AppConfig)) -> String {
        match pre_warm_for(provider, edit) {
            SttPreWarm::Warm {
                endpoint,
                managed_cloud: false,
            } => endpoint,
            other => panic!("{provider}: expected a plain warm-up, got {other:?}"),
        }
    }

    #[test]
    fn alibaba_realtime_is_warmed_at_the_host_of_the_configured_region() {
        let china = warm_endpoint("aliyun-qwen3-asr", |config| {
            config.stt_aliyun_qwen_region = "china-mainland".to_string();
        });
        assert!(
            china.starts_with("https://dashscope.aliyuncs.com/"),
            "{china}"
        );
        let international = warm_endpoint("aliyun-qwen3-asr", |config| {
            config.stt_aliyun_qwen_region = "international".to_string();
        });
        assert!(
            international.starts_with("https://dashscope-intl.aliyuncs.com/"),
            "{international}"
        );
    }

    #[test]
    fn qwen_audio_is_warmed_at_the_workspace_host() {
        assert_eq!(
            warm_endpoint("aliyun-qwen-audio", |config| {
                config.stt_aliyun_qwen_region = "china-mainland".to_string();
                config.stt_aliyun_workspace_id = " ws-demo1 ".to_string();
            }),
            "https://ws-demo1.cn-beijing.maas.aliyuncs.com/api-ws/v1/inference"
        );
        assert_eq!(
            warm_endpoint("aliyun-qwen-audio", |config| {
                config.stt_aliyun_qwen_region = "international".to_string();
                config.stt_aliyun_workspace_id = "ws-demo1".to_string();
            }),
            "https://ws-demo1.ap-southeast-1.maas.aliyuncs.com/api-ws/v1/inference"
        );
        // Without a Workspace ID there is no host to warm; that is not an unknown provider.
        assert_eq!(
            pre_warm_for("aliyun-qwen-audio", |config| {
                config.stt_aliyun_workspace_id.clear();
            }),
            SttPreWarm::NothingToWarm
        );
    }

    #[test]
    fn local_and_on_device_recognition_have_nothing_to_warm() {
        for provider in ["local-sensevoice", "apple-speech"] {
            assert_eq!(
                pre_warm_for(provider, |_| {}),
                SttPreWarm::NothingToWarm,
                "{provider}"
            );
        }
        assert_eq!(
            pre_warm_for("custom-whisper", |config| {
                config.stt_custom_base_url = "not a url".to_string();
            }),
            SttPreWarm::NothingToWarm
        );
    }

    #[test]
    fn every_stt_provider_in_the_settings_list_is_known_to_pre_warm() {
        for provider in [
            "cloud",
            "deepgram",
            "assemblyai",
            "aliyun-qwen3-asr",
            "aliyun-qwen-audio",
            "volcengine-doubao",
            "glm-asr",
            "openai-whisper",
            "groq-whisper",
            "siliconflow",
            "apple-speech",
            "local-sensevoice",
            "custom-whisper",
        ] {
            assert_ne!(
                pre_warm_for(provider, |config| {
                    config.stt_aliyun_workspace_id = "ws-demo1".to_string();
                    config.stt_custom_base_url = "http://localhost:8000/v1".to_string();
                }),
                SttPreWarm::Unknown,
                "{provider}"
            );
        }
        assert_eq!(
            pre_warm_for("no-such-provider", |_| {}),
            SttPreWarm::Unknown
        );
    }

    #[test]
    fn websocket_urls_are_warmed_over_https() {
        assert_eq!(
            https_for_websocket("wss://host.example/api-ws/v1/inference"),
            "https://host.example/api-ws/v1/inference"
        );
        assert_eq!(
            https_for_websocket("https://host.example/x"),
            "https://host.example/x"
        );
    }

    #[test]
    fn the_clean_gate_runs_only_for_plain_dictation_with_polish_on() {
        use crate::app_detector::types::ContextFamily;
        let words: Vec<String> = Vec::new();
        let terms = crate::term_matcher::TermMatcher::new(&words, []);
        let gate = |config: &storage::AppConfig, plain: bool, text: &str| {
            clean_dictation_gate(config, ContextFamily::General, plain, text, &terms, &[])
        };
        let config = storage::AppConfig::default();
        assert!(config.polish_enabled && config.skip_polish_when_clean);
        assert_eq!(
            gate(&config, true, "好的，明天见。"),
            CleanDictationGate::Clean
        );
        assert_eq!(
            gate(&config, true, "嗯，那个明天开会"),
            CleanDictationGate::NeedsPolish(crate::polish_gate::PolishReason::Filler)
        );
        // Not plain dictation (Ask, a selection, translation): never skipped.
        assert_eq!(
            gate(&config, false, "好的，明天见。"),
            CleanDictationGate::NotChecked
        );
        let polish_off = storage::AppConfig {
            polish_enabled: false,
            ..storage::AppConfig::default()
        };
        assert_eq!(
            gate(&polish_off, true, "好的，明天见。"),
            CleanDictationGate::NotChecked
        );
        let setting_off = storage::AppConfig {
            skip_polish_when_clean: false,
            ..storage::AppConfig::default()
        };
        assert_eq!(
            gate(&setting_off, true, "好的，明天见。"),
            CleanDictationGate::NotChecked
        );
    }

    #[test]
    fn clean_dictations_skip_polish_only_without_extra_instructions() {
        use crate::app_detector::types::ContextFamily;
        let config = storage::AppConfig::default();
        assert!(clean_dictation_may_skip_polish(
            &config,
            ContextFamily::WorkChat
        ));
        assert!(!clean_dictation_may_skip_polish(
            &config,
            ContextFamily::Email
        ));
        let no_adaptation = storage::AppConfig {
            context_adaptation_enabled: false,
            ..storage::AppConfig::default()
        };
        assert!(clean_dictation_may_skip_polish(
            &no_adaptation,
            ContextFamily::Email
        ));
        for config in [
            storage::AppConfig {
                polish_style: "professional".to_string(),
                ..storage::AppConfig::default()
            },
            storage::AppConfig {
                translate_enabled: true,
                ..storage::AppConfig::default()
            },
            storage::AppConfig {
                polish_custom_prompt: "Always use English".to_string(),
                ..storage::AppConfig::default()
            },
            storage::AppConfig {
                polish_chinese_script: "simplified".to_string(),
                ..storage::AppConfig::default()
            },
        ] {
            assert!(!clean_dictation_may_skip_polish(
                &config,
                ContextFamily::General
            ));
        }
    }

    #[test]
    fn rescue_text_falls_back_to_the_raw_transcript() {
        assert_eq!(rescue_text("polished", "raw", false), Some("polished"));
        assert_eq!(rescue_text("", "raw", false), Some("raw"));
        assert_eq!(rescue_text("  \n", "raw", false), Some("raw"));
        assert_eq!(rescue_text("", "make this formal", true), None);
        assert_eq!(
            rescue_text("formal text", "make this formal", true),
            Some("formal text")
        );
    }

    #[test]
    fn no_speech_user_error_has_localizable_code() {
        let err = no_speech_user_error();
        assert_eq!(err.code, "stt_no_speech_detected");
        assert_eq!(err.retry_count, 0);
    }

    #[test]
    fn llm_polish_user_error_keeps_quota_code() {
        let err = llm_polish_user_error(&crate::error::AppError::LlmQuota(
            "quota exceeded".to_string(),
        ));
        assert_eq!(err.code, "llm_quota_exceeded");
        assert_eq!(err.details.as_deref(), Some("quota exceeded"));
    }

    #[test]
    fn llm_polish_user_error_uses_localizable_fallback_code() {
        let err = llm_polish_user_error(&crate::error::AppError::Auth(
            "Cloud LLM access denied".to_string(),
        ));
        assert_eq!(err.code, "llm_failed");
        assert_eq!(
            err.details.as_deref(),
            Some("Auth error: Cloud LLM access denied")
        );
    }

    #[test]
    fn active_scene_history_diagnostics_record_scene_metadata() {
        let scene = storage::ActiveScene {
            id: "builtin_meeting_notes".to_string(),
            source: "builtin".to_string(),
            name: "Meeting Notes".to_string(),
            prompt_template: format!("{}{}", "x".repeat(4_000), "overflow"),
        };

        let diagnostics = active_scene_history_diagnostics(Some(&scene));

        assert_eq!(diagnostics.id.as_deref(), Some("builtin_meeting_notes"));
        assert_eq!(diagnostics.source.as_deref(), Some("builtin"));
        assert_eq!(diagnostics.name.as_deref(), Some("Meeting Notes"));
        assert_eq!(diagnostics.prompt_chars, Some(4_000));
        assert!(diagnostics.prompt_truncated);
    }

    #[test]
    fn active_scene_history_diagnostics_are_empty_without_scene() {
        let diagnostics = active_scene_history_diagnostics(None);

        assert_eq!(diagnostics.id, None);
        assert_eq!(diagnostics.source, None);
        assert_eq!(diagnostics.name, None);
        assert_eq!(diagnostics.prompt_chars, None);
        assert!(!diagnostics.prompt_truncated);
    }

    #[test]
    fn history_provider_kind_uses_only_provider_classification() {
        let mut config = storage::AppConfig {
            polish_enabled: true,
            llm_provider: "cloud".to_string(),
            ..Default::default()
        };
        assert_eq!(
            history_provider_kind(&config),
            storage::HistoryProviderKind::ManagedCloud
        );

        config.llm_provider = "openrouter".to_string();
        assert_eq!(
            history_provider_kind(&config),
            storage::HistoryProviderKind::Byok
        );

        config.llm_provider = "ollama".to_string();
        assert_eq!(
            history_provider_kind(&config),
            storage::HistoryProviderKind::Local
        );
    }

    struct FakeReplayStt {
        received_bytes: usize,
        events: std::collections::VecDeque<
            std::result::Result<Option<TranscriptEvent>, crate::error::AppError>,
        >,
        disconnect_result: Option<std::result::Result<Option<String>, crate::error::AppError>>,
    }

    #[async_trait::async_trait]
    impl stt::SttProvider for FakeReplayStt {
        async fn connect(
            &mut self,
            _config: &SttConfig,
        ) -> std::result::Result<(), crate::error::AppError> {
            Ok(())
        }

        async fn send_audio(
            &mut self,
            chunk: &[u8],
        ) -> std::result::Result<(), crate::error::AppError> {
            self.received_bytes += chunk.len();
            Ok(())
        }

        async fn recv_transcript(
            &mut self,
        ) -> std::result::Result<Option<TranscriptEvent>, crate::error::AppError> {
            if let Some(event) = self.events.pop_front() {
                event
            } else {
                std::future::pending().await
            }
        }

        async fn disconnect(
            &mut self,
        ) -> std::result::Result<Option<String>, crate::error::AppError> {
            self.disconnect_result.take().unwrap_or(Ok(None))
        }

        fn name(&self) -> &str {
            "fake-replay-stt"
        }
    }

    #[tokio::test]
    async fn transcribe_pcm_with_provider_replays_batch_and_streaming_audio() {
        let pcm = vec![0x22u8; 6400];
        let cfg = local_fallback_stt_config("/tmp/model".into(), "qwen3", &["Penfall".into()]);

        let mut batch = FakeReplayStt {
            received_bytes: 0,
            events: std::collections::VecDeque::new(),
            disconnect_result: Some(Ok(Some("本地识别结果".to_string()))),
        };
        let text = transcribe_pcm_with_provider(&mut batch, &cfg, &pcm, std::time::Duration::ZERO)
            .await
            .unwrap();
        assert_eq!(batch.received_bytes, 6400);
        assert_eq!(text, "本地识别结果");

        let mut streaming = FakeReplayStt {
            received_bytes: 0,
            events: std::collections::VecDeque::from([
                Ok(Some(TranscriptEvent::Partial {
                    text: "半句".to_string(),
                })),
                Ok(Some(TranscriptEvent::Final {
                    text: "第一句".to_string(),
                    confidence: 1.0,
                })),
            ]),
            disconnect_result: Some(Ok(Some("第二句".to_string()))),
        };
        let streamed_text = transcribe_pcm_with_provider(
            &mut streaming,
            &cfg,
            &pcm,
            std::time::Duration::from_millis(2),
        )
        .await
        .unwrap();
        assert_eq!(streaming.received_bytes, 6400);
        assert_eq!(streamed_text, "第一句 第二句");
    }

    #[tokio::test]
    async fn transcribe_pcm_with_provider_surfaces_stream_errors() {
        let pcm = vec![0x22u8; 3200];
        let cfg = local_fallback_stt_config("/tmp/model".into(), "qwen3", &[]);
        let mut failing = FakeReplayStt {
            received_bytes: 0,
            events: std::collections::VecDeque::from([Ok(Some(TranscriptEvent::Error {
                message: "upstream disconnected".to_string(),
            }))]),
            disconnect_result: None,
        };
        let err = transcribe_pcm_with_provider(
            &mut failing,
            &cfg,
            &pcm,
            std::time::Duration::from_millis(2),
        )
        .await
        .unwrap_err();
        assert!(err.to_string().contains("upstream disconnected"));
    }

    #[test]
    fn streaming_provider_classification_matches_realtime_vs_batch() {
        assert!(is_streaming_stt_provider(
            stt::aliyun_qwen_audio::ALIYUN_QWEN_AUDIO_PROVIDER
        ));
        assert!(is_streaming_stt_provider(
            stt::aliyun_qwen3_asr::ALIYUN_QWEN3_ASR_PROVIDER
        ));
        assert!(!is_streaming_stt_provider(
            stt::config::LOCAL_SENSEVOICE_PROVIDER
        ));
        assert!(!is_streaming_stt_provider("openai"));
    }
}
