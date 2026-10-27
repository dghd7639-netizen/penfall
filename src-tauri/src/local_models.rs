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
    use crate::stt::local_sensevoice::{self, MODEL_DIR_NAME};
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
        model: FileSpec,
        tokens: FileSpec,
        vad: FileSpec,
    }
    fn pinned_spec() -> ModelSpec {
        ModelSpec {
            id: MODEL_DIR_NAME,
            archive: FileSpec { name: "sherpa-onnx-sense-voice-zh-en-ja-ko-yue-int8-2024-07-17.tar.bz2", url: "https://github.com/k2-fsa/sherpa-onnx/releases/download/asr-models/sherpa-onnx-sense-voice-zh-en-ja-ko-yue-int8-2024-07-17.tar.bz2", size: 163002883, sha256: "7d1efa2138a65b0b488df37f8b89e3d91a60676e416f515b952358d83dfd347e" },
            model: FileSpec { name: "model.int8.onnx", url: "", size: 239233841, sha256: "c71f0ce00bec95b07744e116345e33d8cbbe08cef896382cf907bf4b51a2cd51" },
            tokens: FileSpec { name: "tokens.txt", url: "", size: 315894, sha256: "f449eb28dc567533d7fa59be34e2abca8784f771850c78a47fb731a31429a1dc" },
            vad: FileSpec { name: "silero_vad.onnx", url: "https://github.com/k2-fsa/sherpa-onnx/releases/download/asr-models/silero_vad.onnx", size: 643854, sha256: "9e2449e1087496d8d4caba907f23e0bd3f78d91fa552479bb9c23ac09cbb1fd6" },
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
        let files = [&inner.spec.model, &inner.spec.tokens, &inner.spec.vad];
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
    fn clean_stale(root: &Path) -> Result<(), String> {
        let entries = match std::fs::read_dir(root) {
            Ok(entries) => entries,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            Err(e) => return Err(io_error(e)),
        };
        for entry in entries {
            let entry = entry.map_err(io_error)?;
            if entry
                .file_name()
                .to_string_lossy()
                .starts_with(".download-")
                && entry.file_type().map_err(io_error)?.is_dir()
            {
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
        pub fn new(data_dir: &Path, report: Arc<Report>) -> Self {
            let root = local_sensevoice::default_model_dir(data_dir)
                .parent()
                .unwrap()
                .to_path_buf();
            if clean_stale(&root).is_err() {
                tracing::warn!("Local model temporary directory cleanup failed");
            }
            Self::with_spec(
                root,
                pinned_spec(),
                report,
                Arc::new(local_sensevoice::unload_now),
            )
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
            let dir = self.0.root.join(self.0.spec.id);
            match std::fs::remove_dir_all(dir) {
                Ok(()) => (),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => (),
                Err(e) => return Err(io_error(e)),
            }
            emit(&self.0, LocalModelState::NotDownloaded);
            tracing::info!("Local model deleted");
            Ok(LocalModelState::NotDownloaded)
        }
    }
    async fn fetch(
        inner: &Inner,
        client: &reqwest::Client,
        mirror: &str,
        spec: &FileSpec,
        path: &Path,
        base: u64,
        stage: &str,
    ) -> Result<(), String> {
        let mut last = "Local model download failed".to_string();
        for url in std::iter::once(spec.url.to_string()).chain(
            (!mirror.is_empty()).then(|| format!("{}/{}", mirror.trim_end_matches('/'), spec.name)),
        ) {
            cancelled(inner)?;
            let result = fetch_once(inner, client, &url, spec, path, base, stage).await;
            match result {
                Ok(()) => return Ok(()),
                Err(e) => {
                    cancelled(inner)?;
                    if e.starts_with("Local model:") {
                        return Err(e);
                    }
                    last = e;
                }
            }
        }
        Err(last)
    }
    async fn fetch_once(
        inner: &Inner,
        client: &reqwest::Client,
        url: &str,
        spec: &FileSpec,
        path: &Path,
        base: u64,
        stage: &str,
    ) -> Result<(), String> {
        let response = tokio::time::timeout(
            Duration::from_secs(30),
            client.get(url).timeout(Duration::from_secs(86400)).send(),
        )
        .await
        .map_err(|_| "Local model connection timed out".to_string())?
        .map_err(|_| "Local model connection failed".to_string())?;
        if !response.status().is_success() {
            return Err(format!(
                "Local model server returned HTTP {}",
                response.status().as_u16()
            ));
        }
        let mut file = std::fs::File::create(path).map_err(io_error)?;
        let mut stream = response.bytes_stream();
        let mut hash = Sha256::new();
        let mut count = 0u64;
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
                        total: inner.spec.archive.size + inner.spec.vad.size,
                    },
                );
                last_emit = Instant::now();
            }
        }
        if count != spec.size {
            return Err("Local model size mismatch".into());
        }
        if format!("{:x}", hash.finalize()) != spec.sha256 {
            return Err("Local model checksum mismatch".into());
        }
        emit(
            inner,
            LocalModelState::Downloading {
                stage: stage.into(),
                downloaded: base + count,
                total: inner.spec.archive.size + inner.spec.vad.size,
            },
        );
        Ok(())
    }
    fn extract(inner: &Inner, archive: &Path, dir: &Path) -> Result<(), String> {
        let file = std::fs::File::open(archive).map_err(io_error)?;
        let mut archive = tar::Archive::new(BzDecoder::new(file));
        let specs = [&inner.spec.model, &inner.spec.tokens];
        let mut found = [false; 2];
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
            let Some(i) = specs
                .iter()
                .position(|s| path.file_name().is_some_and(|n| n == s.name))
            else {
                continue;
            };
            if found[i] {
                return Err("Duplicate file in local model archive".into());
            }
            found[i] = true;
            let mut output = std::fs::File::create(dir.join(specs[i].name)).map_err(io_error)?;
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
        let archive = temp.0.join(inner.spec.archive.name);
        fetch(
            inner,
            client,
            mirror,
            &inner.spec.archive,
            &archive,
            0,
            "model",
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
        std::fs::remove_file(archive).map_err(io_error)?;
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
        let files = [&inner.spec.model, &inner.spec.tokens, &inner.spec.vad]
            .iter()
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
        fn archive() -> Vec<u8> {
            let encoder = bzip2::write::BzEncoder::new(Vec::new(), bzip2::Compression::best());
            let mut tar = tar::Builder::new(encoder);
            for (name, bytes) in [
                ("top/model.int8.onnx", &b"model"[..]),
                ("top/tokens.txt", &b"tokens"[..]),
                ("top/junk", &b"junk"[..]),
            ] {
                let mut header = tar::Header::new_gnu();
                header.set_size(bytes.len() as u64);
                header.set_mode(0o644);
                header.set_cksum();
                tar.append_data(&mut header, name, bytes).unwrap();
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
                model: FileSpec {
                    name: "model.int8.onnx",
                    url: "",
                    size: 5,
                    sha256: digest(b"model"),
                },
                tokens: FileSpec {
                    name: "tokens.txt",
                    url: "",
                    size: 6,
                    sha256: digest(b"tokens"),
                },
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
            assert_eq!(
                std::fs::read(dir.join("model.int8.onnx")).unwrap(),
                b"model"
            );
            assert_eq!(std::fs::read(dir.join("tokens.txt")).unwrap(), b"tokens");
            assert_eq!(std::fs::read(dir.join("silero_vad.onnx")).unwrap(), b"vad");
            assert!(!dir.join("archive").exists());
            let manifest: Manifest =
                serde_json::from_slice(&std::fs::read(dir.join("manifest.json")).unwrap()).unwrap();
            assert_eq!(manifest.model_id, MODEL_DIR_NAME);
            assert_eq!(manifest.files.len(), 3);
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
            std::fs::write(dir.join("tokens.txt"), b"bad").unwrap();
            assert_eq!(restarted.status(), LocalModelState::NotDownloaded);
            std::fs::write(dir.join("tokens.txt"), b"tokens").unwrap();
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
            assert_eq!(std::fs::read_dir(&root).unwrap().count(), 0);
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
            assert_eq!(std::fs::read_dir(&root).unwrap().count(), 0);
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
                "model"
            )
            .await
            .unwrap_err()
            .contains("checksum"));
            std::fs::remove_dir_all(root).unwrap();
        }
        #[tokio::test]
        async fn short_body_fails_and_removes_temporary_directory() {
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
            assert_eq!(std::fs::read_dir(&root).unwrap().count(), 0);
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
                ("model.int8.onnx", tar::EntryType::Symlink, &b""[..]),
                ("tokens.txt", tar::EntryType::Directory, &b""[..]),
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
            for name in ["first/model.int8.onnx", "second/model.int8.onnx"] {
                let mut header = tar::Header::new_gnu();
                header.set_size(5);
                header.set_mode(0o644);
                header.set_cksum();
                tar.append_data(&mut header, name, &b"model"[..]).unwrap();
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
            for (name, contents) in [
                ("model.int8.onnx", &b"model"[..]),
                ("tokens.txt", &b"tokens"[..]),
                ("silero_vad.onnx", &b"vad"[..]),
            ] {
                std::fs::write(dir.join(name), contents).unwrap();
            }
            assert_eq!(manager.status(), LocalModelState::NotDownloaded);
            let files = [
                &manager.0.spec.model,
                &manager.0.spec.tokens,
                &manager.0.spec.vad,
            ]
            .iter()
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
            std::fs::write(dir.join("tokens.txt"), b"short").unwrap();
            assert_eq!(restarted.status(), LocalModelState::NotDownloaded);
            std::fs::remove_dir_all(root).unwrap();
        }
    }
}
#[cfg(target_os = "macos")]
pub use macos::LocalModelManager;
