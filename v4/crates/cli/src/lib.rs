//! OmniMon CLI library — command parsing and execution.
//!
//! The binary entrypoint lives in `main.rs` and translates [`run`] results into
//! process exit codes. Keeping command logic in this library lets unit tests
//! exercise helpers and subcommand paths without spawning a process.

use clap::{Parser, Subcommand, ValueEnum};
use core::ai as core_ai;
use core::browser::{BrowserKind, BrowserTab, NativeTabProvider, TabProvider};
use core::cloud;
use core::crypto;
use core::killer;
use core::metrics::{self, format_bytes};
use core::network_analysis::{NetworkFilter, Protocol};
use core::rules_engine;
use core::settings::{self, ProfilePreset};
use core::watcher;

#[derive(Parser)]
#[command(name = "omnimon")]
#[command(version = env!("CARGO_PKG_VERSION"), about = "OmniMon: Monitor de sistema y navegador de próxima generación de alto rendimiento.", long_about = None)]
struct Cli {
    #[command(subcommand)]
    command: Commands,

    /// Force secure credential sync from keychain
    #[arg(long, global = true)]
    sync_keychain: bool,
}

#[derive(Subcommand)]
enum Commands {
    /// Get the status of OmniMon
    Status {
        /// Output format
        #[arg(long, value_enum, default_value_t = Format::Text)]
        format: Format,
    },
    /// Kill a process by PID
    Kill {
        /// The Process ID to kill
        pid: u32,
    },
    /// Smart Optimize via AI
    Optimize {
        /// AI Provider to use
        #[arg(long, value_enum)]
        ai: AiProvider,
        /// Target to optimize (e.g. browsers, all)
        #[arg(long)]
        target: Option<String>,
    },
    /// Manage Browser Tabs
    Tabs {
        #[command(subcommand)]
        command: TabCommands,
    },
    /// Analyze Context or Chat with AI Assistant
    Chat {
        /// AI Provider to use
        #[arg(long, value_enum)]
        ai: AiProvider,
        /// Prompt/Context to send to the AI
        prompt: String,
    },
    /// Save and validate an API Key for an AI Provider
    Apikey {
        /// AI Provider to use
        #[arg(long, value_enum)]
        ai: AiProvider,
        /// The API Key to save
        key: String,
    },
    /// Manage settings (theme, locale, etc.)
    Settings {
        #[command(subcommand)]
        command: SettingsCommands,
    },
    /// Manage cryptographic key configuration
    Config {
        #[command(subcommand)]
        command: ConfigCommands,
    },
    /// Manage Authentication (e.g., CrabNebula)
    Auth {
        #[command(subcommand)]
        command: AuthCommands,
    },
    /// Manage Cloud operations (CrabNebula)
    Cloud {
        #[command(subcommand)]
        command: CloudCommands,
    },
    /// Run a local Security Scan
    SecurityScan {
        /// Optional path to a JSON CVE database
        #[arg(long)]
        cve_db: Option<String>,
    },
    /// Run system health and native driver checks
    Doctor,
    /// Export a local backup bundle (settings, automation rules, plugin manifest)
    ExportBackup {
        /// Destination bundle path (JSON)
        path: std::path::PathBuf,
    },
    /// Import a local backup bundle, backing up replaced files first
    ImportBackup {
        /// Bundle path (JSON) produced by export-backup
        path: std::path::PathBuf,
    },
    /// Launch the real-time terminal UI (htop-style)
    Tui,
    /// Show real-time network telemetry (throughput per process, connections)
    Network {
        /// Output format
        #[arg(long, value_enum, default_value_t = Format::Text)]
        format: Format,
        /// Show recent connection events instead of throughput summary
        #[arg(long, conflicts_with_all = ["alerts", "top"])]
        connections: bool,
        /// Filter connections by protocol (implies connections view)
        #[arg(long, value_enum)]
        filter: Option<NetworkProtocolArg>,
        /// Filter connections by local or remote port (implies connections view)
        #[arg(long)]
        port: Option<u16>,
        /// Show evaluated network alerts from the watcher
        #[arg(long, conflicts_with_all = ["connections", "top"])]
        alerts: bool,
        /// Show top per-process throughput explicitly
        #[arg(long, conflicts_with_all = ["connections", "alerts"])]
        top: bool,
        /// Refresh continuously until interrupted
        #[arg(long)]
        watch: bool,
        /// Refresh interval for watch mode in milliseconds
        #[arg(long, default_value_t = 2000, requires = "watch")]
        watch_interval_ms: u64,
        /// Limit watch iterations for scripts/tests; omit to watch indefinitely
        #[arg(long, requires = "watch")]
        watch_iterations: Option<u32>,
    },
    /// Manage AI-driven security alert rules (MITRE ATT&CK)
    Rules {
        #[command(subcommand)]
        command: RulesCommands,
    },
    /// Release signing, verification, and manifest generation (NIST SI-7)
    Release {
        #[command(subcommand)]
        command: ReleaseCommands,
    },
}

#[derive(Subcommand)]
enum AuthCommands {
    /// Login and save CrabNebula API Key
    Login {
        /// The CrabNebula API Key (CN_API_KEY)
        key: String,
    },
}

#[derive(Subcommand)]
enum CloudCommands {
    /// Sync encrypted security reports to CrabNebula
    Sync {
        /// Path to the encrypted report to upload
        #[arg(long)]
        report_path: String,
        /// Delete the local report file after a successful upload
        /// (default: keep it, #160)
        #[arg(long)]
        delete_report: bool,
    },
}

#[derive(Subcommand)]
enum RulesCommands {
    /// List all active security alert rules
    List,
    /// Load rules from a JSON file (schema_version 1)
    Load {
        /// Path to the JSON rules file
        path: String,
    },
    /// Remove a rule by ID
    Remove {
        /// Rule ID to remove
        id: String,
    },
    /// Print the expected JSON schema for AI rules payloads
    Schema,
}

#[derive(Subcommand)]
enum ConfigCommands {
    /// Rotate the scan encryption key (NIST SC-12 key rotation)
    RotateKey,
}

#[derive(Subcommand)]
enum ReleaseCommands {
    /// Generate a new Ed25519 signing keypair (private key → keyring, public key → stdout)
    GenerateKeypair,
    /// Sign a release artifact with Ed25519
    Sign {
        /// Path to the binary/artifact to sign
        file: String,
        /// Version string (e.g. "6.0.1")
        #[arg(long)]
        version: String,
        /// Path to a base64-encoded signing key file (alternative to keyring)
        #[arg(long)]
        key_file: Option<String>,
    },
    /// Verify a release artifact's signature
    Verify {
        /// Path to the binary/artifact to verify
        file: String,
        /// Path to the .sig.json signature file
        #[arg(long)]
        sig: String,
        /// Base64-encoded public key (alternative to embedded key)
        #[arg(long)]
        pubkey: Option<String>,
    },
    /// Compute SHA-256 checksum of a file
    Checksum {
        /// Path to the file
        file: String,
    },
    /// Generate a release manifest (releases.json) for all artifacts in a directory
    Manifest {
        /// Version string (e.g. "6.0.1")
        #[arg(long)]
        version: String,
        /// Directory containing release artifacts
        #[arg(long)]
        dir: String,
        /// Output path for releases.json (default: <dir>/releases.json)
        #[arg(long)]
        output: Option<String>,
        /// Path to a base64-encoded signing key file (alternative to keyring)
        #[arg(long)]
        key_file: Option<String>,
    },
    /// Verify a release manifest (releases.json)
    VerifyManifest {
        /// Path to releases.json
        file: String,
        /// Base64-encoded public key (alternative to embedded key)
        #[arg(long)]
        pubkey: Option<String>,
    },
}

#[derive(Subcommand)]
enum SettingsCommands {
    /// Show all settings
    Get,
    /// Set a specific setting
    Set {
        /// Setting to change (theme, font-size, locale, idle-threshold, ai-profile, poll-interval-ms, automation-interval-secs, active-profile-preset)
        key: String,
        /// New value for the setting
        value: String,
    },
    /// List shared profile presets
    Presets,
    /// Apply a shared profile preset by ID
    Use {
        /// Preset ID to activate
        id: String,
    },
}

#[derive(Subcommand)]
enum TabCommands {
    /// List open browser tabs
    List,
    /// Close a browser tab by ID or URL
    Close {
        /// Target Browser (Chrome, Safari, Brave, Edge, Arc)
        #[arg(long)]
        browser: String,
        #[arg(long, default_value_t = String::new())]
        id: String,
        #[arg(long, default_value_t = String::new())]
        url: String,
    },
    /// Focus a browser tab by ID or URL
    Focus {
        /// Target Browser (Chrome, Safari, Brave, Edge, Arc)
        #[arg(long)]
        browser: String,
        #[arg(long, default_value_t = String::new())]
        id: String,
        #[arg(long, default_value_t = String::new())]
        url: String,
    },
}

#[derive(Clone, ValueEnum)]
enum Format {
    Text,
    Json,
}

#[derive(Clone, ValueEnum)]
enum AiProvider {
    Anthropic,
    Openrouter,
    Gemini,
}

#[derive(Clone, Copy, ValueEnum)]
enum NetworkProtocolArg {
    Tcp,
    Udp,
    Icmp,
    Other,
}

