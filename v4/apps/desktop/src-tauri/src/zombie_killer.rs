//! Stateful engine around `macmon_core::zombie_killer`. Tracks how long
//! each candidate has been "hot", promotes to confirmed only after
//! `sustained_secs`, and exposes IPC commands for the UI.

use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock, RwLock};
use std::time::Duration;

use tauri::{AppHandle, Emitter};
use tauri_plugin_store::StoreExt;

use crate::{read_ui_locale, UiLocale};

use macmon_core::notification_target::NotificationTarget;
use macmon_core::zombie_killer::{self, ZombieCandidate, ZombieKillerConfig};

const STORE_FILE: &str = "zombie_killer.json";
const CONFIG_KEY: &str = "config";
const TICK_INTERVAL_SECS: u64 = 10;
const EVENT_ZOMBIES_UPDATED: &str = "zombie-killer-update";
/// Upper bound on notifications emitted in a single tick. Protects against
/// UI spam if many processes cross the threshold at once.
const MAX_NOTIFICATIONS_PER_TICK: usize = 5;
// Compile-time invariants for the throttle. Prevents a regression that would
// either silently disable notifications (0) or flood the user (very large).
const _: () = assert!(MAX_NOTIFICATIONS_PER_TICK > 0);
const _: () = assert!(MAX_NOTIFICATIONS_PER_TICK <= 10);

static CONFIG: OnceLock<Arc<RwLock<ZombieKillerConfig>>> = OnceLock::new();
static CURRENT_ZOMBIES: OnceLock<Arc<RwLock<Vec<ZombieCandidate>>>> = OnceLock::new();
/// `(pid, start_time)` pairs killed by user IPC (`kill_zombie`/`kill_all_zombies`)
/// since the last tick snapshot finished promotion. Always locked *after*
/// `CURRENT_ZOMBIES` so lock ordering stays fixed.
static RECENTLY_KILLED: OnceLock<Mutex<HashSet<ProcessKey>>> = OnceLock::new();
static CONFIG_LOADED: OnceLock<Arc<RwLock<bool>>> = OnceLock::new();
/// Reentry guard: calling `start_engine` twice (e.g. on setup re-run) is a no-op.
static ENGINE_STARTED: AtomicBool = AtomicBool::new(false);

/// Key for per-process tracking that survives PID reuse. Pairs the PID with
/// the process's start_time — a recycled PID belonging to a different process
/// has a different start_time, so it gets a fresh entry instead of inheriting
/// the dead process's "first seen" timestamp.
type ProcessKey = (u32, u64);

fn config_handle() -> Arc<RwLock<ZombieKillerConfig>> {
    CONFIG
        .get_or_init(|| Arc::new(RwLock::new(ZombieKillerConfig::default())))
        .clone()
}

fn zombies_handle() -> Arc<RwLock<Vec<ZombieCandidate>>> {
    CURRENT_ZOMBIES
        .get_or_init(|| Arc::new(RwLock::new(Vec::new())))
        .clone()
}

fn recently_killed_handle() -> &'static Mutex<HashSet<ProcessKey>> {
    RECENTLY_KILLED.get_or_init(|| Mutex::new(HashSet::new()))
}

fn record_killed_and_retain(
    zombies_lock: &RwLock<Vec<ZombieCandidate>>,
    killed_lock: &Mutex<HashSet<ProcessKey>>,
    killed_keys: &HashSet<ProcessKey>,
) {
    if killed_keys.is_empty() {
        return;
    }
    let mut zombies = write_lock_or_recover(zombies_lock);
    let mut recently_killed = killed_lock.lock().unwrap_or_else(|e| {
        killed_lock.clear_poison();
        e.into_inner()
    });
    recently_killed.extend(killed_keys.iter().copied());
    zombies.retain(|z| !killed_keys.contains(&(z.pid, z.start_time)));
}

