//! Cross-platform network traffic capture. Utilizes native drivers (libpcap on macOS, eBPF on Linux) to monitor connections and correlate them with PIDs. Windows builds compile without the `network-capture` feature and bundle no WinDivert binaries, so capture is unsupported there (#200) even though a cfg-gated WinDivert collector exists in this module.

use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::net::IpAddr;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use sysinfo::Networks;
use tokio::sync::mpsc::{self, Receiver};

const CAPTURE_WINDOW_MS: u64 = 250;
const MAX_CONNECTION_EVENTS: usize = 256;
const CAPTURE_QUEUE_DEPTH: usize = 8;
const CAPTURE_BACKOFF_MIN_MS: u64 = 15;
const CAPTURE_BACKOFF_MAX_MS: u64 = 250;

/// `Instant::now() - d` sin pánico por underflow: con uptime del proceso
/// menor que `d` la resta directa entra en panic/abort (#310). Si no hay
/// instante previo válido se usa el actual, perdiendo solo el marcado
/// "stale" inicial en ese arranque temprano.
#[allow(dead_code)] // los colectores que lo usan van tras cfg de plataforma/feature
fn instant_ago(d: Duration) -> Instant {
    Instant::now().checked_sub(d).unwrap_or_else(Instant::now)
}

/// Validate a user-supplied eBPF object path before it reaches the loader
/// (#153): the env override is operator-controlled input, so the object
/// must exist, carry the `.bpf.o` suffix, and, after canonicalization
/// (which collapses `..` and symlinks), live under `allowed_dir`. Errors
/// are generic and never echo the resolved absolute path.
pub fn validate_ebpf_object_path(raw: &str, allowed_dir: &Path) -> Result<PathBuf, String> {
    let canonical = Path::new(raw)
        .canonicalize()
        .map_err(|_| "eBPF object does not exist or is not accessible".to_string())?;
    let has_suffix = canonical
        .file_name()
        .and_then(|n| n.to_str())
        .is_some_and(|n| n.ends_with(".bpf.o"));
    if !has_suffix {
        return Err("eBPF object must have the .bpf.o extension".to_string());
    }
    let allowed = allowed_dir
        .canonicalize()
        .unwrap_or_else(|_| allowed_dir.to_path_buf());
    if !canonical.starts_with(&allowed) {
        return Err("eBPF object path is outside the allowed directory".to_string());
    }
    Ok(canonical)
}

/// Directory the loader accepts eBPF objects from. Staging builds must
/// place the object under this directory (see `OMNIMON_EBPF_OBJECT`, #153).
pub const EBPF_OBJECT_DIR: &str = "/opt/omnimon";

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub enum NetworkCaptureBackend {
    Ebpf,
    PacketFilter,
    WinDivert,
    Unsupported,
}

