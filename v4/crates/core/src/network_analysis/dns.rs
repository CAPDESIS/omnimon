//! DNS reverse lookup cache and bounded concurrent hostname resolution.

#[cfg(any(target_os = "macos", target_os = "linux", target_os = "windows"))]
use super::wait_with_timeout;
use super::NetworkConnection;
use std::collections::{HashMap, HashSet};
use std::net::IpAddr;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{OnceLock, RwLock};
use std::time::{Duration, Instant};

// ---------------------------------------------------------------------------
// DNS reverse lookup with cache
// ---------------------------------------------------------------------------

/// TTL for DNS cache entries.
pub(super) const DNS_CACHE_TTL: Duration = Duration::from_secs(300);

/// Maximum concurrent DNS lookups.
pub(super) const DNS_MAX_CONCURRENT: usize = 10;

/// Maximum cached DNS entries. Past the cap, inserts evict the oldest
/// entries (expired first, then by age) so a long session with many
/// distinct peers cannot grow the cache without bound (#140).
pub(super) const DNS_MAX_ENTRIES: usize = 2048;

pub(super) struct DnsCacheEntry {
    pub(super) hostname: Option<String>,
    pub(super) resolved_at: Instant,
}

/// Thread-safe DNS cache with TTL-based expiration.
pub(super) struct DnsCache {
    pub(super) entries: RwLock<HashMap<IpAddr, DnsCacheEntry>>,
    /// IPs with a resolver thread currently in flight (singleflight, #140):
    /// repeat misses for the same IP reuse the pending lookup instead of
    /// spawning duplicate threads that burn concurrency slots.
    in_flight: RwLock<HashSet<IpAddr>>,
    /// Monotonic throttle anchor for [`Self::evict_expired`] (#165 H6):
    /// millis elapsed on `anchor` since construction (0 = "never
    /// evicted", so the first call always runs). `Instant` is used
    /// instead of `SystemTime`: a wall-clock step backwards must not
    /// saturate the elapsed check and freeze eviction throttled
    /// forever, and an unrepresentable timestamp must not stick at a
    /// `u64::MAX` sentinel. The `AtomicU64` + strong-CAS loop means a
    /// racing caller that loses simply skips this round; strong
    /// `compare_exchange` avoids weak's spurious failure on ARM.
    last_evict_ms: AtomicU64,
    /// `Instant` anchor for `last_evict_ms`: captured once at
    /// construction; every stamp is `anchor.elapsed()` in millis, so
    /// the throttle is immune to wall-clock changes. `pub(super)` so
    /// tests can age it deterministically.
    pub(super) anchor: Instant,
}

/// Minimum interval between unconditional evictions (#165 H6). Past
/// [`DNS_MAX_ENTRIES`] inserts still evict immediately (see `insert`).
/// `pub(super)` so tests can age the throttle anchor by this interval.
pub(super) const EVICT_MIN_INTERVAL: Duration = Duration::from_secs(30);

impl DnsCache {
    pub(super) fn new() -> Self {
        Self {
            entries: RwLock::new(HashMap::new()),
            in_flight: RwLock::new(HashSet::new()),
            last_evict_ms: AtomicU64::new(0),
            anchor: Instant::now(),
        }
    }

    /// Mark `ip` as resolving. Returns true only for the first caller:
    /// everyone else must reuse the pending lookup (singleflight).
    pub(super) fn try_mark_in_flight(&self, ip: &IpAddr) -> bool {
        self.in_flight
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .insert(*ip)
    }

    /// Resolve `ip` in the background unless a lookup for it is already pending
    /// (singleflight, #140). Returns false when no slot was free.
    fn start_lookup(&self, ip: IpAddr) -> bool {
        if !self.try_mark_in_flight(&ip) {
            return true;
        }
        let started = spawn_dns_lookup(ip);
        if !started {
            self.clear_in_flight(&ip);
        }
        started
    }

    pub(super) fn clear_in_flight(&self, ip: &IpAddr) {
        self.in_flight
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .remove(ip);
    }