/// Replace the published zombie list with `confirmed`, excluding any process
/// killed during this tick (either by auto-kill or by a concurrent user kill).
/// Prunes `recently_killed` to keys present in the raw `confirmed` snapshot so
/// the set cannot grow unbounded across ticks.
fn apply_confirmed_zombies(
    zombies_lock: &RwLock<Vec<ZombieCandidate>>,
    killed_lock: &Mutex<HashSet<ProcessKey>>,
    confirmed: Vec<ZombieCandidate>,
    auto_killed: &HashSet<ProcessKey>,
) -> Vec<ZombieCandidate> {
    let mut zombies = write_lock_or_recover(zombies_lock);
    let mut recently_killed = killed_lock.lock().unwrap_or_else(|e| {
        killed_lock.clear_poison();
        e.into_inner()
    });
    let raw_keys: HashSet<ProcessKey> = confirmed.iter().map(|z| (z.pid, z.start_time)).collect();
    let visible: Vec<ZombieCandidate> = confirmed
        .into_iter()
        .filter(|z| {
            let key = (z.pid, z.start_time);
            !auto_killed.contains(&key) && !recently_killed.contains(&key)
        })
        .collect();
    recently_killed.retain(|key| raw_keys.contains(key) && !auto_killed.contains(key));
    *zombies = visible.clone();
    visible
}

fn write_lock_or_recover<T>(lock: &RwLock<T>) -> std::sync::RwLockWriteGuard<'_, T> {
    lock.write().unwrap_or_else(|e| {
        tracing::warn!("[zombie_killer] RwLock poisoned (write), recovering: {e}");
        lock.clear_poison();
        e.into_inner()
    })
}

fn read_lock_or_recover<T>(lock: &RwLock<T>) -> std::sync::RwLockReadGuard<'_, T> {
    lock.read().unwrap_or_else(|e| {
        tracing::warn!("[zombie_killer] RwLock poisoned (read), recovering: {e}");
        lock.clear_poison();
        e.into_inner()
    })
}

fn load_config_once(app: &AppHandle) {
    let flag = CONFIG_LOADED.get_or_init(|| Arc::new(RwLock::new(false)));
    let mut loaded = write_lock_or_recover(flag);
    if *loaded {
        return;
    }
    match app.store(STORE_FILE) {
        Ok(store) => {
            if let Some(value) = store.get(CONFIG_KEY) {
                match serde_json::from_value::<ZombieKillerConfig>(value) {
                    Ok(parsed) => {
                        let sanitized = zombie_killer::sanitize_config(parsed);
                        *write_lock_or_recover(&config_handle()) = sanitized;
                    }
                    Err(e) => tracing::error!("[zombie_killer] stored config parse failed: {e}"),
                }
            }
        }
        Err(e) => tracing::error!("[zombie_killer] store open failed on load: {e}"),
    }
    *loaded = true;
}

fn save_config(app: &AppHandle, config: &ZombieKillerConfig) -> Result<(), String> {
    let store = app.store(STORE_FILE).map_err(|e| {
        tracing::error!("[zombie_killer] store open failed on save: {e}");
        format!("failed to open zombie killer store: {e}")
    })?;
    let value = serde_json::to_value(config).map_err(|e| {
        tracing::error!("[zombie_killer] serialize config failed: {e}");
        format!("failed to serialize zombie killer config: {e}")
    })?;
    store.set(CONFIG_KEY, value);
    store.save().map_err(|e| {
        tracing::error!("[zombie_killer] store save failed: {e}");
        format!("failed to save zombie killer store: {e}")
    })
}

fn set_config_with_persist<F>(
    config_lock: &RwLock<ZombieKillerConfig>,
    config: ZombieKillerConfig,
    persist: F,
) -> Result<(), String>
where
    F: FnOnce(&ZombieKillerConfig) -> Result<(), String>,
{
    let sanitized = zombie_killer::sanitize_config(config);
    // Persist before updating in-memory state so a failed write never leaves
    // runtime config silently diverged from disk (#165).
    persist(&sanitized)?;
    *write_lock_or_recover(config_lock) = sanitized;
    Ok(())
}

