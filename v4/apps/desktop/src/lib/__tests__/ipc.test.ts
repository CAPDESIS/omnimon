import { invoke } from "@tauri-apps/api/core";
import {
  ipcGetMetrics,
  ipcKillProcess,
  ipcKillProcesses,
  ipcGetBrowserTabs,
  ipcCloseBrowserTab,
  ipcFocusBrowserTab,
  ipcAnalyzeContext,
  ipcSaveAiConfig,
  ipcCheckApiKey,
  ipcValidateApiKey,
  ipcAnalyzeProcesses,
  ipcGetWindowVisible,
  ipcApplyAiRules,
  ipcAiChat,
  ipcGetNetworkData,
  ipcSetNetworkAlertRules,
  ipcListPlugins,
  ipcInstallPlugin,
  ipcSetPluginEnabled,
  ipcRemovePlugin,
  ipcGetAutomationRules,
  ipcAddAutomationRule,
  ipcRemoveAutomationRule,
  ipcHasCloudKey,
  ipcSaveCloudKey,
  ipcSyncCloud,
  ipcGetAiDailyUsage,
  ipcGetZombieKillerConfig,
  ipcSetZombieKillerConfig,
  ipcListZombieCandidates,
  ipcKillZombie,
  ipcKillAllZombies,
  IPCValidationError,
} from "../ipc";

const mockInvoke = vi.mocked(invoke);

function validProcess(overrides: Record<string, unknown> = {}) {
  return {
    pid: 1,
    name: "test",
    exec_name: "/usr/bin/test",
    exe_path: "/usr/bin/test",
    bundle_id: null,
    icon_data_url: null,
    ram_mb: 10.5,
    cpu_pct: 1.2,
    disk_read_mb: 0,
    disk_write_mb: 0,
    net_rx_bytes_per_sec: 0,
    net_tx_bytes_per_sec: 0,
    energy_impact_score: 0,
    uptime: "1h",
    group: "Utilities",
    group_key: "utilities:test",
    group_identity_type: "normalized_name",
    grouped_name: "test",
    process_count: 1,
    is_system: false,
    idle: false,
    state: "R",
    start_time: 1_700_000_000,
    ...overrides,
  };
}

function validStats(overrides: Record<string, unknown> = {}) {
  return {
    cpu_usage_pct: 25,
    ram_total_gb: 16,
    ram_used_pct: 55.3,
    swap_used_mb: 128,
    total_processes: 300,
    net_rx_bytes_per_sec: 1024,
    net_tx_bytes_per_sec: 512,
    ...overrides,
  };
}

function validMetrics(overrides: Record<string, unknown> = {}) {
  return {
    processes: [validProcess()],
    stats: validStats(),
    ...overrides,
  };
}

function validTab(overrides: Record<string, unknown> = {}) {
  return {
    id: "tab-1",
    title: "Example",
    url: "https://example.com",
    browser: "Chrome",
    ...overrides,
  };
}

function validPluginMetric(overrides: Record<string, unknown> = {}) {
  return {
    name: "cpu_pct",
    label: "CPU %",
    kind: "gauge",
    value: 12.5,
    unit: "%",
    tags: { source: "plugin" },
    ...overrides,
  };
}

function validPlugin(overrides: Record<string, unknown> = {}) {
  return {
    id: "plugin-1",
    name: "Test Plugin",
    file_name: "test.lua",
    enabled: true,
    description: "Collects test metrics",
    version: "1.0.0",
    status: "healthy",
    last_error: null,
    last_run_ms: 1234,
    last_duration_ms: 50,
    metrics: [validPluginMetric()],
    ...overrides,
  };
}

