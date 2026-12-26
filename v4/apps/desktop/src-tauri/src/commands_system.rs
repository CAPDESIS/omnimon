use serde::{Deserialize, Serialize};
use std::time::{SystemTime, UNIX_EPOCH};
use tauri::Manager;

pub(crate) const MAX_NETWORK_ALERT_RULES_PAYLOAD_BYTES: usize = 128 * 1024;
pub(crate) const MAX_KILL_BATCH: usize = 50;

#[derive(Debug, Clone, Serialize)]
pub struct ProcessEntry {
    pub pid: u32,
    pub name: String,
    pub exec_name: String,
    pub exe_path: Option<String>,
    pub bundle_id: Option<String>,
    pub icon_data_url: Option<String>,
    pub ram_mb: f64,
    pub cpu_pct: f64,
    pub disk_read_mb: f64,
    pub disk_write_mb: f64,
    pub net_rx_bytes_per_sec: u64,
    pub net_tx_bytes_per_sec: u64,
    pub energy_impact_score: Option<f64>,
    pub uptime: String,
    pub group: String,
    pub group_key: String,
    pub group_identity_type: String,
    pub grouped_name: String,
    pub process_count: u32,
    pub is_system: bool,
    pub idle: bool,
    pub state: String,
    pub start_time: u64,
}

#[derive(Debug, Clone, Serialize)]
pub struct SystemStats {
    pub cpu_usage_pct: f64,
    pub ram_total_gb: f64,
    pub ram_used_pct: u32,
    pub swap_used_mb: u64,
    pub total_processes: u32,
    pub net_rx_bytes_per_sec: u64,
    pub net_tx_bytes_per_sec: u64,
}

#[derive(Debug, Clone, Serialize)]
pub struct Metrics {
    pub processes: Vec<ProcessEntry>,
    pub stats: SystemStats,
}

pub(crate) fn format_uptime(secs: u64) -> String {
    if secs < 60 {
        format!("{}s", secs)
    } else if secs < 3600 {
        format!("{}m", secs / 60)
    } else if secs < 86400 {
        format!("{}h", secs / 3600)
    } else {
        format!("{}d", secs / 86400)
    }
}

pub(crate) fn system_stats_from(
    snapshot: &macmon_core::telemetry::TelemetrySnapshot,
) -> SystemStats {
    SystemStats {
        cpu_usage_pct: (snapshot.cpu_usage_percent as f64 * 10.0).round() / 10.0,
        ram_total_gb: (snapshot.total_memory_bytes as f64 / 1_073_741_824.0 * 10.0).round() / 10.0,
        ram_used_pct: if snapshot.total_memory_bytes > 0 {
            ((snapshot.used_memory_bytes as f64 / snapshot.total_memory_bytes as f64) * 100.0)
                .min(100.0) as u32
        } else {
            0
        },
        swap_used_mb: snapshot.swap_used_mb,
        // Real OS-wide count, not the length of the truncated top-N list.
        total_processes: snapshot.total_processes,
        net_rx_bytes_per_sec: snapshot.net_rx_bytes_per_sec,
        net_tx_bytes_per_sec: snapshot.net_tx_bytes_per_sec,
    }
}

/// IPC: Return real processes + system stats in a single call.
///
/// All data is read from caches populated by background threads — no heavy OS
/// calls or mutex contention happen on the main/IPC thread.
#[tauri::command]
#[tracing::instrument(skip_all)]
pub(crate) fn get_metrics(idle_threshold: Option<f64>) -> Result<Metrics, String> {
    // Validate once (#134): non-finite or out-of-range thresholds are
    // clamped to the settings bounds instead of corrupting every idle
    // classification (NaN comparisons are always false).
    let threshold = macmon_core::settings::validated_idle_threshold(idle_threshold);
    let snapshot = macmon_core::telemetry::telemetry_snapshot(Some(100));
    Ok(metrics_from(&snapshot, threshold))
}

