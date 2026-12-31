//! Background monitoring daemon. Periodically aggregates system metrics, network flows, and dynamically evaluates AI-driven security rules.
//!
//! # Zero-Allocation Hot Path
//!
//! The watcher tick runs at the configured poll interval (see
//! `watcher_tick_duration`, floored at 1000 ms). To minimize heap churn on a 24/7
//! daemon, all temporary data structures (`HashMap`, `Vec`) used inside the
//! tick are pre-allocated in [`WatcherBuffers`] and reused across iterations
//! via `clear()` + refill, preserving their backing capacity.

use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock, RwLock};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use sysinfo::{ProcessRefreshKind, ProcessesToUpdate, System};

static CACHED_STATE: OnceLock<Arc<RwLock<SystemState>>> = OnceLock::new();
static NETWORK_HISTORY: OnceLock<Arc<RwLock<crate::network_analysis::SnapshotHistory>>> =
    OnceLock::new();
static WATCHER_STARTED: AtomicBool = AtomicBool::new(false);

/// Number of network snapshots to keep in the circular history buffer.
/// At 5 seconds per snapshot, 60 entries = 5 minutes of history.
const NETWORK_HISTORY_CAPACITY: usize = 60;

/// Network analysis capture interval (every N watcher ticks).
/// 3 watcher ticks = 3 x the configured poll interval.
const NET_ANALYSIS_TICK_INTERVAL: u32 = 3;

/// Floor for the watcher tick derived from the user poll setting (#240):
/// full process scans more often than this would burn CPU on a 24/7 daemon.
const MIN_WATCHER_TICK_MS: u64 = 1000;

/// Effective watcher tick period for a configured poll interval (#240).
/// The settings value is already clamped to [500, 10000] on load; the
/// watcher additionally floors it at [`MIN_WATCHER_TICK_MS`] so a legacy
/// 500 ms preset cannot turn the daemon into a busy loop.
fn watcher_tick_duration(poll_interval_ms: u64) -> Duration {
    Duration::from_millis(
        poll_interval_ms.clamp(MIN_WATCHER_TICK_MS, crate::settings::MAX_POLL_INTERVAL_MS),
    )
}

/// Watcher tick for the poll interval currently persisted in the settings
/// (#240). Shared with the desktop `metrics-update` emitter so the scan and
/// what the user sees move together.
pub fn configured_tick_duration() -> Duration {
    watcher_tick_duration(
        crate::settings::read_settings()
            .poll_interval_ms
            .unwrap_or(crate::settings::DEFAULT_POLL_INTERVAL_MS),
    )
}

fn network_history_handle() -> Arc<RwLock<crate::network_analysis::SnapshotHistory>> {
    Arc::clone(NETWORK_HISTORY.get_or_init(|| {
        Arc::new(RwLock::new(crate::network_analysis::SnapshotHistory::new(
            NETWORK_HISTORY_CAPACITY,
        )))
    }))
}

/// Pre-allocated buffers reused across watcher ticks to avoid heap allocations
/// on the hot path. All containers are cleared (retaining capacity) at the
/// start of each tick, then refilled in-place.
struct WatcherBuffers {
    /// Per-process info buffer. Filled by `collect_state_into` each tick.
    process_info: Vec<CachedProcessInfo>,
    /// Maps PID → (rx, tx) bytes/sec for merging network throughput into process info.
    throughput_map: HashMap<u32, (u64, u64)>,
    /// Tracks the previous tick's process count for next-tick capacity hints.
    last_process_count: usize,
}

impl WatcherBuffers {
    fn new() -> Self {
        Self {
            process_info: Vec::with_capacity(512),
            throughput_map: HashMap::with_capacity(128),
            last_process_count: 0,
        }
    }
}

/// Per-process info cached by the watcher thread (memory, CPU%, executable name, start time).
/// Avoids the need for IPC handlers to create `System` instances on the main thread.
///
/// Implements [`crate::rules_engine::ProcessMetadata`] so the rules engine can
/// operate on the cached process data directly without cloning process names.
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct CachedProcessInfo {
    pub pid: u32,
    pub name: String,
    pub group_name: String,
    pub memory_bytes: u64,
    pub virtual_memory_bytes: u64,
    pub cpu_pct: f32,
    pub exec_name: String,
    pub exe_path: Option<String>,
    pub bundle_id: Option<String>,
    pub disk_read_bytes: u64,
    pub disk_write_bytes: u64,
    pub net_rx_bytes_per_sec: u64,
    pub net_tx_bytes_per_sec: u64,
    pub energy_impact_score: Option<f32>,
    pub start_time: u64,
}

