#[cfg(target_os = "macos")]
use std::path::{Path, PathBuf};
#[cfg(target_os = "macos")]
use std::sync::{Arc, Mutex};

use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "state", rename_all = "camelCase")]
pub enum LocalModelState {
    NotDownloaded,
    Downloading {
        stage: String,
        downloaded: u64,
        total: u64,
    },
    Ready,
    Failed {
        reason: String,
    },
}

pub fn validate_mirror(value: &str) -> Result<(), String> {
    if value.is_empty() {
        return Ok(());
    }
    let url = url::Url::parse(value).map_err(|_| "Local model mirror must be an HTTPS base URL")?;
    if url.scheme() != "https"
        || url.host_str().is_none()
        || !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
    {
        return Err("Local model mirror must be an HTTPS base URL".into());
    }
    Ok(())
}

#[cfg(target_os = "macos")]
mod macos {
    use super::*;
    use crate::stt::local_sensevoice::{self, FIRERED_MODEL_DIR_NAME, MODEL_DIR_NAME};
    use bzip2::read::BzDecoder;
    use futures_util::StreamExt;
    use sha2::{Digest, Sha256};
    use std::io::{Read, Write};
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::time::{Duration, Instant};

    #[derive(Clone)]
    struct FileSpec {
        name: &'static str,
        url: &'static str,
        size: u64,
        sha256: &'static str,
    }
    #[derive(Clone)]
    struct ModelSpec {
        id: &'static str,
        archive: FileSpec,
        /// Files taken from the archive; `name` is the path below the archive's top directory.
        files: Vec<FileSpec>,
        vad: FileSpec,
    }
    fn pinned_spec() -> ModelSpec {
        let file = |name, size, sha256| FileSpec {
            name,
            url: "",
            size,
            sha256,
        };
        ModelSpec {
            id: MODEL_DIR_NAME,
            archive: FileSpec { name: "sherpa-onnx-qwen3-asr-0.6B-int8-2026-03-25.tar.bz2", url: "https://github.com/k2-fsa/sherpa-onnx/releases/download/asr-models/sherpa-onnx-qwen3-asr-0.6B-int8-2026-03-25.tar.bz2", size: 878702423, sha256: "393f8a14e2f5fb96746aaab342997a40641001fbd5bf9592a080a8329178ee96" },
            files: vec![
                file("conv_frontend.onnx", 44148281, "d22dc4423e0940e49884e903d2ea2f7e5567c14fc1aed97e4e26d6b8f208ef9e"),
                file("encoder.int8.onnx", 182491662, "60748d3e6744a57c9c91e1b17424a6c2990567e8adceb0783940c03ed98fa9d9"),
                file("decoder.int8.onnx", 755914231, "4f6885be5959ae26af3089d38ee7972c5fafbeeb1cf8d5e76eab6d8b61ca5771"),
                file("tokenizer/merges.txt", 1671853, "8831e4f1a044471340f7c0a83d7bd71306a5b867e95fd870f74d0c5308a904d5"),
                file("tokenizer/tokenizer_config.json", 12487, "4942d005604266809309cabc9f4e9cb89ce855d59b14681fdc0e1cc62ea26c4c"),
                file("tokenizer/vocab.json", 2776833, "ca10d7e9fb3ed18575dd1e277a2579c16d108e32f27439684afa0e10b1440910"),
            ],
            vad: vad_spec(),
        }
    }
    fn vad_spec() -> FileSpec {
        FileSpec {
            name: "silero_vad.onnx",
            url:
                "https://github.com/k2-fsa/sherpa-onnx/releases/download/asr-models/silero_vad.onnx",
            size: 643854,
            sha256: "9e2449e1087496d8d4caba907f23e0bd3f78d91fa552479bb9c23ac09cbb1fd6",
        }
    }
    /// FireRedASR2-AED (int8) as packaged by sherpa-onnx; the same archive the speed and accuracy
    /// check ran on.
    fn firered_spec() -> ModelSpec {
        let file = |name, size, sha256| FileSpec {
            name,
            url: "",
            size,
            sha256,
        };
        ModelSpec {
            id: FIRERED_MODEL_DIR_NAME,
            archive: FileSpec { name: "sherpa-onnx-fire-red-asr2-zh_en-int8-2026-02-26.tar.bz2", url: "https://github.com/k2-fsa/sherpa-onnx/releases/download/asr-models/sherpa-onnx-fire-red-asr2-zh_en-int8-2026-02-26.tar.bz2", size: 838589068, sha256: "43015b3f1643a5688b4821e8ed323473d38b798c4ec291471fe00df1bcfc4f1c" },
            files: vec![
                file("encoder.int8.onnx", 817286833, "54048d66b6e8f3c80ea7ce95efe794587b0fd81d7271651d0decd3803852ae82"),
                file("decoder.int8.onnx", 417291928, "b840ce7196ae4a14d05ae84bbf56082b6b61ccec5610fda907dddbcea37354ff"),
                file("tokens.txt", 79172, "1bc613de2112d257e61a349c3e72d1b1a9cf19c33d3ca954197ad2171e5ea07b"),
            ],
            vad: vad_spec(),
        }
    }
    fn spec_for(id: &str) -> Option<ModelSpec> {
        match id {
            MODEL_DIR_NAME => Some(pinned_spec()),
            FIRERED_MODEL_DIR_NAME => Some(firered_spec()),
            _ => None,
        }
    }
    #[derive(Serialize, Deserialize)]
    struct Manifest {
        model_id: String,
        files: Vec<ManifestFile>,
        installed_at: String,
    }
    #[derive(Serialize, Deserialize)]
    struct ManifestFile {
        name: String,
        size: u64,
        sha256: String,
    }
    type Report = dyn Fn(LocalModelState) + Send + Sync;
    struct Inner {
        root: PathBuf,
        spec: ModelSpec,
        state: Mutex<LocalModelState>,
        cancel: AtomicBool,
        committed: Mutex<bool>,
        done: tokio::sync::Notify,
        operation: tokio::sync::Mutex<()>,
        report: Arc<Report>,
        unload: Arc<dyn Fn() + Send + Sync>,
    }
    #[derive(Clone)]
    pub struct LocalModelManager(Arc<Inner>);
    fn io_error(e: std::io::Error) -> String {
        match e.kind() {
            std::io::ErrorKind::PermissionDenied => "Local model: permission denied".into(),
            _ if e.raw_os_error() == Some(28) => "Local model: not enough disk space".into(),
            _ => "Local model: disk operation failed".into(),
        }
    }
    fn cancelled(inner: &Inner) -> Result<(), String> {
        if inner.cancel.load(Ordering::SeqCst) {
            Err("Download cancelled".into())
        } else {
            Ok(())
        }
    }
    fn emit(inner: &Inner, mut state: LocalModelState) {
        let mut current = inner.state.lock().unwrap_or_else(|e| e.into_inner());
        if let (
            LocalModelState::Downloading {
                downloaded: previous,
                ..
            },
            LocalModelState::Downloading { downloaded, .. },
        ) = (&*current, &mut state)
        {
            *downloaded = (*downloaded).max(*previous);
        }
        *current = state.clone();
        drop(current);
        (inner.report)(state);
    }
    fn disk_state(inner: &Inner) -> LocalModelState {
        let dir = inner.root.join(inner.spec.id);
        let manifest = std::fs::read(dir.join("manifest.json"))
            .ok()
            .and_then(|bytes| serde_json::from_slice::<Manifest>(&bytes).ok());
        let files = installed_files(&inner.spec);
        if manifest.is_some_and(|m| {
            m.model_id == inner.spec.id
                && m.files.len() == files.len()
                && files.iter().all(|expected| {
                    m.files
                        .iter()
                        .filter(|f| {
                            f.name == expected.name
                                && f.size == expected.size
                                && f.sha256 == expected.sha256
                        })
                        .count()
                        == 1
                        && std::fs::metadata(dir.join(expected.name))
                            .is_ok_and(|meta| meta.is_file() && meta.len() == expected.size)
                })
        }) && local_sensevoice::model_files_ready(&dir)
        {
            LocalModelState::Ready
        } else {
            LocalModelState::NotDownloaded
        }
    }
    fn installed_files(spec: &ModelSpec) -> Vec<&FileSpec> {
        spec.files.iter().chain([&spec.vad]).collect()
    }
    /// Interrupted downloads are kept this long so the user can continue them later.
    const PARTIAL_KEEP: Duration = Duration::from_secs(7 * 24 * 3600);
    /// Automatic resumes after a dropped connection, per source, before the download fails.
    const MAX_RESUMES: u32 = 3;
    fn partial_dir(inner: &Inner) -> PathBuf {
        inner.root.join(format!(".partial-{}", inner.spec.id))
    }
    fn resume_delay(attempt: u32) -> Duration {
        if cfg!(test) {
            Duration::from_millis(10)
        } else {
            Duration::from_secs(2 * u64::from(attempt))
        }
    }
    fn is_resumable(error: &str) -> bool {
        matches!(
            error,
            "Local model download interrupted"
                | "Local model download timed out"
                | "Local model connection failed"
                | "Local model connection timed out"
        )
    }
    fn newest_change(dir: &Path) -> Option<std::time::SystemTime> {
        let own = std::fs::metadata(dir).and_then(|m| m.modified()).ok();
        std::fs::read_dir(dir)
            .into_iter()
            .flatten()
            .flatten()
            .filter_map(|e| e.metadata().and_then(|m| m.modified()).ok())
            .chain(own)
            .max()
    }
    fn clean_stale(root: &Path) -> Result<(), String> {
        let entries = match std::fs::read_dir(root) {
            Ok(entries) => entries,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            Err(e) => return Err(io_error(e)),
        };
        for entry in entries {
            let entry = entry.map_err(io_error)?;
            let name = entry.file_name().to_string_lossy().into_owned();
            if !entry.file_type().map_err(io_error)?.is_dir() {
                continue;
            }
            let expired_partial = name.starts_with(".partial-")
                && newest_change(&entry.path())
                    .is_none_or(|changed| changed.elapsed().is_ok_and(|age| age > PARTIAL_KEEP));
            if name.starts_with(".download-") || expired_partial {
                std::fs::remove_dir_all(entry.path()).map_err(io_error)?;
            }
        }
        Ok(())
    }
    struct TempDir(PathBuf);
    impl Drop for TempDir {
        fn drop(&mut self) {
            match std::fs::remove_dir_all(&self.0) {
                Err(error) if error.kind() != std::io::ErrorKind::NotFound => {
                    tracing::warn!("Local model temporary directory cleanup failed");
                }
                _ => (),
            }
        }
    }
    impl LocalModelManager {
        fn for_model(data_dir: &Path, id: &str, report: Arc<Report>) -> Option<Self> {
            let spec = spec_for(id)?;
            let root = local_sensevoice::default_model_dir(data_dir)
                .parent()
                .unwrap()
                .to_path_buf();
            if clean_stale(&root).is_err() {
                tracing::warn!("Local model temporary directory cleanup failed");
            }
            Some(Self::with_spec(
                root,
                spec,
                report,
                Arc::new(local_sensevoice::unload_now),
            ))
        }
        fn with_spec(
            root: PathBuf,
            spec: ModelSpec,
            report: Arc<Report>,
            unload: Arc<dyn Fn() + Send + Sync>,
        ) -> Self {
            let inner = Arc::new(Inner {
                root,
                spec,
                state: Mutex::new(LocalModelState::NotDownloaded),
                cancel: AtomicBool::new(false),
                committed: Mutex::new(false),
                done: tokio::sync::Notify::new(),
                operation: tokio::sync::Mutex::new(()),
                report,
                unload,
            });
            *inner.state.lock().unwrap() = disk_state(&inner);
            Self(inner)
        }
        pub fn model_dir(&self) -> PathBuf {
            self.0.root.join(self.0.spec.id)
        }
        pub fn status(&self) -> LocalModelState {
            let state = self.0.state.lock().unwrap_or_else(|e| e.into_inner());
            match &*state {
                LocalModelState::Downloading { .. } | LocalModelState::Failed { .. } => {
                    state.clone()
                }
                _ => disk_state(&self.0),
            }
        }
        pub async fn start(
            &self,
            client: reqwest::Client,
            mirror: String,
        ) -> Result<LocalModelState, String> {
            validate_mirror(&mirror)?;
            let _guard = self.0.operation.lock().await;
            if matches!(self.status(), LocalModelState::Downloading { .. }) {
                return Err("already downloading".into());
            }
            std::fs::create_dir_all(&self.0.root).map_err(io_error)?;
            clean_stale(&self.0.root)?;
            self.0.cancel.store(false, Ordering::SeqCst);
            *self.0.committed.lock().unwrap_or_else(|e| e.into_inner()) = false;
            let previous = disk_state(&self.0);
            let total = self.0.spec.archive.size + self.0.spec.vad.size;
            let state = LocalModelState::Downloading {
                stage: "model".into(),
                downloaded: 0,
                total,
            };
            emit(&self.0, state.clone());
            let inner = self.0.clone();
            tauri::async_runtime::spawn(async move {
                let started = Instant::now();
                tracing::info!("Local model download started");
                let result = download_install(&inner, &client, &mirror).await;
                let final_state = match result {
                    Ok(()) => {
                        tracing::info!(
                            "Local model download finished in {}ms ({} bytes)",
                            started.elapsed().as_millis(),
                            total
                        );
                        LocalModelState::Ready
                    }
                    Err(_) if inner.cancel.load(Ordering::SeqCst) => previous,
                    Err(reason) => {
                        tracing::warn!(
                            "Local model download failed after {}ms: {}",
                            started.elapsed().as_millis(),
                            reason
                        );
                        LocalModelState::Failed { reason }
                    }
                };
                emit(&inner, final_state);
                inner.done.notify_waiters();
            });
            Ok(state)
        }
        pub fn cancel(&self) -> LocalModelState {
            let state = self.status();
            if matches!(state, LocalModelState::Downloading { .. })
                && !*self.0.committed.lock().unwrap_or_else(|e| e.into_inner())
            {
                self.0.cancel.store(true, Ordering::SeqCst);
            }
            state
        }
        pub async fn delete(&self) -> Result<LocalModelState, String> {
            let _guard = self.0.operation.lock().await;
            loop {
                let notified = self.0.done.notified();
                if !matches!(self.status(), LocalModelState::Downloading { .. }) {
                    break;
                }
                self.cancel();
                let _ = tokio::time::timeout(Duration::from_millis(200), notified).await;
            }
            (self.0.unload)();
            for dir in [self.0.root.join(self.0.spec.id), partial_dir(&self.0)] {
                match std::fs::remove_dir_all(dir) {
                    Ok(()) => (),
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => (),
                    Err(e) => return Err(io_error(e)),
                }
            }
            emit(&self.0, LocalModelState::NotDownloaded);
            tracing::info!("Local model deleted");
            Ok(LocalModelState::NotDownloaded)
        }
    }
    /// Every local model the app can install. Each has its own state, download and partial
    /// files, but only one downloads at a time (a model is close to 1 GB).
    #[derive(Clone)]
    pub struct LocalModels {
        models: Vec<(&'static str, LocalModelManager)>,
    }
    impl LocalModels {
        pub fn new(
            data_dir: &Path,
            report: Arc<dyn Fn(&'static str, LocalModelState) + Send + Sync>,
        ) -> Self {
            let models = [MODEL_DIR_NAME, FIRERED_MODEL_DIR_NAME]
                .into_iter()
                .filter_map(|id| {
                    let report = report.clone();
                    LocalModelManager::for_model(
                        data_dir,
                        id,
                        Arc::new(move |state| report(id, state)),
                    )
                    .map(|manager| (id, manager))
                })
                .collect();
            Self { models }
        }
        /// The manager for `model`, or the Qwen3 one when no model is named.
        pub fn get(&self, model: Option<&str>) -> Result<&LocalModelManager, String> {
            let id = model.unwrap_or(MODEL_DIR_NAME);
            self.models
                .iter()
                .find(|(known, _)| *known == id)
                .map(|(_, manager)| manager)
                .ok_or_else(|| "Unknown local model".to_string())
        }
        /// The directory of the model saved in the settings (Qwen3 unless FireRed is chosen).
        pub fn model_dir(&self, model: Option<&str>) -> Option<PathBuf> {
            self.get(Some(local_sensevoice::model_id_for(model)))
                .ok()
                .map(LocalModelManager::model_dir)
        }
        /// Returns `(model_id, model_dir)` for a downloaded, ready local model to use as an
        /// automatic fallback when a cloud STT provider fails. Prefers `preferred` if installed,
        /// then falls back to Qwen3 before FireRed.
        pub fn ready_fallback(&self, preferred: Option<&str>) -> Option<(&'static str, PathBuf)> {
            let mut order: Vec<&'static str> = Vec::with_capacity(3);
            if let Some(pref) = preferred {
                order.push(local_sensevoice::model_id_for(Some(pref)));
            }
            for default_id in [MODEL_DIR_NAME, FIRERED_MODEL_DIR_NAME] {
                if !order.contains(&default_id) {
                    order.push(default_id);
                }
            }
            for id in order {
                if let Ok(manager) = self.get(Some(id)) {
                    if manager.status() == LocalModelState::Ready {
                        return Some((id, manager.model_dir()));
                    }
                }
            }
            None
        }
        pub async fn start(
            &self,
            model: Option<&str>,
            client: reqwest::Client,
            mirror: String,
        ) -> Result<LocalModelState, String> {
            let manager = self.get(model)?;
            let busy_elsewhere = self.models.iter().any(|(_, other)| {
                !Arc::ptr_eq(&other.0, &manager.0)
                    && matches!(other.status(), LocalModelState::Downloading { .. })
            });
            if busy_elsewhere {
                return Err("already downloading".into());
            }
            manager.start(client, mirror).await
        }
    }
    #[allow(clippy::too_many_arguments)]
    async fn fetch(
        inner: &Inner,
        client: &reqwest::Client,
        mirror: &str,
        spec: &FileSpec,
        path: &Path,
        base: u64,
        stage: &str,
        resume: bool,
    ) -> Result<(), String> {
        let mut last = "Local model download failed".to_string();
        for url in std::iter::once(spec.url.to_string()).chain(
            (!mirror.is_empty()).then(|| format!("{}/{}", mirror.trim_end_matches('/'), spec.name)),
        ) {
            let mut resumes = 0;
            loop {
                cancelled(inner)?;
                let result = fetch_once(inner, client, &url, spec, path, base, stage, resume).await;
                match result {
                    Ok(()) => return Ok(()),
                    Err(e) => {
                        cancelled(inner)?;
                        if e.starts_with("Local model:") {
                            return Err(e);
                        }
                        let retry = resume && is_resumable(&e) && resumes < MAX_RESUMES;
                        last = e;
                        if !retry {
                            break;
                        }
                        resumes += 1;
                        tracing::info!(
                            "Local model download dropped; resuming ({resumes}/{MAX_RESUMES})"
                        );
                        let wake = Instant::now() + resume_delay(resumes);
                        while Instant::now() < wake {
                            cancelled(inner)?;
                            tokio::time::sleep(Duration::from_millis(10)).await;
                        }
                    }
                }
            }
        }
        Err(last)
    }
    /// Hashes the bytes already on disk so a download can continue after them. A file that is
    /// longer than the pinned size cannot be part of this download and is discarded.
    fn hash_partial(path: &Path, limit: u64) -> Result<(Sha256, u64), String> {
        let mut file = match std::fs::File::open(path) {
            Ok(file) => file,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok((Sha256::new(), 0)),
            Err(e) => return Err(io_error(e)),
        };
        let mut hash = Sha256::new();
        let mut count = 0u64;
        let mut buf = [0u8; 65536];
        loop {
            let n = file.read(&mut buf).map_err(io_error)?;
            if n == 0 {
                break;
            }
            count += n as u64;
            if count > limit {
                drop(file);
                std::fs::remove_file(path).map_err(io_error)?;
                return Ok((Sha256::new(), 0));
            }
            hash.update(&buf[..n]);
        }
        Ok((hash, count))
    }
    /// True when a 206 response really continues at `offset` of a file of `size` bytes.
    fn content_range_ok(headers: &reqwest::header::HeaderMap, offset: u64, size: u64) -> bool {
        headers
            .get(reqwest::header::CONTENT_RANGE)
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.strip_prefix("bytes "))
            .and_then(|v| v.split_once('/'))
            .is_some_and(|(range, total)| {
                range
                    .split_once('-')
                    .is_some_and(|(start, _)| start == offset.to_string())
                    && total == size.to_string()
            })
    }
    #[allow(clippy::too_many_arguments)]
    async fn fetch_once(
        inner: &Inner,
        client: &reqwest::Client,
        url: &str,
        spec: &FileSpec,
        path: &Path,
        base: u64,
        stage: &str,
        resume: bool,
    ) -> Result<(), String> {
        let total_bytes = inner.spec.archive.size + inner.spec.vad.size;
        let (mut hash, mut count) = if resume {
            let (path, limit) = (path.to_path_buf(), spec.size);
            tokio::task::spawn_blocking(move || hash_partial(&path, limit))
                .await
                .map_err(|_| "Local model: disk operation failed".to_string())??
        } else {
            (Sha256::new(), 0)
        };
        cancelled(inner)?;
        if count == spec.size {
            // The whole file is already here; it only needs its checksum confirmed.
            if format!("{:x}", hash.finalize()) == spec.sha256 {
                emit(
                    inner,
                    LocalModelState::Downloading {
                        stage: stage.into(),
                        downloaded: base + count,
                        total: total_bytes,
                    },
                );
                return Ok(());
            }
            let _ = std::fs::remove_file(path);
            hash = Sha256::new();
            count = 0;
        }
        let mut request = client.get(url).timeout(Duration::from_secs(86400));
        if count > 0 {
            request = request.header(reqwest::header::RANGE, format!("bytes={count}-"));
        }
        let response = tokio::time::timeout(Duration::from_secs(30), request.send())
            .await
            .map_err(|_| "Local model connection timed out".to_string())?
            .map_err(|_| "Local model connection failed".to_string())?;
        let status = response.status().as_u16();
        if count > 0 && status == 206 {
            if !content_range_ok(response.headers(), count, spec.size) {
                let _ = std::fs::remove_file(path);
                return Err("Local model download interrupted".into());
            }
        } else if status == 416 && count > 0 {
            // The kept bytes do not fit this file any more: start over on the next attempt.
            let _ = std::fs::remove_file(path);
            return Err("Local model download interrupted".into());
        } else if response.status().is_success() && status != 206 {
            if count > 0 {
                // The server ignored the range request and sends the whole file again.
                hash = Sha256::new();
                count = 0;
            }
        } else {
            return Err(format!("Local model server returned HTTP {status}"));
        }
        let mut options = std::fs::OpenOptions::new();
        options.create(true).write(true);
        if count > 0 {
            options.append(true);
        } else {
            options.truncate(true);
        }
        let mut file = options.open(path).map_err(io_error)?;
        emit(
            inner,
            LocalModelState::Downloading {
                stage: stage.into(),
                downloaded: base + count,
                total: total_bytes,
            },
        );
        let mut stream = response.bytes_stream();
        let mut last_emit = Instant::now();
        let mut last_byte = Instant::now();
        loop {
            cancelled(inner)?;
            let next = tokio::time::timeout(Duration::from_millis(200), stream.next()).await;
            let item = match next {
                Err(_) if last_byte.elapsed() < Duration::from_secs(30) => continue,
                Err(_) => return Err("Local model download timed out".into()),
                Ok(None) => break,
                Ok(Some(item)) => {
                    item.map_err(|_| "Local model download interrupted".to_string())?
                }
            };
            if !item.is_empty() {
                last_byte = Instant::now();
            }
            count = count
                .checked_add(item.len() as u64)
                .ok_or("Local model size mismatch")?;
            if count > spec.size {
                let _ = std::fs::remove_file(path);
                return Err("Local model size mismatch".into());
            }
            file.write_all(&item).map_err(io_error)?;
            hash.update(&item);
            if last_emit.elapsed() >= Duration::from_millis(200) {
                emit(
                    inner,
                    LocalModelState::Downloading {
                        stage: stage.into(),
                        downloaded: base + count,
                        total: total_bytes,
                    },
                );
                last_emit = Instant::now();
            }
        }
        if count != spec.size {
            // The server ended early; the bytes so far stay so the next attempt can continue.
            return Err("Local model size mismatch".into());
        }
        if format!("{:x}", hash.finalize()) != spec.sha256 {
            let _ = std::fs::remove_file(path);
            return Err("Local model checksum mismatch".into());
        }
        emit(
            inner,
            LocalModelState::Downloading {
                stage: stage.into(),
                downloaded: base + count,
                total: total_bytes,
            },
        );
        Ok(())
    }
    fn extract(inner: &Inner, archive: &Path, dir: &Path) -> Result<(), String> {
        let file = std::fs::File::open(archive).map_err(io_error)?;
        let mut archive = tar::Archive::new(BzDecoder::new(file));
        let specs = &inner.spec.files;
        let mut found = vec![false; specs.len()];
        for entry in archive
            .entries()
            .map_err(|_| "Invalid local model archive")?
        {
            cancelled(inner)?;
            let mut entry = entry.map_err(|_| "Invalid local model archive")?;
            if !entry.header().entry_type().is_file() {
                continue;
            }
            let path = entry.path().map_err(|_| "Invalid local model archive")?;
            if path
                .components()
                .any(|c| !matches!(c, std::path::Component::Normal(_)))
            {
                continue;
            }
            // Drop the archive's top directory; what is left must match a pinned file exactly.
            let relative = path
                .components()
                .skip(1)
                .map(|c| c.as_os_str().to_string_lossy())
                .collect::<Vec<_>>()
                .join("/");
            let Some(i) = specs.iter().position(|s| s.name == relative) else {
                continue;
            };
            if found[i] {
                return Err("Duplicate file in local model archive".into());
            }
            found[i] = true;
            let target = dir.join(specs[i].name);
            if let Some(parent) = target.parent() {
                std::fs::create_dir_all(parent).map_err(io_error)?;
            }
            let mut output = std::fs::File::create(target).map_err(io_error)?;
            let mut hash = Sha256::new();
            let mut count = 0u64;
            let mut buf = [0u8; 65536];
            loop {
                cancelled(inner)?;
                let n = entry
                    .read(&mut buf)
                    .map_err(|_| "Invalid local model archive")?;
                if n == 0 {
                    break;
                }
                count += n as u64;
                if count > specs[i].size {
                    return Err("Local model size mismatch".into());
                }
                output.write_all(&buf[..n]).map_err(io_error)?;
                hash.update(&buf[..n]);
            }
            if count != specs[i].size || format!("{:x}", hash.finalize()) != specs[i].sha256 {
                return Err("Local model checksum mismatch".into());
            }
        }
        if !found.iter().all(|v| *v) {
            return Err("Local model archive is missing required files".into());
        }
        Ok(())
    }
    async fn download_install(
        inner: &Arc<Inner>,
        client: &reqwest::Client,
        mirror: &str,
    ) -> Result<(), String> {
        let temp = TempDir(inner.root.join(format!(
            ".download-{}-{}",
            inner.spec.id,
            uuid::Uuid::new_v4()
        )));
        std::fs::create_dir(&temp.0).map_err(io_error)?;
        // The big archive lives in a directory that outlives a failed or cancelled attempt, so
        // the next attempt continues after the bytes that are already there.
        let partial = partial_dir(inner);
        std::fs::create_dir_all(&partial).map_err(io_error)?;
        let archive = partial.join(inner.spec.archive.name);
        fetch(
            inner,
            client,
            mirror,
            &inner.spec.archive,
            &archive,
            0,
            "model",
            true,
        )
        .await?;
        cancelled(inner)?;
        let total = inner.spec.archive.size + inner.spec.vad.size;
        emit(
            inner,
            LocalModelState::Downloading {
                stage: "verifying".into(),
                downloaded: inner.spec.archive.size,
                total,
            },
        );
        let copy = inner.clone();
        let archive_copy = archive.clone();
        let dir = temp.0.clone();
        tokio::task::spawn_blocking(move || extract(&copy, &archive_copy, &dir))
            .await
            .map_err(|_| "Local model extraction failed")??;
        if std::fs::remove_dir_all(&partial).is_err() {
            tracing::warn!("Local model partial download cleanup failed");
        }
        cancelled(inner)?;
        emit(
            inner,
            LocalModelState::Downloading {
                stage: "vad".into(),
                downloaded: inner.spec.archive.size,
                total,
            },
        );
        fetch(
            inner,
            client,
            mirror,
            &inner.spec.vad,
            &temp.0.join(inner.spec.vad.name),
            inner.spec.archive.size,
            "vad",
            false,
        )
        .await?;
        cancelled(inner)?;
        tracing::info!("Local model verified");
        emit(
            inner,
            LocalModelState::Downloading {
                stage: "installing".into(),
                downloaded: total,
                total,
            },
        );
        let files = installed_files(&inner.spec)
            .into_iter()
            .map(|f| ManifestFile {
                name: f.name.into(),
                size: f.size,
                sha256: f.sha256.into(),
            })
            .collect();
        let manifest = Manifest {
            model_id: inner.spec.id.into(),
            files,
            installed_at: chrono::Utc::now().to_rfc3339(),
        };
        let json = serde_json::to_vec(&manifest).map_err(|_| "Local model manifest failed")?;
        std::fs::write(temp.0.join("manifest.json"), json).map_err(io_error)?;
        let mut committed = inner.committed.lock().unwrap_or_else(|e| e.into_inner());
        cancelled(inner)?;
        let final_dir = inner.root.join(inner.spec.id);
        if final_dir.exists() {
            (inner.unload)();
            std::fs::remove_dir_all(&final_dir).map_err(io_error)?;
        }
        std::fs::rename(&temp.0, final_dir).map_err(io_error)?;
        *committed = true;
        Ok(())
    }
    #[cfg(test)]
    mod tests {
        use super::*;
        use std::sync::atomic::AtomicUsize;
        use tokio::io::{AsyncReadExt, AsyncWriteExt};

