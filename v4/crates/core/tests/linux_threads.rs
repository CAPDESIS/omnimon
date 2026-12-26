//! On Linux every thread is a task under `/proc/<pid>/task`. None of them is a
//! process, so none may be listed or add its process memory again.
//!
//! One test on purpose: the listings before `start_watcher` must run while the
//! watcher cache of this test binary is still empty.
#![cfg(target_os = "linux")]

use std::collections::HashSet;
use std::sync::{Arc, Barrier};
use std::time::{Duration, Instant};

use core::{metrics, watcher};

const THREADS: usize = 24;
const BALLAST_BYTES: usize = 64 * 1024 * 1024;

fn own_thread_ids() -> HashSet<u32> {
    std::fs::read_dir("/proc/self/task")
        .expect("read /proc/self/task")
        .map(|entry| {
            let name = entry.expect("task entry").file_name();
            name.to_string_lossy().parse().expect("numeric tid")
        })
        .filter(|tid| *tid != std::process::id())
        .collect()
}

fn assert_only_the_process(listing: &str, pids: &[u32]) {
    let threads = own_thread_ids();
    assert!(threads.len() >= THREADS, "the test threads are not running");
    let listed_threads = pids.iter().filter(|pid| threads.contains(pid)).count();
    assert_eq!(listed_threads, 0, "{listing} lists threads as processes");
    assert!(
        pids.contains(&std::process::id()),
        "{listing} lost the process itself"
    );
}

#[test]
fn threads_are_not_listed_as_processes() {
    let ballast = vec![1u8; BALLAST_BYTES];
    let started = Arc::new(Barrier::new(THREADS + 1));
    let release = Arc::new(Barrier::new(THREADS + 1));
    let handles: Vec<_> = (0..THREADS)
        .map(|_| {
            let started = Arc::clone(&started);
            let release = Arc::clone(&release);
            std::thread::spawn(move || {
                started.wait();
                release.wait();
            })
        })
        .collect();
    started.wait();

    let top: Vec<u32> = metrics::top_processes_by_memory(usize::MAX)
        .iter()
        .map(|entry| entry.pid)
        .collect();
    assert_only_the_process("top_processes_by_memory", &top);

    let telemetry: Vec<u32> = metrics::snapshot_process_telemetry()
        .iter()
        .map(|entry| entry.pid)
        .collect();
    assert_only_the_process("snapshot_process_telemetry", &telemetry);
    // `kthreadd` is a kernel thread with its own `/proc` entry, as `ps` shows.
    if std::fs::read_to_string("/proc/2/comm").is_ok_and(|name| name.trim() == "kthreadd") {
        assert!(telemetry.contains(&2), "kernel threads must stay listed");
    }

    let group = metrics::aggregate_super_processes(None)
        .into_iter()
        .find(|group| group.pids.contains(&std::process::id()))
        .expect("group of this process");
    assert_only_the_process("aggregate_super_processes", &group.pids);
    let bytes = group.total_memory_bytes;
    assert!(
        bytes >= BALLAST_BYTES as u64 && bytes < 2 * BALLAST_BYTES as u64,
        "group memory is {bytes} bytes for a process holding {BALLAST_BYTES}"
    );

    watcher::start_watcher();
    let deadline = Instant::now() + Duration::from_secs(30);
    let mut state = watcher::get_cached_state();
    while state.cached_process_info.is_empty() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(100));
        state = watcher::get_cached_state();
    }
    let cached: Vec<u32> = state.cached_process_info.iter().map(|p| p.pid).collect();
    assert_only_the_process("the watcher cache", &cached);

    release.wait();
    for handle in handles {
        handle.join().expect("test thread");
    }
    std::hint::black_box(&ballast);
}
