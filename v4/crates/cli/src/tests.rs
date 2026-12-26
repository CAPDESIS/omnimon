use super::args::*;
use super::config_ai_cmds::*;
use super::doctor_release::*;
use super::network_cmd::*;
use super::system_cmds::*;
use super::*;
use core::ai as core_ai;
use core::cloud;
use core::crypto;
use core::metrics::format_bytes;
use core::network_analysis::{NetworkFilter, Protocol};
use core::settings::ProfilePreset;
use core::watcher;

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

/// The command a signing-key hint tells the user to run must be one that a
/// source build accepts: no download installs an `omnimon` executable.
fn assert_hint_runs_from_source(stderr: &[u8]) {
    use clap::Parser;
    let text = String::from_utf8_lossy(stderr);
    let command = text
        .split('\'')
        .find(|part| part.contains("generate-keypair"))
        .unwrap_or_else(|| panic!("no quoted command in: {text}"));
    let args = command
        .strip_prefix("cargo run -p cli -- ")
        .unwrap_or_else(|| panic!("hint does not run the CLI from source: {command}"));
    let parsed = Cli::try_parse_from(std::iter::once("cli").chain(args.split_whitespace()))
        .unwrap_or_else(|e| panic!("hint is not a valid command: {e}"));
    assert!(matches!(
        parsed.command,
        Commands::Release {
            command: ReleaseCommands::GenerateKeypair
        }
    ));
    assert!(text.contains("from the v4 folder"), "{text}");
}

#[test]
fn signing_key_hint_when_the_keyring_is_unavailable_runs_from_source() {
    let mut err = Vec::new();
    let code = signing_key_from_keyring(|| Err(keyring_core::Error::NoDefaultStore), &mut err)
        .expect_err("an unavailable keyring is an error");
    assert_eq!(code, EXIT_CRYPTO);
    assert_hint_runs_from_source(&err);
}

#[test]
fn signing_key_hint_when_no_key_is_stored_runs_from_source() {
    hermetic_keychain();
    let mut err = Vec::new();
    let code = signing_key_from_keyring(
        || keyring_core::Entry::new("omnimon_test", "no-signing-key"),
        &mut err,
    )
    .expect_err("an empty entry is an error");
    assert_eq!(code, EXIT_NOT_FOUND);
    assert_hint_runs_from_source(&err);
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
    let conn_json = format_network_json(&state, NetworkView::Connections, &filter, true).unwrap();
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
    let bad = std::env::temp_dir().join(format!("omnimon-rules-bad-{}.json", std::process::id()));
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
    let dir = std::env::temp_dir().join(format!("omnimon-cli-selfsigned-{}", std::process::id()));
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
        command: CloudCommands::Sync {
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
        command: CloudCommands::Sync {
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

#[test]
fn cli_public_api_and_subcommands_remain_intact_after_split() {
    let _run: fn() -> Result<(), i32> = crate::run;
    let _trace: fn() = crate::init_tracing;
    let _ = (_run, _trace);
    for argv in [
        &["omnimon", "status"][..],
        &["omnimon", "network", "--top"][..],
        &["omnimon", "doctor"][..],
        &["omnimon", "rules", "list"][..],
        &["omnimon", "tabs", "list"][..],
        &["omnimon", "settings", "get"][..],
    ] {
        assert!(
            Cli::try_parse_from(argv).is_ok(),
            "expected CLI args to parse: {argv:?}"
        );
    }
}
