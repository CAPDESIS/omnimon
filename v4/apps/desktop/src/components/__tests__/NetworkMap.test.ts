import { cleanup, render, screen, fireEvent, waitFor } from "@testing-library/svelte";
import { get } from "svelte/store";
import type { NetworkConnection } from "../../lib/types";
import type { MetricsSnapshot } from "../../stores/metricsHistory";

const { mockChartRecords } = vi.hoisted(() => {
  interface SeriesRecord {
    setData: ReturnType<typeof vi.fn>;
    update: ReturnType<typeof vi.fn>;
  }
  return {
    mockChartRecords: [] as Array<{
      fitContent: ReturnType<typeof vi.fn>;
      series: SeriesRecord[];
      options: Array<Record<string, unknown>>;
    }>,
  };
});

vi.mock("lightweight-charts", async () => {
  const createChart = vi.fn(() => {
    const fitContent = vi.fn();
    const makeSeries = (): { setData: ReturnType<typeof vi.fn>; update: ReturnType<typeof vi.fn> } => ({
      setData: vi.fn(),
      update: vi.fn(),
    });
    const record = {
      fitContent,
      series: [makeSeries(), makeSeries()],
      options: [] as Array<Record<string, unknown>>,
    };
    mockChartRecords.push(record);
    let seriesIndex = 0;
    return {
      addSeries: (_type: unknown, options: Record<string, unknown>) => {
        record.options.push(options);
        return record.series[seriesIndex++];
      },
      timeScale: () => ({ fitContent }),
      applyOptions: vi.fn(),
      remove: vi.fn(),
    };
  });

  return {
    createChart,
    AreaSeries: {},
  };
});

const {
  mockNetworkConnections,
  mockNetworkTelemetryStatus,
  mockMetricsHistory,
  mockTheme,
  mockNetworkPanelHeight,
} = vi.hoisted(() => {
  const { writable } = require("svelte/store") as typeof import("svelte/store");
  return {
    mockNetworkConnections: // @ts-ignore
    writable<NetworkConnection[]>([]),
    mockNetworkTelemetryStatus: writable({
      captureBackend: "watcher",
      dpiActive: false,
      usingFallback: false,
      lastUpdated: null,
      totalRxBytesPerSec: 0,
      totalTxBytesPerSec: 0,
    }),
    mockMetricsHistory: writable<MetricsSnapshot[]>([]),
    mockTheme: writable("dark"),
    mockNetworkPanelHeight: writable(280),
  };
});

vi.mock("../../stores/security", () => ({
  networkConnections: mockNetworkConnections,
  networkTelemetryStatus: mockNetworkTelemetryStatus,
}));

vi.mock("../../stores/metricsHistory", () => ({
  metricsHistory: mockMetricsHistory,
}));

vi.mock("../../stores/preferences", () => ({
  theme: mockTheme,
  networkPanelHeight: mockNetworkPanelHeight,
  networkAlertRules: (() => {
    const { writable } = require("svelte/store") as typeof import("svelte/store");
    return writable([]);
  })(),
}));

import NetworkMap from "../NetworkMap.svelte";

function makeConn(overrides?: Partial<NetworkConnection>): NetworkConnection {
  return {
    pid: 1,
    process_name: "Chrome",
    remote_addr: "example.com",
    remote_port: 443,
    protocol: "tcp",
    direction: "outbound",
    bytes_sent: 0,
    bytes_recv: 0,
    state: "ESTABLISHED",
    ...overrides,
  };
}