impl crate::rules_engine::ProcessMetadata for CachedProcessInfo {
    fn pid(&self) -> u32 {
        self.pid
    }
    fn process_name(&self) -> &str {
        &self.name
    }
    fn memory_bytes(&self) -> u64 {
        self.memory_bytes
    }
}

/// Periodically refreshed snapshot of system health: memory, CPU, swap, and network I/O.
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct SystemState {
    pub total_memory_bytes: u64,
    pub free_memory_bytes: u64,
    pub used_memory_bytes: u64,
    pub free_percent: u32,
    pub swap_used_mb: u64,
    pub cpu_usage_percent: f32,
    pub net_rx_bytes_per_sec: u64,
    pub net_tx_bytes_per_sec: u64,
    pub net_capture_backend: String,
    pub net_dpi_active: bool,
    pub net_privileged_path_available: bool,
    pub top_network_processes: Vec<crate::network::ProcessNetworkThroughput>,
    pub recent_network_connections: Vec<crate::network::ProcessConnectionEvent>,
    pub mitre_network_alerts: Vec<crate::security::ProcessThreatLabel>,
    pub dynamic_rule_alerts: Vec<crate::rules_engine::DynamicAlert>,
    pub network_alerts: Vec<crate::network_alerts::NetworkAlert>,
    pub security_heartbeat: Option<crate::audit::SecurityHeartbeat>,
    pub cached_process_info: Vec<CachedProcessInfo>,
    pub network_snapshot: Option<crate::network_analysis::NetworkSnapshot>,
    pub updated_at_unix_ms: u128,
}

/// Acquires a write guard, recovering the inner data if a previous holder
/// panicked. Mirrors the poison policy of the read path so a single panic in
/// any `with_cached_state` closure cannot freeze the cache forever.
fn write_recovering<T>(lock: &RwLock<T>) -> std::sync::RwLockWriteGuard<'_, T> {
    lock.write().unwrap_or_else(|poisoned| {
        tracing::error!("[watcher] state lock poisoned on write; recovering");
        lock.clear_poison();
        poisoned.into_inner()
    })
}

/// Read counterpart of [`write_recovering`].
fn read_recovering<T>(lock: &RwLock<T>) -> std::sync::RwLockReadGuard<'_, T> {
    lock.read().unwrap_or_else(|poisoned| {
        tracing::error!("[watcher] state lock poisoned on read; recovering");
        lock.clear_poison();
        poisoned.into_inner()
    })
}

fn state_handle() -> Arc<RwLock<SystemState>> {
    Arc::clone(CACHED_STATE.get_or_init(|| Arc::new(RwLock::new(SystemState::default()))))
}

/// Static backend label used when no network engine data is available yet.
const BACKEND_UNKNOWN: &str = "Unknown";

/// MB de swap en uso: el snapshot nativo manda cuando existe; sin él
/// (Windows/Linux siempre, o fallo FFI en macOS) se lee de sysinfo
/// (`used_swap`, en bytes). Antes el fallback era 0 constante (#315).
fn swap_used_mb_from(native_mb: Option<u64>, sysinfo_used_swap_bytes: u64) -> u64 {
    native_mb.unwrap_or(sysinfo_used_swap_bytes / (1024 * 1024))
}

