/**
 * Security store: manages process threat labels, CVE matches,
 * and network connections.
 *
 * Currently provides a client-side heuristic engine since the
 * backend IPC commands for security/network are not yet exposed.
 * When they are, replace the heuristic functions with real IPC calls.
 */

import { writable, derived, get } from "svelte/store";
import type {
  ProcessEntry,
  ProcessSecurityInfo,
  ProcessThreatLabel,
  CveMatch,
  NetworkConnection,
  MitreTechnique,
  BehaviorIndicator,
  NetworkData,
} from "../lib/types";
import { ipcGetNetworkData } from "../lib/ipc";
import { processes } from "./processes";

const MAX_NETWORK_CONNECTIONS = 200;
let lastNetworkFingerprint = "";

export interface NetworkTelemetryStatus {
  captureBackend: string;
  /** Backend the watcher reported, kept when browser tabs replace the list. */
  nativeBackend: string;
  dpiActive: boolean;
  privilegedPathAvailable: boolean;
  usingFallback: boolean;
  lastUpdated: number | null;
  totalRxBytesPerSec: number;
  totalTxBytesPerSec: number;
}

// --- Stores ---

/** Map of PID -> security info (threats + CVEs). Updated each poll cycle. */
export const securityMap = writable<Map<number, ProcessSecurityInfo>>(new Map());

/** Active network connections per process. */
export const networkConnections = writable<NetworkConnection[]>([]);

/** Current metadata about the network telemetry source feeding the UI. */
export const networkTelemetryStatus = writable<NetworkTelemetryStatus>({
  captureBackend: "unavailable",
  nativeBackend: "unavailable",
  dpiActive: false,
  privilegedPathAvailable: false,
  usingFallback: false,
  lastUpdated: null,
  totalRxBytesPerSec: 0,
  totalTxBytesPerSec: 0,
});

// --- Derived ---

/** PIDs that have at least one threat or CVE. */
export const flaggedPids = derived(securityMap, ($map) => {
  const set = new Set<number>();
  for (const [pid, info] of $map) {
    if (info.threats.length > 0 || info.cves.length > 0) {
      set.add(pid);
    }
  }
  return set;
});

/** Total count of unique security findings. */
export const totalFindings = derived(securityMap, ($map) => {
  let count = 0;
  for (const info of $map.values()) {
    count += info.threats.length + info.cves.length;
  }
  return count;
});

// --- Heuristic engine ---
// These heuristics run client-side and detect suspicious patterns
// from process metadata. They will be replaced by real backend
// security analysis once IPC commands are exposed.

/** Known suspicious process name patterns mapped to MITRE techniques. */
const SUSPICIOUS_PATTERNS: Array<{
  pattern: RegExp;
  indicator: BehaviorIndicator;
  techniques: MitreTechnique[];
  minConfidence: number;
}> = [
  {
    pattern: /^(nc|ncat|netcat|socat)$/i,
    indicator: "RemoteThreadInjection",
    techniques: [{
      technique_id: "T1059.004",
      tactic: "Execution",
      name: "Unix Shell",
    }],
    minConfidence: 0.7,
  },
  {
    pattern: /^(mimikatz|lazagne|rubeus|sharphound)$/i,
    indicator: "SuspiciousMemoryRead",
    techniques: [{
      technique_id: "T1003",
      tactic: "Credential Access",
      name: "OS Credential Dumping",
    }],
    minConfidence: 0.9,
  },
  {
    pattern: /^(rundll32|regsvr32|mshta|cscript|wscript)$/i,
    indicator: "DllInjection",
    techniques: [{
      technique_id: "T1218",
      tactic: "Defense Evasion",
      name: "System Binary Proxy Execution",
    }],
    minConfidence: 0.7,
  },
  {
    pattern: /^(powershell|pwsh)$/i,
    indicator: "UnsignedModuleLoad",
    techniques: [{
      technique_id: "T1059.001",
      tactic: "Execution",
      name: "PowerShell",
    }],
    minConfidence: 0.5,
  },
];

