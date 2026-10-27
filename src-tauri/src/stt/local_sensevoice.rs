use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use async_trait::async_trait;
use sherpa_onnx::{
    OfflineRecognizer, OfflineRecognizerConfig, OfflineSenseVoiceModelConfig, SileroVadModelConfig,
    VadModelConfig, VoiceActivityDetector,
};

use super::{SttConfig, SttProvider, TranscriptEvent};
use crate::error::AppError;

pub const LOCAL_SENSEVOICE_PROVIDER: &str = super::config::LOCAL_SENSEVOICE_PROVIDER;
pub const MODEL_DIR_NAME: &str = "sensevoice-small-int8-2024-07-17";
pub const IDLE_UNLOAD: Duration = Duration::from_secs(600);
const SAMPLE_RATE: usize = 16_000;
const MAX_AUDIO_BYTES: usize = 24 * 1024 * 1024;
const PADDING: usize = 4_800;

pub fn default_model_dir(app_data_dir: &Path) -> PathBuf {
    app_data_dir.join("local-models").join(MODEL_DIR_NAME)
}

pub fn model_files_ready(dir: &Path) -> bool {
    ["model.int8.onnx", "tokens.txt", "silero_vad.onnx"]
        .iter()
        .all(|name| std::fs::metadata(dir.join(name)).is_ok_and(|m| m.is_file() && m.len() > 0))
}

trait LocalAsrEngine: Send + Sync {
    fn transcribe(&self, samples: &[f32]) -> Result<String, String>;
}
trait Segmenter: Send + Sync {
    fn segments(&self, samples: &[f32]) -> Result<Vec<Range<usize>>, String>;
}
struct Loaded {
    engine: Box<dyn LocalAsrEngine>,
    vad: Box<dyn Segmenter>,
}
struct RealEngine(OfflineRecognizer);
impl LocalAsrEngine for RealEngine {
    fn transcribe(&self, samples: &[f32]) -> Result<String, String> {
        let stream = self.0.create_stream();
        stream.accept_waveform(SAMPLE_RATE as i32, samples);
        self.0.decode(&stream);
        stream
            .get_result()
            .map(|r| r.text)
            .ok_or_else(|| "Local recognition failed".into())
    }
}
struct RealVad(PathBuf);
impl Segmenter for RealVad {
    fn segments(&self, samples: &[f32]) -> Result<Vec<Range<usize>>, String> {
        let config = VadModelConfig {
            silero_vad: SileroVadModelConfig {
                model: Some(self.0.to_string_lossy().into_owned()),
                threshold: 0.5,
                min_silence_duration: 0.25,
                min_speech_duration: 0.25,
                window_size: 512,
                max_speech_duration: 30.0,
            },
            sample_rate: SAMPLE_RATE as i32,
            num_threads: 1,
            ..Default::default()
        };
        let vad = VoiceActivityDetector::create(&config, 60.0)
            .ok_or_else(|| "Local voice detection could not be loaded".to_string())?;
        let mut ranges = Vec::new();
        let mut drain = || {
            while let Some(segment) = vad.front() {
                let start = segment.start().max(0) as usize;
                ranges.push(start..start.saturating_add(segment.n().max(0) as usize));
                vad.pop();
            }
        };
        for chunk in samples.chunks(512) {
            vad.accept_waveform(chunk);
            drain();
        }
        vad.flush();
        drain();
        Ok(ranges)
    }
}
fn load_real(dir: &Path) -> Result<Loaded, String> {
    let start = Instant::now();
    let threads = std::thread::available_parallelism().map_or(1, |n| n.get().min(4)) as i32;
    let mut config = OfflineRecognizerConfig::default();
    config.model_config.sense_voice = OfflineSenseVoiceModelConfig {
        model: Some(dir.join("model.int8.onnx").to_string_lossy().into_owned()),
        language: Some("auto".into()),
        use_itn: true,
    };
    config.model_config.tokens = Some(dir.join("tokens.txt").to_string_lossy().into_owned());
    config.model_config.num_threads = threads;
    let engine = OfflineRecognizer::create(&config)
        .ok_or_else(|| "Local recognition model could not be loaded".to_string())?;
    tracing::info!(
        "Local ASR model loaded in {}ms (threads={})",
        start.elapsed().as_millis(),
        threads
    );
    Ok(Loaded {
        engine: Box::new(RealEngine(engine)),
        vad: Box::new(RealVad(dir.join("silero_vad.onnx"))),
    })
}

