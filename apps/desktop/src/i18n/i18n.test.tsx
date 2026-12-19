import { fireEvent, render, screen, waitFor } from "@testing-library/react";
import { beforeEach, describe, expect, it } from "vitest";
import {
  LanguageProvider,
  LANGUAGE_STORAGE_KEY,
  missingTranslations,
  systemLanguage,
  useI18n,
} from "./index";

function Probe() {
  const { language, t, tp, number, date, setLanguage } = useI18n();
  return (
    <div>
      <span data-testid="language">{language}</span>
      <span data-testid="one">{tp("common.memoryCount", 1)}</span>
      <span data-testid="many">{tp("common.memoryCount", 3)}</span>
      <span data-testid="number">{number(1234.5)}</span>
      <span data-testid="date">{date("2026-12-19T00:00:00Z")}</span>
      <span data-testid="interpolated">
        {t("shell.schema", { version: 3 })}
      </span>
      <button type="button" onClick={() => setLanguage("th")}>
        thai
      </button>
      <button type="button" onClick={() => setLanguage("system")}>
        system
      </button>
    </div>
  );
}

function withLanguages(languages: string[]) {
  Object.defineProperty(navigator, "languages", {
    configurable: true,
    value: languages,
  });
  Object.defineProperty(navigator, "language", {
    configurable: true,
    value: languages[0] ?? "en-US",
  });
}

beforeEach(() => {
  window.localStorage.clear();
  document.documentElement.lang = "en";
  withLanguages(["en-US"]);
});

describe("i18n", () => {
  it("formats interpolation, plurals, numbers and dates", () => {
    render(
      <LanguageProvider>
        <Probe />
      </LanguageProvider>,
    );
    expect(screen.getByTestId("interpolated")).toHaveTextContent("schema v3");
    expect(screen.getByTestId("one")).toHaveTextContent("1 memory");
    expect(screen.getByTestId("many")).toHaveTextContent("3 memories");
    expect(screen.getByTestId("number")).toHaveTextContent("1,234.5");
    expect(screen.getByTestId("date").textContent).toContain("2026");
  });

  it("switches language immediately and persists it", async () => {
    render(
      <LanguageProvider>
        <Probe />
      </LanguageProvider>,
    );
    fireEvent.click(screen.getByRole("button", { name: "thai" }));
    await waitFor(() =>
      expect(screen.getByTestId("language")).toHaveTextContent("th"),
    );
    expect(document.documentElement.lang).toBe("th");
    expect(window.localStorage.getItem(LANGUAGE_STORAGE_KEY)).toBe("th");
  });

  it("detects supported system languages and falls back to English", () => {
    withLanguages(["th-TH", "en-US"]);
    expect(systemLanguage()).toBe("th");
    withLanguages(["ja-JP"]);
    expect(systemLanguage()).toBe("ja");
    withLanguages(["zh-CN"]);
    expect(systemLanguage()).toBe("zh-CN");
    withLanguages(["zh-TW"]);
    expect(systemLanguage()).toBe("en");
    withLanguages(["pt-BR"]);
    expect(systemLanguage()).toBe("en");
  });

  it("resolves System to the detected language", async () => {
    withLanguages(["ko-KR"]);
    render(
      <LanguageProvider>
        <Probe />
      </LanguageProvider>,
    );
    await waitFor(() =>
      expect(screen.getByTestId("language")).toHaveTextContent("ko"),
    );
    expect(window.localStorage.getItem(LANGUAGE_STORAGE_KEY)).toBeNull();
  });

  it("has a complete resource for every supported language", () => {
    for (const language of ["th", "ja", "ko", "zh-CN", "es", "de", "fr"] as const) {
      expect(missingTranslations(language), language).toEqual([]);
    }
  });
});
