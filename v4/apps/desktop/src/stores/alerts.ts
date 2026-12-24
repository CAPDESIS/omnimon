import { writable, get } from "svelte/store";
import { listen } from "@tauri-apps/api/event";
import type { AlertRule } from "../lib/aiConfigBridge";
import type { DynamicAlert, NetworkAlert, ProcessEntry, SystemStats } from "../lib/types";
import { toast } from "./toasts";
import { ipcAnalyzeContext } from "../lib/ipc";
import { t, resolvedLocale } from "../lib/i18n";
import { logger } from "../lib/logger";
import { formatDynamicAlertMessage, formatDynamicAlertTitle, formatLocalizedLabel, formatNetworkAlertDetails, formatNetworkAlertMessage } from "../lib/localizedUi";
import { aiProviderConfig, notificationLevel } from "./preferences";
import { processes } from "./processes";
import { askAiRequest, focusNetworkRequest } from "./uiActions";

export interface FiredAlert {
  id: string;
  rule: AlertRule;
  value: number;
  timestamp: number;
  processName?: string;
}

export interface SmartAlert {
  id: string;
  problem: string;
  explanation: string;
  processPid?: number;
  processName?: string;
  timestamp: number;
  updateCount?: number;
}

export interface NetworkAlertHistoryFilter {
  severity: "all" | "info" | "warning" | "critical";
  query: string;
}

type NetworkAlertSeverityFilter = NetworkAlertHistoryFilter["severity"];

/** Configured alert rules (user or AI-generated). */
export const alertRules = writable<AlertRule[]>([]);

/** History of alerts that have fired. */
export const firedAlerts = writable<FiredAlert[]>([]);

/** Smart AI Alerts */
export const smartAlerts = writable<SmartAlert[]>([]);
export const networkAlerts = writable<NetworkAlert[]>([]);
export const networkAlertFilter = writable<NetworkAlertHistoryFilter>({ severity: "all", query: "" });

/**
 * Sanitize browser helper process names to generic descriptions
 * so Health Report alerts don't expose brand names to end users.
 * E.g. "Google Chrome Helper (Renderer)" -> "browser helper process"
 */
const BROWSER_HELPER_RE =
  /^(Google Chrome|Chrome|Chromium|Brave( Browser)?|Microsoft Edge|Arc|Opera|Vivaldi|Safari|Firefox)\s*(Helper|Renderer|Web Content|Content Process|Worker)/i;
const APPLE_INTERNAL_RE =
  /^com\.apple\.(WebKit\.|Safari\.|Chrome)/i;

function sanitizeProcessName(name: string): string {
  if (BROWSER_HELPER_RE.test(name)) return t("alerts.browserHelperProcess");
  if (APPLE_INTERNAL_RE.test(name)) return t("alerts.webContentProcess");
  return name;
}

let alertId = 0;
const MAX_FIRED = 100;

/** Cooldown: don't re-fire the same rule within this window (ms). */
const COOLDOWN_MS = 30_000;
const lastFired = new Map<string, number>();

const SMART_COOLDOWN = 60_000 * 5; // 5 mins
const smartAnomalyLog = new Map<string, number>();
const smartAnomalyInFlight = new Set<string>();
let lastSmartCheck = 0;

// Track de lecturas consecutivas por proceso
const sustainedHighCpu = new Map<string, {
  count: number;
  lastSeen: number;
  peakValue: number;
}>();

const SUSTAINED_THRESHOLD = 3; // lecturas consecutivas requeridas
const SUSTAINED_WINDOW_MS = 10_000; // ventana de 10s

function ruleKey(rule: AlertRule): string {
  return `${rule.metric}:${rule.operator}:${rule.threshold}:${rule.processName ?? "*"}`;
}

function evaluate(op: AlertRule["operator"], value: number, threshold: number): boolean {
  switch (op) {
    case ">": return value > threshold;
    case "<": return value < threshold;
    case ">=": return value >= threshold;
    case "<=": return value <= threshold;
  }
}

