use crate::network::{NetworkFlowSample, ProcessConnectionEvent};
use regex::{Regex, RegexBuilder};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet, VecDeque};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
use std::sync::{Arc, Mutex, OnceLock, RwLock};

pub type NetworkSnapshot = NetworkFlowSample;

const REQUIRED_CONSECUTIVE_MATCHES: u32 = 3;

pub const MAX_ALERT_RULES: usize = 256;
pub const MAX_ALERT_PATTERNS: usize = 10;
pub const MAX_ALERT_PATTERN_LEN: usize = 200;
const MAX_ALERT_ID_LEN: usize = 64;
const MAX_ALERT_NAME_LEN: usize = 120;
const MAX_ALERT_PROCESS_LEN: usize = 120;
const MAX_ALERT_COOLDOWN_SECS: u32 = 86_400;
const MAX_ALERT_THRESHOLD: f64 = 1_000_000.0;
const MAX_ALERT_PORTS: usize = 1024;
const MAX_ALERT_CONNECTIONS: usize = 1_000_000;
const REGEX_SIZE_LIMIT: usize = 1 << 20;
const REGEX_CACHE_CAP: usize = 256;

fn compile_alert_pattern(pattern: &str) -> Result<Regex, String> {
    RegexBuilder::new(pattern)
        .size_limit(REGEX_SIZE_LIMIT)
        .build()
        .map_err(|e| format!("invalid regex: {e}"))
}

/// Compile-once cache so the watcher does not rebuild every pattern on each
/// 3s tick. Invalid patterns are cached as `None`.
fn cached_pattern(pattern: &str) -> Option<Arc<Regex>> {
    static CACHE: OnceLock<Mutex<HashMap<String, Option<Arc<Regex>>>>> = OnceLock::new();
    let cache = CACHE.get_or_init(|| Mutex::new(HashMap::new()));
    let mut guard = cache.lock().ok()?;
    if let Some(hit) = guard.get(pattern) {
        return hit.clone();
    }
    if guard.len() >= REGEX_CACHE_CAP {
        guard.clear();
    }
    let compiled = compile_alert_pattern(pattern).ok().map(Arc::new);
    guard.insert(pattern.to_string(), compiled.clone());
    compiled
}

fn check_len(label: &str, value: &str, min: usize, max: usize) -> Result<(), String> {
    let len = value.trim().chars().count();
    if len < min || value.chars().count() > max {
        return Err(format!("{label} must be {min}..={max} characters"));
    }
    Ok(())
}

