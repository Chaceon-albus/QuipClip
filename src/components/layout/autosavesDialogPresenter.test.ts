import { describe, expect, it } from "vitest";
import type { AutosaveEntrySummary } from "@/features/recovery/autosaveTypes";
import { createI18nInstance } from "@/i18n";
import {
  createAutosavesListFormat,
  presentAutosaveDelete,
  presentAutosavesDialog,
} from "./autosavesDialogPresenter";

/** A summary of `list_autosaves`. */
function summary(
  id: string,
  overrides: Partial<AutosaveEntrySummary> = {},
): AutosaveEntrySummary {
  return {
    id,
    writtenAtMs: 1_000 * Number.parseInt(id.slice(-2), 16),
    file: null,
    fileRevision: null,
    proposedPath: null,
    saved: false,
    segmentCount: 2,
    sourcePaths: ["/v/a.mp4"],
    ...overrides,
  };
}

const OPTIONS = {
  formatTime: (ms: number) => `t${ms}`,
  listFormat: { format: (names: Iterable<string>) => [...names].join(" | ") },
};

describe("presentAutosavesDialog (ADR 089)", () => {
  it("lists each entry with its name, its time, its segments and its videos, and marks the selected one", () => {
    const entries = [
      summary("00000000000000a1", {
        file: "/p/cut.qcproj",
        fileRevision: "r1",
        saved: true,
        segmentCount: 1,
        sourcePaths: ["/v/a.mp4", "C:\\v\\b.flv"],
      }),
      // A project with no file shows no name, also with a proposed path.
      summary("00000000000000a2", { proposedPath: "/p/draft.qcproj", segmentCount: 0 }),
    ];

    const view = presentAutosavesDialog(
      { kind: "list", entries, incomplete: false },
      "00000000000000a2",
      OPTIONS,
    );

    expect(view).toEqual({
      title: { key: "autosaves.title" },
      message: { key: "autosaves.intro" },
      list: { key: "autosaves.title" },
      body: {
        kind: "list",
        rows: [
          {
            id: "00000000000000a1",
            name: { text: "cut.qcproj" },
            savedAt: { key: "autosaves.savedAt", values: { time: "t161000" } },
            segments: { key: "autosaves.segments", values: { count: 1 } },
            sources: {
              key: "autosaves.sources",
              values: { count: 2, names: "a.mp4 | b.flv" },
            },
            selected: false,
          },
          {
            id: "00000000000000a2",
            name: { message: { key: "autosaves.noFile" } },
            savedAt: { key: "autosaves.savedAt", values: { time: "t162000" } },
            segments: { key: "autosaves.segments", values: { count: 0 } },
            sources: {
              key: "autosaves.sources",
              values: { count: 1, names: "a.mp4" },
            },
            selected: true,
          },
        ],
        incomplete: null,
      },
      restore: { key: "autosaves.restore" },
      delete: { key: "autosaves.delete" },
      actionsDisabled: false,
      close: { key: "common.close" },
    });
  });

  it("shows no line of videos for an entry with no video", () => {
    const view = presentAutosavesDialog(
      {
        kind: "list",
        entries: [summary("00000000000000a1", { sourcePaths: [] })],
        incomplete: false,
      },
      null,
      OPTIONS,
    );

    expect(view.body.kind === "list" && view.body.rows[0]?.sources).toBeNull();
    // No row is selected, so Restore and Delete are disabled.
    expect(view.actionsDisabled).toBe(true);
  });

  it("says that some autosaves could not be read under a list that is not complete", () => {
    const view = presentAutosavesDialog(
      { kind: "list", entries: [summary("00000000000000a1")], incomplete: true },
      "00000000000000a1",
      OPTIONS,
    );

    expect(view.body).toMatchObject({ incomplete: { key: "autosaves.incomplete" } });
    expect(view.actionsDisabled).toBe(false);
  });

  it("says that no autosave is left to restore for an empty list", () => {
    const view = presentAutosavesDialog(
      { kind: "list", entries: [], incomplete: true },
      null,
      OPTIONS,
    );

    expect(view.message).toEqual({ key: "autosaves.empty" });
    expect(view.body).toEqual({
      kind: "list",
      rows: [],
      incomplete: { key: "autosaves.incomplete" },
    });
    expect(view.actionsDisabled).toBe(true);
  });

  it("shows the read and the autosaves that are not available, with Restore and Delete disabled", () => {
    const loading = presentAutosavesDialog({ kind: "loading" }, null, OPTIONS);
    expect(loading.message).toEqual({ key: "autosaves.loading" });
    expect(loading.body).toEqual({ kind: "loading" });
    expect(loading.actionsDisabled).toBe(true);

    const unavailable = presentAutosavesDialog({ kind: "unavailable" }, null, OPTIONS);
    expect(unavailable.message).toEqual({ key: "autosaves.unavailable" });
    expect(unavailable.body).toEqual({ kind: "unavailable" });
    expect(unavailable.actionsDisabled).toBe(true);
  });
});

