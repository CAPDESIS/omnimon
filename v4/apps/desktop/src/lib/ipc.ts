import { invoke } from "@tauri-apps/api/core";
import { MAX_KILL_TARGETS } from "./constants";
import type {
  ProcessEntry,
  SystemStats,
  Metrics,
  BrowserTab,
  BrowserName,
  ProcessSuggestion,
  KillProcessesResult,
  ChatResponse,
  NetworkData,
  NetworkAlertRule,
  PluginDescriptor,
  PluginMetric,
  ToolResult,
  AutomationRule,
  ZombieCandidate,
  ZombieKillerConfig,
  CloudSyncResult,
} from "./types";

async function loggedInvoke<T>(cmd: string, args?: Record<string, unknown>): Promise<T> {
  try {
    const result = args ? await invoke<T>(cmd, args) : await invoke<T>(cmd);
    return result;
  } catch (error) {
    console.error(`[IPC ERROR] <- ${cmd}`, error);
    throw error;
  }
}

// Firefox is deliberately absent (#136): it has no CDP/AppleScript tab
// control, so offering it made every tab command fail. Process detection
// (detectBrowser) still reports Firefox for connection display.
const VALID_BROWSERS = new Set<string>(["Chrome", "Safari", "Brave", "Edge", "Arc"]);

/** Error thrown when a Tauri IPC response fails runtime type validation. */
export class IPCValidationError extends Error {
  constructor(
    public readonly field: string,
    public readonly value: unknown,
    message?: string,
  ) {
    super(message ?? `IPC validation failed for "${field}": ${JSON.stringify(value)}`);
    this.name = "IPCValidationError";
  }
}

function assertFiniteNumber(field: string, value: unknown): asserts value is number {
  if (typeof value !== "number" || !Number.isFinite(value)) {
    throw new IPCValidationError(field, value, `Expected finite number for "${field}", got ${typeof value}: ${value}`);
  }
}

function assertString(field: string, value: unknown): asserts value is string {
  if (typeof value !== "string") {
    throw new IPCValidationError(field, value, `Expected string for "${field}", got ${typeof value}`);
  }
}

function assertBoolean(field: string, value: unknown): asserts value is boolean {
  if (typeof value !== "boolean") {
    throw new IPCValidationError(field, value, `Expected boolean for "${field}", got ${typeof value}`);
  }
}

function assertObject(field: string, value: unknown): asserts value is Record<string, unknown> {
  if (value == null || typeof value !== "object" || Array.isArray(value)) {
    throw new IPCValidationError(field, value, `Expected object for "${field}"`);
  }
}

function assertIntegerInRange(field: string, value: unknown, min: number, max: number): asserts value is number {
  assertFiniteNumber(field, value);
  if (!Number.isInteger(value) || value < min || value > max) {
    throw new IPCValidationError(field, value, `Expected integer ${min}-${max} for "${field}"`);
  }
}

function validateToolResult(raw: unknown, field: string): ToolResult {
  assertObject(field, raw);
  const r = raw as Record<string, unknown>;
  assertString(`${field}.tool`, r.tool);
  assertBoolean(`${field}.success`, r.success);
  assertString(`${field}.details`, r.details);

  if (!["kill_process", "kill_by_name", "close_tabs", "add_automation_rule", "remove_automation_rule", "get_process_details", "get_network_details", "run_security_scan", "explain_process", "get_system_summary", "close_connection"].includes(r.tool as string)) {
    throw new IPCValidationError(`${field}.tool`, r.tool, `Unknown tool "${r.tool}"`);
  }

  if (r.payload !== undefined && r.payload !== null) {
    assertObject(`${field}.payload`, r.payload);
  }

  return {
    tool: r.tool as string,
    success: r.success as boolean,
    details: r.details as string,
    ...(r.payload !== undefined && r.payload !== null
      ? { payload: r.payload as Record<string, unknown> }
      : {}),
  };
}

function normalizeTextInput(value: string): string {
  return value.normalize("NFKC").replace(/[\u0000-\u001f\u007f]/g, " ").trim();
}

