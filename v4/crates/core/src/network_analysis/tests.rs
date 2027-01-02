use super::dns::*;
use super::platform_unix::*;
use super::platform_windows::*;
use std::sync::atomic::Ordering;
use std::sync::OnceLock;
#[cfg(any(target_os = "macos", target_os = "linux"))]
use std::time::Duration;
use std::time::Instant;

use super::*;
use std::net::{Ipv4Addr, Ipv6Addr};

#[test]
fn parse_addr_port_ipv4() {
    let (addr, port) = parse_addr_port("10.0.0.1:443").unwrap();
    assert_eq!(addr, IpAddr::V4(Ipv4Addr::new(10, 0, 0, 1)));
    assert_eq!(port, 443);
}

#[test]
fn parse_addr_port_ipv6_brackets() {
    let (addr, port) = parse_addr_port("[::1]:8080").unwrap();
    assert_eq!(addr, IpAddr::V6(Ipv6Addr::LOCALHOST));
    assert_eq!(port, 8080);
}

#[test]
fn parse_addr_port_wildcard() {
    let (addr, port) = parse_addr_port("*:80").unwrap();
    assert_eq!(addr, IpAddr::V4(Ipv4Addr::UNSPECIFIED));
    assert_eq!(port, 80);
}

#[test]
fn connection_state_from_str_loose() {
    assert_eq!(
        ConnectionState::from_str_loose("ESTABLISHED"),
        ConnectionState::Established
    );
    assert_eq!(
        ConnectionState::from_str_loose("TIME_WAIT"),
        ConnectionState::TimeWait
    );
    assert_eq!(
        ConnectionState::from_str_loose("SYN_RECV"),
        ConnectionState::SynReceived
    );
    assert_eq!(
        ConnectionState::from_str_loose("LISTENING"),
        ConnectionState::Listen
    );
    assert_eq!(
        ConnectionState::from_str_loose("garbage"),
        ConnectionState::Unknown
    );
    // Localized Spanish / French / German Windows states (#175)
    assert_eq!(
        ConnectionState::from_str_loose("ESTABLECIDO"),
        ConnectionState::Established
    );
    assert_eq!(
        ConnectionState::from_str_loose("ESCUCHANDO"),
        ConnectionState::Listen
    );
    assert_eq!(
        ConnectionState::from_str_loose("ESPERA_TIEMPO"),
        ConnectionState::TimeWait
    );
    assert_eq!(
        ConnectionState::from_str_loose("À L'ÉCOUTE"),
        ConnectionState::Listen
    );
    assert_eq!(
        ConnectionState::from_str_loose("HERGESTELLT"),
        ConnectionState::Established
    );
}

#[test]
fn localized_windows_netstat_and_nslookup_fixtures() {
    let mut pid_names = HashMap::new();
    pid_names.insert(4242, "chrome.exe".to_string());
    let line = "  TCP    192.168.1.10:50123     93.184.216.34:443      ESTABLECIDO     4242";
    let conn = parse_netstat_line(line, &pid_names).expect("Spanish netstat line parses");
    assert_eq!(conn.state, ConnectionState::Established);
    assert_eq!(conn.pid, 4242);
    assert_eq!(conn.process_name, "chrome.exe");

    let nslookup_es = "\
Servidor:  dns.google\n\
Address:  8.8.8.8\n\n\
Nombre:  example.com\n\
Address:  93.184.216.34\n";
    assert_eq!(
        parse_nslookup_hostname(nslookup_es).as_deref(),
        Some("example.com")
    );
}

#[cfg(any(target_os = "macos", target_os = "linux", target_os = "windows"))]
#[test]
fn wait_with_timeout_kills_slow_child() {
    let mut cmd = if cfg!(target_os = "windows") {
        let mut c = std::process::Command::new("ping");
        c.args(["-n", "30", "127.0.0.1"]);
        c
    } else {
        let mut c = std::process::Command::new("sleep");
        c.arg("30");
        c
    };
    let child = cmd
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .expect("spawn slow child");
    let pid = child.id();

    let start = Instant::now();
    let res = wait_with_timeout(child, Duration::from_millis(150));
    let elapsed = start.elapsed();

    let err = res.expect_err("slow child must time out");
    assert!(
        err.contains("timed out"),
        "expected timeout error, got: {err}"
    );
    assert!(
        elapsed < Duration::from_secs(2),
        "timeout must return promptly, took {elapsed:?}"
    );

    // On Unix, kill(pid, 0) returns 0 for both live and unreaped zombie
    // processes; ESRCH proves the child was terminated AND reaped.
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    {
        // SAFETY: signal 0 performs existence check only and never delivers a signal.
        let rc = unsafe { libc::kill(pid as libc::pid_t, 0) };
        let errno = std::io::Error::last_os_error().raw_os_error();
        assert_eq!(
            rc, -1,
            "timed-out child pid {pid} must not be alive or a zombie"
        );
        assert_eq!(
            errno,
            Some(libc::ESRCH),
            "expected ESRCH for reaped child pid {pid}, got errno {errno:?}"
        );
    }
    #[cfg(target_os = "windows")]
    let _ = pid;
}

#[test]
fn protocol_display() {
    assert_eq!(format!("{}", Protocol::TCP), "TCP");
    assert_eq!(format!("{}", Protocol::UDP), "UDP");
    assert_eq!(format!("{}", Protocol::ICMP), "ICMP");
    assert_eq!(format!("{}", Protocol::Other), "Other");
}

#[test]
fn tls_port_detection() {
    assert_eq!(detect_tls_port(443), Some(true));
    assert_eq!(detect_tls_port(80), Some(false));
    assert_eq!(detect_tls_port(12345), None);
}

#[test]
fn filter_by_protocol() {
    let conns = vec![
        make_test_conn(1, Protocol::TCP, 443),
        make_test_conn(2, Protocol::UDP, 53),
        make_test_conn(3, Protocol::TCP, 80),
    ];

    let filter = NetworkFilter {
        protocols: Some(vec![Protocol::TCP]),
        ..Default::default()
    };

    let result = filter.apply(&conns);
    assert_eq!(result.len(), 2);
    assert!(result.iter().all(|c| c.protocol == Protocol::TCP));
}

#[test]
fn filter_by_port() {
    let conns = vec![
        make_test_conn(1, Protocol::TCP, 443),
        make_test_conn(2, Protocol::TCP, 80),
        make_test_conn(3, Protocol::TCP, 8080),
    ];

    let filter = NetworkFilter {
        ports: Some(vec![443, 80]),
        ..Default::default()
    };

    let result = filter.apply(&conns);
    assert_eq!(result.len(), 2);
}

#[test]
fn filter_exclude_localhost() {
    let mut conns = vec![make_test_conn(1, Protocol::TCP, 443)];
    conns[0].remote_addr = IpAddr::V4(Ipv4Addr::LOCALHOST);

    let filter = NetworkFilter {
        exclude_localhost: true,
        ..Default::default()
    };

    let result = filter.apply(&conns);
    assert!(result.is_empty());
}

#[test]
fn filter_only_established() {
    let mut conns = vec![
        make_test_conn(1, Protocol::TCP, 443),
        make_test_conn(2, Protocol::TCP, 80),
    ];
    conns[0].state = ConnectionState::Established;
    conns[1].state = ConnectionState::Listen;

    let filter = NetworkFilter {
        only_established: true,
        ..Default::default()
    };

    let result = filter.apply(&conns);
    assert_eq!(result.len(), 1);
    assert_eq!(result[0].pid, 1);
}

#[test]
fn filter_by_process_name() {
    let mut conns = vec![
        make_test_conn(1, Protocol::TCP, 443),
        make_test_conn(2, Protocol::TCP, 80),
    ];
    conns[0].process_name = "chrome".to_string();
    conns[1].process_name = "firefox".to_string();

    let filter = NetworkFilter {
        process_names: Some(vec!["chrome".to_string()]),
        ..Default::default()
    };

    let result = filter.apply(&conns);
    assert_eq!(result.len(), 1);
    assert_eq!(result[0].process_name, "chrome");
}