/** Check all alert rules against current stats/processes. Call on each poll. */
export function evaluateAlerts(
  stats: SystemStats | null,
  processes: ProcessEntry[],
  background = false,
): void {
  if (!stats) return;
  const rules = get(alertRules);
  
  // Smart Health calls the AI provider: do not spend credit on explanations
  // nobody can see. The user's own rules below always run.
  if (!background) evaluateSmartHealth(stats, processes);

  if (rules.length === 0) return;

  const now = Date.now();

  for (const rule of rules) {
    const key = ruleKey(rule);

    // Cooldown check
    const last = lastFired.get(key);
    if (last && now - last < COOLDOWN_MS) continue;

    let value: number | null = null;

    if (rule.processName) {
      // Per-process rule
      const proc = processes.find(
        (p) => p.name.toLowerCase() === rule.processName!.toLowerCase(),
      );
      if (!proc) continue;

      switch (rule.metric) {
        case "cpu": value = proc.cpu_pct; break;
        case "ram": value = proc.ram_mb; break;
        default: continue;
      }
    } else {
      // System-wide rule
      switch (rule.metric) {
        case "cpu": {
          // Same source as the dashboard (#166): OS-reported system CPU,
          // falling back to the process mean only while stats reports 0.
          const avg = processes.length > 0
            ? processes.reduce((s, p) => s + p.cpu_pct, 0) / processes.length
            : 0;
          value = stats.cpu_usage_pct > 0 ? stats.cpu_usage_pct : avg;
          break;
        }
        case "ram": value = stats.ram_used_pct; break;
        case "net_rx": value = stats.net_rx_bytes_per_sec; break;
        case "net_tx": value = stats.net_tx_bytes_per_sec; break;
        case "swap": value = stats.swap_used_mb; break;
      }
    }

    if (value === null) continue;

    if (evaluate(rule.operator, value, rule.threshold)) {
      lastFired.set(key, now);

      // Prune stale cooldown entries to prevent unbounded Map growth
      if (lastFired.size > Math.max(rules.length * 2, 10)) {
        for (const [k, ts] of lastFired) {
          if (now - ts >= COOLDOWN_MS) lastFired.delete(k);
        }
      }
      // Hard cap to prevent memory leak if rules grow dynamically
      if (lastFired.size > 500) {
        const entries = [...lastFired.entries()].sort((a, b) => b[1] - a[1]).slice(0, 250);
        lastFired.clear();
        for (const [k, ts] of entries) lastFired.set(k, ts);
      }

      const fired: FiredAlert = {
        id: `alert-${++alertId}`,
        rule,
        value,
        timestamp: now,
        processName: rule.processName,
      };

      firedAlerts.update((a) => {
        const next = [...a, fired];
        return next.length > MAX_FIRED ? next.slice(-MAX_FIRED) : next;
      });

      if (rule.action === "toast") {
        const level = get(notificationLevel);
        if (level === "all") {
          const label = rule.processName
            ? `${rule.processName}: ${rule.metric} ${rule.operator} ${rule.threshold}`
            : `System ${rule.metric} ${rule.operator} ${rule.threshold}`;
          toast.warning(t("alerts.title"), `${label} (${t("alerts.currentValue", { value: value.toFixed(1) })})`);
        }
      }
    }
  }
}