impl NetworkCaptureBackend {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Ebpf => "eBPF",
            Self::PacketFilter => "Packet Filter (libpcap)",
            Self::WinDivert => "WinDivert",
            Self::Unsupported => "Unsupported",
        }
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Hash)]
pub enum TransportProtocol {
    Tcp,
    Udp,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub enum TrafficDirection {
    Inbound,
    Outbound,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProcessConnectionEvent {
    pub pid: u32,
    pub protocol: TransportProtocol,
    pub direction: TrafficDirection,
    pub src_ip: String,
    pub dst_ip: String,
    pub src_port: u16,
    pub dst_port: u16,
    pub bytes: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct ProcessNetworkThroughput {
    pub pid: u32,
    pub process_name: Option<String>,
    pub rx_bytes_per_sec: u64,
    pub tx_bytes_per_sec: u64,
    pub tcp_packets_per_sec: u64,
    pub udp_packets_per_sec: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NetworkFlowSample {
    pub backend: NetworkCaptureBackend,
    pub backend_label: String,
    pub privileged_path_available: bool,
    pub deep_packet_inspection_active: bool,
    pub net_rx_bytes_per_sec: u64,
    pub net_tx_bytes_per_sec: u64,
    pub observed_interval_ms: u128,
    pub process_throughput: Vec<ProcessNetworkThroughput>,
    pub recent_connections: Vec<ProcessConnectionEvent>,
    pub capture_windows_dropped: u64,
    pub captured_at_unix_ms: u128,
}

#[derive(Debug, Default, Clone)]
struct ProcessTrafficAcc {
    rx_bytes: u64,
    tx_bytes: u64,
    tcp_packets: u64,
    udp_packets: u64,
}

#[derive(Debug, Default, Clone)]
struct CollectorWindow {
    process_traffic: HashMap<u32, ProcessTrafficAcc>,
    recent_connections: Vec<ProcessConnectionEvent>,
    pcap_packets_dropped: u64,
}

impl CollectorWindow {
    fn merge_from(&mut self, incoming: CollectorWindow) {
        for (pid, acc) in incoming.process_traffic {
            let target = self.process_traffic.entry(pid).or_default();
            target.rx_bytes = target.rx_bytes.saturating_add(acc.rx_bytes);
            target.tx_bytes = target.tx_bytes.saturating_add(acc.tx_bytes);
            target.tcp_packets = target.tcp_packets.saturating_add(acc.tcp_packets);
            target.udp_packets = target.udp_packets.saturating_add(acc.udp_packets);
        }

        self.pcap_packets_dropped = self.pcap_packets_dropped.max(incoming.pcap_packets_dropped);

        self.recent_connections.extend(
            incoming
                .recent_connections
                .into_iter()
                .take(MAX_CONNECTION_EVENTS),
        );
        if self.recent_connections.len() > MAX_CONNECTION_EVENTS {
            let cut = self.recent_connections.len() - MAX_CONNECTION_EVENTS;
            self.recent_connections.drain(0..cut);
        }
    }

    fn into_rates(
        self,
        interval_ms: u128,
    ) -> (Vec<ProcessNetworkThroughput>, Vec<ProcessConnectionEvent>) {
        let mut rates = self
            .process_traffic
            .into_iter()
            .map(|(pid, acc)| ProcessNetworkThroughput {
                pid,
                process_name: None,
                rx_bytes_per_sec: scale_to_per_sec(acc.rx_bytes, interval_ms),
                tx_bytes_per_sec: scale_to_per_sec(acc.tx_bytes, interval_ms),
                tcp_packets_per_sec: scale_to_per_sec(acc.tcp_packets, interval_ms),
                udp_packets_per_sec: scale_to_per_sec(acc.udp_packets, interval_ms),
            })
            .collect::<Vec<_>>();
        rates.sort_by(|a, b| {
            (b.rx_bytes_per_sec + b.tx_bytes_per_sec)
                .cmp(&(a.rx_bytes_per_sec + a.tx_bytes_per_sec))
        });
        rates.truncate(128);

        (rates, self.recent_connections)
    }
}

trait NativeCollector: Send {
    fn is_active(&self) -> bool;
    fn capture_window(&mut self, interval: Duration) -> CollectorWindow;
    /// Shared live activity flag for collectors whose capture can drop and
    /// recover at runtime (#314); `None` means the static `is_active()`
    /// value is wrapped once by the engine.
    fn active_flag(&self) -> Option<Arc<AtomicBool>> {
        None
    }
}

struct NoopCollector;

impl NativeCollector for NoopCollector {
    fn is_active(&self) -> bool {
        false
    }

    fn capture_window(&mut self, _interval: Duration) -> CollectorWindow {
        CollectorWindow::default()
    }
}

pub struct NetworkTelemetryEngine {
    backend: NetworkCaptureBackend,
    privileged_path_available: bool,
    dpi_active: Arc<AtomicBool>,
    capture_rx: Receiver<CollectorWindow>,
    dropped_windows: Arc<AtomicU64>,
    pcap_packets_dropped: u64,
    pending_capture: CollectorWindow,
    networks: Networks,
    last_tick: Instant,
}

/// Sums sysinfo's per-interface received/transmitted deltas (#314).
///
/// `NetworkData::received()` is already the delta since the last refresh
/// for that interface (a newly discovered interface starts at 0), unlike
/// lifetime totals whose global subtraction spikes when interfaces appear
/// or vanish.
fn sum_interface_deltas(deltas: impl Iterator<Item = (u64, u64)>) -> (u64, u64) {
    deltas.fold((0, 0), |(rx, tx), (r, t)| {
        (rx.saturating_add(r), tx.saturating_add(t))
    })
}

impl Default for NetworkTelemetryEngine {
    fn default() -> Self {
        Self::new()
    }
}

/// Computes the next capture loop sleep duration when the consumer queue is
/// full, using bounded exponential-style backoff without permanently shutting
/// down packet capture on cumulative backpressure.
fn next_capture_sleep_ms(consecutive_drops: u32) -> u64 {
    if consecutive_drops == 0 {
        CAPTURE_BACKOFF_MIN_MS
    } else {
        let shift = consecutive_drops.min(5);
        CAPTURE_BACKOFF_MIN_MS
            .saturating_mul(1u64 << shift)
            .min(CAPTURE_BACKOFF_MAX_MS)
    }
}

/// Converts libpcap `ps_drop` and `ps_ifdrop` counters into a cumulative drop total.
#[allow(dead_code)]
fn pcap_stat_total_drops(ps_drop: u32, ps_ifdrop: u32) -> u64 {
    u64::from(ps_drop).saturating_add(u64::from(ps_ifdrop))
}

impl NetworkTelemetryEngine {
    pub fn new() -> Self {
        let networks = Networks::new_with_refreshed_list()
            .expect("sysinfo Networks::new_with_refreshed_list failed");

        let choice = make_collector();
        let dpi_active = choice
            .collector
            .active_flag()
            .unwrap_or_else(|| Arc::new(AtomicBool::new(choice.collector.is_active())));
        let (capture_tx, capture_rx) = mpsc::channel(CAPTURE_QUEUE_DEPTH);
        let dropped_windows = Arc::new(AtomicU64::new(0));
        let dropped_windows_thread = Arc::clone(&dropped_windows);

        std::thread::spawn(move || {
            let mut collector = choice.collector;
            let interval = Duration::from_millis(CAPTURE_WINDOW_MS);
            let mut consecutive_drops: u32 = 0;
            loop {
                let window = collector.capture_window(interval);
                match capture_tx.try_send(window) {
                    Ok(_) => {
                        consecutive_drops = 0;
                    }
                    Err(tokio::sync::mpsc::error::TrySendError::Closed(_)) => break,
                    Err(tokio::sync::mpsc::error::TrySendError::Full(_)) => {
                        dropped_windows_thread.fetch_add(1, Ordering::Relaxed);
                        consecutive_drops = consecutive_drops.saturating_add(1);
                    }
                }
                std::thread::sleep(Duration::from_millis(next_capture_sleep_ms(
                    consecutive_drops,
                )));
            }
        });

        Self {
            backend: choice.backend,
            privileged_path_available: choice.privileged_path_available,
            dpi_active,
            capture_rx,
            dropped_windows,
            pcap_packets_dropped: 0,
            pending_capture: CollectorWindow::default(),
            networks,
            last_tick: Instant::now(),
        }
    }

    /// Returns the latest cumulative packet drop count reported by the native
    /// packet filter (libpcap `ps_drop + ps_ifdrop`), if available.
    pub fn capture_packets_dropped(&self) -> u64 {
        self.pcap_packets_dropped
    }

    pub fn sample(&mut self) -> NetworkFlowSample {
        while let Ok(window) = self.capture_rx.try_recv() {
            self.pending_capture.merge_from(window);
        }

        // refresh(true) so interfaces added after startup (VPN tunnels, USB
        // ethernet, tethering) are discovered and removed ones dropped (#314).
        // Per-interface deltas avoid the false spikes and zeroing that
        // subtracting lifetime totals produced whenever the interface set
        // changed.
        self.networks.refresh(true);
        let (rx_delta, tx_delta) = sum_interface_deltas(
            self.networks
                .values()
                .map(|data| (data.received(), data.transmitted())),
        );

        let interval_ms = self.last_tick.elapsed().as_millis().max(1);
        self.last_tick = Instant::now();

        let capture = std::mem::take(&mut self.pending_capture);
        self.pcap_packets_dropped = self.pcap_packets_dropped.max(capture.pcap_packets_dropped);
        let (process_throughput, recent_connections) = capture.into_rates(interval_ms);

        NetworkFlowSample {
            backend: self.backend,
            backend_label: self.backend.as_str().to_string(),
            privileged_path_available: self.privileged_path_available,
            deep_packet_inspection_active: self.dpi_active.load(Ordering::SeqCst),
            net_rx_bytes_per_sec: scale_to_per_sec(rx_delta, interval_ms),
            net_tx_bytes_per_sec: scale_to_per_sec(tx_delta, interval_ms),
            observed_interval_ms: interval_ms,
            process_throughput,
            recent_connections,
            capture_windows_dropped: self.dropped_windows.load(Ordering::Relaxed),
            captured_at_unix_ms: SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|d| d.as_millis())
                .unwrap_or(0),
        }
    }
}

#[inline]
fn scale_to_per_sec(value: u64, interval_ms: u128) -> u64 {
    let scaled = u128::from(value).saturating_mul(1000) / interval_ms.max(1);
    u64::try_from(scaled).unwrap_or(u64::MAX)
}

struct CollectorChoice {
    backend: NetworkCaptureBackend,
    privileged_path_available: bool,
    collector: Box<dyn NativeCollector>,
}

#[cfg(all(target_os = "macos", feature = "network-capture"))]
fn make_collector() -> CollectorChoice {
    match macos::MacPcapCollector::new() {
        Ok(c) => CollectorChoice {
            backend: NetworkCaptureBackend::PacketFilter,
            privileged_path_available: c.is_active(),
            collector: Box::new(c),
        },
        Err(_) => CollectorChoice {
            backend: NetworkCaptureBackend::PacketFilter,
            privileged_path_available: false,
            collector: Box::new(NoopCollector),
        },
    }
}

#[cfg(all(target_os = "windows", feature = "network-capture"))]
fn make_collector() -> CollectorChoice {
    match windows_collector::WinDivertCollector::new() {
        Ok(c) => CollectorChoice {
            backend: NetworkCaptureBackend::WinDivert,
            privileged_path_available: c.is_active(),
            collector: Box::new(c),
        },
        Err(_) => CollectorChoice {
            backend: NetworkCaptureBackend::WinDivert,
            privileged_path_available: false,
            collector: Box::new(NoopCollector),
        },
    }
}

#[cfg(all(target_os = "linux", feature = "network-capture"))]
fn make_collector() -> CollectorChoice {
    match linux_ebpf::LinuxEbpfCollector::new() {
        Ok(c) => CollectorChoice {
            backend: NetworkCaptureBackend::Ebpf,
            privileged_path_available: c.is_active(),
            collector: Box::new(c),
        },
        // A failed construction means no BPF object was loaded (none is
        // bundled yet, or CAP_BPF/CAP_PERFMON are missing): report the
        // unavailable capture honestly instead of labeling the fallback
        // collector as eBPF (#201). The UI hint derives from this backend.
        Err(_) => CollectorChoice {
            backend: NetworkCaptureBackend::Unsupported,
            privileged_path_available: false,
            collector: Box::new(NoopCollector),
        },
    }
}

#[cfg(not(all(
    any(target_os = "linux", target_os = "macos", target_os = "windows"),
    feature = "network-capture"
)))]
fn make_collector() -> CollectorChoice {
    CollectorChoice {
        backend: NetworkCaptureBackend::Unsupported,
        privileged_path_available: false,
        collector: Box::new(NoopCollector),
    }
}

/// Endpoint-aware socket attribution table so remote packets cannot hijack a
/// local listener by port number alone and sockets bound to distinct local IPs
/// on the same port do not overwrite one another.
#[allow(dead_code)]
#[derive(Debug, Default)]
struct SocketAttributionTable {
    connected: HashMap<(TransportProtocol, Option<IpAddr>, u16, IpAddr, u16), u32>,
    local_endpoints: HashMap<(TransportProtocol, Option<IpAddr>, u16), u32>,
    local_ips: HashSet<IpAddr>,
}

