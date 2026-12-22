/**
 * The texts and the states of Save Subtitles (ADR 091, ADR 026, ADR 011): the item of the title bar,
 * the button of the Recognize Speech dialog, and a message in both catalogs for each form of the
 * file and for each failure code.
 */

import { describe, expect, it } from "vitest";
import { en } from "@/i18n/locales/en";
import { zhCN } from "@/i18n/locales/zh-CN";
import { SUBTITLE_SAVE_FAILURE_CODES } from "@/features/speech/subtitles/types";
import type { RecognizeSpeechPhase } from "./recognizeSpeechDialogController";
import type { SubtitledVideo } from "./saveSubtitlesModel";
import {
  presentSaveSubtitlesButton,
  presentSaveSubtitlesMenuItem,
  SUBTITLE_FORM_KEYS,
  SUBTITLE_SAVE_ERROR_KEYS,
  SUBTITLE_SAVE_ERROR_TITLE_KEY,
} from "./saveSubtitlesPresenter";
import { testImported, testResult } from "./speechTestSupport";

const VIDEO_A: SubtitledVideo = {
  sourceId: "A",
  name: "a.mp4",
  result: testResult(testImported("/a.mp4", 10, 1)),
  formatStartTime: null,
};

const FINISHED: RecognizeSpeechPhase = {
  kind: "ended",
  outcome: { kind: "finished", cueCount: 1, audioKey: VIDEO_A.result.audioKey },
};

/** Each phase of the Recognize Speech dialog but `ended` with the outcome `finished`. */
const OTHER_PHASES: readonly RecognizeSpeechPhase[] = [
  { kind: "closed" },
  { kind: "open" },
  {
    kind: "running",
    job: 1,
    engine: "funAsrNano",
    language: "zh",
    duration: "00:00:10",
    before: { kind: "open" },
    progress: null,
  },
  {
    kind: "canceling",
    job: 1,
    engine: "funAsrNano",
    language: "zh",
    duration: "00:00:10",
    before: { kind: "open" },
  },
  { kind: "ended", outcome: { kind: "discarded" } },
  {
    kind: "ended",
    outcome: {
      kind: "failed",
      code: "noAudio",
      detail: null,
      engine: "funAsrNano",
      language: "zh",
    },
  },
];

/** The message of `key` in `catalog`, or undefined. */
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

describe("the item Save Subtitles… of the title bar", () => {
  it("is enabled on macOS while a video on the timeline has a subtitle", () => {
    expect(presentSaveSubtitlesMenuItem(true, [VIDEO_A])).toEqual({
      shown: true,
      enabled: true,
    });
    expect(presentSaveSubtitlesMenuItem(true, [])).toEqual({
      shown: true,
      enabled: false,
    });
  });

  it("is not on Windows", () => {
    for (const videos of [[VIDEO_A], []]) {
      expect(presentSaveSubtitlesMenuItem(false, videos)).toEqual({
        shown: false,
        enabled: false,
      });
    }
  });
});

describe("the button Save Subtitles… of the Recognize Speech dialog", () => {
  it("shows with the outcome finished, enabled while the recognized video has a subtitle", () => {
    expect(presentSaveSubtitlesButton(FINISHED, "A", [VIDEO_A])).toEqual({
      shown: true,
      enabled: true,
    });
    // The recognition found no subtitle, also when another video has one.
    for (const videos of [[], [VIDEO_A]]) {
      expect(presentSaveSubtitlesButton(FINISHED, "B", videos)).toEqual({
        shown: true,
        enabled: false,
      });
    }
  });

  it("is not enabled when the source has the result of another audio track now", () => {
    const other = { ...VIDEO_A.result, audioKey: "another track" };
    expect(
      presentSaveSubtitlesButton(FINISHED, "A", [{ ...VIDEO_A, result: other }]),
    ).toEqual({ shown: true, enabled: false });
  });

  it("does not show in another phase or with another outcome", () => {
    for (const phase of OTHER_PHASES) {
      expect(presentSaveSubtitlesButton(phase, "A", [VIDEO_A])).toEqual({
        shown: false,
        enabled: false,
      });
    }
  });
});

describe("the catalogs of Save Subtitles (ADR 011)", () => {
  it("have a message for each form, each failure code and the texts of the dialog", () => {
    const keys = [
      "saveSubtitles.title",
      "saveSubtitles.description",
      "saveSubtitles.video",
      "common.save",
      "common.cancel",
      "common.close",
      SUBTITLE_SAVE_ERROR_TITLE_KEY,
      "subtitleSaveError.details.show",
      "subtitleSaveError.details.hide",
      "titleBar.menu.saveSubtitles",
      "speechRecognition.saveSubtitles",
      ...Object.values(SUBTITLE_FORM_KEYS).flatMap((form) => [
        form.name,
        form.description,
      ]),
      ...SUBTITLE_SAVE_FAILURE_CODES.map((code) => SUBTITLE_SAVE_ERROR_KEYS[code]),
    ];
    for (const catalog of [en, zhCN]) {
      for (const key of keys) {
        const message = messageAt(catalog, key);
        expect(typeof message, key).toBe("string");
        expect((message as string).length, key).toBeGreaterThan(0);
      }
    }
    expect(new Set(Object.values(SUBTITLE_SAVE_ERROR_KEYS)).size).toBe(
      SUBTITLE_SAVE_FAILURE_CODES.length,
    );
  });

  it("give the item and the button that open the dialog one label", () => {
    expect(en.speechRecognition.saveSubtitles).toBe(en.titleBar.menu.saveSubtitles);
    expect(zhCN.speechRecognition.saveSubtitles).toBe(zhCN.titleBar.menu.saveSubtitles);
  });
});