    /// Look up a cached hostname. Returns `Some` if resolved, `None` if not
    /// in cache or expired. Expired entries trigger a background re-resolve.
    ///
    /// Private/reserved addresses never have a public PTR record, so they
    /// return immediately without spawning a resolver thread (#362).
    pub(super) fn lookup(&self, ip: &IpAddr) -> Option<String> {
        if is_private_ip(ip) {
            return None;
        }

        if let Ok(entries) = self.entries.read() {
            if let Some(entry) = entries.get(ip) {
                if entry.resolved_at.elapsed() < DNS_CACHE_TTL {
                    return entry.hostname.clone();
                }
            }
        }

        // Schedule background resolution. When saturated, a later miss retries.
        let _ = self.start_lookup(*ip);

        None
    }

    pub(super) fn insert(&self, ip: IpAddr, hostname: Option<String>) {
        if let Ok(mut entries) = self.entries.write() {
            entries.insert(
                ip,
                DnsCacheEntry {
                    hostname,
                    resolved_at: Instant::now(),
                },
            );
            if entries.len() > DNS_MAX_ENTRIES {
                // Bound the cache (#140): drop expired entries first, then
                // evict oldest-by-resolution until back under the cap.
                self.trim_to_cap_locked(&mut entries);
            }
        }
    }

    /// Evict expired entries to prevent unbounded growth.
    ///
    /// Throttled (#165 H6): `enqueue_dns_resolution` calls this on every
    /// watcher tick, so the O(n) retain under the write lock runs at
    /// most once per [`EVICT_MIN_INTERVAL`] — unless the cache is past
    /// [`DNS_MAX_ENTRIES`], in which case growth must be bounded right
    /// away (the same escape hatch `insert` already had). The first
    /// call on a fresh cache always runs (stamp 0).
    pub(super) fn evict_expired(&self) {
        // Monotonic millis since construction: `Instant` never goes
        // backwards, so a wall-clock step cannot saturate the elapsed
        // check and freeze throttling, and there is no `u64::MAX`
        // sentinel to stick on overflow (millis since boot, not epoch).
        let now_ms = u64::try_from(self.anchor.elapsed().as_millis()).unwrap_or(u64::MAX);
        let min_interval_ms = u64::try_from(EVICT_MIN_INTERVAL.as_millis()).unwrap_or(u64::MAX);
        // Strong CAS in a loop (no compare_exchange_weak: on ARM it may
        // fail spuriously even without a concurrent writer, which would
        // silently skip a legitimate evict round). Exactly one racing
        // caller wins the stamp and runs the retain; the others skip
        // this round entirely — unless over cap, where bounding growth
        // wins over the throttle (see below).
        let mut last = self.last_evict_ms.load(Ordering::SeqCst);
        let won_stamp = loop {
            if last != 0 && now_ms.saturating_sub(last) < min_interval_ms {
                break false; // throttled: someone evicted recently
            }
            match self.last_evict_ms.compare_exchange(
                last,
                now_ms,
                Ordering::SeqCst,
                Ordering::SeqCst,
            ) {
                Ok(_) => break true,
                Err(actual) => last = actual,
            }
        };
        if !won_stamp {
            // Fresh enough — unless the cache exceeded its cap, in
            // which case bounding growth wins over the throttle.
            let over_cap = self
                .entries
                .read()
                .map(|entries| entries.len() > DNS_MAX_ENTRIES)
                .unwrap_or(false);
            if !over_cap {
                return;
            }
        }
        if let Ok(mut entries) = self.entries.write() {
            if entries.len() > DNS_MAX_ENTRIES {
                // `trim_to_cap_locked` already retains expired
                // entries before evicting oldest ones, so a separate
                // retain here would be a duplicate O(n) pass; over-cap
                // rounds go straight to the trim (#165 H6).
                self.trim_to_cap_locked(&mut entries);
            } else {
                entries.retain(|_, entry| entry.resolved_at.elapsed() < DNS_CACHE_TTL * 2);
            }
        }
    }

