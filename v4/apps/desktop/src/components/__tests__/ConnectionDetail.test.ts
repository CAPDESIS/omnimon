import { cleanup, fireEvent, render, screen } from "@testing-library/svelte";
import { afterEach, describe, expect, it, vi } from "vitest";

import type { NetworkConnection } from "../../lib/types";
import ConnectionDetail from "../network/ConnectionDetail.svelte";

function conn(overrides: Partial<NetworkConnection> = {}): NetworkConnection {
  return {
    pid: 4242,
    process_name: "chrome",
    remote_addr: "93.184.216.34",
    remote_port: 443,
    protocol: "tcp",
    direction: "outbound",
    bytes_sent: 1024,
    bytes_recv: 2048,
    state: "ESTABLISHED",
    ...overrides,
  };
}

function stubAlert() {
  if (typeof window.alert !== "function") window.alert = () => {};
  return vi.spyOn(window, "alert").mockImplementation(() => {});
}

describe("ConnectionDetail", () => {
  afterEach(() => {
    cleanup();
    vi.restoreAllMocks();
  });

  it("renders the node and aggregates connection metadata", () => {
    render(ConnectionDetail, {
      props: {
        nodeId: "example.com",
        connections: [
          conn(),
          conn({
            pid: 777,
            process_name: "firefox",
            remote_port: 80,
            protocol: "udp",
            bytes_sent: 512,
            bytes_recv: 512,
          }),
          conn({ bytes_sent: 0, bytes_recv: 0 }),
        ],
        onClose: vi.fn(),
        onAskAi: vi.fn(),
      },
    });

    expect(screen.getByRole("heading", { name: "example.com" })).toBeInTheDocument();
    expect(screen.getByText("chrome, firefox")).toBeInTheDocument();
    expect(screen.getByText("TCP, UDP")).toBeInTheDocument();
    expect(screen.getByText("443, 80")).toBeInTheDocument();
    // (1024+2048) + (512+512) + 0 = 4096 bytes -> 4.0 KB
    expect(screen.getByText("4.0 KB")).toBeInTheDocument();
  });

  it("does not render a GeoIP/region row (no metadata feeds it)", () => {
    render(ConnectionDetail, {
      props: {
        nodeId: "example.com",
        connections: [conn()],
        onClose: vi.fn(),
        onAskAi: vi.fn(),
      },
    });

    expect(screen.queryByText(/GeoIP/)).not.toBeInTheDocument();
    expect(screen.queryByText(/Unknown \(N\/A\)/)).not.toBeInTheDocument();
  });

  it("disables Block with an explanatory tooltip and never calls window.alert", async () => {
    const alertSpy = stubAlert();
    render(ConnectionDetail, {
      props: {
        nodeId: "example.com",
        connections: [conn()],
        onClose: vi.fn(),
        onAskAi: vi.fn(),
      },
    });

    const block = screen.getByRole("button", { name: "Block" });
    expect(block).toBeDisabled();
    expect(block).toHaveAttribute("title", "Blocking is not implemented yet.");
    // The disabled button ignores the pointer: the hoverable tooltip has to
    // be on an enabled ancestor.
    expect(block.parentElement).toHaveAttribute("title", "Blocking is not implemented yet.");
    await fireEvent.click(block);
    expect(alertSpy).not.toHaveBeenCalled();
  });

  it("wires Ask AI and Close actions and never calls window.alert", async () => {
    const alertSpy = stubAlert();
    const onAskAi = vi.fn();
    const onClose = vi.fn();
    render(ConnectionDetail, {
      props: {
        nodeId: "example.com",
        connections: [conn()],
        onClose,
        onAskAi,
      },
    });

    await fireEvent.click(screen.getByRole("button", { name: "What is this?" }));
    expect(onAskAi).toHaveBeenCalledWith("example.com");
    await fireEvent.click(screen.getByRole("button", { name: "Close" }));
    expect(onClose).toHaveBeenCalledTimes(1);
    expect(alertSpy).not.toHaveBeenCalled();
  });
});