describe("NetworkMap", () => {
  beforeEach(() => {
    mockNetworkConnections.set([]);
    mockMetricsHistory.set([]);
    mockTheme.set("dark");
    mockNetworkTelemetryStatus.set({
      captureBackend: "watcher",
      dpiActive: false,
      usingFallback: false,
      lastUpdated: null,
      totalRxBytesPerSec: 0,
      totalTxBytesPerSec: 0,
    });
  });

  it("renders waiting empty state when no connections (#130)", () => {
    render(NetworkMap);
    expect(screen.queryByText("Chrome")).not.toBeInTheDocument();
    expect(screen.getByRole("status")).toHaveTextContent("Waiting for real network activity...");
  });

  it("shows content directly when connections exist", () => {
    mockNetworkConnections.set([makeConn()]);
    render(NetworkMap);
    // Component starts expanded — shows process names directly
    expect(screen.getByText("Chrome")).toBeInTheDocument();
  });

  it("displays summary cards with connection and process counts", () => {
    mockNetworkConnections.set([
      makeConn({ process_name: "Chrome", pid: 1, remote_addr: "google.com" }),
      makeConn({ process_name: "Chrome", pid: 1, remote_addr: "youtube.com" }),
      makeConn({ process_name: "Firefox", pid: 2, remote_addr: "mozilla.org" }),
    ]);
    render(NetworkMap);
    expect(screen.getByText("Live throughput")).toBeInTheDocument();
    expect(screen.getByText("Active hosts")).toBeInTheDocument();
  });

  it("shows process names and domains directly", () => {
    mockNetworkConnections.set([
      makeConn({ process_name: "Chrome", remote_addr: "google.com" }),
    ]);
    render(NetworkMap);
    expect(screen.getByText("Chrome")).toBeInTheDocument();
    expect(screen.getByText("google.com:443")).toBeInTheDocument();
  });

  it("groups connections by process", () => {
    mockNetworkConnections.set([
      makeConn({ process_name: "Chrome", remote_addr: "google.com" }),
      makeConn({ process_name: "Chrome", remote_addr: "youtube.com" }),
      makeConn({ process_name: "Firefox", pid: 2, remote_addr: "mozilla.org" }),
    ]);
    render(NetworkMap);
    const procNames = screen.getAllByText(/^(Chrome|Firefox)$/);
    expect(procNames[0].textContent).toBe("Chrome");
  });

  it("shows connection count per process", () => {
    mockNetworkConnections.set([
      makeConn({ process_name: "Chrome", remote_addr: "google.com" }),
      makeConn({ process_name: "Chrome", remote_addr: "youtube.com" }),
    ]);
    render(NetworkMap);
    expect(document.querySelector(".netmap-list .proc-count")?.textContent).toBe("2");
  });

  it("shows +N when more than 5 domains", async () => {
    const conns = [];
    for (let i = 0; i < 7; i++) {
      conns.push(makeConn({
        process_name: "Chrome",
        remote_addr: `domain${i}.com`,
      }));
    }
    mockNetworkConnections.set(conns);
    render(NetworkMap);
    await waitFor(() => expect(screen.getByText("+2")).toBeInTheDocument());
  });

  it("deduplicates same domain:port connections", () => {
    mockNetworkConnections.set([
      makeConn({ process_name: "Chrome", remote_addr: "google.com", remote_port: 443 }),
      makeConn({ process_name: "Chrome", remote_addr: "google.com", remote_port: 443 }),
    ]);
    render(NetworkMap);
    const chips = screen.getAllByText("google.com:443");
    expect(chips).toHaveLength(1);
  });

  it("renders canvas element", () => {
    mockNetworkConnections.set([makeConn()]);
    render(NetworkMap);
    const canvas = document.querySelector("canvas");
    expect(canvas).toBeInTheDocument();
  });

  it("shows summary cards", () => {
    mockNetworkConnections.set([makeConn({ remote_addr: "google.com" })]);
    render(NetworkMap);
    expect(screen.getByText("Live throughput")).toBeInTheDocument();
    expect(screen.getByText("Active hosts")).toBeInTheDocument();
  });

  it("basic mode hides advanced tabs and sidebar", () => {
    mockNetworkConnections.set([makeConn()]);
    render(NetworkMap, { props: { mode: "basic" } });
    expect(screen.queryByText("Connections")).not.toBeInTheDocument();
    expect(screen.queryByText("Traffic")).not.toBeInTheDocument();
    expect(screen.getByText(/focused on the map/i)).toBeInTheDocument();
  });

  it("muestra overflow count en tabla y permite filtrar conexiones", async () => {
    mockNetworkConnections.set(
      Array.from({ length: 55 }, (_, index) =>
        makeConn({
          pid: index + 1,
          process_name: index < 40 ? "Chrome" : "Firefox",
          remote_addr: `host-${index}.example.com`,
          remote_port: index % 2 === 0 ? 443 : 8443,
        }),
      ),
    );

    render(NetworkMap, { props: { filter: "firefox" } });
    await fireEvent.click(screen.getByText("Connections"));

    await waitFor(() => {
      expect(screen.getByText(/showing 15 of 55/i)).toBeInTheDocument();
    });
    expect(screen.getAllByText("Firefox").length).toBeGreaterThan(0);
    expect(screen.queryByText("Chrome")).not.toBeInTheDocument();
  });

  it("muestra warning de heavy downloaders y fallback backend", () => {
    mockNetworkConnections.set([
      makeConn({ process_name: "Dropbox", bytes_recv: 60 * 1024 * 1024, remote_addr: "sync.example.com" }),
    ]);
    mockNetworkTelemetryStatus.set({
      captureBackend: "fallback",
      dpiActive: false,
      usingFallback: true,
      lastUpdated: null,
      totalRxBytesPerSec: 0,
      totalTxBytesPerSec: 0,
    });

    render(NetworkMap);

    // El criterio es acumulado total, no tasa actual (#166): el copy ya no afirma consumo presente.
    expect(screen.getByText(/1 process\(es\) with high total downloads/i)).toBeInTheDocument();
    expect(screen.getByText(/showing browser-tab fallback because live socket telemetry/i)).toBeInTheDocument();
  });

  it("muestra detalle de conexion al hacer click en un host", async () => {
    mockNetworkConnections.set([
      makeConn({ process_name: "Chrome", remote_addr: "google.com", remote_port: 443, bytes_recv: 2048, bytes_sent: 1024 }),
      makeConn({ process_name: "Chrome", remote_addr: "google.com", remote_port: 443, protocol: "udp", bytes_recv: 512 }),
    ]);

    render(NetworkMap);

    await fireEvent.click(screen.getByText("google.com:443"));

    expect(screen.getByText("Processes:")).toBeInTheDocument();
    expect(screen.getAllByText("Chrome").length).toBeGreaterThan(0);
    expect(screen.getByRole("button", { name: "Close" })).toBeInTheDocument();
  });

  it("moves focus and activates tabs with Arrow/Home/End keys (#365)", async () => {
    mockNetworkConnections.set([
      makeConn({ process_name: "Chrome", remote_addr: "google.com", remote_port: 443 }),
    ]);
    render(NetworkMap);

    const mapTab = document.getElementById("network-tab-map")!;
    const tableTab = document.getElementById("network-tab-table")!;
    const trafficTab = document.getElementById("network-tab-traffic")!;
    expect(mapTab).not.toBeNull();
    expect(tableTab).not.toBeNull();
    expect(trafficTab).not.toBeNull();

    mapTab.focus();
    expect(document.activeElement).toBe(mapTab);

    await fireEvent.keyDown(mapTab, { key: "ArrowRight" });
    expect(document.activeElement).toBe(tableTab);
    expect(tableTab.getAttribute("aria-selected")).toBe("true");

    await fireEvent.keyDown(tableTab, { key: "ArrowRight" });
    expect(document.activeElement).toBe(trafficTab);
    expect(trafficTab.getAttribute("aria-selected")).toBe("true");

    await fireEvent.keyDown(trafficTab, { key: "ArrowLeft" });
    expect(document.activeElement).toBe(tableTab);
    expect(tableTab.getAttribute("aria-selected")).toBe("true");

    await fireEvent.keyDown(tableTab, { key: "Home" });
    expect(document.activeElement).toBe(mapTab);
    expect(mapTab.getAttribute("aria-selected")).toBe("true");

    await fireEvent.keyDown(mapTab, { key: "End" });
    expect(document.activeElement).toBe(trafficTab);
    expect(trafficTab.getAttribute("aria-selected")).toBe("true");
  });

});

