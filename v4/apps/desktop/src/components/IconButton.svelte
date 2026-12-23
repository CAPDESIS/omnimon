<script lang="ts">
  import type { Snippet } from "svelte";
  import { createActionGuard, DEFAULT_ACTION_COOLDOWN_MS } from "../lib/actionGuard";

  type IconButtonVariant = "ghost" | "secondary" | "danger";
  type IconButtonSize = "sm" | "md";

  interface Props {
    children?: Snippet;
    variant?: IconButtonVariant;
    size?: IconButtonSize;
    disabled?: boolean;
    type?: "button" | "submit" | "reset";
    class?: string;
    ariaLabel?: string;
    title?: string;
    cooldownMs?: number;
    onclick?: (event: MouseEvent) => unknown;
  }

  let {
    children,
    variant = "ghost",
    size = "md",
    disabled = false,
    type = "button",
    class: className = "",
    ariaLabel,
    title,
    cooldownMs = DEFAULT_ACTION_COOLDOWN_MS,
    onclick,
    ...restProps
  }: Props & Record<string, unknown> = $props();

  let pending = $state(false);
  const guard = createActionGuard({ cooldownMs: DEFAULT_ACTION_COOLDOWN_MS });

  $effect(() => {
    guard.setCooldownMs(cooldownMs);
  });

  let effectiveDisabled = $derived(disabled || pending);

  function handleClick(event: MouseEvent) {
    if (effectiveDisabled) {
      event.preventDefault();
      return;
    }
    if (!onclick) return;
    const result = guard.run(onclick, event);
    if (result && typeof (result as PromiseLike<unknown>).then === "function") {
      pending = true;
      Promise.resolve(result).finally(() => {
        pending = false;
      });
    }
  }

  let classes = $derived(
    ["ui-icon-button", `ui-icon-button--${variant}`, `ui-icon-button--${size}`, className]
      .filter(Boolean)
      .join(" "),
  );
</script>

<button
  class={classes}
  type={type}
  disabled={effectiveDisabled}
  aria-label={ariaLabel}
  title={title}
  onclick={handleClick}
  {...restProps}
>
  {@render children?.()}
</button>

<style>
  .ui-icon-button {
    --icon-button-bg: transparent;
    --icon-button-bg-hover: var(--bg-hover);
    --icon-button-border: var(--border);
    --icon-button-color: var(--fg-dim);
    appearance: none;
    display: inline-flex;
    align-items: center;
    justify-content: center;
    flex-shrink: 0;
    border: 1px solid var(--icon-button-border);
    border-radius: var(--radius-sm, 4px);
    background: var(--icon-button-bg);
    color: var(--icon-button-color);
    padding: 0;
    cursor: pointer;
    transition:
      background 0.18s ease,
      border-color 0.18s ease,
      color 0.18s ease,
      transform 0.18s ease,
      box-shadow 0.18s ease;
  }

  .ui-icon-button:hover:not(:disabled),
  .ui-icon-button:focus-visible {
    background: var(--icon-button-bg-hover);
    color: var(--fg);
    border-color: color-mix(in srgb, var(--icon-button-border) 55%, var(--accent) 45%);
    transform: translateY(-1px);
  }

  .ui-icon-button:focus-visible {
    outline: 2px solid var(--accent);
    outline-offset: 2px;
  }

  .ui-icon-button:disabled {
    color: var(--fg-muted);
    cursor: default;
    pointer-events: none;
  }

  .ui-icon-button--ghost {
    --icon-button-border: transparent;
  }

  .ui-icon-button--secondary {
    --icon-button-bg: color-mix(in srgb, var(--bg-surface, var(--bg-alt)) 92%, white 3%);
    --icon-button-bg-hover: color-mix(in srgb, var(--bg-hover) 88%, white 3%);
    --icon-button-border: var(--border);
  }

  .ui-icon-button--danger {
    --icon-button-bg: color-mix(in srgb, var(--danger) 25%, var(--bg));
    --icon-button-bg-hover: color-mix(in srgb, var(--danger) 26%, var(--bg));
    --icon-button-border: color-mix(in srgb, var(--danger) 48%, var(--border));
    --icon-button-color: var(--danger);
  }

  .ui-icon-button--sm {
    width: 18px;
    min-width: 18px;
    height: 18px;
    font-size: 12px;
  }

  .ui-icon-button--md {
    width: 30px;
    min-width: 30px;
    height: 30px;
    font-size: 18px;
  }

  @media (pointer: coarse) {
    .ui-icon-button {
      min-width: 44px;
      min-height: 44px;
    }
  }
</style>
