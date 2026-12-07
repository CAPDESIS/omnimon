export function shouldKillSelectedFromKeydown(event: KeyboardEvent): boolean {
  if (event.key !== "Delete" && event.key !== "Backspace") return false;
  const target = event.target;
  if (!(target instanceof Element)) return false;
  if (target instanceof HTMLInputElement || target instanceof HTMLTextAreaElement || target instanceof HTMLSelectElement) {
    return false;
  }
  if (target instanceof HTMLElement && target.isContentEditable) return false;
  if (!target.closest(".table-wrap")) return false;
  return !document.querySelector('[aria-modal="true"]');
}