function validateProcessEntry(raw: unknown, index: number): ProcessEntry {
  if (raw == null || typeof raw !== "object") {
    throw new IPCValidationError(`processes[${index}]`, raw, `Expected object at index ${index}`);
  }
  const r = raw as Record<string, unknown>;

  assertFiniteNumber(`processes[${index}].pid`, r.pid);
  assertString(`processes[${index}].name`, r.name);
  assertString(`processes[${index}].exec_name`, r.exec_name);
  if (r.exe_path !== null && r.exe_path !== undefined) assertString(`processes[${index}].exe_path`, r.exe_path);
  if (r.bundle_id !== null && r.bundle_id !== undefined) assertString(`processes[${index}].bundle_id`, r.bundle_id);
  if (r.icon_data_url !== null && r.icon_data_url !== undefined) assertString(`processes[${index}].icon_data_url`, r.icon_data_url);
  assertFiniteNumber(`processes[${index}].ram_mb`, r.ram_mb);
  assertFiniteNumber(`processes[${index}].cpu_pct`, r.cpu_pct);
  assertFiniteNumber(`processes[${index}].disk_read_mb`, r.disk_read_mb);
  assertFiniteNumber(`processes[${index}].disk_write_mb`, r.disk_write_mb);
  assertFiniteNumber(`processes[${index}].net_rx_bytes_per_sec`, r.net_rx_bytes_per_sec);
  assertFiniteNumber(`processes[${index}].net_tx_bytes_per_sec`, r.net_tx_bytes_per_sec);
  if (r.energy_impact_score !== null && r.energy_impact_score !== undefined) assertFiniteNumber(`processes[${index}].energy_impact_score`, r.energy_impact_score);
  assertString(`processes[${index}].uptime`, r.uptime);
  assertString(`processes[${index}].group`, r.group);
  assertString(`processes[${index}].group_key`, r.group_key);
  assertString(`processes[${index}].group_identity_type`, r.group_identity_type);
  assertString(`processes[${index}].grouped_name`, r.grouped_name);
  assertFiniteNumber(`processes[${index}].process_count`, r.process_count);
  assertBoolean(`processes[${index}].is_system`, r.is_system);
  assertBoolean(`processes[${index}].idle`, r.idle);
  assertString(`processes[${index}].state`, r.state);
  const startTime =
    r.start_time === undefined || r.start_time === null ? 0 : r.start_time;
  assertFiniteNumber(`processes[${index}].start_time`, startTime);

  return {
    pid: r.pid as number,
    name: r.name as string,
    exec_name: r.exec_name as string,
    exe_path: (r.exe_path as string | null | undefined) ?? null,
    bundle_id: (r.bundle_id as string | null | undefined) ?? null,
    icon_data_url: (r.icon_data_url as string | null | undefined) ?? null,
    ram_mb: r.ram_mb as number,
    cpu_pct: r.cpu_pct as number,
    disk_read_mb: r.disk_read_mb as number,
    disk_write_mb: r.disk_write_mb as number,
    net_rx_bytes_per_sec: r.net_rx_bytes_per_sec as number,
    net_tx_bytes_per_sec: r.net_tx_bytes_per_sec as number,
    energy_impact_score: (r.energy_impact_score as number | null | undefined) ?? null,
    uptime: r.uptime as string,
    group: r.group as string,
    group_key: r.group_key as string,
    group_identity_type: r.group_identity_type as string,
    grouped_name: r.grouped_name as string,
    process_count: r.process_count as number,
    is_system: r.is_system as boolean,
    idle: r.idle as boolean,
    state: r.state as string,
    start_time: startTime as number,
  };
}

function validateSystemStats(raw: unknown): SystemStats {
  if (raw == null || typeof raw !== "object") {
    throw new IPCValidationError("stats", raw, "Expected object for stats");
  }
  const r = raw as Record<string, unknown>;

  assertFiniteNumber("stats.cpu_usage_pct", r.cpu_usage_pct);
  assertFiniteNumber("stats.ram_total_gb", r.ram_total_gb);
  assertFiniteNumber("stats.ram_used_pct", r.ram_used_pct);
  assertFiniteNumber("stats.swap_used_mb", r.swap_used_mb);
  assertFiniteNumber("stats.total_processes", r.total_processes);
  assertFiniteNumber("stats.net_rx_bytes_per_sec", r.net_rx_bytes_per_sec);
  assertFiniteNumber("stats.net_tx_bytes_per_sec", r.net_tx_bytes_per_sec);

  return {
    cpu_usage_pct: r.cpu_usage_pct as number,
    ram_total_gb: r.ram_total_gb as number,
    ram_used_pct: r.ram_used_pct as number,
    swap_used_mb: r.swap_used_mb as number,
    total_processes: r.total_processes as number,
    net_rx_bytes_per_sec: r.net_rx_bytes_per_sec as number,
    net_tx_bytes_per_sec: r.net_tx_bytes_per_sec as number,
  };
}

/** Fetches system metrics (process list + stats) from the Rust backend via IPC. */
export async function ipcGetMetrics(idleThreshold?: number): Promise<Metrics> {
  // NaN/Infinity would silently corrupt every idle classification in the
  // backend (NaN comparisons are always false); finite out-of-range
  // values are clamped by the backend to the settings bounds (#134).
  if (idleThreshold !== undefined) {
    assertFiniteNumber("get_metrics args.idleThreshold", idleThreshold);
  }
  const data: unknown = await loggedInvoke("get_metrics", { idleThreshold: idleThreshold ?? 1.0 });

  if (data == null || typeof data !== "object") {
    throw new IPCValidationError("metrics", data, "Expected object from get_metrics");
  }
  const d = data as Record<string, unknown>;

  if (!Array.isArray(d.processes)) {
    throw new IPCValidationError("metrics.processes", d.processes, "Expected array for processes");
  }

  const processes = d.processes.map((raw, i) => validateProcessEntry(raw, i));
  const stats = validateSystemStats(d.stats);

  return { processes, stats };
}

