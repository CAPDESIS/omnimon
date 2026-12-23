import { invoke, isTauri } from "@tauri-apps/api/core";

import { t } from "./i18n";
import { toast } from "../stores/toasts";

/** Attribute set by the markdown sanitizer on every rendered anchor. */
export const MARKDOWN_LINK_ATTR = "data-md-link";

/** Normalized (percent-encoded) URL when its scheme is safe to open, else null. */
function safeExternalUrl(href: string): string | null {
  try {
    const u = new URL(href);
    return ["https:", "http:", "mailto:"].includes(u.protocol) ? u.href : null;
  } catch {
    return null;
  }
}

export async function openExternalUrl(url: string): Promise<void> {
  if (isTauri()) {
    await invoke("plugin:shell|open", { path: url });
  } else {
    window.open(url, "_blank", "noopener,noreferrer");
  }
}

/** Hosts the app's own buttons may open. Links in AI markdown do not use this list. */
const APP_LINK_HOSTS = new Set(["github.com", "www.tradingview.com"]);

/** Opens one of the app's fixed destinations; rejects any other host or scheme. */
export async function openAppUrl(url: string): Promise<void> {
  const { protocol, host } = new URL(url);
  if (protocol !== "https:" || !APP_LINK_HOSTS.has(host)) {
    throw new Error(`Blocked external host: ${host}`);
  }
  await openExternalUrl(url);
}

/**
 * Click handler (attach in the capture phase on `document`): anchors rendered
 * from AI markdown must never navigate the webview; safe URLs open in the
 * system browser and anything else is dropped.
 */
export function handleMarkdownLinkClick(event: MouseEvent): void {
  const target = event.target;
  if (!(target instanceof Element)) return;
  const anchor = target.closest<HTMLAnchorElement>("a");
  if (!anchor) return;
  // Defense in depth (#300): any anchor inside a chat markdown container
  // is treated like a markdown link even if the sanitizer guard attribute
  // is missing, so a raw/striped anchor can never navigate the webview.
  const inChatMarkdown = anchor.closest("[data-chat-markdown]") !== null;
  if (!anchor.hasAttribute(MARKDOWN_LINK_ATTR) && !inChatMarkdown) return;
  event.preventDefault();
  event.stopPropagation();
  const url = safeExternalUrl(anchor.getAttribute("href") ?? "");
  if (url === null) return;
  void openExternalUrl(url).catch((e) => {
    console.warn("[links] open failed:", e);
    toast.error(t("toast.linkOpenFailedTitle"), url);
  });
}
