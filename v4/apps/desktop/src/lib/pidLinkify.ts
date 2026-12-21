/**
 * Turns "PID <number>" mentions in already-sanitized HTML into clickable
 * buttons (#300).
 *
 * The previous implementation ran a regex replace over the HTML *string*
 * after DOMPurify had finished: a match inside a quoted attribute value
 * (for example a markdown link title) spliced raw `<button …>` text into
 * the attribute, broke the markup on re-parse, and injected live,
 * unsanitized elements while stripping the `data-md-link` guard.
 *
 * This version only ever touches text nodes: it parses the sanitized HTML
 * with DOMParser, walks TEXT_NODEs with a TreeWalker, and builds real
 * <button> elements via the DOM API. Attribute values are never textual
 * match targets and can never break out. Mentions inside code, anchors or
 * other interactive elements are left as plain text.
 */

const PID_PATTERN = /PID\s+(\d+)/g;
// Non-global twin used only for the boolean test in acceptNode: a `g` regex
// keeps `lastIndex` between calls, so a match in one text node made the
// next node's test start mid-string and miss its PID (#300 follow-up).
const PID_MENTION = /PID\s+\d+/;
const SKIP_SELECTOR = "pre, code, script, style, textarea, a, button";

export function linkifyPids(html: string): string {
  const doc = new DOMParser().parseFromString(html, "text/html");
  const walker = doc.createTreeWalker(doc.body, NodeFilter.SHOW_TEXT, {
    acceptNode(node: Node): number {
      const parent = (node as Text).parentElement;
      if (!parent || parent.closest(SKIP_SELECTOR)) {
        return NodeFilter.FILTER_REJECT;
      }
      return PID_MENTION.test(node.nodeValue ?? "")
        ? NodeFilter.FILTER_ACCEPT
        : NodeFilter.FILTER_REJECT;
    },
  });

  // Collect first: replacing nodes while walking would corrupt iteration.
  const targets: Text[] = [];
  let current = walker.nextNode();
  while (current) {
    targets.push(current as Text);
    current = walker.nextNode();
  }

  for (const textNode of targets) {
    const value = textNode.nodeValue ?? "";
    const fragment = doc.createDocumentFragment();
    let lastIndex = 0;
    PID_PATTERN.lastIndex = 0;
    let match: RegExpExecArray | null;
    while ((match = PID_PATTERN.exec(value)) !== null) {
      if (match.index > lastIndex) {
        fragment.appendChild(doc.createTextNode(value.slice(lastIndex, match.index)));
      }
      const button = doc.createElement("button");
      button.className = "pid-link";
      button.dataset.pid = match[1];
      button.textContent = match[0];
      fragment.appendChild(button);
      lastIndex = match.index + match[0].length;
    }
    if (lastIndex < value.length) {
      fragment.appendChild(doc.createTextNode(value.slice(lastIndex)));
    }
    textNode.parentNode?.replaceChild(fragment, textNode);
  }

  return doc.body.innerHTML;
}