/** Sends a kill signal to a process identified by PID + startTime. Returns true if successful. */
export async function ipcKillProcess(pid: number, startTime: number): Promise<boolean> {
  assertIntegerInRange("kill_process args.pid", pid, 1, 0xffffffff);
  assertIntegerInRange("kill_process args.startTime", startTime, 1, Number.MAX_SAFE_INTEGER);
  const result: unknown = await loggedInvoke("kill_process", { pid, startTime });
  assertBoolean("kill_process result", result);
  return result;
}

export type KillTarget = { pid: number; startTime: number };

/** Kills multiple processes by (pid, startTime). Returns killed PIDs and failures. */
export async function ipcKillProcesses(targets: KillTarget[]): Promise<KillProcessesResult> {
  // Empty batch is aligned with the backend: it returns an empty
  // result instead of erroring (#134). The 50 cap mirrors MAX_KILL_BATCH.
  if (!Array.isArray(targets) || targets.length > MAX_KILL_TARGETS) {
    throw new IPCValidationError("kill_processes args.targets", targets, "Expected 0-50 kill targets");
  }
  for (let i = 0; i < targets.length; i++) {
    const target = targets[i];
    if (target == null || typeof target !== "object") {
      throw new IPCValidationError(`kill_processes args.targets[${i}]`, target, "Expected { pid, startTime }");
    }
    assertIntegerInRange(`kill_processes args.targets[${i}].pid`, target.pid, 1, 0xffffffff);
    assertIntegerInRange(`kill_processes args.targets[${i}].startTime`, target.startTime, 1, Number.MAX_SAFE_INTEGER);
  }
  const result: unknown = await loggedInvoke("kill_processes", { targets });

  if (result == null || typeof result !== "object" || Array.isArray(result)) {
    throw new IPCValidationError("kill_processes result", result, "Expected object with killed/failed from kill_processes");
  }

  const r = result as Record<string, unknown>;

  if (!Array.isArray(r.killed)) {
    throw new IPCValidationError("kill_processes result.killed", r.killed, "Expected array for killed");
  }

  for (let i = 0; i < r.killed.length; i++) {
    assertFiniteNumber(`kill_processes result.killed[${i}]`, r.killed[i]);
  }

  if (!Array.isArray(r.failed)) {
    throw new IPCValidationError("kill_processes result.failed", r.failed, "Expected array for failed");
  }

  for (let i = 0; i < r.failed.length; i++) {
    const entry = r.failed[i];
    if (!Array.isArray(entry) || entry.length !== 2) {
      throw new IPCValidationError(`kill_processes result.failed[${i}]`, entry, "Expected [number, string] tuple");
    }
    assertFiniteNumber(`kill_processes result.failed[${i}][0]`, entry[0]);
    assertString(`kill_processes result.failed[${i}][1]`, entry[1]);
  }

  return { killed: r.killed as number[], failed: r.failed as Array<[number, string]> };
}

function validateBrowserTab(raw: unknown, index: number): BrowserTab {
  if (raw == null || typeof raw !== "object") {
    throw new IPCValidationError(`tabs[${index}]`, raw, `Expected object at index ${index}`);
  }
  const r = raw as Record<string, unknown>;

  assertString(`tabs[${index}].id`, r.id);
  assertString(`tabs[${index}].title`, r.title);
  assertString(`tabs[${index}].url`, r.url);
  assertString(`tabs[${index}].browser`, r.browser);

  if (!VALID_BROWSERS.has(r.browser as string)) {
    throw new IPCValidationError(`tabs[${index}].browser`, r.browser, `Unknown browser "${r.browser}" at index ${index}`);
  }

  return {
    id: r.id as string,
    title: r.title as string,
    url: r.url as string,
    browser: r.browser as BrowserName,
  };
}

/** Retrieves all open browser tabs across supported browsers via the Rust backend. */
export async function ipcGetBrowserTabs(): Promise<BrowserTab[]> {
  const data: unknown = await loggedInvoke("get_browser_tabs");

  if (!Array.isArray(data)) {
    throw new IPCValidationError("get_browser_tabs", data, "Expected array from get_browser_tabs");
  }

  return data.map((raw, i) => validateBrowserTab(raw, i));
}

/** Closes a specific browser tab identified by its tab ID, URL, and browser name. */
export async function ipcCloseBrowserTab(tabId: string, tabUrl: string, browser: string): Promise<boolean> {
  const result: unknown = await loggedInvoke("close_browser_tab", { tabId, tabUrl, browser });
  assertBoolean("close_browser_tab result", result);
  return result;
}

