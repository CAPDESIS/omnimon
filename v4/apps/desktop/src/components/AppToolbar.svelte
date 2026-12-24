<script lang="ts">
  import { isTauri } from "@tauri-apps/api/core";
  import { Settings } from "lucide-svelte";
  import { t, modKey } from "../lib/i18n";
  import { openAppUrl } from "../lib/externalLinks";
  import { toast } from "../stores/toasts";
  import { MAX_FONT_SIZE, MIN_FONT_SIZE } from "../stores/preferences";
  import AlertPanel from "./AlertPanel.svelte";
  import Button from "./Button.svelte";
  import InfoPopover from "./InfoPopover.svelte";

  const sponsorUrl = "https://github.com/sponsors/chochy2001";
  const isDesktop = isTauri();

  // In the Tauri webview a target=_blank anchor may open nothing; route
  // external links through the shell plugin there (#164). Web keeps the
  // plain anchor. Failures surface as a toast instead of a dead click.
  async function openSponsorLink() {
    try {
      await openAppUrl(sponsorUrl);
    } catch {
      toast.error(t("toast.linkOpenFailedTitle"), sponsorUrl);
    }
  }

  interface Props {
    searchValue: string;
    onsearch: (event: Event) => void;
    onclearsearch: () => void;
    selectedCount: number;
    selectedRamMB: number;
    grouping: boolean;
    totalFindings: number;
    aiLoading: boolean;
    aiProfile: string;
    fontSize: number;
    onselectall: () => void;
    onselectnone: () => void;
    onkillselected: () => void;
    ontogglegrouping: () => void;
    onchangepofile: (value: string) => void;
    onanalyze: () => void;
    onopensecurity: () => void;
    ontoggledashboard: () => void;
    dashboardCollapsed: boolean;
    ontoggleautomations: () => void;
    onopenplugins: () => void;
    onopensettings: () => void;
    onopenhelp: () => void;
    ondecreasefont: () => void;
    onincreasefont: () => void;
    onsetfont?: (value: number) => void;
  }

  let {
    searchValue,
    onsearch,
    onclearsearch,
    selectedCount,
    selectedRamMB,
    grouping,
    totalFindings,
    aiLoading,
    aiProfile,
    fontSize,
    onselectall,
    onselectnone,
    onkillselected,
    ontogglegrouping,
    onchangepofile,
    onanalyze,
    onopensecurity,
    ontoggledashboard,
    dashboardCollapsed,
    ontoggleautomations,
    onopenplugins,
    onopensettings,
    onopenhelp,
    ondecreasefont,
    onincreasefont,
    onsetfont,
  }: Props = $props();

  const PROFILE_LABEL_KEYS: Record<string, string> = {
    general: "toolbar.general",
    developer: "toolbar.developer",
    gaming: "toolbar.gaming",
    battery: "toolbar.batterySaver",
  };

  const PROFILE_DESC_KEYS: Record<string, string> = {
    general: "toolbar.generalDesc",
    developer: "toolbar.developerDesc",
    gaming: "toolbar.gamingDesc",
    battery: "toolbar.batteryDesc",
  };

  function profileLabel(id: string): string {
    return PROFILE_LABEL_KEYS[id] ? t(PROFILE_LABEL_KEYS[id]) : id;
  }

  function profileDescription(id: string): string {
    return PROFILE_DESC_KEYS[id] ? t(PROFILE_DESC_KEYS[id]) : "";
  }
</script>