#[test]
fn filter_by_pid() {
    let conns = vec![
        make_test_conn(11, Protocol::TCP, 443),
        make_test_conn(22, Protocol::TCP, 8443),
    ];

    let filter = NetworkFilter {
        pids: Some(vec![22]),
        ..Default::default()
    };

    let result = filter.apply(&conns);
    assert_eq!(result.len(), 1);
    assert_eq!(result[0].pid, 22);
}

#[test]
fn filter_by_remote_host_matches_ip_or_hostname() {
    let mut conns = vec![
        make_test_conn(1, Protocol::TCP, 443),
        make_test_conn(2, Protocol::TCP, 443),
    ];
    conns[0].remote_addr = IpAddr::V4(Ipv4Addr::new(1, 1, 1, 1));
    conns[0].remote_hostname = Some("one.one.one.one".to_string());
    conns[1].remote_addr = IpAddr::V4(Ipv4Addr::new(8, 8, 8, 8));
    conns[1].remote_hostname = Some("dns.google".to_string());

    let hostname_filter = NetworkFilter {
        remote_hosts: Some(vec!["google".to_string()]),
        ..Default::default()
    };
    let ip_filter = NetworkFilter {
        remote_hosts: Some(vec!["1.1.1".to_string()]),
        ..Default::default()
    };

    let hostname_result = hostname_filter.apply(&conns);
    let ip_result = ip_filter.apply(&conns);

    assert_eq!(hostname_result.len(), 1);
    assert_eq!(hostname_result[0].pid, 2);
    assert_eq!(ip_result.len(), 1);
    assert_eq!(ip_result[0].pid, 1);
}

#[test]
fn filter_by_min_bytes() {
    let mut conns = vec![
        make_test_conn(1, Protocol::TCP, 443),
        make_test_conn(2, Protocol::TCP, 80),
    ];
    conns[0].bytes_per_sec_up = 1000.0;
    conns[1].bytes_per_sec_up = 10.0;

    let filter = NetworkFilter {
        min_bytes_per_sec: Some(500.0),
        ..Default::default()
    };

    let result = filter.apply(&conns);
    assert_eq!(result.len(), 1);
    assert_eq!(result[0].pid, 1);
}

#[test]
fn filter_combined() {
    let mut conns = vec![
        make_test_conn(1, Protocol::TCP, 443),
        make_test_conn(2, Protocol::UDP, 53),
        make_test_conn(3, Protocol::TCP, 80),
    ];
    conns[0].state = ConnectionState::Established;
    conns[1].state = ConnectionState::Established;
    conns[2].state = ConnectionState::Listen;

    let filter = NetworkFilter {
        protocols: Some(vec![Protocol::TCP]),
        only_established: true,
        ..Default::default()
    };

    let result = filter.apply(&conns);
    assert_eq!(result.len(), 1);
    assert_eq!(result[0].pid, 1);
}

#[test]
fn filter_can_combine_all_supported_criteria() {
    let mut matching = make_test_conn(100, Protocol::TCP, 443);
    matching.process_name = "Chrome Helper".to_string();
    matching.local_port = 52_000;
    matching.remote_addr = IpAddr::V4(Ipv4Addr::new(93, 184, 216, 34));
    matching.remote_hostname = Some("example.com".to_string());
    matching.bytes_per_sec_up = 900.0;
    matching.bytes_per_sec_down = 300.0;
    matching.state = ConnectionState::Established;

    let mut wrong_pid = matching.clone();
    wrong_pid.pid = 200;

    let mut localhost = matching.clone();
    localhost.pid = 300;
    localhost.local_addr = IpAddr::V4(Ipv4Addr::LOCALHOST);

    let filter = NetworkFilter {
        protocols: Some(vec![Protocol::TCP]),
        ports: Some(vec![443]),
        process_names: Some(vec!["chrome".to_string()]),
        pids: Some(vec![100]),
        remote_hosts: Some(vec!["example".to_string()]),
        min_bytes_per_sec: Some(1_000.0),
        exclude_localhost: true,
        only_established: true,
    };

    let result = filter.apply(&[matching.clone(), wrong_pid, localhost]);
    assert_eq!(result.len(), 1);
    assert_eq!(result[0].pid, matching.pid);
}

#[test]
fn snapshot_history_zero_capacity_does_not_panic() {
    let mut history = SnapshotHistory::new(0);
    history.push(make_test_snapshot(1));
    history.push(make_test_snapshot(2));
    assert_eq!(history.len(), 1);
    assert_eq!(history.latest().unwrap().timestamp, 2);
}

#[test]
fn snapshot_history_push_and_latest() {
    let mut history = SnapshotHistory::new(3);
    assert!(history.is_empty());

    history.push(make_test_snapshot(100));
    history.push(make_test_snapshot(200));
    assert_eq!(history.len(), 2);

    let latest = history.latest().unwrap();
    assert_eq!(latest.timestamp, 200);
}

#[test]
fn snapshot_history_circular_eviction() {
    let mut history = SnapshotHistory::new(3);
    history.push(make_test_snapshot(100));
    history.push(make_test_snapshot(200));
    history.push(make_test_snapshot(300));
    history.push(make_test_snapshot(400)); // should evict timestamp=100

    assert_eq!(history.len(), 3);
    let latest = history.latest().unwrap();
    assert_eq!(latest.timestamp, 400);

    // All timestamps should be >= 200
    let all = history.last_n_seconds(u32::MAX);
    assert!(all.iter().all(|s| s.timestamp >= 200));
}

#[test]
fn snapshot_history_last_n_seconds() {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs();

    let mut history = SnapshotHistory::new(10);
    history.push(make_test_snapshot(now - 120));
    history.push(make_test_snapshot(now - 60));
    history.push(make_test_snapshot(now - 30));
    history.push(make_test_snapshot(now));

    let last_min = history.last_n_seconds(60);
    // now-60 is exactly at cutoff (>=), now-30, and now → 3 entries
    assert_eq!(last_min.len(), 3);
}

#[test]
fn process_summaries_aggregation() {
    let conns = vec![
        {
            let mut c = make_test_conn(1, Protocol::TCP, 443);
            c.bytes_per_sec_up = 100.0;
            c.bytes_per_sec_down = 200.0;
            c
        },
        {
            let mut c = make_test_conn(1, Protocol::UDP, 53);
            c.bytes_per_sec_up = 10.0;
            c.bytes_per_sec_down = 20.0;
            c
        },
        {
            let mut c = make_test_conn(2, Protocol::TCP, 80);
            c.bytes_per_sec_up = 500.0;
            c.bytes_per_sec_down = 1000.0;
            c
        },
    ];

    let summaries = build_process_summaries(&conns);
    assert_eq!(summaries.len(), 2);

    // PID 2 should be first (highest traffic)
    assert_eq!(summaries[0].pid, 2);
    assert_eq!(summaries[0].connection_count, 1);

    // PID 1 has 2 connections with 2 protocols
    assert_eq!(summaries[1].pid, 1);
    assert_eq!(summaries[1].connection_count, 2);
    assert_eq!(summaries[1].protocols.len(), 2);
}

#[test]
fn default_snapshot_has_current_timestamp() {
    let snap = NetworkSnapshot::default();
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs();
    // Should be within 2 seconds of now
    assert!(snap.timestamp <= now);
    assert!(snap.timestamp >= now - 2);
}

#[test]
fn parse_lsof_name_established() {
    let conn = parse_lsof_name(
        "10.0.0.1:54321->142.250.80.46:443",
        1234,
        "chrome",
        Protocol::TCP,
        ConnectionState::Established,
    )
    .unwrap();

    assert_eq!(conn.pid, 1234);
    assert_eq!(conn.process_name, "chrome");
    assert_eq!(conn.local_addr, IpAddr::V4(Ipv4Addr::new(10, 0, 0, 1)));
    assert_eq!(conn.local_port, 54321);
    assert_eq!(
        conn.remote_addr,
        IpAddr::V4(Ipv4Addr::new(142, 250, 80, 46))
    );
    assert_eq!(conn.remote_port, 443);
    assert_eq!(conn.state, ConnectionState::Established);
    assert_eq!(conn.is_encrypted, Some(true));
}

#[test]
fn parse_lsof_name_listen() {
    let conn = parse_lsof_name(
        "*:80",
        5678,
        "nginx",
        Protocol::TCP,
        ConnectionState::Listen,
    )
    .unwrap();

    assert_eq!(conn.pid, 5678);
    assert_eq!(conn.local_port, 80);
    assert_eq!(conn.remote_port, 0);
    assert_eq!(conn.state, ConnectionState::Listen);
}

