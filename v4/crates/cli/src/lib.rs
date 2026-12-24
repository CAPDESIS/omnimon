//! OmniMon CLI library — command parsing and execution.
//!
//! The binary entrypoint lives in `main.rs` and translates [`run`] results into
//! process exit codes. Subcommand logic is decomposed into focused modules (#347):
//! - `args`: Clap argument definitions, command enums, and exit codes
//! - `network_cmd`: `network` rendering helpers and watch loop
//! - `system_cmds`: `status`, `kill`, `tabs`, `security-scan`, `tui`, backup, `rules`
//! - `config_ai_cmds`: `optimize`, `chat`, `apikey`, `settings`, `config`, `auth`, `cloud`
//! - `doctor_release`: `doctor` diagnostics and `release` signing/manifest helpers

mod args;
mod config_ai_cmds;
mod doctor_release;
mod network_cmd;
mod system_cmds;

#[cfg(test)]
mod tests;

use args::{Cli, Commands};
use clap::Parser;
use core::ai as core_ai;
use core::watcher;

/// Initialize tracing subscriber for CLI output.
pub fn init_tracing() {
    core::logging::init_tracing("warn");
}

const DEFAULT_CLI_STARTUP_WAIT_MS: u64 = 2500;
const CLI_STARTUP_POLL_MS: u64 = 100;

/// Parses the startup-wait budget. An invalid value warns instead of
/// silently falling back (#165 H5).
fn parse_cli_startup_wait_ms(raw: Option<String>) -> u64 {
    match raw {
        None => DEFAULT_CLI_STARTUP_WAIT_MS,
        Some(v) => match v.trim().parse::<u64>() {
            Ok(ms) => ms,
            Err(_) => {
                eprintln!(
                    "[cli] ignoring invalid OMNIMON_CLI_STARTUP_WAIT_MS={v:?}; using {DEFAULT_CLI_STARTUP_WAIT_MS}ms"
                );
                DEFAULT_CLI_STARTUP_WAIT_MS
            }
        },
    }
}

/// Minimum distance between the first published state and a usable one.
/// CPU percentages and network rates are deltas, so they need two samples.
const CLI_STARTUP_MIN_SAMPLE_SPAN_MS: u128 = 500;

/// True once the cache holds a full watcher tick that is far enough from the
/// first published state. The watcher publishes a bare state as soon as it
/// starts (no heartbeat, unknown capture backend, zero rates); returning on
/// that one would make `status` and `network` print zeros.
fn startup_sample_ready(first_published_ms: u128, state: &watcher::SystemState) -> bool {
    first_published_ms > 0
        && state.security_heartbeat.is_some()
        && state.updated_at_unix_ms >= first_published_ms + CLI_STARTUP_MIN_SAMPLE_SPAN_MS
}

/// Waits for the watcher to publish a usable sample, polling every 100ms
/// until the budget expires (#165 H5) instead of always sleeping the full
/// fixed delay. The total wait is still bounded by the budget.
fn cli_startup_wait() {
    let budget_ms = parse_cli_startup_wait_ms(std::env::var("OMNIMON_CLI_STARTUP_WAIT_MS").ok());
    if budget_ms == 0 {
        return;
    }
    let deadline = std::time::Instant::now() + std::time::Duration::from_millis(budget_ms);
    let mut first_published_ms = 0;
    loop {
        let state = watcher::get_cached_state();
        if first_published_ms == 0 {
            first_published_ms = state.updated_at_unix_ms;
        }
        if startup_sample_ready(first_published_ms, &state) {
            return;
        }
        if std::time::Instant::now() >= deadline {
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(CLI_STARTUP_POLL_MS));
    }
}

/// Which browser tab action produced an outcome, used for CLI messages.
fn build_runtime() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap_or_else(|e| {
            eprintln!("Fatal: failed to create async runtime: {}", e);
            std::process::exit(1);
        })
}

pub fn run() -> Result<(), i32> {
    let cli = Cli::parse();
    // The TUI owns the terminal and installs its own file-only subscriber.
    if !matches!(cli.command, Commands::Tui) {
        init_tracing();
    }
    run_cli(cli)
}

pub(crate) fn run_cli(cli: Cli) -> Result<(), i32> {
    if cli.sync_keychain {
        println!("Syncing credentials from keychain...");
        let providers = [
            ("Anthropic", core_ai::AiProvider::Anthropic),
            ("OpenRouter", core_ai::AiProvider::OpenRouter),
            ("Gemini", core_ai::AiProvider::Gemini),
        ];
        for (name, provider) in &providers {
            match core_ai::get_api_key(*provider) {
                Ok(_) => println!("  [ok] {} key found in keyring", name),
                Err(_) => println!("  [--] {} key not configured", name),
            }
        }
    }

    match &cli.command {
        Commands::Status { format } => system_cmds::handle_status(format),
        Commands::Kill { pid } => system_cmds::handle_kill(*pid),
        Commands::Optimize { ai, target } => config_ai_cmds::handle_optimize(ai, target),
        Commands::Tabs { command } => system_cmds::handle_tabs(command),
        Commands::Chat { ai, prompt } => config_ai_cmds::handle_chat(ai, prompt),
        Commands::Apikey { ai, key } => config_ai_cmds::handle_apikey(ai, key),
        Commands::Settings { command } => config_ai_cmds::handle_settings(command),
        Commands::Config { command } => config_ai_cmds::handle_config(command),
        Commands::Auth { command } => config_ai_cmds::handle_auth(command),
        Commands::Cloud { command } => config_ai_cmds::handle_cloud(command),
        Commands::SecurityScan { cve_db } => system_cmds::handle_security_scan(cve_db),
        Commands::Tui => system_cmds::handle_tui(),
        Commands::ExportBackup { path } => system_cmds::handle_export_backup(path),
        Commands::ImportBackup { path } => system_cmds::handle_import_backup(path),
        Commands::Doctor => doctor_release::handle_doctor(),
        Commands::Network {
            format,
            connections,
            filter,
            port,
            alerts,
            top,
            watch,
            watch_interval_ms,
            watch_iterations,
        } => network_cmd::handle_network(
            format,
            *connections,
            *filter,
            *port,
            *alerts,
            *top,
            *watch,
            *watch_interval_ms,
            *watch_iterations,
        ),
        Commands::Rules { command } => system_cmds::handle_rules(command),
        Commands::Release { command } => doctor_release::handle_release(command),
    }
}