        fn digest(bytes: &[u8]) -> &'static str {
            Box::leak(format!("{:x}", Sha256::digest(bytes)).into_boxed_str())
        }
        const FILES: [(&str, &[u8]); 6] = [
            ("conv_frontend.onnx", b"conv"),
            ("encoder.int8.onnx", b"encoder"),
            ("decoder.int8.onnx", b"decoder"),
            ("tokenizer/merges.txt", b"merges"),
            ("tokenizer/tokenizer_config.json", b"config"),
            ("tokenizer/vocab.json", b"vocab"),
        ];
        fn archive() -> Vec<u8> {
            let encoder = bzip2::write::BzEncoder::new(Vec::new(), bzip2::Compression::best());
            let mut tar = tar::Builder::new(encoder);
            let named: Vec<(String, &[u8])> = FILES
                .iter()
                .map(|(name, bytes)| (format!("top/{name}"), *bytes))
                .chain([("top/junk".to_string(), &b"junk"[..])])
                .collect();
            for (name, bytes) in named {
                let mut header = tar::Header::new_gnu();
                header.set_size(bytes.len() as u64);
                header.set_mode(0o644);
                header.set_cksum();
                tar.append_data(&mut header, &name, bytes).unwrap();
            }
            tar.into_inner().unwrap().finish().unwrap()
        }
        async fn server(archive: Vec<u8>, vad: Vec<u8>, status: u16, slow: bool) -> String {
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let addr = listener.local_addr().unwrap();
            tokio::spawn(async move {
                loop {
                    let Ok((mut socket, _)) = listener.accept().await else {
                        break;
                    };
                    let archive = archive.clone();
                    let vad = vad.clone();
                    tokio::spawn(async move {
                        let mut request = [0; 4096];
                        let Ok(n) = socket.read(&mut request).await else {
                            return;
                        };
                        let body = if String::from_utf8_lossy(&request[..n]).contains("/vad") {
                            vad
                        } else {
                            archive
                        };
                        let header = format!(
                            "HTTP/1.1 {} test\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                            status,
                            body.len()
                        );
                        if socket.write_all(header.as_bytes()).await.is_err() {
                            return;
                        }
                        if slow {
                            for byte in body {
                                if socket.write_all(&[byte]).await.is_err() {
                                    return;
                                }
                                tokio::time::sleep(Duration::from_millis(30)).await;
                            }
                        } else {
                            let _ = socket.write_all(&body).await;
                        }
                    });
                }
            });
            format!("http://{addr}")
        }
        /// Serves `archive` at `/archive` and a three-byte `/vad`. Honors `Range` requests when
        /// `honor_range` is set. The first archive response is cut after `cut_first` bytes (the
        /// connection then closes), which the client sees as an interrupted download. Every
        /// `Range` header received for the archive is recorded.
        async fn range_server(
            archive: Vec<u8>,
            cut_first: Option<usize>,
            honor_range: bool,
        ) -> (String, Arc<Mutex<Vec<Option<String>>>>) {
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let addr = listener.local_addr().unwrap();
            let seen = Arc::new(Mutex::new(Vec::new()));
            let log = seen.clone();
            tokio::spawn(async move {
                loop {
                    let Ok((mut socket, _)) = listener.accept().await else {
                        break;
                    };
                    let archive = archive.clone();
                    let log = log.clone();
                    tokio::spawn(async move {
                        let mut request = [0; 4096];
                        let Ok(n) = socket.read(&mut request).await else {
                            return;
                        };
                        let text = String::from_utf8_lossy(&request[..n]).to_string();
                        if text.contains("/vad") {
                            let _ = socket
                                .write_all(
                                    b"HTTP/1.1 200 test\r\nContent-Length: 3\r\nConnection: close\r\n\r\nvad",
                                )
                                .await;
                            return;
                        }
                        let range = text.lines().find_map(|l| {
                            l.to_ascii_lowercase()
                                .strip_prefix("range: bytes=")
                                .map(|v| v.trim_end_matches('-').to_string())
                        });
                        let first = {
                            let mut seen = log.lock().unwrap();
                            seen.push(range.clone());
                            seen.len() == 1
                        };
                        let start = match (&range, honor_range) {
                            (Some(r), true) => r.parse::<usize>().unwrap_or(0),
                            _ => 0,
                        };
                        let body = &archive[start..];
                        let header = if start > 0 {
                            format!(
                                "HTTP/1.1 206 test\r\nContent-Length: {}\r\nContent-Range: bytes {}-{}/{}\r\nConnection: close\r\n\r\n",
                                body.len(),
                                start,
                                archive.len() - 1,
                                archive.len()
                            )
                        } else {
                            format!(
                                "HTTP/1.1 200 test\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                                body.len()
                            )
                        };
                        if socket.write_all(header.as_bytes()).await.is_err() {
                            return;
                        }
                        match cut_first.filter(|_| first) {
                            Some(n) => {
                                let _ = socket.write_all(&body[..n.min(body.len())]).await;
                                let _ = socket.shutdown().await;
                            }
                            None => {
                                let _ = socket.write_all(body).await;
                            }
                        }
                    });
                }
            });
            (format!("http://{addr}"), seen)
        }
        fn partial_file(root: &Path) -> PathBuf {
            root.join(format!(".partial-{MODEL_DIR_NAME}"))
                .join("archive")
        }
        fn files_under(root: &Path) -> Vec<PathBuf> {
            let mut found = Vec::new();
            let mut pending = vec![root.to_path_buf()];
            while let Some(dir) = pending.pop() {
                for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
                    if entry.file_type().unwrap().is_dir() {
                        pending.push(entry.path());
                    } else {
                        found.push(entry.path());
                    }
                }
            }
            found
        }
        fn temp_dirs(root: &Path) -> usize {
            std::fs::read_dir(root)
                .unwrap()
                .flatten()
                .filter(|e| e.file_name().to_string_lossy().starts_with(".download-"))
                .count()
        }
        fn fixture(
            root: PathBuf,
            base: &str,
            archive: &[u8],
            report: Arc<Report>,
            unload: Arc<dyn Fn() + Send + Sync>,
        ) -> LocalModelManager {
            let url = |suffix: &str| -> &'static str {
                Box::leak(format!("{base}/{suffix}").into_boxed_str())
            };
            let spec = ModelSpec {
                id: MODEL_DIR_NAME,
                archive: FileSpec {
                    name: "archive",
                    url: url("archive"),
                    size: archive.len() as u64,
                    sha256: digest(archive),
                },
                files: FILES
                    .iter()
                    .map(|(name, bytes)| FileSpec {
                        name,
                        url: "",
                        size: bytes.len() as u64,
                        sha256: digest(bytes),
                    })
                    .collect(),
                vad: FileSpec {
                    name: "vad",
                    url: url("vad"),
                    size: 3,
                    sha256: digest(b"vad"),
                },
            };
            // The installed file name is fixed; the fixture server uses this same route.
            let mut spec = spec;
            spec.vad.name = "silero_vad.onnx";
            LocalModelManager::with_spec(root, spec, report, unload)
        }
        fn root() -> PathBuf {
            std::env::temp_dir().join(format!("penfall-model-test-{}", uuid::Uuid::new_v4()))
        }
        async fn finish(manager: &LocalModelManager) -> LocalModelState {
            for _ in 0..300 {
                let state = manager.status();
                if !matches!(state, LocalModelState::Downloading { .. }) {
                    return state;
                }
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
            panic!("download did not finish")
        }
        fn installed(root: &Path) {
            let dir = root.join(MODEL_DIR_NAME);
            for (name, bytes) in FILES {
                assert_eq!(std::fs::read(dir.join(name)).unwrap(), bytes);
            }
            assert!(!root.join(format!(".partial-{MODEL_DIR_NAME}")).exists());
            assert_eq!(temp_dirs(root), 0);
        }
        #[tokio::test]
        async fn dropped_connection_resumes_after_the_bytes_already_received() {
            let root = root();
            let bytes = archive();
            let (base, seen) = range_server(bytes.clone(), Some(bytes.len() / 2), true).await;
            let events = Arc::new(Mutex::new(Vec::new()));
            let capture = events.clone();
            let manager = fixture(
                root.clone(),
                &base,
                &bytes,
                Arc::new(move |s| capture.lock().unwrap().push(s)),
                Arc::new(|| ()),
            );
            manager
                .start(reqwest::Client::new(), String::new())
                .await
                .unwrap();
            assert_eq!(finish(&manager).await, LocalModelState::Ready);
            installed(&root);
            let seen = seen.lock().unwrap().clone();
            assert_eq!(seen.len(), 2);
            assert_eq!(seen[0], None);
            let resumed_at: usize = seen[1].clone().unwrap().parse().unwrap();
            assert!(resumed_at > 0 && resumed_at < bytes.len());
            let values: Vec<_> = events
                .lock()
                .unwrap()
                .iter()
                .filter_map(|s| match s {
                    LocalModelState::Downloading { downloaded, .. } => Some(*downloaded),
                    _ => None,
                })
                .collect();
            assert!(values.windows(2).all(|pair| pair[0] <= pair[1]));
            std::fs::remove_dir_all(root).unwrap();
        }
        #[tokio::test]
        async fn server_that_ignores_range_restarts_from_the_beginning() {
            let root = root();
            let bytes = archive();
            let (base, seen) = range_server(bytes.clone(), Some(bytes.len() / 2), false).await;
            let manager = fixture(
                root.clone(),
                &base,
                &bytes,
                Arc::new(|_| ()),
                Arc::new(|| ()),
            );
            manager
                .start(reqwest::Client::new(), String::new())
                .await
                .unwrap();
            assert_eq!(finish(&manager).await, LocalModelState::Ready);
            installed(&root);
            assert_eq!(seen.lock().unwrap().len(), 2);
            assert!(seen.lock().unwrap()[1].is_some());
            std::fs::remove_dir_all(root).unwrap();
        }
        #[tokio::test]
        async fn cancelled_download_continues_in_a_later_start() {
            let root = root();
            let bytes = archive();
            let slow = server(bytes.clone(), b"vad".to_vec(), 200, true).await;
            let first = fixture(
                root.clone(),
                &slow,
                &bytes,
                Arc::new(|_| ()),
                Arc::new(|| ()),
            );
            first
                .start(reqwest::Client::new(), String::new())
                .await
                .unwrap();
            tokio::time::sleep(Duration::from_millis(300)).await;
            first.cancel();
            assert_eq!(finish(&first).await, LocalModelState::NotDownloaded);
            let kept = partial_file(&root).metadata().unwrap().len();
            assert!(kept > 0 && kept < bytes.len() as u64);
            let (base, seen) = range_server(bytes.clone(), None, true).await;
            let second = fixture(
                root.clone(),
                &base,
                &bytes,
                Arc::new(|_| ()),
                Arc::new(|| ()),
            );
            second
                .start(reqwest::Client::new(), String::new())
                .await
                .unwrap();
            assert_eq!(finish(&second).await, LocalModelState::Ready);
            installed(&root);
            assert_eq!(seen.lock().unwrap()[0], Some(kept.to_string()));
            std::fs::remove_dir_all(root).unwrap();
        }
        #[tokio::test]
        async fn corrupted_partial_fails_the_checksum_and_is_discarded() {
            let root = root();
            let bytes = archive();
            let partial = partial_file(&root);
            std::fs::create_dir_all(partial.parent().unwrap()).unwrap();
            let mut bad = bytes[..bytes.len() / 2].to_vec();
            bad[0] ^= 1;
            std::fs::write(&partial, bad).unwrap();
            let (base, seen) = range_server(bytes.clone(), None, true).await;
            let manager = fixture(
                root.clone(),
                &base,
                &bytes,
                Arc::new(|_| ()),
                Arc::new(|| ()),
            );
            manager
                .start(reqwest::Client::new(), String::new())
                .await
                .unwrap();
            assert!(
                matches!(finish(&manager).await, LocalModelState::Failed { reason } if reason.contains("checksum"))
            );
            assert!(!partial.exists());
            assert!(seen.lock().unwrap()[0].is_some());
            manager
                .start(reqwest::Client::new(), String::new())
                .await
                .unwrap();
            assert_eq!(finish(&manager).await, LocalModelState::Ready);
            installed(&root);
            assert_eq!(seen.lock().unwrap()[1], None);
            std::fs::remove_dir_all(root).unwrap();
        }
        #[tokio::test]
        async fn partial_longer_than_the_archive_is_discarded() {
            let root = root();
            let bytes = archive();
            let partial = partial_file(&root);
            std::fs::create_dir_all(partial.parent().unwrap()).unwrap();
            std::fs::write(&partial, vec![7u8; bytes.len() + 10]).unwrap();
            let (base, seen) = range_server(bytes.clone(), None, true).await;
            let manager = fixture(
                root.clone(),
                &base,
                &bytes,
                Arc::new(|_| ()),
                Arc::new(|| ()),
            );
            manager
                .start(reqwest::Client::new(), String::new())
                .await
                .unwrap();
            assert_eq!(finish(&manager).await, LocalModelState::Ready);
            installed(&root);
            assert_eq!(seen.lock().unwrap()[0], None);
            std::fs::remove_dir_all(root).unwrap();
        }
        #[tokio::test]
        async fn complete_partial_is_verified_without_downloading_again() {
            let root = root();
            let bytes = archive();
            let partial = partial_file(&root);
            std::fs::create_dir_all(partial.parent().unwrap()).unwrap();
            std::fs::write(&partial, &bytes).unwrap();
            let (base, seen) = range_server(bytes.clone(), None, true).await;
            let manager = fixture(
                root.clone(),
                &base,
                &bytes,
                Arc::new(|_| ()),
                Arc::new(|| ()),
            );
            manager
                .start(reqwest::Client::new(), String::new())
                .await
                .unwrap();
            assert_eq!(finish(&manager).await, LocalModelState::Ready);
            installed(&root);
            assert!(seen.lock().unwrap().is_empty());
            std::fs::remove_dir_all(root).unwrap();
        }
        #[tokio::test]
        async fn deleting_the_model_removes_the_partial_download() {
            let root = root();
            let partial = partial_file(&root);
            std::fs::create_dir_all(partial.parent().unwrap()).unwrap();
            std::fs::write(&partial, b"half").unwrap();
            let manager = fixture(
                root.clone(),
                "http://127.0.0.1",
                &[],
                Arc::new(|_| ()),
                Arc::new(|| ()),
            );
            manager.delete().await.unwrap();
            assert!(!partial.parent().unwrap().exists());
            std::fs::remove_dir_all(root).unwrap();
        }
        #[test]
        fn old_partial_downloads_are_cleaned_and_recent_ones_stay() {
            let root = root();
            let old = root.join(".partial-old");
            let recent = root.join(".partial-recent");
            for dir in [&old, &recent] {
                std::fs::create_dir_all(dir).unwrap();
                std::fs::write(dir.join("archive"), b"half").unwrap();
            }
            let long_ago = std::time::SystemTime::now() - Duration::from_secs(8 * 24 * 3600);
            std::fs::File::open(old.join("archive"))
                .unwrap()
                .set_modified(long_ago)
                .unwrap();
            std::fs::File::open(&old)
                .unwrap()
                .set_modified(long_ago)
                .unwrap();
            clean_stale(&root).unwrap();
            assert!(!old.exists());
            assert!(recent.join("archive").exists());
            std::fs::remove_dir_all(root).unwrap();
        }
        #[test]
        fn mirror_validation() {
            assert!(validate_mirror("").is_ok());
            assert!(validate_mirror("https://example.com/models/").is_ok());
            for bad in [
                "http://example.com",
                "garbage",
                "https://user:secret@example.com",
                "https://example.com/?a=1",
            ] {
                assert!(validate_mirror(bad).is_err());
            }
        }
        #[tokio::test]
        async fn install_restart_delete_and_progress() {
            let root = root();
            let bytes = archive();
            let base = server(bytes.clone(), b"vad".to_vec(), 200, false).await;
            let events = Arc::new(Mutex::new(Vec::new()));
            let capture = events.clone();
            let count = Arc::new(AtomicUsize::new(0));
            let hook = count.clone();
            let manager = fixture(
                root.clone(),
                &base,
                &bytes,
                Arc::new(move |s| capture.lock().unwrap().push(s)),
                Arc::new(move || {
                    hook.fetch_add(1, Ordering::SeqCst);
                }),
            );
            manager
                .start(reqwest::Client::new(), String::new())
                .await
                .unwrap();
            assert_eq!(finish(&manager).await, LocalModelState::Ready);
            let dir = root.join(MODEL_DIR_NAME);
            for (name, bytes) in FILES {
                assert_eq!(std::fs::read(dir.join(name)).unwrap(), bytes);
            }
            assert_eq!(std::fs::read(dir.join("silero_vad.onnx")).unwrap(), b"vad");
            assert!(!dir.join("top").exists());
            assert!(!dir.join("archive").exists());
            let manifest: Manifest =
                serde_json::from_slice(&std::fs::read(dir.join("manifest.json")).unwrap()).unwrap();
            assert_eq!(manifest.model_id, MODEL_DIR_NAME);
            assert_eq!(manifest.files.len(), 7);
            assert_eq!(std::fs::read_dir(&root).unwrap().count(), 1);
            let values: Vec<_> = events
                .lock()
                .unwrap()
                .iter()
                .filter_map(|s| match s {
                    LocalModelState::Downloading { downloaded, .. } => Some(*downloaded),
                    _ => None,
                })
                .collect();
            assert!(values.windows(2).all(|pair| pair[0] <= pair[1]));
            assert_eq!(*values.last().unwrap(), bytes.len() as u64 + 3);
            let restarted = fixture(
                root.clone(),
                &base,
                &bytes,
                Arc::new(|_| ()),
                Arc::new(|| ()),
            );
            assert_eq!(restarted.status(), LocalModelState::Ready);
            std::fs::write(dir.join("tokenizer/vocab.json"), b"bad").unwrap();
            assert_eq!(restarted.status(), LocalModelState::NotDownloaded);
            std::fs::write(dir.join("tokenizer/vocab.json"), b"vocab").unwrap();
            std::fs::remove_file(dir.join("manifest.json")).unwrap();
            assert_eq!(restarted.status(), LocalModelState::NotDownloaded);
            assert_eq!(
                manager.delete().await.unwrap(),
                LocalModelState::NotDownloaded
            );
            assert_eq!(count.load(Ordering::SeqCst), 1);
            assert!(!dir.exists());
            std::fs::remove_dir_all(root).unwrap();
        }
        #[tokio::test]
        async fn bad_checksum_and_cancel_cleanup() {
            let root = root();
            let bytes = archive();
            let mut bad = bytes.clone();
            bad[0] ^= 1;
            let base = server(bad, b"vad".to_vec(), 200, false).await;
            let manager = fixture(
                root.clone(),
                &base,
                &bytes,
                Arc::new(|_| ()),
                Arc::new(|| ()),
            );
            manager
                .start(reqwest::Client::new(), String::new())
                .await
                .unwrap();
            assert!(
                matches!(finish(&manager).await, LocalModelState::Failed { reason } if reason.contains("checksum"))
            );
            assert!(files_under(&root).is_empty());
            assert_eq!(temp_dirs(&root), 0);
            let slow = server(bytes.clone(), b"vad".to_vec(), 200, true).await;
            let manager = fixture(
                root.clone(),
                &slow,
                &bytes,
                Arc::new(|_| ()),
                Arc::new(|| ()),
            );
            manager
                .start(reqwest::Client::new(), String::new())
                .await
                .unwrap();
            assert!(manager
                .start(reqwest::Client::new(), String::new())
                .await
                .unwrap_err()
                .contains("already downloading"));
            tokio::time::sleep(Duration::from_millis(100)).await;
            manager.cancel();
            assert_eq!(finish(&manager).await, LocalModelState::NotDownloaded);
            // Cancelling keeps the bytes already downloaded so the next start can continue.
            assert_eq!(temp_dirs(&root), 0);
            assert!(partial_file(&root).metadata().unwrap().len() > 0);
            std::fs::remove_dir_all(root).unwrap();
        }
        #[tokio::test]
        async fn mirror_fallback_still_requires_checksum() {
            let root = root();
            std::fs::create_dir_all(&root).unwrap();
            let bytes = archive();
            let primary = server(bytes.clone(), b"vad".to_vec(), 500, false).await;
            let mirror = server(bytes.clone(), b"vad".to_vec(), 200, false).await;
            let manager = fixture(
                root.clone(),
                &primary,
                &bytes,
                Arc::new(|_| ()),
                Arc::new(|| ()),
            );
            let file = root.join("download");
            fetch(
                &manager.0,
                &reqwest::Client::new(),
                &mirror,
                &manager.0.spec.archive,
                &file,
                0,
                "model",
                false,
            )
            .await
            .unwrap();
            assert_eq!(std::fs::read(&file).unwrap(), bytes);
            let mut altered = bytes.clone();
            altered[0] ^= 1;
            let bad_mirror = server(altered, b"vad".to_vec(), 200, false).await;
            assert!(fetch(
                &manager.0,
                &reqwest::Client::new(),
                &bad_mirror,
                &manager.0.spec.archive,
                &file,
                0,
                "model",
                false
            )
            .await
            .unwrap_err()
            .contains("checksum"));
            std::fs::remove_dir_all(root).unwrap();
        }
        #[tokio::test]
        async fn short_body_fails_and_keeps_the_partial_download() {
            let root = root();
            let bytes = archive();
            let base = server(
                bytes[..bytes.len() / 2].to_vec(),
                b"vad".to_vec(),
                200,
                false,
            )
            .await;
            let manager = fixture(
                root.clone(),
                &base,
                &bytes,
                Arc::new(|_| ()),
                Arc::new(|| ()),
            );
            manager
                .start(reqwest::Client::new(), String::new())
                .await
                .unwrap();
            assert!(
                matches!(finish(&manager).await, LocalModelState::Failed { reason } if reason.contains("size"))
            );
            assert_eq!(temp_dirs(&root), 0);
            assert_eq!(
                partial_file(&root).metadata().unwrap().len(),
                (bytes.len() / 2) as u64
            );
            std::fs::remove_dir_all(root).unwrap();
        }
        #[tokio::test]
        async fn deleting_during_download_waits_for_cleanup() {
            let root = root();
            let bytes = archive();
            let base = server(bytes.clone(), b"vad".to_vec(), 200, true).await;
            let count = Arc::new(AtomicUsize::new(0));
            let hook = count.clone();
            let manager = fixture(
                root.clone(),
                &base,
                &bytes,
                Arc::new(|_| ()),
                Arc::new(move || {
                    hook.fetch_add(1, Ordering::SeqCst);
                }),
            );
            manager
                .start(reqwest::Client::new(), String::new())
                .await
                .unwrap();
            assert_eq!(
                manager.delete().await.unwrap(),
                LocalModelState::NotDownloaded
            );
            assert_eq!(count.load(Ordering::SeqCst), 1);
            assert_eq!(std::fs::read_dir(&root).unwrap().count(), 0);
            std::fs::remove_dir_all(root).unwrap();
        }
        #[test]
        fn firered_spec_is_pinned_to_its_own_files() {
            let spec = spec_for(FIRERED_MODEL_DIR_NAME).unwrap();
            assert_eq!(spec.id, FIRERED_MODEL_DIR_NAME);
            assert_ne!(spec.id, pinned_spec().id);
            let names: Vec<_> = spec.files.iter().map(|f| f.name).collect();
            assert_eq!(
                names,
                ["encoder.int8.onnx", "decoder.int8.onnx", "tokens.txt"]
            );
            assert!(spec.archive.url.starts_with(
                "https://github.com/k2-fsa/sherpa-onnx/releases/download/asr-models/"
            ));
            assert!(spec.archive.url.ends_with(spec.archive.name));
            for file in spec.files.iter().chain([&spec.archive, &spec.vad]) {
                assert_eq!(file.sha256.len(), 64, "{}", file.name);
                assert!(file.size > 0, "{}", file.name);
            }
            assert!(spec_for("not-a-model").is_none());
        }
        #[test]
        fn registry_serves_each_model_and_falls_back_to_qwen3() {
            let root = root();
            let models = LocalModels::new(&root, Arc::new(|_, _| ()));
            assert!(models.get(None).is_ok());
            assert!(models.get(Some(MODEL_DIR_NAME)).is_ok());
            assert!(models.get(Some(FIRERED_MODEL_DIR_NAME)).is_ok());
            assert!(models.get(Some("not-a-model")).is_err());
            let dir = |model| models.model_dir(model).unwrap();
            assert!(dir(None).ends_with(MODEL_DIR_NAME));
            assert!(dir(Some(FIRERED_MODEL_DIR_NAME)).ends_with(FIRERED_MODEL_DIR_NAME));
            // A saved name that is not a known model still resolves to Qwen3.
            assert!(dir(Some("not-a-model")).ends_with(MODEL_DIR_NAME));
            assert_eq!(
                models.get(Some(FIRERED_MODEL_DIR_NAME)).unwrap().status(),
                LocalModelState::NotDownloaded
            );
        }
        #[test]
        fn progress_events_say_which_model_they_belong_to() {
            let event = crate::local_models::LocalModelProgress {
                model: FIRERED_MODEL_DIR_NAME.into(),
                state: LocalModelState::Downloading {
                    stage: "model".into(),
                    downloaded: 1,
                    total: 2,
                },
            };
            let json = serde_json::to_value(event).unwrap();
            assert_eq!(json["model"], FIRERED_MODEL_DIR_NAME);
            assert_eq!(json["state"], "downloading");
            assert_eq!(json["downloaded"], 1);
        }
        #[tokio::test]
        async fn only_one_model_downloads_at_a_time() {
            let root = root();
            let bytes = archive();
            let base = server(bytes.clone(), b"vad".to_vec(), 200, true).await;
            let qwen3 = fixture(
                root.clone(),
                &base,
                &bytes,
                Arc::new(|_| ()),
                Arc::new(|| ()),
            );
            let firered = LocalModelManager::with_spec(
                root.clone(),
                firered_spec(),
                Arc::new(|_| ()),
                Arc::new(|| ()),
            );
            let models = LocalModels {
                models: vec![
                    (MODEL_DIR_NAME, qwen3.clone()),
                    (FIRERED_MODEL_DIR_NAME, firered),
                ],
            };
            models
                .start(Some(MODEL_DIR_NAME), reqwest::Client::new(), String::new())
                .await
                .unwrap();
            let second = models
                .start(
                    Some(FIRERED_MODEL_DIR_NAME),
                    reqwest::Client::new(),
                    String::new(),
                )
                .await;
            assert_eq!(second, Err("already downloading".to_string()));
            assert_eq!(
                models.get(Some(FIRERED_MODEL_DIR_NAME)).unwrap().status(),
                LocalModelState::NotDownloaded
            );
            qwen3.delete().await.unwrap();
            std::fs::remove_dir_all(root).unwrap();
        }
        /// Installs FireRedASR2 from the real archive, already on disk as a finished partial
        /// download, so only the small voice-detection file is fetched. Set
        /// `PENFALL_FIRERED_ARCHIVE` to `sherpa-onnx-fire-red-asr2-zh_en-int8-2026-02-26.tar.bz2`.
        #[tokio::test]
        #[ignore]
        async fn real_firered_install_from_a_cached_archive() {
            let Some(archive) = std::env::var_os("PENFALL_FIRERED_ARCHIVE").map(PathBuf::from)
            else {
                eprintln!("PENFALL_FIRERED_ARCHIVE is unset; skipping real install test");
                return;
            };
            let data_dir = root();
            let models = LocalModels::new(&data_dir, Arc::new(|_, _| ()));
            let spec = firered_spec();
            let partial = data_dir
                .join("local-models")
                .join(format!(".partial-{}", spec.id));
            std::fs::create_dir_all(&partial).unwrap();
            std::fs::copy(&archive, partial.join(spec.archive.name)).unwrap();
            let manager = models.get(Some(FIRERED_MODEL_DIR_NAME)).unwrap().clone();
            models
                .start(
                    Some(FIRERED_MODEL_DIR_NAME),
                    reqwest::Client::new(),
                    String::new(),
                )
                .await
                .unwrap();
            for _ in 0..3000 {
                if !matches!(manager.status(), LocalModelState::Downloading { .. }) {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
            assert_eq!(manager.status(), LocalModelState::Ready);
            let dir = manager.model_dir();
            assert!(local_sensevoice::model_files_ready(&dir));
            assert!(dir.join("manifest.json").is_file());
            assert!(!partial.exists());
            assert_eq!(temp_dirs(&data_dir.join("local-models")), 0);
            // The other model is untouched.
            assert_eq!(
                models.get(None).unwrap().status(),
                LocalModelState::NotDownloaded
            );
            assert_eq!(
                manager.delete().await.unwrap(),
                LocalModelState::NotDownloaded
            );
            std::fs::remove_dir_all(data_dir).unwrap();
        }
        #[test]
        fn hostile_archive_does_not_escape_or_supply_required_files() {
            let root = root();
            std::fs::create_dir_all(&root).unwrap();
            let manager = fixture(
                root.clone(),
                "http://127.0.0.1",
                &[],
                Arc::new(|_| ()),
                Arc::new(|| ()),
            );
            let dir = root.join("extract");
            std::fs::create_dir(&dir).unwrap();
            let encoder = bzip2::write::BzEncoder::new(Vec::new(), bzip2::Compression::best());
            let mut tar = tar::Builder::new(encoder);
            for (name, kind, contents) in [
                ("../evil.txt", tar::EntryType::Regular, &b"evil"[..]),
                ("/absolute.txt", tar::EntryType::Regular, &b"evil"[..]),
                ("top/conv_frontend.onnx", tar::EntryType::Symlink, &b""[..]),
                (
                    "top/tokenizer/vocab.json",
                    tar::EntryType::Directory,
                    &b""[..],
                ),
                ("conv_frontend.onnx", tar::EntryType::Regular, &b"conv"[..]),
                (
                    "top/tokenizer/../vocab.json",
                    tar::EntryType::Regular,
                    &b"vocab"[..],
                ),
            ] {
                let mut header = tar::Header::new_gnu();
                header.as_mut_bytes()[..name.len()].copy_from_slice(name.as_bytes());
                header.set_entry_type(kind);
                header.set_size(contents.len() as u64);
                header.set_mode(0o644);
                header.set_cksum();
                tar.append(&header, contents).unwrap();
            }
            let archive = tar.into_inner().unwrap().finish().unwrap();
            let archive_path = root.join("hostile.tar.bz2");
            std::fs::write(&archive_path, archive).unwrap();
            assert!(extract(&manager.0, &archive_path, &dir).is_err());
            assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 0);
            assert!(!root.join("evil.txt").exists());
            assert_eq!(std::fs::read_dir(&root).unwrap().count(), 2);
            std::fs::remove_dir_all(root).unwrap();
        }
        #[test]
        fn duplicate_model_entries_are_rejected() {
            let root = root();
            std::fs::create_dir_all(&root).unwrap();
            let manager = fixture(
                root.clone(),
                "http://127.0.0.1",
                &[],
                Arc::new(|_| ()),
                Arc::new(|| ()),
            );
            let dir = root.join("extract");
            std::fs::create_dir(&dir).unwrap();
            let encoder = bzip2::write::BzEncoder::new(Vec::new(), bzip2::Compression::best());
            let mut tar = tar::Builder::new(encoder);
            for name in ["first/conv_frontend.onnx", "second/conv_frontend.onnx"] {
                let mut header = tar::Header::new_gnu();
                header.set_size(4);
                header.set_mode(0o644);
                header.set_cksum();
                tar.append_data(&mut header, name, &b"conv"[..]).unwrap();
            }
            let archive_path = root.join("duplicate.tar.bz2");
            std::fs::write(&archive_path, tar.into_inner().unwrap().finish().unwrap()).unwrap();
            assert!(extract(&manager.0, &archive_path, &dir)
                .unwrap_err()
                .contains("Duplicate"));
            std::fs::remove_dir_all(root).unwrap();
        }
        #[test]
        fn removes_stale_directories() {
            let root = root();
            std::fs::create_dir_all(root.join(".download-old")).unwrap();
            std::fs::create_dir_all(root.join("keep")).unwrap();
            clean_stale(&root).unwrap();
            assert!(!root.join(".download-old").exists());
            assert!(root.join("keep").exists());
            std::fs::remove_dir_all(root).unwrap();
        }
        #[test]
        fn disk_status_requires_pinned_manifest_and_file_sizes() {
            let root = root();
            let bytes = archive();
            let manager = fixture(
                root.clone(),
                "http://127.0.0.1",
                &bytes,
                Arc::new(|_| ()),
                Arc::new(|| ()),
            );
            let dir = root.join(MODEL_DIR_NAME);
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::create_dir_all(dir.join("tokenizer")).unwrap();
            for (name, contents) in FILES.into_iter().chain([("silero_vad.onnx", &b"vad"[..])]) {
                std::fs::write(dir.join(name), contents).unwrap();
            }
            assert_eq!(manager.status(), LocalModelState::NotDownloaded);
            let files = installed_files(&manager.0.spec)
                .into_iter()
                .map(|f| ManifestFile {
                    name: f.name.into(),
                    size: f.size,
                    sha256: f.sha256.into(),
                })
                .collect();
            let manifest = Manifest {
                model_id: MODEL_DIR_NAME.into(),
                files,
                installed_at: "test".into(),
            };
            std::fs::write(
                dir.join("manifest.json"),
                serde_json::to_vec(&manifest).unwrap(),
            )
            .unwrap();
            assert_eq!(manager.status(), LocalModelState::Ready);
            let restarted = fixture(
                root.clone(),
                "http://127.0.0.1",
                &bytes,
                Arc::new(|_| ()),
                Arc::new(|| ()),
            );
            assert_eq!(restarted.status(), LocalModelState::Ready);
            std::fs::write(dir.join("decoder.int8.onnx"), b"short").unwrap();
            assert_eq!(restarted.status(), LocalModelState::NotDownloaded);
            std::fs::remove_dir_all(root).unwrap();
        }

        #[test]
        fn ready_fallback_returns_none_when_no_model_is_installed() {
            let data = std::env::temp_dir()
                .join(format!("penfall-fallback-empty-{}", uuid::Uuid::new_v4()));
            std::fs::create_dir_all(&data).unwrap();
            let models = LocalModels::new(&data, Arc::new(|_, _| ()));
            assert!(models.ready_fallback(None).is_none());
            assert!(models
                .ready_fallback(Some(FIRERED_MODEL_DIR_NAME))
                .is_none());
            std::fs::remove_dir_all(data).unwrap();
        }
    }
}
#[cfg(target_os = "macos")]
pub use macos::{LocalModelManager, LocalModels};

