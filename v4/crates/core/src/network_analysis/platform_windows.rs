//! Windows native (`GetExtendedTcpTable` / `GetExtendedUdpTable`) and `netstat` collectors.

#[cfg(any(target_os = "windows", test))]
use super::{detect_tls_port, parse_addr_port, ConnectionState, NetworkConnection, Protocol};
#[cfg(target_os = "windows")]
use super::{wait_with_timeout, COMMAND_TIMEOUT_SECS};
#[cfg(any(target_os = "windows", test))]
use std::collections::HashMap;
#[cfg(any(target_os = "windows", test))]
use std::net::IpAddr;
#[cfg(target_os = "windows")]
use std::time::Duration;

// ---------------------------------------------------------------------------
// Windows implementation
// ---------------------------------------------------------------------------

#[cfg(target_os = "windows")]
pub(super) fn get_connections_windows() -> Result<Vec<NetworkConnection>, String> {
    // Try native Windows API first, fall back to netstat
    match get_connections_windows_native() {
        Ok(conns) if !conns.is_empty() => {
            tracing::debug!(
                "[network] Windows native API: got {} connections",
                conns.len()
            );
            Ok(conns)
        }
        Ok(_) => {
            tracing::warn!("[network] Windows native API returned empty, falling back to netstat");
            get_connections_windows_netstat()
        }
        Err(e) => {
            tracing::error!(
                "[network] Windows native API failed: {}, falling back to netstat",
                e
            );
            get_connections_windows_netstat()
        }
    }
}

/// Native Windows API implementation using GetExtendedTcpTable / GetExtendedUdpTable.
#[cfg(target_os = "windows")]
fn get_connections_windows_native() -> Result<Vec<NetworkConnection>, String> {
    let pid_names = build_pid_name_map_windows_sysinfo();
    Ok(collect_ip_tables(query_ip_table, &pid_names))
}

/// Raw buffer of one IP Helper table.
#[cfg(target_os = "windows")]
fn query_ip_table(table: IpTable) -> Result<Vec<u8>, u32> {
    use windows::Win32::Foundation::{ERROR_INSUFFICIENT_BUFFER, NO_ERROR};
    use windows::Win32::NetworkManagement::IpHelper::{
        GetExtendedTcpTable, GetExtendedUdpTable, TCP_TABLE_OWNER_PID_ALL, UDP_TABLE_OWNER_PID,
    };
    use windows::Win32::Networking::WinSock::{AF_INET, AF_INET6};

    let family = match table {
        IpTable::Tcp4 | IpTable::Udp4 => u32::from(AF_INET.0),
        IpTable::Tcp6 | IpTable::Udp6 => u32::from(AF_INET6.0),
    };
    let mut size = 0u32;
    let mut buf = Vec::<u8>::new();
    // The first call only asks for the size. The table can also grow between
    // two calls, so a short buffer is asked for again a few times.
    for _ in 0..4 {
        let data = (!buf.is_empty()).then(|| buf.as_mut_ptr().cast());
        // SAFETY: `data` is null or points to `buf`, which holds `size` bytes.
        let code = unsafe {
            match table {
                IpTable::Tcp4 | IpTable::Tcp6 => {
                    GetExtendedTcpTable(data, &mut size, false, family, TCP_TABLE_OWNER_PID_ALL, 0)
                }
                IpTable::Udp4 | IpTable::Udp6 => {
                    GetExtendedUdpTable(data, &mut size, false, family, UDP_TABLE_OWNER_PID, 0)
                }
            }
        };
        if code == NO_ERROR.0 {
            return Ok(buf);
        }
        if code != ERROR_INSUFFICIENT_BUFFER.0 {
            return Err(code);
        }
        buf = vec![0u8; size as usize];
    }
    Err(ERROR_INSUFFICIENT_BUFFER.0)
}

/// The four tables that list every TCP and UDP socket with its owner.
#[cfg(any(target_os = "windows", test))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum IpTable {
    Tcp4,
    Tcp6,
    Udp4,
    Udp6,
}

