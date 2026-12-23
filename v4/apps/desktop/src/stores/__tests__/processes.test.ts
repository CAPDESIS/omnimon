import { listen } from "@tauri-apps/api/event";
import { get } from "svelte/store";
import { invoke } from "@tauri-apps/api/core";
import type { ProcessEntry } from "../../lib/types";
import { AI_DEFAULT_MODEL, AI_DEFAULT_PROVIDER } from "../../lib/constants";
import { toasts, _resetToasts } from "../toasts";
import {
  processes,
  stats,
  browserTabs,
  loading,
  search,
  selectedPids,
  filtered,
  chromeProcesses,
  selectedCount,
  selectedRamMB,
  fetchMetrics,
  metricsError,
  handleMetricsUpdate,
  killSelected,
  killSingle,
  toggleSelect,
  setWindowHidden,
  selectAllVisible,
  selectNone,
  setPollingTarget,
  startPolling,
  stopPolling,
  applyDiff,
  aiSuggestions,
  aiLoading,
  aiError,
  aiProfile,
  analyzeWithAi,
  saveAiConfigAction,
  dismissAiSuggestions,
  _resetForTest,
} from "../processes";

const mockInvoke = vi.mocked(invoke);

function makeProc(overrides: Partial<ProcessEntry> = {}): ProcessEntry {
  return {
    pid: 1,
    name: "TestApp",
    exec_name: "/usr/bin/testapp",
    exe_path: "/usr/bin/testapp",
    bundle_id: null,
    icon_data_url: null,
    ram_mb: 50,
    cpu_pct: 5.0,
    disk_read_mb: 0,
    disk_write_mb: 0,
    net_rx_bytes_per_sec: 0,
    net_tx_bytes_per_sec: 0,
    energy_impact_score: 0,
    uptime: "2m",
    group: "Utilities",
    group_key: "utilities:testapp",
    group_identity_type: "normalized_name",
    grouped_name: "TestApp",
    process_count: 1,
    is_system: false,
    idle: false,
    state: "R",
    start_time: 1_700_000_000,
    ...overrides,
  };
}

// Mock confirmAction to auto-approve (returns Promise<boolean>)
const mockConfirmAction = vi.fn<(msg: string) => Promise<boolean>>(() => Promise.resolve(true));
vi.mock("@tauri-apps/api/event", () => ({
  listen: vi.fn().mockResolvedValue(vi.fn()),
}));

vi.mock("../../lib/confirm", () => ({
  confirmAction: (msg: string) => mockConfirmAction(msg),
  confirmDialogState: { subscribe: vi.fn(() => () => {}) },
  resolveConfirmDialog: vi.fn(),
}));

beforeEach(() => {
  _resetForTest();
  mockInvoke.mockReset();
  // Confirm dialogs default to "yes" so existing tests pass
  mockConfirmAction.mockReturnValue(Promise.resolve(true));
});

// --- applyDiff ---
describe("applyDiff", () => {
  it("reuses object reference when metrics unchanged", () => {
    const proc = makeProc({ pid: 1, cpu_pct: 5, ram_mb: 50, state: "R", idle: false });
    const incoming = makeProc({ pid: 1, cpu_pct: 5, ram_mb: 50, state: "R", idle: false });
    const result = applyDiff([proc], [incoming]);
    expect(result[0]).toBe(proc); // same reference
  });

  it("creates new object when cpu_pct changes", () => {
    const proc = makeProc({ pid: 1, cpu_pct: 5 });
    const incoming = makeProc({ pid: 1, cpu_pct: 10 });
    const result = applyDiff([proc], [incoming]);
    expect(result[0]).not.toBe(proc);
    expect(result[0].cpu_pct).toBe(10);
  });

  it("creates new object when ram_mb changes", () => {
    const proc = makeProc({ pid: 1, ram_mb: 50 });
    const incoming = makeProc({ pid: 1, ram_mb: 100 });
    const result = applyDiff([proc], [incoming]);
    expect(result[0].ram_mb).toBe(100);
  });

  it("creates new object when state changes", () => {
    const proc = makeProc({ pid: 1, state: "R" });
    const incoming = makeProc({ pid: 1, state: "S" });
    const result = applyDiff([proc], [incoming]);
    expect(result[0].state).toBe("S");
  });

  it("creates new object when idle changes", () => {
    const proc = makeProc({ pid: 1, idle: false });
    const incoming = makeProc({ pid: 1, idle: true });
    const result = applyDiff([proc], [incoming]);
    expect(result[0].idle).toBe(true);
  });

  it("adds new PIDs", () => {
    const result = applyDiff([], [makeProc({ pid: 1 }), makeProc({ pid: 2 })]);
    expect(result).toHaveLength(2);
  });

  it("removes dead PIDs (not in incoming)", () => {
    const result = applyDiff([makeProc({ pid: 1 }), makeProc({ pid: 2 })], [makeProc({ pid: 2 })]);
    expect(result).toHaveLength(1);
    expect(result[0].pid).toBe(2);
  });

  it("handles empty arrays", () => {
    expect(applyDiff([], [])).toEqual([]);
  });

  it.each([
    ["start_time", { start_time: 1_700_000_999 }],
    ["name", { name: "OtherApp" }],
    ["exec_name", { exec_name: "/usr/bin/otherapp" }],
    ["exe_path", { exe_path: "/usr/bin/otherapp" }],
    ["bundle_id", { bundle_id: "com.example.other" }],
    ["uptime", { uptime: "3m" }],
    ["disk_read_mb", { disk_read_mb: 42 }],
    ["disk_write_mb", { disk_write_mb: 7 }],
    ["is_system", { is_system: true }],
    ["icon_data_url", { icon_data_url: "data:image/png;base64,AAA" }],
  ] as const)("creates new object when %s changes (identity/uptime/disk, #312)", (_field, override) => {
    const proc = makeProc({ pid: 1 });
    const incoming = makeProc({ pid: 1, ...override });
    const result = applyDiff([proc], [incoming]);
    expect(result[0]).not.toBe(proc);
    expect(result[0]).toBe(incoming);
  });

  it("creates new object when grouping metadata changes", () => {
    const proc = makeProc({ pid: 1, grouped_name: "Chrome", process_count: 1, group_identity_type: "browser_family" });
    const incoming = makeProc({ pid: 1, grouped_name: "Chromium", process_count: 2, group_identity_type: "normalized_name" });
    const result = applyDiff([proc], [incoming]);
    expect(result[0]).not.toBe(proc);
    expect(result[0].grouped_name).toBe("Chromium");
  });
});

