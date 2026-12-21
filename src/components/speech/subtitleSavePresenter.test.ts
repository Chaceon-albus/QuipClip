/**
 * The texts and the states of Save Subtitles (ADR 085, ADR 026, ADR 011): the item of the title
 * bar, the button of the Recognize Speech dialog, the name of a saved file in that dialog, and a
 * message in both catalogs for each failure code.
 */

import { describe, expect, it } from "vitest";
import { en } from "@/i18n/locales/en";
import { zhCN } from "@/i18n/locales/zh-CN";
import type { RecognitionScope } from "@/features/speech/recognition/types";
import { recognitionAudioKey } from "@/features/speech/result/result";
import type { SpeechRecognitionResult } from "@/features/speech/result/types";
import { SUBTITLE_SAVE_FAILURE_CODES } from "@/features/speech/subtitles/types";
import { recognitionRequestOf } from "./recognitionRequestNow";
import type { RecognizeSpeechPhase } from "./recognizeSpeechDialogController";
import {
  testFacts,
  testPreset,
  testSettings,
  twoClipTimeline,
} from "./speechTestSupport";
import {
  presentSaveSubtitlesButton,
  presentSaveSubtitlesMenuItem,
  savedSubtitleFileName,
  SUBTITLE_SAVE_ERROR_KEYS,
  SUBTITLE_SAVE_ERROR_TITLE_KEY,
} from "./subtitleSavePresenter";

/** The scope of the request of the test stores, with a preset of the sample rate `audioSampleRate`. */
function scopeOf(audioSampleRate: "source" | 48000 = "source"): RecognitionScope {
  const scope = recognitionRequestOf(
    testFacts(twoClipTimeline(), {
      settings: testSettings([testPreset({ audioSampleRate })]),
    }),
  ).scope;
  if (scope === null) {
    throw new Error("the test stores give no scope");
  }
  return scope;
}

const SCOPE = scopeOf();
const OTHER_SCOPE = scopeOf(48000);

function resultOf(scope: RecognitionScope = SCOPE): SpeechRecognitionResult {
  return {
    engine: "funAsrNano",
    language: "zh",
    audioKey: recognitionAudioKey(scope),
    pieces: [],
    cues: [{ startMs: 0, endMs: 1000, text: "你好" }],
  };
}

const FINISHED: RecognizeSpeechPhase = {
  kind: "ended",
  outcome: { kind: "finished", cueCount: 1 },
};

/** Each phase of the dialog but `ended` with the outcome `finished`. */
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

describe("the item Save Subtitles… of the title bar (ADR 085)", () => {
  it("is enabled on macOS while the result is current", () => {
    expect(presentSaveSubtitlesMenuItem(true, resultOf(), SCOPE)).toEqual({
      shown: true,
      enabled: true,
    });
  });

  it("is not enabled on macOS while the result is not current", () => {
    expect(recognitionAudioKey(OTHER_SCOPE)).not.toBe(recognitionAudioKey(SCOPE));
    expect(presentSaveSubtitlesMenuItem(true, resultOf(), OTHER_SCOPE)).toEqual({
      shown: true,
      enabled: false,
    });
    // The page cannot make a request now.
    expect(presentSaveSubtitlesMenuItem(true, resultOf(), null)).toEqual({
      shown: true,
      enabled: false,
    });
  });

  it("is not enabled on macOS with no result", () => {
    expect(presentSaveSubtitlesMenuItem(true, null, SCOPE)).toEqual({
      shown: true,
      enabled: false,
    });
  });

  it("is not on Windows", () => {
    for (const result of [resultOf(), null]) {
      expect(presentSaveSubtitlesMenuItem(false, result, SCOPE)).toEqual({
        shown: false,
        enabled: false,
      });
    }
  });
});

describe("the button Save Subtitles… of the Recognize Speech dialog (ADR 085)", () => {
  it("shows with the outcome finished, enabled while the result is current", () => {
    expect(presentSaveSubtitlesButton(FINISHED, resultOf(), SCOPE)).toEqual({
      shown: true,
      enabled: true,
    });
    // It follows a change of the settings or of the timeline that changes the key.
    expect(presentSaveSubtitlesButton(FINISHED, resultOf(), OTHER_SCOPE)).toEqual({
      shown: true,
      enabled: false,
    });
    expect(presentSaveSubtitlesButton(FINISHED, resultOf(), null)).toEqual({
      shown: true,
      enabled: false,
    });
    // Clear Timeline removed the result.
    expect(presentSaveSubtitlesButton(FINISHED, null, SCOPE)).toEqual({
      shown: true,
      enabled: false,
    });
  });

  it("does not show in another phase or with another outcome", () => {
    for (const phase of OTHER_PHASES) {
      expect(presentSaveSubtitlesButton(phase, resultOf(), SCOPE)).toEqual({
        shown: false,
        enabled: false,
      });
    }
  });
});

describe("the name of a saved file in the Recognize Speech dialog", () => {
  it("shows with the outcome finished while the result is the result of the save", () => {
    const saved = { fileName: "talk.srt", resultNumber: 3 };
    expect(savedSubtitleFileName(FINISHED, saved, 3)).toBe("talk.srt");
    // A later recognition replaced the result, or a removal took it.
    expect(savedSubtitleFileName(FINISHED, saved, 4)).toBeNull();
    expect(savedSubtitleFileName(FINISHED, saved, null)).toBeNull();
    expect(savedSubtitleFileName(FINISHED, null, 3)).toBeNull();
    for (const phase of OTHER_PHASES) {
      expect(savedSubtitleFileName(phase, saved, 3)).toBeNull();
    }
  });
});

describe("the catalogs of Save Subtitles (ADR 011)", () => {
  it("have a message for each failure code and the texts of the dialogs", () => {
    const keys = [
      SUBTITLE_SAVE_ERROR_TITLE_KEY,
      "subtitleSaveError.details.show",
      "subtitleSaveError.details.hide",
      "titleBar.menu.saveSubtitles",
      "speechRecognition.saveSubtitles",
      "speechRecognition.saved",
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

  it("name the file of a save", () => {
    expect(en.speechRecognition.saved).toContain("{{name}}");
    expect(zhCN.speechRecognition.saved).toContain("{{name}}");
    expect(en.speechRecognition.saveSubtitles).toBe(en.titleBar.menu.saveSubtitles);
    expect(zhCN.speechRecognition.saveSubtitles).toBe(zhCN.titleBar.menu.saveSubtitles);
  });
});