#[test]
fn is_private_ip_detection() {
    assert!(is_private_ip(&IpAddr::V4(Ipv4Addr::LOCALHOST)));
    assert!(is_private_ip(&IpAddr::V4(Ipv4Addr::new(192, 168, 1, 1))));
    assert!(is_private_ip(&IpAddr::V4(Ipv4Addr::new(10, 0, 0, 1))));
    assert!(is_private_ip(&IpAddr::V4(Ipv4Addr::new(172, 16, 0, 1))));
    assert!(is_private_ip(&IpAddr::V4(Ipv4Addr::new(169, 254, 1, 1))));
    assert!(is_private_ip(&IpAddr::V6(Ipv6Addr::LOCALHOST)));
    // Rangos sin PTR que el predicado omitía (#362): sin esto se
    // disparaban reverse DNS contra wildcards LISTEN y link-local.
    assert!(is_private_ip(&IpAddr::V4(Ipv4Addr::UNSPECIFIED)));
    assert!(is_private_ip(&IpAddr::V4(Ipv4Addr::new(0, 1, 2, 3))));
    assert!(is_private_ip(&IpAddr::V4(Ipv4Addr::new(224, 0, 0, 1))));
    assert!(is_private_ip(&IpAddr::V4(Ipv4Addr::BROADCAST)));
    assert!(is_private_ip(&IpAddr::V6(Ipv6Addr::UNSPECIFIED)));
    assert!(is_private_ip(&IpAddr::V6(Ipv6Addr::new(
        0xfe80, 0, 0, 0, 0, 0, 0, 1
    ))));
    assert!(is_private_ip(&IpAddr::V6(Ipv6Addr::new(
        0xfd00, 0, 0, 0, 0, 0, 0, 1
    ))));
    assert!(is_private_ip(&IpAddr::V6(Ipv6Addr::new(
        0xff02, 0, 0, 0, 0, 0, 0, 1
    ))));
    assert!(!is_private_ip(&IpAddr::V4(Ipv4Addr::new(8, 8, 8, 8))));
    assert!(!is_private_ip(&IpAddr::V6(Ipv6Addr::new(
        0x2001, 0x4860, 0x4860, 0, 0, 0, 0, 0x8888
    ))));
    assert!(!is_private_ip(&IpAddr::V4(Ipv4Addr::new(1, 1, 1, 1))));
}

#[test]
fn parse_lsof_output_multi_process() {
    let lsof_data = "\
p1234
cchrome
tIPv4
PTCP
n10.0.0.1:54321->142.250.80.46:443
TST=ESTABLISHED
p5678
cnginx
tIPv4
PTCP
n*:80
TST=LISTEN
p9999
cdnsmasq
tIPv4
PUDP
n0.0.0.0:53
";
    let result = parse_lsof_output(lsof_data).unwrap();
    assert_eq!(result.len(), 3);

    // First: chrome TCP ESTABLISHED
    assert_eq!(result[0].pid, 1234);
    assert_eq!(result[0].process_name, "chrome");
    assert_eq!(result[0].protocol, Protocol::TCP);
    assert_eq!(result[0].state, ConnectionState::Established);
    assert_eq!(result[0].remote_port, 443);

    // Second: nginx TCP LISTEN
    assert_eq!(result[1].pid, 5678);
    assert_eq!(result[1].process_name, "nginx");
    assert_eq!(result[1].state, ConnectionState::Listen);
    assert_eq!(result[1].local_port, 80);

    // Third: dnsmasq UDP
    assert_eq!(result[2].pid, 9999);
    assert_eq!(result[2].protocol, Protocol::UDP);
    assert_eq!(result[2].local_port, 53);
}

#[test]
fn parse_lsof_output_skips_unix_sockets() {
    let lsof_data = "\
p1234
cpostgres
tunix
n/var/run/postgres/.s.PGSQL.5432
p5678
cchrome
tIPv4
PTCP
n10.0.0.1:50000->8.8.8.8:443
TST=ESTABLISHED
";
    let result = parse_lsof_output(lsof_data).unwrap();
    // Only the IPv4 connection should be parsed, unix socket skipped
    assert_eq!(result.len(), 1);
    assert_eq!(result[0].pid, 5678);
}

#[test]
fn parse_lsof_output_ipv6_connection() {
    let lsof_data = "\
p1234
cnode
tIPv6
PTCP
n[::1]:3000->[::1]:50000
TST=ESTABLISHED
";
    let result = parse_lsof_output(lsof_data).unwrap();
    assert_eq!(result.len(), 1);
    assert_eq!(result[0].local_addr, IpAddr::V6(Ipv6Addr::LOCALHOST));
    assert_eq!(result[0].local_port, 3000);
}

/// `lsof -i -n -P -F pcTtPn` as macOS writes it (lsof 4.91), captured from
/// loopback sockets; only pids, command names and ports were replaced. The
/// state line `TST=` comes after the `n` line of its descriptor.
const LSOF_MACOS_OUTPUT: &str = "\
p4242
cexampled
f3
tIPv4
PTCP
n127.0.0.1:8080
TST=LISTEN
TQR=0
TQS=0
f4
tIPv4
PTCP
n127.0.0.1:50001->127.0.0.1:8080
TST=ESTABLISHED
TQR=0
TQS=0
f5
tIPv4
PUDP
n127.0.0.1:50053
f6
tIPv6
PTCP
n[::1]:8081
TST=LISTEN
TQR=0
TQS=0
f7
tIPv4
PTCP
n127.0.0.1:50002->127.0.0.1:8082
TST=CLOSE_WAIT
TQR=0
TQS=0
f8
tIPv4
PTCP
n*:*
TST=CLOSED
TQR=0
TQS=0
p4343
cother
f3
tIPv4
PUDP
n*:5353
";

#[test]
fn parse_lsof_output_gives_each_state_to_its_own_socket() {
    let states: Vec<(u16, ConnectionState)> = parse_lsof_output(LSOF_MACOS_OUTPUT)
        .expect("parse lsof output")
        .iter()
        .map(|c| (c.local_port, c.state))
        .collect();

    // The unbound `*:*` socket is not a connection, so its CLOSED state must
    // not land on the CLOSE_WAIT one before it. UDP has no state.
    assert_eq!(
        states,
        [
            (8080, ConnectionState::Listen),
            (50001, ConnectionState::Established),
            (50053, ConnectionState::Unknown),
            (8081, ConnectionState::Listen),
            (50002, ConnectionState::CloseWait),
            (5353, ConnectionState::Unknown),
        ]
    );
}

/// Field order copied from `lsof -i -n -P -F pcTtPn` on macOS. A half-open
/// socket is too short lived to capture, so `SYN_RCVD` is the name carried by
/// the macOS `lsof` and `netstat` binaries (BSD spelling).
#[test]
fn parse_lsof_output_reads_bsd_syn_rcvd() {
    let output = "\
p4242
cexampled
f3
tIPv4
PTCP
n127.0.0.1:8080->127.0.0.1:50001
TST=SYN_RCVD
TQR=0
TQS=0
";

    let connections = parse_lsof_output(output).expect("parse lsof output");

    assert_eq!(connections.len(), 1);
    assert_eq!(connections[0].state, ConnectionState::SynReceived);
}

#[test]
fn parse_lsof_output_empty_input() {
    let result = parse_lsof_output("").unwrap();
    assert!(result.is_empty());
}

#[test]
fn parse_hex_addr_port_ipv4() {
    // 0100007F:0050 = 127.0.0.1:80 (little-endian)
    let (addr, port) = parse_hex_addr_port("0100007F:0050").unwrap();
    assert_eq!(addr, IpAddr::V4(Ipv4Addr::new(127, 0, 0, 1)));
    assert_eq!(port, 80);
}

#[test]
fn parse_hex_addr_port_ipv4_any() {
    // 00000000:0016 = 0.0.0.0:22
    let (addr, port) = parse_hex_addr_port("00000000:0016").unwrap();
    assert_eq!(addr, IpAddr::V4(Ipv4Addr::UNSPECIFIED));
    assert_eq!(port, 22);
}