describe("presentAutosaveDelete (ADR 089)", () => {
  it("names the project file and the time of the entry", () => {
    const entry = summary("00000000000000a1", {
      file: "C:\\p\\cut.qcproj",
      fileRevision: "r1",
    });

    expect(presentAutosaveDelete(entry, OPTIONS)).toEqual({
      title: { key: "autosaves.deleteConfirm.title" },
      message: {
        key: "autosaves.deleteConfirm.file",
        values: { name: "cut.qcproj", time: "t161000" },
      },
      confirm: { key: "autosaves.deleteConfirm.confirm" },
    });
  });

  it("names the time alone for a project with no file", () => {
    const entry = summary("00000000000000a2", { proposedPath: "/p/draft.qcproj" });

    expect(presentAutosaveDelete(entry, OPTIONS).message).toEqual({
      key: "autosaves.deleteConfirm.noFile",
      values: { time: "t162000" },
    });
  });
});

describe("the text of the Autosaves dialog (ADR 089, ADR 011)", () => {
  it("renders in English and in Chinese", async () => {
    const english = await createI18nInstance({
      initialPreference: "en",
      storage: null,
    });
    const chinese = await createI18nInstance({
      initialPreference: "zh-CN",
      storage: null,
    });
    type Translate = (
      key: string,
      values?: Readonly<Record<string, string | number>>,
    ) => string;
    const en = english.t as Translate;
    const zh = chinese.t as Translate;

    expect(en("titleBar.menu.autosaves")).toBe("Autosaves…");
    expect(zh("titleBar.menu.autosaves")).toBe("自动保存…");
    expect(en("autosaves.title")).toBe("Autosaves");
    expect(zh("autosaves.title")).toBe("自动保存");
    expect(en("autosaves.intro")).toBe(
      "QuipClip keeps the latest work of each recent project. Select the work to restore.",
    );
    expect(zh("autosaves.intro")).toBe(
      "QuipClip 会保留每个最近项目的最新工作。请选择要恢复的工作。",
    );
    expect(en("autosaves.loading")).toBe("Reading the autosaves…");
    expect(zh("autosaves.loading")).toBe("正在读取自动保存…");
    expect(en("autosaves.empty")).toBe("There is no autosave to restore.");
    expect(zh("autosaves.empty")).toBe("没有可恢复的自动保存。");
    expect(en("autosaves.unavailable")).toBe("The autosaves are not available now.");
    expect(zh("autosaves.unavailable")).toBe("自动保存当前不可用。");
    expect(en("autosaves.incomplete")).toBe("QuipClip could not read some autosaves.");
    expect(zh("autosaves.incomplete")).toBe("QuipClip 无法读取部分自动保存。");
    expect(en("autosaves.noFile")).toBe("Project with no file");
    expect(zh("autosaves.noFile")).toBe("没有文件的项目");
    expect(en("autosaves.savedAt", { time: "12/20/26, 3:04 PM" })).toBe(
      "Autosaved: 12/20/26, 3:04 PM",
    );
    expect(zh("autosaves.savedAt", { time: "2026/12/20 15:04" })).toBe(
      "自动保存于：2026/12/20 15:04",
    );
    expect(en("autosaves.segments", { count: 1 })).toBe("1 segment");
    expect(en("autosaves.segments", { count: 0 })).toBe("0 segments");
    expect(zh("autosaves.segments", { count: 1 })).toBe("1 个片段");
    expect(zh("autosaves.segments", { count: 3 })).toBe("3 个片段");

    // The names of the videos, joined in the list format of the language (ADR 011).
    const sourcesIn = (
      translate: typeof en,
      locale: string,
      paths: readonly string[],
    ): string => {
      const view = presentAutosavesDialog(
        {
          kind: "list",
          entries: [summary("00000000000000a1", { sourcePaths: [...paths] })],
          incomplete: false,
        },
        null,
        { formatTime: String, listFormat: createAutosavesListFormat(locale) },
      );
      const sources = view.body.kind === "list" ? view.body.rows[0]?.sources : null;
      expect(sources).toBeTruthy();
      return translate(sources?.key ?? "", sources?.values);
    };
    expect(sourcesIn(en, "en", ["/v/a.mp4"])).toBe("1 video: a.mp4");
    expect(sourcesIn(zh, "zh-CN", ["/v/a.mp4"])).toBe("1 个视频：a.mp4");
    expect(sourcesIn(en, "en", ["/v/a.mp4", "C:\\v\\b.flv"])).toBe(
      "2 videos: a.mp4 and b.flv",
    );
    expect(sourcesIn(zh, "zh-CN", ["/v/a.mp4", "C:\\v\\b.flv"])).toBe(
      "2 个视频：a.mp4和b.flv",
    );
    expect(sourcesIn(en, "en", ["/v/a.mp4", "/v/b.flv", "/v/c.mp4"])).toBe(
      "3 videos: a.mp4, b.flv, and c.mp4",
    );
    expect(sourcesIn(zh, "zh-CN", ["/v/a.mp4", "/v/b.flv", "/v/c.mp4"])).toBe(
      "3 个视频：a.mp4、b.flv和c.mp4",
    );

    expect(en("autosaves.restore")).toBe("Restore");
    expect(zh("autosaves.restore")).toBe("恢复");
    expect(en("autosaves.delete")).toBe("Delete");
    expect(zh("autosaves.delete")).toBe("删除");
    expect(en("autosaves.deleteConfirm.title")).toBe("Delete the autosave?");
    expect(zh("autosaves.deleteConfirm.title")).toBe("是否删除此自动保存？");
    expect(en("autosaves.deleteConfirm.file", { name: "cut.qcproj", time: "T" })).toBe(
      "QuipClip will delete the autosave of “cut.qcproj” from T. You cannot undo this.",
    );
    expect(zh("autosaves.deleteConfirm.file", { name: "cut.qcproj", time: "T" })).toBe(
      "QuipClip 将删除“cut.qcproj”的自动保存（T）。此操作无法撤销。",
    );
    expect(en("autosaves.deleteConfirm.noFile", { time: "T" })).toBe(
      "This project has no file. QuipClip will delete its autosave from T. You cannot undo this.",
    );
    expect(zh("autosaves.deleteConfirm.noFile", { time: "T" })).toBe(
      "此项目没有文件。QuipClip 将删除该项目在 T 的自动保存。此操作无法撤销。",
    );
    expect(en("autosaves.deleteConfirm.confirm")).toBe("Delete");
    expect(zh("autosaves.deleteConfirm.confirm")).toBe("删除");

    expect(en("settings.autosaveCount.label")).toBe("Autosaves to Keep");
    expect(zh("settings.autosaveCount.label")).toBe("保留的自动保存数量");
    expect(en("settings.autosaveCount.hint")).toBe(
      "When there are more autosaves than this number, QuipClip deletes older ones after each autosave.",
    );
    expect(zh("settings.autosaveCount.hint")).toBe(
      "自动保存的数量超过此数量时，QuipClip 会在每次自动保存后删除较早的自动保存。",
    );
  });
});
