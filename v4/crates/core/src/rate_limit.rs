//! Token Bucket rate limiter for IPC command protection.
//!
//! Prevents internal DDoS from rapid frontend invocations by throttling
//! critical commands (kill_process, AI calls, browser control).

use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

/// Per-bucket configuration: how many tokens and the refill rate.
#[derive(Debug, Clone, Copy)]
pub struct BucketConfig {
    /// Maximum number of tokens the bucket can hold.
    pub capacity: u32,
    /// Tokens added per second (fractional via integer math).
    pub refill_per_sec: f64,
}

impl BucketConfig {
    pub const fn new(capacity: u32, refill_per_sec: f64) -> Self {
        Self {
            capacity,
            refill_per_sec,
        }
    }
}

/// Predefined rate limit profiles for different IPC command categories.
pub mod profiles {
    use super::BucketConfig;

    /// Destructive actions: kill_process, kill_processes.
    /// 10 kills burst, refills at 5/sec — generous enough for AI batch kills
    /// and user-initiated multi-kills without silently blocking.
    pub const KILL: BucketConfig = BucketConfig::new(10, 5.0);

    /// AI calls: analyze_processes, analyze_context, ai_chat, validate_api_key.
    /// 10 calls burst, refills at 2/sec — interactive chat needs headroom.
    pub const AI: BucketConfig = BucketConfig::new(10, 2.0);

    /// Browser control: close_browser_tab, focus_browser_tab.
    /// 30 actions burst, refills at 10/sec — closing all tabs in a browser
    /// can easily exceed the old limit of 10.
    pub const BROWSER: BucketConfig = BucketConfig::new(30, 10.0);

    /// Cloud/config operations: save_ai_config, save_cloud_key.
    /// 5 operations burst, refills at 2/sec.
    pub const CONFIG: BucketConfig = BucketConfig::new(5, 2.0);
}

#[derive(Debug)]
struct TokenBucket {
    tokens: f64,
    capacity: u32,
    refill_per_sec: f64,
    last_refill: Instant,
}

impl TokenBucket {
    fn new(config: &BucketConfig) -> Self {
        Self {
            tokens: config.capacity as f64,
            capacity: config.capacity,
            refill_per_sec: config.refill_per_sec,
            last_refill: Instant::now(),
        }
    }

    /// Try to consume one token. Returns `true` if allowed, `false` if rate-limited.
    fn try_acquire(&mut self) -> bool {
        self.refill();
        if self.tokens >= 1.0 {
            self.tokens -= 1.0;
            true
        } else {
            false
        }
    }

    fn refill(&mut self) {
        let now = Instant::now();
        let elapsed = now.duration_since(self.last_refill).as_secs_f64();
        if elapsed > 0.0 {
            self.tokens = (self.tokens + elapsed * self.refill_per_sec).min(self.capacity as f64);
            self.last_refill = now;
        }
    }
}

static RATE_LIMITERS: OnceLock<Mutex<HashMap<&'static str, TokenBucket>>> = OnceLock::new();

fn limiters() -> &'static Mutex<HashMap<&'static str, TokenBucket>> {
    RATE_LIMITERS.get_or_init(|| Mutex::new(HashMap::new()))
}

/// Check if a command is allowed under its rate limit.
///
/// Returns `Ok(())` if the command is allowed, or `Err(message)` if rate-limited.
/// The bucket is created on first use with the given config.
pub fn check_rate_limit(bucket_name: &'static str, config: &BucketConfig) -> Result<(), String> {
    let mut guard = limiters()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());

    let bucket = guard
        .entry(bucket_name)
        .or_insert_with(|| TokenBucket::new(config));

    if bucket.try_acquire() {
        Ok(())
    } else {
        tracing::warn!(
            "[rate-limit] REJECTED '{}' — tokens exhausted (capacity={}, refill={}/s)",
            bucket_name,
            bucket.capacity,
            bucket.refill_per_sec,
        );
        Err(format!(
            "Rate limited: too many '{}' requests. Please wait before retrying.",
            bucket_name
        ))
    }
}

/// Reset all rate limiters. Useful for testing.
#[cfg(test)]
pub fn reset_all() {
    if let Ok(mut guard) = limiters().lock() {
        guard.clear();
    }
    if let Ok(mut guard) = daily_limiters().lock() {
        guard.clear();
    }
}

// =============================================================================
// Daily limit (cost containment, not DDoS protection).
// =============================================================================

