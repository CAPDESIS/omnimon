//! Network connection analysis: data models, active connection capture,
//! filtering, and DNS reverse lookup with cache.
//!
//! This module extends the low-level packet capture in [`crate::network`] with
//! higher-level connection tracking, per-process summaries, and configurable
//! filters that the frontend can drive via IPC.

mod dns;
mod platform_unix;
mod platform_windows;

#[cfg(test)]
mod tests;

use dns::dns_cache;
pub use dns::enqueue_dns_resolution;

#[cfg(target_os = "linux")]
use platform_unix::get_connections_linux;
#[cfg(target_os = "macos")]
use platform_unix::get_connections_macos;
#[cfg(target_os = "windows")]
use platform_windows::get_connections_windows;

use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::net::IpAddr;
#[cfg(any(target_os = "macos", target_os = "linux", target_os = "windows"))]
use std::time::{Duration, Instant};
use std::time::{SystemTime, UNIX_EPOCH};

/// Timeout for external commands (`lsof`, `netstat`, etc.) in seconds.
#[cfg(any(target_os = "macos", target_os = "linux", target_os = "windows"))]
pub(crate) const COMMAND_TIMEOUT_SECS: u64 = 10;

#[cfg(any(target_os = "macos", target_os = "linux", target_os = "windows"))]
fn terminate_and_join(
    mut child: std::process::Child,
    stdout_handle: Option<std::thread::JoinHandle<Vec<u8>>>,
    stderr_handle: Option<std::thread::JoinHandle<Vec<u8>>>,
) {
    let _ = child.kill();
    let _ = child.wait();
    if let Some(h) = stdout_handle {
        let _ = h.join();
    }
    if let Some(h) = stderr_handle {
        let _ = h.join();
    }
}

/// Wait for a child process with a timeout. Kills and reaps the process if it
/// exceeds the deadline so hung subprocesses never leak.
#[cfg(any(target_os = "macos", target_os = "linux", target_os = "windows"))]
pub(crate) fn wait_with_timeout(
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
                    terminate_and_join(child, stdout_handle, stderr_handle);
                    return Err(format!("command timed out after {}ms", timeout.as_millis()));
                }
                std::thread::sleep(Duration::from_millis(10));
            }
            Err(e) => {
                terminate_and_join(child, stdout_handle, stderr_handle);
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

// ---------------------------------------------------------------------------
// Data models
// ---------------------------------------------------------------------------

/// Transport-layer protocol for a network connection.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Hash)]
pub enum Protocol {
    TCP,
    UDP,
    ICMP,
    Other,
}

impl std::fmt::Display for Protocol {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::TCP => write!(f, "TCP"),
            Self::UDP => write!(f, "UDP"),
            Self::ICMP => write!(f, "ICMP"),
            Self::Other => write!(f, "Other"),
        }
    }
}

/// TCP connection state (mirrors kernel states).
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub enum ConnectionState {
    Established,
    Listen,
    TimeWait,
    CloseWait,
    SynSent,
    SynReceived,
    Closed,
    Unknown,
}

impl ConnectionState {
    /// Parse from platform-specific (and localized Windows) string representations.
    pub fn from_str_loose(s: &str) -> Self {
        let normalized = s.trim().to_uppercase().replace([' ', '-'], "_");
        match normalized.as_str() {
            "ESTABLISHED" | "ESTAB" | "ESTABLECIDO" | "ESTABLECIDA" | "ESTABELECIDA"
            | "ETABLIE" | "ÉTABLIE" | "HERGESTELLT" | "STABILITA" => Self::Established,
            "LISTEN" | "LISTENING" | "ESCUCHANDO" | "ESCUCHA" | "OUVINDO" | "ESCUTA" | "ECOUTE"
            | "À_L'ÉCOUTE" | "ABHOREN" | "ABHÖREN" | "IN_ASCOLTO" => Self::Listen,
            "TIME_WAIT" | "TIMEWAIT" | "ESPERA_TIEMPO" | "TIEMPO_ESPERA" | "ESPERA" | "WARTEND" => {
                Self::TimeWait
            }
            "CLOSE_WAIT" | "CLOSEWAIT" | "CERRAR_ESPERA" | "ESPERA_CIERRE"
            | "SCHLIESSEN_WARTEN" => Self::CloseWait,
            "SYN_SENT" | "SYNSENT" | "SYN_ENVIADO" | "SYN_GESENDET" => Self::SynSent,
            "SYN_RECEIVED" | "SYN_RECV" | "SYN_RCVD" | "SYNRECEIVED" | "SYN_RECIBIDO"
            | "SYN_RECEBIDO" | "SYN_EMPFANGEN" => Self::SynReceived,
            "CLOSED" | "CLOSE" | "CERRADO" | "CERRANDO" | "FECHADO" | "FERME" | "FERMÉ"
            | "GESCHLOSSEN" | "CHIUSO" | "UNCONN" => Self::Closed,
            _ => Self::Unknown,
        }
    }
}