async function evaluateSmartHealth(stats: SystemStats, processes: ProcessEntry[]) {
  const now = Date.now();
  if (now - lastSmartCheck < 5000) return; // Only check every 5s max
  lastSmartCheck = now;

  let problem = "";
  let targetProc: ProcessEntry | undefined;

  const sortedDisk = [...processes].sort((a,b) => (b.disk_read_mb + b.disk_write_mb) - (a.disk_read_mb + a.disk_write_mb));
  const topDisk = sortedDisk[0];

  // Evaluar picos sostenidos de CPU. La racha se indexa por PID, no por
  // nombre (#321): dos procesos homónimos no deben compartir contador, y
  // las entradas de procesos que ya no están en el snapshot se podan para
  // que un PID reutilizado no herede la racha anterior ni crezca el mapa.
  let topSustainedCpu: ProcessEntry | undefined;
  const alivePids = new Set<number>();
  for (const proc of processes) {
    alivePids.add(proc.pid);
    const key = String(proc.pid);
    if (proc.cpu_pct > 80) {
      let entry = sustainedHighCpu.get(key);
      if (!entry || now - entry.lastSeen > SUSTAINED_WINDOW_MS) {
        entry = { count: 1, lastSeen: now, peakValue: proc.cpu_pct };
      } else {
        entry.count++;
        entry.lastSeen = now;
        entry.peakValue = Math.max(entry.peakValue, proc.cpu_pct);
      }
      sustainedHighCpu.set(key, entry);

      if (entry.count >= SUSTAINED_THRESHOLD) {
        if (!topSustainedCpu || proc.cpu_pct > topSustainedCpu.cpu_pct) {
          topSustainedCpu = proc;
        }
      }
    } else {
      sustainedHighCpu.delete(key);
    }
  }
  for (const key of [...sustainedHighCpu.keys()]) {
    if (!alivePids.has(Number(key))) {
      sustainedHighCpu.delete(key);
    }
  }

  if (topSustainedCpu) {
    const cpuPct = topSustainedCpu.cpu_pct;
    const cpuLabel = cpuPct > 100
      ? t("smartAlerts.cpuCores", { pct: cpuPct.toFixed(0), cores: (cpuPct / 100).toFixed(1) })
      : `${cpuPct.toFixed(0)}%`;
    problem = t("smartAlerts.problemHighCpu", { cpu: cpuLabel, name: sanitizeProcessName(topSustainedCpu.name) });
    targetProc = topSustainedCpu;
  } else if (topDisk && (topDisk.disk_read_mb + topDisk.disk_write_mb) > 500) {
    problem = t("smartAlerts.problemHighDisk", { name: sanitizeProcessName(topDisk.name) });
    targetProc = topDisk;
  } else if (stats.ram_used_pct > 90) {
    const topRam = [...processes].sort((a,b) => b.ram_mb - a.ram_mb)[0];
    if (topRam) {
       problem = t("smartAlerts.problemHighRam", { name: sanitizeProcessName(topRam.name) });
       targetProc = topRam;
    }
  }

  if (!problem || !targetProc) return;

  const anomalyKey = targetProc.name;
  const lastTime = smartAnomalyLog.get(anomalyKey);
  if (lastTime && (now - lastTime) < SMART_COOLDOWN) return;
  if (smartAnomalyInFlight.has(anomalyKey)) return;
  smartAnomalyInFlight.add(anomalyKey);

  // OPTIMIZACIÓN DE CONTEXTO: Filtrar procesos inactivos (0% CPU y muy poca RAM/Disco)
  const activeProcesses = processes
    .filter(p => p.cpu_pct > 0.5 || p.ram_mb > 100 || p.disk_read_mb > 1 || p.disk_write_mb > 1)
    .slice(0, 15);

  const numCores = navigator.hardwareConcurrency || 1;
  const sysTotalCpu = (processes.reduce((sum, p) => sum + p.cpu_pct, 0) / numCores).toFixed(2);

  const lang = get(resolvedLocale);
  const isSpanish = lang === "es";
  const prompt = isSpanish
    ? `Actúas como un 'Health Report' traductor de telemetría para usuarios no técnicos.
Se detectó una anomalía de hardware: ${problem}. 
Genera una explicación muy breve (1-2 oraciones) usando términos coloquiales (ej. peras y manzanas) de por qué esto podría estar pasando y qué significa para la computadora. Responde en español y no uses lenguaje técnico complejo.

IMPORTANTE: Cuando reportes uso de CPU de un proceso, SIEMPRE aclara que el porcentaje es relativo a un solo core. Si el sistema tiene N cores, el impacto real en el sistema es cpu_pct/N. No generes alertas de 'alto uso de CPU' si el impacto real en el sistema total es menor al 25%. Ejemplo: Si un proceso usa 88% de un core en una máquina de 8 cores, el impacto real es 11% — esto NO es una alerta de alto uso.`
    : `You act as a 'Health Report' telemetry translator for non-technical users.
A hardware anomaly was detected: ${problem}.
Generate a very brief explanation (1-2 sentences) in plain language explaining why this might be happening and what it means for the computer. Respond in English and avoid complex jargon.

IMPORTANT: When reporting process CPU usage, ALWAYS clarify that the percentage is relative to a single core. If the system has N cores, the real system-wide impact is cpu_pct/N. Do not report 'high CPU usage' if the real total system impact is below 25%. Example: If a process uses 88% of one core on an 8-core machine, the real impact is 11% — this is NOT a high system CPU alert.`;

  const ctxStr = JSON.stringify({
    system_info: {
       cpu_total_system_pct: isSpanish ? `${sysTotalCpu}% (de ${numCores} cores)` : `${sysTotalCpu}% (across ${numCores} cores)`,
       ram_total_used_pct: stats.ram_used_pct,
       ram_total_gb: stats.ram_total_gb
    },
    target_process: {
       name: targetProc.name,
       cpu_process_pct: isSpanish
         ? `${targetProc.cpu_pct.toFixed(2)}% (esto es porcentaje de UN core, NO del total)`
         : `${targetProc.cpu_pct.toFixed(2)}% (percentage of ONE core, NOT total system CPU)`,
       cpu_real_impact_pct: `${(targetProc.cpu_pct / numCores).toFixed(2)}%`,
       ram_mb: targetProc.ram_mb,
       disk_r: targetProc.disk_read_mb,
       disk_w: targetProc.disk_write_mb
    },
    active_context_processes: activeProcesses.map(p => ({
       name: p.name, 
       cpu_process_pct: p.cpu_pct, 
       ram_mb: p.ram_mb
    }))
  });

  const cfg = get(aiProviderConfig);
  try {
     const reqPayload = isSpanish
       ? `INSTRUCCIÓN DEL SISTEMA:\n${prompt}\n\nDATOS DE TELEMETRÍA:\n${ctxStr}`
       : `SYSTEM INSTRUCTION:\n${prompt}\n\nTELEMETRY DATA:\n${ctxStr}`;
      const explanation = await ipcAnalyzeContext(reqPayload, cfg.provider, cfg.model);
      smartAnomalyLog.set(anomalyKey, Date.now());
     
     smartAlerts.update(current => {
        const newAlert = {
           id: `smart-${Date.now()}`,
           problem,
           explanation,
           processPid: targetProc?.pid,
           processName: targetProc?.name,
           timestamp: now,
           updateCount: 1
        };

        if (targetProc?.name) {
          const existingIndex = current.findIndex(a => a.processName === targetProc?.name);
          if (existingIndex >= 0) {
            const updated = [...current];
            updated[existingIndex] = {
              ...updated[existingIndex],
              problem: newAlert.problem,
              explanation: newAlert.explanation,
              timestamp: newAlert.timestamp,
              updateCount: (updated[existingIndex].updateCount || 1) + 1
            };
            // Moverla al final de la lista (más reciente)
            const alertToMove = updated.splice(existingIndex, 1)[0];
            updated.push(alertToMove);
            return updated;
          }
        }
        return [...current, newAlert];
     });
  } catch (e) {
     console.error("AI Smart Alert failed", e);
  } finally {
     smartAnomalyInFlight.delete(anomalyKey);
  }
}

