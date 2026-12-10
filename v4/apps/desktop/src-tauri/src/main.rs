// Prevents additional console window on Windows in release
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use tracing_subscriber::EnvFilter;

#[global_allocator]
static GLOBAL: mimalloc::MiMalloc = mimalloc::MiMalloc;

/// Default filter when `RUST_LOG` is unset: DEBUG in debug builds, INFO in release.
fn default_directive() -> &'static str {
    if cfg!(debug_assertions) {
        "debug"
    } else {
        "info"
    }
}

/// Builds the log filter, honouring `RUST_LOG` (e.g. `RUST_LOG=warn`) and
/// falling back to the build-profile default when unset or invalid.
fn build_filter(rust_log: Option<&str>) -> EnvFilter {
    match rust_log {
        Some(spec) if !spec.trim().is_empty() => {
            EnvFilter::try_new(spec).unwrap_or_else(|_| EnvFilter::new(default_directive()))
        }
        _ => EnvFilter::new(default_directive()),
    }
}

fn main() {
    let rust_log = std::env::var("RUST_LOG").ok();
    tracing_subscriber::fmt()
        .with_env_filter(build_filter(rust_log.as_deref()))
        .init();

    macmon_desktop_lib::run()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rust_log_overrides_default_level() {
        assert_eq!(build_filter(Some("warn")).to_string(), "warn");
    }

    #[test]
    fn unset_or_invalid_rust_log_falls_back_to_default() {
        assert_eq!(build_filter(None).to_string(), default_directive());
        assert_eq!(build_filter(Some("  ")).to_string(), default_directive());
    }
}