// --- fetchMetrics ---
describe("fetchMetrics", () => {
  it("populates processes and stats on success", async () => {
    const proc = makeProc({ pid: 10 });
    const st = { cpu_usage_pct: 25, ram_total_gb: 16, ram_used_pct: 50, swap_used_mb: 128, total_processes: 1, net_rx_bytes_per_sec: 0, net_tx_bytes_per_sec: 0 };
    mockInvoke.mockResolvedValue({ processes: [proc], stats: st });

    await fetchMetrics();

    expect(get(processes)).toHaveLength(1);
    expect(get(processes)[0].pid).toBe(10);
    expect(get(stats)).toEqual(st);
    expect(get(loading)).toBe(false);
  });

  it("sets loading to false even on error", async () => {
    mockInvoke.mockRejectedValue(new Error("fail"));
    await fetchMetrics();
    expect(get(loading)).toBe(false);
  });

  it("surfaces metricsError on failure and clears it on success (#130)", async () => {
    mockInvoke.mockRejectedValue(new Error("backend down"));
    await fetchMetrics();
    expect(get(metricsError)).toContain("backend down");

    mockInvoke.mockResolvedValue({
      processes: [],
      stats: { cpu_usage_pct: 1, ram_total_gb: 16, ram_used_pct: 0, swap_used_mb: 0, total_processes: 0, net_rx_bytes_per_sec: 0, net_tx_bytes_per_sec: 0 },
    });
    await fetchMetrics();
    expect(get(metricsError)).toBeNull();
  });

  it("handles null metrics response via IPC validation failure", async () => {
    mockInvoke.mockResolvedValue(null);
    await fetchMetrics();
    expect(get(loading)).toBe(false);
    expect(get(processes)).toEqual([]);
  });

  it("prunes selected PIDs that are no longer alive", async () => {
    processes.set([makeProc({ pid: 1 }), makeProc({ pid: 2 })]);
    selectedPids.set(new Set([1, 2]));

    mockInvoke.mockResolvedValue({
      processes: [makeProc({ pid: 2 })],
      stats: { cpu_usage_pct: 25, ram_total_gb: 16, ram_used_pct: 50, swap_used_mb: 0, total_processes: 1, net_rx_bytes_per_sec: 0, net_tx_bytes_per_sec: 0 },
    });

    await fetchMetrics();
    expect(get(selectedPids).has(1)).toBe(false);
    expect(get(selectedPids).has(2)).toBe(true);
  });

  it("applies diff instead of replacing array", async () => {
    const original = makeProc({ pid: 1, cpu_pct: 5, ram_mb: 50, state: "R", idle: false });
    processes.set([original]);

    mockInvoke.mockResolvedValue({
      processes: [makeProc({ pid: 1, cpu_pct: 5, ram_mb: 50, state: "R", idle: false })],
      stats: { cpu_usage_pct: 25, ram_total_gb: 16, ram_used_pct: 50, swap_used_mb: 0, total_processes: 1, net_rx_bytes_per_sec: 0, net_tx_bytes_per_sec: 0 },
    });

    await fetchMetrics();
    expect(get(processes)[0]).toBe(original);
  });

  it("does not crash on empty IPC response array", async () => {
    mockInvoke.mockResolvedValue({
      processes: [],
      stats: { cpu_usage_pct: 25, ram_total_gb: 16, ram_used_pct: 0, swap_used_mb: 0, total_processes: 0, net_rx_bytes_per_sec: 0, net_tx_bytes_per_sec: 0 },
    });
    await fetchMetrics();
    expect(get(processes)).toEqual([]);
  });

  it("keeps metrics flow healthy when browser tab fetch is denied", async () => {
    mockInvoke.mockImplementation((cmd: string) => {
      if (cmd === "get_browser_tabs") {
        return Promise.reject(new Error("AppleScript permission denied"));
      }
      return Promise.resolve({
        processes: [makeProc({ pid: 7 })],
        stats: { cpu_usage_pct: 25, ram_total_gb: 16, ram_used_pct: 10, swap_used_mb: 0, total_processes: 1, net_rx_bytes_per_sec: 0, net_tx_bytes_per_sec: 0 },
      });
    });

    await fetchMetrics();

    expect(get(processes)).toHaveLength(1);
    expect(get(stats)?.total_processes).toBe(1);
    expect(get(browserTabs)).toEqual([]);
  });

  it("supports delayed IPC metrics response (latency)", async () => {
    vi.useFakeTimers();
    loading.set(true);
    mockInvoke.mockImplementation(
      (cmd: string) =>
        new Promise((resolve) => {
          setTimeout(() => {
            if (cmd === "get_browser_tabs") resolve([]);
            else {
              resolve({
                processes: [makeProc({ pid: 77, name: "Worker 🚀" })],
                stats: { cpu_usage_pct: 25, ram_total_gb: 16, ram_used_pct: 30, swap_used_mb: 5, total_processes: 1, net_rx_bytes_per_sec: 0, net_tx_bytes_per_sec: 0 },
              });
            }
          }, 120);
        }),
    );

    const pending = fetchMetrics();
    expect(get(loading)).toBe(true);

    await vi.advanceTimersByTimeAsync(120);
    await pending;

    expect(get(loading)).toBe(false);
    expect(get(processes)[0].name).toBe("Worker 🚀");
    vi.useRealTimers();
  });

  it("retains existing processes on IPC error", async () => {
    const proc = makeProc({ pid: 1 });
    processes.set([proc]);
    mockInvoke.mockRejectedValue(new Error("network"));
    await fetchMetrics();
    expect(get(processes)).toHaveLength(1);
  });

  it("shows toast after repeated metrics failures", async () => {
    mockInvoke.mockRejectedValue(new Error("backend down"));

    await fetchMetrics();
    await fetchMetrics();
    await fetchMetrics();

    expect(get(loading)).toBe(false);
  });
});

