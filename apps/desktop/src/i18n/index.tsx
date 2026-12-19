import {
  createContext,
  useCallback,
  useContext,
  useEffect,
  useMemo,
  useState,
  type ReactNode,
} from "react";
import { de } from "./messages/de";
import { en, type MessageKey } from "./messages/en";
import { es } from "./messages/es";
import { fr } from "./messages/fr";
import { ja } from "./messages/ja";
import { ko } from "./messages/ko";
import { th } from "./messages/th";
import { zhCN } from "./messages/zhCN";

export type { MessageKey } from "./messages/en";

export type Language = "en" | "th" | "ja" | "ko" | "zh-CN" | "es" | "de" | "fr";
export type LanguageSetting = Language | "system";

export const LANGUAGE_STORAGE_KEY = "khemnora.language";

const MESSAGES: Record<Language, Partial<Record<MessageKey, string>>> = {
  en,
  th,
  ja,
  ko,
  "zh-CN": zhCN,
  es,
  de,
  fr,
};

const LOCALES: Record<Language, string> = {
  en: "en",
  th: "th-TH",
  ja: "ja-JP",
  ko: "ko-KR",
  "zh-CN": "zh-CN",
  es: "es-ES",
  de: "de-DE",
  fr: "fr-FR",
};

type Interpolation = Record<string, string | number>;

export interface I18nValue {
  /** Explicit selection, possibly `system`. */
  setting: LanguageSetting;
  /** Resolved interface language. */
  language: Language;
  locale: string;
  setLanguage: (setting: LanguageSetting) => void;
  t: (key: MessageKey, params?: Interpolation) => string;
  tp: (base: string, count: number, params?: Interpolation) => string;
  number: (value: number, options?: Intl.NumberFormatOptions) => string;
  date: (value: string | number | Date | null | undefined, options?: Intl.DateTimeFormatOptions) => string;
  dateTime: (value: string | number | Date | null | undefined, options?: Intl.DateTimeFormatOptions) => string;
  list: (value: string[], options?: Intl.ListFormatOptions) => string;
}

const I18nContext = createContext<I18nValue | null>(null);

function isLanguageSetting(value: unknown): value is LanguageSetting {
  return (
    value === "system" ||
    value === "en" ||
    value === "th" ||
    value === "ja" ||
    value === "ko" ||
    value === "zh-CN" ||
    value === "es" ||
    value === "de" ||
    value === "fr"
  );
}

export function storedLanguage(): LanguageSetting {
  try {
    const value = window.localStorage.getItem(LANGUAGE_STORAGE_KEY);
    if (isLanguageSetting(value)) return value;
  } catch {
    // Storage can be unavailable; `system` is the documented default.
  }
  return "system";
}

function matchLanguage(tag: string): Language | null {
  const lower = tag.toLowerCase();
  if (lower.startsWith("th")) return "th";
  if (lower.startsWith("ja")) return "ja";
  if (lower.startsWith("ko")) return "ko";
  if (lower.startsWith("es")) return "es";
  if (lower.startsWith("de")) return "de";
  if (lower.startsWith("fr")) return "fr";
  if (lower.startsWith("en")) return "en";
  if (lower.startsWith("zh")) {
    // Only Simplified Chinese is supported; Traditional Chinese falls back.
    if (
      lower.includes("hans") ||
      lower.includes("cn") ||
      lower.includes("sg") ||
      lower === "zh"
    ) {
      return "zh-CN";
    }
    return null;
  }
  return null;
}

/** Resolve the Windows/browser display language to a supported locale. */
export function systemLanguage(): Language {
  if (typeof navigator === "undefined") return "en";
  const tags = [
    ...(navigator.languages ?? []),
    navigator.language,
  ].filter(Boolean);
  for (const tag of tags) {
    const matched = matchLanguage(tag);
    if (matched) return matched;
  }
  return "en";
}