    /// Trim `entries` (write lock already held) back under
    /// [`DNS_MAX_ENTRIES`]: drop expired entries first, then the
    /// oldest-by-resolution ones (#140). Shared by `insert` and the
    /// over-cap escape hatch in [`Self::evict_expired`].
    fn trim_to_cap_locked(&self, entries: &mut HashMap<IpAddr, DnsCacheEntry>) {
        entries.retain(|_, entry| entry.resolved_at.elapsed() < DNS_CACHE_TTL * 2);
        while entries.len() >= DNS_MAX_ENTRIES {
            let Some(oldest) = entries
                .iter()
                .min_by_key(|(_, entry)| entry.resolved_at)
                .map(|(key, _)| *key)
            else {
                break;
            };
            entries.remove(&oldest);
        }
    }
}

/// Global DNS cache instance.
static DNS_CACHE: OnceLock<DnsCache> = OnceLock::new();

pub(super) fn dns_cache() -> &'static DnsCache {
    DNS_CACHE.get_or_init(DnsCache::new)
}

/// Counter for active concurrent DNS lookups.
pub(super) static DNS_ACTIVE_LOOKUPS: AtomicUsize = AtomicUsize::new(0);

/// Tries to reserve one DNS concurrency slot without ever overshooting
/// the cap. Returns false when saturated (caller must not spawn work).
pub(super) fn try_acquire_dns_slot() -> bool {
    let mut current = DNS_ACTIVE_LOOKUPS.load(Ordering::SeqCst);
    loop {
        if current >= DNS_MAX_CONCURRENT {
            return false;
        }
        match DNS_ACTIVE_LOOKUPS.compare_exchange_weak(
            current,
            current + 1,
            Ordering::SeqCst,
            Ordering::SeqCst,
        ) {
            Ok(_) => return true,
            Err(actual) => current = actual,
        }
    }
}

/// Resolves `ip` on a background thread. The concurrency slot is acquired
/// BEFORE spawning (#165 H6): a saturated limiter must not spawn a thread per
/// distinct IP only for it to exit immediately. Returns false when no lookup
/// was started.
pub(super) fn spawn_dns_lookup(ip: IpAddr) -> bool {
    if !try_acquire_dns_slot() {
        return false;
    }
    let spawned = std::thread::Builder::new()
        .name("dns-resolve".into())
        .spawn(move || resolve_and_cache(ip));
    if spawned.is_err() {
        DNS_ACTIVE_LOOKUPS.fetch_sub(1, Ordering::SeqCst);
        return false;
    }
    true
}

/// Gives back the slot and the in-flight mark, also when the lookup panics:
/// otherwise that address would never be resolved again.
struct PendingLookup(IpAddr);

impl Drop for PendingLookup {
    fn drop(&mut self) {
        dns_cache().clear_in_flight(&self.0);
        DNS_ACTIVE_LOOKUPS.fetch_sub(1, Ordering::SeqCst);
    }
}

/// Runs the lookup assuming a slot is already held; always releases it.
fn resolve_and_cache(ip: IpAddr) {
    let _pending = PendingLookup(ip);
    let hostname = resolve_hostname_blocking(&ip);
    dns_cache().insert(ip, hostname);
}

/// Timeout for DNS reverse lookups.
const DNS_LOOKUP_TIMEOUT: Duration = Duration::from_secs(3);

/// Blocking DNS reverse lookup using the system resolver with timeout.
fn resolve_hostname_blocking(ip: &IpAddr) -> Option<String> {
    // Skip private/reserved IPs — they won't have public PTR records
    if is_private_ip(ip) {
        return None;
    }

    #[cfg(any(target_os = "macos", target_os = "linux"))]
    {
        resolve_hostname_unix(ip)
    }

    #[cfg(target_os = "windows")]
    {
        resolve_hostname_windows(ip)
    }

    #[cfg(not(any(target_os = "macos", target_os = "linux", target_os = "windows")))]
    {
        None
    }
}

