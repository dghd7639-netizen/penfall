//! Alibaba Cloud Model Studio hot word list (`speech-biasing`) management for Fun-ASR and
//! Paraformer realtime models.
//!
//! Unlike Qwen-Audio 3.x (which accepts instant hot words in `run-task`), Fun-ASR and Paraformer
//! require a vocabulary created ahead of time over HTTP and passed as `parameters.vocabulary_id`.
//! We keep at most one list per `(region, workspace, target_model)` in the user's account, cache
//! its ID and word hash in `aliyun-vocabulary.json`, and sync in the background so starting
//! dictation never waits on HTTP.

use std::{
    collections::BTreeMap,
    path::Path,
    sync::{Arc, Mutex},
    time::Instant,
};

use chrono::SecondsFormat;
use serde::{Deserialize, Serialize};
use tauri::Manager;

use crate::{
    credentials::{resolve_stt_config_secret, SystemCredentialVault},
    error::AppError,
    storage,
    term_matcher::DictionaryTerm,
};

use super::aliyun_qwen_audio::{parse_region_workspace, ALIYUN_QWEN_AUDIO_PROVIDER};

pub const CACHE_FILE_NAME: &str = "aliyun-vocabulary.json";
const CUSTOMIZATION_MODEL: &str = "speech-biasing";
const VOCABULARY_PREFIX: &str = "penfall";
const VOCABULARY_WEIGHT: u32 = 4;
const MAX_VOCABULARY_WORDS: usize = 500;
const MAX_NON_ASCII_WORD_CHARS: usize = 15;
const MAX_ASCII_WORD_PARTS: usize = 7;
const LIST_PAGE_SIZE: u32 = 50;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct VocabularyWord {
    pub text: String,
    pub weight: u32,
    pub lang: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct CachedVocabulary {
    pub vocabulary_id: String,
    pub words_hash: String,
    pub synced_at: String,
}

type VocabularyCache = BTreeMap<String, CachedVocabulary>;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SyncOutcome {
    Unchanged,
    Updated,
    Created,
    Reused,
}

impl SyncOutcome {
    fn as_str(self) -> &'static str {
        match self {
            Self::Unchanged => "unchanged",
            Self::Updated => "updated",
            Self::Created => "created",
            Self::Reused => "reused",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct ApiFailure {
    status: Option<u16>,
}

impl ApiFailure {
    // The API does not consistently identify a missing list by error code. Keep the ID on
    // transport failures, timeouts, auth/rate limits and server errors so the next sync retries.
    fn can_replace_cached_list(&self) -> bool {
        matches!(self.status, Some(status @ 400..=499) if !matches!(status, 401 | 403 | 408 | 429))
    }

    /// Failures that say nothing about the list itself; the sync stops and retries later.
    fn is_temporary(&self) -> bool {
        match self.status {
            None => true,
            Some(status) => matches!(status, 401 | 403 | 408 | 429) || status >= 500,
        }
    }
}

/// True for Alibaba realtime models that take a pre-created `vocabulary_id` in `run-task`.
pub fn uses_vocabulary_list(model: Option<&str>) -> bool {
    model.map(str::trim).is_some_and(|m| {
        m.starts_with("fun-asr-realtime") || m.starts_with("paraformer-realtime-v")
    })
}

/// True when the configured STT provider and model use an Alibaba hot word list.
pub fn should_sync_config(config: &storage::AppConfig) -> bool {
    config.stt_provider == ALIYUN_QWEN_AUDIO_PROVIDER
        && uses_vocabulary_list(
            config
                .stt_models
                .get(ALIYUN_QWEN_AUDIO_PROVIDER)
                .map(String::as_str),
        )
}

/// Builds the HTTP customization endpoint from a [`super::aliyun_qwen_audio::region_setting`] value.
pub fn customization_url(region_setting: Option<&str>) -> Result<String, AppError> {
    let (_, region_host, workspace) = parse_region_workspace(region_setting)?;
    Ok(format!(
        "https://{workspace}.{region_host}.maas.aliyuncs.com/api/v1/services/audio/asr/customization"
    ))
}

fn cache_key(region_setting: Option<&str>, target_model: &str) -> Result<String, AppError> {
    let (region, _, workspace) = parse_region_workspace(region_setting)?;
    Ok(format!("{region}/{workspace}/{}", target_model.trim()))
}

fn build_word(raw: &str) -> Option<VocabularyWord> {
    let text = raw.trim();
    if text.is_empty() {
        return None;
    }
    let lang = if text.is_ascii() {
        if text.split_whitespace().count() > MAX_ASCII_WORD_PARTS {
            return None;
        }
        "en"
    } else {
        if text.chars().count() > MAX_NON_ASCII_WORD_CHARS {
            return None;
        }
        "zh"
    };
    Some(VocabularyWord {
        text: text.to_string(),
        weight: VOCABULARY_WEIGHT,
        lang: lang.to_string(),
    })
}

/// Builds the Alibaba vocabulary payload from dictionary terms, skipping words that exceed
/// Alibaba's per-word or per-list limits.
pub fn build_vocabulary<T: DictionaryTerm>(terms: &[T]) -> Vec<VocabularyWord> {
    terms
        .iter()
        .filter_map(|entry| build_word(entry.word()))
        .take(MAX_VOCABULARY_WORDS)
        .collect()
}

/// Deterministic 64-bit FNV-1a hash of the filtered vocabulary entries so the cache file
/// never stores the user's custom terms in plaintext.
fn hash_vocabulary(words: &[VocabularyWord]) -> String {
    let mut hash: u64 = 0xcbf29ce484222325;
    for word in words {
        for byte in word.text.as_bytes() {
            hash ^= u64::from(*byte);
            hash = hash.wrapping_mul(0x100000001b3);
        }
        hash ^= 0xff;
        hash = hash.wrapping_mul(0x100000001b3);
        for byte in word.lang.as_bytes() {
            hash ^= u64::from(*byte);
            hash = hash.wrapping_mul(0x100000001b3);
        }
        hash ^= 0xfe;
        hash = hash.wrapping_mul(0x100000001b3);
    }
    format!("{hash:016x}")
}

fn now_timestamp() -> String {
    chrono::Utc::now().to_rfc3339_opts(SecondsFormat::Secs, true)
}

fn load_cache(cache_path: &Path) -> VocabularyCache {
    let Ok(bytes) = std::fs::read(cache_path) else {
        return VocabularyCache::new();
    };
    serde_json::from_slice(&bytes).unwrap_or_default()
}

fn save_cache(cache_path: &Path, cache: &VocabularyCache) -> std::io::Result<()> {
    if let Some(parent) = cache_path.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent)?;
        }
    }
    let tmp_path = cache_path.with_extension("json.tmp");
    let bytes = serde_json::to_vec_pretty(cache)
        .map_err(|error| std::io::Error::new(std::io::ErrorKind::InvalidData, error))?;
    std::fs::write(&tmp_path, bytes)?;
    std::fs::rename(&tmp_path, cache_path)
}

