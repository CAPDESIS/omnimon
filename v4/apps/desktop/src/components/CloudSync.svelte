<script lang="ts">
  import { invoke } from "@tauri-apps/api/core";
  import { onMount } from "svelte";
  import { t } from "../lib/i18n";
  import { localizeBackendError } from "../lib/localizedUi";
  import { cloudSyncEnabled, savePreferences } from "../stores/preferences";

  import Button from "./Button.svelte";

  type CloudSyncResult = { uploaded_bytes: number; sha256: string };

  let key = $state("");
  // #340: the stored key never crosses into the webview. The backend
  // only reports whether one exists; sync_cloud reads it in Rust.
  let hasStoredKey = $state(false);
  let status = $state("");
  let syncState = $state<"idle" | "success" | "error">("idle");
  let loadingKey = $state(false);
  let savingKey = $state(false);
  let syncing = $state(false);

  onMount(() => {
    let mounted = true;

    const loadKey = async () => {
      loadingKey = true;
      try {
        const stored = await invoke<boolean>("has_cloud_key");
        if (!mounted) return;
        hasStoredKey = stored;
      } catch (e) {
        if (!mounted) return;
        console.error("Failed to get cloud key", e);
        syncState = "error";
        status = t("cloudSync.error", { error: e instanceof Error ? e.message : String(e) });
      } finally {
        if (mounted) {
          loadingKey = false;
        }
      }
    };

    void loadKey();

    return () => {
      mounted = false;
    };
  });

  async function saveKey() {
    if (savingKey || loadingKey) return;
    savingKey = true;
    status = "";
    syncState = "idle";
    try {
      await invoke<void>("save_cloud_key", { key });
      // Secret handled: drop it from webview state (#340) and flip to
      // the saved placeholder so the input renders empty again.
      key = "";
      hasStoredKey = true;
      status = t("cloudSync.saved");
      syncState = "success";
    } catch (e) {
      status = t("cloudSync.error", { error: e instanceof Error ? e.message : String(e) });
      syncState = "error";
    } finally {
      savingKey = false;
    }
  }

  // Rust reads the consent from disk, so persist it now instead of waiting
  // for the debounced save: quitting right away must not undo a revocation.
  function setConsent(event: Event) {
    $cloudSyncEnabled = (event.currentTarget as HTMLInputElement).checked;
    void savePreferences();
  }

  async function syncNow() {
    if (syncing || loadingKey || savingKey || !$cloudSyncEnabled) return;
    syncing = true;
    status = "";
    syncState = "idle";
    try {
      await savePreferences();
      const result = await invoke<CloudSyncResult>("sync_cloud");
      syncState = "success";
      status = t("cloudSync.syncSuccess", { bytes: result.uploaded_bytes });
    } catch (e) {
      syncState = "error";
      status = t("cloudSync.error", { error: localizeBackendError(e instanceof Error ? e.message : String(e)) });
    } finally {
      syncing = false;
    }
  }
</script>

<div class="cloud-sync">
  <h3>{t("cloudSync.title")}</h3>
  <label class="consent">
    <input type="checkbox" checked={$cloudSyncEnabled} onchange={setConsent} />
    {t("cloudSync.consent")}
  </label>
  {#if hasStoredKey && !$cloudSyncEnabled}
    <p class="consent-required">{t("cloudSync.consentRequired")}</p>
  {/if}
  <p class="fields">{t("cloudSync.fields")}</p>
  <div class="input-group">
     <label for="cloud-key">{t("cloudSync.apiKey")}</label>
    <input
      type="password"
      id="cloud-key"
      bind:value={key}
      placeholder={hasStoredKey && !key
        ? t("cloudSync.placeholderSaved")
        : t("cloudSync.placeholder")}
      disabled={loadingKey || savingKey || syncing}
    />
  </div>
  <div class="actions">
    <Button variant="primary" onclick={saveKey} disabled={loadingKey || savingKey || syncing || !key.trim()}>
       {savingKey ? t("cloudSync.saving") : t("cloudSync.saveKey")}
      </Button>
      <Button variant="secondary" onclick={syncNow} disabled={loadingKey || savingKey || syncing || !$cloudSyncEnabled}>{syncing ? t("cloudSync.syncing") : t("cloudSync.syncNow")}</Button>
   </div>
  {#if status}
    <p class="status" class:error={syncState === "error"} class:success={syncState === "success"} role="status" aria-live="polite">{status}</p>
  {/if}
</div>

<style>
  .cloud-sync {
    padding: 1rem;
    border: 1px solid var(--border, #333);
    border-radius: var(--radius-md, 8px);
    margin-top: 1rem;
    background: var(--bg-surface, var(--bg-alt, #1a1a1a));
  }
  .cloud-sync h3 {
    margin-top: 0;
    margin-bottom: 1rem;
  }
  .consent {
    display: flex;
    align-items: center;
    gap: 0.5rem;
    margin-bottom: 0.5rem;
    cursor: pointer;
  }
  .consent-required {
    margin: 0 0 0.5rem;
    font-size: 0.85rem;
  }
  .fields {
    margin: 0 0 1rem;
    font-size: 0.85rem;
    color: var(--fg-muted, #999);
  }
  .input-group {
    margin-bottom: 1rem;
    display: flex;
    flex-direction: column;
    gap: 0.5rem;
  }
  .input-group input {
    padding: 0.625rem 0.75rem;
    border: 1px solid var(--border, #333);
    border-radius: var(--radius-md, 8px);
    background: var(--bg, #000);
    color: var(--fg, #fff);
  }
  .actions {
    display: flex;
    gap: 0.5rem;
  }
  .status {
    margin-top: 1rem;
    font-size: 0.9rem;
    color: var(--fg-muted, #999);
  }
  .status.error {
    color: var(--danger, #f87171);
  }
  .status.success {
    color: var(--success, #4ade80);
  }
</style>