#[allow(dead_code)]
impl SocketAttributionTable {
    fn insert_socket(
        &mut self,
        protocol: TransportProtocol,
        local_ip: Option<IpAddr>,
        local_port: u16,
        remote: Option<(IpAddr, u16)>,
        pid: u32,
    ) {
        if let Some(ip) = local_ip {
            if !ip.is_unspecified() {
                self.local_ips.insert(ip);
            }
        }
        let normalized_local = local_ip.filter(|ip| !ip.is_unspecified());
        if let Some((remote_ip, remote_port)) = remote {
            self.connected
                .entry((
                    protocol,
                    normalized_local,
                    local_port,
                    remote_ip,
                    remote_port,
                ))
                .or_insert(pid);
        }
        self.local_endpoints
            .entry((protocol, normalized_local, local_port))
            .or_insert(pid);
    }

    fn attribute_packet(
        &self,
        protocol: TransportProtocol,
        src_ip: IpAddr,
        src_port: u16,
        dst_ip: IpAddr,
        dst_port: u16,
    ) -> Option<(u32, TrafficDirection)> {
        // Outbound: source matches a local socket (5-tuple first, then local IP+port).
        if let Some(&pid) = self
            .connected
            .get(&(protocol, Some(src_ip), src_port, dst_ip, dst_port))
            .or_else(|| {
                self.connected
                    .get(&(protocol, None, src_port, dst_ip, dst_port))
            })
        {
            return Some((pid, TrafficDirection::Outbound));
        }

        if let Some(&pid) = self
            .local_endpoints
            .get(&(protocol, Some(src_ip), src_port))
        {
            return Some((pid, TrafficDirection::Outbound));
        }

        if self.local_ips.contains(&src_ip) {
            if let Some(&pid) = self.local_endpoints.get(&(protocol, None, src_port)) {
                return Some((pid, TrafficDirection::Outbound));
            }
        }

        // Inbound: destination matches a local socket (5-tuple first, then local IP+port,
        // or wildcard listener when dst_ip is local or no local IPs were enumerated).
        if let Some(&pid) = self
            .connected
            .get(&(protocol, Some(dst_ip), dst_port, src_ip, src_port))
            .or_else(|| {
                self.connected
                    .get(&(protocol, None, dst_port, src_ip, src_port))
            })
        {
            return Some((pid, TrafficDirection::Inbound));
        }

        if let Some(&pid) = self
            .local_endpoints
            .get(&(protocol, Some(dst_ip), dst_port))
        {
            return Some((pid, TrafficDirection::Inbound));
        }

        if self.local_ips.contains(&dst_ip) || self.local_ips.is_empty() {
            if let Some(&pid) = self.local_endpoints.get(&(protocol, None, dst_port)) {
                return Some((pid, TrafficDirection::Inbound));
            }
        }

        None
    }
}

#[allow(dead_code)]
fn parse_endpoint_token(token: &str) -> Option<(Option<IpAddr>, u16)> {
    let trimmed = token.trim();
    if trimmed.is_empty() {
        return None;
    }
    let (host_raw, port_raw) = if let Some(rest) = trimmed.strip_prefix('[') {
        let (host, after) = rest.split_once("]:")?;
        (host, after)
    } else {
        trimmed.rsplit_once(':')?
    };
    let port = port_raw.parse::<u16>().ok()?;
    let host_clean = host_raw.trim();
    let ip = if host_clean == "*" || host_clean == "0.0.0.0" || host_clean == "::" {
        None
    } else {
        host_clean.parse::<IpAddr>().ok()
    };
    Some((ip, port))
}

#[allow(dead_code)]
struct ParsedLsofSocket {
    local_ip: Option<IpAddr>,
    local_port: u16,
    remote: Option<(IpAddr, u16)>,
}

#[allow(dead_code)]
fn parse_lsof_socket_line(net_raw: &str) -> Option<ParsedLsofSocket> {
    let trimmed = net_raw.trim();
    if let Some((local_part, remote_part)) = trimmed.split_once("->") {
        let (local_ip, local_port) = parse_endpoint_token(local_part)?;
        let (remote_ip, remote_port) = parse_endpoint_token(remote_part)?;
        let remote = remote_ip.map(|ip| (ip, remote_port));
        Some(ParsedLsofSocket {
            local_ip,
            local_port,
            remote,
        })
    } else {
        let (local_ip, local_port) = parse_endpoint_token(trimmed)?;
        Some(ParsedLsofSocket {
            local_ip,
            local_port,
            remote: None,
        })
    }
}

#[cfg(all(target_os = "macos", feature = "network-capture"))]
mod macos {
    use super::{
        instant_ago, parse_lsof_socket_line, pcap_stat_total_drops, CollectorWindow,
        NativeCollector, ProcessConnectionEvent, ProcessTrafficAcc, SocketAttributionTable,
        TrafficDirection, TransportProtocol,
    };
    use pcap::{Active, Capture, Device};
    use std::collections::HashMap;
    use std::process::Command;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::Arc;
    use std::time::{Duration, Instant};

    pub struct MacPcapCollector {
        cap: Option<Capture<Active>>,
        active_flag: Arc<AtomicBool>,
        sockets: SocketAttributionTable,
        map_refreshed_at: Instant,
    }

    /// What `capture_window` should do after a `next_packet` error (#314).
    #[derive(Debug, PartialEq, Eq)]
    pub enum CaptureErrorAction {
        /// Benign end of window (timeout / no more packets): keep the handle.
        EndWindow,
        /// Interface dropped or changed (Wi-Fi↔Ethernet, VPN reconnect,
        /// sleep/wake): discard the handle and reopen the device.
        Reopen,
    }

    pub fn classify_capture_error(err: &pcap::Error) -> CaptureErrorAction {
        match err {
            pcap::Error::TimeoutExpired | pcap::Error::NoMorePackets => {
                CaptureErrorAction::EndWindow
            }
            _ => CaptureErrorAction::Reopen,
        }
    }

    /// Bounded exponential backoff between reopen attempts.
    pub fn reopen_backoff(attempt: u32) -> Duration {
        let ms = 100u64.saturating_mul(1u64 << attempt.min(10));
        Duration::from_millis(ms.min(2000))
    }

    fn open_default_capture() -> Result<Capture<Active>, String> {
        let device = Device::lookup()
            .map_err(|e| format!("pcap device lookup failed: {e}"))?
            .or_else(|| Device::list().ok().and_then(|mut d| d.pop()))
            .ok_or_else(|| "no network capture device available".to_string())?;

        Capture::from_device(device)
            .map_err(|e| format!("pcap from_device failed: {e}"))?
            .promisc(false)
            .snaplen(256)
            .buffer_size(2 * 1024 * 1024)
            .immediate_mode(true)
            .timeout(100)
            .open()
            .map_err(|e| format!("pcap open failed: {e}"))
    }

    impl MacPcapCollector {
        pub fn new() -> Result<Self, String> {
            Ok(Self {
                cap: Some(open_default_capture()?),
                active_flag: Arc::new(AtomicBool::new(true)),
                sockets: SocketAttributionTable::default(),
                map_refreshed_at: instant_ago(Duration::from_secs(10)),
            })
        }

        /// Reopens the default capture device with bounded backoff (#314).
        /// On success the shared flag flips back to active; after the last
        /// attempt it stays false so snapshots stop claiming live DPI.
        fn try_reopen(&mut self) -> bool {
            for attempt in 0..3u32 {
                if attempt > 0 {
                    std::thread::sleep(reopen_backoff(attempt - 1));
                }
                match open_default_capture() {
                    Ok(cap) => {
                        self.cap = Some(cap);
                        self.active_flag.store(true, Ordering::SeqCst);
                        return true;
                    }
                    Err(_) => continue,
                }
            }
            self.active_flag.store(false, Ordering::SeqCst);
            false
        }

        fn maybe_refresh_socket_map(&mut self) {
            if self.map_refreshed_at.elapsed() < Duration::from_secs(2) {
                return;
            }
            self.sockets = build_socket_table();
            self.map_refreshed_at = Instant::now();
        }
    }

    impl NativeCollector for MacPcapCollector {
        fn is_active(&self) -> bool {
            self.active_flag.load(Ordering::SeqCst)
        }

        fn active_flag(&self) -> Option<Arc<AtomicBool>> {
            Some(Arc::clone(&self.active_flag))
        }

