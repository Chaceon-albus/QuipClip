/**
 * The texts and the states of Save Subtitles (ADR 091, ADR 026, ADR 011): the item of the title bar,
 * the button of the Recognize Speech dialog, and a message in both catalogs for each form of the
 * file, for each reason that disables Edited video and for each failure code.
 */

import { describe, expect, it } from "vitest";
import { en } from "@/i18n/locales/en";
import { zhCN } from "@/i18n/locales/zh-CN";
import {
  MAX_EXPORT_INPUTS,
  MAX_EXPORT_PIECES,
} from "@/features/export/sequenceRequest";
import { EDITED_VIDEO_BLOCKS } from "@/features/speech/editedVideo/types";
import { PIECE_STARTS_FAILURE_CODES } from "@/features/speech/pieceStarts/types";
import { SUBTITLE_SAVE_FAILURE_CODES } from "@/features/speech/subtitles/types";
import { isSpeechPlatformUserAgent } from "@/lib/platform";
import { TEST_LINUX, TEST_MACOS, TEST_WINDOWS } from "@/lib/platformTestSupport";
import type { RecognizeSpeechPhase } from "./recognizeSpeechDialogController";
import { SUBTITLE_FORMS } from "./saveSubtitlesModel";
import {
  presentSaveSubtitlesButton,
  presentSaveSubtitlesMenuItem,
  saveSubtitlesFailureKey,
  SUBTITLE_FORM_KEYS,
} from "./saveSubtitlesPresenter";
import { testVideo } from "./speechTestSupport";
import {
  EDITED_VIDEO_BLOCK_KEYS,
  PIECE_STARTS_ERROR_KEYS,
  SUBTITLE_SAVE_ERROR_KEYS,
  SUBTITLE_SAVE_ERROR_TITLE_KEY,
  VIDEOS_WITHOUT_SUBTITLES_KEY,
} from "./subtitleFailureKeys";

const VIDEO_A = testVideo("A");

const FINISHED: RecognizeSpeechPhase = {
  kind: "ended",
  outcome: {
    kind: "finished",
    cueCount: 1,
    audioKey: VIDEO_A.result.audioKey,
    engine: "funAsrNano",
    language: "zh",
    duration: "00:00:10",
  },
};