describe("ipcGetMetrics", () => {
  it("returns validated metrics on valid data", async () => {
    mockInvoke.mockResolvedValue(validMetrics());
    const result = await ipcGetMetrics();
    expect(result.processes).toHaveLength(1);
    expect(result.processes[0].pid).toBe(1);
    expect(result.stats.ram_total_gb).toBe(16);
  });

  it("rejects non-finite idleThreshold before invoking", async () => {
    mockInvoke.mockClear();
    await expect(ipcGetMetrics(Number.NaN)).rejects.toThrow(IPCValidationError);
    await expect(ipcGetMetrics(Number.POSITIVE_INFINITY)).rejects.toThrow(IPCValidationError);
    expect(mockInvoke).not.toHaveBeenCalled();
  });

  it("rejects null response", async () => {
    mockInvoke.mockResolvedValue(null);
    await expect(ipcGetMetrics()).rejects.toThrow(IPCValidationError);
  });

  it("rejects non-array processes", async () => {
    mockInvoke.mockResolvedValue(validMetrics({ processes: "not-array" }));
    await expect(ipcGetMetrics()).rejects.toThrow(IPCValidationError);
  });

  it("rejects process with string pid", async () => {
    mockInvoke.mockResolvedValue(validMetrics({ processes: [validProcess({ pid: "abc" })] }));
    await expect(ipcGetMetrics()).rejects.toThrow(IPCValidationError);
  });

  it("rejects process entry that is not an object", async () => {
    mockInvoke.mockResolvedValue(validMetrics({ processes: [null] }));
    await expect(ipcGetMetrics()).rejects.toThrow(IPCValidationError);
  });

  it("rejects process with NaN ram_mb", async () => {
    mockInvoke.mockResolvedValue(validMetrics({ processes: [validProcess({ ram_mb: NaN })] }));
    await expect(ipcGetMetrics()).rejects.toThrow(IPCValidationError);
  });

  it("rejects process with Infinity cpu_pct", async () => {
    mockInvoke.mockResolvedValue(validMetrics({ processes: [validProcess({ cpu_pct: Infinity })] }));
    await expect(ipcGetMetrics()).rejects.toThrow(IPCValidationError);
  });

  it("rejects process with non-boolean is_system", async () => {
    mockInvoke.mockResolvedValue(validMetrics({ processes: [validProcess({ is_system: 1 })] }));
    await expect(ipcGetMetrics()).rejects.toThrow(IPCValidationError);
  });

  it("rejects stats with missing ram_total_gb", async () => {
    const badStats = validStats();
    delete (badStats as Record<string, unknown>).ram_total_gb;
    mockInvoke.mockResolvedValue(validMetrics({ stats: badStats }));
    await expect(ipcGetMetrics()).rejects.toThrow(IPCValidationError);
  });

  it("rejects stats as null", async () => {
    mockInvoke.mockResolvedValue(validMetrics({ stats: null }));
    await expect(ipcGetMetrics()).rejects.toThrow(IPCValidationError);
  });
});

describe("ipcKillProcess", () => {
  it("accepts PIDs above i32 max (u32 on Windows)", async () => {
    mockInvoke.mockResolvedValue(true);
    expect(await ipcKillProcess(0x80000000, 1_700_000_000)).toBe(true);
    expect(mockInvoke).toHaveBeenCalledWith("kill_process", { pid: 0x80000000, startTime: 1_700_000_000 });
  });

  it("rejects PIDs above u32 max", async () => {
    await expect(ipcKillProcess(0x100000000, 1_700_000_000)).rejects.toThrow();
  });

  it("returns true on valid boolean response", async () => {
    mockInvoke.mockResolvedValue(true);
    expect(await ipcKillProcess(42, 1_700_000_000)).toBe(true);
    expect(mockInvoke).toHaveBeenCalledWith("kill_process", { pid: 42, startTime: 1_700_000_000 });
  });

  it("rejects PID-only kills without startTime", async () => {
    mockInvoke.mockClear();
    await expect(ipcKillProcess(42, 0)).rejects.toThrow(IPCValidationError);
    expect(mockInvoke).not.toHaveBeenCalled();
  });

  it("rejects non-boolean response", async () => {
    mockInvoke.mockResolvedValue("yes");
    await expect(ipcKillProcess(42, 1_700_000_000)).rejects.toThrow(IPCValidationError);
  });
});

