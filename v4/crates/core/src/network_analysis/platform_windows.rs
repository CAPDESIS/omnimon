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
    use windows::Win32::NetworkManagement::IpHelper::{
        GetExtendedTcpTable, GetExtendedUdpTable, MIB_TCPROW_OWNER_PID, MIB_TCP_STATE_CLOSED,
        MIB_TCP_STATE_CLOSE_WAIT, MIB_TCP_STATE_ESTAB, MIB_TCP_STATE_LISTEN,
        MIB_TCP_STATE_SYN_RCVD, MIB_TCP_STATE_SYN_SENT, MIB_TCP_STATE_TIME_WAIT,
        MIB_UDPROW_OWNER_PID, TCP_TABLE_OWNER_PID_ALL, UDP_TABLE_OWNER_PID,
    };
    use windows::Win32::Networking::WinSock::AF_INET;

    let mut connections = Vec::new();
    let pid_names = build_pid_name_map_windows_sysinfo();

    // --- TCP connections ---
    let mut tcp_size: u32 = 0;
    // First call to get required buffer size
    let first_result = unsafe {
        GetExtendedTcpTable(
            None,
            &mut tcp_size,
            false,
            AF_INET.0 as u32,
            TCP_TABLE_OWNER_PID_ALL,
            0,
        )
    };

    if first_result != 0 && first_result != 122 {
        // 122 = ERROR_INSUFFICIENT_BUFFER (expected for size query)
        tracing::error!(
            "[network] GetExtendedTcpTable size query failed with error code: {}",
            first_result
        );
    }

    if tcp_size > 0 {
        tracing::debug!(
            "[network] GetExtendedTcpTable buffer size: {} bytes",
            tcp_size
        );
        let mut tcp_buf = vec![0u8; tcp_size as usize];
        let result = unsafe {
            GetExtendedTcpTable(
                Some(tcp_buf.as_mut_ptr().cast()),
                &mut tcp_size,
                false,
                AF_INET.0 as u32,
                TCP_TABLE_OWNER_PID_ALL,
                0,
            )
        };

        if result == 0 {
            if tcp_buf.len() < 4 {
                tracing::warn!("[network] TCP buffer too small ({} bytes)", tcp_buf.len());
                return Ok(connections);
            }
            let num_entries = u32::from_le_bytes(tcp_buf[0..4].try_into().unwrap_or([0; 4]));
            let entry_size = std::mem::size_of::<MIB_TCPROW_OWNER_PID>();
            tracing::debug!("[network] Found {} TCP connections", num_entries);

            if num_entries as usize > (tcp_buf.len() - 4) / entry_size.max(1) + 1 {
                tracing::warn!(
                    "[network] TCP num_entries ({}) exceeds buffer capacity",
                    num_entries
                );
                return Ok(connections);
            }

            for i in 0..num_entries as usize {
                let offset = 4 + i * entry_size;
                if offset + entry_size > tcp_buf.len() {
                    break;
                }

                let row = unsafe {
                    std::ptr::read_unaligned(
                        tcp_buf.as_ptr().add(offset) as *const MIB_TCPROW_OWNER_PID
                    )
                };

                let local_addr =
                    IpAddr::V4(std::net::Ipv4Addr::from(u32::from_be(row.dwLocalAddr)));
                let local_port = (row.dwLocalPort as u16).to_be();
                let remote_addr =
                    IpAddr::V4(std::net::Ipv4Addr::from(u32::from_be(row.dwRemoteAddr)));
                let remote_port = (row.dwRemotePort as u16).to_be();
                let pid = row.dwOwningPid;

                let state = match row.dwState {
                    s if s == MIB_TCP_STATE_ESTAB.0 as u32 => ConnectionState::Established,
                    s if s == MIB_TCP_STATE_LISTEN.0 as u32 => ConnectionState::Listen,
                    s if s == MIB_TCP_STATE_TIME_WAIT.0 as u32 => ConnectionState::TimeWait,
                    s if s == MIB_TCP_STATE_CLOSE_WAIT.0 as u32 => ConnectionState::CloseWait,
                    s if s == MIB_TCP_STATE_SYN_SENT.0 as u32 => ConnectionState::SynSent,
                    s if s == MIB_TCP_STATE_SYN_RCVD.0 as u32 => ConnectionState::SynReceived,
                    s if s == MIB_TCP_STATE_CLOSED.0 as u32 => ConnectionState::Closed,
                    _ => ConnectionState::Unknown,
                };

                let process_name = pid_names
                    .get(&pid)
                    .cloned()
                    .unwrap_or_else(|| "unknown".to_string());

                connections.push(NetworkConnection {
                    pid,
                    process_name,
                    protocol: Protocol::TCP,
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
                    is_encrypted: detect_tls_port(remote_port),
                });
            }
        }
    }

    // --- UDP connections ---
    let mut udp_size: u32 = 0;
    unsafe {
        let _ = GetExtendedUdpTable(
            None,
            &mut udp_size,
            false,
            AF_INET.0 as u32,
            UDP_TABLE_OWNER_PID,
            0,
        );
    }

    if udp_size > 0 {
        tracing::debug!(
            "[network] GetExtendedUdpTable buffer size: {} bytes",
            udp_size
        );
        let mut udp_buf = vec![0u8; udp_size as usize];
        let result = unsafe {
            GetExtendedUdpTable(
                Some(udp_buf.as_mut_ptr().cast()),
                &mut udp_size,
                false,
                AF_INET.0 as u32,
                UDP_TABLE_OWNER_PID,
                0,
            )
        };

        if result == 0 {
            if udp_buf.len() < 4 {
                tracing::warn!("[network] UDP buffer too small ({} bytes)", udp_buf.len());
                return Ok(connections);
            }
            let num_entries = u32::from_le_bytes(udp_buf[0..4].try_into().unwrap_or([0; 4]));
            let entry_size = std::mem::size_of::<MIB_UDPROW_OWNER_PID>();
            tracing::debug!("[network] Found {} UDP connections", num_entries);

            if num_entries as usize > (udp_buf.len() - 4) / entry_size.max(1) + 1 {
                tracing::warn!(
                    "[network] UDP num_entries ({}) exceeds buffer capacity",
                    num_entries
                );
                return Ok(connections);
            }

            for i in 0..num_entries as usize {
                let offset = 4 + i * entry_size;
                if offset + entry_size > udp_buf.len() {
                    break;
                }

                let row = unsafe {
                    std::ptr::read_unaligned(
                        udp_buf.as_ptr().add(offset) as *const MIB_UDPROW_OWNER_PID
                    )
                };

                let local_addr =
                    IpAddr::V4(std::net::Ipv4Addr::from(u32::from_be(row.dwLocalAddr)));
                let local_port = (row.dwLocalPort as u16).to_be();
                let pid = row.dwOwningPid;

                let process_name = pid_names
                    .get(&pid)
                    .cloned()
                    .unwrap_or_else(|| "unknown".to_string());

                connections.push(NetworkConnection {
                    pid,
                    process_name,
                    protocol: Protocol::UDP,
                    local_addr,
                    local_port,
                    remote_addr: IpAddr::V4(std::net::Ipv4Addr::UNSPECIFIED),
                    remote_port: 0,
                    remote_hostname: None,
                    state: ConnectionState::Unknown,
                    bytes_sent: 0,
                    bytes_received: 0,
                    bytes_per_sec_up: 0.0,
                    bytes_per_sec_down: 0.0,
                    established_at: 0,
                    country: None,
                    is_encrypted: None,
                });
            }
        }
    }

    Ok(connections)
}

/// Build PID→name map using sysinfo (cross-platform, no subprocess).
#[cfg(target_os = "windows")]
fn build_pid_name_map_windows_sysinfo() -> HashMap<u32, String> {
    use sysinfo::{ProcessRefreshKind, System};

    let mut system = System::new();
    system.refresh_processes_specifics(ProcessRefreshKind::new());

    system
        .processes()
        .iter()
        .map(|(pid, process)| (pid.as_u32(), process.name().to_string()))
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
