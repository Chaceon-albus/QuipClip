/**
 * What the Recognize Speech dialog can do (ADR 085, "Recognize Speech…"): each reason that offers
 * no Recognize, the engine, the language list of each engine, the language that Recognize sends,
 * and the note of the download of the assets of a language.
 */

import { describe, expect, it } from "vitest";
import type { SpeechEngineState } from "@/features/speech/store";
import {
  APPLE_SPEECH_LOCALES,
  type AppleSpeechStatus,
  type SpeechEngineStatus,
  type SpeechLanguage,
} from "@/features/speech/types";
import {
  admitRecognition,
  RECOGNIZE_SPEECH_BLOCKS,
  speechLanguagesOf,
  type RecognizeSpeechFacts,
} from "./recognizeSpeechAdmission";

/** An available `appleSpeech` with the supported and the installed languages given. */
function apple(
  supported: readonly SpeechLanguage[],
  installed: readonly SpeechLanguage[] = supported,
): AppleSpeechStatus {
  return {
    available: true,
    locales: (["zh", "en", "ja"] as const).map((language) => ({
      language,
      locale: APPLE_SPEECH_LOCALES[language],
      supported: supported.includes(language),
      installed: supported.includes(language) && installed.includes(language),
    })),
  };
}

const APPLE_OFF: AppleSpeechStatus = {
  available: false,
  reason: "macosTooOld",
  locales: [],
};

function status(
  appleSpeech: AppleSpeechStatus,
  model: "available" | "missing" = "available",
): SpeechEngineStatus {
  return { appleSpeech, funAsrNano: { model } };
}

/** The facts of the engine store: a status and a phase. */
function engines(
  engineStatus: SpeechEngineStatus | null,
  phase: SpeechEngineState["phase"] = "ready",
): RecognizeSpeechFacts["engines"] {
  return { status: engineStatus, phase };
}

function facts(overrides: Partial<RecognizeSpeechFacts> = {}): RecognizeSpeechFacts {
  return {
    segmentCount: 2,
    preset: "ready",
    hasRequest: true,
    engines: engines(status(apple(["zh", "en", "ja"]))),
    engineChoice: "automatic",
    storedLanguage: null,
    interfaceLanguage: "en",
    ...overrides,
  };
}

describe("the reasons that offer no Recognize", () => {
  it("are tested in this order: segments, settings and preset, request, then the engines", () => {
    expect(RECOGNIZE_SPEECH_BLOCKS).toEqual([
      "noSegments",
      "loadingSettings",
      "settingsFailed",
      "noPreset",
      "noRequest",
      "checkingEngines",
      "engineStateFailed",
      "noEngine",
    ]);
    const none = facts({
      segmentCount: 0,
      preset: "none",
      hasRequest: false,
      engines: engines(null, "error"),
    });
    expect(admitRecognition(none)).toEqual({ kind: "blocked", reason: "noSegments" });
    expect(admitRecognition({ ...none, segmentCount: 1 })).toEqual({
      kind: "blocked",
      reason: "noPreset",
    });
    expect(admitRecognition({ ...none, segmentCount: 1, preset: "ready" })).toEqual({
      kind: "blocked",
      reason: "noRequest",
    });
    expect(
      admitRecognition({ ...none, segmentCount: 1, preset: "ready", hasRequest: true }),
    ).toEqual({ kind: "blocked", reason: "engineStateFailed" });
  });

  it("waits while the settings are read, and reports a read that failed, apart from no preset", () => {
    expect(admitRecognition(facts({ preset: "loading" }))).toEqual({
      kind: "blocked",
      reason: "loadingSettings",
    });
    expect(admitRecognition(facts({ preset: "failed" }))).toEqual({
      kind: "blocked",
      reason: "settingsFailed",
    });
    expect(admitRecognition(facts({ preset: "none" }))).toEqual({
      kind: "blocked",
      reason: "noPreset",
    });
    // The settings come before the request, which needs a preset.
    expect(admitRecognition(facts({ preset: "loading", hasRequest: false }))).toEqual({
      kind: "blocked",
      reason: "loadingSettings",
    });
  });

  it("waits for the first read of the engines", () => {
    for (const phase of ["idle", "loading"] as const) {
      expect(admitRecognition(facts({ engines: engines(null, phase) }))).toEqual({
        kind: "blocked",
        reason: "checkingEngines",
      });
    }
  });

  it("has no engine on a target with no speech recognition, and when no engine is available", () => {
    expect(admitRecognition(facts({ engines: engines(null, "unsupported") }))).toEqual({
      kind: "blocked",
      reason: "noEngine",
    });
    expect(
      admitRecognition(facts({ engines: engines(status(APPLE_OFF, "missing")) })),
    ).toEqual({ kind: "blocked", reason: "noEngine" });
    // A state that says the engine is available with no supported language. Rust does not
    // send it, and the dialog offers no Recognize for it.
    expect(
      admitRecognition(
        facts({
          engines: engines(status(apple([]), "missing")),
          engineChoice: "appleSpeech",
        }),
      ),
    ).toEqual({ kind: "blocked", reason: "noEngine" });
  });

  it("keeps the last state when a later read failed", () => {
    expect(
      admitRecognition(facts({ engines: engines(status(APPLE_OFF), "error") })),
    ).toMatchObject({ kind: "ready", engine: "funAsrNano" });
  });
});

