import { render, screen, fireEvent, waitFor } from "@testing-library/svelte";
import { invoke } from "@tauri-apps/api/core";
import ProcessDetailsModal from "../ProcessDetailsModal.svelte";
import type { ProcessEntry } from "../../lib/types";
import { _resetForTest, browserTabs } from "../../stores/processes";
import { getFocusableElements } from "../../lib/focusTrap";

const { mockUserMode, mockConfirmAction, mockToastError } = vi.hoisted(() => {
  const { writable } = require("svelte/store") as typeof import("svelte/store");
  return {
    mockUserMode: writable("pro"),
    mockConfirmAction: vi.fn(async () => true),
    mockToastError: vi.fn(),
  };
});

vi.mock("../../lib/confirm", () => ({
  confirmAction: mockConfirmAction,
}));

vi.mock("../../stores/toasts", () => ({
  toast: {
    info: vi.fn(),
    success: vi.fn(),
    warning: vi.fn(),
    error: mockToastError,
  },
}));

vi.mock("../../stores/preferences", async (importOriginal) => {
  const actual = await importOriginal<typeof import("../../stores/preferences")>();
  return {
    ...actual,
    userMode: mockUserMode,
  };
});

const mockInvoke = vi.mocked(invoke);

function makeProc(overrides: Partial<ProcessEntry> = {}): ProcessEntry {
  return {
    pid: 42,
    name: "TestApp",
    exec_name: "/usr/bin/testapp",
    exe_path: "/usr/bin/testapp",
    bundle_id: null,
    icon_data_url: null,
    ram_mb: 128.5,
    cpu_pct: 12.3,
    disk_read_mb: 0,
    disk_write_mb: 0,
    net_rx_bytes_per_sec: 0,
    net_tx_bytes_per_sec: 0,
    energy_impact_score: 0,
    uptime: "3h 15m",
    group: "Utilities",
    group_key: "utilities:testapp",
    group_identity_type: "normalized_name",
    grouped_name: "TestApp",
    process_count: 1,
    is_system: false,
    idle: true,
    state: "R",
    start_time: 1_700_000_000,
    ...overrides,
  };
}

beforeEach(() => {
  _resetForTest();
  mockInvoke.mockReset();
  mockUserMode.set("pro");
});

