/** The speech recognition in the status bar (ADR 110). */

import { describe, expect, it } from "vitest";
import type {
  RecognizeSpeechDialogState,
  RecognizeSpeechOutcome,
  RecognizeSpeechPhase,
} from "@/components/speech/recognizeSpeechDialogController";
import type { TranslateText } from "@/components/speech/recognizeSpeechPresenter";
import { createI18nInstance } from "@/i18n";
import {
  formatRecognitionLine,
  formatRecognitionOutcome,
  presentRecognitionIndicator,
  type RecognitionIndicatorLine,
} from "./recognitionIndicatorPresenter";

const JOB = {
  job: 1,
  engine: "funAsrNano",
  language: "en",
  duration: "00:00:10",
  before: { kind: "idle" },
} as const;

function running(
  progress: Partial<
    Pick<Extract<RecognizeSpeechPhase, { kind: "running" }>, "preparing" | "progress">
  > = {},
): RecognizeSpeechPhase {
  return {
    ...JOB,
    kind: "running",
    audioKey: "a",
    replacesChanges: false,
    preparing: null,
    progress: null,
    ...progress,
  };
}

function state(
  phase: RecognizeSpeechPhase,
  open = false,
): Pick<RecognizeSpeechDialogState, "open" | "phase" | "target"> {
  return {
    open,
    phase,
    target: { sourceId: "A", clipId: "clip-a", name: "a.mp4" },
  };
}

const FINISHED: RecognizeSpeechOutcome = {
  kind: "finished",
  cueCount: 1234,
  audioKey: "a",
  engine: "funAsrNano",
  language: "en",
  duration: "00:00:10",
};
const DISCARDED: RecognizeSpeechOutcome = { kind: "discarded", cause: "removal" };
const FAILED: RecognizeSpeechOutcome = {
  kind: "failed",
  code: "noAudio",
  detail: null,
  engine: "funAsrNano",
  language: "en",
};

describe("presentRecognitionIndicator", () => {
  it("shows nothing with no recognition, and nothing while the dialog is open", () => {
    expect(presentRecognitionIndicator(state({ kind: "idle" }))).toBeNull();
    for (const phase of [
      running(),
      { ...JOB, kind: "canceling", cause: "user" },
      { kind: "ended", outcome: FINISHED },
    ] satisfies RecognizeSpeechPhase[]) {
      expect(presentRecognitionIndicator(state(phase, true))).toBeNull();
      expect(presentRecognitionIndicator(state(phase))).not.toBeNull();
    }
  });

  it("shows the start, the steps of the preparation and the recognition, with a percent that rounds down", () => {
    const view = (phase: RecognizeSpeechPhase) =>
      presentRecognitionIndicator(state(phase));
    expect(view(running())).toEqual({
      kind: "active",
      barValue: null,
      flowing: true,
      line: { key: "statusBar.recognition.starting", percentFraction: null },
      fileName: "a.mp4",
    });
    for (const step of ["readingAudio", "checkingAudio"] as const) {
      expect(
        view(running({ preparing: { step, doneSeconds: 9.28, totalSeconds: 32 } })),
      ).toMatchObject({
        barValue: 29,
        line: { key: `statusBar.recognition.${step}`, percentFraction: 0.29 },
      });
    }
    expect(
      view(running({ progress: { doneSeconds: 42.9, totalSeconds: 100 } })),
    ).toMatchObject({
      barValue: 42,
      line: { key: "statusBar.recognition.running", percentFraction: 0.42 },
    });
  });

  it.each([
    // `(55.97 / 193) * 100` is a little below 29.
    [55.97, 193, 29],
    [55.969999, 193, 28],
    // 977 frames at 30 per second, in samples of 48 kHz: the total is no whole number of microseconds.
    [1.954, 1_563_200 / 48_000, 6],
    [1.953999, 1_563_200 / 48_000, 5],
  ])("shows %d of %d seconds as %d percent", (doneSeconds, totalSeconds, percent) => {
    expect(
      presentRecognitionIndicator(
        state(running({ progress: { doneSeconds, totalSeconds } })),
      ),
    ).toMatchObject({ barValue: percent, line: { percentFraction: percent / 100 } });
  });

  it("shows each whole percent of a length that is a fraction", () => {
    for (const total of [1_563_200 / 48_000, 193, 1001 / 30, 7200.1]) {
      for (let percent = 0; percent < 100; percent += 1) {
        const progress = { doneSeconds: (total * percent) / 100, totalSeconds: total };
        expect(presentRecognitionIndicator(state(running({ progress })))).toMatchObject(
          { barValue: percent },
        );
      }
    }
  });

  it("stops at 99 percent until the end", () => {
    expect(
      presentRecognitionIndicator(
        state(running({ progress: { doneSeconds: 10, totalSeconds: 10 } })),
      ),
    ).toMatchObject({ barValue: 99, line: { percentFraction: 0.99 } });
  });

  it("shows a recognition that ends after a cancel with no percent, and its gradient stops", () => {
    expect(
      presentRecognitionIndicator(
        state({ ...JOB, kind: "canceling", cause: "removal" }),
      ),
    ).toMatchObject({
      kind: "active",
      barValue: null,
      flowing: false,
      line: { key: "statusBar.recognition.canceling", percentFraction: null },
    });
  });

  it("shows each outcome with its own kind", () => {
    for (const outcome of [FINISHED, DISCARDED, FAILED]) {
      expect(presentRecognitionIndicator(state({ kind: "ended", outcome }))).toEqual({
        kind: outcome.kind,
        outcome,
        fileName: "a.mp4",
      });
    }
  });
});

