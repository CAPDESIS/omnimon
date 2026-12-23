import { cleanup, fireEvent, render, screen } from "@testing-library/svelte";
import ConnectionsTable from "../ConnectionsTable.svelte";

import { locale } from "../../lib/i18n";

const { mockState, mockConnections } = vi.hoisted(() => ({
  mockState: {
    filter: {
      protocol: "",
      process: "",
      host: "",
      hideLocalhost: false,
      onlyEstablished: false,
      minSpeed: 0,
    },
  },
  mockConnections: [
    {
      process_id: 1,
      process_name: "Chrome",
      protocol: "TCP",
      local_address: "127.0.0.1",
      local_port: 51000,
      remote_address: "8.8.8.8",
      remote_port: 443,
      remote_hostname: "dns.google",
      state: "ESTABLISHED",
      bytes_up: 4_096,
      bytes_down: 8_192,
      bytes_per_sec_up: 2_048,
      bytes_per_sec_down: 1_024,
    },
    {
      process_id: 2,
      process_name: "Firefox",
      protocol: "UDP",
      local_address: "127.0.0.1",
      local_port: 52000,
      remote_address: "1.1.1.1",
      remote_port: 53,
      remote_hostname: "one.one.one.one",
      state: "LISTEN",
      bytes_up: 2_048,
      bytes_down: 1_024,
      bytes_per_sec_up: 512,
      bytes_per_sec_down: 256,
    },
  ],
}));

vi.mock("../../stores/network.svelte", () => ({
  getNetworkState: () => mockState,
  getFilteredConnections: () => mockConnections,
}));

describe("ConnectionsTable", () => {
  afterEach(() => {
    cleanup();
  });

  beforeEach(() => {
    locale.set("es");
    mockState.filter = {
      protocol: "",
      process: "",
      host: "",
      hideLocalhost: false,
      onlyEstablished: false,
      minSpeed: 0,
    };
  });

  it("renders rows and filter controls", () => {
    render(ConnectionsTable);

    expect(screen.getByDisplayValue("Todos los protocolos")).toBeInTheDocument();
    expect(screen.getByPlaceholderText("Filtrar por proceso...")).toBeInTheDocument();
    expect(screen.getByText(/Chrome/)).toBeInTheDocument();
    expect(screen.getByText(/Firefox/)).toBeInTheDocument();
  });

  it("updates bound filter inputs", async () => {
    render(ConnectionsTable);

    await fireEvent.input(screen.getByPlaceholderText("Filtrar por proceso..."), {
      target: { value: "fire" },
    });
    await fireEvent.click(screen.getByLabelText("Ocultar localhost"));

    expect(mockState.filter.process).toBe("fire");
    expect(mockState.filter.hideLocalhost).toBe(true);
  });

  it("wraps the table in a horizontal scroll container (#164)", () => {
    const { container } = render(ConnectionsTable);
    const scroller = container.querySelector(".table-scroll");
    expect(scroller).not.toBeNull();
    expect(scroller?.querySelector("table.connections-table")).not.toBeNull();
  });

  it("shows expanded row details when clicking a connection", async () => {
    render(ConnectionsTable);

    await fireEvent.click(screen.getByText(/Chrome/));

    expect(screen.getByText("Total subida:")).toBeInTheDocument();
    // Formato central de bytes (#166): 1 decimal, coma en es, unidad según magnitud.
    expect(screen.getByText("4,0 KB")).toBeInTheDocument();
    expect(screen.getByText("8,0 KB")).toBeInTheDocument();
  });

  it("expands only the clicked connection when a process has multiple sockets (#323)", async () => {
    const base = {
      process_id: 4242,
      process_name: "SocketApp",
      protocol: "TCP",
      local_address: "192.168.1.10",
      remote_hostname: "",
      state: "ESTABLISHED",
      bytes_per_sec_up: 0,
      bytes_per_sec_down: 0,
    };
    const connA = {
      ...base,
      local_port: 51000,
      remote_address: "93.184.216.34",
      remote_port: 443,
      bytes_up: 1_024,
      bytes_down: 2_048,
    };
    const connB = {
      ...base,
      local_port: 51001,
      remote_address: "93.184.216.34",
      remote_port: 8443,
      bytes_up: 512,
      bytes_down: 1_024,
    };
    mockConnections.push(connA, connB);
    try {
      const { container } = render(ConnectionsTable);
      const expandedCount = () => container.querySelectorAll(".expanded-row").length;

      const socketRows = screen.getAllByText(/SocketApp/);
      expect(socketRows).toHaveLength(2);

      await fireEvent.click(socketRows[0]);
      expect(expandedCount()).toBe(1);

      await fireEvent.click(socketRows[1]);
      expect(expandedCount()).toBe(1);

      await fireEvent.click(socketRows[1]);
      expect(expandedCount()).toBe(0);
    } finally {
      mockConnections.splice(mockConnections.length - 2, 2);
    }
  });

  it("sorts via keyboard-focusable header buttons and exposes aria-sort (#344)", async () => {
    render(ConnectionsTable);

    const processHeader = screen.getAllByRole("columnheader")[0];
    expect(processHeader.getAttribute("aria-sort")).toBe("none");
    const sortButton = processHeader.querySelector("button");
    expect(sortButton).not.toBeNull();
    expect((sortButton as HTMLButtonElement).tabIndex).toBe(0);

    await fireEvent.click(sortButton as HTMLElement);
    expect(processHeader.getAttribute("aria-sort")).toBe("descending");

    await fireEvent.click(sortButton as HTMLElement);
    expect(processHeader.getAttribute("aria-sort")).toBe("ascending");
  });

  it("expands a row with Enter and exposes aria-expanded (#344)", async () => {
    render(ConnectionsTable);

    const row = screen.getByText(/Chrome/).closest("tr") as HTMLElement;
    expect(row.getAttribute("tabindex")).toBe("0");
    expect(row.getAttribute("aria-expanded")).toBe("false");

    await fireEvent.keyDown(row, { key: "Enter" });

    expect(row.getAttribute("aria-expanded")).toBe("true");
    expect(screen.getByText("Total subida:")).toBeInTheDocument();
  });
});