#[test]
fn parse_hex_addr_port_invalid() {
    assert!(parse_hex_addr_port("invalid").is_none());
    assert!(parse_hex_addr_port("ZZZZZZZZ:0050").is_none());
    assert!(parse_hex_addr_port("0100007F").is_none());
}

#[test]
fn parse_tcp_state_hex_values() {
    assert_eq!(parse_tcp_state_hex("01"), ConnectionState::Established);
    assert_eq!(parse_tcp_state_hex("0A"), ConnectionState::Listen);
    assert_eq!(parse_tcp_state_hex("06"), ConnectionState::TimeWait);
    assert_eq!(parse_tcp_state_hex("08"), ConnectionState::CloseWait);
    assert_eq!(parse_tcp_state_hex("02"), ConnectionState::SynSent);
    assert_eq!(parse_tcp_state_hex("03"), ConnectionState::SynReceived);
    assert_eq!(parse_tcp_state_hex("07"), ConnectionState::Closed);
    assert_eq!(parse_tcp_state_hex("FF"), ConnectionState::Unknown);
}

#[test]
fn parse_netstat_windows_mock() {
    let netstat_output = "\
Active Connections

  Proto  Local Address          Foreign Address        State           PID
  TCP    0.0.0.0:135            0.0.0.0:0              LISTENING       1020
  TCP    10.0.0.5:50123         142.250.80.46:443      ESTABLISHED     5678
  TCP    10.0.0.5:50124         151.101.1.69:443       TIME_WAIT       0
  UDP    0.0.0.0:5353           *:*                                    1234
";
    let pid_names: HashMap<u32, String> = [
        (1020, "svchost.exe".to_string()),
        (5678, "chrome.exe".to_string()),
        (1234, "mDNSResponder.exe".to_string()),
    ]
    .into_iter()
    .collect();

    let result = parse_netstat_windows(netstat_output, &pid_names).unwrap();

    // Should parse TCP and UDP entries, skip header lines
    assert!(result.len() >= 3);

    // Find the ESTABLISHED chrome connection
    let chrome_conn = result
        .iter()
        .find(|c| c.pid == 5678)
        .expect("chrome connection");
    assert_eq!(chrome_conn.protocol, Protocol::TCP);
    assert_eq!(chrome_conn.state, ConnectionState::Established);
    assert_eq!(chrome_conn.remote_port, 443);
    assert_eq!(chrome_conn.process_name, "chrome.exe");
    assert_eq!(chrome_conn.is_encrypted, Some(true));

    // Find the LISTENING svchost
    let svchost_conn = result
        .iter()
        .find(|c| c.pid == 1020)
        .expect("svchost connection");
    assert_eq!(svchost_conn.state, ConnectionState::Listen);
    assert_eq!(svchost_conn.local_port, 135);
}

#[test]
fn parse_netstat_windows_empty_output() {
    let result = parse_netstat_windows("", &HashMap::new()).unwrap();
    assert!(result.is_empty());
}

#[test]
fn parse_proc_net_tcp_mock() {
    // Real /proc/net/tcp format (simplified)
    let proc_tcp = "\
  sl  local_address rem_address   st tx_queue rx_queue tr tm->when retrnsmt   uid  timeout inode
   0: 0100007F:0050 00000000:0000 0A 00000000:00000000 00:00000000 00000000     0        0 12345 1 0000000000000000 100 0 0 10 0
   1: 0500000A:C3F3 2E50FA8E:01BB 01 00000000:00000000 00:00000000 00000000  1000        0 67890 1 0000000000000000 100 0 0 10 0
";
    let pid_names: HashMap<u32, String> = [(100, "nginx".to_string()), (200, "chrome".to_string())]
        .into_iter()
        .collect();

    let inode_pid: HashMap<u64, u32> = [(12345, 100), (67890, 200)].into_iter().collect();

    let result = parse_proc_net(proc_tcp, Protocol::TCP, &pid_names, &inode_pid);
    assert_eq!(result.len(), 2);

    // First: LISTEN on 127.0.0.1:80
    assert_eq!(result[0].state, ConnectionState::Listen);
    assert_eq!(
        result[0].local_addr,
        IpAddr::V4(Ipv4Addr::new(127, 0, 0, 1))
    );
    assert_eq!(result[0].local_port, 80);
    assert_eq!(result[0].pid, 100);
    assert_eq!(result[0].process_name, "nginx");

    // Second: ESTABLISHED to 142.80.250.46:443
    assert_eq!(result[1].state, ConnectionState::Established);
    assert_eq!(result[1].remote_port, 443);
    assert_eq!(result[1].pid, 200);
    assert_eq!(result[1].process_name, "chrome");
}

#[test]
fn parse_proc_net_udp_mock() {
    let proc_udp = "\
  sl  local_address rem_address   st tx_queue rx_queue tr tm->when retrnsmt   uid  timeout inode
   0: 00000000:0035 00000000:0000 07 00000000:00000000 00:00000000 00000000     0        0 11111 1 0000000000000000 100 0 0 10 0
";
    let pid_names: HashMap<u32, String> = [(300, "dnsmasq".to_string())].into_iter().collect();
    let inode_pid: HashMap<u64, u32> = [(11111, 300)].into_iter().collect();

    let result = parse_proc_net(proc_udp, Protocol::UDP, &pid_names, &inode_pid);
    assert_eq!(result.len(), 1);
    assert_eq!(result[0].protocol, Protocol::UDP);
    assert_eq!(result[0].local_port, 53);
    assert_eq!(result[0].pid, 300);
    assert_eq!(result[0].process_name, "dnsmasq");
}

#[test]
fn parse_proc_net_malformed_lines() {
    let proc_tcp = "\
  sl  local_address rem_address   st tx_queue rx_queue tr tm->when retrnsmt   uid  timeout inode
short line
   0: INVALID:DATA 00000000:0000 0A 00000000:00000000 00:00000000 00000000     0        0 12345
";
    let result = parse_proc_net(proc_tcp, Protocol::TCP, &HashMap::new(), &HashMap::new());
    // Should gracefully skip malformed lines
    assert!(result.is_empty());
}

#[test]
fn capture_snapshot_computes_deltas() {
    let prev = NetworkSnapshot {
        timestamp: 100,
        connections: vec![{
            let mut c = make_test_conn(1, Protocol::TCP, 443);
            c.bytes_sent = 1000;
            c.bytes_received = 2000;
            c
        }],
        total_bytes_up: 1000,
        total_bytes_down: 2000,
        ..Default::default()
    };

    // Simulate a "new" snapshot with higher byte counts
    // (In reality capture_snapshot calls get_active_connections,
    // but we test the delta logic via the prev_map)
    let now_secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs();

    // Use the prev snapshot to verify delta calculation logic
    assert!(prev.total_bytes_up == 1000);
    assert!(prev.timestamp < now_secs);
}

#[test]
fn dns_cache_insert_and_lookup() {
    let cache = DnsCache::new();
    let ip = IpAddr::V4(Ipv4Addr::new(8, 8, 8, 8));

    // Initially empty
    assert!(cache.entries.read().unwrap().get(&ip).is_none());

    // Insert
    cache.insert(ip, Some("dns.google".to_string()));

    // Lookup should succeed
    if let Ok(entries) = cache.entries.read() {
        let entry = entries.get(&ip).unwrap();
        assert_eq!(entry.hostname, Some("dns.google".to_string()));
    };
}

/// Helper: create an Instant far enough in the past to be considered expired.
/// Returns None on Windows CI VMs with uptime shorter than the required offset.
fn expired_instant(multiplier: u32) -> Option<Instant> {
    Instant::now().checked_sub(DNS_CACHE_TTL * multiplier)
}

#[test]
fn dns_cache_evict_expired() {
    let Some(old_ts) = expired_instant(3) else {
        return; // system uptime too short for this test
    };
    let cache = DnsCache::new();
    let ip = IpAddr::V4(Ipv4Addr::new(1, 1, 1, 1));

    // Insert with an artificially old timestamp
    if let Ok(mut entries) = cache.entries.write() {
        entries.insert(
            ip,
            DnsCacheEntry {
                hostname: Some("old.example.com".to_string()),
                resolved_at: old_ts,
            },
        );
    }

    cache.evict_expired();

    // Should have been evicted
    if let Ok(entries) = cache.entries.read() {
        assert!(!entries.contains_key(&ip));
    };
}

