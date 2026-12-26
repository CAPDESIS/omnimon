import { readdirSync, readFileSync } from "node:fs";
import { join, resolve } from "node:path";

import { compile } from "svelte/compiler";
import { describe, expect, it } from "vitest";

// The Tauri CSP is `style-src 'self'`, so a style="..." attribute that reaches
// the DOM as markup is rejected. Svelte copies static attributes into the HTML
// of its templates; interpolated ones are written through the CSSOM, which the
// policy allows. e2e/csp covers the rendered views, this covers every component.
const SRC = resolve(__dirname, "..");

function markupStyles(source: string, filename: string): string[] {
  const { js } = compile(source, { filename, generate: "client", css: "external" });
  return js.code.match(/<[a-zA-Z][^<>`]*?\sstyle="[^"]*"/g) ?? [];
}

describe("components under the Tauri CSP", () => {
  it("detects a static style attribute and accepts an interpolated one", () => {
    expect(markupStyles('<p style="color: red">x</p>', "Static.svelte")).toHaveLength(1);
    expect(markupStyles('<script>let c = $props();</script><p style="color: {c.c}">x</p>', "Dynamic.svelte")).toEqual([]);
  });

  it("no component ships a style attribute in its markup", () => {
    const components = (readdirSync(SRC, { recursive: true }) as string[]).filter(
      (file) => file.endsWith(".svelte") && !file.includes("__tests__"),
    );
    expect(components.length).toBeGreaterThan(30);
    const offenders = components.flatMap((file) =>
      markupStyles(readFileSync(join(SRC, file), "utf-8"), file).map((tag) => `${file}: ${tag}`),
    );
    expect(offenders).toEqual([]);
  });

  it("neither does index.html", () => {
    const html = readFileSync(join(SRC, "..", "index.html"), "utf-8");
    expect(html).not.toMatch(/<[a-zA-Z][^<>]*\sstyle=|<style[\s>]/);
  });
});
