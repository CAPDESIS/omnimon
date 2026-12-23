//! Shared tracing initialization (#142): `RUST_LOG` EnvFilter plus a
//! size-rotated file appender under the app data dir (`logs/omnimon.log`,
//! single `.1` backup, 10 MiB cap), so field diagnostics survive app exit
//! instead of vanishing with stderr. Used by the CLI, the TUI and the desktop
//! host; all keep their previous default directives (CLI and TUI `warn`,
//! desktop profile-dependent): no verbosity change when `RUST_LOG` is unset.
//!
//! Nothing here writes to stdout, which other programs parse. The file is
//! private (0600) and outlives the session, so callers must not log prompts,
//! provider response bodies, URLs or key material.

use std::fs::File;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};

use tracing_subscriber::fmt::MakeWriter;
use tracing_subscriber::layer::{Layer, SubscriberExt};
use tracing_subscriber::util::SubscriberInitExt;
use tracing_subscriber::EnvFilter;

pub const DEFAULT_MAX_LOG_BYTES: u64 = 10 * 1024 * 1024;

struct RotatingState {
    file: File,
    path: PathBuf,
    max_bytes: u64,
    written: u64,
}

/// Append-only log file that rotates to `<path>.1` (single backup) when a
/// write would cross the size cap. Lock is held per `MakeWriter` guard
/// (one event), never across unrelated work.
pub struct RotatingLogWriter {
    state: Arc<Mutex<RotatingState>>,
}

impl RotatingLogWriter {
    pub fn new(path: &Path, max_bytes: u64) -> io::Result<Self> {
        if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
            crate::secure_fs::create_private_dir(parent)?;
        }
        let file = crate::secure_fs::open_private_append(path)?;
        let written = file.metadata().map(|m| m.len()).unwrap_or(0);
        Ok(Self {
            state: Arc::new(Mutex::new(RotatingState {
                file,
                path: path.to_path_buf(),
                max_bytes,
                written,
            })),
        })
    }

    fn rotate(state: &mut RotatingState) -> io::Result<()> {
        let backup = state.path.with_extension("log.1");
        // Replaces the previous backup in one step.
        std::fs::rename(&state.path, &backup)?;
        state.file = crate::secure_fs::open_private_append(&state.path)?;
        state.written = 0;
        Ok(())
    }
}

pub struct SharedLogGuard<'a>(MutexGuard<'a, RotatingState>);

impl Write for SharedLogGuard<'_> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        let state = &mut *self.0;
        if state.written > 0 && state.written + buf.len() as u64 > state.max_bytes {
            // A failed rotation (another process holds the file, read-only
            // directory) must not lose events: keep the current file and try
            // again after another cap's worth of bytes.
            if RotatingLogWriter::rotate(state).is_err() {
                state.written = 0;
            }
        }
        let n = state.file.write(buf)?;
        state.written += n as u64;
        Ok(n)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.0.file.flush()
    }
}

impl<'a> MakeWriter<'a> for RotatingLogWriter {
    type Writer = SharedLogGuard<'a>;

    fn make_writer(&'a self) -> Self::Writer {
        SharedLogGuard(
            self.state
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner()),
        )
    }
}

/// Effective filter: valid non-blank `RUST_LOG` wins, anything else falls
/// back to the caller's default directive. Pure and unit-tested.
pub fn build_filter(spec: Option<&str>, default_directive: &str) -> EnvFilter {
    match spec {
        Some(s) if !s.trim().is_empty() => {
            EnvFilter::try_new(s).unwrap_or_else(|_| EnvFilter::new(default_directive))
        }
        _ => EnvFilter::new(default_directive),
    }
}

/// Dependencies whose debug and trace output describes requests: URLs, headers
/// and bodies. They never reach the file below `warn`, whatever `RUST_LOG` says.
const FILE_CAPPED_TARGETS: [&str; 6] =
    ["h2", "hyper", "hyper_util", "reqwest", "rustls", "keyring"];

fn cap_for_file(filter: EnvFilter) -> EnvFilter {
    FILE_CAPPED_TARGETS
        .iter()
        .filter_map(|target| format!("{target}=warn").parse().ok())
        .fold(filter, EnvFilter::add_directive)
}

pub fn log_file_path() -> PathBuf {
    crate::settings::omnimon_data_dir()
        .join("logs")
        .join("omnimon.log")
}

