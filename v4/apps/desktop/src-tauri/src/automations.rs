use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock, RwLock};
use std::time::{Duration, Instant, SystemTime};
use tauri::{AppHandle, Emitter};
use tauri_plugin_notification::NotificationExt;
use tauri_plugin_store::StoreExt;

use crate::{read_ui_locale, UiLocale};

const DEFAULT_AUTOMATION_INTERVAL_SECS: u64 = 5;
const KILL_FAILURE_RETRY_COOLDOWN_SECS: u64 = 60;

// --- Constants ---

/// Metric name for RAM usage (in MB).
const METRIC_RAM: &str = "ram";

/// Action: terminate the offending process.
const ACTION_KILL: &str = "kill";

/// Notification title used when an automation kills a process.
const NOTIFICATION_TITLE_KILLED: &str = "Automations Engine";

/// Notification title used for alert-only automations.
const NOTIFICATION_TITLE_ALERT: &str = "Automations Engine Alert";

/// Bytes in one mebibyte, used for memory conversion.
const BYTES_PER_MB: f64 = 1_048_576.0;
const MIN_DURATION_SECS: u64 = 1;
const MAX_DURATION_SECS: u64 = 86_400;
/// Upper bound on stored rules: the engine is O(rules x processes) per tick.
pub const MAX_RULES: usize = 100;
const MAX_RULE_ID_LEN: usize = 128;
const MAX_PATTERN_LEN: usize = 256;

fn sanitize_rule(mut rule: AutomationRule) -> AutomationRule {
    rule.duration_secs = rule
        .duration_secs
        .clamp(MIN_DURATION_SECS, MAX_DURATION_SECS);
    rule
}

/// Validates a rule at the IPC boundary. The frontend guards are advisory:
/// rules also arrive via the AI-confirmation path and from the persisted
/// store, so the backend must reject shapes that would be unsafe to run.
/// An empty `process_pattern` is the critical case — `str::contains("")`
/// is always true, so such a rule would match every process on the system.
fn validate_rule(rule: &AutomationRule) -> Result<(), String> {
    if rule.id.trim().is_empty() {
        return Err("error_rule_id_empty".to_string());
    }
    if rule.id.len() > MAX_RULE_ID_LEN {
        return Err("error_rule_id_too_long".to_string());
    }
    if rule.process_pattern.trim().is_empty() {
        return Err("error_rule_pattern_empty".to_string());
    }
    if rule.process_pattern.len() > MAX_PATTERN_LEN {
        return Err("error_rule_pattern_too_long".to_string());
    }
    if rule.metric != METRIC_RAM && rule.metric != "cpu" {
        return Err("error_rule_metric_invalid".to_string());
    }
    if rule.action != ACTION_KILL && rule.action != "alert" {
        return Err("error_rule_action_invalid".to_string());
    }
    if !rule.threshold.is_finite() || rule.threshold < 0.0 {
        return Err("error_rule_threshold_invalid".to_string());
    }
    Ok(())
}

/// Rejects a new rule when the store is full or its id already exists.
fn check_capacity(existing: &[AutomationRule], rule: &AutomationRule) -> Result<(), String> {
    if existing.iter().any(|r| r.id == rule.id) {
        return Err("error_rule_id_duplicate".to_string());
    }
    if existing.len() >= MAX_RULES {
        return Err("error_rule_limit_reached".to_string());
    }
    Ok(())
}

/// Whether a rule is safe to evaluate. Stored/legacy rules bypass
/// `validate_rule`, so the engine re-checks before matching: an invalid
/// rule is inert, never match-all.
fn rule_is_evaluable(rule: &AutomationRule) -> bool {
    !rule.process_pattern.trim().is_empty()
        && rule.threshold.is_finite()
        && rule.threshold >= 0.0
        && (rule.metric == METRIC_RAM || rule.metric == "cpu")
}

fn metric_label(metric: &str, locale: UiLocale) -> &'static str {
    match (locale, metric) {
        (_, METRIC_RAM) => "RAM",
        (UiLocale::Es, _) => "CPU",
        (UiLocale::En, _) => "CPU",
    }
}

fn notification_title(locale: UiLocale, is_kill: bool) -> &'static str {
    match (locale, is_kill) {
        (UiLocale::Es, true) => "Motor de automatizaciones",
        (UiLocale::En, true) => NOTIFICATION_TITLE_KILLED,
        (UiLocale::Es, false) => "Alerta del motor de automatizaciones",
        (UiLocale::En, false) => NOTIFICATION_TITLE_ALERT,
    }
}

fn notification_body(
    locale: UiLocale,
    is_kill: bool,
    process: &str,
    pid: u32,
    threshold: f64,
    metric: &str,
) -> String {
    let metric = metric_label(metric, locale);
    match (locale, is_kill) {
        (UiLocale::Es, true) => format!(
            "Se terminó {} (PID {}) por superar {} {}.",
            process, pid, threshold, metric
        ),
        (UiLocale::En, true) => format!(
            "Killed {} (PID {}) for exceeding {} {}.",
            process, pid, threshold, metric
        ),
        (UiLocale::Es, false) => format!(
            "El proceso {} (PID {}) superó {} {}.",
            process, pid, threshold, metric
        ),
        (UiLocale::En, false) => format!(
            "Process {} (PID {}) exceeded {} {}.",
            process, pid, threshold, metric
        ),
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AutomationRule {
    pub id: String,
    pub process_pattern: String,
    pub metric: String, // "cpu" or "ram"
    pub threshold: f64, // percentage or MB
    pub duration_secs: u64,
    pub action: String, // "kill" or "alert"
}

static ENGINE_STARTED: AtomicBool = AtomicBool::new(false);
static RULES: OnceLock<Arc<RwLock<Vec<AutomationRule>>>> = OnceLock::new();
static RULES_INITIALIZED: OnceLock<Arc<RwLock<bool>>> = OnceLock::new();

/// Acquire a write lock on an `RwLock`, recovering from poisoned state.
fn write_lock_or_recover<T>(lock: &RwLock<T>) -> std::sync::RwLockWriteGuard<'_, T> {
    lock.write().unwrap_or_else(|e| {
        tracing::warn!("[automations] RwLock poisoned (write), recovering: {e}");
        e.into_inner()
    })
}

/// Acquire a read lock on an `RwLock`, recovering from poisoned state.
fn read_lock_or_recover<T>(lock: &RwLock<T>) -> std::sync::RwLockReadGuard<'_, T> {
    lock.read().unwrap_or_else(|e| {
        tracing::warn!("[automations] RwLock poisoned (read), recovering: {e}");
        e.into_inner()
    })
}

