import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/svelte";
import { readFileSync } from "node:fs";
import path from "node:path";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";

import ZombieKiller from "../ZombieKiller.svelte";
import { confirmAction } from "../../lib/confirm";
import enLocale from "../../locales/en.json";
import esLocale from "../../locales/es.json";

vi.mock("../../lib/confirm", () => ({
  confirmAction: vi.fn(() => Promise.resolve(true)),
}));

type ZombieCandidate = {
  pid: number;
  name: string;
  execName: string;
  exePath: string | null;
  cpuPct: number;
  memoryBytes: number;
  ageSecs: number;
  reason: "cpu_sustained" | "ram_sustained" | "cpu_and_ram_sustained";
  startTime: number;
};

type ZombieKillerConfig = {
  enabled: boolean;
  cpuThresholdPct: number;
  ramThresholdBytes: number;
  minUptimeSecs: number;
  sustainedSecs: number;
  autoKill: boolean;
  neverKill: string[];
};

const mockInvoke = vi.mocked(invoke);
const mockListen = vi.mocked(listen);
const { mockConfirmAction } = vi.hoisted(() => ({
  mockConfirmAction: vi.fn(async () => true),
}));

vi.mock("../../lib/confirm", () => ({
  confirmAction: mockConfirmAction,
}));

function baseConfig(): ZombieKillerConfig {
  return {
    enabled: true,
    cpuThresholdPct: 50,
    ramThresholdBytes: 0,
    minUptimeSecs: 7 * 24 * 60 * 60,
    sustainedSecs: 3600,
    autoKill: false,
    neverKill: [],
  };
}

function makeCandidate(overrides: Partial<ZombieCandidate> = {}): ZombieCandidate {
  return {
    pid: 1337,
    name: "adobe",
    execName: "adobe",
    exePath: null,
    cpuPct: 107.7,
    memoryBytes: 50_000_000,
    ageSecs: 30 * 24 * 60 * 60,
    reason: "cpu_sustained",
    startTime: 1_700_000_000,
    ...overrides,
  };
}