/// Validate a rule set before it becomes active. Mirrors the frontend checks
/// so a direct IPC/CLI call cannot bypass them.
pub fn validate_rules(rules: &[NetworkAlertRule]) -> Result<(), String> {
    if rules.len() > MAX_ALERT_RULES {
        return Err(format!("too many rules (max {MAX_ALERT_RULES})"));
    }
    for rule in rules {
        check_len("rule id", &rule.id, 1, MAX_ALERT_ID_LEN)?;
        check_len("rule name", &rule.name, 1, MAX_ALERT_NAME_LEN)?;
        if rule.cooldown_seconds > MAX_ALERT_COOLDOWN_SECS {
            return Err(format!(
                "cooldown_seconds must be <= {MAX_ALERT_COOLDOWN_SECS}"
            ));
        }
        match &rule.condition {
            AlertCondition::HighBandwidth {
                threshold_mbps,
                process,
                ..
            } => {
                if !threshold_mbps.is_finite()
                    || *threshold_mbps < 0.0
                    || *threshold_mbps > MAX_ALERT_THRESHOLD
                {
                    return Err("threshold_mbps must be finite in 0..=1000000".to_string());
                }
                if let Some(p) = process {
                    check_len("process", p, 0, MAX_ALERT_PROCESS_LEN)?;
                }
            }
            AlertCondition::NewExternalConnection { .. } => {}
            AlertCondition::UnusualPort { suspicious_ports } => {
                if suspicious_ports.len() > MAX_ALERT_PORTS {
                    return Err(format!("too many ports (max {MAX_ALERT_PORTS})"));
                }
            }
            AlertCondition::ProcessNetworkSpike {
                process_name,
                multiplier,
            } => {
                check_len("process_name", process_name, 1, MAX_ALERT_PROCESS_LEN)?;
                if !multiplier.is_finite()
                    || *multiplier <= 0.0
                    || *multiplier > MAX_ALERT_THRESHOLD
                {
                    return Err("multiplier must be finite and > 0".to_string());
                }
            }
            AlertCondition::ConnectionCountExceeded {
                max_connections,
                process,
            } => {
                if *max_connections > MAX_ALERT_CONNECTIONS {
                    return Err(format!(
                        "max_connections must be <= {MAX_ALERT_CONNECTIONS}"
                    ));
                }
                if let Some(p) = process {
                    check_len("process", p, 0, MAX_ALERT_PROCESS_LEN)?;
                }
            }
            AlertCondition::SuspiciousDestination { patterns } => {
                if patterns.is_empty() || patterns.len() > MAX_ALERT_PATTERNS {
                    return Err(format!(
                        "patterns must have 1..={MAX_ALERT_PATTERNS} entries"
                    ));
                }
                for pattern in patterns {
                    check_len("pattern", pattern, 1, MAX_ALERT_PATTERN_LEN)?;
                    compile_alert_pattern(pattern)?;
                }
            }
        }
    }
    Ok(())
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Direction {
    Upload,
    Download,
    Both,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum AlertSeverity {
    Info,
    Warning,
    Critical,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct NetworkAlertRule {
    pub id: String,
    pub name: String,
    pub enabled: bool,
    pub condition: AlertCondition,
    pub severity: AlertSeverity,
    pub cooldown_seconds: u32,
    pub notify_ai: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum AlertCondition {
    HighBandwidth {
        threshold_mbps: f64,
        direction: Direction,
        process: Option<String>,
    },
    NewExternalConnection {
        exclude_known: bool,
    },
    UnusualPort {
        suspicious_ports: Vec<u16>,
    },
    ProcessNetworkSpike {
        process_name: String,
        multiplier: f64,
    },
    ConnectionCountExceeded {
        max_connections: usize,
        process: Option<String>,
    },
    SuspiciousDestination {
        patterns: Vec<String>,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "snake_case")]
pub struct NetworkAlert {
    pub id: String,
    pub rule_id: String,
    pub rule_name: String,
    pub severity: AlertSeverity,
    pub condition_kind: String,
    pub message: String,
    pub triggered_at_unix_ms: u128,
    pub notify_ai: bool,
    pub process_name: Option<String>,
    pub pid: Option<u32>,
    pub destination: Option<String>,
    pub bandwidth_mbps: Option<f64>,
    pub connection_count: Option<usize>,
    pub details: Vec<String>,
}

/// Scrub user-identifying fields from an alert before it leaves the core
/// (#150). Privacy mode is an LLM/audit-boundary control: process names,
/// destinations and any IP literals embedded in the free-text message or
/// details collapse to the same pseudonymous tokens `ai::redact_*` uses for
/// prompts. With privacy off this is the identity. The encrypted local
/// audit trail is unaffected (it intentionally keeps full fidelity).
pub fn redact_alert(alert: &mut NetworkAlert, privacy_mode: bool) {
    if !privacy_mode {
        return;
    }
    // The raw values come from the alert itself, not from the process cache:
    // that covers IPv6 and processes that already exited.
    let mut replacements = Vec::new();
    if let Some(destination) = &mut alert.destination {
        let token = crate::ai::redact_host_value(destination);
        replacements.push((std::mem::replace(destination, token.clone()), token));
    }
    if let Some(name) = &mut alert.process_name {
        let token = crate::ai::redact_process_name(name, true);
        replacements.push((std::mem::replace(name, token.clone()), token));
    }
    let scrub = |text: &str| {
        let mut out = text.to_string();
        for (raw, token) in replacements.iter().filter(|(raw, _)| !raw.is_empty()) {
            out = out.replace(raw.as_str(), token);
        }
        crate::ai::scrub_free_text(&out, &[])
    };
    alert.message = scrub(&alert.message);
    for detail in &mut alert.details {
        *detail = scrub(detail);
    }
    // The id embeds the cooldown key, which holds the raw destination. It is
    // hashed instead of scrubbed because LAN addresses share one token, and the
    // desktop drops alerts whose id repeats.
    alert.id = format!(
        "{}-{:06x}-{}",
        alert.rule_id,
        crate::ai::pseudonym(&alert.id),
        alert.triggered_at_unix_ms
    );
}

/// Mutable per-tick state for the alert evaluator. Holds debounce counters
/// and cooldown timestamps, plus the running set of destinations we've seen.
///
/// This used to be a process-global `OnceLock<RwLock<EvaluatorState>>`, which
/// made tests contaminate each other's counters whenever they ran in parallel.
/// It is now owned by the caller (watcher tick in production, each test in
/// test code), which completely eliminates that class of flake.
#[derive(Default, Debug)]
pub struct EvaluatorState {
    consecutive_matches: HashMap<String, u32>,
    last_triggered_ms: HashMap<String, u128>,
    known_destinations: HashSet<String>,
    /// Insertion order of `known_destinations`, used for FIFO eviction.
    known_destinations_order: VecDeque<String>,
}

/// Upper bound for remembered destinations so a 24/7 watcher stays bounded.
const MAX_KNOWN_DESTINATIONS: usize = 10_000;

impl EvaluatorState {
    /// Build a fresh evaluator with empty counters and no known destinations.
    pub fn new() -> Self {
        Self::default()
    }

    /// Drop every accumulated counter and destination memory.
    pub fn clear(&mut self) {
        self.consecutive_matches.clear();
        self.last_triggered_ms.clear();
        self.known_destinations.clear();
        self.known_destinations_order.clear();
    }

    /// Remember destinations, evicting the oldest once the cap is reached.
    fn remember_destinations(&mut self, destinations: impl IntoIterator<Item = String>) {
        for destination in destinations {
            if self.known_destinations.insert(destination.clone()) {
                self.known_destinations_order.push_back(destination);
            }
        }
        while self.known_destinations.len() > MAX_KNOWN_DESTINATIONS {
            match self.known_destinations_order.pop_front() {
                Some(oldest) => {
                    self.known_destinations.remove(&oldest);
                }
                None => break,
            }
        }
    }
}

static RULES: OnceLock<RwLock<Vec<NetworkAlertRule>>> = OnceLock::new();

fn rules_state() -> &'static RwLock<Vec<NetworkAlertRule>> {
    RULES.get_or_init(|| RwLock::new(Vec::new()))
}

/// Write guard that recovers (and logs) after a previous holder panicked, so
/// a single panic cannot silently drop every network alert rule.
fn rules_write() -> std::sync::RwLockWriteGuard<'static, Vec<NetworkAlertRule>> {
    rules_state().write().unwrap_or_else(|poisoned| {
        tracing::error!("[network-alerts] rules lock poisoned on write; recovering");
        poisoned.into_inner()
    })
}

fn rules_read() -> std::sync::RwLockReadGuard<'static, Vec<NetworkAlertRule>> {
    rules_state().read().unwrap_or_else(|poisoned| {
        tracing::error!("[network-alerts] rules lock poisoned on read; recovering");
        poisoned.into_inner()
    })
}

pub fn set_active_rules(rules: Vec<NetworkAlertRule>) {
    *rules_write() = rules;
}

pub fn active_rules() -> Vec<NetworkAlertRule> {
    rules_read().clone()
}

/// Evaluate alerts against the globally configured rule set.
///
/// Thin wrapper over [`evaluate_network_alerts`] that reads the current rules
/// from the shared [`RULES`] store. Callers that already own their rules
/// should prefer `evaluate_network_alerts` directly to avoid the RwLock
/// read.
pub fn evaluate_active_network_alerts(
    snapshot: &NetworkSnapshot,
    prev_snapshot: Option<&NetworkSnapshot>,
    history: &[NetworkSnapshot],
    state: &mut EvaluatorState,
) -> Vec<NetworkAlert> {
    evaluate_active_network_alerts_with_privacy(snapshot, prev_snapshot, history, state, false)
}

/// [`evaluate_active_network_alerts`] with privacy redaction applied to
/// every emitted alert (#150). The watcher passes the persisted
/// `ai_privacy_mode` setting here.
pub fn evaluate_active_network_alerts_with_privacy(
    snapshot: &NetworkSnapshot,
    prev_snapshot: Option<&NetworkSnapshot>,
    history: &[NetworkSnapshot],
    state: &mut EvaluatorState,
    privacy_mode: bool,
) -> Vec<NetworkAlert> {
    let rules = {
        let guard = rules_read();
        if guard.iter().any(|r| r.enabled) {
            guard.clone()
        } else {
            Vec::new()
        }
    };
    if rules.is_empty() {
        return Vec::new();
    }
    evaluate_network_alerts_with_privacy(
        snapshot,
        prev_snapshot,
        &rules,
        history,
        state,
        privacy_mode,
    )
}

/// Evaluate `rules` against `snapshot`, advancing `state`'s debounce and
/// cooldown bookkeeping in place. Safe to call from multiple threads as long
/// as each thread owns its own `state` (there is no hidden global).
pub fn evaluate_network_alerts(
    snapshot: &NetworkSnapshot,
    prev_snapshot: Option<&NetworkSnapshot>,
    rules: &[NetworkAlertRule],
    history: &[NetworkSnapshot],
    state: &mut EvaluatorState,
) -> Vec<NetworkAlert> {
    evaluate_network_alerts_with_privacy(snapshot, prev_snapshot, rules, history, state, false)
}

/// [`evaluate_network_alerts`] with privacy redaction applied to every
/// emitted alert before it returns (#150).
pub fn evaluate_network_alerts_with_privacy(
    snapshot: &NetworkSnapshot,
    prev_snapshot: Option<&NetworkSnapshot>,
    rules: &[NetworkAlertRule],
    history: &[NetworkSnapshot],
    state: &mut EvaluatorState,
    privacy_mode: bool,
) -> Vec<NetworkAlert> {
    if !rules.iter().any(|rule| rule.enabled) {
        return Vec::new();
    }

    let mut alerts = Vec::new();
    let track_external = rules.iter().any(|rule| {
        rule.enabled && matches!(rule.condition, AlertCondition::NewExternalConnection { .. })
    });
    let mut seen_external_destinations = HashSet::new();
    // Destinations still inside the confirmation window of an `exclude_known`
    // rule: they must not become "known" before they had a chance to alert.
    let mut pending_destinations: HashSet<String> = HashSet::new();

    if track_external {
        for event in &snapshot.recent_connections {
            if is_external_ip(&event.dst_ip) {
                seen_external_destinations.insert(destination_key(event));
            }
        }
    }

    for rule in rules.iter().filter(|rule| rule.enabled) {
        let candidates = check_rule(rule, snapshot, prev_snapshot, history, state);
        if candidates.is_empty() {
            clear_rule_debounce(rule, state);
            continue;
        }

        let excludes_known = matches!(
            rule.condition,
            AlertCondition::NewExternalConnection {
                exclude_known: true
            }
        );
        if excludes_known {
            // Several destinations debounce at once: drop only the counters
            // of the ones that are gone from this snapshot.
            retain_rule_debounce(rule, &candidates, state);
        }

        for candidate in candidates {
            let consecutive = state
                .consecutive_matches
                .entry(candidate.debounce_key.clone())
                .and_modify(|count| *count = count.saturating_add(1))
                .or_insert(1);

            if *consecutive < REQUIRED_CONSECUTIVE_MATCHES {
                if excludes_known {
                    pending_destinations.extend(candidate.destination);
                }
                continue;
            }

            let cooldown_ms = u128::from(rule.cooldown_seconds) * 1000;
            if cooldown_ms > 0
                && state
                    .last_triggered_ms
                    .get(&candidate.cooldown_key)
                    .copied()
                    .map(|last_triggered| {
                        snapshot.captured_at_unix_ms.saturating_sub(last_triggered) < cooldown_ms
                    })
                    .unwrap_or(false)
            {
                continue;
            }

            state
                .last_triggered_ms
                .insert(candidate.cooldown_key.clone(), snapshot.captured_at_unix_ms);

            let mut alert = NetworkAlert {
                id: format!(
                    "{}-{}-{}",
                    rule.id, candidate.cooldown_key, snapshot.captured_at_unix_ms
                ),
                rule_id: rule.id.clone(),
                rule_name: rule.name.clone(),
                severity: rule.severity,
                condition_kind: candidate.condition_kind,
                message: candidate.message,
                triggered_at_unix_ms: snapshot.captured_at_unix_ms,
                notify_ai: rule.notify_ai,
                process_name: candidate.process_name,
                pid: candidate.pid,
                destination: candidate.destination,
                bandwidth_mbps: candidate.bandwidth_mbps,
                connection_count: candidate.connection_count,
                details: candidate.details,
            };
            redact_alert(&mut alert, privacy_mode);
            alerts.push(alert);
        }
    }

    state.remember_destinations(
        seen_external_destinations
            .into_iter()
            .filter(|destination| !pending_destinations.contains(destination)),
    );
    prune_expired_cooldowns(rules, snapshot.captured_at_unix_ms, state);
    alerts
}

/// Drop cooldown timestamps that can no longer suppress anything, so
/// `last_triggered_ms` stays bounded in a 24/7 watcher (#320).
fn prune_expired_cooldowns(rules: &[NetworkAlertRule], now_ms: u128, state: &mut EvaluatorState) {
    let max_cooldown_ms = rules
        .iter()
        .filter(|rule| rule.enabled)
        .map(|rule| u128::from(rule.cooldown_seconds) * 1000)
        .max()
        .unwrap_or(0);
    state
        .last_triggered_ms
        .retain(|_, last_triggered| now_ms.saturating_sub(*last_triggered) < max_cooldown_ms);
}

/// Keep only the debounce counters of `rule` that match a current candidate.
fn retain_rule_debounce(
    rule: &NetworkAlertRule,
    candidates: &[RuleCandidate],
    state: &mut EvaluatorState,
) {
    let prefix = format!("{}:", rule.id);
    let current: HashSet<&str> = candidates
        .iter()
        .map(|candidate| candidate.debounce_key.as_str())
        .collect();
    state
        .consecutive_matches
        .retain(|key, _| !key.starts_with(&prefix) || current.contains(key.as_str()));
}

fn clear_rule_debounce(rule: &NetworkAlertRule, state: &mut EvaluatorState) {
    let prefix = format!("{}:", rule.id);
    state
        .consecutive_matches
        .retain(|key, _| !key.starts_with(&prefix));
}

struct RuleCandidate {
    debounce_key: String,
    cooldown_key: String,
    condition_kind: String,
    message: String,
    process_name: Option<String>,
    pid: Option<u32>,
    destination: Option<String>,
    bandwidth_mbps: Option<f64>,
    connection_count: Option<usize>,
    details: Vec<String>,
}

fn check_rule(
    rule: &NetworkAlertRule,
    snapshot: &NetworkSnapshot,
    _prev_snapshot: Option<&NetworkSnapshot>,
    history: &[NetworkSnapshot],
    state: &EvaluatorState,
) -> Vec<RuleCandidate> {
    let candidate = match &rule.condition {
        AlertCondition::HighBandwidth {
            threshold_mbps,
            direction,
            process,
        } => check_high_bandwidth(
            rule,
            snapshot,
            *threshold_mbps,
            *direction,
            process.as_deref(),
        ),
        AlertCondition::NewExternalConnection { exclude_known } => {
            return check_new_external_connections(rule, snapshot, *exclude_known, state);
        }
        AlertCondition::UnusualPort { suspicious_ports } => {
            check_unusual_port(rule, snapshot, suspicious_ports)
        }
        AlertCondition::ProcessNetworkSpike {
            process_name,
            multiplier,
        } => check_process_spike(rule, snapshot, history, process_name, *multiplier),
        AlertCondition::ConnectionCountExceeded {
            max_connections,
            process,
        } => check_connection_count(rule, snapshot, *max_connections, process.as_deref()),
        AlertCondition::SuspiciousDestination { patterns } => {
            check_suspicious_destination(rule, snapshot, patterns)
        }
    };
    candidate.into_iter().collect()
}

fn check_high_bandwidth(
    rule: &NetworkAlertRule,
    snapshot: &NetworkSnapshot,
    threshold_mbps: f64,
    direction: Direction,
    process: Option<&str>,
) -> Option<RuleCandidate> {
    if let Some(process_name) = process {
        let throughput = snapshot.process_throughput.iter().find(|entry| {
            entry
                .process_name
                .as_deref()
                .map(|name| name.eq_ignore_ascii_case(process_name))
                .unwrap_or(false)
        })?;
        let bandwidth = throughput_direction_mbps(
            throughput.rx_bytes_per_sec,
            throughput.tx_bytes_per_sec,
            direction,
        );
        if bandwidth < threshold_mbps {
            return None;
        }

        let actual_name = throughput
            .process_name
            .clone()
            .unwrap_or_else(|| process_name.to_string());

        return Some(RuleCandidate {
            debounce_key: format!("{}:pid:{}", rule.id, throughput.pid),
            cooldown_key: format!("{}:pid:{}", rule.id, throughput.pid),
            condition_kind: "high_bandwidth".to_string(),
            message: format!(
                "{} superó {} con {:.2} Mbps",
                actual_name,
                direction_label(direction),
                bandwidth
            ),
            process_name: Some(actual_name),
            pid: Some(throughput.pid),
            destination: None,
            bandwidth_mbps: Some(round2(bandwidth)),
            connection_count: None,
            details: vec![format!("Threshold: {:.2} Mbps", threshold_mbps)],
        });
    }

    let bandwidth = throughput_direction_mbps(
        snapshot.net_rx_bytes_per_sec,
        snapshot.net_tx_bytes_per_sec,
        direction,
    );
    if bandwidth < threshold_mbps {
        return None;
    }

    Some(RuleCandidate {
        debounce_key: format!("{}:system:{}", rule.id, direction_label(direction)),
        cooldown_key: format!("{}:system:{}", rule.id, direction_label(direction)),
        condition_kind: "high_bandwidth".to_string(),
        message: format!(
            "El tráfico total superó {} con {:.2} Mbps",
            direction_label(direction),
            bandwidth
        ),
        process_name: None,
        pid: None,
        destination: None,
        bandwidth_mbps: Some(round2(bandwidth)),
        connection_count: None,
        details: vec![format!("Threshold: {:.2} Mbps", threshold_mbps)],
    })
}

/// Candidates for the "new external connection" rule.
///
/// With `exclude_known` every distinct external destination that is not known
/// yet is a candidate, so a known (or still debouncing) destination listed
/// first cannot hide a new one (#320). Without it the rule keeps reporting the
/// first external destination of the snapshot only.
fn check_new_external_connections(
    rule: &NetworkAlertRule,
    snapshot: &NetworkSnapshot,
    exclude_known: bool,
    state: &EvaluatorState,
) -> Vec<RuleCandidate> {
    let mut candidates = Vec::new();
    let mut seen = HashSet::new();
    for event in &snapshot.recent_connections {
        if !is_external_ip(&event.dst_ip) {
            continue;
        }
        let destination = destination_key(event);
        if exclude_known
            && (state.known_destinations.contains(&destination)
                || !seen.insert(destination.clone()))
        {
            continue;
        }
        candidates.push(RuleCandidate {
            debounce_key: format!("{}:{}", rule.id, destination),
            cooldown_key: format!("{}:{}", rule.id, destination),
            condition_kind: "new_external_connection".to_string(),
            message: format!("Nueva conexión externa observada hacia {}", destination),
            process_name: None,
            pid: Some(event.pid),
            destination: Some(destination),
            bandwidth_mbps: None,
            connection_count: None,
            details: vec![format!("Source port: {}", event.src_port)],
        });
        if !exclude_known {
            break;
        }
    }
    candidates
}

fn check_unusual_port(
    rule: &NetworkAlertRule,
    snapshot: &NetworkSnapshot,
    suspicious_ports: &[u16],
) -> Option<RuleCandidate> {
    let event = snapshot
        .recent_connections
        .iter()
        .find(|event| suspicious_ports.contains(&event.dst_port))?;
    let destination = destination_key(event);

    Some(RuleCandidate {
        debounce_key: format!("{}:{}", rule.id, destination),
        cooldown_key: format!("{}:{}", rule.id, destination),
        condition_kind: "unusual_port".to_string(),
        message: format!(
            "Conexión a puerto sospechoso {} en {}",
            event.dst_port, destination
        ),
        process_name: None,
        pid: Some(event.pid),
        destination: Some(destination),
        bandwidth_mbps: None,
        connection_count: None,
        details: vec![format!("Ports: {:?}", suspicious_ports)],
    })
}

fn check_process_spike(
    rule: &NetworkAlertRule,
    snapshot: &NetworkSnapshot,
    history: &[NetworkSnapshot],
    process_name: &str,
    multiplier: f64,
) -> Option<RuleCandidate> {
    let current = snapshot.process_throughput.iter().find(|entry| {
        entry
            .process_name
            .as_deref()
            .map(|name| name.eq_ignore_ascii_case(process_name))
            .unwrap_or(false)
    })?;

    let current_total = current
        .rx_bytes_per_sec
        .saturating_add(current.tx_bytes_per_sec);
    let current_mbps = bytes_per_sec_to_mbps(current_total);

    let mut samples = 0usize;
    let mut total = 0f64;
    for snapshot in history.iter().rev().take(10) {
        if let Some(item) = snapshot.process_throughput.iter().find(|entry| {
            entry
                .process_name
                .as_deref()
                .map(|name| name.eq_ignore_ascii_case(process_name))
                .unwrap_or(false)
        }) {
            total += item.rx_bytes_per_sec.saturating_add(item.tx_bytes_per_sec) as f64;
            samples += 1;
        }
    }
    if samples == 0 {
        return None;
    }

    let average = total / samples as f64;
    if average <= 0.0 || (current_total as f64) < average * multiplier {
        return None;
    }

    Some(RuleCandidate {
        debounce_key: format!("{}:pid:{}", rule.id, current.pid),
        cooldown_key: format!("{}:pid:{}", rule.id, current.pid),
        condition_kind: "process_network_spike".to_string(),
        message: format!(
            "{} tiene un pico de red de {:.2}x sobre su promedio",
            current
                .process_name
                .clone()
                .unwrap_or_else(|| process_name.to_string()),
            (current_total as f64 / average).max(0.0)
        ),
        process_name: current.process_name.clone(),
        pid: Some(current.pid),
        destination: None,
        bandwidth_mbps: Some(round2(current_mbps)),
        connection_count: None,
        details: vec![format!("Multiplier threshold: {:.2}", multiplier)],
    })
}

fn check_connection_count(
    rule: &NetworkAlertRule,
    snapshot: &NetworkSnapshot,
    max_connections: usize,
    process: Option<&str>,
) -> Option<RuleCandidate> {
    let mut counts: HashMap<u32, usize> = HashMap::new();
    for event in &snapshot.recent_connections {
        *counts.entry(event.pid).or_insert(0) += 1;
    }

    let matched = snapshot.process_throughput.iter().find_map(|entry| {
        if let Some(process_name) = process {
            let name = entry.process_name.as_deref()?;
            if !name.eq_ignore_ascii_case(process_name) {
                return None;
            }
        }
        let count = counts.get(&entry.pid).copied().unwrap_or(0);
        if count > max_connections {
            Some((entry, count))
        } else {
            None
        }
    })?;

    Some(RuleCandidate {
        debounce_key: format!("{}:pid:{}", rule.id, matched.0.pid),
        cooldown_key: format!("{}:pid:{}", rule.id, matched.0.pid),
        condition_kind: "connection_count_exceeded".to_string(),
        message: format!(
            "{} superó el límite de conexiones con {}",
            matched
                .0
                .process_name
                .clone()
                .unwrap_or_else(|| format!("pid:{}", matched.0.pid)),
            matched.1
        ),
        process_name: matched.0.process_name.clone(),
        pid: Some(matched.0.pid),
        destination: None,
        bandwidth_mbps: None,
        connection_count: Some(matched.1),
        details: vec![format!("Max allowed: {}", max_connections)],
    })
}

fn check_suspicious_destination(
    rule: &NetworkAlertRule,
    snapshot: &NetworkSnapshot,
    patterns: &[String],
) -> Option<RuleCandidate> {
    let compiled = patterns
        .iter()
        .filter(|pattern| pattern.chars().count() <= MAX_ALERT_PATTERN_LEN)
        .take(MAX_ALERT_PATTERNS)
        .filter_map(|pattern| cached_pattern(pattern))
        .collect::<Vec<_>>();
    if compiled.is_empty() {
        return None;
    }

    let event = snapshot.recent_connections.iter().find(|event| {
        compiled
            .iter()
            .any(|regex| regex.is_match(&event.dst_ip) || regex.is_match(&destination_key(event)))
    })?;
    let destination = destination_key(event);

    Some(RuleCandidate {
        debounce_key: format!("{}:{}", rule.id, destination),
        cooldown_key: format!("{}:{}", rule.id, destination),
        condition_kind: "suspicious_destination".to_string(),
        message: format!("Destino sospechoso detectado: {}", destination),
        process_name: None,
        pid: Some(event.pid),
        destination: Some(destination),
        bandwidth_mbps: None,
        connection_count: None,
        details: patterns.to_vec(),
    })
}

fn throughput_direction_mbps(
    rx_bytes_per_sec: u64,
    tx_bytes_per_sec: u64,
    direction: Direction,
) -> f64 {
    match direction {
        Direction::Upload => bytes_per_sec_to_mbps(tx_bytes_per_sec),
        Direction::Download => bytes_per_sec_to_mbps(rx_bytes_per_sec),
        Direction::Both => bytes_per_sec_to_mbps(rx_bytes_per_sec.saturating_add(tx_bytes_per_sec)),
    }
}

fn bytes_per_sec_to_mbps(bytes_per_sec: u64) -> f64 {
    (bytes_per_sec as f64 * 8.0) / 1_000_000.0
}

fn direction_label(direction: Direction) -> &'static str {
    match direction {
        Direction::Upload => "upload",
        Direction::Download => "download",
        Direction::Both => "tráfico total",
    }
}