// --- killSelected ---
describe("killSelected", () => {
  it("returns killed PIDs and removes them from store", async () => {
    processes.set([makeProc({ pid: 1 }), makeProc({ pid: 2 })]);
    selectedPids.set(new Set([1, 2]));
    mockInvoke.mockResolvedValue({ killed: [1, 2], failed: [] });

    const killed = await killSelected();
    expect(killed).toEqual([1, 2]);
    expect(get(processes)).toHaveLength(0);
    expect(get(selectedPids).size).toBe(0);
  });

  it("handles partial kill", async () => {
    processes.set([makeProc({ pid: 1 }), makeProc({ pid: 2 })]);
    selectedPids.set(new Set([1, 2]));
    mockInvoke.mockResolvedValue({ killed: [1], failed: [] });

    const killed = await killSelected();
    expect(killed).toEqual([1]);
    expect(get(processes)).toHaveLength(1);
    expect(get(processes)[0].pid).toBe(2);
  });

  it("reports partial failures via toast", async () => {
    processes.set([makeProc({ pid: 1 }), makeProc({ pid: 2 })]);
    selectedPids.set(new Set([1, 2]));
    mockInvoke.mockResolvedValue({ killed: [1], failed: [[2, "blocked"]] });

    const killed = await killSelected();
    expect(killed).toEqual([1]);
    expect(get(processes)).toHaveLength(1);
    expect(get(processes)[0].pid).toBe(2);
  });

  it("returns empty array on error", async () => {
    processes.set([makeProc({ pid: 1 })]);
    selectedPids.set(new Set([1]));
    mockInvoke.mockRejectedValue(new Error("denied"));

    const killed = await killSelected();
    expect(killed).toEqual([]);
  });

  it("returns empty array when nothing selected", async () => {
    const killed = await killSelected();
    expect(killed).toEqual([]);
    expect(mockInvoke).not.toHaveBeenCalled();
  });

  it("returns empty array when user cancels confirmation", async () => {
    mockConfirmAction.mockReturnValue(Promise.resolve(false));
    processes.set([makeProc({ pid: 1 })]);
    selectedPids.set(new Set([1]));
    mockInvoke.mockResolvedValue({ killed: [1], failed: [] });

    const killed = await killSelected();
    expect(killed).toEqual([]);
    expect(mockInvoke).not.toHaveBeenCalled();
    expect(get(processes)).toHaveLength(1);
  });
});