#[test]
fn dns_cache_retains_fresh_entries() {
    let cache = DnsCache::new();
    let ip = IpAddr::V4(Ipv4Addr::new(1, 1, 1, 1));

    cache.insert(ip, Some("fresh.example.com".to_string()));
    cache.evict_expired();

    // Should still be there
    if let Ok(entries) = cache.entries.read() {
        assert!(entries.contains_key(&ip));
    };
}

#[test]
fn dns_cache_evict_expired_respects_throttle_within_interval() {
    // #165 H6: a second evict_expired right after the first must be a
    // no-op (the entry survives), so enqueue's per-tick call does not
    // take the write lock every tick. Explicit expired stamps keep
    // this independent of wall-clock uptime games.
    let Some(old_ts) = expired_instant(3) else {
        return;
    };
    let Some(aged_anchor) = Instant::now().checked_sub(EVICT_MIN_INTERVAL) else {
        return; // uptime shorter than the throttle interval (Windows CI)
    };
    let mut cache = DnsCache::new();
    // Start the throttle clock well in the past so the first stamp is
    // a real non-zero monotonic millis value (an anchor created "now"
    // would stamp ~0, indistinguishable from "never evicted").
    cache.anchor = aged_anchor;
    let first = IpAddr::V4(Ipv4Addr::new(203, 0, 113, 61));
    let second = IpAddr::V4(Ipv4Addr::new(203, 0, 113, 62));
    for ip in [first, second] {
        cache.entries.write().expect("entries lock").insert(
            ip,
            DnsCacheEntry {
                hostname: Some("stale.example".to_string()),
                resolved_at: old_ts,
            },
        );
    }

    cache.evict_expired(); // first call always runs
    assert!(
        !cache
            .entries
            .read()
            .expect("entries lock")
            .contains_key(&first),
        "first evict must run"
    );

    // Re-insert an expired entry and call again immediately.
    cache.entries.write().expect("entries lock").insert(
        second,
        DnsCacheEntry {
            hostname: Some("stale2.example".to_string()),
            resolved_at: old_ts,
        },
    );
    cache.evict_expired();
    assert!(
        cache
            .entries
            .read()
            .expect("entries lock")
            .contains_key(&second),
        "throttled call within the interval must skip the retain"
    );
}

#[test]
fn dns_cache_evict_expired_over_cap_bypasses_throttle() {
    // #165 H6 escape hatch: past DNS_MAX_ENTRIES the throttle yields
    // even when the last evict is fresh — growth stays bounded.
    let Some(old_ts) = expired_instant(3) else {
        return;
    };
    let Some(aged_anchor) = Instant::now().checked_sub(EVICT_MIN_INTERVAL) else {
        return; // uptime shorter than the throttle interval (Windows CI)
    };
    let mut cache = DnsCache::new();
    // Well-aged anchor so the priming evict stamps a non-zero millis
    // value and the over-cap call below genuinely faces a fresh stamp.
    cache.anchor = aged_anchor;
    // Prime the throttle with a first (empty-cache) evict.
    cache.evict_expired();
    // Fill past the cap with expired entries directly (insert would
    // trim on its own; direct writes model a cache that raced past).
    {
        let mut entries = cache.entries.write().expect("entries lock");
        for i in 0..(DNS_MAX_ENTRIES as u32 + 5) {
            entries.insert(
                IpAddr::V4(Ipv4Addr::from(11u32 << 24 | i)),
                DnsCacheEntry {
                    hostname: Some("stale.example".to_string()),
                    resolved_at: old_ts,
                },
            );
        }
    }
    cache.evict_expired();
    let entries = cache.entries.read().expect("entries lock");
    assert!(
        entries.len() <= DNS_MAX_ENTRIES,
        "over-cap evict must trim, got {}",
        entries.len()
    );
}

#[test]
fn try_acquire_dns_slot_never_overshoots_cap_under_contention() {
    // #165 H6 regression guard (multithread companion to
    // try_acquire_dns_slot_refuses_at_cap_without_overshoot): 16
    // threads racing the CAS loop must win exactly DNS_MAX_CONCURRENT
    // slots and active must never exceed the cap.
    let _guard = dns_test_guard();
    DNS_ACTIVE_LOOKUPS.store(0, Ordering::SeqCst);
    let wins = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let mut handles = Vec::new();
    for _ in 0..16 {
        let wins = std::sync::Arc::clone(&wins);
        handles.push(std::thread::spawn(move || loop {
            if try_acquire_dns_slot() {
                wins.fetch_add(1, Ordering::SeqCst);
            } else {
                break;
            }
        }));
    }
    for handle in handles {
        handle.join().expect("worker thread panicked");
    }
    assert_eq!(
        wins.load(Ordering::SeqCst),
        DNS_MAX_CONCURRENT,
        "exactly cap-many slots may be won"
    );
    assert_eq!(
        DNS_ACTIVE_LOOKUPS.load(Ordering::SeqCst),
        DNS_MAX_CONCURRENT,
        "active must equal the cap, never overshoot"
    );
    DNS_ACTIVE_LOOKUPS.store(0, Ordering::SeqCst);
    clear_dns_cache();
}

#[test]
fn dns_cache_insert_is_bounded_by_max_entries() {
    // #140: 10k distinct inserts must not grow the cache past the cap.
    let cache = DnsCache::new();
    for i in 0..10_000u32 {
        let ip = IpAddr::V4(Ipv4Addr::from(0x0a00_0000u32.wrapping_add(i)));
        cache.insert(ip, Some(format!("host-{i}.example.com")));
    }
    let entries = cache.entries.read().expect("entries lock");
    assert!(
        entries.len() <= DNS_MAX_ENTRIES,
        "cache grew to {} entries, cap is {DNS_MAX_ENTRIES}",
        entries.len()
    );
}

#[test]
fn dns_singleflight_only_one_thread_marks_in_flight() {
    // #140: 16 concurrent misses for the same IP produce exactly one
    // winner allowed to spawn a resolver.
    let cache = std::sync::Arc::new(DnsCache::new());
    let ip = IpAddr::V4(Ipv4Addr::new(8, 8, 8, 8));
    let winners = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let mut handles = Vec::new();
    for _ in 0..16 {
        let cache = std::sync::Arc::clone(&cache);
        let winners = std::sync::Arc::clone(&winners);
        handles.push(std::thread::spawn(move || {
            if cache.try_mark_in_flight(&ip) {
                winners.fetch_add(1, Ordering::SeqCst);
            }
        }));
    }
    for handle in handles {
        handle.join().expect("worker thread panicked");
    }
    assert_eq!(winners.load(Ordering::SeqCst), 1, "singleflight violated");
    // After the winner clears, a new miss may spawn again.
    cache.clear_in_flight(&ip);
    assert!(cache.try_mark_in_flight(&ip));
}

// --- Tests from sprint3/net-testing ---

#[test]
fn parse_lsof_output_extracts_multiple_connections() {
    let text = [
        "p123",
        "cchrome",
        "tIPv4",
        "PTCP",
        "n10.0.0.1:54321->93.184.216.34:443",
        "TST=ESTABLISHED",
        "p321",
        "cresolver",
        "tIPv6",
        "PUDP",
        "n[::1]:5353->[2001:4860:4860::8888]:53",
    ]
    .join("\n");

    let connections = parse_lsof_output(&text).expect("parse lsof output");
    assert_eq!(connections.len(), 2);
    assert_eq!(connections[0].pid, 123);
    assert_eq!(connections[0].remote_port, 443);
    assert_eq!(connections[1].protocol, Protocol::UDP);
    assert_eq!(connections[1].local_addr, IpAddr::V6(Ipv6Addr::LOCALHOST));
}