/// Collects system metrics into the provided buffer, avoiding fresh Vec/HashMap allocations.
///
/// `buf.process_info` is cleared and refilled in-place so its heap capacity
/// is carried forward across ticks (zero reallocation after warm-up).
fn collect_state(system: &mut System, buf: &mut WatcherBuffers) -> SystemState {
    // #307: on macOS the native FFI snapshot (os_native) is the memory
    // source; refreshing sysinfo memory there only to overwrite it is
    // wasted work. Off macOS the native snapshot is always None and the
    // sysinfo fallback below behaves exactly as before.
    let native = crate::os_native::collect_native_memory_snapshot();
    if native.is_none() {
        system.refresh_memory();
    }
    system.refresh_cpu_usage();
    // #307: minimal refresh kind: the tick only reads name, exe, memory,
    // virtual_memory, cpu_usage, disk_usage and start_time. Pulling
    // environ/cmd/cwd/root/user/group for every process every 3 s
    // (ProcessRefreshKind::everything()) was pure overhead.
    system.refresh_processes_specifics(
        ProcessesToUpdate::All,
        true,
        ProcessRefreshKind::nothing()
            .with_memory()
            .with_cpu()
            .with_disk_usage()
            .with_exe(sysinfo::UpdateKind::OnlyIfNotSet),
    );

    let fallback_total = system.total_memory();
    let fallback_free = system.available_memory();
    let fallback_used = fallback_total.saturating_sub(fallback_free);
    let fallback_free_pct = if fallback_total > 0 {
        ((fallback_free as f64 / fallback_total as f64) * 100.0)
            .round()
            .clamp(0.0, 100.0) as u32
    } else {
        0
    };
    let total_memory_bytes = native
        .map(|m| m.total_memory_bytes)
        .unwrap_or(fallback_total);
    let free_memory_bytes = native.map(|m| m.free_memory_bytes).unwrap_or(fallback_free);
    let used_memory_bytes = native.map(|m| m.used_memory_bytes).unwrap_or(fallback_used);
    let free_percent = native.map(|m| m.free_percent).unwrap_or(fallback_free_pct);
    let swap_used_mb = swap_used_mb_from(native.map(|m| m.swap_used_mb), system.used_swap());
    let cpu_usage_percent = system.global_cpu_usage();
    let updated_at_unix_ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0);

    // Reuse the process_info buffer: clear retains heap capacity from prior ticks.
    buf.process_info.clear();
    if buf.process_info.capacity() < buf.last_process_count {
        buf.process_info
            .reserve(buf.last_process_count - buf.process_info.capacity());
    }

    for (pid, process) in crate::metrics::processes_without_threads(system) {
        let name = process.name().to_string_lossy().into_owned();
        let exe_path = process.exe().map(|e| e.display().to_string());
        let exec_name = process
            .exe()
            .and_then(|e| e.file_name())
            .map(|f| f.to_string_lossy().into_owned())
            .unwrap_or_else(|| name.clone());
        let bundle_id = crate::process_identity::detect_bundle_id(process.exe());
        let disk = process.disk_usage();
        let is_system = crate::killer::is_system_process(&name, exe_path.as_deref());
        let group_name = crate::process_identity::classify_group(
            &name,
            &exec_name,
            exe_path.as_deref(),
            is_system,
        );
        buf.process_info.push(CachedProcessInfo {
            pid: pid.as_u32(),
            name,
            group_name,
            memory_bytes: process.memory(),
            virtual_memory_bytes: process.virtual_memory(),
            cpu_pct: process.cpu_usage(),
            exec_name,
            exe_path,
            bundle_id,
            disk_read_bytes: disk.read_bytes,
            disk_write_bytes: disk.written_bytes,
            net_rx_bytes_per_sec: 0,
            net_tx_bytes_per_sec: 0,
            energy_impact_score: None,
            start_time: process.start_time(),
        });
    }
    buf.last_process_count = buf.process_info.len();

    // Move process data into the snapshot; buf.process_info becomes empty (capacity 0).
    // The capacity is recovered in the watcher loop after the old state is swapped out.
    let cached_process_info = std::mem::take(&mut buf.process_info);

    SystemState {
        total_memory_bytes,
        free_memory_bytes,
        used_memory_bytes,
        free_percent,
        swap_used_mb,
        cpu_usage_percent,
        net_rx_bytes_per_sec: 0,
        net_tx_bytes_per_sec: 0,
        net_capture_backend: BACKEND_UNKNOWN.to_string(),
        net_dpi_active: false,
        net_privileged_path_available: false,
        top_network_processes: Vec::new(),
        recent_network_connections: Vec::new(),
        mitre_network_alerts: Vec::new(),
        dynamic_rule_alerts: Vec::new(),
        network_alerts: Vec::new(),
        security_heartbeat: None,
        cached_process_info,
        network_snapshot: None,
        updated_at_unix_ms,
    }
}

