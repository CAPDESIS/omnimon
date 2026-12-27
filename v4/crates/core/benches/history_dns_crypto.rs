//! Deterministic history, DNS-filter, crypto, audit, and AI prompt benchmarks
//! for issue #161 (`p50`/`p95`/`p99`/`max` harness).
//!
//! Complements `watcher_cache` and `ipc_hotpaths` with the remaining pure
//! in-memory operations requested by #161. Cases that require live OS tools,
//! public DNS resolution threads, a Lua plugin runtime, or cloud HTTP calls
//! remain intentionally excluded.
//!
//! Each case prints one `[history_dns_crypto]` line with locally measured
//! percentiles (200 timed iterations after a short warmup). These numbers are
//! a local estimation aid, not a CI gate.

use core::ai::{build_chat_system_prompt_with_privacy, redact_context_json};
use core::audit::{audit_processes_against_cves, CveEntry, LocalCveDatabase, ProcessVersionInfo};
use core::crypto::{
    decrypt_json, encrypt_json, generate_ed25519_keypair, sha256_hex, sign_release, verify_release,
};
use core::network_analysis::{
    enqueue_dns_resolution, ConnectionState, NetworkConnection, NetworkSnapshot,
    ProcessNetworkSummary, Protocol, SnapshotHistory,
};
use core::watcher::{CachedProcessInfo, SystemState};
use criterion::{black_box, criterion_group, criterion_main, Criterion};
use serde::{Deserialize, Serialize};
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
        "[history_dns_crypto] {name}: n={} p50={:.1}us p95={:.1}us p99={:.1}us max={:.1}us",
        samples.len(),
        percentile(&samples, 50.0),
        percentile(&samples, 95.0),
        percentile(&samples, 99.0),
        samples.last().copied().unwrap_or(0.0),
    );
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct SyntheticJsonBlob {
    id: String,
    labels: Vec<String>,
    padding: String,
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
            exe_path: Some(format!(
                "/Applications/{}.app/Contents/MacOS/bin",
                names[i % names.len()]
            )),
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
        total_memory_bytes: 32 * 1_073_741_824,
        used_memory_bytes: 18 * 1_073_741_824,
        cached_process_info,
        ..Default::default()
    }
}

fn synthetic_history_cap60() -> SnapshotHistory {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let mut history = SnapshotHistory::new(60);
    for step in 0..60_u64 {
        let snapshot = NetworkSnapshot {
            timestamp: now.saturating_sub(59 - step),
            connections: (0..4)
                .map(|i| NetworkConnection {
                    pid: 1000 + i,
                    process_name: format!("process-{i}"),
                    protocol: Protocol::TCP,
                    local_addr: IpAddr::V4(Ipv4Addr::new(10, 0, 0, 2)),
                    local_port: 50000 + i as u16,
                    remote_addr: IpAddr::V4(Ipv4Addr::new(192, 168, 1, (i % 250) as u8 + 1)),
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
                    top_remote: Some("192.168.1.1:443".to_string()),
                    protocols: vec![Protocol::TCP],
                })
                .collect(),
            ..Default::default()
        };
        history.push(snapshot);
    }
    history
}

fn synthetic_private_connections(count: usize) -> Vec<NetworkConnection> {
    (0..count)
        .map(|i| NetworkConnection {
            pid: 2000 + i as u32,
            process_name: format!("worker-{}", i % 16),
            protocol: Protocol::TCP,
            local_addr: IpAddr::V4(Ipv4Addr::new(127, 0, 0, 1)),
            local_port: 40000 + (i % 2000) as u16,
            remote_addr: IpAddr::V4(Ipv4Addr::new(
                10,
                ((i / 250) % 255) as u8,
                ((i / 10) % 255) as u8,
                (i % 250) as u8 + 1,
            )),
            remote_port: 443,
            remote_hostname: None,
            state: ConnectionState::Established,
            bytes_sent: 1024,
            bytes_received: 2048,
            bytes_per_sec_up: 64.0,
            bytes_per_sec_down: 128.0,
            established_at: 1_700_000_000,
            country: None,
            is_encrypted: None,
        })
        .collect()
}

