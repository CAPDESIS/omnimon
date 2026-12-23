<script lang="ts">
  import { onMount } from "svelte";
  import { ipcAddAutomationRule, ipcGetAutomationRules, ipcRemoveAutomationRule } from "../lib/ipc";
  import type { AutomationRule } from "../lib/types";
  import EmptyState from "./EmptyState.svelte";
  import Button from "./Button.svelte";
  import { Settings } from "lucide-svelte";
  import { t } from "../lib/i18n";
  import { confirmAction } from "../lib/confirm";
  import { focusFirstFocusable, rememberActiveElement, restoreFocus, trapFocus } from "../lib/focusTrap";

  interface Props {
    onclose: () => void;
  }

  let { onclose }: Props = $props();

  let rules = $state<AutomationRule[]>([]);
  let process_pattern = $state("");
  let metric = $state("ram");
  let threshold = $state(1024);
  let duration_secs = $state(60);
  let action = $state("alert");

  // IPC state: surfaces backend failures so they do not happen silently.
  let loading = $state(true);
  let busy = $state(false);
  let busyLock = false;
  let error = $state<string | null>(null);

  async function loadRules() {
    error = null;
    try {
      rules = await ipcGetAutomationRules();
    } catch (e) {
      error = t("automations.errorLoad", { error: String(e) });
    }
  }

  async function addRule() {
    if (busyLock || busy) return;
    const trimmedPattern = process_pattern.trim();
    if (!trimmedPattern) {
      error = t("automations.ruleMissingFields");
      return;
    }
    if (action === "kill") {
      const confirmed = await confirmAction(
        `${t("automations.killProcess")}: ${t("automations.ruleDescription", { process: trimmedPattern, threshold, metric, duration: duration_secs, action })}`,
        [{ label: trimmedPattern, detail: `${metric} > ${threshold} (${duration_secs}s)` }],
      );
      if (!confirmed) return;
    }
    busyLock = true;
    busy = true;
    error = null;
    try {
      const rule: AutomationRule = {
        id: crypto.randomUUID(),
        process_pattern: trimmedPattern,
        metric,
        threshold,
        duration_secs,
        action,
      };
      await ipcAddAutomationRule(rule);
      await loadRules();
    } catch (e) {
      error = t("automations.errorAdd", { error: String(e) });
    } finally {
      busyLock = false;
      busy = false;
    }
  }

  async function removeRule(id: string) {
    if (busyLock || busy) return;
    const target = rules.find((rule) => rule.id === id);
    const confirmed = await confirmAction(
      `${t("automations.delete")}?`,
      target
        ? [
            {
              label: target.process_pattern,
              detail: t("automations.ruleDescription", {
                process: target.process_pattern,
                threshold: target.threshold,
                metric: target.metric,
                duration: target.duration_secs,
                action: target.action,
              }),
            },
          ]
        : [],
    );
    if (!confirmed) return;
    busyLock = true;
    busy = true;
    error = null;
    try {
      await ipcRemoveAutomationRule(id);
      await loadRules();
    } catch (e) {
      error = t("automations.errorRemove", { error: String(e) });
    } finally {
      busyLock = false;
      busy = false;
    }
  }

  onMount(async () => {
    loading = true;
    await loadRules();
    loading = false;
  });

  // Focus management (#344): move focus into the dialog on open, trap Tab,
  // close on Escape, and restore focus to the trigger on close.
  let dialogEl = $state<HTMLDivElement | undefined>();

  onMount(() => {
    const previouslyFocused = rememberActiveElement();
    focusFirstFocusable(dialogEl);
    return () => restoreFocus(previouslyFocused);
  });

  function handleBackdropKeydown(event: KeyboardEvent) {
    if (event.key === "Tab") {
      trapFocus(event, dialogEl);
      return;
    }
    if (event.key === "Escape") {
      event.preventDefault();
      event.stopPropagation();
      onclose();
    }
  }
</script>

<div
  class="automations-backdrop"
  role="presentation"
  onclick={(event: MouseEvent) => {
    if (event.target === event.currentTarget) onclose();
  }}
  onkeydown={handleBackdropKeydown}