/// The directory the local provider loads its model from, for `provider` only. `model` is the
/// model name saved for that provider; without one the Qwen3 model is used.
pub fn model_dir_for(
    app: &tauri::AppHandle,
    provider: &str,
    model: Option<&str>,
) -> Option<String> {
    #[cfg(target_os = "macos")]
    if provider == crate::stt::config::LOCAL_SENSEVOICE_PROVIDER {
        use tauri::Manager;
        return app
            .state::<LocalModels>()
            .model_dir(model)
            .map(|dir| dir.to_string_lossy().into_owned());
    }
    let _ = (app, provider, model);
    None
}

/// Returns `(model_id, model_dir)` for an installed ready local model that can rescue a failed
/// cloud STT dictation without requiring the user to speak again.
pub fn ready_fallback_model(
    app: &tauri::AppHandle,
    preferred_model: Option<&str>,
) -> Option<(&'static str, String)> {
    #[cfg(target_os = "macos")]
    {
        use tauri::Manager;
        app.try_state::<LocalModels>()
            .and_then(|models| models.ready_fallback(preferred_model))
            .map(|(id, dir)| (id, dir.to_string_lossy().into_owned()))
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = (app, preferred_model);
        None
    }
}

/// False for a model that outputs no punctuation (FireRedASR2); polish adds it.
pub fn recognizer_writes_punctuation(provider: &str, model: Option<&str>) -> bool {
    !(provider == crate::stt::config::LOCAL_SENSEVOICE_PROVIDER
        && model == Some(crate::stt::config::LOCAL_FIREREDASR_MODEL_ID))
}

/// Sent as `local-model:progress`: which model the state belongs to, then the state itself.
#[derive(Clone, Debug, Serialize)]
pub struct LocalModelProgress {
    pub model: String,
    #[serde(flatten)]
    pub state: LocalModelState,
}