/// Payload of the `metrics-update` event. It replaces the list the interface
/// asked for with its own idle threshold, so it has to use the saved one.
pub(crate) fn metrics_for_event(
    snapshot: &macmon_core::telemetry::TelemetrySnapshot,
    settings_path: &std::path::Path,
) -> Metrics {
    let saved = macmon_core::settings::read_settings_from(settings_path).idle_threshold;
    metrics_from(
        snapshot,
        macmon_core::settings::validated_idle_threshold(saved),
    )
}

fn metrics_from(snapshot: &macmon_core::telemetry::TelemetrySnapshot, threshold: f64) -> Metrics {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();

    let processes: Vec<ProcessEntry> = snapshot
        .processes
        .iter()
        .map(|entry| {
            let cpu_pct = entry.cpu_usage_percent as f64;
            let exec_name = entry.exec_name.clone();
            let uptime = format_uptime(now.saturating_sub(entry.start_time));

            let ram_mb = entry.memory_bytes as f64 / 1_048_576.0;
            let disk_read_mb = entry.disk_read_bytes as f64 / 1_048_576.0;
            let disk_write_mb = entry.disk_write_bytes as f64 / 1_048_576.0;
            let is_system = entry.is_system;
            // Idle = no CPU activity AND no network activity AND not a system process.
            // This prevents marking apps with active connections (Chrome, WhatsApp,
            // Slack, etc.) as inactive even when their CPU is momentarily 0%.
            let has_cpu = cpu_pct >= threshold;
            let has_network = entry.net_rx_bytes_per_sec > 0 || entry.net_tx_bytes_per_sec > 0;
            let idle = !is_system && !has_cpu && !has_network;

            ProcessEntry {
                pid: entry.pid,
                name: entry.name.clone(),
                exec_name,
                exe_path: entry.exe_path.clone(),
                bundle_id: entry.bundle_id.clone(),
                icon_data_url: entry.icon_data_url.clone(),
                ram_mb: (ram_mb * 10.0).round() / 10.0,
                cpu_pct: (cpu_pct * 10.0).round() / 10.0,
                disk_read_mb: (disk_read_mb * 10.0).round() / 10.0,
                disk_write_mb: (disk_write_mb * 10.0).round() / 10.0,
                net_rx_bytes_per_sec: entry.net_rx_bytes_per_sec,
                net_tx_bytes_per_sec: entry.net_tx_bytes_per_sec,
                energy_impact_score: entry
                    .energy_impact_score
                    .map(|value| (value as f64 * 10.0).round() / 10.0),
                uptime,
                group: entry.group.clone(),
                group_key: entry.group_key.clone(),
                group_identity_type: entry.group_identity_type.clone(),
                grouped_name: entry.grouped_display_name.clone(),
                process_count: entry.process_count as u32,
                is_system,
                idle,
                state: if idle { "S".into() } else { "R".into() },
                start_time: entry.start_time,
            }
        })
        .collect();

    let stats = system_stats_from(snapshot);

    Metrics { processes, stats }
}

/// IPC: Kill a single process identified by PID + start_time.
#[tauri::command]
#[tracing::instrument(skip_all)]
pub(crate) fn kill_process(pid: u32, start_time: Option<u64>) -> Result<bool, String> {
    macmon_core::rate_limit::check_rate_limit(
        "kill_process",
        &macmon_core::rate_limit::profiles::KILL,
    )?;
    let Some(start_time) = start_time.filter(|t| *t > 0) else {
        return Err("kill_process requires start_time so a recycled PID is not killed".to_string());
    };
    let result = macmon_core::killer::kill_process_identified(
        macmon_core::killer::KillIdentity {
            pid,
            start_time: Some(start_time),
            name: None,
            exe_path: None,
        },
        &[],
    );
    match result {
        Ok(_) => Ok(true),
        Err(macmon_core::killer::KillError::ProcessNotFound(_)) => Ok(false),
        Err(e) => Err(kill_error_code(&e, pid)),
    }
}