#[cfg(any(target_os = "windows", test))]
impl IpTable {
    /// Bytes per row: `MIB_TCPROW_OWNER_PID`, `MIB_TCP6ROW_OWNER_PID`,
    /// `MIB_UDPROW_OWNER_PID` and `MIB_UDP6ROW_OWNER_PID`.
    const fn row_len(self) -> usize {
        match self {
            Self::Tcp4 => 24,
            Self::Tcp6 => 56,
            Self::Udp4 => 12,
            Self::Udp6 => 28,
        }
    }
}

// The rows are read by offset: fail the Windows build if a layout differs.
#[cfg(target_os = "windows")]
const _: () = {
    use std::mem::{offset_of, size_of};
    use windows::Win32::NetworkManagement::IpHelper::{
        MIB_TCP6ROW_OWNER_PID, MIB_TCPROW_OWNER_PID, MIB_TCP_STATE_CLOSED,
        MIB_TCP_STATE_CLOSE_WAIT, MIB_TCP_STATE_ESTAB, MIB_TCP_STATE_LISTEN,
        MIB_TCP_STATE_SYN_RCVD, MIB_TCP_STATE_SYN_SENT, MIB_TCP_STATE_TIME_WAIT,
        MIB_UDP6ROW_OWNER_PID, MIB_UDPROW_OWNER_PID,
    };

    assert!(size_of::<MIB_TCPROW_OWNER_PID>() == IpTable::Tcp4.row_len());
    assert!(offset_of!(MIB_TCPROW_OWNER_PID, dwState) == 0);
    assert!(offset_of!(MIB_TCPROW_OWNER_PID, dwLocalAddr) == 4);
    assert!(offset_of!(MIB_TCPROW_OWNER_PID, dwLocalPort) == 8);
    assert!(offset_of!(MIB_TCPROW_OWNER_PID, dwRemoteAddr) == 12);
    assert!(offset_of!(MIB_TCPROW_OWNER_PID, dwRemotePort) == 16);
    assert!(offset_of!(MIB_TCPROW_OWNER_PID, dwOwningPid) == 20);

    assert!(size_of::<MIB_TCP6ROW_OWNER_PID>() == IpTable::Tcp6.row_len());
    assert!(offset_of!(MIB_TCP6ROW_OWNER_PID, ucLocalAddr) == 0);
    assert!(offset_of!(MIB_TCP6ROW_OWNER_PID, dwLocalPort) == 20);
    assert!(offset_of!(MIB_TCP6ROW_OWNER_PID, ucRemoteAddr) == 24);
    assert!(offset_of!(MIB_TCP6ROW_OWNER_PID, dwRemotePort) == 44);
    assert!(offset_of!(MIB_TCP6ROW_OWNER_PID, dwState) == 48);
    assert!(offset_of!(MIB_TCP6ROW_OWNER_PID, dwOwningPid) == 52);

    assert!(size_of::<MIB_UDPROW_OWNER_PID>() == IpTable::Udp4.row_len());
    assert!(offset_of!(MIB_UDPROW_OWNER_PID, dwLocalAddr) == 0);
    assert!(offset_of!(MIB_UDPROW_OWNER_PID, dwLocalPort) == 4);
    assert!(offset_of!(MIB_UDPROW_OWNER_PID, dwOwningPid) == 8);

    assert!(size_of::<MIB_UDP6ROW_OWNER_PID>() == IpTable::Udp6.row_len());
    assert!(offset_of!(MIB_UDP6ROW_OWNER_PID, ucLocalAddr) == 0);
    assert!(offset_of!(MIB_UDP6ROW_OWNER_PID, dwLocalPort) == 20);
    assert!(offset_of!(MIB_UDP6ROW_OWNER_PID, dwOwningPid) == 24);

    assert!(MIB_TCP_STATE_CLOSED.0 == 1);
    assert!(MIB_TCP_STATE_LISTEN.0 == 2);
    assert!(MIB_TCP_STATE_SYN_SENT.0 == 3);
    assert!(MIB_TCP_STATE_SYN_RCVD.0 == 4);
    assert!(MIB_TCP_STATE_ESTAB.0 == 5);
    assert!(MIB_TCP_STATE_CLOSE_WAIT.0 == 8);
    assert!(MIB_TCP_STATE_TIME_WAIT.0 == 11);
};

