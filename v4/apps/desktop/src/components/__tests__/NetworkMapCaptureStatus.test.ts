import { render, screen } from "@testing-library/svelte";
import { vi } from "vitest";

vi.mock("../../lib/ipc", async (importOriginal) => ({
  ...(await importOriginal<typeof import("../../lib/ipc")>()),
  ipcGetNetworkData: vi.fn(),
}));

import { ipcGetNetworkData } from "../../lib/ipc";
import { _resetSecurity, refreshNetworkConnections } from "../../stores/security";
import NetworkMap from "../NetworkMap.svelte";

const tabs = [{ url: "https://example.com", browser: "Chrome" }];

/**
 * What get_network_data answers when no native collector is running: the
 * backend keeps its name, DPI is off and there are no captured flows, so the
 * store lists browser tabs instead.
 */
function answerWithoutCapture(backend: string) {
  vi.mocked(ipcGetNetworkData).mockResolvedValue({
    capture_backend: backend,
    dpi_active: false,
    privileged_path_available: false,
    net_rx_bytes_per_sec: 0,
    net_tx_bytes_per_sec: 0,
    top_processes: [],
    recent_connections: [],
  });
}

describe("NetworkMap capture status from the watcher to the screen", () => {
  beforeEach(() => {
    _resetSecurity();
    vi.mocked(ipcGetNetworkData).mockReset();
  });

  it("says eBPF capture is unavailable while browser tabs stand in (#201)", async () => {
    answerWithoutCapture("eBPF");
    await refreshNetworkConnections([], tabs);
    render(NetworkMap);
    expect(screen.getByText(/eBPF capture unavailable/i)).toBeInTheDocument();
  });

  it("says libpcap needs permissions while browser tabs stand in (#202)", async () => {
    answerWithoutCapture("Packet Filter (libpcap)");
    await refreshNetworkConnections([], tabs);
    render(NetworkMap);
    expect(screen.getByText(/needs BPF permissions/i)).toBeInTheDocument();
  });

  it("says packet capture is not supported in builds without a collector (#200)", async () => {
    // detectPlatform reads the UA: pin Windows so the #200 chip shows.
    const originalUserAgent = navigator.userAgent;
    Object.defineProperty(window.navigator, "userAgent", {
      value: "Mozilla/5.0 (Windows NT 10.0; Win64; x64)",
      configurable: true,
    });
    try {
      answerWithoutCapture("Unsupported");
      await refreshNetworkConnections([], tabs);
      render(NetworkMap);
      expect(screen.getByText(/packet capture is not supported in this build/i)).toBeInTheDocument();
    } finally {
      Object.defineProperty(window.navigator, "userAgent", {
        value: originalUserAgent,
        configurable: true,
      });
    }
  });

  it("says eBPF capture is unavailable for the honest Linux fallback (#201)", async () => {
    // Linux with network-capture but no loadable BPF object: core reports
    // Unsupported, and the UI must show the #201 unavailable chip, not the
    // Windows #200 one.
    const originalUserAgent = navigator.userAgent;
    Object.defineProperty(window.navigator, "userAgent", {
      value: "Mozilla/5.0 (X11; Linux x86_64)",
      configurable: true,
    });
    try {
      answerWithoutCapture("Unsupported");
      await refreshNetworkConnections([], tabs);
      render(NetworkMap);
      expect(screen.getByText(/eBPF capture unavailable/i)).toBeInTheDocument();
      expect(screen.queryByText(/not supported in this build/i)).not.toBeInTheDocument();
    } finally {
      Object.defineProperty(window.navigator, "userAgent", {
        value: originalUserAgent,
        configurable: true,
      });
    }
  });

  it("warns once the watcher answers, after a first read that failed", async () => {
    vi.mocked(ipcGetNetworkData).mockRejectedValueOnce(new Error("watcher not ready"));
    await refreshNetworkConnections([], tabs);
    render(NetworkMap);
    expect(screen.queryByText(/eBPF capture unavailable/i)).not.toBeInTheDocument();
    expect(screen.queryByText(/not supported in this build/i)).not.toBeInTheDocument();

    answerWithoutCapture("eBPF");
    await refreshNetworkConnections([], tabs);
    expect(await screen.findByText(/eBPF capture unavailable/i)).toBeInTheDocument();
  });

  it("shows no capture warning while eBPF is inspecting packets", async () => {
    vi.mocked(ipcGetNetworkData).mockResolvedValue({
      capture_backend: "eBPF",
      dpi_active: true,
      privileged_path_available: true,
      net_rx_bytes_per_sec: 100,
      net_tx_bytes_per_sec: 100,
      top_processes: [],
      recent_connections: [
        {
          pid: 1,
          protocol: "Tcp",
          direction: "Outbound",
          src_ip: "10.0.0.2",
          dst_ip: "192.0.2.7",
          src_port: 50000,
          dst_port: 443,
          bytes: 512,
        },
      ],
    });
    await refreshNetworkConnections([], tabs);
    render(NetworkMap);
    expect(screen.getByText("Capture backend: eBPF")).toBeInTheDocument();
    expect(screen.queryByText(/eBPF capture unavailable/i)).not.toBeInTheDocument();
    expect(screen.queryByText(/not supported in this build/i)).not.toBeInTheDocument();
  });
});