fn synthetic_cve_fixture() -> (Vec<ProcessVersionInfo>, LocalCveDatabase) {
    let products = ["openssl", "curl", "zlib", "nginx", "node"];
    let processes = (0..300)
        .map(|i| {
            let product = products[i % products.len()];
            ProcessVersionInfo {
                pid: 3000 + i as u32,
                process_name: format!("{product}-proc-{i}"),
                product: product.to_string(),
                version: format!("{}.{}.{}", 1 + (i % 3), i % 10, i % 15),
            }
        })
        .collect();
    let entries = (0..50)
        .map(|i| {
            let product = products[i % products.len()];
            CveEntry {
                cve_id: format!("CVE-2026-{i:04}"),
                product: product.to_string(),
                affected_version_reqs: vec![
                    format!("<{}.{}.0", 1 + (i % 3), (i % 8) + 1),
                    format!(">=0.1.0, <1.{}.0", (i % 9) + 1),
                ],
                severity: Some("high".to_string()),
                summary: Some(format!("Synthetic advisory {i} for {product}")),
            }
        })
        .collect();
    (
        processes,
        LocalCveDatabase {
            schema_version: 1,
            entries,
        },
    )
}

fn synthetic_context_json_16kb() -> String {
    let rows: Vec<serde_json::Value> = (0..80)
        .map(|i| {
            serde_json::json!({
                "pid": 4000 + i,
                "process": format!("browser-tab-worker-{i}"),
                "executable": format!("/Applications/Example{i}.app/Contents/MacOS/Example"),
                "url": format!("https://example-{i}.invalid/dashboard?token=abc{i}"),
                "title": format!("Project Status Page {i}"),
                "destination": format!("203.0.113.{}", (i % 250) + 1),
            })
        })
        .collect();
    serde_json::to_string(&serde_json::json!({ "items": rows })).expect("encode context json")
}