type Loader = dyn Fn(&Path) -> Result<Loaded, String> + Send + Sync;
struct Entry {
    dir: PathBuf,
    model: Arc<Loaded>,
    used: Instant,
    generation: u64,
}
#[derive(Default)]
struct CacheState {
    entry: Option<Entry>,
    generation: u64,
}
struct Cache {
    state: Mutex<CacheState>,
    load_lock: Mutex<()>,
    loader: Box<Loader>,
    idle: Duration,
    changed: tokio::sync::watch::Sender<u64>,
}
impl Cache {
    fn new(idle: Duration, loader: Box<Loader>) -> Arc<Self> {
        Arc::new(Self {
            state: Mutex::new(CacheState::default()),
            load_lock: Mutex::new(()),
            loader,
            idle,
            changed: tokio::sync::watch::channel(0).0,
        })
    }
    fn get(
        self: &Arc<Self>,
        dir: &Path,
        runtime: &tokio::runtime::Handle,
    ) -> Result<Arc<Loaded>, String> {
        let cached = || {
            let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
            state
                .entry
                .as_mut()
                .filter(|entry| entry.dir == dir)
                .map(|entry| {
                    entry.used = Instant::now();
                    entry.model.clone()
                })
        };
        if let Some(model) = cached() {
            return Ok(model);
        }
        let _loading = self.load_lock.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(model) = cached() {
            return Ok(model);
        }
        if !model_files_ready(dir) {
            return Err("Local recognition model is not downloaded".into());
        }
        let generation_before_load = self
            .state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .generation;
        let model = Arc::new((self.loader)(dir)?);
        let mut changes = self.changed.subscribe();
        let generation = {
            let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
            if state.generation != generation_before_load {
                return Err("Local recognition model was unloaded during loading".into());
            }
            state.generation = state.generation.wrapping_add(1);
            let generation = state.generation;
            state.entry = Some(Entry {
                dir: dir.to_path_buf(),
                model: model.clone(),
                used: Instant::now(),
                generation,
            });
            generation
        };
        self.changed
            .send_modify(|version| *version = version.wrapping_add(1));
        let weak = Arc::downgrade(self);
        runtime.spawn(async move {
            loop {
                let Some(cache) = weak.upgrade() else {
                    return;
                };
                let remaining = {
                    let mut state = cache.state.lock().unwrap_or_else(|e| e.into_inner());
                    let Some(entry) = &state.entry else {
                        return;
                    };
                    if entry.generation != generation {
                        return;
                    }
                    let remaining = cache.idle.saturating_sub(entry.used.elapsed());
                    if remaining.is_zero() {
                        state.entry = None;
                        tracing::info!("Local ASR model unloaded after idle");
                        return;
                    }
                    remaining
                };
                tokio::select! {
                    _ = tokio::time::sleep(remaining) => {},
                    _ = changes.changed() => {},
                }
            }
        });
        Ok(model)
    }
    fn touch(&self, model: &Arc<Loaded>) {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(entry) = &mut state.entry {
            if Arc::ptr_eq(&entry.model, model) {
                entry.used = Instant::now();
            }
        }
    }
    fn unload(&self) {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        state.entry = None;
        state.generation = state.generation.wrapping_add(1);
        self.changed
            .send_modify(|version| *version = version.wrapping_add(1));
    }
}
fn cache() -> &'static Arc<Cache> {
    static CACHE: OnceLock<Arc<Cache>> = OnceLock::new();
    CACHE.get_or_init(|| Cache::new(IDLE_UNLOAD, Box::new(load_real)))
}
pub fn unload_now() {
    cache().unload();
}