/** Known CVE-affected products/versions. Static snapshot. */
const KNOWN_CVES: Array<{
  processPattern: RegExp;
  product: string;
  cve_id: string;
  severity: string;
  summary: string;
}> = [
  {
    processPattern: /^(log4j|java)$/i,
    product: "Apache Log4j",
    cve_id: "CVE-2021-44228",
    severity: "critical",
    summary: "Remote code execution via JNDI lookup in log messages (Log4Shell)",
  },
  {
    processPattern: /^(openssl)$/i,
    product: "OpenSSL",
    cve_id: "CVE-2024-5535",
    severity: "high",
    summary: "Buffer overread in SSL_select_next_proto",
  },
  {
    processPattern: /^(httpd|apache2)$/i,
    product: "Apache HTTP Server",
    cve_id: "CVE-2024-38476",
    severity: "high",
    summary: "Server-Side Request Forgery via backend applications",
  },
];

function analyzeProcessSecurity(proc: ProcessEntry): ProcessSecurityInfo {
  const threats: ProcessThreatLabel[] = [];
  const cves: CveMatch[] = [];

  // Check suspicious patterns
  for (const rule of SUSPICIOUS_PATTERNS) {
    if (rule.pattern.test(proc.name) || rule.pattern.test(proc.exec_name)) {
      threats.push({
        pid: proc.pid,
        process_name: proc.name,
        indicator: rule.indicator,
        mitre_techniques: rule.techniques,
        confidence: rule.minConfidence,
      });
    }
  }

  // Check known CVEs
  for (const cve of KNOWN_CVES) {
    if (cve.processPattern.test(proc.name) || cve.processPattern.test(proc.exec_name)) {
      cves.push({
        pid: proc.pid,
        process_name: proc.name,
        product: cve.product,
        detected_version: "unknown",
        cve_id: cve.cve_id,
        severity: cve.severity,
        summary: cve.summary,
      });
    }
  }

  return { pid: proc.pid, threats, cves };
}

/** Fingerprint of the last security analysis result to skip redundant store updates. */
let lastSecurityFingerprint = "";

/** Run security analysis on all processes. Call on each poll cycle. */
export function refreshSecurityAnalysis(procs: ProcessEntry[]): void {
  const map = new Map<number, ProcessSecurityInfo>();
  const fingerprintParts: string[] = [];

  for (const proc of procs) {
    const info = analyzeProcessSecurity(proc);
    if (info.threats.length > 0 || info.cves.length > 0) {
      map.set(proc.pid, info);
      fingerprintParts.push(`${proc.pid}:${info.threats.length}:${info.cves.length}`);
    }
  }

  // Only update the store if results actually changed
  const fingerprint = fingerprintParts.join(",");
  if (fingerprint === lastSecurityFingerprint) return;
  lastSecurityFingerprint = fingerprint;
  securityMap.set(map);
}

// --- Network connection data ---
// Fetches real network telemetry from the Rust backend.
// Falls back to browser-tab-derived connections when the backend
// returns no data (e.g. network-capture feature not compiled).

