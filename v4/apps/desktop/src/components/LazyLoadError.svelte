<script lang="ts">
  import { t } from "../lib/i18n";
  import Button from "./Button.svelte";

  interface Props {
    onretry: () => void;
  }

  let { onretry }: Props = $props();
</script>

<div class="lazy-load-error" role="alert">
  <span>{t("common.loadError")}</span>
  <Button variant="secondary" size="sm" onclick={onretry}>{t("common.retry")}</Button>
</div>

<style>
  .lazy-load-error {
    display: flex;
    align-items: center;
    gap: 12px;
    padding: 16px;
  }
</style>
