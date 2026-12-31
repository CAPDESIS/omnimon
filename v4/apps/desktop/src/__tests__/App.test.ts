import { invoke, isTauri } from "@tauri-apps/api/core";
import { fireEvent, render, screen, waitFor } from "@testing-library/svelte";
import { writable, derived, get } from "svelte/store";
import { tick } from "svelte";
import App from "../App.svelte";
import HelpCenterModal from "../components/HelpCenterModal.svelte";
import { locale } from "../lib/i18n";
import { ipcAnalyzeContext, ipcCheckApiKey, ipcGetApiKeyStatus, ipcGetWindowVisible } from "../lib/ipc";
import { toast } from "../stores/toasts";
import { setWindowHidden, startPolling, stopPolling, metricsError, fetchMetrics, processes } from "../stores/processes";
import { aiProviderConfig, initPreferenceSubscriptions, loadPreferences } from "../stores/preferences";
import tauriConfig from "../../src-tauri/tauri.conf.json";
import { readFileSync } from "node:fs";
import path from "node:path";

const { eventHandlers } = vi.hoisted(() => ({
  eventHandlers: new Map<string, (event: { payload: unknown }) => void>(),
}));

vi.mock("@tauri-apps/api/event", () => ({
  listen: vi.fn(async (name: string, handler: (event: { payload: unknown }) => void) => {
    eventHandlers.set(name, handler);
    return () => {};
  }),
}));

vi.mock("../lib/ipc", async (importOriginal) => {
  const actual = await importOriginal<typeof import("../lib/ipc")>();
  return {
    ...actual,
    ipcAnalyzeContext: vi.fn(async () => ""),
    ipcValidateApiKey: vi.fn(async () => true),
    ipcCheckApiKey: vi.fn(async () => true),
    ipcGetApiKeyStatus: vi.fn(async () => "missing"),
    ipcClearAiCache: vi.fn(async () => undefined),
    ipcGetWindowVisible: vi.fn(async () => true),
  };
});

vi.mock("../stores/processes", () => {
  const processes = writable([
    {
      pid: 101,
      name: "Chrome",
      exec_name: "Google Chrome Helper",
      ram_mb: 512,
      cpu_pct: 12.3,
      uptime: "1h",
      group: "Browser",
      is_system: false,
      idle: false,
      state: "R",
    },
  ]);
  const filtered = writable([
    {
      pid: 101,
      name: "Chrome",
      exec_name: "Google Chrome Helper",
      ram_mb: 512,
      cpu_pct: 12.3,
      uptime: "1h",
      group: "Browser",
      is_system: false,
      idle: false,
      state: "R",
    },
  ]);
  const loading = writable(false);
  const search = writable("");
  const selectedPids = writable(new Set<number>());
  const selectedCount = derived(selectedPids, ($s) => $s.size);
  const selectedRamMB = writable(0);
  const focusedPid = writable<number | null>(null);
  const grouping = writable(false);
  const aiSuggestions = writable([]);
  const aiLoading = writable(false);
  const aiError = writable<string | null>(null);
  const aiProfile = writable("general");
  const stats = writable({
    cpu_usage_pct: 25,
    ram_total_gb: 16,
    ram_used_pct: 40,
    swap_used_mb: 0,
    total_processes: 1,
    net_rx_bytes_per_sec: 1200,
    net_tx_bytes_per_sec: 800,
  });
  const browserTabs = writable([]);
  const chromeProcesses = derived(processes, ($p) => $p.filter((x) => x.group === "Browser"));

  return {
    processes,
    filtered,
    loading,
    search,
    selectedPids,
    selectedCount,
    selectedRamMB,
    focusedPid,
    grouping,
    startPolling: vi.fn(),
    // #130: persistent metrics error banner/panel state + retry action.
    metricsError: writable<string | null>(null),
    fetchMetrics: vi.fn(async () => {}),
    stopPolling: vi.fn(),
    setWindowHidden: vi.fn(),
    setPollingTarget: vi.fn(),
    killSelected: vi.fn(async () => []),
    killSingle: vi.fn(async () => true),
    selectAllVisible: vi.fn(),
    selectNone: vi.fn(),
    aiSuggestions,
    aiLoading,
    aiError,
    aiProfile,
    analyzeWithAi: vi.fn(async () => {}),
    saveAiConfigAction: vi.fn(async () => {}),
    dismissAiSuggestions: vi.fn(),
    stats,
    browserTabs,
    chromeProcesses,
  };
});