describe("rendering", () => {
  it("renders all process fields", () => {
    const proc = makeProc();
    const onclose = vi.fn();
    render(ProcessDetailsModal, { props: { process: proc, onclose } });

    expect(screen.getAllByText("TestApp").length).toBeGreaterThan(0);
    expect(screen.getByText("PID 42")).toBeInTheDocument();
    expect(screen.getByText("/usr/bin/testapp")).toBeInTheDocument();
    expect(screen.getByText("128.5 MB")).toBeInTheDocument();
    expect(screen.getByText("12.3%")).toBeInTheDocument();
    expect(screen.getByText("3h 15m")).toBeInTheDocument();
    expect(screen.getByText("Utilities")).toBeInTheDocument();
    expect(screen.getByText("Running")).toBeInTheDocument();
    expect(screen.getByText("No")).toBeInTheDocument(); // is_system
  });

  it("cancela el RAF de foco al desmontar y el callback tardío no enfoca (#164)", () => {
    let pendingCb: FrameRequestCallback | null = null;
    vi.stubGlobal("requestAnimationFrame", (cb: FrameRequestCallback) => {
      pendingCb = cb;
      return 7;
    });
    const cancelSpy = vi.spyOn(globalThis, "cancelAnimationFrame").mockImplementation(() => {});

    const { unmount } = render(ProcessDetailsModal, {
      props: { process: makeProc(), onclose: vi.fn() },
    });
    expect(pendingCb).not.toBeNull();
    unmount();
    expect(cancelSpy).toHaveBeenCalledWith(7);
    // Si el callback igual se dispara tras desmontar, el guard lo detiene.
    expect(() => pendingCb?.(0)).not.toThrow();
    vi.unstubAllGlobals();
  });

  it("renders dialog with correct role", () => {
    render(ProcessDetailsModal, { props: { process: makeProc(), onclose: vi.fn() } });
    expect(screen.getByRole("dialog")).toBeInTheDocument();
  });

  it("renders section labels", () => {
    render(ProcessDetailsModal, { props: { process: makeProc(), onclose: vi.fn() } });
    expect(screen.getByText("Process")).toBeInTheDocument();
    expect(screen.getByText("Resources")).toBeInTheDocument();
  });

  it("shows Chrome tabs for Chrome Helper process", () => {
    browserTabs.set([
      { id: "tab-1", title: "GitHub", url: "https://github.com", browser: "Chrome" },
      { id: "tab-2", title: "Google", url: "https://google.com", browser: "Chrome" },
      { id: "tab-3", title: "Apple", url: "https://apple.com", browser: "Safari" },
    ]);

    render(ProcessDetailsModal, {
      props: {
        process: makeProc({
          name: "Google Chrome Helper (Renderer)",
          exec_name: "Google Chrome Helper (Renderer)",
          group: "Browser",
        }),
        onclose: vi.fn(),
      },
    });

    expect(screen.getByText("Browser Tabs (2)")).toBeInTheDocument();
    expect(screen.getByText("GitHub")).toBeInTheDocument();
    expect(screen.getByText("github.com")).toBeInTheDocument();
    expect(screen.getByText("Google")).toBeInTheDocument();
    expect(screen.getByText("google.com")).toBeInTheDocument();
    // Safari tab should NOT appear
    expect(screen.queryByText("Apple")).not.toBeInTheDocument();
  });

  it("shows Safari tabs for WebContent process", () => {
    browserTabs.set([
      { id: "tab-1", title: "GitHub", url: "https://github.com", browser: "Chrome" },
      { id: "tab-2", title: "Apple", url: "https://apple.com", browser: "Safari" },
    ]);

    render(ProcessDetailsModal, {
      props: {
        process: makeProc({
          name: "com.apple.WebKit.WebContent",
          exec_name: "com.apple.WebKit.WebContent",
          group: "Browser",
        }),
        onclose: vi.fn(),
      },
    });

    expect(screen.getByText("Browser Tabs (1)")).toBeInTheDocument();
    expect(screen.getByText("Apple")).toBeInTheDocument();
    expect(screen.queryByText("GitHub")).not.toBeInTheDocument();
  });

  it("detects generic Chrome Helper process names", () => {
    browserTabs.set([{ id: "tab-1", title: "Docs", url: "https://docs.example.com", browser: "Chrome" }]);

    render(ProcessDetailsModal, {
      props: {
        process: makeProc({ name: "Chrome Helper", exec_name: "Chrome Helper", group: "Browser" }),
        onclose: vi.fn(),
      },
    });

    expect(screen.getByText("Browser Tabs (1)")).toBeInTheDocument();
    expect(screen.getByText("Docs")).toBeInTheDocument();
  });

  it("detects generic WebContent process names", () => {
    browserTabs.set([{ id: "tab-2", title: "Safari Tab", url: "https://apple.com", browser: "Safari" }]);

    render(ProcessDetailsModal, {
      props: {
        process: makeProc({ name: "WebContent", exec_name: "WebContent Safari", group: "Browser" }),
        onclose: vi.fn(),
      },
    });

    expect(screen.getByText("Browser Tabs (1)")).toBeInTheDocument();
    expect(screen.getByText("Safari Tab")).toBeInTheDocument();
  });

  it("detects Brave, Edge, and Arc helpers", () => {
    browserTabs.set([
      { id: "b1", title: "Brave Tab", url: "https://brave.com", browser: "Brave" },
      { id: "e1", title: "Edge Tab", url: "https://microsoft.com", browser: "Edge" },
      { id: "a1", title: "Arc Tab", url: "https://arc.net", browser: "Arc" },
    ]);

    const view = render(ProcessDetailsModal, {
      props: {
        process: makeProc({ name: "Brave Worker", exec_name: "Brave Browser Helper", group: "Browser" }),
        onclose: vi.fn(),
      },
    });
    expect(screen.getByText("Brave Tab")).toBeInTheDocument();

    view.rerender({ process: makeProc({ name: "Edge Worker", exec_name: "Microsoft Edge Helper", group: "Browser" }), onclose: vi.fn() });
    expect(screen.getByText("Edge Tab")).toBeInTheDocument();

    view.rerender({ process: makeProc({ name: "Arc Worker", exec_name: "Arc Helper", group: "Browser" }), onclose: vi.fn() });
    expect(screen.getByText("Arc Tab")).toBeInTheDocument();
  });

  it("does not show browser tabs for non-Browser group", () => {
    browserTabs.set([
      { id: "tab-1", title: "GitHub", url: "https://github.com", browser: "Chrome" },
    ]);

    render(ProcessDetailsModal, {
      props: {
        process: makeProc({ group: "Utilities" }),
        onclose: vi.fn(),
      },
    });

    expect(screen.queryByText(/Browser Tabs/)).not.toBeInTheDocument();
  });

  it("does not show browser tabs when no tabs available", () => {
    render(ProcessDetailsModal, {
      props: {
        process: makeProc({
          name: "Google Chrome Helper (Renderer)",
          exec_name: "Google Chrome Helper (Renderer)",
          group: "Browser",
        }),
        onclose: vi.fn(),
      },
    });

    expect(screen.queryByText(/Browser Tabs/)).not.toBeInTheDocument();
  });

  it("handles Browser-group processes that are neither Chrome nor Safari", () => {
    browserTabs.set([{ id: "tab-1", title: "GitHub", url: "https://github.com", browser: "Chrome" }]);

    render(ProcessDetailsModal, {
      props: {
        process: makeProc({ name: "Odd Browser Process", exec_name: "Odd Helper", group: "Browser" }),
        onclose: vi.fn(),
      },
    });

    expect(screen.queryByText(/Browser Tabs/)).not.toBeInTheDocument();
  });

  it("color-codes high RAM values", () => {
    render(ProcessDetailsModal, {
      props: {
        process: makeProc({ ram_mb: 1500 }),
        onclose: vi.fn(),
      },
    });
    const ramValue = screen.getByText("1500.0 MB");
    expect(ramValue.style.color).toBe("var(--danger)");
  });

  it("color-codes high CPU values", () => {
    render(ProcessDetailsModal, {
      props: {
        process: makeProc({ cpu_pct: 75.0 }),
        onclose: vi.fn(),
      },
    });
    const cpuValue = screen.getByText("75.0%");
    expect(cpuValue.style.color).toBe("var(--danger)");
  });

  it("color-codes medium RAM and CPU values", () => {
    render(ProcessDetailsModal, {
      props: {
        process: makeProc({ pid: 0, ram_mb: 500, cpu_pct: 20 }),
        onclose: vi.fn(),
      },
    });

    expect(screen.getByText("500.0 MB").style.color).toBe("var(--yellow)");
    expect(screen.getByText("20.0%").style.color).toBe("var(--yellow)");
    expect(screen.getByText("PID 0")).toBeInTheDocument();
  });

  it("uses fallback formatting for empty group/uptime and low resource colors", () => {
    render(ProcessDetailsModal, {
      props: {
        process: makeProc({ group: "", uptime: "", is_system: true, cpu_pct: 1.5, ram_mb: 120 }),
        onclose: vi.fn(),
      },
    });

    expect(screen.getAllByText("—").length).toBeGreaterThan(0);
    expect(screen.getByText("Yes")).toBeInTheDocument();
    expect(screen.getByText("120.0 MB").style.color).toBe("var(--fg)");
    expect(screen.getByText("1.5%").style.color).toBe("var(--fg)");
  });

  it("handles malformed browser tab URLs", () => {
    browserTabs.set([{ id: "tab-1", title: "Broken", url: "not-a-url", browser: "Chrome" }]);

    render(ProcessDetailsModal, {
      props: {
        process: makeProc({ name: "Google Chrome Helper", exec_name: "Google Chrome Helper", group: "Browser" }),
        onclose: vi.fn(),
      },
    });

    expect(screen.getByText("Broken")).toBeInTheDocument();
    // Malformed URL "not-a-url" produces empty domain via getDomain() — no domain span rendered
    expect(screen.queryByText("not-a-url")).not.toBeInTheDocument();
  });

  it("shows a basic mode hint banner", () => {
    mockUserMode.set("basic");
    render(ProcessDetailsModal, { props: { process: makeProc(), onclose: vi.fn() } });
    expect(screen.getByText(/most relevant process details/i)).toBeInTheDocument();
  });

  it("hides advanced fields in basic mode", () => {
    mockUserMode.set("basic");
    render(ProcessDetailsModal, { props: { process: makeProc(), onclose: vi.fn() } });
    expect(screen.queryByText("Executable")).not.toBeInTheDocument();
    expect(screen.queryByText(/^State$/)).not.toBeInTheDocument();
  });
});