export function dismissSmartAlert(id: string) {
  smartAlerts.update(list => list.filter(a => a.id !== id));
}

export function dismissAllSmartAlerts(): void {
  smartAlerts.set([]);
}

export function addAlertRule(rule: AlertRule): void {
  alertRules.update((r) => [...r, rule]);
}

export function removeAlertRule(index: number): void {
  alertRules.update((r) => r.filter((_, i) => i !== index));
}

export function clearFiredAlerts(): void {
  firedAlerts.set([]);
}

// --- Dynamic Alerts from Rust Rules Engine ---

/** Real-time alerts from the Rust rules engine, received via Tauri event. */
export const dynamicAlerts = writable<DynamicAlert[]>([]);

const MAX_DYNAMIC = 50;
const MAX_NETWORK_ALERTS = 100;

/**
 * Subscribe to 'security-alert' Tauri events.
 * Returns an unsubscribe function. Call during app mount.
 */
export async function initSecurityAlertListener(): Promise<() => void> {
  try {
    const unlisteners: Array<() => void> = [];
    const securityUnlisten = await listen<DynamicAlert>("security-alert", (event: { payload: DynamicAlert }) => {
      const alert = event.payload;
      dynamicAlerts.update((list) => {
        const next = [...list, alert];
        return next.length > MAX_DYNAMIC ? next.slice(-MAX_DYNAMIC) : next;
      });
      const level = get(notificationLevel);
      // The rules engine (`DynamicAlert`) carries no severity: every security
      // alert is a MITRE rule hit, so treat it as critical for notification gating.
      if (level === "all" || level === "critical") {
        toast.warning(formatDynamicAlertTitle(alert), formatDynamicAlertMessage(alert));
      }
    });

    const networkUnlisten = await listen<NetworkAlert>("network-alert", (event: { payload: NetworkAlert }) => {
      const alert = event.payload;
      networkAlerts.update((list) => {
        const next = [...list, alert];
        return next.length > MAX_NETWORK_ALERTS ? next.slice(-MAX_NETWORK_ALERTS) : next;
      });

      const subject = alert.process_name ?? alert.destination ?? formatLocalizedLabel(alert.rule_name);
      const details = formatNetworkAlertDetails(alert);
      const fallbackMessage = formatNetworkAlertMessage(alert);

      const level = get(notificationLevel);
      if (level === "all" || (level === "critical" && alert.severity === "critical")) {
        toast.warning(
          t("alerts.networkToastTitle", { rule: formatLocalizedLabel(alert.rule_name) }),
          details ? `${subject} - ${details}` : fallbackMessage,
          7000,
        );
      }
    });

    // OS notifications the backend could not prepare (#190). A permission denied
    // in the system settings never gets here: ProfileSettings explains it.
    const osFailureUnlisten = await listen<{ title: string; error: string }>(
      "os-notification-failed",
      (event) => {
        toast.warning(
          t("alerts.osNotificationFailed"),
          `${event.payload.title}: ${event.payload.error}`,
        );
      },
    );

    unlisteners.push(securityUnlisten, networkUnlisten, osFailureUnlisten);
    logger.debug("[DynamicAlerts] Initialized Tauri security-alert listener");
    return () => {
      for (const unlisten of unlisteners) {
        unlisten();
      }
    };
  } catch (err) {
    console.warn("[DynamicAlerts] Failed to initialize Tauri listener (likely SSR or test env):", err);
    // Not in Tauri context (tests, SSR), return no-op
    return () => {};
  }
}

