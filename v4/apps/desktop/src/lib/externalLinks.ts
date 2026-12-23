import { invoke, isTauri } from "@tauri-apps/api/core";

import { t } from "./i18n";
import { toast } from "../stores/toasts";

/** Attribute set by the markdown sanitizer on every rendered anchor. */
export const MARKDOWN_LINK_ATTR = "data-md-link";

function isSafeExternalUrl(href: string): boolean {
  try {
    const u = new URL(href);
    return u.protocol === "https:" || u.protocol === "http:" || u.protocol === "mailto:";
  } catch {
    return false;
  }
}

export async function openExternalUrl(url: string): Promise<void> {
  if (isTauri()) {
    await invoke("plugin:shell|open", { path: url });
  } else {
    window.open(url, "_blank", "noopener,noreferrer");
  }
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
  const href = anchor.getAttribute("href") ?? "";
  if (!isSafeExternalUrl(href)) return;
  void openExternalUrl(href).catch((e) => {
    console.warn("[links] open failed:", e);
    toast.error(t("toast.linkOpenFailedTitle"), href);
  });
}