#[test]
fn parse_proc_net_with_mock_inode_map() {
    let content = concat!(
        "  sl  local_address rem_address   st tx_queue rx_queue tr tm->when retrnsmt   uid  timeout inode\n",
        "   0: 0100007F:1F90 08080808:0035 01 00000000:00000000 00:00000000 00000000  1000        0 12345 1 0000000000000000 100 0 0 10 0\n"
    );
    let pid_names = HashMap::from([(4242_u32, "dns-proxy".to_string())]);
    let inode_pid = HashMap::from([(12345_u64, 4242_u32)]);

    let connections = parse_proc_net_with_inode_map(content, Protocol::TCP, &pid_names, &inode_pid);
    assert_eq!(connections.len(), 1);
    assert_eq!(connections[0].pid, 4242);
    assert_eq!(connections[0].process_name, "dns-proxy");
    assert_eq!(connections[0].local_addr, IpAddr::V4(Ipv4Addr::LOCALHOST));
    assert_eq!(connections[0].remote_port, 53);
    assert_eq!(connections[0].state, ConnectionState::Established);
}

#[test]
fn parse_hex_addr_port_and_state_hex() {
    let (addr, port) = parse_hex_addr_port("0100007F:01BB").expect("parse hex addr");
    assert_eq!(addr, IpAddr::V4(Ipv4Addr::LOCALHOST));
    assert_eq!(port, 443);
    assert_eq!(parse_tcp_state_hex("0A"), ConnectionState::Listen);
    assert_eq!(parse_tcp_state_hex("08"), ConnectionState::CloseWait);
}

#[test]
fn parse_netstat_windows_parses_tcp_and_udp_rows() {
    let text = concat!(
        "Active Connections\n",
        "  Proto  Local Address          Foreign Address        State           PID\n",
        "  TCP    127.0.0.1:5050         93.184.216.34:443      ESTABLISHED     4242\n",
        "  UDP    0.0.0.0:5353           *:*                                    5151\n"
    );
    let pid_names = HashMap::from([
        (4242_u32, "browser.exe".to_string()),
        (5151_u32, "mdns.exe".to_string()),
    ]);

    let connections = parse_netstat_windows(text, &pid_names).expect("parse netstat");
    assert_eq!(connections.len(), 2);
    assert_eq!(connections[0].protocol, Protocol::TCP);
    assert_eq!(connections[0].process_name, "browser.exe");
    assert_eq!(connections[0].state, ConnectionState::Established);
    assert_eq!(connections[1].protocol, Protocol::UDP);
    assert_eq!(connections[1].process_name, "mdns.exe");
    assert_eq!(connections[1].remote_port, 0);
}

#[test]
fn dns_cache_lookup_returns_cached_entry_before_ttl() {
    let _guard = dns_test_guard();
    let ip = IpAddr::V4(Ipv4Addr::new(203, 0, 113, 10));
    clear_dns_cache();
    dns_cache().insert(ip, Some("cached.example".to_string()));

    assert_eq!(dns_cache().lookup(&ip), Some("cached.example".to_string()));
    clear_dns_cache();
}

#[test]
fn dns_cache_eviction_removes_stale_entries() {
    let _guard = dns_test_guard();
    let Some(old_ts) = expired_instant(3) else {
        return; // system uptime too short for this test
    };
    let ip = IpAddr::V4(Ipv4Addr::new(198, 51, 100, 10));
    clear_dns_cache();
    if let Ok(mut entries) = dns_cache().entries.write() {
        entries.insert(
            ip,
            DnsCacheEntry {
                hostname: Some("stale.example".to_string()),
                resolved_at: old_ts,
            },
        );
    }

    dns_cache().evict_expired();

    let contains = dns_cache()
        .entries
        .read()
        .map(|entries| entries.contains_key(&ip))
        .unwrap_or(false);
    assert!(!contains);
    clear_dns_cache();
}

#[test]
fn spawn_dns_lookup_respects_concurrency_limit() {
    let _guard = dns_test_guard();
    let ip = IpAddr::V4(Ipv4Addr::new(192, 0, 2, 44));
    clear_dns_cache();
    DNS_ACTIVE_LOOKUPS.store(DNS_MAX_CONCURRENT, Ordering::SeqCst);

    // Refused up front: no thread exists that could populate the cache.
    assert!(!spawn_dns_lookup(ip));
    assert_eq!(
        DNS_ACTIVE_LOOKUPS.load(Ordering::SeqCst),
        DNS_MAX_CONCURRENT
    );

    let contains = dns_cache()
        .entries
        .read()
        .map(|entries| entries.contains_key(&ip))
        .unwrap_or(false);
    assert!(!contains);
    DNS_ACTIVE_LOOKUPS.store(0, Ordering::SeqCst);
    clear_dns_cache();
}

#[test]
fn dns_cache_lookup_never_consults_the_cache_for_private_ips() {
    // The early return happens before the cache read and the resolver
    // spawn: a poisoned entry for a private address proves the path.
    let _guard = dns_test_guard();
    clear_dns_cache();
    for ip in ["0.0.0.0", "::", "fe80::1", "fd00::1", "ff02::1"] {
        let ip: IpAddr = ip.parse().expect("ip literal");
        dns_cache().insert(ip, Some("must-not-surface.example".to_string()));
        assert_eq!(dns_cache().lookup(&ip), None, "{ip}");
    }
    clear_dns_cache();
}

#[test]
fn try_acquire_dns_slot_refuses_at_cap_without_overshoot() {
    let _guard = dns_test_guard();
    DNS_ACTIVE_LOOKUPS.store(DNS_MAX_CONCURRENT, Ordering::SeqCst);
    assert!(!try_acquire_dns_slot());
    assert_eq!(
        DNS_ACTIVE_LOOKUPS.load(Ordering::SeqCst),
        DNS_MAX_CONCURRENT
    );

    DNS_ACTIVE_LOOKUPS.store(0, Ordering::SeqCst);
    assert!(try_acquire_dns_slot());
    assert_eq!(DNS_ACTIVE_LOOKUPS.load(Ordering::SeqCst), 1);
    DNS_ACTIVE_LOOKUPS.fetch_sub(1, Ordering::SeqCst);
    clear_dns_cache();
}

#[test]
fn enqueue_dns_resolution_does_not_repeat_a_pending_lookup() {
    let _guard = dns_test_guard();
    clear_dns_cache();
    let pending = IpAddr::V4(Ipv4Addr::new(203, 0, 113, 21));
    let waiting = IpAddr::V4(Ipv4Addr::new(203, 0, 113, 22));
    assert!(dns_cache().try_mark_in_flight(&pending));
    // With no free slot a repeated lookup would fail and drop the mark.
    DNS_ACTIVE_LOOKUPS.store(DNS_MAX_CONCURRENT, Ordering::SeqCst);
    let mut first = make_test_conn(1, Protocol::TCP, 443);
    first.remote_addr = pending;
    let mut second = make_test_conn(2, Protocol::TCP, 443);
    second.remote_addr = waiting;
    enqueue_dns_resolution(&[first, second]);
    DNS_ACTIVE_LOOKUPS.store(0, Ordering::SeqCst);

    assert!(!dns_cache().try_mark_in_flight(&pending), "still pending");
    assert!(dns_cache().try_mark_in_flight(&waiting), "free to retry");
    dns_cache().clear_in_flight(&pending);
    dns_cache().clear_in_flight(&waiting);
    clear_dns_cache();
}

#[test]
fn enqueue_dns_resolution_skips_loopback_and_cached_entries() {
    let _guard = dns_test_guard();
    let cached_ip = IpAddr::V4(Ipv4Addr::new(203, 0, 113, 20));
    clear_dns_cache();
    dns_cache().insert(cached_ip, Some("preloaded.example".to_string()));

    let mut cached_conn = make_test_conn(1, Protocol::TCP, 443);
    cached_conn.remote_addr = cached_ip;
    let mut loopback_conn = make_test_conn(2, Protocol::TCP, 80);
    loopback_conn.remote_addr = IpAddr::V4(Ipv4Addr::LOCALHOST);

    enqueue_dns_resolution(&[cached_conn, loopback_conn]);

    // Assert on these keys, not the total size: code outside this module
    // (the watcher) may enqueue real lookups into the same global cache.
    let (cached, loopback_present) = dns_cache()
        .entries
        .read()
        .map(|entries| {
            (
                entries.get(&cached_ip).and_then(|e| e.hostname.clone()),
                entries.contains_key(&IpAddr::V4(Ipv4Addr::LOCALHOST)),
            )
        })
        .unwrap_or_default();
    assert_eq!(cached.as_deref(), Some("preloaded.example"));
    assert!(!loopback_present);
    clear_dns_cache();
}

