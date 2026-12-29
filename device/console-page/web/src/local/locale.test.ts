import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import {
  DEFAULT_LOCALE,
  LOCALE_STORAGE_KEY,
  getLocale,
  localeFromBrowserLanguage,
  resetLocaleForTest,
  resolveInitialLocale,
  setLocale
} from "./locale";

describe("the default locale follows the browser language", () => {
  beforeEach(() => {
    resetLocaleForTest();
  });

  afterEach(() => {
    vi.restoreAllMocks();
    resetLocaleForTest("zh");
  });

  it("chooses zh for a preferred zh language and en for every other or missing language", () => {
    expect(localeFromBrowserLanguage(["zh-CN", "en-US"], "zh-CN")).toBe("zh");
    expect(localeFromBrowserLanguage(["ZH-TW"], "en-US")).toBe("zh");
    expect(localeFromBrowserLanguage(undefined, "zh-Hans")).toBe("zh");
    expect(localeFromBrowserLanguage(["en-US", "zh-CN"], "zh-CN")).toBe("en");
    expect(localeFromBrowserLanguage(["fr-FR"], "fr-FR")).toBe("en");
    expect(localeFromBrowserLanguage(undefined, undefined)).toBe(DEFAULT_LOCALE);
    expect(localeFromBrowserLanguage([], "")).toBe("en");
    expect(DEFAULT_LOCALE).toBe("en");
  });

  it("lets a stored manual choice win over the browser language, ignoring invalid stored values", () => {
    expect(resolveInitialLocale("en", ["zh-CN"], "zh-CN")).toBe("en");
    expect(resolveInitialLocale("zh", ["en-US"], "en-US")).toBe("zh");
    expect(resolveInitialLocale(null, ["zh-CN"], "zh-CN")).toBe("zh");
    expect(resolveInitialLocale("fr", ["zh-CN"], "zh-CN")).toBe("zh");
    expect(resolveInitialLocale(undefined, ["en-US"], "en-US")).toBe("en");
  });

  it("reads navigator.languages first, then navigator.language, then the English fallback", () => {
    const languages = vi.spyOn(window.navigator, "languages", "get").mockReturnValue(["zh-CN", "zh"]);
    const language = vi.spyOn(window.navigator, "language", "get").mockReturnValue("zh-CN");
    expect(getLocale()).toBe("zh");
    expect(languages).toHaveBeenCalled();
    language.mockRestore();
    languages.mockRestore();

    const enLangs = vi.spyOn(window.navigator, "languages", "get").mockReturnValue(["en-US", "en"]);
    const zhLanguage = vi.spyOn(window.navigator, "language", "get").mockReturnValue("zh-CN");
    resetLocaleForTest();
    // The first preferred language wins even when navigator.language differs.
    expect(getLocale()).toBe("en");
    enLangs.mockRestore();
    zhLanguage.mockRestore();

    const noLangs = vi.spyOn(window.navigator, "languages", "get").mockReturnValue([]);
    const zhOnly = vi.spyOn(window.navigator, "language", "get").mockReturnValue("zh-CN");
    resetLocaleForTest();
    expect(getLocale()).toBe("zh");
    noLangs.mockRestore();
    zhOnly.mockRestore();
  });

  it("honors a stored zh/en choice and falls back to the browser for an unrecognized value", () => {
    vi.spyOn(window.navigator, "languages", "get").mockReturnValue(["zh-CN", "zh"]);
    vi.spyOn(window.navigator, "language", "get").mockReturnValue("zh-CN");

    window.localStorage.setItem(LOCALE_STORAGE_KEY, "en");
    expect(getLocale()).toBe("en");

    resetLocaleForTest();
    window.localStorage.setItem(LOCALE_STORAGE_KEY, "fr");
    expect(getLocale()).toBe("zh");
  });

  it("persists a manual switch and keeps honoring it over the browser language", () => {
    vi.spyOn(window.navigator, "languages", "get").mockReturnValue(["en-US", "en"]);
    vi.spyOn(window.navigator, "language", "get").mockReturnValue("en-US");
    expect(getLocale()).toBe("en");
    setLocale("zh");
    expect(window.localStorage.getItem(LOCALE_STORAGE_KEY)).toBe("zh");
    expect(getLocale()).toBe("zh");
    resetLocaleForTest();
    expect(getLocale()).toBe("en");
    expect(window.localStorage.getItem(LOCALE_STORAGE_KEY)).toBeNull();
  });
});
