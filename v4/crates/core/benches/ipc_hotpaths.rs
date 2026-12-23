//! Hot-path benchmarks for issue #161 (p50/p95/p99 harness).
//!
//! Criterion reports its usual mean estimate per case; additionally each
//! case prints one `[ipc_hotpaths]` line with locally measured percentiles
//! (200 timed iterations after a short warmup) so a run produces the
//! p50/p95/p99/max table the issue asks for. These numbers are a local
//! estimation aid, not a CI gate: re-run on the target machine before
//! quoting them.
//!
//! Cases that need a live OS, network resolution, a plugin Lua runtime, a
//! cloud HTTP round-trip or a real process kill are intentionally absent
//! here (kill, DNS enqueue, plugin poll/install, cloud sync); see the PR
//! body for the residual list. `audit/append_record_encrypted` writes to a
//! private temp directory created and removed by the bench itself.

use core::audit_trail::{EncryptedAuditTrail, MitreAlertRecord};
use core::network::{ProcessConnectionEvent, TrafficDirection, TransportProtocol};
use core::network_analysis::{
    ConnectionState, NetworkConnection, NetworkSnapshot, ProcessNetworkSummary, Protocol,
    SnapshotHistory,
};
use core::rules_engine::{self, AiRulesPayload, AlertRule, ProcessRuntime, RuleKind};
use core::telemetry;
use core::watcher::{CachedProcessInfo, SystemState};
use criterion::{black_box, criterion_group, criterion_main, Criterion};
use std::net::{IpAddr, Ipv4Addr};
use std::sync::{Arc, Once};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

const PERCENTILE_ITERS: usize = 200;

fn percentile(sorted_micros: &[f64], pct: f64) -> f64 {
    if sorted_micros.is_empty() {
        return 0.0;
    }
    let idx = ((pct / 100.0) * (sorted_micros.len() - 1) as f64).round() as usize;
    sorted_micros[idx.min(sorted_micros.len() - 1)]
}

fn report_percentiles(name: &str, mut work: impl FnMut()) {
    for _ in 0..5 {
        work();
    }
    let mut samples = Vec::with_capacity(PERCENTILE_ITERS);
    for _ in 0..PERCENTILE_ITERS {
        let started = Instant::now();
        work();
        samples.push(started.elapsed().as_secs_f64() * 1_000_000.0);
    }
    samples.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    println!(
        "[ipc_hotpaths] {name}: n={} p50={:.1}us p95={:.1}us p99={:.1}us max={:.1}us",
        samples.len(),
        percentile(&samples, 50.0),
        percentile(&samples, 95.0),
        percentile(&samples, 99.0),
        samples.last().copied().unwrap_or(0.0),
    );
}

fn synthetic_system_state(process_count: usize) -> SystemState {
    let names = ["chrome", "code", "rust-analyzer", "node", "launchd"];
    let cached_process_info = (0..process_count)
        .map(|i| CachedProcessInfo {
            pid: 1000 + i as u32,
            name: names[i % names.len()].to_string(),
            group_name: "Synthetic".to_string(),
            memory_bytes: ((i % 64) as u64 + 1) * 16 * 1_048_576,
            virtual_memory_bytes: ((i % 64) as u64 + 2) * 32 * 1_048_576,
            cpu_pct: (i % 45) as f32 * 0.5,
            exec_name: names[i % names.len()].to_string(),
            exe_path: None,
            bundle_id: None,
            disk_read_bytes: (i as u64) * 1024,
            disk_write_bytes: (i as u64) * 512,
            net_rx_bytes_per_sec: (i as u64) * 256,
            net_tx_bytes_per_sec: (i as u64) * 128,
            energy_impact_score: Some((i % 100) as f32),
            start_time: 1_700_000_000 + i as u64,
        })
        .collect();
    SystemState {
        cached_process_info,
        ..Default::default()
    }
}

fn synthetic_events(count: usize) -> Vec<ProcessConnectionEvent> {
    (0..count)
        .map(|i| ProcessConnectionEvent {
            pid: 1000 + (i % 250) as u32,
            protocol: TransportProtocol::Tcp,
            direction: TrafficDirection::Outbound,
            src_ip: "10.0.0.2".to_string(),
            dst_ip: "93.184.216.34".to_string(),
            src_port: 50000 + (i % 1000) as u16,
            dst_port: 443,
            bytes: 1024 * (i as u64 + 1),
        })
        .collect()
}

