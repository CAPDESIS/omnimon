<script lang="ts">
  import { onMount, type Snippet } from "svelte";
  import { focusFirstFocusable, rememberActiveElement, restoreFocus, trapFocus } from "../lib/focusTrap";

  interface Props {
    titleId: string;
    onclose?: () => void;
    labelledBy?: string;
    role?: "dialog" | "alertdialog";
    width?: string;
    maxHeight?: string;
    backdropClass?: string;
    panelClass?: string;
    closeOnBackdrop?: boolean;
    closeOnEscape?: boolean;
    manageFocus?: boolean;
    /** Changes when the same dialog is opened again. */
    opening?: number;
    children?: Snippet;
  }

  let {
    titleId,
    onclose,
    labelledBy,
    role = "dialog",
    width = "min(1120px, calc(100vw - 28px))",
    maxHeight = "calc(100vh - 36px)",
    backdropClass = "",
    panelClass = "",
    closeOnBackdrop = true,
    closeOnEscape = true,
    manageFocus = true,
    opening = 0,
    children,
  }: Props = $props();

  let panelEl = $state<HTMLDivElement | undefined>();
  // One close per opening. A dialog reopened while it is still fading out
  // keeps this instance, so the latch cannot last as long as the instance.
  let closedOpening: number | undefined;

  // Move focus into the dialog on open and return it to the trigger on
  // close (#344), matching ProcessDetailsModal's use of the same helpers.
  // Consumers that manage focus themselves (ConfirmDialog focuses "No"
  // and restores its own trigger) opt out with manageFocus={false} so the
  // two captures do not fight over document.activeElement.
  onMount(() => {
    if (!manageFocus) return;
    const previouslyFocused = rememberActiveElement();
    const panel = panelEl;
    focusFirstFocusable(panel);
    return () => {
      // Another dialog may already own the focus (metric list -> process
      // details, while this one fades out): do not pull it back behind it.
      const active = document.activeElement;
      if (!active?.isConnected || active === document.body || panel?.contains(active)) restoreFocus(previouslyFocused);
    };
  });

  function triggerClose() {
    if (closedOpening === opening) return;
    closedOpening = opening;
    onclose?.();
  }

  function handleBackdropMouseDown(event: MouseEvent) {
    if (!closeOnBackdrop) return;
    if (event.target === event.currentTarget) triggerClose();
  }

  function handleBackdropClick(event: MouseEvent) {
    if (!closeOnBackdrop) return;
    if (event.target === event.currentTarget) triggerClose();
  }

  function handleBackdropKeydown(event: KeyboardEvent) {
    if (event.key === "Tab") {
      // Consumed here: a dialog underneath also listens on window and would
      // steal the focus from this one.
      event.stopPropagation();
      trapFocus(event, panelEl);
      return;
    }
    if (closeOnEscape && event.key === "Escape") {
      event.preventDefault();
      // The modal consumed this Escape: keep it from bubbling to window
      // handlers (e.g. App's panel-level Escape-to-close), which would
      // close the whole panel behind the dialog (#297).
      event.stopPropagation();
      triggerClose();
    }
  }
</script>

<div
  class={`ui-modal-backdrop ${backdropClass}`.trim()}
  onmousedown={handleBackdropMouseDown}
  onclick={handleBackdropClick}
  onkeydown={handleBackdropKeydown}
  role="presentation"
>
  <div
    class={`ui-modal-panel ${panelClass}`.trim()}
    bind:this={panelEl}
    onmousedown={(event) => event.stopPropagation()}
    role={role}
    aria-modal="true"
    aria-labelledby={labelledBy ?? titleId}
    tabindex="-1"
    style={`--modal-width:${width};--modal-max-height:${maxHeight}`}
  >
    {@render children?.()}
  </div>
</div>

<style>
  .ui-modal-backdrop {
    position: fixed;
    inset: 0;
    z-index: 1000;
    background: rgba(0, 0, 0, 0.7);
    display: flex;
    align-items: center;
    justify-content: center;
  }

  .ui-modal-panel {
    width: var(--modal-width);
    max-height: var(--modal-max-height);
    min-width: min(360px, calc(100vw - 32px));
    max-width: calc(100vw - 16px);
    min-height: 200px;
    overflow: auto;
    resize: both;
    display: flex;
    flex-direction: column;
    border: 1px solid var(--border);
    border-radius: var(--radius-lg, 12px);
    background: var(--bg-surface, var(--bg-alt, #121214));
    box-shadow: var(--shadow-lg, 0 8px 32px rgba(0, 0, 0, 0.5));
  }

  @media (max-width: 600px) {
    .ui-modal-panel {
      resize: none;
    }
  }

  .ui-modal-panel > :global(*) {
    flex: 1;
    min-height: 0;
    display: flex;
    flex-direction: column;
  }
</style>