export async function refreshNetworkConnections(
  procs: ProcessEntry[],
  tabs: { url: string; browser: string }[],
): Promise<void> {
  const conns: NetworkConnection[] = [];
  const aggregate = new Map<string, NetworkConnection>();
  let usedFallback = false;
  let captureBackend = "unavailable";
  let nativeBackend = "unavailable";
  let dpiActive = false;
  let privilegedPathAvailable = false;
  let totalRxBytesPerSec = 0;
  let totalTxBytesPerSec = 0;

  function pushConnection(conn: NetworkConnection) {
    const key = [
      conn.pid,
      conn.process_name,
      conn.remote_addr,
      conn.remote_port,
      conn.protocol,
      conn.direction,
      conn.state,
    ].join("|");
    const existing = aggregate.get(key);
    if (existing) {
      existing.bytes_sent += conn.bytes_sent;
      existing.bytes_recv += conn.bytes_recv;
      return;
    }
    aggregate.set(key, { ...conn });
  }

  // 1) Try real backend data
  try {
    const data: NetworkData = await ipcGetNetworkData();
    captureBackend = data.capture_backend;
    nativeBackend = data.capture_backend;
    dpiActive = data.dpi_active;
    privilegedPathAvailable = data.privileged_path_available;
    totalRxBytesPerSec = data.net_rx_bytes_per_sec;
    totalTxBytesPerSec = data.net_tx_bytes_per_sec;

    for (const conn of data.recent_connections.slice(0, MAX_NETWORK_CONNECTIONS)) {
      pushConnection({
        pid: conn.pid,
        process_name: procs.find((p) => p.pid === conn.pid)?.name ?? `pid:${conn.pid}`,
        remote_addr: conn.dst_ip,
        remote_port: conn.dst_port,
        protocol: conn.protocol === "Tcp" ? "tcp" : "udp",
        direction: conn.direction === "Outbound" ? "outbound" : "inbound",
        bytes_sent: conn.direction === "Outbound" ? conn.bytes : 0,
        bytes_recv: conn.direction === "Inbound" ? conn.bytes : 0,
        state: "OBSERVED",
      });
    }
  } catch (err) {
    console.warn("[Network] Backend unavailable, falling back to browser tabs. Error:", err);
    // Backend unavailable — fall through to browser-tab fallback
  }

  // 2) Fallback: derive connections from browser tabs when backend returned nothing
  if (aggregate.size === 0) {
    usedFallback = true;
    captureBackend = "browser-tabs-fallback";
    for (const tab of tabs) {
      try {
        const url = new URL(tab.url);
        const browserProc = procs.find(
          (p) => p.group === "Browser" && p.name.toLowerCase().includes(tab.browser.toLowerCase()),
        );
        pushConnection({
          pid: browserProc?.pid ?? 0,
          process_name: tab.browser,
          remote_addr: url.hostname,
          remote_port: url.port ? parseInt(url.port) : (url.protocol === "https:" ? 443 : 80),
          protocol: "tcp",
          direction: "outbound",
          bytes_sent: 0,
          bytes_recv: 0,
          state: "FALLBACK",
        });
      } catch {
        // Invalid URL, skip
      }
    }
  }

  conns.push(
    ...[...aggregate.values()]
      .sort((a, b) => (b.bytes_sent + b.bytes_recv) - (a.bytes_sent + a.bytes_recv))
      .slice(0, MAX_NETWORK_CONNECTIONS),
  );

  // Only update stores if the connection set actually changed
  const connFingerprint = conns.map(c => `${c.pid}:${c.process_name}:${c.remote_addr}:${c.remote_port}:${c.bytes_recv}:${c.bytes_sent}`).join(";");
  if (connFingerprint !== lastNetworkFingerprint) {
    lastNetworkFingerprint = connFingerprint;
    networkConnections.set(conns);
  }

  // Only update telemetry if values changed meaningfully
  const prev = get(networkTelemetryStatus);
  if (
    prev.captureBackend !== captureBackend ||
    prev.nativeBackend !== nativeBackend ||
    prev.dpiActive !== dpiActive ||
    prev.privilegedPathAvailable !== privilegedPathAvailable ||
    prev.usingFallback !== usedFallback ||
    Math.abs(prev.totalRxBytesPerSec - totalRxBytesPerSec) > 100 ||
    Math.abs(prev.totalTxBytesPerSec - totalTxBytesPerSec) > 100
  ) {
    networkTelemetryStatus.set({
      captureBackend,
      nativeBackend,
      dpiActive,
      privilegedPathAvailable,
      usingFallback: usedFallback,
      lastUpdated: Date.now(),
      totalRxBytesPerSec,
      totalTxBytesPerSec,
    });
  }
}

/** Get security info for a specific PID. */
export function getSecurityForPid(pid: number): ProcessSecurityInfo | undefined {
  return get(securityMap).get(pid);
}

/** Severity rank for sorting. */
export function severityRank(severity: string | null): number {
  switch (severity) {
    case "critical": return 4;
    case "high": return 3;
    case "medium": return 2;
    case "low": return 1;
    default: return 0;
  }
}

/** Severity CSS color variable name. */
export function severityColor(severity: string | null): string {
  switch (severity) {
    case "critical": return "var(--danger)";
    case "high": return "var(--danger)";
    case "medium": return "var(--yellow)";
    case "low": return "var(--fg-dim)";
    default: return "var(--fg-dim)";
  }
}

export function _resetSecurity(): void {
  lastSecurityFingerprint = "";
  lastNetworkFingerprint = "";
  securityMap.set(new Map());
  networkConnections.set([]);
  networkTelemetryStatus.set({
    captureBackend: "unavailable",
    nativeBackend: "unavailable",
    dpiActive: false,
    privilegedPathAvailable: false,
    usingFallback: false,
    lastUpdated: null,
    totalRxBytesPerSec: 0,
    totalTxBytesPerSec: 0,
  });
}