/// Reads the four tables through `query`. A table that cannot be read is
/// logged and does not drop the rows of the others.
#[cfg(any(target_os = "windows", test))]
pub(super) fn collect_ip_tables(
    mut query: impl FnMut(IpTable) -> Result<Vec<u8>, u32>,
    pid_names: &HashMap<u32, String>,
) -> Vec<NetworkConnection> {
    let mut connections = Vec::new();
    for table in [IpTable::Tcp4, IpTable::Tcp6, IpTable::Udp4, IpTable::Udp6] {
        match query(table) {
            Ok(buf) => connections.extend(parse_ip_table(table, &buf, pid_names)),
            Err(code) => {
                tracing::error!("[network] {table:?} table query failed with error code: {code}")
            }
        }
    }
    connections
}

/// A table buffer is a DWORD with the row count followed by the rows. Only
/// rows that fit entirely in the buffer are read.
#[cfg(any(target_os = "windows", test))]
pub(super) fn parse_ip_table(
    table: IpTable,
    buf: &[u8],
    pid_names: &HashMap<u32, String>,
) -> Vec<NetworkConnection> {
    if buf.len() < 4 {
        return Vec::new();
    }
    buf[4..]
        .chunks_exact(table.row_len())
        .take(dword(buf, 0) as usize)
        .map(|row| parse_ip_row(table, row, pid_names))
        .collect()
}

#[cfg(any(target_os = "windows", test))]
fn parse_ip_row(table: IpTable, row: &[u8], pid_names: &HashMap<u32, String>) -> NetworkConnection {
    let any_v4 = IpAddr::V4(std::net::Ipv4Addr::UNSPECIFIED);
    let any_v6 = IpAddr::V6(std::net::Ipv6Addr::UNSPECIFIED);
    let (protocol, local, remote, state, pid) = match table {
        IpTable::Tcp4 => (
            Protocol::TCP,
            (ipv4(row, 4), port(row, 8)),
            (ipv4(row, 12), port(row, 16)),
            tcp_state(dword(row, 0)),
            dword(row, 20),
        ),
        IpTable::Tcp6 => (
            Protocol::TCP,
            (ipv6(row, 0), port(row, 20)),
            (ipv6(row, 24), port(row, 44)),
            tcp_state(dword(row, 48)),
            dword(row, 52),
        ),
        IpTable::Udp4 => (
            Protocol::UDP,
            (ipv4(row, 0), port(row, 4)),
            (any_v4, 0),
            ConnectionState::Unknown,
            dword(row, 8),
        ),
        IpTable::Udp6 => (
            Protocol::UDP,
            (ipv6(row, 0), port(row, 20)),
            (any_v6, 0),
            ConnectionState::Unknown,
            dword(row, 24),
        ),
    };

    NetworkConnection {
        pid,
        process_name: pid_names
            .get(&pid)
            .cloned()
            .unwrap_or_else(|| "unknown".to_string()),
        protocol,
        local_addr: local.0,
        local_port: local.1,
        remote_addr: remote.0,
        remote_port: remote.1,
        remote_hostname: None,
        state,
        bytes_sent: 0,
        bytes_received: 0,
        bytes_per_sec_up: 0.0,
        bytes_per_sec_down: 0.0,
        established_at: 0,
        country: None,
        is_encrypted: match protocol {
            Protocol::TCP => detect_tls_port(remote.1),
            _ => None,
        },
    }
}

#[cfg(any(target_os = "windows", test))]
fn dword(bytes: &[u8], at: usize) -> u32 {
    u32::from_le_bytes([bytes[at], bytes[at + 1], bytes[at + 2], bytes[at + 3]])
}