describe("ZombieKiller", () => {
  let config: ZombieKillerConfig;
  let zombies: ZombieCandidate[];

  afterEach(() => {
    cleanup();
  });

  beforeEach(() => {
    config = baseConfig();
    zombies = [];
    vi.mocked(confirmAction).mockReset();
    vi.mocked(confirmAction).mockResolvedValue(true);

    mockInvoke.mockReset();
    mockConfirmAction.mockReset();
    mockConfirmAction.mockResolvedValue(true);
    mockInvoke.mockImplementation(async (command, payload) => {
      if (command === "get_zombie_killer_config") return { ...config };
      if (command === "list_zombie_candidates") return [...zombies];
      if (command === "set_zombie_killer_config") {
        config = { ...(payload as { config: ZombieKillerConfig }).config };
        return undefined;
      }
      if (command === "kill_zombie") {
        const { pid, startTime } = payload as { pid: number; startTime: number };
        zombies = zombies.filter((z) => !(z.pid === pid && z.startTime === startTime));
        return { pid, processName: "x", killed: true };
      }
      if (command === "kill_all_zombies") {
        const targets = (payload as { targets?: Array<{ pid: number; startTime: number }> } | undefined)
          ?.targets;
        const pool = targets
          ? zombies.filter((z) =>
              targets.some((t) => t.pid === z.pid && t.startTime === z.startTime),
            )
          : zombies;
        const killed = pool.map((z) => ({
          pid: z.pid,
          processName: z.name,
          killed: true,
        }));
        zombies = targets ? zombies.filter((z) => !pool.includes(z)) : [];
        return killed;
      }
      throw new Error(`Unexpected command: ${String(command)}`);
    });

    mockListen.mockReset();
    mockListen.mockImplementation(async () => () => {});
  });

  it("carga configuración y lista al montar", async () => {
    render(ZombieKiller, { props: { onclose: vi.fn() } });

    await waitFor(() => {
      expect(mockInvoke).toHaveBeenCalledWith("get_zombie_killer_config");
      expect(mockInvoke).toHaveBeenCalledWith("list_zombie_candidates");
      expect(screen.getByText(/Detected processes \(0\)/)).toBeInTheDocument();
    });

    expect(screen.getByText("Zombie Killer")).toBeInTheDocument();
  });

  it("muestra empty state cuando no hay zombies", async () => {
    render(ZombieKiller, { props: { onclose: vi.fn() } });

    await waitFor(() => {
      expect(screen.getByText("No zombies")).toBeInTheDocument();
    });
  });

  it("renderiza un candidato y permite matarlo", async () => {
    zombies = [makeCandidate({ pid: 5377, name: "AdobeIPCBroker" })];

    render(ZombieKiller, { props: { onclose: vi.fn() } });

    await waitFor(() => {
      expect(screen.getByText("AdobeIPCBroker")).toBeInTheDocument();
      expect(screen.getByText("PID 5377")).toBeInTheDocument();
      expect(screen.getByText("Sustained high CPU")).toBeInTheDocument();
    });

    await fireEvent.click(screen.getByRole("button", { name: /^Kill$/ }));

    await waitFor(() => {
      expect(mockInvoke).toHaveBeenCalledWith("kill_zombie", {
        pid: 5377,
        startTime: 1_700_000_000,
      });
      expect(screen.queryByText("AdobeIPCBroker")).not.toBeInTheDocument();
    });
  });

  it("botón 'Matar todos' despacha kill_all_zombies", async () => {
    zombies = [
      makeCandidate({ pid: 100, name: "proc-a" }),
      makeCandidate({ pid: 200, name: "proc-b" }),
    ];

    render(ZombieKiller, { props: { onclose: vi.fn() } });

    await waitFor(() => {
      expect(screen.getByText(/Detected processes \(2\)/)).toBeInTheDocument();
    });

    await fireEvent.click(screen.getByRole("button", { name: /Kill all/ }));

    await waitFor(() => {
      expect(mockInvoke).toHaveBeenCalledWith("kill_all_zombies", {
        targets: [
          { pid: 100, startTime: 1_700_000_000 },
          { pid: 200, startTime: 1_700_000_000 },
        ],
      });
      expect(screen.queryByText("proc-a")).not.toBeInTheDocument();
      expect(screen.queryByText("proc-b")).not.toBeInTheDocument();
    });
  });

  it("mantiene candidatos fallidos tras kill_all parcial y exige confirmación para autoKill (#185)", async () => {
    zombies = [
      makeCandidate({ pid: 100, name: "proc-a" }),
      makeCandidate({ pid: 200, name: "proc-b" }),
    ];
    mockInvoke.mockImplementation(async (command) => {
      if (command === "get_zombie_killer_config") return { ...config };
      if (command === "list_zombie_candidates") return [...zombies];
      if (command === "kill_all_zombies") {
        // Only pid 100 succeeded; pid 200 failed on backend.
        return [{ pid: 100, processName: "proc-a", killed: true }];
      }
      return undefined;
    });

    render(ZombieKiller, { props: { onclose: vi.fn() } });
    await waitFor(() => {
      expect(screen.getByText("proc-b")).toBeInTheDocument();
    });

    await fireEvent.click(screen.getByRole("button", { name: /Kill all/ }));
    await waitFor(() => {
      expect(screen.queryByText("proc-a")).not.toBeInTheDocument();
      expect(screen.getByText("proc-b")).toBeInTheDocument();
      expect(screen.getByRole("alert")).toBeInTheDocument();
    });

    // autoKill requires confirmation: rejecting leaves it unchecked.
    mockConfirmAction.mockResolvedValueOnce(false);
    const autoKillCheckbox = screen.getByLabelText(/Auto-kill/i) as HTMLInputElement;
    await fireEvent.click(autoKillCheckbox);
    await waitFor(() => {
      expect(mockConfirmAction).toHaveBeenCalled();
    });
    expect(autoKillCheckbox.checked).toBe(false);
  });

  it("guarda configuración con clamps aplicados", async () => {
    render(ZombieKiller, { props: { onclose: vi.fn() } });

    await waitFor(() => {
      expect(screen.getByText("Configuration")).toBeInTheDocument();
    });

    await fireEvent.click(screen.getByRole("button", { name: /Save configuration/ }));

    await waitFor(() => {
      expect(mockInvoke).toHaveBeenCalledWith(
        "set_zombie_killer_config",
        expect.objectContaining({
          config: expect.objectContaining({
            enabled: true,
            autoKill: false,
            cpuThresholdPct: 50,
            minUptimeSecs: 7 * 24 * 60 * 60,
            sustainedSecs: 3600,
          }),
        }),
      );
    });
  });

  it("se suscribe al evento zombie-killer-update", async () => {
    render(ZombieKiller, { props: { onclose: vi.fn() } });

    await waitFor(() => {
      expect(mockListen).toHaveBeenCalledWith("zombie-killer-update", expect.any(Function));
    });
  });

  it("formatea memoria y uptime en los diferentes tramos (KB/MB/GB, d/h/m)", async () => {
    zombies = [
      makeCandidate({
        pid: 1,
        name: "small",
        memoryBytes: 500, // bytes branch
        ageSecs: 45 * 60, // minutes branch: 45m
        reason: "ram_sustained",
      }),
      makeCandidate({
        pid: 2,
        name: "kilobytes",
        memoryBytes: 500 * 1024, // KB branch
        ageSecs: 2 * 3600, // hours branch: 2h
        reason: "cpu_and_ram_sustained",
      }),
      makeCandidate({
        pid: 3,
        name: "gigabytes",
        memoryBytes: 2 * 1_073_741_824, // GB branch
        ageSecs: 5 * 24 * 3600, // days branch: 5d 0h
        reason: "cpu_sustained",
      }),
    ];

    render(ZombieKiller, { props: { onclose: vi.fn() } });

    await waitFor(() => {
      expect(screen.getByText("small")).toBeInTheDocument();
      expect(screen.getByText("kilobytes")).toBeInTheDocument();
      expect(screen.getByText("gigabytes")).toBeInTheDocument();
    });

    // Each size and age formatter branch should have been exercised.
    expect(screen.getByText(/500 B/)).toBeInTheDocument();
    expect(screen.getByText(/KB/)).toBeInTheDocument();
    expect(screen.getByText(/GB/)).toBeInTheDocument();
    expect(screen.getByText(/Age 45m/)).toBeInTheDocument();
    expect(screen.getByText(/Age 2h$/)).toBeInTheDocument();
    expect(screen.getByText(/Age 5d 0h/)).toBeInTheDocument();
    // Reason labels: two of the three are unique strings; the third
    // ("Sustained high CPU") is a prefix of "Sustained high CPU + RAM",
    // so check its count rather than uniqueness.
    expect(screen.getByText("Sustained high RAM")).toBeInTheDocument();
    expect(screen.getByText("Sustained high CPU and RAM")).toBeInTheDocument();
    expect(screen.getByText("Sustained high CPU")).toBeInTheDocument();
  });

  it("muestra error cuando kill_zombie falla y conserva el candidato", async () => {
    zombies = [makeCandidate({ pid: 77, name: "stuck" })];
    mockInvoke.mockImplementation(async (command) => {
      if (command === "get_zombie_killer_config") return { ...config };
      if (command === "list_zombie_candidates") return [...zombies];
      if (command === "kill_zombie") throw new Error("perms denied");
      return undefined;
    });

    render(ZombieKiller, { props: { onclose: vi.fn() } });

    await waitFor(() => {
      expect(screen.getByText("stuck")).toBeInTheDocument();
    });

    await fireEvent.click(screen.getByRole("button", { name: /^Kill$/ }));

    await waitFor(() => {
      expect(screen.getByRole("alert").textContent).toMatch(/perms denied/);
    });
    // Candidate should still be listed because the kill failed.
    expect(screen.getByText("stuck")).toBeInTheDocument();
  });

  it("muestra error cuando kill_all_zombies falla", async () => {
    zombies = [makeCandidate({ pid: 1, name: "a" })];
    mockInvoke.mockImplementation(async (command) => {
      if (command === "get_zombie_killer_config") return { ...config };
      if (command === "list_zombie_candidates") return [...zombies];
      if (command === "kill_all_zombies") throw new Error("all failed");
      return undefined;
    });

    render(ZombieKiller, { props: { onclose: vi.fn() } });

    await waitFor(() => {
      expect(screen.getByText(/Detected processes \(1\)/)).toBeInTheDocument();
    });

    await fireEvent.click(screen.getByRole("button", { name: /Kill all/ }));

    await waitFor(() => {
      expect(screen.getByRole("alert").textContent).toMatch(/all failed/);
    });
  });

  it("ignora entradas duplicadas en la blocklist y agrega con Enter", async () => {
    render(ZombieKiller, { props: { onclose: vi.fn() } });

    await waitFor(() => {
      expect(screen.getByText(/Never kill/)).toBeInTheDocument();
    });

    const input = screen.getByPlaceholderText(/AdobePremierePro/) as HTMLInputElement;

    // Add via Enter key — exercises the onkeydown branch.
    await fireEvent.input(input, { target: { value: "OBS" } });
    await fireEvent.keyDown(input, { key: "Enter" });
    await waitFor(() => {
      expect(screen.getByText("OBS")).toBeInTheDocument();
    });

    // Duplicate (case-insensitive) is dropped silently.
    await fireEvent.input(input, { target: { value: "obs" } });
    await fireEvent.keyDown(input, { key: "Enter" });
    expect(screen.getAllByText(/obs/i).length).toBeLessThan(3);

    // Empty trimmed entry is also ignored.
    await fireEvent.input(input, { target: { value: "   " } });
    await fireEvent.keyDown(input, { key: "Enter" });
    expect(input.value).toBe("   ");
  });

  it("agrega y quita entradas de la blocklist 'nunca matar'", async () => {
    render(ZombieKiller, { props: { onclose: vi.fn() } });

    await waitFor(() => {
      expect(screen.getByText(/Never kill/)).toBeInTheDocument();
    });

    const input = screen.getByPlaceholderText(/AdobePremierePro/) as HTMLInputElement;
    await fireEvent.input(input, { target: { value: "FinalCutPro" } });
    await fireEvent.click(screen.getByRole("button", { name: /^Add$/ }));

    await waitFor(() => {
      expect(screen.getByText("FinalCutPro")).toBeInTheDocument();
    });

    await fireEvent.click(screen.getByRole("button", { name: /Remove FinalCutPro/ }));

    await waitFor(() => {
      expect(screen.queryByText("FinalCutPro")).not.toBeInTheDocument();
    });
  });
  it("bloquea doble envio de kill_zombie y kill_all_zombies mientras estan en vuelo", async () => {
    zombies = [
      makeCandidate({ pid: 501, name: "zombie-one" }),
      makeCandidate({ pid: 502, name: "zombie-two" }),
    ];
    let resolveKillOne!: (v: unknown) => void;
    let resolveKillAll!: (v: unknown) => void;

    mockInvoke.mockImplementation((command) => {
      if (command === "get_zombie_killer_config") return Promise.resolve({ ...config });
      if (command === "list_zombie_candidates") return Promise.resolve([...zombies]);
      if (command === "kill_zombie") {
        return new Promise((res) => { resolveKillOne = res; });
      }
      if (command === "kill_all_zombies") {
        return new Promise((res) => { resolveKillAll = res; });
      }
      return Promise.resolve(undefined);
    });

    render(ZombieKiller, { props: { onclose: vi.fn() } });

    const killBtns = await screen.findAllByRole("button", { name: /^Kill$/ });
    killBtns[0].click();
    killBtns[0].click();

    await waitFor(() => {
      expect(mockInvoke.mock.calls.filter((c) => c[0] === "kill_zombie")).toHaveLength(1);
      expect(killBtns[0]).toBeDisabled();
    });

    resolveKillOne({ pid: 501, processName: "zombie-one", killed: true });
    await waitFor(() => expect(screen.queryByText("zombie-one")).not.toBeInTheDocument());

    const killAllBtn = screen.getByRole("button", { name: /Kill all/ });
    killAllBtn.click();
    killAllBtn.click();

    await waitFor(() => {
      expect(mockInvoke.mock.calls.filter((c) => c[0] === "kill_all_zombies")).toHaveLength(1);
      expect(killAllBtn).toBeDisabled();
    });

    resolveKillAll([{ pid: 502, processName: "zombie-two", killed: true }]);
    await waitFor(() => expect(screen.queryByText("zombie-two")).not.toBeInTheDocument());
  });

  it("muestra error visible cuando falla la suscripcion a zombie-killer-update", async () => {
    const mockListen = vi.mocked((await import("@tauri-apps/api/event")).listen);
    mockListen.mockRejectedValueOnce(new Error("event bus unavailable"));

    render(ZombieKiller, { props: { onclose: vi.fn() } });

    await waitFor(() => {
      expect(screen.getByRole("alert").textContent).toMatch(/event bus unavailable/);
    });
  });
  it("no envia kill_zombie si el usuario cancela la confirmacion", async () => {
    zombies = [makeCandidate({ pid: 4242, name: "adobe" })];
    vi.mocked(confirmAction).mockResolvedValue(false);
    render(ZombieKiller, { props: { onclose: () => {} } });

    const killBtn = await screen.findByRole("button", { name: /^Kill$/ });
    await fireEvent.click(killBtn);

    await waitFor(() => expect(vi.mocked(confirmAction)).toHaveBeenCalledTimes(1));
    expect(mockInvoke).not.toHaveBeenCalledWith("kill_zombie", expect.anything());
  });

  it("no envia kill_all_zombies si el usuario cancela la confirmacion", async () => {
    zombies = [makeCandidate({ pid: 4242 }), makeCandidate({ pid: 4243, startTime: 1_700_000_001 })];
    vi.mocked(confirmAction).mockResolvedValue(false);
    render(ZombieKiller, { props: { onclose: () => {} } });

    const killAllBtn = await screen.findByRole("button", { name: /Kill all/ });
    await fireEvent.click(killAllBtn);

    await waitFor(() => expect(vi.mocked(confirmAction)).toHaveBeenCalledTimes(1));
    expect(mockInvoke.mock.calls.map(([command]) => command)).not.toContain("kill_all_zombies");
  });

  it("uses valid en/es locale keys across modified Wave 2 Svelte components", () => {
    const hasKey = (localeObj: Record<string, unknown>, key: string): boolean => {
      let cur: unknown = localeObj;
      for (const part of key.split(".")) {
        if (!cur || typeof cur !== "object" || !(part in cur)) return false;
        cur = (cur as Record<string, unknown>)[part];
      }
      return typeof cur === "string";
    };

    const components = [
      "Automations.svelte",
      "ConnectionsTable.svelte",
      "ProcessDetailsModal.svelte",
      "ProfileSettings.svelte",
      "ZombieKiller.svelte",
    ];
    const missing: string[] = [];
    for (const file of components) {
      const source = readFileSync(path.resolve(__dirname, "..", file), "utf8");
      for (const match of source.matchAll(/\bt\(\s*["']([a-zA-Z0-9_.]+)["']/g)) {
        const key = match[1];
        if (!hasKey(enLocale as Record<string, unknown>, key) || !hasKey(esLocale as Record<string, unknown>, key)) {
          missing.push(`${file}:${key}`);
        }
      }
    }
    expect(missing).toEqual([]);
  });

  it("etiqueta accesible en el input de blocklist (#366)", async () => {
    zombies = [makeCandidate({ pid: 100, name: "proc-a" })];
    render(ZombieKiller, { props: { onclose: vi.fn() } });

    await waitFor(() => {
      expect(screen.getByLabelText("Never kill (by name):")).toBeInTheDocument();
    });
  });

  it("usa copy singular al confirmar kill-all con un solo zombie (#297)", async () => {
    zombies = [makeCandidate({ pid: 100, name: "proc-a" })];
    render(ZombieKiller, { props: { onclose: vi.fn() } });

    await waitFor(() => {
      expect(screen.getByText("proc-a")).toBeInTheDocument();
    });

    await fireEvent.click(screen.getByRole("button", { name: /Kill all/ }));

    await waitFor(() => expect(mockConfirmAction).toHaveBeenCalled());
    const message = (mockConfirmAction.mock.calls[0] as unknown[])[0] as string;
    expect(message).toBe(enLocale.processes.confirmKillSelectedSingle);
    expect(message).not.toContain("1 processes");
  });

  it("kill-all actúa solo sobre el conjunto confirmado aunque la lista cambie durante el diálogo (#297)", async () => {
    zombies = [
      makeCandidate({ pid: 100, name: "proc-a", startTime: 1_700_000_000 }),
      makeCandidate({ pid: 200, name: "proc-b", startTime: 1_700_000_100 }),
    ];
    // The backend list grows while the confirm dialog is open.
    mockConfirmAction.mockImplementation(async () => {
      zombies = [
        ...zombies,
        makeCandidate({ pid: 300, name: "proc-c", startTime: 1_700_000_200 }),
      ];
      return true;
    });

    render(ZombieKiller, { props: { onclose: vi.fn() } });

    await waitFor(() => {
      expect(screen.getByText(/Detected processes \(2\)/)).toBeInTheDocument();
    });

    await fireEvent.click(screen.getByRole("button", { name: /Kill all/ }));

    await waitFor(() => {
      expect(mockInvoke).toHaveBeenCalledWith("kill_all_zombies", {
        targets: [
          { pid: 100, startTime: 1_700_000_000 },
          { pid: 200, startTime: 1_700_000_100 },
        ],
      });
    });
  });

  it("does not report a failure for a zombie that appeared during the dialog (#297)", async () => {
    zombies = [makeCandidate({ pid: 100, name: "proc-a" })];
    let pushUpdate: ((list: ZombieCandidate[]) => void) | undefined;
    mockListen.mockImplementation(async (_event, handler) => {
      pushUpdate = (list) => handler({ event: "zombie-killer-update", id: 1, payload: list } as never);
      return () => {};
    });
    mockConfirmAction.mockImplementation(async () => {
      zombies = [...zombies, makeCandidate({ pid: 300, name: "proc-c", startTime: 1_700_000_200 })];
      pushUpdate?.([...zombies]);
      return true;
    });

    render(ZombieKiller, { props: { onclose: vi.fn() } });
    await screen.findByText("proc-a");
    await waitFor(() => expect(pushUpdate).toBeDefined());

    await fireEvent.click(screen.getByRole("button", { name: /Kill all/ }));

    await waitFor(() => expect(screen.queryByText("proc-a")).not.toBeInTheDocument());
    expect(screen.getByText("proc-c")).toBeInTheDocument();
    expect(screen.queryByRole("alert")).not.toBeInTheDocument();
  });

  it("moves focus into the dialog on mount and restores focus to the trigger on unmount (#344)", async () => {
    const trigger = document.createElement("button");
    trigger.textContent = "Open Zombie Killer";
    document.body.appendChild(trigger);
    trigger.focus();
    try {
      const { unmount } = render(ZombieKiller, { props: { onclose: vi.fn() } });
      const dialog = await screen.findByRole("dialog");
      expect(dialog.contains(document.activeElement)).toBe(true);
      unmount();
      expect(document.activeElement).toBe(trigger);
    } finally {
      trigger.remove();
    }
  });

  it("traps Tab and Shift+Tab inside the dialog (#344)", async () => {
    render(ZombieKiller, { props: { onclose: vi.fn() } });
    const dialog = await screen.findByRole("dialog");
    await waitFor(() => expect(dialog.querySelector(".zk-grid")).not.toBeNull());
    const focusables = Array.from(
      dialog.querySelectorAll<HTMLElement>(
        'button, [href], input, select, textarea, [tabindex]:not([tabindex="-1"])',
      ),
    ).filter((el) => !el.hasAttribute("disabled") && el.tabIndex >= 0);
    expect(focusables.length).toBeGreaterThanOrEqual(2);
    const first = focusables[0];
    const last = focusables[focusables.length - 1];

    last.focus();
    const tabEvent = new KeyboardEvent("keydown", { key: "Tab", bubbles: true, cancelable: true });
    last.dispatchEvent(tabEvent);
    expect(tabEvent.defaultPrevented).toBe(true);
    expect(document.activeElement).toBe(first);

    first.focus();
    const shiftTabEvent = new KeyboardEvent("keydown", {
      key: "Tab",
      shiftKey: true,
      bubbles: true,
      cancelable: true,
    });
    first.dispatchEvent(shiftTabEvent);
    expect(shiftTabEvent.defaultPrevented).toBe(true);
    expect(document.activeElement).toBe(last);
  });

  it("closes on Escape from a form input and restores focus to the trigger (#344)", async () => {
    const onclose = vi.fn();
    const trigger = document.createElement("button");
    trigger.textContent = "Open Zombie Killer";
    document.body.appendChild(trigger);
    trigger.focus();
    try {
      const { unmount } = render(ZombieKiller, { props: { onclose } });
      const dialog = await screen.findByRole("dialog");
      await waitFor(() => expect(dialog.querySelector(".zk-grid")).not.toBeNull());
      const input = dialog.querySelector<HTMLInputElement>('input[type="number"]');
      expect(input).not.toBeNull();
      input!.focus();
      await fireEvent.keyDown(input!, { key: "Escape" });
      expect(onclose).toHaveBeenCalledTimes(1);
      unmount();
      expect(document.activeElement).toBe(trigger);
    } finally {
      trigger.remove();
    }
  });
});