fn synthetic_history() -> SnapshotHistory {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let mut history = SnapshotHistory::new(12);
    for step in 0..12_u64 {
        let snapshot = NetworkSnapshot {
            timestamp: now.saturating_sub(59 - step * 5),
            connections: (0..4)
                .map(|i| NetworkConnection {
                    pid: 1000 + i,
                    process_name: format!("process-{i}"),
                    protocol: Protocol::TCP,
                    local_addr: IpAddr::V4(Ipv4Addr::new(10, 0, 0, 2)),
                    local_port: 50000 + i as u16,
                    remote_addr: IpAddr::V4(Ipv4Addr::new(93, 184, 216, 34)),
                    remote_port: 443,
                    remote_hostname: None,
                    state: ConnectionState::Established,
                    bytes_sent: 4096,
                    bytes_received: 8192,
                    bytes_per_sec_up: 128.0,
                    bytes_per_sec_down: 256.0,
                    established_at: 1_700_000_000,
                    country: None,
                    is_encrypted: None,
                })
                .collect(),
            per_process_summary: (0..2)
                .map(|i| ProcessNetworkSummary {
                    pid: 1000 + i,
                    name: format!("process-{i}"),
                    connection_count: 2,
                    total_up: 1.0,
                    total_down: 2.0,
                    top_remote: Some("93.184.216.34:443".to_string()),
                    protocols: vec![Protocol::TCP],
                })
                .collect(),
            ..Default::default()
        };
        history.push(snapshot);
    }
    history
}