/** Brings a specific browser tab to the foreground by its tab ID, URL, and browser name. */
export async function ipcFocusBrowserTab(tabId: string, tabUrl: string, browser: string): Promise<boolean> {
  const result: unknown = await loggedInvoke("focus_browser_tab", { tabId, tabUrl, browser });
  assertBoolean("focus_browser_tab result", result);
  return result;
}

/** Check CDP (Chrome DevTools Protocol) availability for browsers. Returns map of browser name -> availability. */
export async function ipcCheckCdpAvailability(): Promise<Record<string, boolean>> {
  const result: unknown = await loggedInvoke("check_cdp_availability");
  if (result == null || typeof result !== "object") {
    throw new IPCValidationError("check_cdp_availability", result, "Expected object");
  }
  return result as Record<string, boolean>;
}

/** Sends a free-form context string to the AI backend for analysis. Returns the AI response text. */
export async function ipcAnalyzeContext(context: string, provider: string, model: string): Promise<string> {
  const normalizedContext = normalizeTextInput(context);
  if (!normalizedContext || normalizedContext.length > 20_000) {
    throw new IPCValidationError("analyze_context args.context", context, "Context must be 1-20000 chars");
  }
  const result: unknown = await loggedInvoke("analyze_context", { context: normalizedContext, provider, model });
  assertString("analyze_context result", result);
  return result;
}

function validateProcessSuggestion(raw: unknown, index: number): ProcessSuggestion {
  if (raw == null || typeof raw !== "object") {
    throw new IPCValidationError(`suggestions[${index}]`, raw, `Expected object at index ${index}`);
  }
  const r = raw as Record<string, unknown>;

  assertFiniteNumber(`suggestions[${index}].pid`, r.pid);
  assertString(`suggestions[${index}].name`, r.name);
  assertString(`suggestions[${index}].reason`, r.reason);

  return {
    pid: r.pid as number,
    name: r.name as string,
    reason: r.reason as string,
  };
}

function validatePluginMetric(raw: unknown, index: number): PluginMetric {
  assertObject(`plugin.metrics[${index}]`, raw);
  const r = raw as Record<string, unknown>;
  assertString(`plugin.metrics[${index}].name`, r.name);
  assertString(`plugin.metrics[${index}].label`, r.label);
  assertString(`plugin.metrics[${index}].kind`, r.kind);
  assertFiniteNumber(`plugin.metrics[${index}].value`, r.value);
  if (r.unit !== null && r.unit !== undefined) assertString(`plugin.metrics[${index}].unit`, r.unit);
  assertObject(`plugin.metrics[${index}].tags`, r.tags);

  const tags: Record<string, string> = {};
  for (const [key, value] of Object.entries(r.tags as Record<string, unknown>)) {
    assertString(`plugin.metrics[${index}].tags.${key}`, value);
    tags[key] = value;
  }

  return {
    name: r.name as string,
    label: r.label as string,
    kind: r.kind as string,
    value: r.value as number,
    unit: (r.unit as string | null | undefined) ?? null,
    tags,
  };
}

function validatePluginDescriptor(raw: unknown, index: number): PluginDescriptor {
  assertObject(`plugins[${index}]`, raw);
  const r = raw as Record<string, unknown>;
  assertString(`plugins[${index}].id`, r.id);
  assertString(`plugins[${index}].name`, r.name);
  assertString(`plugins[${index}].file_name`, r.file_name);
  assertBoolean(`plugins[${index}].enabled`, r.enabled);
  if (r.description !== null && r.description !== undefined) assertString(`plugins[${index}].description`, r.description);
  if (r.version !== null && r.version !== undefined) assertString(`plugins[${index}].version`, r.version);
  assertString(`plugins[${index}].status`, r.status);
  if (r.last_error !== null && r.last_error !== undefined) assertString(`plugins[${index}].last_error`, r.last_error);
  if (r.last_run_ms !== null && r.last_run_ms !== undefined) assertFiniteNumber(`plugins[${index}].last_run_ms`, r.last_run_ms);
  if (r.last_duration_ms !== null && r.last_duration_ms !== undefined) assertFiniteNumber(`plugins[${index}].last_duration_ms`, r.last_duration_ms);
  if (!Array.isArray(r.metrics)) {
    throw new IPCValidationError(`plugins[${index}].metrics`, r.metrics, "Expected metrics array");
  }

  return {
    id: r.id as string,
    name: r.name as string,
    file_name: r.file_name as string,
    enabled: r.enabled as boolean,
    description: (r.description as string | null | undefined) ?? null,
    version: (r.version as string | null | undefined) ?? null,
    status: r.status as string,
    last_error: (r.last_error as string | null | undefined) ?? null,
    last_run_ms: (r.last_run_ms as number | null | undefined) ?? null,
    last_duration_ms: (r.last_duration_ms as number | null | undefined) ?? null,
    metrics: r.metrics.map((metric, metricIndex) => validatePluginMetric(metric, metricIndex)),
  };
}

