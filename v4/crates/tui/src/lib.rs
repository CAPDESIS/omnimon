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

/// Installs the global tracing subscriber for the TUI if none is registered yet.
/// File only: stderr is the same terminal the interface is drawn on.
pub fn init_tracing() {
    core::logging::init_file_tracing("warn");
}

/// RAII guard that restores terminal raw mode, alternate screen, mouse capture,
/// and cursor visibility even if the event loop returns an error or panics.
struct TerminalGuard;

impl TerminalGuard {
    fn enter() -> io::Result<Terminal<CrosstermBackend<io::Stdout>>> {
        enable_raw_mode()?;
        let mut stdout = io::stdout();
        if let Err(err) = execute!(stdout, EnterAlternateScreen, EnableMouseCapture) {
            let _ = disable_raw_mode();
            return Err(err);
        }
        let backend = CrosstermBackend::new(stdout);
        match Terminal::new(backend) {
            Ok(terminal) => Ok(terminal),
            Err(err) => {
                let mut out = io::stdout();
                let _ = execute!(out, LeaveAlternateScreen, DisableMouseCapture);
                let _ = disable_raw_mode();
                Err(err)
            }
        }
    }

    fn restore(&mut self) -> io::Result<()> {
        let raw_res = disable_raw_mode();
        let mut stdout = io::stdout();
        let exec_res = execute!(
            stdout,
            LeaveAlternateScreen,
            DisableMouseCapture,
            crossterm::cursor::Show
        );
        raw_res.and(exec_res)
    }
}

impl Drop for TerminalGuard {
    fn drop(&mut self) {
        let _ = self.restore();
    }
}

/// Launch the TUI and block until the user exits (press `q` or `Esc`).
pub fn run() -> io::Result<()> {
    init_tracing();

    // Start the core watcher so we get live telemetry.
    core::watcher::start_watcher();

    let prev_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let _ = disable_raw_mode();
        let mut stdout = io::stdout();
        let _ = execute!(
            stdout,
            LeaveAlternateScreen,
            DisableMouseCapture,
            crossterm::cursor::Show
        );
        prev_hook(info);
    }));

    let mut terminal = TerminalGuard::enter()?;
    let mut guard = TerminalGuard;

    let mut app = app::App::new();
    let result = event::run_loop(&mut terminal, &mut app);

    let restore_res = guard.restore();
    result.and(restore_res)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn init_tracing_is_idempotent() {
        init_tracing();
        init_tracing();
    }

    #[test]
    fn terminal_guard_restore_does_not_panic_in_headless_env() {
        let mut guard = TerminalGuard;
        let _ = guard.restore();
        drop(guard);
    }
}