describe("ipcKillProcesses", () => {
  const t1 = { pid: 1, startTime: 1_700_000_001 };
  const t2 = { pid: 2, startTime: 1_700_000_002 };
  const t3 = { pid: 3, startTime: 1_700_000_003 };

  it("returns KillProcessesResult on valid response", async () => {
    mockInvoke.mockResolvedValue({ killed: [1, 2, 3], failed: [] });
    const result = await ipcKillProcesses([t1, t2, t3]);
    expect(result.killed).toEqual([1, 2, 3]);
    expect(result.failed).toEqual([]);
    expect(mockInvoke).toHaveBeenCalledWith("kill_processes", { targets: [t1, t2, t3] });
  });

  it("returns result with partial failures", async () => {
    mockInvoke.mockResolvedValue({ killed: [1], failed: [[2, "permission denied"]] });
    const result = await ipcKillProcesses([t1, t2]);
    expect(result.killed).toEqual([1]);
    expect(result.failed).toEqual([[2, "permission denied"]]);
  });

  it("accepts an empty batch (aligned with backend Ok empty)", async () => {
    mockInvoke.mockResolvedValue({ killed: [], failed: [] });
    const result = await ipcKillProcesses([]);
    expect(result).toEqual({ killed: [], failed: [] });
    expect(mockInvoke).toHaveBeenCalledWith("kill_processes", { targets: [] });
  });

  it("rejects PID-only arrays (old format)", async () => {
    mockInvoke.mockClear();
    await expect(ipcKillProcesses([1, 2, 3] as unknown as { pid: number; startTime: number }[])).rejects.toThrow(
      IPCValidationError,
    );
    expect(mockInvoke).not.toHaveBeenCalled();
  });

  it("rejects flat array response (old format)", async () => {
    mockInvoke.mockResolvedValue([1, 2, 3]);
    await expect(ipcKillProcesses([t1, t2, t3])).rejects.toThrow(IPCValidationError);
  });

  it("rejects non-object response", async () => {
    mockInvoke.mockResolvedValue(42);
    await expect(ipcKillProcesses([t1])).rejects.toThrow(IPCValidationError);
  });

  it("rejects when killed is not an array", async () => {
    mockInvoke.mockResolvedValue({ killed: "not-array", failed: [] });
    await expect(ipcKillProcesses([t1])).rejects.toThrow(IPCValidationError);
  });

  it("rejects when failed is not an array", async () => {
    mockInvoke.mockResolvedValue({ killed: [], failed: "not-array" });
    await expect(ipcKillProcesses([t1])).rejects.toThrow(IPCValidationError);
  });

  it("rejects killed array containing strings", async () => {
    mockInvoke.mockResolvedValue({ killed: [1, "two"], failed: [] });
    await expect(ipcKillProcesses([t1, t2])).rejects.toThrow(IPCValidationError);
  });

  it("rejects failed entry with wrong tuple shape", async () => {
    mockInvoke.mockResolvedValue({ killed: [], failed: [[1]] });
    await expect(ipcKillProcesses([t1])).rejects.toThrow(IPCValidationError);
  });

  it("rejects failed entry with non-number pid", async () => {
    mockInvoke.mockResolvedValue({ killed: [], failed: [["abc", "error"]] });
    await expect(ipcKillProcesses([t1])).rejects.toThrow(IPCValidationError);
  });

  it("rejects failed entry with non-string reason", async () => {
    mockInvoke.mockResolvedValue({ killed: [], failed: [[1, 42]] });
    await expect(ipcKillProcesses([t1])).rejects.toThrow(IPCValidationError);
  });
});

describe("ipcGetBrowserTabs", () => {
  it("returns validated browser tabs on valid data", async () => {
    mockInvoke.mockResolvedValue([validTab(), validTab({ id: "tab-2", browser: "Safari" })]);

    const result = await ipcGetBrowserTabs();

    expect(result).toHaveLength(2);
    expect(result[0].id).toBe("tab-1");
    expect(result[1].browser).toBe("Safari");
    expect(mockInvoke).toHaveBeenCalledWith("get_browser_tabs");
  });

  it("rejects non-array response", async () => {
    mockInvoke.mockResolvedValue({ id: "bad" });
    await expect(ipcGetBrowserTabs()).rejects.toThrow(IPCValidationError);
  });

  it("rejects invalid tab payload", async () => {
    mockInvoke.mockResolvedValue([validTab({ url: 42 })]);
    await expect(ipcGetBrowserTabs()).rejects.toThrow(IPCValidationError);
  });

  it("rejects tab entry that is not an object", async () => {
    mockInvoke.mockResolvedValue([null]);
    await expect(ipcGetBrowserTabs()).rejects.toThrow(IPCValidationError);
  });

  it("rejects tab with unknown browser name", async () => {
    mockInvoke.mockResolvedValue([validTab({ browser: "Netscape" })]);
    await expect(ipcGetBrowserTabs()).rejects.toThrow(/Unknown browser/);
  });

  it("supports delayed IPC response (latency)", async () => {
    vi.useFakeTimers();
    mockInvoke.mockImplementation(
      () =>
        new Promise((resolve) => {
          setTimeout(() => resolve([validTab({ title: "Slow Tab 🐢" })]), 80);
        }),
    );

    const promise = ipcGetBrowserTabs();
    await vi.advanceTimersByTimeAsync(80);

    await expect(promise).resolves.toEqual([
      expect.objectContaining({ title: "Slow Tab 🐢", browser: "Chrome" }),
    ]);
    vi.useRealTimers();
  });

  it("propagates tauri errors like denied AppleScript permissions", async () => {
    mockInvoke.mockRejectedValue(new Error("AppleScript permission denied by user"));
    await expect(ipcGetBrowserTabs()).rejects.toThrow("AppleScript permission denied by user");
  });
});