/// A single network connection tracked by the analysis engine.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NetworkConnection {
    pub pid: u32,
    pub process_name: String,
    pub protocol: Protocol,
    pub local_addr: IpAddr,
    pub local_port: u16,
    pub remote_addr: IpAddr,
    pub remote_port: u16,
    pub remote_hostname: Option<String>,
    pub state: ConnectionState,
    pub bytes_sent: u64,
    pub bytes_received: u64,
    pub bytes_per_sec_up: f64,
    pub bytes_per_sec_down: f64,
    pub established_at: u64,
    pub country: Option<String>,
    pub is_encrypted: Option<bool>,
}

/// Aggregated snapshot of all connections at a point in time.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NetworkSnapshot {
    pub timestamp: u64,
    pub connections: Vec<NetworkConnection>,
    pub total_bytes_up: u64,
    pub total_bytes_down: u64,
    pub total_bytes_per_sec_up: f64,
    pub total_bytes_per_sec_down: f64,
    pub active_connections: usize,
    pub per_process_summary: Vec<ProcessNetworkSummary>,
}

impl Default for NetworkSnapshot {
    fn default() -> Self {
        Self {
            timestamp: SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|d| d.as_secs())
                .unwrap_or(0),
            connections: Vec::new(),
            total_bytes_up: 0,
            total_bytes_down: 0,
            total_bytes_per_sec_up: 0.0,
            total_bytes_per_sec_down: 0.0,
            active_connections: 0,
            per_process_summary: Vec::new(),
        }
    }
}

/// Per-process aggregation of network activity.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProcessNetworkSummary {
    pub pid: u32,
    pub name: String,
    pub connection_count: usize,
    pub total_up: f64,
    pub total_down: f64,
    pub top_remote: Option<String>,
    pub protocols: Vec<Protocol>,
}

// ---------------------------------------------------------------------------
// Connection capture (cross-platform)
// ---------------------------------------------------------------------------

/// Captures all active TCP/UDP connections on the system.
///
/// On macOS uses `lsof -i -n -P`.
/// On Linux reads `/proc/net/tcp`, `/proc/net/udp`, `/proc/net/tcp6`, `/proc/net/udp6`.
/// On Windows uses `netstat -ano`.
pub fn get_active_connections() -> Result<Vec<NetworkConnection>, String> {
    #[cfg(target_os = "macos")]
    {
        get_connections_macos()
    }

    #[cfg(target_os = "linux")]
    {
        get_connections_linux()
    }

    #[cfg(target_os = "windows")]
    {
        get_connections_windows()
    }

    #[cfg(not(any(target_os = "macos", target_os = "linux", target_os = "windows")))]
    {
        Ok(Vec::new())
    }
}

/// Build a full [`NetworkSnapshot`] by capturing connections and computing
/// deltas against the previous snapshot for bytes/sec calculation.
pub fn capture_snapshot(prev: &Option<NetworkSnapshot>) -> Result<NetworkSnapshot, String> {
    let connections = get_active_connections()?;
    let now_secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);

    let elapsed_secs = prev
        .as_ref()
        .map(|p| (now_secs.saturating_sub(p.timestamp)).max(1) as f64)
        .unwrap_or(1.0);

    // Build a lookup from (pid, remote_addr, remote_port) -> prev connection
    // for computing bytes/sec deltas.
    let prev_map: HashMap<(u32, IpAddr, u16), &NetworkConnection> = prev
        .as_ref()
        .map(|p| {
            p.connections
                .iter()
                .map(|c| ((c.pid, c.remote_addr, c.remote_port), c))
                .collect()
        })
        .unwrap_or_default();

    let mut enriched: Vec<NetworkConnection> = connections
        .into_iter()
        .map(|mut c| {
            if let Some(prev_conn) = prev_map.get(&(c.pid, c.remote_addr, c.remote_port)) {
                let sent_delta = c.bytes_sent.saturating_sub(prev_conn.bytes_sent);
                let recv_delta = c.bytes_received.saturating_sub(prev_conn.bytes_received);
                c.bytes_per_sec_up = sent_delta as f64 / elapsed_secs;
                c.bytes_per_sec_down = recv_delta as f64 / elapsed_secs;
                // Preserve established_at from previous snapshot
                if c.established_at == 0 {
                    c.established_at = prev_conn.established_at;
                }
            }
            c
        })
        .collect();

    // Resolve hostnames (non-blocking best-effort from cache)
    for conn in &mut enriched {
        if conn.remote_hostname.is_none() {
            conn.remote_hostname = dns_cache().lookup(&conn.remote_addr);
        }
    }

    let total_bytes_up: u64 = enriched.iter().map(|c| c.bytes_sent).sum();
    let total_bytes_down: u64 = enriched.iter().map(|c| c.bytes_received).sum();

    let prev_up = prev.as_ref().map(|p| p.total_bytes_up).unwrap_or(0);
    let prev_down = prev.as_ref().map(|p| p.total_bytes_down).unwrap_or(0);

    let total_bytes_per_sec_up = total_bytes_up.saturating_sub(prev_up) as f64 / elapsed_secs;
    let total_bytes_per_sec_down = total_bytes_down.saturating_sub(prev_down) as f64 / elapsed_secs;

    let active_connections = enriched
        .iter()
        .filter(|c| c.state == ConnectionState::Established)
        .count();

    let per_process_summary = build_process_summaries(&enriched);

    Ok(NetworkSnapshot {
        timestamp: now_secs,
        connections: enriched,
        total_bytes_up,
        total_bytes_down,
        total_bytes_per_sec_up,
        total_bytes_per_sec_down,
        active_connections,
        per_process_summary,
    })
}