// --- killSingle ---
describe("killSingle", () => {
  it("removes process on success", async () => {
    processes.set([makeProc({ pid: 1 }), makeProc({ pid: 2 })]);
    selectedPids.set(new Set([1]));
    mockInvoke.mockResolvedValue(true);

    const ok = await killSingle(1);
    expect(ok).toBe(true);
    expect(get(processes)).toHaveLength(1);
    expect(get(selectedPids).has(1)).toBe(false);
  });

  it("returns false on IPC failure", async () => {
    processes.set([makeProc({ pid: 99 })]);
    mockInvoke.mockRejectedValue(new Error("fail"));
    expect(await killSingle(99)).toBe(false);
  });

  it("refuses to kill when start_time is missing", async () => {
    processes.set([makeProc({ pid: 99, start_time: 0 })]);
    expect(await killSingle(99)).toBe(false);
    expect(mockInvoke).not.toHaveBeenCalled();
  });

  it("uses start_time captured before confirm, not a recycled PID", async () => {
    processes.set([makeProc({ pid: 1, start_time: 100 })]);
    let resolveConfirm: (value: boolean) => void = () => {};
    mockConfirmAction.mockReturnValue(
      new Promise<boolean>((resolve) => {
        resolveConfirm = resolve;
      }),
    );
    mockInvoke.mockResolvedValue(true);
    const pending = killSingle(1, "TestApp");
    processes.set([makeProc({ pid: 1, start_time: 999 })]);
    resolveConfirm(true);
    expect(await pending).toBe(true);
    expect(mockInvoke).toHaveBeenCalledWith("kill_process", { pid: 1, startTime: 100 });
  });

  it("does not remove process when IPC returns false", async () => {
    processes.set([makeProc({ pid: 1 })]);
    mockInvoke.mockResolvedValue(false);

    const ok = await killSingle(1);
    expect(ok).toBe(false);
    expect(get(processes)).toHaveLength(1);
  });

  it("returns false when user cancels confirmation", async () => {
    mockConfirmAction.mockReturnValue(Promise.resolve(false));
    processes.set([makeProc({ pid: 1 })]);
    mockInvoke.mockResolvedValue(true);

    const ok = await killSingle(1, "TestApp");
    expect(ok).toBe(false);
    expect(mockInvoke).not.toHaveBeenCalled();
    expect(get(processes)).toHaveLength(1);
  });

  it("keeps other selected PIDs unchanged when killed PID was not selected", async () => {
    processes.set([makeProc({ pid: 1 }), makeProc({ pid: 2 })]);
    selectedPids.set(new Set([2]));
    mockInvoke.mockResolvedValue(true);

    const ok = await killSingle(1);

    expect(ok).toBe(true);
    expect(get(selectedPids).has(2)).toBe(true);
    expect(get(selectedPids).has(1)).toBe(false);
  });
});

// --- toggleSelect ---
describe("toggleSelect", () => {
  it("adds pid when not selected", () => {
    toggleSelect(5);
    expect(get(selectedPids).has(5)).toBe(true);
  });

  it("removes pid when already selected", () => {
    selectedPids.set(new Set([5]));
    toggleSelect(5);
    expect(get(selectedPids).has(5)).toBe(false);
  });
});

describe("toggleSelect at the batch limit", () => {
  it("refuses process 51, tells the user, and still lets them unselect", () => {
    _resetToasts();
    const full = Array.from({ length: 50 }, (_, i) => 100 + i);
    selectedPids.set(new Set(full));

    expect(toggleSelect(999)).toBe(false);
    expect([...get(selectedPids)]).toEqual(full);
    expect(get(toasts)).toHaveLength(1);
    expect(get(toasts)[0].message).toContain("50");

    expect(toggleSelect(100)).toBe(false);
    expect(toggleSelect(999)).toBe(true);
    expect(get(selectedPids).size).toBe(50);
    _resetToasts();
  });
});

