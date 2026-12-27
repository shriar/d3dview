//! File logging + crash-log panic hook shared by `d3dview` and `d3d-cli`.

use std::backtrace::Backtrace;
use std::io::Write;
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

use directories::ProjectDirs;
use tracing_appender::non_blocking::WorkerGuard;
use tracing_subscriber::EnvFilter;

pub fn project_dirs() -> Option<ProjectDirs> {
    ProjectDirs::from("org", "d3dview", "d3dview")
}

pub fn config_dir() -> PathBuf {
    project_dirs()
        .map(|p| p.config_dir().to_path_buf())
        .unwrap_or_else(|| std::env::temp_dir().join("d3dview-config"))
}

pub fn log_dir() -> PathBuf {
    project_dirs()
        .map(|p| p.data_dir().join("logs"))
        .unwrap_or_else(|| std::env::temp_dir().join("d3dview-logs"))
}

pub struct LogGuard {
    _guard: WorkerGuard,
}

/// Initialises tracing to a rolling file in the shared log directory (never stdout,
/// so `--json` stdout stays clean). Keeps the returned guard alive for the process.
pub fn init_logging(app: &str) -> Option<LogGuard> {
    let dir = log_dir();
    if std::fs::create_dir_all(&dir).is_err() {
        return None;
    }
    let file_appender = tracing_appender::rolling::never(&dir, format!("{app}.log"));
    let (non_blocking, guard) = tracing_appender::non_blocking(file_appender);
    let filter = EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info"));
    let _ = tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_ansi(false)
        .with_writer(non_blocking)
        .try_init();
    Some(LogGuard { _guard: guard })
}

/// Installs a panic hook that writes a crash log (message + backtrace) into `log_dir()`
/// and prints the crash-log path to stderr before chaining to the previous hook.
pub fn install_panic_hook(app: &str) {
    let previous = std::panic::take_hook();
    let app = app.to_string();
    std::panic::set_hook(Box::new(move |info| {
        let dir = log_dir();
        let _ = std::fs::create_dir_all(&dir);
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let path = dir.join(format!("crash-{app}-{nanos}.log"));
        let location = info
            .location()
            .map(|l| format!("{}:{}:{}", l.file(), l.line(), l.column()))
            .unwrap_or_else(|| "<unknown>".to_string());
        let payload = if let Some(s) = info.payload().downcast_ref::<&str>() {
            (*s).to_string()
        } else if let Some(s) = info.payload().downcast_ref::<String>() {
            s.clone()
        } else {
            "non-string panic payload".to_string()
        };
        let backtrace = Backtrace::force_capture();
        let body = format!(
            "app: {app}\nlocation: {location}\nmessage: {payload}\n\nbacktrace:\n{backtrace}\n"
        );
        if let Ok(mut f) = std::fs::File::create(&path) {
            let _ = f.write_all(body.as_bytes());
            let _ = f.flush();
        }
        eprintln!("panic: {payload} (crash log: {})", path.display());
        previous(info);
    }));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn panic_hook_writes_crash_log() {
        let dir = log_dir();
        let list = || -> Vec<String> {
            std::fs::read_dir(&dir)
                .map(|rd| {
                    rd.filter_map(|e| e.ok())
                        .filter_map(|e| e.file_name().into_string().ok())
                        .filter(|n| n.starts_with("crash-d3d-core-test-"))
                        .collect()
                })
                .unwrap_or_default()
        };
        let before = list();
        install_panic_hook("d3d-core-test");
        let _ = std::panic::catch_unwind(|| panic!("simulated crash for hook test"));
        let after = list();
        let created: Vec<String> = after.into_iter().filter(|n| !before.contains(n)).collect();
        assert!(!created.is_empty(), "expected a new crash log file");
        let path = dir.join(&created[0]);
        let content = std::fs::read_to_string(&path).expect("read crash log");
        assert!(content.contains("simulated crash for hook test"));
        assert!(content.contains("backtrace:"));
        let _ = std::fs::remove_file(&path);
    }
}