/// Fallback cap when no user-configured limit is available. Chosen to be
/// generous for interactive use (about 8 calls/hour continuous) yet bounded
/// enough to protect against a runaway loop burning tokens on a paid LLM
/// provider overnight.
pub const DEFAULT_AI_DAILY_LIMIT: u32 = 200;

/// Per-UTC-day call counter. Complements [`TokenBucket`]: the token bucket
/// prevents *bursts* (e.g. a loop hitting the API 100x in one second), and
/// the daily bucket caps *total cost per day*. Both fire independently.
///
/// The counter resets when the UTC day index advances. Counters are
/// persisted to `daily_limits.json` (see [`check_daily_limit`]) so a
/// restart does not refund today's budget: a runaway loop cannot bypass the
/// daily cost cap by relaunching the app (#140). The token bucket still bounds
/// bursts. Days are UTC, so time zones and daylight saving never move the reset.
#[derive(Debug)]
pub struct DailyBucket {
    count: u32,
    limit: u32,
    day_index: u64,
}

impl DailyBucket {
    pub const fn new(limit: u32) -> Self {
        Self {
            count: 0,
            limit,
            day_index: 0,
        }
    }

    fn current_day_index() -> u64 {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs() / 86_400)
            .unwrap_or(0)
    }

    /// Take over a persisted counter when it knows of more spending than this
    /// bucket (a restart, or another process using the same file).
    fn merge(&mut self, stored: StoredDailyCount, today: u64) {
        let ours = self.counter().on_day(today);
        let theirs = stored.on_day(today);
        let merged = if (theirs.day_index, theirs.count) > (ours.day_index, ours.count) {
            theirs
        } else {
            ours
        };
        self.day_index = merged.day_index;
        self.count = merged.count;
    }

    fn counter(&self) -> StoredDailyCount {
        StoredDailyCount {
            day_index: self.day_index,
            count: self.count,
        }
    }

    /// Try to consume one call. Returns `true` if allowed, `false` if the
    /// daily limit has been reached. The counter resets when the UTC day
    /// index advances (so the first call after midnight UTC always
    /// succeeds if the limit is >= 1), never when the clock goes back.
    pub fn try_acquire(&mut self, effective_limit: u32) -> bool {
        self.try_acquire_on(effective_limit, Self::current_day_index())
    }

    fn try_acquire_on(&mut self, effective_limit: u32, today: u64) -> bool {
        let current = self.counter().on_day(today);
        self.day_index = current.day_index;
        self.count = current.count;
        if effective_limit == 0 {
            return true;
        }
        if self.count < effective_limit {
            self.count += 1;
            self.limit = effective_limit;
            true
        } else {
            // Do not clobber an established positive limit when a caller
            // with a tighter cap is rejected (#165 H9); only initialize it
            // if the bucket was hydrated via `daily_usage` with limit 0.
            if self.limit == 0 {
                self.limit = effective_limit;
            }
            false
        }
    }

    /// Returns `(used_today, configured_limit)`. If the day rolled over,
    /// `used_today` is reported as 0 even before the next `try_acquire`.
    pub fn snapshot(&self) -> (u32, u32) {
        let current = self.counter().on_day(Self::current_day_index());
        (current.count, self.limit)
    }
}

static DAILY_LIMITERS: OnceLock<Mutex<HashMap<&'static str, DailyBucket>>> = OnceLock::new();

fn daily_limiters() -> &'static Mutex<HashMap<&'static str, DailyBucket>> {
    DAILY_LIMITERS.get_or_init(|| Mutex::new(HashMap::new()))
}

/// On-disk shape of one persisted daily counter.
#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
struct StoredDailyCount {
    day_index: u64,
    count: u32,
}

impl StoredDailyCount {
    /// The same counter as seen on `today`. Only a later day renews the budget.
    /// A counter dated tomorrow (the clock was set back) stays as it is, so
    /// moving the clock back and forth refunds nothing; one dated further ahead
    /// comes from a wrong clock and is brought back to today with its count,
    /// otherwise the budget would not renew until that date.
    fn on_day(self, today: u64) -> Self {
        if self.day_index < today {
            Self {
                day_index: today,
                count: 0,
            }
        } else if self.day_index > today.saturating_add(1) {
            Self {
                day_index: today,
                count: self.count,
            }
        } else {
            self
        }
    }
}