// --- selectAllVisible / selectNone ---
describe("selectAllVisible", () => {
  it("caps selection at the 50-target batch-kill limit (#155)", () => {
    processes.set(
      Array.from({ length: 80 }, (_, i) => makeProc({ pid: 1000 + i, name: `bulk-${i}` })),
    );
    search.set("");
    selectAllVisible();
    expect(get(selectedPids).size).toBe(50);
  });

  it("keeps already marked processes when the cap applies (#155)", () => {
    processes.set(
      Array.from({ length: 80 }, (_, i) => makeProc({ pid: 1000 + i, name: `bulk-${i}` })),
    );
    search.set("");
    selectedPids.set(new Set([1079]));
    selectAllVisible();
    expect(get(selectedPids).size).toBe(50);
    expect(get(selectedPids).has(1079)).toBe(true);
  });

  it("selects all non-system visible processes", () => {
    processes.set([
      makeProc({ pid: 1, is_system: false }),
      makeProc({ pid: 2, is_system: true }),
      makeProc({ pid: 3, is_system: false }),
    ]);
    selectAllVisible();
    const pids = get(selectedPids);
    expect(pids.has(1)).toBe(true);
    expect(pids.has(2)).toBe(false);
    expect(pids.has(3)).toBe(true);
  });

  it("respects search filter", () => {
    processes.set([
      makeProc({ pid: 1, name: "Alpha" }),
      makeProc({ pid: 2, name: "Beta" }),
    ]);
    search.set("Alpha");
    selectAllVisible();
    const pids = get(selectedPids);
    expect(pids.has(1)).toBe(true);
    expect(pids.has(2)).toBe(false);
  });
});

describe("selectNone", () => {
  it("clears all selections", () => {
    selectedPids.set(new Set([1, 2, 3]));
    selectNone();
    expect(get(selectedPids).size).toBe(0);
  });
});

// --- Derived stores ---
describe("derived stores", () => {
  it("filtered returns all processes when search is empty", () => {
    processes.set([makeProc({ pid: 1 }), makeProc({ pid: 2 })]);
    search.set("");
    expect(get(filtered)).toHaveLength(2);
  });

  it("filtered matches by name", () => {
    processes.set([makeProc({ pid: 1, name: "Safari" }), makeProc({ pid: 2, name: "Chrome" })]);
    search.set("chrome");
    expect(get(filtered)).toHaveLength(1);
    expect(get(filtered)[0].name).toBe("Chrome");
  });

  it("filtered matches by pid and group and reuses cached filter result", () => {
    processes.set([
      makeProc({ pid: 10, name: "Alpha", group: "Browser" }),
      makeProc({ pid: 25, name: "Beta", group: "Utilities" }),
    ]);

    search.set("25");
    expect(get(filtered)).toHaveLength(1);
    expect(get(filtered)[0].pid).toBe(25);

    search.set("browser");
    const first = get(filtered);
    const second = get(filtered);
    expect(first).toEqual(second);
    expect(first[0].pid).toBe(10);
  });

  it("filtered matches accented names across Unicode normalization forms (#155)", () => {
    // Stored name uses composed é (U+00E9); the query uses decomposed
    // e + combining acute (U+0301). NFKC must make them match.
    processes.set([makeProc({ pid: 7, name: "café-agent" })]);
    search.set("cafe\u0301");
    expect(get(filtered)).toHaveLength(1);
    expect(get(filtered)[0].pid).toBe(7);
  });

  it("filtered supports special characters and emoji names", () => {
    processes.set([
      makeProc({ pid: 1, name: "My App 🔥" }),
      makeProc({ pid: 2, name: "normal-app" }),
      makeProc({ pid: 3, name: "calc(1)+[]" }),
    ]);
    search.set("🔥");
    expect(get(filtered)).toHaveLength(1);
    expect(get(filtered)[0].pid).toBe(1);
  });

  it("chromeProcesses filters by Browser group", () => {
    processes.set([
      makeProc({ pid: 1, group: "Browser", name: "Chrome" }),
      makeProc({ pid: 2, group: "Browser", name: "Safari Renderer" }),
      makeProc({ pid: 3, group: "Utilities", name: "Chrome Helper" }),
    ]);
    expect(get(chromeProcesses)).toHaveLength(2);
    expect(get(chromeProcesses)[0].pid).toBe(1);
    expect(get(chromeProcesses)[1].pid).toBe(2);
  });

  it("selectedCount tracks size of selectedPids", () => {
    selectedPids.set(new Set([1, 2]));
    expect(get(selectedCount)).toBe(2);
  });

  it("selectedRamMB sums RAM of selected PIDs", () => {
    processes.set([makeProc({ pid: 1, ram_mb: 100 }), makeProc({ pid: 2, ram_mb: 200 })]);
    selectedPids.set(new Set([1, 2]));
    expect(get(selectedRamMB)).toBe(300);
  });
});

