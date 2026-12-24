//! Unix (macOS `lsof`, Linux `ss` / `/proc/net`) connection collectors and parsers.

#[cfg(any(target_os = "macos", target_os = "linux", test))]
use super::{detect_tls_port, parse_addr_port, ConnectionState, NetworkConnection, Protocol};
#[cfg(any(target_os = "linux", test))]
use std::collections::HashMap;
#[cfg(any(target_os = "macos", target_os = "linux", test))]
use std::net::IpAddr;
#[cfg(any(target_os = "macos", target_os = "linux"))]
use std::time::{Duration, Instant};

// ---------------------------------------------------------------------------
// macOS implementation
// ---------------------------------------------------------------------------

/// Timeout for external commands (lsof, netstat, etc.) in seconds.
#[cfg(any(target_os = "macos", target_os = "linux"))]
const COMMAND_TIMEOUT_SECS: u64 = 10;

#[cfg(target_os = "macos")]
pub(super) fn get_connections_macos() -> Result<Vec<NetworkConnection>, String> {
    use std::process::Command;

    // Use absolute path to avoid PATH injection
    let lsof_path = if std::path::Path::new("/usr/sbin/lsof").exists() {
        "/usr/sbin/lsof"
    } else if std::path::Path::new("/usr/bin/lsof").exists() {
        "/usr/bin/lsof"
    } else {
        return Err("lsof not found at /usr/sbin/lsof or /usr/bin/lsof".to_string());
    };

    let child = Command::new(lsof_path)
        .args(["-i", "-n", "-P", "-F", "pcTtPn"])
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .spawn()
        .map_err(|e| format!("failed to spawn lsof: {e}"))?;

    let output = wait_with_timeout(child, Duration::from_secs(COMMAND_TIMEOUT_SECS))
        .map_err(|e| format!("lsof failed: {e}"))?;

    if !output.status.success() {
        // lsof may fail with permission issues — return empty rather than error
        // to allow partial data from other sources
        return Ok(Vec::new());
    }

    let text = String::from_utf8_lossy(&output.stdout);
    parse_lsof_output(&text)
}

/// Wait for a child process with a timeout. Kills and reaps the process if it
/// exceeds the deadline so hung subprocesses never leak.
#[cfg(any(target_os = "macos", target_os = "linux"))]
pub(super) fn wait_with_timeout(
    mut child: std::process::Child,
    timeout: Duration,
) -> Result<std::process::Output, String> {
    use std::io::Read;

    let stdout_handle = child.stdout.take().map(|mut pipe| {
        std::thread::spawn(move || {
            let mut buf = Vec::new();
            let _ = pipe.read_to_end(&mut buf);
            buf
        })
    });
    let stderr_handle = child.stderr.take().map(|mut pipe| {
        std::thread::spawn(move || {
            let mut buf = Vec::new();
            let _ = pipe.read_to_end(&mut buf);
            buf
        })
    });

    let deadline = Instant::now() + timeout;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) => {
                if Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    if let Some(h) = stdout_handle {
                        let _ = h.join();
                    }
                    if let Some(h) = stderr_handle {
                        let _ = h.join();
                    }
                    return Err(format!("command timed out after {}ms", timeout.as_millis()));
                }
                std::thread::sleep(Duration::from_millis(10));
            }
            Err(e) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(format!("process error: {e}"));
            }
        }
    };

    let stdout = stdout_handle
        .and_then(|h| h.join().ok())
        .unwrap_or_default();
    let stderr = stderr_handle
        .and_then(|h| h.join().ok())
        .unwrap_or_default();

    Ok(std::process::Output {
        status,
        stdout,
        stderr,
    })
}