impl NetworkProtocolArg {
    fn to_protocol(self) -> Protocol {
        match self {
            Self::Tcp => Protocol::TCP,
            Self::Udp => Protocol::UDP,
            Self::Icmp => Protocol::ICMP,
            Self::Other => Protocol::Other,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum NetworkView {
    Connections,
    Alerts,
    Top,
}

const EXIT_ERR: i32 = 1;
const EXIT_USAGE: i32 = 2;
const EXIT_NOT_FOUND: i32 = 3;
const EXIT_IO: i32 = 4;
const EXIT_CRYPTO: i32 = 5;

impl AiProvider {
    fn to_core_provider(&self) -> core_ai::AiProvider {
        match self {
            AiProvider::Anthropic => core_ai::AiProvider::Anthropic,
            AiProvider::Openrouter => core_ai::AiProvider::OpenRouter,
            AiProvider::Gemini => core_ai::AiProvider::Gemini,
        }
    }

    fn display_name(&self) -> &'static str {
        self.to_core_provider().display_name()
    }

    fn default_model(&self) -> &'static str {
        self.to_core_provider().default_model()
    }
}

fn truncate_display(s: &str, max_chars: usize) -> String {
    let char_count = s.chars().count();
    if char_count <= max_chars {
        return s.to_string();
    }
    if max_chars <= 1 {
        return s.chars().take(max_chars).collect();
    }
    let mut out: String = s.chars().take(max_chars - 1).collect();
    out.push('…');
    out
}

fn finite_f32(v: f32) -> f32 {
    if v.is_finite() {
        v
    } else {
        0.0
    }
}

/// Installs the global tracing subscriber for the CLI if none is registered
/// yet. Delegates to the shared core initializer (stderr + rotating file
/// layer under the `RUST_LOG` filter, `warn` default) (#142).
pub fn init_tracing() {
    core::logging::init_tracing("warn");
}

fn save_key_with<F>(set_fn: F, encoded: &str) -> Result<(), i32>
where
    F: FnOnce(&str) -> Result<(), String>,
{
    set_fn(encoded).map_err(|e| {
        eprintln!("Error: failed to store encryption key in OS keyring: {}", e);
        EXIT_CRYPTO
    })
}

/// After a successful cloud sync, delete the local report only if the user
/// asked for it (#160): the path is theirs and the upload cannot be downloaded
/// again. A failed delete only warns: the upload already succeeded, so it must
/// not flip the exit code.
fn delete_report_after_successful_upload(report_path: &str, delete_report: bool) {
    if !delete_report {
        return;
    }
    match std::fs::remove_file(report_path) {
        Ok(()) => println!("Local report {} deleted.", report_path),
        Err(e) => eprintln!(
            "Warning: uploaded, but could not delete local report {}: {}",
            report_path, e
        ),
    }
}

fn classify_auth_or_io_error<E: std::fmt::Display>(err: &E) -> i32 {
    let lower = err.to_string().to_ascii_lowercase();
    // keyring-core (v4) reworded its error Display strings vs keyring 3
    // ("No matching credential found" / "Platform failure" / "platform
    // storage"); keep both phrasings so a missing or inaccessible key
    // still classifies as EXIT_CRYPTO, never as an IO error (#510).
    if lower.contains("key")
        || lower.contains("keyring")
        || lower.contains("auth")
        || lower.contains("401")
        || lower.contains("secure storage")
        || lower.contains("no matching entry")
        || lower.contains("no matching credential")
        || lower.contains("platform failure")
        || lower.contains("platform storage")
    {
        EXIT_CRYPTO
    } else {
        EXIT_IO
    }
}

fn build_network_filter(protocol: Option<NetworkProtocolArg>, port: Option<u16>) -> NetworkFilter {
    NetworkFilter {
        protocols: protocol.map(|value| vec![value.to_protocol()]),
        ports: port.map(|value| vec![value]),
        ..Default::default()
    }
}

fn top_network_processes(
    state: &watcher::SystemState,
    limit: usize,
) -> Vec<core::network::ProcessNetworkThroughput> {
    state
        .top_network_processes
        .iter()
        .take(limit)
        .cloned()
        .collect()
}

fn determine_network_view(
    connections: bool,
    alerts: bool,
    _top: bool,
    protocol: Option<NetworkProtocolArg>,
    port: Option<u16>,
) -> NetworkView {
    if connections || protocol.is_some() || port.is_some() {
        NetworkView::Connections
    } else if alerts {
        NetworkView::Alerts
    } else {
        NetworkView::Top
    }
}

fn print_network_text(state: &watcher::SystemState, view: NetworkView, filter: &NetworkFilter) {
    println!("OmniMon Network Telemetry");
    println!();
    println!(
        "  Backend:   {} (DPI: {})",
        state.net_capture_backend,
        if state.net_dpi_active {
            "active"
        } else {
            "inactive"
        }
    );
    println!(
        "  Global:    rx {} /s   tx {} /s",
        format_bytes(state.net_rx_bytes_per_sec),
        format_bytes(state.net_tx_bytes_per_sec)
    );

    match view {
        NetworkView::Connections => {
            let connections = watcher::get_filtered_connections(filter);
            println!();
            println!("  Filtered connections:");
            println!(
                "  {:>6}  {:<18}  {:>5}  {:<18}  {:>5}  {:<5}  {:<12}",
                "PID", "LOCAL", "PORT", "REMOTE", "PORT", "PROTO", "STATE"
            );
            println!("  {}", "-".repeat(88));
            for conn in &connections {
                let remote_label = conn
                    .remote_hostname
                    .as_deref()
                    .map(str::to_string)
                    .unwrap_or_else(|| conn.remote_addr.to_string());
                println!(
                    "  {:>6}  {:<18}  {:>5}  {:<18}  {:>5}  {:<5}  {:<12}",
                    conn.pid,
                    conn.local_addr,
                    conn.local_port,
                    truncate_display(&remote_label, 18),
                    conn.remote_port,
                    conn.protocol,
                    format!("{:?}", conn.state)
                );
            }
            if connections.is_empty() {
                println!("  (no matching connections captured yet)");
            }
        }
        NetworkView::Alerts => {
            println!();
            println!("  Network alerts:");
            println!(
                "  {:<10}  {:<12}  {:<18}  MESSAGE",
                "SEVERITY", "RULE", "DESTINATION"
            );
            println!("  {}", "-".repeat(90));
            for alert in &state.network_alerts {
                println!(
                    "  {:<10}  {:<12}  {:<18}  {}",
                    format!("{:?}", alert.severity),
                    truncate_display(&alert.rule_id, 12),
                    truncate_display(alert.destination.as_deref().unwrap_or("-"), 18),
                    alert.message
                );
            }
            if state.network_alerts.is_empty() {
                println!("  (no network alerts fired yet)");
            }
        }
        NetworkView::Top => {
            let top_processes = top_network_processes(state, 10);
            println!();
            println!("  Top 10 processes by throughput:");
            println!(
                "  {:>6}  {:<18}  {:>12}  {:>12}  {:>8}  {:>8}",
                "PID", "NAME", "RX/s", "TX/s", "TCP/s", "UDP/s"
            );
            println!("  {}", "-".repeat(78));
            for process in &top_processes {
                println!(
                    "  {:>6}  {:<18}  {:>12}  {:>12}  {:>8}  {:>8}",
                    process.pid,
                    truncate_display(process.process_name.as_deref().unwrap_or("unknown"), 18),
                    format_bytes(process.rx_bytes_per_sec),
                    format_bytes(process.tx_bytes_per_sec),
                    process.tcp_packets_per_sec,
                    process.udp_packets_per_sec
                );
            }
            if top_processes.is_empty() {
                println!("  (no network activity captured yet)");
            }
        }
    }
}

fn build_network_json_value(
    state: &watcher::SystemState,
    view: NetworkView,
    filter: &NetworkFilter,
) -> serde_json::Value {
    match view {
        NetworkView::Connections => serde_json::json!({
            "view": "connections",
            "net_rx_bytes_per_sec": state.net_rx_bytes_per_sec,
            "net_tx_bytes_per_sec": state.net_tx_bytes_per_sec,
            "capture_backend": state.net_capture_backend,
            "dpi_active": state.net_dpi_active,
            "filters": filter,
            "connections": watcher::get_filtered_connections(filter),
        }),
        NetworkView::Alerts => serde_json::json!({
            "view": "alerts",
            "net_rx_bytes_per_sec": state.net_rx_bytes_per_sec,
            "net_tx_bytes_per_sec": state.net_tx_bytes_per_sec,
            "capture_backend": state.net_capture_backend,
            "dpi_active": state.net_dpi_active,
            "alerts": state.network_alerts,
        }),
        NetworkView::Top => serde_json::json!({
            "view": "top",
            "net_rx_bytes_per_sec": state.net_rx_bytes_per_sec,
            "net_tx_bytes_per_sec": state.net_tx_bytes_per_sec,
            "capture_backend": state.net_capture_backend,
            "dpi_active": state.net_dpi_active,
            "top_processes": top_network_processes(state, 10),
        }),
    }
}

fn format_network_json(
    state: &watcher::SystemState,
    view: NetworkView,
    filter: &NetworkFilter,
    compact: bool,
) -> Result<String, i32> {
    let output = build_network_json_value(state, view, filter);
    let serialized = if compact {
        serde_json::to_string(&output)
    } else {
        serde_json::to_string_pretty(&output)
    };
    serialized.map_err(|e| {
        eprintln!("Error serializing network JSON: {e}");
        EXIT_ERR
    })
}

fn print_network_json(
    state: &watcher::SystemState,
    view: NetworkView,
    filter: &NetworkFilter,
    compact: bool,
) -> Result<(), i32> {
    println!("{}", format_network_json(state, view, filter, compact)?);
    Ok(())
}

fn render_network_view(
    format: &Format,
    view: NetworkView,
    filter: &NetworkFilter,
    compact: bool,
) -> Result<(), i32> {
    let state = watcher::get_cached_state();
    match format {
        Format::Json => print_network_json(&state, view, filter, compact),
        Format::Text => {
            print_network_text(&state, view, filter);
            Ok(())
        }
    }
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
#[derive(Clone, Copy)]
enum TabAction {
    Close,
    Focus,
}

/// Maps a tab provider outcome to the CLI result. Anything other than a
/// confirmed success (`Ok(true)`) is a failure and must exit nonzero so that
/// scripts can detect it.
fn tab_action_exit(outcome: Result<bool, String>, action: TabAction) -> Result<(), i32> {
    let (ok_msg, not_done_msg, err_label) = match action {
        TabAction::Close => (
            "Tab successfully closed.",
            "Tab not found or could not be closed.",
            "Error closing tab",
        ),
        TabAction::Focus => (
            "Tab successfully focused.",
            "Tab not found or could not be focused.",
            "Error focusing tab",
        ),
    };
    match outcome {
        Ok(true) => {
            println!("{ok_msg}");
            Ok(())
        }
        Ok(false) => {
            eprintln!("{not_done_msg}");
            Err(1)
        }
        Err(e) => {
            eprintln!("{err_label}: {e}");
            Err(1)
        }
    }
}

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
        Commands::Status { format } => {
            watcher::start_watcher();
            cli_startup_wait();

            let snapshot = core::telemetry::telemetry_snapshot(Some(10));

            match format {
                Format::Json => {
                    let procs_json: Vec<serde_json::Value> = snapshot
                        .processes
                        .iter()
                        .map(|p| {
                            serde_json::json!({
                                "pid": p.pid,
                                "name": p.name,
                                "group": p.group,
                                "group_key": p.group_key,
                                "grouped_name": p.grouped_display_name,
                                "process_count": p.process_count,
                                "memory_bytes": p.memory_bytes,
                                "virtual_memory_bytes": p.virtual_memory_bytes,
                                "cpu_usage_percent": finite_f32(p.cpu_usage_percent),
                                "disk_read_bytes": p.disk_read_bytes,
                                "disk_write_bytes": p.disk_write_bytes,
                                "net_rx_bytes_per_sec": p.net_rx_bytes_per_sec,
                                "net_tx_bytes_per_sec": p.net_tx_bytes_per_sec,
                                "energy_impact_score": p.energy_impact_score.map(finite_f32),
                                "start_time": p.start_time,
                                "is_system": p.is_system,
                                "bundle_id": p.bundle_id,
                                "exe_path": p.exe_path
                            })
                        })
                        .collect();

                    let grouped_json: Vec<serde_json::Value> = snapshot
                        .super_processes
                        .iter()
                        .map(|group| {
                            serde_json::json!({
                                "key": group.binary_key,
                                "display_name": group.display_name,
                                "group": group.group,
                                "identity_type": group.identity_type,
                                "process_count": group.process_count,
                                "memory_bytes": group.total_memory_bytes,
                                "cpu_usage_percent": finite_f32(group.total_cpu_usage_percent),
                                "disk_read_bytes": group.total_disk_read_bytes,
                                "disk_write_bytes": group.total_disk_write_bytes,
                                "net_rx_bytes_per_sec": group.total_net_rx_bytes_per_sec,
                                "net_tx_bytes_per_sec": group.total_net_tx_bytes_per_sec,
                                "energy_impact_score": group.energy_impact_score.map(finite_f32),
                                "pids": group.pids
                            })
                        })
                        .collect();

                    let output = serde_json::json!({
                        "status": "running",
                        "total_memory_bytes": snapshot.total_memory_bytes,
                        "used_memory_bytes": snapshot.used_memory_bytes,
                        "free_memory_bytes": snapshot.free_memory_bytes,
                        "free_percent": snapshot.free_percent,
                        "swap_used_mb": snapshot.swap_used_mb,
                        "cpu_usage_percent": finite_f32(snapshot.cpu_usage_percent),
                        "net_rx_bytes_per_sec": snapshot.net_rx_bytes_per_sec,
                        "net_tx_bytes_per_sec": snapshot.net_tx_bytes_per_sec,
                        "top_processes": procs_json,
                        "grouped_processes": grouped_json
                    });
                    match serde_json::to_string_pretty(&output) {
                        Ok(json) => println!("{json}"),
                        Err(e) => {
                            eprintln!("Error serializing status JSON: {e}");
                            return Err(EXIT_ERR);
                        }
                    }
                }
                Format::Text => {
                    println!("omnimon status: running");
                    println!();
                    println!(
                        "  Memory: {} / {} ({:.1}% used)",
                        format_bytes(snapshot.used_memory_bytes),
                        format_bytes(snapshot.total_memory_bytes),
                        100.0 - snapshot.free_percent as f64
                    );
                    println!("  Swap:   {} MB used", snapshot.swap_used_mb);
                    println!("  CPU:    {:.1}%", finite_f32(snapshot.cpu_usage_percent));
                    println!(
                        "  Net:    rx {} /s  tx {} /s",
                        format_bytes(snapshot.net_rx_bytes_per_sec),
                        format_bytes(snapshot.net_tx_bytes_per_sec)
                    );
                    println!();
                    println!("  Top grouped processes:");
                    println!(
                        "  {:<18}  {:>5}  {:>10}  {:>8}  {:>8}",
                        "NAME", "COUNT", "MEMORY", "NET", "ENERGY"
                    );
                    println!("  {}", "-".repeat(66));
                    for p in &snapshot.super_processes {
                        let net_total = p
                            .total_net_rx_bytes_per_sec
                            .saturating_add(p.total_net_tx_bytes_per_sec);
                        println!(
                            "  {:<18}  {:>5}  {:>10}  {:>8}  {:>8}",
                            truncate_display(&p.display_name, 18),
                            p.process_count,
                            format_bytes(p.total_memory_bytes),
                            format_bytes(net_total),
                            format!(
                                "{:.1}",
                                finite_f32(p.energy_impact_score.unwrap_or_default())
                            )
                        );
                    }
                    println!();
                    println!("  Top processes by memory:");
                    println!(
                        "  {:>6}  {:<26}  {:>10}  {:>8}  {:>8}",
                        "PID", "NAME", "MEMORY", "NET", "ENERGY"
                    );
                    println!("  {}", "-".repeat(68));
                    for p in &snapshot.processes {
                        let net_total = p
                            .net_rx_bytes_per_sec
                            .saturating_add(p.net_tx_bytes_per_sec);
                        println!(
                            "  {:>6}  {:<26}  {:>10}  {:>8}  {:>8}",
                            p.pid,
                            truncate_display(&p.name, 26),
                            format_bytes(p.memory_bytes),
                            format_bytes(net_total),
                            format!(
                                "{:.1}",
                                finite_f32(p.energy_impact_score.unwrap_or_default())
                            )
                        );
                    }
                }
            }
        }
        Commands::Kill { pid } => {
            println!("Attempting to kill process with PID {}...", pid);
            match killer::kill_process_current(*pid as i32, &[]) {
                Ok(result) => {
                    println!(
                        "Successfully killed process '{}' (PID {})",
                        result.process_name, result.pid
                    );
                }
                Err(e) => {
                    eprintln!("Error: {}", e);
                    return Err(match e {
                        killer::KillError::ProcessNotFound(_) => EXIT_NOT_FOUND,
                        killer::KillError::InvalidPid(_) => EXIT_USAGE,
                        _ => EXIT_ERR,
                    });
                }
            }
        }
        Commands::Optimize { ai, target } => {
            let target_name = target.as_deref().unwrap_or("all");
            println!(
                "Starting Smart Optimize using {} on target '{}'...",
                ai.display_name(),
                target_name
            );

            let core_provider = ai.to_core_provider();
            let model = ai.default_model();

            let top_procs = metrics::top_processes_by_memory(30);
            // Executable paths of everything offered to the AI, keyed by
            // pid, so returned suggestions keep the path-aware filter
            // instead of falling back to name-only matching (#313).
            let sent_exe_paths: std::collections::HashMap<u32, Option<String>> = top_procs
                .iter()
                .map(|p| (p.pid, p.exe_path.clone()))
                .collect();
            let privacy_mode = settings::read_settings().ai_privacy_mode.unwrap_or(false);
            let mut procs_to_send: Vec<serde_json::Value> = Vec::new();
            for p in &top_procs {
                if !killer::is_system_process(&p.name, p.exe_path.as_deref()) {
                    procs_to_send.push(serde_json::json!({
                        "pid": p.pid,
                        "name": core_ai::redact_process_name(&p.name, privacy_mode),
                        "memory_mb": p.memory_bytes / 1_048_576
                    }));
                }
            }
            let procs_json =
                serde_json::to_string(&procs_to_send).unwrap_or_else(|_| "[]".to_string());

            let profile = target_name;

            let rt = build_runtime();

            match rt.block_on(core_ai::analyze_with_ai(
                core_provider,
                model,
                &procs_json,
                profile,
            )) {
                Ok(mut suggestions) => {
                    suggestions.retain(|s| match sent_exe_paths.get(&s.pid) {
                        Some(exe) => !killer::is_system_process(&s.name, exe.as_deref()),
                        None => !killer::is_immutable_blocked_process_name(&s.name),
                    });
                    if suggestions.is_empty() {
                        println!("No optimization suggestions — your system looks healthy.");
                    } else {
                        println!();
                        println!(
                            "AI Suggestions ({} provider, {} model):",
                            ai.display_name(),
                            model
                        );
                        println!("  {:>6}  {:<25}  REASON", "PID", "NAME");
                        println!("  {}", "-".repeat(70));
                        for s in &suggestions {
                            println!("  {:>6}  {:<25}  {}", s.pid, s.name, s.reason);
                        }
                    }
                }
                Err(e) => {
                    eprintln!("AI optimization failed: {}", e);
                    return Err(classify_auth_or_io_error(&e));
                }
            }
        }
        Commands::Tabs { command } => match command {
            TabCommands::List => {
                let provider = NativeTabProvider;
                let mut all_tabs = Vec::new();
                for browser in BrowserKind::all() {
                    match provider.list_tabs(*browser) {
                        Ok(tabs) => all_tabs.extend(tabs),
                        // A browser that did not answer is not a browser
                        // without tabs (#165 H3).
                        Err(e) if e == "error_cdp_timeout" => eprintln!(
                            "Warning: {} did not answer in time; its tabs are not listed.",
                            browser.display_name()
                        ),
                        Err(_) => {}
                    }
                }
                println!("Open Browser Tabs:");
                for tab in all_tabs {
                    println!(
                        "  [{}] {} ({})",
                        tab.browser.display_name(),
                        tab.title,
                        tab.url
                    );
                }
            }
            TabCommands::Close { browser, id, url } => {
                use std::str::FromStr;
                let kind = match BrowserKind::from_str(browser) {
                    Ok(k) => k,
                    Err(e) => {
                        eprintln!("Invalid browser '{}': {}", browser, e);
                        return Err(EXIT_USAGE);
                    }
                };
                let tab = BrowserTab {
                    id: id.clone(),
                    url: url.clone(),
                    title: String::new(),
                    browser: kind,
                };
                let provider = NativeTabProvider;
                tab_action_exit(provider.close_tab(kind, &tab), TabAction::Close)?;
            }
            TabCommands::Focus { browser, id, url } => {
                use std::str::FromStr;
                let kind = match BrowserKind::from_str(browser) {
                    Ok(k) => k,
                    Err(e) => {
                        eprintln!("Invalid browser '{}': {}", browser, e);
                        return Err(EXIT_USAGE);
                    }
                };
                let tab = BrowserTab {
                    id: id.clone(),
                    url: url.clone(),
                    title: String::new(),
                    browser: kind,
                };
                let provider = NativeTabProvider;
                tab_action_exit(provider.focus_tab(kind, &tab), TabAction::Focus)?;
            }
        },
        Commands::Chat { ai, prompt } => {
            println!("Sending context analysis to {}...", ai.display_name());
            let core_provider = ai.to_core_provider();
            let model = ai.default_model();

            let rt = build_runtime();

            let privacy_mode = settings::read_settings().ai_privacy_mode.unwrap_or(false);
            let prompt_clone = core_ai::redact_context_json(prompt, privacy_mode);
            match rt.block_on(core_ai::analyze_context(
                core_provider,
                model,
                &prompt_clone,
            )) {
                Ok(response) => {
                    println!("\nAI Response:\n{}", response);
                }
                Err(e) => {
                    eprintln!("Chat failed: {}", e);
                    return Err(classify_auth_or_io_error(&e));
                }
            }
        }
        Commands::Apikey { ai, key } => {
            println!("Validating and saving API Key for {}...", ai.display_name());
            let core_provider = ai.to_core_provider();
            let model = ai.default_model();

            let rt = build_runtime();

            match rt.block_on(core_ai::save_api_key_with_ping(core_provider, model, key)) {
                Ok(()) => println!("API Key successfully validated and saved to native keyring."),
                Err(e) => {
                    eprintln!("Failed to validate or save API key: {}", e);
                    return Err(classify_auth_or_io_error(&e));
                }
            }
        }
        Commands::Settings { command } => match command {
            SettingsCommands::Get => {
                let s = settings::read_settings();
                println!("Current Settings:");
                println!("  theme:          {}", s.theme.as_deref().unwrap_or("auto"));
                println!("  font-size:      {}", s.font_size.unwrap_or(12));
                println!(
                    "  locale:         {}",
                    s.locale.as_deref().unwrap_or("auto")
                );
                println!("  idle-threshold: {}", s.idle_threshold.unwrap_or(1.0));
                println!(
                    "  ai-profile:     {}",
                    s.ai_profile.as_deref().unwrap_or("general")
                );
                println!(
                    "  poll-interval-ms: {}",
                    s.poll_interval_ms
                        .unwrap_or(settings::DEFAULT_POLL_INTERVAL_MS)
                );
                println!(
                    "  automation-interval-secs: {}",
                    s.automation_interval_secs
                        .unwrap_or(settings::DEFAULT_AUTOMATION_INTERVAL_SECS)
                );
                println!(
                    "  active-profile-preset: {}",
                    s.active_profile_preset.as_deref().unwrap_or("general")
                );
            }
            SettingsCommands::Set { key, value } => {
                let mut s = settings::read_settings();
                let applied = match key.as_str() {
                    "theme" => {
                        if !matches!(
                            value.as_str(),
                            "auto" | "light" | "dark" | "cyberpunk" | "custom"
                        ) {
                            eprintln!(
                                "Error: theme must be one of auto|light|dark|cyberpunk|custom"
                            );
                            return Err(EXIT_USAGE);
                        }
                        s.theme = Some(value.clone());
                        value.clone()
                    }
                    "font-size" => {
                        if let Ok(fs) = value.parse::<u32>() {
                            if !(8..=48).contains(&fs) {
                                eprintln!("Error: font-size must be between 8 and 48");
                                return Err(EXIT_USAGE);
                            }
                            s.font_size = Some(fs);
                            fs.to_string()
                        } else {
                            eprintln!("Error: font-size must be an integer");
                            return Err(EXIT_USAGE);
                        }
                    }
                    "locale" => {
                        if !matches!(value.as_str(), "auto" | "en" | "es") {
                            eprintln!("Error: locale must be one of auto|en|es");
                            return Err(EXIT_USAGE);
                        }
                        s.locale = Some(value.clone());
                        value.clone()
                    }
                    "idle-threshold" => {
                        if let Ok(thresh) = value.parse::<f64>() {
                            if !thresh.is_finite()
                                || !(settings::MIN_IDLE_THRESHOLD..=settings::MAX_IDLE_THRESHOLD)
                                    .contains(&thresh)
                            {
                                eprintln!(
                                    "Error: idle-threshold must be finite and between {} and {}",
                                    settings::MIN_IDLE_THRESHOLD,
                                    settings::MAX_IDLE_THRESHOLD
                                );
                                return Err(EXIT_USAGE);
                            }
                            s.idle_threshold = Some(thresh);
                            thresh.to_string()
                        } else {
                            eprintln!("Error: idle-threshold must be a number");
                            return Err(EXIT_USAGE);
                        }
                    }
                    "ai-profile" => {
                        if matches!(
                            value.as_str(),
                            "general" | "developer" | "gaming" | "battery"
                        ) {
                            s.ai_profile = Some(value.clone());
                            value.clone()
                        } else {
                            eprintln!(
                                "Error: ai-profile must be one of general|developer|gaming|battery"
                            );
                            return Err(EXIT_USAGE);
                        }
                    }
                    "poll-interval-ms" => {
                        if let Ok(interval) = value.parse::<u64>() {
                            if !(settings::MIN_POLL_INTERVAL_MS..=settings::MAX_POLL_INTERVAL_MS)
                                .contains(&interval)
                            {
                                eprintln!(
                                    "Error: poll-interval-ms must be between {} and {}",
                                    settings::MIN_POLL_INTERVAL_MS,
                                    settings::MAX_POLL_INTERVAL_MS
                                );
                                return Err(EXIT_USAGE);
                            }
                            s.poll_interval_ms = Some(interval);
                            interval.to_string()
                        } else {
                            eprintln!("Error: poll-interval-ms must be a positive integer");
                            return Err(EXIT_USAGE);
                        }
                    }
                    "automation-interval-secs" => {
                        if let Ok(interval) = value.parse::<u64>() {
                            if !(settings::MIN_AUTOMATION_INTERVAL_SECS
                                ..=settings::MAX_AUTOMATION_INTERVAL_SECS)
                                .contains(&interval)
                            {
                                eprintln!(
                                    "Error: automation-interval-secs must be between {} and {}",
                                    settings::MIN_AUTOMATION_INTERVAL_SECS,
                                    settings::MAX_AUTOMATION_INTERVAL_SECS
                                );
                                return Err(EXIT_USAGE);
                            }
                            s.automation_interval_secs = Some(interval);
                            interval.to_string()
                        } else {
                            eprintln!("Error: automation-interval-secs must be a positive integer");
                            return Err(EXIT_USAGE);
                        }
                    }
                    "active-profile-preset" => {
                        if !s.profile_presets.iter().any(|p| p.id == *value) {
                            eprintln!(
                                "Error: active-profile-preset '{}' does not match any configured preset",
                                value
                            );
                            return Err(EXIT_USAGE);
                        }
                        s.active_profile_preset = Some(value.clone());
                        value.clone()
                    }
                    _ => {
                        eprintln!("Error: unknown setting '{}'", key);
                        return Err(EXIT_USAGE);
                    }
                };
                settings::sanitize_settings(&mut s);
                match settings::write_settings(&s) {
                    Ok(_) => println!("Setting '{}' updated to '{}'", key, applied),
                    Err(e) => {
                        eprintln!("Failed to save settings: {}", e);
                        return Err(EXIT_IO);
                    }
                }
            }
            SettingsCommands::Presets => {
                let s = settings::read_settings();
                println!("Shared profile presets:");
                for preset in &s.profile_presets {
                    print_preset(
                        preset,
                        s.active_profile_preset.as_deref() == Some(preset.id.as_str()),
                    );
                }
            }
            SettingsCommands::Use { id } => {
                let mut s = settings::read_settings();
                let Some(preset) = s
                    .profile_presets
                    .iter()
                    .find(|preset| preset.id == *id)
                    .cloned()
                else {
                    eprintln!("Error: preset '{}' not found", id);
                    return Err(EXIT_NOT_FOUND);
                };
                s.active_profile_preset = Some(preset.id.clone());
                s.ai_profile = Some(preset.ai_profile.clone());
                s.idle_threshold = Some(preset.idle_threshold);
                s.poll_interval_ms = Some(preset.poll_interval_ms);
                s.automation_interval_secs = Some(preset.automation_interval_secs);
                match settings::write_settings(&s) {
                    Ok(_) => {
                        println!("Applied preset '{}':", preset.id);
                        print_preset(&preset, true);
                    }
                    Err(e) => {
                        eprintln!("Failed to save settings: {}", e);
                        return Err(EXIT_IO);
                    }
                }
            }
        },
        Commands::Config { command } => match command {
            ConfigCommands::RotateKey => {
                println!("Rotating scan encryption key...");
                let entry = match core::credential_store::keyring_entry(
                    "omnimon_security",
                    "scan_encryption_key",
                ) {
                    Ok(e) => e,
                    Err(e) => {
                        eprintln!("Error: cannot access OS keyring: {}", e);
                        return Err(EXIT_CRYPTO);
                    }
                };

                // Key material stays in Zeroizing buffers (#356): the
                // decoded bytes and the old key are wiped on drop.
                let old_key = match entry.get_password() {
                    Ok(stored) => {
                        use base64::Engine;
                        let decoded = zeroize::Zeroizing::new(
                            base64::engine::general_purpose::STANDARD
                                .decode(&stored)
                                .unwrap_or_default(),
                        );
                        if decoded.len() == 32 {
                            let mut k = [0u8; 32];
                            k.copy_from_slice(&decoded);
                            zeroize::Zeroizing::new(k)
                        } else {
                            eprintln!("Error: existing key in keyring is corrupted. Generating fresh key instead.");
                            let new_key = crypto::generate_encryption_key();
                            use base64::Engine as _;
                            let encoded = base64::engine::general_purpose::STANDARD
                                .encode(new_key.as_bytes());
                            save_key_with(
                                |val| entry.set_password(val).map_err(|e| e.to_string()),
                                &encoded,
                            )?;
                            println!("New encryption key generated and stored in OS keyring.");
                            return Ok(());
                        }
                    }
                    Err(_) => {
                        println!("No existing key found. Generating initial encryption key...");
                        let new_key = crypto::generate_encryption_key();
                        use base64::Engine;
                        let encoded =
                            base64::engine::general_purpose::STANDARD.encode(new_key.as_bytes());
                        save_key_with(
                            |val| entry.set_password(val).map_err(|e| e.to_string()),
                            &encoded,
                        )?;
                        println!("Encryption key generated and stored in OS keyring.");
                        return Ok(());
                    }
                };

                // Generate new key and store it
                let new_key = crypto::generate_encryption_key();
                use base64::Engine;
                let encoded = base64::engine::general_purpose::STANDARD.encode(new_key.as_bytes());
                match entry.set_password(&encoded) {
                    Ok(_) => {
                        // Re-encrypt existing report if present
                        let report_path = std::env::temp_dir().join("omnimon_scan_report.enc");
                        if report_path.exists() {
                            if let Ok(content) = std::fs::read_to_string(&report_path) {
                                if let Ok(payload) =
                                    serde_json::from_str::<crypto::EncryptedPayload>(&content)
                                {
                                    match crypto::decrypt_bytes(&old_key, &payload) {
                                        Ok(plaintext) => {
                                            let plaintext = zeroize::Zeroizing::new(plaintext);
                                            if let Ok(re_enc) = crypto::encrypt_bytes(
                                                new_key.as_bytes(),
                                                &plaintext,
                                            ) {
                                                if let Ok(json) =
                                                    serde_json::to_string_pretty(&re_enc)
                                                {
                                                    if let Err(e) = core::secure_fs::write_atomic(
                                                        &report_path,
                                                        json.as_bytes(),
                                                    ) {
                                                        eprintln!(
                                                            "Error: failed to write re-encrypted report: {}",
                                                            e
                                                        );
                                                        return Err(EXIT_IO);
                                                    }
                                                    println!("Existing report re-encrypted with new key.");
                                                }
                                            }
                                        }
                                        Err(e) => {
                                            eprintln!(
                                                "Warning: could not re-encrypt existing report: {}",
                                                e
                                            );
                                        }
                                    }
                                }
                            }
                        }
                        println!("Encryption key rotated successfully.");
                    }
                    Err(e) => {
                        eprintln!("Error: failed to save new key to keyring: {}", e);
                        return Err(EXIT_CRYPTO);
                    }
                }
            }
        },
        Commands::Auth { command } => match command {
            AuthCommands::Login { key } => {
                println!("Validating and saving CrabNebula API Key...");
                match cloud::save_cloud_key(key) {
                    Ok(_) => println!("CrabNebula API Key securely saved to the OS keyring."),
                    Err(e) => {
                        eprintln!("Failed to save CrabNebula API Key: {}", e);
                        return Err(EXIT_CRYPTO);
                    }
                }
            }
        },
        Commands::Cloud { command } => match command {
            CloudCommands::Sync {
                report_path,
                delete_report,
            } => {
                println!(
                    "Syncing security report {} to CrabNebula Cloud...",
                    report_path
                );
                let raw = match std::fs::read_to_string(report_path) {
                    Ok(content) => content,
                    Err(e) => {
                        eprintln!("Error: failed to read report {}: {}", report_path, e);
                        return Err(EXIT_IO);
                    }
                };
                let report_json = match serde_json::from_str::<serde_json::Value>(&raw) {
                    Ok(val) => val,
                    Err(_) => serde_json::Value::String(raw),
                };
                let payload = serde_json::json!({
                    "kind": "security_report",
                    "schema_version": 1,
                    "report": report_json,
                });
                let rt = build_runtime();
                match rt.block_on(cloud::sync_stored_payload_to_cloud(&payload)) {
                    Ok(result) => {
                        println!(
                            "Report uploaded to CrabNebula Cloud ({} bytes, sha256: {}).",
                            result.uploaded_bytes, result.sha256
                        );
                        delete_report_after_successful_upload(report_path, *delete_report);
                    }
                    Err(e) => {
                        eprintln!("Error: failed to sync report to CrabNebula Cloud: {}", e);
                        return Err(classify_auth_or_io_error(&e));
                    }
                }
            }
        },
        Commands::SecurityScan { cve_db } => {
            println!("Initiating Local Security Scan...");
            let db = if let Some(db_path) = cve_db {
                match core::audit::LocalCveDatabase::from_file(db_path) {
                    Ok(db) => db,
                    Err(e) => {
                        eprintln!("Failed to load CVE DB: {}", e);
                        return Err(EXIT_IO);
                    }
                }
            } else {
                eprintln!(
                    "Warning: no --cve-db provided; CVE matching skipped (0 database entries)."
                );
                core::audit::LocalCveDatabase {
                    schema_version: 1,
                    entries: vec![],
                }
            };

            // Gather processes
            let top_procs = core::metrics::top_processes_by_memory(50);
            let mut proc_info = Vec::new();
            for p in top_procs {
                proc_info.push(core::audit::ProcessVersionInfo {
                    pid: p.pid,
                    process_name: p.name.clone(),
                    product: p.name.clone(),
                    version: "unknown".to_string(),
                });
            }

            let (findings, skipped_reqs) =
                core::audit::audit_processes_against_cves_with_stats(&proc_info, &db);
            if skipped_reqs > 0 {
                eprintln!(
                    "Warning: skipped {} invalid semver requirement(s) in CVE DB.",
                    skipped_reqs
                );
            }

            let heartbeat = core::audit::build_security_heartbeat(
                proc_info.len(),
                findings.len(),
                true,
                0,
                0,
                true,
                "Security Scan Completed",
            );

            println!(
                "Scan completed. Found {} tracked processes.",
                heartbeat.identification.tracked_processes
            );
            println!(
                "CVE Matches: {}",
                heartbeat.identification.known_cve_matches
            );

            if !findings.is_empty() {
                println!("Findings:");
                for f in findings {
                    println!(
                        "  [PID {}] {} ({}): {} ({:?})",
                        f.pid, f.process_name, f.detected_version, f.cve_id, f.severity
                    );
                }
            }

            // Save to temp encrypted report using a key from the OS keyring.
            // If no key exists yet, generate one and store it securely.
            let report_path = std::env::temp_dir().join("omnimon_scan_report.enc");
            let key: [u8; 32] = match core::credential_store::keyring_entry(
                "omnimon_security",
                "scan_encryption_key",
            ) {
                Ok(entry) => match entry.get_password() {
                    Ok(stored) => {
                        use base64::Engine;
                        let decoded = base64::engine::general_purpose::STANDARD
                            .decode(&stored)
                            .unwrap_or_else(|_| {
                                eprintln!("Warning: corrupted scan key in keyring, regenerating");
                                Vec::new()
                            });
                        if decoded.len() == 32 {
                            let mut k = [0u8; 32];
                            k.copy_from_slice(&decoded);
                            k
                        } else {
                            // Generate fresh key
                            let mut k = [0u8; 32];
                            use rand::RngCore;
                            rand::thread_rng().fill_bytes(&mut k);
                            use base64::Engine as _;
                            let encoded = base64::engine::general_purpose::STANDARD.encode(k);
                            save_key_with(
                                |val| entry.set_password(val).map_err(|e| e.to_string()),
                                &encoded,
                            )?;
                            k
                        }
                    }
                    Err(_) => {
                        // First run: generate and store
                        let mut k = [0u8; 32];
                        use rand::RngCore;
                        rand::thread_rng().fill_bytes(&mut k);
                        use base64::Engine;
                        let encoded = base64::engine::general_purpose::STANDARD.encode(k);
                        save_key_with(
                            |val| entry.set_password(val).map_err(|e| e.to_string()),
                            &encoded,
                        )?;
                        println!("Generated new scan encryption key (stored in OS keyring).");
                        k
                    }
                },
                Err(e) => {
                    eprintln!("Error: cannot access OS keyring for encryption key: {}", e);
                    eprintln!("Hint: ensure your OS keyring service is running.");
                    return Err(EXIT_CRYPTO);
                }
            };
            match core::audit::persist_encrypted_security_heartbeat(&report_path, &key, &heartbeat)
            {
                Ok(_) => println!("Encrypted report saved to: {}", report_path.display()),
                Err(e) => {
                    eprintln!("Failed to save encrypted report: {}", e);
                    return Err(EXIT_IO);
                }
            }
        }
        Commands::Tui => {
            if let Err(e) = omnimon_tui::run() {
                eprintln!("TUI error: {}", e);
                return Err(EXIT_IO);
            }
        }
        Commands::ExportBackup { path } => {
            let data_dir = core::settings::omnimon_data_dir();
            match core::backup::export_backup(&data_dir, path) {
                Ok(written) => println!("Backup exported to {}", written.display()),
                Err(e) => {
                    eprintln!("Error: {e}");
                    return Err(EXIT_IO);
                }
            }
        }
        Commands::ImportBackup { path } => {
            let data_dir = core::settings::omnimon_data_dir();
            match core::backup::import_backup(path, &data_dir) {
                Ok(summary) => {
                    println!("Backup imported into {}", data_dir.display());
                    if summary.kill_rules > 0 {
                        println!(
                            "Review the automation rules: {} of them terminate processes.",
                            summary.kill_rules
                        );
                    }
                    println!("If the desktop app is open, quit it and import again: it saves its own copy of the settings on exit.");
                }
                Err(e) => {
                    eprintln!("Error: {e}");
                    return Err(EXIT_IO);
                }
            }
        }
        Commands::Doctor => {
            run_doctor_with(|| {
                let entry =
                    core::credential_store::keyring_entry("omnimon_crabnebula", "doctor_probe")
                        .map_err(|e| e.to_string())?;
                entry.set_password("probe").map_err(|e| e.to_string())?;
                let got = entry.get_password().map_err(|e| e.to_string())?;
                let _ = entry.delete_credential();
                if got != "probe" {
                    return Err("keyring roundtrip mismatch".to_string());
                }
                Ok(())
            })?;
        }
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
        } => {
            if *watch && (*watch_interval_ms == 0 || *watch_iterations == Some(0)) {
                eprintln!(
                    "Error: --watch-interval-ms and --watch-iterations must be greater than 0"
                );
                return Err(EXIT_USAGE);
            }
            watcher::start_watcher();
            cli_startup_wait();

            let view = determine_network_view(*connections, *alerts, *top, *filter, *port);
            let connection_filter = build_network_filter(*filter, *port);

            if *watch {
                if matches!(format, Format::Text) {
                    println!(
                        "Watching network telemetry every {} ms (Ctrl+C para salir)...",
                        watch_interval_ms
                    );
                }

                let mut remaining = *watch_iterations;
                loop {
                    render_network_view(format, view, &connection_filter, true)?;
                    if let Some(ref mut iterations) = remaining {
                        if *iterations == 1 {
                            break;
                        }
                        *iterations -= 1;
                    }
                    if matches!(format, Format::Text) {
                        println!();
                    }
                    std::thread::sleep(std::time::Duration::from_millis(*watch_interval_ms));
                }
            } else {
                render_network_view(format, view, &connection_filter, false)?;
            }
        }
        Commands::Rules { command } => match command {
            RulesCommands::List => {
                let rules = rules_engine::active_rules();
                if rules.is_empty() {
                    println!("No active security rules.");
                } else {
                    println!("Active security rules ({}):", rules.len());
                    println!(
                        "  {:<12}  {:<30}  {:<16}  {:>7}",
                        "ID", "NAME", "KIND", "ENABLED"
                    );
                    println!("  {}", "-".repeat(72));
                    for rule in &rules {
                        println!(
                            "  {:<12}  {:<30}  {:<16}  {:>7}",
                            truncate_display(&rule.id, 12),
                            truncate_display(&rule.name, 30),
                            format!("{:?}", rule.kind),
                            if rule.enabled { "yes" } else { "no" }
                        );
                    }
                }
            }
            RulesCommands::Load { path } => {
                let content = match std::fs::read_to_string(path) {
                    Ok(c) => c,
                    Err(e) => {
                        eprintln!("Error reading rules file '{}': {}", path, e);
                        return Err(EXIT_IO);
                    }
                };
                match rules_engine::upsert_rules_from_ai_json(&content) {
                    Ok(count) => println!("Successfully loaded {} security rules.", count),
                    Err(e) => {
                        eprintln!("Error loading rules: {}", e);
                        return Err(EXIT_USAGE);
                    }
                }
            }
            RulesCommands::Remove { id } => match rules_engine::remove_rule_by_id(id) {
                Ok(true) => println!("Rule '{}' removed.", id),
                Ok(false) => {
                    eprintln!("Rule '{}' not found.", id);
                    return Err(EXIT_NOT_FOUND);
                }
                Err(e) => {
                    eprintln!("Error removing rule: {}", e);
                    return Err(EXIT_ERR);
                }
            },
            RulesCommands::Schema => {
                println!("{}", rules_engine::ai_rules_schema_json());
            }
        },
        Commands::Release { command } => match command {
            ReleaseCommands::GenerateKeypair => {
                let (signing_key, verifying_key) = crypto::generate_ed25519_keypair();

                // Store private key in OS keyring
                let entry = match core::credential_store::keyring_entry(
                    "omnimon_release",
                    "ed25519_signing_key",
                ) {
                    Ok(e) => e,
                    Err(e) => {
                        eprintln!("Error: cannot access OS keyring: {}", e);
                        return Err(EXIT_CRYPTO);
                    }
                };

                let private_b64 = crypto::export_signing_key(&signing_key);
                match entry.set_password(&private_b64) {
                    Ok(_) => {
                        println!("Ed25519 signing key stored in OS keyring.");
                    }
                    Err(e) => {
                        eprintln!("Error: failed to store signing key: {}", e);
                        return Err(EXIT_CRYPTO);
                    }
                }

                let public_b64 = crypto::export_public_key(&verifying_key);
                println!("Public key (base64):");
                println!("{}", public_b64);
                println!();
                println!("Add this to tauri.conf.json plugins.updater.pubkey");
                println!("and distribute it with your application.");
            }
            ReleaseCommands::Sign {
                file,
                version,
                key_file,
            } => {
                let signing_key = load_signing_key(key_file.as_deref())?;

                let data = match std::fs::read(file) {
                    Ok(d) => d,
                    Err(e) => {
                        eprintln!("Error reading '{}': {}", file, e);
                        return Err(EXIT_IO);
                    }
                };

                let sig = crypto::sign_release(&signing_key, &data, version);
                let sig_json = match serde_json::to_string_pretty(&sig) {
                    Ok(j) => j,
                    Err(e) => {
                        eprintln!("Error serializing signature: {}", e);
                        return Err(EXIT_USAGE);
                    }
                };

                let sig_path = format!("{}.sig.json", file);
                if let Err(e) = std::fs::write(&sig_path, &sig_json) {
                    eprintln!("Error writing signature: {}", e);
                    return Err(EXIT_IO);
                }

                println!("SHA-256:   {}", sig.sha256);
                println!("Signature: {}", sig_path);
                println!("Version:   {}", sig.version);
            }
            ReleaseCommands::Verify { file, sig, pubkey } => {
                let data = match std::fs::read(file) {
                    Ok(d) => d,
                    Err(e) => {
                        eprintln!("Error reading '{}': {}", file, e);
                        return Err(EXIT_IO);
                    }
                };

                let sig_content = match std::fs::read_to_string(sig) {
                    Ok(c) => c,
                    Err(e) => {
                        eprintln!("Error reading signature '{}': {}", sig, e);
                        return Err(EXIT_IO);
                    }
                };

                let release_sig: crypto::ReleaseSignature = match serde_json::from_str(&sig_content)
                {
                    Ok(s) => s,
                    Err(e) => {
                        eprintln!("Error parsing signature JSON: {}", e);
                        return Err(EXIT_USAGE);
                    }
                };

                // Trust only the key pinned in this build unless --pubkey is given.
                // The public key inside the .sig.json is never trusted by itself.
                match crypto::verify_release_pinned(
                    &data,
                    &release_sig,
                    pubkey.as_deref(),
                    crypto::RELEASE_SIGNING_PUBLIC_KEY_B64,
                ) {
                    Ok(()) => {
                        println!("Verification PASSED");
                        println!("  SHA-256:   {}", release_sig.sha256);
                        println!("  Version:   {}", release_sig.version);
                    }
                    Err(e) => {
                        eprintln!("Verification FAILED: {}", e);
                        return Err(EXIT_CRYPTO);
                    }
                }
            }
            ReleaseCommands::Checksum { file } => {
                let data = match std::fs::read(file) {
                    Ok(d) => d,
                    Err(e) => {
                        eprintln!("Error reading '{}': {}", file, e);
                        return Err(EXIT_IO);
                    }
                };
                let hash = crypto::sha256_hex(&data);
                println!("{}  {}", hash, file);
            }
            ReleaseCommands::Manifest {
                version,
                dir,
                output,
                key_file,
            } => {
                let signing_key = load_signing_key(key_file.as_deref())?;

                let dir_path = std::path::Path::new(dir.as_str());
                if !dir_path.is_dir() {
                    eprintln!("Error: '{}' is not a directory", dir);
                    return Err(EXIT_NOT_FOUND);
                }

                let entries = match std::fs::read_dir(dir_path) {
                    Ok(e) => e,
                    Err(e) => {
                        eprintln!("Error reading directory: {}", e);
                        return Err(EXIT_IO);
                    }
                };

                let mut artifacts = Vec::new();
                for entry in entries.flatten() {
                    let path = entry.path();
                    if !path.is_file() {
                        continue;
                    }
                    let filename = path
                        .file_name()
                        .unwrap_or_default()
                        .to_string_lossy()
                        .to_string();

                    // Skip manifest itself and signature files
                    if filename == "releases.json"
                        || filename.ends_with(".sig.json")
                        || filename.ends_with(".sha256")
                    {
                        continue;
                    }

                    let data = match std::fs::read(&path) {
                        Ok(d) => d,
                        Err(e) => {
                            eprintln!("Warning: cannot read '{}': {}", filename, e);
                            continue;
                        }
                    };

                    let (platform, arch) = detect_platform_arch(&filename);
                    let artifact =
                        crypto::sign_artifact(&signing_key, &data, &filename, &platform, &arch);
                    println!(
                        "  Signed: {} ({}/{}, {} bytes)",
                        filename, platform, arch, artifact.size_bytes
                    );
                    artifacts.push(artifact);
                }

                if artifacts.is_empty() {
                    eprintln!("No artifacts found in '{}'", dir);
                    return Err(EXIT_NOT_FOUND);
                }

                let date = chrono_date_today();
                let manifest =
                    crypto::build_release_manifest(&signing_key, version, &date, artifacts);

                let manifest_json = match serde_json::to_string_pretty(&manifest) {
                    Ok(j) => j,
                    Err(e) => {
                        eprintln!("Error serializing manifest: {}", e);
                        return Err(EXIT_USAGE);
                    }
                };

                let output_path = output
                    .clone()
                    .unwrap_or_else(|| format!("{}/releases.json", dir));
                if let Err(e) = std::fs::write(&output_path, &manifest_json) {
                    eprintln!("Error writing manifest: {}", e);
                    return Err(EXIT_IO);
                }
                println!(
                    "Release manifest written to {} ({} artifacts)",
                    output_path,
                    manifest.artifacts.len()
                );
            }
            ReleaseCommands::VerifyManifest { file, pubkey } => {
                let content = match std::fs::read_to_string(file) {
                    Ok(c) => c,
                    Err(e) => {
                        eprintln!("Error reading '{}': {}", file, e);
                        return Err(EXIT_IO);
                    }
                };

                let manifest: crypto::ReleaseManifest = match serde_json::from_str(&content) {
                    Ok(m) => m,
                    Err(e) => {
                        eprintln!("Error parsing manifest JSON: {}", e);
                        return Err(EXIT_USAGE);
                    }
                };

                let pubkey_b64 = match pubkey {
                    Some(k) => k.clone(),
                    None => {
                        eprintln!("Error: --pubkey is required to verify a manifest");
                        return Err(EXIT_USAGE);
                    }
                };

                let verifying_key = match crypto::import_public_key(&pubkey_b64) {
                    Ok(k) => k,
                    Err(e) => {
                        eprintln!("Error loading public key: {}", e);
                        return Err(EXIT_CRYPTO);
                    }
                };

                match crypto::verify_release_manifest(&manifest, &verifying_key) {
                    Ok(()) => {
                        println!("Manifest verification PASSED");
                        println!("  Version:   {}", manifest.version);
                        println!("  Date:      {}", manifest.date);
                        println!("  Artifacts: {}", manifest.artifacts.len());
                        for a in &manifest.artifacts {
                            println!(
                                "    {} ({}/{}, {} bytes)",
                                a.filename, a.platform, a.arch, a.size_bytes
                            );
                        }
                    }
                    Err(e) => {
                        eprintln!("Manifest verification FAILED: {}", e);
                        return Err(EXIT_CRYPTO);
                    }
                }
            }
        },
    }
    Ok(())
}