        fn capture_window(&mut self, interval: Duration) -> CollectorWindow {
            self.maybe_refresh_socket_map();
            if self.cap.is_none() && !self.try_reopen() {
                return CollectorWindow::default();
            }
            let started = Instant::now();
            let mut process_traffic: HashMap<u32, ProcessTrafficAcc> = HashMap::new();
            let mut recent_connections = Vec::new();

            enum Poll {
                Meta(Option<super::ParsedTransport>),
                EndWindow,
                Reopen,
            }

            while started.elapsed() < interval {
                // Poll under a short borrow: the parsed meta is owned, so
                // reopening (which needs &mut self) can happen right after.
                let poll = {
                    let Some(cap) = self.cap.as_mut() else {
                        break;
                    };
                    match cap.next_packet() {
                        Ok(packet) => Poll::Meta(super::parse_ipv4_transport(packet.data)),
                        Err(err) => match classify_capture_error(&err) {
                            CaptureErrorAction::EndWindow => Poll::EndWindow,
                            CaptureErrorAction::Reopen => Poll::Reopen,
                        },
                    }
                };
                let meta = match poll {
                    Poll::EndWindow => break,
                    Poll::Reopen => {
                        self.active_flag.store(false, Ordering::SeqCst);
                        self.cap = None;
                        if !self.try_reopen() {
                            break;
                        }
                        continue;
                    }
                    Poll::Meta(None) => continue,
                    Poll::Meta(Some(meta)) => meta,
                };

                let (Ok(src_ip), Ok(dst_ip)) = (meta.src_ip.parse(), meta.dst_ip.parse()) else {
                    continue;
                };

                if let Some((pid, direction)) = self.sockets.attribute_packet(
                    meta.protocol,
                    src_ip,
                    meta.src_port,
                    dst_ip,
                    meta.dst_port,
                ) {
                    let entry = process_traffic.entry(pid).or_default();
                    match direction {
                        TrafficDirection::Outbound => {
                            entry.tx_bytes = entry.tx_bytes.saturating_add(meta.total_len);
                        }
                        TrafficDirection::Inbound => {
                            entry.rx_bytes = entry.rx_bytes.saturating_add(meta.total_len);
                        }
                    }
                    if meta.protocol == TransportProtocol::Tcp {
                        entry.tcp_packets = entry.tcp_packets.saturating_add(1);
                    } else {
                        entry.udp_packets = entry.udp_packets.saturating_add(1);
                    }

                    recent_connections.push(ProcessConnectionEvent {
                        pid,
                        protocol: meta.protocol,
                        direction,
                        src_ip: meta.src_ip,
                        dst_ip: meta.dst_ip,
                        src_port: meta.src_port,
                        dst_port: meta.dst_port,
                        bytes: meta.total_len,
                    });
                }

                if recent_connections.len() >= 128 {
                    break;
                }
            }

            let pcap_packets_dropped = self
                .cap
                .as_mut()
                .and_then(|c| c.stats().ok())
                .map(|s| pcap_stat_total_drops(s.dropped, s.if_dropped))
                .unwrap_or(0);

            CollectorWindow {
                process_traffic,
                recent_connections,
                pcap_packets_dropped,
            }
        }
    }

    fn build_socket_table() -> SocketAttributionTable {
        let mut table = SocketAttributionTable::default();
        // Use absolute path to avoid PATH injection, matching platform_unix.rs.
        let lsof_path = if std::path::Path::new("/usr/sbin/lsof").exists() {
            "/usr/sbin/lsof"
        } else if std::path::Path::new("/usr/bin/lsof").exists() {
            "/usr/bin/lsof"
        } else {
            tracing::warn!("lsof not found at /usr/sbin/lsof or /usr/bin/lsof");
            return table;
        };

        let child = match Command::new(lsof_path)
            .args(["-nP", "-iTCP", "-iUDP", "-FpnP"])
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::null())
            .spawn()
        {
            Ok(child) => child,
            Err(e) => {
                tracing::warn!(error = %e, "failed to spawn lsof for socket attribution");
                return table;
            }
        };

        let output = match crate::network_analysis::wait_with_timeout(
            child,
            Duration::from_secs(crate::network_analysis::COMMAND_TIMEOUT_SECS),
        ) {
            Ok(output) => output,
            Err(e) => {
                tracing::warn!(error = %e, "lsof socket attribution timed out or failed");
                return table;
            }
        };
        if !output.status.success() {
            return table;
        }

        let text = String::from_utf8_lossy(&output.stdout);
        let mut current_pid: Option<u32> = None;
        let mut current_proto = TransportProtocol::Tcp;

        for line in text.lines() {
            if let Some(pid_raw) = line.strip_prefix('p') {
                current_pid = pid_raw.parse::<u32>().ok();
                continue;
            }
            if let Some(proto_raw) = line.strip_prefix('P') {
                current_proto = if proto_raw.eq_ignore_ascii_case("UDP") {
                    TransportProtocol::Udp
                } else {
                    TransportProtocol::Tcp
                };
                continue;
            }
            if let Some(net_raw) = line.strip_prefix('n') {
                let Some(pid) = current_pid else {
                    continue;
                };
                if let Some(parsed) = parse_lsof_socket_line(net_raw) {
                    table.insert_socket(
                        current_proto,
                        parsed.local_ip,
                        parsed.local_port,
                        parsed.remote,
                        pid,
                    );
                }
            }
        }

        table
    }

    #[cfg(test)]
    mod recovery_tests {
        use super::*;

        #[test]
        fn classify_timeout_and_no_more_packets_end_the_window() {
            assert_eq!(
                classify_capture_error(&pcap::Error::TimeoutExpired),
                CaptureErrorAction::EndWindow
            );
            assert_eq!(
                classify_capture_error(&pcap::Error::NoMorePackets),
                CaptureErrorAction::EndWindow
            );
        }

        #[test]
        fn classify_device_errors_trigger_reopen() {
            assert_eq!(
                classify_capture_error(&pcap::Error::PcapError("link down".to_string())),
                CaptureErrorAction::Reopen
            );
            assert_eq!(
                classify_capture_error(&pcap::Error::InvalidLinktype),
                CaptureErrorAction::Reopen
            );
        }

        #[test]
        fn reopen_backoff_grows_and_caps() {
            assert_eq!(reopen_backoff(0), Duration::from_millis(100));
            assert_eq!(reopen_backoff(1), Duration::from_millis(200));
            assert_eq!(reopen_backoff(2), Duration::from_millis(400));
            assert_eq!(reopen_backoff(10), Duration::from_millis(2000));
        }
    }
}

#[cfg(all(target_os = "linux", feature = "network-capture"))]
mod linux_ebpf {
    use super::{
        validate_ebpf_object_path, CollectorWindow, NativeCollector, ProcessConnectionEvent,
        ProcessTrafficAcc, TrafficDirection, TransportProtocol, EBPF_OBJECT_DIR,
    };
    use aya::maps::HashMap as BpfHashMap;
    use aya::programs::KProbe;
    use aya::Ebpf;
    use std::collections::{HashMap, HashSet};
    use std::net::Ipv4Addr;
    use std::path::Path;
    use std::time::Duration;

    pub struct LinuxEbpfCollector {
        bpf: Option<Ebpf>,
        active: bool,
        prev_tcp: HashMap<u32, u64>,
        prev_udp: HashMap<u32, u64>,
    }

    impl LinuxEbpfCollector {
        pub fn new() -> Result<Self, String> {
            let raw_path = std::env::var("OMNIMON_EBPF_OBJECT")
                .unwrap_or_else(|_| "/opt/omnimon/tcp_udp_sendmsg.bpf.o".to_string());
            let object_path = validate_ebpf_object_path(&raw_path, Path::new(EBPF_OBJECT_DIR))?;

            let mut bpf = Ebpf::load_file(&object_path)
                .map_err(|e| format!("failed to load eBPF object: {e}"))?;

            if let Some(program) = bpf.program_mut("trace_tcp_sendmsg") {
                let probe: &mut KProbe = program
                    .try_into()
                    .map_err(|e| format!("tcp kprobe cast failed: {e}"))?;
                probe
                    .load()
                    .map_err(|e| format!("tcp kprobe load failed: {e}"))?;
                probe
                    .attach("tcp_sendmsg", 0)
                    .map_err(|e| format!("tcp kprobe attach failed: {e}"))?;
            }

            if let Some(program) = bpf.program_mut("trace_udp_sendmsg") {
                let probe: &mut KProbe = program
                    .try_into()
                    .map_err(|e| format!("udp kprobe cast failed: {e}"))?;
                probe
                    .load()
                    .map_err(|e| format!("udp kprobe load failed: {e}"))?;
                probe
                    .attach("udp_sendmsg", 0)
                    .map_err(|e| format!("udp kprobe attach failed: {e}"))?;
            }

            Ok(Self {
                bpf: Some(bpf),
                active: true,
                prev_tcp: HashMap::new(),
                prev_udp: HashMap::new(),
            })
        }
    }

