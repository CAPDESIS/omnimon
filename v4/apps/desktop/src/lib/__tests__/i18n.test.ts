import { get } from "svelte/store";

import { initI18n, locale, resolvedLocale, t, tPlural } from "../i18n";
import en from "../../locales/en.json";
import es from "../../locales/es.json";
import { localePreference } from "../../stores/preferences";

function collectLeafEntries(obj: Record<string, unknown>, prefix = ""): Map<string, string> {
  const out = new Map<string, string>();
  for (const [k, v] of Object.entries(obj)) {
    const key = prefix ? `${prefix}.${k}` : k;
    if (v !== null && typeof v === "object" && !Array.isArray(v)) {
      for (const [ck, cv] of collectLeafEntries(v as Record<string, unknown>, key)) {
        out.set(ck, cv);
      }
    } else {
      out.set(key, String(v));
    }
  }
  return out;
}

function extractPlaceholders(value: string): string[] {
  return [...value.matchAll(/\{(\w+)\}/g)].map((m) => m[1]).sort();
}

describe("i18n", () => {
  beforeEach(() => {
    locale.set("en");
    localePreference.set("auto");
  });

  it("renders English by default", () => {
    expect(t("settings.aiTitle")).toBe("AI Settings");
  });

  it("applies Spanish when locale changes", () => {
    locale.set("es");
    expect(t("settings.aiTitle")).toBe("Ajustes de IA");
    expect(t("toolbar.aiAnalyze")).toBe("Analizar IA");
    expect(t("networkAlerts.types.new_external_connection")).toBe("Nueva conexión externa");
  });

  it("resolves empty-state and toolbar keys instead of printing the path", () => {
    expect(t("securityReport.noFindings")).not.toBe("securityReport.noFindings");
    expect(t("securityReport.noFindingsDesc")).not.toBe("securityReport.noFindingsDesc");
    expect(t("tabs.focusErrorTitle")).not.toBe("tabs.focusErrorTitle");
    expect(t("toolbar.fontSize")).not.toBe("toolbar.fontSize");
    expect(t("processes.killMissingIdentity")).not.toBe("processes.killMissingIdentity");
    locale.set("es");
    expect(t("securityReport.noFindings")).not.toBe("securityReport.noFindings");
    expect(t("tabs.focusErrorTitle")).not.toBe("tabs.focusErrorTitle");
    expect(t("processes.killMissingIdentity")).not.toBe("processes.killMissingIdentity");
  });

  it("falls back to key when translation does not exist", () => {
    locale.set("es");
    expect(t("missing.path.key")).toBe("missing.path.key");
  });

  it("interpolates params and preserves unknown placeholders", () => {
    expect(t("process.browserTabs", { count: 3 })).toBe("Browser Tabs (3)");
    locale.set("es");
    expect(t("process.browserTabs", { count: 3 })).toBe("Pestañas del navegador (3)");
    expect(t("aiChat.errorGeneric")).toBe("Error al procesar la solicitud: {msg}");
  });

  it("initializes locale from saved preference", () => {
    initI18n("es");
    expect(get(locale)).toBe("es");
  });

  it("ignora locales invalidos al inicializar", () => {
    locale.set("en");
    initI18n("fr" as never);
    expect(get(locale)).toBe("en");
  });

  it("resolves auto locale from navigator y cae a en cuando no existe", () => {
    const langSpy = vi.spyOn(window.navigator, "language", "get").mockReturnValue("es-ES");
    initI18n("auto");
    expect(get(resolvedLocale)).toBe("es");
    langSpy.mockRestore();

    const unsupportedSpy = vi.spyOn(window.navigator, "language", "get").mockReturnValue("pt-BR");
    initI18n("auto");
    expect(get(resolvedLocale)).toBe("en");
    unsupportedSpy.mockRestore();
  });

  it("keeps locale in app state via localePreference store", () => {
    const unsub = localePreference.subscribe((val) => {
      locale.set(val);
    });

    localePreference.set("es");
    expect(get(localePreference)).toBe("es");
    expect(t("settings.language")).toBe("Idioma");

    localePreference.set("en");
    expect(get(localePreference)).toBe("en");
    expect(t("settings.language")).toBe("Language");

    unsub();
  });

  it("keeps en.json and es.json leaf keys and placeholders in parity (#155)", () => {
    const enLeaves = collectLeafEntries(en as Record<string, unknown>);
    const esLeaves = collectLeafEntries(es as Record<string, unknown>);
    const enKeys = [...enLeaves.keys()].sort();
    const esKeys = [...esLeaves.keys()].sort();
    expect(esKeys).toEqual(enKeys);

    const mismatchedPlaceholders: string[] = [];
    for (const key of enKeys) {
      const ep = extractPlaceholders(enLeaves.get(key) ?? "");
      const sp = extractPlaceholders(esLeaves.get(key) ?? "");
      if (ep.join(",") !== sp.join(",")) {
        mismatchedPlaceholders.push(`${key}: en=[${ep}] es=[${sp}]`);
      }
    }
    expect(mismatchedPlaceholders).toEqual([]);
  });

  it("uses Intl.PluralRules for singular vs plural including zero (#155)", () => {
    locale.set("en");
    expect(tPlural(0, "securityBadge.mitreSingular", "securityBadge.mitrePlural")).toBe("0 MITRE threats detected");
    expect(tPlural(1, "securityBadge.mitreSingular", "securityBadge.mitrePlural")).toBe("1 MITRE threat detected");
    expect(tPlural(2, "securityBadge.mitreSingular", "securityBadge.mitrePlural")).toBe("2 MITRE threats detected");

    locale.set("es");
    expect(tPlural(0, "table.tabsOpen", "table.tabsOpenPlural", { browser: "Chrome" })).toBe("0 pestañas de Chrome abiertas");
    expect(tPlural(1, "table.tabsOpen", "table.tabsOpenPlural", { browser: "Chrome" })).toBe("1 pestaña de Chrome abierta");
    expect(tPlural(3, "table.tabsOpen", "table.tabsOpenPlural", { browser: "Chrome" })).toBe("3 pestañas de Chrome abiertas");
  });
});