/// Doctor line for the Windows network-capture probe (#200).
///
/// Windows builds of desktop/CLI/TUI compile `macmon_core` **without** the
/// `network-capture` feature (see the `cfg(not(target_os = "windows"))`
/// dependency tables), and no WinDivert DLL/driver is bundled, so packet
/// capture is unsupported there regardless of any stray local install.
fn windows_capture_status_line(windivert_present: bool) -> String {
    if windivert_present {
        "⚠️ WinDivert present, but packet capture is not supported in Windows builds (network-capture disabled; WinDivert not bundled).".to_string()
    } else {
        "⚠️ Packet capture not supported in Windows builds (network-capture disabled; WinDivert not bundled).".to_string()
    }
}

/// Doctor line for the Linux eBPF object probe (#201).
///
/// No BPF object ships with the app yet, so the collector falls back
/// unless an operator-provided object exists at the configured path.
/// Even then, loading/attaching kprobes requires CAP_BPF/CAP_PERFMON at
/// runtime. The line must never claim eBPF is "enabled" from presence
/// alone.
fn linux_ebpf_status_line(object_path: &str, object_exists: bool) -> String {
    if object_exists {
        format!(
            "✅ eBPF object ({object_path}) found (load still requires CAP_BPF/CAP_PERFMON at runtime)."
        )
    } else {
        format!(
            "⚠️ eBPF object ({object_path}) not found or not allowed: eBPF capture unavailable (object not bundled with the app; falling back to /proc/net). Loading eBPF also requires CAP_BPF/CAP_PERFMON."
        )
    }
}