fn bench_history_dns_crypto(c: &mut Criterion) {
    // history/last_n_seconds_60_cap60: full 60-slot ring scan & clone.
    {
        let history = Arc::new(synthetic_history_cap60());
        let report = Arc::new(Once::new());
        c.bench_function("history/last_n_seconds_60_cap60", |b| {
            let history = Arc::clone(&history);
            let report = Arc::clone(&report);
            b.iter(|| {
                report.call_once(|| {
                    report_percentiles("history/last_n_seconds_60_cap60", || {
                        let out = history.last_n_seconds(black_box(60));
                        black_box(out.len());
                    });
                });
                let out = history.last_n_seconds(black_box(60));
                black_box(out.len())
            });
        });
    }

    // dns/enqueue_private_ips_256: RFC1918 filter + evict_expired path (no threads spawned).
    {
        let conns = Arc::new(synthetic_private_connections(256));
        let report = Arc::new(Once::new());
        c.bench_function("dns/enqueue_private_ips_256", |b| {
            let conns = Arc::clone(&conns);
            let report = Arc::clone(&report);
            b.iter(|| {
                report.call_once(|| {
                    report_percentiles("dns/enqueue_private_ips_256", || {
                        enqueue_dns_resolution(black_box(&*conns));
                    });
                });
                enqueue_dns_resolution(black_box(&*conns))
            });
        });
    }

    // crypto/encrypt_decrypt_json_4kb: AES-256-GCM round-trip for ~4 KB payload.
    {
        let key = [42_u8; 32];
        let blob = Arc::new(SyntheticJsonBlob {
            id: "bench-blob-4kb".to_string(),
            labels: (0..16).map(|i| format!("label-{i}")).collect(),
            padding: "x".repeat(3800),
        });
        let report = Arc::new(Once::new());
        c.bench_function("crypto/encrypt_decrypt_json_4kb", |b| {
            let blob = Arc::clone(&blob);
            let report = Arc::clone(&report);
            b.iter(|| {
                report.call_once(|| {
                    report_percentiles("crypto/encrypt_decrypt_json_4kb", || {
                        let enc =
                            encrypt_json(black_box(&key), black_box(&*blob)).expect("encrypt");
                        let dec: SyntheticJsonBlob =
                            decrypt_json(black_box(&key), black_box(&enc)).expect("decrypt");
                        black_box(dec.padding.len());
                    });
                });
                let enc = encrypt_json(black_box(&key), black_box(&*blob)).expect("encrypt");
                let dec: SyntheticJsonBlob =
                    decrypt_json(black_box(&key), black_box(&enc)).expect("decrypt");
                black_box(dec.padding.len())
            });
        });
    }

    // crypto/sha256_hex_1mb: hashing cost for a 1 MB buffer in RAM.
    {
        let buf = Arc::new(vec![0x5a_u8; 1_048_576]);
        let report = Arc::new(Once::new());
        c.bench_function("crypto/sha256_hex_1mb", |b| {
            let buf = Arc::clone(&buf);
            let report = Arc::clone(&report);
            b.iter(|| {
                report.call_once(|| {
                    report_percentiles("crypto/sha256_hex_1mb", || {
                        black_box(sha256_hex(black_box(&*buf)));
                    });
                });
                black_box(sha256_hex(black_box(&*buf)))
            });
        });
    }

    // crypto/sign_verify_release_1mb: Ed25519 sign + verify over 1 MB in RAM.
    {
        let (signing_key, verifying_key) = generate_ed25519_keypair();
        let buf = Arc::new(vec![0xa5_u8; 1_048_576]);
        let report = Arc::new(Once::new());
        c.bench_function("crypto/sign_verify_release_1mb", |b| {
            let buf = Arc::clone(&buf);
            let report = Arc::clone(&report);
            b.iter(|| {
                report.call_once(|| {
                    report_percentiles("crypto/sign_verify_release_1mb", || {
                        let sig = sign_release(black_box(&signing_key), black_box(&*buf), "6.8.2");
                        verify_release(
                            black_box(&*buf),
                            black_box(&sig),
                            black_box(&verifying_key),
                        )
                        .expect("verify release");
                    });
                });
                let sig = sign_release(black_box(&signing_key), black_box(&*buf), "6.8.2");
                verify_release(black_box(&*buf), black_box(&sig), black_box(&verifying_key))
                    .expect("verify release")
            });
        });
    }

    // audit/audit_processes_300x50: 300 processes against 50 CVE entries (cached VersionReq).
    {
        let (processes, db) = synthetic_cve_fixture();
        let processes = Arc::new(processes);
        let db = Arc::new(db);
        let report = Arc::new(Once::new());
        c.bench_function("audit/audit_processes_300x50", |b| {
            let processes = Arc::clone(&processes);
            let db = Arc::clone(&db);
            let report = Arc::clone(&report);
            b.iter(|| {
                report.call_once(|| {
                    report_percentiles("audit/audit_processes_300x50", || {
                        let matches =
                            audit_processes_against_cves(black_box(&*processes), black_box(&*db));
                        black_box(matches.len());
                    });
                });
                let matches = audit_processes_against_cves(black_box(&*processes), black_box(&*db));
                black_box(matches.len())
            });
        });
    }

    // ai/build_chat_system_prompt_250: prompt assembly + top-N sort + privacy redaction.
    {
        let state = Arc::new(synthetic_system_state(250));
        let report = Arc::new(Once::new());
        c.bench_function("ai/build_chat_system_prompt_250", |b| {
            let state = Arc::clone(&state);
            let report = Arc::clone(&report);
            b.iter(|| {
                report.call_once(|| {
                    report_percentiles("ai/build_chat_system_prompt_250", || {
                        let prompt =
                            build_chat_system_prompt_with_privacy(black_box(&*state), true);
                        black_box(prompt.len());
                    });
                });
                let prompt = build_chat_system_prompt_with_privacy(black_box(&*state), true);
                black_box(prompt.len())
            });
        });
    }

    // ai/redact_context_json_16kb: structured JSON tokenization under privacy mode.
    {
        let payload = Arc::new(synthetic_context_json_16kb());
        let report = Arc::new(Once::new());
        c.bench_function("ai/redact_context_json_16kb", |b| {
            let payload = Arc::clone(&payload);
            let report = Arc::clone(&report);
            b.iter(|| {
                report.call_once(|| {
                    report_percentiles("ai/redact_context_json_16kb", || {
                        let out = redact_context_json(black_box(&*payload), true);
                        black_box(out.len());
                    });
                });
                let out = redact_context_json(black_box(&*payload), true);
                black_box(out.len())
            });
        });
    }
}

criterion_group!(benches, bench_history_dns_crypto);
criterion_main!(benches);
