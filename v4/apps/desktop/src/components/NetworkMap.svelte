<script lang="ts">
  import { AlertTriangle } from "lucide-svelte";
  import ContextAiChat from "./ContextAiChat.svelte";
  import ConnectionDetail from "./network/ConnectionDetail.svelte";
  import NetworkAlertConfig from "./NetworkAlertConfig.svelte";
  import { onDestroy, untrack } from "svelte";
  import { networkConnections, networkTelemetryStatus } from "../stores/security";
  import { metricsHistory } from "../stores/metricsHistory";
  import { theme } from "../stores/preferences";
  import { formatBytes, formatRate, compareStringsNumeric } from "../lib/formatting";
  import { fade } from "svelte/transition";
  import type { MetricsSnapshot } from "../stores/metricsHistory";
  import type { NetworkConnection } from "../lib/types";
  import type { Time } from "lightweight-charts";
  import { t } from "../lib/i18n";
  import { withAlpha } from "../lib/colorAlpha";
  import { captureBackendUnavailableHint, captureNeedsPrivilegeHint, captureUnsupportedHint, formatCaptureBackendLabel, formatConnectionState, formatDirectionLabel } from "../lib/localizedUi";
  import {
    NETWORK_PANEL_DEFAULT_HEIGHT,
    NETWORK_SIDE_PANEL_DEFAULT_WIDTH,
    NETWORK_CANVAS_LEFT_MARGIN,
    NETWORK_CANVAS_RIGHT_INSET,
    BYTES_PER_KB,
  } from "../lib/constants";

  interface Props {
    mode?: "basic" | "pro";
    extraHeight?: number;
    filter?: string;
  }

  let { mode = "pro", extraHeight = 0, filter = "" }: Props = $props();

  let collapsed = $state(false);
  let activeTab = $state<"map" | "table" | "traffic">("map");
  let panelHeight = $state(NETWORK_PANEL_DEFAULT_HEIGHT);
  let dragMode = $state<"content" | null>(null);
  let sidePanelWidth = $state(NETWORK_SIDE_PANEL_DEFAULT_WIDTH);
  let sideDragMode = $state<"sidebar" | null>(null);
  let dragStartY = 0;
  let dragStartHeight = NETWORK_PANEL_DEFAULT_HEIGHT;
  let dragStartX = 0;
  let dragStartWidth = NETWORK_SIDE_PANEL_DEFAULT_WIDTH;
  let chartLoadFailed = $state(false);
  let proMode = $derived(mode === "pro");
  let aiChatRef: ReturnType<typeof ContextAiChat> | undefined = $state();
  let selectedNodeId = $state<string | null>(null);
  let selectedConnections = $derived($networkConnections.filter(c => c.remote_addr === selectedNodeId));


  // Group connections by process, then by domain
  interface ProcessNode {
    name: string;
    pid: number;
    domains: DomainNode[];
    totalConns: number;
    bytesRecv: number;
  }

  interface DomainNode {
    hostname: string;
    port: number;
    protocol: string;
    count: number;
    bytesRecv: number;
  }

  let processNodes = $derived.by((): ProcessNode[] => {
    if (collapsed) return [];
    const byProc = new Map<string, { pid: number; bytesRecv: number; totalConns: number; domains: Map<string, DomainNode> }>();

    for (const conn of $networkConnections) {
      const key = conn.process_name;
      if (!byProc.has(key)) {
        byProc.set(key, { pid: conn.pid, bytesRecv: 0, totalConns: 0, domains: new Map() });
      }
      const proc = byProc.get(key)!;
      proc.bytesRecv += conn.bytes_recv;
      proc.totalConns++;
      
      const domKey = `${conn.remote_addr}:${conn.remote_port}`;
      const existing = proc.domains.get(domKey);
      if (existing) {
        existing.count++;
        existing.bytesRecv += conn.bytes_recv;
      } else {
        proc.domains.set(domKey, {
          hostname: conn.remote_addr,
          port: conn.remote_port,
          protocol: conn.protocol,
          count: 1,
          bytesRecv: conn.bytes_recv,
        });
      }
    }

    return [...byProc.entries()]
      .map(([name, data]) => ({
        name,
        pid: data.pid,
        bytesRecv: data.bytesRecv,
        domains: [...data.domains.values()].sort((a, b) => b.count - a.count),
        totalConns: data.totalConns,
      }))
      .sort((a, b) => b.totalConns - a.totalConns);
  });

  let heavyDownloaders = $derived(processNodes.filter(p => p.bytesRecv > 1024 * 1024 * 50)); // > 50MB
  let networkAlertsEnabled = $state(true);

  let totalConnections = $derived($networkConnections.length);
  let processCount = $derived(new Set($networkConnections.map((conn) => `${conn.process_name}:${conn.pid}`)).size);
  let hasTrafficData = $derived($metricsHistory.length > 0 || $networkTelemetryStatus.totalRxBytesPerSec > 0 || $networkTelemetryStatus.totalTxBytesPerSec > 0);

  // Peak and session stats from history
  let peakRx = $derived($metricsHistory.reduce((max, s) => Math.max(max, s.netRx), 0));
  let peakTx = $derived($metricsHistory.reduce((max, s) => Math.max(max, s.netTx), 0));
  let hasAnyNetworkData = $derived(totalConnections > 0 || hasTrafficData);
  let summaryCards = $derived(
    collapsed
      ? []
      : [
          { label: t("network.throughput"), value: formatRate($networkTelemetryStatus.totalRxBytesPerSec + $networkTelemetryStatus.totalTxBytesPerSec) },
          { label: t("network.hosts"), value: String(new Set($networkConnections.map((conn) => conn.remote_addr)).size) },
          { label: t("network.mapReady"), value: String(processCount) },
        ],
  );

  $effect(() => {
    if (!proMode && activeTab !== "map") {
      activeTab = "map";
    }
  });

  // --- Canvas-based connection map ---
  let canvas: HTMLCanvasElement | undefined = $state();

  // Debounce canvas redraws to avoid thrashing on rapid store updates
  let drawRafId = 0;
  $effect(() => {
    if (!canvas || collapsed || processNodes.length === 0 || activeTab !== "map") return;
    cancelAnimationFrame(drawRafId);
    drawRafId = requestAnimationFrame(() => {
      if (canvas && !collapsed && activeTab === "map") {
        drawMap(canvas, processNodes);
      }
    });
  });

  // Cache CSS variables — only refresh when theme changes
  let cachedCssVars: { fg: string; fgDim: string; accent: string; green: string; border: string } | null = null;
  $effect(() => {
    // Re-read CSS vars when theme changes
    void $theme;
    cachedCssVars = null;
  });
  function getCssVars() {
    if (cachedCssVars) return cachedCssVars;
    const getVar = (name: string) =>
      getComputedStyle(document.documentElement).getPropertyValue(name).trim();
    cachedCssVars = {
      fg: getVar("--fg") || "#ededef",
      fgDim: getVar("--fg-dim") || "#71717a",
      accent: getVar("--accent") || "#3b82f6",
      green: getVar("--green") || "#22c55e",
      border: getVar("--border") || "#27272a",
    };
    return cachedCssVars;
  }

  function drawMap(cvs: HTMLCanvasElement, nodes: ProcessNode[]) {
    const ctx = cvs.getContext("2d");
    if (!ctx) return;

    const dpr = window.devicePixelRatio || 1;
    const w = cvs.clientWidth;
    const h = cvs.clientHeight;
    cvs.width = w * dpr;
    cvs.height = h * dpr;
    ctx.scale(dpr, dpr);
    ctx.clearRect(0, 0, w, h);

    const { fg, fgDim, accent, green, border } = getCssVars();

    const leftMargin = NETWORK_CANVAS_LEFT_MARGIN;
    const rightMargin = w - NETWORK_CANVAS_RIGHT_INSET;
    const nodeSpacing = Math.min(40, (h - 20) / Math.max(nodes.length, 1));

    ctx.font = `600 11px -apple-system, "SF Pro Text", sans-serif`;
    ctx.textBaseline = "middle";

    const allDomains = new Set<string>();
    for (const node of nodes) {
      for (const d of node.domains) {
        allDomains.add(d.hostname);
      }
    }
    const domainList = [...allDomains];
    // (#144) O(1) hostname -> row index instead of indexOf per edge, and
    // the border rgb() parsed once per draw instead of per edge.
    const domainIndex = new Map(domainList.map((h, i) => [h, i] as const));
    const borderParts = border.match(/rgb\((\d+),\s*(\d+),\s*(\d+)\)/);
    const domainSpacing = Math.min(24, (h - 20) / Math.max(domainList.length, 1));

    for (let i = 0; i < nodes.length; i++) {
      const y = 14 + i * nodeSpacing;
      const node = nodes[i];

      ctx.fillStyle = fg;
      ctx.textAlign = "right";
      ctx.fillText(
        node.name.length > 14 ? node.name.slice(0, 13) + "\u2026" : node.name,
        leftMargin - 8,
        y,
      );

      ctx.beginPath();
      ctx.arc(leftMargin, y, 4, 0, Math.PI * 2);
      ctx.fillStyle = accent;
      ctx.fill();

      for (const domain of node.domains) {
        const domIdx = domainIndex.get(domain.hostname) ?? -1;
        const dy = 14 + domIdx * domainSpacing;

        ctx.beginPath();
        ctx.moveTo(leftMargin + 4, y);
        const cx1 = leftMargin + (rightMargin - leftMargin) * 0.35;
        const cx2 = leftMargin + (rightMargin - leftMargin) * 0.65;
        ctx.bezierCurveTo(cx1, y, cx2, dy, rightMargin - 4, dy);
        // Compute solid stroke color based on count (avoid transparency)
        const factor = 0.4 + Math.min(domain.count * 0.1, 0.5);
        if (borderParts) {
          const r = Math.round(parseInt(borderParts[1]) * factor);
          const g = Math.round(parseInt(borderParts[2]) * factor);
          const b = Math.round(parseInt(borderParts[3]) * factor);
          ctx.strokeStyle = `rgb(${r}, ${g}, ${b})`;
        } else {
          ctx.strokeStyle = border;
        }
        ctx.lineWidth = Math.min(domain.count, 3);
        ctx.stroke();
      }
    }

    ctx.font = `400 10px "SF Mono", "Menlo", monospace`;
    for (let i = 0; i < domainList.length; i++) {
      const y = 14 + i * domainSpacing;
      const hostname = domainList[i];

      ctx.beginPath();
      ctx.arc(rightMargin, y, 3, 0, Math.PI * 2);
      ctx.fillStyle = green;
      ctx.fill();

      ctx.fillStyle = fgDim;
      ctx.textAlign = "left";
      const label = hostname.length > 20 ? hostname.slice(0, 19) + "\u2026" : hostname;
      ctx.fillText(label, rightMargin + 8, y);
    }
  }

  // --- Traffic area chart using lightweight-charts ---
  let trafficChartEl: HTMLDivElement | undefined = $state();
  type TrafficPoint = { time: Time; value: number };
  type TrafficSeriesApi = {
    setData: (data: TrafficPoint[]) => void;
    update: (point: TrafficPoint) => void;
  };
  type TrafficChartApi = {
    addSeries: (seriesType: unknown, options: Record<string, unknown>) => TrafficSeriesApi;
    timeScale: () => { fitContent: () => void };
    applyOptions: (options: { width: number }) => void;
    remove: () => void;
  };

  let chartInstance: TrafficChartApi | undefined = $state(undefined);
  let rxSeriesInstance: TrafficSeriesApi | undefined = $state(undefined);
  let txSeriesInstance: TrafficSeriesApi | undefined = $state(undefined);
  // Non-reactive sync cursors (same pattern as TvChart): the traffic
  // $effect below writes these on every tick, so keeping them in $state
  // would make the effect re-trigger itself. Plain locals avoid that.
  let lastTrafficPointTime: number | null = null;
  let lastTrafficLen = 0;

  function mountTrafficChart(node: HTMLDivElement) {
    trafficChartEl = node;
    if (node.clientWidth >= 10 && node.clientHeight >= 10) {
      initTrafficChart(node);
    } else {
      let initObserver: ResizeObserver | null = new ResizeObserver((entries) => {
        const rect = entries[0]?.contentRect;
        if (rect && rect.width >= 10 && rect.height >= 10) {
          initObserver?.disconnect();
          initObserver = null;
          initTrafficChart(node);
        }
      });
      initObserver.observe(node);
      return {
        destroy() {
          initObserver?.disconnect();
          initObserver = null;
          trafficChartEl = undefined;
          destroyChart();
        }
      };
    }
    return {
      destroy() {
        trafficChartEl = undefined;
        destroyChart();
      }
    };
  }

  function destroyChart() {
    if (chartInstance) {
      try { chartInstance.remove(); } catch {}
    }
    chartInstance = undefined;
    rxSeriesInstance = undefined;
    txSeriesInstance = undefined;
    lastTrafficPointTime = null;
    lastTrafficLen = 0;
  }

  function toTrafficPoint(snapshot: MetricsSnapshot, direction: "rx" | "tx"): TrafficPoint {
    return {
      time: snapshot.time as Time,
      value: (direction === "rx" ? snapshot.netRx : snapshot.netTx) / BYTES_PER_KB,
    };
  }

  // Snapshots carry wall-clock seconds, so a clock correction can leave
  // newer entries with older times. The chart needs ascending times: keep
  // only the latest non-decreasing run.
  function latestAscendingRun(history: MetricsSnapshot[]): MetricsSnapshot[] {
    let start = history.length - 1;
    while (start > 0 && history[start - 1].time <= history[start].time) start--;
    return start > 0 ? history.slice(start) : history;
  }

  function resetTrafficSeries(history: MetricsSnapshot[]) {
    if (!rxSeriesInstance || !txSeriesInstance) return;
    const rxData = history.map((entry) => toTrafficPoint(entry, "rx"));
    const txData = history.map((entry) => toTrafficPoint(entry, "tx"));
    rxSeriesInstance.setData(rxData);
    txSeriesInstance.setData(txData);
    lastTrafficLen = history.length;
    lastTrafficPointTime = history.length > 0 ? history[history.length - 1].time : null;
  }

  async function initTrafficChart(container: HTMLDivElement) {
    try {
      const lc = await import("lightweight-charts");
      if (chartInstance || !container.isConnected) return;

      const getVar = (name: string) =>
        getComputedStyle(document.documentElement).getPropertyValue(name).trim();

      const chart = lc.createChart(container, {
        autoSize: true,
        layout: {
          background: { color: "transparent" } as any,
          textColor: getVar("--fg-dim") || "#71717a",
          fontSize: 10,
        },
        grid: {
          vertLines: { color: getVar("--border") || "#27272a" },
          horzLines: { color: getVar("--border") || "#27272a" },
        },
        timeScale: {
          timeVisible: true,
          secondsVisible: false,
        },
        rightPriceScale: {
          borderColor: getVar("--border") || "#27272a",
        },
      });

      const rxColor = getVar("--chart-net-rx") || "#22c55e";
      const rxSeries = chart.addSeries(lc.AreaSeries, {
        lineColor: rxColor,
        topColor: withAlpha(rxColor, 0x40 / 255),
        bottomColor: withAlpha(rxColor, 0x05 / 255),
        lineWidth: 2,
        title: t("systemMetrics.rx"),
      });

      const txColor = getVar("--chart-net-tx") || "#f97316";
      const txSeries = chart.addSeries(lc.AreaSeries, {
        lineColor: txColor,
        topColor: withAlpha(txColor, 0x40 / 255),
        bottomColor: withAlpha(txColor, 0x05 / 255),
        lineWidth: 2,
        title: t("systemMetrics.tx"),
      });

      rxSeriesInstance = rxSeries;
      txSeriesInstance = txSeries;
      chartInstance = chart as TrafficChartApi;
      chartLoadFailed = false;

      untrack(() => resetTrafficSeries(latestAscendingRun($metricsHistory)));
      chart.timeScale().fitContent();
    } catch (err) {
      console.warn("[NetworkMap] Chart init failed:", err);
      chartLoadFailed = true;
    }
  }

  // Cleanup chart on collapse — only track `collapsed`, read chartInstance without tracking
  $effect(() => {
    if (collapsed) {
      untrack(() => {
        if (chartInstance) {
          destroyChart();
          chartLoadFailed = false;
        }
      });
    }
  });

  // Recreate chart when theme changes — ONLY track $theme
  let themeReinitRafId: number | null = null;
  $effect(() => {
    const _ = $theme;
    untrack(() => {
      if (!trafficChartEl || collapsed || activeTab !== "traffic") return;
      if (chartInstance) {
        destroyChart();
        chartLoadFailed = false;
        if (themeReinitRafId !== null) cancelAnimationFrame(themeReinitRafId);
        themeReinitRafId = requestAnimationFrame(() => {
          themeReinitRafId = null;
          if (trafficChartEl && !collapsed && activeTab === "traffic") {
            initTrafficChart(trafficChartEl);
          }
        });
      }
    });
    return () => {
      if (themeReinitRafId !== null) {
        cancelAnimationFrame(themeReinitRafId);
        themeReinitRafId = null;
      }
    };
  });

  // Push traffic updates in real time
  $effect(() => {
    const history = latestAscendingRun($metricsHistory);
    const chart = untrack(() => chartInstance);
    const rxSeries = untrack(() => rxSeriesInstance);
    const txSeries = untrack(() => txSeriesInstance);
    if (!rxSeries || !txSeries || !chart) return;
    if (collapsed || activeTab !== "traffic") return;
    if (history.length === 0) {
      resetTrafficSeries(history);
      return;
    }

    const last = history[history.length - 1];

    if (lastTrafficPointTime === null) {
      resetTrafficSeries(history);
      return;
    }
    const prevTime = lastTrafficPointTime;

    // Genuine buffer-reset detection (same heuristic as TvChart): history
    // is a rolling buffer capped at 300, so once full every tick splices
    // the oldest point out; index-based continuity then reports a reset
    // on EVERY tick forever, forcing setData(300) + fitContent() and
    // destroying the user's zoom/pan. A real reset shrinks the buffer by
    // more than one splice, or its oldest point is newer than everything
    // synced so far. A wall clock stepping backwards also needs a reload:
    // update() throws for points older than the last one in the series.
    const bufferReset =
      history.length < lastTrafficLen - 1 ||
      history[0].time > prevTime ||
      last.time < prevTime;

    if (bufferReset) {
      resetTrafficSeries(history);
      return;
    }

    if (last.time === prevTime) {
      rxSeries.update(toTrafficPoint(last, "rx"));
      txSeries.update(toTrafficPoint(last, "tx"));
      return;
    }

    // Incremental sync only: push points newer than the last synced one.
    // In steady state (including at the 300-point cap) that is just the
    // newest snapshot. No setData, no fitContent on periodic updates.
    for (const point of history) {
      if (point.time <= prevTime) continue;
      rxSeries.update(toTrafficPoint(point, "rx"));
      txSeries.update(toTrafficPoint(point, "tx"));
    }
    lastTrafficPointTime = last.time;
    lastTrafficLen = history.length;
  });

  // --- Connections table sort ---
  let tableSortKey = $state<"process" | "addr" | "port" | "proto" | "state" | "direction" | "bytes">("process");
  let tableSortAsc = $state(true);

  let sortedConnections = $derived.by(() => {
    if (collapsed || activeTab !== "table") return [];
    const conns = [...$networkConnections];
    conns.sort((a, b) => {
      let va: string | number = "", vb: string | number = "";
      switch (tableSortKey) {
        case "process": va = a.process_name; vb = b.process_name; break;
        case "addr": va = a.remote_addr; vb = b.remote_addr; break;
        case "port": va = a.remote_port; vb = b.remote_port; break;
        case "proto": va = a.protocol; vb = b.protocol; break;
        case "state": va = a.state; vb = b.state; break;
        case "direction": va = a.direction; vb = b.direction; break;
        case "bytes": va = totalConnBytes(a); vb = totalConnBytes(b); break;
      }
      if (typeof va === "string" && typeof vb === "string") {
        // Numeric collator: 10.0.0.2 sorts before 10.0.0.10 (#166).
        return tableSortAsc ? compareStringsNumeric(va, vb) : compareStringsNumeric(vb, va);
      }
      return tableSortAsc ? Number(va) - Number(vb) : Number(vb) - Number(va);
    });
    return conns;
  });

  let visibleConnections = $derived.by(() => {
    const query = filter.trim().toLowerCase();
    const scoped = !query
      ? sortedConnections
      : sortedConnections.filter((conn) =>
          conn.process_name.toLowerCase().includes(query)
          || conn.remote_addr.toLowerCase().includes(query)
          || String(conn.remote_port).includes(query),
        );
    return scoped.slice(0, 100);
  });

  function setTableSort(key: typeof tableSortKey) {
    if (tableSortKey === key) tableSortAsc = !tableSortAsc;
    else { tableSortKey = key; tableSortAsc = true; }
  }

  function sortArrow(key: typeof tableSortKey): string {
    if (tableSortKey !== key) return "";
    return tableSortAsc ? " \u25B2" : " \u25BC";
  }

  function clampPanelHeight(value: number): number {
    return Math.max(180, Math.min(value, 720));
  }

  function setPanelSize(delta: number) {
    panelHeight = clampPanelHeight(panelHeight + delta);
  }

  // If the panel unmounts mid-drag, the window-level mousemove/mouseup
  // listeners registered by startResize/startSideResize must not leak.
  onDestroy(() => {
    stopResize();
    stopSideResize();
  });

  function startResize(event: MouseEvent) {
    event.preventDefault();
    dragMode = "content";
    dragStartY = event.clientY;
    dragStartHeight = panelHeight;
    window.addEventListener("mousemove", onResizeMove);
    window.addEventListener("mouseup", stopResize);
  }

  function startSideResize(event: MouseEvent) {
    event.preventDefault();
    sideDragMode = "sidebar";
    dragStartX = event.clientX;
    dragStartWidth = sidePanelWidth;
    window.addEventListener("mousemove", onSideResizeMove);
    window.addEventListener("mouseup", stopSideResize);
  }

  function onSideResizeMove(event: MouseEvent) {
    if (!sideDragMode) return;
    sidePanelWidth = Math.max(260, Math.min(dragStartWidth - (event.clientX - dragStartX), 900));
  }

  function stopSideResize() {
    sideDragMode = null;
    window.removeEventListener("mousemove", onSideResizeMove);
    window.removeEventListener("mouseup", stopSideResize);
  }

  function onSideResizeKeydown(event: KeyboardEvent) {
    const step = event.shiftKey ? 32 : 16;
    if (event.key === "ArrowLeft") {
      event.preventDefault();
      sidePanelWidth = Math.min(sidePanelWidth + step, 900);
    } else if (event.key === "ArrowRight") {
      event.preventDefault();
      sidePanelWidth = Math.max(sidePanelWidth - step, 260);
    }
  }

  function onResizeMove(event: MouseEvent) {
    if (!dragMode) return;
    panelHeight = clampPanelHeight(dragStartHeight + (event.clientY - dragStartY));
  }

  function stopResize() {
    dragMode = null;
    window.removeEventListener("mousemove", onResizeMove);
    window.removeEventListener("mouseup", stopResize);
  }

  function onResizeKeydown(event: KeyboardEvent) {
    const step = event.shiftKey ? 40 : 20;
    if (event.key === "ArrowUp") {
      event.preventDefault();
      panelHeight = clampPanelHeight(panelHeight - step);
    } else if (event.key === "ArrowDown") {
      event.preventDefault();
      panelHeight = clampPanelHeight(panelHeight + step);
    }
  }

  function summarizeConnections(connections: NetworkConnection[]): Array<Record<string, unknown>> {
    const counts = new Map<string, { process: string; destination: string; count: number }>();
    for (const conn of connections) {
      const key = `${conn.process_name}:${conn.remote_addr}:${conn.remote_port}`;
      const current = counts.get(key);
      if (current) current.count += 1;
      else counts.set(key, {
        process: conn.process_name,
        destination: `${conn.remote_addr}:${conn.remote_port}`,
        count: 1,
      });
    }
    return [...counts.values()].sort((a, b) => Number(b.count) - Number(a.count)).slice(0, 12);
  }

  function buildNetworkContext(question: string): string {
    const recentTraffic = $metricsHistory.slice(-20);
    return JSON.stringify({
      system_instruction: "You are an AI translator for non-technical users. Analyze the provided network processes and explain them using very simple layman terms, like 'apples and oranges' (peras y manzanas). For example, if a process is downloading heavily, explain it simply. Answer in Spanish as requested by system rules.",
      prompt: question,
      active_tab: activeTab,
      summary: {
        total_connections: totalConnections,
        visible_processes: processCount,
        panel_height: panelHeight,
        capture_backend: $networkTelemetryStatus.captureBackend,
        using_fallback: $networkTelemetryStatus.usingFallback,
      },
      connections: summarizeConnections($networkConnections),
      heavy_downloaders: heavyDownloaders.map(d => ({ process: d.name, bytes_recv: d.bytesRecv })),
      traffic: recentTraffic.map((entry) => ({
        time: entry.time,
        rx_kb_per_sec: Number((entry.netRx / BYTES_PER_KB).toFixed(2)),
        tx_kb_per_sec: Number((entry.netTx / BYTES_PER_KB).toFixed(2)),
      })),
    });
  }

  function totalConnBytes(conn: NetworkConnection): number {
    return conn.bytes_sent + conn.bytes_recv;
  }

  function exportMapSnapshot() {
    if (!canvas) return;
    const link = document.createElement("a");
    link.href = canvas.toDataURL("image/png");
    link.download = `omnimon-network-map-${Date.now()}.png`;
    link.click();
  }

  function askAiAboutHost(host: string) {
    const proc = selectedConnections[0]?.process_name || t("networkConnections.unknownProcess");
    const port = selectedConnections[0]?.remote_port || 0;
    const ip = selectedConnections[0]?.remote_addr || host;
    const question = `El proceso ${proc} tiene una conexión a ${ip}:${port} (${host}). ¿Qué es este servicio? ¿Es seguro? ¿Debería estar ahí?`;
    if (aiChatRef) aiChatRef.ask(question);
  }

  function setActiveTab(tab: "map" | "table" | "traffic") {
    activeTab = tab;
    if (tab === "traffic") chartLoadFailed = false;
  }

  // WAI-ARIA Tabs keyboard pattern (#365): with roving tabindex the
  // inactive tabs are unreachable by Tab alone, so arrows/Home/End must
  // move focus AND activate the target tab.
  function onTabBarKeydown(event: KeyboardEvent) {
    const tabs: ("map" | "table" | "traffic")[] = proMode ? ["map", "table", "traffic"] : ["map"];
    const current = tabs.indexOf(activeTab);
    let nextIndex: number;
    switch (event.key) {
      case "ArrowRight":
        nextIndex = (current + 1) % tabs.length;
        break;
      case "ArrowLeft":
        nextIndex = (current - 1 + tabs.length) % tabs.length;
        break;
      case "Home":
        nextIndex = 0;
        break;
      case "End":
        nextIndex = tabs.length - 1;
        break;
      default:
        return;
    }
    event.preventDefault();
    const next = tabs[nextIndex];
    setActiveTab(next);
    document.getElementById(`network-tab-${next}`)?.focus();
  }

  function sortHeaderLabel(key: typeof tableSortKey): string {
    const direction = tableSortKey === key ? (tableSortAsc ? "ascending" : "descending") : "sortable";
    return `${key} ${direction}`;
  }

  function mapCanvasDescription(): string {
    if (processNodes.length === 0) return t("network.waiting");
    const topNode = processNodes[0];
    return `${t("network.summary", { connections: String(totalConnections), processes: String(processCount) })}. ${topNode.name}: ${topNode.totalConns}.`;
  }