/// Spawns a background thread that refreshes the cached [`SystemState`]
/// every [`configured_tick_duration`] (settings `poll_interval_ms`, default
/// 2000 ms, floored at 1000 ms).
///
/// All temporary data structures are pre-allocated in [`WatcherBuffers`] and
/// reused across ticks via `clear()` + refill, eliminating per-tick heap
/// allocations for `HashMap` and `Vec` containers on the hot path.
///
/// Calling this more than once is a no-op.
pub fn start_watcher() {
    if WATCHER_STARTED.swap(true, Ordering::SeqCst) {
        return;
    }

    let cache = state_handle();

    let spawned = std::thread::Builder::new()
        .name("omnimon-watcher".into())
        .spawn(move || {
            // Reap stale on-disk icon cache files once per process (#160),
            // off the caller's thread: a crowded temp dir takes a while.
            crate::app_icons::cleanup_orphan_icons();

            let runtime = match tokio::runtime::Builder::new_current_thread()
                .enable_time()
                .build()
            {
                Ok(rt) => rt,
                Err(err) => {
                    // Roll the idempotency latch back so a later call can retry.
                    tracing::error!("[watcher] failed to build runtime: {err}");
                    WATCHER_STARTED.store(false, Ordering::SeqCst);
                    return;
                }
            };

            runtime.block_on(async move {
                let mut system = match System::new_all() {
                    Ok(s) => s,
                    Err(e) => {
                        tracing::error!("[watcher] failed to initialize sysinfo System: {e}");
                        return;
                    }
                };
                let mut network_engine = crate::network::NetworkTelemetryEngine::new();
                let mut buffers = WatcherBuffers::new();
                let net_history = network_history_handle();
                let mut prev_net_snapshot: Option<crate::network_analysis::NetworkSnapshot> = None;
                let mut net_tick_counter: u32 = 0;
                let mut network_history: VecDeque<crate::network_alerts::NetworkSnapshot> =
                    VecDeque::with_capacity(12);
                let mut previous_network_snapshot: Option<crate::network_alerts::NetworkSnapshot> =
                    None;
                // Evaluator state lives for the lifetime of the watcher thread —
                // it is passed as `&mut` to the per-tick evaluator so debounce
                // counters and cooldown timestamps survive across ticks without
                // touching any process-global.
                let mut network_alerts_state = crate::network_alerts::EvaluatorState::new();

                let initial = collect_state(&mut system, &mut buffers);
                {
                    let mut guard = write_recovering(&cache);
                    // Recover the old state's process_info Vec for capacity reuse.
                    buffers.process_info = std::mem::take(&mut guard.cached_process_info);
                    *guard = initial;
                }

                let mut period = configured_tick_duration();
                let mut interval = tokio::time::interval(period);
                loop {
                    interval.tick().await;
                    let configured = configured_tick_duration();
                    if configured != period {
                        period = configured;
                        interval =
                            tokio::time::interval_at(tokio::time::Instant::now() + period, period);
                    }

                    // Cooperative shutdown: the desktop app requests this on
                    // Tauri RunEvent::Exit so the watcher thread (and the
                    // runtime hosting it) ends with the process instead of
                    // being aborted mid-tick by termination.
                    if crate::shutdown::shutdown_requested() {
                        break;
                    }

                    // Wrap tick body in catch_unwind so a transient panic
                    // (e.g. in network sampling or rules evaluation) doesn't
                    // kill the watcher thread and freeze all metrics forever.
                    let tick_result =
                        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                            let sample = network_engine.sample();
                            let policy = crate::security::NetworkPolicy::default();
                            let network_observations = crate::security::evaluate_network_events(
                                &sample.recent_connections,
                                &policy,
                            );
                            let mitre_labels =
                                crate::security::label_process_observations(&network_observations);

                            let mut snapshot = collect_state(&mut system, &mut buffers);

                            let mut network_snapshot = sample.clone();
                            if !network_snapshot.process_throughput.is_empty() {
                                let process_name_by_pid = snapshot
                                    .cached_process_info
                                    .iter()
                                    .map(|process| (process.pid, process.name.as_str()))
                                    .collect::<HashMap<u32, &str>>();
                                for item in &mut network_snapshot.process_throughput {
                                    item.process_name =
                                        process_name_by_pid.get(&item.pid).map(|&s| s.to_string());
                                }
                            }

                            let dynamic_alerts = crate::rules_engine::evaluate_events_generic(
                                &sample.recent_connections,
                                &snapshot.cached_process_info,
                            );
                            let history_slice = network_history.make_contiguous();
                            // Privacy redaction at the emission boundary (#150):
                            // with ai_privacy_mode on, alerts never carry raw
                            // external IPs or process names downstream.
                            let privacy_mode = crate::settings::read_settings()
                                .ai_privacy_mode
                                .unwrap_or(false);
                            let network_alerts =
                                crate::network_alerts::evaluate_active_network_alerts_with_privacy(
                                    &network_snapshot,
                                    previous_network_snapshot.as_ref(),
                                    history_slice,
                                    &mut network_alerts_state,
                                    privacy_mode,
                                );
                            let heartbeat = crate::audit::build_security_heartbeat(
                                network_snapshot.process_throughput.len(),
                                0,
                                network_snapshot.deep_packet_inspection_active,
                                network_observations.len() + dynamic_alerts.len(),
                                mitre_labels.len() + dynamic_alerts.len() + network_alerts.len(),
                                true,
                                "monitoring",
                            );

                            snapshot.net_rx_bytes_per_sec = network_snapshot.net_rx_bytes_per_sec;
                            snapshot.net_tx_bytes_per_sec = network_snapshot.net_tx_bytes_per_sec;
                            snapshot.net_capture_backend = network_snapshot.backend_label.clone();
                            snapshot.net_dpi_active =
                                network_snapshot.deep_packet_inspection_active;
                            snapshot.net_privileged_path_available =
                                network_snapshot.privileged_path_available;
                            let process_throughput =
                                std::mem::take(&mut network_snapshot.process_throughput);

                            // Reuse the throughput map: clear retains capacity.
                            buffers.throughput_map.clear();
                            for item in &process_throughput {
                                buffers.throughput_map.insert(
                                    item.pid,
                                    (item.rx_bytes_per_sec, item.tx_bytes_per_sec),
                                );
                            }
                            for process in &mut snapshot.cached_process_info {
                                let (rx, tx) = buffers
                                    .throughput_map
                                    .get(&process.pid)
                                    .copied()
                                    .unwrap_or((0, 0));
                                process.net_rx_bytes_per_sec = rx;
                                process.net_tx_bytes_per_sec = tx;
                                process.energy_impact_score =
                                    crate::metrics::estimate_energy_impact(
                                        process.cpu_pct,
                                        process.memory_bytes,
                                        process.disk_read_bytes,
                                        process.disk_write_bytes,
                                        rx,
                                        tx,
                                    );
                            }
                            snapshot.top_network_processes = process_throughput;
                            snapshot.recent_network_connections =
                                network_snapshot.recent_connections.clone();
                            snapshot.mitre_network_alerts = mitre_labels;
                            snapshot.dynamic_rule_alerts = dynamic_alerts;
                            snapshot.network_alerts = network_alerts;
                            snapshot.security_heartbeat = Some(heartbeat);

                            // Network analysis capture (every NET_ANALYSIS_TICK_INTERVAL ticks)
                            net_tick_counter += 1;
                            if net_tick_counter >= NET_ANALYSIS_TICK_INTERVAL {
                                net_tick_counter = 0;
                                if let Ok(net_snap) =
                                    crate::network_analysis::capture_snapshot(&prev_net_snapshot)
                                {
                                    // Enqueue DNS resolution for new connections
                                    crate::network_analysis::enqueue_dns_resolution(
                                        &net_snap.connections,
                                    );

                                    write_recovering(&net_history).push(net_snap.clone());
                                    snapshot.network_snapshot = Some(net_snap.clone());
                                    prev_net_snapshot = Some(net_snap);
                                }
                            } else {
                                // On non-capture ticks, carry forward the previous snapshot
                                snapshot.network_snapshot = prev_net_snapshot.clone();
                            }

                            // Maintain alert history window
                            if network_history.len() >= 12 {
                                network_history.pop_front();
                            }
                            network_history.push_back(network_snapshot.clone());
                            previous_network_snapshot = Some(network_snapshot);
                            snapshot
                        }));

                    match tick_result {
                        Ok(snapshot) => {
                            let mut guard = write_recovering(&cache);
                            // Recover the old state's process_info Vec so its heap
                            // capacity is reused on the next tick instead of freed.
                            buffers.process_info = std::mem::take(&mut guard.cached_process_info);
                            *guard = snapshot;
                        }
                        Err(_) => {
                            tracing::error!(
                                "[watcher] panic in monitoring tick; skipping this cycle"
                            );
                        }
                    }
                }
            });
        });
    if let Err(err) = spawned {
        tracing::error!("[watcher] failed to spawn thread: {err}");
        WATCHER_STARTED.store(false, Ordering::SeqCst);
    }
}

