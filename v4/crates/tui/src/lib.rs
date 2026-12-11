//! OmniMon TUI — Real-time terminal interface powered by ratatui + crossterm.
//!
//! Consumes the same `core::watcher` shared state as the Tauri desktop app,
//! running its own render loop on a dedicated thread without blocking the
//! background telemetry collector.

mod app;
mod event;
mod ui;

use crossterm::{
    event::{DisableMouseCapture, EnableMouseCapture},
    execute,
    terminal::{disable_raw_mode, enable_raw_mode, EnterAlternateScreen, LeaveAlternateScreen},
};
use ratatui::prelude::*;
use std::io;
use tracing_subscriber::EnvFilter;

fn build_filter(rust_log: Option<&str>) -> EnvFilter {
    match rust_log {
        Some(spec) if !spec.trim().is_empty() => {
            EnvFilter::try_new(spec).unwrap_or_else(|_| EnvFilter::new("warn"))
        }
        _ => EnvFilter::new("warn"),
    }
}

/// Installs the global tracing subscriber for the TUI if none is registered yet.
pub fn init_tracing() {
    let rust_log = std::env::var("RUST_LOG").ok();
    let _ = tracing_subscriber::fmt()
        .with_writer(std::io::stderr)
        .with_env_filter(build_filter(rust_log.as_deref()))
        .try_init();
}

/// Launch the TUI and block until the user exits (press `q` or `Esc`).
pub fn run() -> io::Result<()> {
    init_tracing();

    // Start the core watcher so we get live telemetry.
    core::watcher::start_watcher();

    enable_raw_mode()?;
    let mut stdout = io::stdout();
    execute!(stdout, EnterAlternateScreen, EnableMouseCapture)?;
    let backend = CrosstermBackend::new(stdout);
    let mut terminal = Terminal::new(backend)?;

    let mut app = app::App::new();
    let result = event::run_loop(&mut terminal, &mut app);

    // Restore terminal state regardless of outcome.
    disable_raw_mode()?;
    execute!(
        terminal.backend_mut(),
        LeaveAlternateScreen,
        DisableMouseCapture
    )?;
    terminal.show_cursor()?;

    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rust_log_filter_honors_override_and_defaults_to_warn() {
        assert_eq!(build_filter(Some("debug")).to_string(), "debug");
        assert_eq!(build_filter(None).to_string(), "warn");
        assert_eq!(build_filter(Some("  ")).to_string(), "warn");
    }

    #[test]
    fn init_tracing_is_idempotent() {
        init_tracing();
        init_tracing();
    }
}
