/**
 * The local page's UI language: Chinese when the browser prefers Chinese (or the operator
 * switched to it), English otherwise.
 *
 * A tiny external store (no provider) so the language switch in the topbar updates every
 * mounted component at once and survives reloads in localStorage. A stored manual choice
 * (`summrise.locale` = "zh" | "en") always wins; with no stored choice the browser's preferred
 * language decides. AI-provided task titles, tool names, paths and other device data are never
 * translated; only page-owned chrome uses this store.
 */
import { useCallback, useSyncExternalStore } from "react";

export type Locale = "en" | "zh";

export const LOCALE_STORAGE_KEY = "summrise.locale";
export const DEFAULT_LOCALE: Locale = "en";

/**
 * The browser-language rule: the preferred language tag (`navigator.languages[0]`, else
 * `navigator.language`) starting with "zh" (case-insensitive) selects Chinese; every other
 * language falls back to {@link DEFAULT_LOCALE}. Pure so the rule is testable without a DOM.
 */
export function localeFromBrowserLanguage(
  languages?: readonly string[] | null,
  language?: string | null
): Locale {
  const preferred = (languages?.[0] ?? language ?? "").trim().toLowerCase();
  return preferred.startsWith("zh") ? "zh" : DEFAULT_LOCALE;
}

/** The complete initial-language rule: a stored manual choice wins, else the browser language. */
export function resolveInitialLocale(
  stored: string | null | undefined,
  languages?: readonly string[] | null,
  language?: string | null
): Locale {
  if (stored === "zh" || stored === "en") return stored;
  return localeFromBrowserLanguage(languages, language);
}

function readBrowserLanguage(): { languages: readonly string[] | undefined; language: string | undefined } {
  if (typeof navigator === "undefined") return { languages: undefined, language: undefined };
  return {
    languages: Array.isArray(navigator.languages) ? navigator.languages : undefined,
    language: typeof navigator.language === "string" ? navigator.language : undefined
  };
}

function readInitialLocale(): Locale {
  let stored: string | null = null;
  try {
    stored = window.localStorage.getItem(LOCALE_STORAGE_KEY);
  } catch {
    /* storage unavailable: fall back to the browser language */
  }
  const { languages, language } = readBrowserLanguage();
  return resolveInitialLocale(stored, languages, language);
}

let currentLocale: Locale | null = null;
const listeners = new Set<() => void>();

function ensureLocale(): Locale {
  if (currentLocale === null) currentLocale = readInitialLocale();
  return currentLocale;
}

/** Current UI language. Reads lazily so tests/module import do not touch localStorage early. */
export function getLocale(): Locale {
  return ensureLocale();
}

/** Switch the UI language now, persist it, and notify every subscribed component. */
export function setLocale(next: Locale): void {
  const resolved: Locale = next === "zh" ? "zh" : "en";
  if (ensureLocale() === resolved) return;
  currentLocale = resolved;
  try {
    window.localStorage.setItem(LOCALE_STORAGE_KEY, resolved);
  } catch {
    /* keep the in-memory choice when storage is unavailable */
  }
  for (const listener of listeners) listener();
}

/**
 * Test seam: reset the in-memory language and clear the stored manual choice without throwing
 * when storage is absent. With `next`, pin that language; without it, the next read resolves from
 * the browser language again.
 */
export function resetLocaleForTest(next?: Locale): void {
  currentLocale = next === undefined ? null : next === "zh" ? "zh" : "en";
  try {
    window.localStorage.removeItem(LOCALE_STORAGE_KEY);
  } catch {
    /* ignore */
  }
  for (const listener of listeners) listener();
}

export function subscribeLocale(listener: () => void): () => void {
  listeners.add(listener);
  return () => {
    listeners.delete(listener);
  };
}

export function useLocale(): [Locale, (next: Locale) => void] {
  const locale = useSyncExternalStore(subscribeLocale, getLocale, getLocale);
  const change = useCallback((next: Locale) => setLocale(next), []);
  return [locale, change];
}

/** One-line helper for a single pair of strings inside a component. */
export function useTr(): (zh: string, en: string) => string {
  const [locale] = useLocale();
  return useCallback((zh: string, en: string) => (locale === "zh" ? zh : en), [locale]);
}

/**
 * Non-hook pair picker for pure helpers and module-level copy read during render.
 * Components that use it must still subscribe through `useLocale()`/`useTr()` (directly or via
 * a parent that re-renders them) so a language switch repaints the new text.
 */
export function tr(zh: string, en: string): string {
  return getLocale() === "zh" ? zh : en;
}