<header class="toolbar-shell">
  <div class="toolbar-topline">
    <div class="search-wrapper">
      <svg class="search-icon" viewBox="0 0 16 16" width="13" height="13" fill="none" stroke="currentColor" stroke-width="1.5">
        <circle cx="6.5" cy="6.5" r="5"/>
        <line x1="10" y1="10" x2="14" y2="14"/>
      </svg>
      <input
        class="search"
        type="text"
        maxlength={256}
        placeholder={t("toolbar.searchPlaceholder", { mod: modKey() })}
        aria-label={t("toolbar.searchLabel")}
        value={searchValue}
        oninput={onsearch}
      />
      {#if searchValue}
        <button class="search-clear" onclick={onclearsearch} aria-label={t("toolbar.clearSearch")}>×</button>
      {/if}
    </div>

    <Button
      class="btn-sponsor"
      variant="ghost"
      href={isDesktop ? undefined : sponsorUrl}
      target={isDesktop ? undefined : "_blank"}
      rel={isDesktop ? undefined : "noopener noreferrer"}
      onclick={isDesktop ? () => void openSponsorLink() : undefined}
      title={t("settings.sponsorTitle")}
    >
      <svg viewBox="0 0 16 16" width="12" height="12" fill="currentColor">
        <path fill-rule="evenodd" d="M4.25 2.5c-1.336 0-2.75 1.164-2.75 3 0 2.15 1.58 4.144 3.365 5.682A20.565 20.565 0 008 13.393a20.561 20.561 0 003.135-2.211C12.92 9.644 14.5 7.65 14.5 5.5c0-1.836-1.414-3-2.75-3-1.373 0-2.609.986-3.029 2.456a.75.75 0 01-1.442 0C6.859 3.486 5.623 2.5 4.25 2.5zM8 14.25l-.345.666-.002-.001-.006-.003-.018-.01a7.643 7.643 0 01-.31-.17 22.075 22.075 0 01-3.434-2.414C2.045 10.731 0 8.35 0 5.5 0 2.836 2.086 1 4.25 1 5.797 1 7.153 1.802 8 3.02 8.847 1.802 10.203 1 11.75 1 13.914 1 16 2.836 16 5.5c0 2.85-2.045 5.231-3.885 6.818a22.08 22.08 0 01-3.744 2.584l-.018.01-.006.003h-.002L8 14.25z"></path>
      </svg>
      <span>{t("settings.sponsor")}</span>
    </Button>

    <div class="selection-cluster">
      <div class="btn-group">
        <Button active={grouping} cooldownMs={0} onclick={ontogglegrouping} title={t("toolbar.toggleGrouping")}>
          <svg viewBox="0 0 16 16" width="12" height="12" fill="currentColor">
            <rect x="1" y="1" width="5" height="5" rx="1"/>
            <rect x="1" y="9" width="5" height="5" rx="1"/>
            <rect x="9" y="1" width="5" height="5" rx="1"/>
            <rect x="9" y="9" width="5" height="5" rx="1"/>
          </svg>
          <span>{t("toolbar.groups")}</span>
        </Button>
        <Button variant="secondary" cooldownMs={0} onclick={onselectall}>{t("toolbar.all")}</Button>
        <Button variant="secondary" cooldownMs={0} onclick={onselectnone}>{t("toolbar.none")}</Button>
      </div>
      <Button variant="danger" onclick={onkillselected} disabled={selectedCount === 0} aria-label={t("toolbar.closeSelected")}>
        {t("toolbar.close")}{#if selectedCount > 0}&nbsp;({selectedCount} · {selectedRamMB.toFixed(0)} MB){/if}
      </Button>
    </div>
  </div>

  <div class="toolbar-secondary">
    <div class="profile-strip">
      <div class="profile-copy">
        <div class="profile-eyebrow">{t("toolbar.aiProfile")}</div>
        <div class="profile-desc">{profileDescription(aiProfile)}</div>
      </div>
      <select class="profile-select" value={aiProfile} onchange={(e: Event) => onchangepofile((e.target as HTMLSelectElement).value)} aria-label={t("toolbar.aiProfile")} title={t("toolbar.profileHelp")}>
        <option value="general">{profileLabel("general")}</option>
        <option value="developer">{profileLabel("developer")}</option>
        <option value="gaming">{profileLabel("gaming")}</option>
        <option value="battery">{profileLabel("battery")}</option>
      </select>
      <InfoPopover label={t("toolbar.aiProfile")} content={t("toolbar.profileBehavior")} />
      <Button variant="primary" onclick={onanalyze} disabled={aiLoading}>{aiLoading ? t("toolbar.analyzing") : t("toolbar.aiAnalyze")}</Button>
    </div>

    <div class="toolbar-actions">
      <AlertPanel />
      <Button class="toolbar-action-button" variant="secondary" onclick={onopensecurity} title={t("toolbar.securityFindings", { count: String(totalFindings) })}>
        <svg viewBox="0 0 16 16" width="12" height="12" fill="currentColor"><path d="M8 0L2 3v5c0 4 2.6 6.5 6 8 3.4-1.5 6-4 6-8V3L8 0zm0 2l4 2v4c0 3-1.9 5-4 6.3C5.9 13 4 11 4 8V4l4-2zm-1 4v3h2V6H7zm0 4v1.5h2V10H7z"/></svg>
        <span>{t("toolbar.security")}</span>
        {#if totalFindings > 0}<span class="findings-badge">{totalFindings}</span>{/if}
      </Button>
      <Button class="toolbar-action-button" variant="secondary" cooldownMs={0} onclick={ontoggledashboard} title={dashboardCollapsed ? t("toolbar.showDashboard") : t("toolbar.hideDashboard")}>
        <svg viewBox="0 0 16 16" width="12" height="12" fill="currentColor">
          {#if dashboardCollapsed}
            <path d="M3 4h10v1H3zM3 7h10v1H3zM3 10h10v1H3z"/>
          {:else}
            <path d="M1 1h6v6H1zM9 1h6v6H9zM1 9h6v6H1zM9 9h6v6H9z" fill="none" stroke="currentColor" stroke-width="1.2"/>
          {/if}
        </svg>
        <span>{t("toolbar.dashboard")}</span>
      </Button>
      <Button class="toolbar-action-button" variant="secondary" onclick={ontoggleautomations} title={t("toolbar.automations")}><span>●</span><span>{t("toolbar.automations")}</span></Button>
      <Button class="toolbar-action-button" variant="secondary" onclick={onopenplugins} title={t("toolbar.plugins")}><span>Lua</span><span>{t("toolbar.plugins")}</span></Button>
      <Button class="toolbar-action-button" variant="secondary" onclick={onopensettings} title={t("toolbar.aiSettings")}><span><Settings size={14} /></span><span>{t("toolbar.aiSettings")}</span></Button>
      <Button class="toolbar-action-button" variant="secondary" onclick={onopenhelp} title={t("toolbar.helpCenter")}><span class="btn-icon-glyph">?</span><span>{t("toolbar.helpCenter")}</span></Button>
      <div class="font-controls">
        <Button variant="ghost" size="icon" cooldownMs={0} onclick={ondecreasefont} title={t("toolbar.decreaseFont", { mod: modKey() })} aria-label={t("toolbar.decreaseFontLabel")}>A-</Button>
        <input
          type="number"
          value={fontSize}
          min={MIN_FONT_SIZE}
          max={MAX_FONT_SIZE}
          class="font-size-input"
          aria-label={t("toolbar.fontSize")}
          oninput={(e) => {
            const raw = Number(e.currentTarget.value);
            // Clamping here would turn the "1" of "16" into 8 while typing.
            if (raw >= MIN_FONT_SIZE && raw <= MAX_FONT_SIZE) onsetfont?.(Math.round(raw));
          }}
          onchange={(e) => {
            const raw = Number(e.currentTarget.value);
            const typed = e.currentTarget.value.trim() !== "" && Number.isFinite(raw);
            const next = typed ? Math.min(MAX_FONT_SIZE, Math.max(MIN_FONT_SIZE, Math.round(raw))) : fontSize;
            onsetfont?.(next);
            e.currentTarget.value = String(next);
          }}
        />
        <Button variant="ghost" size="icon" cooldownMs={0} onclick={onincreasefont} title={t("toolbar.increaseFont", { mod: modKey() })} aria-label={t("toolbar.increaseFontLabel")}>A+</Button>
      </div>
    </div>
  </div>
</header>

<style>
  .toolbar-shell {
    display: flex;
    flex-direction: column;
    gap: 10px;
    padding: 10px 12px 12px;
    background: var(--bg-alt);
    border-bottom: 1px solid var(--border);
  }

  .toolbar-topline,
  .toolbar-secondary {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 10px;
    flex-wrap: wrap;
  }

  .search-wrapper {
    position: relative;
    display: flex;
    align-items: center;
    max-width: 360px;
    flex: 1 1 280px;
  }

  .search-icon {
    position: absolute;
    left: 8px;
    color: var(--fg-dim);
    pointer-events: none;
  }

  .search {
    width: 100%;
    padding: 10px 30px 10px 30px;
    border: 1px solid var(--border);
    border-radius: 999px;
    background: color-mix(in srgb, var(--bg) 90%, white 5%);
    color: var(--fg);
    outline: none;
    transition: border-color 0.18s ease, box-shadow 0.18s ease, transform 0.18s ease;
  }

  .search:focus {
    border-color: var(--accent);
    box-shadow: 0 0 0 4px color-mix(in srgb, var(--accent) 14%, var(--bg));
    transform: translateY(-1px);
  }

  .search-clear {
    position: absolute;
    right: 8px;
    width: 20px;
    height: 20px;
    border: none;
    border-radius: 999px;
    background: transparent;
    color: var(--fg-dim);
    cursor: pointer;
  }

  .selection-cluster,
  .toolbar-actions,
  .profile-strip,
  .font-controls {
    display: flex;
    align-items: center;
    gap: 8px;
    flex-wrap: wrap;
  }

  .profile-strip {
    flex: 1 1 320px;
    padding: 10px 12px;
    border: 1px solid var(--border);
    border-radius: 14px;
    background: color-mix(in srgb, var(--bg-surface, var(--bg-alt)) 92%, white 3%);
  }

  .profile-copy {
    display: flex;
    flex-direction: column;
    gap: 2px;
    min-width: 180px;
  }

  .profile-eyebrow {
    font-size: calc(var(--base-font-size, 12px) * 0.72);
    text-transform: uppercase;
    letter-spacing: 0.5px;
    color: var(--fg-dim);
    font-weight: 700;
  }

  .profile-desc {
    font-size: calc(var(--base-font-size, 12px) * 0.8);
    color: var(--fg-dim);
    line-height: 1.35;
  }

  .profile-select {
    transition: transform 0.18s ease, box-shadow 0.18s ease, border-color 0.18s ease, background 0.18s ease;
  }

  .profile-select:hover,
  .profile-select:focus-visible {
    transform: translateY(-1px);
    box-shadow: 0 8px 22px rgba(0,0,0,0.18);
  }

  :global(.btn-sponsor) {
    border-color: var(--accent);
    color: var(--accent);
  }

  :global(.toolbar-action-button) {
    min-width: 0;
  }

  .btn-icon-glyph {
    width: 16px;
    height: 16px;
    display: inline-flex;
    align-items: center;
    justify-content: center;
    border: 1px solid currentColor;
    border-radius: 999px;
    font-size: 11px;
    line-height: 1;
  }

  @media (max-width: 980px) {
    .toolbar-topline,
    .toolbar-secondary {
      align-items: stretch;
    }

    .search-wrapper,
    .profile-strip {
      max-width: 100%;
      width: 100%;
    }
  }
  .font-size-input {
    width: 48px;
    height: 28px;
    text-align: center;
    border: 1px solid var(--border);
    border-radius: 6px;
    background: color-mix(in srgb, var(--bg-surface, var(--bg-alt)) 92%, white 3%);
    color: var(--fg);
    font-size: 13px;
    font-weight: 600;
  }
  .font-size-input::-webkit-inner-spin-button,
  .font-size-input::-webkit-outer-spin-button {
    opacity: 1;
  }
</style>