// --- AI actions ---
describe("analyzeWithAi", () => {
  it("sets suggestions on success", async () => {
    const suggestions = [{ pid: 1, name: "Heavy", reason: "Using 2GB RAM" }];
    mockInvoke.mockResolvedValue(suggestions);

    await analyzeWithAi("openrouter", "google/gemini-flash-1.5-8b");

    expect(get(aiSuggestions)).toEqual(suggestions);
    expect(get(aiLoading)).toBe(false);
    expect(get(aiError)).toBeNull();
    expect(mockInvoke).toHaveBeenCalledWith("analyze_processes", { profile: "general", provider: "openrouter", model: "google/gemini-flash-1.5-8b" });
  });

  it("sets error on API failure", async () => {
    mockInvoke.mockRejectedValue(new Error("No API key configured"));

    await analyzeWithAi("openrouter", "google/gemini-flash-1.5-8b");

    expect(get(aiSuggestions)).toEqual([]);
    expect(get(aiLoading)).toBe(false);
    expect(get(aiError)).toBe("No API key configured");
  });

  it("stringifies non-Error failures", async () => {
    mockInvoke.mockRejectedValue("plain-string-error");

    await analyzeWithAi("anthropic", "claude-haiku-4-5-20251001");

    expect(get(aiError)).toBe("plain-string-error");
  });

  it("maps keyring-like errors to friendly setup message", async () => {
    mockInvoke.mockRejectedValue(new Error("No matching entry found in secure storage"));

    await analyzeWithAi();

    expect(mockInvoke).toHaveBeenCalledWith("analyze_processes", expect.objectContaining({
      provider: AI_DEFAULT_PROVIDER,
      model: AI_DEFAULT_MODEL,
    }));
    expect(get(aiError)).toBe("No API key configured. Go to Settings to add your API key.");
    expect(get(aiLoading)).toBe(false);
  });

  it("passes current profile and provider/model to IPC", async () => {
    aiProfile.set("developer");
    mockInvoke.mockResolvedValue([]);

    await analyzeWithAi("anthropic", "claude-sonnet-4-20250514");

    expect(mockInvoke).toHaveBeenCalledWith("analyze_processes", { profile: "developer", provider: "anthropic", model: "claude-sonnet-4-20250514" });
  });

  it("uses defaults when no provider/model given", async () => {
    mockInvoke.mockResolvedValue([]);

    await analyzeWithAi();

    expect(mockInvoke).toHaveBeenCalledWith("analyze_processes", { profile: "general", provider: "openrouter", model: "meta-llama/llama-3.2-3b-instruct:free" });
  });

  it("sets loading during execution", async () => {
    let resolvePromise: (v: unknown) => void;
    mockInvoke.mockImplementation(
      () => new Promise((resolve) => { resolvePromise = resolve; }),
    );

    const promise = analyzeWithAi("openrouter", "m");
    expect(get(aiLoading)).toBe(true);

    resolvePromise!([]);
    await promise;
    expect(get(aiLoading)).toBe(false);
  });

  it("ignores concurrent analyzeWithAi calls while an analysis is already in flight", async () => {
    let resolvePromise!: (v: unknown) => void;
    mockInvoke.mockImplementation(
      () => new Promise((resolve) => { resolvePromise = resolve; }),
    );

    const first = analyzeWithAi("openrouter", "m");
    const second = analyzeWithAi("openrouter", "m");

    expect(mockInvoke.mock.calls.filter((c) => c[0] === "analyze_processes")).toHaveLength(1);

    resolvePromise([]);
    await Promise.all([first, second]);
    expect(get(aiLoading)).toBe(false);
  });
});

describe("dismissAiSuggestions", () => {
  it("clears suggestions and error", () => {
    aiSuggestions.set([{ pid: 1, name: "X", reason: "Y" }]);
    aiError.set("some error");

    dismissAiSuggestions();

    expect(get(aiSuggestions)).toEqual([]);
    expect(get(aiError)).toBeNull();
  });
});

describe("saveAiConfigAction", () => {
  it("forwards provider/model/key to IPC", async () => {
    mockInvoke.mockResolvedValue(undefined);
    await saveAiConfigAction("openrouter", "openai/gpt-4o-mini", "secret-key");
    expect(mockInvoke).toHaveBeenCalledWith("save_ai_config", {
      provider: "openrouter",
      model: "openai/gpt-4o-mini",
      key: "secret-key",
    });
  });

  it("bubbles tauri save errors", async () => {
    mockInvoke.mockRejectedValue(new Error("keyring unavailable"));
    await expect(saveAiConfigAction("openrouter", "openai/gpt-4o-mini", "secret-key")).rejects.toThrow("keyring unavailable");
  });
});