/// Ports sit in network byte order in the first two bytes of their DWORD.
#[cfg(any(target_os = "windows", test))]
fn port(row: &[u8], at: usize) -> u16 {
    u16::from_be_bytes([row[at], row[at + 1]])
}

/// Addresses are stored in network byte order, for both families.
#[cfg(any(target_os = "windows", test))]
fn ipv4(row: &[u8], at: usize) -> IpAddr {
    IpAddr::from([row[at], row[at + 1], row[at + 2], row[at + 3]])
}

#[cfg(any(target_os = "windows", test))]
fn ipv6(row: &[u8], at: usize) -> IpAddr {
    let mut octets = [0u8; 16];
    octets.copy_from_slice(&row[at..at + 16]);
    IpAddr::from(octets)
}

/// `MIB_TCP_STATE` value of a TCP row.
#[cfg(any(target_os = "windows", test))]
fn tcp_state(value: u32) -> ConnectionState {
    match value {
        1 => ConnectionState::Closed,
        2 => ConnectionState::Listen,
        3 => ConnectionState::SynSent,
        4 => ConnectionState::SynReceived,
        5 => ConnectionState::Established,
        8 => ConnectionState::CloseWait,
        11 => ConnectionState::TimeWait,
        _ => ConnectionState::Unknown,
    }
}

/// Build PID→name map using sysinfo (cross-platform, no subprocess).
#[cfg(target_os = "windows")]
fn build_pid_name_map_windows_sysinfo() -> HashMap<u32, String> {
    use sysinfo::{ProcessRefreshKind, ProcessesToUpdate, System};

    let Ok(mut system) = System::new() else {
        return HashMap::new();
    };
    system.refresh_processes_specifics(ProcessesToUpdate::All, true, ProcessRefreshKind::nothing());

    system
        .processes()
        .iter()
        .map(|(pid, process)| (pid.as_u32(), process.name().to_string_lossy().into_owned()))
        .collect()
}

/// Fallback: use `netstat -ano` when native API is unavailable.
#[cfg(target_os = "windows")]
fn get_connections_windows_netstat() -> Result<Vec<NetworkConnection>, String> {
    use std::process::Command;

    tracing::debug!("[network] Using netstat fallback for connections");

    let mut cmd = Command::new("netstat");
    cmd.args(["-ano"])
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped()); // Capture stderr for debugging

    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x08000000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }

    let child = cmd.spawn().map_err(|e| {
        tracing::error!("[network] Failed to spawn netstat: {}", e);
        format!("failed to spawn netstat: {e}")
    })?;

    let output =
        wait_with_timeout(child, Duration::from_secs(COMMAND_TIMEOUT_SECS)).map_err(|e| {
            tracing::error!("[network] netstat timeout or error: {}", e);
            format!("netstat failed: {e}")
        })?;

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        tracing::error!(
            "[network] netstat command failed with exit code: {:?}",
            output.status.code()
        );
        tracing::error!("[network] netstat stderr: {}", stderr);
        return Err(format!("netstat command failed: {}", stderr));
    }

    let text = String::from_utf8_lossy(&output.stdout);
    let pid_names = build_pid_name_map_windows_sysinfo();
    let result = parse_netstat_windows(&text, &pid_names);
    match &result {
        Ok(conns) => tracing::debug!("[network] netstat parsed {} connections", conns.len()),
        Err(e) => tracing::error!("[network] netstat parsing failed: {}", e),
    }
    result
}

