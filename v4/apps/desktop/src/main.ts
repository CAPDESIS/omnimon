import { mount } from "svelte";
import App from "./App.svelte";
import { t } from "./lib/i18n";
import { logger, createGlobalErrorReporter } from "./lib/logger";
import { toast } from "./stores/toasts";

logger.debug("[main.ts] App initialization started");

// Surface window-level failures instead of dying silently in the
// console: always log, and toast at most once per cooldown window.
const reportGlobalError = createGlobalErrorReporter({
  showToast: () => {
    toast.error(t("errors.unexpectedTitle"), t("errors.unexpectedBody"));
  },
  log: (...args: unknown[]) => logger.error(...args),
});

window.addEventListener("error", (e) => {
  reportGlobalError(t("errors.unexpectedBody"), e.error || e.message);
});

window.addEventListener("unhandledrejection", (e) => {
  reportGlobalError(t("errors.unexpectedBody"), e.reason);
});

const app = mount(App, { target: document.getElementById("app")! });
logger.debug("[main.ts] App mounted successfully");

export default app;
