// @vitest-environment jsdom
import { describe, it, expect } from "vitest";
import { renderMarkdown } from "../markdown";
import { linkifyPids } from "../pidLinkify";

// Regression suite for #300: the chat used to run a regex replace over the
// already-sanitized HTML string, splicing a raw <button> into the markup.
// A PID pattern inside a quoted attribute value (e.g. a link title) broke
// out of the attribute, injected live elements, and stripped the
// data-md-link guard attributes from the anchor.
function renderChat(raw: string): HTMLElement {
  const host = document.createElement("div");
  host.innerHTML = linkifyPids(renderMarkdown(raw));
  return host;
}

describe("linkifyPids", () => {
  it("turns a plain-text PID mention into a clickable button", () => {
    const host = renderChat("process PID 1234 crashed hard");
    const button = host.querySelector("button.pid-link");
    expect(button).not.toBeNull();
    expect(button!.getAttribute("data-pid")).toBe("1234");
    expect(button!.textContent).toBe("PID 1234");
    expect(host.textContent).toContain("process");
    expect(host.textContent).toContain("crashed hard");
  });

  it("linkifies a PID in a later list item after an earlier item matched", () => {
    // Regression: a global regex used for .test() carried lastIndex from
    // the first item into the second, so "PID 77" was rejected (no button).
    const host = renderChat("- PID 1234 aqui\n- PID 77");
    const buttons = host.querySelectorAll("button.pid-link");
    expect(buttons.length).toBe(2);
    expect(buttons[0].getAttribute("data-pid")).toBe("1234");
    expect(buttons[1].getAttribute("data-pid")).toBe("77");
  });

  it("linkifies every PID in a text node", () => {
    const host = renderChat("PID 12 called PID 3456");
    const buttons = host.querySelectorAll("button.pid-link");
    expect(buttons.length).toBe(2);
    expect(buttons[0].getAttribute("data-pid")).toBe("12");
    expect(buttons[1].getAttribute("data-pid")).toBe("3456");
  });

  it("does not inject an anchor from a PID pattern inside a link title", () => {
    const host = renderChat(
      '[docs](https://example.com "PID 1234 ><a href=https://untrusted.example>navigate</a>")',
    );
    const anchors = host.querySelectorAll("a");
    expect(anchors.length).toBe(1);
    expect(anchors[0].getAttribute("href")).toBe("https://example.com");
    expect(anchors[0].getAttribute("data-md-link")).toBe("1");
    expect(anchors[0].getAttribute("rel")).toContain("noopener");
    // The title text is an attribute value, not a text node: no button.
    expect(host.querySelectorAll("button.pid-link").length).toBe(0);
  });

  it("does not inject a meta refresh from a PID pattern inside a link title", () => {
    const host = renderChat(
      '[docs](https://example.com "PID 1234 ><meta http-equiv=refresh content=0;url=https://untrusted.example>")',
    );
    expect(host.querySelectorAll("meta").length).toBe(0);
    const anchor = host.querySelector("a")!;
    expect(anchor.getAttribute("data-md-link")).toBe("1");
    expect(anchor.getAttribute("rel")).toContain("noopener");
  });

  it("does not inject an img handler from a PID pattern inside a link title", () => {
    const host = renderChat(
      '[docs](https://example.com "PID 1234 ><img src=x onerror=alert(1)>")',
    );
    expect(host.querySelectorAll("img").length).toBe(0);
    const anchor = host.querySelector("a")!;
    expect(anchor.getAttribute("data-md-link")).toBe("1");
    expect(anchor.getAttribute("rel")).toContain("noopener");
  });

  it("leaves PIDs inside code blocks as plain text", () => {
    const host = renderChat("```\nPID 99\n```");
    expect(host.querySelectorAll("button.pid-link").length).toBe(0);
    expect(host.querySelector("pre")?.textContent ?? host.querySelector("code")?.textContent).toContain("PID 99");
  });
});