</script>

<div class="netmap-section">
    {#if hasAnyNetworkData}
      <div id="network-map-panel" class="netmap-body">
        <div class="summary-strip" transition:fade={{ duration: 180 }}>
          {#each summaryCards as card (card.label)}
            <div class="summary-card">
              <span class="summary-label">{card.label}</span>
              <strong class="summary-value">{card.value}</strong>
            </div>
          {/each}
        </div>

        <!-- Tab bar -->
        <div class="tab-bar" role="tablist" tabindex="-1" onkeydown={onTabBarKeydown}>
          <button
            class="tab-btn"
            class:active={activeTab === "map"}
            onclick={() => setActiveTab("map")}
            role="tab"
            aria-selected={activeTab === "map"}
            id="network-tab-map"
            aria-controls="network-panel-map"
            tabindex={activeTab === "map" ? 0 : -1}
          >{t("network.map")}</button>
          {#if proMode}
            <button
              class="tab-btn"
              class:active={activeTab === "table"}
              onclick={() => setActiveTab("table")}
              role="tab"
              aria-selected={activeTab === "table"}
              id="network-tab-table"
              aria-controls="network-panel-table"
              tabindex={activeTab === "table" ? 0 : -1}
            >{t("network.connections")}</button>
            <button
              class="tab-btn"
              class:active={activeTab === "traffic"}
              onclick={() => setActiveTab("traffic")}
              role="tab"
              aria-selected={activeTab === "traffic"}
              id="network-tab-traffic"
              aria-controls="network-panel-traffic"
              tabindex={activeTab === "traffic" ? 0 : -1}
            >{t("network.traffic")}</button>
          {/if}
        </div>

        {#if !proMode}
          <div class="basic-banner">{t("network.basicSummary")}</div>
        {/if}

        <div class="tab-grid" style={`grid-template-columns:${proMode ? `minmax(200px,1fr) 6px minmax(260px, ${sidePanelWidth}px)` : "minmax(0,1fr)"}`}>
          <div class="tab-main">
            <!-- Map Tab -->
            {#if activeTab === "map"}
              <div class="tab-content map-content" id="network-panel-map" role="tabpanel" aria-labelledby="network-tab-map">
                {#if totalConnections === 0}
                  <div class="empty-state">{t("network.waiting")}</div>
                {:else}
                  <canvas
                    bind:this={canvas}
                    class="netmap-canvas"
                    aria-label={mapCanvasDescription()}
                  ></canvas>
                  <p class="sr-only">{mapCanvasDescription()}</p>
                  <div class="netmap-list">
                    {#each processNodes as node (node.name)}
                      <div class="netmap-proc">
                        <span class="proc-name">{node.name}</span>
                        <span class="proc-count">{node.totalConns}</span>
                        <div class="domain-chips">
                          {#each node.domains.slice(0, 5) as domain}
                            <span class="domain-chip clickable-chip" onclick={() => selectedNodeId = domain.hostname} onkeydown={(e: KeyboardEvent) => { if (e.key === 'Enter' || e.key === ' ') { e.preventDefault(); selectedNodeId = domain.hostname; } }} role="button" tabindex="0" title="{domain.hostname}:{domain.port} ({domain.protocol})">
                              {domain.hostname}:{domain.port}
                            </span>
                          {/each}
                          {#if node.domains.length > 5}
                            <span class="domain-more">+{node.domains.length - 5}</span>
                          {/if}
                        </div>
                      </div>
                    {/each}
                  </div>
                {/if}
              </div>
            {/if}

            <!-- Connections Table Tab -->
            {#if activeTab === "table"}
              <div class="tab-content table-content" id="network-panel-table" role="tabpanel" aria-labelledby="network-tab-table">
                <div class="network-help">{t("network.connectionsHelp")}</div>
                {#if totalConnections === 0}
                  <div class="empty-state">{t("network.waiting")}</div>
                {:else}
                  <table class="conn-table" aria-label={t("network.connections")}>
                  <thead>
                    <tr>
                      <th class="sortable" scope="col"><button type="button" class="sort-button" onclick={() => setTableSort("process")} aria-label={sortHeaderLabel("process")}>{t("network.process")}<span aria-hidden="true">{sortArrow("process")}</span></button></th>
                      <th class="sortable" scope="col"><button type="button" class="sort-button" onclick={() => setTableSort("addr")} aria-label={sortHeaderLabel("addr")}>{t("network.destination")}<span aria-hidden="true">{sortArrow("addr")}</span></button></th>
                      <th class="sortable" scope="col"><button type="button" class="sort-button sort-button-num" onclick={() => setTableSort("port")} aria-label={sortHeaderLabel("port")}>{t("network.port")}<span aria-hidden="true">{sortArrow("port")}</span></button></th>
                      <th class="sortable" scope="col"><button type="button" class="sort-button" onclick={() => setTableSort("direction")} aria-label={sortHeaderLabel("direction")}>{t("network.direction")}<span aria-hidden="true">{sortArrow("direction")}</span></button></th>
                      <th class="sortable" scope="col"><button type="button" class="sort-button" onclick={() => setTableSort("proto")} aria-label={sortHeaderLabel("proto")}>{t("network.protocol")}<span aria-hidden="true">{sortArrow("proto")}</span></button></th>
                      <th class="sortable" scope="col"><button type="button" class="sort-button sort-button-num" onclick={() => setTableSort("bytes")} aria-label={sortHeaderLabel("bytes")}>{t("network.bytes")}<span aria-hidden="true">{sortArrow("bytes")}</span></button></th>
                      <th class="sortable" scope="col"><button type="button" class="sort-button" onclick={() => setTableSort("state")} aria-label={sortHeaderLabel("state")}>{t("network.state")}<span aria-hidden="true">{sortArrow("state")}</span></button></th>
                    </tr>
                  </thead>
                  <tbody>
                    {#each visibleConnections as conn (conn.pid + conn.remote_addr + conn.remote_port + conn.direction)}
                      <tr
                        class="clickable-row"
                        tabindex="0"
                        onclick={() => selectedNodeId = conn.remote_addr}
                        onkeydown={(event: KeyboardEvent) => {
                          if (event.key === "Enter" || event.key === " ") {
                            event.preventDefault();
                            selectedNodeId = conn.remote_addr;
                          }
                        }}
                      >
                        <td class="col-process">{conn.process_name}</td>
                        <td class="col-addr mono">{conn.remote_addr}</td>
                        <td class="col-port mono">{conn.remote_port}</td>
                        <td class="col-direction mono">{formatDirectionLabel(conn.direction)}</td>
                        <td class="col-proto mono">{conn.protocol.toUpperCase()}</td>
                        <td class="col-bytes mono">{formatBytes(totalConnBytes(conn))}</td>
                        <td class="col-state mono">{formatConnectionState(conn.state)}</td>
                      </tr>
                    {/each}
                  </tbody>
                </table>
                {#if visibleConnections.length < sortedConnections.length}
                  <div class="table-overflow">{t("network.showingCount", { visible: String(visibleConnections.length), total: String(sortedConnections.length) })}</div>
                {/if}
                {/if}
              </div>
            {/if}

            <!-- Traffic Chart Tab -->
            {#if activeTab === "traffic"}
              <div class="tab-content traffic-content" id="network-panel-traffic" role="tabpanel" aria-labelledby="network-tab-traffic">
                  <div class="traffic-topline">
                    <div class="traffic-stat rx-stat">
                      <span class="stat-label"><span class="stat-arrow rx-arrow">&#9660;</span> {t("network.download")}</span>
                      <strong>{formatRate($networkTelemetryStatus.totalRxBytesPerSec)}</strong>
                      <span class="stat-peak">{t("network.peak")}: {formatRate(peakRx)}</span>
                    </div>
                    <div class="traffic-stat tx-stat">
                      <span class="stat-label"><span class="stat-arrow tx-arrow">&#9650;</span> {t("network.upload")}</span>
                      <strong>{formatRate($networkTelemetryStatus.totalTxBytesPerSec)}</strong>
                      <span class="stat-peak">{t("network.peak")}: {formatRate(peakTx)}</span>
                    </div>
                    <div class="traffic-stat">
                      <span class="stat-label">{t("network.connections")}</span>
                      <strong>{totalConnections}</strong>
                      <span class="stat-peak">{t("network.processes")}: {processCount}</span>
                    </div>
                  </div>
                  <div class="traffic-chart-area">
                    {#if chartLoadFailed}
                      <div class="traffic-fallback">{t("network.chartUnavailable")}</div>
                    {:else if !hasTrafficData}
                      <div class="traffic-fallback">{t("network.waiting")}</div>
                    {/if}
                    <div class="traffic-chart" use:mountTrafficChart role="img" aria-label={t("network.trafficHelp")}></div>
                  </div>
                </div>
            {/if}
          </div>

          {#if selectedNodeId}
            <div class="connection-detail-overlay">
              <ConnectionDetail
                nodeId={selectedNodeId}
                connections={selectedConnections}
                onClose={() => selectedNodeId = null}
                onAskAi={askAiAboutHost}
              />
            </div>
          {/if}
          {#if proMode}
            <div
              class="side-resize-divider"
              class:active={sideDragMode === "sidebar"}
              role="separator"
              aria-orientation="vertical"
              aria-valuemin="260"
              aria-valuemax="900"
              aria-valuenow={Math.round(sidePanelWidth)}
              aria-label={t("common.expand")}
              tabindex="0"
              onmousedown={startSideResize}
              onkeydown={onSideResizeKeydown}
            ></div>
          {/if}

          {#if proMode}
            <div class="tab-side">
              <div class="side-chips">
                <div class="capture-chip">{t("network.captureBackend", { backend: formatCaptureBackendLabel($networkTelemetryStatus.captureBackend) })}</div>
                <div class="capture-chip">RX {$networkTelemetryStatus.totalRxBytesPerSec > 0 ? formatRate($networkTelemetryStatus.totalRxBytesPerSec) : "0 B/s"}</div>
                <div class="capture-chip">TX {$networkTelemetryStatus.totalTxBytesPerSec > 0 ? formatRate($networkTelemetryStatus.totalTxBytesPerSec) : "0 B/s"}</div>
                {#if captureNeedsPrivilegeHint($networkTelemetryStatus.nativeBackend, $networkTelemetryStatus.privilegedPathAvailable, $networkTelemetryStatus.dpiActive)}
                  <div class="capture-chip warning" role="status">{t("network.captureNeedsBpf")}</div>
                {/if}
                {#if captureBackendUnavailableHint($networkTelemetryStatus.nativeBackend, $networkTelemetryStatus.dpiActive)}
                  <div class="capture-chip warning" role="status">{t("network.captureBackendUnavailable")}</div>
                {/if}
                {#if captureUnsupportedHint($networkTelemetryStatus.nativeBackend)}
                  <div class="capture-chip warning" role="status">{t("network.captureUnsupported")}</div>
                {/if}
              </div>

              <div class="side-responsive-content">
                <div class="side-info-block">
                  <div class="network-alerts">
                    <label class="network-alerts-toggle">
                      <input type="checkbox" bind:checked={networkAlertsEnabled} />
                      {t("network.enableAlerts")}
                    </label>
                    {#if networkAlertsEnabled && heavyDownloaders.length > 0}
                      <div class="network-warning heavy-download-warning">
                        <AlertTriangle size={14} style="display:inline; vertical-align:text-bottom; margin-right:4px;" /> {t("network.heavyDownloaders", { count: heavyDownloaders.length, name: heavyDownloaders[0].name })}
                      </div>
                    {/if}
                  </div>

                  <div class="network-help">{t("network.mapDeepInfo")}</div>
                  {#if $networkTelemetryStatus.usingFallback}
                    <div class="network-warning">{t("network.fallbackNotice")}</div>
                  {/if}
                </div>

                <div class="side-alerts-block">
                  <NetworkAlertConfig />
                </div>
              </div>

              <ContextAiChat
                bind:this={aiChatRef}
                title={t("network.aiTitle")}
                placeholder={t("network.aiPlaceholder")}
                emptyState={t("network.aiEmpty")}
                helpTooltip={t("network.aiHelp")}
                sendLabel={t("common.askAi")}
                inputAriaLabel={t("network.aiTitle")}
                maxHeight={Math.max(panelHeight - 120, 180)}
                buildContext={buildNetworkContext}
              />
            </div>
          {/if}
        </div>

        <div
          class="netmap-resize-divider"
          class:active={dragMode === "content"}
          role="separator"
          aria-orientation="horizontal"
          aria-valuemin="180"
          aria-valuemax="720"
          aria-valuenow={Math.round(panelHeight)}
          aria-label={t("common.expand")}
          tabindex="0"
          onmousedown={startResize}
          onkeydown={onResizeKeydown}
        ></div>
      </div>
    {:else}
      <div class="empty-state" role="status">{t("network.waiting")}</div>
    {/if}
</div>



  <style>
.netmap-section {
    flex: 1;
    min-height: 0;
    display: flex;
    flex-direction: column;
    border-top: 1px solid var(--border);
    background: var(--bg-alt);
  }

  .netmap-body {
    display: flex;
    flex-direction: column;
    flex: 1;
    min-height: 0;
    overflow: hidden;
  }

  .summary-strip {
    display: grid;
    grid-template-columns: repeat(auto-fit, minmax(140px, 1fr));
    gap: 10px;
    padding: 12px 10px 0;
  }

  .summary-card {
    padding: 10px 12px;
    border: 1px solid var(--border);
    border-radius: 14px;
    background: var(--bg-surface, var(--bg-alt));
    display: flex;
    flex-direction: column;
    gap: 4px;
  }

  .summary-label {
    color: var(--fg-dim);
    text-transform: uppercase;
    letter-spacing: 0.5px;
    font-size: calc(var(--base-font-size, 12px) * 0.68);
    font-weight: 700;
  }

  .summary-value {
    font-family: "SF Mono", "Menlo", "Consolas", monospace;
    font-size: calc(var(--base-font-size, 12px) * 0.95);
  }

  .basic-banner {
    margin: 10px;
    padding: 10px 12px;
    border: 1px solid var(--border);
    border-radius: 12px;
    background: color-mix(in srgb, var(--bg) 92%, white 3%);
    color: var(--fg-dim);
    line-height: 1.45;
    font-size: calc(var(--base-font-size, 12px) * 0.78);
  }

  .tab-grid {
    display: grid;
    min-height: 0;
    flex: 1;
    position: relative;
  }

  .tab-main,
  .tab-side {
    min-height: 0;
    overflow-y: auto;
    display: flex;
    flex-direction: column;
  }

  .tab-side {
    border-left: 1px solid var(--border);
    padding: 8px;
    display: flex;
    flex-direction: column;
    gap: 8px;
    background: var(--bg-alt);
    animation: side-enter 180ms ease-out;
    container-type: inline-size;
  }

  .side-chips {
    display: flex;
    flex-wrap: wrap;
    gap: 4px 12px;
  }

  .capture-chip {
    font-size: calc(var(--base-font-size, 12px) * 0.75);
    color: var(--fg-dim);
    font-family: "SF Mono", "Menlo", "Consolas", monospace;
  }
  .capture-chip.warning {
    color: var(--danger, #f87171);
  }

  .side-responsive-content {
    display: grid;
    grid-template-columns: 1fr;
    gap: 8px;
  }

  /* When sidebar is wide enough (>460px via container query), show 2 columns */
  @container (min-width: 460px) {
    .side-responsive-content {
      grid-template-columns: 1fr 1fr;
    }
  }

  .side-info-block {
    display: flex;
    flex-direction: column;
    gap: 8px;
  }

  .side-alerts-block {
    min-width: 0;
  }

  .network-warning,
  .traffic-fallback {
    padding: 8px 10px;
    border: 1px solid var(--border);
    border-radius: 6px;
    font-size: calc(var(--base-font-size, 12px) * 0.75);
    color: var(--yellow);
    background: color-mix(in srgb, var(--yellow) 25%, var(--bg));
  }

  .network-alerts-toggle {
    display: flex;
    align-items: center;
    gap: 8px;
    font-size: 11px;
    color: var(--fg-dim);
  }

  .heavy-download-warning {
    margin-top: 6px;
  }

  .side-resize-divider {
    width: 6px;
    padding: 0;
    border: none;
    cursor: ew-resize;
    background: var(--border);
    transition: background 0.15s ease;
  }

  .side-resize-divider:hover,
  .side-resize-divider.active {
    background: var(--accent);
  }

  .network-help,
  .empty-state {
    padding: 8px 10px;
    font-size: calc(var(--base-font-size, 12px) * 0.75);
    color: var(--fg-dim);
  }

  .netmap-resize-divider {
    height: 4px;
    width: 100%;
    padding: 0;
    border: none;
    background: var(--border);
    cursor: ns-resize;
    transition: background 0.15s ease;
  }

  .netmap-resize-divider:hover,
  .netmap-resize-divider.active {
    background: var(--accent);
  }

  /* Tab bar */
  .tab-bar {
    display: flex;
    border-bottom: 1px solid var(--border);
    padding: 0 10px;
    gap: 0;
  }

  .tab-btn {
    padding: 5px 12px;
    border: none;
    background: transparent;
    color: var(--fg-dim);
    font-size: calc(var(--base-font-size, 12px) * 0.75);
    font-weight: 600;
    text-transform: uppercase;
    letter-spacing: 0.5px;
    cursor: pointer;
    border-bottom: 2px solid transparent;
    transition: color 0.15s, border-color 0.15s;
  }
  .tab-btn:hover { color: var(--fg); }
  .tab-btn.active {
    color: var(--accent);
    border-bottom-color: var(--accent);
  }
  .tab-btn:focus-visible {
    color: var(--fg);
    outline: 2px solid var(--accent);
    outline-offset: -2px;
  }

  .tab-content {
    overflow: auto;
    flex: 1;
    min-height: 0;
  }

  /* Map content */
  .map-content {
    display: flex;
    gap: 0;
    flex: 1;
    min-height: 0;
  }

  .netmap-canvas {
    flex: 1;
    min-width: 0;
    min-height: 180px;
    width: 100%;
  }

  .netmap-list {
    flex: 0 0 260px;
    overflow-y: auto;
    padding: 4px 8px;
    border-left: 1px solid var(--border);
    display: flex;
    flex-direction: column;
    gap: 4px;
  }

  .netmap-proc {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 4px;
    padding: 3px 0;
    font-size: calc(var(--base-font-size, 12px) * 0.833);
    border-radius: 10px;
    transition: background 0.18s ease, transform 0.18s ease;
  }

  .netmap-proc:hover {
    background: var(--bg-hover);
    transform: translateX(2px);
  }

  .proc-name {
    font-weight: 600;
    min-width: 80px;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .proc-count {
    font-family: "SF Mono", "Menlo", "Consolas", monospace;
    font-size: calc(var(--base-font-size, 12px) * 0.75);
    color: var(--fg-dim);
    min-width: 20px;
    text-align: right;
  }

  .domain-chips {
    display: flex;
    gap: 3px;
    flex-wrap: wrap;
    flex: 1;
    min-width: 0;
  }

  .domain-chip {
    display: inline-block;
    padding: 0 5px;
    border-radius: 3px;
    font-size: calc(var(--base-font-size, 12px) * 0.667);
    font-family: "SF Mono", "Menlo", "Consolas", monospace;
    background: var(--accent-dim, #0d2847);
    color: var(--accent);
    max-width: 120px;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
    line-height: 1.6;
  }

  .domain-more {
    font-size: calc(var(--base-font-size, 12px) * 0.667);
    color: var(--fg-dim);
    white-space: nowrap;
  }

  /* Connections Table */
  .table-content {
    height: 100%;
    overflow-y: auto;
  }

  .conn-table {
    width: 100%;
    border-collapse: collapse;
    font-size: calc(var(--base-font-size, 12px) * 0.833);
  }

  .conn-table thead {
    position: sticky;
    top: 0;
    z-index: 1;
  }

  .conn-table th {
    padding: 4px 8px;
    background: var(--bg-alt);
    border-bottom: 1px solid var(--border);
    color: var(--fg-dim);
    font-weight: 600;
    font-size: calc(var(--base-font-size, 12px) * 0.75);
    text-transform: uppercase;
    letter-spacing: 0.3px;
    white-space: nowrap;
    user-select: none;
  }
  .sort-button {
    width: 100%;
    border: none;
    background: transparent;
    color: inherit;
    font: inherit;
    text-transform: inherit;
    letter-spacing: inherit;
    text-align: left;
    padding: 0;
    cursor: pointer;
  }

  .sort-button-num {
    text-align: right;
  }

  .sort-button:hover,
  .sort-button:focus-visible {
    color: var(--fg);
  }

  .conn-table td {
    padding: 3px 8px;
    border-bottom: 1px solid var(--border-subtle, #2a2a3a);
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
  }

  .conn-table tr:hover td { background: var(--bg-hover); }

  .conn-table .mono {
    font-family: "SF Mono", "Menlo", "Consolas", monospace;
    font-size: calc(var(--base-font-size, 12px) * 0.75);
  }

  .col-process { max-width: 120px; font-weight: 600; }
  .col-addr { max-width: 180px; }
  .col-port { width: 60px; text-align: right; }
  .col-direction { width: 88px; text-transform: uppercase; }
  .col-proto { width: 50px; text-align: center; }
  .col-bytes { width: 95px; text-align: right; }
  .col-state { width: 90px; color: var(--fg-dim); }

  .table-overflow {
    padding: 6px 8px;
    text-align: center;
    font-size: calc(var(--base-font-size, 12px) * 0.75);
    color: var(--fg-dim);
    border-top: 1px solid var(--border);
  }

  /* Traffic Chart */
  .traffic-content {
    padding: 8px 10px;
    flex: 1;
    min-height: 0;
    display: flex;
    flex-direction: column;
  }

  .traffic-topline {
    display: grid;
    grid-template-columns: repeat(3, minmax(0, 1fr));
    gap: 8px;
    margin: 0 0 8px;
  }

  .traffic-stat {
    border: 1px solid var(--border);
    border-radius: 6px;
    padding: 8px 10px;
    display: flex;
    flex-direction: column;
    gap: 2px;
    background: var(--bg-alt);
  }

  .traffic-stat .stat-label {
    font-size: calc(var(--base-font-size, 12px) * 0.72);
    color: var(--fg-dim);
    text-transform: uppercase;
    letter-spacing: 0.4px;
    display: flex;
    align-items: center;
    gap: 4px;
  }

  .traffic-stat strong {
    font-family: "SF Mono", "Menlo", "Consolas", monospace;
    font-size: calc(var(--base-font-size, 12px) * 1.05);
  }

  .traffic-stat .stat-peak {
    font-size: calc(var(--base-font-size, 12px) * 0.68);
    color: var(--fg-dim);
  }

  .stat-arrow { font-size: calc(var(--base-font-size, 12px) * 0.65); }
  .rx-arrow { color: var(--chart-net-rx, var(--green)); }
  .tx-arrow { color: var(--chart-net-tx, var(--yellow)); }

  .rx-stat strong { color: var(--chart-net-rx, var(--green)); }
  .tx-stat strong { color: var(--chart-net-tx, var(--yellow)); }

  .traffic-chart-area {
    position: relative;
    flex: 1;
    min-height: 180px;
    border-radius: var(--radius-sm, 4px);
    overflow: hidden;
  }

  .traffic-chart-area .traffic-fallback {
    position: absolute;
    inset: 0;
    display: flex;
    align-items: center;
    justify-content: center;
    z-index: 1;
  }

  .traffic-chart {
    position: absolute;
    inset: 0;
  }

  @keyframes side-enter {
    from {
      opacity: 0;
      transform: translateX(8px);
    }
    to {
      opacity: 1;
      transform: translateX(0);
    }
  }

  @media (max-width: 960px) {
    .tab-grid {
      grid-template-columns: 1fr !important;
    }

    .side-resize-divider {
      display: none;
    }

    .tab-side {
      border-left: none;
      border-top: 1px solid var(--border);
    }
  }

  .sr-only {
    position: absolute;
    width: 1px;
    height: 1px;
    padding: 0;
    margin: -1px;
    overflow: hidden;
    clip: rect(0, 0, 0, 0);
    white-space: nowrap;
    border: 0;
  }



/* Appended programmatically */
.clickable-chip {
  cursor: pointer;
  transition: opacity 0.15s ease, transform 0.15s ease;
}
.clickable-chip:hover {
  filter: brightness(0.85);
  transform: translateY(-1px);
}
.connection-detail-overlay {
  position: absolute;
  top: 50px;
  left: 50%;
  transform: translateX(-50%);
  z-index: 100;
  min-width: 300px;
  max-width: 90%;
  max-height: calc(100% - 60px);
  overflow-y: auto;
  border-radius: 8px;
}



.clickable-row {
  cursor: pointer;
}

.clickable-row {
  cursor: pointer;
}

</style>