/// Result of a bulk kill operation, reporting both successes and failures.
#[derive(Debug, Clone, Serialize)]
pub struct KillProcessesResult {
    pub killed: Vec<u32>,
    pub failed: Vec<(u32, String)>,
}

/// Stable machine-readable code for a kill failure (#134). The IPC
/// boundary is `Result<_, String>`, so failures carry `error_<kind>:<pid>`
/// instead of free-form Display text the frontend would have to guess at.
pub(crate) fn kill_error_code(err: &macmon_core::killer::KillError, pid: u32) -> String {
    use macmon_core::killer::KillError;
    match err {
        KillError::InvalidPid(_) => format!("error_invalid_pid:{pid}"),
        KillError::ProcessNotFound(_) => format!("error_process_not_found:{pid}"),
        KillError::Blocked(name) => format!("error_blocked:{pid}:{name}"),
        KillError::KillFailed(_) => format!("error_kill_failed:{pid}"),
        KillError::IdentityMismatch { .. } => format!("error_identity_mismatch:{pid}"),
    }
}

/// Production batch-kill core (#134): the former `#[cfg(test)]` helper
/// over bare PIDs became the single path `kill_processes_blocking`
/// delegates to, so tests exercise the exact collect/limit/identity
/// logic that ships. Targets without `start_time` are failed with
/// `error_identity_mismatch` without ever invoking the killer.
pub(crate) fn kill_processes_with<F>(
    targets: Vec<KillTarget>,
    kill_one: F,
) -> Result<KillProcessesResult, String>
where
    F: Fn(&KillTarget) -> Result<(), String> + Sync,
{
    if targets.len() > MAX_KILL_BATCH {
        return Err(format!("error_batch_limit:{}", MAX_KILL_BATCH));
    }

    // A process listed twice is signalled once: in parallel, both attempts
    // would pass the identity check and report contradictory results.
    let mut seen = std::collections::HashSet::new();
    let targets: Vec<KillTarget> = targets
        .into_iter()
        .filter(|target| seen.insert((target.pid, target.start_time)))
        .collect();

    // Each kill waits on process exit (~700ms), so a sequential batch of
    // 50 could hold the blocking pool for ~35s (#135). Run kills in
    // bounded-parallel chunks; identities without start_time still fail
    // without ever invoking the killer, and result order matches input.
    const KILL_PARALLELISM: usize = 8;
    let mut outcomes: Vec<Option<Result<(), String>>> = (0..targets.len()).map(|_| None).collect();
    for (idx, target) in targets.iter().enumerate() {
        if target.start_time == 0 {
            outcomes[idx] = Some(Err(format!("error_identity_mismatch:{}", target.pid)));
        }
    }
    let valid: Vec<usize> = (0..targets.len())
        .filter(|&idx| targets[idx].start_time != 0)
        .collect();

    let (tx, rx) = std::sync::mpsc::channel::<(usize, Result<(), String>)>();
    let targets_ref = &targets;
    for chunk in valid.chunks(KILL_PARALLELISM) {
        std::thread::scope(|scope| {
            for &idx in chunk {
                let tx = tx.clone();
                let kill_one = &kill_one;
                scope.spawn(move || {
                    let _ = tx.send((idx, kill_one(&targets_ref[idx])));
                });
            }
        });
    }
    drop(tx);
    for (idx, outcome) in rx {
        outcomes[idx] = Some(outcome);
    }

    let mut killed = Vec::new();
    let mut failed = Vec::new();
    for (idx, target) in targets.into_iter().enumerate() {
        match outcomes[idx].take() {
            Some(Ok(())) => killed.push(target.pid),
            Some(Err(err)) => failed.push((target.pid, err)),
            None => failed.push((
                target.pid,
                format!("error_identity_mismatch:{}", target.pid),
            )),
        }
    }
    Ok(KillProcessesResult { killed, failed })
}

/// One process in a batch kill. PID alone is not an identity.
#[derive(Debug, Clone, Deserialize)]
pub struct KillTarget {
    pub pid: u32,
    #[serde(alias = "startTime")]
    pub start_time: u64,
}