/// Removes a rejected entry only if an in-flight sync has not already replaced it.
fn remove_rejected_cache_entries(
    cache_path: &Path,
    rejected: &BTreeMap<String, String>,
) -> std::io::Result<()> {
    let mut cache = load_cache(cache_path);
    let original_len = cache.len();
    cache.retain(|key, entry| rejected.get(key) != Some(&entry.vocabulary_id));
    if cache.len() != original_len {
        save_cache(cache_path, &cache)?;
    }
    Ok(())
}

/// Cheap synchronous lookup for the recording path.
pub fn cached_vocabulary_id(
    cache_path: &Path,
    region_setting: Option<&str>,
    target_model: Option<&str>,
) -> Option<String> {
    let target_model = target_model?.trim();
    if !uses_vocabulary_list(Some(target_model)) {
        return None;
    }
    let key = cache_key(region_setting, target_model).ok()?;
    load_cache(cache_path)
        .remove(&key)
        .map(|entry| entry.vocabulary_id)
        .filter(|id| !id.is_empty())
}

/// Looks up the cached `vocabulary_id` for the active app configuration, if it uses one.
pub fn cached_vocabulary_id_for_config(
    app: &tauri::AppHandle,
    config: &storage::AppConfig,
) -> Option<String> {
    if !should_sync_config(config) {
        return None;
    }
    let model = config
        .stt_models
        .get(ALIYUN_QWEN_AUDIO_PROVIDER)
        .map(String::as_str);
    let region_setting = super::provider_region_setting(config);
    let data_dir = app.path().app_data_dir().ok()?;
    let model = model?;
    let key = cache_key(region_setting.as_deref(), model).ok()?;
    let coordinator = app.try_state::<AliyunVocabularySync>();
    let flags = coordinator
        .as_ref()
        .map(|state| state.flags.lock().unwrap_or_else(|e| e.into_inner()));
    let id = cached_vocabulary_id(
        &data_dir.join(CACHE_FILE_NAME),
        region_setting.as_deref(),
        Some(model),
    )?;
    flags
        .is_none_or(|flags| flags.rejected.get(&key) != Some(&id))
        .then_some(id)
}

async fn post_action(
    client: &reqwest::Client,
    url: &str,
    api_key: &str,
    input: serde_json::Value,
) -> Result<(u16, serde_json::Value), ApiFailure> {
    let body = serde_json::json!({
        "model": CUSTOMIZATION_MODEL,
        "input": input,
    });
    let response = client
        .post(url)
        .bearer_auth(api_key.trim())
        .json(&body)
        .send()
        .await
        .map_err(|error| ApiFailure {
            status: error.status().map(|s| s.as_u16()),
        })?;
    let status = response.status();
    let status_code = status.as_u16();
    let text = response.text().await.unwrap_or_default();
    let value: Option<serde_json::Value> = serde_json::from_str(&text).ok();
    let has_error_code = value
        .as_ref()
        .and_then(|v| {
            v.get("code")
                .and_then(serde_json::Value::as_str)
                .or_else(|| {
                    v.pointer("/header/error_code")
                        .and_then(serde_json::Value::as_str)
                })
        })
        .is_some_and(|code| !code.is_empty());
    if !status.is_success() || has_error_code {
        return Err(ApiFailure {
            status: Some(status_code),
        });
    }
    value.map(|parsed| (status_code, parsed)).ok_or(ApiFailure {
        status: Some(status_code),
    })
}

async fn create_vocabulary(
    client: &reqwest::Client,
    url: &str,
    api_key: &str,
    target_model: &str,
    vocabulary: &[VocabularyWord],
) -> Result<String, ApiFailure> {
    let (status_code, value) = post_action(
        client,
        url,
        api_key,
        serde_json::json!({
            "action": "create_vocabulary",
            "target_model": target_model,
            "prefix": VOCABULARY_PREFIX,
            "vocabulary": vocabulary,
        }),
    )
    .await?;
    value
        .pointer("/output/vocabulary_id")
        .and_then(serde_json::Value::as_str)
        .filter(|id| !id.is_empty())
        .map(str::to_string)
        .ok_or(ApiFailure {
            status: Some(status_code),
        })
}

// Alibaba notes that updates to a vocabulary less than 5 minutes apart may not take effect right
// away; we send updates immediately without waiting.
async fn update_vocabulary(
    client: &reqwest::Client,
    url: &str,
    api_key: &str,
    vocabulary_id: &str,
    vocabulary: &[VocabularyWord],
) -> Result<(), ApiFailure> {
    let (status_code, value) = post_action(
        client,
        url,
        api_key,
        serde_json::json!({
            "action": "update_vocabulary",
            "vocabulary_id": vocabulary_id,
            "vocabulary": vocabulary,
        }),
    )
    .await?;
    if value
        .get("output")
        .is_some_and(serde_json::Value::is_object)
    {
        Ok(())
    } else {
        Err(ApiFailure {
            status: Some(status_code),
        })
    }
}

#[derive(Debug, Deserialize)]
struct VocabularySummary {
    vocabulary_id: String,
    #[serde(default)]
    status: Option<String>,
}

async fn list_vocabulary(
    client: &reqwest::Client,
    url: &str,
    api_key: &str,
) -> Result<Vec<VocabularySummary>, ApiFailure> {
    let (status_code, value) = post_action(
        client,
        url,
        api_key,
        serde_json::json!({
            "action": "list_vocabulary",
            "prefix": VOCABULARY_PREFIX,
            "page_index": 0,
            "page_size": LIST_PAGE_SIZE,
        }),
    )
    .await?;
    let list = value.pointer("/output/vocabulary_list").ok_or(ApiFailure {
        status: Some(status_code),
    })?;
    serde_json::from_value(list.clone()).map_err(|_| ApiFailure {
        status: Some(status_code),
    })
}

