// @vitest-environment jsdom
import { describe, it, expect, vi, beforeEach } from "vitest";

const { mockInvoke, mockIsTauri } = vi.hoisted(() => ({ mockInvoke: vi.fn(async () => undefined), mockIsTauri: vi.fn(() => true) }));
vi.mock("@tauri-apps/api/core", () => ({ invoke: mockInvoke, isTauri: mockIsTauri }));

import { get } from "svelte/store";

import { handleMarkdownLinkClick, openAppUrl } from "../externalLinks";
import { t } from "../i18n";
import { renderMarkdown } from "../markdown";
import { toasts, _resetToasts } from "../../stores/toasts";

function click(el: Element): MouseEvent {
  const ev = new MouseEvent("click", { bubbles: true, cancelable: true });
  el.dispatchEvent(ev);
  return ev;
}

describe("markdown link interception", () => {
  beforeEach(() => {
    mockInvoke.mockClear();
    mockIsTauri.mockReturnValue(true);
    mockInvoke.mockReset();
    mockInvoke.mockResolvedValue(undefined);
    _resetToasts();
    document.body.innerHTML = "";
    document.addEventListener("click", handleMarkdownLinkClick, true);
  });

  it("opens AI markdown links in the system browser and blocks webview navigation", () => {
    document.body.innerHTML = renderMarkdown("[x](https://example.com/a)");
    const a = document.querySelector("a")!;
    expect(a.getAttribute("rel")).toContain("noopener");
    const ev = click(a);
    expect(ev.defaultPrevented).toBe(true);
    expect(mockInvoke).toHaveBeenCalledWith("plugin:shell|open", { path: "https://example.com/a" });
  });

  it("drops non-http schemes without opening anything", () => {
    document.body.innerHTML = '<a data-md-link="1" href="file:///etc/passwd">x</a>';
    const ev = click(document.querySelector("a")!);
    expect(ev.defaultPrevented).toBe(true);
    expect(mockInvoke).not.toHaveBeenCalled();
  });

  it("intercepts anchors without the guard attribute inside chat markdown containers (#300)", () => {
    document.body.innerHTML =
      '<span data-chat-markdown><a href="https://example.com/raw">x</a></span>';
    const ev = click(document.querySelector("a")!);
    expect(ev.defaultPrevented).toBe(true);
    expect(mockInvoke).toHaveBeenCalledWith("plugin:shell|open", { path: "https://example.com/raw" });
  });

  it("sends the percent-encoded URL so quotes never reach the system handler", () => {
    document.body.innerHTML = '<a data-md-link="1">x</a>';
    const a = document.querySelector("a")!;
    a.setAttribute("href", 'https://example.com/a "b"?q="c"');
    click(a);
    expect(mockInvoke).toHaveBeenCalledWith("plugin:shell|open", {
      path: "https://example.com/a%20%22b%22?q=%22c%22",
    });
  });

  it("shows an error toast when opening the link fails", async () => {
    document.body.innerHTML = renderMarkdown("[x](https://example.com/a)");
    mockInvoke.mockRejectedValueOnce(new Error("Validation"));
    click(document.querySelector("a")!);
    await vi.waitFor(() => expect(get(toasts)).toHaveLength(1));
    const [item] = get(toasts);
    expect(item.level).toBe("error");
    expect(item.title).toBe(t("toast.linkOpenFailedTitle"));
    expect(item.message).toContain("example.com");
  });

  it("leaves unrelated anchors alone", () => {
    document.body.innerHTML = '<a href="https://example.com">x</a>';
    const a = document.querySelector("a")!;
    a.addEventListener("click", (e) => e.preventDefault());
    click(a);
    expect(mockInvoke).not.toHaveBeenCalled();
  });
});

describe("openAppUrl", () => {
  it("opens the listed hosts", async () => {
    mockIsTauri.mockReturnValue(true);
    mockInvoke.mockReset().mockResolvedValue(undefined);
    await openAppUrl("https://github.com/CAPDESIS/omnimon");
    expect(mockInvoke).toHaveBeenCalledWith("plugin:shell|open", { path: "https://github.com/CAPDESIS/omnimon" });
  });

  it.each(["https://github.com.evil.test/", "http://github.com/", "https://example.com/"])(
    "rejects %s",
    async (url) => {
      mockIsTauri.mockReturnValue(true);
      mockInvoke.mockReset();
      await expect(openAppUrl(url)).rejects.toThrow("Blocked external host");
      expect(mockInvoke).not.toHaveBeenCalled();
    },
  );
});
