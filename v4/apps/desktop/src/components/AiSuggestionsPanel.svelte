<script lang="ts">
  import { t } from "../lib/i18n";
  import type { ProcessSuggestion } from "../lib/types";
  import Button from "./Button.svelte";

  interface Props {
    suggestions: ProcessSuggestion[];
    error: string | null;
    oninspect: (pid: number) => void;
    onretry: () => void;
    onopensettings: () => void;
    ondismiss: () => void;
  }

  let { suggestions, error, oninspect, onretry, onopensettings, ondismiss }: Props = $props();
</script>

{#if error || suggestions.length > 0}
  <section class="ai-suggestions" aria-label={t("aiAnalyze.title")} role={error ? "alert" : "region"}>
    <header class="ai-suggestions-header">
      <strong>{t("aiAnalyze.title")}</strong>
      <Button variant="ghost" size="sm" onclick={ondismiss}>{t("aiAnalyze.dismiss")}</Button>
    </header>
    {#if error}
      <p class="ai-suggestions-error">{error}</p>
      <div class="ai-suggestions-actions">
        <Button variant="secondary" size="sm" onclick={onretry}>{t("common.retry")}</Button>
        <Button variant="secondary" size="sm" onclick={onopensettings}>{t("settings.openAiSettings")}</Button>
      </div>
    {:else}
      <ul class="ai-suggestions-list">
        {#each suggestions as s (s.pid)}
          <li>
            <div class="ai-suggestion-text">
              <strong>{s.name}</strong> <span class="ai-suggestion-pid">PID {s.pid}</span>
              <div class="ai-suggestion-reason">{s.reason}</div>
            </div>
            <Button variant="secondary" size="sm" onclick={() => oninspect(s.pid)}>{t("aiAnalyze.inspect")}</Button>
          </li>
        {/each}
      </ul>
    {/if}
  </section>
{/if}

<style>
  .ai-suggestions {
    margin: 8px 16px;
    padding: 12px 14px;
    border: 1px solid var(--border);
    border-radius: 12px;
    background: var(--bg-card, var(--bg-secondary));
  }
  .ai-suggestions-header {
    display: flex;
    justify-content: space-between;
    align-items: center;
    margin-bottom: 8px;
  }
  .ai-suggestions-error {
    margin: 0 0 8px;
    color: var(--danger, #e5484d);
  }
  .ai-suggestions-actions {
    display: flex;
    gap: 8px;
  }
  .ai-suggestions-list {
    list-style: none;
    margin: 0;
    padding: 0;
    display: flex;
    flex-direction: column;
    gap: 8px;
  }
  .ai-suggestions-list li {
    display: flex;
    justify-content: space-between;
    align-items: center;
    gap: 12px;
  }
  .ai-suggestion-pid {
    color: var(--text-secondary);
    font-size: 0.85em;
  }
  .ai-suggestion-reason {
    color: var(--text-secondary);
  }
</style>