describe("ipcCloseBrowserTab", () => {
  it("returns true on valid boolean response", async () => {
    mockInvoke.mockResolvedValue(true);
    await expect(ipcCloseBrowserTab("tab-1", "https://example.com", "Chrome")).resolves.toBe(true);
    expect(mockInvoke).toHaveBeenCalledWith("close_browser_tab", {
      tabId: "tab-1",
      tabUrl: "https://example.com",
      browser: "Chrome",
    });
  });

  it("rejects non-boolean response", async () => {
    mockInvoke.mockResolvedValue("ok");
    await expect(ipcCloseBrowserTab("tab-1", "https://example.com", "Chrome")).rejects.toThrow(IPCValidationError);
  });

  it("propagates close errors like denied AppleScript permissions", async () => {
    mockInvoke.mockRejectedValue(new Error("User denied Automation permission"));
    await expect(ipcCloseBrowserTab("tab-1", "https://example.com", "Safari")).rejects.toThrow(
      "User denied Automation permission",
    );
  });
});

describe("ipcFocusBrowserTab", () => {
  it("returns true on valid boolean response", async () => {
    mockInvoke.mockResolvedValue(true);
    await expect(ipcFocusBrowserTab("tab-1", "https://example.com", "Chrome")).resolves.toBe(true);
    expect(mockInvoke).toHaveBeenCalledWith("focus_browser_tab", {
      tabId: "tab-1",
      tabUrl: "https://example.com",
      browser: "Chrome",
    });
  });

  it("rejects non-boolean response", async () => {
    mockInvoke.mockResolvedValue({ ok: true });
    await expect(ipcFocusBrowserTab("tab-1", "https://example.com", "Chrome")).rejects.toThrow(IPCValidationError);
  });
});

describe("ipcAnalyzeContext", () => {
  it("returns AI text when backend responds with a string", async () => {
    mockInvoke.mockResolvedValue("analysis ready");
    await expect(ipcAnalyzeContext("ctx", "openrouter", "openai/gpt-4o-mini")).resolves.toBe("analysis ready");
  });

  it("rejects non-string payloads", async () => {
    mockInvoke.mockResolvedValue({ reply: "nope" });
    await expect(ipcAnalyzeContext("ctx", "openrouter", "openai/gpt-4o-mini")).rejects.toThrow(IPCValidationError);
  });
});

describe("ipcSaveAiConfig", () => {
  it("calls invoke with correct params", async () => {
    mockInvoke.mockResolvedValue(undefined);
    await ipcSaveAiConfig("openrouter", "gemini-flash", "sk-123");
    expect(mockInvoke).toHaveBeenCalledWith("save_ai_config", {
      provider: "openrouter",
      model: "gemini-flash",
      key: "sk-123",
    });
  });

  it("propagates errors", async () => {
    mockInvoke.mockRejectedValue(new Error("keyring failed"));
    await expect(ipcSaveAiConfig("openrouter", "m", "k")).rejects.toThrow("keyring failed");
  });

  it("propagates tauri transport failures", async () => {
    mockInvoke.mockRejectedValue(new Error("tauri invoke timeout"));
    await expect(ipcSaveAiConfig("openrouter", "openai/gpt-4o-mini", "sk-test")).rejects.toThrow("tauri invoke timeout");
  });
});

describe("ipcValidateApiKey", () => {
  it("returns true on simulated 200 OK", async () => {
    mockInvoke.mockResolvedValue(true);
    await expect(ipcValidateApiKey("openrouter", "sk-fake")).resolves.toBe(true);
    expect(mockInvoke).toHaveBeenCalledWith("validate_api_key", { provider: "openrouter", key: "sk-fake" });
  });

  it("returns false on simulated invalid key", async () => {
    mockInvoke.mockResolvedValue(false);
    await expect(ipcValidateApiKey("openrouter", "bad-key")).resolves.toBe(false);
  });

  it("rejects non-boolean validation payload", async () => {
    mockInvoke.mockResolvedValue({ ok: true });
    await expect(ipcValidateApiKey("openrouter", "sk-fake")).rejects.toThrow(IPCValidationError);
  });

  it("propagates simulated 401 Unauthorized from Tauri", async () => {
    mockInvoke.mockRejectedValue(new Error("401 Unauthorized"));
    await expect(ipcValidateApiKey("openrouter", "sk-fake")).rejects.toThrow("401 Unauthorized");
  });
});

describe("ipcCheckApiKey", () => {
  it("returns boolean state from secure storage", async () => {
    mockInvoke.mockResolvedValue(false);
    await expect(ipcCheckApiKey("openrouter")).resolves.toBe(false);
    expect(mockInvoke).toHaveBeenCalledWith("check_api_key", { provider: "openrouter" });
  });

  it("rejects malformed responses", async () => {
    mockInvoke.mockResolvedValue("present");
    await expect(ipcCheckApiKey("openrouter")).rejects.toThrow(IPCValidationError);
  });
});