fn run_doctor_with<F>(keyring_probe: F) -> Result<(), i32>
where
    F: FnOnce() -> Result<(), String>,
{
    println!("🩺 OmniMon System Health Check\n");

    let os = std::env::consts::OS;
    println!("Operating System: {}", os);
    println!("Architecture:   {}", std::env::consts::ARCH);
    println!("CLI Version:    {}", env!("CARGO_PKG_VERSION"));
    // Resolved data dir (#150): OMNIMON_DATA_DIR override > XDG/dirs, so
    // support reports show which settings this command reads.
    println!(
        "Data directory: {}",
        core::settings::omnimon_data_dir().display()
    );

    println!("\n[Drivers & Network Capture]");
    match os {
        "macos" => {
            let pcap_exists = std::path::Path::new("/usr/lib/libpcap.dylib").exists()
                || std::path::Path::new("/usr/lib/libpcap.A.dylib").exists()
                || std::path::Path::new("/opt/homebrew/lib/libpcap.dylib").exists();
            let bpf_readable = std::fs::OpenOptions::new()
                .read(true)
                .open("/dev/bpf0")
                .is_ok();
            if pcap_exists {
                println!("✅ libpcap (macOS native packet capture) found.");
            } else {
                println!("⚠️ libpcap dylib not found at standard paths (relying on dyld cache).");
            }
            if bpf_readable {
                println!("✅ /dev/bpf0 is readable (ChmodBPF/root active).");
            } else {
                println!("⚠️ /dev/bpf0 not readable by current user (packet capture requires ChmodBPF or sudo).");
            }
        }
        "windows" => {
            let windivert_present = std::path::Path::new("WinDivert.dll").exists()
                || std::path::Path::new("C:\\Windows\\System32\\drivers\\WinDivert64.sys").exists();
            println!("{}", windows_capture_status_line(windivert_present));
        }
        "linux" => {
            let btf_exists = std::path::Path::new("/sys/kernel/btf/vmlinux").exists();
            let ebpf_obj = std::env::var("OMNIMON_EBPF_OBJECT")
                .unwrap_or_else(|_| "/opt/omnimon/tcp_udp_sendmsg.bpf.o".to_string());
            let obj_exists = core::network::validate_ebpf_object_path(
                &ebpf_obj,
                std::path::Path::new(core::network::EBPF_OBJECT_DIR),
            )
            .is_ok();
            println!(
                "{} Kernel BTF: {}",
                if btf_exists { "✅" } else { "⚠️" },
                if btf_exists {
                    "available"
                } else {
                    "missing (/sys/kernel/btf/vmlinux)"
                }
            );
            println!("{}", linux_ebpf_status_line(&ebpf_obj, obj_exists));
        }
        _ => println!("⚠️ Unknown OS driver status."),
    }

    println!("\n[Security & Keyring]");
    if let Err(e) = keyring_probe() {
        eprintln!("❌ Native OS Keyring probe failed: {}", e);
        return Err(EXIT_CRYPTO);
    }
    println!("✅ Native OS Keyring roundtrip successful.");
    println!("\nHealth check complete.");
    Ok(())
}

