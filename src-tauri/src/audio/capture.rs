use anyhow::Result;
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use tokio::sync::{mpsc, oneshot};

/// Reject brief impulses: Qwen3 ASR can transcribe silence/key clicks as "嗯".
/// Only runs above the adaptive floor lasting at least this long count as voice.
const MIN_VOICE_US: u64 = 50_000;
/// A few 16-bit PCM steps, rather than a threshold tuned to one microphone.
const MIN_VOICE_RMS: f32 = 0.0001;

#[derive(Clone, Copy, Default)]
struct VoiceActivity {
    noise_rms: Option<f32>,
    run_us: u64,
    voiced_us: u64,
}

/// Pure, allocation-free energy gate shared by dictation and Ask capture.
/// Prime the floor from real input, follow quiet samples quickly and rising
/// background slowly; above-floor speech/impulses must not raise the floor.
// ponytail: RMS contrast cannot distinguish sustained noise from speech or an
// entirely steady utterance present at startup; use spectral VAD if that matters.
fn measure_voice(
    mut activity: VoiceActivity,
    samples: &[f32],
    sample_rate: u32,
    channels: u16,
    muted: bool,
) -> VoiceActivity {
    if muted || samples.is_empty() || sample_rate == 0 || channels == 0 {
        activity.run_us = 0;
        return activity;
    }
    // Keep an impulse short even when CPAL delivers a large callback buffer.
    let window_samples = (sample_rate / 100).max(1) as usize * usize::from(channels);
    for window in samples.chunks(window_samples) {
        let rms = (window.iter().map(|s| s * s).sum::<f32>() / window.len() as f32).sqrt();
        let frames = window.len() as u64 / u64::from(channels);
        let duration_us = frames * 1_000_000 / u64::from(sample_rate);
        if !rms.is_finite() || duration_us == 0 {
            activity.run_us = 0;
            continue;
        }
        let floor = *activity.noise_rms.get_or_insert(rms);
        if rms > (floor * 3.0).max(MIN_VOICE_RMS) {
            let previous_run = activity.run_us;
            activity.run_us = activity.run_us.saturating_add(duration_us);
            if activity.run_us >= MIN_VOICE_US {
                // Credit the onset once confirmed, then the rest of this run.
                let confirmed_us = if previous_run < MIN_VOICE_US {
                    activity.run_us
                } else {
                    duration_us
                };
                activity.voiced_us = activity.voiced_us.saturating_add(confirmed_us);
            }
        } else {
            activity.run_us = 0;
            let rise = (duration_us as f32 / 250_000.0).min(1.0);
            activity.noise_rms = Some(if rms < floor {
                rms
            } else {
                floor + (rms - floor) * rise
            });
        }
    }
    activity
}

struct CaptureStartupNotifier {
    sender: Option<
        oneshot::Sender<std::result::Result<crate::recording_deadline::CaptureReadyAt, String>>,
    >,
}

struct CaptureStartupWaiter {
    receiver:
        oneshot::Receiver<std::result::Result<crate::recording_deadline::CaptureReadyAt, String>>,
}

fn capture_startup_channel() -> (CaptureStartupNotifier, CaptureStartupWaiter) {
    let (sender, receiver) = oneshot::channel();
    (
        CaptureStartupNotifier {
            sender: Some(sender),
        },
        CaptureStartupWaiter { receiver },
    )
}

impl CaptureStartupNotifier {
    fn ready(&mut self, ready_at: crate::recording_deadline::CaptureReadyAt) {
        if let Some(sender) = self.sender.take() {
            let _ = sender.send(Ok(ready_at));
        }
    }

    fn failed(&mut self, message: String) {
        if let Some(sender) = self.sender.take() {
            let _ = sender.send(Err(message));
        }
    }
}