describe("close behavior", () => {
  it("close button calls onclose", async () => {
    const onclose = vi.fn();
    render(ProcessDetailsModal, { props: { process: makeProc(), onclose } });
    const closeBtn = screen.getByLabelText("Close");
    await fireEvent.click(closeBtn);
    expect(onclose).toHaveBeenCalledTimes(1);
  });

  it("backdrop click calls onclose", async () => {
    const onclose = vi.fn();
    render(ProcessDetailsModal, { props: { process: makeProc(), onclose } });
    const backdrop = screen.getByRole("presentation");
    await fireEvent.click(backdrop);
    expect(onclose).toHaveBeenCalledTimes(1);
  });

  it("Escape key calls onclose", async () => {
    const onclose = vi.fn();
    render(ProcessDetailsModal, { props: { process: makeProc(), onclose } });
    const dialog = screen.getByRole("dialog");
    await fireEvent.keyDown(dialog, { key: "Escape" });
    expect(onclose).toHaveBeenCalledTimes(1);
  });
});

describe("focus trap", () => {
  it("wraps Tab from last to first focusable element", async () => {
    const onclose = vi.fn();
    render(ProcessDetailsModal, { props: { process: makeProc(), onclose } });
    const closeBtn = screen.getByLabelText("Close");

    closeBtn.focus();
    expect(document.activeElement).toBe(closeBtn);

    const dialog = screen.getByRole("dialog");
    await fireEvent.keyDown(dialog, { key: "Tab" });
    expect(document.activeElement).toBe(closeBtn);
  });

  it("wraps Shift+Tab from first to last focusable element", async () => {
    const onclose = vi.fn();
    render(ProcessDetailsModal, { props: { process: makeProc(), onclose } });
    const dialog = screen.getByRole("dialog");
    const focusables = getFocusableElements(dialog);
    const firstFocusable = focusables[0];
    const lastFocusable = focusables[focusables.length - 1];

    firstFocusable.focus();
    await fireEvent.keyDown(firstFocusable, { key: "Tab", shiftKey: true });
    expect(document.activeElement).toBe(lastFocusable);
  });

  it("includes the close button in the Tab cycle (#366)", () => {
    render(ProcessDetailsModal, { props: { process: makeProc(), onclose: vi.fn() } });
    const dialog = screen.getByRole("dialog");
    const closeBtn = screen.getByLabelText("Close");
    expect(closeBtn.tabIndex).toBeGreaterThanOrEqual(0);
    expect(getFocusableElements(dialog)).toContain(closeBtn);
  });

  it("returns early when no focusable elements exist", async () => {
    render(ProcessDetailsModal, { props: { process: makeProc(), onclose: vi.fn() } });
    const modal = screen.getByRole("dialog") as HTMLDivElement;
    const dialog = screen.getByRole("dialog");
    vi.spyOn(modal, "querySelectorAll").mockReturnValue([] as unknown as NodeListOf<HTMLElement>);

    await fireEvent.keyDown(dialog, { key: "Tab" });
    expect(screen.getByRole("dialog")).toBeInTheDocument();
  });

  it("does not wrap focus when tabbing from non-edge position", async () => {
    render(ProcessDetailsModal, { props: { process: makeProc(), onclose: vi.fn() } });
    const dialog = screen.getByRole("dialog");
    // The trap container is the content div inside the panel; add one extra
    // focusable so a real middle element exists.
    const content = dialog.querySelector(".header")!.parentElement!;
    content.append(document.createElement("button"));
    const focusables = getFocusableElements(content);
    expect(focusables.length).toBeGreaterThan(2);
    const middle = focusables[1];

    middle.focus();
    await fireEvent.keyDown(middle, { key: "Tab" });
    expect(document.activeElement).toBe(middle);
  });

  it("pulls focus back to the first focusable when it sits outside the modal content", async () => {
    render(ProcessDetailsModal, { props: { process: makeProc(), onclose: vi.fn() } });
    const dialog = screen.getByRole("dialog");
    const focusables = getFocusableElements(dialog);
    const outside = document.createElement("button");
    document.body.append(outside);
    outside.focus();

    await fireEvent.keyDown(outside, { key: "Tab", bubbles: true });
    await fireEvent.keyDown(dialog, { key: "Tab" });
    expect(dialog.contains(document.activeElement)).toBe(true);
    expect(document.activeElement).toBe(focusables[0]);
    outside.remove();
  });

  it("wraps Tab from last focusable back to first", async () => {
    render(ProcessDetailsModal, { props: { process: makeProc(), onclose: vi.fn() } });
    const dialog = screen.getByRole("dialog");
    const focusables = getFocusableElements(dialog);
    const firstFocusable = focusables[0];
    const lastFocusable = focusables[focusables.length - 1];

    lastFocusable.focus();
    await fireEvent.keyDown(lastFocusable, { key: "Tab" });
    expect(document.activeElement).toBe(firstFocusable);
  });
});

