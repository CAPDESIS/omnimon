<script lang="ts">
  import { onMount, untrack } from "svelte";
  import { get } from "svelte/store";
  import ProcessTable from "./components/ProcessTable.svelte";
  import ToastContainer from "./components/ToastContainer.svelte";
  import AppLayout from "./components/layout/AppLayout.svelte";
  import AppHeader from "./components/layout/AppHeader.svelte";
  import AppStatusBar from "./components/layout/AppStatusBar.svelte";
  import NavigationTabs from "./components/layout/NavigationTabs.svelte";
  import SystemDashboard from "./components/SystemDashboard.svelte";
  import ProfileSettings from "./components/ProfileSettings.svelte";

  import { handleMarkdownLinkClick } from "./lib/externalLinks";
  import LazyLoadError from "./components/LazyLoadError.svelte";
  import AiSuggestionsPanel from "./components/AiSuggestionsPanel.svelte";
  import { toast } from "./stores/toasts";
  import Button from "./components/Button.svelte";
  import ConfirmDialog from "./components/ConfirmDialog.svelte";
  import Skeleton from "./components/Skeleton.svelte";
  import ThemeSelector from "./components/ThemeSelector.svelte";
  import { totalFindings } from "./stores/security";
  import { initSecurityAlertListener } from "./stores/alerts";
  import type { NotificationTarget, ProcessEntry } from "./lib/types";
  import { AI_PROVIDERS, providerRequiresApiKey, type AiProviderKind } from "./lib/types";
  import { detectPlatform, applyThemeTokens, type ThemeId } from "./lib/theme";
  import {
    processes,
    filtered,
    loading,
    search,
    selectedCount,
    selectedRamMB,
    focusedPid,
    grouping,
    metricsError,
    fetchMetrics,
    startPolling,
    stopPolling,
    setWindowHidden,
    setPollingTarget,
    killSelected,
    killSingle,
    selectAllVisible,
    selectNone,
    aiSuggestions,
    aiLoading,
    aiError,
    aiProfile,
    analyzeWithAi,
    saveAiConfigAction,
    dismissAiSuggestions,
  } from "./stores/processes";
  import {
    fontSize,
    columns,
    columnOrder,
    aiProviderConfig,
    idleThreshold,
    refreshInterval,
    profilePreset,
    automationIntervalSecs,
    aiCacheTtlMinutes,
    theme,
    tabPanelHeight as tabPanelHeightStore,
    localePreference,
    loadPreferences,
    initPreferenceSubscriptions,
    increaseFontSize,
    decreaseFontSize,
    setFontSize,
    moveColumnUp,
    moveColumnDown,
    MIN_IDLE_THRESHOLD,
    MAX_IDLE_THRESHOLD,
    MIN_AI_CACHE_TTL_MINUTES,
    MAX_AI_CACHE_TTL_MINUTES,
    customTheme,
    userMode,
    type ThemeMode,
    profilesCollapsedStore,
    mainTableCollapsedStore,
    networkMapCollapsedStore,
    browserTabsCollapsedStore,
    aiChatCollapsedStore,
    aiConfigCollapsedStore,
    layoutModeStore,
    dashboardLayout,
  } from "./stores/preferences";
  import { ipcValidateApiKey, ipcCheckApiKey, ipcGetApiKeyStatus, ipcClearAiCache, ipcGetWindowVisible } from "./lib/ipc";
  import { resolveConfirmDialog } from "./lib/confirm";
  import { listen } from "@tauri-apps/api/event";
  import { t, locale, initI18n, resolvedLocale } from "./lib/i18n";
  import { logger } from "./lib/logger";
  import { focusNetworkRequest, inspectProcessRequest, askAiRequest, closeModalsEpoch } from "./stores/uiActions";
  import type { LocaleCode } from "./lib/i18n";
  import { focusFirstFocusable, trapFocus, rememberActiveElement, restoreFocus } from "./lib/focusTrap";
  import { shouldKillSelectedFromKeydown } from "./lib/keyboardShortcuts";

  let detailProcess: ProcessEntry | null = $state(null);
  let searchInput: HTMLInputElement | undefined = $state();
  let searchValue = $state("");
  let debounceTimer: ReturnType<typeof setTimeout> | undefined;

  // Panel collapse states
  let dashboardCollapsed = $state(false);
  let showSecurityReport = $state(false);
  let showAutomations = $state(false);
  let showPlugins = $state(false);
  let showHelpCenter = $state(false);
  let activeMetricModal = $state<"cpu" | "ram" | "network" | "swap" | "processes" | null>(null);
  let settingsModalEl: HTMLDivElement | undefined = $state();
  let settingsReturnFocusEl: HTMLElement | null = $state(null);
  let aiChatHost: HTMLDivElement | undefined = $state();

  let chromeTabManagerPromise = $state<Promise<any> | null>(null);
  let processDetailsModalPromise = $state<Promise<any> | null>(null);
  let securityReportViewPromise = $state<Promise<any> | null>(null);
  let helpCenterModalPromise = $state<Promise<any> | null>(null);
  let systemMetricModalPromise = $state<Promise<any> | null>(null);
  // AIChat loads lazily on first open (#144): its transitive markdown
  // chunk (~91KB) stays out of the first-paint graph until then.
  let aiChatPromise = $state<Promise<any> | null>(null);
  let aiConfigPanelPromise = $state<Promise<any> | null>(null);
  let smartAlertsPromise = $state<Promise<any> | null>(null);
  let networkMapPromise = $state<Promise<any> | null>(null);
  let cloudSyncPromise = $state<Promise<any> | null>(null);
  let automationsPromise = $state<Promise<any> | null>(null);
  let pluginsPromise = $state<Promise<any> | null>(null);
  let showZombieKiller = $state(false);
  let zombieKillerPromise = $state<Promise<any> | null>(null);

  function retryLazy(reset: () => void, load: () => void) {
    reset();
    load();
  }

  function loadChromeTabManager() {
    chromeTabManagerPromise ??= import("./components/ChromeTabManager.svelte");
    setPollingTarget("browserTabs", true);
  }

  function loadProcessDetailsModal() {
    processDetailsModalPromise ??= import("./components/ProcessDetailsModal.svelte");
  }

  function loadSecurityReportView() {
    securityReportViewPromise ??= import("./components/SecurityReportView.svelte");
  }

  function loadHelpCenterModal() {
    helpCenterModalPromise ??= import("./components/HelpCenterModal.svelte");
  }

  function loadSystemMetricModal() {
    systemMetricModalPromise ??= import("./components/SystemMetricModal.svelte");
  }


  function loadAIConfigPanel() {
    aiConfigPanelPromise ??= import("./components/layout/AIConfigPanel.svelte");
  }

  function loadAIChat() {
    aiChatPromise ??= import("./components/AIChat.svelte");
  }

  function loadSmartAlerts() {
    smartAlertsPromise ??= import("./components/SmartAlerts.svelte");
  }

  function loadNetworkMap() {
    networkMapPromise ??= import("./components/NetworkMap.svelte");
    setPollingTarget("network", true);
  }

  function loadCloudSync() {
    cloudSyncPromise ??= import("./components/CloudSync.svelte");
  }

  function loadAutomations() {
    automationsPromise ??= import("./components/Automations.svelte");
  }

  function loadZombieKiller() {
    zombieKillerPromise ??= import("./components/ZombieKiller.svelte");
  }

  function loadPlugins() {
    pluginsPromise ??= import("./components/Plugins.svelte");
  }

  function closeWhenBackdropMatches(event: MouseEvent, onclose: () => void) {
    if (event.target === event.currentTarget) {
      onclose();
    }
  }

  function closeSettingsFromBackdrop(event: MouseEvent) {
    closeWhenBackdropMatches(event, closeSettings);
  }

  function stopMouseEventPropagation(event: MouseEvent) {
    event.stopPropagation();
  }

  // Resizable tab panel (backed by store for persistence)
  let tabPanelHeight = $state($tabPanelHeightStore);
  let dragging = $state(false);
  let dragStartY = 0;
  let dragStartHeight = 0;
  let aiChatPanelHeight = $state(220);
  let aiChatDragging = $state(false);
  let aiChatDragStartY = 0;
  let aiChatDragStartHeight = 0;

  // Section resize heights
  let networkMapExtraHeight = $state(0);
  let aiChatExtraHeight = $state(0);

  function resizeSection(section: "tabs" | "network" | "aichat", delta: number) {
    if (section === "tabs") {
      tabPanelHeight = Math.max(80, Math.min(tabPanelHeight + delta, 800));
    } else if (section === "network") {
      networkMapExtraHeight = Math.max(-200, Math.min(networkMapExtraHeight + delta, 400));
    } else if (section === "aichat") {
      aiChatExtraHeight = Math.max(-100, Math.min(aiChatExtraHeight + delta, 400));
    }
  }

  // Platform detection for OS-specific styles
  let platform = $state<"macos" | "windows" | "linux">("macos");

  // Open ProcessDetailsModal when AI chat (or any other component) requests it
  $effect(() => {
    const proc = $inspectProcessRequest;
    if (proc) {
      loadProcessDetailsModal();
      detailProcess = proc;
      inspectProcessRequest.set(null); // Reset after consuming
    }
  });

  $effect(() => {
    const request = $focusNetworkRequest;
    if (request !== null) {
      searchValue = request;
      $search = request;
      activeTab = "network";
      loadNetworkMap();
      focusNetworkRequest.set(null);
    }
  });

  $effect(() => {
    if ($askAiRequest !== null) {
      activeTab = "aichat";
    }
  });

  // Sync local to store when resizing
  $effect(() => {
    const h = tabPanelHeight;
    if (h !== untrack(() => $tabPanelHeightStore)) $tabPanelHeightStore = h;
  });
  // Sync store to local on load
  $effect(() => {
    const h = $tabPanelHeightStore;
    if (h !== untrack(() => tabPanelHeight)) tabPanelHeight = h;
  });

  // Heavy tab modules (and their polling) load only once their tab is opened.
  $effect(() => {
    if (activeTab === "browser") untrack(loadChromeTabManager);
    if (activeTab === "network") untrack(loadNetworkMap);
    if (activeTab === "aichat") {
      untrack(loadAIChat);
      untrack(loadAIConfigPanel);
    }
  });
  function onDividerMousedown(e: MouseEvent) {
    e.preventDefault();
    dragging = true;
    dragStartY = e.clientY;
    dragStartHeight = tabPanelHeight;
    window.addEventListener("mousemove", onDividerMousemove);
    window.addEventListener("mouseup", onDividerMouseup);
  }

  function onDividerMousemove(e: MouseEvent) {
    const delta = e.clientY - dragStartY;
    tabPanelHeight = Math.max(40, Math.min(dragStartHeight + delta, window.innerHeight - 200));
  }

  function onDividerMouseup() {
    dragging = false;
    window.removeEventListener("mousemove", onDividerMousemove);
    window.removeEventListener("mouseup", onDividerMouseup);
  }

  function onDividerKeydown(event: KeyboardEvent) {
    const step = event.shiftKey ? 40 : 20;
    if (event.key === "ArrowUp") {
      event.preventDefault();
      tabPanelHeight = Math.max(40, tabPanelHeight - step);
    } else if (event.key === "ArrowDown") {
      event.preventDefault();
      tabPanelHeight = Math.min(window.innerHeight - 200, tabPanelHeight + step);
    }
  }

  function onAiChatDividerMousedown(e: MouseEvent) {
    e.preventDefault();
    aiChatDragging = true;
    aiChatDragStartY = e.clientY;
    aiChatDragStartHeight = aiChatPanelHeight;
    window.addEventListener("mousemove", onAiChatDividerMousemove);
    window.addEventListener("mouseup", onAiChatDividerMouseup);
  }

  function onAiChatDividerMousemove(e: MouseEvent) {
    const delta = e.clientY - aiChatDragStartY;
    aiChatPanelHeight = Math.max(140, Math.min(aiChatDragStartHeight + delta, 640));
  }

  function onAiChatDividerMouseup() {
    aiChatDragging = false;
    window.removeEventListener("mousemove", onAiChatDividerMousemove);
    window.removeEventListener("mouseup", onAiChatDividerMouseup);
  }

  function onAiChatDividerKeydown(event: KeyboardEvent) {
    const step = event.shiftKey ? 40 : 20;
    if (event.key === "ArrowUp") {
      event.preventDefault();
      aiChatPanelHeight = Math.max(140, aiChatPanelHeight - step);
    } else if (event.key === "ArrowDown") {
      event.preventDefault();
      aiChatPanelHeight = Math.min(640, aiChatPanelHeight + step);
    }
  }

  // AI settings modal state
  let showSettings = $state(false);
  let apiKeyInput = $state("");
  let settingsSaving = $state(false);
  let settingsSavingLock = false;
  let clearingAiCache = $state(false);
  let clearingAiCacheLock = false;
  let settingsError = $state<string | null>(null);
  let settingsSaved = $state(false);
  let apiKeyMissing = $state(false);
  let keyringUnavailable = $state(false);
  let autostartEnabled = $state(false);
  let autostartLoading = $state(true);
  let autostartError = $state<string | null>(null);

  // Fail-closed key check (#192): without a stored key the AI surfaces
  // only fail later with dead-end errors, so say so up front with a CTA.
  async function refreshApiKeyMissing(provider: string) {
    if (!providerRequiresApiKey(provider)) {
      apiKeyMissing = false;
      return;
    }
    let missing = true;
    let unavailable = false;
    try {
      missing = !(await ipcCheckApiKey(provider));
      // A locked keyring is not a missing key: saving again would not help (#150).
      if (missing) unavailable = (await ipcGetApiKeyStatus(provider)) === "unavailable";
    } catch (err) {
      console.warn("[APP] API key check failed:", err);
    }
    // The provider may have changed while the keyring was being read.
    if (provider === $aiProviderConfig.provider) {
      apiKeyMissing = missing;
      keyringUnavailable = unavailable;
    }
  }

  // Runs once preferences are loaded and again whenever the provider changes:
  // each provider has its own key, and a local one needs none.
  let preferencesReady = $state(false);
  let aiProvider = $derived($aiProviderConfig.provider);
  $effect(() => {
    const provider = aiProvider;
    if (preferencesReady) void refreshApiKeyMissing(provider);
  });

  async function handleSaveSettings() {
    if (settingsSavingLock || settingsSaving) return;
    settingsSavingLock = true;
    settingsSaving = true;
    settingsError = null;
    settingsSaved = false;
    try {
      const trimmed = apiKeyInput.trim();
      const needsKey = providerRequiresApiKey($aiProviderConfig.provider);
      if (!trimmed && needsKey) {
        settingsError = t("settings.apiKeyEmpty");
        return;
      }
      if (trimmed || needsKey) {
        const valid = await ipcValidateApiKey($aiProviderConfig.provider, trimmed);
        if (!valid) {
          settingsError = t("settings.apiKeyFailed");
          return;
        }
      }
      await saveAiConfigAction($aiProviderConfig.provider, $aiProviderConfig.model, trimmed);
      const stored = await ipcCheckApiKey($aiProviderConfig.provider);
      if (!stored) {
        settingsError = t("settings.apiKeyKeyringError");
        return;
      }
      settingsSaved = true;
      apiKeyMissing = false;
      apiKeyInput = "";
    } catch (e) {
      settingsError = e instanceof Error ? e.message : String(e);
    } finally {
      settingsSavingLock = false;
      settingsSaving = false;
    }
  }

  // Apply theme engine — primary system handles all CSS variables
  $effect(() => {
    applyThemeTokens($theme as ThemeId);
  });

  $effect(() => {
    document.documentElement.lang = $resolvedLocale;
  });

  $effect(() => {
    if (showSettings) {
      settingsReturnFocusEl = rememberActiveElement();
      loadCloudSync();
    }
  });

  function closeSettings() {
    showSettings = false;
    settingsError = null;
    settingsSaved = false;
    restoreFocus(settingsReturnFocusEl);
  }

  // ColumnKey -> locale key: the settings column list must show and
  // announce localized names, not raw store identifiers (#366, #369).
  const columnLabelKey: Record<string, string> = {
    name: "table.name",
    detail: "table.detail",
    group: "table.group",
    ram: "table.ram",
    cpu: "table.cpu",
    energy: "table.energy",
    network: "table.network",
    uptime: "table.time",
    pid: "table.pid",
    state: "process.state",
  };

  function columnLabel(key: string): string {
    const localeKey = columnLabelKey[key];
    return localeKey ? t(localeKey) : key;
  }

  function handleSettingsKeydown(event: KeyboardEvent) {
    if (event.key === "Escape") {
      closeSettings();
      return;
    }
    trapFocus(event, settingsModalEl);
  }

  function onSearchInput(e: Event) {
    const val = (e.target as HTMLInputElement).value;
    searchValue = val;
    clearTimeout(debounceTimer);
    debounceTimer = setTimeout(() => {
      $search = val;
    }, 150);
  }

  async function loadAutostartState() {
    autostartLoading = true;
    autostartError = null;
    try {
      const autostart = await import("@tauri-apps/plugin-autostart");
      autostartEnabled = await autostart.isEnabled();
    } catch {
      autostartError = t("settings.autostartUnavailable");
    } finally {
      autostartLoading = false;
    }
  }

  async function handleAutostartToggle(e: Event) {
    const next = (e.target as HTMLInputElement).checked;
    autostartError = null;
    const prev = autostartEnabled;
    autostartEnabled = next;
    try {
      const autostart = await import("@tauri-apps/plugin-autostart");
      if (next) await autostart.enable();
      else await autostart.disable();
    } catch {
      autostartEnabled = prev;
      autostartError = t("settings.autostartUpdateFailed");
    }
  }

  async function handleClearAiCache() {
    if (clearingAiCacheLock || clearingAiCache) return;
    clearingAiCacheLock = true;
    clearingAiCache = true;
    try {
      await ipcClearAiCache();
    } catch (e) {
      settingsError = e instanceof Error ? e.message : String(e);
    } finally {
      clearingAiCacheLock = false;
      clearingAiCache = false;
    }
  }

  onMount(() => {
    // SmartAlerts (and its markdown chunk) loads after first paint (#144).
    loadSmartAlerts();
    logger.debug("[APP] onMount started");
    let disposed = false;
    const unlistenFns: Array<() => void> = [];
    const registerUnlistener = (promise: Promise<() => void>) => {
      promise
        .then((fn) => {
          if (disposed) {
            fn();
            return;
          }
          unlistenFns.push(fn);
        })
        .catch((err) => {
          console.warn("[APP] Listener registration failed:", err);
        });
    };

    document.addEventListener("click", handleMarkdownLinkClick, true);
    platform = detectPlatform();
    logger.debug(`[APP] Platform detected: ${platform}`);
    document.documentElement.setAttribute("data-platform", platform);

    // A hidden window pauses the timers but keeps evaluating alerts. `null` until the first
    // visibility event or the initial query answers.
    let windowVisible: boolean | null = null;
    const setWindowVisible = (visible: boolean) => {
      windowVisible = visible;
      setWindowHidden(!visible);
    };
    // A focused window is on screen even if no visibility event was emitted
    // (for example, macOS unhiding the app with Cmd+Tab).
    const onWindowFocus = () => {
      if (windowVisible === false) setWindowVisible(true);
    };
    window.addEventListener("focus", onWindowFocus);

    // Preference subscriptions must only start AFTER loadPreferences()
    // resolves (#155): Svelte stores fire immediately on subscribe, so
    // subscribing earlier debounced-saves the in-memory defaults over
    // the persisted store before the load lands.
    let unsubPrefs: (() => void) | undefined;
    // The locale never writes to the store by itself, so it can follow the
    // preference from the start and the first paint uses the system language.
    const unsubLocale = localePreference.subscribe((val) => {
      locale.set(val);
    });
    let unsubInterval: (() => void) | undefined;
    loadPreferences().then(() => {
      if (disposed) return;
      logger.debug("[APP] Preferences loaded, initializing i18n and polling.");
      initI18n($localePreference);
      startPolling($refreshInterval);
      preferencesReady = true;
      unsubPrefs = initPreferenceSubscriptions();
      // Restart polling when refreshInterval changes dynamically
      let lastInterval = $refreshInterval;
      unsubInterval = refreshInterval.subscribe((val) => {
        if (val !== lastInterval) {
          lastInterval = val;
          stopPolling();
          startPolling(val);
        }
      });
    });
    loadAutostartState();

    registerUnlistener(initSecurityAlertListener());
    registerUnlistener(
      listen<boolean>("window-visibility", (event: { payload: boolean }) => {
        setWindowVisible(event.payload);
      }),
    );

    // Reconcile the initial visibility: the listener above only fires on
    // change, so a window that starts hidden would keep polling until the
    // first visibility event arrives.
    void ipcGetWindowVisible()
      .then((visible) => {
        // A visibility event that already arrived is newer than this answer.
        if (!disposed && windowVisible === null && !visible) setWindowVisible(false);
      })
      .catch(() => {
        // Keep the current polling state if the query fails.
      });

    registerUnlistener(
      listen("navigate-dashboard", () => {
        closeAllModals();
        activeTab = "processes";
        dashboardCollapsed = false;
      }),
    );

    registerUnlistener(
      listen<NotificationTarget>("notification-opened", (event) => {
        openNotificationTarget(event.payload);
      }),
    );

    registerUnlistener(
      listen("hidden-to-tray", () => {
        toast.info(t("tray.stillRunningTitle"), t("tray.stillRunningBody"), 8000);
      }),
    );

    registerUnlistener(
      listen("open-settings", () => {
        closeAllModals();
        showSettings = true;
      }),
    );

    // AI Chat loads on-click (no observer needed since host is inside {#if collapsed})

    logger.debug("[APP] onMount finished");
    return () => {
      logger.debug("[APP] onMount cleanup (disposed)");
      disposed = true;
      document.removeEventListener("click", handleMarkdownLinkClick, true);
      window.removeEventListener("focus", onWindowFocus);
      stopPolling();
      clearTimeout(debounceTimer);
      window.removeEventListener("mousemove", onDividerMousemove);
      window.removeEventListener("mouseup", onDividerMouseup);
      window.removeEventListener("mousemove", onAiChatDividerMousemove);
      window.removeEventListener("mouseup", onAiChatDividerMouseup);
      unsubPrefs?.();
      unsubLocale();
      unsubInterval?.();
      for (const unlisten of unlistenFns) {
        unlisten();
      }
      unlistenFns.length = 0;
    };
  });

  function openDetailForFocused() {
    const pid = get(focusedPid);
    if (pid == null) return;
    const proc = get(processes).find((p) => p.pid === pid);
    // Same path as a double-click: close the other modals first (two open
    // modals each trap Tab and steal focus from each other) and load the
    // details module if it has not been loaded yet.
    if (proc) inspectProcess(proc);
  }

  function handleKeydown(e: KeyboardEvent) {
    const mod = e.metaKey || e.ctrlKey;
    const inInput =
      e.target instanceof HTMLInputElement ||
      e.target instanceof HTMLTextAreaElement;

    if (mod && e.key === "f") {
      e.preventDefault();
      searchInput?.focus();
      return;
    }
    if (mod && e.key === "i") {
      e.preventDefault();
      openDetailForFocused();
      return;
    }
    if (mod && (e.key === "=" || e.key === "+")) {
      e.preventDefault();
      increaseFontSize();
      return;
    }
    if (mod && e.key === "-") {
      e.preventDefault();
      decreaseFontSize();
      return;
    }
    if (mod && e.shiftKey && (e.key === "z" || e.key === "Z")) {
      e.preventDefault();
      toggleZombieKiller();
      return;
    }
    if (e.key === "Escape") {
      if (showPlugins) {
        showPlugins = false;
        return;
      }
      if (showAutomations) {
        showAutomations = false;
        return;
      }
      if (showZombieKiller) {
        showZombieKiller = false;
        return;
      }
      if (showHelpCenter) {
        showHelpCenter = false;
        return;
      }
      if (showSettings) {
        closeSettings();
        return;
      }
      if (detailProcess) {
        detailProcess = null;
        return;
      }
      if (inInput) {
        (e.target as HTMLElement).blur();
        return;
      }
    }
    if (!inInput && shouldKillSelectedFromKeydown(e)) {
      e.preventDefault();
      killSelected();
      return;
    }
  }

  /** Close every modal/overlay so only one is visible at a time. */
  function closeAllModals() {
    detailProcess = null;
    showSecurityReport = false;
    showAutomations = false;
    showZombieKiller = false;
    showPlugins = false;
    showHelpCenter = false;
    activeMetricModal = null;
    if (showSettings) closeSettings();
    resolveConfirmDialog(false);
    closeModalsEpoch.update((n) => n + 1);
  }

  function inspectProcess(proc: ProcessEntry) {
    closeAllModals();
    loadProcessDetailsModal();
    detailProcess = proc;
  }

  function closeDetail() {
    detailProcess = null;
  }

  function openSecurityReport() {
    closeAllModals();
    loadSecurityReportView();
    showSecurityReport = true;
  }

  function toggleAutomations() {
    if (showAutomations) {
      showAutomations = false;
      return;
    }
    closeAllModals();
    loadAutomations();
    showAutomations = true;
  }

  function toggleZombieKiller() {
    if (showZombieKiller) {
      showZombieKiller = false;
      return;
    }
    closeAllModals();
    loadZombieKiller();
    showZombieKiller = true;
  }

  /** A click on an OS notification opens what it was about (#190). */
  function openNotificationTarget(target: NotificationTarget) {
    if (target.view === "automations") {
      showAutomations = false;
      toggleAutomations();
    } else if (target.view === "zombieKiller") {
      showZombieKiller = false;
      toggleZombieKiller();
    } else {
      const proc = get(processes).find((p) => p.pid === target.pid && p.name === target.name);
      if (proc) inspectProcess(proc);
      else toast.info(t("alerts.title"), t("alerts.notificationProcessGone", { name: target.name, pid: target.pid }));
    }
  }

  function openPlugins() {
    closeAllModals();
    loadPlugins();
    showPlugins = true;
  }

  function openHelpCenter() {
    closeAllModals();
    loadHelpCenterModal();
    showHelpCenter = true;
  }

  function openMetricModal(metric: "cpu" | "ram" | "network" | "swap" | "processes") {
    closeAllModals();
    loadSystemMetricModal();
    activeMetricModal = metric;
  }

  let visibleColumns = $derived.by(() => {
    if ($userMode === "pro") return $columns;
    return {
      ...$columns,
      detail: false,
      energy: false,
      network: false,
      uptime: false,
      pid: false,
      state: false,
    };
  });

  let basicModeNetworkHint = $derived($userMode === "basic");

  $effect(() => {
    if (showSettings) {
      const rafId = requestAnimationFrame(() => focusFirstFocusable(settingsModalEl));
      return () => cancelAnimationFrame(rafId);
    }
  });
  let activeTab = $state<"processes" | "network" | "browser" | "aichat" | "settings">("processes");

