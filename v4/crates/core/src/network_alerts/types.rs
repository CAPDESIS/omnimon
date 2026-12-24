use crate::network::NetworkFlowSample;
use regex::{Regex, RegexBuilder};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};

pub type NetworkSnapshot = NetworkFlowSample;

pub const MAX_ALERT_RULES: usize = 256;
pub const MAX_ALERT_PATTERNS: usize = 10;
pub const MAX_ALERT_PATTERN_LEN: usize = 200;
pub(super) const MAX_ALERT_ID_LEN: usize = 64;
pub(super) const MAX_ALERT_NAME_LEN: usize = 120;
pub(super) const MAX_ALERT_PROCESS_LEN: usize = 120;
pub(super) const MAX_ALERT_COOLDOWN_SECS: u32 = 86_400;
pub(super) const MAX_ALERT_THRESHOLD: f64 = 1_000_000.0;
pub(super) const MAX_ALERT_PORTS: usize = 1024;
pub(super) const MAX_ALERT_CONNECTIONS: usize = 1_000_000;
pub(super) const REGEX_SIZE_LIMIT: usize = 1 << 20;
pub(super) const REGEX_CACHE_CAP: usize = 256;

pub(super) fn compile_alert_pattern(pattern: &str) -> Result<Regex, String> {
    RegexBuilder::new(pattern)
        .size_limit(REGEX_SIZE_LIMIT)
        .build()
        .map_err(|e| format!("invalid regex: {e}"))
}

/// Compile-once cache so the watcher does not rebuild every pattern on each
/// 3s tick. Invalid patterns are cached as `None`.
pub(super) fn cached_pattern(pattern: &str) -> Option<Arc<Regex>> {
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

pub(super) fn check_len(label: &str, value: &str, min: usize, max: usize) -> Result<(), String> {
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
