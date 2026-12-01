//! Compares Alibaba Cloud speech models on your own recordings, using Penfall's real streaming
//! clients, and scores each one by character error rate (CER) against what you actually said.
//!
//! Put the clips in one folder: `clip1.m4a` (any format `afconvert` reads) next to `clip1.txt`
//! holding the exact words spoken. An optional `hotwords.txt` (one term per line) is sent to the
//! models that accept instant hot words. Then:
//!
//!     cargo run --example asr_compare -- <folder> [--models a,b,c] [--speed 1]
//!
//! The DashScope key comes from `DASHSCOPE_API_KEY`, or else from the key Penfall saved in the
//! keychain (macOS asks once to allow access). Region, Workspace ID and language come from
//! Penfall's settings. Results go to `<folder>/asr-compare-results.md` and `.csv`.

use std::{
    path::{Path, PathBuf},
    process::Command,
    time::{Duration, Instant},
};

use opentypeless_lib::{
    credentials::{CredentialSecretReader, SystemCredentialVault},
    stt::{
        aliyun_qwen3_asr::ALIYUN_QWEN3_ASR_PROVIDER,
        aliyun_qwen_audio::{region_setting, ALIYUN_QWEN_AUDIO_PROVIDER},
        create_provider, SttConfig, TranscriptEvent,
    },
};
use unicode_normalization::UnicodeNormalization;

const DEFAULT_MODELS: &[&str] = &[
    "qwen-audio-3.1-asr-flash-streaming",
    "fun-asr-realtime",
    "qwen3-asr-flash-realtime",
    "paraformer-realtime-v2",
];
const AUDIO_EXTENSIONS: &[&str] = &["wav", "m4a", "mp3", "aac", "caf", "aiff", "flac", "mp4"];
/// 100 ms of 16 kHz 16-bit mono PCM, the chunk size Penfall's recorder sends.
const CHUNK_BYTES: usize = 3200;

struct Settings {
    region: String,
    workspace_id: String,
    language: Option<String>,
}

struct Clip {
    name: String,
    pcm: Vec<u8>,
    reference: Option<String>,
}

struct Outcome {
    text: String,
    /// Time from the last audio chunk to the final transcript.
    finish_latency: Duration,
    error: Option<String>,
}

fn provider_for(model: &str) -> &'static str {
    if model.starts_with("qwen3-asr-flash-realtime") {
        ALIYUN_QWEN3_ASR_PROVIDER
    } else {
        ALIYUN_QWEN_AUDIO_PROVIDER
    }
}

fn load_settings() -> Settings {
    let path =
        dirs_home().join("Library/Application Support/com.hanbala.voice-input-mvp/settings.json");
    let config = std::fs::read_to_string(&path)
        .ok()
        .and_then(|text| serde_json::from_str::<serde_json::Value>(&text).ok())
        .and_then(|value| value.get("app_config").cloned())
        .unwrap_or_default();
    let get = |key: &str| {
        config
            .get(key)
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string()
    };
    let region = match get("stt_aliyun_qwen_region") {
        r if r.is_empty() => "china-mainland".to_string(),
        r => r,
    };
    let language = match get("stt_language") {
        l if l.is_empty() || l == "multi" => None,
        l => Some(l),
    };
    Settings {
        region,
        workspace_id: get("stt_aliyun_workspace_id"),
        language,
    }
}

fn dirs_home() -> PathBuf {
    PathBuf::from(std::env::var("HOME").expect("HOME is set"))
}

fn api_key_for(provider: &str) -> Option<String> {
    if let Ok(key) = std::env::var("DASHSCOPE_API_KEY") {
        if !key.trim().is_empty() {
            return Some(key.trim().to_string());
        }
    }
    SystemCredentialVault
        .get_secret("stt", provider)
        .ok()
        .flatten()
        .filter(|key| !key.trim().is_empty())
}