impl CaptureStartupWaiter {
    async fn wait(self) -> std::result::Result<crate::recording_deadline::CaptureReadyAt, String> {
        self.receiver.await.unwrap_or_else(|_| {
            Err("Audio capture thread ended before reporting readiness".to_string())
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum CaptureState {
    Idle,
    Starting,
    Recording,
}

fn initial_capture_state() -> CaptureState {
    CaptureState::Starting
}

#[derive(Debug, Clone)]
pub struct AudioConfig {
    pub sample_rate: u32,
    pub channels: u16,
    pub chunk_duration_ms: u32,
}

impl Default for AudioConfig {
    fn default() -> Self {
        Self {
            sample_rate: 16000,
            channels: 1,
            chunk_duration_ms: 20,
        }
    }
}

/// Maximum audio buffer size in samples before we stop accumulating.
/// ~24 MB of i16 samples ≈ 12.5 min at 16kHz mono, matching the STT provider limits.
const MAX_BUFFER_SAMPLES: usize = 12 * 1024 * 1024;
const AUDIO_CHANNEL_BUFFER_DURATION_MS: u32 = 60_000;

fn audio_channel_capacity(config: &AudioConfig) -> usize {
    let chunk_duration_ms = config.chunk_duration_ms.max(1);
    AUDIO_CHANNEL_BUFFER_DURATION_MS.div_ceil(chunk_duration_ms) as usize
}

fn heard_voice(voiced_us: u64) -> bool {
    voiced_us >= MIN_VOICE_US
}

/// A spectral second opinion on the same 20 ms mono PCM frames sent to STT.
struct QuietVoiceCheck {
    detector: earshot::VoiceActivityDetector,
    consecutive_us: u64,
}

impl QuietVoiceCheck {
    fn new() -> Self {
        Self {
            detector: earshot::VoiceActivityDetector::new(
                earshot::VoiceActivityProfile::AGGRESSIVE,
            ),
            consecutive_us: 0,
        }
    }

    fn observe(&mut self, pcm: &[i16]) -> bool {
        let Ok(frame): Result<&[i16; 320], _> = pcm.try_into() else {
            self.consecutive_us = 0;
            return false;
        };
        // Boost only the detector input. Require signal variation in each frame
        // so the detector's hangover after a click cannot count silent frames.
        let min = *frame.iter().min().unwrap() as i32;
        let max = *frame.iter().max().unwrap() as i32;
        let peak = max.abs().max(min.abs()).max(1);
        let gain = (i32::from(i16::MAX) / peak).clamp(1, 32) as i16;
        let amplified = frame.map(|s| s.saturating_mul(gain));
        let speech = self.detector.predict_16khz(&amplified).unwrap_or(false);
        if speech && max - min >= 8 {
            self.consecutive_us += 20_000;
        } else {
            self.consecutive_us = 0;
        }
        self.consecutive_us >= 100_000
    }
}

/// Handle to control audio capture running on a dedicated thread.
/// This is Send + Sync safe because it only holds channels and atomic state.
pub struct AudioCaptureHandle {
    stop_tx: Option<std::sync::mpsc::Sender<()>>,
    startup_waiter: Option<CaptureStartupWaiter>,
    volume: Arc<Mutex<f32>>,
    voiced_us: Arc<AtomicU64>,
    state: Arc<Mutex<CaptureState>>,
}

impl AudioCaptureHandle {
    /// Start audio capture on a dedicated thread. Returns a handle and a receiver for audio chunks.
    pub fn start(config: AudioConfig) -> Result<(Self, mpsc::Receiver<Vec<u8>>)> {
        let (audio_tx, audio_rx) = mpsc::channel::<Vec<u8>>(audio_channel_capacity(&config));
        let (stop_tx, stop_rx) = std::sync::mpsc::channel::<()>();
        let volume = Arc::new(Mutex::new(0.0f32));
        let voiced_us = Arc::new(AtomicU64::new(0));
        let state = Arc::new(Mutex::new(initial_capture_state()));
        let (mut startup_notifier, startup_waiter) = capture_startup_channel();

        let vol_clone = volume.clone();
        let voiced_clone = voiced_us.clone();
        let state_clone = state.clone();
        let failed_state = state.clone();

        // Audio capture must run on a dedicated OS thread because cpal::Stream is !Send
        std::thread::spawn(move || {
            if let Err(e) = run_capture(
                config,
                audio_tx,
                stop_rx,
                vol_clone,
                voiced_clone,
                state_clone,
                &mut startup_notifier,
            ) {
                *failed_state
                    .lock()
                    .unwrap_or_else(|error| error.into_inner()) = CaptureState::Idle;
                startup_notifier.failed(e.to_string());
                tracing::error!("Audio capture thread error: {}", e);
            }
        });

        Ok((
            Self {
                stop_tx: Some(stop_tx),
                startup_waiter: Some(startup_waiter),
                volume,
                voiced_us,
                state,
            },
            audio_rx,
        ))
    }

    /// Whether the microphone picked up enough voice for the recording to hold speech.
    pub fn heard_voice(&self) -> bool {
        heard_voice(self.voiced_us.load(Ordering::Relaxed))
    }

    /// Wait until the platform backend has opened the input stream and
    /// `play()` has succeeded. The CPAL boundary is shared by CoreAudio,
    /// WASAPI, ALSA and PipeWire, so callers do not need platform delays.
    pub async fn wait_until_ready(&mut self) -> Result<crate::recording_deadline::CaptureReadyAt> {
        let waiter = self
            .startup_waiter
            .take()
            .ok_or_else(|| anyhow::anyhow!("Audio capture readiness was already consumed"))?;
        waiter.wait().await.map_err(anyhow::Error::msg)
    }

    pub fn stop(&mut self) {
        // Signal the capture thread to stop
        self.stop_tx = None;
        *self.volume.lock().unwrap_or_else(|e| e.into_inner()) = 0.0;
        *self.state.lock().unwrap_or_else(|e| e.into_inner()) = CaptureState::Idle;
    }

    pub fn get_volume(&self) -> f32 {
        *self.volume.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn state(&self) -> CaptureState {
        *self.state.lock().unwrap_or_else(|e| e.into_inner())
    }
}

/// Second-order low-pass biquad filter (Direct Form II Transposed) used for anti-aliasing.
struct BiquadLowpass {
    b0: f64,
    b1: f64,
    b2: f64,
    a1: f64,
    a2: f64,
    z1: f64,
    z2: f64,
}

impl BiquadLowpass {
    fn new(sample_rate: f64, cutoff_hz: f64, q: f64) -> Self {
        let w0 = std::f64::consts::TAU * cutoff_hz / sample_rate;
        let cos_w0 = w0.cos();
        let alpha = w0.sin() / (2.0 * q);
        let a0 = 1.0 + alpha;
        let b1 = (1.0 - cos_w0) / a0;
        let b0 = b1 * 0.5;
        Self {
            b0,
            b1,
            b2: b0,
            a1: (-2.0 * cos_w0) / a0,
            a2: (1.0 - alpha) / a0,
            z1: 0.0,
            z2: 0.0,
        }
    }

    fn process(&mut self, x: f64) -> f64 {
        let y = self.b0 * x + self.z1;
        self.z1 = self.b1 * x - self.a1 * y + self.z2;
        self.z2 = self.b2 * x - self.a2 * y;
        y
    }
}

/// Second-order high-pass biquad filter (Direct Form II Transposed) used to strip DC offset
/// and sub-85 Hz rumble/mains hum before streaming audio to STT.
struct BiquadHighpass {
    b0: f64,
    b1: f64,
    b2: f64,
    a1: f64,
    a2: f64,
    z1: f64,
    z2: f64,
}

impl BiquadHighpass {
    fn new(sample_rate: f64, cutoff_hz: f64, q: f64) -> Self {
        if sample_rate <= 0.0 || cutoff_hz <= 0.0 || cutoff_hz >= sample_rate * 0.45 {
            return Self {
                b0: 1.0,
                b1: 0.0,
                b2: 0.0,
                a1: 0.0,
                a2: 0.0,
                z1: 0.0,
                z2: 0.0,
            };
        }
        let w0 = std::f64::consts::TAU * cutoff_hz / sample_rate;
        let cos_w0 = w0.cos();
        let alpha = w0.sin() / (2.0 * q);
        let a0 = 1.0 + alpha;
        let b0 = ((1.0 + cos_w0) * 0.5) / a0;
        let b1 = -(1.0 + cos_w0) / a0;
        Self {
            b0,
            b1,
            b2: b0,
            a1: (-2.0 * cos_w0) / a0,
            a2: (1.0 - alpha) / a0,
            z1: 0.0,
            z2: 0.0,
        }
    }

    fn process(&mut self, x: f64) -> f64 {
        let y = self.b0 * x + self.z1;
        self.z1 = self.b1 * x - self.a1 * y + self.z2;
        self.z2 = self.b2 * x - self.a2 * y;
        y
    }
}

const HPF_CUTOFF_HZ: f64 = 85.0;
const AGC_TARGET_RMS: f64 = 0.10; // -20 dBFS
const AGC_MIN_GAIN: f64 = 0.25; // -12 dB
const AGC_MAX_GAIN: f64 = 5.011_872_336_272_722; // +14 dB
const AGC_MIN_SPEECH_RMS: f64 = 0.002; // -54 dBFS
const AGC_SILENCE_FLOOR_RMS: f64 = 1e-6;
const AGC_SPEECH_MARGIN: f64 = 1.8; // +5.1 dB above adaptive noise floor
const AGC_OVERLOAD_RATIO: f64 = 1.25;
const LIMITER_KNEE: f64 = 0.75; // -2.5 dBFS; linear below this point
const LIMITER_HEADROOM: f64 = 0.20; // asymptotic ceiling at 0.95 (-0.45 dBFS)

fn exp_smoothing_alpha(dt_secs: f64, tau_secs: f64) -> f64 {
    1.0 - (-dt_secs / tau_secs).exp()
}

fn soft_limit(sample: f64) -> f32 {
    let mag = sample.abs();
    if mag <= LIMITER_KNEE {
        sample as f32
    } else {
        let limited =
            LIMITER_KNEE + LIMITER_HEADROOM * ((mag - LIMITER_KNEE) / LIMITER_HEADROOM).tanh();
        limited.copysign(sample) as f32
    }
}

/// Real-time mono speech frontend: 85 Hz Butterworth high-pass filter,
/// noise-floor-gated gentle AGC (-20 dBFS target, -12 to +14 dB), and soft peak limiter.
/// Allocation-free on the audio callback thread and invariant to callback chunk sizes.
struct SpeechPreprocessor {
    enabled: bool,
    hpf: BiquadHighpass,
    frame_len: usize,
    frame_sq: f64,
    frame_count: usize,
    alpha_floor_down: f64,
    alpha_floor_up: f64,
    alpha_speech_up: f64,
    alpha_speech_down: f64,
    alpha_gain_down: f64,
    alpha_gain_up: f64,
    alpha_smooth: f64,
    noise_floor: Option<f64>,
    speech_rms: Option<f64>,
    target_gain: f64,
    gain: f64,
}

impl SpeechPreprocessor {
    fn new(sample_rate: u32) -> Self {
        let enabled = sample_rate > 0;
        let sr = f64::from(sample_rate.max(1));
        let frame_len = (sample_rate / 100).max(1) as usize;
        let dt = frame_len as f64 / sr;
        Self {
            enabled,
            hpf: BiquadHighpass::new(sr, HPF_CUTOFF_HZ, std::f64::consts::FRAC_1_SQRT_2),
            frame_len,
            frame_sq: 0.0,
            frame_count: 0,
            alpha_floor_down: exp_smoothing_alpha(dt, 0.050),
            alpha_floor_up: exp_smoothing_alpha(dt, 2.500),
            alpha_speech_up: exp_smoothing_alpha(dt, 0.030),
            alpha_speech_down: exp_smoothing_alpha(dt, 0.300),
            alpha_gain_down: exp_smoothing_alpha(dt, 0.040),
            alpha_gain_up: exp_smoothing_alpha(dt, 0.250),
            alpha_smooth: exp_smoothing_alpha(1.0 / sr, 0.005),
            noise_floor: None,
            speech_rms: None,
            target_gain: 1.0,
            gain: 1.0,
        }
    }

    fn update_frame(&mut self, rms: f64) {
        if !rms.is_finite() || rms <= AGC_SILENCE_FLOOR_RMS {
            return;
        }
        let floor = match self.noise_floor {
            None => {
                self.noise_floor = Some(rms);
                rms
            }
            Some(prev) => {
                let next = if rms < prev {
                    prev + self.alpha_floor_down * (rms - prev)
                } else if rms < prev * AGC_SPEECH_MARGIN {
                    prev + self.alpha_floor_up * (rms - prev)
                } else {
                    prev
                };
                self.noise_floor = Some(next);
                next
            }
        };

        let is_speech = rms > AGC_MIN_SPEECH_RMS && rms > floor * AGC_SPEECH_MARGIN;
        if is_speech {
            let tracked = match self.speech_rms {
                None => rms,
                Some(prev) => {
                    let alpha = if rms > prev {
                        self.alpha_speech_up
                    } else {
                        self.alpha_speech_down
                    };
                    prev + alpha * (rms - prev)
                }
            };
            self.speech_rms = Some(tracked);
            let desired = (AGC_TARGET_RMS / tracked.max(AGC_SILENCE_FLOOR_RMS))
                .clamp(AGC_MIN_GAIN, AGC_MAX_GAIN);
            let alpha = if desired < self.target_gain {
                self.alpha_gain_down
            } else {
                self.alpha_gain_up
            };
            self.target_gain += alpha * (desired - self.target_gain);
        } else if rms * self.target_gain > AGC_TARGET_RMS * AGC_OVERLOAD_RATIO {
            let desired = (AGC_TARGET_RMS / rms).clamp(AGC_MIN_GAIN, AGC_MAX_GAIN);
            if desired < self.target_gain {
                self.target_gain += self.alpha_gain_down * (desired - self.target_gain);
            }
        }
    }

    fn process_in_place(&mut self, samples: &mut [f32], muted: bool) {
        if !self.enabled {
            return;
        }
        if muted {
            self.frame_sq = 0.0;
            self.frame_count = 0;
            for sample in samples.iter_mut() {
                let _ = self.hpf.process(0.0);
                *sample = 0.0;
            }
            return;
        }
        for sample in samples.iter_mut() {
            let x = if sample.is_finite() {
                f64::from(*sample)
            } else {
                0.0
            };
            let y = self.hpf.process(x);
            self.frame_sq += y * y;
            self.frame_count += 1;
            if self.frame_count >= self.frame_len {
                let rms = (self.frame_sq / self.frame_count as f64).sqrt();
                self.update_frame(rms);
                self.frame_sq = 0.0;
                self.frame_count = 0;
            }
            self.gain += self.alpha_smooth * (self.target_gain - self.gain);
            *sample = soft_limit(y * self.gain);
        }
    }
}

/// Continuous mono resampler that preserves phase across audio callback boundaries
/// and applies a 6th-order Butterworth low-pass anti-aliasing filter when downsampling.
struct StatefulResampler {
    from_rate: u32,
    to_rate: u32,
    ratio: f64,
    filters: Vec<BiquadLowpass>,
    prev: f64,
    has_prev: bool,
    phase: f64,
}

impl StatefulResampler {
    fn new(from_rate: u32, to_rate: u32) -> Self {
        let ratio = if to_rate == 0 {
            1.0
        } else {
            from_rate as f64 / to_rate as f64
        };
        let filters = if from_rate > to_rate && to_rate > 0 {
            // Cutoff at 0.4375 * target_rate (7 kHz for 16 kHz output): flat through speech
            // formants while strongly attenuating aliasing energy above target Nyquist.
            let cutoff = (to_rate as f64 * 0.4375).min(from_rate as f64 * 0.49);
            const BUTTERWORTH_6TH_QS: [f64; 3] = [
                0.517_638_090_205_041_5,
                std::f64::consts::FRAC_1_SQRT_2,
                1.931_851_652_578_136_6,
            ];
            BUTTERWORTH_6TH_QS
                .into_iter()
                .map(|q| BiquadLowpass::new(from_rate as f64, cutoff, q))
                .collect()
        } else {
            Vec::new()
        };
        Self {
            from_rate,
            to_rate,
            ratio,
            filters,
            prev: 0.0,
            has_prev: false,
            phase: 0.0,
        }
    }

    fn process(&mut self, samples: &[f32]) -> Vec<f32> {
        if samples.is_empty() || self.from_rate == self.to_rate || self.to_rate == 0 {
            return samples.to_vec();
        }

        let filtered: Vec<f64> = samples
            .iter()
            .map(|&s| {
                let mut y = f64::from(s);
                for filter in &mut self.filters {
                    y = filter.process(y);
                }
                y
            })
            .collect();

        let len = filtered.len();
        let last_idx = (len - 1) as f64;
        let estimated = ((len as f64 / self.ratio).ceil() as usize).saturating_add(2);
        let mut out = Vec::with_capacity(estimated);

        while self.phase <= last_idx {
            let value = if self.phase < 0.0 {
                let t = (self.phase + 1.0).clamp(0.0, 1.0);
                let prev = if self.has_prev {
                    self.prev
                } else {
                    filtered[0]
                };
                prev * (1.0 - t) + filtered[0] * t
            } else {
                let idx = self.phase as usize;
                let frac = self.phase - idx as f64;
                if frac == 0.0 || idx + 1 >= len {
                    filtered[idx.min(len - 1)]
                } else {
                    filtered[idx] * (1.0 - frac) + filtered[idx + 1] * frac
                }
            };
            out.push(value as f32);
            self.phase += self.ratio;
        }

        self.phase -= len as f64;
        self.prev = filtered[len - 1];
        self.has_prev = true;
        out
    }
}

/// Mix multi-channel audio down to mono by averaging channels.
fn to_mono(samples: &[f32], channels: u16) -> Vec<f32> {
    if channels <= 1 {
        return samples.to_vec();
    }
    let ch = channels as usize;
    samples
        .chunks(ch)
        .map(|frame| frame.iter().sum::<f32>() / ch as f32)
        .collect()
}

fn run_capture(
    config: AudioConfig,
    sender: mpsc::Sender<Vec<u8>>,
    stop_rx: std::sync::mpsc::Receiver<()>,
    volume: Arc<Mutex<f32>>,
    voiced_us: Arc<AtomicU64>,
    state: Arc<Mutex<CaptureState>>,
    startup_notifier: &mut CaptureStartupNotifier,
) -> Result<()> {
    let host = cpal::default_host();
    let device = host
        .default_input_device()
        .ok_or_else(|| anyhow::anyhow!("No input device available"))?;

    tracing::info!("Using input device: {:?}", device.name());

    // Use the device's default config instead of forcing 16kHz mono
    let default_config = device.default_input_config()?;
    let device_sample_rate = default_config.sample_rate().0;
    let device_channels = default_config.channels();

    tracing::info!(
        "Device default config: {}Hz, {} channels, format: {:?}",
        device_sample_rate,
        device_channels,
        default_config.sample_format()
    );

    let stream_config = cpal::StreamConfig {
        channels: device_channels,
        sample_rate: cpal::SampleRate(device_sample_rate),
        buffer_size: cpal::BufferSize::Default,
    };

    let target_rate = config.sample_rate;
    let target_channels = config.channels;
    let samples_per_chunk = (target_rate * config.chunk_duration_ms / 1000) as usize;
    let buffer: Arc<Mutex<Vec<i16>>> = Arc::new(Mutex::new(Vec::with_capacity(samples_per_chunk)));
    let callback_voiced_us = voiced_us.clone();
    let mut voice_activity = VoiceActivity::default();

    let mut second_check = QuietVoiceCheck::new();
    let mut confirmed_quiet_us = 0;
    let mut resampler = StatefulResampler::new(device_sample_rate, target_rate);
    let mut speech_preprocessor = SpeechPreprocessor::new(target_rate);
    let stream = device.build_input_stream(
        &stream_config,
        move |data: &[f32], _: &cpal::InputCallbackInfo| {
            let muted = super::cue::input_muted();
            let silence;
            let data = if muted {
                silence = vec![0.0f32; data.len()];
                silence.as_slice()
            } else {
                data
            };

            // Calculate RMS volume from raw data
            let rms = if data.is_empty() {
                0.0
            } else {
                (data.iter().map(|s| s * s).sum::<f32>() / data.len() as f32).sqrt()
            };
            if let Ok(mut v) = volume.lock() {
                *v = rms.min(1.0);
            }
            voice_activity = measure_voice(
                voice_activity,
                data,
                device_sample_rate,
                device_channels,
                muted,
            );

            // Convert to mono if needed
            let mono = if device_channels > target_channels {
                to_mono(data, device_channels)
            } else {
                data.to_vec()
            };

            // Downsample to target rate if needed
            let mut resampled = if device_sample_rate != target_rate {
                resampler.process(&mono)
            } else {
                mono
            };
            if target_channels == 1 {
                speech_preprocessor.process_in_place(&mut resampled, muted);
            }

            // Convert f32 to i16 PCM and buffer
            let mut buf = buffer.lock().unwrap_or_else(|e| e.into_inner());
            for &sample in &resampled {
                if buf.len() >= MAX_BUFFER_SAMPLES {
                    break;
                }
                let s = (sample * 32767.0).clamp(-32768.0, 32767.0) as i16;
                buf.push(s);
            }

            // Send complete chunks
            while buf.len() >= samples_per_chunk {
                let chunk: Vec<i16> = buf.drain(..samples_per_chunk).collect();
                if target_rate == 16_000
                    && target_channels == 1
                    && !heard_voice(voice_activity.voiced_us)
                    && confirmed_quiet_us == 0
                    && second_check.observe(&chunk)
                {
                    confirmed_quiet_us = second_check.consecutive_us;
                }
                let bytes: Vec<u8> = chunk.iter().flat_map(|s| s.to_le_bytes()).collect();
                let _ = sender.try_send(bytes);
            }
            callback_voiced_us.store(
                voice_activity.voiced_us.max(confirmed_quiet_us),
                Ordering::Relaxed,
            );
        },
        |err| {
            tracing::error!("Audio capture error: {}", err);
        },
        None,
    )?;

    stream.play()?;
    let capture_ready_at = crate::recording_deadline::CaptureReadyAt::now();
    *state.lock().unwrap_or_else(|e| e.into_inner()) = CaptureState::Recording;
    startup_notifier.ready(capture_ready_at);
    tracing::info!(
        "Audio capture started (device: {}Hz {}ch -> target: {}Hz {}ch)",
        device_sample_rate,
        device_channels,
        target_rate,
        target_channels
    );

    // Block until stop signal (sender dropped)
    let _ = stop_rx.recv();

    // Stream is dropped here, stopping capture
    drop(stream);
    *state.lock().unwrap_or_else(|e| e.into_inner()) = CaptureState::Idle;
    tracing::info!(
        "Audio capture stopped ({} ms of voice)",
        voiced_us.load(Ordering::Relaxed) / 1000
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    fn level(activity: VoiceActivity, rms: f32, ms: usize) -> VoiceActivity {
        measure_voice(activity, &vec![rms; 16 * ms], 16_000, 1, false)
    }

    #[test]
    fn quiet_voiced_onset_needs_no_leading_silence() {
        // Six harmonics of a quiet, sustained voiced sound from the first sample.
        let frame: Vec<i16> = (0..320)
            .map(|i| {
                let phase = std::f32::consts::TAU * 150.0 * i as f32 / 16_000.0;
                (40.0
                    * (1..=6)
                        .map(|h| (phase * h as f32).sin() / h as f32)
                        .sum::<f32>()) as i16
            })
            .collect();
        let raw: Vec<f32> = frame.iter().map(|&s| s as f32 / 32768.0).collect();
        let mut activity = VoiceActivity::default();
        for _ in 0..12 {
            activity = measure_voice(activity, &raw, 16_000, 1, false);
        }
        assert!(!heard_voice(activity.voiced_us));
        let mut check = QuietVoiceCheck::new();
        assert!((0..12).any(|_| check.observe(&frame)));
    }

    #[test]
    fn spectral_recheck_rejects_silence_and_separated_clicks() {
        let mut check = QuietVoiceCheck::new();
        for i in 0..100 {
            let mut frame = [0; 320];
            if i % 4 == 0 {
                frame[20] = 10_000;
            }
            assert!(!check.observe(&frame));
        }
    }

    #[test]
    fn adaptive_voice_accepts_quiet_speech_across_microphone_gains() {
        for gain in [0.25, 1.0, 4.0, 20.0] {
            let background = level(VoiceActivity::default(), 0.0002 * gain, 500);
            assert!(!heard_voice(background.voiced_us));
            let speech = level(background, 0.003 * gain, 200);
            assert!(heard_voice(speech.voiced_us), "gain {gain}");
        }
    }

    #[test]
    fn adaptive_voice_rejects_silence_stationary_noise_and_repeated_clicks() {
        for rms in [0.0, 0.0002, 0.005, 0.02] {
            let noise = level(VoiceActivity::default(), rms, 1000);
            assert!(!heard_voice(noise.voiced_us), "noise {rms}");
        }
        let mut activity = level(VoiceActivity::default(), 0.0002, 100);
        for _ in 0..100 {
            activity = level(activity, 0.2, 10);
            activity = level(activity, 0.0002, 60);
        }
        assert_eq!(activity.voiced_us, 0);
    }

    #[test]
    fn adaptive_voice_follows_changing_noise_without_learning_speech_as_noise() {
        let mut activity = VoiceActivity::default();
        for i in 0..200 {
            activity = level(activity, 0.0002 * (1.0 + i as f32 * 0.005), 10);
        }
        assert!(!heard_voice(activity.voiced_us));
        let higher_floor = activity.noise_rms.unwrap();
        assert!(higher_floor > 0.0003);
        activity = level(activity, 0.0001, 100);
        assert!(activity.noise_rms.unwrap() < higher_floor);
        let floor = activity.noise_rms;
        activity = level(activity, 0.002, 1000);
        assert!(heard_voice(activity.voiced_us));
        assert_eq!(activity.noise_rms, floor);
    }

    #[test]
    fn adaptive_voice_preserves_the_floor_across_muted_cues_and_invalid_input() {
        let background = level(VoiceActivity::default(), 0.002, 100);
        let muted = measure_voice(background, &vec![0.0; 4800], 16_000, 1, true);
        assert_eq!(muted.noise_rms, background.noise_rms);
        assert!(!heard_voice(level(muted, 0.002, 200).voiced_us));
        for bad in [f32::NAN, f32::INFINITY] {
            let invalid = level(background, bad, 10);
            assert_eq!(invalid.noise_rms, background.noise_rms);
            assert_eq!(invalid.voiced_us, 0);
        }
        assert_eq!(measure_voice(background, &[], 0, 0, false).voiced_us, 0);
    }

    #[test]
    fn adaptive_voice_handles_onset_and_requires_a_sustained_signal() {
        let onset = level(VoiceActivity::default(), 0.0002, 10);
        assert!(!heard_voice(level(onset, 0.003, 49).voiced_us));
        assert!(heard_voice(level(onset, 0.003, 50).voiced_us));
        let spike = level(VoiceActivity::default(), 0.5, 10);
        let recovered = level(spike, 0.0002, 100);
        assert!(heard_voice(level(recovered, 0.003, 100).voiced_us));
    }

    #[test]
    fn adaptive_voice_duration_uses_frames_not_samples_and_ignores_buffer_size() {
        for (rate, channels) in [(16_000, 1), (44_100, 2), (48_000, 2)] {
            let count = rate as usize / 10 * usize::from(channels);
            let background = measure_voice(
                VoiceActivity::default(),
                &vec![0.0002; count],
                rate,
                channels,
                false,
            );
            let speech = measure_voice(background, &vec![0.003; count], rate, channels, false);
            assert!(heard_voice(speech.voiced_us));
            assert!(speech.voiced_us.abs_diff(100_000) < 100);
            let mut click = vec![0.0002; count];
            click[..count / 10].fill(0.2);
            assert!(!heard_voice(
                measure_voice(background, &click, rate, channels, false).voiced_us
            ));
        }
    }

    #[test]
    fn capture_does_not_report_recording_before_the_backend_is_ready() {
        assert_eq!(initial_capture_state(), CaptureState::Starting);
    }

    #[test]
    fn a_single_noise_spike_is_not_voice_but_a_short_word_is() {
        // Observed on the user's mic: silence peaks for one ~11 ms buffer, "嗯" lasts ~384 ms.
        assert!(!heard_voice(0));
        assert!(!heard_voice(11_000));
        assert!(heard_voice(384_000));
    }

    #[test]
    fn audio_queue_preserves_a_minute_while_the_provider_connects() {
        assert_eq!(audio_channel_capacity(&AudioConfig::default()), 3_000);
    }

    #[test]
    fn resampler_preserves_sample_count_and_phase_across_512_sample_callbacks() {
        // 1 second of 1 kHz speech-band tone at 48 kHz, split into 512-sample CoreAudio callbacks.
        let input: Vec<f32> = (0..48_000)
            .map(|i| (std::f32::consts::TAU * 1000.0 * i as f32 / 48_000.0).sin())
            .collect();

        let mut chunked = StatefulResampler::new(48_000, 16_000);
        let mut chunked_out = Vec::new();
        for chunk in input.chunks(512) {
            chunked_out.extend(chunked.process(chunk));
        }

        let mut whole = StatefulResampler::new(48_000, 16_000);
        let whole_out = whole.process(&input);

        // Exact 3:1 ratio with zero dropped samples (old code dropped 63 samples per second).
        assert_eq!(chunked_out.len(), 16_000);
        assert_eq!(chunked_out.len(), whole_out.len());
        let max_diff = chunked_out
            .iter()
            .zip(&whole_out)
            .map(|(a, b)| (a - b).abs())
            .fold(0.0f32, f32::max);
        assert!(max_diff < 1e-6, "chunk boundary drift: {max_diff}");

        // Also verify non-integer 44.1 kHz -> 16 kHz ratio across 512-sample callbacks.
        let input_44k: Vec<f32> = (0..44_100)
            .map(|i| (std::f32::consts::TAU * 1000.0 * i as f32 / 44_100.0).sin())
            .collect();
        let mut r44_chunked = StatefulResampler::new(44_100, 16_000);
        let mut out_44_chunked = Vec::new();
        for chunk in input_44k.chunks(512) {
            out_44_chunked.extend(r44_chunked.process(chunk));
        }
        let mut r44_whole = StatefulResampler::new(44_100, 16_000);
        let out_44_whole = r44_whole.process(&input_44k);
        assert_eq!(out_44_chunked.len(), out_44_whole.len());
        assert!(out_44_chunked.len().abs_diff(16_000) <= 1);
        let max_diff_44 = out_44_chunked
            .iter()
            .zip(&out_44_whole)
            .map(|(a, b)| (a - b).abs())
            .fold(0.0f32, f32::max);
        assert!(
            max_diff_44 < 1e-6,
            "44.1k chunk boundary drift: {max_diff_44}"
        );
    }

    #[test]
    fn resampler_passes_speech_and_attenuates_aliasing_frequencies() {
        let measure_rms = |freq_hz: f32| -> f32 {
            let input: Vec<f32> = (0..48_000)
                .map(|i| (std::f32::consts::TAU * freq_hz * i as f32 / 48_000.0).sin())
                .collect();
            let mut resampler = StatefulResampler::new(48_000, 16_000);
            let out = resampler.process(&input);
            // Skip initial filter transient.
            let steady = &out[1000..];
            (steady.iter().map(|s| s * s).sum::<f32>() / steady.len() as f32).sqrt()
        };

        let speech_rms = measure_rms(1000.0);
        let alias_12k_rms = measure_rms(12_000.0);
        let alias_16k_rms = measure_rms(16_000.0);

        // Full-scale sine RMS is ~0.7071. Speech band stays intact; aliasing tones are crushed.
        assert!(
            speech_rms > 0.69,
            "speech attenuated too much: {speech_rms}"
        );
        assert!(
            alias_12k_rms < 0.015,
            "12 kHz aliasing not attenuated enough: {alias_12k_rms}"
        );
        assert!(
            alias_16k_rms < 0.002,
            "16 kHz aliasing not attenuated enough: {alias_16k_rms}"
        );
    }

    #[test]
    fn highpass_attenuates_dc_and_low_rumble_while_preserving_speech() {
        let measure_rms = |freq_hz: f32, dc_offset: f32| -> f32 {
            let mut hpf =
                BiquadHighpass::new(16_000.0, HPF_CUTOFF_HZ, std::f64::consts::FRAC_1_SQRT_2);
            let out: Vec<f32> = (0..16_000)
                .map(|i| {
                    let x = dc_offset
                        + if freq_hz > 0.0 {
                            (std::f32::consts::TAU * freq_hz * i as f32 / 16_000.0).sin()
                        } else {
                            0.0
                        };
                    hpf.process(f64::from(x)) as f32
                })
                .collect();
            let steady = &out[2_000..];
            (steady.iter().map(|s| s * s).sum::<f32>() / steady.len() as f32).sqrt()
        };

        let dc_rms = measure_rms(0.0, 0.5);
        let rumble_30hz_rms = measure_rms(30.0, 0.0);
        let hum_50hz_rms = measure_rms(50.0, 0.0);
        let speech_300hz_rms = measure_rms(300.0, 0.0);
        let speech_1khz_rms = measure_rms(1_000.0, 0.0);

        assert!(dc_rms < 1e-4, "DC offset leaked: {dc_rms}");
        assert!(
            rumble_30hz_rms < 0.10,
            "30 Hz rumble not attenuated enough: {rumble_30hz_rms}"
        );
        assert!(
            hum_50hz_rms < 0.25,
            "50 Hz hum not attenuated enough: {hum_50hz_rms}"
        );
        assert!(
            speech_300hz_rms > 0.70,
            "300 Hz speech attenuated too much: {speech_300hz_rms}"
        );
        assert!(
            speech_1khz_rms > 0.705,
            "1 kHz speech attenuated too much: {speech_1khz_rms}"
        );
    }

    #[test]
    fn speech_preprocessor_boosts_quiet_speech_without_pumping_silence_or_stationary_noise() {
        let rms_of = |slice: &[f32]| -> f32 {
            (slice.iter().map(|s| s * s).sum::<f32>() / slice.len().max(1) as f32).sqrt()
        };

        // Pure silence stays silent with unity gain.
        let mut silence = vec![0.0f32; 16_000];
        let mut proc_silence = SpeechPreprocessor::new(16_000);
        proc_silence.process_in_place(&mut silence, false);
        assert_eq!(rms_of(&silence), 0.0);
        assert!((proc_silence.gain - 1.0).abs() < 1e-6);

        // Stationary background noise does not trigger AGC boost.
        let mut stationary: Vec<f32> = (0..32_000)
            .map(|i| 0.014 * (std::f32::consts::TAU * 600.0 * i as f32 / 16_000.0).sin())
            .collect();
        let mut proc_noise = SpeechPreprocessor::new(16_000);
        proc_noise.process_in_place(&mut stationary, false);
        assert!(
            (proc_noise.gain - 1.0).abs() < 1e-3,
            "stationary noise should not be boosted: gain={}",
            proc_noise.gain
        );

        // Quiet speech (-34 dBFS RMS) after a brief noise floor (-48 dBFS) lifts near -20 dBFS.
        let mut quiet_speech: Vec<f32> = (0..32_000)
            .map(|i| {
                let amp = if i < 3_200 { 0.0056 } else { 0.028 };
                amp * (std::f32::consts::TAU * 400.0 * i as f32 / 16_000.0).sin()
            })
            .collect();
        let mut proc_quiet = SpeechPreprocessor::new(16_000);
        proc_quiet.process_in_place(&mut quiet_speech, false);
        let tail_rms = rms_of(&quiet_speech[16_000..]);
        assert!(
            (0.08..=0.12).contains(&tail_rms),
            "expected quiet speech near -20 dBFS (0.10 RMS), got {tail_rms}"
        );

        // Normal -20 dBFS speech stays transparent without overshoot.
        let mut normal_speech: Vec<f32> = (0..32_000)
            .map(|i| {
                let amp = if i < 3_200 { 0.01 } else { 0.1414 };
                amp * (std::f32::consts::TAU * 400.0 * i as f32 / 16_000.0).sin()
            })
            .collect();
        let mut proc_normal = SpeechPreprocessor::new(16_000);
        proc_normal.process_in_place(&mut normal_speech, false);
        let normal_tail_rms = rms_of(&normal_speech[16_000..]);
        assert!(
            (0.09..=0.11).contains(&normal_tail_rms),
            "normal speech should stay near 0.10 RMS, got {normal_tail_rms}"
        );
    }

    #[test]
    fn speech_preprocessor_limits_loud_transients_and_handles_invalid_samples() {
        let mut loud: Vec<f32> = (0..16_000)
            .map(|i| 0.85 * (std::f32::consts::TAU * 400.0 * i as f32 / 16_000.0).sin())
            .collect();
        loud[8_000] = 5.0;
        loud[8_001] = -5.0;
        loud[8_002] = f32::NAN;
        loud[8_003] = f32::INFINITY;

        let mut proc = SpeechPreprocessor::new(16_000);
        proc.process_in_place(&mut loud, false);

        assert!(loud.iter().all(|s| s.is_finite()));
        let peak = loud.iter().map(|s| s.abs()).fold(0.0f32, f32::max);
        assert!(peak < 0.95, "soft limiter ceiling exceeded: {peak}");
        assert!(
            proc.gain < 0.6,
            "loud signal should attenuate gain: {}",
            proc.gain
        );
    }

    #[test]
    fn speech_preprocessor_preserves_state_across_muted_cues_and_chunk_boundaries() {
        let input: Vec<f32> = (0..16_000)
            .map(|i| {
                let amp = if i < 2_400 { 0.006 } else { 0.03 };
                amp * (std::f32::consts::TAU * 350.0 * i as f32 / 16_000.0).sin()
            })
            .collect();

        let mut whole = input.clone();
        let mut proc_whole = SpeechPreprocessor::new(16_000);
        proc_whole.process_in_place(&mut whole, false);

        let mut chunked = input.clone();
        let mut proc_chunked = SpeechPreprocessor::new(16_000);
        for chunk in chunked.chunks_mut(170) {
            proc_chunked.process_in_place(chunk, false);
        }
        assert_eq!(whole, chunked);

        // Muted cue gaps output silence without dropping noise floor or changing target gain.
        let floor_before = proc_whole.noise_floor;
        let target_before = proc_whole.target_gain;
        let mut muted_block = vec![0.5f32; 800];
        proc_whole.process_in_place(&mut muted_block, true);
        assert!(muted_block.iter().all(|&s| s == 0.0));
        assert_eq!(proc_whole.noise_floor, floor_before);
        assert_eq!(proc_whole.target_gain, target_before);
    }

    #[tokio::test]
    async fn capture_startup_waits_for_the_backend_ready_signal() {
        let (_notifier, waiter) = capture_startup_channel();

        assert!(
            tokio::time::timeout(Duration::from_millis(20), waiter.wait())
                .await
                .is_err(),
            "capture startup completed before the backend reported readiness"
        );
    }

    #[tokio::test]
    async fn capture_startup_completes_after_the_backend_is_ready() {
        let (mut notifier, waiter) = capture_startup_channel();
        let ready_at = crate::recording_deadline::CaptureReadyAt::now();
        notifier.ready(ready_at);

        let observed = waiter.wait().await.unwrap();
        assert_eq!(observed.unix_millis, ready_at.unix_millis);
        assert_eq!(observed.monotonic, ready_at.monotonic);
    }

    #[tokio::test]
    async fn capture_startup_propagates_backend_failure() {
        let (mut notifier, waiter) = capture_startup_channel();
        notifier.failed("input device unavailable".to_string());

        assert_eq!(
            waiter.wait().await,
            Err("input device unavailable".to_string())
        );
    }
}
