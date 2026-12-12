import { listen } from "@tauri-apps/api/event";
import { t } from "../lib/i18n";

export interface NetworkConnection {
  process_id: number;
  process_name: string;
  protocol: string;
  local_address: string;
  local_port: number;
  remote_address: string;
  remote_port: number;
  remote_hostname: string;
  state: string;
  bytes_up: number;
  bytes_down: number;
  bytes_per_sec_up: number;
  bytes_per_sec_down: number;
}

export interface NetworkSnapshot {
  timestamp: number;
  total_bytes_per_sec_up: number;
  total_bytes_per_sec_down: number;
  active_connections: number;
  processes_with_network: number;
  connections: NetworkConnection[];
}

export interface NetworkFilter {
  protocol: string;
  process: string;
  host: string;
  hideLocalhost: boolean;
  onlyEstablished: boolean;
  minSpeed: number;
}

export function defaultFilter(): NetworkFilter {
  return {
    protocol: "",
    process: "",
    host: "",
    hideLocalhost: false,
    onlyEstablished: false,
    minSpeed: 0,
  };
}

interface NetworkState {
  snapshot: NetworkSnapshot | null;
  history: NetworkSnapshot[];
  filter: NetworkFilter;
  isCapturing: boolean;
  error: string | null;
}

let state = $state<NetworkState>({
  snapshot: null,
  history: [],
  filter: defaultFilter(),
  isCapturing: true,
  error: null,
});

export interface RawRustNetworkConnection {
  pid?: number;
  process_id?: number;
  process_name?: string;
  protocol?: string;
  local_addr?: string;
  local_address?: string;
  local_port?: number;
  remote_addr?: string;
  remote_address?: string;
  remote_port?: number;
  remote_hostname?: string | null;
  state?: string;
  bytes_sent?: number;
  bytes_up?: number;
  bytes_received?: number;
  bytes_down?: number;
  bytes_per_sec_up?: number;
  bytes_per_sec_down?: number;
}

export interface RawRustNetworkSnapshot {
  timestamp?: number;
  total_bytes_per_sec_up?: number;
  total_bytes_per_sec_down?: number;
  active_connections?: number;
  processes_with_network?: number;
  per_process_summary?: unknown[];
  connections?: RawRustNetworkConnection[];
}

function normalizeConnectionState(rawState: unknown): string {
  if (typeof rawState !== "string") return "UNKNOWN";
  const upper = rawState.trim().toUpperCase().replace(/[\s-]+/g, "_");
  if (upper === "ESTABLISHED") return "ESTABLISHED";
  if (upper === "LISTEN" || upper === "LISTENING") return "LISTEN";
  if (upper === "TIMEWAIT" || upper === "TIME_WAIT") return "TIME_WAIT";
  if (upper === "CLOSEWAIT" || upper === "CLOSE_WAIT") return "CLOSE_WAIT";
  if (upper === "SYNSENT" || upper === "SYN_SENT") return "SYN_SENT";
  if (upper === "SYNRECEIVED" || upper === "SYN_RECEIVED" || upper === "SYN_RECV") {
    return "SYN_RECEIVED";
  }
  if (upper === "CLOSED") return "CLOSED";
  return upper || "UNKNOWN";
}

function finiteNonNeg(value: unknown): number {
  return typeof value === "number" && Number.isFinite(value) && value >= 0 ? value : 0;
}

export function normalizeNetworkConnection(raw: RawRustNetworkConnection): NetworkConnection {
  return {
    process_id: typeof raw.process_id === "number" ? raw.process_id : finiteNonNeg(raw.pid),
    process_name: typeof raw.process_name === "string" ? raw.process_name : "",
    protocol: typeof raw.protocol === "string" ? raw.protocol.toUpperCase() : "TCP",
    local_address:
      typeof raw.local_address === "string"
        ? raw.local_address
        : typeof raw.local_addr === "string"
          ? raw.local_addr
          : "",
    local_port: finiteNonNeg(raw.local_port),
    remote_address:
      typeof raw.remote_address === "string"
        ? raw.remote_address
        : typeof raw.remote_addr === "string"
          ? raw.remote_addr
          : "",
    remote_port: finiteNonNeg(raw.remote_port),
    remote_hostname: typeof raw.remote_hostname === "string" ? raw.remote_hostname : "",
    state: normalizeConnectionState(raw.state),
    bytes_up: typeof raw.bytes_up === "number" ? finiteNonNeg(raw.bytes_up) : finiteNonNeg(raw.bytes_sent),
    bytes_down:
      typeof raw.bytes_down === "number"
        ? finiteNonNeg(raw.bytes_down)
        : finiteNonNeg(raw.bytes_received),
    bytes_per_sec_up: finiteNonNeg(raw.bytes_per_sec_up),
    bytes_per_sec_down: finiteNonNeg(raw.bytes_per_sec_down),
  };
}