fn destination_key(event: &ProcessConnectionEvent) -> String {
    format!("{}:{}", event.dst_ip, event.dst_port)
}

fn is_external_ip(ip: &str) -> bool {
    let Ok(addr) = ip.parse::<IpAddr>() else {
        return false;
    };

    match addr {
        IpAddr::V4(v4) => !is_private_v4(v4),
        IpAddr::V6(v6) => !is_private_v6(v6),
    }
}

fn is_private_v4(ip: Ipv4Addr) -> bool {
    ip.is_private()
        || ip.is_loopback()
        || ip.is_link_local()
        || ip.is_broadcast()
        || ip.is_documentation()
}

fn is_private_v6(ip: Ipv6Addr) -> bool {
    ip.is_loopback() || ip.is_unspecified() || ip.is_unique_local() || ip.is_unicast_link_local()
}

fn round2(value: f64) -> f64 {
    (value * 100.0).round() / 100.0
}

/// Clear the globally configured rule set. The per-tick evaluator state is
/// now owned by the caller, so this function no longer resets counters —
/// callers create a fresh [`EvaluatorState`] for each test.
pub fn reset_network_alert_state_for_tests() {
    rules_write().clear();
}

#[cfg(test)]
mod tests {
    #[test]
    fn active_rules_survive_poisoned_lock() {
        // Touches the global RULES store: serialize with the other global test.
        let _guard = test_guard();
        let _ = std::thread::spawn(|| {
            let _guard = rules_state().write().unwrap_or_else(|e| e.into_inner());
            panic!("poison network alert rules lock");
        })
        .join();
        assert!(rules_state().is_poisoned());
        // A non-empty round trip: before the recovery, writes on a poisoned
        // lock were dropped and reads returned an empty default.
        let rule = rule_with(AlertCondition::NewExternalConnection {
            exclude_known: false,
        });
        set_active_rules(vec![rule]);
        let rules = active_rules();
        assert_eq!(rules.len(), 1);
        assert_eq!(rules[0].id, "r1");
        reset_network_alert_state_for_tests();
        assert!(active_rules().is_empty());
    }