describe("ipcAnalyzeProcesses", () => {
  function validSuggestion(overrides: Record<string, unknown> = {}) {
    return { pid: 1, name: "Heavy App", reason: "High memory usage", ...overrides };
  }

  it("returns validated suggestions on valid data", async () => {
    mockInvoke.mockResolvedValue([validSuggestion(), validSuggestion({ pid: 2, name: "Other" })]);
    const result = await ipcAnalyzeProcesses("general", "openrouter", "google/gemini-flash-1.5-8b");
    expect(result).toHaveLength(2);
    expect(result[0].pid).toBe(1);
    expect(result[0].reason).toBe("High memory usage");
    expect(mockInvoke).toHaveBeenCalledWith("analyze_processes", { profile: "general", provider: "openrouter", model: "google/gemini-flash-1.5-8b" });
  });

  it("rejects non-array response", async () => {
    mockInvoke.mockResolvedValue({ suggestions: [] });
    await expect(ipcAnalyzeProcesses("general", "openrouter", "m")).rejects.toThrow(IPCValidationError);
  });

  it("rejects suggestion with missing name", async () => {
    mockInvoke.mockResolvedValue([validSuggestion({ name: 42 })]);
    await expect(ipcAnalyzeProcesses("general", "openrouter", "m")).rejects.toThrow(IPCValidationError);
  });

  it("rejects suggestion with non-numeric pid", async () => {
    mockInvoke.mockResolvedValue([validSuggestion({ pid: "abc" })]);
    await expect(ipcAnalyzeProcesses("general", "openrouter", "m")).rejects.toThrow(IPCValidationError);
  });

  it("rejects suggestion that is not an object", async () => {
    mockInvoke.mockResolvedValue([null]);
    await expect(ipcAnalyzeProcesses("general", "openrouter", "m")).rejects.toThrow(IPCValidationError);
  });

  it("propagates API errors", async () => {
    mockInvoke.mockRejectedValue(new Error("No API key configured"));
    await expect(ipcAnalyzeProcesses("developer", "openrouter", "openai/gpt-4o")).rejects.toThrow("No API key configured");
  });

  it("propagates tauri backend errors", async () => {
    mockInvoke.mockRejectedValue(new Error("AppleScript permission denied"));
    await expect(ipcAnalyzeProcesses("general", "openrouter", "m")).rejects.toThrow("AppleScript permission denied");
  });
});

