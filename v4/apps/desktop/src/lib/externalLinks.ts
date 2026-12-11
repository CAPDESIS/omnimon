import { invoke, isTauri } from "@tauri-apps/api/core";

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
  const anchor = target.closest<HTMLAnchorElement>(`a[${MARKDOWN_LINK_ATTR}]`);
  if (!anchor) return;
  event.preventDefault();
  event.stopPropagation();
  const href = anchor.getAttribute("href") ?? "";
  if (!isSafeExternalUrl(href)) return;
  void openExternalUrl(href).catch((e) => console.warn("[links] open failed:", e));
}