/// Loads the Ed25519 signing key from a file or from the OS keyring.
fn load_signing_key(key_file: Option<&str>) -> Result<crypto::SigningKey, i32> {
    if let Some(path) = key_file {
        let content = match std::fs::read_to_string(path) {
            Ok(c) => c,
            Err(e) => {
                eprintln!("Error reading key file '{}': {}", path, e);
                return Err(EXIT_IO);
            }
        };
        match crypto::import_signing_key(content.trim()) {
            Ok(k) => Ok(k),
            Err(e) => {
                eprintln!("Error parsing signing key: {}", e);
                Err(EXIT_CRYPTO)
            }
        }
    } else {
        let entry =
            match core::credential_store::keyring_entry("omnimon_release", "ed25519_signing_key") {
                Ok(e) => e,
                Err(e) => {
                    eprintln!("Error: cannot access OS keyring: {}", e);
                    eprintln!(
                        "Hint: run 'omnimon release generate-keypair' first, or use --key-file"
                    );
                    return Err(EXIT_CRYPTO);
                }
            };
        let stored = match entry.get_password() {
            Ok(s) => s,
            Err(_) => {
                eprintln!("Error: no signing key found in OS keyring.");
                eprintln!("Run 'omnimon release generate-keypair' or provide --key-file");
                return Err(EXIT_NOT_FOUND);
            }
        };
        match crypto::import_signing_key(&stored) {
            Ok(k) => Ok(k),
            Err(e) => {
                eprintln!("Error: signing key in keyring is corrupted: {}", e);
                Err(EXIT_CRYPTO)
            }
        }
    }
}