describe("other IPC helpers", () => {
  it("validates window visibility responses", async () => {
    mockInvoke.mockResolvedValue(true);
    await expect(ipcGetWindowVisible()).resolves.toBe(true);

    mockInvoke.mockResolvedValue("yes");
    await expect(ipcGetWindowVisible()).rejects.toThrow(IPCValidationError);
  });

  it("validates AI rules apply count", async () => {
    mockInvoke.mockResolvedValue(3);
    await expect(ipcApplyAiRules('{"rules":[]}')).resolves.toBe(3);

    mockInvoke.mockResolvedValue(null);
    await expect(ipcApplyAiRules('{"rules":[]}')).rejects.toThrow(IPCValidationError);

    await expect(ipcApplyAiRules("x".repeat(70 * 1024))).rejects.toThrow(IPCValidationError);
  });

  it("validates AI chat responses", async () => {
    mockInvoke.mockResolvedValue({
      reply: "done",
      tool_call: { tool: "kill_process", success: true, details: "kill_process:99:Test" },
    });
    await expect(ipcAiChat("hi", "openrouter", "openai/gpt-4o", [["user", "prev"]])).resolves.toEqual({
      reply: "done",
      tool_call: { tool: "kill_process", success: true, details: "kill_process:99:Test" },
    });

    mockInvoke.mockResolvedValue({ tool_call: null });
    await expect(ipcAiChat("hi", "openrouter", "openai/gpt-4o")).rejects.toThrow(IPCValidationError);
  });

  it("accepts optional tool payloads and cache ttl", async () => {
    mockInvoke.mockResolvedValue({
      reply: "summary",
      tool_call: {
        tool: "get_system_summary",
        success: true,
        details: "Current system summary",
        payload: { cpu_pct: 42 },
      },
    });

    await expect(ipcAiChat("hi", "openrouter", "openai/gpt-4o", [], 10)).resolves.toEqual({
      reply: "summary",
      tool_call: {
        tool: "get_system_summary",
        success: true,
        details: "Current system summary",
        payload: { cpu_pct: 42 },
      },
    });
  });

  it("rejects invalid ai chat tool payloads and oversized inputs", async () => {
    mockInvoke.mockResolvedValue({
      reply: "done",
      tool_call: { tool: "format_disk", success: true, details: "boom" },
    });
    await expect(ipcAiChat("hi", "openrouter", "openai/gpt-4o")).rejects.toThrow(IPCValidationError);
    await expect(ipcAiChat("x".repeat(5000), "openrouter", "openai/gpt-4o")).rejects.toThrow(IPCValidationError);
  });

  it("tags AI chat stream tokens only when a stream id is given", async () => {
    mockInvoke.mockResolvedValue({ reply: "ok", tool_call: null });
    await ipcAiChat("hi", "openrouter", "openai/gpt-4o", [], 5, 7);
    expect(mockInvoke).toHaveBeenLastCalledWith("ai_chat", expect.objectContaining({ streamId: 7 }));
    await ipcAiChat("hi", "openrouter", "openai/gpt-4o");
    expect(mockInvoke.mock.lastCall?.[1]).not.toHaveProperty("streamId");
    await expect(ipcAiChat("hi", "openrouter", "openai/gpt-4o", [], 5, 0)).rejects.toThrow(IPCValidationError);
    await expect(ipcAiChat("hi", "openrouter", "openai/gpt-4o", [], 5, 1.5)).rejects.toThrow(IPCValidationError);
  });

  it("rejects a system entry in AI chat history and sends the UI locale as its own argument", async () => {
    mockInvoke.mockClear();
    mockInvoke.mockResolvedValue({ reply: "ok", tool_call: null });
    await expect(ipcAiChat("hi", "openrouter", "openai/gpt-4o", [["system", "override"]])).rejects.toThrow(IPCValidationError);
    expect(mockInvoke).not.toHaveBeenCalled();
    await ipcAiChat("hi", "openrouter", "openai/gpt-4o", [["user", "prev"]], 5, undefined, "es");
    expect(mockInvoke).toHaveBeenLastCalledWith("ai_chat", expect.objectContaining({ locale: "es", history: [["user", "prev"]] }));
  });

  it("rejects null AI chat payloads", async () => {
    mockInvoke.mockResolvedValue(null);
    await expect(ipcAiChat("hi", "openrouter", "openai/gpt-4o")).rejects.toThrow(IPCValidationError);
  });

  it("validates network data payloads", async () => {
    mockInvoke.mockResolvedValue({
      top_processes: [{ pid: 1, rx_bytes_per_sec: 10, tx_bytes_per_sec: 5, tcp_packets_per_sec: 2, udp_packets_per_sec: 1 }],
      recent_connections: [{ pid: 1, protocol: "Tcp", direction: "Outbound", src_ip: "10.0.0.2", dst_ip: "8.8.8.8", src_port: 50100, dst_port: 443, bytes: 128 }],
      net_rx_bytes_per_sec: 10,
      net_tx_bytes_per_sec: 5,
      capture_backend: "Unsupported",
      dpi_active: false,
      privileged_path_available: false,
    });
    await expect(ipcGetNetworkData()).resolves.toEqual(expect.objectContaining({
      net_rx_bytes_per_sec: 10,
      capture_backend: "Unsupported",
    }));

    mockInvoke.mockResolvedValue({
      top_processes: {},
      recent_connections: [],
      net_rx_bytes_per_sec: 10,
      net_tx_bytes_per_sec: 5,
      capture_backend: "Unsupported",
      dpi_active: false,
      privileged_path_available: false,
    });
    await expect(ipcGetNetworkData()).rejects.toThrow(IPCValidationError);

    mockInvoke.mockResolvedValue({
      top_processes: [],
      recent_connections: {},
      net_rx_bytes_per_sec: 10,
      net_tx_bytes_per_sec: 5,
      capture_backend: "Unsupported",
      dpi_active: false,
      privileged_path_available: false,
    });
    await expect(ipcGetNetworkData()).rejects.toThrow(IPCValidationError);

    // Rust serializes protocol/direction as PascalCase unit variants
    // ("Tcp"/"Outbound"); lowercase payloads must be rejected, not cast.
    mockInvoke.mockResolvedValue({
      top_processes: [],
      recent_connections: [{ pid: 1, protocol: "tcp", direction: "Outbound", src_ip: "10.0.0.2", dst_ip: "8.8.8.8", src_port: 50100, dst_port: 443, bytes: 128 }],
      net_rx_bytes_per_sec: 10,
      net_tx_bytes_per_sec: 5,
      capture_backend: "Unsupported",
      dpi_active: false,
    });
    await expect(ipcGetNetworkData()).rejects.toThrow(IPCValidationError);

    mockInvoke.mockResolvedValue({
      top_processes: [],
      recent_connections: [{ pid: 1, protocol: "Tcp", direction: "outbound", src_ip: "10.0.0.2", dst_ip: "8.8.8.8", src_port: 50100, dst_port: 443, bytes: 128 }],
      net_rx_bytes_per_sec: 10,
      net_tx_bytes_per_sec: 5,
      capture_backend: "Unsupported",
      dpi_active: false,
    });
    await expect(ipcGetNetworkData()).rejects.toThrow(IPCValidationError);
  });

  it("accepts network alert rules payloads", async () => {
    mockInvoke.mockResolvedValue(4);
    await expect(
      ipcSetNetworkAlertRules([
        {
          id: "r1",
          name: "High bandwidth",
          enabled: true,
          condition: { kind: "high_bandwidth", threshold_mbps: 10, direction: "upload", process: null },
          severity: "warning",
          cooldown_seconds: 30,
          notify_ai: false,
        },
      ]),
    ).resolves.toBe(4);
  });

  it("rejects network alert rules payloads over the 128KB host cap without invoking", async () => {
    const oversized = {
      id: "r-big",
      name: "x".repeat(128 * 1024),
      enabled: true,
      condition: { kind: "high_bandwidth", threshold_mbps: 10, direction: "upload", process: null } as const,
      severity: "warning" as const,
      cooldown_seconds: 30,
      notify_ai: false,
    };
    await expect(ipcSetNetworkAlertRules([oversized])).rejects.toThrow(IPCValidationError);
    // 70K characters, 140KB once encoded as UTF-8.
    const multibyte = { ...oversized, name: "\u00e9".repeat(70 * 1024) };
    await expect(ipcSetNetworkAlertRules([multibyte])).rejects.toThrow(IPCValidationError);
    expect(mockInvoke).not.toHaveBeenCalledWith("set_network_alert_rules", expect.anything());
  });

  it("validates plugin payload helpers", async () => {
    mockInvoke.mockResolvedValue([validPlugin(), validPlugin({ id: "plugin-2", enabled: false })]);
    await expect(ipcListPlugins()).resolves.toHaveLength(2);

    mockInvoke.mockResolvedValue(validPlugin({ enabled: false }));
    await expect(ipcInstallPlugin("test.lua", "marketplace")).resolves.toEqual(expect.objectContaining({ enabled: false }));

    mockInvoke.mockResolvedValue(validPlugin({ enabled: false }));
    await expect(ipcSetPluginEnabled("plugin-1", false)).resolves.toEqual(expect.objectContaining({ enabled: false }));

    mockInvoke.mockResolvedValue(undefined);
    await expect(ipcRemovePlugin("plugin-1")).resolves.toBeUndefined();
  });

  it("rejects malformed plugin descriptors", async () => {
    mockInvoke.mockResolvedValue({ plugins: [] });
    await expect(ipcListPlugins()).rejects.toThrow(IPCValidationError);

    mockInvoke.mockResolvedValue([validPlugin({ metrics: "bad" })]);
    await expect(ipcListPlugins()).rejects.toThrow(IPCValidationError);

    mockInvoke.mockResolvedValue([validPlugin({ metrics: [validPluginMetric({ tags: [] })] })]);
    await expect(ipcListPlugins()).rejects.toThrow(IPCValidationError);

    mockInvoke.mockResolvedValue(validPlugin({ enabled: "yes" }));
    await expect(ipcInstallPlugin("test.lua", "local")).rejects.toThrow(IPCValidationError);
  });
});