/// Converts any audio file to 16 kHz mono 16-bit PCM with macOS `afconvert`.
fn load_pcm(path: &Path, scratch: &Path) -> Result<Vec<u8>, String> {
    let wav = scratch.join(format!(
        "{}.wav",
        path.file_stem().unwrap_or_default().to_string_lossy()
    ));
    let status = Command::new("afconvert")
        .args(["-f", "WAVE", "-d", "LEI16@16000", "-c", "1"])
        .arg(path)
        .arg(&wav)
        .status()
        .map_err(|e| format!("afconvert failed to start: {e}"))?;
    if !status.success() {
        return Err(format!("afconvert could not convert {}", path.display()));
    }
    let bytes = std::fs::read(&wav).map_err(|e| e.to_string())?;
    // Walk the RIFF chunks to the `data` chunk.
    let mut pos = 12;
    while pos + 8 <= bytes.len() {
        let id = &bytes[pos..pos + 4];
        let size = u32::from_le_bytes(bytes[pos + 4..pos + 8].try_into().unwrap()) as usize;
        if id == b"data" {
            let end = (pos + 8 + size).min(bytes.len());
            return Ok(bytes[pos + 8..end].to_vec());
        }
        pos += 8 + size + (size & 1);
    }
    Err(format!("no audio data in {}", path.display()))
}

fn load_clips(dir: &Path) -> Vec<Clip> {
    let scratch = std::env::temp_dir().join(format!("asr-compare-{}", std::process::id()));
    std::fs::create_dir_all(&scratch).expect("create scratch dir");
    let mut paths: Vec<PathBuf> = std::fs::read_dir(dir)
        .unwrap_or_else(|e| panic!("cannot read {}: {e}", dir.display()))
        .filter_map(|entry| entry.ok().map(|e| e.path()))
        .filter(|p| {
            p.extension()
                .and_then(|e| e.to_str())
                .is_some_and(|e| AUDIO_EXTENSIONS.contains(&e.to_ascii_lowercase().as_str()))
        })
        .collect();
    paths.sort();
    let clips = paths
        .iter()
        .filter_map(|path| match load_pcm(path, &scratch) {
            Ok(pcm) => Some(Clip {
                name: path.file_name().unwrap().to_string_lossy().into_owned(),
                reference: std::fs::read_to_string(path.with_extension("txt"))
                    .ok()
                    .map(|t| t.trim().to_string())
                    .filter(|t| !t.is_empty()),
                pcm,
            }),
            Err(error) => {
                eprintln!("skipping {}: {error}", path.display());
                None
            }
        })
        .collect();
    let _ = std::fs::remove_dir_all(&scratch);
    clips
}

/// Streams one clip to one model at the requested pace, the way Penfall does.
async fn transcribe(
    model: &str,
    clip: &Clip,
    settings: &Settings,
    hotwords: &[String],
    chunk_interval: Duration,
) -> Outcome {
    let fail = |error: String| Outcome {
        text: String::new(),
        finish_latency: Duration::ZERO,
        error: Some(error),
    };
    let provider_name = provider_for(model);
    let Some(api_key) = api_key_for(provider_name) else {
        return fail(format!("no API key for {provider_name}"));
    };
    let mut provider = match create_provider(provider_name, None, None) {
        Ok(p) => p,
        Err(e) => return fail(e.to_string()),
    };
    let provider_region = if provider_name == ALIYUN_QWEN_AUDIO_PROVIDER {
        region_setting(&settings.region, &settings.workspace_id)
    } else {
        settings.region.clone()
    };
    let config = SttConfig {
        api_key,
        language: settings.language.clone(),
        model: Some(model.to_string()),
        provider_region: Some(provider_region),
        hotwords: hotwords.to_vec(),
        ..SttConfig::default()
    };
    if let Err(e) = provider.connect(&config).await {
        return fail(format!("connect: {e}"));
    }

    let mut text = String::new();
    let mut chunks = clip.pcm.chunks(CHUNK_BYTES);
    let mut ticker = tokio::time::interval(chunk_interval);
    loop {
        tokio::select! {
            _ = ticker.tick() => match chunks.next() {
                Some(chunk) => {
                    if let Err(e) = provider.send_audio(chunk).await {
                        return fail(format!("send: {e}"));
                    }
                }
                None => break,
            },
            event = provider.recv_transcript() => match event {
                Ok(Some(TranscriptEvent::Final { text: t, .. })) => {
                    text.push_str(&t);
                    text.push(' ');
                }
                Ok(Some(TranscriptEvent::Error { message })) => return fail(message),
                Err(e) => return fail(e.to_string()),
                _ => {}
            },
        }
    }
    let finish_started = Instant::now();
    match provider.disconnect().await {
        Ok(Some(rest)) => text.push_str(&rest),
        Ok(None) => {}
        Err(e) => return fail(format!("finish: {e}")),
    }
    Outcome {
        text: text.trim().to_string(),
        finish_latency: finish_started.elapsed(),
        error: None,
    }
}

