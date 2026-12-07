import { describe, expect, it } from "vitest";
import { shouldKillSelectedFromKeydown } from "../keyboardShortcuts";

function keydown(key: string, target: Element): KeyboardEvent {
  const event = new KeyboardEvent("keydown", { key });
  Object.defineProperty(event, "target", { value: target });
  return event;
}

describe("global delete shortcut", () => {
  it("runs only when the process table has focus and no modal is open", () => {
    const table = document.createElement("div");
    table.className = "table-wrap";
    const row = document.createElement("button");
    table.append(row);
    document.body.append(table);

    expect(shouldKillSelectedFromKeydown(keydown("Backspace", row))).toBe(true);
    expect(shouldKillSelectedFromKeydown(keydown("Delete", row))).toBe(true);
    expect(shouldKillSelectedFromKeydown(keydown("Enter", row))).toBe(false);

    const modal = document.createElement("div");
    modal.setAttribute("aria-modal", "true");
    document.body.append(modal);
    expect(shouldKillSelectedFromKeydown(keydown("Backspace", row))).toBe(false);
    modal.remove();

    const outside = document.createElement("button");
    document.body.append(outside);
    expect(shouldKillSelectedFromKeydown(keydown("Delete", outside))).toBe(false);
    table.remove();
    outside.remove();
  });

  it("does not intercept editable controls", () => {
    for (const tag of ["input", "textarea", "select"]) {
      const control = document.createElement(tag);
      const table = document.createElement("div");
      table.className = "table-wrap";
      table.append(control);
      document.body.append(table);
      expect(shouldKillSelectedFromKeydown(keydown("Delete", control))).toBe(false);
      table.remove();
    }
  });
});