describe("NetworkMap traffic chart sync (#308)", () => {
  function snap(time: number) {
    return {
      time,
      cpuAvg: 1,
      ramPct: 2,
      netRx: 1024 * (time % 10),
      netTx: 512,
      swapMb: 0,
      processCount: 42,
    };
  }

  async function renderTrafficTab() {
    vi.spyOn(HTMLElement.prototype, "clientWidth", "get").mockReturnValue(800);
    vi.spyOn(HTMLElement.prototype, "clientHeight", "get").mockReturnValue(400);
    render(NetworkMap);
    await fireEvent.click(document.getElementById("network-tab-traffic")!);
    await waitFor(() => expect(mockChartRecords.length).toBeGreaterThan(0));
  }

  afterEach(() => {
    cleanup();
    vi.restoreAllMocks();
    mockChartRecords.length = 0;
  });

  // lightweight-charts parses these strings: appending a hex alpha to an
  // rgb() or hsl() theme color produces one it rejects.
  it("builds the area fills from rgb() and hsl() theme colors (#132)", async () => {
    const root = document.documentElement;
    root.style.setProperty("--chart-net-rx", "rgb(10, 20, 30)");
    root.style.setProperty("--chart-net-tx", "hsl(0, 100%, 50%)");
    try {
      mockMetricsHistory.set([snap(1000)]);
      await renderTrafficTab();

      const [rx, tx] = mockChartRecords[0].options;
      expect(rx).toMatchObject({
        topColor: "rgba(10, 20, 30, 0.251)",
        bottomColor: "rgba(10, 20, 30, 0.020)",
      });
      expect(tx).toMatchObject({
        topColor: "rgba(255, 0, 0, 0.251)",
        bottomColor: "rgba(255, 0, 0, 0.020)",
      });
    } finally {
      root.style.removeProperty("--chart-net-rx");
      root.style.removeProperty("--chart-net-tx");
    }
  });

  it("syncs incrementally at the 300-point cap without repeated setData/fitContent", async () => {
    mockMetricsHistory.set(Array.from({ length: 300 }, (_, i) => snap(1000 + i)));
    mockChartRecords.length = 0;
    await renderTrafficTab();

    const chart = mockChartRecords[0];
    const [rx, tx] = chart.series;
    // Initial load only: one setData per series + one fitContent from init.
    await waitFor(() => expect(rx.setData).toHaveBeenCalledTimes(1));
    expect(tx.setData).toHaveBeenCalledTimes(1);
    expect(chart.fitContent).toHaveBeenCalledTimes(1);
    expect(rx.update).not.toHaveBeenCalled();

    for (let tick = 1; tick <= 5; tick++) {
      mockMetricsHistory.update((h) => [...h, snap(1299 + tick)].slice(-300));
      await waitFor(() => expect(rx.update).toHaveBeenCalledTimes(tick));
      expect(tx.update).toHaveBeenCalledTimes(tick);
    }

    expect(rx.setData).toHaveBeenCalledTimes(1);
    expect(tx.setData).toHaveBeenCalledTimes(1);
    expect(chart.fitContent).toHaveBeenCalledTimes(1);
  });

  it("reloads the series when the wall clock steps backwards", async () => {
    mockMetricsHistory.set([snap(1000), snap(1001), snap(1002)]);
    await renderTrafficTab();

    const [rx, tx] = mockChartRecords[0].series;
    await waitFor(() => expect(rx.setData).toHaveBeenCalledTimes(1));
    rx.update.mockClear();
    tx.update.mockClear();

    // update() rejects points older than the last one: reload instead.
    mockMetricsHistory.update((h) => [...h, snap(990)]);
    await waitFor(() => expect(rx.setData).toHaveBeenCalledTimes(2));
    expect(tx.setData).toHaveBeenCalledTimes(2);
    expect(rx.setData.mock.lastCall?.[0]).toEqual([{ time: 990, value: 0 }]);
    expect(rx.update).not.toHaveBeenCalled();
    expect(tx.update).not.toHaveBeenCalled();

    // The next tick is incremental again and never resends the old times.
    mockMetricsHistory.update((h) => [...h, snap(991)]);
    await waitFor(() => expect(rx.update).toHaveBeenCalledTimes(1));
    expect(rx.update).toHaveBeenCalledWith({ time: 991, value: 1 });
    expect(rx.setData).toHaveBeenCalledTimes(2);
  });

  it("opens at the saved panel height and saves a resize", async () => {
    mockNetworkPanelHeight.set(400);
    const { unmount } = render(NetworkMap);
    const divider = document.querySelector(".netmap-resize-divider")!;
    expect(divider.getAttribute("aria-valuenow")).toBe("400");

    await fireEvent.keyDown(divider, { key: "ArrowDown" });
    expect(get(mockNetworkPanelHeight)).toBe(420);

    await fireEvent.mouseDown(divider, { clientY: 100 });
    await fireEvent.mouseMove(window, { clientY: 130 });
    await fireEvent.mouseUp(window);
    expect(get(mockNetworkPanelHeight)).toBe(450);
    unmount();

    // A hand-edited file can hold a value the panel does not allow.
    mockNetworkPanelHeight.set(150);
    render(NetworkMap);
    expect(
      document.querySelector(".netmap-resize-divider")!.getAttribute("aria-valuenow"),
    ).toBe("180");
    mockNetworkPanelHeight.set(280);
  });

  it("removes window drag listeners on unmount during resize", async () => {
    const addSpy = vi.spyOn(window, "addEventListener");
    const removeSpy = vi.spyOn(window, "removeEventListener");
    const { unmount } = render(NetworkMap);

    await fireEvent.mouseDown(document.querySelector(".side-resize-divider")!);
    await fireEvent.mouseDown(document.querySelector(".netmap-resize-divider")!);
    expect(addSpy.mock.calls.some(([type]) => type === "mousemove")).toBe(true);
    expect(addSpy.mock.calls.some(([type]) => type === "mouseup")).toBe(true);

    const removalsBefore = removeSpy.mock.calls.length;
    unmount();
    const removedDuringUnmount = removeSpy.mock.calls
      .slice(removalsBefore)
      .map(([type]) => type);
    expect(removedDuringUnmount).toContain("mousemove");
    expect(removedDuringUnmount).toContain("mouseup");
  });
});
