<script lang="ts">
  import { onDestroy, onMount } from "svelte";
  import {
    ipcGetZombieKillerConfig,
    ipcKillAllZombies,
    ipcKillZombie,
    ipcListZombieCandidates,
    ipcSetZombieKillerConfig,
  } from "../lib/ipc";
  import type { ZombieCandidate, ZombieKillerConfig, ZombieReason } from "../lib/types";
  import { listen, type UnlistenFn } from "@tauri-apps/api/event";
  import Button from "./Button.svelte";
  import EmptyState from "./EmptyState.svelte";
  import { Skull } from "lucide-svelte";
  import { t } from "../lib/i18n";
  import { formatBytes } from "../lib/formatting";
  import { confirmAction } from "../lib/confirm";
  import { focusFirstFocusable, rememberActiveElement, restoreFocus, trapFocus } from "../lib/focusTrap";
  import { toast } from "../stores/toasts";

  interface Props {
    onclose: () => void;
  }

  let { onclose }: Props = $props();

  const SECONDS_IN_DAY = 24 * 60 * 60;

  let config = $state<ZombieKillerConfig>({
    enabled: true,
    cpuThresholdPct: 50,
    ramThresholdBytes: 0,
    minUptimeSecs: 7 * SECONDS_IN_DAY,
    sustainedSecs: 3600,
    autoKill: false,
    neverKill: [],
  });
  let zombies = $state<ZombieCandidate[]>([]);
  let loading = $state(true);
  let saving = $state(false);
  let savingLock = false;
  let killingPids = $state<number[]>([]);
  const killingPidLocks = new Set<number>();
  let killingAll = $state(false);
  let killingAllLock = false;
  let newBlocklistEntry = $state("");
  let error = $state<string | null>(null);
  let unlisten: UnlistenFn | null = null;
  let dialogEl = $state<HTMLDivElement | undefined>();

  let minUptimeDays = $derived(Math.round(config.minUptimeSecs / SECONDS_IN_DAY));
  let sustainedMinutes = $derived(Math.round(config.sustainedSecs / 60));
  let ramThresholdMb = $derived(Math.round(config.ramThresholdBytes / 1_048_576));

  function reasonLabel(reason: ZombieReason): string {
    switch (reason) {
      case "cpu_sustained":
        return t("zombieKiller.reasonCpu");
      case "ram_sustained":
        return t("zombieKiller.reasonRam");
      case "cpu_and_ram_sustained":
        return t("zombieKiller.reasonCpuAndRam");
    }
  }

  function formatAge(secs: number): string {
    const days = Math.floor(secs / SECONDS_IN_DAY);
    const hours = Math.floor((secs % SECONDS_IN_DAY) / 3600);
    if (days > 0) return `${days}d ${hours}h`;
    if (hours > 0) return `${hours}h`;
    const mins = Math.floor(secs / 60);
    return `${mins}m`;
  }

  async function loadConfig() {
    try {
      config = await ipcGetZombieKillerConfig();
    } catch (e) {
      error = t("zombieKiller.errorLoadConfig", { error: String(e) });
    }
  }

  async function loadZombies() {
    try {
      zombies = await ipcListZombieCandidates();
    } catch (e) {
      error = t("zombieKiller.errorLoadZombies", { error: String(e) });
    }
  }

  async function saveConfig() {
    if (savingLock) return;
    savingLock = true;
    saving = true;
    error = null;
    try {
      const toSave: ZombieKillerConfig = {
        ...config,
        cpuThresholdPct: clampFinite(config.cpuThresholdPct, 1, 10_000, 50),
        minUptimeSecs: clampFinite(minUptimeDays, 1, 365, 7) * SECONDS_IN_DAY,
        sustainedSecs: clampFinite(sustainedMinutes, 1, 1440, 60) * 60,
        ramThresholdBytes: Math.max(0, ramThresholdMb) * 1_048_576,
      };
      await ipcSetZombieKillerConfig(toSave);
      config = toSave;
    } catch (e) {
      error = t("zombieKiller.errorSave", { error: String(e) });
    } finally {
      savingLock = false;
      saving = false;
    }
  }

  function clampFinite(value: number, min: number, max: number, fallback: number): number {
    if (!Number.isFinite(value)) return fallback;
    return Math.min(Math.max(value, min), max);
  }

  async function handleKillOne(zombie: ZombieCandidate) {
    if (killingAllLock || killingPidLocks.has(zombie.pid)) return;
    const confirmed = await confirmAction(
      t("processes.confirmKillSingle", { name: zombie.name, pid: zombie.pid }),
      [{ label: zombie.name, detail: `PID ${zombie.pid}` }],
    );
    if (!confirmed) return;
    killingPidLocks.add(zombie.pid);
    killingPids = [...killingPids, zombie.pid];
    error = null;
    try {
      await ipcKillZombie(zombie.pid, zombie.startTime);
      zombies = zombies.filter((z) => !(z.pid === zombie.pid && z.startTime === zombie.startTime));
      toast.info(
        t("zombieKiller.title"),
        `${t("zombieKiller.kill")}: ${zombie.name} (${t("zombieKiller.pidLabel", { pid: zombie.pid })})`,
      );
    } catch (e) {
      const msg = t("zombieKiller.errorKillOne", { pid: zombie.pid, error: String(e) });
      error = msg;
      toast.error(t("processes.killErrorTitle"), msg);
    } finally {
      killingPidLocks.delete(zombie.pid);
      killingPids = killingPids.filter((pid) => pid !== zombie.pid);
    }
  }

  async function handleKillAll() {
    if (zombies.length === 0 || killingAllLock) return;
    // Snapshot the confirmed set before the dialog: the list can refresh
    // while it is open, and kill-all must act only on what was confirmed.
    const confirmedZombies = [...zombies];
    const confirmedTargets = confirmedZombies.map((z) => ({
      pid: z.pid,
      startTime: z.startTime,
    }));
    const confirmed = await confirmAction(
      confirmedZombies.length === 1
        ? t("processes.confirmKillSelectedSingle")
        : t("processes.confirmKillSelected", { count: confirmedZombies.length }),
      confirmedZombies.map((z) => ({ label: z.name, detail: `PID ${z.pid}` })),
    );
    if (!confirmed) return;
    killingAllLock = true;
    killingAll = true;
    error = null;
    try {
      const results = await ipcKillAllZombies(confirmedTargets);
      const killedPids = new Set(
        (results ?? []).filter((r) => r.killed !== false).map((r) => r.pid),
      );
      const confirmedKeys = new Set(confirmedTargets.map((tg) => `${tg.pid}:${tg.startTime}`));
      const isConfirmed = (z: ZombieCandidate) => confirmedKeys.has(`${z.pid}:${z.startTime}`);
      zombies = zombies.filter((z) => !(isConfirmed(z) && killedPids.has(z.pid)));
      // Only confirmed targets count as failures: a zombie that appeared
      // while the dialog was open was never meant to be killed.
      if (zombies.some(isConfirmed)) {
        const msg = t("zombieKiller.errorKillAll", {
          error: `${killedPids.size}/${confirmedZombies.length}`,
        });
        error = msg;
        toast.error(t("processes.killErrorTitle"), msg);
      } else {
        toast.info(t("zombieKiller.title"), t("zombieKiller.killAll"));
      }
    } catch (e) {
      const msg = t("zombieKiller.errorKillAll", { error: String(e) });
      error = msg;
      toast.error(t("processes.killErrorTitle"), msg);
    } finally {
      killingAllLock = false;
      killingAll = false;
    }
  }

  async function handleAutoKillChange(event: Event) {
    const input = event.currentTarget as HTMLInputElement;
    if (!input.checked) {
      config.autoKill = false;
      return;
    }
    input.checked = false;
    const confirmed = await confirmAction(t("zombieKiller.autoKill"));
    if (confirmed) {
      config.autoKill = true;
    }
  }

  function addBlocklistEntry() {
    const entry = newBlocklistEntry.trim();
    if (!entry) return;
    if (config.neverKill.some((existing) => existing.toLowerCase() === entry.toLowerCase())) {
      newBlocklistEntry = "";
      return;
    }
    config.neverKill = [...config.neverKill, entry];
    newBlocklistEntry = "";
  }

  function removeBlocklistEntry(entry: string) {
    config.neverKill = config.neverKill.filter((e) => e !== entry);
  }

  onMount(() => {
    let disposed = false;
    void (async () => {
      loading = true;
      await Promise.all([loadConfig(), loadZombies()]);
      loading = false;
      try {
        const fn = await listen<ZombieCandidate[]>("zombie-killer-update", (event) => {
          zombies = event.payload ?? [];
        });
        if (disposed) {
          fn();
        } else {
          unlisten = fn;
        }
      } catch (e) {
        console.error("[ZombieKiller] failed to subscribe to updates:", e);
        if (!disposed) {
          error = t("zombieKiller.errorLoadZombies", { error: e instanceof Error ? e.message : String(e) });
        }
      }
    })();
    // A cleanup returned from an async onMount is silently dropped by Svelte,
    // so the callback stays synchronous and hands the cleanup back directly.
    return () => {
      disposed = true;
      if (unlisten) {
        unlisten();
        unlisten = null;
      }
    };
  });

  onDestroy(() => {
    if (unlisten) unlisten();
  });

  // Focus management (#344): move focus into the dialog on open, trap Tab,
  // close on Escape, and restore focus to the trigger on close.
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
  class="zk-backdrop"
  role="presentation"
  onclick={(event: MouseEvent) => {
    if (event.target === event.currentTarget) onclose();
  }}
  onkeydown={handleBackdropKeydown}