    fn rule_with(condition: AlertCondition) -> NetworkAlertRule {
        NetworkAlertRule {
            id: "r1".into(),
            name: "Rule".into(),
            enabled: true,
            condition,
            severity: AlertSeverity::Warning,
            cooldown_seconds: 60,
            notify_ai: false,
        }
    }

    #[test]
    fn validate_rules_accepts_sane_rule_and_rejects_hostile_input() {
        let ok = rule_with(AlertCondition::HighBandwidth {
            threshold_mbps: 50.0,
            direction: Direction::Both,
            process: None,
        });
        assert!(validate_rules(std::slice::from_ref(&ok)).is_ok());

        for bad in [f64::NAN, -1.0, f64::INFINITY, 1e12] {
            let r = rule_with(AlertCondition::HighBandwidth {
                threshold_mbps: bad,
                direction: Direction::Both,
                process: None,
            });
            assert!(validate_rules(&[r]).is_err(), "threshold {bad}");
        }
        for bad in [f64::NAN, 0.0, -2.0] {
            let r = rule_with(AlertCondition::ProcessNetworkSpike {
                process_name: "x".into(),
                multiplier: bad,
            });
            assert!(validate_rules(&[r]).is_err(), "multiplier {bad}");
        }
        let invalid_regex = rule_with(AlertCondition::SuspiciousDestination {
            patterns: vec!["(".into()],
        });
        assert!(validate_rules(&[invalid_regex]).is_err());
        let long = rule_with(AlertCondition::SuspiciousDestination {
            patterns: vec!["a".repeat(MAX_ALERT_PATTERN_LEN + 1)],
        });
        assert!(validate_rules(&[long]).is_err());
        let many = rule_with(AlertCondition::SuspiciousDestination {
            patterns: (0..=MAX_ALERT_PATTERNS).map(|i| format!("a{i}")).collect(),
        });
        assert!(validate_rules(&[many]).is_err());

        let mut empty_id = ok.clone();
        empty_id.id = "  ".into();
        assert!(validate_rules(&[empty_id]).is_err());
        let mut slow = ok.clone();
        slow.cooldown_seconds = 86_401;
        assert!(validate_rules(&[slow]).is_err());
        let flood = vec![ok; MAX_ALERT_RULES + 1];
        assert!(validate_rules(&flood).is_err());
    }