/// Parse lsof -F output format.
///
/// Fields: p=PID, c=command, t=type, T=TCP state, P=protocol, n=name
#[cfg(any(target_os = "macos", test))]
pub(super) fn parse_lsof_output(text: &str) -> Result<Vec<NetworkConnection>, String> {
    let mut connections = Vec::new();
    let mut current_pid: u32 = 0;
    let mut current_name = String::new();
    let mut current_protocol = Protocol::Other;
    let mut current_state = ConnectionState::Unknown;
    let mut current_type = String::new();

    for line in text.lines() {
        if line.is_empty() {
            continue;
        }

        let field = &line[..1];
        let value = &line[1..];

        match field {
            "p" => {
                current_pid = value.parse().unwrap_or(0);
            }
            "c" => {
                current_name = value.to_string();
            }
            "t" => {
                current_type = value.to_string();
            }
            "P" => {
                current_protocol = match value.to_uppercase().as_str() {
                    "TCP" => Protocol::TCP,
                    "UDP" => Protocol::UDP,
                    _ => Protocol::Other,
                };
            }
            "T" => {
                if let Some(state_str) = value.strip_prefix("ST=") {
                    current_state = ConnectionState::from_str_loose(state_str);
                }
            }
            "n" => {
                // Skip non-IP entries (like Unix sockets)
                if current_type != "IPv4" && current_type != "IPv6" {
                    continue;
                }

                if let Some(conn) = parse_lsof_name(
                    value,
                    current_pid,
                    &current_name,
                    current_protocol,
                    current_state,
                ) {
                    connections.push(conn);
                }

                // Reset per-fd state
                current_state = ConnectionState::Unknown;
                current_type.clear();
            }
            _ => {}
        }
    }

    Ok(connections)
}

