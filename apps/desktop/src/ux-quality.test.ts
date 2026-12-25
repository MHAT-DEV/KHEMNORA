// @ts-expect-error Node built-ins are available in the Vitest runner; the app tsconfig omits Node types.
import fs from "node:fs";
// @ts-expect-error Node built-ins are available in the Vitest runner; the app tsconfig omits Node types.
import path from "node:path";
import { describe, expect, it } from "vitest";
import { en } from "./i18n/messages/en";

declare const __dirname: string;

const root = path.resolve(__dirname, "..");
const read = (relative: string) =>
  fs.readFileSync(path.join(root, relative), "utf8");

function settingsTabBlocks(source: string): Map<string, string> {
  const matches = Array.from(source.matchAll(/\{tab === "([a-z]+)" \?/g));
  const blocks = new Map<string, string>();
  matches.forEach((match, index) => {
    const start = match.index ?? 0;
    const end = matches[index + 1]?.index ?? source.length;
    blocks.set(match[1], source.slice(start, end));
  });
  return blocks;
}

describe("UX/UI quality gate", () => {
  it("keeps every settings category short and separates unrelated concerns", () => {
    const source = read("src/pages/Settings.tsx");
    const blocks = settingsTabBlocks(source);
    const expectedTabs = [
      "general",
      "appearance",
      "notifications",
      "models",
      "retrieval",
      "storage",
      "security",
      "backup",
      "updates",
      "connections",
      "advanced",
    ];
    expect(Array.from(blocks.keys())).toEqual(expectedTabs);

    for (const tab of expectedTabs) {
      const labelKey = `settings.tab.${tab}`;
      expect(en).toHaveProperty(labelKey);
      const block = blocks.get(tab) ?? "";
      const cards = (block.match(/<Card\b/g) ?? []).length;
      expect(cards, `${tab} renders too many unrelated cards`).toBeLessThanOrEqual(4);
    }

    const models = blocks.get("models") ?? "";
    expect(models).toContain("LocalModelBrowser");
    expect(models).toContain("GenerationPanel");
    expect(models).not.toContain("RetrievalBenchmarkPanel");
    expect(models).not.toContain("settings.vault.title");

    const retrieval = blocks.get("retrieval") ?? "";
    expect(retrieval).toContain("settings.index.title");
    expect(retrieval).toContain("RetrievalBenchmarkPanel");
    expect(retrieval).not.toContain("GenerationPanel");
    expect(retrieval).not.toContain("LocalModelBrowser");

    const storage = blocks.get("storage") ?? "";
    expect(storage).toContain("settings.vault.title");
    expect(storage).toContain("settings.runtime.title");
    expect(storage).not.toContain("settings.embedding.title");
    expect(storage).not.toContain("settings.index.title");

    const notifications = blocks.get("notifications") ?? "";
    expect(notifications).toContain("settings.notifications.title");
    const general = blocks.get("general") ?? "";
    expect(general).not.toContain("settings.notifications.title");
  });

  it("keeps manual model path entry as a secondary fallback to local discovery", () => {
    const settings = read("src/pages/Settings.tsx");
    expect(settings).toContain("<LocalModelBrowser");
    const disclosure = settings.match(
      /<details className="advanced-disclosure">[\s\S]*?settings\.embedding\.pathLabel[\s\S]*?<\/details>/,
    );
    expect(disclosure).not.toBeNull();
    const primaryControls = settings.slice(
      0,
      settings.indexOf("settings.embedding.pathLabel"),
    );
    expect(primaryControls).not.toMatch(/<Field label=\{t\("settings\.embedding\.pathLabel"\)\}/);

    const browser = read("src/components/LocalModelBrowser.tsx");
    expect(browser).toContain("api.modelBrowserScan");
    expect(browser).toContain("api.modelBrowserPick");
    expect(browser).toContain("api.modelBrowserImport");
    expect(browser).toContain('choose("file")');
    expect(browser).toContain('choose("directory")');
    expect(browser).toContain('"model-import://progress"');
    expect(browser).toContain("role=\"progressbar\"");
  });

  it("keeps item-level model feedback contextual instead of using global toasts", () => {
    const browser = read("src/components/LocalModelBrowser.tsx");
    expect(browser).not.toMatch(/useToast|\.notify\(/);
    expect(browser).toContain("<Notice");
    expect(browser).toContain('aria-label={t("localModels.detailsTitle")}');
    expect(browser).toContain('className="model-details-feedback"');

    const generation = read("src/components/GenerationPanel.tsx");
    const selectNotice = generation.indexOf("selectNotice ? <Notice");
    const prompt = generation.indexOf('t("settings.generation.prompt")');
    const errorBanner = generation.indexOf("{error ? <ErrorBanner");
    expect(selectNotice).toBeGreaterThan(-1);
    expect(prompt).toBeGreaterThan(-1);
    expect(selectNotice).toBeLessThan(prompt);
    expect(errorBanner).toBeGreaterThan(-1);
    expect(errorBanner).toBeLessThan(prompt);
  });

  it("communicates immediate-save behavior on settings pages", () => {
    const settings = read("src/pages/Settings.tsx");
    expect(settings).toContain('t("settings.autoSave")');
    expect(en["settings.autoSave"]).toMatch(/immediately/i);
  });

  it("uses design tokens instead of raw colors in UI components", () => {
    const uiFiles = [
      ...fs
        .readdirSync(path.join(root, "src/pages"))
        .filter((name: string) => name.endsWith(".tsx") && !name.endsWith(".test.tsx"))
        .map((name: string) => `src/pages/${name}`),
      ...fs
        .readdirSync(path.join(root, "src/components"))
        .filter((name: string) => name.endsWith(".tsx") && !name.endsWith(".test.tsx"))
        .map((name: string) => `src/components/${name}`),
    ];
    for (const file of uiFiles) {
      const source = read(file);
      const rawColors = source.match(/#[0-9a-fA-F]{3,8}\b/g) ?? [];
      expect(rawColors, `${file} uses raw hex colors`).toEqual([]);
    }

    const css = read("src/pages/workspace.css");
    const newStylesStart = css.indexOf("/* Settings: grouped");
    expect(newStylesStart).toBeGreaterThan(-1);
    const newCss = css.slice(newStylesStart);
    const hexValues = newCss.match(/#[0-9a-fA-F]{3,8}\b/g) ?? [];
    expect(hexValues, "new model browser styles must use design tokens").toEqual([]);
    expect(newCss).toContain(":focus-visible");
    expect(newCss).toContain("@media (max-width: 900px)");
  });
});