export function normalizeNetworkSnapshot(payload: unknown): NetworkSnapshot | null {
  if (!payload || typeof payload !== "object") return null;
  const raw = payload as RawRustNetworkSnapshot;
  if (!Array.isArray(raw.connections)) return null;
  const connections = raw.connections
    .filter((item): item is RawRustNetworkConnection => Boolean(item && typeof item === "object"))
    .map(normalizeNetworkConnection);

  const uniquePids = new Set(connections.map((conn) => conn.process_id));
  const processesWithNetwork =
    typeof raw.processes_with_network === "number" && Number.isFinite(raw.processes_with_network)
      ? raw.processes_with_network
      : Array.isArray(raw.per_process_summary)
        ? raw.per_process_summary.length
        : uniquePids.size;

  const activeConnections =
    typeof raw.active_connections === "number" && Number.isFinite(raw.active_connections)
      ? raw.active_connections
      : connections.filter((conn) => conn.state === "ESTABLISHED").length;

  return {
    timestamp: finiteNonNeg(raw.timestamp),
    total_bytes_per_sec_up: finiteNonNeg(raw.total_bytes_per_sec_up),
    total_bytes_per_sec_down: finiteNonNeg(raw.total_bytes_per_sec_down),
    active_connections: activeConnections,
    processes_with_network: processesWithNetwork,
    connections,
  };
}

function isLocalhost(ip: string): boolean {
  return ip === "127.0.0.1" || ip === "::1" || ip === "localhost";
}

function applyFilter(conn: NetworkConnection): boolean {
  if (state.filter.protocol && conn.protocol.toUpperCase() !== state.filter.protocol.toUpperCase()) {
    return false;
  }
  const procName = (conn.process_name ?? "").toLowerCase();
  if (state.filter.process && !procName.includes(state.filter.process.toLowerCase())) {
    return false;
  }
  const hostFilter = state.filter.host.toLowerCase();
  const hostname = (conn.remote_hostname ?? "").toLowerCase();
  const remoteAddr = (conn.remote_address ?? "").toLowerCase();
  if (state.filter.host && !hostname.includes(hostFilter) && !remoteAddr.includes(hostFilter)) {
    return false;
  }
  if (state.filter.hideLocalhost && isLocalhost(conn.remote_address)) return false;
  if (state.filter.onlyEstablished && conn.state !== "ESTABLISHED") return false;
  if (
    state.filter.minSpeed > 0 &&
    Math.max(conn.bytes_per_sec_up, conn.bytes_per_sec_down) < state.filter.minSpeed * 1024
  ) {
    return false;
  }
  return true;
}

export function getNetworkState() {
  return state;
}

export function getFilteredConnections(): NetworkConnection[] {
  return state.snapshot?.connections.filter(applyFilter) ?? [];
}

export function getPerProcessSummary(): Array<{
  name: string;
  connectionsCount: number;
  totalUp: number;
  totalDown: number;
  topDest: string;
}> {
  const connections = getFilteredConnections();
  const map = new Map<string, {
    name: string;
    connectionsCount: number;
    totalUp: number;
    totalDown: number;
    topDest: string;
  }>();

  for (const conn of connections) {
    const pName = conn.process_name || t("networkConnections.unknownProcess");
    let entry = map.get(pName);
    if (!entry) {
      entry = { name: pName, connectionsCount: 0, totalUp: 0, totalDown: 0, topDest: conn.remote_hostname || conn.remote_address };
      map.set(pName, entry);
    }
    entry.connectionsCount++;
    entry.totalUp += conn.bytes_per_sec_up;
    entry.totalDown += conn.bytes_per_sec_down;
  }

  return Array.from(map.values()).sort((a, b) => (b.totalUp + b.totalDown) - (a.totalUp + a.totalDown));
}

export function getTotalUp(): number {
  return state.snapshot?.total_bytes_per_sec_up ?? 0;
}

export function getTotalDown(): number {
  return state.snapshot?.total_bytes_per_sec_down ?? 0;
}

export async function initNetworkListener() {
  const unlisten = await listen<unknown>("network-update", (event: { payload: unknown }) => {
    const normalized = normalizeNetworkSnapshot(event.payload);
    if (!normalized) {
      state.error = "Invalid network-update payload";
      return;
    }
    state.error = null;
    state.snapshot = normalized;
    state.history = [...state.history.slice(-59), normalized];
  });
  return unlisten;
}