/// Parse `netstat -ano` output on Windows.
///
/// Handles different Windows versions and locales by being flexible with:
/// - Column alignment (splits on whitespace, not fixed positions)
/// - Line fragmentation (multi-line continuation for long addresses)
/// - Missing/optional columns (graceful degradation)
#[cfg(any(target_os = "windows", test))]
pub(super) fn parse_netstat_windows(
    text: &str,
    pid_names: &HashMap<u32, String>,
) -> Result<Vec<NetworkConnection>, String> {
    let mut connections = Vec::new();
    let mut line_buffer = String::new();
    let mut lines_processed = 0;
    let mut lines_skipped = 0;

    for raw_line in text.lines() {
        let line = raw_line.trim();

        // Skip empty lines and headers
        if line.is_empty() || line.starts_with("Active") || line.starts_with("Proto") {
            continue;
        }

        // Handle potential line fragmentation: if line doesn't start with a protocol,
        // it might be a continuation of the previous line (rare but possible)
        if !line.starts_with("TCP") && !line.starts_with("UDP") && !line_buffer.is_empty() {
            line_buffer.push(' ');
            line_buffer.push_str(line);
            continue;
        }

        // If we had a buffered line, process it now
        if !line_buffer.is_empty() {
            if let Some(conn) = parse_netstat_line(&line_buffer, pid_names) {
                connections.push(conn);
                lines_processed += 1;
            } else {
                lines_skipped += 1;
                tracing::debug!("[netstat] Skipped malformed line: {}", line_buffer);
            }
            line_buffer.clear();
        }

        // Start buffering this line
        line_buffer.push_str(line);
    }

    // Process the last buffered line
    if !line_buffer.is_empty() {
        if let Some(conn) = parse_netstat_line(&line_buffer, pid_names) {
            connections.push(conn);
            lines_processed += 1;
        } else {
            lines_skipped += 1;
            tracing::debug!("[netstat] Skipped malformed line: {}", line_buffer);
        }
    }

    tracing::debug!(
        "[netstat] Parsed {} connections, skipped {} invalid lines",
        lines_processed,
        lines_skipped
    );

    Ok(connections)
}

/// Parse a single netstat output line into a NetworkConnection.
/// Returns None if the line is malformed or unparseable.
#[cfg(any(target_os = "windows", test))]
pub(super) fn parse_netstat_line(
    line: &str,
    pid_names: &HashMap<u32, String>,
) -> Option<NetworkConnection> {
    let cols: Vec<&str> = line.split_whitespace().collect();

    // Minimum required: Proto LocalAddr RemoteAddr [State] PID
    // TCP needs at least 5 columns, UDP needs at least 4
    if cols.len() < 4 {
        return None;
    }

    let proto_str = cols[0].to_uppercase();
    let protocol = match proto_str.as_str() {
        "TCP" => Protocol::TCP,
        "UDP" => Protocol::UDP,
        _ => return None,
    };

    // Parse local address:port
    let (local_addr, local_port) = parse_addr_port(cols[1])?;

    // Parse remote address:port and state (TCP only)
    let (remote_addr, remote_port, state, pid) = if protocol == Protocol::TCP {
        if cols.len() < 5 {
            return None;
        }
        let (ra, rp) = parse_addr_port(cols[2])?;
        let pid_idx = cols.len() - 1;
        let state_joined = cols[3..pid_idx].join(" ");
        let st = ConnectionState::from_str_loose(&state_joined);
        let parsed_pid = cols[pid_idx].parse::<u32>().unwrap_or(0);
        (ra, rp, st, parsed_pid)
    } else {
        // UDP: no state column, remote might be "*:*"
        let (ra, rp) =
            parse_addr_port(cols[2]).unwrap_or((IpAddr::V4(std::net::Ipv4Addr::UNSPECIFIED), 0));
        let parsed_pid = cols.last().and_then(|s| s.parse::<u32>().ok()).unwrap_or(0);
        (ra, rp, ConnectionState::Unknown, parsed_pid)
    };

    let process_name = pid_names
        .get(&pid)
        .cloned()
        .unwrap_or_else(|| "unknown".to_string());

    let is_encrypted = detect_tls_port(remote_port);

    Some(NetworkConnection {
        pid,
        process_name,
        protocol,
        local_addr,
        local_port,
        remote_addr,
        remote_port,
        remote_hostname: None,
        state,
        bytes_sent: 0,
        bytes_received: 0,
        bytes_per_sec_up: 0.0,
        bytes_per_sec_down: 0.0,
        established_at: 0,
        country: None,
        is_encrypted,
    })
}
