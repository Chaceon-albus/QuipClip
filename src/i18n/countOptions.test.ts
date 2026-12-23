import { describe, expect, it } from "vitest";
import { createI18nInstance } from "./index";
import { countOptions, type MessageValues } from "./countOptions";

/** The function `t` in `language`, for a key and the values of its message. */
async function translate(language: "en" | "zh-CN") {
  const instance = await createI18nInstance({ initialPreference: language });
  const t = instance.t as (key: string, options?: object) => string;
  return (key: string, values: MessageValues) =>
    t(key, countOptions(values, instance.resolvedLanguage));
}

describe("countOptions", () => {
  it("gives the number in the format of the language, and the plural form of the number", async () => {
    const en = await translate("en");
    expect(en("subtitlesWindow.notice.imported", { count: 1 })).toBe(
      "Imported 1 subtitle.",
    );
    expect(en("subtitlesWindow.notice.imported", { count: 100_000 })).toBe(
      "Imported 100,000 subtitles.",
    );
    const zhCN = await translate("zh-CN");
    expect(zhCN("subtitlesWindow.notice.imported", { count: 100_000 })).toBe(
      "已导入 100,000 条字幕。",
    );
  });

  it("keeps the other values of the message", async () => {
    const en = await translate("en");
    expect(en("subtitlesWindow.replace.current", { name: "a.mp4", count: 1_234 })).toBe(
      "“a.mp4” has 1,234 subtitles.",
    );
    expect(en("subtitlesWindow.notice.saved", { name: "talk.srt" })).toBe(
      "Saved the subtitles as “talk.srt”.",
    );
  });
});
