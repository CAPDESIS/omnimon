import { cleanup, fireEvent, render, screen } from "@testing-library/svelte";
import { tick } from "svelte";

import ConfirmDialog from "../ConfirmDialog.svelte";
import { confirmAction, resolveConfirmDialog } from "../../lib/confirm";

// Same behavior as the real function, only counted.
vi.mock("../../lib/confirm", async (importOriginal) => {
  const actual = await importOriginal<typeof import("../../lib/confirm")>();
  return { ...actual, resolveConfirmDialog: vi.fn(actual.resolveConfirmDialog) };
});

const dialog = () => screen.getByRole("alertdialog");

const dismissals: [string, () => Promise<void>][] = [
  ["Escape", async () => void (await fireEvent.keyDown(dialog(), { key: "Escape" }))],
  [
    "a backdrop click",
    async () => {
      const backdrop = dialog().parentElement!;
      await fireEvent.mouseDown(backdrop);
      await fireEvent.click(backdrop);
    },
  ],
];

// The real store is used here: the next question arrives while the previous
// dialog is still fading out, and Svelte brings that same dialog back.
describe("ConfirmDialog reopened while it is closing", () => {
  afterEach(() => {
    resolveConfirmDialog(false);
    cleanup();
  });

  it.each(dismissals)("still closes with %s", async (_name, dismiss) => {
    vi.mocked(resolveConfirmDialog).mockClear();
    render(ConfirmDialog);
    const first = confirmAction("Close the first one?");
    await tick();
    const panel = dialog();
    await dismiss();
    await expect(first).resolves.toBe(false);

    let answer: boolean | undefined;
    void confirmAction("Close the second one?").then((value) => (answer = value));
    await tick();
    expect(dialog()).toBe(panel);
    expect(panel).toHaveTextContent("Close the second one?");

    await dismiss();

    expect(answer).toBe(false);
    // Still one close per question, although a backdrop click raises two events.
    expect(resolveConfirmDialog).toHaveBeenCalledTimes(2);
  });
});