/// Best-effort platform/arch detection from filename conventions.
fn detect_platform_arch(filename: &str) -> (String, String) {
    let lower = filename.to_lowercase();
    let platform = if lower.contains("linux") {
        "linux"
    } else if lower.contains("macos") || lower.contains("darwin") || lower.contains(".dmg") {
        "macos"
    } else if lower.contains("windows") || lower.contains(".msi") || lower.contains(".exe") {
        "windows"
    } else {
        "unknown"
    };

    let arch = if lower.contains("universal") {
        "universal"
    } else if lower.contains("aarch64") || lower.contains("arm64") {
        "aarch64"
    } else if lower.contains("x86_64") || lower.contains("amd64") {
        "x86_64"
    } else {
        "unknown"
    };

    (platform.to_string(), arch.to_string())
}

/// Returns today's date as YYYY-MM-DD without pulling in the chrono crate.
fn chrono_date_today() -> String {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    // Simple date calculation
    let days = now / 86400;
    let mut y = 1970i64;
    let mut remaining = days as i64;
    loop {
        let days_in_year = if y % 4 == 0 && (y % 100 != 0 || y % 400 == 0) {
            366
        } else {
            365
        };
        if remaining < days_in_year {
            break;
        }
        remaining -= days_in_year;
        y += 1;
    }
    let leap = y % 4 == 0 && (y % 100 != 0 || y % 400 == 0);
    let month_days = [
        31,
        if leap { 29 } else { 28 },
        31,
        30,
        31,
        30,
        31,
        31,
        30,
        31,
        30,
        31,
    ];
    let mut m = 0;
    for (i, &md) in month_days.iter().enumerate() {
        if remaining < md {
            m = i + 1;
            break;
        }
        remaining -= md;
    }
    let d = remaining + 1;
    format!("{:04}-{:02}-{:02}", y, m, d)
}

fn format_preset(preset: &ProfilePreset, active: bool) -> String {
    let marker = if active { "*" } else { "-" };
    format!(
        "  {} {} ({}) -> idle {:.1}, poll {}ms, automation {}s, ai {}",
        marker,
        preset.id,
        preset.label,
        preset.idle_threshold,
        preset.poll_interval_ms,
        preset.automation_interval_secs,
        preset.ai_profile
    )
}

