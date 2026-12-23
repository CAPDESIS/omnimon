use serde::{Deserialize, Serialize};
use std::collections::HashMap;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProcessTelemetryView {
    pub pid: u32,
    pub name: String,
    pub exec_name: String,
    pub group: String,
    pub group_key: String,
    pub group_identity_type: String,
    pub grouped_display_name: String,
    pub process_count: usize,
    pub bundle_id: Option<String>,
    pub exe_path: Option<String>,
    pub icon_data_url: Option<String>,
    pub memory_bytes: u64,
    pub virtual_memory_bytes: u64,
    pub disk_read_bytes: u64,
    pub disk_write_bytes: u64,
    pub net_rx_bytes_per_sec: u64,
    pub net_tx_bytes_per_sec: u64,
    pub energy_impact_score: Option<f32>,
    pub cpu_usage_percent: f32,
    pub start_time: u64,
    pub is_system: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TelemetrySnapshot {
    pub total_memory_bytes: u64,
    pub free_memory_bytes: u64,
    pub used_memory_bytes: u64,
    pub free_percent: u32,
    pub swap_used_mb: u64,
    pub cpu_usage_percent: f32,
    pub net_rx_bytes_per_sec: u64,
    pub net_tx_bytes_per_sec: u64,
    pub total_processes: u32,
    pub processes: Vec<ProcessTelemetryView>,
    pub super_processes: Vec<crate::metrics::SuperProcess>,
}

pub fn telemetry_snapshot(limit: Option<usize>) -> TelemetrySnapshot {
    telemetry_snapshot_with_resolver(limit, |exe, bundle, name, exec| {
        crate::app_icons::resolve_process_icon_data_url(exe, bundle, name, exec)
    })
}

fn telemetry_snapshot_with_resolver<F>(limit: Option<usize>, resolver: F) -> TelemetrySnapshot
where
    F: FnMut(Option<&str>, Option<&str>, &str, &str) -> Option<String>,
{
    // Clone the process entries + scalars under a SHORT read lock, then
    // do grouping/ranking/icon work outside it (#135): the watcher tick
    // (write lock every poll interval) no longer waits behind the
    // snapshot computation. Icons were already populated outside.
    let (scalars, entries) = crate::watcher::with_cached_state(|state| {
        (
            TelemetryScalars::from_state(state),
            state.cached_process_info.clone(),
        )
    });
    let mut snapshot = build_telemetry_snapshot_from_entries(&entries, &scalars, limit, false);
    populate_snapshot_icons(&mut snapshot, resolver);
    snapshot
}

fn populate_snapshot_icons<F>(snapshot: &mut TelemetrySnapshot, mut resolver: F)
where
    F: FnMut(Option<&str>, Option<&str>, &str, &str) -> Option<String>,
{
    for proc_view in &mut snapshot.processes {
        proc_view.icon_data_url = resolver(
            proc_view.exe_path.as_deref(),
            proc_view.bundle_id.as_deref(),
            &proc_view.name,
            &proc_view.exec_name,
        );
    }
}

/// Scalar system totals copied out of [`crate::watcher::SystemState`] so
/// the snapshot can be built after the watcher read lock is released.
struct TelemetryScalars {
    total_memory_bytes: u64,
    free_memory_bytes: u64,
    used_memory_bytes: u64,
    free_percent: u32,
    swap_used_mb: u64,
    cpu_usage_percent: f32,
    net_rx_bytes_per_sec: u64,
    net_tx_bytes_per_sec: u64,
}

impl TelemetryScalars {
    fn from_state(state: &crate::watcher::SystemState) -> Self {
        Self {
            total_memory_bytes: state.total_memory_bytes,
            free_memory_bytes: state.free_memory_bytes,
            used_memory_bytes: state.used_memory_bytes,
            free_percent: state.free_percent,
            swap_used_mb: state.swap_used_mb,
            cpu_usage_percent: state.cpu_usage_percent,
            net_rx_bytes_per_sec: state.net_rx_bytes_per_sec,
            net_tx_bytes_per_sec: state.net_tx_bytes_per_sec,
        }
    }
}

/// Builds a [`TelemetrySnapshot`] from an explicit [`crate::watcher::SystemState`].
///
/// Setting `include_icons` to `false` skips filesystem/OS icon cache lookups,
/// which keeps synthetic benchmarks isolated from icon I/O.
pub fn build_telemetry_snapshot_from_state(
    state: &crate::watcher::SystemState,
    limit: Option<usize>,
    include_icons: bool,
) -> TelemetrySnapshot {
    let scalars = TelemetryScalars::from_state(state);
    build_telemetry_snapshot_from_entries(
        &state.cached_process_info,
        &scalars,
        limit,
        include_icons,
    )
}

fn build_telemetry_snapshot_from_entries(
    procs: &[crate::watcher::CachedProcessInfo],
    scalars: &TelemetryScalars,
    limit: Option<usize>,
    include_icons: bool,
) -> TelemetrySnapshot {
    let (mut super_processes, group_idx_by_proc) = build_super_processes(procs);

    let mut ranked_indices: Vec<(usize, u64)> = procs
        .iter()
        .enumerate()
        .map(|(idx, entry)| (idx, entry.memory_bytes))
        .collect();
    ranked_indices.sort_by_key(|(_, mem)| std::cmp::Reverse(*mem));
    if let Some(max) = limit {
        ranked_indices.truncate(max);
    }

    let processes = ranked_indices
        .into_iter()
        .map(|(idx, _)| {
            let entry = &procs[idx];
            let grouped = &super_processes[group_idx_by_proc[idx]];

            ProcessTelemetryView {
                pid: entry.pid,
                name: entry.name.clone(),
                exec_name: entry.exec_name.clone(),
                group: grouped.group.clone(),
                group_key: grouped.binary_key.clone(),
                group_identity_type: grouped.identity_type.clone(),
                grouped_display_name: grouped.display_name.clone(),
                process_count: grouped.process_count,
                bundle_id: entry.bundle_id.clone(),
                exe_path: entry.exe_path.clone(),
                icon_data_url: if include_icons {
                    crate::app_icons::resolve_process_icon_data_url(
                        entry.exe_path.as_deref(),
                        entry.bundle_id.as_deref(),
                        &entry.name,
                        &entry.exec_name,
                    )
                } else {
                    None
                },
                memory_bytes: entry.memory_bytes,
                virtual_memory_bytes: entry.virtual_memory_bytes,
                disk_read_bytes: entry.disk_read_bytes,
                disk_write_bytes: entry.disk_write_bytes,
                net_rx_bytes_per_sec: entry.net_rx_bytes_per_sec,
                net_tx_bytes_per_sec: entry.net_tx_bytes_per_sec,
                energy_impact_score: entry.energy_impact_score,
                cpu_usage_percent: entry.cpu_pct,
                start_time: entry.start_time,
                is_system: crate::killer::is_system_process(&entry.name, entry.exe_path.as_deref()),
            }
        })
        .collect();

    super_processes.sort_by_key(|v| std::cmp::Reverse(v.total_memory_bytes));
    if let Some(max) = limit {
        super_processes.truncate(max);
    }

    TelemetrySnapshot {
        total_memory_bytes: scalars.total_memory_bytes,
        free_memory_bytes: scalars.free_memory_bytes,
        used_memory_bytes: scalars.used_memory_bytes,
        free_percent: scalars.free_percent,
        swap_used_mb: scalars.swap_used_mb,
        cpu_usage_percent: scalars.cpu_usage_percent,
        net_rx_bytes_per_sec: scalars.net_rx_bytes_per_sec,
        net_tx_bytes_per_sec: scalars.net_tx_bytes_per_sec,
        total_processes: procs.len() as u32,
        processes,
        super_processes,
    }
}

fn build_super_processes(
    processes: &[crate::watcher::CachedProcessInfo],
) -> (Vec<crate::metrics::SuperProcess>, Vec<usize>) {
    let mut group_idx_by_key: HashMap<String, usize> =
        HashMap::with_capacity(processes.len() / 2 + 1);
    let mut groups: Vec<crate::metrics::SuperProcess> = Vec::with_capacity(processes.len() / 2 + 1);
    let mut group_idx_by_proc = Vec::with_capacity(processes.len());

    for process in processes {
        let identity = crate::process_identity::resolve_group_identity(
            &process.name,
            &process.exec_name,
            process.exe_path.as_deref(),
            process.bundle_id.as_deref(),
            process.group_name == "System",
        );

        let group_idx = if let Some(&existing_idx) = group_idx_by_key.get(&identity.key) {
            existing_idx
        } else {
            let idx = groups.len();
            group_idx_by_key.insert(identity.key.clone(), idx);
            groups.push(crate::metrics::SuperProcess {
                binary_key: identity.key,
                identity_type: identity.identity_type,
                display_name: identity.display_name,
                group: identity.group,
                bundle_id: process.bundle_id.clone(),
                executable_path: process.exe_path.clone(),
                process_count: 0,
                pids: Vec::new(),
                total_memory_bytes: 0,
                total_virtual_memory_bytes: 0,
                total_disk_read_bytes: 0,
                total_disk_write_bytes: 0,
                total_cpu_usage_percent: 0.0,
                total_net_rx_bytes_per_sec: 0,
                total_net_tx_bytes_per_sec: 0,
                energy_impact_score: None,
            });
            idx
        };

        let entry = &mut groups[group_idx];
        entry.process_count += 1;
        entry.pids.push(process.pid);
        entry.total_memory_bytes = entry
            .total_memory_bytes
            .saturating_add(process.memory_bytes);
        entry.total_virtual_memory_bytes = entry
            .total_virtual_memory_bytes
            .saturating_add(process.virtual_memory_bytes);
        entry.total_disk_read_bytes = entry
            .total_disk_read_bytes
            .saturating_add(process.disk_read_bytes);
        entry.total_disk_write_bytes = entry
            .total_disk_write_bytes
            .saturating_add(process.disk_write_bytes);
        entry.total_cpu_usage_percent += process.cpu_pct;
        entry.total_net_rx_bytes_per_sec = entry
            .total_net_rx_bytes_per_sec
            .saturating_add(process.net_rx_bytes_per_sec);
        entry.total_net_tx_bytes_per_sec = entry
            .total_net_tx_bytes_per_sec
            .saturating_add(process.net_tx_bytes_per_sec);
        entry.energy_impact_score = Some(
            entry.energy_impact_score.unwrap_or(0.0)
                + process.energy_impact_score.unwrap_or_default(),
        );
        group_idx_by_proc.push(group_idx);
    }

    (groups, group_idx_by_proc)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::watcher::{CachedProcessInfo, SystemState};

    #[test]
    fn build_super_processes_groups_and_sums_metrics() {
        let procs = vec![
            CachedProcessInfo {
                pid: 10,
                name: "Google Chrome Helper (Renderer)".into(),
                exec_name: "Google Chrome Helper".into(),
                memory_bytes: 200,
                cpu_pct: 12.5,
                ..Default::default()
            },
            CachedProcessInfo {
                pid: 11,
                name: "Google Chrome".into(),
                exec_name: "Google Chrome".into(),
                memory_bytes: 300,
                cpu_pct: 5.0,
                ..Default::default()
            },
            CachedProcessInfo {
                pid: 20,
                name: "node".into(),
                exec_name: "node".into(),
                memory_bytes: 50,
                cpu_pct: 1.0,
                ..Default::default()
            },
        ];

        let (groups, proc_map) = build_super_processes(&procs);
        assert_eq!(proc_map.len(), 3);
        assert_eq!(proc_map[0], proc_map[1]);
        assert_ne!(proc_map[0], proc_map[2]);
        assert_eq!(groups.len(), 2);
        let chrome = &groups[proc_map[0]];
        assert_eq!(chrome.process_count, 2);
        assert_eq!(chrome.total_memory_bytes, 500);
        assert_eq!(chrome.pids, vec![10, 11]);

        let _ = SystemState::default();
    }

    #[test]
    fn snapshot_marks_impostor_with_protected_name_as_not_system() {
        #[cfg(target_os = "macos")]
        let (name, impostor_path, trusted_path) = (
            "WindowServer",
            "/tmp/WindowServer",
            "/System/Library/CoreServices/WindowServer",
        );
        #[cfg(target_os = "windows")]
        let (name, impostor_path, trusted_path) = (
            "svchost.exe",
            "C:\\Temp\\svchost.exe",
            "C:\\Windows\\System32\\svchost.exe",
        );
        #[cfg(target_os = "linux")]
        let (name, impostor_path, trusted_path) =
            ("systemd", "/tmp/systemd", "/usr/lib/systemd/systemd");
        #[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
        return;

        let mk = |pid: u32, exe_path: &str| CachedProcessInfo {
            pid,
            name: name.into(),
            exec_name: name.into(),
            exe_path: Some(exe_path.into()),
            memory_bytes: 100,
            ..Default::default()
        };
        let state = SystemState {
            cached_process_info: vec![mk(1, impostor_path), mk(2, trusted_path)],
            ..Default::default()
        };
        let snap = build_telemetry_snapshot_from_state(&state, None, false);
        let by_pid: HashMap<u32, bool> = snap
            .processes
            .iter()
            .map(|p| (p.pid, p.is_system))
            .collect();
        assert_eq!(
            by_pid.get(&1),
            Some(&false),
            "impostor en {impostor_path} no debe marcarse system"
        );
        assert_eq!(
            by_pid.get(&2),
            Some(&true),
            "proceso real en {trusted_path} debe marcarse system"
        );
    }

    #[test]
    fn telemetry_snapshot_resolves_icons_outside_state_lock() {
        use std::sync::{Arc, RwLock};

        let mut initial = SystemState::default();
        initial.cached_process_info.push(CachedProcessInfo {
            pid: 42,
            name: "DemoApp".into(),
            exec_name: "DemoApp".into(),
            memory_bytes: 1024,
            ..Default::default()
        });
        let state_lock = Arc::new(RwLock::new(initial));
        let (entered_tx, entered_rx) = std::sync::mpsc::channel();
        let (release_tx, release_rx) = std::sync::mpsc::channel();

        let lock_reader = Arc::clone(&state_lock);
        let reader_handle = std::thread::spawn(move || {
            let mut snapshot = {
                let guard = lock_reader.read().unwrap();
                build_telemetry_snapshot_from_state(&guard, Some(10), false)
            };
            populate_snapshot_icons(&mut snapshot, |_, _, _, _| {
                entered_tx.send(()).unwrap();
                release_rx.recv().unwrap();
                Some("data:image/png;base64,AA==".into())
            });
            snapshot
        });

        entered_rx.recv().unwrap();
        // Writer MUST acquire write lock immediately while icon resolver is blocked.
        let mut write_guard = state_lock
            .try_write()
            .expect("write lock must not be blocked by slow icon resolution");
        write_guard.total_memory_bytes = 9999;
        drop(write_guard);

        release_tx.send(()).unwrap();
        let snap = reader_handle.join().unwrap();
        assert_eq!(
            snap.processes[0].icon_data_url.as_deref(),
            Some("data:image/png;base64,AA==")
        );
    }
}