#[derive(Debug, Deserialize)]
struct QueriedVocabulary {
    status: String,
    target_model: String,
}

async fn query_vocabulary(
    client: &reqwest::Client,
    url: &str,
    api_key: &str,
    vocabulary_id: &str,
) -> Result<QueriedVocabulary, ApiFailure> {
    let (status_code, value) = post_action(
        client,
        url,
        api_key,
        serde_json::json!({
            "action": "query_vocabulary",
            "vocabulary_id": vocabulary_id,
        }),
    )
    .await?;
    let output = value.get("output").ok_or(ApiFailure {
        status: Some(status_code),
    })?;
    let queried: QueriedVocabulary =
        serde_json::from_value(output.clone()).map_err(|_| ApiFailure {
            status: Some(status_code),
        })?;
    if queried.status.is_empty() || queried.target_model.is_empty() {
        return Err(ApiFailure {
            status: Some(status_code),
        });
    }
    Ok(queried)
}

async fn reuse_or_create(
    client: &reqwest::Client,
    url: &str,
    api_key: &str,
    target_model: &str,
    words: &[VocabularyWord],
    skip_id: Option<&str>,
) -> Result<(String, SyncOutcome), ApiFailure> {
    let listed = list_vocabulary(client, url, api_key).await?;
    for item in listed {
        if item.vocabulary_id.is_empty()
            || Some(item.vocabulary_id.as_str()) == skip_id
            || item.status.as_deref() == Some("UNDEPLOYED")
        {
            continue;
        }
        // A list that cannot be read is skipped, but a temporary failure stops the sync:
        // creating our own list then would leave a duplicate once the service recovers.
        let queried = match query_vocabulary(client, url, api_key, &item.vocabulary_id).await {
            Ok(queried) => queried,
            Err(failure) if failure.is_temporary() => return Err(failure),
            Err(_) => continue,
        };
        if queried.status == "OK" && queried.target_model == target_model {
            update_vocabulary(client, url, api_key, &item.vocabulary_id, words).await?;
            return Ok((item.vocabulary_id, SyncOutcome::Reused));
        }
    }
    let created_id = create_vocabulary(client, url, api_key, target_model, words).await?;
    Ok((created_id, SyncOutcome::Created))
}

fn log_success(target_model: &str, outcome: SyncOutcome, words: usize, started: Instant) {
    tracing::info!(
        model = target_model,
        outcome = outcome.as_str(),
        words,
        elapsed_ms = started.elapsed().as_millis() as u64,
        "Aliyun hot word list sync complete"
    );
}

fn log_failure(target_model: &str, words: usize, started: Instant, failure: &ApiFailure) {
    tracing::warn!(
        model = target_model,
        outcome = "failed",
        words,
        elapsed_ms = started.elapsed().as_millis() as u64,
        status = failure.status,
        "Aliyun hot word list sync failed"
    );
}

/// Synchronizes the user's dictionary terms with the Alibaba Cloud hot word list for
/// `(region_setting, target_model)` and updates `cache_path` atomically.
pub async fn sync<T: DictionaryTerm>(
    cache_path: &Path,
    client: &reqwest::Client,
    api_key: &str,
    region_setting: Option<&str>,
    target_model: &str,
    terms: &[T],
    rejected_id: Option<&str>,
) -> Option<String> {
    sync_with_url(
        cache_path,
        client,
        None,
        api_key,
        region_setting,
        target_model,
        terms,
        rejected_id,
    )
    .await
}

#[allow(clippy::too_many_arguments)]
async fn sync_with_url<T: DictionaryTerm>(
    cache_path: &Path,
    client: &reqwest::Client,
    url_override: Option<&str>,
    api_key: &str,
    region_setting: Option<&str>,
    target_model: &str,
    terms: &[T],
    // The ID the recognizer just refused; the service may still list it as usable.
    rejected_id: Option<&str>,
) -> Option<String> {
    let target_model = target_model.trim();
    if !uses_vocabulary_list(Some(target_model)) || api_key.trim().is_empty() {
        return None;
    }
    if crate::commands::stt::validate_aliyun_model_region(Some(target_model), region_setting)
        .is_err()
    {
        return None;
    }
    let default_url = customization_url(region_setting).ok()?;
    let url = url_override.unwrap_or(&default_url);
    let key = cache_key(region_setting, target_model).ok()?;

    let started = Instant::now();
    let words = build_vocabulary(terms);
    let word_count = words.len();
    let mut cache = load_cache(cache_path);

    if words.is_empty() {
        if cache.remove(&key).is_some() && save_cache(cache_path, &cache).is_err() {
            log_failure(target_model, 0, started, &ApiFailure { status: None });
            return None;
        }
        log_success(target_model, SyncOutcome::Unchanged, 0, started);
        return None;
    }

    let words_hash = hash_vocabulary(&words);
    let cached_id = match cache.get(&key) {
        Some(entry) if entry.words_hash == words_hash && !entry.vocabulary_id.is_empty() => {
            log_success(target_model, SyncOutcome::Unchanged, word_count, started);
            return Some(entry.vocabulary_id.clone());
        }
        Some(entry) if !entry.vocabulary_id.is_empty() => Some(entry.vocabulary_id.clone()),
        _ => None,
    };

    let result = if let Some(ref existing_id) = cached_id {
        match update_vocabulary(client, url, api_key, existing_id, &words).await {
            Ok(()) => Ok((existing_id.clone(), SyncOutcome::Updated)),
            Err(failure) if failure.can_replace_cached_list() => {
                reuse_or_create(
                    client,
                    url,
                    api_key,
                    target_model,
                    &words,
                    Some(existing_id.as_str()),
                )
                .await
            }
            Err(failure) => Err(failure),
        }
    } else {
        reuse_or_create(client, url, api_key, target_model, &words, rejected_id).await
    };

    match result {
        Ok((vocabulary_id, outcome)) => {
            cache.insert(
                key,
                CachedVocabulary {
                    vocabulary_id: vocabulary_id.clone(),
                    words_hash,
                    synced_at: now_timestamp(),
                },
            );
            if save_cache(cache_path, &cache).is_err() {
                log_failure(
                    target_model,
                    word_count,
                    started,
                    &ApiFailure { status: None },
                );
                return None;
            }
            log_success(target_model, outcome, word_count, started);
            Some(vocabulary_id)
        }
        Err(failure) => {
            log_failure(target_model, word_count, started, &failure);
            None
        }
    }
}