    #[test]
    fn cached_pattern_reuses_compiled_regex_and_caches_invalid() {
        let a = cached_pattern("^10\\.0\\.").unwrap();
        let b = cached_pattern("^10\\.0\\.").unwrap();
        assert!(Arc::ptr_eq(&a, &b));
        assert!(cached_pattern("(").is_none());
    }

    use super::*;
    use crate::network::{
        NetworkCaptureBackend, ProcessNetworkThroughput, TrafficDirection, TransportProtocol,
    };
    use std::sync::{Mutex, OnceLock};

    /// Serializes only the tests that touch the globally configured
    /// [`RULES`] store (i.e. those that call [`set_active_rules`] or
    /// [`evaluate_active_network_alerts`]).
    ///
    /// The previous process-global `EVALUATOR_STATE` has been eliminated —
    /// each test now instantiates its own [`EvaluatorState`] and passes it
    /// to [`evaluate_network_alerts`], so counters can no longer leak
    /// across parallel test threads. Tests that build their own rule slice
    /// locally do not need this guard.
    fn test_guard() -> std::sync::MutexGuard<'static, ()> {
        static GUARD: OnceLock<Mutex<()>> = OnceLock::new();
        GUARD
            .get_or_init(|| Mutex::new(()))
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    fn sample() -> NetworkSnapshot {
        NetworkSnapshot {
            backend: NetworkCaptureBackend::Unsupported,
            backend_label: "Unsupported".to_string(),
            privileged_path_available: false,
            deep_packet_inspection_active: false,
            net_rx_bytes_per_sec: 0,
            net_tx_bytes_per_sec: 0,
            observed_interval_ms: 2000,
            process_throughput: vec![ProcessNetworkThroughput {
                pid: 42,
                process_name: Some("chrome".to_string()),
                rx_bytes_per_sec: 0,
                tx_bytes_per_sec: 0,
                tcp_packets_per_sec: 0,
                udp_packets_per_sec: 0,
            }],
            recent_connections: vec![],
            capture_windows_dropped: 0,
            captured_at_unix_ms: 1_000,
        }
    }

    #[test]
    fn emits_alert_after_three_consecutive_matches() {
        let mut state = EvaluatorState::new();
        let rules = vec![NetworkAlertRule {
            id: "port-watch".to_string(),
            name: "Puerto sospechoso".to_string(),
            enabled: true,
            condition: AlertCondition::UnusualPort {
                suspicious_ports: vec![4444],
            },
            severity: AlertSeverity::Critical,
            cooldown_seconds: 60,
            notify_ai: true,
        }];

        let mut snapshot = sample();
        snapshot.recent_connections = vec![ProcessConnectionEvent {
            pid: 42,
            protocol: TransportProtocol::Tcp,
            direction: TrafficDirection::Outbound,
            src_ip: "10.0.0.10".to_string(),
            dst_ip: "8.8.8.8".to_string(),
            src_port: 50_000,
            dst_port: 4444,
            bytes: 512,
        }];

        assert!(evaluate_network_alerts(&snapshot, None, &rules, &[], &mut state).is_empty());
        snapshot.captured_at_unix_ms += 2_000;
        assert!(evaluate_network_alerts(&snapshot, None, &rules, &[], &mut state).is_empty());
        snapshot.captured_at_unix_ms += 2_000;
        let alerts = evaluate_network_alerts(&snapshot, None, &rules, &[], &mut state);
        assert_eq!(alerts.len(), 1);
        assert_eq!(alerts[0].rule_id, "port-watch");
        assert!(alerts[0].notify_ai);
    }

    #[test]
    fn redact_alert_tokens_external_ip_and_process_when_privacy_on() {
        let mut alert = NetworkAlert {
            id: "r1".to_string(),
            rule_id: "port-watch".to_string(),
            rule_name: "Puerto sospechoso".to_string(),
            severity: AlertSeverity::Critical,
            condition_kind: "unusual_port".to_string(),
            message: "chrome conecto a 8.8.8.8:4444".to_string(),
            triggered_at_unix_ms: 1_000,
            notify_ai: true,
            process_name: Some("chrome".to_string()),
            pid: Some(42),
            destination: Some("8.8.8.8:4444".to_string()),
            bandwidth_mbps: None,
            connection_count: Some(1),
            details: vec!["destino 8.8.8.8:4444 via chrome".to_string()],
        };
        redact_alert(&mut alert, true);
        assert!(
            !alert.message.contains("8.8.8.8"),
            "message leaked IP: {}",
            alert.message
        );
        assert!(
            !alert.message.contains("chrome"),
            "message leaked process: {}",
            alert.message
        );
        assert_ne!(alert.process_name.as_deref(), Some("chrome"));
        let destination = alert.destination.expect("destination kept");
        assert!(
            !destination.contains("8.8.8.8"),
            "destination leaked IP: {destination}"
        );
        for detail in &alert.details {
            assert!(!detail.contains("8.8.8.8"), "detail leaked IP: {detail}");
            assert!(!detail.contains("chrome"), "detail leaked name: {detail}");
        }
    }

    #[test]
    fn redact_alert_covers_ipv6_and_keeps_ids_distinct() {
        let redacted = |destination: &str| {
            let mut alert = NetworkAlert {
                id: format!("port-watch-port-watch:{destination}-1000"),
                rule_id: "port-watch".to_string(),
                rule_name: "Puerto sospechoso".to_string(),
                severity: AlertSeverity::Critical,
                condition_kind: "unusual_port".to_string(),
                message: format!("Puerto sospechoso en {destination}"),
                triggered_at_unix_ms: 1_000,
                notify_ai: true,
                process_name: None,
                pid: Some(42),
                destination: Some(destination.to_string()),
                bandwidth_mbps: None,
                connection_count: None,
                details: Vec::new(),
            };
            redact_alert(&mut alert, true);
            alert
        };
        let v6 = format!("{:?}", redacted("2001:db8::7:4444"));
        assert!(!v6.contains("2001:db8"), "alert leaked IPv6: {v6}");

        // Both LAN hosts read "<lan>:4444"; the desktop dedupes by id.
        let (a, b) = (redacted("10.0.0.5:4444"), redacted("10.0.0.6:4444"));
        assert_eq!(a.destination, b.destination);
        assert_ne!(a.id, b.id);
        assert!(!a.id.contains("10.0.0.5"), "id leaked IP: {}", a.id);
    }

    #[test]
    fn redact_alert_is_identity_when_privacy_off() {
        let mut alert = NetworkAlert {
            id: "r1".to_string(),
            rule_id: "port-watch".to_string(),
            rule_name: "Puerto sospechoso".to_string(),
            severity: AlertSeverity::Critical,
            condition_kind: "unusual_port".to_string(),
            message: "chrome conecto a 8.8.8.8:4444".to_string(),
            triggered_at_unix_ms: 1_000,
            notify_ai: true,
            process_name: Some("chrome".to_string()),
            pid: Some(42),
            destination: Some("8.8.8.8:4444".to_string()),
            bandwidth_mbps: None,
            connection_count: Some(1),
            details: vec!["destino 8.8.8.8:4444".to_string()],
        };
        let original = alert.clone();
        redact_alert(&mut alert, false);
        assert_eq!(alert, original);
    }