function interpolate(template: string, params: Interpolation | undefined, locale: string): string {
  if (!params) return template;
  return template.replace(/\{(\w+)\}/g, (match, name: string) => {
    const value = params[name];
    if (value === undefined) return match;
    return typeof value === "number"
      ? new Intl.NumberFormat(locale).format(value)
      : String(value);
  });
}

function translate(
  language: Language,
  key: MessageKey,
  params?: Interpolation,
): string {
  const template = MESSAGES[language][key] ?? en[key] ?? key;
  return interpolate(template, params, LOCALES[language]);
}

function hasMessage(language: Language, key: string): boolean {
  return key in (MESSAGES[language] as Record<string, string>);
}

function makeValue(
  setting: LanguageSetting,
  language: Language,
  setLanguage: (setting: LanguageSetting) => void,
): I18nValue {
  const locale = LOCALES[language];
  const t = (key: MessageKey, params?: Interpolation) =>
    translate(language, key, params);
  const tp = (base: string, count: number, params?: Interpolation) => {
    const category = new Intl.PluralRules(locale).select(count);
    const candidate = `${base}.${category}`;
    const fallback = `${base}.other`;
    const key = hasMessage(language, candidate)
      ? candidate
      : hasMessage(language, fallback)
        ? fallback
        : base;
    return translate(language, key as MessageKey, { count, ...params });
  };
  const number = (value: number, options?: Intl.NumberFormatOptions) =>
    new Intl.NumberFormat(locale, options).format(value);
  const toDate = (value: string | number | Date | null | undefined) => {
    if (value === null || value === undefined || value === "") return null;
    const date = value instanceof Date ? value : new Date(value);
    return Number.isNaN(date.getTime()) ? null : date;
  };
  const date = (
    value: string | number | Date | null | undefined,
    options?: Intl.DateTimeFormatOptions,
  ) => {
    const parsed = toDate(value);
    if (!parsed) return typeof value === "string" ? value : "—";
    return new Intl.DateTimeFormat(locale, options ?? { dateStyle: "medium" }).format(parsed);
  };
  const dateTime = (
    value: string | number | Date | null | undefined,
    options?: Intl.DateTimeFormatOptions,
  ) => {
    const parsed = toDate(value);
    if (!parsed) return typeof value === "string" ? value : "—";
    return new Intl.DateTimeFormat(
      locale,
      options ?? { dateStyle: "medium", timeStyle: "short" },
    ).format(parsed);
  };
  const list = (value: string[], options?: Intl.ListFormatOptions) =>
    new Intl.ListFormat(locale, options ?? { type: "conjunction" }).format(value);

  return { setting, language, locale, setLanguage, t, tp, number, date, dateTime, list };
}

const fallback = makeValue("system", "en", () => {});

export function LanguageProvider({ children }: { children: ReactNode }) {
  const [setting, setSetting] = useState<LanguageSetting>(storedLanguage);
  const [system, setSystem] = useState<Language>(systemLanguage);

  useEffect(() => {
    const onChange = () => setSystem(systemLanguage());
    window.addEventListener("languagechange", onChange);
    return () => window.removeEventListener("languagechange", onChange);
  }, []);

  const language: Language = setting === "system" ? system : setting;

  useEffect(() => {
    document.documentElement.lang = language;
  }, [language]);

  const setLanguage = useCallback((next: LanguageSetting) => {
    setSetting(next);
    try {
      window.localStorage.setItem(LANGUAGE_STORAGE_KEY, next);
    } catch {
      // Selection still applies for this session.
    }
  }, []);

  const value = useMemo(
    () => makeValue(setting, language, setLanguage),
    [setting, language, setLanguage],
  );

  return <I18nContext.Provider value={value}>{children}</I18nContext.Provider>;
}

export function useI18n(): I18nValue {
  return useContext(I18nContext) ?? fallback;
}

/** Keys that have no translation and would fall back to English. */
export function missingTranslations(language: Language): MessageKey[] {
  const messages = MESSAGES[language] as Partial<Record<MessageKey, string>>;
  return (Object.keys(en) as MessageKey[]).filter((key) => !(key in messages));
}
