use std::path::{Path, PathBuf};

/// Cap a single saved recording at ~20 MB (~10.9 minutes of 16 kHz 16-bit mono PCM).
pub const MAX_RAW_RECORDING_BYTES: usize = 20 * 1024 * 1024;
/// Keep only the newest recordings so disk usage stays bounded.
pub const MAX_RAW_RECORDING_FILES: usize = 50;

pub fn recordings_dir(app_data_dir: &Path) -> PathBuf {
    app_data_dir.join("recordings")
}

/// Append raw 16-bit PCM bytes without exceeding `MAX_RAW_RECORDING_BYTES`
/// or splitting a 2-byte sample.
pub fn append_pcm_capped(buf: &mut Vec<u8>, chunk: &[u8]) {
    let remaining = MAX_RAW_RECORDING_BYTES.saturating_sub(buf.len());
    let to_copy = chunk.len().min(remaining) & !1;
    if to_copy > 0 {
        buf.extend_from_slice(&chunk[..to_copy]);
    }
}

/// Write a 16-bit mono WAV file into `dir` and prune old `.wav` files beyond `MAX_RAW_RECORDING_FILES`.
pub fn save_raw_recording(dir: &Path, pcm: &[u8], sample_rate: u32) -> std::io::Result<PathBuf> {
    save_raw_recording_with_limit(dir, pcm, sample_rate, MAX_RAW_RECORDING_FILES)
}

fn save_raw_recording_with_limit(
    dir: &Path,
    pcm: &[u8],
    sample_rate: u32,
    max_files: usize,
) -> std::io::Result<PathBuf> {
    if pcm.is_empty() || sample_rate == 0 {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "cannot save empty PCM audio",
        ));
    }

    std::fs::create_dir_all(dir)?;

    let even_len = pcm.len() & !1;
    let wav =
        crate::stt::whisper_compat::WhisperCompatProvider::build_wav(&pcm[..even_len], sample_rate);
    let stem = chrono::Local::now().format("%Y%m%d-%H%M%S-%3f").to_string();
    let path = unique_wav_path(dir, &stem);
    std::fs::write(&path, wav)?;
    prune_old_recordings(dir, max_files);
    Ok(path)
}

fn unique_wav_path(dir: &Path, stem: &str) -> PathBuf {
    let candidate = dir.join(format!("{stem}.wav"));
    if !candidate.exists() {
        return candidate;
    }
    for suffix in 1u32.. {
        let next = dir.join(format!("{stem}-{suffix}.wav"));
        if !next.exists() {
            return next;
        }
    }
    unreachable!("u32 counter exhausted while allocating WAV filename")
}

fn prune_old_recordings(dir: &Path, max_files: usize) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    let mut wav_files: Vec<PathBuf> = entries
        .filter_map(|entry| entry.ok().map(|e| e.path()))
        .filter(|path| {
            path.is_file()
                && path
                    .extension()
                    .and_then(|ext| ext.to_str())
                    .is_some_and(|ext| ext.eq_ignore_ascii_case("wav"))
        })
        .collect();

    if wav_files.len() <= max_files {
        return;
    }

    wav_files.sort();
    let remove_count = wav_files.len() - max_files;
    for old_path in wav_files.into_iter().take(remove_count) {
        let _ = std::fs::remove_file(old_path);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(label: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "penfall-recording-test-{label}-{}",
            uuid::Uuid::new_v4()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn save_raw_recording_writes_valid_wav_and_prunes_oldest() {
        let dir = temp_dir("prune");
        let pcm = vec![0x12u8, 0x34, 0x56, 0x78];

        let first = save_raw_recording_with_limit(&dir, &pcm, 16_000, 2).unwrap();
        let bytes = std::fs::read(&first).unwrap();
        assert_eq!(&bytes[0..4], b"RIFF");
        assert_eq!(&bytes[8..12], b"WAVE");
        assert_eq!(&bytes[44..], pcm.as_slice());

        std::thread::sleep(std::time::Duration::from_millis(2));
        let second = save_raw_recording_with_limit(&dir, &pcm, 16_000, 2).unwrap();
        std::thread::sleep(std::time::Duration::from_millis(2));
        let third = save_raw_recording_with_limit(&dir, &pcm, 16_000, 2).unwrap();

        assert!(!first.exists());
        assert!(second.exists());
        assert!(third.exists());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn unique_wav_path_avoids_overwriting_same_millisecond_file() {
        let dir = temp_dir("unique");
        let first = unique_wav_path(&dir, "20261208-174000-001");
        std::fs::write(&first, b"a").unwrap();
        let second = unique_wav_path(&dir, "20261208-174000-001");
        assert_ne!(first, second);
        assert!(second
            .file_name()
            .unwrap()
            .to_str()
            .unwrap()
            .ends_with("-1.wav"));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn append_pcm_capped_respects_limit_and_sample_alignment() {
        let mut buf = vec![0u8; MAX_RAW_RECORDING_BYTES - 3];
        append_pcm_capped(&mut buf, &[1, 2, 3, 4]);
        assert_eq!(buf.len(), MAX_RAW_RECORDING_BYTES - 1);
        assert_eq!(&buf[buf.len() - 2..], &[1, 2]);
    }
}