/// Lightweight scalar snapshot of system health without cloning process lists.
#[derive(Debug, Clone, Copy, Default)]
pub struct SystemHealthSummary {
    pub total_memory_bytes: u64,
    pub free_memory_bytes: u64,
    pub used_memory_bytes: u64,
    pub free_percent: u32,
    pub swap_used_mb: u64,
    pub cpu_usage_percent: f32,
    pub net_rx_bytes_per_sec: u64,
    pub net_tx_bytes_per_sec: u64,
    pub process_count: usize,
    pub updated_at_unix_ms: u128,
}

/// Executes `f` with a shared borrow of the cached [`SystemState`] without
/// cloning the process vector.
pub fn with_cached_state<R>(f: impl FnOnce(&SystemState) -> R) -> R {
    let cache = state_handle();
    let guard = cache.read().unwrap_or_else(|poisoned| {
        tracing::error!("[watcher] cached state lock poisoned on read; recovering");
        cache.clear_poison();
        poisoned.into_inner()
    });
    f(&guard)
}

/// Returns scalar system health metrics without cloning the cached process list.
pub fn get_system_health_summary() -> SystemHealthSummary {
    with_cached_state(|state| SystemHealthSummary {
        total_memory_bytes: state.total_memory_bytes,
        free_memory_bytes: state.free_memory_bytes,
        used_memory_bytes: state.used_memory_bytes,
        free_percent: state.free_percent,
        swap_used_mb: state.swap_used_mb,
        cpu_usage_percent: state.cpu_usage_percent,
        net_rx_bytes_per_sec: state.net_rx_bytes_per_sec,
        net_tx_bytes_per_sec: state.net_tx_bytes_per_sec,
        process_count: state.cached_process_info.len(),
        updated_at_unix_ms: state.updated_at_unix_ms,
    })
}