vi.mock("../stores/preferences", () => {
  return {
    fontSize: writable(12),
    columns: writable({
      name: true,
      detail: true,
      group: true,
      ram: true,
      cpu: true,
      energy: true,
      network: true,
      uptime: true,
      pid: true,
      state: true,
    }),
    columnOrder: writable(["name", "detail", "group", "ram", "cpu", "energy", "network", "uptime", "pid", "state"]),
    aiProviderConfig: writable({ provider: "openrouter", model: "meta-llama/llama-3.2-3b-instruct:free" }),
    idleThreshold: writable(1),
    pollIntervalMs: writable(500),
    automationIntervalSecs: writable(5),
    aiCacheTtlMinutes: writable(5),
    activeProfilePreset: writable("general"),
    profilePresets: writable([
      { id: "general", label: "General", idleThreshold: 1, pollIntervalMs: 500, automationIntervalSecs: 5, aiProfile: "general" },
    ]),
    theme: writable("auto"),
    userMode: writable("pro"),
    networkPanelHeight: writable(280),
    localePreference: writable("en"),
    customTheme: writable(null),
    profilesCollapsedStore: writable(false),
    mainTableCollapsedStore: writable(false),
    networkMapCollapsedStore: writable(false),
    browserTabsCollapsedStore: writable(false),
    aiChatCollapsedStore: writable(false),
    aiConfigCollapsedStore: writable(false),
    displayName: writable("User"),
    profilePreset: writable("balanced"),
    dashboardLayout: writable("standard"),
    refreshInterval: writable(500),
    favoriteProcesses: writable([]),
    notificationLevel: writable("all"),
    aiPrivacyMode: writable(false),
    aiDailyLimit: writable<number | null>(null),
    loadPreferences: vi.fn(async () => {}),
    savePreferences: vi.fn(async () => {}),
    initPreferenceSubscriptions: vi.fn(() => () => {}),
    increaseFontSize: vi.fn(),
    decreaseFontSize: vi.fn(),
    setFontSize: vi.fn(),
    MIN_FONT_SIZE: 8,
    MAX_FONT_SIZE: 48,
    moveColumnUp: vi.fn(),
    moveColumnDown: vi.fn(),
    MIN_IDLE_THRESHOLD: 0.1,
    MAX_IDLE_THRESHOLD: 10,
    MIN_AI_CACHE_TTL_MINUTES: 0,
    MAX_AI_CACHE_TTL_MINUTES: 60,
    applyProfilePresetById: vi.fn(() => true),
    syncAiProfileToPreset: vi.fn(),
    setProfilePresets: vi.fn(),
  };
});

vi.mock("../components/CloudSync.svelte", () => ({
  default: () => ({
    $$render: () => '<div data-testid="cloud-sync">cloud sync</div>',
  }),
}));

vi.mock("../stores/metricsHistory", () => ({
  metricsHistory: writable([]),
  pushMetrics: vi.fn(),
  cpuSeries: writable([]),
  ramSeries: writable([]),
  netRxSeries: writable([]),
  netTxSeries: writable([]),
  swapSeries: writable([]),
  _resetMetricsHistory: vi.fn(),
}));

vi.mock("../stores/alerts", () => ({
  alertRules: writable([]),
  firedAlerts: writable([]),
  dynamicAlerts: writable([]),
  networkAlerts: writable([]),
  networkAlertFilter: writable({ severity: "all", query: "" }),
  smartAlerts: writable([]),
  evaluateAlerts: vi.fn(),
  addAlertRule: vi.fn(),
  removeAlertRule: vi.fn(),
  clearFiredAlerts: vi.fn(),
  clearNetworkAlerts: vi.fn(),
  clearDynamicAlerts: vi.fn(),
  investigateNetworkAlert: vi.fn(),
  askAiAboutNetworkAlert: vi.fn(),
  matchesNetworkAlertFilter: vi.fn(() => true),
  dismissSmartAlert: vi.fn(),
  initSecurityAlertListener: vi.fn().mockResolvedValue(() => {}),
  _resetAlerts: vi.fn(),
}));

vi.mock("../stores/toasts", () => ({
  toasts: writable([]),
  addToast: vi.fn(() => "toast-1"),
  dismissToast: vi.fn(),
  toast: {
    info: vi.fn(),
    success: vi.fn(),
    warning: vi.fn(),
    error: vi.fn(),
  },
  _resetToasts: vi.fn(),
}));

