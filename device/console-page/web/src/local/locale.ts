/**
 * The local page's UI language: English by default, Chinese on request.
 *
 * A tiny external store (no provider) so the language switch in the topbar updates every
 * mounted component at once and survives reloads in localStorage. AI-provided task titles,
 * tool names, paths and other device data are never translated; only page-owned chrome uses
 * this store.
 */
import { useCallback, useSyncExternalStore } from "react";

export type Locale = "en" | "zh";

export const LOCALE_STORAGE_KEY = "summrise.locale";
export const DEFAULT_LOCALE: Locale = "en";

function readInitialLocale(): Locale {
  try {
    const stored = window.localStorage.getItem(LOCALE_STORAGE_KEY);
    if (stored === "zh" || stored === "en") return stored;
  } catch {
    /* storage unavailable: keep the default */
  }
  return DEFAULT_LOCALE;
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

/** Test seam: reset the in-memory language without throwing when storage is absent. */
export function resetLocaleForTest(next: Locale = DEFAULT_LOCALE): void {
  currentLocale = next === "zh" ? "zh" : "en";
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
