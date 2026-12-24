//! Clap argument definitions, command enums, and exit codes for the OmniMon CLI.

use clap::{Parser, Subcommand, ValueEnum};
use core::ai as core_ai;
use core::network_analysis::Protocol;

#[derive(Parser)]
#[command(name = "omnimon")]
#[command(version = env!("CARGO_PKG_VERSION"), about = "OmniMon: Monitor de sistema y navegador de próxima generación de alto rendimiento.", long_about = None)]
pub(super) struct Cli {
    #[command(subcommand)]
    pub(super) command: Commands,

    /// Force secure credential sync from keychain
    #[arg(long, global = true)]
    pub(super) sync_keychain: bool,
}

#[derive(Subcommand)]
pub(super) enum Commands {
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
pub(super) enum AuthCommands {
    /// Login and save CrabNebula API Key
    Login {
        /// The CrabNebula API Key (CN_API_KEY)
        key: String,
    },
}

#[derive(Subcommand)]
pub(super) enum CloudCommands {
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
pub(super) enum RulesCommands {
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
pub(super) enum ConfigCommands {
    /// Rotate the scan encryption key (NIST SC-12 key rotation)
    RotateKey,
}

#[derive(Subcommand)]
pub(super) enum ReleaseCommands {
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
pub(super) enum SettingsCommands {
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
pub(super) enum TabCommands {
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
pub(super) enum Format {
    Text,
    Json,
}

#[derive(Clone, ValueEnum)]
pub(super) enum AiProvider {
    Anthropic,
    Openrouter,
    Gemini,
}

#[derive(Clone, Copy, ValueEnum)]
pub(super) enum NetworkProtocolArg {
    Tcp,
    Udp,
    Icmp,
    Other,
}

impl NetworkProtocolArg {
    pub(super) fn to_protocol(self) -> Protocol {
        match self {
            Self::Tcp => Protocol::TCP,
            Self::Udp => Protocol::UDP,
            Self::Icmp => Protocol::ICMP,
            Self::Other => Protocol::Other,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum NetworkView {
    Connections,
    Alerts,
    Top,
}

pub(super) const EXIT_ERR: i32 = 1;
pub(super) const EXIT_USAGE: i32 = 2;
pub(super) const EXIT_NOT_FOUND: i32 = 3;
pub(super) const EXIT_IO: i32 = 4;
pub(super) const EXIT_CRYPTO: i32 = 5;

impl AiProvider {
    pub(super) fn to_core_provider(&self) -> core_ai::AiProvider {
        match self {
            AiProvider::Anthropic => core_ai::AiProvider::Anthropic,
            AiProvider::Openrouter => core_ai::AiProvider::OpenRouter,
            AiProvider::Gemini => core_ai::AiProvider::Gemini,
        }
    }

    pub(super) fn display_name(&self) -> &'static str {
        self.to_core_provider().display_name()
    }

    pub(super) fn default_model(&self) -> &'static str {
        self.to_core_provider().default_model()
    }
}