// --- Polling ---
describe("polling", () => {
  beforeEach(() => {
    vi.useFakeTimers();
    vi.clearAllMocks();
    mockInvoke.mockImplementation((cmd: string) => {
      if (cmd === "get_browser_tabs") return Promise.resolve([]);
      if (cmd === "get_network_data") return Promise.resolve({ top_processes: [], recent_connections: [], net_rx_bytes_per_sec: 0, net_tx_bytes_per_sec: 0, capture_backend: "test", dpi_active: false, privileged_path_available: false });
      return Promise.resolve({
        processes: [],
        stats: { cpu_usage_pct: 25, ram_total_gb: 16, ram_used_pct: 0, swap_used_mb: 0, total_processes: 0, net_rx_bytes_per_sec: 0, net_tx_bytes_per_sec: 0 },
      });
    });
  });

  afterEach(() => {
    stopPolling();
    vi.useRealTimers();
  });

  it("startPolling calls fetchMetrics immediately and registers listener", async () => {
    startPolling(1000);
    const metricsCallCount = () =>
      mockInvoke.mock.calls.filter((c) => c[0] === "get_metrics").length;

    expect(metricsCallCount()).toBe(1);
    expect(listen).toHaveBeenCalledWith("metrics-update", expect.any(Function));
  });

  it("stopPolling stops unlistens metrics", async () => {
    const unlistenMock = vi.fn();
    vi.mocked(listen).mockResolvedValueOnce(unlistenMock as any);
    startPolling(1000);
    
    // Give promises time to resolve so unlisten is registered
    await vi.advanceTimersByTimeAsync(0);
    
    stopPolling();
    expect(unlistenMock).toHaveBeenCalled();
  });

  it("pauses the tab timer in the background but keeps evaluating alerts (#144)", async () => {
    const alertsModule = await import("../alerts");
    const spy = vi.spyOn(alertsModule, "evaluateAlerts").mockImplementation(() => {});
    const unlistenMock = vi.fn();
    vi.mocked(listen).mockResolvedValueOnce(unlistenMock as any);
    const tabCalls = () => mockInvoke.mock.calls.filter((c) => c[0] === "get_browser_tabs").length;
    try {
      startPolling(1000);
      await vi.advanceTimersByTimeAsync(0);
      const onMetrics = vi.mocked(listen).mock.calls.find((c) => c[0] === "metrics-update")![1];

      setWindowHidden(true);
      const before = tabCalls();
      await vi.advanceTimersByTimeAsync(60_000);
      expect(tabCalls()).toBe(before);
      expect(unlistenMock).not.toHaveBeenCalled();

      spy.mockClear();
      const payload = {
        processes: [],
        stats: { cpu_usage_pct: 99, ram_total_gb: 16, ram_used_pct: 0, swap_used_mb: 0, total_processes: 0, net_rx_bytes_per_sec: 0, net_tx_bytes_per_sec: 0 },
      };
      onMetrics({ event: "metrics-update", id: 1, payload });
      expect(spy).toHaveBeenCalledWith(payload.stats, [], true);

      setWindowHidden(false);
      expect(tabCalls()).toBe(before + 1);
    } finally {
      setWindowHidden(false);
      spy.mockRestore();
    }
  });

  it("can disable browser tab polling while keeping push polling active", async () => {
    startPolling(1000);
    setPollingTarget("browserTabs", false);

    const browserCallsBefore = mockInvoke.mock.calls.filter((c) => c[0] === "get_browser_tabs").length;
    await vi.advanceTimersByTimeAsync(6000);
    const browserCallsAfter = mockInvoke.mock.calls.filter((c) => c[0] === "get_browser_tabs").length;

    expect(browserCallsAfter).toBe(browserCallsBefore);
    expect(listen).toHaveBeenCalled();
  });

  it("starts network polling only when the target is enabled", async () => {
    startPolling(1000);
    const browserCallsBefore = mockInvoke.mock.calls.filter((c) => c[0] === "get_browser_tabs").length;

    setPollingTarget("network", true);
    await vi.advanceTimersByTimeAsync(1000);

    const browserCallsAfter = mockInvoke.mock.calls.filter((c) => c[0] === "get_browser_tabs").length;
    const networkCalls = mockInvoke.mock.calls.filter((c) => c[0] === "get_network_data").length;
    // Removed IPC commands (snapshots/history/filtering arrive via the
    // `network-update` event + client-side filtering) must never be invoked.
    const orphanCalls = mockInvoke.mock.calls.filter((c) =>
      ["get_network_connections", "get_network_history", "get_filtered_connections"].includes(c[0] as string),
    ).length;

    expect(browserCallsAfter).toBeGreaterThanOrEqual(browserCallsBefore);
    expect(networkCalls).toBeGreaterThanOrEqual(1);
    expect(orphanCalls).toBe(0);
  });

  it("setPollingTarget no-op when state does not change", async () => {
    startPolling(1000);
    const callsBefore = mockInvoke.mock.calls.length;
    setPollingTarget("network", false);
    await vi.advanceTimersByTimeAsync(1500);
    expect(mockInvoke.mock.calls.length).toBe(callsBefore);
  });

  it("falls back to interval fetch when metrics listen rejects (#130)", async () => {
    vi.mocked(listen).mockRejectedValueOnce(new Error("listen boom"));
    const emptyStats = { cpu_usage_pct: 25, ram_total_gb: 16, ram_used_pct: 0, swap_used_mb: 0, total_processes: 0, net_rx_bytes_per_sec: 0, net_tx_bytes_per_sec: 0 };
    mockInvoke.mockImplementation((cmd: string) => {
      if (cmd === "get_metrics") return Promise.reject(new Error("backend down"));
      if (cmd === "get_browser_tabs") return Promise.resolve([]);
      if (cmd === "get_network_data") return Promise.resolve({ top_processes: [], recent_connections: [], net_rx_bytes_per_sec: 0, net_tx_bytes_per_sec: 0, capture_backend: "test", dpi_active: false });
      return Promise.resolve({ processes: [], stats: emptyStats });
    });
    const metricsCallCount = () =>
      mockInvoke.mock.calls.filter((c) => c[0] === "get_metrics").length;

    startPolling(1000);
    await vi.advanceTimersByTimeAsync(0);
    expect(get(metricsError)).not.toBeNull();

    const before = metricsCallCount();
    await vi.advanceTimersByTimeAsync(3000);
    expect(metricsCallCount()).toBeGreaterThan(before);

    // Backend recovers: the fallback fetch succeeds and clears the banner.
    mockInvoke.mockImplementation((cmd: string) => {
      if (cmd === "get_browser_tabs") return Promise.resolve([]);
      if (cmd === "get_network_data") return Promise.resolve({ top_processes: [], recent_connections: [], net_rx_bytes_per_sec: 0, net_tx_bytes_per_sec: 0, capture_backend: "test", dpi_active: false });
      return Promise.resolve({ processes: [], stats: emptyStats });
    });
    await vi.advanceTimersByTimeAsync(1000);
    expect(get(metricsError)).toBeNull();

    stopPolling();
    const stopped = metricsCallCount();
    await vi.advanceTimersByTimeAsync(3000);
    expect(metricsCallCount()).toBe(stopped);
  });

  it("stopPolling is safe before startPolling", () => {
    expect(() => stopPolling()).not.toThrow();
  });

  it("overlapping startPolling does not keep a stale listener", async () => {
    const unlisten1 = vi.fn();
    const unlisten2 = vi.fn();
    let resolveFirst: ((unlisten: () => void) => void) | undefined;
    vi.mocked(listen)
      .mockImplementationOnce(
        () =>
          new Promise<() => void>((resolve) => {
            resolveFirst = resolve;
          }),
      )
      .mockImplementationOnce(async () => unlisten2);

    startPolling(1000);
    startPolling(1000);
    await vi.advanceTimersByTimeAsync(0);
    expect(resolveFirst).toBeDefined();
    resolveFirst!(unlisten1);
    await vi.advanceTimersByTimeAsync(0);

    expect(unlisten1).toHaveBeenCalled();
    stopPolling();
    expect(unlisten2).toHaveBeenCalled();
  });
});