fn daily_limits_path() -> PathBuf {
    crate::settings::omnimon_data_dir().join("daily_limits.json")
}

/// Load persisted counters. A missing file yields an empty map; a corrupt
/// file also yields empty (with a warning): the next successful consume
/// rewrites it atomically. Losing a corrupt counter file degrades to the
/// pre-persistence behavior instead of wedging the limiter.
fn load_daily_counts(path: &Path) -> BTreeMap<String, StoredDailyCount> {
    match std::fs::read(path) {
        Ok(bytes) => match serde_json::from_slice(&bytes) {
            Ok(parsed) => parsed,
            Err(err) => {
                tracing::warn!(
                    path = %path.display(),
                    error = %err,
                    "daily rate-limit counters file is corrupt; starting from zero"
                );
                BTreeMap::new()
            }
        },
        Err(_) => BTreeMap::new(),
    }
}

fn save_daily_counts(
    path: &Path,
    counts: &BTreeMap<String, StoredDailyCount>,
) -> Result<(), String> {
    let bytes = serde_json::to_vec(counts).map_err(|e| e.to_string())?;
    if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
        crate::secure_fs::create_private_dir(parent).map_err(|e| e.to_string())?;
    }
    crate::secure_fs::write_atomic(path, &bytes).map_err(|e| e.to_string())
}

/// Check whether a command is within its daily budget.
///
/// `effective_limit` is the per-call cap from user settings (e.g. 200).
/// Passing 0 disables the daily check entirely (the limit becomes
/// unenforceable and every call is allowed), which lets the UI offer an
/// explicit "unlimited" mode for offline providers like Ollama.
pub fn check_daily_limit(bucket_name: &'static str, effective_limit: u32) -> Result<(), String> {
    check_daily_limit_at(&daily_limits_path(), bucket_name, effective_limit)
}

fn check_daily_limit_at(
    path: &Path,
    bucket_name: &'static str,
    effective_limit: u32,
) -> Result<(), String> {
    if effective_limit == 0 {
        return Ok(());
    }
    let mut guard = daily_limiters()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let bucket = guard
        .entry(bucket_name)
        .or_insert_with(|| DailyBucket::new(effective_limit));
    // Read the file on every consume: it holds today's spend after a restart
    // (#140), the spend of any other process, and the other buckets.
    let mut counts = load_daily_counts(path);
    if let Some(stored) = counts.get(bucket_name) {
        bucket.merge(*stored, DailyBucket::current_day_index());
    }
    if bucket.try_acquire(effective_limit) {
        // Persist while still holding the lock, on purpose: the write is a
        // short atomic rename (0600 + fsync) of a tiny file, and dropping
        // the lock first would let a concurrent consume persist a stale
        // snapshot over a fresher one, losing an increment. The calls this
        // protects are LLM requests; the lock hold is noise next to them.
        counts.insert(bucket_name.to_string(), bucket.counter());
        if let Err(err) = save_daily_counts(path, &counts) {
            tracing::warn!(
                path = %path.display(),
                error = %err,
                "failed to persist daily rate-limit counters; in-memory counters remain authoritative this session"
            );
        }
        Ok(())
    } else {
        let (used, _stored_limit) = bucket.snapshot();
        Err(format!(
            "Daily AI call limit reached ({used}/{effective_limit}). Raise ai_daily_limit in settings or wait until UTC midnight to continue."
        ))
    }
}

/// Read of a daily bucket that spends nothing, useful for UIs that want to
/// show "X / Y calls today". The first read of a session comes from disk.
pub fn daily_usage(bucket_name: &'static str) -> (u32, u32) {
    daily_usage_at(&daily_limits_path(), bucket_name)
}

fn daily_usage_at(path: &Path, bucket_name: &'static str) -> (u32, u32) {
    let mut guard = daily_limiters()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    guard
        .entry(bucket_name)
        .or_insert_with(|| {
            let mut bucket = DailyBucket::new(0);
            if let Some(stored) = load_daily_counts(path).get(bucket_name) {
                bucket.merge(*stored, DailyBucket::current_day_index());
            }
            bucket
        })
        .snapshot()
}

#[cfg(test)]
mod tests {
    use super::*;

    const TEST_BUCKET: BucketConfig = BucketConfig::new(3, 100.0);

