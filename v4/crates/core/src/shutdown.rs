//! Process-wide cooperative shutdown signal for long-lived background loops.
//!
//! The desktop app sets this flag when Tauri reports [`tauri::RunEvent::Exit`]
//! (see the `run` handler in the desktop crate); every detached engine loop
//! (watcher, automations, plugins, zombie killer, alert/metrics emitters)
//! observes it through [`sleep_interruptible`] / [`shutdown_requested`] and
//! terminates instead of sleeping through quit. The flag is never set by the
//! CLI/TUI binaries, so their loops behave exactly as before.

use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

/// Upper bound of a single sleep slice. Short enough that a loop notices a
/// shutdown request promptly, long enough that slicing costs no measurable CPU.
const SLICE: Duration = Duration::from_millis(100);

static SHUTDOWN_REQUESTED: AtomicBool = AtomicBool::new(false);

/// Ask every background loop observing this signal to stop.
pub fn request_shutdown() {
    SHUTDOWN_REQUESTED.store(true, Ordering::SeqCst);
}

/// Whether shutdown has been requested.
pub fn shutdown_requested() -> bool {
    SHUTDOWN_REQUESTED.load(Ordering::SeqCst)
}

/// Sleep for `dur`, waking early if shutdown was requested.
///
/// Returns `true` when shutdown was requested (the caller should stop its
/// loop) and `false` when the full duration elapsed.
pub fn sleep_interruptible(dur: Duration) -> bool {
    sleep_interruptible_with(&SHUTDOWN_REQUESTED, dur)
}

/// [`sleep_interruptible`] against an explicit flag (used by tests so they do
/// not touch the process-wide signal).
pub fn sleep_interruptible_with(flag: &AtomicBool, dur: Duration) -> bool {
    let mut remaining = dur;
    loop {
        if flag.load(Ordering::SeqCst) {
            return true;
        }
        if remaining.is_zero() {
            return false;
        }
        let slice = remaining.min(SLICE);
        std::thread::sleep(slice);
        remaining -= slice;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Instant;

    #[test]
    fn sleep_completes_when_not_requested() {
        let flag = AtomicBool::new(false);
        let start = Instant::now();
        let interrupted = sleep_interruptible_with(&flag, Duration::from_millis(250));
        assert!(!interrupted);
        assert!(start.elapsed() >= Duration::from_millis(250));
    }

    #[test]
    fn sleep_returns_immediately_when_already_requested() {
        let flag = AtomicBool::new(true);
        let start = Instant::now();
        let interrupted = sleep_interruptible_with(&flag, Duration::from_secs(30));
        assert!(interrupted);
        assert!(start.elapsed() < Duration::from_secs(1));
    }

    #[test]
    fn sleep_wakes_promptly_when_requested_mid_sleep() {
        let flag = std::sync::Arc::new(AtomicBool::new(false));
        let setter_flag = flag.clone();
        let setter = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(120));
            setter_flag.store(true, Ordering::SeqCst);
        });
        let start = Instant::now();
        let interrupted = sleep_interruptible_with(&flag, Duration::from_secs(30));
        setter.join().expect("setter thread");
        assert!(interrupted);
        assert!(start.elapsed() < Duration::from_secs(2));
    }

    #[test]
    fn loop_exits_on_shutdown_request() {
        // The exact pattern every engine loop uses: sleep, break when the
        // sleep was interrupted by a shutdown request.
        let flag = std::sync::Arc::new(AtomicBool::new(false));
        let setter_flag = flag.clone();
        let setter = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(150));
            setter_flag.store(true, Ordering::SeqCst);
        });
        let worker_flag = flag.clone();
        let worker = std::thread::spawn(move || loop {
            if sleep_interruptible_with(&worker_flag, Duration::from_secs(30)) {
                break;
            }
        });
        setter.join().expect("setter thread");
        let start = Instant::now();
        worker
            .join()
            .expect("worker thread must exit after shutdown");
        assert!(start.elapsed() < Duration::from_secs(2));
    }

    #[test]
    fn global_flag_roundtrip() {
        // Only this test touches the process-wide flag; restore it so other
        // tests in the same process are unaffected.
        request_shutdown();
        assert!(shutdown_requested());
        SHUTDOWN_REQUESTED.store(false, Ordering::SeqCst);
        assert!(!shutdown_requested());
    }
}