    #[test]
    fn evaluate_with_privacy_never_emits_raw_external_ip() {
        let mut state = EvaluatorState::new();
        let rules = vec![NetworkAlertRule {
            id: "port-watch".to_string(),
            name: "Puerto sospechoso".to_string(),
            enabled: true,
            condition: AlertCondition::UnusualPort {
                suspicious_ports: vec![4444],
            },
            severity: AlertSeverity::Critical,
            cooldown_seconds: 60,
            notify_ai: true,
        }];
        let mut snapshot = sample();
        snapshot.recent_connections = vec![ProcessConnectionEvent {
            pid: 42,
            protocol: TransportProtocol::Tcp,
            direction: TrafficDirection::Outbound,
            src_ip: "10.0.0.10".to_string(),
            dst_ip: "8.8.8.8".to_string(),
            src_port: 50_000,
            dst_port: 4444,
            bytes: 512,
        }];
        for _ in 0..2 {
            assert!(evaluate_network_alerts_with_privacy(
                &snapshot,
                None,
                &rules,
                &[],
                &mut state,
                true
            )
            .is_empty());
            snapshot.captured_at_unix_ms += 2_000;
        }
        let alerts =
            evaluate_network_alerts_with_privacy(&snapshot, None, &rules, &[], &mut state, true);
        assert_eq!(alerts.len(), 1);
        let serialized = format!("{:?}", alerts[0]);
        assert!(
            !serialized.contains("8.8.8.8"),
            "alert leaked raw IP: {serialized}"
        );
    }

    #[test]
    fn cooldown_suppresses_duplicate_alerts() {
        let mut state = EvaluatorState::new();
        let rules = vec![NetworkAlertRule {
            id: "bandwidth".to_string(),
            name: "Bandwidth".to_string(),
            enabled: true,
            condition: AlertCondition::HighBandwidth {
                threshold_mbps: 10.0,
                direction: Direction::Upload,
                process: Some("chrome".to_string()),
            },
            severity: AlertSeverity::Warning,
            cooldown_seconds: 30,
            notify_ai: false,
        }];

        let mut snapshot = sample();
        snapshot.process_throughput[0].tx_bytes_per_sec = 5_000_000;

        snapshot.captured_at_unix_ms = 10_000;
        assert!(evaluate_network_alerts(&snapshot, None, &rules, &[], &mut state).is_empty());
        snapshot.captured_at_unix_ms = 12_000;
        assert!(evaluate_network_alerts(&snapshot, None, &rules, &[], &mut state).is_empty());
        snapshot.captured_at_unix_ms = 14_000;
        assert_eq!(
            evaluate_network_alerts(&snapshot, None, &rules, &[], &mut state).len(),
            1
        );
        snapshot.captured_at_unix_ms = 16_000;
        assert!(evaluate_network_alerts(&snapshot, None, &rules, &[], &mut state).is_empty());
    }

    #[test]
    fn active_rules_drive_evaluate_active_network_alerts() {
        // The ONLY remaining test that touches the globally configured
        // `RULES` store. The guard prevents a future test from corrupting
        // this one by writing rules concurrently; every other test in this
        // module now carries its own [`EvaluatorState`] and local rules.
        let _guard = test_guard();
        reset_network_alert_state_for_tests();
        let mut state = EvaluatorState::new();
        set_active_rules(vec![NetworkAlertRule {
            id: "new-external".to_string(),
            name: "Nueva externa".to_string(),
            enabled: true,
            condition: AlertCondition::NewExternalConnection {
                exclude_known: false,
            },
            severity: AlertSeverity::Info,
            cooldown_seconds: 0,
            notify_ai: false,
        }]);

        let mut snapshot = sample();
        snapshot.recent_connections = vec![ProcessConnectionEvent {
            pid: 99,
            protocol: TransportProtocol::Tcp,
            direction: TrafficDirection::Outbound,
            src_ip: "10.0.0.5".to_string(),
            dst_ip: "8.8.4.4".to_string(),
            src_port: 40_000,
            dst_port: 443,
            bytes: 1024,
        }];

        assert!(evaluate_active_network_alerts(&snapshot, None, &[], &mut state).is_empty());
        snapshot.captured_at_unix_ms += 2_000;
        assert!(evaluate_active_network_alerts(&snapshot, None, &[], &mut state).is_empty());
        snapshot.captured_at_unix_ms += 2_000;
        let alerts = evaluate_active_network_alerts(&snapshot, None, &[], &mut state);
        assert_eq!(alerts.len(), 1);
        assert_eq!(alerts[0].rule_id, "new-external");
        reset_network_alert_state_for_tests();
    }

    #[test]
    fn known_destinations_are_bounded_and_evict_oldest() {
        let mut state = EvaluatorState::new();
        state.remember_destinations(
            (0..MAX_KNOWN_DESTINATIONS + 500).map(|i| format!("10.0.{}:{}", i, i)),
        );
        assert_eq!(state.known_destinations.len(), MAX_KNOWN_DESTINATIONS);
        assert_eq!(state.known_destinations_order.len(), MAX_KNOWN_DESTINATIONS);
        assert!(!state.known_destinations.contains("10.0.0:0"));
        let newest = MAX_KNOWN_DESTINATIONS + 499;
        assert!(state
            .known_destinations
            .contains(&format!("10.0.{}:{}", newest, newest)));
    }

    #[test]
    fn known_destinations_suppress_new_external_alerts_when_requested() {
        let mut state = EvaluatorState::new();
        let rules = vec![NetworkAlertRule {
            id: "external-known".to_string(),
            name: "Destinos nuevos".to_string(),
            enabled: true,
            condition: AlertCondition::NewExternalConnection {
                exclude_known: true,
            },
            severity: AlertSeverity::Warning,
            cooldown_seconds: 0,
            notify_ai: false,
        }];

        let mut snapshot = sample();
        snapshot.recent_connections = vec![ProcessConnectionEvent {
            pid: 7,
            protocol: TransportProtocol::Tcp,
            direction: TrafficDirection::Outbound,
            src_ip: "10.0.0.7".to_string(),
            dst_ip: "1.1.1.1".to_string(),
            src_port: 55_000,
            dst_port: 443,
            bytes: 256,
        }];

        let warmup_rules = vec![NetworkAlertRule {
            id: "warmup".to_string(),
            name: "Warmup".to_string(),
            enabled: true,
            condition: AlertCondition::NewExternalConnection {
                exclude_known: false,
            },
            severity: AlertSeverity::Info,
            cooldown_seconds: 0,
            notify_ai: false,
        }];

        assert!(
            evaluate_network_alerts(&snapshot, None, &warmup_rules, &[], &mut state).is_empty()
        );
        snapshot.captured_at_unix_ms += 2_000;
        assert!(evaluate_network_alerts(&snapshot, None, &rules, &[], &mut state).is_empty());
        snapshot.captured_at_unix_ms += 2_000;
        let first = evaluate_network_alerts(&snapshot, None, &rules, &[], &mut state);
        assert!(first.is_empty());

        snapshot.captured_at_unix_ms += 2_000;
        let second = evaluate_network_alerts(&snapshot, None, &rules, &[], &mut state);
        assert!(second.is_empty());
    }

    #[test]
    fn new_external_connection_exclude_known_fires_on_third_tick() {
        // #320: si el destino se recuerda al final del primer tick, el
        // segundo lo ve "conocido", borra el contador y la alerta nunca
        // alcanza los 3 matches consecutivos.
        let mut state = EvaluatorState::new();
        let rules = vec![NetworkAlertRule {
            id: "external-new".to_string(),
            name: "Destinos nuevos".to_string(),
            enabled: true,
            condition: AlertCondition::NewExternalConnection {
                exclude_known: true,
            },
            severity: AlertSeverity::Warning,
            cooldown_seconds: 60,
            notify_ai: false,
        }];

        let mut snapshot = sample();
        snapshot.recent_connections = vec![ProcessConnectionEvent {
            pid: 7,
            protocol: TransportProtocol::Tcp,
            direction: TrafficDirection::Outbound,
            src_ip: "10.0.0.7".to_string(),
            dst_ip: "1.1.1.1".to_string(),
            src_port: 55_000,
            dst_port: 443,
            bytes: 256,
        }];

        assert!(evaluate_network_alerts(&snapshot, None, &rules, &[], &mut state).is_empty());
        snapshot.captured_at_unix_ms += 2_000;
        assert!(evaluate_network_alerts(&snapshot, None, &rules, &[], &mut state).is_empty());
        snapshot.captured_at_unix_ms += 2_000;
        let fired = evaluate_network_alerts(&snapshot, None, &rules, &[], &mut state);
        assert_eq!(fired.len(), 1, "la alerta debe disparar al tercer tick");
        assert_eq!(fired[0].destination.as_deref(), Some("1.1.1.1:443"));
        // Dentro del cooldown (60 s) no vuelve a disparar.
        snapshot.captured_at_unix_ms += 2_000;
        assert!(evaluate_network_alerts(&snapshot, None, &rules, &[], &mut state).is_empty());
    }