    impl NativeCollector for LinuxEbpfCollector {
        fn is_active(&self) -> bool {
            self.active
        }

        fn capture_window(&mut self, _interval: Duration) -> CollectorWindow {
            let Some(bpf) = self.bpf.as_mut() else {
                return CollectorWindow::default();
            };

            let mut process_traffic = HashMap::new();
            let mut recent_connections = Vec::new();
            let mut seen_tcp_pids = HashSet::new();
            let mut seen_udp_pids = HashSet::new();

            // Collect TCP traffic data first, then do destination lookups
            // (avoids double mutable borrow of bpf)
            let mut tcp_deltas: Vec<(u32, u64)> = Vec::new();
            if let Some(map) = bpf.map_mut("PROCESS_NET_TCP_BYTES") {
                if let Ok(tcp_map) = BpfHashMap::<_, u32, u64>::try_from(map) {
                    for pid in tcp_map.keys().flatten() {
                        seen_tcp_pids.insert(pid);
                        if let Ok(current) = tcp_map.get(&pid, 0) {
                            let prev = self.prev_tcp.insert(pid, current).unwrap_or(0);
                            let delta = current.saturating_sub(prev);
                            let entry = process_traffic
                                .entry(pid)
                                .or_insert_with(ProcessTrafficAcc::default);
                            entry.tx_bytes = entry.tx_bytes.saturating_add(delta);
                            entry.tcp_packets = entry.tcp_packets.saturating_add(1);
                            tcp_deltas.push((pid, delta));
                        }
                    }
                }
            }
            for (pid, delta) in tcp_deltas {
                if let Some((dst_ip, dst_port)) = tcp_destination_for_pid(bpf, pid) {
                    recent_connections.push(ProcessConnectionEvent {
                        pid,
                        protocol: TransportProtocol::Tcp,
                        direction: TrafficDirection::Outbound,
                        src_ip: "0.0.0.0".to_string(),
                        dst_ip,
                        src_port: 0,
                        dst_port,
                        bytes: delta,
                    });
                }
            }

            // Collect UDP traffic data first, then do destination lookups
            let mut udp_deltas: Vec<(u32, u64)> = Vec::new();
            if let Some(map) = bpf.map_mut("PROCESS_NET_UDP_BYTES") {
                if let Ok(udp_map) = BpfHashMap::<_, u32, u64>::try_from(map) {
                    for pid in udp_map.keys().flatten() {
                        seen_udp_pids.insert(pid);
                        if let Ok(current) = udp_map.get(&pid, 0) {
                            let prev = self.prev_udp.insert(pid, current).unwrap_or(0);
                            let delta = current.saturating_sub(prev);
                            let entry = process_traffic
                                .entry(pid)
                                .or_insert_with(ProcessTrafficAcc::default);
                            entry.tx_bytes = entry.tx_bytes.saturating_add(delta);
                            entry.udp_packets = entry.udp_packets.saturating_add(1);
                            udp_deltas.push((pid, delta));
                        }
                    }
                }
            }
            for (pid, delta) in udp_deltas {
                if let Some((dst_ip, dst_port)) = udp_destination_for_pid(bpf, pid) {
                    recent_connections.push(ProcessConnectionEvent {
                        pid,
                        protocol: TransportProtocol::Udp,
                        direction: TrafficDirection::Outbound,
                        src_ip: "0.0.0.0".to_string(),
                        dst_ip,
                        src_port: 0,
                        dst_port,
                        bytes: delta,
                    });
                }
            }

            // Evict stale PIDs from prev_tcp/prev_udp so dead processes
            // don't leak memory indefinitely.
            self.prev_tcp.retain(|pid, _| seen_tcp_pids.contains(pid));
            self.prev_udp.retain(|pid, _| seen_udp_pids.contains(pid));

            CollectorWindow {
                process_traffic,
                recent_connections,
                pcap_packets_dropped: 0,
            }
        }
    }

    fn tcp_destination_for_pid(bpf: &mut Ebpf, pid: u32) -> Option<(String, u16)> {
        destination_for_pid(
            bpf,
            pid,
            "PROCESS_NET_TCP_DST_IP",
            "PROCESS_NET_TCP_DST_PORT",
        )
    }

    fn udp_destination_for_pid(bpf: &mut Ebpf, pid: u32) -> Option<(String, u16)> {
        destination_for_pid(
            bpf,
            pid,
            "PROCESS_NET_UDP_DST_IP",
            "PROCESS_NET_UDP_DST_PORT",
        )
    }

    fn destination_for_pid(
        bpf: &mut Ebpf,
        pid: u32,
        ip_map_name: &str,
        port_map_name: &str,
    ) -> Option<(String, u16)> {
        // Look up IP first, drop the borrow, then look up port
        let ip = {
            let map = bpf.map_mut(ip_map_name)?;
            let ip_map = BpfHashMap::<_, u32, u32>::try_from(map).ok()?;
            ip_map.get(&pid, 0).ok()?
        };
        let port = {
            let map = bpf.map_mut(port_map_name)?;
            let port_map = BpfHashMap::<_, u32, u16>::try_from(map).ok()?;
            port_map.get(&pid, 0).ok()?
        };
        Some((Ipv4Addr::from(ip).to_string(), port))
    }
}

/// WinDivert 2.x `WINDIVERT_ADDRESS` ABI layout (80 bytes, 8-byte aligned).
/// Pinned against WinDivert 2.2.2 headers so `WinDivertRecv` never corrupts
/// stack memory on 64-bit Windows targets.
#[allow(dead_code)]
#[repr(C)]
#[derive(Clone, Copy)]
struct WinDivertAddress {
    timestamp: i64,
    layer_event_flags: u64,
    reserved3: u64,
    union_data: [u64; 7],
}

#[allow(dead_code)]
impl WinDivertAddress {
    fn zeroed() -> Self {
        Self {
            timestamp: 0,
            layer_event_flags: 0,
            reserved3: 0,
            union_data: [0; 7],
        }
    }
}

#[cfg(all(target_os = "windows", feature = "network-capture"))]
mod windows_collector {
    use super::{
        instant_ago, parse_endpoint_token, CollectorWindow, NativeCollector,
        ProcessConnectionEvent, ProcessTrafficAcc, SocketAttributionTable, TrafficDirection,
        TransportProtocol, WinDivertAddress,
    };
    use std::collections::HashMap;
    use std::process::Command;
    use std::time::{Duration, Instant};

    type Handle = isize;

    // Pinned to WinDivert 2.x ABI (`WinDivertRecv(handle, pPacket, packetLen, pRecvLen, pAddr)`).
    #[link(name = "WinDivert")]
    extern "system" {
        fn WinDivertOpen(filter: *const i8, layer: u32, priority: i16, flags: u64) -> Handle;
        fn WinDivertRecv(
            handle: Handle,
            packet: *mut core::ffi::c_void,
            packet_len: u32,
            read_len: *mut u32,
            addr: *mut WinDivertAddress,
        ) -> i32;
        fn WinDivertClose(handle: Handle) -> i32;
    }

    pub struct WinDivertCollector {
        handle: Option<Handle>,
        sockets: SocketAttributionTable,
        map_refreshed_at: Instant,
    }

    impl WinDivertCollector {
        pub fn new() -> Result<Self, String> {
            let filter = std::ffi::CString::new("ip and (tcp or udp)")
                .map_err(|e| format!("invalid WinDivert filter: {e}"))?;
            // SAFETY: FFI call with stable parameters and managed lifecycle via Drop.
            let handle = unsafe { WinDivertOpen(filter.as_ptr(), 0, 0, 1) };
            // INVALID_HANDLE_VALUE on Windows is 0, not -1
            if handle == 0 || handle == -1 {
                return Err("WinDivertOpen failed - check if running as Administrator and WinDivert driver is installed".to_string());
            }
            Ok(Self {
                handle: Some(handle),
                sockets: SocketAttributionTable::default(),
                map_refreshed_at: instant_ago(Duration::from_secs(10)),
            })
        }

