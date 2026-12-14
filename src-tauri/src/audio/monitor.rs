use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use serde::Serialize;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tauri::Emitter;

const EMIT_INTERVAL: Duration = Duration::from_millis(45);
const MIN_DBFS: f32 = -60.0;
const FULL_SCALE_DBFS: f32 = -6.0;
const RELEASE_DECAY: f32 = 0.72;

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct MicLevelReading {
    pub level: f32,
    pub dbfs: f32,
    pub device_name: String,
}

/// Convert linear RMS (0.0..=1.0) into perceptual meter level (0.0..=1.0) and dBFS (-60.0..=0.0).
pub fn rms_to_meter(rms: f32) -> (f32, f32) {
    if !rms.is_finite() || rms <= 1e-6 {
        return (0.0, MIN_DBFS);
    }
    let clamped = rms.min(1.0);
    let dbfs = (20.0 * clamped.log10()).clamp(MIN_DBFS, 0.0);
    let level = ((dbfs - MIN_DBFS) / (FULL_SCALE_DBFS - MIN_DBFS)).clamp(0.0, 1.0);
    (level, dbfs)
}

fn smooth_meter(previous: f32, incoming: f32) -> f32 {
    if incoming >= previous {
        incoming
    } else {
        (previous * RELEASE_DECAY).max(incoming)
    }
}

fn compute_rms_f32(samples: &[f32]) -> f32 {
    if samples.is_empty() {
        return 0.0;
    }
    let sum_sq: f32 = samples
        .iter()
        .map(|&s| if s.is_finite() { s * s } else { 0.0 })
        .sum();
    (sum_sq / samples.len() as f32).sqrt()
}

fn compute_rms_i16(samples: &[i16]) -> f32 {
    if samples.is_empty() {
        return 0.0;
    }
    let sum_sq: f32 = samples
        .iter()
        .map(|&s| {
            let n = f32::from(s) / 32768.0;
            n * n
        })
        .sum();
    (sum_sq / samples.len() as f32).sqrt()
}

fn compute_rms_u16(samples: &[u16]) -> f32 {
    if samples.is_empty() {
        return 0.0;
    }
    let sum_sq: f32 = samples
        .iter()
        .map(|&s| {
            let n = (f32::from(s) - 32768.0) / 32768.0;
            n * n
        })
        .sum();
    (sum_sq / samples.len() as f32).sqrt()
}

struct ActiveMonitor {
    stop_tx: std::sync::mpsc::Sender<()>,
}

/// Manages a lightweight, non-recording microphone level monitor for the HomePage quick test.
/// Dropping or calling `stop()` immediately tears down the OS input stream so real dictation
/// never competes for the audio device.
#[derive(Default)]
pub struct MicMonitorState {
    active: Mutex<Option<ActiveMonitor>>,
}

impl MicMonitorState {
    pub fn start(&self, app: tauri::AppHandle) -> Result<String, String> {
        self.stop();

        let (stop_tx, stop_rx) = std::sync::mpsc::channel::<()>();
        let (ready_tx, ready_rx) = std::sync::mpsc::sync_channel::<Result<String, String>>(1);

        std::thread::Builder::new()
            .name("penfall-mic-monitor".to_string())
            .spawn(move || {
                run_monitor(app, stop_rx, ready_tx);
            })
            .map_err(|e| format!("Failed to spawn microphone monitor thread: {e}"))?;

        let device_name = ready_rx
            .recv_timeout(Duration::from_secs(5))
            .map_err(|_| "Timed out starting microphone monitor".to_string())??;

        *self.active.lock().unwrap_or_else(|e| e.into_inner()) = Some(ActiveMonitor { stop_tx });
        Ok(device_name)
    }

    pub fn stop(&self) {
        let active = self.active.lock().unwrap_or_else(|e| e.into_inner()).take();
        if let Some(monitor) = active {
            let _ = monitor.stop_tx.send(());
        }
    }

    pub fn is_running(&self) -> bool {
        self.active
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .is_some()
    }
}