/** Persists AI provider configuration (provider, model, API key) to secure storage via the backend. */
export async function ipcSaveAiConfig(provider: string, model: string, key: string): Promise<void> {
  assertString("save_ai_config args.provider", provider);
  assertString("save_ai_config args.model", model);
  if (provider.length > 64) throw new IPCValidationError("save_ai_config args.provider", provider, "Provider name too long (max 64)");
  if (model.length > 256) throw new IPCValidationError("save_ai_config args.model", model, "Model name too long (max 256)");
  await loggedInvoke("save_ai_config", { provider, model, key });
}

/** Checks whether an API key exists in secure storage for the given AI provider. */
export async function ipcCheckApiKey(provider: string): Promise<boolean> {
  const result: unknown = await loggedInvoke("check_api_key", { provider });
  assertBoolean("check_api_key result", result);
  return result;
}

/** API-key presence vocabulary (#150): distinguishes a missing key from an
 * unavailable/locked OS keyring so the UI can explain the right remedy. */
export type ApiKeyStatus = "present" | "missing" | "unavailable";

/** Returns whether an API key is present, missing, or the keyring is unavailable. */
export async function ipcGetApiKeyStatus(provider: string): Promise<ApiKeyStatus> {
  const result: unknown = await loggedInvoke("get_api_key_status", { provider });
  if (result !== "present" && result !== "missing" && result !== "unavailable") {
    throw new IPCValidationError("get_api_key_status result", result);
  }
  return result;
}

/** Validates an API key against the provider's API. Returns true if the key is valid. */
export async function ipcValidateApiKey(provider: string, key: string): Promise<boolean> {
  const result: unknown = await loggedInvoke("validate_api_key", { provider, key });
  assertBoolean("validate_api_key result", result);
  return result;
}

/** Sends the current process list to the AI backend for optimization suggestions based on a usage profile. */
export async function ipcAnalyzeProcesses(profile: string, provider: string, model: string): Promise<ProcessSuggestion[]> {
  const data: unknown = await loggedInvoke("analyze_processes", { profile, provider, model });

  if (!Array.isArray(data)) {
    throw new IPCValidationError("analyze_processes", data, "Expected array from analyze_processes");
  }

  return data.map((raw, i) => validateProcessSuggestion(raw, i));
}

/** Returns whether the main application window is currently visible. */
export async function ipcGetWindowVisible(): Promise<boolean> {
  const result: unknown = await loggedInvoke("get_window_visible");
  assertBoolean("get_window_visible result", result);
  return result;
}

/** Sends AI-generated rules payload to the Rust rules engine. Returns number of rules applied. */
export async function ipcApplyAiRules(payload: string): Promise<number> {
  if (payload.length === 0 || payload.length > 64 * 1024) {
    throw new IPCValidationError("apply_ai_rules args.payload", payload.length, "Payload must be 1-65536 bytes");
  }
  const result: unknown = await loggedInvoke("apply_ai_rules", { payload });
  assertFiniteNumber("apply_ai_rules result", result);
  return result;
}

/** Sends a chat message to the AI backend with tool calling support. */
/** `streamId` tags the `ai-stream-token` events this call emits.
 * History roles are user and assistant only (#345): the UI language goes in
 * `locale`, never as a `system` history entry. */
export async function ipcAiChat(message: string, provider: string, model: string, history: Array<[string, string]> = [], cacheTtlMinutes = 5, streamId?: number, locale?: string): Promise<ChatResponse> {
  assertString("ai_chat args.message", message);
  const normalizedMessage = normalizeTextInput(message);
  if (!normalizedMessage || normalizedMessage.length > 4000) {
    throw new IPCValidationError("ai_chat args.message", message, "Message must be 1-4000 chars");
  }
  assertIntegerInRange("ai_chat args.cacheTtlMinutes", cacheTtlMinutes, 0, 60);
  if (streamId !== undefined) assertIntegerInRange("ai_chat args.streamId", streamId, 1, 0xffffffff);
  if (locale !== undefined) assertString("ai_chat args.locale", locale);
  if (!Array.isArray(history) || history.length > 24) {
    throw new IPCValidationError("ai_chat args.history", history, "History must be an array up to 24 entries");
  }
  history.forEach((entry, index) => {
    if (!Array.isArray(entry) || entry.length !== 2) {
      throw new IPCValidationError(`ai_chat args.history[${index}]`, entry, "Expected [role, content] tuple");
    }
    assertString(`ai_chat args.history[${index}][0]`, entry[0]);
    assertString(`ai_chat args.history[${index}][1]`, entry[1]);
    if (!["user", "assistant"].includes(entry[0])) {
      throw new IPCValidationError(`ai_chat args.history[${index}][0]`, entry[0], "Invalid history role");
    }
    if (normalizeTextInput(entry[1]).length > 4000) {
      throw new IPCValidationError(`ai_chat args.history[${index}][1]`, entry[1], "History entry exceeds 4000 chars");
    }
  });

  const sanitizedHistory = history.map(([role, content]) => [role, normalizeTextInput(content)] as [string, string]);
  const result: unknown = await loggedInvoke("ai_chat", {
    message: normalizedMessage,
    provider,
    model,
    history: sanitizedHistory,
    cacheTtlMinutes,
    ...(streamId === undefined ? {} : { streamId }),
    ...(locale === undefined ? {} : { locale }),
  });

  if (result == null || typeof result !== "object") {
    throw new IPCValidationError("ai_chat result", result, "Expected object from ai_chat");
  }
  const r = result as Record<string, unknown>;
  assertString("ai_chat result.reply", r.reply);

  return {
    reply: r.reply as string,
    tool_call: r.tool_call == null ? null : validateToolResult(r.tool_call, "ai_chat result.tool_call"),
  };
}

