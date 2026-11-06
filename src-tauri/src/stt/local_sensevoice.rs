use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use async_trait::async_trait;
use sherpa_onnx::{
    OfflineFireRedAsrModelConfig, OfflineQwen3ASRModelConfig, OfflineRecognizer,
    OfflineRecognizerConfig, SileroVadModelConfig, VadModelConfig, VoiceActivityDetector,
};

use super::{SttConfig, SttProvider, TranscriptEvent};
use crate::error::AppError;

pub const LOCAL_SENSEVOICE_PROVIDER: &str = super::config::LOCAL_SENSEVOICE_PROVIDER;
pub const MODEL_DIR_NAME: &str = "qwen3-asr-0.6b-int8-2026-03-25";
/// The second local model. Its directory name doubles as its id in `stt_models`.
pub const FIRERED_MODEL_DIR_NAME: &str = super::config::LOCAL_FIREREDASR_MODEL_ID;
pub const IDLE_UNLOAD: Duration = Duration::from_secs(600);
const SAMPLE_RATE: usize = 16_000;
const MAX_AUDIO_BYTES: usize = 24 * 1024 * 1024;
const PADDING: usize = 4_800;
/// Qwen3's prompt, audio and output share 512 tokens, and a 30-second segment fills nearly all of
/// them: with 30 hotwords a 28-second segment stopped after 34 characters instead of 144. So
/// longer segments go without hotwords, and the rest get a short list.
const HOTWORD_MAX_SEGMENT_SAMPLES: usize = 20 * SAMPLE_RATE;
const HOTWORD_MAX_COUNT: usize = 10;
const HOTWORD_MAX_CHARS: usize = 60;

pub fn default_model_dir(app_data_dir: &Path) -> PathBuf {
    app_data_dir.join("local-models").join(MODEL_DIR_NAME)
}

/// Which local recognizer a model directory holds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ModelKind {
    Qwen3,
    FireRed,
}

impl ModelKind {
    /// The model installed in `dir`, told apart by its directory name. Anything that is not the
    /// FireRed directory is Qwen3, which is what every install before FireRed held.
    pub fn of_dir(dir: &Path) -> Self {
        if dir
            .file_name()
            .is_some_and(|name| name == FIRERED_MODEL_DIR_NAME)
        {
            Self::FireRed
        } else {
            Self::Qwen3
        }
    }

    /// Files the recognizer and the voice detector load, relative to the model directory.
    fn files(self) -> &'static [&'static str] {
        match self {
            Self::Qwen3 => &[
                "conv_frontend.onnx",
                "encoder.int8.onnx",
                "decoder.int8.onnx",
                "tokenizer/merges.txt",
                "tokenizer/tokenizer_config.json",
                "tokenizer/vocab.json",
                "silero_vad.onnx",
            ],
            Self::FireRed => &[
                "encoder.int8.onnx",
                "decoder.int8.onnx",
                "tokens.txt",
                "silero_vad.onnx",
            ],
        }
    }
}

/// The local model id for the model name saved in `stt_models["local-sensevoice"]`; a missing or
/// unknown name means Qwen3, the model every earlier install uses.
pub fn model_id_for(model: Option<&str>) -> &'static str {
    match model {
        Some(FIRERED_MODEL_DIR_NAME) => FIRERED_MODEL_DIR_NAME,
        _ => MODEL_DIR_NAME,
    }
}

pub fn model_files_ready(dir: &Path) -> bool {
    ModelKind::of_dir(dir)
        .files()
        .iter()
        .all(|name| std::fs::metadata(dir.join(name)).is_ok_and(|m| m.is_file() && m.len() > 0))
}

