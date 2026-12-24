import { writable, derived, get } from "svelte/store";
import { createSubscriber } from "svelte/reactivity";
import * as enModule from "../locales/en.json";
import * as esModule from "../locales/es.json";

export type LocaleCode = "en" | "es" | "auto";

function normalizeLocaleModule(mod: Record<string, unknown>): Record<string, unknown> {
  const fromDefault = mod.default;
  if (fromDefault && typeof fromDefault === "object") {
    return fromDefault as Record<string, unknown>;
  }
  return mod;
}

const en = normalizeLocaleModule(enModule as unknown as Record<string, unknown>);
const es = normalizeLocaleModule(esModule as unknown as Record<string, unknown>);

const translations: Record<string, Record<string, unknown>> = { en, es };

export const locale = writable<LocaleCode>("en");

export const resolvedLocale = derived(locale, ($locale) => {
  if ($locale !== "auto") return $locale;
  if (typeof navigator !== "undefined") {
    const lang = navigator.language.slice(0, 2);
    if (lang in translations) return lang;
  }
  return "en";
});

function resolve(obj: unknown, path: string): string | undefined {
  const parts = path.split(".");
  let current: unknown = obj;
  for (const part of parts) {
    if (current == null || typeof current !== "object") return undefined;
    current = (current as Record<string, unknown>)[part];
  }
  return typeof current === "string" ? current : undefined;
}

function interpolate(template: string, params?: Record<string, string | number>): string {
  if (!params) return template;
  return template.replace(/\{(\w+)\}/g, (_, key) =>
    key in params ? String(params[key]) : `{${key}}`,
  );
}

/** Returns the platform-appropriate modifier key label (Cmd on macOS, Ctrl elsewhere). */
export function modKey(): string {
  if (typeof navigator !== "undefined" && navigator.userAgent.toLowerCase().includes("mac")) {
    return "Cmd";
  }
  return "Ctrl";
}

// `get()` is invisible to Svelte 5 templates, so text rendered with t() kept
// the old language after a locale switch while <html lang> already changed.
// Calling this inside t() makes every template or $derived expression that
// uses t() re-run when the resolved locale changes (no-op outside effects).
export const trackLocale = createSubscriber((update) => {
  let initial = true;
  return resolvedLocale.subscribe(() => {
    if (initial) {
      initial = false;
      return;
    }
    update();
  });
});

// Resolved-template memo for param-less lookups (#154): resolve() walks
// the nested locale object on every call and t() runs per row/card.
// Parametric calls skip the cache (interpolation stays per-call).
const templateCache = new Map<string, string>();

export function t(key: string, params?: Record<string, string | number>): string {
  trackLocale();
  const lang = get(resolvedLocale);
  if (!params) {
    const cacheKey = `${lang}\0${key}`;
    const cached = templateCache.get(cacheKey);
    if (cached !== undefined) return cached;
    const value = resolve(translations[lang], key) ?? resolve(translations.en, key) ?? key;
    if (templateCache.size >= 4096) templateCache.clear();
    templateCache.set(cacheKey, value);
    return value;
  }
  const value = resolve(translations[lang], key) ?? resolve(translations.en, key) ?? key;
  return interpolate(value, params);
}

const pluralRulesCache = new Map<string, Intl.PluralRules>();

function getPluralRules(lang: string): Intl.PluralRules {
  let rules = pluralRulesCache.get(lang);
  if (!rules) {
    rules = new Intl.PluralRules(lang);
    pluralRulesCache.set(lang, rules);
  }
  return rules;
}

export function tPlural(
  count: number,
  singularKey: string,
  pluralKey: string,
  params?: Record<string, string | number>,
): string {
  trackLocale();
  const lang = get(resolvedLocale);
  const key = getPluralRules(lang).select(count) === "one" ? singularKey : pluralKey;
  return t(key, { count, ...params });
}

export function initI18n(savedLocale?: LocaleCode): void {
  if (savedLocale && (savedLocale === "en" || savedLocale === "es" || savedLocale === "auto")) {
    locale.set(savedLocale);
  }
}
