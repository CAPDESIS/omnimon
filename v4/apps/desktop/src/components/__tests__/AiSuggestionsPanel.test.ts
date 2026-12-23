import { render, screen, fireEvent, cleanup } from "@testing-library/svelte";
import { readFileSync } from "node:fs";
import path from "node:path";
import { afterEach, describe, expect, it, vi } from "vitest";
import AiSuggestionsPanel from "../AiSuggestionsPanel.svelte";
import LazyLoadError from "../LazyLoadError.svelte";

afterEach(cleanup);

const handlers = () => ({
  oninspect: vi.fn(),
  onretry: vi.fn(),
  onopensettings: vi.fn(),
  ondismiss: vi.fn(),
});

describe("AiSuggestionsPanel", () => {
  it("renders nothing when there are no suggestions and no error", () => {
    const { container } = render(AiSuggestionsPanel, { props: { suggestions: [], error: null, ...handlers() } });
    expect(container.querySelector(".ai-suggestions")).toBeNull();
  });

  it("lists suggestions and inspects the chosen process", async () => {
    const h = handlers();
    const { container } = render(AiSuggestionsPanel, {
      props: { suggestions: [{ pid: 42, name: "Slack", reason: "Idle with 2 GB" }], error: null, ...h },
    });
    expect(screen.getByText("Slack")).toBeInTheDocument();
    expect(screen.getByText("Idle with 2 GB")).toBeInTheDocument();

    // UI rule: never attenuate text with opacity < 1, use solid theme
    // color tokens instead (#370). --fg-muted is not enough here: on the
    // dark card (#71717a on #161618) it stays below 4.5:1. happy-dom does not cascade component
    // <style> into getComputedStyle (verified: pre-fix computed opacity
    // is ""), so the contract is asserted on the shipped stylesheet,
    // with the rendered elements as behavioral anchor.
    expect(container.querySelector(".ai-suggestion-pid")).not.toBeNull();
    expect(container.querySelector(".ai-suggestion-reason")).not.toBeNull();

    const source = readFileSync(
      path.resolve(__dirname, "..", "AiSuggestionsPanel.svelte"),
      "utf8",
    );
    const subOpacityValues = [...source.matchAll(/opacity\s*:\s*([0-9.]+)/g)].map((m) =>
      Number.parseFloat(m[1]),
    );
    expect(subOpacityValues.filter((v) => v < 1)).toEqual([]);

    const pidRule = source.match(/\.ai-suggestion-pid\s*\{([^}]*)\}/)?.[1] ?? "";
    const reasonRule = source.match(/\.ai-suggestion-reason\s*\{([^}]*)\}/)?.[1] ?? "";
    expect(pidRule).toContain("color: var(--text-secondary)");
    expect(reasonRule).toContain("color: var(--text-secondary)");
    await fireEvent.click(screen.getByText("Inspect"));
    expect(h.oninspect).toHaveBeenCalledWith(42);
  });

  it("shows the error with retry, settings and dismiss actions", async () => {
    const h = handlers();
    render(AiSuggestionsPanel, { props: { suggestions: [], error: "No API key", ...h } });
    expect(screen.getByRole("alert")).toHaveTextContent("No API key");
    await fireEvent.click(screen.getByText("Retry"));
    await fireEvent.click(screen.getByText("AI Provider Settings"));
    await fireEvent.click(screen.getByText("Dismiss"));
    expect(h.onretry).toHaveBeenCalled();
    expect(h.onopensettings).toHaveBeenCalled();
    expect(h.ondismiss).toHaveBeenCalled();
  });
});

describe("LazyLoadError", () => {
  it("shows the load error and a retry button instead of an endless skeleton", async () => {
    const onretry = vi.fn();
    render(LazyLoadError, { props: { onretry } });
    expect(screen.getByRole("alert")).toHaveTextContent("Failed to load component");
    await fireEvent.click(screen.getByText("Retry"));
    expect(onretry).toHaveBeenCalledOnce();
  });
});
