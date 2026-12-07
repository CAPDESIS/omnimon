import { cleanup, fireEvent, render, screen } from "@testing-library/svelte";
import { tick } from "svelte";

import ConfirmDialog from "../ConfirmDialog.svelte";

const { mockConfirmDialogState, mockResolveConfirmDialog } = vi.hoisted(() => {
  const { writable } = require("svelte/store") as typeof import("svelte/store");
  type ConfirmItem = { label: string; detail?: string; icon?: string | null };
  return {
    mockConfirmDialogState: writable({
      open: false,
      message: "",
      items: [] as ConfirmItem[],
      resolve: null,
      onAskAi: undefined as (() => void) | undefined,
    }),
    mockResolveConfirmDialog: vi.fn(),
  };
});

vi.mock("../../lib/confirm", () => ({
  confirmDialogState: mockConfirmDialogState,
  resolveConfirmDialog: mockResolveConfirmDialog,
}));

describe("ConfirmDialog", () => {
  afterEach(() => {
    cleanup();
  });

  beforeEach(() => {
    mockConfirmDialogState.set({
      open: true,
      message: "Delete process Chrome?",
      items: [],
      resolve: null,
      onAskAi: undefined,
    });
    mockResolveConfirmDialog.mockClear();
  });

  it("renderiza con titulo y mensaje", () => {
    render(ConfirmDialog);

    expect(screen.getByRole("alertdialog")).toBeInTheDocument();
    expect(screen.getByText("Delete process Chrome?")).toBeInTheDocument();
    expect(screen.getByText("Yes")).toBeInTheDocument();
    expect(screen.getByText("No")).toBeInTheDocument();
  });

  it("llama onConfirm al aceptar", async () => {
    render(ConfirmDialog);

    await fireEvent.click(screen.getByText("Yes"));

    expect(mockResolveConfirmDialog).toHaveBeenCalledWith(true);
  });

  it("llama onCancel al cancelar", async () => {
    render(ConfirmDialog);

    await fireEvent.click(screen.getByText("No"));

    expect(mockResolveConfirmDialog).toHaveBeenCalledWith(false);
  });

  it("se cierra con Escape", async () => {
    render(ConfirmDialog);

    await fireEvent.keyDown(screen.getByRole("alertdialog"), { key: "Escape" });

    expect(mockResolveConfirmDialog).toHaveBeenCalledWith(false);
  });

  it("no convierte cualquier Enter en una confirmación afirmativa", async () => {
    render(ConfirmDialog);
    await fireEvent.keyDown(window, { key: "Enter" });
    expect(mockResolveConfirmDialog).not.toHaveBeenCalled();
  });

  it("mantiene la acción propia de Ask AI", async () => {
    const onAskAi = vi.fn();
    mockConfirmDialogState.set({
      open: true,
      message: "Delete process Chrome?",
      items: [],
      resolve: null,
      onAskAi,
    });
    render(ConfirmDialog);

    await fireEvent.click(screen.getByRole("button", { name: /ask ai first/i }));

    expect(mockResolveConfirmDialog).toHaveBeenCalledWith(false);
    expect(onAskAi).toHaveBeenCalledTimes(1);
  });

  it("pone el foco inicial en No y lo restaura al cerrar", async () => {
    const opener = document.createElement("button");
    document.body.append(opener);
    opener.focus();
    const { unmount } = render(ConfirmDialog);

    expect(document.activeElement).toBe(screen.getByText("No").closest("button"));
    await fireEvent.click(screen.getByText("No"));
    mockConfirmDialogState.set({ open: false, message: "", items: [], resolve: null, onAskAi: undefined });
    await tick();
    expect(document.activeElement).toBe(opener);
    unmount();
    opener.remove();
  });

  it("no confirma con Enter cuando el foco está fuera del diálogo", async () => {
    const outside = document.createElement("button");
    document.body.append(outside);
    outside.focus();
    render(ConfirmDialog);

    await fireEvent.keyDown(window, { key: "Enter" });

    expect(mockResolveConfirmDialog).not.toHaveBeenCalled();
    outside.remove();
  });

  it("muestra lista de procesos cuando hay items", () => {
    mockConfirmDialogState.set({
      open: true,
      message: "Kill 2 processes?",
      items: [
        { label: "Chrome", detail: "PID 1234 · 5.2% CPU · 300 MB", icon: null },
        { label: "Firefox", detail: "PID 5678 · 3.1% CPU · 200 MB", icon: null },
      ],
      resolve: null,
      onAskAi: undefined,
    });

    render(ConfirmDialog);

    expect(screen.getByText("Kill 2 processes?")).toBeInTheDocument();
    expect(screen.getByText("Chrome")).toBeInTheDocument();
    expect(screen.getByText("Firefox")).toBeInTheDocument();
    expect(screen.getByText("PID 1234 · 5.2% CPU · 300 MB")).toBeInTheDocument();
    expect(screen.getByText("PID 5678 · 3.1% CPU · 200 MB")).toBeInTheDocument();
  });

  it("no muestra lista cuando items esta vacio", () => {
    render(ConfirmDialog);

    expect(screen.queryByRole("list")).not.toBeInTheDocument();
  });
});