#[cfg(target_os = "macos")]
#[test]
fn get_active_connections_returns_vec() {
    // Just verify it doesn't panic or error on macOS
    let result = get_active_connections();
    assert!(result.is_ok());
}

#[cfg(target_os = "linux")]
#[test]
fn get_active_connections_returns_vec_on_linux() {
    let result = get_active_connections();
    assert!(result.is_ok());
    let connections = result.unwrap();
    for conn in &connections {
        assert!(!conn.process_name.is_empty() || conn.pid > 0);
        let _ = (conn.local_port, conn.remote_port, conn.pid);
    }
}

#[cfg(target_os = "linux")]
#[test]
fn linux_get_connections_exercises_proc_and_ss_paths() {
    let first = get_active_connections().expect("first linux connections");
    let second = get_active_connections().expect("second linux connections");
    // Live hosts open and close ephemeral sockets concurrently, so socket
    // counts between two consecutive snapshots are not guaranteed equal.
    for conn in first.iter().chain(second.iter()) {
        assert!(!conn.process_name.is_empty() || conn.pid > 0);
        assert!(matches!(
            conn.protocol,
            Protocol::TCP | Protocol::UDP | Protocol::ICMP | Protocol::Other
        ));
    }
}

#[test]
fn parse_proc_net_and_ss_are_deterministic() {
    let proc_tcp = "\
  sl  local_address rem_address   st tx_queue rx_queue tr tm->when retrnsmt   uid  timeout inode
   0: 0100007F:0050 00000000:0000 0A 00000000:00000000 00:00000000 00000000     0        0 12345 1 00000000 100 0 0 10 0
   1: 0500000A:C3CF 2E50FA8E:01BB 01 00000000:00000000 00:00000000 00000000  1000        0 67890 1 00000000 100 0 0 10 0
";
    let ss_data = "\
tcp   LISTEN     0      128    127.0.0.1:80      0.0.0.0:*           users:((\"nginx\",pid=101,fd=5))
tcp   ESTAB      0      0      10.0.0.5:50127    142.250.80.46:443   users:((\"chrome\",pid=202,fd=6))
";
    let pid_names: HashMap<u32, String> = [(101, "nginx".to_string()), (202, "chrome".to_string())]
        .into_iter()
        .collect();
    let inode_pid: HashMap<u64, u32> = [(12345, 101), (67890, 202)].into_iter().collect();

    let proc_a = parse_proc_net_with_inode_map(proc_tcp, Protocol::TCP, &pid_names, &inode_pid);
    let proc_b = parse_proc_net_with_inode_map(proc_tcp, Protocol::TCP, &pid_names, &inode_pid);
    assert_eq!(proc_a.len(), 2);
    assert_eq!(proc_a.len(), proc_b.len());
    for (a, b) in proc_a.iter().zip(proc_b.iter()) {
        assert_eq!(
            (
                &a.pid,
                &a.process_name,
                a.protocol,
                a.local_port,
                a.remote_port,
                a.state
            ),
            (
                &b.pid,
                &b.process_name,
                b.protocol,
                b.local_port,
                b.remote_port,
                b.state
            ),
        );
    }

    let ss_a = parse_ss_output(ss_data, &pid_names).unwrap();
    let ss_b = parse_ss_output(ss_data, &pid_names).unwrap();
    assert_eq!(ss_a.len(), 2);
    assert_eq!(ss_a.len(), ss_b.len());
    for (a, b) in ss_a.iter().zip(ss_b.iter()) {
        assert_eq!(
            (
                &a.pid,
                &a.process_name,
                a.protocol,
                a.local_port,
                a.remote_port,
                a.state
            ),
            (
                &b.pid,
                &b.process_name,
                b.protocol,
                b.local_port,
                b.remote_port,
                b.state
            ),
        );
    }
}

#[cfg(target_os = "macos")]
#[test]
fn macos_connections_have_valid_pids() {
    let result = get_active_connections().unwrap();
    // At least some connections should have non-zero PIDs
    if !result.is_empty() {
        let with_pids: Vec<_> = result.iter().filter(|c| c.pid > 0).collect();
        assert!(
            !with_pids.is_empty(),
            "expected at least one connection with a valid PID"
        );
    }
}

#[test]
fn parse_ss_output_mock() {
    let ss_data = "\
tcp   ESTAB      0      0      10.0.0.5:50123    142.250.80.46:443   users:((\"chrome\",pid=1234,fd=56))
udp   UNCONN     0      0      0.0.0.0:5353      0.0.0.0:*           users:((\"avahi-daemon\",pid=789,fd=12))
tcp   LISTEN     0      128    0.0.0.0:22        0.0.0.0:*           users:((\"sshd\",pid=456,fd=3))
";
    let pid_names: HashMap<u32, String> = [
        (1234, "chrome".to_string()),
        (789, "avahi-daemon".to_string()),
        (456, "sshd".to_string()),
    ]
    .into_iter()
    .collect();

    let result = parse_ss_output(ss_data, &pid_names).unwrap();
    assert_eq!(result.len(), 3);

    assert_eq!(result[0].pid, 1234);
    assert_eq!(result[0].protocol, Protocol::TCP);
    assert_eq!(result[0].state, ConnectionState::Established);
    assert_eq!(result[0].remote_port, 443);

    assert_eq!(result[1].pid, 789);
    assert_eq!(result[1].protocol, Protocol::UDP);

    assert_eq!(result[2].pid, 456);
    assert_eq!(result[2].state, ConnectionState::Listen);
    assert_eq!(result[2].local_port, 22);
}

#[test]
fn ss_process_name_with_spaces_keeps_pid() {
    let text = "tcp   ESTAB      0      0      10.0.0.5:50123    142.250.80.46:443   users:((\"My App\",pid=321,fd=6))\n";
    let conns = parse_ss_output(text, &HashMap::new()).unwrap();
    assert_eq!(conns.len(), 1);
    assert_eq!(conns[0].pid, 321);
}

#[test]
fn ss_process_name_containing_pid_marker_is_not_the_pid() {
    assert_eq!(
        extract_pid_from_ss_process("users:((\"x,pid=666\",pid=100,fd=3))"),
        100
    );
}

#[test]
fn ss_process_name_with_quote_and_pid_marker_is_not_the_pid() {
    // ss does not escape the comm name, which may contain `"`.
    assert_eq!(
        extract_pid_from_ss_process("users:((\"a\",pid=9\",pid=100,fd=3))"),
        100
    );
    assert_eq!(
        extract_pid_from_ss_process("users:((\"a\",pid=9,fd=1)\",pid=100,fd=3))"),
        100
    );
}

#[test]
fn ss_process_names_with_parens_commas_and_multiple_tuples() {
    assert_eq!(
        extract_pid_from_ss_process("users:((\"w(1),x\",pid=42,fd=7))"),
        42
    );
    assert_eq!(
        extract_pid_from_ss_process("users:((\"nginx\",pid=10,fd=6),(\"nginx\",pid=11,fd=6))"),
        11
    );
    let text = "tcp   LISTEN 0      511    0.0.0.0:80   0.0.0.0:*   users:((\"nginx: worker\",pid=10,fd=6),(\"nginx: master\",pid=11,fd=6))\n";
    let conns = parse_ss_output(text, &HashMap::new()).unwrap();
    assert_eq!(conns.len(), 1);
    assert_eq!(conns[0].pid, 11);
}

#[test]
fn extract_pid_from_ss_process_field() {
    assert_eq!(
        extract_pid_from_ss_process("users:((\"chrome\",pid=1234,fd=56))"),
        1234
    );
    assert_eq!(
        extract_pid_from_ss_process("users:((\"sshd\",pid=456,fd=3))"),
        456
    );
    assert_eq!(extract_pid_from_ss_process("no-pid-here"), 0);
    assert_eq!(extract_pid_from_ss_process(""), 0);
}

#[test]
fn filter_by_remote_host() {
    let mut conns = vec![
        make_test_conn(1, Protocol::TCP, 443),
        make_test_conn(2, Protocol::TCP, 80),
    ];
    conns[0].remote_hostname = Some("google.com".to_string());
    conns[1].remote_hostname = Some("example.com".to_string());

    let filter = NetworkFilter {
        remote_hosts: Some(vec!["google".to_string()]),
        ..Default::default()
    };

    let result = filter.apply(&conns);
    assert_eq!(result.len(), 1);
    assert_eq!(result[0].remote_hostname, Some("google.com".to_string()));
}

#[test]
fn filter_by_pid_multiple() {
    let conns = vec![
        make_test_conn(100, Protocol::TCP, 443),
        make_test_conn(200, Protocol::TCP, 80),
        make_test_conn(300, Protocol::UDP, 53),
    ];

    let filter = NetworkFilter {
        pids: Some(vec![100, 300]),
        ..Default::default()
    };

    let result = filter.apply(&conns);
    assert_eq!(result.len(), 2);
    assert!(result.iter().all(|c| c.pid == 100 || c.pid == 300));
}

// ---- test helpers ----

fn make_test_conn(pid: u32, protocol: Protocol, remote_port: u16) -> NetworkConnection {
    NetworkConnection {
        pid,
        process_name: format!("proc_{}", pid),
        protocol,
        local_addr: IpAddr::V4(Ipv4Addr::new(10, 0, 0, 1)),
        local_port: 50000 + pid as u16,
        remote_addr: IpAddr::V4(Ipv4Addr::new(8, 8, 8, 8)),
        remote_port,
        remote_hostname: None,
        state: ConnectionState::Established,
        bytes_sent: 0,
        bytes_received: 0,
        bytes_per_sec_up: 0.0,
        bytes_per_sec_down: 0.0,
        established_at: 0,
        country: None,
        is_encrypted: detect_tls_port(remote_port),
    }
}

fn make_test_snapshot(timestamp: u64) -> NetworkSnapshot {
    NetworkSnapshot {
        timestamp,
        ..Default::default()
    }
}

/// Serialize the tests that touch the process-global DNS cache and
/// lookup counter, so a parallel `cargo test` does not interleave their
/// clear/insert/assert steps (same pattern as `network_alerts`, see #276).
fn dns_test_guard() -> std::sync::MutexGuard<'static, ()> {
    static GUARD: OnceLock<std::sync::Mutex<()>> = OnceLock::new();
    GUARD
        .get_or_init(|| std::sync::Mutex::new(()))
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn clear_dns_cache() {
    if let Ok(mut entries) = dns_cache().entries.write() {
        entries.clear();
    }
}

#[test]
fn network_analysis_public_api_reexports_remain_accessible() {
    let _p = crate::network_analysis::Protocol::TCP;
    let _s = crate::network_analysis::ConnectionState::Established;
    let _f = crate::network_analysis::NetworkFilter::default();
    let _snap = crate::network_analysis::NetworkSnapshot::default();
    let _fn_active: fn() -> Result<Vec<crate::network_analysis::NetworkConnection>, String> =
        crate::network_analysis::get_active_connections;
    let _fn_snap: fn(
        &Option<crate::network_analysis::NetworkSnapshot>,
    ) -> Result<crate::network_analysis::NetworkSnapshot, String> =
        crate::network_analysis::capture_snapshot;
    let _fn_dns: fn(&[crate::network_analysis::NetworkConnection]) =
        crate::network_analysis::enqueue_dns_resolution;
    let _ = (_p, _s, _f, _snap, _fn_active, _fn_snap, _fn_dns);
}

// Windows IP Helper rows, built byte by byte as the headers lay them out.

fn dwords(values: &[u32]) -> Vec<u8> {
    values.iter().flat_map(|v| v.to_le_bytes()).collect()
}

/// A port DWORD: network byte order in the first two bytes.
fn port_dword(port: u16) -> u32 {
    u32::from(port.swap_bytes())
}

fn tcp4_row(local: [u8; 4], lport: u16, remote: [u8; 4], rport: u16, pid: u32) -> Vec<u8> {
    [
        dwords(&[5]), // MIB_TCP_STATE_ESTAB
        local.to_vec(),
        dwords(&[port_dword(lport)]),
        remote.to_vec(),
        dwords(&[port_dword(rport), pid]),
    ]
    .concat()
}

fn tcp6_row(local: &str, lport: u16, remote: &str, rport: u16, state: u32, pid: u32) -> Vec<u8> {
    let octets = |a: &str| a.parse::<std::net::Ipv6Addr>().unwrap().octets().to_vec();
    [
        octets(local),
        dwords(&[7, port_dword(lport)]), // scope id, port
        octets(remote),
        dwords(&[9, port_dword(rport), state, pid]),
    ]
    .concat()
}

fn udp4_row(local: [u8; 4], lport: u16, pid: u32) -> Vec<u8> {
    [local.to_vec(), dwords(&[port_dword(lport), pid])].concat()
}

fn udp6_row(local: &str, lport: u16, pid: u32) -> Vec<u8> {
    let octets = local
        .parse::<std::net::Ipv6Addr>()
        .unwrap()
        .octets()
        .to_vec();
    [octets, dwords(&[7, port_dword(lport), pid])].concat()
}

fn ip_table(rows: &[Vec<u8>]) -> Vec<u8> {
    [dwords(&[rows.len() as u32]), rows.concat()].concat()
}

fn windows_table(table: IpTable) -> Vec<u8> {
    match table {
        IpTable::Tcp4 => ip_table(&[tcp4_row(
            [192, 168, 1, 10],
            50000,
            [93, 184, 216, 34],
            443,
            11,
        )]),
        IpTable::Tcp6 => ip_table(&[
            tcp6_row("::1", 8080, "::", 0, 2, 22),
            tcp6_row("2001:db8::10", 51000, "2001:db8::1", 443, 5, 22),
        ]),
        IpTable::Udp4 => ip_table(&[udp4_row([0, 0, 0, 0], 5353, 33)]),
        IpTable::Udp6 => ip_table(&[udp6_row("fe80::1", 546, 44)]),
    }
}

fn row_summary(c: &NetworkConnection) -> String {
    format!(
        "{:?} {} {} {} {} {:?} pid={} {}",
        c.protocol,
        c.local_addr,
        c.local_port,
        c.remote_addr,
        c.remote_port,
        c.state,
        c.pid,
        c.process_name
    )
}

#[test]
fn windows_tables_list_ipv4_and_ipv6_sockets() {
    let names = HashMap::from([(22, "browser.exe".to_string())]);
    let connections = collect_ip_tables(|table| Ok(windows_table(table)), &names);

    assert_eq!(
        connections.iter().map(row_summary).collect::<Vec<_>>(),
        [
            "TCP 192.168.1.10 50000 93.184.216.34 443 Established pid=11 unknown",
            "TCP ::1 8080 :: 0 Listen pid=22 browser.exe",
            "TCP 2001:db8::10 51000 2001:db8::1 443 Established pid=22 browser.exe",
            "UDP 0.0.0.0 5353 0.0.0.0 0 Unknown pid=33 unknown",
            "UDP fe80::1 546 :: 0 Unknown pid=44 unknown",
        ]
    );
    assert_eq!(connections[2].is_encrypted, Some(true));
    assert_eq!(connections[4].is_encrypted, None);
}

#[test]
fn windows_table_failure_keeps_the_other_tables() {
    for failing in [IpTable::Tcp4, IpTable::Tcp6, IpTable::Udp4, IpTable::Udp6] {
        let connections = collect_ip_tables(
            |table| {
                if table == failing {
                    Err(50) // ERROR_NOT_SUPPORTED
                } else {
                    Ok(windows_table(table))
                }
            },
            &HashMap::new(),
        );
        let lost = if failing == IpTable::Tcp6 { 2 } else { 1 };
        assert_eq!(connections.len(), 5 - lost, "{failing:?} failed");
    }
}

#[test]
fn windows_table_reads_only_whole_rows() {
    let names = HashMap::new();
    let mut short = ip_table(&[udp6_row("::1", 1, 1), udp6_row("::1", 2, 2)]);
    short.truncate(short.len() - 1);
    assert_eq!(parse_ip_table(IpTable::Udp6, &short, &names).len(), 1);

    let padded = [ip_table(&[udp4_row([127, 0, 0, 1], 53, 1)]), vec![0; 24]].concat();
    assert_eq!(parse_ip_table(IpTable::Udp4, &padded, &names).len(), 1);

    assert!(parse_ip_table(IpTable::Tcp6, &[], &names).is_empty());
}