fn notification_title(locale: UiLocale, killed: bool) -> &'static str {
    match (locale, killed) {
        (UiLocale::Es, true) => "Zombie eliminado",
        (UiLocale::Es, false) => "Zombie detectado",
        (UiLocale::En, true) => "Zombie killed",
        (UiLocale::En, false) => "Zombie detected",
    }
}

fn notification_body(locale: UiLocale, killed: bool, name: &str, pid: u32) -> String {
    match (locale, killed) {
        (UiLocale::Es, true) => format!("Se terminó {} (PID {}).", name, pid),
        (UiLocale::Es, false) => {
            format!(
                "{} (PID {}) lleva mucho tiempo consumiendo recursos.",
                name, pid
            )
        }
        (UiLocale::En, true) => format!("Killed {} (PID {}).", name, pid),
        (UiLocale::En, false) => {
            format!(
                "{} (PID {}) has been consuming resources for a long time.",
                name, pid
            )
        }
    }
}

#[tauri::command]
#[tracing::instrument(skip_all)]
pub fn get_zombie_killer_config(app: AppHandle) -> ZombieKillerConfig {
    load_config_once(&app);
    read_lock_or_recover(&config_handle()).clone()
}

#[tauri::command]
#[tracing::instrument(skip_all)]
pub fn set_zombie_killer_config(app: AppHandle, config: ZombieKillerConfig) -> Result<(), String> {
    macmon_core::rate_limit::check_rate_limit(
        "set_zombie_killer_config",
        &macmon_core::rate_limit::profiles::CONFIG,
    )?;
    load_config_once(&app);
    let config_arc = config_handle();
    set_config_with_persist(&config_arc, config, |sanitized| {
        save_config(&app, sanitized)
    })
}

#[tauri::command]
#[tracing::instrument(skip_all)]
pub fn list_zombie_candidates() -> Vec<ZombieCandidate> {
    read_lock_or_recover(&zombies_handle()).clone()
}

#[tauri::command]
#[tracing::instrument(skip_all)]
pub fn kill_zombie(pid: u32, start_time: u64) -> Result<macmon_core::killer::KillResult, String> {
    macmon_core::rate_limit::check_rate_limit(
        "kill_zombie",
        &macmon_core::rate_limit::profiles::KILL,
    )?;
    if start_time == 0 {
        return Err("kill_zombie requires start_time so a recycled PID is not killed".to_string());
    }
    let config_arc = config_handle();
    let never_kill = read_lock_or_recover(&config_arc).never_kill.clone();
    drop(config_arc);
    let candidate = {
        let zombies_arc = zombies_handle();
        let zombies = read_lock_or_recover(&zombies_arc);
        zombies
            .iter()
            .find(|z| z.pid == pid && z.start_time == start_time)
            .cloned()
    };
    let expected = macmon_core::killer::KillIdentity {
        pid,
        start_time: Some(start_time),
        name: candidate.as_ref().map(|z| z.name.clone()),
        exe_path: candidate.and_then(|z| z.exe_path.map(std::path::PathBuf::from)),
    };
    let result = macmon_core::killer::kill_process_identified(expected, &never_kill)
        .map_err(|e| e.to_string())?;
    let zombies_arc = zombies_handle();
    let killed_keys: HashSet<ProcessKey> = [(pid, start_time)].into_iter().collect();
    record_killed_and_retain(&zombies_arc, recently_killed_handle(), &killed_keys);
    Ok(result)
}

/// One confirmed kill target from the frontend's kill-all dialog snapshot
/// (#297): the dialog lists a specific set of zombies, and the command must
/// act only on that set even if the candidate list refreshes meanwhile.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct KillAllTarget {
    pub pid: u32,
    pub start_time: u64,
}