>
  <div class="automations-dialog" role="dialog" aria-modal="true" aria-labelledby="automations-title" bind:this={dialogEl} tabindex="-1">
    <header class="automations-header">
      <h2 id="automations-title">{t("automations.title")}</h2>
      <Button variant="ghost" size="icon" type="button" onclick={onclose} aria-label={t("common.close")}>×</Button>
    </header>

    <div class="automations-body">
      {#if error}
        <div class="automations-error" role="alert">{error}</div>
      {/if}

      {#if loading}
        <p class="automations-status">{t("automations.loading")}</p>
      {:else}
        <div class="builder">
          <input class="auto-input" type="text" maxlength="256" bind:value={process_pattern} placeholder={t("automations.processNameRegex")} aria-label={t("automations.processNameRegex")} disabled={busy} />
          <select
            class="auto-select"
            value={metric}
            onchange={(event) => {
              metric = (event.currentTarget as HTMLSelectElement).value;
            }}
            disabled={busy}
            aria-label={t("automations.metricLabel")}
          >
            <option value="ram">{t("automations.ramMb")}</option>
            <option value="cpu">{t("automations.cpuPct")}</option>
          </select>
          <input class="auto-input" type="number" bind:value={threshold} placeholder={t("automations.threshold")} aria-label={t("automations.threshold")} disabled={busy} />
          <input class="auto-input" type="number" min="1" max="86400" bind:value={duration_secs} placeholder={t("automations.durationSeconds")} aria-label={t("automations.durationSeconds")} disabled={busy} />
          <select
            class="auto-select"
            value={action}
            onchange={(event) => {
              action = (event.currentTarget as HTMLSelectElement).value;
            }}
            disabled={busy}
            aria-label={t("automations.actionLabel")}
          >
            <option value="alert">{t("automations.alert")}</option>
            <option value="kill">{t("automations.killProcess")}</option>
          </select>
          <Button variant="primary" type="button" disabled={busy} onclick={addRule}>{t("automations.addRule")}</Button>
        </div>

        <div class="rules-list">
          {#if rules.length === 0}
            <EmptyState icon={Settings} title={t("automations.emptyTitle")} description={t("automations.emptyBody")} />
          {:else}
            {#each rules as rule (rule.id)}
              <div class="rule-item">
                <span class="rule-desc">{t("automations.ruleDescription", { process: rule.process_pattern, threshold: rule.threshold, metric: rule.metric, duration: rule.duration_secs, action: rule.action })}</span>
                <Button variant="danger" size="sm" type="button" disabled={busy} onclick={() => removeRule(rule.id)}>{t("automations.delete")}</Button>
              </div>
            {/each}
          {/if}
        </div>
      {/if}
    </div>
  </div>
</div>

<style>
  .automations-backdrop {
    position: fixed;
    inset: 0;
    background: rgba(0, 0, 0, 0.7);
    display: flex;
    align-items: center;
    justify-content: center;
    padding: 24px;
    z-index: 1000;
  }

  .automations-dialog {
    width: min(800px, 100%);
    max-height: min(80vh, 640px);
    display: flex;
    flex-direction: column;
    overflow: hidden;
    border: 1px solid var(--border);
    border-radius: 18px;
    background: var(--bg-primary);
    box-shadow: 0 24px 80px rgba(0, 0, 0, 0.45);
  }

  .automations-header {
    display: flex;
    align-items: center;
    justify-content: space-between;
    padding: 16px 20px;
    border-bottom: 1px solid var(--border);
    background: var(--bg-secondary);
  }

  .automations-header h2 {
    margin: 0;
    font-size: calc(var(--base-font-size) * 1.2);
    font-weight: 600;
  }

  .automations-body {
    padding: 20px;
    overflow-y: auto;
    display: flex;
    flex-direction: column;
    gap: 16px;
  }

  .automations-error {
    padding: 10px 14px;
    border-radius: 8px;
    border: 1px solid var(--danger);
    background: var(--bg-secondary);
    color: var(--danger);
    font-size: calc(var(--base-font-size) * 0.95);
  }

  .automations-status {
    margin: 0;
    color: var(--text-secondary);
  }

  .builder {
    display: flex;
    flex-wrap: wrap;
    gap: 8px;
    align-items: center;
  }

  .auto-input,
  .auto-select {
    background: var(--bg-secondary);
    border: 1px solid var(--border);
    color: var(--text-primary);
    padding: 8px 12px;
    border-radius: 6px;
    font-size: var(--base-font-size);
    flex: 1 1 120px;
    min-width: 100px;
  }

  .rules-list {
    display: flex;
    flex-direction: column;
    gap: 8px;
  }

  .rule-item {
    display: flex;
    justify-content: space-between;
    align-items: center;
    padding: 12px 14px;
    background: var(--bg-secondary);
    border: 1px solid var(--border);
    border-radius: 10px;
    gap: 12px;
  }

  .rule-desc {
    font-family: "SF Mono", "Menlo", "Consolas", monospace;
    font-size: calc(var(--base-font-size) * 0.9);
    color: var(--text-primary);
  }

  @media (max-width: 600px) {
    .automations-backdrop {
      padding: 12px;
    }

    .builder {
      flex-direction: column;
    }

    .auto-input,
    .auto-select {
      flex: 1 1 100%;
    }
  }
</style>
