// Prevents additional console window on Windows in release
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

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

fn main() {
    // Shared initializer (#142): RUST_LOG EnvFilter + rotating file layer;
    // the profile default directive below is unchanged.
    // The override goes first: the log lives in the app's own data directory.
    let dropped_override = macmon_desktop_lib::drop_data_dir_override();
    macmon_core::logging::init_tracing(default_directive());
    if dropped_override {
        tracing::warn!(
            "{} only applies to the CLI and the TUI; ignoring it",
            macmon_core::settings::DATA_DIR_ENV
        );
    }

    macmon_desktop_lib::run()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rust_log_overrides_default_level() {
        // Filter construction lives in core::logging since #142.
        assert_eq!(
            macmon_core::logging::build_filter(Some("warn"), default_directive()).to_string(),
            "warn"
        );
    }

    #[test]
    fn unset_or_invalid_rust_log_falls_back_to_default() {
        assert_eq!(
            macmon_core::logging::build_filter(None, default_directive()).to_string(),
            default_directive()
        );
        assert_eq!(
            macmon_core::logging::build_filter(Some("  "), default_directive()).to_string(),
            default_directive()
        );
    }
}