/// Parse a single lsof "n" field like "10.0.0.1:443->8.8.8.8:443" or "*:80".
#[cfg(any(target_os = "macos", test))]
pub(super) fn parse_lsof_name(
    name: &str,
    pid: u32,
    process_name: &str,
    protocol: Protocol,
    state: ConnectionState,
) -> Option<NetworkConnection> {
    // Format: "local_addr:port->remote_addr:port" or "local_addr:port" (LISTEN)
    let (local_part, remote_part) = if let Some((local, remote)) = name.split_once("->") {
        (local, Some(remote))
    } else {
        (name, None)
    };

    let (local_addr, local_port) = parse_addr_port(local_part)?;
    let (remote_addr, remote_port) = if let Some(remote) = remote_part {
        parse_addr_port(remote)?
    } else {
        (IpAddr::V4(std::net::Ipv4Addr::UNSPECIFIED), 0)
    };

    let is_encrypted = detect_tls_port(remote_port);

    Some(NetworkConnection {
        pid,
        process_name: process_name.to_string(),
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

// ---------------------------------------------------------------------------
// Linux implementation
// ---------------------------------------------------------------------------

#[cfg(target_os = "linux")]
pub(super) fn get_connections_linux() -> Result<Vec<NetworkConnection>, String> {
    let mut connections = Vec::new();

    // Build PID→name map from /proc (graceful on permission errors)
    let pid_names = build_pid_name_map_linux();

    // Build inode→PID map once (expensive operation, reused for all /proc/net files)
    let inode_pid = build_inode_pid_map();

    // Parse /proc/net/tcp and /proc/net/udp (and IPv6 variants)
    for (path, proto) in &[
        ("/proc/net/tcp", Protocol::TCP),
        ("/proc/net/udp", Protocol::UDP),
        ("/proc/net/tcp6", Protocol::TCP),
        ("/proc/net/udp6", Protocol::UDP),
    ] {
        if let Ok(content) = std::fs::read_to_string(path) {
            let parsed = parse_proc_net(&content, *proto, &pid_names, &inode_pid);
            connections.extend(parsed);
        }
    }

    // If /proc/net parsing yielded nothing (e.g. container/permission issue),
    // fall back to `ss` command
    if connections.is_empty() {
        if let Ok(fallback) = get_connections_linux_ss(&pid_names) {
            connections = fallback;
        }
    }

    Ok(connections)
}

/// Fallback: use `ss` command when /proc/net is unavailable.
#[cfg(target_os = "linux")]
pub(super) fn get_connections_linux_ss(
    pid_names: &HashMap<u32, String>,
) -> Result<Vec<NetworkConnection>, String> {
    use std::process::Command;

    let ss_path = if std::path::Path::new("/usr/sbin/ss").exists() {
        "/usr/sbin/ss"
    } else if std::path::Path::new("/sbin/ss").exists() {
        "/sbin/ss"
    } else if std::path::Path::new("/usr/bin/ss").exists() {
        "/usr/bin/ss"
    } else {
        return Err("ss command not found".to_string());
    };

    let child = Command::new(ss_path)
        .args(["-tunap", "--no-header"])
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .spawn()
        .map_err(|e| format!("failed to spawn ss: {e}"))?;

    let output = wait_with_timeout(child, Duration::from_secs(COMMAND_TIMEOUT_SECS))
        .map_err(|e| format!("ss failed: {e}"))?;

    let text = String::from_utf8_lossy(&output.stdout);
    parse_ss_output(&text, pid_names)
}

/// Parse `ss -tunap --no-header` output.
/// Format: Netid State Recv-Q Send-Q LocalAddr:Port PeerAddr:Port Process
#[cfg(any(target_os = "linux", test))]
pub(super) fn parse_ss_output(
    text: &str,
    pid_names: &HashMap<u32, String>,
) -> Result<Vec<NetworkConnection>, String> {
    let mut connections = Vec::new();

    for line in text.lines() {
        let cols: Vec<&str> = line.split_whitespace().collect();
        if cols.len() < 5 {
            continue;
        }

        let protocol = match cols[0] {
            "tcp" => Protocol::TCP,
            "udp" => Protocol::UDP,
            _ => continue,
        };

        let state = ConnectionState::from_str_loose(cols[1]);

        let (local_addr, local_port) = match parse_addr_port(cols[4]) {
            Some(v) => v,
            None => continue,
        };

        let (remote_addr, remote_port) = if cols.len() > 5 {
            parse_addr_port(cols[5]).unwrap_or((IpAddr::V4(std::net::Ipv4Addr::UNSPECIFIED), 0))
        } else {
            (IpAddr::V4(std::net::Ipv4Addr::UNSPECIFIED), 0)
        };

        // Extract PID from process column: "users:((\"chrome\",pid=1234,fd=56))"
        // The process name may contain spaces, so rejoin every trailing column.
        let pid = if cols.len() > 6 {
            extract_pid_from_ss_process(&cols[6..].join(" "))
        } else {
            0
        };

        let process_name = pid_names
            .get(&pid)
            .cloned()
            .unwrap_or_else(|| "unknown".to_string());

        let is_encrypted = detect_tls_port(remote_port);

        connections.push(NetworkConnection {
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
        });
    }

    Ok(connections)
}

/// Extract PID from ss process column: "users:((\"name\",pid=1234,fd=5))"
///
/// `ss` prints the process name unescaped, so the name may contain quotes,
/// commas, parentheses or even `",pid=N`. Everything after the name has a
/// fixed shape, so take the LAST `,pid=` field: a spoofed marker inside any
/// name always sits to its left. With several tuples (a socket shared by
/// several processes) every pid owns the socket; the last one is reported.
#[cfg(any(target_os = "linux", test))]
pub(super) fn extract_pid_from_ss_process(s: &str) -> u32 {
    let Some(pid_start) = s.rfind(",pid=") else {
        return 0;
    };
    let after_pid = &s[pid_start + ",pid=".len()..];
    let end = after_pid
        .find(|c: char| !c.is_ascii_digit())
        .unwrap_or(after_pid.len());
    // The pid field is always followed by `,fd=` or the closing paren.
    match after_pid[end..].chars().next() {
        Some(',') | Some(')') => after_pid[..end].parse().unwrap_or(0),
        _ => 0,
    }
}

#[cfg(target_os = "linux")]
pub(super) fn build_pid_name_map_linux() -> HashMap<u32, String> {
    let mut map = HashMap::new();
    let proc_dir = match std::fs::read_dir("/proc") {
        Ok(entries) => entries,
        Err(_) => return map,
    };

    for entry in proc_dir.flatten() {
        let name = entry.file_name();
        let name_str = name.to_string_lossy();
        if let Ok(pid) = name_str.parse::<u32>() {
            let comm_path = format!("/proc/{}/comm", pid);
            // Gracefully handle permission errors (other users' processes)
            if let Ok(comm) = std::fs::read_to_string(&comm_path) {
                let trimmed = comm.trim().to_string();
                if !trimmed.is_empty() {
                    map.insert(pid, trimmed);
                }
            }
        }
    }
    map
}

#[cfg(any(target_os = "linux", test))]
pub(super) fn parse_proc_net(
    content: &str,
    protocol: Protocol,
    pid_names: &HashMap<u32, String>,
    inode_pid: &HashMap<u64, u32>,
) -> Vec<NetworkConnection> {
    let mut connections = Vec::new();

    for line in content.lines().skip(1) {
        let cols: Vec<&str> = line.split_whitespace().collect();
        if cols.len() < 10 {
            continue;
        }

        let local = cols[1];
        let remote = cols[2];
        let state_hex = cols[3];
        let inode_str = cols[9];

        let state = parse_tcp_state_hex(state_hex);
        let (local_addr, local_port) = match parse_hex_addr_port(local) {
            Some(v) => v,
            None => continue,
        };
        let (remote_addr, remote_port) = match parse_hex_addr_port(remote) {
            Some(v) => v,
            None => continue,
        };

        let inode: u64 = inode_str.parse().unwrap_or(0);
        let pid = inode_pid.get(&inode).copied().unwrap_or(0);
        let process_name = pid_names
            .get(&pid)
            .cloned()
            .unwrap_or_else(|| "unknown".to_string());

        let is_encrypted = detect_tls_port(remote_port);

        connections.push(NetworkConnection {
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
        });
    }

    connections
}

/// Alias used by tests — delegates to [`parse_proc_net`].
#[cfg(test)]
pub(super) fn parse_proc_net_with_inode_map(
    content: &str,
    protocol: Protocol,
    pid_names: &HashMap<u32, String>,
    inode_pid: &HashMap<u64, u32>,
) -> Vec<NetworkConnection> {
    parse_proc_net(content, protocol, pid_names, inode_pid)
}

#[cfg(any(target_os = "linux", test))]
#[cfg_attr(test, allow(dead_code))]
pub(super) fn build_inode_pid_map() -> HashMap<u64, u32> {
    let mut map = HashMap::new();
    let proc_dir = match std::fs::read_dir("/proc") {
        Ok(entries) => entries,
        Err(_) => return map,
    };

    for entry in proc_dir.flatten() {
        let name = entry.file_name();
        let name_str = name.to_string_lossy();
        if let Ok(pid) = name_str.parse::<u32>() {
            let fd_dir = format!("/proc/{}/fd", pid);
            // Permission errors are expected for other users' processes
            let fds = match std::fs::read_dir(&fd_dir) {
                Ok(fds) => fds,
                Err(_) => continue,
            };
            for fd in fds.flatten() {
                if let Ok(link) = std::fs::read_link(fd.path()) {
                    let link_str = link.to_string_lossy();
                    if let Some(inode_str) = link_str
                        .strip_prefix("socket:[")
                        .and_then(|s| s.strip_suffix(']'))
                    {
                        if let Ok(inode) = inode_str.parse::<u64>() {
                            map.insert(inode, pid);
                        }
                    }
                }
            }
        }
    }
    map
}

/// Parse hex-encoded address:port from /proc/net/{tcp,udp} format.
/// IPv4: 8 hex chars (little-endian u32), IPv6: 32 hex chars.
#[cfg(any(target_os = "linux", test))]
pub(super) fn parse_hex_addr_port(hex_str: &str) -> Option<(IpAddr, u16)> {
    let (addr_hex, port_hex) = hex_str.split_once(':')?;

    let port = u16::from_str_radix(port_hex, 16).ok()?;

    if addr_hex.len() == 8 {
        // IPv4: stored as little-endian u32 in /proc/net
        let addr_u32 = u32::from_str_radix(addr_hex, 16).ok()?;
        let ip = IpAddr::V4(std::net::Ipv4Addr::from(addr_u32.to_be()));
        Some((ip, port))
    } else if addr_hex.len() == 32 {
        // IPv6: stored as 4 groups of little-endian u32
        let mut bytes = [0u8; 16];
        for group in 0..4 {
            let offset = group * 8;
            let group_u32 = u32::from_str_radix(&addr_hex[offset..offset + 8], 16).ok()?;
            let group_bytes = group_u32.swap_bytes().to_be_bytes();
            bytes[group * 4..group * 4 + 4].copy_from_slice(&group_bytes);
        }
        let ip = IpAddr::V6(std::net::Ipv6Addr::from(bytes));
        Some((ip, port))
    } else {
        None
    }
}

#[cfg(any(target_os = "linux", test))]
pub(super) fn parse_tcp_state_hex(hex: &str) -> ConnectionState {
    match hex {
        "01" => ConnectionState::Established,
        "02" => ConnectionState::SynSent,
        "03" => ConnectionState::SynReceived,
        "04" => ConnectionState::Unknown, // FIN_WAIT1
        "05" => ConnectionState::Unknown, // FIN_WAIT2
        "06" => ConnectionState::TimeWait,
        "07" => ConnectionState::Closed,
        "08" => ConnectionState::CloseWait,
        "0A" => ConnectionState::Listen,
        _ => ConnectionState::Unknown,
    }
}