/** Each phase of the Recognize Speech dialog but `ended` with the outcome `finished`. */
const OTHER_PHASES: readonly RecognizeSpeechPhase[] = [
  { kind: "idle" },
  {
    kind: "running",
    job: 1,
    engine: "funAsrNano",
    language: "zh",
    duration: "00:00:10",
    audioKey: VIDEO_A.result.audioKey,
    replacesChanges: false,
    before: { kind: "idle" },
    preparing: null,
    progress: null,
  },
  {
    kind: "canceling",
    cause: "user",
    job: 1,
    engine: "funAsrNano",
    language: "zh",
    duration: "00:00:10",
    before: { kind: "idle" },
  },
  { kind: "ended", outcome: { kind: "discarded", cause: "removal" } },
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
  it.each([TEST_MACOS, TEST_WINDOWS])(
    "is enabled on $name while a video on the timeline has a subtitle",
    ({ userAgent }) => {
      const recognizesSpeech = isSpeechPlatformUserAgent(userAgent);
      expect(presentSaveSubtitlesMenuItem(recognizesSpeech, [VIDEO_A])).toEqual({
        shown: true,
        enabled: true,
      });
      expect(presentSaveSubtitlesMenuItem(recognizesSpeech, [])).toEqual({
        shown: true,
        enabled: false,
      });
    },
  );

  it("is not on another platform (ADR 092)", () => {
    const recognizesSpeech = isSpeechPlatformUserAgent(TEST_LINUX.userAgent);
    for (const videos of [[VIDEO_A], []]) {
      expect(presentSaveSubtitlesMenuItem(recognizesSpeech, videos)).toEqual({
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

  it("is enabled after an import for the same audio, also when the recognition found no subtitle", () => {
    const { audioKey } = VIDEO_A.result;
    const nothingFound: RecognizeSpeechPhase = {
      kind: "ended",
      outcome: {
        kind: "finished",
        cueCount: 0,
        audioKey,
        engine: "funAsrNano",
        language: "zh",
        duration: "00:00:10",
      },
    };
    expect(presentSaveSubtitlesButton(nothingFound, "A", [])).toEqual({
      shown: true,
      enabled: false,
    });
    const imported = { ...VIDEO_A.result, engine: null, language: null };
    expect(
      presentSaveSubtitlesButton(nothingFound, "A", [{ ...VIDEO_A, result: imported }]),
    ).toEqual({ shown: true, enabled: true });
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

describe("the message of a failure", () => {
  it("comes from the codes of the command that failed", () => {
    // Both commands have this code.
    const failure = { code: "commandExecutionFailed", detail: null } as const;
    expect(saveSubtitlesFailureKey({ step: "starts", ...failure })).toBe(
      "pieceStartsError.commandExecutionFailed",
    );
    expect(saveSubtitlesFailureKey({ step: "file", ...failure })).toBe(
      "subtitleSaveError.commandExecutionFailed",
    );
  });

  it("does not say that an export stopped, in both languages", () => {
    for (const code of PIECE_STARTS_FAILURE_CODES) {
      const key = PIECE_STARTS_ERROR_KEYS[code];
      expect(messageAt(en, key), key).not.toMatch(/export stopped|prepare the export/);
      expect(messageAt(zhCN, key), key).not.toMatch(/导出已停止|导出准备/);
    }
  });
});

describe("the messages of the limits of an export", () => {
  it("name the limit, and do not say that too many segments are marked: one segment can pass it", () => {
    for (const [code, limit] of [
      ["tooManySegments", MAX_EXPORT_PIECES],
      ["piecesOutOfOrder", MAX_EXPORT_INPUTS],
    ] as const) {
      const key = PIECE_STARTS_ERROR_KEYS[code];
      for (const catalog of [en, zhCN]) {
        const message = messageAt(catalog, key);
        expect(message, key).toContain(` ${limit} `);
        expect(message, key).not.toMatch(/Too many segments|片段过多/);
      }
    }
  });
});

describe("the catalogs of Save Subtitles (ADR 011)", () => {
  it("have a message for each form, each reason, each failure code and the texts of the dialog", () => {
    const keys = [
      "saveSubtitles.title",
      "saveSubtitles.description",
      "saveSubtitles.video",
      "saveSubtitles.forms",
      "saveSubtitles.preparing",
      `${VIDEOS_WITHOUT_SUBTITLES_KEY}_other`,
      "common.save",
      "common.cancel",
      "common.close",
      SUBTITLE_SAVE_ERROR_TITLE_KEY,
      "subtitleSaveError.details.show",
      "subtitleSaveError.details.hide",
      "titleBar.menu.saveSubtitles",
      "speechRecognition.saveSubtitles",
      ...SUBTITLE_FORMS.flatMap((form) => [
        SUBTITLE_FORM_KEYS[form].name,
        SUBTITLE_FORM_KEYS[form].description,
      ]),
      ...EDITED_VIDEO_BLOCKS.map((reason) => EDITED_VIDEO_BLOCK_KEYS[reason]),
      ...SUBTITLE_SAVE_FAILURE_CODES.map((code) => SUBTITLE_SAVE_ERROR_KEYS[code]),
      ...PIECE_STARTS_FAILURE_CODES.map((code) => PIECE_STARTS_ERROR_KEYS[code]),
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
    expect(new Set(Object.values(PIECE_STARTS_ERROR_KEYS)).size).toBe(
      PIECE_STARTS_FAILURE_CODES.length,
    );
  });

  it("give the item and the button that open the dialog one label", () => {
    expect(en.speechRecognition.saveSubtitles).toBe(en.titleBar.menu.saveSubtitles);
    expect(zhCN.speechRecognition.saveSubtitles).toBe(zhCN.titleBar.menu.saveSubtitles);
  });
});