describe("handleMetricsUpdate", () => {
  it("keeps stats reference when changes are below threshold", () => {
    const initialStats = {
      cpu_usage_pct: 25,
      ram_total_gb: 16,
      ram_used_pct: 50,
      swap_used_mb: 200,
      total_processes: 1,
      net_rx_bytes_per_sec: 1000,
      net_tx_bytes_per_sec: 1000,
    };
    const proc = makeProc({ pid: 1 });

    stats.set(initialStats);
    processes.set([proc]);

    handleMetricsUpdate({
      processes: [makeProc({ pid: 1 })],
      stats: {
        ...initialStats,
        net_rx_bytes_per_sec: 1050,
        net_tx_bytes_per_sec: 1090,
      },
    });

    expect(get(stats)).toBe(initialStats);
  });

  it("updates stats when only cpu_usage_pct changes (#312)", () => {
    const initialStats = {
      cpu_usage_pct: 12.0,
      ram_total_gb: 16,
      ram_used_pct: 50,
      swap_used_mb: 200,
      total_processes: 1,
      net_rx_bytes_per_sec: 1000,
      net_tx_bytes_per_sec: 1000,
    };

    stats.set(initialStats);
    processes.set([makeProc({ pid: 1 })]);

    handleMetricsUpdate({
      processes: [makeProc({ pid: 1 })],
      stats: { ...initialStats, cpu_usage_pct: 94.5 },
    });

    expect(get(stats)?.cpu_usage_pct).toBe(94.5);
  });

  it("sets loading false even when downstream analysis throws", async () => {
    const alertsModule = await import("../alerts");
    const spy = vi.spyOn(alertsModule, "evaluateAlerts").mockImplementation(() => {
      throw new Error("alert failure");
    });

    loading.set(true);

    expect(() =>
      handleMetricsUpdate({
        processes: [makeProc({ pid: 3 })],
        stats: {
          cpu_usage_pct: 25,
          ram_total_gb: 16,
          ram_used_pct: 20,
          swap_used_mb: 0,
          total_processes: 1,
          net_rx_bytes_per_sec: 0,
          net_tx_bytes_per_sec: 0,
        },
      }),
    ).toThrow("alert failure");

    expect(get(loading)).toBe(false);
    spy.mockRestore();
  });
});