fn bench_ipc_hotpaths(c: &mut Criterion) {
    // cache/clone_state_250: the clone `get_cached_state` pays per IPC call.
    {
        let state = Arc::new(synthetic_system_state(250));
        let report = Arc::new(Once::new());
        c.bench_function("ipc/cache_clone_250", |b| {
            let state = Arc::clone(&state);
            let report = Arc::clone(&report);
            b.iter(|| {
                report.call_once(|| {
                    report_percentiles("ipc/cache_clone_250", || {
                        black_box(black_box(&*state).clone());
                    });
                });
                black_box(black_box(&*state).clone())
            });
        });
    }

    // ipc/network_payload_json_256: serialize a 256-event payload (the
    // dominant cost of the desktop `get_network_data` json! construction).
    {
        let events = Arc::new(synthetic_events(256));
        let report = Arc::new(Once::new());
        c.bench_function("ipc/network_payload_json_256", |b| {
            let events = Arc::clone(&events);
            let report = Arc::clone(&report);
            b.iter(|| {
                report.call_once(|| {
                    report_percentiles("ipc/network_payload_json_256", || {
                        let encoded = serde_json::to_string(&*events).expect("encode events");
                        black_box(encoded.len());
                    });
                });
                let encoded = serde_json::to_string(&*events).expect("encode events");
                black_box(encoded.len())
            });
        });
    }

    // telemetry/snapshot_500_top_100: baseline bench covers 250; this one
    // doubles the fleet size with the same top-100 truncation.
    {
        let state = Arc::new(synthetic_system_state(500));
        let report = Arc::new(Once::new());
        c.bench_function("telemetry/snapshot_500_top_100", |b| {
            let state = Arc::clone(&state);
            let report = Arc::clone(&report);
            b.iter(|| {
                report.call_once(|| {
                    report_percentiles("telemetry/snapshot_500_top_100", || {
                        let snap = telemetry::build_telemetry_snapshot_from_state(
                            black_box(&*state),
                            black_box(Some(100)),
                            false,
                        );
                        black_box(snap);
                    });
                });
                let snap = telemetry::build_telemetry_snapshot_from_state(
                    black_box(&*state),
                    black_box(Some(100)),
                    false,
                );
                black_box(snap)
            });
        });
    }

    // history/last_n_seconds_60_cap12: scan + clone of the 12-deep ring.
    {
        let history = Arc::new(synthetic_history());
        let report = Arc::new(Once::new());
        c.bench_function("history/last_n_seconds_60_cap12", |b| {
            let history = Arc::clone(&history);
            let report = Arc::clone(&report);
            b.iter(|| {
                report.call_once(|| {
                    report_percentiles("history/last_n_seconds_60_cap12", || {
                        black_box(black_box(&*history).last_n_seconds(60).len());
                    });
                });
                black_box(black_box(&*history).last_n_seconds(60).len())
            });
        });
    }

    // rules/evaluate_with_rules_32x250: real rules in the global engine
    // state (CIDR + process match), 32 events against 250 runtime rows.
    {
        let payload = AiRulesPayload {
            schema_version: rules_engine::AI_RULES_SCHEMA_VERSION,
            rules: vec![
                AlertRule {
                    id: "bench-cidr".to_string(),
                    name: "bench cidr".to_string(),
                    enabled: true,
                    kind: RuleKind::ProcessCidr,
                    process_contains: None,
                    country_code: None,
                    destination_ip: None,
                    destination_cidr: Some("93.184.216.0/24".to_string()),
                    destination_port: None,
                    protocol: None,
                    process_memory_mb_gt: None,
                    mitre_technique_id: None,
                    temporal_correlation: None,
                },
                AlertRule {
                    id: "bench-proc".to_string(),
                    name: "bench process".to_string(),
                    enabled: true,
                    kind: RuleKind::ProcessIp,
                    process_contains: Some("process-1".to_string()),
                    country_code: None,
                    destination_ip: Some("93.184.216.34".to_string()),
                    destination_cidr: None,
                    destination_port: Some(443),
                    protocol: None,
                    process_memory_mb_gt: None,
                    mitre_technique_id: None,
                    temporal_correlation: None,
                },
            ],
        };
        let payload_json = serde_json::to_string(&payload).expect("encode rules payload");
        rules_engine::upsert_rules_from_ai_json(&payload_json).expect("seed bench rules");
        let events = Arc::new(synthetic_events(32));
        let runtime = Arc::new(
            (0..250)
                .map(|i| ProcessRuntime {
                    pid: 1000 + i,
                    process_name: format!("process-{i}"),
                    memory_bytes: 64 * 1_048_576,
                })
                .collect::<Vec<_>>(),
        );
        let report = Arc::new(Once::new());
        c.bench_function("rules/evaluate_with_rules_32x250", |b| {
            let events = Arc::clone(&events);
            let runtime = Arc::clone(&runtime);
            let report = Arc::clone(&report);
            b.iter(|| {
                report.call_once(|| {
                    report_percentiles("rules/evaluate_with_rules_32x250", || {
                        let alerts = rules_engine::evaluate_events(
                            black_box(&*events),
                            black_box(&*runtime),
                        );
                        black_box(alerts.len());
                    });
                });
                let alerts =
                    rules_engine::evaluate_events(black_box(&*events), black_box(&*runtime));
                black_box(alerts.len())
            });
        });
    }

    // audit/append_record_encrypted: AES-sealed append into a private temp
    // dir, removed when the bench group finishes.
    {
        let root =
            std::env::temp_dir().join(format!("omnimon161-audit-bench-{}", std::process::id()));
        let trail = EncryptedAuditTrail::new(&root, 16 * 1_048_576, 4);
        let key = [7_u8; 32];
        let record = MitreAlertRecord {
            timestamp_unix_ms: 1_700_000_000_000,
            pid: 4242,
            process_name: "bench-process".to_string(),
            confidence: 0.9,
            technique_ids: vec!["T1055".to_string()],
        };
        let report = Arc::new(Once::new());
        c.bench_function("audit/append_record_encrypted", |b| {
            let trail = &trail;
            let record = &record;
            let report = Arc::clone(&report);
            b.iter(|| {
                report.call_once(|| {
                    report_percentiles("audit/append_record_encrypted", || {
                        trail
                            .append_record(black_box(&key), black_box(record))
                            .expect("append record");
                    });
                });
                trail
                    .append_record(black_box(&key), black_box(record))
                    .expect("append record")
            });
        });
        let _ = std::fs::remove_dir_all(&root);
    }
}

criterion_group!(benches, bench_ipc_hotpaths);
criterion_main!(benches);
