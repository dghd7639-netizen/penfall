use std::sync::Mutex;
use std::time::{Duration, Instant};

use serde::Serialize;

use crate::app_detector::types::RecordingContext;
use crate::llm::CorrectionRule;
use crate::storage::DictionaryEntry;
use crate::voice_intent::VoiceMode;

/// Keep the last failed recording in memory for 5 minutes so the user can retry
/// recognition without re-speaking, while bounding memory retention.
pub const RECOVERY_TTL: Duration = Duration::from_secs(300);

/// Payload sent to the capsule when speech recognition failed but the captured
/// audio was preserved in memory for one-click retry.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AudioRecoveryNotice {
    pub duration_ms: u64,
    pub reason: Option<String>,
    pub partial_text: Option<String>,
    pub has_local_fallback: bool,
}

#[derive(Clone)]
pub struct AudioRecoverySnapshot {
    pub pcm: Vec<u8>,
    pub sample_rate: u32,
    pub duration_ms: u64,
    pub captured_at: Instant,
    pub app_ctx: RecordingContext,
    pub voice_mode: VoiceMode,
    pub selected_text: Option<String>,
    pub dictionary_words: Vec<DictionaryEntry>,
    pub correction_rules: Vec<CorrectionRule>,
    pub hotwords: Vec<String>,
    pub partial_text: Option<String>,
    pub reason: Option<String>,
    pub translation_target: Option<String>,
}

impl AudioRecoverySnapshot {
    pub fn notice(&self, has_local_fallback: bool) -> AudioRecoveryNotice {
        AudioRecoveryNotice {
            duration_ms: self.duration_ms,
            reason: self.reason.clone(),
            partial_text: self.partial_text.clone(),
            has_local_fallback,
        }
    }
}

/// Compute duration in milliseconds for 16-bit mono PCM bytes.
pub fn pcm_duration_ms(pcm_bytes: usize, sample_rate: u32) -> u64 {
    if pcm_bytes < 2 || sample_rate == 0 {
        return 0;
    }
    let samples = (pcm_bytes / 2) as u64;
    samples.saturating_mul(1000) / u64::from(sample_rate)
}

#[derive(Default)]
pub struct AudioRecoveryStore {
    inner: Mutex<Option<AudioRecoverySnapshot>>,
}

impl AudioRecoveryStore {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn save(&self, snapshot: AudioRecoverySnapshot) {
        if snapshot.pcm.len() < 2 {
            return;
        }
        *self.inner.lock().unwrap_or_else(|e| e.into_inner()) = Some(snapshot);
    }

    pub fn peek_valid(&self, now: Instant) -> Option<AudioRecoverySnapshot> {
        let mut guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        let valid = guard
            .as_ref()
            .is_some_and(|snap| now.saturating_duration_since(snap.captured_at) <= RECOVERY_TTL);
        if !valid {
            *guard = None;
            return None;
        }
        guard.clone()
    }

    pub fn clear(&self) {
        *self.inner.lock().unwrap_or_else(|e| e.into_inner()) = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app_detector::types::{BrowserAccessStatus, ContextProfile, TargetAppGuard};

    fn sample_snapshot(pcm_len: usize, captured_at: Instant) -> AudioRecoverySnapshot {
        AudioRecoverySnapshot {
            pcm: vec![0x12u8; pcm_len],
            sample_rate: 16_000,
            duration_ms: pcm_duration_ms(pcm_len, 16_000),
            captured_at,
            app_ctx: RecordingContext {
                profile: ContextProfile::general_native(),
                target_guard: TargetAppGuard::default(),
                mapped_scene_id: None,
                browser_access_status: BrowserAccessStatus::NotApplicable,
                browser_target: None,
            },
            voice_mode: VoiceMode::Dictate,
            selected_text: None,
            dictionary_words: Vec::new(),
            correction_rules: Vec::new(),
            hotwords: Vec::new(),
            partial_text: Some("partial".to_string()),
            reason: Some("network error".to_string()),
            translation_target: None,
        }
    }

    #[test]
    fn pcm_duration_ms_computes_16khz_mono_duration() {
        assert_eq!(pcm_duration_ms(0, 16_000), 0);
        assert_eq!(pcm_duration_ms(32_000, 16_000), 1000);
        assert_eq!(pcm_duration_ms(320_000, 16_000), 10_000);
    }

    #[test]
    fn store_saves_peeks_expires_and_clears() {
        let store = AudioRecoveryStore::new();
        let start = Instant::now();

        store.save(sample_snapshot(0, start));
        assert!(store.peek_valid(start).is_none());

        store.save(sample_snapshot(32_000, start));
        let snap = store.peek_valid(start + Duration::from_secs(60)).unwrap();
        assert_eq!(snap.duration_ms, 1000);
        assert_eq!(snap.notice(true).has_local_fallback, true);

        // Expired after RECOVERY_TTL
        assert!(store
            .peek_valid(start + RECOVERY_TTL + Duration::from_secs(1))
            .is_none());
        // Already cleared on expiry
        assert!(store.peek_valid(start).is_none());

        store.save(sample_snapshot(64_000, start));
        store.clear();
        assert!(store.peek_valid(start).is_none());
    }
}