/// Check if an IP is in a private/reserved range (no PTR records expected).
pub(super) fn is_private_ip(ip: &IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => {
            v4.is_private()
                || v4.is_loopback()
                || v4.is_link_local()
                || v4.is_broadcast()
                || v4.is_multicast()
                || v4.octets()[0] == 0 // 0.0.0.0/8 (incluye la wildcard 0.0.0.0)
        }
        IpAddr::V6(v6) => {
            let segs = v6.segments();
            v6.is_loopback()
                || v6.is_unspecified() // ::
                || v6.is_multicast() // ff00::/8
                || (segs[0] & 0xfe00) == 0xfc00 // fc00::/7 unique local
                || (segs[0] & 0xffc0) == 0xfe80 // fe80::/10 link local
        }
    }
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
fn resolve_hostname_unix(ip: &IpAddr) -> Option<String> {
    use std::process::Command;

    // Locate the `host` command — absolute paths for security
    let host_bin = if std::path::Path::new("/usr/bin/host").exists() {
        "/usr/bin/host"
    } else if std::path::Path::new("/usr/local/bin/host").exists() {
        "/usr/local/bin/host"
    } else {
        return None;
    };

    let child = Command::new(host_bin)
        // -W 2: timeout 2 seconds for the DNS query itself
        .args(["-W", "2", &ip.to_string()])
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .spawn()
        .ok()?;

    let output = wait_with_timeout(child, DNS_LOOKUP_TIMEOUT).ok()?;

    if !output.status.success() {
        return None;
    }

    let text = String::from_utf8_lossy(&output.stdout);
    // "1.2.3.4.in-addr.arpa domain name pointer hostname.example.com."
    for line in text.lines() {
        if let Some(ptr) = line.split("domain name pointer ").nth(1) {
            let hostname = ptr.trim_end_matches('.').to_string();
            if !hostname.is_empty() && hostname.len() < 256 {
                return Some(hostname);
            }
        }
    }

    None
}

#[cfg(any(target_os = "windows", test))]
pub(super) fn parse_nslookup_hostname(text: &str) -> Option<String> {
    const NAME_LABELS: &[&str] = &["name:", "nombre:", "nom:", "nome:"];
    for line in text.lines() {
        let trimmed = line.trim();
        let lower = trimmed.to_ascii_lowercase();
        for label in NAME_LABELS {
            if lower.starts_with(label) {
                let value = trimmed[label.len()..].trim();
                if !value.is_empty() && value.len() < 256 {
                    return Some(value.to_string());
                }
            }
        }
    }
    None
}

#[cfg(target_os = "windows")]
fn resolve_hostname_windows(ip: &IpAddr) -> Option<String> {
    use std::os::windows::process::CommandExt;
    use std::process::Command;

    const CREATE_NO_WINDOW: u32 = 0x08000000;

    let child = Command::new("nslookup")
        .arg(ip.to_string())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .creation_flags(CREATE_NO_WINDOW)
        .spawn()
        .ok()?;

    let output = wait_with_timeout(child, DNS_LOOKUP_TIMEOUT).ok()?;

    let text = String::from_utf8_lossy(&output.stdout);
    parse_nslookup_hostname(&text)
}

/// Bulk-resolve hostnames for a list of connections. Enqueues unknown IPs
/// for background resolution and returns immediately.
pub fn enqueue_dns_resolution(connections: &[NetworkConnection]) {
    for conn in connections {
        if conn.remote_hostname.is_none() && !is_private_ip(&conn.remote_addr) {
            let ip = conn.remote_addr;
            // Check if already cached
            if let Ok(entries) = dns_cache().entries.read() {
                if entries.contains_key(&ip) {
                    continue;
                }
            }
            // Saturated: the remaining addresses are retried next tick.
            if !dns_cache().start_lookup(ip) {
                break;
            }
        }
    }

    // Periodically evict stale cache entries
    dns_cache().evict_expired();
}