fn padded_segments(mut ranges: Vec<Range<usize>>, len: usize) -> Vec<Range<usize>> {
    ranges.sort_by_key(|r| r.start);
    let mut result: Vec<Range<usize>> = Vec::new();
    for r in ranges {
        let start = r.start.min(len).saturating_sub(PADDING);
        let end = r.end.min(len).saturating_add(PADDING).min(len);
        if r.start >= len || r.start >= r.end || start >= end {
            continue;
        }
        if let Some(last) = result.last_mut() {
            if start <= last.end {
                last.end = last.end.max(end);
                continue;
            }
        }
        result.push(start..end);
    }
    result
}
fn is_latin_word_char(c: char) -> bool {
    c.is_ascii_alphanumeric()
        || (c.is_alphabetic()
            && matches!(c as u32, 0x00c0..=0x024f | 0x1e00..=0x1eff | 0xab30..=0xab6f))
}
fn join_texts(texts: impl IntoIterator<Item = String>) -> String {
    let mut result = String::new();
    for text in texts {
        let text = text.trim();
        if text.is_empty() {
            continue;
        }
        if result.chars().last().is_some_and(is_latin_word_char)
            && text.chars().next().is_some_and(is_latin_word_char)
        {
            result.push(' ');
        }
        result.push_str(text);
    }
    result
}
fn decode(model: &Loaded, audio: &[u8]) -> Result<String, String> {
    if audio.len() % 2 != 0 {
        return Err("Local recognition received incomplete PCM audio".into());
    }
    let start = Instant::now();
    let samples: Vec<f32> = audio
        .chunks_exact(2)
        .map(|b| i16::from_le_bytes([b[0], b[1]]) as f32 / 32768.0)
        .collect();
    let segments = padded_segments(model.vad.segments(&samples)?, samples.len());
    let texts = segments
        .iter()
        .map(|r| model.engine.transcribe(&samples[r.clone()]))
        .collect::<Result<Vec<_>, _>>()?;
    let text = join_texts(texts);
    tracing::info!(
        "Local ASR decoded {} segment(s) from {:.1}s of audio in {}ms into {} chars",
        segments.len(),
        samples.len() as f64 / SAMPLE_RATE as f64,
        start.elapsed().as_millis(),
        text.chars().count()
    );
    Ok(text)
}