/// Keeps only letters and digits (Chinese characters count as letters), after NFKC folding and
/// lowercasing, so punctuation and spacing differences are not counted as errors. Each digit is
/// read as its Chinese numeral, so "3点" and "三点" match (a multi-digit "30" still differs from
/// "三十").
fn normalize(text: &str) -> Vec<char> {
    const NUMERALS: [char; 10] = ['零', '一', '二', '三', '四', '五', '六', '七', '八', '九'];
    text.nfkc()
        .flat_map(char::to_lowercase)
        .filter(|c| c.is_alphanumeric())
        .map(|c| match c {
            '0'..='9' => NUMERALS[c as usize - '0' as usize],
            '〇' => '零',
            other => other,
        })
        .collect()
}

fn edit_distance(a: &[char], b: &[char]) -> usize {
    let mut prev: Vec<usize> = (0..=b.len()).collect();
    for (i, ca) in a.iter().enumerate() {
        let mut cur = vec![i + 1; b.len() + 1];
        for (j, cb) in b.iter().enumerate() {
            cur[j + 1] = (prev[j] + usize::from(ca != cb))
                .min(prev[j + 1] + 1)
                .min(cur[j] + 1);
        }
        prev = cur;
    }
    prev[b.len()]
}

fn main() {
    let mut args = std::env::args().skip(1);
    let mut dir = None;
    let mut models: Vec<String> = DEFAULT_MODELS.iter().map(|m| m.to_string()).collect();
    let mut speed = 1.0_f64;
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--models" => {
                models = args
                    .next()
                    .expect("--models needs a list")
                    .split(',')
                    .map(|m| m.trim().to_string())
                    .filter(|m| !m.is_empty())
                    .collect();
            }
            "--speed" => {
                let Some(value) = args
                    .next()
                    .and_then(|s| s.parse::<f64>().ok())
                    .filter(|speed| speed.is_finite() && *speed > 0.0)
                else {
                    eprintln!("--speed must be a finite number greater than zero");
                    std::process::exit(2);
                };
                speed = value;
            }
            other => dir = Some(PathBuf::from(other)),
        }
    }
    let Some(chunk_interval) = Duration::try_from_secs_f64(0.1 / speed)
        .ok()
        .filter(|interval| !interval.is_zero())
        // Tokio's interval adds the period to an Instant, which panics on overflow.
        .filter(|interval| {
            interval
                .checked_mul(2)
                .and_then(|twice| Instant::now().checked_add(twice))
                .is_some()
        })
    else {
        eprintln!("--speed is outside the supported range for streaming audio");
        std::process::exit(2);
    };
    let dir = dir.expect("usage: asr_compare <folder> [--models a,b,c] [--speed 1]");
    let settings = load_settings();
    let hotwords: Vec<String> = std::fs::read_to_string(dir.join("hotwords.txt"))
        .unwrap_or_default()
        .lines()
        .map(|l| l.trim().to_string())
        .filter(|l| !l.is_empty())
        .collect();
    let clips = load_clips(&dir);
    if clips.is_empty() {
        eprintln!("no audio files in {}", dir.display());
        std::process::exit(1);
    }
    let total_audio: f64 = clips.iter().map(|c| c.pcm.len() as f64 / 32_000.0).sum();
    println!(
        "{} clip(s), {:.0}s of audio, {} model(s), region {}, language {}, {} hot word(s). About {:.0}s to run.",
        clips.len(),
        total_audio,
        models.len(),
        settings.region,
        settings.language.as_deref().unwrap_or("auto"),
        hotwords.len(),
        total_audio / speed + clips.len() as f64 * 3.0
    );

    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("tokio runtime");
    // results[clip][model]
    let mut results: Vec<Vec<Outcome>> = Vec::new();
    for clip in &clips {
        println!("  {} ...", clip.name);
        let outcomes = runtime.block_on(futures_util::future::join_all(
            models
                .iter()
                .map(|m| transcribe(m, clip, &settings, &hotwords, chunk_interval)),
        ));
        results.push(outcomes);
    }

    // Per model: summed edits / summed reference characters, plus mean finish latency.
    let mut summary = Vec::new();
    for (mi, model) in models.iter().enumerate() {
        let (mut edits, mut chars, mut latency, mut ok, mut failed) = (0, 0, 0.0, 0, 0);
        for (ci, clip) in clips.iter().enumerate() {
            let outcome = &results[ci][mi];
            if outcome.error.is_some() {
                failed += 1;
                continue;
            }
            ok += 1;
            latency += outcome.finish_latency.as_secs_f64();
            if let Some(reference) = &clip.reference {
                let r = normalize(reference);
                edits += edit_distance(&r, &normalize(&outcome.text));
                chars += r.len();
            }
        }
        summary.push((
            model.clone(),
            edits,
            chars,
            latency / ok.max(1) as f64,
            failed,
        ));
    }
    summary.sort_by(|a, b| {
        let cer = |s: &(String, usize, usize, f64, usize)| {
            if s.2 == 0 || s.4 > 0 {
                f64::MAX - (s.4 as f64)
            } else {
                s.1 as f64 / s.2 as f64
            }
        };
        cer(a).partial_cmp(&cer(b)).unwrap()
    });

    let mut md = String::from("# ASR comparison\n\n");
    md.push_str(&format!(
        "{} clip(s), {:.0}s of audio. Region `{}`, language `{}`, {} hot word(s).\n\n",
        clips.len(),
        total_audio,
        settings.region,
        settings.language.as_deref().unwrap_or("auto"),
        hotwords.len()
    ));
    md.push_str(
        "| Model | CER | Wrong chars | Finish latency | Failed clips |\n|---|---|---|---|---|\n",
    );
    println!(
        "\n{:<40} {:>7} {:>12} {:>9} {:>7}",
        "model", "CER", "wrong/total", "finish", "failed"
    );
    for (model, edits, chars, latency, failed) in &summary {
        let cer = if *chars > 0 {
            format!("{:.2}%", *edits as f64 * 100.0 / *chars as f64)
        } else {
            "-".to_string()
        };
        println!(
            "{:<40} {:>7} {:>12} {:>8.2}s {:>7}",
            model,
            cer,
            format!("{edits}/{chars}"),
            latency,
            failed
        );
        md.push_str(&format!(
            "| `{model}` | {cer} | {edits}/{chars} | {latency:.2}s | {failed} |\n"
        ));
    }
    md.push_str("\nCER counts substituted, missing and extra characters after dropping punctuation and spaces. Finish latency is the wait after you stop speaking.\n\n## Per clip\n");

    let mut csv = csv::Writer::from_path(dir.join("asr-compare-results.csv")).expect("write csv");
    csv.write_record([
        "clip",
        "model",
        "cer",
        "edits",
        "ref_chars",
        "finish_s",
        "error",
        "text",
        "reference",
    ])
    .unwrap();
    for (ci, clip) in clips.iter().enumerate() {
        md.push_str(&format!("\n### {}\n\n", clip.name));
        if let Some(reference) = &clip.reference {
            md.push_str(&format!("- **Reference**: {reference}\n"));
        }
        for (mi, model) in models.iter().enumerate() {
            let outcome = &results[ci][mi];
            let (cer, edits, chars) = match (&clip.reference, &outcome.error) {
                (Some(reference), None) => {
                    let r = normalize(reference);
                    let e = edit_distance(&r, &normalize(&outcome.text));
                    (
                        format!("{:.1}%", e as f64 * 100.0 / r.len().max(1) as f64),
                        e.to_string(),
                        r.len().to_string(),
                    )
                }
                _ => ("-".into(), String::new(), String::new()),
            };
            match &outcome.error {
                Some(error) => md.push_str(&format!("- `{model}`: **failed** — {error}\n")),
                None => md.push_str(&format!("- `{model}` ({cer}): {}\n", outcome.text)),
            }
            csv.write_record([
                clip.name.as_str(),
                model,
                &cer,
                &edits,
                &chars,
                &format!("{:.2}", outcome.finish_latency.as_secs_f64()),
                outcome.error.as_deref().unwrap_or(""),
                &outcome.text,
                clip.reference.as_deref().unwrap_or(""),
            ])
            .unwrap();
        }
    }
    csv.flush().unwrap();
    std::fs::write(dir.join("asr-compare-results.md"), md).expect("write report");
    println!("\nReport: {}", dir.join("asr-compare-results.md").display());
}