fn env_filter(default_directive: &str) -> EnvFilter {
    build_filter(std::env::var("RUST_LOG").ok().as_deref(), default_directive)
}

/// Install the global subscriber: stderr plus the rotating file layer,
/// both under the same `RUST_LOG` filter. File failure degrades to
/// stderr-only with one startup warning. `try_init`: repeat calls (tests,
/// embedding) are no-ops.
pub fn init_tracing(default_directive: &str) {
    install(default_directive, true);
}

/// Same, without stderr: for the TUI, where any line written to the terminal
/// lands on top of the drawn screen.
pub fn init_file_tracing(default_directive: &str) {
    install(default_directive, false);
}

fn install(default_directive: &str, stderr: bool) {
    let stderr_layer = stderr.then(|| {
        tracing_subscriber::fmt::layer()
            .with_writer(std::io::stderr)
            .with_filter(env_filter(default_directive))
    });
    let file_layer = match RotatingLogWriter::new(&log_file_path(), DEFAULT_MAX_LOG_BYTES) {
        Ok(writer) => Some(
            tracing_subscriber::fmt::layer()
                .with_ansi(false)
                .with_writer(writer)
                .with_filter(cap_for_file(env_filter(default_directive))),
        ),
        Err(e) => {
            if stderr {
                eprintln!(
                    "[logging] file log unavailable at {}: {e}; stderr only",
                    log_file_path().display()
                );
            }
            None
        }
    };
    let _ = tracing_subscriber::registry()
        .with(stderr_layer)
        .with(file_layer)
        .try_init();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn build_filter_honors_valid_spec_and_falls_back() {
        assert_eq!(build_filter(Some("debug"), "warn").to_string(), "debug");
        assert_eq!(
            build_filter(Some("macmon_core::network=debug"), "warn").to_string(),
            "macmon_core::network=debug"
        );
        assert_eq!(build_filter(None, "warn").to_string(), "warn");
        assert_eq!(build_filter(Some("  "), "warn").to_string(), "warn");
        assert_eq!(build_filter(Some("{{{"), "warn").to_string(), "warn");
    }

    #[test]
    fn rotating_writer_rotates_to_single_backup() {
        let dir =
            std::env::temp_dir().join(format!("omnimon-log-rotate-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("omnimon.log");
        let writer = RotatingLogWriter::new(&path, 64).unwrap();
        let chunk = [b'x'; 40];
        for _ in 0..3 {
            let mut guard = writer.make_writer();
            guard.write_all(&chunk).unwrap();
            guard.flush().unwrap();
        }
        let backup = path.with_extension("log.1");
        assert!(backup.is_file(), "rotated backup missing");
        assert_eq!(std::fs::metadata(&backup).unwrap().len(), 40);
        let current = std::fs::metadata(&path).unwrap().len();
        assert!(current <= 64, "current log exceeds cap: {current}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn file_filter_caps_request_level_dependencies() {
        let filter = cap_for_file(build_filter(Some("trace,hyper=trace"), "warn")).to_string();
        for target in FILE_CAPPED_TARGETS {
            assert!(filter.contains(&format!("{target}=warn")), "{filter}");
        }
        assert!(!filter.contains("hyper=trace"), "{filter}");
        assert!(filter.contains("trace"), "{filter}");
    }

    #[test]
    fn failed_rotation_keeps_writing_to_the_current_file() {
        let dir = std::env::temp_dir().join(format!("omnimon-log-stuck-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let path = dir.join("omnimon.log");
        let writer = RotatingLogWriter::new(&path, 64).unwrap();
        // A non-empty directory in the backup's place makes the rename fail.
        std::fs::create_dir_all(path.with_extension("log.1").join("busy")).unwrap();
        for _ in 0..3 {
            writer.make_writer().write_all(&[b'x'; 40]).unwrap();
        }
        assert_eq!(std::fs::metadata(&path).unwrap().len(), 120);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn log_files_are_private_before_and_after_rotation() {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!("omnimon-log-mode-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let path = dir.join("omnimon.log");
        let writer = RotatingLogWriter::new(&path, 64).unwrap();
        for _ in 0..2 {
            writer.make_writer().write_all(&[b'x'; 40]).unwrap();
        }
        for file in [path.clone(), path.with_extension("log.1")] {
            let mode = std::fs::metadata(&file).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600, "{}", file.display());
        }
        let _ = std::fs::remove_dir_all(&dir);
    }
}
