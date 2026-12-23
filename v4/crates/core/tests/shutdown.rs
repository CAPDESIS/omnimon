//! Exercises the process-wide shutdown signal. Kept as a single test in its
//! own binary because the signal cannot be reset once requested.

use core::shutdown::{
    request_shutdown, shutdown_requested, sleep_interruptible, spawn_worker, wait_for_workers,
};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc};
use std::time::{Duration, Instant};

#[test]
fn exit_waits_for_the_running_tick_but_never_hangs() {
    // A worker in the middle of its tick when shutdown is requested.
    let saved = Arc::new(AtomicBool::new(false));
    let worker_saved = Arc::clone(&saved);
    let (tick_started, wait_tick_started) = mpsc::channel();
    let (finish_tick, wait_finish_tick) = mpsc::channel::<()>();
    spawn_worker(move || loop {
        tick_started.send(()).expect("test is listening");
        wait_finish_tick.recv().expect("test lets the tick finish");
        worker_saved.store(true, Ordering::SeqCst);
        if sleep_interruptible(Duration::from_secs(300)) {
            break;
        }
    });
    wait_tick_started
        .recv_timeout(Duration::from_secs(10))
        .expect("tick starts");

    assert!(!shutdown_requested());
    request_shutdown();
    assert!(shutdown_requested());

    // The tick is still busy: the wait is bounded and reports it.
    let start = Instant::now();
    assert!(!wait_for_workers(Duration::from_millis(50)));
    assert!(start.elapsed() < Duration::from_secs(10));
    assert!(!saved.load(Ordering::SeqCst));

    // Once the tick ends, the loop observes the signal and the wait succeeds.
    finish_tick.send(()).expect("worker is alive");
    assert!(wait_for_workers(Duration::from_secs(10)));
    assert!(saved.load(Ordering::SeqCst));
}
