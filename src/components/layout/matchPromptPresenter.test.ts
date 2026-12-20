import { describe, expect, it } from "vitest";
import type { AutosaveMatchedEntry } from "@/features/recovery/autosaveTypes";
import { createI18nInstance } from "@/i18n";
import { formatAutosaveTime } from "./autosaveTime";
import { presentMatchPrompt } from "./matchPromptPresenter";

/** An entry of the match, with the file `file`. */
function matched(
  id: string,
  file: string | null,
  segmentCount: number,
  proposedPath: string | null = null,
): AutosaveMatchedEntry {
  return {
    summary: {
      id,
      writtenAtMs: 1_000 * Number.parseInt(id.slice(-2), 16),
      file,
      fileRevision: file === null ? null : "r1",
      proposedPath,
      saved: false,
      segmentCount,
      sourcePaths: ["/v/a.mp4"],
    },
    fileHolds: false,
  };
}

describe("presentMatchPrompt (ADR 089)", () => {
  it("lists each entry with its name, its time and its segments, and marks the selected one", () => {
    const entries = [
      matched("00000000000000a1", "/p/cut.qcproj", 1),
      // A project with no file shows no name, also with a proposed path.
      matched("00000000000000a2", null, 3, "/p/draft.qcproj"),
    ];

    const view = presentMatchPrompt(entries, "00000000000000a2", (ms) => `t${ms}`);

    expect(view).toEqual({
      title: { key: "matchPrompt.title" },
      intro: { key: "matchPrompt.intro" },
      list: { key: "matchPrompt.list" },
      rows: [
        {
          id: "00000000000000a1",
          name: { text: "cut.qcproj" },
          savedAt: { key: "matchPrompt.savedAt", values: { time: "t161000" } },
          segments: { key: "matchPrompt.segments", values: { count: 1 } },
          selected: false,
        },
        {
          id: "00000000000000a2",
          name: { message: { key: "matchPrompt.noFile" } },
          savedAt: { key: "matchPrompt.savedAt", values: { time: "t162000" } },
          segments: { key: "matchPrompt.segments", values: { count: 3 } },
          selected: true,
        },
      ],
      continue: { key: "matchPrompt.continue" },
      notNow: { key: "matchPrompt.notNow" },
    });
  });

  it("shows the name of a file of Windows", () => {
    const view = presentMatchPrompt(
      [matched("00000000000000a1", "C:\\p\\cut.qcproj", 1)],
      null,
      String,
    );
    expect(view.rows[0]?.name).toEqual({ text: "cut.qcproj" });
    expect(view.rows[0]?.selected).toBe(false);
  });

  it("renders its text in English and in Chinese", async () => {
    const english = await createI18nInstance({
      initialPreference: "en",
      storage: null,
    });
    const chinese = await createI18nInstance({
      initialPreference: "zh-CN",
      storage: null,
    });

    expect(english.t("matchPrompt.title")).toBe("Continue earlier work?");
    expect(chinese.t("matchPrompt.title")).toBe("是否继续之前的工作？");
    expect(english.t("matchPrompt.intro")).toBe(
      "The autosaved work below uses one or more of the videos that you imported. Select the work to continue.",
    );
    expect(chinese.t("matchPrompt.intro")).toBe(
      "以下自动保存的工作使用了您导入的一个或多个视频。请选择要继续的工作。",
    );
    expect(english.t("matchPrompt.list")).toBe("Autosaves");
    expect(chinese.t("matchPrompt.list")).toBe("自动保存");
    expect(english.t("matchPrompt.noFile")).toBe("Project with no file");
    expect(chinese.t("matchPrompt.noFile")).toBe("没有文件的项目");
    expect(english.t("matchPrompt.savedAt", { time: "12/20/26, 3:04 PM" })).toBe(
      "Autosaved: 12/20/26, 3:04 PM",
    );
    expect(chinese.t("matchPrompt.savedAt", { time: "12/20/26, 3:04 PM" })).toBe(
      "自动保存于：12/20/26, 3:04 PM",
    );
    expect(english.t("matchPrompt.segments", { count: 1 })).toBe("1 segment");
    expect(english.t("matchPrompt.segments", { count: 2 })).toBe("2 segments");
    expect(chinese.t("matchPrompt.segments", { count: 1 })).toBe("1 个片段");
    expect(chinese.t("matchPrompt.segments", { count: 2 })).toBe("2 个片段");
    expect(english.t("matchPrompt.continue")).toBe("Continue");
    expect(chinese.t("matchPrompt.continue")).toBe("继续");
    expect(english.t("matchPrompt.notNow")).toBe("Not Now");
    expect(chinese.t("matchPrompt.notNow")).toBe("以后再说");
  });
});

describe("formatAutosaveTime (ADR 089)", () => {
  it("gives a short date and a short time of the locale and the time zone", () => {
    const at = Date.UTC(2026, 11, 20, 15, 4);
    expect(formatAutosaveTime(at, "en-US", { timeZone: "UTC" })).toBe(
      new Intl.DateTimeFormat("en-US", {
        dateStyle: "short",
        timeStyle: "short",
        timeZone: "UTC",
      }).format(new Date(at)),
    );
    expect(formatAutosaveTime(at, "en-US", { timeZone: "UTC" })).toMatch(/12\/20\/26/);
    expect(formatAutosaveTime(at, "zh-CN", { timeZone: "UTC" })).toMatch(
      /2026\/12\/20/,
    );
    // The time zone moves the text.
    expect(formatAutosaveTime(at, "en-US", { timeZone: "Asia/Shanghai" })).toMatch(
      /12\/20\/26.*11:04/,
    );
  });
});
