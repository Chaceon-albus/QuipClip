/**
 * The texts of an import and of an export of the subtitle window (ADR 094, ADR 011), and a message in
 * both catalogs for each one.
 */

import { describe, expect, it } from "vitest";
import {
  EDITED_VIDEO_BLOCK_KEYS,
  PIECE_STARTS_ERROR_KEYS,
  SUBTITLE_SAVE_ERROR_KEYS,
  SUBTITLE_SAVE_ERROR_TITLE_KEY,
} from "@/components/speech/subtitleFailureKeys";
import { OPEN_SUBTITLE_FILE_FAILURE_CODES } from "@/features/speech/subtitles/types";
import {
  ORIGINAL_VIDEO_BLOCKS,
  SUBTITLE_IMPORT_BLOCKS,
  SUBTITLES_WINDOW_FAILURE_CODES,
} from "@/features/speech/subtitlesWindow";
import { en } from "@/i18n/locales/en";
import { zhCN } from "@/i18n/locales/zh-CN";
import type { SubtitleExportFailure } from "./subtitleFilesController";
import {
  OPEN_SUBTITLE_FILE_ERROR_KEYS,
  ORIGINAL_VIDEO_BLOCK_KEYS,
  presentReplaceQuestion,
  presentSubtitleFilesNotice,
  SUBTITLE_IMPORT_BLOCK_KEYS,
  SUBTITLE_REQUEST_ERROR_KEYS,
  SUBTITLE_WORK_FAILED_KEY,
} from "./subtitleFilesPresenter";

/** The message of `key` in a catalog, or undefined when the catalog has none. */
function messageAt(catalog: object, key: string): unknown {
  return key
    .split(".")
    .reduce<unknown>(
      (node, part) =>
        typeof node === "object" && node !== null
          ? (node as Record<string, unknown>)[part]
          : undefined,
      catalog,
    );
}

describe("the notice of a success", () => {
  it("gives the number of the imported subtitles, and of the left out ones when there are any", () => {
    expect(
      presentSubtitleFilesNotice({ kind: "imported", count: 312, leftOut: 0 }),
    ).toEqual({
      tone: "success",
      title: null,
      texts: [{ key: "subtitlesWindow.notice.imported", values: { count: 312 } }],
      path: null,
      detail: null,
    });
    expect(
      presentSubtitleFilesNotice({ kind: "imported", count: 312, leftOut: 2 }).texts,
    ).toEqual([
      { key: "subtitlesWindow.notice.imported", values: { count: 312 } },
      { key: "subtitlesWindow.notice.leftOut", values: { count: 2 } },
    ]);
  });

  it.each([
    ["/Users/me/Movies/talk.srt", "talk.srt"],
    ["C:\\Users\\me\\talk.json", "talk.json"],
  ])("gives the name of the file %s, and keeps its path", (path, name) => {
    expect(
      presentSubtitleFilesNotice({
        kind: "exported",
        path,
        videosWithoutSubtitles: 0,
      }),
    ).toMatchObject({
      tone: "success",
      texts: [{ key: "subtitlesWindow.notice.saved", values: { name } }],
      path,
    });
  });

  it("gives the number of the videos with no subtitles after the name", () => {
    expect(
      presentSubtitleFilesNotice({
        kind: "exported",
        path: "/talk.srt",
        videosWithoutSubtitles: 2,
      }).texts,
    ).toEqual([
      { key: "subtitlesWindow.notice.saved", values: { name: "talk.srt" } },
      {
        key: "saveSubtitles.editedVideo.videosWithoutSubtitles",
        values: { count: 2 },
      },
    ]);
  });
});

describe("the notice of a failed import", () => {
  it("says that QuipClip could not import after a failure that changed nothing", () => {
    expect(
      presentSubtitleFilesNotice({
        kind: "importFailed",
        failure: { step: "file", code: "invalidFile", detail: "cues: 100001" },
      }),
    ).toEqual({
      tone: "failure",
      title: { key: "subtitleImportError.title" },
      texts: [{ key: "subtitleImportError.invalidFile" }],
      path: null,
      detail: "cues: 100001",
    });
    expect(
      presentSubtitleFilesNotice({
        kind: "importFailed",
        failure: { step: "refused", reason: "noCueLeft" },
      }),
    ).toMatchObject({
      title: { key: "subtitleImportError.title" },
      texts: [{ key: "subtitleImportError.block.noCueLeft" }],
      detail: null,
    });
    // The main window did not take the request, and cannot take it later.
    expect(
      presentSubtitleFilesNotice({
        kind: "importFailed",
        failure: { step: "request", code: "noAnswer", detail: null },
      }),
    ).toMatchObject({
      title: { key: "subtitleImportError.title" },
      texts: [{ key: "subtitleRequestError.noAnswer" }],
    });
  });

  it("does not say so when the main window can have done the import", () => {
    const unconfirmed = (key: string) => ({
      tone: "failure",
      title: { key: "subtitleImportError.unconfirmed" },
      texts: [{ key }, { key: "subtitleImportError.unconfirmedHint" }],
    });
    for (const code of SUBTITLES_WINDOW_FAILURE_CODES) {
      if (code !== "noAnswer") {
        expect(
          presentSubtitleFilesNotice({
            kind: "importFailed",
            failure: { step: "request", code, detail: null },
          }),
          code,
        ).toMatchObject(unconfirmed(SUBTITLE_REQUEST_ERROR_KEYS[code]));
      }
    }
    expect(
      presentSubtitleFilesNotice({
        kind: "importFailed",
        failure: { step: "work", detail: "" },
      }),
    ).toMatchObject({ ...unconfirmed(SUBTITLE_WORK_FAILED_KEY), detail: null });
  });
});

