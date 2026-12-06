function isFocusable(element: HTMLElement): boolean {
  if (element.hasAttribute("disabled")) return false;
  if (element.closest('[hidden], [aria-hidden="true"]')) return false;
  if (typeof getComputedStyle === "function") {
    for (let current: HTMLElement | null = element; current; current = current.parentElement) {
      const style = getComputedStyle(current);
      if (style.display === "none" || style.visibility === "hidden" || style.visibility === "collapse") {
        return false;
      }
    }
    // Happy DOM and jsdom report empty rectangles for every element. Use layout
    // visibility checks only when the document itself has real geometry.
    const hasLayout = document.documentElement.getClientRects().length > 0;
    if (
      hasLayout &&
      (element.getClientRects().length === 0 ||
        (element.offsetParent === null && getComputedStyle(element).position !== "fixed"))
    ) return false;
  }
  if (element.tabIndex < 0) return false;
  return element.tabIndex >= 0;
}

export function getFocusableElements(container: HTMLElement | null | undefined): HTMLElement[] {
  if (!container) return [];
  return Array.from(
    container.querySelectorAll<HTMLElement>(
      'button, [href], input, select, textarea, [tabindex]:not([tabindex="-1"])',
    ),
  ).filter(isFocusable);
}

export function focusFirstFocusable(container: HTMLElement | null | undefined): void {
  if (!container) return;
  const [first] = getFocusableElements(container);
  if (first) first.focus();
  else container.focus();
}

export function rememberActiveElement(): HTMLElement | null {
  if (typeof document === "undefined") return null;
  return document.activeElement instanceof HTMLElement ? document.activeElement : null;
}

export function restoreFocus(element: HTMLElement | null | undefined): void {
  if (!element || !element.isConnected) return;
  element.focus();
}

export function trapFocus(event: KeyboardEvent, container: HTMLElement | null | undefined): void {
  if (event.key !== "Tab" || !container) return;
  const focusable = getFocusableElements(container);
  if (focusable.length === 0) {
    event.preventDefault();
    container.focus();
    return;
  }
  const first = focusable[0];
  const last = focusable[focusable.length - 1];
  const activeElement = document.activeElement;

  if (!(activeElement instanceof HTMLElement) || !container.contains(activeElement)) {
    event.preventDefault();
    (event.shiftKey ? last : first).focus();
    return;
  }

  if (activeElement === container) {
    event.preventDefault();
    (event.shiftKey ? last : first).focus();
    return;
  }

  if (event.shiftKey && activeElement === first) {
    event.preventDefault();
    last.focus();
    return;
  }

  if (!event.shiftKey && activeElement === last) {
    event.preventDefault();
    first.focus();
  }
}
