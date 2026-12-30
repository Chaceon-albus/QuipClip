/**
 * The texts of the Recognize Speech dialog (ADR 085, ADR 091, ADR 011): a message in both catalogs
 * for each reason, each language, each engine and each error code, the progress line, the outcome,
 * and the item of the menu of a clip.
 */

import { readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
import { describe, expect, it } from "vitest";
import { createI18nInstance } from "@/i18n";
import { en } from "@/i18n/locales/en";
import { zhCN } from "@/i18n/locales/zh-CN";
import type { AudioStreamOverride } from "@/features/media/audioStream";
import {
  RECOGNITION_END_ERROR_CODES,
  RECOGNITION_PREPARATION_ERROR_CODES,
  RECOGNITION_RUN_ERROR_CODES,
  RECOGNITION_START_ERROR_CODES,
  type RecognitionProgress,
  RECOGNITION_PREPARING_STEPS,
  type RecognitionPreparing,
} from "@/features/speech/recognition/types";
import { SPEECH_ENGINES, SPEECH_LANGUAGES } from "@/features/speech/types";
import { isMacOSUserAgent, isSpeechPlatformUserAgent } from "@/lib/platform";
import {
  TEST_LINUX,
  TEST_MACOS,
  TEST_WINDOWS,
  type TestPlatform,
} from "@/lib/platformTestSupport";
import { RECOGNIZE_SPEECH_BLOCKS } from "./recognizeSpeechAdmission";
import type { RecognizeSpeechPhase } from "./recognizeSpeechDialogController";
import {
  blockOffersSpeechSettings,
  failedOutcomeMessage,
  footerOfPhase,
  type RecognizeSpeechFooter,
  presentRecognitionProgress,
  presentRecognizeSpeechMenuItem,
  presentRecognizeSpeechOutcome,
  recognitionStepOf,
  RECOGNITION_ERROR_KEYS,
  RECOGNITION_REPLACE_CHANGES_NOTE_KEY,
  RECOGNITION_REPLACE_NOTE_KEY,
  recognizeSpeechBlockKey,
  SPEECH_DOWNLOAD_NOTE_KEY,
  SPEECH_ENGINE_NAME_KEYS,
  SPEECH_LANGUAGE_NAME_KEYS,
  type TranslateText,
} from "./recognizeSpeechPresenter";
import { PREFERRED_AUDIO, SECOND_STREAM, testImported } from "./speechTestSupport";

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

/** Asserts that `key` names a text in both catalogs. */
function expectInBothCatalogs(key: string): void {
  for (const catalog of [en, zhCN]) {
    const message = messageAt(catalog, key);
    expect(typeof message, key).toBe("string");
    expect((message as string).length, key).toBeGreaterThan(0);
  }
}

/**
 * The catalog keys that this test checks in both catalogs: the item of the menu of a clip, the texts
 * that the component reads, and keys that the presenter selects.
 */
const DIALOG_KEYS = [
  "timeline.clip.recognizeSpeech",
  "speechRecognition.title",
  "speechRecognition.description",
  "speechRecognition.jobDescription",
  "speechRecognition.video",
  "speechRecognition.engine",
  "speechRecognition.duration",
  "speechRecognition.language",
  "speechRecognition.downloadNote",
  "speechRecognition.recognize",
  "speechRecognition.starting",
  "speechRecognition.progress",
  "speechRecognition.progressLabel",
  "speechRecognition.canceling",
  "speechRecognition.discarded",
  "speechRecognition.failed",
  "speechRecognition.modelLoadFailedHint",
  "speechRecognition.openSettings",
  "speechRecognition.details.show",
  "speechRecognition.details.hide",
  "common.cancel",
  "common.close",
];

describe("the catalog keys of the dialog", () => {
  it("name a text in both catalogs", () => {
    for (const key of DIALOG_KEYS) {
      expectInBothCatalogs(key);
    }
    // English has the two plural forms. Chinese uses only `other`.
    expectInBothCatalogs("speechRecognition.finished_other");
    expect(en.speechRecognition.finished_one).toContain("{{count}}");
    expect(en.speechRecognition.finished_other).toContain("{{count}}");
    expect(zhCN.speechRecognition.finished_other).toContain("{{count}}");
    for (const catalog of [en, zhCN]) {
      expect(catalog.speechRecognition.progress).toContain("{{done}}");
      expect(catalog.speechRecognition.progress).toContain("{{total}}");
    }
  });

  it("have one qualified note of the download", () => {
    expect(SPEECH_DOWNLOAD_NOTE_KEY).toBe("speechRecognition.downloadNote");
    expectInBothCatalogs(SPEECH_DOWNLOAD_NOTE_KEY);
    // The last reported state can be old, so the note applies only if the assets are missing.
    expect(en.speechRecognition.downloadNote).toBe(
      "If the speech assets of this language are still missing, macOS downloads them first. This can take some time.",
    );
    expect(zhCN.speechRecognition.downloadNote).toBe(
      "如果尚未安装此语言的语音资源，macOS 会先下载这些资源。这可能需要一些时间。",
    );
    expect(Object.keys(en.speechRecognition)).not.toContain("downloadNotePossible");
    expect(Object.keys(zhCN.speechRecognition)).not.toContain("downloadNotePossible");
  });

  it("have a message for each reason that offers no Recognize", () => {
    for (const reason of RECOGNIZE_SPEECH_BLOCKS) {
      expectInBothCatalogs(recognizeSpeechBlockKey(reason, true));
      expectInBothCatalogs(recognizeSpeechBlockKey(reason, false));
    }
    expect(RECOGNIZE_SPEECH_BLOCKS.filter(blockOffersSpeechSettings)).toEqual([
      "engineStateFailed",
      "noEngine",
    ]);
  });

  it("name the model on Windows, which has one engine, and give the note of the Speech tab on macOS (ADR 092)", () => {
    const keysOn = ({ userAgent }: TestPlatform) =>
      RECOGNIZE_SPEECH_BLOCKS.map((reason) =>
        recognizeSpeechBlockKey(reason, isMacOSUserAgent(userAgent)),
      );
    // The reasons before `noEngine` have one text on both platforms.
    const shared = [
      "speechRecognition.block.notOnTimeline",
      "speechRecognition.block.noLength",
      "settings.speech.loading",
      "settings.speech.loadFailed",
    ];
    expect(keysOn(TEST_MACOS)).toEqual([...shared, "settings.speech.noEngine"]);
    expect(keysOn(TEST_WINDOWS)).toEqual([
      ...shared,
      "speechRecognition.block.noModel",
    ]);
    // The text names the engine and the tab as the other texts do.
    for (const catalog of [en, zhCN]) {
      expect(catalog.speechRecognition.block.noModel).toContain(
        catalog.settings.speech.engine.funAsrNano,
      );
      expect(catalog.speechRecognition.block.noModel).toContain(
        catalog.settings.tab.speech,
      );
    }
  });

  it("name no part of macOS in a text that Windows shows for Fun-ASR-Nano", () => {
    // `unsupportedTarget` names the two platforms, and Windows does not give it.
    const errors = Object.entries(RECOGNITION_ERROR_KEYS)
      .filter(([code]) => code !== "unsupportedTarget")
      .map(([, key]) => key);
    const keys = [
      ...DIALOG_KEYS.filter((key) => key !== SPEECH_DOWNLOAD_NOTE_KEY),
      ...RECOGNIZE_SPEECH_BLOCKS.map((reason) =>
        recognizeSpeechBlockKey(reason, false),
      ),
      ...errors,
    ];
    for (const key of keys) {
      for (const catalog of [en, zhCN]) {
        expect(messageAt(catalog, key), key).not.toMatch(/macOS|\bMac\b|⌘|Cmd/);
      }
    }
  });

  it("have a name for each engine and each language", () => {
    for (const engine of SPEECH_ENGINES) {
      expectInBothCatalogs(SPEECH_ENGINE_NAME_KEYS[engine]);
    }
    for (const language of SPEECH_LANGUAGES) {
      expectInBothCatalogs(SPEECH_LANGUAGE_NAME_KEYS[language]);
    }
  });

  it("have a message for each code of a refused start and of a failed recognition (ADR 011)", () => {
    const codes = [
      ...RECOGNITION_START_ERROR_CODES,
      ...RECOGNITION_PREPARATION_ERROR_CODES,
      ...RECOGNITION_RUN_ERROR_CODES,
      ...RECOGNITION_END_ERROR_CODES,
      "invalidResponse",
      "commandExecutionFailed",
    ] as const;
    for (const code of codes) {
      expectInBothCatalogs(RECOGNITION_ERROR_KEYS[code]);
    }
    // No code without a place in the lists.
    expect(new Set(Object.keys(RECOGNITION_ERROR_KEYS))).toEqual(new Set(codes));
  });

  it("share a message of the export or of its measurement only for a code that means the same thing there", () => {
    expect(RECOGNITION_ERROR_KEYS.audioStreamChanged).toBe(
      "loudnessError.audioStreamChanged",
    );
    expect(RECOGNITION_ERROR_KEYS.sourceKindChanged).toBe(
      "loudnessError.sourceKindChanged",
    );
    // The recognition has its own message for these codes. The export text names the export, the
    // marked segments or the preset, or it offers an export of the video only.
    for (const code of [
      "preparationTimedOut",
      "noSegments",
      "sourceRevisionMismatch",
      "invalidSources",
      "invalidSegmentCount",
      "audioGapTooLong",
      "audioFormatChangeUnsupported",
      "ffmpegProcessFailed",
      "commandExecutionFailed",
      "workDirectoryUnavailable",
      "tooManySources",
      "tooManySegments",
      "invalidSegment",
      "piecesOutOfOrder",
    ] as const) {
      expect(RECOGNITION_ERROR_KEYS[code]).toBe(`speechRecognitionError.${code}`);
    }
    for (const code of ["audioGapTooLong", "audioFormatChangeUnsupported"] as const) {
      expect(en.exportError[code]).toContain("only the video");
      expect(en.speechRecognitionError[code]).not.toContain("only the video");
      expect(zhCN.exportError[code]).toContain("只导出视频");
      expect(zhCN.speechRecognitionError[code]).not.toContain("导出");
    }
  });

  it("name no marked segment and no export preset: a recognition reads one whole video (ADR 091)", () => {
    const keys = [
      ...DIALOG_KEYS,
      ...RECOGNIZE_SPEECH_BLOCKS.flatMap((reason) => [
        recognizeSpeechBlockKey(reason, true),
        recognizeSpeechBlockKey(reason, false),
      ]),
      ...Object.values(RECOGNITION_ERROR_KEYS),
    ];
    for (const key of keys) {
      expect(messageAt(en, key), key).not.toMatch(/segment|preset|marked/i);
      expect(messageAt(zhCN, key), key).not.toMatch(/片段|预设|标记/);
    }
  });

  it("give the limits of the Rust export in both languages", () => {
    // The recognition prepares its audio with the export module of Rust, so its limits hold.
    const source = readFileSync(
      fileURLToPath(
        new URL("../../../src-tauri/src/ffmpeg/export/mod.rs", import.meta.url),
      ),
      "utf8",
    );
    const pieces = /\npub const MAX_EXPORT_PIECES: usize = (\d+);\n/.exec(source);
    const inputs = /\npub const MAX_EXPORT_INPUTS: usize = (\d+);\n/.exec(
      readFileSync(
        fileURLToPath(
          new URL("../../../src-tauri/src/ffmpeg/export/inputs.rs", import.meta.url),
        ),
        "utf8",
      ),
    );
    expect(pieces).not.toBeNull();
    expect(inputs).not.toBeNull();
    for (const catalog of [en, zhCN]) {
      expect(catalog.speechRecognitionError.piecesOutOfOrder).toContain(
        ` ${inputs![1]} `,
      );
      expect(catalog.speechRecognitionError.tooManySegments).toContain(
        ` ${pieces![1]} `,
      );
    }
    // The message of the gaps that ADR 096 gives.
    expect(en.speechRecognitionError.audioGapTooLong).toBe(
      "The audio of this file has too many long gaps. So QuipClip cannot recognize this file.",
    );
    expect(zhCN.speechRecognitionError.audioGapTooLong).toBe(
      "此文件的音频中有过多较长的中断。因此 QuipClip 无法识别此文件。",
    );
    // The first FFmpeg that can filter audio whose format changes (ADR 098).
    for (const catalog of [en, zhCN]) {
      for (const texts of [catalog.exportError, catalog.speechRecognitionError]) {
        expect(texts.audioFormatChangeUnsupported).toContain(" FFmpeg 7.1 ");
      }
    }
  });

  it("translate in each language of the interface", async () => {
    const i18n = await createI18nInstance({ initialPreference: "en" });
    expect(i18n.t("speechRecognition.finished", { count: 1 })).toBe(
      "The recognition finished with 1 subtitle.",
    );
    expect(i18n.t("speechRecognition.finished", { count: 3 })).toBe(
      "The recognition finished with 3 subtitles.",
    );
    // Zero takes the plural form in English.
    expect(i18n.t("speechRecognition.finished", { count: 0 })).toBe(
      "The recognition finished with 0 subtitles.",
    );
    await i18n.changeLanguage("zh-CN");
    expect(i18n.t("speechRecognition.finished", { count: 1 })).toBe(
      "识别已完成，共 1 条字幕。",
    );
    expect(i18n.t("speechRecognition.finished", { count: 0 })).toBe(
      "识别已完成，共 0 条字幕。",
    );
  });

  it("say that a new recognition replaces the result of the video, also a result with no subtitle", async () => {
    const i18n = await createI18nInstance({ initialPreference: "en" });
    const noteOf = (count: number) => i18n.t(RECOGNITION_REPLACE_NOTE_KEY, { count });
    expect([0, 1, 12].map(noteOf)).toEqual([
      "This file has a result with no subtitles. A new recognition replaces it.",
      "This file already has 1 subtitle. A new recognition replaces it.",
      "This file already has 12 subtitles. A new recognition replaces them.",
    ]);
    await i18n.changeLanguage("zh-CN");
    expect([0, 1, 12].map(noteOf)).toEqual([
      "此文件已有一份不含字幕的结果。重新识别会替换该结果。",
      "此文件已有 1 条字幕。识别完成后会替换这些字幕。",
      "此文件已有 12 条字幕。识别完成后会替换这些字幕。",
    ]);
  });

  it("say that the subtitles have changes that no file has (ADR 095)", async () => {
    const i18n = await createI18nInstance({ initialPreference: "en" });
    expect(i18n.t(RECOGNITION_REPLACE_CHANGES_NOTE_KEY)).toBe(
      "The current subtitles have changes that you did not export.",
    );
    await i18n.changeLanguage("zh-CN");
    expect(i18n.t(RECOGNITION_REPLACE_CHANGES_NOTE_KEY)).toBe(
      "现有字幕有未导出的修改。",
    );
  });
});

describe("the item of the menu of a clip (ADR 091)", () => {
  const media = testImported("/a.mp4", 10, 1);
  const silent = testImported("/a.mp4", 10, 1, { audio: null });

  it.each([TEST_MACOS, TEST_WINDOWS])(
    "shows on $name, and is enabled while the source has an effective audio stream",
    ({ userAgent }) => {
      const itemOf = (
        source: Parameters<typeof presentRecognizeSpeechMenuItem>[1],
        override?: AudioStreamOverride,
      ) =>
        presentRecognizeSpeechMenuItem(
          isSpeechPlatformUserAgent(userAgent),
          source,
          override,
        );
      const enabled = { shown: true, enabled: true };
      const disabled = { shown: true, enabled: false };
      expect(itemOf(media)).toEqual(enabled);
      expect(itemOf(media, SECOND_STREAM)).toEqual(enabled);
      expect(itemOf(silent)).toEqual(disabled);
      expect(itemOf(undefined)).toEqual(disabled);
      // An FLV source has the stream of its probe only (ADR 070).
      const flv = testImported("/a.flv", 10, 1, { formatNames: ["flv"], audio: null });
      expect(itemOf(flv, PREFERRED_AUDIO)).toEqual(disabled);
    },
  );

  it("does not show on another platform (ADR 092)", () => {
    const recognizesSpeech = isSpeechPlatformUserAgent(TEST_LINUX.userAgent);
    expect(presentRecognizeSpeechMenuItem(recognizesSpeech, media, undefined)).toEqual({
      shown: false,
      enabled: false,
    });
  });
});

describe("presentRecognitionProgress", () => {
  function presentProgress(progress: RecognitionProgress | null) {
    return presentRecognitionProgress({ preparing: null, progress }, "en");
  }

  it("has no value before the first progress and while the total is not known", () => {
    const starting = { percent: null, key: "speechRecognition.starting", values: {} };
    expect(presentProgress(null)).toEqual(starting);
    expect(presentProgress({ doneSeconds: 1, totalSeconds: 0 })).toEqual(starting);
    expect(presentProgress({ doneSeconds: 1, totalSeconds: Number.NaN })).toEqual(
      starting,
    );
  });

  it("gives the seconds done of the seconds total, clamped to 0 and to the total", () => {
    expect(presentProgress({ doneSeconds: 65, totalSeconds: 130 })).toEqual({
      percent: 50,
      key: "speechRecognition.progress",
      values: { done: "1:05", total: "2:10" },
    });
    expect(presentProgress({ doneSeconds: 200, totalSeconds: 130 })).toMatchObject({
      percent: 100,
      values: { done: "2:10", total: "2:10" },
    });
    expect(presentProgress({ doneSeconds: -3, totalSeconds: 130 })).toMatchObject({
      percent: 0,
      values: { done: "0:00" },
    });
    expect(
      presentProgress({ doneSeconds: Number.NaN, totalSeconds: 3700 }),
    ).toMatchObject({ percent: 0, values: { done: "0:00", total: "1:01:40" } });
  });

  it("shows a step of the preparation while it reads, before the recognition (ADR 097, ADR 112)", () => {
    const present = (
      doneSeconds: number,
      progress: RecognitionProgress | null = null,
      locale = "en",
      totalSeconds = 100,
      step: RecognitionPreparing["step"] = "checkingAudio",
    ) =>
      presentRecognitionProgress(
        { preparing: { step, doneSeconds, totalSeconds }, progress },
        locale,
      );
    // The bar has the whole percent of the line.
    for (const [doneSeconds, totalSeconds, percent] of [
      [0, 100, 0],
      [42.5, 100, 42],
      [99.9, 100, 99],
      [35_999.999999, 36_000, 99],
      // In seconds, the quotient is 28.999999999999996.
      [9.28, 32, 29],
      // The product 0.12818 * 1_000_000 is 128179.99999999999, so it must round.
      [0.12818, 0.1508, 85],
    ] as const) {
      expect(present(doneSeconds, null, "en", totalSeconds)).toEqual({
        percent,
        key: "speechRecognition.checkingAudio",
        values: { percent: `${percent}%` },
      });
    }
    expect(present(42.5, null, "en", 100, "readingAudio")).toEqual({
      percent: 42,
      key: "speechRecognition.readingAudio",
      values: { percent: "42%" },
    });
    // The number format of the language writes the percent. French puts a space in it.
    const french = new Intl.NumberFormat("fr", { style: "percent" }).format(0.42);
    expect(french).not.toBe("42%");
    expect(present(42.5, null, "fr").values).toEqual({ percent: french });
    // When the step ended, the dialog waits for the next one or for the engine.
    for (const step of RECOGNITION_PREPARING_STEPS) {
      expect(present(100, null, "en", 100, step)).toEqual(presentProgress(null));
    }
    // The first progress of the recognition replaces the check.
    const progress = { doneSeconds: 0, totalSeconds: 130 };
    expect(present(42.5, progress)).toEqual(presentProgress(progress));
    for (const catalog of [en, zhCN]) {
      expect(catalog.speechRecognition.readingAudio).toContain("{{percent}}");
      expect(catalog.speechRecognition.checkingAudio).toContain("{{percent}}");
    }
  });
});

const FINISHED = {
  kind: "finished",
  cueCount: 1,
  audioKey: "a",
  engine: "funAsrNano",
  language: "en",
  duration: "00:00:10",
} as const;

describe("recognitionStepOf (ADR 110, ADR 111)", () => {
  const JOB = {
    job: 1,
    engine: "funAsrNano",
    language: "en",
    duration: "00:00:10",
    before: { kind: "idle" },
  } as const;
  const stepOf = (
    preparing: RecognitionPreparing | null,
    progress: RecognitionProgress | null,
  ) =>
    recognitionStepOf({
      ...JOB,
      kind: "running",
      audioKey: "a",
      replacesChanges: false,
      preparing,
      progress,
    });

  it("is null while no recognition runs", () => {
    expect(recognitionStepOf({ kind: "idle" })).toBeNull();
    expect(
      recognitionStepOf({
        kind: "ended",
        outcome: { kind: "discarded", cause: "removal" },
      }),
    ).toBeNull();
  });

  it("gives a whole percent that rounds down, and never 100", () => {
    expect(stepOf(null, null)).toEqual({ step: "starting", percent: null });
    for (const step of RECOGNITION_PREPARING_STEPS) {
      expect(stepOf({ step, doneSeconds: 9.27, totalSeconds: 32 }, null)).toEqual({
        step,
        percent: 28,
      });
    }
    expect(stepOf(null, { doneSeconds: 42.9, totalSeconds: 100 })).toEqual({
      step: "recognizing",
      percent: 42,
    });
    expect(stepOf(null, { doneSeconds: 100, totalSeconds: 100 })?.percent).toBe(99);
    expect(recognitionStepOf({ ...JOB, kind: "canceling", cause: "user" })).toEqual({
      step: "canceling",
      percent: null,
    });
  });
});

describe("footerOfPhase (ADR 110)", () => {
  const job = {
    job: 1,
    engine: "funAsrNano",
    language: "en",
    duration: "00:00:10",
    before: { kind: "idle" },
  } as const;

  it.each<[string, RecognizeSpeechPhase, RecognizeSpeechFooter]>([
    ["idle", { kind: "idle" }, "setup"],
    [
      "running",
      {
        ...job,
        kind: "running",
        audioKey: "a",
        replacesChanges: false,
        preparing: null,
        progress: null,
      },
      "run",
    ],
    ["canceling", { ...job, kind: "canceling", cause: "user" }, "setup"],
    ["finished", { kind: "ended", outcome: FINISHED }, "finished"],
    [
      "discarded",
      { kind: "ended", outcome: { kind: "discarded", cause: "removal" } },
      "setup",
    ],
    [
      "failed",
      {
        kind: "ended",
        outcome: {
          kind: "failed",
          code: "noAudio",
          detail: null,
          engine: "funAsrNano",
          language: "en",
        },
      },
      "setup",
    ],
  ])("gives the buttons of the phase %s", (_name, phase, footer) => {
    expect(footerOfPhase(phase)).toBe(footer);
  });
});

describe("presentRecognizeSpeechOutcome", () => {
  it("counts the cues of a finished recognition, also zero cues", () => {
    expect(presentRecognizeSpeechOutcome({ ...FINISHED, cueCount: 4 })).toEqual({
      kind: "finished",
      key: "speechRecognition.finished",
      values: { count: 4 },
    });
    expect(presentRecognizeSpeechOutcome({ ...FINISHED, cueCount: 0 })).toEqual({
      kind: "finished",
      key: "speechRecognition.finished",
      values: { count: 0 },
    });
  });

  it("says that a result was not kept", () => {
    expect(
      presentRecognizeSpeechOutcome({ kind: "discarded", cause: "removal" }),
    ).toEqual({ kind: "discarded", key: "speechRecognition.discarded" });
    expect(
      presentRecognizeSpeechOutcome({ kind: "discarded", cause: "changes" }),
    ).toEqual({ kind: "discarded", key: "speechRecognition.discardedForChanges" });
  });

  it("gives the message of the code and its detail, and the hint of the model only after modelLoadFailed", () => {
    expect(
      presentRecognizeSpeechOutcome({
        kind: "failed",
        code: "busy",
        detail: null,
        engine: "appleSpeech",
        language: "ja",
      }),
    ).toEqual({
      kind: "failed",
      titleKey: "speechRecognition.failed",
      messageKey: "speechRecognitionError.busy",
      nameKeys: {
        engine: "settings.speech.engine.appleSpeech",
        language: "speechRecognition.languages.ja",
      },
      detail: null,
      modelHint: false,
    });
    expect(
      presentRecognizeSpeechOutcome({
        kind: "failed",
        code: "modelLoadFailed",
        detail: "stderr tail",
        engine: "funAsrNano",
        language: "zh",
      }),
    ).toEqual({
      kind: "failed",
      titleKey: "speechRecognition.failed",
      messageKey: "speechRecognitionError.modelLoadFailed",
      nameKeys: {
        engine: "settings.speech.engine.funAsrNano",
        language: "speechRecognition.languages.zh",
      },
      detail: "stderr tail",
      modelHint: true,
    });
    expect(
      presentRecognizeSpeechOutcome({
        kind: "failed",
        code: "sourceNotFound",
        detail: "/a",
        engine: "funAsrNano",
        language: "en",
      }),
    ).toMatchObject({ messageKey: "exportError.sourceNotFound", modelHint: false });
  });
});

describe("failedOutcomeMessage", () => {
  /** A fake catalog: `message` is the text of the message key, with i18next interpolation. */
  function catalog(message: string): TranslateText {
    const names: Record<string, string> = {
      engine: "Fun-ASR-Nano",
      language: "英语",
      apple: "macOS 语音识别",
      digits: "引擎 2",
    };
    return (key, values) =>
      key === "message"
        ? message.replace(/\{\{(\w+)\}\}/g, (_mark, name: string) =>
            String(values?.[name] ?? ""),
          )
        : (names[key] ?? key);
  }

  const view = (engine: string) => ({
    messageKey: "message",
    nameKeys: { engine, language: "language" },
  });

  it("adds a space only where a Han character meets a Latin letter or a digit", () => {
    expect(failedOutcomeMessage(view("engine"), catalog("使用{{engine}}完成"))).toBe(
      "使用 Fun-ASR-Nano 完成",
    );
    expect(failedOutcomeMessage(view("apple"), catalog("使用{{engine}}完成"))).toBe(
      "使用 macOS 语音识别完成",
    );
    expect(failedOutcomeMessage(view("digits"), catalog("{{engine}}完成"))).toBe(
      "引擎 2 完成",
    );
    // At the start and the end of the text, and next to punctuation, no space.
    expect(
      failedOutcomeMessage(view("engine"), catalog("{{engine}}，{{language}}")),
    ).toBe("Fun-ASR-Nano，英语");
    expect(failedOutcomeMessage(view("engine"), catalog("不支持{{language}}。"))).toBe(
      "不支持英语。",
    );
    // A space in the text stays, and Latin next to Latin gets none.
    expect(failedOutcomeMessage(view("engine"), catalog("with {{engine}}."))).toBe(
      "with Fun-ASR-Nano.",
    );
    expect(failedOutcomeMessage(view("engine"), catalog("x{{engine}}y"))).toBe(
      "xFun-ASR-Nanoy",
    );
  });

  it("gives a message with no name unchanged", () => {
    expect(failedOutcomeMessage(view("engine"), catalog("QuipClip 无法运行。"))).toBe(
      "QuipClip 无法运行。",
    );
  });

  it("names the engine and the language in each catalog text that refers to them", () => {
    for (const catalogOf of [en, zhCN]) {
      expect(catalogOf.speechRecognitionError.workerFailed).toContain("{{engine}}");
      expect(catalogOf.speechRecognitionError.engineUnavailable).toContain(
        "{{engine}}",
      );
      expect(catalogOf.speechRecognitionError.engineUnavailable).toContain(
        "{{language}}",
      );
    }
  });
});