</script>

<svelte:window onkeydown={handleKeydown} />

<AppLayout fontSize={$fontSize}>
  {#snippet header()}
    <AppHeader
      searchValue={searchValue}
      onsearch={onSearchInput}
      onclearsearch={() => { searchValue = ""; $search = ""; }}
      selectedCount={$selectedCount}
      selectedRamMB={$selectedRamMB}
      grouping={$grouping}
      totalFindings={$totalFindings}
      aiLoading={$aiLoading}
      aiProfile={$aiProfile}
      fontSize={$fontSize}
      onselectall={selectAllVisible}
      onselectnone={selectNone}
      onkillselected={killSelected}
      ontogglegrouping={() => $grouping = !$grouping}
      onchangepofile={(value: string) => $aiProfile = value}
      onanalyze={() => analyzeWithAi($aiProviderConfig.provider, $aiProviderConfig.model)}
      onopensecurity={openSecurityReport}
      ontoggledashboard={() => dashboardCollapsed = !dashboardCollapsed}
      dashboardCollapsed={dashboardCollapsed}
      ontoggleautomations={toggleAutomations}
      onopenplugins={openPlugins}
      onopensettings={() => { closeAllModals(); showSettings = true; }}
      onopenhelp={openHelpCenter}
      ondecreasefont={decreaseFontSize}
      onincreasefont={increaseFontSize}
      onsetfont={setFontSize}
    />
  {/snippet}

  {#snippet main()}
    <SystemDashboard
      collapsed={dashboardCollapsed}
      mode={$userMode}
      layout={$dashboardLayout}
      onopenmetric={openMetricModal}
    />

    {#if apiKeyMissing}
      <div class="api-key-banner" role="status">
        <span>{t(keyringUnavailable ? "settings.apiKeyUnavailable" : "settings.apiKeyMissing")}</span>
        <Button variant="secondary" size="sm" onclick={() => { closeAllModals(); showSettings = true; }}>{t("settings.openAiSettings")}</Button>
      </div>
    {/if}

    <AiSuggestionsPanel
      suggestions={$aiSuggestions}
      error={$aiError}
      oninspect={(pid: number) => {
        const proc = $processes.find((p) => p.pid === pid);
        if (proc) inspectProcess(proc);
      }}
      onretry={() => analyzeWithAi($aiProviderConfig.provider, $aiProviderConfig.model)}
      onopensettings={() => { closeAllModals(); showSettings = true; }}
      ondismiss={dismissAiSuggestions}
    />

    <NavigationTabs
      showNetwork={$profilePreset !== "minimal"}
      showBrowser={$profilePreset !== "minimal"}
      {activeTab}
      ontabchange={(t) => {
        activeTab = t;
        if (t === "browser") loadChromeTabManager();
        if (t === "network") loadNetworkMap();
      }}
    />
    
    <div class="main-content-area">
      {#if $metricsError && !(activeTab === "processes" && $processes.length === 0)}
        <div class="metrics-error-banner" role="alert">
          <span>{t("processes.metricsUnavailable", { error: $metricsError })}</span>
          <Button variant="ghost" onclick={() => void fetchMetrics()}>{t("common.retry")}</Button>
        </div>
      {/if}
      {#if activeTab === "processes"}
        <div class="tab-pane" id="nav-panel-processes" role="tabpanel" aria-labelledby="nav-tab-processes" tabindex="0">
          {#if $loading}
            <div class="loading-shell" role="status" aria-busy="true" aria-label={t("common.loadingAria")}>
              <div class="loading-toolbar-card">
                <Skeleton width="22%" height="14px" borderRadius="999px" />
                <Skeleton width="100%" height="42px" borderRadius="14px" />
              </div>
              <div class="loading-table-card">
                <div class="loading-table-header">
                  <Skeleton width="14%" height="12px" borderRadius="999px" />
                  <Skeleton width="10%" height="12px" borderRadius="999px" />
                  <Skeleton width="12%" height="12px" borderRadius="999px" />
                </div>
                <div class="loading-table-body">
                  {#each Array(12) as _, i}
                    <Skeleton width="100%" height="24px" borderRadius="4px" />
                  {/each}
                </div>
              </div>
            </div>
          {:else if $metricsError && $processes.length === 0}
            <div class="metrics-error-panel" role="alert">
              <span>{t("processes.metricsUnavailable", { error: $metricsError })}</span>
              <Button variant="primary" onclick={() => void fetchMetrics()}>{t("common.retry")}</Button>
            </div>
          {:else}
            <ProcessTable processes={$filtered} grouping={$grouping} columns={visibleColumns} columnOrder={$columnOrder} oninspect={inspectProcess} />
          {/if}
        </div>
      {/if}

      {#if activeTab === "network"}
        <div class="tab-pane scrollable-pane" id="nav-panel-network" role="tabpanel" aria-labelledby="nav-tab-network" tabindex="0">
          {#if basicModeNetworkHint}
            <div class="mode-hint-card" role="note">
              <span class="mode-hint-label">{t("common.userView")}</span>
              <span class="mode-hint-text">{t("profiles.proHint")}</span>
            </div>
          {/if}
          {#if networkMapPromise}
            {#await networkMapPromise then NetworkMapModule}
              <NetworkMapModule.default filter={searchValue} />
            {:catch}
              <LazyLoadError onretry={() => retryLazy(() => (networkMapPromise = null), loadNetworkMap)} />
            {/await}
          {:else}
            <div class="lazy-panel-fallback">
              <Skeleton width="100%" height="100%" borderRadius="12px" />
            </div>
          {/if}
        </div>
      {/if}

      {#if activeTab === "browser"}
        <div class="tab-pane scrollable-pane" id="nav-panel-browser" role="tabpanel" aria-labelledby="nav-tab-browser" tabindex="0">
          {#if chromeTabManagerPromise}
            {#await chromeTabManagerPromise then ChromeTabManagerModule}
              <ChromeTabManagerModule.default filter={searchValue} />
            {:catch}
              <LazyLoadError onretry={() => retryLazy(() => (chromeTabManagerPromise = null), loadChromeTabManager)} />
            {/await}
          {:else}
            <div class="lazy-panel-fallback">
              <Skeleton width="100%" height="100%" borderRadius="12px" />
            </div>
          {/if}
        </div>
      {/if}

      {#if activeTab === "aichat"}
        <div class="tab-pane scrollable-pane aichat-pane" id="nav-panel-aichat" role="tabpanel" aria-labelledby="nav-tab-aichat" tabindex="0" bind:this={aiChatHost}>
          {#if aiConfigPanelPromise}
            {#await aiConfigPanelPromise then AIConfigPanelModule}
              <AIConfigPanelModule.default
                isCollapsed={$aiConfigCollapsedStore}
                ontoggle={() => $aiConfigCollapsedStore = !$aiConfigCollapsedStore}
                onopensettings={() => { closeAllModals(); showSettings = true; }}
              />
            {:catch}
              <LazyLoadError onretry={() => retryLazy(() => (aiConfigPanelPromise = null), loadAIConfigPanel)} />
            {/await}
          {/if}
          {#if aiChatPromise}
            {#await aiChatPromise}
              <div class="lazy-panel-fallback">
                <Skeleton width="100%" height="100%" borderRadius="12px" />
              </div>
            {:then AIChatModule}
              <AIChatModule.default onopensettings={() => { closeAllModals(); showSettings = true; }} />
            {:catch}
              <LazyLoadError onretry={() => retryLazy(() => (aiChatPromise = null), loadAIChat)} />
            {/await}
          {:else}
            <div class="lazy-panel-fallback">
              <Skeleton width="100%" height="100%" borderRadius="12px" />
            </div>
          {/if}
        </div>
      {/if}

      {#if activeTab === "settings"}
        <div class="tab-pane scrollable-pane settings-pane" id="nav-panel-settings" role="tabpanel" aria-labelledby="nav-tab-settings" tabindex="0">
          <div class="settings-pane-content">
            <ProfileSettings />
            <div class="settings-pane-actions">
              <Button variant="secondary" onclick={() => { closeAllModals(); showSettings = true; }}>{t("settings.openAiSettings")}</Button>
            </div>
          </div>
        </div>
      {/if}
    </div>
  {/snippet}

  {#snippet footer()}
    <AppStatusBar 
      filteredCount={$filtered.length}
      totalCount={$processes.length}
      selectedCount={$selectedCount}
      selectedRamMB={$selectedRamMB}
    />
  {/snippet}

  {#snippet modals()}
{#if detailProcess}
  {#if processDetailsModalPromise}
    {#await processDetailsModalPromise then ProcessDetailsModalModule}
      <ProcessDetailsModalModule.default
        process={detailProcess}
        onclose={closeDetail}
        onopensettings={() => { closeAllModals(); showSettings = true; }}
      />
    {:catch}
      <LazyLoadError onretry={() => retryLazy(() => (processDetailsModalPromise = null), loadProcessDetailsModal)} />
    {/await}
  {/if}
{/if}

{#if showSettings}
  <div class="backdrop" onmousedown={closeSettingsFromBackdrop} role="presentation">
    <div class="settings-modal" bind:this={settingsModalEl} onkeydown={handleSettingsKeydown} onmousedown={stopMouseEventPropagation} role="dialog" aria-modal="true" aria-labelledby="settings-title" tabindex="-1">
      <div class="settings-header">
        <h2 class="settings-title" id="settings-title">{t("settings.aiTitle")}</h2>
        <Button variant="ghost" size="icon" class="settings-close-button" onclick={closeSettings} aria-label={t("settings.closeSettings")}>&times;</Button>
      </div>
      <div class="settings-body">
        <div class="settings-row">
          <label class="settings-label" for="provider-select">{t("settings.provider")}</label>
          <select
            id="provider-select"
            class="settings-select"
            value={$aiProviderConfig.provider}
            onchange={(e: Event) => {
              const newProvider = (e.target as HTMLSelectElement).value as AiProviderKind;
              aiProviderConfig.update((c) => ({ ...c, provider: newProvider }));
            }}
          >
            {#each AI_PROVIDERS as p}
              <option value={p.id}>{t(p.label)}</option>
            {/each}
          </select>
        </div>
        <div class="settings-row">
          <label class="settings-label" for="model-input">{t("settings.model")}</label>
          <input
            id="model-input"
            class="settings-input"
            type="text"
            placeholder={t("settings.modelPlaceholder")}
            value={$aiProviderConfig.model}
            oninput={(e: Event) => {
              aiProviderConfig.update((c) => ({ ...c, model: (e.target as HTMLInputElement).value }));
            }}
          />
        </div>
        <div class="settings-row">
          <label class="settings-label" for="api-key-input">{t("settings.apiKey")}</label>
          <input
            id="api-key-input"
            class="settings-input"
            type="password"
            placeholder={t("settings.apiKeyPlaceholder", { provider: t(AI_PROVIDERS.find((p) => p.id === $aiProviderConfig.provider)?.label ?? "") })}
            bind:value={apiKeyInput}
          />
        </div>
        {#if settingsError}
          <div class="settings-error">{settingsError}</div>
        {/if}
        {#if settingsSaved}
          <div class="settings-success">{t("settings.apiKeySaved")}</div>
        {/if}

        <div class="settings-divider"></div>
        <div class="settings-section-label">{t("settings.columns")}</div>
        <div class="settings-columns-list">
          {#each $columnOrder as key, i (key)}
            <div class="col-order-row">
              <input
                type="checkbox"
                aria-label={columnLabel(key)}
                checked={$columns[key]}
                onchange={() => columns.update((c) => ({ ...c, [key]: !c[key as keyof typeof c] }))}
              />
              <span class="col-order-name">{columnLabel(key)}</span>
              <div class="col-order-btns">
                <Button
                  class="col-move-btn"
                  variant="ghost"
                  size="sm"
                  cooldownMs={0}
                  disabled={i === 0}
                  onclick={() => moveColumnUp(key)}
                  title={t("settings.moveUp")}
                  aria-label={t("settings.moveColumnUp", { column: columnLabel(key) })}
                >&#9650;</Button>
                <Button
                  class="col-move-btn"
                  variant="ghost"
                  size="sm"
                  cooldownMs={0}
                  disabled={i === $columnOrder.length - 1}
                  onclick={() => moveColumnDown(key)}
                  title={t("settings.moveDown")}
                  aria-label={t("settings.moveColumnDown", { column: columnLabel(key) })}
                >&#9660;</Button>
              </div>
            </div>
          {/each}
        </div>

        <div class="settings-divider"></div>
        <div class="settings-section-label">{t("settings.appearance")}</div>
        <div class="settings-row">
          <label class="settings-label" for="layout-mode-select">{t("settings.layoutMode")}</label>
          <div class="settings-field-stack">
            <select id="layout-mode-select" class="settings-select" value={$layoutModeStore} onchange={(e: Event) => { $layoutModeStore = (e.target as HTMLSelectElement).value as "tabs" | "split"; }}>
              <option value="tabs">{t("settings.layoutTabs")}</option>
              <option value="split">{t("settings.layoutSplit")}</option>
            </select>
            <span class="settings-hint">{t("settings.layoutModeHelp")}</span>
          </div>
        </div>
        <div class="settings-row">
          <label class="settings-label" for="user-mode-select">{t("common.userView")}</label>
          <div class="settings-field-stack">
            <select
              id="user-mode-select"
              class="settings-select"
              value={$userMode}
              onchange={(e: Event) => { $userMode = (e.target as HTMLSelectElement).value === "basic" ? "basic" : "pro"; }}
            >
              <option value="basic">{t("profiles.basic")}</option>
              <option value="pro">{t("profiles.pro")}</option>
            </select>
            <span class="settings-hint">{t("common.userViewHelp")}</span>
          </div>
        </div>
        <div class="settings-row">
          <label class="settings-label" for="theme-select">{t("settings.theme")}</label>
          <ThemeSelector />
        </div>
        <div class="settings-row">
          <label class="settings-label" for="locale-select">{t("settings.language")}</label>
          <select
            id="locale-select"
            class="settings-select"
            value={$localePreference}
            onchange={(e: Event) => { $localePreference = (e.target as HTMLSelectElement).value as LocaleCode; }}
          >
            <option value="auto">{t("settings.langAuto")}</option>
            <option value="en">{t("settings.langEn")}</option>
            <option value="es">{t("settings.langEs")}</option>
          </select>
        </div>

        <div class="settings-divider"></div>
        <div class="settings-section-label">{t("settings.performance")}</div>
        <div class="settings-row">
          <label class="settings-label" for="idle-threshold">{t("settings.idleCpu")}</label>
          <div class="settings-field-stack">
            <input
              id="idle-threshold"
              class="settings-input"
              type="number"
              step="0.1"
              min={MIN_IDLE_THRESHOLD}
              max={MAX_IDLE_THRESHOLD}
              value={$idleThreshold}
              oninput={(e: Event) => {
                const v = parseFloat((e.target as HTMLInputElement).value);
                if (!isNaN(v) && v >= MIN_IDLE_THRESHOLD && v <= MAX_IDLE_THRESHOLD) {
                  $idleThreshold = v;
                }
              }}
            />
            <span class="settings-hint">{t("settings.idleHint")}</span>
          </div>
        </div>
        <div class="settings-row">
          <label class="settings-label" for="poll-interval">{t("settings.pollInterval")}</label>
          <input
            id="poll-interval"
            class="settings-input"
            type="number"
            min="500"
            max="10000"
            step="100"
            value={$refreshInterval}
            oninput={(e: Event) => {
              const v = parseInt((e.target as HTMLInputElement).value, 10);
              if (!Number.isNaN(v) && v >= 500 && v <= 10000) {
                $refreshInterval = v;
              }
            }}
          />
        </div>
        <div class="settings-row">
          <label class="settings-label" for="automation-interval">{t("settings.automationInterval")}</label>
          <input
            id="automation-interval"
            class="settings-input"
            type="number"
            min="1"
            max="300"
            step="1"
            value={$automationIntervalSecs}
            oninput={(e: Event) => {
              const v = parseInt((e.target as HTMLInputElement).value, 10);
              if (!Number.isNaN(v) && v >= 1 && v <= 300) {
                $automationIntervalSecs = v;
              }
            }}
          />
        </div>
        <div class="settings-row">
          <label class="settings-label" for="ai-cache-ttl">{t("settings.aiCacheTtl")}</label>
          <div class="settings-field-stack">
            <input
              id="ai-cache-ttl"
              class="settings-input"
              type="number"
              min={MIN_AI_CACHE_TTL_MINUTES}
              max={MAX_AI_CACHE_TTL_MINUTES}
              step="1"
              value={$aiCacheTtlMinutes}
              oninput={(e: Event) => {
                const v = parseInt((e.target as HTMLInputElement).value, 10);
                if (!Number.isNaN(v) && v >= MIN_AI_CACHE_TTL_MINUTES && v <= MAX_AI_CACHE_TTL_MINUTES) {
                  $aiCacheTtlMinutes = v;
                }
              }}
            />
            <span class="settings-hint">{t("settings.aiCacheTtlHelp")}</span>
          </div>
        </div>
        <div class="settings-row">
          <label class="settings-label" for="clear-ai-cache">{t("settings.aiCache")}</label>
          <Button id="clear-ai-cache" variant="ghost" disabled={clearingAiCache} onclick={handleClearAiCache}>{t("settings.clearCache")}</Button>
        </div>
        <div class="settings-row">
          <label class="settings-label" for="autostart-toggle">{t("settings.autostart")}</label>
          <label class="settings-toggle" for="autostart-toggle">
            <input
              id="autostart-toggle"
              type="checkbox"
              checked={autostartEnabled}
              disabled={autostartLoading}
              onchange={handleAutostartToggle}
            />
            <span>{t("settings.launchAtLogin")}</span>
          </label>
        </div>
        {#if autostartError}
          <div class="settings-error">{autostartError}</div>
        {/if}
        {#if cloudSyncPromise}
          {#await cloudSyncPromise then CloudSyncModule}
            <CloudSyncModule.default />
          {:catch}
            <LazyLoadError onretry={() => retryLazy(() => (cloudSyncPromise = null), loadCloudSync)} />
          {/await}
        {/if}
      </div>
      <div class="settings-footer">
        <Button
          variant="primary"
          onclick={handleSaveSettings}
          disabled={settingsSaving || (!apiKeyInput && providerRequiresApiKey($aiProviderConfig.provider))}
        >
          {settingsSaving ? t("settings.saving") : t("settings.saveApiKey")}
        </Button>
      </div>
    </div>
  </div>
{/if}

{#if showSecurityReport}
  {#if securityReportViewPromise}
    {#await securityReportViewPromise then SecurityReportViewModule}
      <SecurityReportViewModule.default onclose={() => showSecurityReport = false} />
    {:catch}
      <LazyLoadError onretry={() => retryLazy(() => (securityReportViewPromise = null), loadSecurityReportView)} />
    {/await}
  {/if}
{/if}

<ToastContainer />
{#if smartAlertsPromise}
  {#await smartAlertsPromise then SmartAlertsModule}
    <SmartAlertsModule.default />
  {:catch}
    <LazyLoadError onretry={() => retryLazy(() => (smartAlertsPromise = null), loadSmartAlerts)} />
  {/await}
{/if}

{#if showAutomations}
  {#if automationsPromise}
    {#await automationsPromise then AutomationsModule}
      <AutomationsModule.default onclose={() => showAutomations = false} />
    {:catch}
      <LazyLoadError onretry={() => retryLazy(() => (automationsPromise = null), loadAutomations)} />
    {/await}
  {/if}
{/if}

{#if showZombieKiller}
  {#if zombieKillerPromise}
    {#await zombieKillerPromise then ZombieKillerModule}
      <ZombieKillerModule.default onclose={() => (showZombieKiller = false)} />
    {:catch}
      <LazyLoadError onretry={() => retryLazy(() => (zombieKillerPromise = null), loadZombieKiller)} />
    {/await}
  {/if}
{/if}

{#if showPlugins}
  {#if pluginsPromise}
    {#await pluginsPromise then PluginsModule}
      <PluginsModule.default onclose={() => showPlugins = false} />
    {:catch}
      <LazyLoadError onretry={() => retryLazy(() => (pluginsPromise = null), loadPlugins)} />
    {/await}
  {/if}
{/if}

{#if showHelpCenter}
  {#if helpCenterModalPromise}
    {#await helpCenterModalPromise then HelpCenterModalModule}
      <HelpCenterModalModule.default onclose={() => showHelpCenter = false} />
    {:catch}
      <LazyLoadError onretry={() => retryLazy(() => (helpCenterModalPromise = null), loadHelpCenterModal)} />
    {/await}
  {/if}
{/if}

{#if activeMetricModal}
  {#if systemMetricModalPromise}
    {#await systemMetricModalPromise then SystemMetricModalModule}
      <SystemMetricModalModule.default metric={activeMetricModal} mode={$userMode} onclose={() => activeMetricModal = null} oninspect={(proc: ProcessEntry) => { activeMetricModal = null; inspectProcess(proc); }} />
    {:catch}
      <LazyLoadError onretry={() => retryLazy(() => (systemMetricModalPromise = null), loadSystemMetricModal)} />
    {/await}
  {/if}
{/if}

<ConfirmDialog />

  {/snippet}
</AppLayout>
<style>
  @media (prefers-reduced-motion: reduce) {
    :global(*),
    :global(*::before),
    :global(*::after) {
      animation-duration: 0.01ms !important;
      animation-iteration-count: 1 !important;
      transition-duration: 0.01ms !important;
      scroll-behavior: auto !important;
    }
  }

  @media print {
    :global(.toast-container),
    :global(.modal-backdrop),
    :global(.smart-alerts-container),
    :global(.toolbar-actions) {
      display: none !important;
    }
    :global(body) {
      overflow: visible !important;
      height: auto !important;
    }
  }

  /* ==============================
     GLOBAL RESET & BASE
     ============================== */
  :global(*) {
    box-sizing: border-box;
  }

  :global(body) {
    margin: 0;
    padding: 0;
    font-family: -apple-system, BlinkMacSystemFont, "SF Pro Text", "Segoe UI",
      Roboto, "Helvetica Neue", sans-serif;
    font-size: var(--base-font-size, 12px);
    background: var(--bg-primary, #0a0a0b);
    color: var(--text-primary, #ededef);
    overflow: hidden;
    height: 100vh;
    -webkit-font-smoothing: antialiased;
  }

  /* Markup must not carry style="..." attributes: the app CSP (style-src
     'self') rejects them. Use classes, or interpolated values that Svelte
     writes through the CSSOM. */
  .mode-hint-card {
    border: 1px solid var(--border);
    border-radius: 16px;
    background: color-mix(in srgb, var(--bg-card, var(--bg-secondary)) 98%, white 2%);
    padding: 14px 16px;
    margin: 12px 16px;
    display: flex;
    flex-direction: column;
    gap: 6px;
  }

  .mode-hint-label {
    color: var(--accent);
    text-transform: uppercase;
    font-size: calc(var(--base-font-size) * 0.75);
    font-weight: 800;
    letter-spacing: 0.5px;
  }

  .mode-hint-text {
    font-size: calc(var(--base-font-size) * 0.95);
    line-height: 1.4;
  }

  /* ... layout ... */
  .main-content-area {
    display: flex;
    flex-direction: column;
    flex: 1 1 0%;
    min-height: 0;
    overflow: hidden;
    background: var(--bg-primary, #0a0a0b);
  }

  .tab-pane {
    display: flex;
    flex-direction: column;
    flex: 1 1 0%;
    min-height: 0;
    overflow: hidden;
    position: relative;
  }

  .tab-pane.scrollable-pane {
    overflow-y: auto;
  }

  .aichat-pane {
    overflow-y: auto;
  }

  /* ==============================
     MODALS & BACKDROPS
     ============================== */
  .backdrop {
    position: fixed;
    inset: 0;
    background: rgba(0, 0, 0, 0.7);
    display: flex;
    align-items: center;
    justify-content: center;
    z-index: 1000;
  }

  .settings-modal {
    background: var(--bg-primary);
    border: 1px solid var(--border);
    border-radius: 12px;
    width: 600px;
    max-width: 90vw;
    max-height: 80vh;
    display: flex;
    flex-direction: column;
    box-shadow: 0 16px 32px rgba(0, 0, 0, 0.5);
    overflow: hidden;
  }

  .settings-header {
    display: flex;
    justify-content: space-between;
    align-items: center;
    padding: 16px 20px;
    border-bottom: 1px solid var(--border);
    background: var(--bg-secondary);
  }

  .settings-title {
    margin: 0;
    font-size: calc(var(--base-font-size) * 1.2);
    font-weight: 600;
  }

  .settings-body {
    padding: 20px;
    overflow-y: auto;
    display: flex;
    flex-direction: column;
    gap: 16px;
  }

  .settings-row {
    display: flex;
    align-items: center;
    gap: 12px;
  }

  .settings-label {
    min-width: 140px;
    font-weight: 500;
  }

  .settings-input {
    flex: 1;
    background: var(--bg-secondary);
    border: 1px solid var(--border);
    color: var(--text-primary);
    padding: 8px 12px;
    border-radius: 6px;
    font-size: var(--base-font-size);
  }

  .settings-hint {
    font-size: calc(var(--base-font-size) * 0.85);
    color: var(--text-secondary);
    margin-top: 4px;
  }

  .settings-footer {
    display: flex;
    justify-content: flex-end;
    gap: 10px;
    padding: 16px 20px;
    border-top: 1px solid var(--border);
    background: var(--bg-secondary);
  }

  .lazy-panel-fallback {
    display: flex;
    justify-content: center;
    align-items: center;
    flex: 1;
    padding: 20px;
    height: 100%;
  }

  /* Re-add loading card styles specifically for the process table skeleton */
  .loading-shell {
    display: flex;
    flex-direction: column;
    gap: 16px;
    padding: 16px;
    height: 100%;
  }

  .loading-toolbar-card,
  .loading-table-card {
    border: 1px solid var(--border);
    border-radius: 16px;
    background: var(--bg-secondary);
    padding: 16px;
  }

  .loading-toolbar-card {
    display: flex;
    flex-direction: column;
    gap: 12px;
  }

  .loading-table-card {
    flex: 1;
    display: flex;
    flex-direction: column;
    gap: 12px;
  }

  .loading-table-header {
    display: flex;
    gap: 16px;
    padding-bottom: 8px;
    border-bottom: 1px solid var(--border);
  }

  .loading-table-body {
    display: flex;
    flex-direction: column;
    gap: 8px;
  }

  /* ==============================
     SETTINGS TAB PANE
     ============================== */
  .api-key-banner {
    display: flex;
    align-items: center;
    gap: 12px;
    padding: 8px 12px;
    border-bottom: 1px solid var(--border, #2a2a3a);
    background: var(--bg-secondary, #121214);
    color: var(--text-primary, #e8e8e8);
    font-size: 13px;
  }

  .api-key-banner span {
    flex: 1;
  }

  .settings-pane-content {
    padding: 20px 24px;
    display: flex;
    flex-direction: column;
    gap: 20px;
    width: 100%;
  }

  .settings-pane-actions {
    padding-top: 12px;
    border-top: 1px solid var(--border);
  }

  /* ==============================
     SETTINGS MODAL — Missing styles
     ============================== */
  .settings-divider {
    height: 1px;
    background: var(--border);
    margin: 4px 0;
  }

  .settings-section-label {
    font-size: calc(var(--base-font-size) * 0.85);
    font-weight: 700;
    text-transform: uppercase;
    letter-spacing: 0.6px;
    color: var(--text-secondary);
    margin-bottom: -4px;
  }

  .settings-select {
    flex: 1;
    background: var(--bg-secondary);
    border: 1px solid var(--border);
    color: var(--text-primary);
    padding: 8px 12px;
    border-radius: 6px;
    font-size: var(--base-font-size);
    cursor: pointer;
    appearance: none;
    background-image: url("data:image/svg+xml,%3Csvg xmlns='http://www.w3.org/2000/svg' width='12' height='12' viewBox='0 0 24 24' fill='none' stroke='%23a1a1aa' stroke-width='2'%3E%3Cpath d='M6 9l6 6 6-6'/%3E%3C/svg%3E");
    background-repeat: no-repeat;
    background-position: right 10px center;
    padding-right: 32px;
  }

  .settings-select:hover {
    border-color: var(--accent);
  }

  .settings-select:focus-visible {
    outline: 1px solid var(--accent);
    outline-offset: 1px;
  }

  .settings-field-stack {
    flex: 1;
    display: flex;
    flex-direction: column;
    gap: 4px;
  }

  .metrics-error-banner {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 12px;
    margin: 0 12px 8px;
    padding: 8px 12px;
    border: 1px solid var(--danger);
    border-radius: 8px;
    color: var(--text-primary);
    background: color-mix(in srgb, var(--danger) 12%, var(--bg-secondary));
    font-size: calc(var(--base-font-size) * 0.9);
  }

  .metrics-error-panel {
    display: flex;
    flex-direction: column;
    align-items: center;
    gap: 12px;
    padding: 32px 16px;
    color: var(--danger);
    text-align: center;
  }

  .settings-error {
    color: var(--danger);
    font-size: calc(var(--base-font-size) * 0.9);
    padding: 6px 10px;
    border-radius: 6px;
    background: color-mix(in srgb, var(--danger) 12%, var(--bg-secondary));
  }

  .settings-success {
    color: var(--success);
    font-size: calc(var(--base-font-size) * 0.9);
    padding: 6px 10px;
    border-radius: 6px;
    background: color-mix(in srgb, var(--success) 12%, var(--bg-secondary));
  }

  .settings-toggle {
    display: flex;
    align-items: center;
    gap: 8px;
    cursor: pointer;
    font-size: var(--base-font-size);
    color: var(--text-primary);
  }

  .settings-toggle input[type="checkbox"] {
    width: 16px;
    height: 16px;
    accent-color: var(--accent);
    cursor: pointer;
  }

  /* Column reorder list */
  .settings-columns-list {
    display: flex;
    flex-direction: column;
    gap: 2px;
    background: var(--bg-secondary);
    border: 1px solid var(--border);
    border-radius: 8px;
    padding: 4px;
    max-height: 260px;
    overflow-y: auto;
  }

  .col-order-row {
    display: flex;
    align-items: center;
    gap: 10px;
    padding: 6px 10px;
    border-radius: 6px;
    transition: background 0.15s;
  }

  .col-order-row:hover {
    background: var(--bg-hover);
  }

  .col-order-row input[type="checkbox"] {
    width: 16px;
    height: 16px;
    accent-color: var(--accent);
    cursor: pointer;
    flex-shrink: 0;
  }

  .col-order-name {
    flex: 1;
    font-size: var(--base-font-size);
    font-weight: 500;
    color: var(--text-primary);
  }

  .col-order-btns {
    display: flex;
    gap: 2px;
  }


</style>