describe("tab management", () => {
  const browserProc = makeProc({
    name: "Google Chrome Helper (Renderer)",
    exec_name: "Google Chrome Helper (Renderer)",
    group: "Browser",
  });

  it("shows close buttons on browser tabs", () => {
    browserTabs.set([
      { id: "tab-1", title: "GitHub", url: "https://github.com", browser: "Chrome" },
    ]);
    render(ProcessDetailsModal, { props: { process: browserProc, onclose: vi.fn() } });

    expect(screen.getByTitle("Close this tab")).toBeInTheDocument();
  });

  it("closes a tab via the X button after confirmation and surfaces errors via toast (#186)", async () => {
    browserTabs.set([
      { id: "tab-1", title: "GitHub", url: "https://github.com", browser: "Chrome" },
      { id: "tab-2", title: "Google", url: "https://google.com", browser: "Chrome" },
    ]);
    mockConfirmAction.mockReset();
    mockToastError.mockReset();
    mockConfirmAction.mockResolvedValueOnce(false);

    render(ProcessDetailsModal, { props: { process: browserProc, onclose: vi.fn() } });

    const closeButtons = screen.getAllByTitle("Close this tab");
    await fireEvent.click(closeButtons[0]);
    await waitFor(() => {
      expect(mockConfirmAction).toHaveBeenCalledTimes(1);
    });
    expect(screen.getByText("GitHub")).toBeInTheDocument();

    mockConfirmAction.mockResolvedValueOnce(true);
    mockInvoke.mockResolvedValueOnce(true);
    await fireEvent.click(closeButtons[0]);

    await waitFor(() => {
      expect(screen.queryByText("GitHub")).not.toBeInTheDocument();
      expect(screen.getByText("Google")).toBeInTheDocument();
    });

    mockConfirmAction.mockResolvedValueOnce(true);
    mockInvoke.mockRejectedValueOnce(new Error("cdp failed"));
    const remainingClose = screen.getAllByTitle("Close this tab");
    await fireEvent.click(remainingClose[0]);
    await waitFor(() => {
      expect(mockToastError).toHaveBeenCalled();
    });
  });

  it("shows select all / none buttons for browser tabs", () => {
    browserTabs.set([
      { id: "tab-1", title: "Tab A", url: "https://a.com", browser: "Chrome" },
    ]);
    render(ProcessDetailsModal, { props: { process: browserProc, onclose: vi.fn() } });

    expect(screen.getByTitle("Select all tabs")).toBeInTheDocument();
    expect(screen.getByTitle("Deselect all")).toBeInTheDocument();
  });

  it("selects and closes multiple tabs", async () => {
    browserTabs.set([
      { id: "tab-1", title: "Tab A", url: "https://a.com", browser: "Chrome" },
      { id: "tab-2", title: "Tab B", url: "https://b.com", browser: "Chrome" },
    ]);
    mockConfirmAction.mockResolvedValue(true);
    mockInvoke.mockResolvedValue(true);

    render(ProcessDetailsModal, { props: { process: browserProc, onclose: vi.fn() } });

    // Select all
    await fireEvent.click(screen.getByTitle("Select all tabs"));

    // "Close 2" button should appear
    const closeSelectedBtn = screen.getByTitle("Close 2 selected tab(s)");
    await fireEvent.click(closeSelectedBtn);

    await waitFor(() => {
      const calls = mockInvoke.mock.calls.filter((call) => call[0] === "close_browser_tab");
      expect(calls).toHaveLength(2);
    });
  });

  it("toggles a single tab checkbox and clears with None button", async () => {
    browserTabs.set([
      { id: "tab-1", title: "Tab A", url: "https://a.com", browser: "Chrome" },
      { id: "tab-2", title: "Tab B", url: "https://b.com", browser: "Chrome" },
    ]);

    render(ProcessDetailsModal, { props: { process: browserProc, onclose: vi.fn() } });

    const tabCheckbox = screen.getByRole("checkbox", { name: "Select Tab A" });
    await fireEvent.click(tabCheckbox);
    expect(tabCheckbox).toBeChecked();

    await fireEvent.click(screen.getByTitle("Deselect all"));
    expect(tabCheckbox).not.toBeChecked();
  });

  it("focuses a tab in the browser when clicking title", async () => {
    browserTabs.set([
      { id: "tab-1", title: "GitHub", url: "https://github.com", browser: "Chrome" },
    ]);
    mockInvoke.mockResolvedValueOnce(true);

    render(ProcessDetailsModal, { props: { process: browserProc, onclose: vi.fn() } });

    const titleBtn = screen.getByText("GitHub");
    await fireEvent.click(titleBtn);

    expect(mockInvoke).toHaveBeenCalledWith("focus_browser_tab", {
      tabId: "tab-1",
      tabUrl: "https://github.com",
      browser: "Chrome",
    });
  });

  it("filters tabs by search text", async () => {
    browserTabs.set([
      { id: "tab-1", title: "YouTube Music", url: "https://music.youtube.com", browser: "Chrome" },
      { id: "tab-2", title: "GitHub", url: "https://github.com", browser: "Chrome" },
    ]);

    render(ProcessDetailsModal, { props: { process: browserProc, onclose: vi.fn() } });

    const filterInput = screen.getByPlaceholderText("Filter tabs...");
    await fireEvent.input(filterInput, { target: { value: "youtube" } });

    expect(screen.getByText("YouTube Music")).toBeInTheDocument();
    expect(screen.queryByText("GitHub")).not.toBeInTheDocument();
  });

  it("shows empty tab list when filter excludes all tabs", async () => {
    browserTabs.set([
      { id: "tab-1", title: "One", url: "https://one.com", browser: "Chrome" },
    ]);

    render(ProcessDetailsModal, { props: { process: browserProc, onclose: vi.fn() } });

    const filterInput = screen.getByPlaceholderText("Filter tabs...");
    await fireEvent.input(filterInput, { target: { value: "zzz" } });
    expect(screen.getByText("No matching tabs")).toBeInTheDocument();
  });

  it("continues closing selected tabs when one close fails", async () => {
    browserTabs.set([
      { id: "tab-1", title: "One", url: "https://one.com", browser: "Chrome" },
      { id: "tab-2", title: "Two", url: "https://two.com", browser: "Chrome" },
    ]);
    mockInvoke.mockRejectedValueOnce(new Error("permission denied"));
    mockInvoke.mockResolvedValueOnce(true);

    render(ProcessDetailsModal, { props: { process: browserProc, onclose: vi.fn() } });
    await fireEvent.click(screen.getByTitle("Select all tabs"));
    await fireEvent.click(screen.getByTitle("Close 2 selected tab(s)"));

    await waitFor(() => {
      expect(mockInvoke.mock.calls.filter((c) => c[0] === "close_browser_tab")).toHaveLength(2);
    });
  });

  it("handles focus and close tab errors without crashing", async () => {
    browserTabs.set([{ id: "tab-1", title: "Fail Tab", url: "https://fail.com", browser: "Chrome" }]);
    mockInvoke.mockRejectedValue(new Error("denied"));

    render(ProcessDetailsModal, { props: { process: browserProc, onclose: vi.fn() } });
    await fireEvent.click(screen.getByText("Fail Tab"));
    await fireEvent.click(screen.getByTitle("Close this tab"));

    expect(screen.getByText("Fail Tab")).toBeInTheDocument();
  });

  it("ignores rapid double-click on closeSelectedTabs while closing is in flight", async () => {
    let resolveClose!: (value: boolean) => void;
    browserTabs.set([
      { id: "tab-1", title: "One", url: "https://one.com", browser: "Chrome" },
      { id: "tab-2", title: "Two", url: "https://two.com", browser: "Chrome" },
    ]);
    mockInvoke.mockImplementationOnce(
      () =>
        new Promise<boolean>((resolve) => {
          resolveClose = resolve;
        }),
    );
    mockInvoke.mockResolvedValue(true);

    render(ProcessDetailsModal, { props: { process: browserProc, onclose: vi.fn() } });
    await fireEvent.click(screen.getByTitle("Select all tabs"));
    const closeSelectedBtn = screen.getByTitle("Close 2 selected tab(s)") as HTMLButtonElement;

    closeSelectedBtn.click();
    closeSelectedBtn.click();

    await waitFor(() => {
      expect(mockInvoke.mock.calls.filter((c) => c[0] === "close_browser_tab")).toHaveLength(1);
    });

    resolveClose(true);

    await waitFor(() => {
      expect(mockInvoke.mock.calls.filter((c) => c[0] === "close_browser_tab")).toHaveLength(2);
    });
  });
});