trait LocalAsrEngine: Send + Sync {
    /// `hotwords` is a comma-separated list of terms to expect; may be empty.
    fn transcribe(&self, samples: &[f32], hotwords: &str) -> Result<String, String>;
}
/// How readily the voice detector calls a stretch of audio speech.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Sensitivity {
    Normal,
    /// Second pass for quiet or short speech that the normal pass missed.
    High,
}
trait Segmenter: Send + Sync {
    fn segments(
        &self,
        samples: &[f32],
        sensitivity: Sensitivity,
    ) -> Result<Vec<Range<usize>>, String>;
}
struct Loaded {
    engine: Box<dyn LocalAsrEngine>,
    vad: Box<dyn Segmenter>,
}
struct RealEngine {
    recognizer: OfflineRecognizer,
    kind: ModelKind,
}
impl LocalAsrEngine for RealEngine {
    fn transcribe(&self, samples: &[f32], hotwords: &str) -> Result<String, String> {
        let stream = self.recognizer.create_stream();
        // Qwen3 reads hotwords from this stream option. Not `create_stream_with_hotwords`: in
        // sherpa-onnx 1.13.8 that stops the whole process for anything but a transducer model.
        // FireRed has no such setting.
        if self.kind == ModelKind::Qwen3
            && !hotwords.is_empty()
            && samples.len() <= HOTWORD_MAX_SEGMENT_SAMPLES
        {
            stream.set_option("hotwords", hotwords);
        }
        stream.accept_waveform(SAMPLE_RATE as i32, samples);
        self.recognizer.decode(&stream);
        stream
            .get_result()
            .map(|r| r.text)
            .ok_or_else(|| "Local recognition failed".into())
    }
}
struct RealVad(PathBuf);
impl Segmenter for RealVad {
    fn segments(
        &self,
        samples: &[f32],
        sensitivity: Sensitivity,
    ) -> Result<Vec<Range<usize>>, String> {
        let (threshold, min_speech_duration) = match sensitivity {
            Sensitivity::Normal => (0.5, 0.25),
            Sensitivity::High => (0.3, 0.1),
        };
        let config = VadModelConfig {
            silero_vad: SileroVadModelConfig {
                model: Some(self.0.to_string_lossy().into_owned()),
                threshold,
                min_silence_duration: 0.25,
                min_speech_duration,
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
    let path = |name: &str| Some(dir.join(name).to_string_lossy().into_owned());
    let kind = ModelKind::of_dir(dir);
    match kind {
        ModelKind::Qwen3 => {
            config.model_config.qwen3_asr = OfflineQwen3ASRModelConfig {
                conv_frontend: path("conv_frontend.onnx"),
                encoder: path("encoder.int8.onnx"),
                decoder: path("decoder.int8.onnx"),
                tokenizer: path("tokenizer"),
                ..Default::default()
            };
        }
        ModelKind::FireRed => {
            config.model_config.fire_red_asr = OfflineFireRedAsrModelConfig {
                encoder: path("encoder.int8.onnx"),
                decoder: path("decoder.int8.onnx"),
            };
            config.model_config.tokens = path("tokens.txt");
        }
    }
    config.model_config.num_threads = threads;
    let engine = OfflineRecognizer::create(&config)
        .ok_or_else(|| "Local recognition model could not be loaded".to_string())?;
    tracing::info!(
        "Local ASR model loaded in {}ms (threads={})",
        start.elapsed().as_millis(),
        threads
    );
    Ok(Loaded {
        engine: Box::new(RealEngine {
            recognizer: engine,
            kind,
        }),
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
/// The loudest 100 ms of a quiet recording is brought up to this level before detection.
const TARGET_LEVEL_DB: f32 = -20.0;
const MAX_GAIN_DB: f32 = 30.0;
/// Below this RMS (-80 dBFS) the buffer is silence and is left alone.
const SILENCE_RMS: f32 = 1e-4;
const LEVEL_WINDOW: usize = SAMPLE_RATE / 10;

struct Level {
    loudest_db: f32,
    gain_db: f32,
}

fn rms(samples: &[f32]) -> f32 {
    (samples.iter().map(|v| v * v).sum::<f32>() / samples.len().max(1) as f32).sqrt()
}

/// Raises a quiet recording so that its loudest 100 ms reaches [`TARGET_LEVEL_DB`] (never more
/// than [`MAX_GAIN_DB`], never lowering anything). Quiet speech near the microphone's noise floor
/// is otherwise missed by the voice detector. Silence stays silence.
fn normalize_level(samples: &mut [f32]) -> Level {
    let loudest = samples.chunks(LEVEL_WINDOW).map(rms).fold(0.0f32, f32::max);
    let loudest_db = 20.0 * loudest.max(1e-9).log10();
    let mut gain_db = 0.0;
    if loudest > SILENCE_RMS && loudest_db < TARGET_LEVEL_DB {
        gain_db = (TARGET_LEVEL_DB - loudest_db).min(MAX_GAIN_DB);
        let gain = 10f32.powf(gain_db / 20.0);
        for v in samples.iter_mut() {
            *v = (*v * gain).clamp(-0.95, 0.95);
        }
    }
    Level {
        loudest_db,
        gain_db,
    }
}

/// The comma-separated list for Qwen3, within what its token budget can spare.
fn hotword_list(words: &[String]) -> String {
    let mut list = String::new();
    for word in words.iter().take(HOTWORD_MAX_COUNT) {
        if list.chars().count() + word.chars().count() + 1 > HOTWORD_MAX_CHARS {
            break;
        }
        if !list.is_empty() {
            list.push(',');
        }
        list.push_str(word);
    }
    list
}

fn decode(model: &Loaded, audio: &[u8], hotwords: &str) -> Result<String, String> {
    if audio.len() % 2 != 0 {
        return Err("Local recognition received incomplete PCM audio".into());
    }
    let start = Instant::now();
    let mut samples: Vec<f32> = audio
        .chunks_exact(2)
        .map(|b| i16::from_le_bytes([b[0], b[1]]) as f32 / 32768.0)
        .collect();
    let level = normalize_level(&mut samples);
    let mut sensitivity = Sensitivity::Normal;
    let mut ranges = model.vad.segments(&samples, sensitivity)?;
    if ranges.is_empty() {
        sensitivity = Sensitivity::High;
        ranges = model.vad.segments(&samples, sensitivity)?;
    }
    tracing::info!(
        "Local ASR level: loudest 100 ms {:.0} dBFS, gain {:+.0} dB, {:?} voice detection found {} segment(s)",
        level.loudest_db,
        level.gain_db,
        sensitivity,
        ranges.len()
    );
    let segments = padded_segments(ranges, samples.len());
    let texts = segments
        .iter()
        .map(|r| model.engine.transcribe(&samples[r.clone()], hotwords))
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
    hotwords: String,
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
            hotwords: String::new(),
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
        self.hotwords = hotword_list(&config.hotwords);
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
        let hotwords = std::mem::take(&mut self.hotwords);
        let cache = self.cache.clone();
        let runtime = tokio::runtime::Handle::current();
        let result = tokio::task::spawn_blocking(move || {
            let model = cache.get(&dir, &runtime)?;
            let result = decode(&model, &audio, &hotwords);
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
        "Local Qwen3-ASR"
    }
}

async fn test_with_provider(
    dir: &Path,
    mut provider: LocalSenseVoiceProvider,
) -> Result<u32, String> {
    let start = Instant::now();
    let config = SttConfig {
        model_dir: Some(dir.to_string_lossy().into_owned()),
        ..Default::default()
    };
    provider.connect(&config).await.map_err(|e| e.to_string())?;
    provider
        .send_audio(&vec![0; SAMPLE_RATE * 2])
        .await
        .map_err(|e| e.to_string())?;
    provider.disconnect().await.map_err(|e| e.to_string())?;
    Ok(start.elapsed().as_millis().min(u32::MAX as u128) as u32)
}

pub async fn test_model(dir: &Path) -> Result<u32, String> {
    test_with_provider(dir, LocalSenseVoiceProvider::new()).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    type CapturedAudio = Arc<Mutex<Vec<Vec<f32>>>>;
    type FakeFixture = (Arc<Cache>, CapturedAudio, Arc<AtomicUsize>);
    struct FakeEngine(CapturedAudio);
    impl LocalAsrEngine for FakeEngine {
        fn transcribe(&self, samples: &[f32], _hotwords: &str) -> Result<String, String> {
            self.0.lock().unwrap().push(samples.to_vec());
            Ok("  hello  ".into())
        }
    }
    /// Returns `normal` for the normal pass and `high` for the sensitive second pass.
    struct FakeVad {
        normal: Vec<Range<usize>>,
        high: Vec<Range<usize>>,
    }
    impl Segmenter for FakeVad {
        fn segments(&self, _: &[f32], s: Sensitivity) -> Result<Vec<Range<usize>>, String> {
            Ok(match s {
                Sensitivity::Normal => self.normal.clone(),
                Sensitivity::High => self.high.clone(),
            })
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
                    vad: Box::new(FakeVad {
                        normal: ranges.clone(),
                        high: ranges.clone(),
                    }),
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
            std::fs::create_dir_all(path.join("tokenizer")).unwrap();
            for name in ModelKind::Qwen3.files() {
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
    #[tokio::test]
    async fn model_test_requires_files_and_reuses_cache() {
        let dir = ModelDir::new();
        let (cache, _, count) = fake(vec![], IDLE_UNLOAD);
        for _ in 0..2 {
            test_with_provider(&dir.0, LocalSenseVoiceProvider::with_cache(cache.clone()))
                .await
                .unwrap();
        }
        assert_eq!(count.load(Ordering::SeqCst), 1);
        std::fs::remove_file(dir.0.join("tokenizer/vocab.json")).unwrap();
        assert!(
            test_with_provider(&dir.0, LocalSenseVoiceProvider::with_cache(cache))
                .await
                .unwrap_err()
                .contains("not downloaded")
        );
    }
    fn tone(db: f32, samples: usize) -> Vec<f32> {
        let amp = 10f32.powf(db / 20.0) * 2f32.sqrt();
        (0..samples)
            .map(|i| amp * (i as f32 * 0.05).sin())
            .collect()
    }
    #[test]
    fn quiet_audio_is_raised_and_loud_or_silent_audio_is_left_alone() {
        let mut quiet = tone(-40.0, SAMPLE_RATE);
        let level = normalize_level(&mut quiet);
        assert!((level.loudest_db + 40.0).abs() < 0.5);
        assert!((level.gain_db - 20.0).abs() < 0.5);
        assert!((20.0 * rms(&quiet).log10() + 20.0).abs() < 0.5);

        let mut loud = tone(-10.0, SAMPLE_RATE);
        let before = loud.clone();
        assert_eq!(normalize_level(&mut loud).gain_db, 0.0);
        assert_eq!(loud, before);

        let mut silence = vec![0.0f32; SAMPLE_RATE];
        assert_eq!(normalize_level(&mut silence).gain_db, 0.0);
        assert!(silence.iter().all(|v| *v == 0.0));

        // The gain is capped and no sample can clip.
        let mut faint = tone(-70.0, SAMPLE_RATE);
        assert_eq!(normalize_level(&mut faint).gain_db, MAX_GAIN_DB);
        let mut spiky = tone(-45.0, SAMPLE_RATE);
        spiky[100] = 0.2;
        normalize_level(&mut spiky);
        assert!(spiky.iter().all(|v| v.abs() <= 0.95));
    }
    #[tokio::test]
    async fn quiet_speech_is_raised_and_found_by_the_second_pass() {
        let seen = Arc::new(Mutex::new(Vec::new()));
        let loaded = Loaded {
            engine: Box::new(FakeEngine(seen.clone())),
            vad: Box::new(FakeVad {
                normal: vec![],
                high: std::iter::once(8_000..24_000).collect(),
            }),
        };
        // 2 s at -42 dBFS, as 16-bit little-endian PCM.
        let pcm: Vec<u8> = tone(-42.0, SAMPLE_RATE * 2)
            .iter()
            .flat_map(|v| ((v * 32767.0) as i16).to_le_bytes())
            .collect();
        let text = decode(&loaded, &pcm, "").unwrap();
        assert_eq!(text, "hello");
        let decoded = seen.lock().unwrap().clone();
        assert_eq!(decoded.len(), 1);
        // The engine got the raised audio (about -20 dBFS), not the original -42 dBFS.
        assert!(20.0 * rms(&decoded[0]).log10() > -26.0);
    }
    #[tokio::test]
    async fn nothing_found_by_either_pass_stays_empty() {
        let seen = Arc::new(Mutex::new(Vec::new()));
        let loaded = Loaded {
            engine: Box::new(FakeEngine(seen.clone())),
            vad: Box::new(FakeVad {
                normal: vec![],
                high: vec![],
            }),
        };
        let pcm = vec![0u8; SAMPLE_RATE * 4];
        assert_eq!(decode(&loaded, &pcm, "").unwrap(), "");
        assert!(seen.lock().unwrap().is_empty());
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
        std::fs::write(dir.0.join("tokenizer/vocab.json"), b"").unwrap();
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
        assert_eq!(a.engine.transcribe(&[0.0], "").unwrap(), "  hello  ");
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
                    vad: Box::new(FakeVad {
                        normal: Vec::new(),
                        high: Vec::new(),
                    }),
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
        let Some(wavs) = std::env::var_os("PENFALL_LOCAL_TEST_WAVS").map(PathBuf::from) else {
            eprintln!("PENFALL_LOCAL_TEST_WAVS is unset; skipping real model test");
            return;
        };
        let config = SttConfig {
            model_dir: Some(dir.to_string_lossy().into_owned()),
            ..Default::default()
        };
        let mut provider = LocalSenseVoiceProvider::new();
        let mut results = Vec::new();
        for name in ["noise2.wav", "qiqiu1.wav"] {
            let pcm = read_pcm_wav(&wavs.join(name));
            if name == "qiqiu1.wav" {
                let samples: Vec<_> = pcm
                    .chunks_exact(2)
                    .map(|b| i16::from_le_bytes([b[0], b[1]]) as f32 / 32768.0)
                    .collect();
                let vad = RealVad(dir.join("silero_vad.onnx"));
                assert!(
                    padded_segments(
                        vad.segments(&samples, Sensitivity::Normal).unwrap(),
                        samples.len()
                    )
                    .len()
                        >= 3
                );
            }
            provider.connect(&config).await.unwrap();
            for chunk in pcm.chunks(3200) {
                provider.send_audio(chunk).await.unwrap();
            }
            let text = provider.disconnect().await.unwrap().unwrap();
            eprintln!("{name}: {text}");
            results.push((
                text.matches("要拨打的号码").count(),
                text.matches("各种款式").count(),
            ));
        }
        unload_now();
        assert_eq!(results, vec![(1, 0), (0, 1)]);
    }

    fn normalized(text: &str) -> Vec<char> {
        text.chars()
            .filter(|c| c.is_alphanumeric())
            .flat_map(char::to_lowercase)
            .collect()
    }
    fn edit_distance(a: &[char], b: &[char]) -> usize {
        let mut previous: Vec<usize> = (0..=b.len()).collect();
        for (i, ca) in a.iter().enumerate() {
            let mut row = vec![i + 1];
            for (j, cb) in b.iter().enumerate() {
                row.push(
                    (previous[j + 1] + 1)
                        .min(row[j] + 1)
                        .min(previous[j] + usize::from(ca != cb)),
                );
            }
            previous = row;
        }
        previous[b.len()]
    }

    /// Runs FireRedASR2 through the real provider (level, voice detection, padding, decoding) on
    /// two recordings of a script and checks the character error rate. Needs
    /// `PENFALL_FIRERED_SRC` (a folder with `encoder.int8.onnx`, `decoder.int8.onnx` and
    /// `tokens.txt`), `PENFALL_VAD_MODEL` (`silero_vad.onnx`) and `PENFALL_REC_DIR` (a folder with
    /// `normal.wav`, `soft.wav` as 16 kHz mono PCM, and `script.txt`).
    #[tokio::test]
    #[ignore]
    async fn real_firered_recordings() {
        let var = |name| std::env::var_os(name).map(PathBuf::from);
        let (Some(src), Some(vad), Some(rec)) = (
            var("PENFALL_FIRERED_SRC"),
            var("PENFALL_VAD_MODEL"),
            var("PENFALL_REC_DIR"),
        ) else {
            eprintln!(
                "PENFALL_FIRERED_SRC, PENFALL_VAD_MODEL or PENFALL_REC_DIR is unset; skipping"
            );
            return;
        };
        let root =
            std::env::temp_dir().join(format!("penfall-firered-real-{}", std::process::id()));
        let dir = root.join(FIRERED_MODEL_DIR_NAME);
        std::fs::create_dir_all(&dir).unwrap();
        for name in ["encoder.int8.onnx", "decoder.int8.onnx", "tokens.txt"] {
            std::os::unix::fs::symlink(src.join(name), dir.join(name)).unwrap();
        }
        std::os::unix::fs::symlink(&vad, dir.join("silero_vad.onnx")).unwrap();
        let script = std::fs::read_to_string(rec.join("script.txt")).unwrap();
        let reference: Vec<char> = script
            .lines()
            .flat_map(|line| {
                let text = line.trim_start_matches(|c: char| c.is_ascii_digit() || c == '.');
                normalized(text)
            })
            .collect();
        let config = SttConfig {
            model_dir: Some(dir.to_string_lossy().into_owned()),
            ..Default::default()
        };
        let mut provider = LocalSenseVoiceProvider::new();
        for take in ["normal", "soft"] {
            let pcm = read_pcm_wav(&rec.join(format!("{take}.wav")));
            provider.connect(&config).await.unwrap();
            for chunk in pcm.chunks(3200) {
                provider.send_audio(chunk).await.unwrap();
            }
            let text = provider.disconnect().await.unwrap().unwrap();
            let errors = edit_distance(&reference, &normalized(&text));
            let rate = errors as f32 / reference.len() as f32;
            eprintln!(
                "{take}: CER {:.1}% ({errors}/{}): {text}",
                rate * 100.0,
                reference.len()
            );
            assert!(rate < 0.2, "{take} error rate {rate}");
        }
        unload_now();
        std::fs::remove_dir_all(root).unwrap();
    }

    /// Hotwords go through the real recognizers without stopping the process (the sherpa-onnx
    /// call meant for transducers does that). Needs `PENFALL_LOCAL_MODEL_DIR` (Qwen3),
    /// `PENFALL_FIRERED_SRC` and `PENFALL_HOTWORD_WAV` (16 kHz mono PCM with speech).
    #[tokio::test]
    #[ignore]
    async fn real_models_accept_hotwords() {
        let var = |name| std::env::var_os(name).map(PathBuf::from);
        let (Some(qwen3), Some(src), Some(wav)) = (
            var("PENFALL_LOCAL_MODEL_DIR"),
            var("PENFALL_FIRERED_SRC"),
            var("PENFALL_HOTWORD_WAV"),
        ) else {
            eprintln!("Model or audio paths are unset; skipping");
            return;
        };
        let root = std::env::temp_dir().join(format!("penfall-hotwords-{}", std::process::id()));
        let firered = root.join(FIRERED_MODEL_DIR_NAME);
        std::fs::create_dir_all(&firered).unwrap();
        for name in ["encoder.int8.onnx", "decoder.int8.onnx", "tokens.txt"] {
            std::os::unix::fs::symlink(src.join(name), firered.join(name)).unwrap();
        }
        std::os::unix::fs::symlink(
            qwen3.join("silero_vad.onnx"),
            firered.join("silero_vad.onnx"),
        )
        .unwrap();
        let pcm = read_pcm_wav(&wav);
        for dir in [&qwen3, &firered] {
            let mut provider = LocalSenseVoiceProvider::new();
            let config = SttConfig {
                model_dir: Some(dir.to_string_lossy().into_owned()),
                hotwords: vec!["hermes".to_string(), "Opencodex".to_string()],
                ..Default::default()
            };
            provider.connect(&config).await.unwrap();
            provider.send_audio(&pcm).await.unwrap();
            let text = provider.disconnect().await.unwrap().unwrap();
            eprintln!("{}: {text}", dir.display());
            assert!(!text.trim().is_empty());
        }
        unload_now();
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn the_hotword_list_stays_within_the_token_budget() {
        let few = ["hermes".to_string(), "Opencodex".to_string()];
        assert_eq!(hotword_list(&few), "hermes,Opencodex");
        assert_eq!(hotword_list(&[]), "");
        let many: Vec<String> = (0..30).map(|i| format!("Terminology{i}")).collect();
        let list = hotword_list(&many);
        assert!(list.chars().count() <= HOTWORD_MAX_CHARS, "{list}");
        assert!(list.split(',').count() <= HOTWORD_MAX_COUNT);
        let short: Vec<String> = (0..30).map(|i| format!("t{i}")).collect();
        assert_eq!(hotword_list(&short).split(',').count(), HOTWORD_MAX_COUNT);
    }

    #[test]
    fn model_kind_follows_the_directory_name() {
        let root = Path::new("/data/local-models");
        assert_eq!(
            ModelKind::of_dir(&root.join(MODEL_DIR_NAME)),
            ModelKind::Qwen3
        );
        assert_eq!(
            ModelKind::of_dir(&root.join(FIRERED_MODEL_DIR_NAME)),
            ModelKind::FireRed
        );
        // Any other name is treated as the original Qwen3 install.
        assert_eq!(ModelKind::of_dir(&root.join("anything")), ModelKind::Qwen3);
    }

    #[test]
    fn saved_model_name_picks_the_local_model() {
        assert_eq!(model_id_for(None), MODEL_DIR_NAME);
        assert_eq!(model_id_for(Some("")), MODEL_DIR_NAME);
        assert_eq!(model_id_for(Some("something-else")), MODEL_DIR_NAME);
        assert_eq!(model_id_for(Some(MODEL_DIR_NAME)), MODEL_DIR_NAME);
        assert_eq!(
            model_id_for(Some(FIRERED_MODEL_DIR_NAME)),
            FIRERED_MODEL_DIR_NAME
        );
    }

    #[test]
    fn firered_needs_its_own_files() {
        let root =
            std::env::temp_dir().join(format!("penfall-firered-ready-{}", std::process::id()));
        let dir = root.join(FIRERED_MODEL_DIR_NAME);
        std::fs::create_dir_all(&dir).unwrap();
        // Qwen3's files do not make a FireRed directory ready.
        for name in [
            "conv_frontend.onnx",
            "encoder.int8.onnx",
            "decoder.int8.onnx",
            "silero_vad.onnx",
        ] {
            std::fs::write(dir.join(name), b"x").unwrap();
        }
        assert!(!model_files_ready(&dir));
        std::fs::write(dir.join("tokens.txt"), b"x").unwrap();
        assert!(model_files_ready(&dir));
        std::fs::remove_dir_all(&root).unwrap();
    }
}