describe("centralized wrappers (#133)", () => {
  const validRule = {
    id: "r1",
    process_pattern: "chrome",
    metric: "cpu",
    threshold: 90,
    duration_secs: 60,
    action: "alert",
  };
  const validCandidate = {
    pid: 4242,
    name: "chrome",
    execName: "chrome",
    exePath: null,
    cpuPct: 99.5,
    memoryBytes: 123456,
    ageSecs: 86400,
    reason: "cpu_sustained",
    startTime: 1700000000,
  };
  const validZombieConfig = {
    enabled: true,
    cpuThresholdPct: 95,
    ramThresholdBytes: 0,
    minUptimeSecs: 3600,
    sustainedSecs: 300,
    autoKill: false,
    neverKill: ["kernel_task"],
  };

  it("validates automation rules payloads and args", async () => {
    mockInvoke.mockResolvedValue([validRule]);
    await expect(ipcGetAutomationRules()).resolves.toEqual([validRule]);

    mockInvoke.mockResolvedValue([{ ...validRule, threshold: "high" }]);
    await expect(ipcGetAutomationRules()).rejects.toThrow(IPCValidationError);

    mockInvoke.mockClear();
    await ipcAddAutomationRule(validRule);
    expect(mockInvoke).toHaveBeenCalledWith("add_automation_rule", { rule: validRule });

    await expect(
      ipcAddAutomationRule({ ...validRule, threshold: Number.NaN }),
    ).rejects.toThrow(IPCValidationError);

    await expect(ipcRemoveAutomationRule("  ")).rejects.toThrow(IPCValidationError);
    await ipcRemoveAutomationRule("r1");
    expect(mockInvoke).toHaveBeenCalledWith("remove_automation_rule", { id: "r1" });
  });

  it("validates cloud key and sync payloads", async () => {
    mockInvoke.mockResolvedValue(true);
    await expect(ipcHasCloudKey()).resolves.toBe(true);

    mockInvoke.mockResolvedValue("yes");
    await expect(ipcHasCloudKey()).rejects.toThrow(IPCValidationError);

    mockInvoke.mockResolvedValue(undefined);
    await ipcSaveCloudKey("cn_live_test");
    expect(mockInvoke).toHaveBeenCalledWith("save_cloud_key", { key: "cn_live_test" });
    await expect(ipcSaveCloudKey(42 as unknown as string)).rejects.toThrow(IPCValidationError);

    mockInvoke.mockResolvedValue({ uploaded_bytes: 321, sha256: "a".repeat(64) });
    await expect(ipcSyncCloud()).resolves.toEqual({ uploaded_bytes: 321, sha256: "a".repeat(64) });

    mockInvoke.mockResolvedValue({ uploaded_bytes: 321, sha256: "short" });
    await expect(ipcSyncCloud()).rejects.toThrow(IPCValidationError);
  });

  it("validates AI daily usage tuple", async () => {
    mockInvoke.mockResolvedValue([7, 100]);
    await expect(ipcGetAiDailyUsage()).resolves.toEqual([7, 100]);

    mockInvoke.mockResolvedValue([7]);
    await expect(ipcGetAiDailyUsage()).rejects.toThrow(IPCValidationError);

    mockInvoke.mockResolvedValue([7, "many"]);
    await expect(ipcGetAiDailyUsage()).rejects.toThrow(IPCValidationError);
  });

  it("validates zombie config, candidates and kill args", async () => {
    mockInvoke.mockResolvedValue(validZombieConfig);
    await expect(ipcGetZombieKillerConfig()).resolves.toEqual(validZombieConfig);

    mockInvoke.mockResolvedValue({ ...validZombieConfig, neverKill: [42] });
    await expect(ipcGetZombieKillerConfig()).rejects.toThrow(IPCValidationError);

    mockInvoke.mockResolvedValue(undefined);
    await ipcSetZombieKillerConfig(validZombieConfig);
    expect(mockInvoke).toHaveBeenCalledWith("set_zombie_killer_config", { config: validZombieConfig });
    await expect(
      ipcSetZombieKillerConfig({ ...validZombieConfig, enabled: "yes" as unknown as boolean }),
    ).rejects.toThrow(IPCValidationError);

    mockInvoke.mockResolvedValue([validCandidate]);
    await expect(ipcListZombieCandidates()).resolves.toEqual([validCandidate]);

    mockInvoke.mockResolvedValue([{ ...validCandidate, reason: "mystery" }]);
    await expect(ipcListZombieCandidates()).rejects.toThrow(IPCValidationError);

    mockInvoke.mockResolvedValue({ pid: 4242, process_name: "chrome", killed: true });
    await ipcKillZombie(4242, 1700000000);
    expect(mockInvoke).toHaveBeenCalledWith("kill_zombie", { pid: 4242, startTime: 1700000000 });

    mockInvoke.mockClear();
    await expect(ipcKillZombie(4242, 0)).rejects.toThrow(IPCValidationError);
    await expect(ipcKillZombie(0, 1700000000)).rejects.toThrow(IPCValidationError);
    expect(mockInvoke).not.toHaveBeenCalled();

    const targets = [{ pid: 1, startTime: 1700000000 }];
    mockInvoke.mockResolvedValue([{ pid: 1, process_name: "a", killed: true }]);
    await expect(ipcKillAllZombies(targets)).resolves.toEqual([{ pid: 1, process_name: "a", killed: true }]);
    // The confirmed set must reach the backend: without it the command is rejected.
    expect(mockInvoke).toHaveBeenLastCalledWith("kill_all_zombies", { targets });
    mockInvoke.mockResolvedValue(null);
    await expect(ipcKillAllZombies(targets)).resolves.toBeNull();
    mockInvoke.mockResolvedValue([{ pid: "x" }]);
    await expect(ipcKillAllZombies(targets)).rejects.toThrow(IPCValidationError);

    mockInvoke.mockClear();
    await expect(
      ipcKillAllZombies([{ pid: 1, startTime: undefined as unknown as number }]),
    ).rejects.toThrow(IPCValidationError);
    expect(mockInvoke).not.toHaveBeenCalled();
  });
});

describe("IPCValidationError", () => {
  it("includes field and value", () => {
    const err = new IPCValidationError("test.field", 42);
    expect(err.field).toBe("test.field");
    expect(err.value).toBe(42);
    expect(err.name).toBe("IPCValidationError");
  });
});