        fn maybe_refresh_socket_map(&mut self) {
            if self.map_refreshed_at.elapsed() < Duration::from_secs(2) {
                return;
            }
            self.sockets = build_socket_table();
            self.map_refreshed_at = Instant::now();
        }
    }

    impl NativeCollector for WinDivertCollector {
        fn is_active(&self) -> bool {
            self.handle.is_some()
        }

        fn capture_window(&mut self, interval: Duration) -> CollectorWindow {
            let Some(handle) = self.handle else {
                return CollectorWindow::default();
            };

            self.maybe_refresh_socket_map();
            let started = Instant::now();
            let mut buf = [0u8; 2000];
            let mut addr = WinDivertAddress::zeroed();
            let mut read_len: u32 = 0;
            let mut process_traffic: HashMap<u32, ProcessTrafficAcc> = HashMap::new();
            let mut recent_connections = Vec::new();

            while started.elapsed() < interval {
                // SAFETY: Buffer and output pointers are valid for the call duration (WinDivert 2.x arg order).
                let ok = unsafe {
                    WinDivertRecv(
                        handle,
                        buf.as_mut_ptr().cast(),
                        buf.len() as u32,
                        &mut read_len,
                        &mut addr,
                    )
                };
                if ok == 0 || read_len == 0 {
                    continue;
                }

                let data = &buf[..usize::try_from(read_len).unwrap_or(0)];
                let Some(meta) = super::parse_ipv4_transport_no_eth(data) else {
                    continue;
                };

                let (Ok(src_ip), Ok(dst_ip)) = (meta.src_ip.parse(), meta.dst_ip.parse()) else {
                    continue;
                };

                if let Some((pid, direction)) = self.sockets.attribute_packet(
                    meta.protocol,
                    src_ip,
                    meta.src_port,
                    dst_ip,
                    meta.dst_port,
                ) {
                    let entry = process_traffic.entry(pid).or_default();
                    match direction {
                        TrafficDirection::Outbound => {
                            entry.tx_bytes = entry.tx_bytes.saturating_add(meta.total_len);
                        }
                        TrafficDirection::Inbound => {
                            entry.rx_bytes = entry.rx_bytes.saturating_add(meta.total_len);
                        }
                    }
                    if meta.protocol == TransportProtocol::Tcp {
                        entry.tcp_packets = entry.tcp_packets.saturating_add(1);
                    } else {
                        entry.udp_packets = entry.udp_packets.saturating_add(1);
                    }

                    recent_connections.push(ProcessConnectionEvent {
                        pid,
                        protocol: meta.protocol,
                        direction,
                        src_ip: meta.src_ip,
                        dst_ip: meta.dst_ip,
                        src_port: meta.src_port,
                        dst_port: meta.dst_port,
                        bytes: meta.total_len,
                    });
                }

                if recent_connections.len() >= 128 {
                    break;
                }
            }

            CollectorWindow {
                process_traffic,
                recent_connections,
                pcap_packets_dropped: 0,
            }
        }
    }

    impl Drop for WinDivertCollector {
        fn drop(&mut self) {
            if let Some(handle) = self.handle.take() {
                // SAFETY: Handle was obtained from WinDivertOpen and closed exactly once.
                let _ = unsafe { WinDivertClose(handle) };
            }
        }
    }

    fn build_socket_table() -> SocketAttributionTable {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x08000000;

        let mut table = SocketAttributionTable::default();
        for (proto, command) in [
            (TransportProtocol::Tcp, ["-ano", "-p", "tcp"]),
            (TransportProtocol::Udp, ["-ano", "-p", "udp"]),
        ] {
            let child = match Command::new("netstat")
                .args(command)
                .creation_flags(CREATE_NO_WINDOW)
                .stdout(std::process::Stdio::piped())
                .stderr(std::process::Stdio::null())
                .spawn()
            {
                Ok(child) => child,
                Err(e) => {
                    tracing::warn!(error = %e, "failed to spawn netstat for socket attribution");
                    continue;
                }
            };
            let output = match crate::network_analysis::wait_with_timeout(
                child,
                Duration::from_secs(crate::network_analysis::COMMAND_TIMEOUT_SECS),
            ) {
                Ok(output) => output,
                Err(e) => {
                    tracing::warn!(error = %e, "netstat socket attribution timed out or failed");
                    continue;
                }
            };
            let text = String::from_utf8_lossy(&output.stdout);
            for line in text.lines() {
                let cols = line.split_whitespace().collect::<Vec<_>>();
                if cols.len() < 4 {
                    continue;
                }
                let Some((local_ip, local_port)) = parse_endpoint_token(cols[1]) else {
                    continue;
                };
                let remote = parse_endpoint_token(cols[2])
                    .and_then(|(ip, port)| ip.map(|addr| (addr, port)));
                let pid_col = cols.last().copied().unwrap_or_default();
                let Some(pid) = pid_col.parse::<u32>().ok() else {
                    continue;
                };
                table.insert_socket(proto, local_ip, local_port, remote, pid);
            }
        }
        table
    }
}

#[allow(dead_code)]
#[derive(Debug, Clone)]
struct ParsedTransport {
    protocol: TransportProtocol,
    src_ip: String,
    dst_ip: String,
    src_port: u16,
    dst_port: u16,
    total_len: u64,
}

#[allow(dead_code)]
fn parse_ipv4_transport(frame: &[u8]) -> Option<ParsedTransport> {
    if frame.len() < 34 {
        return None;
    }
    let ether_type = u16::from_be_bytes([frame[12], frame[13]]);
    if ether_type != 0x0800 {
        return None;
    }
    parse_ipv4_transport_inner(frame, 14)
}

#[cfg(all(target_os = "windows", feature = "network-capture"))]
fn parse_ipv4_transport_no_eth(frame: &[u8]) -> Option<ParsedTransport> {
    parse_ipv4_transport_inner(frame, 0)
}

