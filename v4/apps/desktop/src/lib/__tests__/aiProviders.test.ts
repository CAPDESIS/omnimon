import { describe, it, expect } from "vitest";
import { AI_PROVIDERS, providerRequiresApiKey } from "../types";

describe("providerRequiresApiKey", () => {
  it("does not require a key for local Ollama", () => {
    expect(providerRequiresApiKey("ollama")).toBe(false);
  });

  it("requires a key for every remote provider", () => {
    for (const p of AI_PROVIDERS.filter((p) => p.id !== "ollama")) {
      expect(providerRequiresApiKey(p.id)).toBe(true);
    }
  });

  it("fails closed for unknown providers", () => {
    expect(providerRequiresApiKey("nope")).toBe(true);
  });
});