    /// Serializes the burst-bucket tests: they all share the process-global
    /// limiter maps and call `reset_all()`, which would wipe buckets out
    /// from under parallel peers (e.g. a `reset_all()` landing between the
    /// two `check_rate_limit` calls of `refills_over_time` recreates the
    /// bucket at full capacity and fails the `is_err()` assertion).
    /// The daily-bucket tests below avoid this with unique bucket names.
    static BURST_TEST_LOCK: Mutex<()> = Mutex::new(());

    #[test]
    fn allows_requests_within_capacity() {
        let _burst_guard = BURST_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        reset_all();
        assert!(check_rate_limit("test_cap", &TEST_BUCKET).is_ok());
        assert!(check_rate_limit("test_cap", &TEST_BUCKET).is_ok());
        assert!(check_rate_limit("test_cap", &TEST_BUCKET).is_ok());
    }

    #[test]
    fn rejects_after_capacity_exhausted() {
        let _burst_guard = BURST_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        reset_all();
        let config = BucketConfig::new(2, 0.0); // no refill
        assert!(check_rate_limit("test_exhaust", &config).is_ok());
        assert!(check_rate_limit("test_exhaust", &config).is_ok());
        let result = check_rate_limit("test_exhaust", &config);
        assert!(result.is_err());
        assert!(result.unwrap_err().contains("Rate limited"));
    }

    #[test]
    fn separate_buckets_are_independent() {
        let _burst_guard = BURST_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        reset_all();
        let config = BucketConfig::new(1, 0.0);
        assert!(check_rate_limit("bucket_a", &config).is_ok());
        assert!(check_rate_limit("bucket_b", &config).is_ok());
        // bucket_a exhausted but bucket_b still works
        assert!(check_rate_limit("bucket_a", &config).is_err());
        // bucket_b also exhausted now
        assert!(check_rate_limit("bucket_b", &config).is_err());
    }

    #[test]
    fn refills_over_time() {
        let _burst_guard = BURST_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        reset_all();
        let config = BucketConfig::new(1, 1000.0); // fast refill for test
        assert!(check_rate_limit("test_refill", &config).is_ok());
        assert!(check_rate_limit("test_refill", &config).is_err());
        // Wait for refill
        std::thread::sleep(std::time::Duration::from_millis(10));
        assert!(check_rate_limit("test_refill", &config).is_ok());
    }

    #[test]
    fn does_not_exceed_capacity_on_long_wait() {
        let _burst_guard = BURST_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        reset_all();
        let config = BucketConfig::new(2, 50.0);
        // Exhaust all tokens
        assert!(check_rate_limit("test_cap_max", &config).is_ok());
        assert!(check_rate_limit("test_cap_max", &config).is_ok());
        assert!(check_rate_limit("test_cap_max", &config).is_err());

        // Long wait — should refill to capacity, not beyond
        std::thread::sleep(std::time::Duration::from_millis(100));
        assert!(check_rate_limit("test_cap_max", &config).is_ok());
        assert!(check_rate_limit("test_cap_max", &config).is_ok());
        // Should be at 0 now, even if we waited long enough for >2 refills
        assert!(check_rate_limit("test_cap_max", &config).is_err());
    }

    #[test]
    fn error_message_contains_bucket_name() {
        let _burst_guard = BURST_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        reset_all();
        let config = BucketConfig::new(0, 0.0);
        let err = check_rate_limit("my_command", &config).unwrap_err();
        assert!(err.contains("my_command"));
    }

    // --- Daily bucket ---

    // NOTE on test isolation: these tests deliberately avoid calling
    // `reset_all()` because it is shared across every parallel test in
    // the file. Each daily-bucket test uses a unique bucket name instead,
    // which provides the same isolation without racing against peer tests
    // that also wipe the global map.