    fn exclude_known_rule(cooldown_seconds: u32) -> NetworkAlertRule {
        NetworkAlertRule {
            id: "external-new".to_string(),
            name: "Destinos nuevos".to_string(),
            enabled: true,
            condition: AlertCondition::NewExternalConnection {
                exclude_known: true,
            },
            severity: AlertSeverity::Warning,
            cooldown_seconds,
            notify_ai: false,
        }
    }

    /// Runs one tick over `destinations` and returns the alerted destinations.
    fn tick_external(
        state: &mut EvaluatorState,
        rules: &[NetworkAlertRule],
        at_ms: u128,
        destinations: &[&str],
    ) -> Vec<String> {
        let mut snapshot = sample();
        snapshot.captured_at_unix_ms = at_ms;
        snapshot.recent_connections = destinations
            .iter()
            .map(|ip| make_event(7, ip, 443))
            .collect();
        evaluate_network_alerts(&snapshot, None, rules, &[], state)
            .into_iter()
            .filter_map(|alert| alert.destination)
            .collect()
    }

    #[test]
    fn exclude_known_alerts_every_new_destination_once() {
        let mut state = EvaluatorState::new();
        let rules = vec![exclude_known_rule(1)];
        let both = ["1.1.1.1", "8.8.8.8"];
        assert!(tick_external(&mut state, &rules, 10_000, &both).is_empty());
        assert!(tick_external(&mut state, &rules, 12_000, &both).is_empty());
        assert_eq!(
            tick_external(&mut state, &rules, 14_000, &both),
            ["1.1.1.1:443", "8.8.8.8:443"]
        );
        // Long past the cooldown both stay silent: they are known now.
        for at_ms in [60_000, 62_000, 64_000, 66_000] {
            assert!(tick_external(&mut state, &rules, at_ms, &both).is_empty());
        }
        // A new destination listed after known ones still alerts.
        let three = ["1.1.1.1", "8.8.8.8", "9.9.9.9"];
        assert!(tick_external(&mut state, &rules, 70_000, &three).is_empty());
        assert!(tick_external(&mut state, &rules, 72_000, &three).is_empty());
        assert_eq!(
            tick_external(&mut state, &rules, 74_000, &three),
            ["9.9.9.9:443"]
        );
    }

    #[test]
    fn exclude_known_interrupted_destination_restarts_its_window() {
        let mut state = EvaluatorState::new();
        let rules = vec![exclude_known_rule(0)];
        let both = ["1.1.1.1", "8.8.8.8"];
        assert!(tick_external(&mut state, &rules, 10_000, &both).is_empty());
        // 1.1.1.1 disappears for one tick: neither counted nor remembered.
        assert!(tick_external(&mut state, &rules, 12_000, &["8.8.8.8"]).is_empty());
        assert_eq!(
            tick_external(&mut state, &rules, 14_000, &both),
            ["8.8.8.8:443"]
        );
        assert!(tick_external(&mut state, &rules, 16_000, &both).is_empty());
        assert_eq!(
            tick_external(&mut state, &rules, 18_000, &both),
            ["1.1.1.1:443"]
        );
    }

    #[test]
    fn expired_cooldown_timestamps_are_pruned() {
        let mut state = EvaluatorState::new();
        let rules = vec![exclude_known_rule(10)];
        for at_ms in [10_000, 12_000, 14_000] {
            tick_external(&mut state, &rules, at_ms, &["1.1.1.1"]);
        }
        assert_eq!(state.last_triggered_ms.len(), 1);
        tick_external(&mut state, &rules, 23_999, &["1.1.1.1"]);
        assert_eq!(state.last_triggered_ms.len(), 1);
        tick_external(&mut state, &rules, 24_000, &["1.1.1.1"]);
        assert!(state.last_triggered_ms.is_empty());
    }

    #[test]
    fn suspicious_destination_rule_matches_regex_patterns() {
        let mut state = EvaluatorState::new();
        let rules = vec![NetworkAlertRule {
            id: "dest-regex".to_string(),
            name: "Destino regex".to_string(),
            enabled: true,
            condition: AlertCondition::SuspiciousDestination {
                patterns: vec!["198\\.51\\.100\\..*".to_string()],
            },
            severity: AlertSeverity::Critical,
            cooldown_seconds: 0,
            notify_ai: true,
        }];

        let mut snapshot = sample();
        snapshot.recent_connections = vec![ProcessConnectionEvent {
            pid: 11,
            protocol: TransportProtocol::Udp,
            direction: TrafficDirection::Outbound,
            src_ip: "10.0.0.11".to_string(),
            dst_ip: "198.51.100.24".to_string(),
            src_port: 60_000,
            dst_port: 53,
            bytes: 128,
        }];

        assert!(evaluate_network_alerts(&snapshot, None, &rules, &[], &mut state).is_empty());
        snapshot.captured_at_unix_ms += 2_000;
        assert!(evaluate_network_alerts(&snapshot, None, &rules, &[], &mut state).is_empty());
        snapshot.captured_at_unix_ms += 2_000;
        let alerts = evaluate_network_alerts(&snapshot, None, &rules, &[], &mut state);
        assert_eq!(alerts.len(), 1);
        assert_eq!(alerts[0].destination.as_deref(), Some("198.51.100.24:53"));
        assert!(alerts[0].notify_ai);
    }

    #[test]
    fn process_spike_uses_history_baseline() {
        let mut state = EvaluatorState::new();
        let rules = vec![NetworkAlertRule {
            id: "spike".to_string(),
            name: "Spike".to_string(),
            enabled: true,
            condition: AlertCondition::ProcessNetworkSpike {
                process_name: "chrome".to_string(),
                multiplier: 3.0,
            },
            severity: AlertSeverity::Warning,
            cooldown_seconds: 0,
            notify_ai: false,
        }];

        let mut history = Vec::new();
        for offset in 0..5_u128 {
            let mut prev = sample();
            prev.captured_at_unix_ms = 1_000 + offset;
            prev.process_throughput[0].rx_bytes_per_sec = 200_000;
            prev.process_throughput[0].tx_bytes_per_sec = 200_000;
            history.push(prev);
        }

        let mut snapshot = sample();
        snapshot.process_throughput[0].rx_bytes_per_sec = 2_000_000;
        snapshot.process_throughput[0].tx_bytes_per_sec = 2_000_000;

        assert!(evaluate_network_alerts(&snapshot, None, &rules, &history, &mut state).is_empty());
        snapshot.captured_at_unix_ms += 2_000;
        assert!(evaluate_network_alerts(&snapshot, None, &rules, &history, &mut state).is_empty());
        snapshot.captured_at_unix_ms += 2_000;
        let alerts = evaluate_network_alerts(&snapshot, None, &rules, &history, &mut state);
        assert_eq!(alerts.len(), 1);
        assert_eq!(alerts[0].process_name.as_deref(), Some("chrome"));
        assert!(alerts[0].bandwidth_mbps.unwrap_or_default() > 0.0);
    }

    #[test]
    fn connection_count_rule_can_target_specific_process() {
        let mut state = EvaluatorState::new();
        let rules = vec![NetworkAlertRule {
            id: "conn-count".to_string(),
            name: "Connection count".to_string(),
            enabled: true,
            condition: AlertCondition::ConnectionCountExceeded {
                max_connections: 2,
                process: Some("chrome".to_string()),
            },
            severity: AlertSeverity::Warning,
            cooldown_seconds: 0,
            notify_ai: false,
        }];

        let mut snapshot = sample();
        snapshot.process_throughput.push(ProcessNetworkThroughput {
            pid: 77,
            process_name: Some("curl".to_string()),
            rx_bytes_per_sec: 0,
            tx_bytes_per_sec: 0,
            tcp_packets_per_sec: 0,
            udp_packets_per_sec: 0,
        });
        snapshot.recent_connections = vec![
            make_event(42, "8.8.8.8", 443),
            make_event(42, "8.8.4.4", 443),
            make_event(42, "1.1.1.1", 80),
            make_event(77, "9.9.9.9", 53),
        ];

        assert!(evaluate_network_alerts(&snapshot, None, &rules, &[], &mut state).is_empty());
        snapshot.captured_at_unix_ms += 2_000;
        assert!(evaluate_network_alerts(&snapshot, None, &rules, &[], &mut state).is_empty());
        snapshot.captured_at_unix_ms += 2_000;
        let alerts = evaluate_network_alerts(&snapshot, None, &rules, &[], &mut state);
        assert_eq!(alerts.len(), 1);
        assert_eq!(alerts[0].pid, Some(42));
        assert_eq!(alerts[0].connection_count, Some(3));
    }