/// Select the store entries whose `(pid, start_time)` the user confirmed.
/// Matching the pair (not the pid alone) keeps a recycled pid with a
/// different start time out of the confirmed set.
fn select_confirmed_zombies<'a>(
    zombies: &'a [ZombieCandidate],
    targets: &[KillAllTarget],
) -> Vec<&'a ZombieCandidate> {
    let confirmed: HashSet<(u32, u64)> = targets.iter().map(|t| (t.pid, t.start_time)).collect();
    zombies
        .iter()
        .filter(|z| confirmed.contains(&(z.pid, z.start_time)))
        .collect()
}

#[tauri::command]
#[tracing::instrument(skip_all)]
pub fn kill_all_zombies(
    targets: Vec<KillAllTarget>,
) -> Result<Vec<macmon_core::killer::KillResult>, String> {
    macmon_core::rate_limit::check_rate_limit(
        "kill_all_zombies",
        &macmon_core::rate_limit::profiles::KILL,
    )?;
    let (zombies, never_kill) = {
        let zombies_arc = zombies_handle();
        let config_arc = config_handle();
        let z = read_lock_or_recover(&zombies_arc).clone();
        let nk = read_lock_or_recover(&config_arc).never_kill.clone();
        (z, nk)
    };
    let selected = select_confirmed_zombies(&zombies, &targets);
    let mut results = Vec::with_capacity(selected.len());
    let mut killed_keys: HashSet<ProcessKey> = HashSet::new();
    for z in selected {
        match identified_kill_for_zombie(z, &never_kill) {
            Ok(r) => {
                killed_keys.insert((z.pid, z.start_time));
                results.push(r);
            }
            Err(e) => tracing::error!("[zombie_killer] kill_all: pid {} failed: {}", z.pid, e),
        }
    }
    if !killed_keys.is_empty() {
        let zombies_arc = zombies_handle();
        record_killed_and_retain(&zombies_arc, recently_killed_handle(), &killed_keys);
    }
    Ok(results)
}

fn identified_kill_for_zombie(
    z: &ZombieCandidate,
    never_kill: &[String],
) -> Result<macmon_core::killer::KillResult, String> {
    if z.start_time == 0 {
        return Err("kill_zombie requires start_time so a recycled PID is not killed".to_string());
    }
    let expected = macmon_core::killer::KillIdentity {
        pid: z.pid,
        start_time: Some(z.start_time),
        name: Some(z.name.clone()),
        exe_path: z.exe_path.as_ref().map(std::path::PathBuf::from),
    };
    macmon_core::killer::kill_process_identified(expected, never_kill).map_err(|e| e.to_string())
}

/// Start the background engine. The thread ticks every [`TICK_INTERVAL_SECS`],
/// tracks how long each candidate has been continuously flagged (keyed by
/// `(pid, start_time)` so PID reuse never inherits a dead process's clock),
/// and promotes a process to a confirmed zombie once it has been hot
/// continuously for `config.sustained_secs`. Auto-kill fires only if
/// `config.auto_kill` is true.
///
/// Calling this more than once is a no-op.
pub fn start_engine(app: AppHandle) {
    if ENGINE_STARTED.swap(true, Ordering::SeqCst) {
        return;
    }

    let _ = get_zombie_killer_config(app.clone());

    macmon_core::shutdown::spawn_worker(move || {
        // `first_seen[(pid, start_time)]` = unix seconds when the process first
        // crossed the thresholds. The value is tiny (u64) so we clone freely.
        let mut first_seen: HashMap<ProcessKey, u64> = HashMap::new();
        // Confirmed PIDs already notified. Pruned each tick to match `first_seen`
        // so it cannot grow unbounded.
        let mut notified: HashSet<ProcessKey> = HashSet::new();

        loop {
            if macmon_core::shutdown::sleep_interruptible(Duration::from_secs(TICK_INTERVAL_SECS)) {
                break;
            }

            // Run the tick body under catch_unwind. If rules evaluation, a kill,
            // or a store write panics, we log and skip this cycle instead of
            // dying silently like the pre-fix version would have done.
            let tick = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                run_tick(&app, &mut first_seen, &mut notified);
            }));
            if tick.is_err() {
                tracing::error!("[zombie_killer] panic in engine tick; skipping this cycle");
            }
        }
    });
}

