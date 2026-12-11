//! Process-wide logging: stdout as before, plus a daily-rotated file in the
//! per-user log directory so Finder/Launchpad launches keep a log too.

use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use tracing_appender::non_blocking::WorkerGuard;
use tracing_appender::rolling::{RollingFileAppender, Rotation};
use tracing_subscriber::layer::SubscriberExt;
use tracing_subscriber::util::SubscriberInitExt;
use tracing_subscriber::{fmt, EnvFilter};

/// Files are named `penfall.<UTC date>.log`.
const LOG_FILE_PREFIX: &str = "penfall";
const LOG_FILE_SUFFIX: &str = "log";
/// One file per day, so this keeps about a week of logs.
const MAX_LOG_FILES: usize = 7;

/// Keeps the non-blocking writer thread alive for the whole process so
/// buffered lines are still written out.
static FILE_LOG_GUARD: OnceLock<WorkerGuard> = OnceLock::new();

/// The log never holds dictated text. enigo logs every string it types at
/// debug level, so it stays at info even when RUST_LOG=debug is set.
/// Both the stdout and the file output go through this one filter.
pub(crate) fn log_filter(filter: EnvFilter) -> EnvFilter {
    filter
        .add_directive(
            "opentypeless=debug"
                .parse()
                .expect("static directive is valid"),
        )
        .add_directive("enigo=info".parse().expect("static directive is valid"))
}

/// Installs the global subscriber: stdout (with colors, as before) and a
/// plain-text file. A missing or unwritable log directory only costs the file
/// output; the app still starts with stdout logging.
pub fn init_logging() {
    let (file_layer, file_status) = match open_log_file() {
        Ok((appender, dir)) => {
            let (writer, guard) = tracing_appender::non_blocking(appender);
            let _ = FILE_LOG_GUARD.set(guard);
            (
                Some(fmt::layer().with_writer(writer).with_ansi(false)),
                Ok(dir),
            )
        }
        Err(reason) => (None, Err(reason)),
    };

    tracing_subscriber::registry()
        .with(log_filter(EnvFilter::from_default_env()))
        .with(fmt::layer())
        .with(file_layer)
        .init();

    match file_status {
        Ok(dir) => tracing::info!("Writing logs to {}", dir.display()),
        Err(reason) => tracing::warn!("File logging disabled, using stdout only: {reason}"),
    }
}

fn open_log_file() -> Result<(RollingFileAppender, PathBuf), String> {
    let dir = log_dir().ok_or("cannot determine the per-user log directory")?;
    let appender = build_appender(&dir).map_err(|error| format!("{}: {error}", dir.display()))?;
    Ok((appender, dir))
}

fn build_appender(dir: &Path) -> Result<RollingFileAppender, String> {
    // Created up front: the appender prunes old files before it creates the
    // directory and would print a stray error to stderr on the first run.
    std::fs::create_dir_all(dir)
        .map_err(|error| format!("failed to create log directory: {error}"))?;
    RollingFileAppender::builder()
        .rotation(Rotation::DAILY)
        .filename_prefix(LOG_FILE_PREFIX)
        .filename_suffix(LOG_FILE_SUFFIX)
        .max_log_files(MAX_LOG_FILES)
        .build(dir)
        .map_err(|error| error.to_string())
}

/// The per-user directory the log files go to, if the platform has one.
fn log_dir() -> Option<PathBuf> {
    log_dir_from(
        dirs::home_dir(),
        dirs::state_dir().or_else(dirs::data_local_dir),
    )
}

/// macOS: `~/Library/Logs/Penfall` (shown in Console.app). Windows:
/// `%LOCALAPPDATA%\Penfall\logs`. Linux: `$XDG_STATE_HOME/penfall/logs`,
/// falling back to the local data dir.
fn log_dir_from(home: Option<PathBuf>, data: Option<PathBuf>) -> Option<PathBuf> {
    if cfg!(target_os = "macos") {
        home.map(|home| home.join("Library").join("Logs").join("Penfall"))
    } else if cfg!(target_os = "windows") {
        data.map(|data| data.join("Penfall").join("logs"))
    } else {
        data.map(|data| data.join("penfall").join("logs"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    fn scratch_dir(label: &str) -> PathBuf {
        std::env::temp_dir().join(format!("penfall-logging-{label}-{}", uuid::Uuid::new_v4()))
    }

    #[test]
    fn debug_logging_keeps_the_typed_text_out() {
        let directives = log_filter(EnvFilter::new("debug")).to_string();
        assert!(directives.contains("enigo=info"), "{directives}");
        assert!(directives.contains("opentypeless=debug"), "{directives}");
    }

    #[test]
    fn log_dir_is_per_user_and_named_after_the_app() {
        let home = PathBuf::from("/fake/home");
        let data = PathBuf::from("/fake/data");
        let dir = log_dir_from(Some(home.clone()), Some(data.clone())).expect("a log dir");
        if cfg!(target_os = "macos") {
            assert_eq!(dir, home.join("Library/Logs/Penfall"));
        } else if cfg!(target_os = "windows") {
            assert_eq!(dir, data.join("Penfall").join("logs"));
        } else {
            assert_eq!(dir, data.join("penfall").join("logs"));
        }
    }

    #[test]
    fn log_dir_is_none_without_a_base_dir() {
        assert_eq!(log_dir_from(None, None), None);
    }

    #[test]
    fn appender_creates_the_directory_and_a_dated_log_file() {
        let dir = scratch_dir("create").join("nested");
        let mut appender = build_appender(&dir).expect("appender");
        writeln!(appender, "hello").expect("write");
        drop(appender);

        let names: Vec<String> = std::fs::read_dir(&dir)
            .expect("log dir exists")
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(names.len(), 1, "{names:?}");
        assert!(
            names[0].starts_with("penfall.") && names[0].ends_with(".log"),
            "{names:?}"
        );
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }

    #[test]
    fn appender_prunes_old_files_down_to_the_limit() {
        let dir = scratch_dir("prune");
        std::fs::create_dir_all(&dir).unwrap();
        for day in 1..=9 {
            std::fs::write(dir.join(format!("penfall.2020-01-0{day}.log")), "old").unwrap();
        }
        std::fs::write(dir.join("notes.txt"), "keep").unwrap();

        drop(build_appender(&dir).expect("appender"));

        let logs = std::fs::read_dir(&dir)
            .unwrap()
            .filter(|entry| {
                entry
                    .as_ref()
                    .unwrap()
                    .file_name()
                    .to_string_lossy()
                    .ends_with(".log")
            })
            .count();
        assert_eq!(logs, MAX_LOG_FILES);
        assert!(dir.join("notes.txt").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn an_uncreatable_log_dir_is_an_error_not_a_panic() {
        let base = scratch_dir("blocked");
        std::fs::create_dir_all(&base).unwrap();
        let blocker = base.join("not-a-dir");
        std::fs::write(&blocker, "file").unwrap();

        assert!(build_appender(&blocker.join("logs")).is_err());
        let _ = std::fs::remove_dir_all(&base);
    }
}
