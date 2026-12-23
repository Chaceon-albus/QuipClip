import { describe, expect, it } from "vitest";
import {
  effectiveSpeechEngine,
  isSpeechEngineAvailable,
  preferredSpeechEngine,
} from "./effectiveEngine";
import {
  SPEECH_ENGINE_CHOICES,
  SPEECH_MODEL_STATES,
  type SpeechEngine,
  type SpeechEngineChoice,
  type SpeechEngineStatus,
  type SpeechModelState,
} from "./types";

function status(apple: boolean, model: SpeechModelState): SpeechEngineStatus {
  const locales = [
    { language: "zh", locale: "zh-CN", supported: true, installed: true },
    { language: "en", locale: "en-US", supported: true, installed: false },
    { language: "ja", locale: "ja-JP", supported: false, installed: false },
  ] as const;
  return {
    appleSpeech: apple
      ? { available: true, locales }
      : { available: false, reason: "macosTooOld", locales: [] },
    funAsrNano: { model },
  };
}

describe("isSpeechEngineAvailable", () => {
  it("reads appleSpeech from its flag and funAsrNano from its model", () => {
    expect(isSpeechEngineAvailable(status(true, "missing"), "appleSpeech")).toBe(true);
    expect(isSpeechEngineAvailable(status(false, "available"), "appleSpeech")).toBe(
      false,
    );
    for (const model of SPEECH_MODEL_STATES) {
      expect(isSpeechEngineAvailable(status(false, model), "funAsrNano")).toBe(
        model === "available",
      );
    }
  });
});

describe("effectiveSpeechEngine (ADR 085)", () => {
  it("means funAsrNano by automatic", () => {
    expect(preferredSpeechEngine("automatic")).toBe("funAsrNano");
    expect(preferredSpeechEngine("funAsrNano")).toBe("funAsrNano");
    expect(preferredSpeechEngine("appleSpeech")).toBe("appleSpeech");
  });

  it("uses the chosen engine, else the other one, else none, for each combination", () => {
    // [choice, appleSpeech available, funAsrNano available, engine]
    const cases: [SpeechEngineChoice, boolean, boolean, SpeechEngine | null][] = [
      ["automatic", true, true, "funAsrNano"],
      ["automatic", true, false, "appleSpeech"],
      ["automatic", false, true, "funAsrNano"],
      ["automatic", false, false, null],
      ["funAsrNano", true, true, "funAsrNano"],
      ["funAsrNano", true, false, "appleSpeech"],
      ["funAsrNano", false, true, "funAsrNano"],
      ["funAsrNano", false, false, null],
      ["appleSpeech", true, true, "appleSpeech"],
      ["appleSpeech", true, false, "appleSpeech"],
      ["appleSpeech", false, true, "funAsrNano"],
      ["appleSpeech", false, false, null],
    ];
    expect(new Set(cases.map(([choice]) => choice))).toEqual(
      new Set(SPEECH_ENGINE_CHOICES),
    );
    for (const [choice, apple, fun, expected] of cases) {
      expect(
        effectiveSpeechEngine(choice, status(apple, fun ? "available" : "missing")),
        `${choice} ${apple} ${fun}`,
      ).toBe(expected);
    }
  });

  it("does not use a model that is incomplete", () => {
    expect(effectiveSpeechEngine("funAsrNano", status(false, "incomplete"))).toBeNull();
    expect(effectiveSpeechEngine("automatic", status(true, "incomplete"))).toBe(
      "appleSpeech",
    );
  });

  it("uses Fun-ASR-Nano on Windows for each stored choice, and no engine without its model (ADR 092)", () => {
    const windows = (model: SpeechModelState): SpeechEngineStatus => ({
      appleSpeech: { available: false, reason: "unsupportedTarget", locales: [] },
      funAsrNano: { model },
    });
    for (const choice of SPEECH_ENGINE_CHOICES) {
      for (const model of SPEECH_MODEL_STATES) {
        expect(
          effectiveSpeechEngine(choice, windows(model)),
          `${choice} ${model}`,
        ).toBe(model === "available" ? "funAsrNano" : null);
      }
    }
  });

  it("gives no engine while the state is not known", () => {
    for (const choice of SPEECH_ENGINE_CHOICES) {
      expect(effectiveSpeechEngine(choice, null)).toBeNull();
    }
  });
});