fn run_tick(
    app: &AppHandle,
    first_seen: &mut HashMap<ProcessKey, u64>,
    notified: &mut HashSet<ProcessKey>,
) {
    let config_arc = config_handle();
    let config = read_lock_or_recover(&config_arc).clone();
    drop(config_arc);

    if !config.enabled {
        first_seen.clear();
        notified.clear();
        let zombies_arc = zombies_handle();
        let mut zombies = write_lock_or_recover(&zombies_arc);
        if !zombies.is_empty() {
            zombies.clear();
            if let Err(e) = app.emit(EVENT_ZOMBIES_UPDATED, Vec::<ZombieCandidate>::new()) {
                tracing::warn!("[zombie_killer] emit clear failed: {e}");
            }
        }
        return;
    }

    let now = zombie_killer::now_unix_secs();
    let confirmed = macmon_core::watcher::with_cached_state(|state| {
        promote_confirmed_zombies(
            &state.cached_process_info,
            &config,
            now,
            first_seen,
            notified,
        )
    });

    let mut notifications_sent = 0usize;
    let mut auto_killed: HashSet<ProcessKey> = HashSet::new();
    for z in &confirmed {
        let key: ProcessKey = (z.pid, z.start_time);
        if notified.contains(&key) {
            continue;
        }

        let is_kill = config.auto_kill;
        if is_kill {
            if let Err(e) = identified_kill_for_zombie(z, &config.never_kill) {
                tracing::error!("[zombie_killer] auto-kill failed for {}: {}", z.pid, e);
                // Leave it un-notified so we try again next tick.
                continue;
            }
            auto_killed.insert(key);
        }

        if notifications_sent < MAX_NOTIFICATIONS_PER_TICK
            && crate::os_notification_allowed(crate::read_notification_level(app), is_kill)
        {
            let locale = read_ui_locale(app);
            crate::show_os_notification(
                app,
                notification_title(locale, is_kill),
                &notification_body(locale, is_kill, &z.name, z.pid),
                &NotificationTarget::ZombieKiller,
            );
            notifications_sent += 1;
        }
        notified.insert(key);
    }

    let zombies_arc = zombies_handle();
    let visible = apply_confirmed_zombies(
        &zombies_arc,
        recently_killed_handle(),
        confirmed,
        &auto_killed,
    );
    if let Err(e) = app.emit(EVENT_ZOMBIES_UPDATED, &visible) {
        tracing::warn!("[zombie_killer] emit update failed: {e}");
    }
}