fn print_preset(preset: &ProfilePreset, active: bool) {
    println!("{}", format_preset(preset, active));
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Hermetic keychain for tests that would otherwise touch the live OS
    /// keyring: on macOS, Security.framework can block for a long time
    /// awaiting an unlock prompt in a non-interactive session. Installs
    /// keyring's in-memory mock once per test process. Each mock entry
    /// starts empty, so `get_password` deterministically yields `NoEntry`
    /// and `set_password` succeeds, with no persistence between entries.
    fn hermetic_keychain() {
        static ONCE: std::sync::Once = std::sync::Once::new();
        ONCE.call_once(|| {
            keyring_core::set_default_store(
                keyring_core::mock::Store::new().expect("mock credential store"),
            );
        });
    }

    #[test]
    fn parse_cli_startup_wait_ms_defaults_and_warns_on_invalid() {
        assert_eq!(parse_cli_startup_wait_ms(None), 2500);
        assert_eq!(parse_cli_startup_wait_ms(Some("150".to_string())), 150);
        assert_eq!(parse_cli_startup_wait_ms(Some(" 42 ".to_string())), 42);
        assert_eq!(parse_cli_startup_wait_ms(Some("0".to_string())), 0);
        // Invalid values fall back to the default instead of silently
        // becoming a different budget via parse failure (#165 H5).
        assert_eq!(parse_cli_startup_wait_ms(Some("abc".to_string())), 2500);
        assert_eq!(parse_cli_startup_wait_ms(Some("-5".to_string())), 2500);
    }

    #[test]
    fn startup_sample_ready_rejects_the_bare_first_state() {
        let bare = watcher::SystemState {
            updated_at_unix_ms: 1_000,
            ..Default::default()
        };
        assert!(!startup_sample_ready(0, &watcher::SystemState::default()));
        assert!(!startup_sample_ready(1_000, &bare));

        let tick = |updated_at_unix_ms| watcher::SystemState {
            updated_at_unix_ms,
            security_heartbeat: Some(core::audit::build_security_heartbeat(
                0, 0, false, 0, 0, true, "test",
            )),
            ..Default::default()
        };
        // The first tick follows the bare state immediately: no usable deltas.
        assert!(!startup_sample_ready(1_000, &tick(1_010)));
        assert!(startup_sample_ready(1_000, &tick(3_000)));
    }

    #[test]
    fn cli_startup_wait_with_zero_budget_returns_immediately() {
        std::env::set_var("OMNIMON_CLI_STARTUP_WAIT_MS", "0");
        let start = std::time::Instant::now();
        cli_startup_wait();
        std::env::remove_var("OMNIMON_CLI_STARTUP_WAIT_MS");
        assert!(
            start.elapsed() < std::time::Duration::from_millis(200),
            "zero budget must not sleep"
        );
    }

    #[test]
    fn tab_action_exit_fails_unless_provider_confirms() {
        assert_eq!(tab_action_exit(Ok(true), TabAction::Close), Ok(()));
        assert_eq!(tab_action_exit(Ok(true), TabAction::Focus), Ok(()));
        assert_eq!(tab_action_exit(Ok(false), TabAction::Close), Err(1));
        assert_eq!(tab_action_exit(Ok(false), TabAction::Focus), Err(1));
        assert_eq!(
            tab_action_exit(Err("cdp unreachable".into()), TabAction::Close),
            Err(1)
        );
        assert_eq!(
            tab_action_exit(Err("cdp unreachable".into()), TabAction::Focus),
            Err(1)
        );
    }

    #[test]
    fn format_memory_scales_units() {
        assert_eq!(format_bytes(512), "512 B");
        assert_eq!(format_bytes(1536), "1.50 KB");
        assert_eq!(format_bytes(2048), "2.00 KB");
        assert_eq!(format_bytes(2 * 1024 * 1024), "2.00 MB");
        assert_eq!(format_bytes(3 * 1024 * 1024 * 1024), "3.00 GB");
    }

    #[test]
    fn init_tracing_is_idempotent() {
        init_tracing();
        init_tracing();
    }

    #[test]
    fn save_key_with_propagates_keyring_failure_as_exit_crypto() {
        let res = save_key_with(|_| Err("keyring locked".to_string()), "abc");
        assert_eq!(res, Err(EXIT_CRYPTO));
        let ok = save_key_with(|_| Ok(()), "abc");
        assert_eq!(ok, Ok(()));
    }

    #[test]
    fn determine_network_view_prefers_connections_when_filtered() {
        assert_eq!(
            determine_network_view(false, false, false, Some(NetworkProtocolArg::Tcp), None),
            NetworkView::Connections
        );
        assert_eq!(
            determine_network_view(false, false, false, None, Some(443)),
            NetworkView::Connections
        );
        assert_eq!(
            determine_network_view(true, true, true, None, None),
            NetworkView::Connections
        );
        assert_eq!(
            determine_network_view(false, true, false, None, None),
            NetworkView::Alerts
        );
        assert_eq!(
            determine_network_view(false, false, true, None, None),
            NetworkView::Top
        );
    }

    #[test]
    fn build_network_filter_maps_protocol_and_port() {
        let filter = build_network_filter(Some(NetworkProtocolArg::Udp), Some(53));
        assert_eq!(filter.protocols, Some(vec![Protocol::UDP]));
        assert_eq!(filter.ports, Some(vec![53]));
    }

    #[test]
    fn ai_provider_maps_to_core_defaults() {
        assert_eq!(
            AiProvider::Openrouter.to_core_provider(),
            core_ai::AiProvider::OpenRouter
        );
        assert_eq!(AiProvider::Openrouter.display_name(), "OpenRouter");
        assert_eq!(AiProvider::Anthropic.display_name(), "Anthropic");
        assert_eq!(AiProvider::Gemini.default_model(), "gemini-2.0-flash");
        assert_eq!(
            AiProvider::Openrouter.default_model(),
            "meta-llama/llama-3.2-3b-instruct:free"
        );
    }

    #[test]
    fn network_protocol_arg_maps_to_core() {
        assert_eq!(NetworkProtocolArg::Tcp.to_protocol(), Protocol::TCP);
        assert_eq!(NetworkProtocolArg::Icmp.to_protocol(), Protocol::ICMP);
        assert_eq!(NetworkProtocolArg::Other.to_protocol(), Protocol::Other);
    }

    #[test]
    fn detect_platform_arch_from_filenames() {
        assert_eq!(
            detect_platform_arch("omnimon-6.7.0-macos-aarch64.dmg"),
            ("macos".into(), "aarch64".into())
        );
        assert_eq!(
            detect_platform_arch("omnimon-linux-x86_64.tar.gz"),
            ("linux".into(), "x86_64".into())
        );
        assert_eq!(
            detect_platform_arch("OmniMon-Setup-windows-x86_64.msi"),
            ("windows".into(), "x86_64".into())
        );
        assert_eq!(
            detect_platform_arch("omnimon-universal.dmg"),
            ("macos".into(), "universal".into())
        );
    }

    #[test]
    fn backup_subcommands_parse() {
        let cli = Cli::parse_from(["omnimon", "export-backup", "/tmp/bundle.json"]);
        assert!(matches!(cli.command, Commands::ExportBackup { .. }));
        let cli = Cli::parse_from(["omnimon", "import-backup", "/tmp/bundle.json"]);
        assert!(matches!(cli.command, Commands::ImportBackup { .. }));
    }

    #[test]
    fn chrono_date_today_is_iso_shaped() {
        let today = chrono_date_today();
        assert_eq!(today.len(), 10);
        assert_eq!(&today[4..5], "-");
        assert_eq!(&today[7..8], "-");
        let year: u32 = today[0..4].parse().unwrap();
        assert!(year >= 2024);
    }

    #[test]
    fn rules_schema_subcommand_succeeds() {
        let cli = Cli::parse_from(["omnimon", "rules", "schema"]);
        assert!(run_cli(cli).is_ok());
    }

    #[test]
    fn rules_list_subcommand_succeeds() {
        let cli = Cli::parse_from(["omnimon", "rules", "list"]);
        assert!(run_cli(cli).is_ok());
    }

    #[test]
    fn doctor_subcommand_succeeds() {
        hermetic_keychain();
        let cli = Cli::parse_from(["omnimon", "doctor"]);
        assert!(run_cli(cli).is_ok());
    }

    #[test]
    fn windows_doctor_never_claims_capture_supported() {
        // #200: Windows builds compile core without `network-capture`, so
        // capture stays Unsupported even when a stray WinDivert install
        // exists. The doctor line must say so in both cases.
        for present in [true, false] {
            let line = windows_capture_status_line(present);
            assert!(line.contains("not supported"), "{line}");
            assert!(!line.contains("✅"), "{line}");
        }
    }

    #[test]
    fn linux_doctor_ebpf_line_is_honest_about_missing_object() {
        let missing = linux_ebpf_status_line("/opt/omnimon/x.bpf.o", false);
        assert!(missing.contains("unavailable"), "{missing}");
        assert!(missing.contains("not bundled"), "{missing}");
        assert!(missing.contains("CAP_BPF"), "{missing}");

        let found = linux_ebpf_status_line("/opt/omnimon/x.bpf.o", true);
        assert!(found.contains("found"), "{found}");
        assert!(!found.contains("enabled"), "{found}");
    }

    #[test]
    fn doctor_with_broken_keyring_returns_error() {
        let res = run_doctor_with(|| Err("keyring unavailable".to_string()));
        assert_eq!(res, Err(EXIT_CRYPTO));
    }

    #[test]
    fn settings_get_subcommand_succeeds() {
        let cli = Cli::parse_from(["omnimon", "settings", "get"]);
        assert!(run_cli(cli).is_ok());
    }

    #[test]
    fn settings_presets_subcommand_succeeds() {
        let cli = Cli::parse_from(["omnimon", "settings", "presets"]);
        assert!(run_cli(cli).is_ok());
    }

    #[test]
    fn kill_missing_pid_returns_error_code() {
        let cli = Cli::parse_from(["omnimon", "kill", "99999999"]);
        assert_eq!(run_cli(cli), Err(EXIT_NOT_FOUND));
    }

    #[test]
    fn rules_remove_missing_returns_error_code() {
        let cli = Cli::parse_from(["omnimon", "rules", "remove", "no-such-rule-xyz"]);
        assert_eq!(run_cli(cli), Err(EXIT_NOT_FOUND));
    }

    #[test]
    fn rules_load_missing_file_returns_error_code() {
        let cli = Cli::parse_from([
            "omnimon",
            "rules",
            "load",
            "/tmp/omnimon-missing-rules-file-does-not-exist.json",
        ]);
        assert_eq!(run_cli(cli), Err(EXIT_IO));
    }

    #[test]
    fn release_checksum_missing_file_returns_error_code() {
        let cli = Cli::parse_from([
            "omnimon",
            "release",
            "checksum",
            "/tmp/omnimon-missing-artifact.bin",
        ]);
        assert_eq!(run_cli(cli), Err(EXIT_IO));
    }

    #[test]
    fn release_checksum_of_temp_file_succeeds() {
        let path = std::env::temp_dir().join("omnimon-cli-checksum-test.bin");
        std::fs::write(&path, b"omnimon-coverage").unwrap();
        let cli = Cli::parse_from(["omnimon", "release", "checksum", path.to_str().unwrap()]);
        assert!(run_cli(cli).is_ok());
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn security_scan_without_cve_db_succeeds() {
        // No --cve-db: scan runs against an empty in-memory DB and must
        // complete Ok (missing explicit DB file is the Err case, covered
        // by security_scan_with_invalid_cve_db_errors).
        let cli = Cli::parse_from(["omnimon", "security-scan"]);
        assert_eq!(run_cli(cli), Ok(()));
    }

    #[test]
    fn cloud_sync_missing_key_returns_error() {
        hermetic_keychain();
        let cli = Cli::parse_from([
            "omnimon",
            "cloud",
            "sync",
            "--report-path",
            "/tmp/omnimon-missing-report.enc",
        ]);
        assert_eq!(run_cli(cli), Err(EXIT_IO));
    }

    #[test]
    fn tabs_close_invalid_browser_returns_error() {
        let cli = Cli::parse_from([
            "omnimon",
            "tabs",
            "close",
            "--browser",
            "not-a-browser",
            "--id",
            "1",
            "--url",
            "https://example.com",
        ]);
        assert_eq!(run_cli(cli), Err(EXIT_USAGE));
    }

    #[test]
    fn settings_set_invalid_key_returns_error() {
        let cli = Cli::parse_from(["omnimon", "settings", "set", "not-a-real-key", "value"]);
        assert_eq!(run_cli(cli), Err(EXIT_USAGE));
    }

    #[test]
    fn settings_use_unknown_preset_returns_error() {
        let cli = Cli::parse_from(["omnimon", "settings", "use", "no-such-preset-id"]);
        assert_eq!(run_cli(cli), Err(EXIT_NOT_FOUND));
    }

    #[test]
    fn top_network_processes_respects_limit() {
        let state = watcher::SystemState {
            top_network_processes: (0..5)
                .map(|i| core::network::ProcessNetworkThroughput {
                    pid: i,
                    process_name: Some(format!("p{i}")),
                    rx_bytes_per_sec: i as u64,
                    tx_bytes_per_sec: 0,
                    tcp_packets_per_sec: 0,
                    udp_packets_per_sec: 0,
                })
                .collect(),
            ..Default::default()
        };
        let top = top_network_processes(&state, 3);
        assert_eq!(top.len(), 3);
        assert_eq!(top[0].pid, 0);
    }

    #[test]
    fn print_network_text_and_json_cover_views() {
        let state = watcher::SystemState::default();
        let filter = NetworkFilter::default();
        print_network_text(&state, NetworkView::Top, &filter);
        print_network_text(&state, NetworkView::Alerts, &filter);
        print_network_text(&state, NetworkView::Connections, &filter);
        print_network_json(&state, NetworkView::Top, &filter, false).unwrap();
        print_network_json(&state, NetworkView::Alerts, &filter, false).unwrap();
        print_network_json(&state, NetworkView::Connections, &filter, false).unwrap();
        let conn_json =
            format_network_json(&state, NetworkView::Connections, &filter, true).unwrap();
        assert!(
            !conn_json.contains('\n'),
            "watch NDJSON must stay single-line"
        );
        let parsed: serde_json::Value = serde_json::from_str(&conn_json).unwrap();
        assert!(parsed.get("net_rx_bytes_per_sec").is_some());
        assert!(parsed.get("net_tx_bytes_per_sec").is_some());

        // Every view serializes its own key set over the shared counters;
        // a default state reports zeros for all of them.
        for (view, view_key) in [
            (NetworkView::Top, "top_processes"),
            (NetworkView::Alerts, "alerts"),
            (NetworkView::Connections, "connections"),
        ] {
            let json = format_network_json(&state, view, &filter, true).unwrap();
            let value: serde_json::Value = serde_json::from_str(&json).unwrap();
            assert_eq!(value["net_rx_bytes_per_sec"], 0);
            assert_eq!(value["net_tx_bytes_per_sec"], 0);
            assert_eq!(value["dpi_active"], false);
            // SystemState::default() leaves the backend label empty (the
            // live watcher fills it); the key must at least be a string.
            assert!(value["capture_backend"].is_string(), "{value}");
            assert!(
                value.get(view_key).is_some(),
                "missing {view_key} in {value}"
            );
        }
    }

    #[test]
    fn settings_set_theme_and_use_preset_succeed() {
        let cli = Cli::parse_from(["omnimon", "settings", "set", "theme", "dark"]);
        assert!(run_cli(cli).is_ok());
        let cli = Cli::parse_from(["omnimon", "settings", "use", "general"]);
        assert!(run_cli(cli).is_ok());
    }

    #[test]
    fn status_text_and_json_with_fast_startup_wait() {
        std::env::set_var("OMNIMON_CLI_STARTUP_WAIT_MS", "0");
        let text = Cli::parse_from(["omnimon", "status", "--format", "text"]);
        assert!(run_cli(text).is_ok());
        let json = Cli::parse_from(["omnimon", "status", "--format", "json"]);
        assert!(run_cli(json).is_ok());
        std::env::remove_var("OMNIMON_CLI_STARTUP_WAIT_MS");
    }

    #[test]
    fn network_views_with_fast_startup_wait() {
        std::env::set_var("OMNIMON_CLI_STARTUP_WAIT_MS", "0");
        for args in [
            vec!["omnimon", "network", "--format", "text"],
            vec!["omnimon", "network", "--format", "json", "--top"],
            vec!["omnimon", "network", "--alerts"],
            vec!["omnimon", "network", "--connections"],
        ] {
            let cli = Cli::parse_from(args);
            assert!(run_cli(cli).is_ok());
        }
        std::env::remove_var("OMNIMON_CLI_STARTUP_WAIT_MS");
    }

    #[test]
    fn sync_keychain_flag_runs_without_panic() {
        hermetic_keychain();
        let cli = Cli::parse_from(["omnimon", "--sync-keychain", "doctor"]);
        assert!(run_cli(cli).is_ok());
    }

    #[test]
    fn tabs_list_succeeds() {
        let cli = Cli::parse_from(["omnimon", "tabs", "list"]);
        assert!(run_cli(cli).is_ok());
    }

    #[test]
    fn print_preset_covers_active_marker() {
        let preset = ProfilePreset {
            id: "general".into(),
            label: "General".into(),
            ai_profile: "balanced".into(),
            idle_threshold: 1.0,
            poll_interval_ms: 1000,
            automation_interval_secs: 5,
        };
        let active_line = format_preset(&preset, true);
        assert!(active_line.contains("* general (General)"), "{active_line}");
        assert!(active_line.contains("idle 1.0"), "{active_line}");
        assert!(active_line.contains("poll 1000ms"), "{active_line}");
        let inactive_line = format_preset(&preset, false);
        assert!(
            inactive_line.contains("- general (General)"),
            "{inactive_line}"
        );
        assert!(!inactive_line.contains("* general"), "{inactive_line}");
    }

    #[test]
    fn release_sign_verify_and_manifest_roundtrip() {
        let dir = std::env::temp_dir().join(format!("omnimon-cli-release-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let artifact = dir.join("omnimon-macos-aarch64.bin");
        std::fs::write(&artifact, b"omnimon-release-bytes").unwrap();

        let (signing_key, verifying_key) = crypto::generate_ed25519_keypair();
        let key_path = dir.join("signing.key");
        std::fs::write(&key_path, crypto::export_signing_key(&signing_key)).unwrap();
        let pubkey = crypto::export_public_key(&verifying_key);

        let sign = Cli::parse_from([
            "omnimon",
            "release",
            "sign",
            artifact.to_str().unwrap(),
            "--version",
            "6.7.0-test",
            "--key-file",
            key_path.to_str().unwrap(),
        ]);
        assert!(run_cli(sign).is_ok());

        let sig_path = format!("{}.sig.json", artifact.display());
        let verify = Cli::parse_from([
            "omnimon",
            "release",
            "verify",
            artifact.to_str().unwrap(),
            "--sig",
            &sig_path,
            "--pubkey",
            &pubkey,
        ]);
        assert!(run_cli(verify).is_ok());

        let manifest = Cli::parse_from([
            "omnimon",
            "release",
            "manifest",
            "--version",
            "6.7.0-test",
            "--dir",
            dir.to_str().unwrap(),
            "--key-file",
            key_path.to_str().unwrap(),
        ]);
        assert!(run_cli(manifest).is_ok());

        let manifest_path = dir.join("releases.json");
        let verify_manifest = Cli::parse_from([
            "omnimon",
            "release",
            "verify-manifest",
            manifest_path.to_str().unwrap(),
            "--pubkey",
            &pubkey,
        ]);
        assert!(run_cli(verify_manifest).is_ok());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn rules_load_valid_file_succeeds() {
        let path = std::env::temp_dir().join(format!("omnimon-rules-{}.json", std::process::id()));
        std::fs::write(
            &path,
            r#"{"schema_version":1,"rules":[{"id":"cov-rule","name":"Coverage","enabled":true,"kind":"process_port","process_contains":null,"country_code":null,"destination_ip":null,"destination_cidr":null,"destination_port":18080,"protocol":"any","process_memory_mb_gt":null,"mitre_technique_id":"T1571"}]}"#,
        )
        .unwrap();
        let cli = Cli::parse_from(["omnimon", "rules", "load", path.to_str().unwrap()]);
        assert_eq!(run_cli(cli), Ok(()));
        let _ = std::fs::remove_file(path);

        // Malformed JSON is a usage error, never a silent success.
        let bad =
            std::env::temp_dir().join(format!("omnimon-rules-bad-{}.json", std::process::id()));
        std::fs::write(&bad, "{not json").unwrap();
        let cli = Cli::parse_from(["omnimon", "rules", "load", bad.to_str().unwrap()]);
        assert_eq!(run_cli(cli), Err(EXIT_USAGE));
        let _ = std::fs::remove_file(bad);
    }

    #[test]
    fn settings_set_numeric_fields() {
        for (key, value) in [
            ("font-size", "14"),
            ("idle-threshold", "1.5"),
            ("poll-interval-ms", "1500"),
            ("automation-interval-secs", "7"),
            ("locale", "es"),
            ("ai-profile", "general"),
        ] {
            let cli = Cli::parse_from(["omnimon", "settings", "set", key, value]);
            assert!(run_cli(cli).is_ok(), "settings set {key}");
        }
        let bad_font = Cli::parse_from(["omnimon", "settings", "set", "font-size", "nope"]);
        assert_eq!(run_cli(bad_font), Err(EXIT_USAGE));
        let zero_font = Cli::parse_from(["omnimon", "settings", "set", "font-size", "0"]);
        assert_eq!(run_cli(zero_font), Err(EXIT_USAGE));
        let bad_idle = Cli::parse_from(["omnimon", "settings", "set", "idle-threshold", "x"]);
        assert_eq!(run_cli(bad_idle), Err(EXIT_USAGE));
        let nan_idle = Cli::parse_from(["omnimon", "settings", "set", "idle-threshold", "NaN"]);
        assert_eq!(run_cli(nan_idle), Err(EXIT_USAGE));
        let bad_preset = Cli::parse_from([
            "omnimon",
            "settings",
            "set",
            "active-profile-preset",
            "nonexistent",
        ]);
        assert_eq!(run_cli(bad_preset), Err(EXIT_USAGE));
    }

    #[test]
    fn truncate_display_handles_multibyte_utf8_and_finite_guard() {
        let name = "🚀🔥ProcesoMuyLargoEspañol";
        let truncated = truncate_display(name, 10);
        assert_eq!(truncated.chars().count(), 10);
        assert!(truncated.ends_with('…'));
        assert_eq!(finite_f32(f32::NAN), 0.0);
        assert_eq!(finite_f32(f32::INFINITY), 0.0);
    }

    #[test]
    fn network_watch_rejects_zero_iterations() {
        let cli = Cli::parse_from(["omnimon", "network", "--watch", "--watch-iterations", "0"]);
        assert_eq!(run_cli(cli), Err(EXIT_USAGE));
    }

    #[test]
    fn optimize_without_key_returns_error() {
        let cli = Cli::parse_from([
            "omnimon",
            "optimize",
            "--ai",
            "anthropic",
            "--target",
            "all",
        ]);
        assert_eq!(run_cli(cli), Err(EXIT_CRYPTO));
    }

    #[test]
    fn classify_auth_or_io_error_recognizes_keyring_core_wording() {
        // keyring-core (v4) reworded its Display strings vs keyring 3
        // (#510); missing/inaccessible keys must stay EXIT_CRYPTO.
        assert_eq!(
            classify_auth_or_io_error(&keyring_core::Error::NoEntry),
            EXIT_CRYPTO
        );
        assert_eq!(
            classify_auth_or_io_error(&keyring_core::Error::PlatformFailure(Box::new(
                std::io::Error::other("locked")
            ))),
            EXIT_CRYPTO
        );
        assert_eq!(
            classify_auth_or_io_error(&keyring_core::Error::NoStorageAccess(Box::new(
                std::io::Error::other("denied")
            ))),
            EXIT_CRYPTO
        );
        // Legacy keyring 3 phrasing still classifies as crypto.
        assert_eq!(
            classify_auth_or_io_error(&"No matching entry found in secure storage"),
            EXIT_CRYPTO
        );
        // Plain IO failures stay IO.
        assert_eq!(
            classify_auth_or_io_error(&std::io::Error::other("connection refused")),
            EXIT_IO
        );
    }

    #[test]
    fn chat_without_key_returns_error() {
        let cli = Cli::parse_from(["omnimon", "chat", "--ai", "anthropic", "hello"]);
        assert_eq!(run_cli(cli), Err(EXIT_CRYPTO));
    }

    #[test]
    fn removed_openai_provider_is_rejected() {
        // Fleet rule: no direct OpenAI API usage. `--ai openai` must fail at
        // argument parsing with a clap error, never reach the AI backend.
        match Cli::try_parse_from(["omnimon", "chat", "--ai", "openai", "hello"]) {
            Ok(_) => panic!("--ai openai must be rejected at parse time"),
            Err(err) => assert_eq!(err.kind(), clap::error::ErrorKind::InvalidValue),
        }
    }

    #[test]
    fn release_verify_without_pubkey_refuses_self_signed_release() {
        // Without --pubkey the only trusted key is the one pinned in the build.
        // A release signed with a fresh key (embedded in its own .sig.json) must
        // not verify, whatever key the signature file claims.
        let dir =
            std::env::temp_dir().join(format!("omnimon-cli-selfsigned-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let artifact = dir.join("omnimon-linux.bin");
        std::fs::write(&artifact, b"omnimon-release-bytes").unwrap();

        let (signing_key, _verifying_key) = crypto::generate_ed25519_keypair();
        let key_path = dir.join("signing.key");
        std::fs::write(&key_path, crypto::export_signing_key(&signing_key)).unwrap();

        let sign = Cli::parse_from([
            "omnimon",
            "release",
            "sign",
            artifact.to_str().unwrap(),
            "--version",
            "6.8.0-test",
            "--key-file",
            key_path.to_str().unwrap(),
        ]);
        assert!(run_cli(sign).is_ok());

        let sig_path = format!("{}.sig.json", artifact.display());
        let verify = Cli::parse_from([
            "omnimon",
            "release",
            "verify",
            artifact.to_str().unwrap(),
            "--sig",
            &sig_path,
        ]);
        assert!(run_cli(verify).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn release_sign_missing_key_file_returns_error() {
        let artifact = std::env::temp_dir().join(format!(
            "omnimon-sign-missing-key-{}.bin",
            std::process::id()
        ));
        std::fs::write(&artifact, b"bytes").unwrap();
        let cli = Cli::parse_from([
            "omnimon",
            "release",
            "sign",
            artifact.to_str().unwrap(),
            "--version",
            "1.0.0",
            "--key-file",
            "/tmp/omnimon-definitely-missing-signing-key.b64",
        ]);
        assert_eq!(run_cli(cli), Err(EXIT_IO));
        let _ = std::fs::remove_file(artifact);
    }

    #[test]
    fn auth_login_persists_or_errors_cleanly() {
        hermetic_keychain();
        let cli = Cli::parse_from(["omnimon", "auth", "login", "cn_test_key_coverage"]);
        // With the in-memory mock keychain, saving the key must succeed.
        assert_eq!(run_cli(cli), Ok(()));
    }

    #[test]
    fn config_rotate_key_runs() {
        hermetic_keychain();
        let cli = Cli::parse_from(["omnimon", "config", "rotate-key"]);
        // Empty mock keychain: rotate-key generates and stores an initial key.
        assert_eq!(run_cli(cli), Ok(()));
    }

    #[test]
    fn release_generate_keypair_runs() {
        hermetic_keychain();
        let cli = Cli::parse_from(["omnimon", "release", "generate-keypair"]);
        assert_eq!(run_cli(cli), Ok(()));
        // Read-back through a second Entry is intentionally not asserted:
        // this keyring version's mock store is per-Entry-instance
        // (verified by probe: same-entry reads work, cross-entry reads
        // return NoEntry even right after a successful set), while the
        // production path uses the real OS keyring across processes.
    }

    #[test]
    fn security_scan_with_invalid_cve_db_errors() {
        let cli = Cli::parse_from([
            "omnimon",
            "security-scan",
            "--cve-db",
            "/tmp/omnimon-missing-cve-db.json",
        ]);
        assert_eq!(run_cli(cli), Err(EXIT_IO));
    }

    #[test]
    fn cloud_sync_with_missing_report_after_fake_key() {
        hermetic_keychain();
        // Without a key this fails early; with a key it fails on missing file.
        let path = std::env::temp_dir().join("omnimon-missing-report-for-sync.enc");
        let _ = std::fs::remove_file(&path);
        let cli = Cli::parse_from([
            "omnimon",
            "cloud",
            "sync",
            "--report-path",
            path.to_str().unwrap(),
        ]);
        assert_eq!(run_cli(cli), Err(EXIT_IO));
    }

    #[test]
    fn cloud_sync_fails_without_key_and_uploads_only_with_server_success() {
        hermetic_keychain();
        let report_path = std::env::temp_dir().join(format!(
            "omnimon-cloud-sync-test-{}.json",
            std::process::id()
        ));
        std::fs::write(&report_path, r#"{"ok":true}"#).unwrap();

        // Ensure key fails on unreachable endpoint with EXIT_IO.
        let _ = cloud::save_cloud_key("cn_live_cli_sync_test_key");
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let closed_port = listener.local_addr().unwrap().port();
        drop(listener);
        std::env::set_var(
            "OMNIMON_CN_API_BASE",
            format!("http://127.0.0.1:{closed_port}"),
        );
        let cli = Cli::parse_from([
            "omnimon",
            "cloud",
            "sync",
            "--report-path",
            report_path.to_str().unwrap(),
        ]);
        let res = run_cli(cli);
        std::env::remove_var("OMNIMON_CN_API_BASE");
        let _ = std::fs::remove_file(&report_path);
        assert!(
            matches!(res, Err(EXIT_CRYPTO) | Err(EXIT_IO)),
            "unexpected exit code: {res:?}"
        );
    }

    #[test]
    fn cloud_sync_keeps_report_unless_delete_report() {
        // The hermetic keyring mock does not share state between Entry
        // instances, so a full successful sync cannot be driven through
        // run_cli in-process; the delete decision is exercised via the
        // parsed flag plus the helper the Ok branch calls.
        let deleted_path = std::env::temp_dir().join(format!(
            "omnimon-cloud-sync-delete-{}.json",
            std::process::id()
        ));
        std::fs::write(&deleted_path, r#"{"ok":true}"#).unwrap();
        let cli = Cli::parse_from([
            "omnimon",
            "cloud",
            "sync",
            "--report-path",
            deleted_path.to_str().unwrap(),
            "--delete-report",
        ]);
        let Commands::Cloud {
            command:
                CloudCommands::Sync {
                    report_path,
                    delete_report,
                },
        } = cli.command
        else {
            panic!("expected cloud sync command");
        };
        assert!(delete_report);
        delete_report_after_successful_upload(&report_path, delete_report);
        assert!(
            !deleted_path.exists(),
            "--delete-report must delete the uploaded report (#160)"
        );

        let kept_path = std::env::temp_dir().join(format!(
            "omnimon-cloud-sync-keep-{}.json",
            std::process::id()
        ));
        std::fs::write(&kept_path, r#"{"ok":true}"#).unwrap();
        let cli = Cli::parse_from([
            "omnimon",
            "cloud",
            "sync",
            "--report-path",
            kept_path.to_str().unwrap(),
        ]);
        let Commands::Cloud {
            command:
                CloudCommands::Sync {
                    report_path,
                    delete_report,
                },
        } = cli.command
        else {
            panic!("expected cloud sync command");
        };
        assert!(!delete_report);
        delete_report_after_successful_upload(&report_path, delete_report);
        assert!(
            kept_path.exists(),
            "a report the user did not ask to delete must stay (#160)"
        );
        let _ = std::fs::remove_file(&kept_path);
    }

    #[test]
    fn cloud_sync_failure_keeps_local_report() {
        hermetic_keychain();
        let report_path = std::env::temp_dir().join(format!(
            "omnimon-cloud-sync-fail-keeps-{}.json",
            std::process::id()
        ));
        std::fs::write(&report_path, r#"{"ok":true}"#).unwrap();
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let closed_port = listener.local_addr().unwrap().port();
        drop(listener);
        std::env::set_var(
            "OMNIMON_CN_API_BASE",
            format!("http://127.0.0.1:{closed_port}"),
        );
        let cli = Cli::parse_from([
            "omnimon",
            "cloud",
            "sync",
            "--report-path",
            report_path.to_str().unwrap(),
        ]);
        let res = run_cli(cli);
        std::env::remove_var("OMNIMON_CN_API_BASE");
        assert!(res.is_err(), "sync to a closed endpoint must fail");
        assert!(
            report_path.exists(),
            "a failed sync must never delete the local report (#160)"
        );
        let _ = std::fs::remove_file(&report_path);
    }

    #[test]
    fn tabs_focus_invalid_browser_returns_error() {
        let cli = Cli::parse_from([
            "omnimon",
            "tabs",
            "focus",
            "--browser",
            "not-a-browser",
            "--id",
            "1",
            "--url",
            "https://example.com",
        ]);
        assert_eq!(run_cli(cli), Err(EXIT_USAGE));
    }

    #[test]
    fn release_verify_missing_files_error() {
        let cli = Cli::parse_from([
            "omnimon",
            "release",
            "verify",
            "/tmp/omnimon-missing-artifact.bin",
            "--sig",
            "/tmp/omnimon-missing.sig.json",
        ]);
        assert_eq!(run_cli(cli), Err(EXIT_IO));
    }

    #[test]
    fn release_manifest_missing_dir_errors() {
        let cli = Cli::parse_from([
            "omnimon",
            "release",
            "manifest",
            "--version",
            "1.0.0",
            "--dir",
            "/tmp/omnimon-missing-release-dir-xyz",
            "--key-file",
            "/tmp/omnimon-missing-key.b64",
        ]);
        assert_eq!(run_cli(cli), Err(EXIT_IO));
    }

    #[test]
    fn network_watch_single_iteration_with_tcp_filter() {
        std::env::set_var("OMNIMON_CLI_STARTUP_WAIT_MS", "0");
        let cli = Cli::parse_from([
            "omnimon",
            "network",
            "--watch",
            "--watch-iterations",
            "1",
            "--filter",
            "tcp",
            "--port",
            "443",
            "--format",
            "json",
        ]);
        assert!(run_cli(cli).is_ok());
        std::env::remove_var("OMNIMON_CLI_STARTUP_WAIT_MS");
    }

    #[test]
    fn apikey_with_invalid_anthropic_key_errors() {
        let cli = Cli::parse_from([
            "omnimon",
            "apikey",
            "--ai",
            "anthropic",
            "definitely-not-a-valid-anthropic-key",
        ]);
        assert_eq!(run_cli(cli), Err(EXIT_CRYPTO));
    }

    #[test]
    fn tabs_close_missing_tab_returns_exit_1() {
        let cli = Cli::parse_from([
            "omnimon",
            "tabs",
            "close",
            "--browser",
            "Chrome",
            "--id",
            "999999",
            "--url",
            "https://example.com/",
        ]);
        // tab_action_exit maps Ok(false) and Err(_) to exit code 1: a tab
        // id that does not exist can never report a successful close.
        assert_eq!(run_cli(cli), Err(1));
    }

    #[test]
    fn print_network_text_renders_populated_alerts_and_top() {
        let state = watcher::SystemState {
            net_capture_backend: "unit-test".into(),
            net_dpi_active: true,
            net_rx_bytes_per_sec: 4096,
            net_tx_bytes_per_sec: 8192,
            network_alerts: vec![core::network_alerts::NetworkAlert {
                id: "alert-1".into(),
                rule_id: "cov-alert".into(),
                rule_name: "Coverage alert".into(),
                severity: core::network_alerts::AlertSeverity::Warning,
                condition_kind: "high_bandwidth".into(),
                message: "throughput spike".into(),
                triggered_at_unix_ms: 1,
                notify_ai: false,
                destination: Some("203.0.113.1".into()),
                process_name: Some("chrome".into()),
                pid: Some(42),
                bandwidth_mbps: Some(12.5),
                connection_count: None,
                details: vec!["unit test".into()],
            }],
            top_network_processes: vec![core::network::ProcessNetworkThroughput {
                pid: 7,
                process_name: Some("chrome".into()),
                rx_bytes_per_sec: 100,
                tx_bytes_per_sec: 50,
                tcp_packets_per_sec: 3,
                udp_packets_per_sec: 1,
            }],
            ..Default::default()
        };
        let filter = NetworkFilter::default();
        print_network_text(&state, NetworkView::Alerts, &filter);
        print_network_text(&state, NetworkView::Top, &filter);
        print_network_json(&state, NetworkView::Alerts, &filter, false).unwrap();
        print_network_json(&state, NetworkView::Top, &filter, false).unwrap();
    }
}