describe("the notice of a failed export", () => {
  it.each<[SubtitleExportFailure, string, string | null]>([
    [
      { step: "refused", form: "editedVideo", reason: "noSubtitles" },
      EDITED_VIDEO_BLOCK_KEYS.noSubtitles,
      null,
    ],
    [
      { step: "refused", form: "originalVideo", reason: "noSubtitles" },
      ORIGINAL_VIDEO_BLOCK_KEYS.noSubtitles,
      null,
    ],
    // `export_piece_starts`, `save_subtitles` and the request each have the code `unknown`.
    [
      { step: "starts", code: "commandExecutionFailed", detail: "a" },
      PIECE_STARTS_ERROR_KEYS.commandExecutionFailed,
      "a",
    ],
    [
      { step: "file", code: "commandExecutionFailed", detail: "b" },
      SUBTITLE_SAVE_ERROR_KEYS.commandExecutionFailed,
      "b",
    ],
    [
      { step: "request", code: "unknown", detail: "c" },
      SUBTITLE_REQUEST_ERROR_KEYS.unknown,
      "c",
    ],
    [{ step: "work", detail: "d" }, SUBTITLE_WORK_FAILED_KEY, "d"],
  ])("has the message of the step for %o", (failure, key, detail) => {
    expect(presentSubtitleFilesNotice({ kind: "exportFailed", failure })).toEqual({
      tone: "failure",
      title: { key: SUBTITLE_SAVE_ERROR_TITLE_KEY },
      texts: [{ key }],
      path: null,
      detail,
    });
  });
});

describe("the question before a replacement", () => {
  const question = {
    sourceId: "A",
    videoName: "a.mp4",
    count: 312,
    hasChanges: false,
    fileName: "talk.srt",
  };

  it("names the video with the number of its subtitles, and the file", () => {
    expect(presentReplaceQuestion(question, [])).toEqual({
      current: {
        key: "subtitlesWindow.replace.current",
        values: { name: "a.mp4", count: 312 },
      },
      changes: null,
      incoming: {
        key: "subtitlesWindow.replace.incoming",
        values: { name: "talk.srt" },
      },
    });
  });

  it("says that the subtitles have changes that no file has (ADR 095)", () => {
    const view = presentReplaceQuestion({ ...question, hasChanges: true }, []);
    expect(view).toEqual({
      ...presentReplaceQuestion(question, []),
      changes: { key: "subtitlesWindow.replace.changes" },
    });
  });

  it("has the name that the list shows for the video now", () => {
    const { current } = presentReplaceQuestion(question, [
      {
        sourceId: "B",
        name: "a.mp4 (Tuesday)",
        hasSubtitles: false,
        canRecognize: true,
      },
      { sourceId: "A", name: "a.mp4 (Monday)", hasSubtitles: true, canRecognize: true },
    ]);
    expect(current.values).toEqual({ name: "a.mp4 (Monday)", count: 312 });
  });
});

describe("the catalogs of the import and the export (ADR 011)", () => {
  it("have a message for each text, each reason and each failure code", () => {
    const keys = [
      "subtitlesWindow.recognize",
      "subtitlesWindow.import",
      "subtitlesWindow.export",
      "subtitlesWindow.exportMenu.editedVideo",
      "subtitlesWindow.exportMenu.originalVideoSrt",
      "subtitlesWindow.exportMenu.originalVideoJson",
      "subtitlesWindow.empty.noVideo",
      "subtitlesWindow.replace.title",
      "subtitlesWindow.replace.current_other",
      "subtitlesWindow.replace.changes",
      "subtitlesWindow.replace.incoming",
      "subtitlesWindow.replace.confirm",
      "subtitlesWindow.notice.imported_other",
      "subtitlesWindow.notice.leftOut_other",
      "subtitlesWindow.notice.saved",
      "subtitlesWindow.notice.dismiss",
      "subtitleImportError.title",
      "subtitleImportError.unconfirmed",
      "subtitleImportError.unconfirmedHint",
      SUBTITLE_WORK_FAILED_KEY,
      ...OPEN_SUBTITLE_FILE_FAILURE_CODES.map(
        (code) => OPEN_SUBTITLE_FILE_ERROR_KEYS[code],
      ),
      ...SUBTITLE_IMPORT_BLOCKS.map((reason) => SUBTITLE_IMPORT_BLOCK_KEYS[reason]),
      ...ORIGINAL_VIDEO_BLOCKS.map((reason) => ORIGINAL_VIDEO_BLOCK_KEYS[reason]),
      ...SUBTITLES_WINDOW_FAILURE_CODES.map(
        (code) => SUBTITLE_REQUEST_ERROR_KEYS[code],
      ),
    ];
    for (const catalog of [en, zhCN]) {
      for (const key of keys) {
        const message = messageAt(catalog, key);
        expect(typeof message, key).toBe("string");
        expect((message as string).length, key).toBeGreaterThan(0);
      }
    }
  });

  it("name the button that recognizes speech as the item of the menu of a clip", () => {
    for (const catalog of [en, zhCN]) {
      expect(catalog.subtitlesWindow.recognize).toBe(
        catalog.timeline.clip.recognizeSpeech,
      );
    }
  });
});
