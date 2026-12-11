import { render, screen, fireEvent, cleanup } from "@testing-library/svelte";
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
    render(AiSuggestionsPanel, {
      props: { suggestions: [{ pid: 42, name: "Slack", reason: "Idle with 2 GB" }], error: null, ...h },
    });
    expect(screen.getByText("Slack")).toBeInTheDocument();
    expect(screen.getByText("Idle with 2 GB")).toBeInTheDocument();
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