pub fn get_rules() -> Arc<RwLock<Vec<AutomationRule>>> {
    RULES
        .get_or_init(|| Arc::new(RwLock::new(Vec::new())))
        .clone()
}

fn save_rules_with<F>(rules: &[AutomationRule], persist: F) -> Result<(), String>
where
    F: FnOnce(serde_json::Value) -> Result<(), String>,
{
    let value = serde_json::to_value(rules)
        .map_err(|e| format!("failed to serialize automation rules: {e}"))?;
    persist(value)
}

/// The automations store lives in the app data dir; keep that directory
/// private (0700) so other local users cannot read the rules file (#149).
/// Best-effort: a permission failure must not block rule loading/saving.
fn ensure_private_store_dir() {
    if let Err(e) =
        macmon_core::secure_fs::ensure_private_dir(&macmon_core::settings::omnimon_data_dir())
    {
        tracing::warn!(error = %e, "automations data dir could not be made private");
    }
}

/// Why the store plugin would drop the contents of `path`, if it would. A
/// missing file is a normal first run.
fn unreadable_store(path: &std::path::Path) -> Option<String> {
    let bytes = std::fs::read(path).ok()?;
    serde_json::from_slice::<HashMap<String, serde_json::Value>>(&bytes)
        .err()
        .map(|e| e.to_string())
}

/// Move the store file aside. Returns whether its bytes are safe.
fn quarantine_automations(path: &std::path::Path, reason: &str) -> bool {
    match macmon_core::secure_fs::quarantine_corrupt(path) {
        Ok(backup) => {
            tracing::error!(reason, backup = %backup.display(), "automations store is corrupt; moved aside and starting with no rules");
            true
        }
        Err(e) => {
            tracing::error!(reason, error = %e, "automations store is corrupt and could not be moved aside");
            false
        }
    }
}

fn save_rules(app: &AppHandle, rules: &[AutomationRule]) -> Result<(), String> {
    ensure_private_store_dir();
    save_rules_with(rules, |value| {
        let store = app
            .store("automations.json")
            .map_err(|e| format!("failed to open store 'automations.json': {e}"))?;
        store.set("rules", value);
        store
            .save()
            .map_err(|e| format!("failed to save automation store: {e}"))
    })
}

/// Serializes disk persistence of the rule list. Held only around the
/// snapshot clone + save — never around mutations — so readers
/// (`get_automation_rules`) are not blocked behind store I/O and the
/// write lock is never held during disk writes (#140).
static RULES_PERSIST_LOCK: OnceLock<Mutex<()>> = OnceLock::new();

fn rules_persist_lock() -> &'static Mutex<()> {
    RULES_PERSIST_LOCK.get_or_init(|| Mutex::new(()))
}

/// Persist the CURRENT rule list. The snapshot is cloned under the read
/// lock while holding the persist lock, so when adds/removes race with
/// saves the last writer always stores the freshest state (an older
/// snapshot can never overwrite a newer one on disk).
fn persist_current<F>(arc: &Arc<RwLock<Vec<AutomationRule>>>, persist: F) -> Result<(), String>
where
    F: FnOnce(&[AutomationRule]) -> Result<(), String>,
{
    let _persist_guard = rules_persist_lock()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let snapshot = read_lock_or_recover(arc).clone();
    persist(&snapshot)
}

fn add_rule_with_persist<F>(
    arc: &Arc<RwLock<Vec<AutomationRule>>>,
    rule: AutomationRule,
    persist: F,
) -> Result<(), String>
where
    F: FnOnce(&[AutomationRule]) -> Result<(), String>,
{
    let rule_id = {
        let mut rules = write_lock_or_recover(arc);
        check_capacity(&rules, &rule)?;
        let rule = sanitize_rule(rule);
        let rule_id = rule.id.clone();
        rules.push(rule);
        rule_id
    };
    if let Err(err) = persist_current(arc, persist) {
        // Roll back only our own rule; concurrent adds keep theirs. (If a
        // racing save already flushed a state containing this rule, disk
        // and memory diverge until the next successful persist — the
        // error surfaced to the caller still reports the failure.)
        let mut rules = write_lock_or_recover(arc);
        rules.retain(|r| r.id != rule_id);
        return Err(err);
    }
    Ok(())
}

fn remove_rule_with_persist<F>(
    arc: &Arc<RwLock<Vec<AutomationRule>>>,
    id: &str,
    persist: F,
) -> Result<(), String>
where
    F: FnOnce(&[AutomationRule]) -> Result<(), String>,
{
    let removed = {
        let mut rules = write_lock_or_recover(arc);
        let removed = rules.iter().find(|r| r.id == id).cloned();
        rules.retain(|r| r.id != id);
        removed
    };
    if let Err(err) = persist_current(arc, persist) {
        // Restore the removed rule (at the end — order is not contractual)
        // unless a concurrent add already reinstated the same id.
        if let Some(rule) = removed {
            let mut rules = write_lock_or_recover(arc);
            if !rules.iter().any(|r| r.id == rule.id) {
                rules.push(rule);
            }
        }
        return Err(err);
    }
    Ok(())
}

pub fn add_rule(app: &AppHandle, rule: AutomationRule) -> Result<(), String> {
    let arc = get_rules();
    add_rule_with_persist(&arc, rule, |rules| save_rules(app, rules))
}

pub fn remove_rule(app: &AppHandle, id: &str) -> Result<(), String> {
    let arc = get_rules();
    remove_rule_with_persist(&arc, id, |rules| save_rules(app, rules))
}