export async function ipcClearAiCache(): Promise<void> {
  const result: unknown = await loggedInvoke("clear_ai_cache");
  if (result !== undefined && result !== null) {
    throw new IPCValidationError("clear_ai_cache result", result, "Expected empty response from clear_ai_cache");
  }
}

/** Fetches real network telemetry data (per-process throughput + recent connections) from the Rust backend. */
export async function ipcGetNetworkData(): Promise<NetworkData> {
  const data: unknown = await loggedInvoke("get_network_data");

  if (data == null || typeof data !== "object") {
    throw new IPCValidationError("get_network_data", data, "Expected object from get_network_data");
  }
  const d = data as Record<string, unknown>;

  if (!Array.isArray(d.top_processes)) {
    throw new IPCValidationError("get_network_data.top_processes", d.top_processes, "Expected array for top_processes");
  }
  if (!Array.isArray(d.recent_connections)) {
    throw new IPCValidationError("get_network_data.recent_connections", d.recent_connections, "Expected array for recent_connections");
  }
  for (const [index, raw] of (d.recent_connections as unknown[]).entries()) {
    const conn = raw as Record<string, unknown> | null;
    if (conn == null || typeof conn !== "object" || (conn.protocol !== "Tcp" && conn.protocol !== "Udp")) {
      throw new IPCValidationError(
        `get_network_data.recent_connections[${index}].protocol`,
        conn?.protocol,
        "Expected Tcp or Udp for protocol",
      );
    }
    if (conn.direction !== "Inbound" && conn.direction !== "Outbound") {
      throw new IPCValidationError(
        `get_network_data.recent_connections[${index}].direction`,
        conn.direction,
        "Expected Inbound or Outbound for direction",
      );
    }
  }
  assertFiniteNumber("get_network_data.net_rx_bytes_per_sec", d.net_rx_bytes_per_sec);
  assertFiniteNumber("get_network_data.net_tx_bytes_per_sec", d.net_tx_bytes_per_sec);
  assertString("get_network_data.capture_backend", d.capture_backend);
  assertBoolean("get_network_data.dpi_active", d.dpi_active);
  assertBoolean("get_network_data.privileged_path_available", d.privileged_path_available);

  return {
    top_processes: d.top_processes as NetworkData["top_processes"],
    recent_connections: d.recent_connections as NetworkData["recent_connections"],
    net_rx_bytes_per_sec: d.net_rx_bytes_per_sec as number,
    net_tx_bytes_per_sec: d.net_tx_bytes_per_sec as number,
    capture_backend: d.capture_backend as string,
    dpi_active: d.dpi_active as boolean,
    privileged_path_available: d.privileged_path_available as boolean,
  };
}

// --- Automations (#133: centralized from direct component invokes) ---

function validateAutomationRule(raw: unknown, field: string): AutomationRule {
  assertObject(field, raw);
  const r = raw as Record<string, unknown>;
  assertString(`${field}.id`, r.id);
  assertString(`${field}.process_pattern`, r.process_pattern);
  assertString(`${field}.metric`, r.metric);
  assertFiniteNumber(`${field}.threshold`, r.threshold);
  assertFiniteNumber(`${field}.duration_secs`, r.duration_secs);
  assertString(`${field}.action`, r.action);
  return raw as unknown as AutomationRule;
}

export async function ipcGetAutomationRules(): Promise<AutomationRule[]> {
  const data: unknown = await loggedInvoke("get_automation_rules");
  if (!Array.isArray(data)) {
    throw new IPCValidationError("get_automation_rules result", data, "Expected array");
  }
  return data.map((raw, index) => validateAutomationRule(raw, `get_automation_rules[${index}]`));
}

