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
});