const mockAnalyzeContext = vi.mocked(ipcAnalyzeContext);

describe("App AI Command Bar", () => {
  beforeEach(() => {
    mockAnalyzeContext.mockReset();
    vi.mocked(isTauri).mockReturnValue(false);
    vi.mocked(invoke).mockClear();
  });

  it("renders the AI command bar with input", async () => {
    render(App);
    await fireEvent.click(screen.getByRole("tab", { name: /AI Actions/i }));
    // AIConfigPanel (and its command bar) now loads lazily on tab open (#144).
    await waitFor(() => {
      expect(screen.getByPlaceholderText(/Alert me if Chrome/i)).toBeInTheDocument();
    });
  });

  it("renders the toolbar with search and controls", async () => {
    render(App);
    const searchInput = screen.getByPlaceholderText(/Filter by name/i);
    expect(searchInput).toBeInTheDocument();
    expect(screen.getByText("AI Analyze")).toBeInTheDocument();
    expect(screen.getByText("Close")).toBeInTheDocument();
  });

  it("opens the help center from the toolbar", async () => {
    render(App);
    await fireEvent.click(screen.getByRole("button", { name: /Help Center/i }));
    await waitFor(() => {
      expect(screen.getByText("How OmniMon works")).toBeInTheDocument();
    });
    const reportLink = screen.getByRole("link", { name: "Report a problem" });
    expect(reportLink).toHaveAttribute(
      "href",
      "https://github.com/CAPDESIS/omnimon/issues/new?template=bug_report.yml",
    );
    expect(reportLink).toHaveAccessibleDescription(
      "Reports are public. Include your OmniMon version, operating system, and steps that reproduce the problem.",
    );
    expect(reportLink).toHaveAttribute("target", "_blank");
  });

  it("opens the public report once per action in the desktop browser", async () => {
    vi.mocked(isTauri).mockReturnValue(true);
    render(App);
    await fireEvent.click(screen.getByRole("button", { name: /Help Center/i }));
    const reportButton = await screen.findByRole("button", { name: "Report a problem" });
    expect(reportButton).not.toHaveAttribute("href");
    expect(reportButton).not.toHaveAttribute("target");

    const clock = vi.spyOn(Date, "now").mockReturnValue(1_000);
    try {
      await fireEvent.click(reportButton);
      await waitFor(() => expect(reportButton).not.toBeDisabled());
      await fireEvent.click(reportButton);
    } finally {
      clock.mockRestore();
    }

    expect(vi.mocked(invoke).mock.calls.filter(([command]) => command === "plugin:shell|open"))
      .toEqual([["plugin:shell|open", {
        path: "https://github.com/CAPDESIS/omnimon/issues/new?template=bug_report.yml",
      }]]);
  });

  it("help center documents tray, hotkey and autostart", () => {
    render(HelpCenterModal, { onclose: vi.fn() });
    expect(screen.getByText("Desktop integration")).toBeInTheDocument();
    expect(screen.getByText("Tray icon")).toBeInTheDocument();
    expect(screen.getByText("Global hotkey")).toBeInTheDocument();
    expect(screen.getByText("Launch OmniMon at login")).toBeInTheDocument();
  });

  it("shows the selectable report address when the desktop browser fails", async () => {
    vi.mocked(isTauri).mockReturnValue(true);
    vi.mocked(invoke).mockRejectedValueOnce(new Error("synthetic shell error"));
    locale.set("es");
    try {
      render(HelpCenterModal, { onclose: vi.fn() });
      await fireEvent.click(screen.getByRole("button", { name: "Reportar un problema" }));
      const alert = await screen.findByRole("alert");
      expect(alert).toHaveTextContent("Error al abrir el enlace");
      expect(alert.querySelector("code")).toHaveTextContent(
        "https://github.com/CAPDESIS/omnimon/issues/new?template=bug_report.yml",
      );
      await fireEvent.click(screen.getByRole("button", { name: "Más información" }));
      expect(screen.queryByRole("alert")).not.toBeInTheDocument();
      expect(invoke).toHaveBeenCalledWith("plugin:shell|open", { path: "https://github.com/CAPDESIS/omnimon" });
    } finally {
      locale.set("en");
    }
  });

  it("opens the TradingView license link through the shell plugin on desktop (#164)", async () => {
    vi.mocked(isTauri).mockReturnValue(true);
    vi.mocked(invoke).mockClear();
    try {
      render(HelpCenterModal, { props: { onclose: vi.fn() } });
      const link = screen.getByRole("link", { name: /TradingView/i });
      // Sin href en desktop: el webview no debe intentar navegar el anchor.
      expect(link.getAttribute("href")).toBeNull();
      await fireEvent.click(link);
      await waitFor(() => {
        expect(invoke).toHaveBeenCalledWith("plugin:shell|open", {
          path: "https://www.tradingview.com/",
        });
      });
    } finally {
      vi.mocked(isTauri).mockReturnValue(false);
    }
  });

  it("permits only http/https/mailto destinations through the shell plugin", () => {
    const scope = new RegExp(`^${tauriConfig.plugins.shell.open}$`);
    for (const url of [
      "https://github.com/CAPDESIS/omnimon",
      "https://github.com/CAPDESIS/omnimon/issues/new?template=bug_report.yml",
      "https://github.com/sponsors/chochy2001",
      "https://www.tradingview.com/",
      "https://example.com/a",
      "http://example.com/a?x=1",
      "HTTPS://EXAMPLE.com/A",
      "mailto:soporte@example.com",
    ]) {
      expect(scope.test(url)).toBe(true);
    }
    for (const url of [
      "file:///etc/passwd",
      "javascript:alert(1)",
      "data:text/html;base64,PHNjcmlwdD5hbGVydCgxKTwvc2NyaXB0Pg==",
      "ftp://example.com/pub",
      "//example.com/no-scheme",
      "https://",
      'https://example.com/" --flag',
      'https://example.com/"--flag',
      "mailto:a@example.com file:///etc/passwd",
    ]) {
      expect(scope.test(url)).toBe(false);
    }
  });

  it("opens deep-dive modal from dashboard cards", async () => {
    render(App);
    const dashboardButtons = Array.from(document.querySelectorAll(".dashboard .metric-button"));
    await fireEvent.click(dashboardButtons[2] as HTMLButtonElement);
    await waitFor(() => {
      expect(screen.getByText("Deep Dive")).toBeInTheDocument();
    });
  });

  it("stacks numeric-field hints under their inputs without double indent (#368)", async () => {
    render(App);
    const settingsButton = document.querySelector(
      '.toolbar-actions button[title="AI Settings"]',
    ) as HTMLButtonElement;
    await fireEvent.click(settingsButton);
    await waitFor(() => {
      expect(screen.getByRole("heading", { name: "AI Settings" })).toBeInTheDocument();
    });

    for (const id of ["idle-threshold", "ai-cache-ttl"]) {
      const input = document.getElementById(id);
      expect(input).not.toBeNull();
      const stack = input!.closest(".settings-field-stack");
      expect(stack).not.toBeNull();
      expect(stack!.querySelector(".settings-hint")).not.toBeNull();
    }

    // The hint must not add its own 152px indent inside the stack.
    const source = readFileSync(path.resolve(__dirname, "..", "App.svelte"), "utf8");
    const hintRule = source.match(/\.settings-hint\s*\{([^}]*)\}/)?.[1] ?? "";
    expect(hintRule).not.toContain("margin-left: 152px");
    const stackHintRule =
      source.match(/\.settings-field-stack\s+\.settings-hint\s*\{([^}]*)\}/)?.[1] ?? "";
    expect(stackHintRule).not.toContain("margin-left: 152px");
  });

  it("offers only appearance options that change the window", async () => {
    render(App);
    const settingsButton = document.querySelector(
      '.toolbar-actions button[title="AI Settings"]',
    ) as HTMLButtonElement;
    await fireEvent.click(settingsButton);
    await waitFor(() => {
      expect(screen.getByRole("heading", { name: "AI Settings" })).toBeInTheDocument();
    });

    // "Split" never changed the window: the choice is gone.
    expect(document.getElementById("layout-mode-select")).toBeNull();
    expect(document.getElementById("user-mode-select")).not.toBeNull();
  });

  it("gives settings column checkboxes accessible names (#366)", async () => {
    render(App);
    const settingsButton = document.querySelector(
      '.toolbar-actions button[title="AI Settings"]',
    ) as HTMLButtonElement;
    await fireEvent.click(settingsButton);
    await waitFor(() => {
      expect(screen.getByRole("heading", { name: "AI Settings" })).toBeInTheDocument();
    });
    expect(screen.getByRole("checkbox", { name: "Energy" })).toBeInTheDocument();
    expect(screen.getByRole("checkbox", { name: "Network" })).toBeInTheDocument();
  });

  it("shows workspace mode selector in settings", async () => {
    render(App);
    const settingsButton = document.querySelector('.toolbar-actions button[title="AI Settings"]') as HTMLButtonElement;
    await fireEvent.click(settingsButton);
    await waitFor(() => {
      expect(screen.getByRole("heading", { name: "AI Settings" })).toBeInTheDocument();
    });
  });

  it("shows localized column names and aria-labels in settings (es) (#369)", async () => {
    // App syncs UI locale from the localePreference store on mount, so
    // set the saved preference (mocked store) before rendering.
    const { localePreference } = await import("../stores/preferences");
    localePreference.set("es");
    locale.set("es");
    try {
      const { container } = render(App);
      await waitFor(() => {
        expect(
          document.querySelector('.toolbar-actions button[title="Ajustes de IA"]'),
        ).not.toBeNull();
      });
      const settingsButton = document.querySelector(
        '.toolbar-actions button[title="Ajustes de IA"]',
      ) as HTMLButtonElement;
      await fireEvent.click(settingsButton);
      await waitFor(() => {
        expect(container.querySelector(".col-order-name")).not.toBeNull();
      });
      const names = [...container.querySelectorAll(".col-order-name")].map((el) =>
        el.textContent?.trim(),
      );
      expect(names).toEqual(
        expect.arrayContaining(["Energía", "Red", "Tiempo", "Detalle", "Nombre", "Grupo", "Estado"]),
      );
      expect(screen.getByLabelText("Subir columna Energía")).toBeInTheDocument();
    } finally {
      localePreference.set("en");
      locale.set("en");
    }
  });

  it("renders network basic mode hint when simplified mode is active", async () => {
    const { userMode } = await import("../stores/preferences");
    userMode.set("basic");
    render(App);
    // Navigate to the network tab first (hint is only visible in network view)
    const networkTab = screen.getByRole("tab", { name: /Network/i });
    await fireEvent.click(networkTab);
    await waitFor(() => {
      expect(screen.getAllByText(/unlock Network Map, deep diagnostics/i).length).toBeGreaterThan(0);
    });
  });

  it("subscribes to preferences only after they load (#155)", async () => {
    vi.mocked(initPreferenceSubscriptions).mockClear();
    let resolvePrefs: (() => void) | undefined;
    vi.mocked(loadPreferences).mockImplementationOnce(
      () =>
        new Promise<void>((resolve) => {
          resolvePrefs = resolve;
        }),
    );

    render(App);
    await Promise.resolve();
    await Promise.resolve();

    // Stores fire immediately on subscribe: subscribing before the load
    // would debounced-save defaults over the persisted store.
    expect(initPreferenceSubscriptions).not.toHaveBeenCalled();

    resolvePrefs!();
    await waitFor(() => {
      expect(initPreferenceSubscriptions).toHaveBeenCalledTimes(1);
    });
  });

  it("does not start polling if unmounted before preferences resolve", async () => {
    vi.mocked(startPolling).mockClear();
    let resolvePrefs: (() => void) | undefined;
    vi.mocked(loadPreferences).mockImplementationOnce(
      () =>
        new Promise<void>((resolve) => {
          resolvePrefs = resolve;
        }),
    );

    const { unmount } = render(App);
    unmount();
    expect(resolvePrefs).toBeDefined();
    resolvePrefs!();
    await Promise.resolve();
    await Promise.resolve();

    expect(startPolling).not.toHaveBeenCalled();
  });

  it("keeps metrics running and only marks the window hidden when it starts hidden", async () => {
    vi.mocked(startPolling).mockClear();
    vi.mocked(stopPolling).mockClear();
    vi.mocked(setWindowHidden).mockClear();
    vi.mocked(ipcGetWindowVisible).mockResolvedValueOnce(false);

    render(App);

    await waitFor(() => {
      expect(setWindowHidden).toHaveBeenLastCalledWith(true);
      expect(startPolling).toHaveBeenCalled();
    });
    expect(stopPolling).not.toHaveBeenCalled();

    window.dispatchEvent(new Event("focus"));
    expect(setWindowHidden).toHaveBeenLastCalledWith(false);
  });

  it("shows metrics error banner with retry when metricsError is set (#130)", async () => {
    vi.mocked(fetchMetrics).mockClear();
    metricsError.set("backend down");

    render(App);

    expect(await screen.findByRole("alert")).toHaveTextContent(/Metrics unavailable: backend down/);
    await fireEvent.click(screen.getByRole("button", { name: "Retry" }));
    expect(fetchMetrics).toHaveBeenCalledTimes(1);
    metricsError.set(null);
  });

  it("prioritizes metrics error panel over generic empty state (#130)", async () => {
    const saved = get(processes);
    processes.set([]);
    metricsError.set("backend down");

    render(App);

    // One message only: the panel replaces the banner, it does not repeat it.
    expect(await screen.findAllByText(/Metrics unavailable: backend down/)).toHaveLength(1);
    expect(screen.queryByText("No processes to show")).not.toBeInTheDocument();
    processes.set(saved);
    metricsError.set(null);
  });

  it("warns on startup when no API key is stored, with a CTA to AI settings (#192)", async () => {
    vi.mocked(ipcCheckApiKey).mockImplementationOnce(async () => false);
    render(App);

    expect(await screen.findByText(/No API key found|No se encontró una clave API/)).toBeInTheDocument();
    await fireEvent.click(screen.getByRole("button", { name: "AI Provider Settings" }));
    await waitFor(() => {
      expect(screen.getByRole("heading", { name: "AI Settings" })).toBeInTheDocument();
    });
  });

  it("blames the keyring, not a missing key, when it cannot be read (#150)", async () => {
    vi.mocked(ipcCheckApiKey).mockImplementationOnce(async () => false);
    vi.mocked(ipcGetApiKeyStatus).mockImplementationOnce(async () => "unavailable");
    render(App);

    expect(await screen.findByText(/system keyring is locked or unavailable/)).toBeInTheDocument();
    expect(screen.queryByText(/No API key found/)).not.toBeInTheDocument();
  });

  it("drops the missing-key banner when switching to a provider without key (#192)", async () => {
    const saved = get(aiProviderConfig);
    vi.mocked(ipcCheckApiKey).mockImplementationOnce(async () => false);
    render(App);
    expect(await screen.findByText(/No API key found/)).toBeInTheDocument();

    try {
      aiProviderConfig.set({ ...saved, provider: "ollama" });
      await waitFor(() => {
        expect(screen.queryByText(/No API key found/)).not.toBeInTheDocument();
      });
    } finally {
      aiProviderConfig.set(saved);
    }
  });

  it("opens AI settings without changing the active tab (#192)", async () => {
    render(App);
    await waitFor(() => {
      expect(vi.mocked(ipcCheckApiKey)).toHaveBeenCalled();
    });
    // Hay clave (mock true): sin banner de arranque.
    expect(screen.queryByText(/No API key found|No se encontró una clave API/)).not.toBeInTheDocument();

    const processesTab = screen.getByRole("tab", { name: /^Processes/ });
    expect(processesTab).toHaveAttribute("aria-selected", "true");

    const settingsButton = document.querySelector('.toolbar-actions button[title="AI Settings"]') as HTMLButtonElement;
    await fireEvent.click(settingsButton);
    await waitFor(() => {
      expect(screen.getByRole("heading", { name: "AI Settings" })).toBeInTheDocument();
    });

    // La pestana activa no cambia ni al abrir...
    expect(processesTab).toHaveAttribute("aria-selected", "true");
    expect(screen.getByRole("tab", { name: "Profile Settings" })).toHaveAttribute("aria-selected", "false");

    await fireEvent.click(screen.getByRole("button", { name: "Close settings" }));
    await waitFor(() => {
      expect(screen.queryByRole("heading", { name: "AI Settings" })).not.toBeInTheDocument();
    });
    // ...ni al cerrar.
    expect(processesTab).toHaveAttribute("aria-selected", "true");
  });

  it("closes active ConfirmDialog when opening settings via closeAllModals", async () => {
    const { confirmAction, confirmDialogState } = await import("../lib/confirm");
    const { get } = await import("svelte/store");

    render(App);
    const pending = confirmAction("Confirm action?");
    await waitFor(() => {
      expect(get(confirmDialogState).open).toBe(true);
    });

    const settingsButton = document.querySelector('.toolbar-actions button[title="AI Settings"]') as HTMLButtonElement;
    await fireEvent.click(settingsButton);

    await expect(pending).resolves.toBe(false);
    expect(get(confirmDialogState).open).toBe(false);
    await waitFor(() => {
      expect(screen.getByRole("heading", { name: "AI Settings" })).toBeInTheDocument();
    });
  });
});