describe("AI analysis", () => {
  it("shows Ask AI button", () => {
    render(ProcessDetailsModal, { props: { process: makeProc(), onclose: vi.fn() } });
    expect(screen.getByText("Ask AI")).toBeInTheDocument();
  });

  it("shows AI hint text", () => {
    render(ProcessDetailsModal, { props: { process: makeProc(), onclose: vi.fn() } });
    expect(screen.getByText(/Click "Ask AI" to get insights/)).toBeInTheDocument();
  });

  it("shows analysis skeleton while waiting for AI", async () => {
    mockInvoke.mockImplementationOnce(() => new Promise((resolve) => setTimeout(() => resolve("done"), 30)));
    render(ProcessDetailsModal, { props: { process: makeProc(), onclose: vi.fn() } });
    await fireEvent.click(screen.getByText("Ask AI"));
    expect(screen.getByRole("status", { name: /analyzing process details/i })).toBeInTheDocument();
  });

  it("cancels a pending Ask AI request", async () => {
    let resolveLate: (v: string) => void = () => {};
    mockInvoke.mockImplementationOnce(() => new Promise<string>((r) => { resolveLate = r; }));
    render(ProcessDetailsModal, { props: { process: makeProc(), onclose: vi.fn() } });
    await fireEvent.click(screen.getByText("Ask AI"));
    await fireEvent.click(await screen.findByText("Cancel"));
    await waitFor(() => expect(screen.getByText("Ask AI")).not.toBeDisabled());
    resolveLate("late answer");
    await new Promise((r) => setTimeout(r, 10));
    expect(screen.queryByText("late answer")).toBeNull();
  });

  it("calls analyze_context on AI button click", async () => {
    mockInvoke.mockResolvedValueOnce("This process uses moderate memory.");

    render(ProcessDetailsModal, { props: { process: makeProc(), onclose: vi.fn() } });

    await fireEvent.click(screen.getByText("Ask AI"));

    await waitFor(() => {
      expect(mockInvoke).toHaveBeenCalledWith("analyze_context", expect.objectContaining({
        context: expect.stringContaining("TestApp"),
      }));
    });
  });

  it("includes browser tab context lines for AI analysis", async () => {
    browserTabs.set([{ id: "tab-1", title: "", url: "https://example.com/path", browser: "Chrome" }]);
    mockInvoke.mockResolvedValueOnce("ok");

    render(ProcessDetailsModal, {
      props: {
        process: makeProc({ name: "Chrome Helper", exec_name: "Google Chrome Helper", group: "Browser" }),
        onclose: vi.fn(),
      },
    });
    await fireEvent.click(screen.getByText("Ask AI"));

    await waitFor(() => {
      const call = mockInvoke.mock.calls.find((c) => c[0] === "analyze_context");
      expect(call?.[1]).toEqual(
        expect.objectContaining({
          context: expect.stringContaining('"tab_count":1'),
        }),
      );
      expect((call?.[1] as { context: string }).context).toContain("(Untitled)");
      expect((call?.[1] as { context: string }).context).toContain("example.com");
    });
  });

  it("displays AI response text", async () => {
    mockInvoke.mockResolvedValueOnce("This process is safe to close.");

    render(ProcessDetailsModal, { props: { process: makeProc(), onclose: vi.fn() } });
    await fireEvent.click(screen.getByText("Ask AI"));

    await waitFor(() => {
      expect(screen.getByText("This process is safe to close.")).toBeInTheDocument();
    });
  });

  it("displays AI error message", async () => {
    mockInvoke.mockRejectedValueOnce(new Error("API key missing"));

    render(ProcessDetailsModal, { props: { process: makeProc(), onclose: vi.fn() } });
    await fireEvent.click(screen.getByText("Ask AI"));

    await waitFor(() => {
      expect(screen.getByText("API key missing")).toBeInTheDocument();
    });
  });

  it("stringifies unknown AI errors", async () => {
    mockInvoke.mockRejectedValueOnce("401 Unauthorized");

    render(ProcessDetailsModal, { props: { process: makeProc(), onclose: vi.fn() } });
    await fireEvent.click(screen.getByText("Ask AI"));

    await waitFor(() => {
      expect(screen.getByText("401 Unauthorized")).toBeInTheDocument();
    });
  });

  it("shows missing-key error with AI Provider Settings CTA (#192)", async () => {
    const onopensettings = vi.fn();
    mockInvoke.mockRejectedValueOnce(new Error("No matching entry in keyring"));

    render(ProcessDetailsModal, { props: { process: makeProc(), onclose: vi.fn(), onopensettings } });
    await fireEvent.click(screen.getByText("Ask AI"));

    const cta = await screen.findByRole("button", { name: "AI Provider Settings" });
    expect(screen.getByRole("alert")).toHaveTextContent(/No API key configured|Go to Settings/);
    await fireEvent.click(cta);
    expect(onopensettings).toHaveBeenCalledTimes(1);
  });

  it("does not render AI Provider Settings CTA on non-key errors (#192)", async () => {
    const onopensettings = vi.fn();
    mockInvoke.mockRejectedValueOnce(new Error("upstream 500"));

    render(ProcessDetailsModal, { props: { process: makeProc(), onclose: vi.fn(), onopensettings } });
    await fireEvent.click(screen.getByText("Ask AI"));

    await waitFor(() => {
      expect(screen.getByRole("alert")).toHaveTextContent("upstream 500");
    });
    expect(screen.queryByRole("button", { name: "AI Provider Settings" })).not.toBeInTheDocument();
  });
});

