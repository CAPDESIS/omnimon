mod checks;
#[cfg(test)]
mod tests;
mod types;

pub use types::{
    redact_alert, validate_rules, AlertCondition, AlertSeverity, Direction, NetworkAlert,
    NetworkAlertRule, NetworkSnapshot, MAX_ALERT_PATTERNS, MAX_ALERT_PATTERN_LEN, MAX_ALERT_RULES,
};

use checks::{check_rule, destination_key, is_external_ip, RuleCandidate};
use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::{OnceLock, RwLock};

pub(super) const REQUIRED_CONSECUTIVE_MATCHES: u32 = 3;

/// Mutable per-tick state for the alert evaluator. Holds debounce counters
/// and cooldown timestamps, plus the running set of destinations we've seen.
///
/// This used to be a process-global `OnceLock<RwLock<EvaluatorState>>`, which
/// made tests contaminate each other's counters whenever they ran in parallel.
/// It is now owned by the caller (watcher tick in production, each test in
/// test code), which completely eliminates that class of flake.
#[derive(Default, Debug)]
pub struct EvaluatorState {
    pub(super) consecutive_matches: HashMap<String, u32>,
    pub(super) last_triggered_ms: HashMap<String, u128>,
    pub(super) known_destinations: HashSet<String>,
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
pub(in crate::network_alerts) fn retain_rule_debounce(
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

pub(super) fn clear_rule_debounce(rule: &NetworkAlertRule, state: &mut EvaluatorState) {
    let prefix = format!("{}:", rule.id);
    state
        .consecutive_matches
        .retain(|key, _| !key.starts_with(&prefix));
}

/// Clear the globally configured rule set. The per-tick evaluator state is
/// now owned by the caller, so this function no longer resets counters —
/// callers create a fresh [`EvaluatorState`] for each test.
pub fn reset_network_alert_state_for_tests() {
    rules_write().clear();
}