describe("App clicked OS notification (#190)", () => {
  async function start() {
    eventHandlers.clear();
    render(App);
    await waitFor(() => expect(eventHandlers.has("notification-opened")).toBe(true));
  }

  async function click(payload: unknown) {
    await start();
    clickAgain(payload);
  }

  function clickAgain(payload: unknown) {
    eventHandlers.get("notification-opened")!({ payload });
  }

  it("opens the details of the process it was about", async () => {
    await click({ view: "process", pid: 101, name: "Chrome" });
    expect(await screen.findByRole("dialog", { name: /Chrome/ })).toBeInTheDocument();
    expect(toast.info).not.toHaveBeenCalled();
  });

  it("says so when that PID now belongs to another program", async () => {
    vi.mocked(toast.info).mockClear();
    await click({ view: "process", pid: 101, name: "worker" });
    expect(toast.info).toHaveBeenCalledWith("Alerts", "worker (PID 101) is no longer running.");
    expect(screen.queryByRole("dialog")).not.toBeInTheDocument();
  });

  it.each([
    ["automations", "Automations Engine"],
    ["zombieKiller", "Zombie Killer"],
  ])("opens the %s panel", async (view, title) => {
    await click({ view });
    expect(await screen.findByRole("dialog", { name: title })).toBeInTheDocument();
  });

  it.each([
    ["automations", "Automations Engine"],
    ["zombieKiller", "Zombie Killer"],
  ])("keeps the %s panel open when it is already the one on screen", async (view, title) => {
    await click({ view });
    const panel = await screen.findByRole("dialog", { name: title });

    clickAgain({ view });
    await tick();

    expect(screen.getByRole("dialog", { name: title })).toBe(panel);
  });

  it("keeps the open details and their analysis on a second click for the same process", async () => {
    mockAnalyzeContext.mockReset().mockResolvedValueOnce("Chrome looks idle");
    await click({ view: "process", pid: 101, name: "Chrome" });
    await fireEvent.click(await screen.findByRole("button", { name: "Ask AI" }));
    const answer = await screen.findByText("Chrome looks idle");

    clickAgain({ view: "process", pid: 101, name: "Chrome" });
    await tick();

    expect(screen.getByText("Chrome looks idle")).toBe(answer);
    expect(screen.getAllByRole("dialog")).toHaveLength(1);
  });

  it.each(["already answered", "still running"])(
    "does not show another process the analysis that was %s when the click arrived",
    async (state) => {
      const saved = get(processes);
      processes.set([...saved, { ...saved[0], pid: 202, name: "worker" }]);
      let answer: (text: string) => void = () => {};
      mockAnalyzeContext
        .mockReset()
        .mockImplementationOnce(() => new Promise<string>((resolve) => (answer = resolve)));
      try {
        await start();
        const trigger = screen.getByRole("button", { name: /Help Center/i });
        trigger.focus();
        clickAgain({ view: "process", pid: 101, name: "Chrome" });
        await fireEvent.click(await screen.findByRole("button", { name: "Ask AI" }));
        await waitFor(() => expect(mockAnalyzeContext).toHaveBeenCalledTimes(1));
        if (state === "already answered") {
          answer("Chrome looks idle");
          await screen.findByText("Chrome looks idle");
        }

        clickAgain({ view: "process", pid: 202, name: "worker" });
        await waitFor(() => {
          expect(screen.getAllByRole("dialog")).toHaveLength(1);
          expect(screen.getByRole("dialog", { name: /worker/ })).toBeInTheDocument();
        });
        answer("Chrome looks idle");
        await new Promise((resolve) => setTimeout(resolve, 0));

        expect(screen.queryByText("Chrome looks idle")).not.toBeInTheDocument();
        expect(screen.getByRole("button", { name: "Ask AI" })).toBeEnabled();

        await fireEvent.click(screen.getAllByRole("button", { name: "Close" }).at(-1)!);
        await waitFor(() => expect(screen.queryByRole("dialog")).not.toBeInTheDocument());
        expect(document.activeElement).toBe(trigger);
      } finally {
        processes.set(saved);
      }
    },
  );
});