describe("pointed at another process while open (#190)", () => {
  const chrome = makeProc({
    name: "Google Chrome Helper",
    exec_name: "Google Chrome Helper",
    group: "Browser",
  });

  async function openWithFilterSelectionAndError() {
    browserTabs.set([
      { id: "tab-1", title: "Tab A", url: "https://a.com", browser: "Chrome" },
      { id: "tab-2", title: "Tab B", url: "https://b.com", browser: "Chrome" },
    ]);
    mockInvoke.mockRejectedValueOnce(new Error("No matching entry in keyring"));
    const view = render(ProcessDetailsModal, {
      props: { process: chrome, onclose: vi.fn(), onopensettings: vi.fn() },
    });
    await fireEvent.click(screen.getByRole("checkbox", { name: "Select Tab A" }));
    await fireEvent.input(screen.getByRole("textbox"), { target: { value: "Tab A" } });
    await fireEvent.click(screen.getByText("Ask AI"));
    await screen.findByRole("alert");
    return view;
  }

  it("drops the filter, selection and error of the previous one", async () => {
    const view = await openWithFilterSelectionAndError();

    await view.rerender({ process: { ...chrome, pid: 43 } });

    expect(screen.getByRole("textbox")).toHaveValue("");
    expect(screen.getByRole("checkbox", { name: "Select Tab A" })).not.toBeChecked();
    expect(screen.queryByRole("alert")).not.toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "AI Provider Settings" })).not.toBeInTheDocument();
  });

  it("keeps them when the same process is handed over again", async () => {
    const view = await openWithFilterSelectionAndError();

    await view.rerender({ process: { ...chrome, ram_mb: 256 } });

    expect(screen.getByRole("textbox")).toHaveValue("Tab A");
    expect(screen.getByRole("checkbox", { name: "Select Tab A" })).toBeChecked();
    expect(screen.getByRole("alert")).toBeInTheDocument();
  });
});