#[derive(Default)]
struct CoalesceFlags {
    in_flight: bool,
    pending: bool,
    rejected: BTreeMap<String, String>,
}

/// Coalesces background vocabulary sync triggers so at most one sync runs at a time, and any
/// trigger arriving while a sync is in flight causes exactly one follow-up pass.
#[derive(Clone, Default)]
pub struct AliyunVocabularySync {
    flags: Arc<Mutex<CoalesceFlags>>,
}

impl AliyunVocabularySync {
    /// Schedules `job` with single-flight coalescing. Returns `true` if a new background loop was
    /// started, or `false` if an in-flight loop was marked to run once more.
    pub fn schedule<F, Fut>(&self, mut job: F) -> bool
    where
        F: FnMut() -> Fut + Send + 'static,
        Fut: std::future::Future<Output = ()> + Send + 'static,
    {
        {
            let mut flags = self.flags.lock().unwrap_or_else(|e| e.into_inner());
            if flags.in_flight {
                flags.pending = true;
                return false;
            }
            flags.in_flight = true;
        }
        let state = self.flags.clone();
        tauri::async_runtime::spawn(async move {
            loop {
                job().await;
                let mut flags = state.lock().unwrap_or_else(|e| e.into_inner());
                if flags.pending {
                    flags.pending = false;
                } else {
                    flags.in_flight = false;
                    break;
                }
            }
        });
        true
    }
}

async fn sync_current_app_state(app: tauri::AppHandle) {
    let Ok(data_dir) = app.path().app_data_dir() else {
        return;
    };
    let cache_path = data_dir.join(CACHE_FILE_NAME);
    // Process invalidations before taking the next sync snapshot, even if settings changed.
    let rejected = {
        let coordinator = app.state::<AliyunVocabularySync>();
        let mut flags = coordinator.flags.lock().unwrap_or_else(|e| e.into_inner());
        if !flags.rejected.is_empty() {
            if remove_rejected_cache_entries(&cache_path, &flags.rejected).is_err() {
                tracing::warn!("Failed to invalidate Aliyun hot word cache");
                return;
            }
            std::mem::take(&mut flags.rejected)
        } else {
            BTreeMap::new()
        }
    };
    let Ok(config) = app.state::<storage::ConfigManager>().load().await else {
        return;
    };
    if !should_sync_config(&config) {
        return;
    }
    let Some(target_model) = config.stt_models.get(ALIYUN_QWEN_AUDIO_PROVIDER).cloned() else {
        return;
    };
    let region_setting = super::provider_region_setting(&config);
    if crate::commands::stt::validate_aliyun_model_region(
        Some(&target_model),
        region_setting.as_deref(),
    )
    .is_err()
    {
        return;
    }
    if parse_region_workspace(region_setting.as_deref()).is_err() {
        return;
    }
    let Ok(api_key) = resolve_stt_config_secret(&config, &SystemCredentialVault) else {
        return;
    };
    if api_key.trim().is_empty() {
        return;
    }
    let rejected_id = cache_key(region_setting.as_deref(), &target_model)
        .ok()
        .and_then(|key| rejected.get(&key).cloned());
    let terms = app.state::<storage::DictionaryStore>().entries().await;
    let client = app.state::<reqwest::Client>().inner().clone();
    let _ = sync(
        &cache_path,
        &client,
        &api_key,
        region_setting.as_deref(),
        &target_model,
        &terms,
        rejected_id.as_deref(),
    )
    .await;
}

/// The cache entry to drop after a recording connect, if the recognizer refused the list.
fn rejected_vocabulary_target(
    config: &super::SttConfig,
    provider_rejected: bool,
) -> Option<(Option<&str>, &str, &str)> {
    if !provider_rejected {
        return None;
    }
    Some((
        config.provider_region.as_deref(),
        config.model.as_deref()?,
        config.vocabulary_id.as_deref()?,
    ))
}

/// Shared by dictation and Ask after every connect, whether the retry without the list
/// started or not, so a refused ID is not sent again.
pub fn forget_rejected_vocabulary(
    app: &tauri::AppHandle,
    config: &super::SttConfig,
    provider_rejected: bool,
) {
    if let Some((region_setting, model, id)) = rejected_vocabulary_target(config, provider_rejected)
    {
        invalidate_cached_vocabulary_and_sync(app, region_setting, model, id);
    }
}

/// Queues removal on the same worker that writes the cache, so an older sync cannot undo it.
pub fn invalidate_cached_vocabulary_and_sync(
    app: &tauri::AppHandle,
    region_setting: Option<&str>,
    target_model: &str,
    rejected_id: &str,
) {
    let (Some(coordinator), Ok(key)) = (
        app.try_state::<AliyunVocabularySync>(),
        cache_key(region_setting, target_model),
    ) else {
        return;
    };
    coordinator
        .flags
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .rejected
        .insert(key, rejected_id.to_string());
    trigger_sync(app);
}