/// IPC: Kill multiple processes by (pid, start_time). Returns killed and failed PIDs.
#[tauri::command]
#[tracing::instrument(skip_all)]
pub(crate) async fn kill_processes(
    targets: Vec<KillTarget>,
) -> Result<KillProcessesResult, String> {
    // Each kill sleeps up to ~700ms waiting for the process to exit; a batch of
    // 50 would block a runtime worker for ~35s, so run it on the blocking pool.
    tauri::async_runtime::spawn_blocking(move || kill_processes_blocking(targets))
        .await
        .map_err(|e| format!("kill task failed: {e}"))?
}

pub(crate) fn kill_processes_blocking(
    targets: Vec<KillTarget>,
) -> Result<KillProcessesResult, String> {
    macmon_core::rate_limit::check_rate_limit(
        "kill_processes",
        &macmon_core::rate_limit::profiles::KILL,
    )?;
    kill_processes_with(targets, |target| {
        let expected = macmon_core::killer::KillIdentity {
            pid: target.pid,
            start_time: Some(target.start_time),
            name: None,
            exe_path: None,
        };
        macmon_core::killer::kill_process_identified(expected, &[])
            .map(|_| ())
            .map_err(|e| kill_error_code(&e, target.pid))
    })
}

#[tauri::command]
#[tracing::instrument(skip_all)]
pub(crate) fn set_network_alert_rules(payload_json: String) -> Result<usize, String> {
    macmon_core::rate_limit::check_rate_limit(
        "set_network_alert_rules",
        &macmon_core::rate_limit::profiles::CONFIG,
    )?;
    set_network_alert_rules_with(&payload_json, macmon_core::network_alerts::set_active_rules)
}

pub(crate) fn parse_network_alert_rules_payload(
    payload_json: &str,
) -> Result<Vec<macmon_core::network_alerts::NetworkAlertRule>, String> {
    if payload_json.len() > MAX_NETWORK_ALERT_RULES_PAYLOAD_BYTES {
        return Err("error_payload_too_large".to_string());
    }
    let rules: Vec<macmon_core::network_alerts::NetworkAlertRule> =
        serde_json::from_str(payload_json).map_err(|e| format!("error_invalid_json:{}", e))?;
    macmon_core::network_alerts::validate_rules(&rules)
        .map_err(|e| format!("error_invalid_rule:{}", e))?;
    Ok(rules)
}

pub(crate) fn set_network_alert_rules_with<F>(
    payload_json: &str,
    mut set_rules: F,
) -> Result<usize, String>
where
    F: FnMut(Vec<macmon_core::network_alerts::NetworkAlertRule>),
{
    let rules = parse_network_alert_rules_payload(payload_json)?;
    let count = rules.len();
    set_rules(rules);
    Ok(count)
}

/// IPC: Return real network telemetry data (top processes by throughput + recent connections).
///
/// Data comes from the background watcher's cached state — no expensive OS calls on the IPC thread.
/// Returns empty arrays when the network-capture feature is unavailable or no data has been collected yet.
#[tauri::command]
#[tracing::instrument(skip_all)]
pub(crate) fn get_network_data() -> Result<serde_json::Value, String> {
    Ok(macmon_core::watcher::with_cached_state(|state| {
        serde_json::json!({
            "top_processes": state.top_network_processes,
            "recent_connections": state.recent_network_connections,
            "net_rx_bytes_per_sec": state.net_rx_bytes_per_sec,
            "net_tx_bytes_per_sec": state.net_tx_bytes_per_sec,
            "capture_backend": state.net_capture_backend,
            "dpi_active": state.net_dpi_active,
            "privileged_path_available": state.net_privileged_path_available,
        })
    }))
}

/// IPC: Query whether the main window is currently visible.
#[tauri::command]
#[tracing::instrument(skip_all)]
pub(crate) fn get_window_visible(app: tauri::AppHandle) -> bool {
    app.get_webview_window("main")
        .and_then(|w| w.is_visible().ok())
        .unwrap_or(false)
}
