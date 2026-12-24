#[allow(unused_imports)]
use super::checks::*;
#[allow(unused_imports)]
use super::types::*;
use super::*;
use crate::network::ProcessConnectionEvent;
use std::sync::Arc;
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

    assert!(evaluate_network_alerts(&snapshot, None, &warmup_rules, &[], &mut state).is_empty());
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
    assert!(evaluate_network_alerts(&snapshot, None, &[disabled_rule], &[], &mut state).is_empty());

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
    assert!(evaluate_network_alerts(&snapshot, None, &[count_rule], &[], &mut state).is_empty());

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
    assert!(evaluate_network_alerts(&snapshot, None, &[regex_rule], &[], &mut state).is_empty());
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

#[test]
fn validate_rules_rejects_excess_ports_multiplier_and_connection_limits() {
    let base_rule = |id: &str, condition: AlertCondition| NetworkAlertRule {
        id: id.to_string(),
        name: "boundary rule".to_string(),
        enabled: true,
        condition,
        severity: AlertSeverity::Warning,
        cooldown_seconds: 60,
        notify_ai: false,
    };

    assert!(validate_rules(&[base_rule(
        "ext-ok",
        AlertCondition::NewExternalConnection {
            exclude_known: true,
        },
    )])
    .is_ok());

    let too_many_ports = validate_rules(&[base_rule(
        "ports-max",
        AlertCondition::UnusualPort {
            suspicious_ports: (0..=MAX_ALERT_PORTS as u16).collect(),
        },
    )]);
    assert!(too_many_ports.is_err());

    let bad_mult = validate_rules(&[base_rule(
        "mult-max",
        AlertCondition::ProcessNetworkSpike {
            process_name: "curl".to_string(),
            multiplier: MAX_ALERT_THRESHOLD + 1.0,
        },
    )]);
    assert!(bad_mult.is_err());

    let bad_conn_count = validate_rules(&[base_rule(
        "conn-max",
        AlertCondition::ConnectionCountExceeded {
            max_connections: MAX_ALERT_CONNECTIONS + 1,
            process: None,
        },
    )]);
    assert!(bad_conn_count.is_err());

    let bad_conn_proc = validate_rules(&[base_rule(
        "conn-proc",
        AlertCondition::ConnectionCountExceeded {
            max_connections: 10,
            process: Some("x".repeat(MAX_ALERT_PROCESS_LEN + 1)),
        },
    )]);
    assert!(bad_conn_proc.is_err());
}

#[test]
fn evaluator_state_clear_resets_counters_and_known_destinations() {
    let mut state = EvaluatorState::new();
    state.consecutive_matches.insert("r1".to_string(), 3);
    state.last_triggered_ms.insert("r1".to_string(), 1000);
    state.remember_destinations(["1.1.1.1:443".to_string()]);
    assert!(!state.known_destinations.is_empty());

    state.clear();
    assert!(state.consecutive_matches.is_empty());
    assert!(state.last_triggered_ms.is_empty());
    assert!(state.known_destinations.is_empty());
    assert!(state.known_destinations_order.is_empty());
}