fn run_monitor(
    app: tauri::AppHandle,
    stop_rx: std::sync::mpsc::Receiver<()>,
    ready_tx: std::sync::mpsc::SyncSender<Result<String, String>>,
) {
    let host = cpal::default_host();
    let Some(device) = host.default_input_device() else {
        let _ = ready_tx.send(Err("No input device available".to_string()));
        return;
    };

    let device_name = device
        .name()
        .unwrap_or_else(|_| "Default Microphone".to_string());

    let default_config = match device.default_input_config() {
        Ok(config) => config,
        Err(error) => {
            let _ = ready_tx.send(Err(format!("Failed to read microphone config: {error}")));
            return;
        }
    };

    let sample_format = default_config.sample_format();
    let stream_config: cpal::StreamConfig = default_config.into();
    let latest_rms = Arc::new(AtomicU32::new(0.0f32.to_bits()));

    let err_fn = |err: cpal::StreamError| {
        tracing::debug!("Microphone monitor stream error: {err}");
    };

    let stream_result = match sample_format {
        cpal::SampleFormat::F32 => {
            let rms_slot = latest_rms.clone();
            device.build_input_stream(
                &stream_config,
                move |data: &[f32], _: &cpal::InputCallbackInfo| {
                    rms_slot.store(compute_rms_f32(data).to_bits(), Ordering::Relaxed);
                },
                err_fn,
                None,
            )
        }
        cpal::SampleFormat::I16 => {
            let rms_slot = latest_rms.clone();
            device.build_input_stream(
                &stream_config,
                move |data: &[i16], _: &cpal::InputCallbackInfo| {
                    rms_slot.store(compute_rms_i16(data).to_bits(), Ordering::Relaxed);
                },
                err_fn,
                None,
            )
        }
        cpal::SampleFormat::U16 => {
            let rms_slot = latest_rms.clone();
            device.build_input_stream(
                &stream_config,
                move |data: &[u16], _: &cpal::InputCallbackInfo| {
                    rms_slot.store(compute_rms_u16(data).to_bits(), Ordering::Relaxed);
                },
                err_fn,
                None,
            )
        }
        other => {
            let _ = ready_tx.send(Err(format!("Unsupported microphone format: {other:?}")));
            return;
        }
    };

    let stream = match stream_result {
        Ok(stream) => stream,
        Err(error) => {
            let _ = ready_tx.send(Err(format!("Failed to open microphone stream: {error}")));
            return;
        }
    };

    if let Err(error) = stream.play() {
        let _ = ready_tx.send(Err(format!("Failed to start microphone monitor: {error}")));
        return;
    }

    let _ = ready_tx.send(Ok(device_name.clone()));
    let mut smoothed = 0.0f32;

    loop {
        match stop_rx.recv_timeout(EMIT_INTERVAL) {
            Ok(()) | Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => break,
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {
                let rms = f32::from_bits(latest_rms.swap(0.0f32.to_bits(), Ordering::Relaxed));
                let (raw_level, dbfs) = rms_to_meter(rms);
                smoothed = smooth_meter(smoothed, raw_level);
                let _ = app.emit(
                    "mic:level",
                    MicLevelReading {
                        level: smoothed,
                        dbfs,
                        device_name: device_name.clone(),
                    },
                );
            }
        }
    }

    drop(stream);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rms_to_meter_maps_silence_speech_and_clipping() {
        assert_eq!(rms_to_meter(0.0), (0.0, -60.0));
        assert_eq!(rms_to_meter(f32::NAN), (0.0, -60.0));
        assert_eq!(rms_to_meter(-0.5), (0.0, -60.0));

        // -20 dBFS typical conversational speech
        let (speech_level, speech_dbfs) = rms_to_meter(0.1);
        assert!((speech_dbfs - -20.0).abs() < 0.05);
        assert!(speech_level > 0.7 && speech_level < 0.78);

        // Full-scale or above clamps to 1.0 / 0.0 dBFS
        let (peak_level, peak_dbfs) = rms_to_meter(1.5);
        assert_eq!(peak_level, 1.0);
        assert_eq!(peak_dbfs, 0.0);
    }

    #[test]
    fn smooth_meter_attacks_immediately_and_decays_gradually() {
        assert_eq!(smooth_meter(0.1, 0.8), 0.8);
        let decayed = smooth_meter(0.8, 0.0);
        assert!(decayed < 0.8 && decayed > 0.5);
    }

    #[test]
    fn monitor_state_stop_is_idempotent_when_idle() {
        let state = MicMonitorState::default();
        assert!(!state.is_running());
        state.stop();
        assert!(!state.is_running());
    }
}