export async function ipcAddAutomationRule(rule: AutomationRule): Promise<void> {
  validateAutomationRule(rule, "add_automation_rule args.rule");
  await loggedInvoke("add_automation_rule", { rule });
}

export async function ipcRemoveAutomationRule(id: string): Promise<void> {
  assertString("remove_automation_rule args.id", id);
  if (id.trim() === "") {
    throw new IPCValidationError("remove_automation_rule args.id", id, "Expected non-empty rule id");
  }
  await loggedInvoke("remove_automation_rule", { id });
}

// --- Cloud sync (#133) ---

export async function ipcHasCloudKey(): Promise<boolean> {
  const result: unknown = await loggedInvoke("has_cloud_key");
  assertBoolean("has_cloud_key result", result);
  return result;
}

export async function ipcSaveCloudKey(key: string): Promise<void> {
  assertString("save_cloud_key args.key", key);
  await loggedInvoke("save_cloud_key", { key });
}

export async function ipcSyncCloud(): Promise<CloudSyncResult> {
  const result: unknown = await loggedInvoke("sync_cloud");
  assertObject("sync_cloud result", result);
  const r = result as Record<string, unknown>;
  assertFiniteNumber("sync_cloud result.uploaded_bytes", r.uploaded_bytes);
  if ((r.uploaded_bytes as number) < 0) {
    throw new IPCValidationError("sync_cloud result.uploaded_bytes", r.uploaded_bytes, "Expected non-negative uploaded_bytes");
  }
  assertString("sync_cloud result.sha256", r.sha256);
  if ((r.sha256 as string).length !== 64) {
    throw new IPCValidationError("sync_cloud result.sha256", r.sha256, "Expected 64-char hex sha256");
  }
  return result as unknown as CloudSyncResult;
}

// --- AI daily usage (#133) ---

export async function ipcGetAiDailyUsage(): Promise<[number, number]> {
  const data: unknown = await loggedInvoke("get_ai_daily_usage");
  if (!Array.isArray(data) || data.length !== 2) {
    throw new IPCValidationError("get_ai_daily_usage result", data, "Expected [used, limit] pair");
  }
  assertFiniteNumber("get_ai_daily_usage result[0]", data[0]);
  assertFiniteNumber("get_ai_daily_usage result[1]", data[1]);
  return [data[0] as number, data[1] as number];
}

// --- Zombie killer (#133) ---

const ZOMBIE_REASONS: readonly string[] = ["cpu_sustained", "ram_sustained", "cpu_and_ram_sustained"];

function validateZombieCandidate(raw: unknown, field: string): ZombieCandidate {
  assertObject(field, raw);
  const r = raw as Record<string, unknown>;
  assertIntegerInRange(`${field}.pid`, r.pid, 0, 0xffffffff);
  assertString(`${field}.name`, r.name);
  assertString(`${field}.execName`, r.execName);
  if (r.exePath !== null) assertString(`${field}.exePath`, r.exePath);
  assertFiniteNumber(`${field}.cpuPct`, r.cpuPct);
  assertFiniteNumber(`${field}.memoryBytes`, r.memoryBytes);
  assertFiniteNumber(`${field}.ageSecs`, r.ageSecs);
  assertString(`${field}.reason`, r.reason);
  if (!ZOMBIE_REASONS.includes(r.reason as string)) {
    throw new IPCValidationError(`${field}.reason`, r.reason, "Expected a known zombie reason");
  }
  assertIntegerInRange(`${field}.startTime`, r.startTime, 0, Number.MAX_SAFE_INTEGER);
  return raw as unknown as ZombieCandidate;
}

function validateZombieKillerConfig(raw: unknown, field: string): ZombieKillerConfig {
  assertObject(field, raw);
  const r = raw as Record<string, unknown>;
  assertBoolean(`${field}.enabled`, r.enabled);
  assertFiniteNumber(`${field}.cpuThresholdPct`, r.cpuThresholdPct);
  assertFiniteNumber(`${field}.ramThresholdBytes`, r.ramThresholdBytes);
  assertFiniteNumber(`${field}.minUptimeSecs`, r.minUptimeSecs);
  assertFiniteNumber(`${field}.sustainedSecs`, r.sustainedSecs);
  assertBoolean(`${field}.autoKill`, r.autoKill);
  if (!Array.isArray(r.neverKill) || !r.neverKill.every((v) => typeof v === "string")) {
    throw new IPCValidationError(`${field}.neverKill`, r.neverKill, "Expected string array");
  }
  return raw as unknown as ZombieKillerConfig;
}

export async function ipcGetZombieKillerConfig(): Promise<ZombieKillerConfig> {
  const data: unknown = await loggedInvoke("get_zombie_killer_config");
  return validateZombieKillerConfig(data, "get_zombie_killer_config result");
}