>
  <div class="zk-dialog" role="dialog" aria-modal="true" aria-labelledby="zk-title" bind:this={dialogEl} tabindex="-1">
    <header class="zk-header">
      <div class="zk-title-wrap">
        <Skull size={20} aria-hidden="true" />
        <h2 id="zk-title">{t("zombieKiller.title")}</h2>
      </div>
      <Button
        variant="ghost"
        size="icon"
        type="button"
        onclick={onclose}
        aria-label={t("zombieKiller.close")}
      >×</Button>
    </header>

    <div class="zk-body">
      {#if error}
        <div class="zk-error" role="alert">{error}</div>
      {/if}

      {#if loading}
        <p class="zk-status">{t("zombieKiller.loading")}</p>
      {:else}
        <section class="zk-section">
          <h3>{t("zombieKiller.configuration")}</h3>
          <div class="zk-grid">
            <label class="zk-toggle">
              <input type="checkbox" bind:checked={config.enabled} />
              <span>{t("zombieKiller.enabled")}</span>
            </label>
            <label class="zk-toggle">
              <input type="checkbox" checked={config.autoKill} onchange={handleAutoKillChange} />
              <span>{t("zombieKiller.autoKill")}</span>
            </label>
          </div>

          <div class="zk-grid">
            <label class="zk-field">
              <span>{t("zombieKiller.cpuThreshold")}</span>
              <input
                type="number"
                min="1"
                max="10000"
                step="1"
                bind:value={config.cpuThresholdPct}
              />
            </label>

            <label class="zk-field">
              <span>{t("zombieKiller.ramThreshold")}</span>
              <input
                type="number"
                min="0"
                step="64"
                value={ramThresholdMb}
                oninput={(e) => {
                  const v = Number((e.currentTarget as HTMLInputElement).value);
                  config.ramThresholdBytes = (Number.isFinite(v) ? Math.max(0, v) : 0) * 1_048_576;
                }}
              />
            </label>

            <label class="zk-field">
              <span>{t("zombieKiller.minUptime")}</span>
              <input
                type="number"
                min="1"
                max="365"
                step="1"
                value={minUptimeDays}
                oninput={(e) => {
                  const v = Number((e.currentTarget as HTMLInputElement).value);
                  config.minUptimeSecs = clampFinite(v, 1, 365, 7) * SECONDS_IN_DAY;
                }}
              />
            </label>

            <label class="zk-field">
              <span>{t("zombieKiller.sustained")}</span>
              <input
                type="number"
                min="1"
                max="1440"
                step="1"
                value={sustainedMinutes}
                oninput={(e) => {
                  const v = Number((e.currentTarget as HTMLInputElement).value);
                  config.sustainedSecs = clampFinite(v, 1, 1440, 60) * 60;
                }}
              />
            </label>
          </div>

          <div class="zk-blocklist">
            <span class="zk-field-label">{t("zombieKiller.neverKillLabel")}</span>
            <div class="zk-blocklist-add">
              <input
                type="text"
                aria-label={t("zombieKiller.neverKillLabel")}
                placeholder={t("zombieKiller.neverKillPlaceholder")}
                bind:value={newBlocklistEntry}
                onkeydown={(e) => {
                  if (e.key === "Enter") {
                    e.preventDefault();
                    addBlocklistEntry();
                  }
                }}
              />
              <Button variant="secondary" size="sm" type="button" onclick={addBlocklistEntry}>
                {t("zombieKiller.add")}
              </Button>
            </div>
            {#if config.neverKill.length > 0}
              <ul class="zk-tags">
                {#each config.neverKill as entry (entry)}
                  <li>
                    <span>{entry}</span>
                    <button
                      class="zk-tag-remove"
                      type="button"
                      aria-label={t("zombieKiller.removeTag", { entry })}
                      onclick={() => removeBlocklistEntry(entry)}
                    >×</button>
                  </li>
                {/each}
              </ul>
            {/if}
          </div>

          <div class="zk-actions-row">
            <Button variant="primary" type="button" disabled={saving} onclick={saveConfig}>
              {saving ? t("zombieKiller.savingConfig") : t("zombieKiller.saveConfig")}
            </Button>
          </div>
        </section>

        <section class="zk-section">
          <header class="zk-section-header">
            <h3>{t("zombieKiller.detectedProcesses", { count: zombies.length })}</h3>
            {#if zombies.length > 0}
              <Button variant="danger" size="sm" type="button" disabled={killingAll} onclick={handleKillAll}>
                {t("zombieKiller.killAll")}
              </Button>
            {/if}
          </header>

          {#if zombies.length === 0}
            <EmptyState
              icon={Skull}
              title={t("zombieKiller.emptyTitle")}
              description={t("zombieKiller.emptyBody")}
            />
          {:else}
            <ul class="zk-list">
              {#each zombies as z (z.pid)}
                <li class="zk-item">
                  <div class="zk-item-main">
                    <span class="zk-name">{z.name}</span>
                    <span class="zk-pid">{t("zombieKiller.pidLabel", { pid: z.pid })}</span>
                  </div>
                  <div class="zk-item-meta">
                    <span>{reasonLabel(z.reason)}</span>
                    <span>{t("zombieKiller.cpuLabel", { cpu: z.cpuPct.toFixed(0) })}</span>
                    <span>{formatBytes(z.memoryBytes)}</span>
                    <span>{t("zombieKiller.ageLabel", { age: formatAge(z.ageSecs) })}</span>
                  </div>
                  <Button
                    variant="danger"
                    size="sm"
                    type="button"
                    disabled={killingAll || killingPids.includes(z.pid)}
                    onclick={() => handleKillOne(z)}
                  >
                    {t("zombieKiller.kill")}
                  </Button>
                </li>
              {/each}
            </ul>
          {/if}
        </section>
      {/if}
    </div>
  </div>
</div>

<style>
  .zk-backdrop {
    position: fixed;
    inset: 0;
    background: rgba(0, 0, 0, 0.7);
    display: flex;
    align-items: center;
    justify-content: center;
    padding: 24px;
    z-index: 1000;
  }

  .zk-dialog {
    width: min(760px, 100%);
    max-height: min(86vh, 720px);
    display: flex;
    flex-direction: column;
    overflow: hidden;
    border: 1px solid var(--border);
    border-radius: 18px;
    background: var(--bg-primary);
    box-shadow: 0 24px 80px rgba(0, 0, 0, 0.45);
  }

  .zk-header {
    display: flex;
    align-items: center;
    justify-content: space-between;
    padding: 16px 20px;
    border-bottom: 1px solid var(--border);
    background: var(--bg-secondary);
  }

  .zk-title-wrap {
    display: flex;
    align-items: center;
    gap: 10px;
  }

  .zk-title-wrap h2 {
    margin: 0;
    font-size: calc(var(--base-font-size) * 1.2);
    font-weight: 600;
  }

  .zk-body {
    padding: 18px 20px 22px;
    overflow-y: auto;
    display: flex;
    flex-direction: column;
    gap: 22px;
  }

  .zk-error {
    padding: 10px 14px;
    border-radius: 8px;
    border: 1px solid var(--danger);
    background: var(--bg-secondary);
    color: var(--danger);
    font-size: calc(var(--base-font-size) * 0.95);
  }

  .zk-status {
    margin: 0;
    color: var(--text-secondary);
  }

  .zk-section {
    display: flex;
    flex-direction: column;
    gap: 12px;
  }

  .zk-section h3 {
    margin: 0;
    font-size: calc(var(--base-font-size) * 1.05);
    font-weight: 600;
  }

  .zk-section-header {
    display: flex;
    justify-content: space-between;
    align-items: center;
  }

  .zk-grid {
    display: grid;
    grid-template-columns: repeat(auto-fit, minmax(220px, 1fr));
    gap: 10px;
  }

  .zk-field {
    display: flex;
    flex-direction: column;
    gap: 4px;
    font-size: calc(var(--base-font-size) * 0.95);
  }

  .zk-field-label {
    font-size: calc(var(--base-font-size) * 0.95);
    color: var(--text-secondary);
  }

  .zk-field span {
    color: var(--text-secondary);
  }

  .zk-field input,
  .zk-blocklist-add input {
    background: var(--bg-secondary);
    border: 1px solid var(--border);
    color: var(--text-primary);
    padding: 8px 12px;
    border-radius: 6px;
    font-size: var(--base-font-size);
  }

  .zk-toggle {
    display: inline-flex;
    align-items: center;
    gap: 8px;
    user-select: none;
  }

  .zk-blocklist {
    display: flex;
    flex-direction: column;
    gap: 8px;
  }

  .zk-blocklist-add {
    display: flex;
    gap: 8px;
  }

  .zk-blocklist-add input {
    flex: 1;
  }

  .zk-tags {
    list-style: none;
    padding: 0;
    margin: 4px 0 0;
    display: flex;
    flex-wrap: wrap;
    gap: 6px;
  }

  .zk-tags li {
    display: inline-flex;
    align-items: center;
    gap: 6px;
    padding: 4px 10px;
    border-radius: 999px;
    background: var(--bg-surface);
    border: 1px solid var(--border);
    font-size: calc(var(--base-font-size) * 0.9);
  }

  .zk-tag-remove {
    background: var(--bg-alt);
    border: none;
    color: var(--text-secondary);
    width: 18px;
    height: 18px;
    border-radius: 999px;
    cursor: pointer;
    line-height: 1;
    font-size: 14px;
  }

  .zk-actions-row {
    display: flex;
    justify-content: flex-end;
  }

  .zk-list {
    list-style: none;
    padding: 0;
    margin: 0;
    display: flex;
    flex-direction: column;
    gap: 8px;
  }

  .zk-item {
    display: grid;
    grid-template-columns: 1fr auto;
    gap: 8px 12px;
    align-items: center;
    padding: 12px 14px;
    border-radius: 10px;
    border: 1px solid var(--border);
    background: var(--bg-secondary);
  }

  .zk-item-main {
    display: flex;
    flex-direction: column;
    gap: 2px;
    min-width: 0;
  }

  .zk-name {
    font-weight: 600;
    word-break: break-all;
  }

  .zk-pid {
    font-size: calc(var(--base-font-size) * 0.85);
    color: var(--text-secondary);
  }

  .zk-item-meta {
    grid-column: 1 / -1;
    display: flex;
    gap: 14px;
    flex-wrap: wrap;
    color: var(--text-secondary);
    font-size: calc(var(--base-font-size) * 0.9);
  }
</style>