#[allow(dead_code)]
fn parse_ipv4_transport_inner(frame: &[u8], ip_offset: usize) -> Option<ParsedTransport> {
    if frame.len() < ip_offset + 20 {
        return None;
    }

    let version = frame[ip_offset] >> 4;
    if version != 4 {
        return None;
    }

    let ihl = usize::from(frame[ip_offset] & 0x0F) * 4;
    if ihl < 20 {
        return None;
    }

    let proto = frame[ip_offset + 9];
    let declared_total_len = usize::from(u16::from_be_bytes([
        frame[ip_offset + 2],
        frame[ip_offset + 3],
    ]));
    let available_ip_bytes = frame.len().saturating_sub(ip_offset);
    if declared_total_len < ihl + 4 {
        return None;
    }
    let bounded_len = declared_total_len.min(available_ip_bytes);
    if bounded_len < ihl + 4 {
        return None;
    }

    let transport_offset = ip_offset + ihl;
    if frame.len() < transport_offset + 4 {
        return None;
    }

    let protocol = match proto {
        6 => TransportProtocol::Tcp,
        17 => TransportProtocol::Udp,
        _ => return None,
    };

    let src_ip = format!(
        "{}.{}.{}.{}",
        frame[ip_offset + 12],
        frame[ip_offset + 13],
        frame[ip_offset + 14],
        frame[ip_offset + 15]
    );
    let dst_ip = format!(
        "{}.{}.{}.{}",
        frame[ip_offset + 16],
        frame[ip_offset + 17],
        frame[ip_offset + 18],
        frame[ip_offset + 19]
    );
    let src_port = u16::from_be_bytes([frame[transport_offset], frame[transport_offset + 1]]);
    let dst_port = u16::from_be_bytes([frame[transport_offset + 2], frame[transport_offset + 3]]);

    Some(ParsedTransport {
        protocol,
        src_ip,
        dst_ip,
        src_port,
        dst_port,
        total_len: bounded_len as u64,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    // --- instant_ago: sin underflow con uptime corto (#310) ---

    #[test]
    fn instant_ago_never_panics_on_max_offset() {
        // Duration::MAX desborda cualquier época: la resta directa entra
        // en panic ("overflow when subtracting duration from instant");
        // checked_sub cae al instante actual (#310).
        let got = instant_ago(Duration::from_secs(u64::MAX));
        assert!(got.elapsed() < Duration::from_secs(60));
    }

    #[test]
    fn instant_ago_small_offset_is_in_the_past() {
        let before = Instant::now();
        let got = instant_ago(Duration::from_secs(1));
        assert!(got <= before);
    }

    // --- eBPF object path validation (#153) ---

    fn ebpf_test_dir(tag: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("clock")
            .as_nanos();
        let dir =
            std::env::temp_dir().join(format!("omnimon-ebpf-{tag}-{}-{nanos}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("mkdir");
        dir
    }

    #[test]
    fn ebpf_object_path_accepts_existing_object_under_allowed_dir() {
        let dir = ebpf_test_dir("ok");
        let obj = dir.join("prog.bpf.o");
        std::fs::write(&obj, b"obj").expect("write");
        let resolved =
            validate_ebpf_object_path(obj.to_str().unwrap(), &dir).expect("valid object path");
        assert_eq!(resolved, obj.canonicalize().unwrap());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn ebpf_object_path_rejects_outside_allowed_dir_and_traversal() {
        let allowed = ebpf_test_dir("allowed");
        let outside = ebpf_test_dir("outside");
        let obj = outside.join("prog.bpf.o");
        std::fs::write(&obj, b"obj").expect("write");
        let err = validate_ebpf_object_path(obj.to_str().unwrap(), &allowed)
            .expect_err("outside allowed dir must be rejected");
        assert!(err.contains("outside"), "unexpected error: {err}");

        // The intermediate directory must exist, otherwise canonicalization
        // fails with "does not exist" and the containment check never runs.
        std::fs::create_dir_all(allowed.join("sub")).expect("mkdir sub");
        let traversal = allowed
            .join("sub")
            .join("..")
            .join("..")
            .join(outside.file_name().unwrap())
            .join("prog.bpf.o");
        let err = validate_ebpf_object_path(traversal.to_str().unwrap(), &allowed)
            .expect_err("traversal escaping the allowed dir must be rejected");
        assert!(err.contains("outside"), "unexpected error: {err}");
        let _ = std::fs::remove_dir_all(&allowed);
        let _ = std::fs::remove_dir_all(&outside);
    }

    #[test]
    fn ebpf_object_path_rejects_wrong_extension_and_missing_file() {
        let dir = ebpf_test_dir("ext");
        let wrong = dir.join("prog.o");
        std::fs::write(&wrong, b"obj").expect("write");
        let err = validate_ebpf_object_path(wrong.to_str().unwrap(), &dir)
            .expect_err("wrong extension must be rejected");
        assert!(err.contains(".bpf.o"), "unexpected error: {err}");

        let missing = dir.join("nope.bpf.o");
        let err = validate_ebpf_object_path(missing.to_str().unwrap(), &dir)
            .expect_err("missing object must be rejected");
        assert!(
            !err.contains("nope.bpf.o"),
            "error must not echo the path: {err}"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    // --- per-interface delta aggregation (#314) ---

    #[test]
    fn sum_interface_deltas_ignores_new_interface_without_spike() {
        // sysinfo reports received()==0 for an interface on its first
        // refresh_list sighting (old == current), regardless of its
        // lifetime counters: summing per-interface deltas cannot spike
        // the way subtracting global totals did.
        let (rx, tx) = sum_interface_deltas([(120, 40), (0, 0), (7, 3)].into_iter());
        assert_eq!((rx, tx), (127, 43));
    }

    #[test]
    fn sum_interface_deltas_preserves_remaining_interfaces_after_removal() {
        // Middle interface disconnected and dropped from the list; the
        // remaining interfaces keep their exact deltas.
        let (rx, tx) = sum_interface_deltas([(120, 40), (7, 3)].into_iter());
        assert_eq!((rx, tx), (127, 43));
    }

    #[test]
    fn sum_interface_deltas_saturates_instead_of_wrapping() {
        let (rx, tx) = sum_interface_deltas([(u64::MAX, 1), (1, 1)].into_iter());
        assert_eq!((rx, tx), (u64::MAX, 2));
    }

    #[test]
    fn backend_labels_are_stable() {
        assert_eq!(NetworkCaptureBackend::Ebpf.as_str(), "eBPF");
        assert_eq!(
            NetworkCaptureBackend::PacketFilter.as_str(),
            "Packet Filter (libpcap)"
        );
    }

    /// #201: when the Linux eBPF collector cannot be constructed (no BPF
    /// object is bundled, or capabilities are missing), the choice must not
    /// claim the eBPF backend: the sample reports `Unsupported` behind the
    /// fallback collector instead of an "eBPF" label over empty DPI data.
    #[cfg(all(target_os = "linux", feature = "network-capture"))]
    #[test]
    fn failed_ebpf_construction_reports_unsupported_backend() {
        // SAFETY of the env mutation: this test runs under `--test-threads=1`
        // in CI (see omnimon-ci.yml), and no other test reads
        // OMNIMON_EBPF_OBJECT; the default path is restored afterwards.
        let previous = std::env::var("OMNIMON_EBPF_OBJECT").ok();
        std::env::set_var(
            "OMNIMON_EBPF_OBJECT",
            "/definitely-not-an-allowed-dir/missing.bpf.o",
        );
        let choice = make_collector();
        match previous {
            Some(value) => std::env::set_var("OMNIMON_EBPF_OBJECT", value),
            None => std::env::remove_var("OMNIMON_EBPF_OBJECT"),
        }
        assert_eq!(choice.backend, NetworkCaptureBackend::Unsupported);
        assert!(!choice.privileged_path_available);
        assert!(!choice.collector.is_active());
    }

    #[test]
    fn parse_ipv4_tcp_packet() {
        let mut frame = vec![0u8; 54];
        frame[12] = 0x08;
        frame[13] = 0x00;
        frame[14] = 0x45;
        frame[16] = 0;
        frame[17] = 40;
        frame[23] = 6;
        frame[26..30].copy_from_slice(&[10, 0, 0, 1]);
        frame[30..34].copy_from_slice(&[8, 8, 8, 8]);
        frame[34..36].copy_from_slice(&443u16.to_be_bytes());
        frame[36..38].copy_from_slice(&50500u16.to_be_bytes());

        let parsed = parse_ipv4_transport(&frame).expect("parsed ipv4 tcp frame");
        assert_eq!(parsed.protocol, TransportProtocol::Tcp);
        assert_eq!(parsed.src_ip, "10.0.0.1");
        assert_eq!(parsed.dst_ip, "8.8.8.8");
        assert_eq!(parsed.src_port, 443);
    }

    #[test]
    fn collector_window_merge_truncates_recent_connections_and_accumulates_rates() {
        let mut base = CollectorWindow::default();
        base.process_traffic.insert(
            42,
            ProcessTrafficAcc {
                rx_bytes: 10,
                tx_bytes: 5,
                tcp_packets: 1,
                udp_packets: 0,
            },
        );
        base.recent_connections = (0..MAX_CONNECTION_EVENTS)
            .map(|idx| ProcessConnectionEvent {
                pid: idx as u32,
                protocol: TransportProtocol::Tcp,
                direction: TrafficDirection::Outbound,
                src_ip: "10.0.0.1".to_string(),
                dst_ip: format!("8.8.8.{}", idx % 255),
                src_port: 40_000,
                dst_port: 443,
                bytes: 32,
            })
            .collect();

        let mut incoming = CollectorWindow::default();
        incoming.process_traffic.insert(
            42,
            ProcessTrafficAcc {
                rx_bytes: 15,
                tx_bytes: 20,
                tcp_packets: 2,
                udp_packets: 1,
            },
        );
        incoming.recent_connections = (0..4)
            .map(|idx| ProcessConnectionEvent {
                pid: 500 + idx as u32,
                protocol: TransportProtocol::Udp,
                direction: TrafficDirection::Inbound,
                src_ip: "1.1.1.1".to_string(),
                dst_ip: "10.0.0.5".to_string(),
                src_port: 53,
                dst_port: 53_000 + idx as u16,
                bytes: 64,
            })
            .collect();

        base.merge_from(incoming);

        let merged = base.process_traffic.get(&42).expect("merged traffic");
        assert_eq!(merged.rx_bytes, 25);
        assert_eq!(merged.tx_bytes, 25);
        assert_eq!(merged.tcp_packets, 3);
        assert_eq!(merged.udp_packets, 1);
        assert_eq!(base.recent_connections.len(), MAX_CONNECTION_EVENTS);
        assert_eq!(base.recent_connections.last().expect("latest").pid, 503);
    }

    #[test]
    fn collector_window_into_rates_sorts_and_scales_processes() {
        let mut window = CollectorWindow::default();
        window.process_traffic.insert(
            10,
            ProcessTrafficAcc {
                rx_bytes: 50,
                tx_bytes: 0,
                tcp_packets: 1,
                udp_packets: 0,
            },
        );
        window.process_traffic.insert(
            20,
            ProcessTrafficAcc {
                rx_bytes: 150,
                tx_bytes: 50,
                tcp_packets: 2,
                udp_packets: 1,
            },
        );

        let (rates, recent) = window.into_rates(250);

        assert!(recent.is_empty());
        assert_eq!(rates.len(), 2);
        assert_eq!(rates[0].pid, 20);
        assert_eq!(rates[0].rx_bytes_per_sec, 600);
        assert_eq!(rates[0].tx_bytes_per_sec, 200);
        assert_eq!(rates[1].pid, 10);
        assert_eq!(rates[1].rx_bytes_per_sec, 200);
    }

    #[test]
    fn parse_ipv4_udp_packet_without_ethernet_header() {
        let mut frame = vec![0u8; 28];
        frame[0] = 0x45;
        frame[2] = 0;
        frame[3] = 28;
        frame[9] = 17;
        frame[12..16].copy_from_slice(&[192, 168, 1, 10]);
        frame[16..20].copy_from_slice(&[8, 8, 4, 4]);
        frame[20..22].copy_from_slice(&53_500u16.to_be_bytes());
        frame[22..24].copy_from_slice(&53u16.to_be_bytes());

        let parsed = parse_ipv4_transport_inner(&frame, 0).expect("parsed ipv4 udp frame");
        assert_eq!(parsed.protocol, TransportProtocol::Udp);
        assert_eq!(parsed.src_ip, "192.168.1.10");
        assert_eq!(parsed.dst_ip, "8.8.4.4");
        assert_eq!(parsed.src_port, 53_500);
        assert_eq!(parsed.dst_port, 53);
    }

    #[test]
    fn engine_produces_sample() {
        let mut engine = NetworkTelemetryEngine::new();
        std::thread::sleep(Duration::from_millis(300));
        let sample = engine.sample();
        assert!(sample.observed_interval_ms >= 1);
        assert!(!sample.backend_label.is_empty());
    }

    /// Validates that the dead-PID eviction logic correctly removes stale
    /// entries from prev_tcp / prev_udp HashMaps.  This mirrors the retain
    /// calls inside LinuxEbpfCollector::capture_window without requiring
    /// real eBPF infrastructure.
    #[test]
    fn dead_pid_cleanup_retains_only_seen_pids() {
        use std::collections::{HashMap, HashSet};

        let mut prev_tcp: HashMap<u32, u64> = HashMap::new();
        let mut prev_udp: HashMap<u32, u64> = HashMap::new();

        // Simulate accumulated state from several sample cycles
        prev_tcp.insert(100, 5000);
        prev_tcp.insert(200, 3000);
        prev_tcp.insert(300, 1000); // PID 300 will be "dead"
        prev_udp.insert(100, 2000);
        prev_udp.insert(400, 800); // PID 400 will be "dead"

        // Current cycle only sees PIDs 100 and 200 in TCP, and 100 in UDP
        let seen_tcp: HashSet<u32> = [100, 200].into_iter().collect();
        let seen_udp: HashSet<u32> = [100].into_iter().collect();

        prev_tcp.retain(|pid, _| seen_tcp.contains(pid));
        prev_udp.retain(|pid, _| seen_udp.contains(pid));

        // Dead PIDs must be gone
        assert!(
            !prev_tcp.contains_key(&300),
            "dead TCP PID 300 should be evicted"
        );
        assert!(
            !prev_udp.contains_key(&400),
            "dead UDP PID 400 should be evicted"
        );

        // Live PIDs must remain with their values intact
        assert_eq!(prev_tcp.len(), 2);
        assert_eq!(prev_tcp[&100], 5000);
        assert_eq!(prev_tcp[&200], 3000);
        assert_eq!(prev_udp.len(), 1);
        assert_eq!(prev_udp[&100], 2000);
    }

    #[test]
    fn parse_ipv4_rejects_invalid_ihl_and_bounds_total_len() {
        // IHL=0 with proto=6 and bytes looking like dst_port=443 at ip_offset+2..4 must be rejected.
        let mut bad_ihl = vec![0u8; 40];
        bad_ihl[12] = 0x08;
        bad_ihl[13] = 0x00;
        bad_ihl[14] = 0x40; // version=4, IHL=0
        bad_ihl[16..18].copy_from_slice(&443u16.to_be_bytes());
        bad_ihl[23] = 6;
        assert!(parse_ipv4_transport(&bad_ihl).is_none());

        // Declared total_len=65535 on a 38-byte frame (24 IP+TCP bytes) must be clamped.
        let mut oversized = vec![0u8; 38];
        oversized[12] = 0x08;
        oversized[13] = 0x00;
        oversized[14] = 0x45;
        oversized[16..18].copy_from_slice(&u16::MAX.to_be_bytes());
        oversized[23] = 6;
        oversized[26..30].copy_from_slice(&[10, 0, 0, 2]);
        oversized[30..34].copy_from_slice(&[8, 8, 8, 8]);
        oversized[34..36].copy_from_slice(&50000u16.to_be_bytes());
        oversized[36..38].copy_from_slice(&443u16.to_be_bytes());
        let parsed = parse_ipv4_transport(&oversized).expect("clamped frame parses");
        assert_eq!(parsed.total_len, 24);
    }

    #[test]
    fn socket_attribution_prevents_remote_port_spoofing_and_multi_ip_collisions() {
        let mut table = SocketAttributionTable::default();
        let local_dns: IpAddr = "10.0.0.5".parse().unwrap();
        let other_local: IpAddr = "127.0.0.1".parse().unwrap();
        let remote_dns: IpAddr = "8.8.8.8".parse().unwrap();

        // Local listener on port 53 (PID 111) and two distinct local IPs on port 8080.
        table.insert_socket(TransportProtocol::Udp, None, 53, None, 111);
        table.insert_socket(TransportProtocol::Tcp, Some(local_dns), 8080, None, 222);
        table.insert_socket(TransportProtocol::Tcp, Some(other_local), 8080, None, 333);

        // Remote packet with src_port=53 from 8.8.8.8 must NOT credit local listener PID 111.
        assert!(table
            .attribute_packet(TransportProtocol::Udp, remote_dns, 53, local_dns, 55555)
            .is_none());

        // Distinct local IPs on same port 8080 resolve to their own PIDs.
        let out_a = table
            .attribute_packet(TransportProtocol::Tcp, local_dns, 8080, remote_dns, 40000)
            .expect("local_dns attribution");
        assert_eq!(out_a, (222, TrafficDirection::Outbound));

        let out_b = table
            .attribute_packet(TransportProtocol::Tcp, other_local, 8080, remote_dns, 40001)
            .expect("other_local attribution");
        assert_eq!(out_b, (333, TrafficDirection::Outbound));
    }

    #[test]
    fn windivert_address_layout_matches_v2_abi() {
        assert!(std::mem::size_of::<WinDivertAddress>() >= 80);
        assert_eq!(std::mem::align_of::<WinDivertAddress>(), 8);
        assert_eq!(std::mem::offset_of!(WinDivertAddress, reserved3), 16);
    }

    #[test]
    fn capture_backoff_and_pcap_drop_accounting() {
        assert_eq!(next_capture_sleep_ms(0), CAPTURE_BACKOFF_MIN_MS);
        assert_eq!(next_capture_sleep_ms(1), 30);
        assert_eq!(next_capture_sleep_ms(4), 240);
        assert_eq!(next_capture_sleep_ms(20), CAPTURE_BACKOFF_MAX_MS);
        assert_eq!(pcap_stat_total_drops(12, 3), 15);
        assert_eq!(
            pcap_stat_total_drops(u32::MAX, u32::MAX),
            2 * u64::from(u32::MAX)
        );

        let mut base = CollectorWindow::default();
        base.merge_from(CollectorWindow {
            pcap_packets_dropped: 42,
            ..Default::default()
        });
        assert_eq!(base.pcap_packets_dropped, 42);
    }
}
