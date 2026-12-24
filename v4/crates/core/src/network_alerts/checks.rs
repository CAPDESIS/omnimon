use super::types::{
    cached_pattern, AlertCondition, Direction, NetworkAlertRule, NetworkSnapshot,
    MAX_ALERT_PATTERNS, MAX_ALERT_PATTERN_LEN,
};
use super::EvaluatorState;
use crate::network::ProcessConnectionEvent;
use std::collections::{HashMap, HashSet};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

pub(super) struct RuleCandidate {
    pub(super) debounce_key: String,
    pub(super) cooldown_key: String,
    pub(super) condition_kind: String,
    pub(super) message: String,
    pub(super) process_name: Option<String>,
    pub(super) pid: Option<u32>,
    pub(super) destination: Option<String>,
    pub(super) bandwidth_mbps: Option<f64>,
    pub(super) connection_count: Option<usize>,
    pub(super) details: Vec<String>,
}

pub(super) fn check_rule(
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

pub(super) fn check_high_bandwidth(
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
pub(super) fn check_new_external_connections(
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

pub(super) fn check_unusual_port(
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

pub(super) fn check_process_spike(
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

pub(super) fn check_connection_count(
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

pub(super) fn check_suspicious_destination(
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

pub(super) fn throughput_direction_mbps(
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

pub(super) fn bytes_per_sec_to_mbps(bytes_per_sec: u64) -> f64 {
    (bytes_per_sec as f64 * 8.0) / 1_000_000.0
}

pub(super) fn direction_label(direction: Direction) -> &'static str {
    match direction {
        Direction::Upload => "upload",
        Direction::Download => "download",
        Direction::Both => "tráfico total",
    }
}

pub(super) fn destination_key(event: &ProcessConnectionEvent) -> String {
    format!("{}:{}", event.dst_ip, event.dst_port)
}

pub(super) fn is_external_ip(ip: &str) -> bool {
    let Ok(addr) = ip.parse::<IpAddr>() else {
        return false;
    };

    match addr {
        IpAddr::V4(v4) => !is_private_v4(v4),
        IpAddr::V6(v6) => !is_private_v6(v6),
    }
}

pub(super) fn is_private_v4(ip: Ipv4Addr) -> bool {
    ip.is_private()
        || ip.is_loopback()
        || ip.is_link_local()
        || ip.is_broadcast()
        || ip.is_documentation()
}

pub(super) fn is_private_v6(ip: Ipv6Addr) -> bool {
    ip.is_loopback() || ip.is_unspecified() || ip.is_unique_local() || ip.is_unicast_link_local()
}

pub(super) fn round2(value: f64) -> f64 {
    (value * 100.0).round() / 100.0
}