export function clearDynamicAlerts(): void {
  dynamicAlerts.set([]);
}

export function clearNetworkAlerts(): void {
  networkAlerts.set([]);
}

export function investigateNetworkAlert(alert: NetworkAlert): void {
  // With privacy mode on the alert only carries a pseudonym, which matches no
  // row in the network view: look the live process up by PID instead.
  const redacted = /^process_[0-9a-f]{6}$/.test(alert.process_name ?? "");
  const live = redacted ? get(processes).find((process) => process.pid === alert.pid) : undefined;
  focusNetworkRequest.set(live?.name ?? alert.process_name ?? "");
}

export function askAiAboutNetworkAlert(alert: NetworkAlert): void {
  const localizedRule = formatLocalizedLabel(alert.rule_name);
  const localizedMessage = formatNetworkAlertMessage(alert);
  const localizedDetails = formatNetworkAlertDetails(alert);
  const prompt = [
    `Analiza esta alerta de red y explícala en español:`,
    `Regla: ${localizedRule}`,
    `Severidad: ${alert.severity}`,
    `Mensaje: ${localizedMessage}`,
    alert.process_name ? `Proceso: ${alert.process_name}` : null,
    alert.pid != null ? `PID: ${alert.pid}` : null,
    alert.destination ? `Destino: ${alert.destination}` : null,
    alert.bandwidth_mbps != null ? `Bandwidth: ${alert.bandwidth_mbps.toFixed(2)} Mbps` : null,
    alert.connection_count != null ? `Conexiones: ${alert.connection_count}` : null,
    localizedDetails ? `Detalles: ${localizedDetails}` : null,
  ].filter(Boolean).join("\n");

  askAiRequest.set(prompt);
}

export function matchesNetworkAlertFilter(alert: NetworkAlert, filter: NetworkAlertHistoryFilter): boolean {
  if (filter.severity !== "all" && alert.severity !== filter.severity) return false;
  const query = filter.query.trim().toLowerCase();
  if (!query) return true;
  return [
    formatLocalizedLabel(alert.rule_name),
    formatNetworkAlertMessage(alert),
    alert.process_name ?? "",
    alert.destination ?? "",
    formatNetworkAlertDetails(alert),
  ].some((part) => part.toLowerCase().includes(query));
}

export type { NetworkAlertSeverityFilter };

export function _resetAlerts(): void {
  alertRules.set([]);
  firedAlerts.set([]);
  dynamicAlerts.set([]);
  networkAlerts.set([]);
  networkAlertFilter.set({ severity: "all", query: "" });
  smartAlerts.set([]);
  lastFired.clear();
  alertId = 0;
  lastSmartCheck = 0;
  smartAnomalyLog.clear();
  smartAnomalyInFlight.clear();
  sustainedHighCpu.clear();
}
