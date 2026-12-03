use core::killer;
use core::metrics;
use core::network::{ProcessConnectionEvent, TrafficDirection, TransportProtocol};
use core::process_identity;
use core::rules_engine::{self, ProcessRuntime};
use core::telemetry;
use core::watcher;
use criterion::{black_box, criterion_group, criterion_main, Criterion};

fn bench_watcher_and_hot_paths(c: &mut Criterion) {
    watcher::start_watcher();
    std::thread::sleep(std::time::Duration::from_millis(2200));

    c.bench_function("watcher/get_cached_state", |b| {
        b.iter(|| {
            let state = watcher::get_cached_state();
            black_box(state)
        })
    });

    c.bench_function("watcher/get_system_health_summary", |b| {
        b.iter(|| {
            let summary = watcher::get_system_health_summary();
            black_box(summary)
        })
    });

    c.bench_function("telemetry/telemetry_snapshot_100", |b| {
        b.iter(|| {
            let snap = telemetry::telemetry_snapshot(black_box(Some(100)));
            black_box(snap)
        })
    });

    c.bench_function("metrics/free_system_memory", |b| {
        b.iter(|| {
            let mem = metrics::free_system_memory();
            black_box(mem)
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

    let events: Vec<ProcessConnectionEvent> = (0..32)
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

    c.bench_function("rules_engine/evaluate_events_no_rules", |b| {
        b.iter(|| {
            let alerts = rules_engine::evaluate_events(black_box(&events), black_box(&runtime));
            black_box(alerts)
        })
    });
}

criterion_group!(benches, bench_watcher_and_hot_paths);
criterion_main!(benches);
