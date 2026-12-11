/**
 * Shared lightweight Markdown-to-HTML renderer used by all chat components.
 * Handles: code blocks, inline code, headers, bold, italic, lists, paragraphs.
 */
import { marked } from "marked";
import DOMPurify from "dompurify";
import { MARKDOWN_LINK_ATTR } from "./externalLinks";

marked.setOptions({
  breaks: true,
  gfm: true,
});

DOMPurify.addHook("afterSanitizeAttributes", (node) => {
  if (node.nodeName === "A") {
    node.setAttribute(MARKDOWN_LINK_ATTR, "1");
    node.setAttribute("rel", "noopener noreferrer");
    node.removeAttribute("target");
  }
});

export function renderMarkdown(raw: string): string {
  // Promise handling workaround for sync return type
  const html = marked.parse(raw) as string;
  return DOMPurify.sanitize(html);
}