/// Triggers a coalesced background vocabulary sync if `AliyunVocabularySync` is managed on `app`.
pub fn trigger_sync(app: &tauri::AppHandle) {
    let Some(coordinator) = app.try_state::<AliyunVocabularySync>() else {
        return;
    };
    let handle = app.clone();
    coordinator.schedule(move || sync_current_app_state(handle.clone()));
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::stt::aliyun_qwen_audio::region_setting;
    use std::{
        collections::VecDeque,
        path::PathBuf,
        sync::atomic::{AtomicUsize, Ordering},
        time::Duration,
    };
    use tokio::{
        io::{AsyncReadExt, AsyncWriteExt},
        net::{TcpListener, TcpStream},
    };

    struct TempCache {
        dir: PathBuf,
        path: PathBuf,
    }

    impl TempCache {
        fn new(name: &str) -> Self {
            let dir = std::env::temp_dir().join(format!(
                "penfall-aliyun-vocab-{name}-{}-{}",
                std::process::id(),
                uuid::Uuid::new_v4().simple()
            ));
            std::fs::create_dir_all(&dir).unwrap();
            let path = dir.join(CACHE_FILE_NAME);
            Self { dir, path }
        }
    }

    impl Drop for TempCache {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }

    async fn read_http_request(socket: &mut TcpStream) -> (String, serde_json::Value) {
        let mut request = Vec::new();
        let mut buf = [0u8; 4096];
        let mut body_offset = None;
        let mut content_length = 0usize;
        loop {
            let n = socket.read(&mut buf).await.unwrap();
            if n == 0 {
                break;
            }
            request.extend_from_slice(&buf[..n]);
            if body_offset.is_none() {
                let text = String::from_utf8_lossy(&request);
                if let Some(end) = text.find("\r\n\r\n") {
                    body_offset = Some(end + 4);
                    content_length = text[..end]
                        .lines()
                        .find_map(|line| {
                            line.to_ascii_lowercase()
                                .strip_prefix("content-length:")
                                .and_then(|v| v.trim().parse::<usize>().ok())
                        })
                        .unwrap_or(0);
                }
            }
            if let Some(start) = body_offset {
                if request.len() >= start + content_length {
                    break;
                }
            }
        }
        let start = body_offset.expect("HTTP header terminator");
        let headers = String::from_utf8_lossy(&request[..start]).to_string();
        let body: serde_json::Value =
            serde_json::from_slice(&request[start..start + content_length]).unwrap();
        (headers, body)
    }

    async fn spawn_fake_server(
        replies: Vec<(u16, serde_json::Value)>,
    ) -> (
        String,
        Arc<Mutex<Vec<(String, serde_json::Value)>>>,
        tokio::task::JoinHandle<()>,
    ) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let recorded = Arc::new(Mutex::new(Vec::new()));
        let seen = recorded.clone();
        let mut queue = VecDeque::from(replies);
        let handle = tokio::spawn(async move {
            while let Some((status, reply_body)) = queue.pop_front() {
                let (mut socket, _) = listener.accept().await.unwrap();
                let (headers, body) = read_http_request(&mut socket).await;
                seen.lock().unwrap().push((headers, body));
                let payload = reply_body.to_string();
                let reason = if (200..300).contains(&status) {
                    "OK"
                } else {
                    "Bad Request"
                };
                let response = format!(
                    "HTTP/1.1 {status} {reason}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{payload}",
                    payload.len()
                );
                socket.write_all(response.as_bytes()).await.unwrap();
                let _ = socket.shutdown().await;
            }
        });
        (
            format!("http://{addr}/api/v1/services/audio/asr/customization"),
            recorded,
            handle,
        )
    }

    fn test_client() -> reqwest::Client {
        reqwest::Client::builder().no_proxy().build().unwrap()
    }

    #[test]
    fn temporary_errors_cannot_replace_a_cached_vocabulary() {
        for status in [None, Some(401), Some(403), Some(408), Some(429), Some(503)] {
            assert!(!ApiFailure { status }.can_replace_cached_list());
        }
        assert!(ApiFailure { status: Some(404) }.can_replace_cached_list());
    }

    #[test]
    fn invalidating_a_rejected_vocabulary_keeps_newer_ids() {
        let cache = TempCache::new("invalidated");
        let entry = |id: &str| CachedVocabulary {
            vocabulary_id: id.into(),
            words_hash: String::new(),
            synced_at: String::new(),
        };
        save_cache(
            &cache.path,
            &BTreeMap::from([
                ("one".into(), entry("stale")),
                ("two".into(), entry("fresh")),
            ]),
        )
        .unwrap();

        remove_rejected_cache_entries(
            &cache.path,
            &BTreeMap::from([
                ("one".into(), "stale".into()),
                ("two".into(), "older".into()),
            ]),
        )
        .unwrap();

        assert_eq!(
            load_cache(&cache.path),
            BTreeMap::from([("two".into(), entry("fresh"))])
        );
    }

    #[test]
    fn builds_customization_url_from_region_and_workspace() {
        assert_eq!(
            customization_url(Some(&region_setting("china-mainland", "ws-abc123"))).unwrap(),
            "https://ws-abc123.cn-beijing.maas.aliyuncs.com/api/v1/services/audio/asr/customization"
        );
        assert_eq!(
            customization_url(Some(&region_setting("international", "ws-abc123"))).unwrap(),
            "https://ws-abc123.ap-southeast-1.maas.aliyuncs.com/api/v1/services/audio/asr/customization"
        );
        assert!(customization_url(Some("china-mainland/")).is_err());
    }

    #[test]
    fn filters_words_by_limits_and_assigns_lang() {
        let non_ascii_15 = "一二三四五六七八九十一二三四五";
        let non_ascii_16 = "一二三四五六七八九十一二三四五六";
        let mixed_15 = "Qwen3语音识别热词测试一二";
        let mixed_16 = "Qwen3语音识别热词测试一二三";
        let ascii_7 = "one two three four five six seven";
        let ascii_8 = "one two three four five six seven eight";
        let long_ascii_2 = "internationalization configuration";

        let terms = vec![
            "  hermes  ".to_string(),
            String::new(),
            "   ".to_string(),
            non_ascii_15.to_string(),
            non_ascii_16.to_string(),
            mixed_15.to_string(),
            mixed_16.to_string(),
            ascii_7.to_string(),
            ascii_8.to_string(),
            long_ascii_2.to_string(),
        ];
        let vocab = build_vocabulary(&terms);
        assert_eq!(
            vocab,
            vec![
                VocabularyWord {
                    text: "hermes".into(),
                    weight: 4,
                    lang: "en".into(),
                },
                VocabularyWord {
                    text: non_ascii_15.into(),
                    weight: 4,
                    lang: "zh".into(),
                },
                VocabularyWord {
                    text: mixed_15.into(),
                    weight: 4,
                    lang: "zh".into(),
                },
                VocabularyWord {
                    text: ascii_7.into(),
                    weight: 4,
                    lang: "en".into(),
                },
                VocabularyWord {
                    text: long_ascii_2.into(),
                    weight: 4,
                    lang: "en".into(),
                },
            ]
        );

        let many: Vec<String> = (0..520).map(|i| format!("term{i}")).collect();
        assert_eq!(build_vocabulary(&many).len(), MAX_VOCABULARY_WORDS);
    }

    #[tokio::test]
    async fn creates_on_first_sync_caches_id_and_skips_when_hash_is_unchanged() {
        let cache = TempCache::new("create");
        let region = region_setting("china-mainland", "ws-123");
        let terms = vec!["hermes".to_string(), "百炼".to_string()];

        let (url, requests, server) = spawn_fake_server(vec![
            (
                200,
                serde_json::json!({ "output": { "vocabulary_list": [] } }),
            ),
            (
                200,
                serde_json::json!({ "output": { "vocabulary_id": "vocab-penfall-001" } }),
            ),
        ])
        .await;

        let id = sync_with_url(
            &cache.path,
            &test_client(),
            Some(&url),
            "secret-key",
            Some(&region),
            "fun-asr-realtime",
            &terms,
            None,
        )
        .await;
        server.await.unwrap();

        assert_eq!(id.as_deref(), Some("vocab-penfall-001"));
        assert_eq!(
            cached_vocabulary_id(&cache.path, Some(&region), Some("fun-asr-realtime")).as_deref(),
            Some("vocab-penfall-001")
        );

        // Cache file must not store the word text.
        let saved_json = std::fs::read_to_string(&cache.path).unwrap();
        assert!(saved_json.contains("vocab-penfall-001"));
        assert!(!saved_json.contains("hermes"));
        assert!(!saved_json.contains("百炼"));

        {
            let recorded = requests.lock().unwrap();
            assert_eq!(recorded.len(), 2);
            assert!(recorded[0]
                .0
                .to_ascii_lowercase()
                .contains("authorization: bearer secret-key"));
            assert_eq!(recorded[0].1["model"], "speech-biasing");
            assert_eq!(recorded[0].1["input"]["action"], "list_vocabulary");
            assert_eq!(recorded[0].1["input"]["prefix"], "penfall");
            assert_eq!(recorded[1].1["input"]["action"], "create_vocabulary");
            assert_eq!(recorded[1].1["input"]["target_model"], "fun-asr-realtime");
            assert_eq!(recorded[1].1["input"]["prefix"], "penfall");
            assert_eq!(
                recorded[1].1["input"]["vocabulary"],
                serde_json::json!([
                    { "text": "hermes", "weight": 4, "lang": "en" },
                    { "text": "百炼", "weight": 4, "lang": "zh" }
                ])
            );
        }

        // Second sync with the same terms makes no HTTP request.
        let (unused_url, second_requests, _unused_server) = spawn_fake_server(vec![]).await;
        let second_id = sync_with_url(
            &cache.path,
            &test_client(),
            Some(&unused_url),
            "secret-key",
            Some(&region),
            "fun-asr-realtime",
            &terms,
            None,
        )
        .await;
        assert_eq!(second_id.as_deref(), Some("vocab-penfall-001"));
        assert!(second_requests.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn changed_terms_call_update_and_empty_terms_clear_cached_use() {
        let cache = TempCache::new("update");
        let region = region_setting("china-mainland", "ws-123");
        let initial_terms = vec!["hermes".to_string()];

        let (url, _, server) = spawn_fake_server(vec![
            (
                200,
                serde_json::json!({ "output": { "vocabulary_list": [] } }),
            ),
            (
                200,
                serde_json::json!({ "output": { "vocabulary_id": "vocab-penfall-010" } }),
            ),
        ])
        .await;
        sync_with_url(
            &cache.path,
            &test_client(),
            Some(&url),
            "secret-key",
            Some(&region),
            "fun-asr-realtime",
            &initial_terms,
            None,
        )
        .await
        .unwrap();
        server.await.unwrap();

        let updated_terms = vec!["hermes".to_string(), "OpenTypeless".to_string()];
        let (url, requests, server) =
            spawn_fake_server(vec![(200, serde_json::json!({ "output": {} }))]).await;
        let id = sync_with_url(
            &cache.path,
            &test_client(),
            Some(&url),
            "secret-key",
            Some(&region),
            "fun-asr-realtime",
            &updated_terms,
            None,
        )
        .await;
        server.await.unwrap();

        assert_eq!(id.as_deref(), Some("vocab-penfall-010"));
        {
            let recorded = requests.lock().unwrap();
            assert_eq!(recorded.len(), 1);
            assert_eq!(recorded[0].1["input"]["action"], "update_vocabulary");
            assert_eq!(recorded[0].1["input"]["vocabulary_id"], "vocab-penfall-010");
            assert_eq!(
                recorded[0].1["input"]["vocabulary"]
                    .as_array()
                    .unwrap()
                    .len(),
                2
            );
        }

        // Empty term list sends no HTTP request and clears the cache entry's use.
        let (unused_url, empty_requests, _unused_server) = spawn_fake_server(vec![]).await;
        let empty_terms: Vec<String> = Vec::new();
        let cleared = sync_with_url(
            &cache.path,
            &test_client(),
            Some(&unused_url),
            "secret-key",
            Some(&region),
            "fun-asr-realtime",
            &empty_terms,
            None,
        )
        .await;
        assert_eq!(cleared, None);
        assert!(empty_requests.lock().unwrap().is_empty());
        assert_eq!(
            cached_vocabulary_id(&cache.path, Some(&region), Some("fun-asr-realtime")),
            None
        );
    }

    #[tokio::test]
    async fn failed_update_falls_back_to_list_and_create() {
        let cache = TempCache::new("fallback");
        let region = region_setting("china-mainland", "ws-123");

        let (url, _, server) = spawn_fake_server(vec![
            (
                200,
                serde_json::json!({ "output": { "vocabulary_list": [] } }),
            ),
            (
                200,
                serde_json::json!({ "output": { "vocabulary_id": "vocab-stale" } }),
            ),
        ])
        .await;
        sync_with_url(
            &cache.path,
            &test_client(),
            Some(&url),
            "secret-key",
            Some(&region),
            "fun-asr-realtime",
            &["hermes".to_string()],
            None,
        )
        .await
        .unwrap();
        server.await.unwrap();

        let (url, requests, server) = spawn_fake_server(vec![
            (
                404,
                serde_json::json!({ "code": "InvalidVocabularyId", "message": "not found" }),
            ),
            (
                200,
                serde_json::json!({ "output": { "vocabulary_list": [] } }),
            ),
            (
                200,
                serde_json::json!({ "output": { "vocabulary_id": "vocab-fresh" } }),
            ),
        ])
        .await;
        let id = sync_with_url(
            &cache.path,
            &test_client(),
            Some(&url),
            "secret-key",
            Some(&region),
            "fun-asr-realtime",
            &["hermes".to_string(), "通义".to_string()],
            None,
        )
        .await;
        server.await.unwrap();

        assert_eq!(id.as_deref(), Some("vocab-fresh"));
        assert_eq!(
            cached_vocabulary_id(&cache.path, Some(&region), Some("fun-asr-realtime")).as_deref(),
            Some("vocab-fresh")
        );
        let actions: Vec<String> = requests
            .lock()
            .unwrap()
            .iter()
            .map(|(_, body)| body["input"]["action"].as_str().unwrap().to_string())
            .collect();
        assert_eq!(
            actions,
            vec!["update_vocabulary", "list_vocabulary", "create_vocabulary"]
        );
    }

    #[tokio::test]
    async fn transient_update_failure_keeps_the_cached_list_without_creating_another() {
        const FAKE_API_KEY: &str = "fake-aliyun-key";
        let cache = TempCache::new("transient-update");
        let region = region_setting("china-mainland", "ws-123");
        let original_terms = vec!["hermes".to_string()];
        let (url, _, server) = spawn_fake_server(vec![
            (
                200,
                serde_json::json!({ "output": { "vocabulary_list": [] } }),
            ),
            (
                200,
                serde_json::json!({ "output": { "vocabulary_id": "vocab-stable" } }),
            ),
        ])
        .await;
        sync_with_url(
            &cache.path,
            &test_client(),
            Some(&url),
            FAKE_API_KEY,
            Some(&region),
            "fun-asr-realtime",
            &original_terms,
            None,
        )
        .await
        .unwrap();
        server.await.unwrap();
        let key = cache_key(Some(&region), "fun-asr-realtime").unwrap();
        let original_entry = load_cache(&cache.path).remove(&key).unwrap();

        let updated_terms = vec!["hermes".to_string(), "通义".to_string()];
        for status in [429, 503] {
            let (url, requests, server) = spawn_fake_server(vec![
                (status, serde_json::json!({ "code": "TemporaryFailure" })),
                (
                    200,
                    serde_json::json!({ "output": { "vocabulary_list": [] } }),
                ),
                (
                    200,
                    serde_json::json!({ "output": { "vocabulary_id": "vocab-duplicate" } }),
                ),
            ])
            .await;
            let id = sync_with_url(
                &cache.path,
                &test_client(),
                Some(&url),
                FAKE_API_KEY,
                Some(&region),
                "fun-asr-realtime",
                &updated_terms,
                None,
            )
            .await;
            // The unused replies allow the old implementation to create a duplicate.
            server.abort();
            let _ = server.await;

            assert_eq!(id, None);
            assert_eq!(requests.lock().unwrap().len(), 1);
            assert_eq!(load_cache(&cache.path).get(&key), Some(&original_entry));
        }
    }

    #[tokio::test]
    async fn reuses_existing_penfall_list_for_same_target_model() {
        let cache = TempCache::new("reuse");
        let region = region_setting("china-mainland", "ws-123");

        let (url, requests, server) = spawn_fake_server(vec![
            (
                200,
                serde_json::json!({
                    "output": {
                        "vocabulary_list": [
                            {
                                "vocabulary_id": "vocab-para",
                                "gmt_create": "2026-10-01 00:00:00",
                                "gmt_modified": "2026-10-01 00:00:00",
                                "status": "OK"
                            },
                            {
                                "vocabulary_id": "vocab-undeployed",
                                "status": "OK"
                            },
                            {
                                "vocabulary_id": "vocab-fun",
                                "gmt_create": "2026-10-02 00:00:00",
                                "gmt_modified": "2026-10-02 00:00:00",
                                "status": "OK"
                            }
                        ]
                    }
                }),
            ),
            (
                200,
                serde_json::json!({
                    "output": {
                        "status": "OK",
                        "target_model": "paraformer-realtime-v2",
                        "vocabulary": []
                    }
                }),
            ),
            (
                200,
                serde_json::json!({
                    "output": {
                        "status": "UNDEPLOYED",
                        "target_model": "fun-asr-realtime",
                        "vocabulary": []
                    }
                }),
            ),
            (
                200,
                serde_json::json!({
                    "output": {
                        "status": "OK",
                        "target_model": "fun-asr-realtime",
                        "vocabulary": []
                    }
                }),
            ),
            (200, serde_json::json!({ "output": {} })),
        ])
        .await;

        let id = sync_with_url(
            &cache.path,
            &test_client(),
            Some(&url),
            "secret-key",
            Some(&region),
            "fun-asr-realtime",
            &["hermes".to_string()],
            None,
        )
        .await;
        server.await.unwrap();

        assert_eq!(id.as_deref(), Some("vocab-fun"));
        assert_eq!(
            cached_vocabulary_id(&cache.path, Some(&region), Some("fun-asr-realtime")).as_deref(),
            Some("vocab-fun")
        );
        let recorded = requests.lock().unwrap();
        let actions: Vec<&str> = recorded
            .iter()
            .map(|(_, body)| body["input"]["action"].as_str().unwrap())
            .collect();
        assert_eq!(
            actions,
            vec![
                "list_vocabulary",
                "query_vocabulary",
                "query_vocabulary",
                "query_vocabulary",
                "update_vocabulary"
            ]
        );
        assert_eq!(recorded[4].1["input"]["vocabulary_id"], "vocab-fun");
    }

    fn listed(ids: &[&str]) -> serde_json::Value {
        let list: Vec<_> = ids
            .iter()
            .map(|id| serde_json::json!({ "vocabulary_id": id, "status": "OK" }))
            .collect();
        serde_json::json!({ "output": { "vocabulary_list": list } })
    }

    fn queried(target_model: &str) -> serde_json::Value {
        serde_json::json!({
            "output": { "status": "OK", "target_model": target_model, "vocabulary": [] }
        })
    }

    fn actions(requests: &Mutex<Vec<(String, serde_json::Value)>>) -> Vec<String> {
        requests
            .lock()
            .unwrap()
            .iter()
            .map(|(_, body)| body["input"]["action"].as_str().unwrap().to_string())
            .collect()
    }

    #[tokio::test]
    async fn a_rejected_list_is_not_reused_even_if_the_service_still_lists_it() {
        let cache = TempCache::new("rejected-reuse");
        let region = region_setting("china-mainland", "ws-123");
        let (url, requests, server) = spawn_fake_server(vec![
            (200, listed(&["vocab-rejected", "vocab-other"])),
            (200, queried("fun-asr-realtime")),
            (200, serde_json::json!({ "output": {} })),
        ])
        .await;
        let id = sync_with_url(
            &cache.path,
            &test_client(),
            Some(&url),
            "secret-key",
            Some(&region),
            "fun-asr-realtime",
            &["hermes".to_string()],
            Some("vocab-rejected"),
        )
        .await;
        server.await.unwrap();

        assert_eq!(id.as_deref(), Some("vocab-other"));
        assert_eq!(
            actions(&requests),
            ["list_vocabulary", "query_vocabulary", "update_vocabulary"]
        );
        assert_eq!(
            requests.lock().unwrap()[1].1["input"]["vocabulary_id"],
            "vocab-other"
        );
    }

    #[tokio::test]
    async fn a_temporary_query_failure_does_not_create_a_duplicate_list() {
        let cache = TempCache::new("query-temporary");
        let region = region_setting("china-mainland", "ws-123");
        let (url, requests, server) = spawn_fake_server(vec![
            (200, listed(&["vocab-existing"])),
            (503, serde_json::json!({ "code": "ServiceUnavailable" })),
        ])
        .await;
        let id = sync_with_url(
            &cache.path,
            &test_client(),
            Some(&url),
            "secret-key",
            Some(&region),
            "fun-asr-realtime",
            &["hermes".to_string()],
            None,
        )
        .await;
        server.await.unwrap();

        assert_eq!(id, None);
        assert!(!cache.path.exists());
        assert_eq!(actions(&requests), ["list_vocabulary", "query_vocabulary"]);
    }

    #[tokio::test]
    async fn a_list_that_is_gone_is_skipped_before_creating_one() {
        let cache = TempCache::new("query-gone");
        let region = region_setting("china-mainland", "ws-123");
        let (url, requests, server) = spawn_fake_server(vec![
            (200, listed(&["vocab-gone"])),
            (404, serde_json::json!({ "code": "InvalidVocabularyId" })),
            (
                200,
                serde_json::json!({ "output": { "vocabulary_id": "vocab-new" } }),
            ),
        ])
        .await;
        let id = sync_with_url(
            &cache.path,
            &test_client(),
            Some(&url),
            "secret-key",
            Some(&region),
            "fun-asr-realtime",
            &["hermes".to_string()],
            None,
        )
        .await;
        server.await.unwrap();

        assert_eq!(id.as_deref(), Some("vocab-new"));
        assert_eq!(
            actions(&requests),
            ["list_vocabulary", "query_vocabulary", "create_vocabulary"]
        );
    }

    #[test]
    fn only_a_refused_list_is_forgotten_after_connect() {
        let config = crate::stt::SttConfig {
            provider_region: Some("china-mainland".into()),
            model: Some("fun-asr-realtime".into()),
            vocabulary_id: Some("vocab-a".into()),
            ..Default::default()
        };
        assert_eq!(rejected_vocabulary_target(&config, false), None);
        assert_eq!(
            rejected_vocabulary_target(&config, true),
            Some((Some("china-mainland"), "fun-asr-realtime", "vocab-a"))
        );
        let without_id = crate::stt::SttConfig {
            vocabulary_id: None,
            ..config
        };
        assert_eq!(rejected_vocabulary_target(&without_id, true), None);
    }

    #[tokio::test]
    async fn failure_leaves_cache_unchanged_and_returns_no_id() {
        let cache = TempCache::new("failure");
        let region = region_setting("international", "ws-sg");

        // Initial sync failure creates no cache file and returns None.
        let (url, _, server) = spawn_fake_server(vec![(
            400,
            serde_json::json!({ "code": "UnsupportedOperation", "message": "not supported" }),
        )])
        .await;
        let id = sync_with_url(
            &cache.path,
            &test_client(),
            Some(&url),
            "secret-key",
            Some(&region),
            "fun-asr-realtime",
            &["hermes".to_string()],
            None,
        )
        .await;
        server.await.unwrap();
        assert_eq!(id, None);
        assert!(!cache.path.exists());
        assert_eq!(
            cached_vocabulary_id(&cache.path, Some(&region), Some("fun-asr-realtime")),
            None
        );

        // Seed a valid cache entry, then verify a failing update+fallback leaves it untouched.
        let cn_region = region_setting("china-mainland", "ws-cn");
        let (url, _, server) = spawn_fake_server(vec![
            (
                200,
                serde_json::json!({ "output": { "vocabulary_list": [] } }),
            ),
            (
                200,
                serde_json::json!({ "output": { "vocabulary_id": "vocab-keep" } }),
            ),
        ])
        .await;
        sync_with_url(
            &cache.path,
            &test_client(),
            Some(&url),
            "secret-key",
            Some(&cn_region),
            "paraformer-realtime-v2",
            &["hermes".to_string()],
            None,
        )
        .await
        .unwrap();
        server.await.unwrap();
        let before = std::fs::read_to_string(&cache.path).unwrap();

        // A 5xx update keeps the cached list, so there is no list/create request after it.
        let (url, _, server) =
            spawn_fake_server(vec![(500, serde_json::json!({ "code": "InternalError" }))]).await;
        let failed = sync_with_url(
            &cache.path,
            &test_client(),
            Some(&url),
            "secret-key",
            Some(&cn_region),
            "paraformer-realtime-v2",
            &["hermes".to_string(), "百炼".to_string()],
            None,
        )
        .await;
        server.await.unwrap();

        assert_eq!(failed, None);
        let after = std::fs::read_to_string(&cache.path).unwrap();
        assert_eq!(before, after);
    }

    #[tokio::test]
    async fn coalescer_runs_at_most_one_in_flight_and_once_more_afterward() {
        let syncer = AliyunVocabularySync::default();
        let runs = Arc::new(AtomicUsize::new(0));
        let active = Arc::new(AtomicUsize::new(0));
        let max_active = Arc::new(AtomicUsize::new(0));

        let schedule_one = || {
            let runs = runs.clone();
            let active = active.clone();
            let max_active = max_active.clone();
            syncer.schedule(move || {
                let runs = runs.clone();
                let active = active.clone();
                let max_active = max_active.clone();
                async move {
                    let now_active = active.fetch_add(1, Ordering::SeqCst) + 1;
                    max_active.fetch_max(now_active, Ordering::SeqCst);
                    runs.fetch_add(1, Ordering::SeqCst);
                    tokio::time::sleep(Duration::from_millis(40)).await;
                    active.fetch_sub(1, Ordering::SeqCst);
                }
            })
        };

        assert!(schedule_one());
        tokio::time::sleep(Duration::from_millis(10)).await;
        assert!(!schedule_one());
        assert!(!schedule_one());

        tokio::time::sleep(Duration::from_millis(120)).await;
        assert_eq!(runs.load(Ordering::SeqCst), 2);
        assert_eq!(max_active.load(Ordering::SeqCst), 1);
    }
}