/// Returns only the cached dynamic rule and network alerts without cloning
/// the cached process list.
pub fn get_cached_alerts() -> (
    Vec<crate::rules_engine::DynamicAlert>,
    Vec<crate::network_alerts::NetworkAlert>,
) {
    with_cached_state(|state| {
        (
            state.dynamic_rule_alerts.clone(),
            state.network_alerts.clone(),
        )
    })
}

/// Returns the most recent [`SystemState`] snapshot from the watcher.
///
/// If the watcher has not been started, returns a zeroed default state.
pub fn get_cached_state() -> SystemState {
    with_cached_state(Clone::clone)
}

/// Returns the latest network analysis snapshot, if available.
pub fn get_network_snapshot() -> Option<crate::network_analysis::NetworkSnapshot> {
    with_cached_state(|state| state.network_snapshot.clone())
}

/// Returns network snapshots from the last `seconds` seconds.
pub fn get_network_history(seconds: u32) -> Vec<crate::network_analysis::NetworkSnapshot> {
    let history = network_history_handle();
    let guard = read_recovering(&history);
    guard.last_n_seconds(seconds)
}

/// Returns filtered network connections from the latest snapshot.
pub fn get_filtered_connections(
    filter: &crate::network_analysis::NetworkFilter,
) -> Vec<crate::network_analysis::NetworkConnection> {
    match get_network_snapshot() {
        Some(snapshot) => filter.apply(&snapshot.connections),
        None => Vec::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use sysinfo::System;

    #[test]
    fn watcher_tick_duration_follows_poll_setting_with_floor_and_ceiling() {
        assert_eq!(
            watcher_tick_duration(4000),
            Duration::from_millis(4000),
            "battery preset must slow the watcher tick"
        );
        assert_eq!(watcher_tick_duration(2000), Duration::from_millis(2000));
        assert_eq!(
            watcher_tick_duration(500),
            Duration::from_millis(MIN_WATCHER_TICK_MS),
            "legacy 500 ms values floor at the watcher minimum"
        );
        assert_eq!(
            watcher_tick_duration(60_000),
            Duration::from_millis(crate::settings::MAX_POLL_INTERVAL_MS)
        );
    }

    #[test]
    fn swap_used_mb_from_falls_back_to_sysinfo_without_native() {
        // Windows/Linux: native siempre None → debe leer sysinfo (#315).
        assert_eq!(swap_used_mb_from(None, 5 * 1024 * 1024), 5);
        assert_eq!(swap_used_mb_from(None, 0), 0);
    }

    #[test]
    fn swap_used_mb_from_prefers_native_when_present() {
        assert_eq!(swap_used_mb_from(Some(7), 5 * 1024 * 1024), 7);
        assert_eq!(swap_used_mb_from(Some(0), 5 * 1024 * 1024), 0);
    }

    #[test]
    fn write_recovering_survives_poisoned_lock() {
        let lock = std::sync::Arc::new(RwLock::new(1u32));
        let l2 = std::sync::Arc::clone(&lock);
        let _ = std::thread::spawn(move || {
            let _g = l2.write().unwrap();
            panic!("poison");
        })
        .join();
        assert!(lock.is_poisoned());
        *write_recovering(&lock) = 7;
        // Reported once: a lock left poisoned would log on every tick.
        assert!(!lock.is_poisoned());
        assert_eq!(*read_recovering(&lock), 7);
    }

    #[test]
    fn cached_state_is_readable_without_starting_watcher() {
        // The cache is process-global: if a parallel peer test already
        // started the watcher, the pre-start default-state premise no
        // longer holds and this test has nothing to assert.
        if WATCHER_STARTED.load(Ordering::SeqCst) {
            return;
        }
        let state = get_cached_state();
        assert_eq!(state.total_memory_bytes, 0);
        assert_eq!(state.used_memory_bytes, 0);
    }

    #[test]
    fn watcher_updates_cached_state() {
        start_watcher();
        // Poll instead of a fixed sleep: the first cache write happens on the
        // watcher thread after building the tokio runtime and running a full
        // sysinfo refresh, which can exceed 2.5s on a heavily loaded host
        // (e.g. the whole core suite running in parallel).
        let deadline = std::time::Instant::now() + Duration::from_secs(20);
        let mut state = get_cached_state();
        while state.updated_at_unix_ms == 0 && std::time::Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(100));
            state = get_cached_state();
        }

        // `updated_at_unix_ms` comes from `SystemTime::now()`, not sysinfo, so it is the
        // sysinfo-independent proof that the watcher actually ran and refreshed the cache
        // (the unstarted default state has `updated_at_unix_ms == 0`).
        assert!(
            state.updated_at_unix_ms > 0,
            "watcher tick should have populated the cache"
        );

        // Memory invariants must hold for any reading, zero-valued or not.
        assert!(state.total_memory_bytes >= state.used_memory_bytes);
        assert!(state.total_memory_bytes >= state.free_memory_bytes);
        assert!(state.free_percent <= 100);

        // On isolated CI runners sysinfo can report 0 for total memory. Only assert the
        // strict non-zero metric when the live reading is actually non-zero, so the test
        // keeps its full strength on real hosts without flaking where sysinfo is blind.
        if System::new_all()
            .expect("sysinfo System::new_all failed")
            .total_memory()
            > 0
        {
            assert!(
                state.total_memory_bytes > 0,
                "watcher should record non-zero total memory when sysinfo can read it"
            );
        }
    }

    #[test]
    fn collect_state_starts_with_empty_network_fields() {
        let mut system = System::new_all().expect("sysinfo System::new_all failed");
        let mut buffers = WatcherBuffers::new();

        let state = collect_state(&mut system, &mut buffers);

        assert_eq!(state.net_capture_backend, BACKEND_UNKNOWN);
        assert_eq!(state.net_rx_bytes_per_sec, 0);
        assert_eq!(state.net_tx_bytes_per_sec, 0);
        assert!(!state.net_dpi_active);
        assert!(state.updated_at_unix_ms > 0);
    }

    #[test]
    fn collect_state_populates_process_fields_with_minimal_refresh_kind() {
        // #307: collect_state must keep filling every consumed field
        // (exe path, memory, virtual memory, disk, start_time) with the
        // minimal ProcessRefreshKind, without ProcessRefreshKind::everything().
        let mut system = System::new_all().expect("sysinfo System::new_all failed");
        let mut buffers = WatcherBuffers::new();

        let state = collect_state(&mut system, &mut buffers);

        assert!(
            !state.cached_process_info.is_empty(),
            "watcher should report at least the current process"
        );
        let current_pid = std::process::id();
        let me = state
            .cached_process_info
            .iter()
            .find(|p| p.pid == current_pid)
            .expect("current process must be present in the snapshot");
        assert!(!me.name.is_empty(), "name must be populated");
        assert!(
            me.memory_bytes > 0 || me.virtual_memory_bytes > 0,
            "memory/virtual_memory must be populated (kind.with_memory)"
        );
        assert!(
            me.start_time > 0,
            "start_time must be populated (was {}); minimal kind must not drop it",
            me.start_time
        );
        // The minimal kind includes exe (OnlyIfNotSet): at least the current
        // process must resolve an executable path, and every entry must
        // expose a real exec_name (exe file name or process name fallback).
        assert!(
            me.exe_path.is_some()
                || state
                    .cached_process_info
                    .iter()
                    .any(|p| p.exe_path.is_some()),
            "exe paths must be populated (kind.with_exe)"
        );
        assert!(
            state
                .cached_process_info
                .iter()
                .all(|p| !p.exec_name.is_empty()),
            "exec_name must never be empty"
        );
        let _ = (me.disk_read_bytes, me.disk_write_bytes, me.cpu_pct);
        assert!(state.total_memory_bytes >= state.used_memory_bytes);
        assert!(state.free_percent <= 100);
    }

    #[test]
    fn network_history_and_filtered_connections_return_empty_without_snapshot() {
        let history = get_network_history(30);
        assert!(history.is_empty());

        let filtered = get_filtered_connections(&crate::network_analysis::NetworkFilter::default());
        assert!(filtered.is_empty());
    }

    #[test]
    fn system_state_default_has_expected_empty_fields() {
        let state = SystemState::default();
        assert!(state.top_network_processes.is_empty());
        assert!(state.recent_network_connections.is_empty());
        assert!(state.cached_process_info.is_empty());
        assert!(state.network_snapshot.is_none());
        assert!(state.security_heartbeat.is_none());
    }

    #[test]
    fn zero_clone_accessors_match_cached_state() {
        let state = get_cached_state();
        let summary = get_system_health_summary();
        assert_eq!(summary.total_memory_bytes, state.total_memory_bytes);
        assert_eq!(summary.used_memory_bytes, state.used_memory_bytes);
        assert_eq!(summary.free_memory_bytes, state.free_memory_bytes);
        assert_eq!(summary.process_count, state.cached_process_info.len());

        let (dyn_alerts, net_alerts) = get_cached_alerts();
        assert_eq!(dyn_alerts.len(), state.dynamic_rule_alerts.len());
        assert_eq!(net_alerts.len(), state.network_alerts.len());

        let borrowed_count = with_cached_state(|s| s.cached_process_info.len());
        assert_eq!(borrowed_count, state.cached_process_info.len());
    }

    #[test]
    fn release_profile_allows_catch_unwind_recovery() {
        // Behavioral half: the same pattern the watcher tick uses — a
        // panicking tick is caught and the loop continues to a good tick.
        // Under `panic = "abort"` (release) the panic aborts the process
        // instead of returning `Err` here (#348).
        let mut ticks = 0u32;
        let mut recovered = false;
        for _ in 0..2 {
            ticks += 1;
            let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                if ticks == 1 {
                    panic!("induced tick panic");
                }
            }));
            if result.is_err() {
                recovered = true;
            }
        }
        assert!(recovered, "first tick panic must be caught, not abort");
        assert_eq!(ticks, 2, "loop must continue after a caught panic");

        // Profile half: the real workspace manifest must not put release
        // back on `panic = "abort"`, which would silently disable every
        // production `catch_unwind` boundary (#348).
        let manifest = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../Cargo.toml")
            .canonicalize()
            .expect("workspace Cargo.toml must exist");
        let text = std::fs::read_to_string(&manifest).expect("read workspace Cargo.toml");
        let mut in_release = false;
        let mut saw_release = false;
        for line in text.lines() {
            let trimmed = line.trim();
            if trimmed.starts_with('[') {
                in_release = trimmed == "[profile.release]";
                saw_release |= in_release;
                continue;
            }
            if in_release {
                let compact: String = trimmed.chars().filter(|c| !c.is_whitespace()).collect();
                assert_ne!(
                    compact, "panic=\"abort\"",
                    "release profile must not declare panic = \"abort\"; \
                     catch_unwind boundaries cannot recover under abort"
                );
                assert!(
                    !compact.starts_with("panic=") || compact.contains("unwind"),
                    "release panic strategy must be unwind, got: {trimmed}"
                );
            }
        }
        assert!(
            saw_release,
            "workspace manifest must declare [profile.release]"
        );
    }
}