#[tauri::command]
#[tracing::instrument(skip_all)]
pub fn get_automation_rules(app: AppHandle) -> Vec<AutomationRule> {
    let init_flag = RULES_INITIALIZED.get_or_init(|| Arc::new(RwLock::new(false)));
    let mut is_init = write_lock_or_recover(init_flag);
    if !*is_init {
        ensure_private_store_dir();
        let store_path = macmon_core::settings::omnimon_data_dir().join("automations.json");
        // The store plugin ignores a file it cannot parse and the next save
        // replaces it, so broken JSON has to be moved aside before opening it.
        if let Some(reason) = unreadable_store(&store_path) {
            quarantine_automations(&store_path, &reason);
        }
        match app.store("automations.json") {
            Ok(store) => {
                if let Some(val) = store.get("rules") {
                    match serde_json::from_value::<Vec<AutomationRule>>(val) {
                        Ok(stored_rules) => {
                            let arc = get_rules();
                            let mut rules = write_lock_or_recover(&arc);
                            *rules = stored_rules.into_iter().map(sanitize_rule).collect();
                        }
                        Err(e) => {
                            // Never silently drop rules (#149): keep the bytes
                            // aside, then start empty.
                            let kept = quarantine_automations(&store_path, &e.to_string());
                            // The plugin writes every open store back on exit:
                            // without this the bad value would return to the
                            // file and be moved aside again on each start.
                            if kept {
                                store.delete("rules");
                            }
                        }
                    }
                }
            }
            Err(e) => {
                tracing::error!(error = %e, "failed to open automations store for rule loading");
            }
        }
        *is_init = true;
    }

    read_lock_or_recover(&get_rules()).clone()
}

#[tauri::command]
#[tracing::instrument(skip_all)]
pub fn add_automation_rule(app: AppHandle, rule: AutomationRule) -> Result<(), String> {
    macmon_core::rate_limit::check_rate_limit(
        "add_automation_rule",
        &macmon_core::rate_limit::profiles::CONFIG,
    )?;
    validate_rule(&rule)?;
    let _ = get_automation_rules(app.clone()); // Ensure init
    add_rule(&app, rule)
}

#[tauri::command]
#[tracing::instrument(skip_all)]
pub fn remove_automation_rule(app: AppHandle, id: String) -> Result<(), String> {
    macmon_core::rate_limit::check_rate_limit(
        "remove_automation_rule",
        &macmon_core::rate_limit::profiles::CONFIG,
    )?;
    let _ = get_automation_rules(app.clone()); // Ensure init
    remove_rule(&app, &id)
}

#[cfg(test)]
#[allow(clippy::items_after_test_module)]
mod tests {
    use super::*;

    // --- start_engine guards (#332) ---

    #[test]
    fn claim_engine_start_allows_only_first_caller() {
        let flag = AtomicBool::new(false);
        assert!(claim_engine_start(&flag));
        assert!(!claim_engine_start(&flag));
    }

    #[test]
    fn guarded_tick_swallows_panic() {
        let mut ran = false;
        run_guarded_tick(|| {
            ran = true;
            panic!("boom in tick");
        });
        assert!(ran, "el tick debe ejecutarse y el panic no propagarse");
    }

