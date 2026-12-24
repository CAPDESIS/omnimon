//! System inspection, process termination, tabs, security scan, TUI, backup, and rules commands.

use super::args::{
    Format, RulesCommands, TabCommands, EXIT_CRYPTO, EXIT_ERR, EXIT_IO, EXIT_NOT_FOUND, EXIT_USAGE,
};
use super::cli_startup_wait;
use super::config_ai_cmds::save_key_with;
use core::browser::{BrowserKind, BrowserTab, NativeTabProvider, TabProvider};
use core::killer;
use core::metrics::format_bytes;
use core::rules_engine;
use core::watcher;

pub(super) fn truncate_display(s: &str, max_chars: usize) -> String {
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

pub(super) fn finite_f32(v: f32) -> f32 {
    if v.is_finite() {
        v
    } else {
        0.0
    }
}

/// Installs the global tracing subscriber for the CLI if none is registered
/// yet. Delegates to the shared core initializer (stderr + rotating file
pub(super) enum TabAction {
    Close,
    Focus,
}

/// Maps a tab provider outcome to the CLI result. Anything other than a
/// confirmed success (`Ok(true)`) is a failure and must exit nonzero so that
/// scripts can detect it.
pub(super) fn tab_action_exit(outcome: Result<bool, String>, action: TabAction) -> Result<(), i32> {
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

pub(super) fn handle_status(format: &Format) -> Result<(), i32> {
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
    Ok(())
}

pub(super) fn handle_kill(pid: u32) -> Result<(), i32> {
    println!("Attempting to kill process with PID {}...", pid);
    match killer::kill_process_current(pid as i32, &[]) {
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
    Ok(())
}

pub(super) fn handle_tabs(command: &TabCommands) -> Result<(), i32> {
    match command {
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
    }
    Ok(())
}

pub(super) fn handle_security_scan(cve_db: &Option<String>) -> Result<(), i32> {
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
        eprintln!("Warning: no --cve-db provided; CVE matching skipped (0 database entries).");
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
    let key: [u8; 32] =
        match core::credential_store::keyring_entry("omnimon_security", "scan_encryption_key") {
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
    match core::audit::persist_encrypted_security_heartbeat(&report_path, &key, &heartbeat) {
        Ok(_) => println!("Encrypted report saved to: {}", report_path.display()),
        Err(e) => {
            eprintln!("Failed to save encrypted report: {}", e);
            return Err(EXIT_IO);
        }
    }
    Ok(())
}

pub(super) fn handle_tui() -> Result<(), i32> {
    if let Err(e) = omnimon_tui::run() {
        eprintln!("TUI error: {}", e);
        return Err(EXIT_IO);
    }
    Ok(())
}

pub(super) fn handle_export_backup(path: &std::path::Path) -> Result<(), i32> {
    let data_dir = core::settings::omnimon_data_dir();
    match core::backup::export_backup(&data_dir, path) {
        Ok(written) => println!("Backup exported to {}", written.display()),
        Err(e) => {
            eprintln!("Error: {e}");
            return Err(EXIT_IO);
        }
    }
    Ok(())
}

pub(super) fn handle_import_backup(path: &std::path::Path) -> Result<(), i32> {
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
    Ok(())
}

pub(super) fn handle_rules(command: &RulesCommands) -> Result<(), i32> {
    match command {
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
    }
    Ok(())
}