describe("the texts of the indicator", () => {
  async function translator(language: "en" | "zh-CN"): Promise<TranslateText> {
    const i18n = await createI18nInstance({ initialPreference: language });
    return i18n.t.bind(i18n) as unknown as TranslateText;
  }
  const LINES: readonly RecognitionIndicatorLine[] = [
    { key: "statusBar.recognition.starting", percentFraction: null },
    { key: "statusBar.recognition.readingAudio", percentFraction: 0.3 },
    { key: "statusBar.recognition.checkingAudio", percentFraction: 0.4 },
    { key: "statusBar.recognition.running", percentFraction: 0.42 },
    { key: "statusBar.recognition.canceling", percentFraction: null },
  ];
  const percent = (fraction: number) => `${Math.round(fraction * 100)}%`;

  it("puts the percent in one slot, and the whole sentence in the label", async () => {
    for (const [language, labels] of [
      [
        "en",
        [
          "Starting speech recognition…",
          "Speech · reading audio 30%",
          "Speech · checking audio 40%",
          "Recognizing speech 42%",
          "Stopping speech recognition…",
        ],
      ],
      [
        "zh-CN",
        [
          "正在启动语音识别…",
          "识别语音 · 读取音频 30%",
          "识别语音 · 检查音频 40%",
          "正在识别语音 42%",
          "正在停止语音识别…",
        ],
      ],
    ] as const) {
      const translate = await translator(language);
      const lines = LINES.map((line) =>
        formatRecognitionLine(line, translate, percent),
      );
      expect(lines.map((line) => line.label)).toEqual(labels);
      for (const line of lines) {
        const text = line.parts
          .map((part) => (part.kind === "text" ? part.text : line.slotText.percent))
          .join("");
        expect(text).toBe(line.label);
      }
      expect(
        lines.map((line) => line.parts.filter((part) => part.kind === "slot").length),
      ).toEqual([0, 1, 1, 1, 0]);
    }
  });

  it("gives the label of each outcome, and the reason of an outcome with no result", async () => {
    const translate = await translator("en");
    expect(formatRecognitionOutcome(FINISHED, translate)).toEqual({
      label: "Speech recognized · 1234 subtitles",
      reason: null,
    });
    expect(
      formatRecognitionOutcome({ ...FINISHED, cueCount: 1 }, translate).label,
    ).toBe("Speech recognized · 1 subtitle");
    expect(formatRecognitionOutcome(DISCARDED, translate)).toEqual({
      label: "Speech recognition stopped",
      reason:
        "The timeline was replaced or cleared, so QuipClip stopped the recognition and kept no result.",
    });
    expect(formatRecognitionOutcome(FAILED, translate)).toEqual({
      label: "Speech recognition failed",
      reason: translate("speechRecognitionError.noAudio"),
    });
  });
});