fn build_process_summaries(connections: &[NetworkConnection]) -> Vec<ProcessNetworkSummary> {
    let mut map: HashMap<u32, ProcessNetworkSummary> = HashMap::new();

    for conn in connections {
        let entry = map
            .entry(conn.pid)
            .or_insert_with(|| ProcessNetworkSummary {
                pid: conn.pid,
                name: conn.process_name.clone(),
                connection_count: 0,
                total_up: 0.0,
                total_down: 0.0,
                top_remote: None,
                protocols: Vec::new(),
            });

        entry.connection_count += 1;
        entry.total_up += conn.bytes_per_sec_up;
        entry.total_down += conn.bytes_per_sec_down;

        if !entry.protocols.contains(&conn.protocol) {
            entry.protocols.push(conn.protocol);
        }

        // Track the remote with most traffic
        let conn_total = conn.bytes_per_sec_up + conn.bytes_per_sec_down;
        if conn_total > 0.0 {
            let remote_label = conn
                .remote_hostname
                .as_deref()
                .unwrap_or(&conn.remote_addr.to_string())
                .to_string();
            entry.top_remote = Some(remote_label);
        }
    }

    let mut summaries: Vec<ProcessNetworkSummary> = map.into_values().collect();
    summaries.sort_by(|a, b| {
        (b.total_up + b.total_down)
            .partial_cmp(&(a.total_up + a.total_down))
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    summaries
}

// ---------------------------------------------------------------------------
// Filtering
// ---------------------------------------------------------------------------

/// Frontend-driven filter for network connections.
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct NetworkFilter {
    pub protocols: Option<Vec<Protocol>>,
    pub ports: Option<Vec<u16>>,
    pub process_names: Option<Vec<String>>,
    pub pids: Option<Vec<u32>>,
    pub remote_hosts: Option<Vec<String>>,
    pub min_bytes_per_sec: Option<f64>,
    #[serde(default)]
    pub exclude_localhost: bool,
    #[serde(default)]
    pub only_established: bool,
}

impl NetworkFilter {
    /// Apply the filter to a list of connections.
    pub fn apply(&self, connections: &[NetworkConnection]) -> Vec<NetworkConnection> {
        connections
            .iter()
            .filter(|c| self.matches(c))
            .cloned()
            .collect()
    }

    fn matches(&self, conn: &NetworkConnection) -> bool {
        if let Some(ref protocols) = self.protocols {
            if !protocols.contains(&conn.protocol) {
                return false;
            }
        }

        if let Some(ref ports) = self.ports {
            if !ports.contains(&conn.local_port) && !ports.contains(&conn.remote_port) {
                return false;
            }
        }

        if let Some(ref names) = self.process_names {
            let name_lower = conn.process_name.to_lowercase();
            if !names.iter().any(|n| name_lower.contains(&n.to_lowercase())) {
                return false;
            }
        }

        if let Some(ref pids) = self.pids {
            if !pids.contains(&conn.pid) {
                return false;
            }
        }

        if let Some(ref hosts) = self.remote_hosts {
            let remote_str = conn.remote_addr.to_string();
            let hostname = conn.remote_hostname.as_deref().unwrap_or("");
            if !hosts.iter().any(|h| {
                remote_str.contains(h) || hostname.to_lowercase().contains(&h.to_lowercase())
            }) {
                return false;
            }
        }

        if let Some(min_bps) = self.min_bytes_per_sec {
            if conn.bytes_per_sec_up + conn.bytes_per_sec_down < min_bps {
                return false;
            }
        }

        if self.exclude_localhost
            && (conn.remote_addr.is_loopback() || conn.local_addr.is_loopback())
        {
            return false;
        }

        if self.only_established && conn.state != ConnectionState::Established {
            return false;
        }

        true
    }
}

// ---------------------------------------------------------------------------
// Shared helpers
// ---------------------------------------------------------------------------

/// Parse "addr:port" where addr can be IPv4, IPv6 ([::1]:port), or * (wildcard).
fn parse_addr_port(s: &str) -> Option<(IpAddr, u16)> {
    // Handle IPv6 bracket notation [::1]:443
    if s.starts_with('[') {
        let end_bracket = s.find(']')?;
        let addr_str = &s[1..end_bracket];
        let port_str = s.get(end_bracket + 2..)?; // skip ]:
        let addr: IpAddr = addr_str.parse().ok()?;
        let port: u16 = port_str.parse().ok()?;
        return Some((addr, port));
    }

    // Handle *:port (wildcard)
    if let Some(port_str) = s.strip_prefix("*:") {
        let port: u16 = port_str.parse().ok()?;
        return Some((IpAddr::V4(std::net::Ipv4Addr::UNSPECIFIED), port));
    }

    // IPv4: find last colon (addr can contain dots but not colons)
    let last_colon = s.rfind(':')?;
    let addr_str = &s[..last_colon];
    let port_str = &s[last_colon + 1..];

    // Handle 0.0.0.0 and other IPv4
    let addr: IpAddr = if addr_str == "*" {
        IpAddr::V4(std::net::Ipv4Addr::UNSPECIFIED)
    } else {
        addr_str.parse().ok()?
    };
    let port: u16 = port_str.parse().ok()?;

    Some((addr, port))
}

/// Heuristic: detect if a port is commonly used for TLS/encrypted traffic.
fn detect_tls_port(port: u16) -> Option<bool> {
    match port {
        443 | 8443 | 993 | 995 | 465 | 636 | 989 | 990 | 5061 => Some(true),
        80 | 8080 | 25 | 110 | 143 | 21 | 23 | 69 => Some(false),
        _ => None,
    }
}

// ---------------------------------------------------------------------------
// Snapshot history buffer (circular)
// ---------------------------------------------------------------------------

/// Circular buffer that stores up to `capacity` network snapshots.
pub struct SnapshotHistory {
    buffer: Vec<NetworkSnapshot>,
    capacity: usize,
    write_idx: usize,
    count: usize,
}

impl SnapshotHistory {
    /// Create a new history buffer with the given capacity.
    pub fn new(capacity: usize) -> Self {
        // A zero capacity would divide by zero in `push`; keep at least one slot.
        let capacity = capacity.max(1);
        Self {
            buffer: Vec::with_capacity(capacity),
            capacity,
            write_idx: 0,
            count: 0,
        }
    }

    /// Push a new snapshot, evicting the oldest if at capacity.
    pub fn push(&mut self, snapshot: NetworkSnapshot) {
        if self.buffer.len() < self.capacity {
            self.buffer.push(snapshot);
        } else {
            self.buffer[self.write_idx] = snapshot;
        }
        self.write_idx = (self.write_idx + 1) % self.capacity;
        self.count = (self.count + 1).min(self.capacity);
    }

    /// Return the most recent snapshot, if any.
    pub fn latest(&self) -> Option<&NetworkSnapshot> {
        if self.count == 0 {
            return None;
        }
        let idx = if self.write_idx == 0 {
            self.buffer.len() - 1
        } else {
            self.write_idx - 1
        };
        self.buffer.get(idx)
    }

    /// Return snapshots from the last `seconds` seconds, ordered oldest first.
    pub fn last_n_seconds(&self, seconds: u32) -> Vec<NetworkSnapshot> {
        if self.count == 0 {
            return Vec::new();
        }

        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        let cutoff = now.saturating_sub(seconds as u64);

        let mut result = Vec::new();
        let start = if self.count < self.capacity {
            0
        } else {
            self.write_idx
        };

        for i in 0..self.count {
            let idx = (start + i) % self.buffer.len();
            if self.buffer[idx].timestamp >= cutoff {
                result.push(self.buffer[idx].clone());
            }
        }

        result
    }

    /// Number of snapshots currently stored.
    pub fn len(&self) -> usize {
        self.count
    }

    /// Whether the buffer is empty.
    pub fn is_empty(&self) -> bool {
        self.count == 0
    }
}
