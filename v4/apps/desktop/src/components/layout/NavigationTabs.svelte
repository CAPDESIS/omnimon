<script lang="ts">
  import { t } from "../../lib/i18n";

  type NavTab = "processes" | "network" | "browser" | "aichat" | "settings";

  let {
    activeTab,
    ontabchange,
    showNetwork = true,
    showBrowser = true
  }: {
    activeTab: NavTab;
    ontabchange: (tab: NavTab) => void;
    showNetwork?: boolean;
    showBrowser?: boolean;
  } = $props();

  const ALL_TABS: NavTab[] = ["processes", "network", "browser", "aichat", "settings"];

  function visibleTabs(): NavTab[] {
    return ALL_TABS.filter(
      (tab) => (tab !== "network" || showNetwork) && (tab !== "browser" || showBrowser),
    );
  }

  // APG tabs pattern (#132), same shape as NetworkMap's tab bar:
  // automatic activation + roving tabindex + focus follows selection.
  function onTabListKeydown(event: KeyboardEvent) {
    const tabs = visibleTabs();
    const current = tabs.indexOf(activeTab);
    let nextIndex: number;
    switch (event.key) {
      case "ArrowRight":
      case "ArrowDown":
        nextIndex = (current + 1) % tabs.length;
        break;
      case "ArrowLeft":
      case "ArrowUp":
        nextIndex = (current - 1 + tabs.length) % tabs.length;
        break;
      case "Home":
        nextIndex = 0;
        break;
      case "End":
        nextIndex = tabs.length - 1;
        break;
      default:
        return;
    }
    event.preventDefault();
    const next = tabs[nextIndex];
    ontabchange(next);
    document.getElementById(`nav-tab-${next}`)?.focus();
  }
</script>

<div class="tabs-container" role="tablist" onkeydown={onTabListKeydown}>
  <button
    role="tab"
    id="nav-tab-processes"
    aria-controls="nav-panel-processes"
    tabindex={activeTab === "processes" ? 0 : -1}
    class="tab"
    class:active={activeTab === "processes"}
    aria-selected={activeTab === "processes"}
    onclick={() => ontabchange("processes")}
  >
      {t("common.processes", { count: 0 }).split(' ')[0]}
  </button>

  {#if showNetwork}
    <button
      role="tab"
      id="nav-tab-network"
      aria-controls="nav-panel-network"
      tabindex={activeTab === "network" ? 0 : -1}
      class="tab"
      class:active={activeTab === "network"}
      aria-selected={activeTab === "network"}
      onclick={() => ontabchange("network")}
    >
      {t("common.networkMap")}
    </button>
  {/if}

  {#if showBrowser}
    <button
      role="tab"
      id="nav-tab-browser"
      aria-controls="nav-panel-browser"
      tabindex={activeTab === "browser" ? 0 : -1}
      class="tab"
      class:active={activeTab === "browser"}
      aria-selected={activeTab === "browser"}
      onclick={() => ontabchange("browser")}
    >
      {t("common.browserTabs")}
    </button>
  {/if}

  <button
    role="tab"
    id="nav-tab-aichat"
    aria-controls="nav-panel-aichat"
    tabindex={activeTab === "aichat" ? 0 : -1}
    class="tab"
    class:active={activeTab === "aichat"}
    aria-selected={activeTab === "aichat"}
    onclick={() => ontabchange("aichat")}
  >
    {t("aiChat.title")}
  </button>

  <div class="tab-spacer"></div>

  <button
    role="tab"
    id="nav-tab-settings"
    aria-controls="nav-panel-settings"
    tabindex={activeTab === "settings" ? 0 : -1}
    class="tab tab-settings"
    class:active={activeTab === "settings"}
    aria-selected={activeTab === "settings"}
    onclick={() => ontabchange("settings")}
  >
    {t("profileSettings.title")}
  </button>
</div>

<style>
  .tabs-container {
    display: flex;
    flex-direction: row;
    background: var(--bg-secondary, #121214);
    border-bottom: 1px solid var(--border-subtle, #2a2a3a);
    padding: 0 8px;
    gap: 2px;
    flex-shrink: 0;
  }
  
  .tab {
    background: transparent;
    border: none;
    color: var(--text-secondary, #888);
    padding: 10px 16px;
    font-size: calc(var(--base-font-size) * 1.1);
    cursor: pointer;
    border-bottom: 2px solid transparent;
    transition: all 0.2s;
    outline: none;
    user-select: none;
    border-radius: 4px 4px 0 0;
  }
  
  .tab:hover {
    color: var(--text-primary, #ededef);
    background: var(--bg-hover, #1a1a1e);
  }

  /* Visible keyboard focus (WCAG 2.4.7): .tab removes the outline, so
     :focus-visible must restore an unmistakable indicator. */
  .tab:focus-visible {
    color: var(--text-primary, #ededef);
    background: var(--bg-hover, #1a1a1e);
    outline: 2px solid var(--accent, #007aff);
    outline-offset: -2px;
  }
  
  .tab.active {
    color: var(--accent, #007aff);
    border-bottom: 2px solid var(--accent, #007aff);
    font-weight: 500;
  }
  
  .tab-spacer {
    flex: 1;
  }

  .tab-settings {
    font-weight: 600;
    color: var(--accent);
  }

  @media (pointer: coarse) {
    .tab {
      min-height: 44px;
    }
  }
</style>