export async function ipcSetZombieKillerConfig(config: ZombieKillerConfig): Promise<void> {
  validateZombieKillerConfig(config, "set_zombie_killer_config args.config");
  await loggedInvoke("set_zombie_killer_config", { config });
}

export async function ipcListZombieCandidates(): Promise<ZombieCandidate[]> {
  const data: unknown = await loggedInvoke("list_zombie_candidates");
  if (!Array.isArray(data)) {
    throw new IPCValidationError("list_zombie_candidates result", data, "Expected array");
  }
  return data.map((raw, index) => validateZombieCandidate(raw, `list_zombie_candidates[${index}]`));
}

export async function ipcKillZombie(pid: number, startTime: number): Promise<void> {
  assertIntegerInRange("kill_zombie args.pid", pid, 1, 0xffffffff);
  assertIntegerInRange("kill_zombie args.startTime", startTime, 1, Number.MAX_SAFE_INTEGER);
  const result: unknown = await loggedInvoke("kill_zombie", { pid, startTime });
  assertObject("kill_zombie result", result);
}

/**
 * Kills only the confirmed (pid, startTime) pairs (#297). A startTime of 0 is
 * let through on purpose: the backend skips that target and still handles the rest.
 */
export async function ipcKillAllZombies(
  targets: KillTarget[],
): Promise<Array<{ pid: number; killed?: boolean }> | null> {
  if (!Array.isArray(targets)) {
    throw new IPCValidationError("kill_all_zombies args.targets", targets, "Expected array of kill targets");
  }
  for (const [index, target] of targets.entries()) {
    assertObject(`kill_all_zombies args.targets[${index}]`, target);
    assertIntegerInRange(`kill_all_zombies args.targets[${index}].pid`, target.pid, 0, 0xffffffff);
    assertIntegerInRange(`kill_all_zombies args.targets[${index}].startTime`, target.startTime, 0, Number.MAX_SAFE_INTEGER);
  }
  const data: unknown = await loggedInvoke("kill_all_zombies", { targets });
  if (data === null) return null;
  if (!Array.isArray(data)) {
    throw new IPCValidationError("kill_all_zombies result", data, "Expected array or null");
  }
  for (const [index, raw] of data.entries()) {
    assertObject(`kill_all_zombies[${index}]`, raw);
    const r = raw as Record<string, unknown>;
    assertIntegerInRange(`kill_all_zombies[${index}].pid`, r.pid, 0, 0xffffffff);
    if (r.killed !== undefined) assertBoolean(`kill_all_zombies[${index}].killed`, r.killed);
  }
  return data as Array<{ pid: number; killed?: boolean }>;
}

/** Persists the preference store with an atomic write, unlike the plugin's `save`. */
export async function ipcSavePreferences(): Promise<void> {
  await loggedInvoke("save_preferences");
}

export async function ipcSetNetworkAlertRules(rules: NetworkAlertRule[]): Promise<number> {
  const payloadJson = JSON.stringify(rules);
  // Mirror of MAX_NETWORK_ALERT_RULES_PAYLOAD_BYTES (128KB) in the Tauri
  // host: fail here with a typed error instead of a wasted round-trip (#160).
  // The host counts UTF-8 bytes, not UTF-16 units.
  const payloadBytes = new TextEncoder().encode(payloadJson).length;
  if (payloadBytes > 128 * 1024) {
    throw new IPCValidationError("set_network_alert_rules args.payloadJson", payloadBytes, "Payload too large (max 128KB)");
  }
  const result: unknown = await loggedInvoke("set_network_alert_rules", { payloadJson });
  assertFiniteNumber("set_network_alert_rules result", result);
  return result as number;
}

export async function ipcListPlugins(): Promise<PluginDescriptor[]> {
  const data: unknown = await loggedInvoke("list_plugins");
  if (!Array.isArray(data)) {
    throw new IPCValidationError("list_plugins", data, "Expected array from list_plugins");
  }
  return data.map((raw, index) => validatePluginDescriptor(raw, index));
}

export async function ipcInstallPlugin(fileName: string, source: string): Promise<PluginDescriptor> {
  assertString("install_plugin args.fileName", fileName);
  if (fileName.length > 120) throw new IPCValidationError("install_plugin args.fileName", fileName, "File name too long (max 120)");
  if (source.length > 256 * 1024) throw new IPCValidationError("install_plugin args.source", `[${source.length} bytes]`, "Source too large (max 256KB)");
  const data: unknown = await loggedInvoke("install_plugin", { fileName, source });
  return validatePluginDescriptor(data, 0);
}

export async function ipcSetPluginEnabled(pluginId: string, enabled: boolean): Promise<PluginDescriptor> {
  const data: unknown = await loggedInvoke("set_plugin_enabled", { pluginId, enabled });
  return validatePluginDescriptor(data, 0);
}

export async function ipcRemovePlugin(pluginId: string): Promise<void> {
  await loggedInvoke("remove_plugin", { pluginId });
}