    /// Unique temp path per daily test so persistence never touches the
    /// real `daily_limits.json` and parallel tests stay isolated.
    fn daily_test_path(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("omnimon-daily-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("create daily test temp dir");
        dir.join("daily_limits.json")
    }

    #[test]
    fn daily_bucket_allows_up_to_limit() {
        let path = daily_test_path("allows");
        assert!(check_daily_limit_at(&path, "daily_allows_up_to_limit", 3).is_ok());
        assert!(check_daily_limit_at(&path, "daily_allows_up_to_limit", 3).is_ok());
        assert!(check_daily_limit_at(&path, "daily_allows_up_to_limit", 3).is_ok());
        // 4th call in the same UTC day must be rejected.
        let err = check_daily_limit_at(&path, "daily_allows_up_to_limit", 3).unwrap_err();
        assert!(err.contains("Daily AI call limit reached"));
        assert!(err.contains("3/3"));
    }

    #[test]
    fn daily_bucket_zero_limit_means_unlimited() {
        // Useful for Ollama users: the daily cap is off because there is no
        // per-call cost. Burst bucket still protects against runaway loops.
        let path = daily_test_path("zero");
        for _ in 0..100 {
            assert!(check_daily_limit_at(&path, "daily_zero_limit_unlimited", 0).is_ok());
        }
    }

    #[test]
    fn daily_usage_reports_counter_and_limit() {
        let path = daily_test_path("usage");
        let _ = check_daily_limit_at(&path, "daily_usage_reports", 10);
        let _ = check_daily_limit_at(&path, "daily_usage_reports", 10);
        let (used, limit) = daily_usage("daily_usage_reports");
        assert_eq!(used, 2);
        assert_eq!(limit, 10);
    }

    #[test]
    fn daily_counts_survive_simulated_restart() {
        // #140: a restart must not refund today's budget. Simulate it by
        // dropping the in-memory bucket and re-checking against the same
        // persisted file.
        let path = daily_test_path("restart");
        assert!(check_daily_limit_at(&path, "restart_bucket", 3).is_ok());
        assert!(check_daily_limit_at(&path, "restart_bucket", 3).is_ok());
        daily_limiters()
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .remove("restart_bucket");
        // The UI shows the spend before the first call of the new session.
        assert_eq!(daily_usage_at(&path, "restart_bucket").0, 2);
        // Hydrated from disk: one more call fits, the next is rejected.
        assert!(check_daily_limit_at(&path, "restart_bucket", 3).is_ok());
        let err = check_daily_limit_at(&path, "restart_bucket", 3).unwrap_err();
        assert!(err.contains("3/3"), "expected persisted count, got: {err}");
    }

    #[test]
    fn daily_counts_stale_day_is_ignored() {
        let path = daily_test_path("stale");
        let stale = BTreeMap::from([(
            "stale_bucket".to_string(),
            StoredDailyCount {
                day_index: DailyBucket::current_day_index().saturating_sub(1),
                count: 10,
            },
        )]);
        save_daily_counts(&path, &stale).expect("seed stale counts");
        // Yesterday's exhausted budget must not block today.
        assert!(check_daily_limit_at(&path, "stale_bucket", 10).is_ok());
        let (used, _) = daily_usage("stale_bucket");
        assert_eq!(used, 1);
    }

    #[test]
    fn moving_the_clock_back_refunds_nothing() {
        let mut bucket = DailyBucket::new(2);
        assert!(bucket.try_acquire_on(2, 100));
        assert!(bucket.try_acquire_on(2, 100));
        assert!(!bucket.try_acquire_on(2, 99), "one day back");
        assert!(!bucket.try_acquire_on(2, 100), "and forward again");
        assert!(bucket.try_acquire_on(2, 101), "a new day renews it");
    }

    #[test]
    fn a_counter_dated_far_ahead_keeps_its_count_and_renews_tomorrow() {
        let mut bucket = DailyBucket::new(2);
        bucket.merge(
            StoredDailyCount {
                day_index: 5_000,
                count: 2,
            },
            100,
        );
        assert!(!bucket.try_acquire_on(2, 100));
        assert!(bucket.try_acquire_on(2, 101));
    }

    #[test]
    fn spend_and_buckets_of_another_process_are_kept() {
        let path = daily_test_path("shared");
        assert!(check_daily_limit_at(&path, "shared_bucket", 5).is_ok());
        let day_index = DailyBucket::current_day_index();
        let others = BTreeMap::from([
            (
                "shared_bucket".to_string(),
                StoredDailyCount {
                    day_index,
                    count: 5,
                },
            ),
            (
                "foreign_bucket".to_string(),
                StoredDailyCount {
                    day_index,
                    count: 7,
                },
            ),
        ]);
        save_daily_counts(&path, &others).expect("seed foreign counts");
        assert!(check_daily_limit_at(&path, "shared_bucket", 5).is_err());
        assert!(check_daily_limit_at(&path, "shared_bucket", 6).is_ok());
        let loaded = load_daily_counts(&path);
        assert_eq!(loaded["shared_bucket"].count, 6);
        assert_eq!(loaded["foreign_bucket"].count, 7);
    }

    #[test]
    fn daily_counts_corrupt_file_starts_empty() {
        let path = daily_test_path("corrupt");
        std::fs::write(&path, b"this is not json").expect("seed corrupt file");
        assert!(check_daily_limit_at(&path, "corrupt_bucket", 2).is_ok());
        // The next successful consume rewrites valid JSON.
        let loaded = load_daily_counts(&path);
        assert_eq!(loaded.get("corrupt_bucket").map(|s| s.count), Some(1));
    }

    #[test]
    fn daily_usage_of_unknown_bucket_is_zero() {
        let (used, limit) = daily_usage("daily_never_touched_sentinel");
        assert_eq!(used, 0);
        assert_eq!(limit, 0);
    }

    #[test]
    fn daily_bucket_tracks_day_rollover_logic() {
        // Directly exercise the struct to avoid depending on the real clock.
        let mut bucket = DailyBucket::new(2);
        bucket.day_index = DailyBucket::current_day_index();
        assert!(bucket.try_acquire(2));
        assert!(bucket.try_acquire(2));
        assert!(!bucket.try_acquire(2));
        // Simulate a day rollover — counter must reset.
        bucket.day_index = bucket.day_index.saturating_sub(1);
        assert!(bucket.try_acquire(2));
        let (used, limit) = bucket.snapshot();
        assert_eq!(used, 1);
        assert_eq!(limit, 2);
    }

    #[test]
    fn daily_limit_rejection_does_not_clobber_existing_positive_limit() {
        let _burst_guard = BURST_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let path = daily_test_path("no_clobber");
        assert!(check_daily_limit_at(&path, "daily_no_clobber", 200).is_ok());
        assert!(check_daily_limit_at(&path, "daily_no_clobber", 200).is_ok());
        let err = check_daily_limit_at(&path, "daily_no_clobber", 2).unwrap_err();
        assert!(err.contains("2/2"), "expected caller cap in error: {err}");
        // Stored bucket limit must remain 200, not silently shrink to 2.
        assert_eq!(daily_usage_at(&path, "daily_no_clobber"), (2, 200));
        // Zero limit (unlimited / Ollama) must leave both count and limit untouched.
        assert!(check_daily_limit_at(&path, "daily_no_clobber", 0).is_ok());
        assert_eq!(daily_usage_at(&path, "daily_no_clobber"), (2, 200));
    }

    #[test]
    fn daily_bucket_try_acquire_zero_preserves_count_and_limit() {
        let mut bucket = DailyBucket::new(200);
        assert!(bucket.try_acquire_on(200, 100));
        assert!(bucket.try_acquire_on(0, 100));
        assert_eq!(bucket.count, 1);
        assert_eq!(bucket.limit, 200);
    }

    #[test]
    fn daily_limit_hydrates_limit_when_bucket_was_only_read_via_usage() {
        let _burst_guard = BURST_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let path = daily_test_path("hydrate_limit");
        let day_index = DailyBucket::current_day_index();
        let seeded = BTreeMap::from([(
            "daily_hydrate_limit".to_string(),
            StoredDailyCount {
                day_index,
                count: 3,
            },
        )]);
        save_daily_counts(&path, &seeded).expect("seed counts");
        assert_eq!(daily_usage_at(&path, "daily_hydrate_limit"), (3, 0));
        let err = check_daily_limit_at(&path, "daily_hydrate_limit", 3).unwrap_err();
        assert!(err.contains("3/3"), "got: {err}");
        assert_eq!(daily_usage_at(&path, "daily_hydrate_limit"), (3, 3));
    }

    #[test]
    fn default_ai_daily_limit_is_non_trivial() {
        const {
            assert!(DEFAULT_AI_DAILY_LIMIT >= 50);
            assert!(DEFAULT_AI_DAILY_LIMIT <= 10_000);
        }
    }

    #[test]
    fn predefined_profiles_have_sane_values() {
        const {
            assert!(profiles::KILL.capacity > 0);
            assert!(profiles::KILL.refill_per_sec > 0.0);
            assert!(profiles::AI.capacity > 0);
            assert!(profiles::AI.refill_per_sec > 0.0);
            assert!(profiles::BROWSER.capacity > 0);
            assert!(profiles::BROWSER.refill_per_sec > 0.0);
            assert!(profiles::CONFIG.capacity > 0);
            assert!(profiles::CONFIG.refill_per_sec > 0.0);
        }
    }
}