/// Pure promotion logic: track first-seen timestamps and return candidates that
/// have been hot for at least `config.sustained_secs`.
fn promote_confirmed_zombies(
    processes: &[macmon_core::watcher::CachedProcessInfo],
    config: &ZombieKillerConfig,
    now: u64,
    first_seen: &mut HashMap<ProcessKey, u64>,
    notified: &mut HashSet<ProcessKey>,
) -> Vec<ZombieCandidate> {
    let candidates = zombie_killer::identify_candidates(processes, config, now);

    let mut next_seen: HashMap<ProcessKey, u64> = HashMap::with_capacity(candidates.len());
    let mut confirmed: Vec<ZombieCandidate> = Vec::new();

    for cand in candidates {
        let key: ProcessKey = (cand.pid, cand.start_time);
        let start = *first_seen.get(&key).unwrap_or(&now);
        next_seen.insert(key, start);
        if now.saturating_sub(start) >= config.sustained_secs {
            confirmed.push(cand);
        }
    }
    *first_seen = next_seen;
    notified.retain(|key| first_seen.contains_key(key));
    confirmed
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn notification_title_switches_by_locale() {
        assert_eq!(notification_title(UiLocale::Es, true), "Zombie eliminado");
        assert_eq!(notification_title(UiLocale::En, true), "Zombie killed");
        assert_eq!(notification_title(UiLocale::Es, false), "Zombie detectado");
        assert_eq!(notification_title(UiLocale::En, false), "Zombie detected");
    }

    #[test]
    fn notification_body_mentions_name_and_pid() {
        let body = notification_body(UiLocale::Es, true, "Chrome", 1234);
        assert!(body.contains("Chrome"));
        assert!(body.contains("1234"));
    }

    #[test]
    fn config_handle_is_shared() {
        let a = config_handle();
        let b = config_handle();
        assert!(Arc::ptr_eq(&a, &b));
    }

    #[test]
    fn zombies_handle_is_shared() {
        let a = zombies_handle();
        let b = zombies_handle();
        assert!(Arc::ptr_eq(&a, &b));
    }

    #[test]
    fn write_lock_recovers_from_poison() {
        let lock = RwLock::new(7u32);
        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _guard = lock.write().unwrap();
            panic!("poison");
        }));
        let guard = write_lock_or_recover(&lock);
        assert_eq!(*guard, 7);
    }

    #[test]
    fn engine_started_guard_is_set_after_swap() {
        // Reset so this test is independent of others.
        ENGINE_STARTED.store(false, Ordering::SeqCst);
        assert!(!ENGINE_STARTED.swap(true, Ordering::SeqCst));
        // Second swap returns true = already started = no-op guard fires.
        assert!(ENGINE_STARTED.swap(true, Ordering::SeqCst));
        ENGINE_STARTED.store(false, Ordering::SeqCst);
    }

    #[test]
    fn process_key_differs_when_start_time_differs() {
        // Simulates PID reuse: same PID, different process (different start_time).
        let a: ProcessKey = (100, 1_700_000_000);
        let b: ProcessKey = (100, 1_700_000_500);
        assert_ne!(a, b);
    }

    #[test]
    fn notification_body_covers_all_locale_branches() {
        for locale in [UiLocale::En, UiLocale::Es] {
            for killed in [true, false] {
                let body = notification_body(locale, killed, "Safari", 99);
                assert!(body.contains("Safari"));
                assert!(body.contains("99"));
            }
        }
    }

    #[test]
    fn read_lock_recovers_from_poison() {
        let lock = RwLock::new(3u32);
        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _guard = lock.write().unwrap();
            panic!("poison");
        }));
        let guard = read_lock_or_recover(&lock);
        assert_eq!(*guard, 3);
    }

    #[test]
    fn list_zombie_candidates_without_app_store_uses_memory() {
        // Directly seed in-memory zombies and read via handle (no AppHandle needed).
        {
            let handle = zombies_handle();
            let mut zombies = write_lock_or_recover(&handle);
            zombies.clear();
            zombies.push(ZombieCandidate {
                pid: 4242,
                name: "coverage-zombie".into(),
                exec_name: "coverage-zombie".into(),
                exe_path: None,
                cpu_pct: 90.0,
                memory_bytes: 512 * 1024 * 1024,
                age_secs: 120,
                reason: zombie_killer::ZombieReason::CpuSustained,
                start_time: 1,
            });
        }
        {
            let handle = zombies_handle();
            let snapshot = read_lock_or_recover(&handle).clone();
            assert!(snapshot.iter().any(|z| z.pid == 4242));
        }
        {
            let handle = zombies_handle();
            write_lock_or_recover(&handle).clear();
        }
    }

    #[test]
    fn promote_confirmed_zombies_requires_sustained_window() {
        let config = ZombieKillerConfig {
            enabled: true,
            cpu_threshold_pct: 50.0,
            ram_threshold_bytes: 100 * 1024 * 1024,
            sustained_secs: 30,
            min_uptime_secs: 0,
            ..Default::default()
        };

        let proc = macmon_core::watcher::CachedProcessInfo {
            pid: 555,
            name: "hot-proc".into(),
            group_name: "hot".into(),
            memory_bytes: 512 * 1024 * 1024,
            cpu_pct: 90.0,
            start_time: 1_000,
            ..Default::default()
        };

        let mut first_seen = HashMap::new();
        let mut notified = HashSet::new();
        let now = 1_000;
        let first = promote_confirmed_zombies(
            std::slice::from_ref(&proc),
            &config,
            now,
            &mut first_seen,
            &mut notified,
        );
        assert!(first.is_empty(), "should not confirm on first sighting");
        assert!(first_seen.contains_key(&(555, 1_000)));

        let later =
            promote_confirmed_zombies(&[proc], &config, now + 30, &mut first_seen, &mut notified);
        assert_eq!(later.len(), 1);
        assert_eq!(later[0].pid, 555);
    }

    #[test]
    fn kill_zombie_missing_pid_is_clean_error() {
        // Candidates must never carry the recycled-PID sentinel start_time
        // (classify_process rejects 0 since #363).
        let listed = list_zombie_candidates();
        assert!(listed.iter().all(|z| z.start_time > 0));
        let missing_start = kill_zombie(u32::MAX - 11, 0).unwrap_err();
        assert!(missing_start.contains("start_time"), "{missing_start}");
        let err = kill_zombie(u32::MAX - 11, 1_700_000_000).unwrap_err();
        assert!(err.contains("process not found"), "{err}");
        let all = kill_all_zombies(Vec::new()).expect("empty confirmed set is a no-op");
        assert!(all.is_empty(), "empty confirmed set must kill nothing");
    }

    #[test]
    fn auto_kill_refuses_start_time_zero() {
        let z = ZombieCandidate {
            pid: 42,
            name: "stable".into(),
            exec_name: "stable".into(),
            exe_path: Some("/Applications/Warp.app/Contents/MacOS/stable".into()),
            cpu_pct: 90.0,
            memory_bytes: 512 * 1024 * 1024,
            age_secs: 3600,
            reason: macmon_core::zombie_killer::ZombieReason::CpuSustained,
            start_time: 0,
        };
        let err = identified_kill_for_zombie(&z, &[]).expect_err("start_time 0 must not SIGTERM");
        assert!(err.contains("start_time"), "{err}");
    }

    #[test]
    fn select_confirmed_zombies_matches_pid_and_start_time_297() {
        fn zombie(pid: u32, start_time: u64) -> ZombieCandidate {
            ZombieCandidate {
                pid,
                name: "proc".into(),
                exec_name: "proc".into(),
                exe_path: None,
                cpu_pct: 99.0,
                memory_bytes: 1024,
                age_secs: 3600,
                reason: macmon_core::zombie_killer::ZombieReason::CpuSustained,
                start_time,
            }
        }
        let list = vec![zombie(100, 1000), zombie(200, 2000), zombie(100, 3000)];

        // Same pid, different start_time: only the confirmed pair is selected.
        let one = select_confirmed_zombies(
            &list,
            &[KillAllTarget {
                pid: 100,
                start_time: 3000,
            }],
        );
        assert_eq!(one.len(), 1);
        assert_eq!((one[0].pid, one[0].start_time), (100, 3000));

        // Empty confirmation selects nothing (kill-all with empty dialog).
        assert!(select_confirmed_zombies(&list, &[]).is_empty());

        // Full snapshot selects exactly its members, in store order; an
        // unconfirmed extra entry (list grew during the dialog) is excluded.
        let full = select_confirmed_zombies(
            &list,
            &[
                KillAllTarget {
                    pid: 200,
                    start_time: 2000,
                },
                KillAllTarget {
                    pid: 100,
                    start_time: 1000,
                },
            ],
        );
        let keys: Vec<(u32, u64)> = full.iter().map(|z| (z.pid, z.start_time)).collect();
        assert_eq!(keys, vec![(100, 1000), (200, 2000)]);
    }

    #[test]
    fn set_config_with_persist_keeps_previous_config_on_error() {
        let initial = ZombieKillerConfig::default();
        let lock = RwLock::new(initial.clone());
        let updated = ZombieKillerConfig {
            enabled: !initial.enabled,
            sustained_secs: initial.sustained_secs + 30,
            ..initial.clone()
        };

        let err = set_config_with_persist(&lock, updated, |_| Err("disk full".to_string()))
            .expect_err("failed persist must return Err");
        assert!(err.contains("disk full"));
        assert_eq!(read_lock_or_recover(&lock).enabled, initial.enabled);
        assert_eq!(
            read_lock_or_recover(&lock).sustained_secs,
            initial.sustained_secs
        );
    }

    #[test]
    fn set_config_with_persist_updates_config_on_success() {
        let initial = ZombieKillerConfig::default();
        let lock = RwLock::new(initial.clone());
        let updated = ZombieKillerConfig {
            enabled: !initial.enabled,
            sustained_secs: initial.sustained_secs + 60,
            ..initial.clone()
        };

        let mut persisted_secs = None;
        set_config_with_persist(&lock, updated, |cfg| {
            persisted_secs = Some(cfg.sustained_secs);
            Ok(())
        })
        .expect("successful persist returns Ok");
        assert_eq!(persisted_secs, Some(initial.sustained_secs + 60));
        assert_eq!(read_lock_or_recover(&lock).enabled, !initial.enabled);
    }

    #[test]
    fn apply_confirmed_zombies_does_not_resurrect_killed_process() {
        fn zombie(pid: u32, start_time: u64) -> ZombieCandidate {
            ZombieCandidate {
                pid,
                name: format!("p{pid}"),
                exec_name: format!("p{pid}"),
                exe_path: None,
                cpu_pct: 95.0,
                memory_bytes: 1024,
                age_secs: 120,
                reason: macmon_core::zombie_killer::ZombieReason::CpuSustained,
                start_time,
            }
        }

        let zombies_lock = RwLock::new(vec![zombie(10, 100), zombie(20, 200)]);
        let killed_lock = Mutex::new(HashSet::new());

        // Simulate user killing (10, 100) while a tick snapshot containing both
        // (10, 100) and (20, 200) is already in flight, and auto-kill terminating (20, 200).
        let user_killed: HashSet<ProcessKey> = [(10, 100)].into_iter().collect();
        record_killed_and_retain(&zombies_lock, &killed_lock, &user_killed);

        let auto_killed: HashSet<ProcessKey> = [(20, 200)].into_iter().collect();
        let confirmed = vec![zombie(10, 100), zombie(20, 200), zombie(30, 300)];
        let visible = apply_confirmed_zombies(&zombies_lock, &killed_lock, confirmed, &auto_killed);

        let keys: Vec<ProcessKey> = visible.iter().map(|z| (z.pid, z.start_time)).collect();
        assert_eq!(keys, vec![(30, 300)]);
        assert_eq!(
            read_lock_or_recover(&zombies_lock)
                .iter()
                .map(|z| (z.pid, z.start_time))
                .collect::<Vec<_>>(),
            vec![(30, 300)]
        );
        // On a subsequent tick where (10, 100) is gone from `confirmed`, the
        // tombstone is pruned so memory does not grow unbounded.
        let _ = apply_confirmed_zombies(
            &zombies_lock,
            &killed_lock,
            vec![zombie(30, 300)],
            &HashSet::new(),
        );
        assert!(killed_lock.lock().unwrap().is_empty());
    }
}