    #[test]
    fn automation_interval_cache_rereads_only_when_file_changes() {
        let dir = std::env::temp_dir().join(format!("omnimon-autocache-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("preferences.json");
        std::fs::write(&path, "{\"automationIntervalSecs\":42}").unwrap();
        let mut cache = AutomationIntervalCache::new();
        assert_eq!(cache.interval_secs(&path), 42);
        assert_eq!(cache.interval_secs(&path), 42);
        std::fs::write(&path, "{\"automationIntervalSecs\":7}").unwrap();
        assert_eq!(cache.interval_secs(&path), 7);
        let _ = std::fs::remove_dir_all(&dir);
    }

    // --- AutomationRule serde ---

    fn make_rule(id: &str, process: &str, metric: &str, threshold: f64) -> AutomationRule {
        AutomationRule {
            id: id.to_string(),
            process_pattern: process.to_string(),
            metric: metric.to_string(),
            threshold,
            duration_secs: 30,
            action: "alert".to_string(),
        }
    }

    #[test]
    fn duration_zero_is_clamped_so_kill_rules_cannot_fire_on_first_sight() {
        let mut rule = make_rule("r", "chrome", "cpu", 80.0);
        rule.duration_secs = 0;
        rule.action = "kill".to_string();
        let sanitized = sanitize_rule(rule);
        assert_eq!(sanitized.duration_secs, MIN_DURATION_SECS);
        let now = Instant::now();
        assert!(now.duration_since(now).as_secs() < sanitized.duration_secs);
    }

    #[test]
    fn rule_serializes_to_json() {
        let rule = make_rule("r1", "chrome", "cpu", 80.0);
        let json = serde_json::to_string(&rule).unwrap();
        assert!(json.contains("\"id\":\"r1\""));
        assert!(json.contains("\"process_pattern\":\"chrome\""));
        assert!(json.contains("\"metric\":\"cpu\""));
        assert!(json.contains("\"threshold\":80.0"));
    }

    #[test]
    fn rule_deserializes_from_json() {
        let json = r#"{
            "id": "r2",
            "process_pattern": "node",
            "metric": "ram",
            "threshold": 2048.0,
            "duration_secs": 60,
            "action": "kill"
        }"#;
        let rule: AutomationRule = serde_json::from_str(json).unwrap();
        assert_eq!(rule.id, "r2");
        assert_eq!(rule.process_pattern, "node");
        assert_eq!(rule.metric, "ram");
        assert_eq!(rule.threshold, 2048.0);
        assert_eq!(rule.duration_secs, 60);
        assert_eq!(rule.action, "kill");
    }

    #[test]
    fn rule_roundtrip_vec() {
        let rules = vec![
            make_rule("a", "chrome", "cpu", 50.0),
            make_rule("b", "node", "ram", 1024.0),
        ];
        let json = serde_json::to_string(&rules).unwrap();
        let restored: Vec<AutomationRule> = serde_json::from_str(&json).unwrap();
        assert_eq!(restored.len(), 2);
        assert_eq!(restored[0].id, "a");
        assert_eq!(restored[1].id, "b");
    }

    // --- get_rules ---

    #[test]
    fn get_rules_returns_shared_lock() {
        let arc1 = get_rules();
        let arc2 = get_rules();
        // Both references point to the same lock
        assert!(std::sync::Arc::ptr_eq(&arc1, &arc2));
    }

    // --- lock recovery ---

    #[test]
    fn write_lock_recovers_from_poison() {
        let lock = RwLock::new(42u32);
        // Poison the lock by panicking while holding a write guard
        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _guard = lock.write().unwrap();
            panic!("intentional panic to poison lock");
        }));
        // Should recover without panic
        let guard = write_lock_or_recover(&lock);
        assert_eq!(*guard, 42);
    }

    #[test]
    fn read_lock_recovers_from_poison() {
        let lock = RwLock::new(99u32);
        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _guard = lock.write().unwrap();
            panic!("intentional panic to poison lock");
        }));
        let guard = read_lock_or_recover(&lock);
        assert_eq!(*guard, 99);
    }

    // --- constants ---

    #[test]
    fn bytes_per_mb_is_correct() {
        assert_eq!(BYTES_PER_MB, 1_048_576.0);
    }

    #[test]
    fn default_interval_is_5_seconds() {
        assert_eq!(DEFAULT_AUTOMATION_INTERVAL_SECS, 5);
    }

    // --- rule matching logic (isolated) ---

    #[test]
    fn process_pattern_matches_name_substring() {
        let rule = make_rule("test", "Chrome", "cpu", 50.0);
        let name = "Google Chrome Helper";
        assert!(name.contains(&rule.process_pattern));
    }

    #[test]
    fn metric_ram_computes_mb_correctly() {
        let memory_bytes: u64 = 2_147_483_648; // 2 GB
        let mb = (memory_bytes as f64) / BYTES_PER_MB;
        assert!((mb - 2048.0).abs() < 0.01);
    }

    #[test]
    fn threshold_comparison_works() {
        let rule = make_rule("test", "node", "ram", 1024.0);
        let value_above = 1500.0;
        let value_below = 512.0;
        assert!(value_above > rule.threshold);
        assert!(value_below <= rule.threshold);
    }

    #[test]
    fn metric_label_and_notification_copy() {
        assert_eq!(metric_label(METRIC_RAM, UiLocale::En), "RAM");
        assert_eq!(metric_label("cpu", UiLocale::Es), "CPU");
        assert!(!notification_title(UiLocale::Es, true).is_empty());
        assert!(!notification_title(UiLocale::En, false).is_empty());
        let body = notification_body(UiLocale::En, true, "node", 42, 90.0, "cpu");
        assert!(body.contains("node"));
        assert!(body.contains("42"));
        let body_es = notification_body(UiLocale::Es, false, "chrome", 7, 80.0, METRIC_RAM);
        assert!(body_es.contains("chrome"));
        assert!(body_es.contains("RAM"));
    }

    #[test]
    fn add_and_remove_rule_mutates_shared_store() {
        // Use unique ids so parallel/serial runs do not collide with leftover state.
        let id = format!("cov-rule-{}", std::process::id());
        let rule = make_rule(&id, "coverage-proc", "cpu", 99.0);
        {
            let arc = get_rules();
            let mut rules = write_lock_or_recover(&arc);
            rules.retain(|r| r.id != id);
            rules.push(rule.clone());
        }
        {
            let arc = get_rules();
            let rules = read_lock_or_recover(&arc);
            assert!(rules.iter().any(|r| r.id == id));
        }
        {
            let arc = get_rules();
            let mut rules = write_lock_or_recover(&arc);
            rules.retain(|r| r.id != id);
        }
        let arc = get_rules();
        let rules = read_lock_or_recover(&arc);
        assert!(!rules.iter().any(|r| r.id == id));
    }

    #[test]
    fn unreadable_store_is_moved_aside_with_its_bytes() {
        let dir = std::env::temp_dir().join(format!("omnimon-automations-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("automations.json");
        assert!(unreadable_store(&path).is_none(), "missing file");
        std::fs::write(&path, br#"{"rules":[]}"#).unwrap();
        assert!(unreadable_store(&path).is_none());
        std::fs::write(&path, br#"{"rules":[{"id""#).unwrap();
        let reason = unreadable_store(&path).expect("truncated JSON");
        assert!(quarantine_automations(&path, &reason));
        assert!(!path.exists());
        let kept = std::fs::read_dir(&dir)
            .unwrap()
            .filter_map(|e| e.ok())
            .find(|e| e.file_name().to_string_lossy().contains(".corrupt-"))
            .expect("quarantined copy");
        assert_eq!(std::fs::read(kept.path()).unwrap(), br#"{"rules":[{"id""#);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn persist_does_not_block_readers() {
        // #140: disk persistence must not hold the rules write lock. A
        // persist that sleeps must not delay a concurrent read.
        let arc = Arc::new(RwLock::new(Vec::new()));
        let entered = Arc::new(AtomicBool::new(false));
        let worker_arc = Arc::clone(&arc);
        let worker_entered = Arc::clone(&entered);
        let worker = std::thread::spawn(move || {
            add_rule_with_persist(
                &worker_arc,
                make_rule("reader-block-rule", "proc", "cpu", 90.0),
                |_| {
                    worker_entered.store(true, Ordering::SeqCst);
                    std::thread::sleep(Duration::from_millis(80));
                    Ok(())
                },
            )
        });
        // Wait until the worker is inside persist (past the mutation).
        let deadline = Instant::now() + Duration::from_secs(2);
        while !entered.load(Ordering::SeqCst) {
            assert!(Instant::now() < deadline, "worker never entered persist");
            std::thread::sleep(Duration::from_millis(2));
        }
        let started = Instant::now();
        let rules = read_lock_or_recover(&arc).clone();
        let elapsed = started.elapsed();
        assert!(rules.iter().any(|r| r.id == "reader-block-rule"));
        assert!(
            elapsed < Duration::from_millis(40),
            "read blocked behind persist for {elapsed:?}"
        );
        worker.join().expect("worker panicked").expect("add failed");
    }

    #[test]
    fn concurrent_adds_persist_latest_snapshot_without_deadlock() {
        // #140: 16 racing adds — no deadlock, memory ends with all rules,
        // and the last persisted snapshot contains all of them.
        let arc = Arc::new(RwLock::new(Vec::new()));
        let last_saved: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
        let mut handles = Vec::new();
        for i in 0..16 {
            let arc = Arc::clone(&arc);
            let last_saved = Arc::clone(&last_saved);
            handles.push(std::thread::spawn(move || {
                let id = format!("conc-rule-{i}");
                add_rule_with_persist(&arc, make_rule(&id, "proc", "cpu", 50.0), |rules| {
                    std::thread::sleep(Duration::from_millis(1));
                    *last_saved
                        .lock()
                        .unwrap_or_else(|poisoned| poisoned.into_inner()) =
                        rules.iter().map(|r| r.id.clone()).collect();
                    Ok(())
                })
                .expect("concurrent add failed");
            }));
        }
        for handle in handles {
            handle.join().expect("worker panicked");
        }
        {
            let rules = read_lock_or_recover(&arc);
            assert_eq!(rules.len(), 16, "all concurrent adds must survive");
        }
        let saved = last_saved
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        assert_eq!(
            saved.len(),
            16,
            "last persisted snapshot is stale: {saved:?}"
        );
        for i in 0..16 {
            assert!(saved.contains(&format!("conc-rule-{i}")));
        }
    }

    #[test]
    fn failed_persist_rolls_back_only_own_rule() {
        let arc = Arc::new(RwLock::new(vec![make_rule(
            "pre-existing",
            "proc",
            "cpu",
            10.0,
        )]));
        let result = add_rule_with_persist(&arc, make_rule("doomed", "proc", "cpu", 10.0), |_| {
            Err("disk full".to_string())
        });
        assert!(result.is_err());
        let rules = read_lock_or_recover(&arc);
        assert!(rules.iter().any(|r| r.id == "pre-existing"));
        assert!(!rules.iter().any(|r| r.id == "doomed"));
    }

    #[test]
    fn evaluate_rule_hits_matches_cpu_and_ram() {
        let rules = vec![
            make_rule("cpu-rule", "node", "cpu", 10.0),
            make_rule("ram-rule", "chrome", METRIC_RAM, 100.0),
        ];
        let procs = vec![
            macmon_core::watcher::CachedProcessInfo {
                pid: 1,
                name: "node helper".into(),
                exec_name: "node".into(),
                cpu_pct: 55.0,
                memory_bytes: 10 * 1024 * 1024,
                ..Default::default()
            },
            macmon_core::watcher::CachedProcessInfo {
                pid: 2,
                name: "Google Chrome".into(),
                exec_name: "chrome".into(),
                cpu_pct: 1.0,
                memory_bytes: 512 * 1024 * 1024,
                ..Default::default()
            },
            macmon_core::watcher::CachedProcessInfo {
                pid: 3,
                name: "safe".into(),
                exec_name: "safe".into(),
                cpu_pct: 1.0,
                memory_bytes: 1,
                ..Default::default()
            },
        ];
        let hits = evaluate_rule_hits(&rules, &procs);
        assert_eq!(hits.len(), 2);
        assert!(hits
            .iter()
            .any(|(r, pid, _, _, _)| r.id == "cpu-rule" && *pid == 1));
        assert!(hits
            .iter()
            .any(|(r, pid, _, _, _)| r.id == "ram-rule" && *pid == 2));
    }

    #[test]
    fn evaluate_rule_hits_matches_exec_name_when_display_name_differs() {
        let rules = vec![make_rule("exec-only", "node", "cpu", 5.0)];
        let procs = vec![macmon_core::watcher::CachedProcessInfo {
            pid: 9,
            name: "background worker".into(),
            exec_name: "node".into(),
            cpu_pct: 42.0,
            memory_bytes: 1,
            ..Default::default()
        }];
        let hits = evaluate_rule_hits(&rules, &procs);
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].1, 9);
    }

    #[test]
    fn evaluate_rule_hits_exposes_start_time_for_pid_reuse_keys() {
        let rules = vec![make_rule("cpu-rule", "node", "cpu", 5.0)];
        let procs = vec![macmon_core::watcher::CachedProcessInfo {
            pid: 9,
            name: "node".into(),
            exec_name: "node".into(),
            cpu_pct: 42.0,
            start_time: 1_700_000_123,
            ..Default::default()
        }];
        let hits = evaluate_rule_hits(&rules, &procs);
        assert_eq!(hits[0].4, 1_700_000_123);
        assert_ne!(
            process_violation_key("cpu-rule", 9, 1_700_000_123),
            process_violation_key("cpu-rule", 9, 1_700_000_999)
        );
    }

    #[test]
    fn evaluate_rule_hits_empty_pattern_matches_nothing() {
        // Regression: `str::contains("")` is always true, so an empty or
        // whitespace-only pattern must be inert — never match-all, even
        // for a kill rule with threshold 0.
        for pattern in ["", "   "] {
            let mut rule = make_rule("bad", pattern, "cpu", 0.0);
            rule.action = "kill".to_string();
            let procs = vec![macmon_core::watcher::CachedProcessInfo {
                pid: 7,
                name: "node".into(),
                exec_name: "node".into(),
                cpu_pct: 99.0,
                memory_bytes: 1_073_741_824,
                ..Default::default()
            }];
            assert!(
                evaluate_rule_hits(&[rule], &procs).is_empty(),
                "pattern {pattern:?} must match nothing"
            );
        }
    }

    #[test]
    fn evaluate_rule_hits_skips_non_finite_or_negative_threshold() {
        for threshold in [f64::NAN, f64::INFINITY, -1.0] {
            let rule = make_rule("bad", "node", "cpu", threshold);
            let procs = vec![macmon_core::watcher::CachedProcessInfo {
                pid: 7,
                name: "node".into(),
                exec_name: "node".into(),
                cpu_pct: 99.0,
                ..Default::default()
            }];
            assert!(evaluate_rule_hits(&[rule], &procs).is_empty());
        }
    }

    #[test]
    fn validate_rule_rejects_oversized_id_and_pattern() {
        let long_id = "x".repeat(MAX_RULE_ID_LEN + 1);
        assert_eq!(
            validate_rule(&make_rule(&long_id, "node", "cpu", 1.0)).unwrap_err(),
            "error_rule_id_too_long"
        );
        let long_pat = "p".repeat(MAX_PATTERN_LEN + 1);
        assert_eq!(
            validate_rule(&make_rule("r", &long_pat, "cpu", 1.0)).unwrap_err(),
            "error_rule_pattern_too_long"
        );
        let ok_pat = "p".repeat(MAX_PATTERN_LEN);
        assert!(validate_rule(&make_rule("r", &ok_pat, "cpu", 1.0)).is_ok());
    }

    #[test]
    fn check_capacity_rejects_duplicate_ids_and_full_store() {
        let mut rules: Vec<AutomationRule> = (0..MAX_RULES - 1)
            .map(|i| make_rule(&format!("r{i}"), "node", "cpu", 1.0))
            .collect();
        let fresh = make_rule("fresh", "node", "cpu", 1.0);
        assert!(check_capacity(&rules, &fresh).is_ok());
        assert_eq!(
            check_capacity(&rules, &make_rule("r0", "node", "cpu", 1.0)).unwrap_err(),
            "error_rule_id_duplicate"
        );
        rules.push(fresh);
        assert_eq!(
            check_capacity(&rules, &make_rule("another", "node", "cpu", 1.0)).unwrap_err(),
            "error_rule_limit_reached"
        );
    }

    #[test]
    fn validate_rule_rejects_unsafe_shapes_and_accepts_valid() {
        assert_eq!(
            validate_rule(&make_rule("r", "  ", "cpu", 10.0)).unwrap_err(),
            "error_rule_pattern_empty"
        );
        assert_eq!(
            validate_rule(&make_rule("r", "node", "memory", 10.0)).unwrap_err(),
            "error_rule_metric_invalid"
        );
        assert_eq!(
            validate_rule(&make_rule("r", "node", "cpu", f64::NAN)).unwrap_err(),
            "error_rule_threshold_invalid"
        );
        let mut kill = make_rule("r", "node", "cpu", 10.0);
        kill.action = "nuke".to_string();
        assert_eq!(
            validate_rule(&kill).unwrap_err(),
            "error_rule_action_invalid"
        );
        assert!(validate_rule(&make_rule("r", "node", "cpu", 10.0)).is_ok());
        assert!(validate_rule(&make_rule("r", "node", METRIC_RAM, 0.0)).is_ok());
    }

    #[test]
    fn evaluate_rule_hits_skips_processes_below_threshold() {
        let rules = vec![make_rule("cpu-rule", "node", "cpu", 90.0)];
        let procs = vec![macmon_core::watcher::CachedProcessInfo {
            pid: 11,
            name: "node".into(),
            exec_name: "node".into(),
            cpu_pct: 10.0,
            ..Default::default()
        }];
        assert!(evaluate_rule_hits(&rules, &procs).is_empty());
    }

    #[test]
    fn persistence_failure_rolls_back_add_and_remove() {
        let arc = Arc::new(RwLock::new(Vec::new()));
        let rule = make_rule("persist-fail", "node", "cpu", 80.0);
        let err = add_rule_with_persist(&arc, rule.clone(), |_| Err("disk full".to_string()))
            .unwrap_err();
        assert!(err.contains("disk full"));
        assert!(arc.read().unwrap().is_empty());

        add_rule_with_persist(&arc, rule, |_| Ok(())).unwrap();
        assert_eq!(arc.read().unwrap().len(), 1);

        let err = remove_rule_with_persist(&arc, "persist-fail", |_| {
            Err("permission denied".to_string())
        })
        .unwrap_err();
        assert!(err.contains("permission denied"));
        assert_eq!(arc.read().unwrap().len(), 1);
    }

    #[test]
    fn alert_rule_fires_once_per_episode_and_refires_after_clearing() {
        let mut engine = AutomationEngineState::new();
        let mut rule = make_rule("alert-cpu", "node", "cpu", 50.0);
        rule.duration_secs = 5;
        rule.action = "alert".to_string();
        let rules = vec![rule];

        let high_proc = vec![macmon_core::watcher::CachedProcessInfo {
            pid: 42,
            name: "node".into(),
            exec_name: "node".into(),
            cpu_pct: 80.0,
            start_time: 100,
            ..Default::default()
        }];
        let t0 = Instant::now();
        let mut fired = Vec::new();

        // First observation starts the violation timer.
        step_engine(
            &mut engine,
            &rules,
            &high_proc,
            t0,
            |_| Ok(()),
            |r, _name, pid, is_kill| fired.push((r.id.clone(), pid, is_kill)),
            |_, _, _, _| {},
        );
        assert!(fired.is_empty());

        // Past duration_secs -> fires once.
        step_engine(
            &mut engine,
            &rules,
            &high_proc,
            t0 + Duration::from_secs(6),
            |_| Ok(()),
            |r, _name, pid, is_kill| fired.push((r.id.clone(), pid, is_kill)),
            |_, _, _, _| {},
        );
        assert_eq!(fired.len(), 1);
        assert!(!fired[0].2);

        // Subsequent ticks while violation continues -> must NOT re-fire.
        for secs in [12, 20] {
            step_engine(
                &mut engine,
                &rules,
                &high_proc,
                t0 + Duration::from_secs(secs),
                |_| Ok(()),
                |r, _name, pid, is_kill| fired.push((r.id.clone(), pid, is_kill)),
                |_, _, _, _| {},
            );
        }
        assert_eq!(fired.len(), 1);

        // Violation clears.
        step_engine(
            &mut engine,
            &rules,
            &[],
            t0 + Duration::from_secs(25),
            |_| Ok(()),
            |r, _name, pid, is_kill| fired.push((r.id.clone(), pid, is_kill)),
            |_, _, _, _| {},
        );
        assert_eq!(fired.len(), 1);

        // Re-enters violation -> starts new episode, fires once after duration_secs.
        step_engine(
            &mut engine,
            &rules,
            &high_proc,
            t0 + Duration::from_secs(30),
            |_| Ok(()),
            |r, _name, pid, is_kill| fired.push((r.id.clone(), pid, is_kill)),
            |_, _, _, _| {},
        );
        assert_eq!(fired.len(), 1);
        step_engine(
            &mut engine,
            &rules,
            &high_proc,
            t0 + Duration::from_secs(36),
            |_| Ok(()),
            |r, _name, pid, is_kill| fired.push((r.id.clone(), pid, is_kill)),
            |_, _, _, _| {},
        );
        assert_eq!(fired.len(), 2);
    }

    #[test]
    fn kill_failure_is_reported_and_respects_retry_cooldown() {
        let mut engine = AutomationEngineState::new();
        let mut rule = make_rule("kill-cpu", "protected", "cpu", 50.0);
        rule.duration_secs = 5;
        rule.action = ACTION_KILL.to_string();
        let rules = vec![rule];

        let procs = vec![macmon_core::watcher::CachedProcessInfo {
            pid: 99,
            name: "protected".into(),
            exec_name: "protected".into(),
            cpu_pct: 90.0,
            start_time: 200,
            ..Default::default()
        }];
        let t0 = Instant::now();
        let mut kill_attempts = 0usize;
        let mut kill_successes = 0usize;
        let mut kill_failures = Vec::new();

        let step_at =
            |engine: &mut AutomationEngineState,
             secs: u64,
             kill_attempts: &mut usize,
             kill_successes: &mut usize,
             kill_failures: &mut Vec<(String, String, u32, String)>| {
                step_engine(
                    engine,
                    &rules,
                    &procs,
                    t0 + Duration::from_secs(secs),
                    |_| {
                        *kill_attempts += 1;
                        Err("operation not permitted".to_string())
                    },
                    |_, _, _, _| *kill_successes += 1,
                    |r, name, pid, err| {
                        kill_failures.push((r.id.clone(), name.to_string(), pid, err.to_string()))
                    },
                );
            };

        step_at(
            &mut engine,
            0,
            &mut kill_attempts,
            &mut kill_successes,
            &mut kill_failures,
        );
        assert_eq!(kill_attempts, 0);

        // Triggers first kill attempt -> fails, emits failure, starts 60s cooldown.
        step_at(
            &mut engine,
            6,
            &mut kill_attempts,
            &mut kill_successes,
            &mut kill_failures,
        );
        assert_eq!(kill_attempts, 1);
        assert_eq!(kill_successes, 0);
        assert_eq!(kill_failures.len(), 1);
        assert!(kill_failures[0].3.contains("operation not permitted"));

        // Inside retry cooldown -> must not spam kill attempts or failure alerts.
        step_at(
            &mut engine,
            12,
            &mut kill_attempts,
            &mut kill_successes,
            &mut kill_failures,
        );
        step_at(
            &mut engine,
            30,
            &mut kill_attempts,
            &mut kill_successes,
            &mut kill_failures,
        );
        assert_eq!(kill_attempts, 1);
        assert_eq!(kill_failures.len(), 1);

        // After 60s cooldown -> retries once.
        step_at(
            &mut engine,
            67,
            &mut kill_attempts,
            &mut kill_successes,
            &mut kill_failures,
        );
        assert_eq!(kill_attempts, 2);
        assert_eq!(kill_failures.len(), 2);
    }
}

/// Pure evaluation of which (rule_id, pid) pairs currently exceed thresholds.
fn process_violation_key(rule_id: &str, pid: u32, start_time: u64) -> (String, u32, u64) {
    (rule_id.to_string(), pid, start_time)
}

fn evaluate_rule_hits(
    rules: &[AutomationRule],
    procs: &[macmon_core::watcher::CachedProcessInfo],
) -> Vec<(AutomationRule, u32, String, f64, u64)> {
    let mut hits = Vec::new();
    for rule in rules {
        if !rule_is_evaluable(rule) {
            continue;
        }
        for proc in procs {
            if proc.name.contains(&rule.process_pattern)
                || proc.exec_name.contains(&rule.process_pattern)
            {
                let value = if rule.metric == METRIC_RAM {
                    (proc.memory_bytes as f64) / BYTES_PER_MB
                } else {
                    proc.cpu_pct as f64
                };
                if value > rule.threshold {
                    hits.push((
                        rule.clone(),
                        proc.pid,
                        proc.name.clone(),
                        value,
                        proc.start_time,
                    ));
                }
            }
        }
    }
    hits
}

#[derive(Default)]
struct AutomationEngineState {
    violations: HashMap<(String, u32, u64), Instant>,
    notified_alerts: HashSet<(String, u32, u64)>,
    kill_retry_after: HashMap<(String, u32, u64), Instant>,
}

impl AutomationEngineState {
    fn new() -> Self {
        Self::default()
    }
}

fn step_engine<K, N, E>(
    state: &mut AutomationEngineState,
    rules: &[AutomationRule],
    procs: &[macmon_core::watcher::CachedProcessInfo],
    now: Instant,
    mut kill_fn: K,
    mut notify_fn: N,
    mut kill_failed_fn: E,
) where
    K: FnMut(macmon_core::killer::KillIdentity) -> Result<(), String>,
    N: FnMut(&AutomationRule, &str, u32, bool),
    E: FnMut(&AutomationRule, &str, u32, &str),
{
    let hits = evaluate_rule_hits(rules, procs);
    let mut new_violations = HashMap::new();

    for (rule, pid, proc_name, _value, start_time) in hits {
        let key = process_violation_key(&rule.id, pid, start_time);
        let first_seen = state.violations.get(&key).copied().unwrap_or(now);
        new_violations.insert(key.clone(), first_seen);

        if now.duration_since(first_seen).as_secs() >= rule.duration_secs {
            if rule.action == ACTION_KILL {
                if let Some(&retry_at) = state.kill_retry_after.get(&key) {
                    if now < retry_at {
                        continue;
                    }
                }
                let expected = macmon_core::killer::KillIdentity {
                    pid,
                    start_time: Some(start_time),
                    name: Some(proc_name.clone()),
                    exe_path: None,
                };
                match kill_fn(expected) {
                    Ok(()) => {
                        notify_fn(&rule, &proc_name, pid, true);
                        new_violations.remove(&key);
                        state.kill_retry_after.remove(&key);
                    }
                    Err(err) => {
                        state.kill_retry_after.insert(
                            key,
                            now + Duration::from_secs(KILL_FAILURE_RETRY_COOLDOWN_SECS),
                        );
                        kill_failed_fn(&rule, &proc_name, pid, &err);
                    }
                }
            } else if !state.notified_alerts.contains(&key) {
                state.notified_alerts.insert(key);
                notify_fn(&rule, &proc_name, pid, false);
            }
        }
    }

    state
        .notified_alerts
        .retain(|k| new_violations.contains_key(k));
    state
        .kill_retry_after
        .retain(|k, _| new_violations.contains_key(k));
    state.violations = new_violations;
}

fn kill_failed_notification_body(locale: UiLocale, process: &str, pid: u32, err: &str) -> String {
    match locale {
        UiLocale::Es => format!("No se pudo terminar {} (PID {}): {}", process, pid, err),
        UiLocale::En => format!("Failed to kill {} (PID {}): {}", process, pid, err),
    }
}

/// Reclama el arranque del engine; llamadas repetidas son no-op (mismo
/// patrón que zombie_killer/plugins) (#332).
fn claim_engine_start(flag: &AtomicBool) -> bool {
    !flag.swap(true, Ordering::SeqCst)
}

/// Ejecuta un tick bajo catch_unwind: un panic evaluando reglas,
/// notificando o matando no debe matar el hilo del engine en silencio
/// (mismo patrón que zombie_killer) (#332).
fn run_guarded_tick(tick: impl FnOnce()) {
    if std::panic::catch_unwind(std::panic::AssertUnwindSafe(tick)).is_err() {
        tracing::error!("[automations] panic in engine tick; skipping this cycle");
    }
}

/// Intervalo del engine cacheado por (mtime, tamaño) del fichero de
/// preferencias: leer y parsear `preferences.json` en cada tick era I/O
/// innecesaria, pero el intervalo es un setting vivo (UI/AI patch), así
/// que solo se re-lee cuando el fichero cambia (#332).
struct AutomationIntervalCache {
    stamp: Option<(SystemTime, u64)>,
    interval_secs: u64,
}

impl AutomationIntervalCache {
    fn new() -> Self {
        Self {
            stamp: None,
            interval_secs: DEFAULT_AUTOMATION_INTERVAL_SECS,
        }
    }

    fn interval_secs(&mut self, settings_path: &std::path::Path) -> u64 {
        let stamp = std::fs::metadata(settings_path)
            .ok()
            .and_then(|meta| meta.modified().ok().map(|mtime| (mtime, meta.len())));
        if stamp != self.stamp {
            self.stamp = stamp;
            self.interval_secs = macmon_core::settings::read_settings_from(settings_path)
                .automation_interval_secs
                .unwrap_or(DEFAULT_AUTOMATION_INTERVAL_SECS);
        }
        self.interval_secs
    }
}

pub fn start_engine(app: AppHandle) {
    if !claim_engine_start(&ENGINE_STARTED) {
        return;
    }
    let _ = get_automation_rules(app.clone()); // Pre-load rules

    macmon_core::shutdown::spawn_worker(move || {
        let mut engine_state = AutomationEngineState::new();
        let mut interval_cache = AutomationIntervalCache::new();
        loop {
            let interval_secs =
                interval_cache.interval_secs(&macmon_core::settings::get_settings_path());
            // Cooperative shutdown (RunEvent::Exit): stop instead of
            // sleeping through the configured interval.
            if macmon_core::shutdown::sleep_interruptible(Duration::from_secs(interval_secs)) {
                break;
            }
            run_guarded_tick(|| run_automation_tick(&app, &mut engine_state));
        }
    });
}

fn run_automation_tick(app: &AppHandle, engine_state: &mut AutomationEngineState) {
    let rules = read_lock_or_recover(&get_rules()).clone();
    if rules.is_empty() {
        engine_state.violations.clear();
        engine_state.notified_alerts.clear();
        engine_state.kill_retry_after.clear();
        return;
    }

    let now = Instant::now();
    let procs = macmon_core::watcher::with_cached_state(|state| state.cached_process_info.clone());

    step_engine(
        engine_state,
        &rules,
        &procs,
        now,
        |expected| {
            macmon_core::killer::kill_process_identified(expected, &[])
                .map(|_| ())
                .map_err(|e| e.to_string())
        },
        |rule, proc_name, pid, is_kill| {
            if !crate::os_notification_allowed(crate::read_notification_level(app), is_kill) {
                return;
            }
            let locale = read_ui_locale(app);
            if let Err(e) = app
                .notification()
                .builder()
                .title(notification_title(locale, is_kill))
                .body(notification_body(
                    locale,
                    is_kill,
                    proc_name,
                    pid,
                    rule.threshold,
                    &rule.metric,
                ))
                .show()
            {
                tracing::warn!("[automations] notification show failed: {e}");
            }
        },
        |rule, proc_name, pid, err| {
            tracing::error!(
                rule_id = %rule.id,
                pid = pid,
                process = %proc_name,
                error = %err,
                "[automations] failed to kill process"
            );
            tracing::warn!(
                "[automations] failed to kill {} (PID {}) for rule {}: {}",
                proc_name,
                pid,
                rule.id,
                err
            );
            if let Err(e) = app.emit(
                "automation-kill-failed",
                serde_json::json!({
                    "rule_id": rule.id,
                    "pid": pid,
                    "process": proc_name,
                    "error": err,
                }),
            ) {
                tracing::debug!(error = %e, "emit automation-kill-failed failed");
            }
            if crate::os_notification_allowed(crate::read_notification_level(app), true) {
                let locale = read_ui_locale(app);
                if let Err(e) = app
                    .notification()
                    .builder()
                    .title(notification_title(locale, false))
                    .body(kill_failed_notification_body(locale, proc_name, pid, err))
                    .show()
                {
                    tracing::warn!("[automations] notification show failed: {e}");
                }
            }
        },
    );
}
