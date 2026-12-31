import { createElement } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { afterAll, afterEach, describe, expect, it, vi } from "vitest";
import { TooltipProvider } from "@/components/ui/tooltip";
import { en, initI18n, zhCN } from "@/i18n";
import { TEST_LINUX, TEST_MACOS, TEST_WINDOWS } from "@/lib/platformTestSupport";
import { SubtitlesButton } from "./SubtitlesButton";

vi.mock("@/components/speech/subtitlesWindowPage", () => ({
  subtitlesWindow: { open: vi.fn() },
}));

async function render(language: "en" | "zh-CN", userAgent: string): Promise<string> {
  await initI18n({ storage: null, systemLanguages: [], initialPreference: language });
  vi.stubGlobal("navigator", { userAgent });
  return renderToStaticMarkup(
    createElement(TooltipProvider, null, createElement(SubtitlesButton)),
  );
}

afterEach(() => {
  vi.unstubAllGlobals();
});
afterAll(async () => {
  await initI18n({ storage: null, systemLanguages: [], initialPreference: "en" });
});

describe("the Subtitles button", () => {
  it.each([
    ["en", TEST_MACOS.name, en, TEST_MACOS.userAgent],
    ["en", TEST_WINDOWS.name, en, TEST_WINDOWS.userAgent],
    ["zh-CN", TEST_MACOS.name, zhCN, TEST_MACOS.userAgent],
    ["zh-CN", TEST_WINDOWS.name, zhCN, TEST_WINDOWS.userAgent],
  ] as const)(
    "shows the CC sign with a name and no text in %s on %s",
    async (language, _platform, catalog, userAgent) => {
      const markup = await render(language, userAgent);
      expect(markup).toContain(`aria-label="${catalog.transport.action.subtitles}"`);
      const icon = /<svg[^>]*>/.exec(markup)?.[0] ?? "";
      expect(icon).toContain("lucide-closed-caption");
      // At the 16 px of the other icons, the two letters are too small to read.
      expect(icon).toMatch(/[" ]size-5[" ]/);
      expect(markup.replace(/<[^>]*>/g, "")).toBe("");
    },
  );

  it("does not show on a platform that does not recognize speech", async () => {
    expect(await render("en", TEST_LINUX.userAgent)).toBe("");
  });
});
