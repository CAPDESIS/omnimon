import { cleanup, fireEvent, render, screen } from "@testing-library/svelte";
import { createRawSnippet } from "svelte";
import { afterEach, describe, expect, it, vi } from "vitest";
import ModalShell from "../ModalShell.svelte";

function modalBodySnippet() {
  return createRawSnippet(() => ({
    render: () => '<div data-testid="modal-inner"><h2 id="m-title">Title</h2></div>',
  }));
}

function modalWithButtonsSnippet() {
  return createRawSnippet(() => ({
    render: () => '<div><button data-testid="first">First</button><button data-testid="last">Last</button></div>',
  }));
}

describe("ModalShell single-close behavior", () => {
  afterEach(() => {
    cleanup();
  });

  it("fires onclose only once when mousedown and click both hit the backdrop", async () => {
    const onclose = vi.fn();
    render(ModalShell, {
      props: {
        titleId: "m-title",
        onclose,
        children: modalBodySnippet(),
      },
    });

    const backdrop = screen.getByRole("presentation");
    await fireEvent.mouseDown(backdrop);
    await fireEvent.click(backdrop);
    await fireEvent.keyDown(backdrop, { key: "Escape" });

    expect(onclose).toHaveBeenCalledTimes(1);
  });

  it("does not close when clicking inside the modal panel", async () => {
    const onclose = vi.fn();
    render(ModalShell, {
      props: {
        titleId: "m-title",
        onclose,
        children: modalBodySnippet(),
      },
    });

    const inner = screen.getByTestId("modal-inner");
    await fireEvent.mouseDown(inner);
    await fireEvent.click(inner);

    expect(onclose).not.toHaveBeenCalled();
  });

  it("traps Tab and Shift+Tab inside the modal", async () => {
    render(ModalShell, {
      props: { titleId: "m-title", children: modalWithButtonsSnippet() },
    });
    const first = screen.getByTestId("first");
    const last = screen.getByTestId("last");
    first.focus();
    await fireEvent.keyDown(last, { key: "Tab" });
    expect(document.activeElement).toBe(first);
    await fireEvent.keyDown(first, { key: "Tab", shiftKey: true });
    expect(document.activeElement).toBe(last);
  });

  it("solo responde a Escape el modal que recibió el foco", async () => {
    const lowerClose = vi.fn();
    const topClose = vi.fn();
    render(ModalShell, {
      props: { titleId: "lower-title", onclose: lowerClose, children: modalWithButtonsSnippet() },
    });
    render(ModalShell, {
      props: { titleId: "top-title", onclose: topClose, children: modalWithButtonsSnippet() },
    });

    const lastButton = screen.getAllByTestId("last")[1];
    await fireEvent.keyDown(lastButton, { key: "Escape" });

    expect(topClose).toHaveBeenCalledTimes(1);
    expect(lowerClose).not.toHaveBeenCalled();
  });

  it("respects closeOnBackdrop={false} and closeOnEscape={false}", async () => {
    const onclose = vi.fn();
    render(ModalShell, {
      props: {
        titleId: "m-title",
        closeOnBackdrop: false,
        closeOnEscape: false,
        onclose,
        children: modalBodySnippet(),
      },
    });

    const backdrop = screen.getByRole("presentation");
    await fireEvent.mouseDown(backdrop);
    await fireEvent.click(backdrop);
    await fireEvent.keyDown(backdrop, { key: "Escape" });

    expect(onclose).not.toHaveBeenCalled();
  });

  it("stops Escape from propagating to window handlers while closing (#297)", async () => {
    const onclose = vi.fn();
    const windowKeydown = vi.fn();
    window.addEventListener("keydown", windowKeydown);
    try {
      render(ModalShell, {
        props: { titleId: "m-title", onclose, children: modalWithButtonsSnippet() },
      });
      await fireEvent.keyDown(screen.getByTestId("last"), { key: "Escape" });
      expect(onclose).toHaveBeenCalledTimes(1);
      expect(windowKeydown).not.toHaveBeenCalled();
    } finally {
      window.removeEventListener("keydown", windowKeydown);
    }
  });

  it("lets Escape reach window handlers when closeOnEscape is false (#297)", async () => {
    const onclose = vi.fn();
    const windowKeydown = vi.fn();
    window.addEventListener("keydown", windowKeydown);
    try {
      render(ModalShell, {
        props: {
          titleId: "m-title",
          closeOnEscape: false,
          onclose,
          children: modalBodySnippet(),
        },
      });
      await fireEvent.keyDown(screen.getByRole("presentation"), { key: "Escape" });
      expect(onclose).not.toHaveBeenCalled();
      expect(windowKeydown).toHaveBeenCalled();
    } finally {
      window.removeEventListener("keydown", windowKeydown);
    }
  });

  it("does not take the focus back from a dialog opened meanwhile", () => {
    const trigger = document.createElement("button");
    const next = document.createElement("button");
    document.body.append(trigger, next);
    trigger.focus();
    try {
      const { unmount } = render(ModalShell, {
        props: { titleId: "m-title", children: modalWithButtonsSnippet() },
      });
      next.focus();
      unmount();
      expect(document.activeElement).toBe(next);
    } finally {
      trigger.remove();
      next.remove();
    }
  });

  it("moves focus into the modal on mount and restores it to the trigger on unmount (#344)", () => {
    const trigger = document.createElement("button");
    trigger.textContent = "Abrir modal";
    document.body.appendChild(trigger);
    trigger.focus();
    try {
      const { unmount } = render(ModalShell, {
        props: { titleId: "m-title", children: modalWithButtonsSnippet() },
      });
      expect(document.activeElement).toBe(screen.getByTestId("first"));
      unmount();
      expect(document.activeElement).toBe(trigger);
    } finally {
      trigger.remove();
    }
  });
});