describe("the engine and the language list", () => {
  it("uses the effective engine of the choice", () => {
    const both = engines(status(apple(["en"])));
    expect(
      admitRecognition(facts({ engines: both, engineChoice: "automatic" })),
    ).toMatchObject({ engine: "funAsrNano" });
    expect(
      admitRecognition(facts({ engines: both, engineChoice: "appleSpeech" })),
    ).toMatchObject({ engine: "appleSpeech" });
    // The chosen engine is not available, so the other one is used.
    expect(
      admitRecognition(
        facts({
          engines: engines(status(apple(["en"]), "missing")),
          engineChoice: "funAsrNano",
        }),
      ),
    ).toMatchObject({ engine: "appleSpeech" });
  });

  it("lists Chinese, English and Japanese for Fun-ASR-Nano, with no download", () => {
    expect(speechLanguagesOf("funAsrNano", status(APPLE_OFF))).toEqual([
      { language: "zh", needsDownload: false },
      { language: "en", needsDownload: false },
      { language: "ja", needsDownload: false },
    ]);
  });

  it("lists the supported locales of macOS Speech Recognition, and marks those that macOS downloads first", () => {
    expect(
      speechLanguagesOf("appleSpeech", status(apple(["zh", "ja"], ["ja"]))),
    ).toEqual([
      { language: "zh", needsDownload: true },
      { language: "ja", needsDownload: false },
    ]);
    expect(speechLanguagesOf("appleSpeech", status(APPLE_OFF))).toEqual([]);
  });
});

describe("the language that Recognize sends", () => {
  const appleOnly = (supported: readonly SpeechLanguage[]) =>
    engines(status(apple(supported), "missing"));

  it("is Chinese for a Chinese interface and English otherwise, with no stored language", () => {
    expect(admitRecognition(facts({ interfaceLanguage: "zh-CN" }))).toMatchObject({
      language: "zh",
    });
    expect(admitRecognition(facts({ interfaceLanguage: "en" }))).toMatchObject({
      language: "en",
    });
  });

  it("is the stored language when the engine supports it", () => {
    expect(
      admitRecognition(facts({ storedLanguage: "ja", interfaceLanguage: "zh-CN" })),
    ).toMatchObject({ language: "ja" });
  });

  it("is the first language of the list when the engine does not support the preferred one", () => {
    expect(
      admitRecognition(
        facts({ engines: appleOnly(["en", "ja"]), storedLanguage: "zh" }),
      ),
    ).toMatchObject({ engine: "appleSpeech", language: "en" });
    expect(
      admitRecognition(
        facts({
          engines: appleOnly(["ja"]),
          storedLanguage: null,
          interfaceLanguage: "zh-CN",
        }),
      ),
    ).toMatchObject({ language: "ja" });
  });

  it("follows a change of the engines: the same stored language can become the fallback and back", () => {
    const stored = facts({ storedLanguage: "zh" });
    expect(admitRecognition({ ...stored, engines: appleOnly(["en"]) })).toMatchObject({
      language: "en",
    });
    expect(
      admitRecognition({ ...stored, engines: appleOnly(["zh", "en"]) }),
    ).toMatchObject({
      language: "zh",
    });
  });
});

describe("the note of the download of the assets", () => {
  const notInstalled = facts({
    engines: engines(status(apple(["zh", "en"], ["en"]), "missing"), "ready"),
    storedLanguage: "zh",
  });

  it("shows for a language that the last reported state marks as not installed, and Recognize stays offered", () => {
    // The state can be old, for example while the read after the open is slow. The one note
    // says what macOS does if the assets are still missing, and a click on Recognize starts with
    // the note shown.
    expect(admitRecognition(notInstalled)).toEqual({
      kind: "ready",
      engine: "appleSpeech",
      languages: [
        { language: "zh", needsDownload: true },
        { language: "en", needsDownload: false },
      ],
      language: "zh",
      downloadNote: true,
    });
  });

  it("does not show for an installed language, or for Fun-ASR-Nano", () => {
    expect(admitRecognition({ ...notInstalled, storedLanguage: "en" })).toMatchObject({
      language: "en",
      downloadNote: false,
    });
    expect(admitRecognition(facts({ storedLanguage: "zh" }))).toMatchObject({
      engine: "funAsrNano",
      downloadNote: false,
    });
  });
});