pub struct LocalSenseVoiceProvider {
    audio: Vec<u8>,
    dir: Option<PathBuf>,
    cache: Arc<Cache>,
    loading: Option<tokio::task::JoinHandle<Result<(), String>>>,
}
impl LocalSenseVoiceProvider {
    pub fn new() -> Self {
        Self::with_cache(cache().clone())
    }
    fn with_cache(cache: Arc<Cache>) -> Self {
        Self {
            audio: Vec::new(),
            dir: None,
            cache,
            loading: None,
        }
    }
}
impl Default for LocalSenseVoiceProvider {
    fn default() -> Self {
        Self::new()
    }
}
#[async_trait]
impl SttProvider for LocalSenseVoiceProvider {
    async fn connect(&mut self, config: &SttConfig) -> Result<(), AppError> {
        self.audio.clear();
        self.dir = None;
        self.loading = None;
        let dir = config
            .model_dir
            .as_deref()
            .map(PathBuf::from)
            .filter(|dir| model_files_ready(dir))
            .ok_or_else(|| AppError::Config("Local recognition model is not downloaded".into()))?;
        if config.sample_rate != SAMPLE_RATE as u32 {
            return Err(AppError::Config(
                "Local recognition requires 16 kHz audio".into(),
            ));
        }
        let cache = self.cache.clone();
        let load_dir = dir.clone();
        let runtime = tokio::runtime::Handle::current();
        self.loading = Some(tokio::task::spawn_blocking(move || {
            cache.get(&load_dir, &runtime).map(|_| ())
        }));
        self.dir = Some(dir);
        Ok(())
    }
    async fn send_audio(&mut self, chunk: &[u8]) -> Result<(), AppError> {
        if chunk.len() > MAX_AUDIO_BYTES.saturating_sub(self.audio.len()) {
            return Err(AppError::Config(
                "Local recognition audio exceeds maximum length".into(),
            ));
        }
        self.audio.extend_from_slice(chunk);
        Ok(())
    }
    async fn recv_transcript(&mut self) -> Result<Option<TranscriptEvent>, AppError> {
        std::future::pending().await
    }
    async fn disconnect(&mut self) -> Result<Option<String>, AppError> {
        let Some(dir) = self.dir.take() else {
            return Ok(None);
        };
        if self.audio.is_empty() {
            return Ok(None);
        }
        if let Some(load) = self.loading.take() {
            load.await
                .map_err(|_| AppError::Config("Local recognition loading task failed".into()))?
                .map_err(|e| {
                    tracing::warn!("Local ASR model load failed");
                    AppError::Config(e)
                })?;
        }
        let audio = std::mem::take(&mut self.audio);
        let cache = self.cache.clone();
        let runtime = tokio::runtime::Handle::current();
        let result = tokio::task::spawn_blocking(move || {
            let model = cache.get(&dir, &runtime)?;
            let result = decode(&model, &audio);
            cache.touch(&model);
            result
        })
        .await
        .map_err(|_| AppError::Config("Local recognition task failed".into()))?;
        result.map(Some).map_err(|e| {
            tracing::warn!("Local ASR decoding failed");
            AppError::Config(e)
        })
    }
    fn name(&self) -> &str {
        "Local SenseVoice"
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    type CapturedAudio = Arc<Mutex<Vec<Vec<f32>>>>;
    type FakeFixture = (Arc<Cache>, CapturedAudio, Arc<AtomicUsize>);
    struct FakeEngine(CapturedAudio);
    impl LocalAsrEngine for FakeEngine {
        fn transcribe(&self, samples: &[f32]) -> Result<String, String> {
            self.0.lock().unwrap().push(samples.to_vec());
            Ok("  hello  ".into())
        }
    }
    struct FakeVad(Vec<Range<usize>>);
    impl Segmenter for FakeVad {
        fn segments(&self, _: &[f32]) -> Result<Vec<Range<usize>>, String> {
            Ok(self.0.clone())
        }
    }
    fn fake_cache(
        ranges: Vec<Range<usize>>,
        seen: Arc<Mutex<Vec<Vec<f32>>>>,
        count: Arc<AtomicUsize>,
        idle: Duration,
    ) -> Arc<Cache> {
        Cache::new(
            idle,
            Box::new(move |_| {
                count.fetch_add(1, Ordering::SeqCst);
                Ok(Loaded {
                    engine: Box::new(FakeEngine(seen.clone())),
                    vad: Box::new(FakeVad(ranges.clone())),
                })
            }),
        )
    }
    struct ModelDir(PathBuf);
    impl ModelDir {
        fn new() -> Self {
            static NEXT: AtomicUsize = AtomicUsize::new(0);
            let path = std::env::temp_dir().join(format!(
                "penfall-local-asr-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            std::fs::create_dir_all(&path).unwrap();
            for name in ["model.int8.onnx", "tokens.txt", "silero_vad.onnx"] {
                std::fs::write(path.join(name), b"fake").unwrap();
            }
            Self(path)
        }
        fn config(&self) -> SttConfig {
            SttConfig {
                model_dir: Some(self.0.to_string_lossy().into_owned()),
                ..Default::default()
            }
        }
    }
    impl Drop for ModelDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }
    fn fake(ranges: Vec<Range<usize>>, idle: Duration) -> FakeFixture {
        let seen = Arc::new(Mutex::new(Vec::new()));
        let count = Arc::new(AtomicUsize::new(0));
        (
            fake_cache(ranges, seen.clone(), count.clone(), idle),
            seen,
            count,
        )
    }
    #[test]
    fn joins_text_by_boundary() {
        for (a, b, expected) in [
            ("你好", "世界", "你好世界"),
            ("你好", "world", "你好world"),
            ("hello", "world", "hello world"),
            ("café", "monde", "café monde"),
            ("Hello.", "World", "Hello.World"),
            ("你好，", "世界", "你好，世界"),
        ] {
            assert_eq!(join_texts([a.into(), " ".into(), b.into()]), expected);
        }
    }
    #[test]
    fn pads_clamps_and_merges_overlaps() {
        assert_eq!(
            padded_segments(vec![100..200, 5000..6000, 19000..20000], 22000),
            vec![0..10800, 14200..22000]
        );
        assert!(padded_segments(std::iter::once(10..10).collect(), 100).is_empty());
    }
    #[tokio::test]
    async fn buffering_conversion_empty_and_no_speech() {
        let dir = ModelDir::new();
        let (cache, seen, _) = fake(std::iter::once(0..3).collect(), IDLE_UNLOAD);
        let mut provider = LocalSenseVoiceProvider::with_cache(cache);
        provider.connect(&dir.config()).await.unwrap();
        assert!(
            tokio::time::timeout(Duration::from_millis(10), provider.recv_transcript())
                .await
                .is_err()
        );
        assert!(provider.disconnect().await.unwrap().is_none());
        provider.connect(&dir.config()).await.unwrap();
        provider.send_audio(&[0, 128, 0]).await.unwrap();
        provider.send_audio(&[0, 255, 127]).await.unwrap();
        assert_eq!(
            provider.disconnect().await.unwrap().as_deref(),
            Some("hello")
        );
        assert_eq!(seen.lock().unwrap()[0], vec![-1.0, 0.0, 32767.0 / 32768.0]);
        let (cache, seen, _) = fake(vec![], IDLE_UNLOAD);
        let mut provider = LocalSenseVoiceProvider::with_cache(cache);
        provider.connect(&dir.config()).await.unwrap();
        provider.send_audio(&[0, 0]).await.unwrap();
        assert_eq!(provider.disconnect().await.unwrap().as_deref(), Some(""));
        assert!(seen.lock().unwrap().is_empty());
    }
    #[tokio::test]
    async fn missing_files_and_capacity() {
        let dir = ModelDir::new();
        assert!(model_files_ready(&dir.0));
        std::fs::write(dir.0.join("tokens.txt"), b"").unwrap();
        assert!(!model_files_ready(&dir.0));
        let mut provider = LocalSenseVoiceProvider::new();
        assert!(provider
            .connect(&dir.config())
            .await
            .unwrap_err()
            .to_string()
            .contains("not downloaded"));
        provider
            .send_audio(&vec![0; MAX_AUDIO_BYTES])
            .await
            .unwrap();
        assert!(provider.send_audio(&[0]).await.is_err());
        assert_eq!(provider.audio.len(), MAX_AUDIO_BYTES);
        assert_eq!(
            default_model_dir(Path::new("/app")),
            Path::new("/app/local-models").join(MODEL_DIR_NAME)
        );
    }
    #[tokio::test]
    async fn cache_reuses_unloads_reloads_and_expires() {
        let dir = ModelDir::new();
        let (cache, _, count) = fake(std::iter::once(0..1).collect(), Duration::from_millis(50));
        let handle = tokio::runtime::Handle::current();
        let a = cache.get(&dir.0, &handle).unwrap();
        let b = cache.get(&dir.0, &handle).unwrap();
        assert!(Arc::ptr_eq(&a, &b));
        assert_eq!(count.load(Ordering::SeqCst), 1);
        cache.unload();
        assert_eq!(a.engine.transcribe(&[0.0]).unwrap(), "  hello  ");
        cache.get(&dir.0, &handle).unwrap();
        assert_eq!(count.load(Ordering::SeqCst), 2);
        tokio::time::sleep(Duration::from_millis(150)).await;
        assert!(cache.state.lock().unwrap().entry.is_none());
        cache.get(&dir.0, &handle).unwrap();
        assert_eq!(count.load(Ordering::SeqCst), 3);
    }
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn concurrent_providers_share_one_load() {
        let dir = ModelDir::new();
        let (cache, seen, count) = fake(std::iter::once(0..1).collect(), IDLE_UNLOAD);
        let mut first = LocalSenseVoiceProvider::with_cache(cache.clone());
        let mut second = LocalSenseVoiceProvider::with_cache(cache);
        first.connect(&dir.config()).await.unwrap();
        second.connect(&dir.config()).await.unwrap();
        first.send_audio(&[0, 0]).await.unwrap();
        second.send_audio(&[0, 0]).await.unwrap();
        let (a, b) = tokio::join!(first.disconnect(), second.disconnect());
        assert_eq!(a.unwrap().as_deref(), Some("hello"));
        assert_eq!(b.unwrap().as_deref(), Some("hello"));
        assert_eq!(count.load(Ordering::SeqCst), 1);
        assert_eq!(seen.lock().unwrap().len(), 2);
    }
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn unload_during_loading_does_not_restore_stale_model() {
        let dir = ModelDir::new();
        let (started_tx, started_rx) = std::sync::mpsc::channel();
        let (release_tx, release_rx) = std::sync::mpsc::channel();
        let release_rx = Mutex::new(release_rx);
        let cache = Cache::new(
            IDLE_UNLOAD,
            Box::new(move |_| {
                started_tx.send(()).unwrap();
                release_rx.lock().unwrap().recv().unwrap();
                Ok(Loaded {
                    engine: Box::new(FakeEngine(Arc::new(Mutex::new(Vec::new())))),
                    vad: Box::new(FakeVad(Vec::new())),
                })
            }),
        );
        let worker_cache = cache.clone();
        let path = dir.0.clone();
        let runtime = tokio::runtime::Handle::current();
        let task = tokio::task::spawn_blocking(move || worker_cache.get(&path, &runtime));
        tokio::task::spawn_blocking(move || started_rx.recv().unwrap())
            .await
            .unwrap();
        cache.unload();
        release_tx.send(()).unwrap();
        assert!(task.await.unwrap().is_err());
        assert!(cache.state.lock().unwrap().entry.is_none());
    }
    fn read_pcm_wav(path: &Path) -> Vec<u8> {
        let wav = std::fs::read(path).unwrap();
        assert_eq!(&wav[..4], b"RIFF");
        assert_eq!(&wav[8..12], b"WAVE");
        let mut offset = 12;
        let mut format_ok = false;
        while offset + 8 <= wav.len() {
            let size = u32::from_le_bytes(wav[offset + 4..offset + 8].try_into().unwrap()) as usize;
            let start = offset + 8;
            assert!(start + size <= wav.len());
            if &wav[offset..offset + 4] == b"fmt " {
                assert!(size >= 16);
                assert_eq!(
                    u16::from_le_bytes(wav[start..start + 2].try_into().unwrap()),
                    1
                );
                assert_eq!(
                    u16::from_le_bytes(wav[start + 2..start + 4].try_into().unwrap()),
                    1
                );
                assert_eq!(
                    u32::from_le_bytes(wav[start + 4..start + 8].try_into().unwrap()),
                    16000
                );
                assert_eq!(
                    u16::from_le_bytes(wav[start + 14..start + 16].try_into().unwrap()),
                    16
                );
                format_ok = true;
            }
            if &wav[offset..offset + 4] == b"data" {
                assert!(format_ok);
                return wav[start..start + size].to_vec();
            }
            offset = start + size + size % 2;
        }
        panic!("WAV data chunk missing")
    }
    #[tokio::test]
    #[ignore]
    async fn real_model_wavs() {
        let Some(dir) = std::env::var_os("PENFALL_LOCAL_MODEL_DIR") else {
            eprintln!("PENFALL_LOCAL_MODEL_DIR is unset; skipping real model test");
            return;
        };
        let dir = PathBuf::from(dir);
        let wavs = dir.parent().unwrap().join("test_wavs");
        let config = SttConfig {
            model_dir: Some(dir.to_string_lossy().into_owned()),
            ..Default::default()
        };
        let mut provider = LocalSenseVoiceProvider::new();
        let mut results = Vec::new();
        for name in ["zh.wav", "long.wav"] {
            let pcm = read_pcm_wav(&wavs.join(name));
            if name == "long.wav" {
                let samples: Vec<_> = pcm
                    .chunks_exact(2)
                    .map(|b| i16::from_le_bytes([b[0], b[1]]) as f32 / 32768.0)
                    .collect();
                let vad = RealVad(dir.join("silero_vad.onnx"));
                assert!(padded_segments(vad.segments(&samples).unwrap(), samples.len()).len() >= 3);
            }
            provider.connect(&config).await.unwrap();
            for chunk in pcm.chunks(3200) {
                provider.send_audio(chunk).await.unwrap();
            }
            let text = provider.disconnect().await.unwrap().unwrap();
            let english = text.to_lowercase();
            // 饭/放 sit on the model's decision boundary for this clip: ±0.05 s of padding, or
            // a second of leading silence, flips it even without VAD. Both spellings count.
            results.push((
                text.matches("开饭时间早上9点至下午5点").count()
                    + text.matches("开放时间早上9点至下午5点").count(),
                text.matches("早上9点至下午5点").count(),
                english.matches("tribal chieftain").count(),
                english
                    .matches("presented him with 50 pieces of code")
                    .count(),
            ));
        }
        unload_now();
        assert_eq!(results, vec![(1, 1, 0, 0), (2, 2, 1, 1)]);
    }
}