    #[test]
    fn disabled_rules_and_rule_clear_reset_consecutive_matches() {
        let mut state = EvaluatorState::new();
        let disabled_rule = NetworkAlertRule {
            id: "disabled".to_string(),
            name: "Disabled".to_string(),
            enabled: false,
            condition: AlertCondition::UnusualPort {
                suspicious_ports: vec![4444],
            },
            severity: AlertSeverity::Warning,
            cooldown_seconds: 0,
            notify_ai: false,
        };

        let mut snapshot = sample();
        snapshot.recent_connections = vec![make_event(42, "8.8.8.8", 4444)];
        assert!(
            evaluate_network_alerts(&snapshot, None, &[disabled_rule], &[], &mut state).is_empty()
        );

        let rule = NetworkAlertRule {
            id: "toggle".to_string(),
            name: "Toggle".to_string(),
            enabled: true,
            condition: AlertCondition::UnusualPort {
                suspicious_ports: vec![4444],
            },
            severity: AlertSeverity::Warning,
            cooldown_seconds: 0,
            notify_ai: false,
        };

        assert!(evaluate_network_alerts(
            &snapshot,
            None,
            std::slice::from_ref(&rule),
            &[],
            &mut state
        )
        .is_empty());
        let no_match_snapshot = sample();
        assert!(evaluate_network_alerts(
            &no_match_snapshot,
            None,
            std::slice::from_ref(&rule),
            &[],
            &mut state
        )
        .is_empty());
        let second_match = evaluate_network_alerts(&snapshot, None, &[rule], &[], &mut state);
        assert!(second_match.is_empty());
    }

    #[test]
    fn connection_count_without_matching_process_or_regexless_destination_do_not_alert() {
        let mut state = EvaluatorState::new();
        let count_rule = NetworkAlertRule {
            id: "conn-specific".to_string(),
            name: "Specific process".to_string(),
            enabled: true,
            condition: AlertCondition::ConnectionCountExceeded {
                max_connections: 1,
                process: Some("firefox".to_string()),
            },
            severity: AlertSeverity::Warning,
            cooldown_seconds: 0,
            notify_ai: false,
        };

        let mut snapshot = sample();
        snapshot.recent_connections = vec![
            make_event(42, "8.8.8.8", 443),
            make_event(42, "1.1.1.1", 80),
        ];
        assert!(
            evaluate_network_alerts(&snapshot, None, &[count_rule], &[], &mut state).is_empty()
        );

        let regex_rule = NetworkAlertRule {
            id: "bad-regex".to_string(),
            name: "Bad regex".to_string(),
            enabled: true,
            condition: AlertCondition::SuspiciousDestination {
                patterns: vec!["[".to_string()],
            },
            severity: AlertSeverity::Critical,
            cooldown_seconds: 0,
            notify_ai: false,
        };
        assert!(
            evaluate_network_alerts(&snapshot, None, &[regex_rule], &[], &mut state).is_empty()
        );
    }

    #[test]
    fn helpers_cover_direction_rounding_and_external_ip_logic() {
        assert_eq!(direction_label(Direction::Upload), "upload");
        assert_eq!(direction_label(Direction::Download), "download");
        assert_eq!(direction_label(Direction::Both), "tráfico total");
        assert_eq!(round2(1.234), 1.23);
        assert_eq!(round2(1.235), 1.24);

        assert!(is_external_ip("8.8.8.8"));
        assert!(!is_external_ip("127.0.0.1"));
        assert!(!is_external_ip("10.0.0.1"));
        assert!(!is_external_ip("::1"));
        assert!(!is_external_ip("not-an-ip"));
    }

    #[test]
    fn cooldown_allows_retrigger_after_window_expires() {
        let mut state = EvaluatorState::new();
        let rules = vec![NetworkAlertRule {
            id: "cooldown-expire".to_string(),
            name: "Cooldown expire".to_string(),
            enabled: true,
            condition: AlertCondition::UnusualPort {
                suspicious_ports: vec![4444],
            },
            severity: AlertSeverity::Warning,
            cooldown_seconds: 5,
            notify_ai: false,
        }];

        let mut snapshot = sample();
        snapshot.recent_connections = vec![make_event(42, "8.8.8.8", 4444)];

        assert!(evaluate_network_alerts(&snapshot, None, &rules, &[], &mut state).is_empty());
        snapshot.captured_at_unix_ms += 2_000;
        assert!(evaluate_network_alerts(&snapshot, None, &rules, &[], &mut state).is_empty());
        snapshot.captured_at_unix_ms += 2_000;
        assert_eq!(
            evaluate_network_alerts(&snapshot, None, &rules, &[], &mut state).len(),
            1
        );

        snapshot.captured_at_unix_ms += 6_000;
        assert_eq!(
            evaluate_network_alerts(&snapshot, None, &rules, &[], &mut state).len(),
            1
        );
    }

    #[test]
    fn high_bandwidth_system_rule_covers_download_path() {
        let mut state = EvaluatorState::new();
        let rules = vec![NetworkAlertRule {
            id: "system-download".to_string(),
            name: "System download".to_string(),
            enabled: true,
            condition: AlertCondition::HighBandwidth {
                threshold_mbps: 10.0,
                direction: Direction::Download,
                process: None,
            },
            severity: AlertSeverity::Info,
            cooldown_seconds: 0,
            notify_ai: false,
        }];

        let mut snapshot = sample();
        snapshot.net_rx_bytes_per_sec = 5_000_000;

        assert!(evaluate_network_alerts(&snapshot, None, &rules, &[], &mut state).is_empty());
        snapshot.captured_at_unix_ms += 2_000;
        assert!(evaluate_network_alerts(&snapshot, None, &rules, &[], &mut state).is_empty());
        snapshot.captured_at_unix_ms += 2_000;
        let alerts = evaluate_network_alerts(&snapshot, None, &rules, &[], &mut state);
        assert_eq!(alerts.len(), 1);
        assert_eq!(alerts[0].process_name, None);
        assert!(alerts[0].message.contains("download"));
    }

    fn make_event(pid: u32, dst_ip: &str, dst_port: u16) -> ProcessConnectionEvent {
        ProcessConnectionEvent {
            pid,
            protocol: TransportProtocol::Tcp,
            direction: TrafficDirection::Outbound,
            src_ip: "10.0.0.10".to_string(),
            dst_ip: dst_ip.to_string(),
            src_port: 50_000,
            dst_port,
            bytes: 512,
        }
    }

    fn accent_rule() -> NetworkAlertRule {
        NetworkAlertRule {
            id: "accents".to_string(),
            name: "accents".to_string(),
            enabled: true,
            condition: AlertCondition::UnusualPort {
                suspicious_ports: vec![4444],
            },
            severity: AlertSeverity::Warning,
            cooldown_seconds: 0,
            notify_ai: false,
        }
    }

    #[test]
    fn alert_messages_keep_spanish_accents() {
        let rule = accent_rule();
        let state = EvaluatorState::new();
        let mut snapshot = sample();
        snapshot.recent_connections = vec![
            make_event(42, "8.8.8.8", 4444),
            make_event(42, "8.8.4.4", 443),
            make_event(42, "1.1.1.1", 80),
        ];

        let external = check_new_external_connections(&rule, &snapshot, false, &state)
            .into_iter()
            .next()
            .expect("external connection candidate");
        assert!(
            external
                .message
                .contains("Nueva conexión externa observada hacia"),
            "unexpected message: {}",
            external.message
        );

        let port = check_unusual_port(&rule, &snapshot, &[4444]).expect("unusual port candidate");
        assert!(
            port.message.contains("Conexión a puerto sospechoso"),
            "unexpected message: {}",
            port.message
        );

        let count =
            check_connection_count(&rule, &snapshot, 2, None).expect("connection count candidate");
        assert!(
            count.message.contains("superó el límite de conexiones con"),
            "unexpected message: {}",
            count.message
        );

        snapshot.net_rx_bytes_per_sec = 5_000_000;
        let total = check_high_bandwidth(&rule, &snapshot, 0.0, Direction::Both, None)
            .expect("high bandwidth candidate");
        assert!(
            total.message.contains("El tráfico total superó"),
            "unexpected message: {}",
            total.message
        );
    }
}
