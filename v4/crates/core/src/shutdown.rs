//! Process-wide cooperative shutdown signal for long-lived background loops.
//!
//! The desktop app sets the signal when Tauri reports `RunEvent::Exit` (see
//! the `run` handler in the desktop crate). Every detached loop (watcher,
//! automations, plugins, zombie killer, alert/metrics emitters) observes it
//! through [`sleep_interruptible`] / [`shutdown_requested`] and terminates
//! instead of sleeping through quit. Engines that kill processes or write
//! state run on [`spawn_worker`], so the exit handler can give a tick that is
//! already running a bounded chance to finish ([`wait_for_workers`]). The
//! CLI/TUI binaries never set the signal, so their loops behave as before.

use std::sync::{Condvar, Mutex, MutexGuard, PoisonError};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

/// How often [`wait_for_workers`] re-checks the running workers.
const JOIN_POLL: Duration = Duration::from_millis(5);

struct ShutdownSignal {
    requested: Mutex<bool>,
    changed: Condvar,
}

impl ShutdownSignal {
    const fn new() -> Self {
        Self {
            requested: Mutex::new(false),
            changed: Condvar::new(),
        }
    }

    fn lock(&self) -> MutexGuard<'_, bool> {
        self.requested
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    fn request(&self) {
        *self.lock() = true;
        self.changed.notify_all();
    }

    fn is_requested(&self) -> bool {
        *self.lock()
    }

    /// Wait on the condvar rather than polling: an idle loop costs no
    /// periodic wakeups, and a request wakes it immediately.
    fn sleep(&self, dur: Duration) -> bool {
        let (requested, _) = self
            .changed
            .wait_timeout_while(self.lock(), dur, |requested| !*requested)
            .unwrap_or_else(PoisonError::into_inner);
        *requested
    }
}

static SIGNAL: ShutdownSignal = ShutdownSignal::new();
static WORKERS: Mutex<Vec<JoinHandle<()>>> = Mutex::new(Vec::new());

/// Ask every background loop observing this signal to stop.
pub fn request_shutdown() {
    SIGNAL.request();
}

/// Whether shutdown has been requested.
pub fn shutdown_requested() -> bool {
    SIGNAL.is_requested()
}

/// Sleep for `dur`, waking early if shutdown was requested.
///
/// Returns `true` when shutdown was requested (the caller should stop its
/// loop) and `false` when the full duration elapsed.
pub fn sleep_interruptible(dur: Duration) -> bool {
    SIGNAL.sleep(dur)
}

/// Spawn a background loop whose current iteration must not be cut short by
/// process exit. The loop itself must stop on [`sleep_interruptible`].
pub fn spawn_worker(worker: impl FnOnce() + Send + 'static) {
    let handle = std::thread::spawn(worker);
    WORKERS
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .push(handle);
}

/// Wait up to `timeout` for every [`spawn_worker`] thread to end. Returns
/// `false` if some worker is still running, so a stuck tick can never keep
/// the app from quitting.
pub fn wait_for_workers(timeout: Duration) -> bool {
    let deadline = Instant::now() + timeout;
    loop {
        let finished = WORKERS
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .iter()
            .all(JoinHandle::is_finished);
        if finished {
            return true;
        }
        if Instant::now() >= deadline {
            return false;
        }
        std::thread::sleep(JOIN_POLL);
    }
}

// The process-wide signal is covered by `tests/shutdown.rs`, which runs in its
// own process: setting it here would stop the watcher other unit tests use.
#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    #[test]
    fn sleep_completes_when_not_requested() {
        let signal = ShutdownSignal::new();
        let start = Instant::now();
        assert!(!signal.sleep(Duration::from_millis(50)));
        assert!(start.elapsed() >= Duration::from_millis(50));
        assert!(!signal.is_requested());
    }

    #[test]
    fn sleep_returns_immediately_when_already_requested() {
        let signal = ShutdownSignal::new();
        signal.request();
        let start = Instant::now();
        assert!(signal.sleep(Duration::from_secs(30)));
        assert!(start.elapsed() < Duration::from_secs(5));
    }

    #[test]
    fn request_wakes_a_sleeping_loop() {
        let signal = Arc::new(ShutdownSignal::new());
        let worker_signal = Arc::clone(&signal);
        let start = Instant::now();
        let worker =
            std::thread::spawn(move || while !worker_signal.sleep(Duration::from_secs(30)) {});
        std::thread::sleep(Duration::from_millis(50));
        signal.request();
        worker.join().expect("worker must exit after shutdown");
        assert!(start.elapsed() < Duration::from_secs(5));
    }
}
