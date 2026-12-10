import { cleanup, fireEvent, render, screen } from "@testing-library/svelte";
import ThemeSelector from "../ThemeSelector.svelte";

describe("ThemeSelector", () => {
  afterEach(() => {
    cleanup();
  });

  it("exposes the trigger with the id the Settings label points to and ARIA state", async () => {
    render(ThemeSelector);
    const trigger = document.getElementById("theme-select") as HTMLButtonElement;
    expect(trigger).not.toBeNull();
    expect(trigger.getAttribute("aria-haspopup")).toBe("true");
    expect(trigger.getAttribute("aria-expanded")).toBe("false");
    await fireEvent.click(trigger);
    expect(trigger.getAttribute("aria-expanded")).toBe("true");
  });

  it("Escape closes only the dropdown and does not reach ancestor handlers", async () => {
    const ancestorKeydown = vi.fn();
    const host = document.createElement("div");
    host.addEventListener("keydown", ancestorKeydown);
    document.body.appendChild(host);
    render(ThemeSelector, { target: host });
    const trigger = document.getElementById("theme-select") as HTMLButtonElement;
    await fireEvent.click(trigger);
    expect(document.querySelector(".dropdown")).not.toBeNull();

    await fireEvent.keyDown(trigger, { key: "Escape" });
    expect(document.querySelector(".dropdown")).toBeNull();
    expect(ancestorKeydown).not.toHaveBeenCalled();

    // With the dropdown closed Escape propagates so Settings can close.
    await fireEvent.keyDown(trigger, { key: "Escape" });
    expect(ancestorKeydown).toHaveBeenCalledTimes(1);
    host.remove();
  });

  it("closes when the pointer goes down outside", async () => {
    render(ThemeSelector);
    await fireEvent.click(document.getElementById("theme-select") as HTMLButtonElement);
    expect(document.querySelector(".dropdown")).not.toBeNull();
    await fireEvent.pointerDown(document.body);
    expect(document.querySelector(".dropdown")).toBeNull();
  });
});
