use core::killer;
use core::network::{ProcessConnectionEvent, TrafficDirection, TransportProtocol};
use core::process_identity;
use core::rules_engine::{self, ProcessRuntime};
use core::telemetry;
use core::watcher::{CachedProcessInfo, SystemState};
use criterion::{black_box, criterion_group, criterion_main, Criterion};

fn synthetic_system_state(process_count: usize) -> SystemState {
    let names = [
        (
            "Google Chrome Helper (Renderer)",
            "Google Chrome Helper",
            "Browser",
            Some("/Applications/Google Chrome.app"),
        ),
        (
            "Code Helper (Plugin)",
            "Code Helper",
            "Developer",
            Some("/Applications/Visual Studio Code.app"),
        ),
        ("rust-analyzer", "rust-analyzer", "Developer", None),
        ("node", "node", "Developer", None),
        ("launchd", "launchd", "System", None),
    ];

    let cached_process_info = (0..process_count)
        .map(|i| {
            let (name, exec_name, group_name, bundle_id) = names[i % names.len()];
            CachedProcessInfo {
                pid: 1000 + i as u32,
                name: name.to_string(),
                group_name: group_name.to_string(),
                memory_bytes: ((i % 64) as u64 + 1) * 16 * 1_048_576,
                virtual_memory_bytes: ((i % 64) as u64 + 2) * 32 * 1_048_576,
                cpu_pct: (i % 45) as f32 * 0.5,
                exec_name: exec_name.to_string(),
                exe_path: None,
                bundle_id: bundle_id.map(str::to_string),
                disk_read_bytes: (i as u64) * 1024,
                disk_write_bytes: (i as u64) * 512,
                net_rx_bytes_per_sec: (i as u64) * 256,
                net_tx_bytes_per_sec: (i as u64) * 128,
                energy_impact_score: Some((i % 100) as f32),
                start_time: 1_700_000_000 + i as u64,
            }
        })
        .collect();

    SystemState {
        total_memory_bytes: 32 * 1_073_741_824,
        free_memory_bytes: 12 * 1_073_741_824,
        used_memory_bytes: 20 * 1_073_741_824,
        free_percent: 37,
        swap_used_mb: 512,
        cpu_usage_percent: 24.5,
        net_rx_bytes_per_sec: 1_250_000,
        net_tx_bytes_per_sec: 480_000,
        net_capture_backend: "synthetic".to_string(),
        net_dpi_active: true,
        cached_process_info,
        ..Default::default()
    }
}

fn bench_watcher_and_hot_paths(c: &mut Criterion) {
    let synthetic_state = synthetic_system_state(250);

    c.bench_function("telemetry/build_snapshot_250_top_100_no_icons", |b| {
        b.iter(|| {
            let snap = telemetry::build_telemetry_snapshot_from_state(
                black_box(&synthetic_state),
                black_box(Some(100)),
                false,
            );
            black_box(snap)
        })
    });

    let identity_inputs = [
        (
            "Google Chrome Helper (Renderer)",
            "Google Chrome Helper",
            Some("/Applications/Google Chrome.app/Contents/Frameworks/Google Chrome Helper.app/Contents/MacOS/Google Chrome Helper"),
            Some("/applications/google chrome.app"),
            false,
        ),
        (
            "Code Helper (Plugin)",
            "Code Helper",
            Some("/Applications/Visual Studio Code.app/Contents/Frameworks/Code Helper.app/Contents/MacOS/Code Helper"),
            Some("/applications/visual studio code.app"),
            false,
        ),
        (
            "launchd",
            "launchd",
            Some("/sbin/launchd"),
            None,
            true,
        ),
        (
            "worker-pool-4",
            "worker",
            None,
            None,
            false,
        ),
    ];

    c.bench_function("process_identity/resolve_group_identity_x40", |b| {
        b.iter(|| {
            let mut acc = 0usize;
            for _ in 0..10 {
                for (name, exec, path, bundle, sys) in &identity_inputs {
                    let id = process_identity::resolve_group_identity(
                        black_box(name),
                        black_box(exec),
                        black_box(*path),
                        black_box(*bundle),
                        black_box(*sys),
                    );
                    acc ^= id.key.len();
                }
            }
            black_box(acc)
        })
    });

    let blocklist_names = [
        "launchd",
        "Google Chrome",
        "WindowServer",
        "node",
        "mds_stores",
        "rust-analyzer",
        "coreaudiod",
        "Slack",
    ];

    c.bench_function("killer/is_immutable_blocked_x80", |b| {
        b.iter(|| {
            let mut count = 0usize;
            for _ in 0..10 {
                for name in &blocklist_names {
                    if killer::is_immutable_blocked_process_name(black_box(name)) {
                        count += 1;
                    }
                }
            }
            black_box(count)
        })
    });

    let events: Vec<ProcessConnectionEvent> = (0..512)
        .map(|i| ProcessConnectionEvent {
            pid: 1000 + i,
            protocol: TransportProtocol::Tcp,
            direction: TrafficDirection::Outbound,
            src_ip: "10.0.0.2".to_string(),
            dst_ip: "93.184.216.34".to_string(),
            src_port: 50000 + i as u16,
            dst_port: 443,
            bytes: 1024,
        })
        .collect();
    let runtime: Vec<ProcessRuntime> = (0..250)
        .map(|i| ProcessRuntime {
            pid: 1000 + i,
            process_name: format!("process-{i}"),
            memory_bytes: 64 * 1_048_576,
        })
        .collect();

    // #144: one enabled ProcessCidr rule matched against 32 events.
    // Baseline parses the CIDR per (event x rule); the fix caches parses
    // in RulesState until the rule set is replaced.
    if rules_engine::upsert_rules_from_ai_json(
        r#"{"schema_version":1,"rules":[{"id":"bench-cidr","name":"bench","enabled":true,"kind":"process_cidr","destination_cidr":"93.184.216.0/24"}]}"#,
    )
    .is_err()
    {
        // Schema mismatch in a future refactor must not silently pass.
        panic!("bench cidr rule install failed");
    }

    c.bench_function("rules_engine/evaluate_events_cidr_rule_x512", |b| {
        b.iter(|| {
            let alerts = rules_engine::evaluate_events(black_box(&events), black_box(&runtime));
            black_box(alerts)
        })
    });

    c.bench_function("rules_engine/evaluate_events_no_rules", |b| {
        b.iter(|| {
            let alerts = rules_engine::evaluate_events(black_box(&events), black_box(&runtime));
            black_box(alerts)
        })
    });
}

criterion_group!(benches, bench_watcher_and_hot_paths);
criterion_main!(benches);
