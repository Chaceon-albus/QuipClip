/**
 * Whether the Recognize Speech dialog can start a recognition now, and with which engine and
 * language (ADR 085, "Recognize Speech…").
 *
 * The dialog says why it offers no Recognize in this order: the export has no segment, the
 * settings, the request cannot be built, and then the engines. With no settings document, the
 * dialog waits while the settings are read, and reports a read that failed. With a document that
 * gives no preset that the setup step of the export can use, it reports no preset. With no state
 * of the engines known, the dialog waits while the first read runs, reports a read that failed,
 * and reports no engine on a target with no speech recognition. With a state known, it reports no
 * engine when the state gives no engine with a language. A read that failed after an earlier
 * state keeps that state.
 *
 * Otherwise the engine is the engine that a recognition uses (`effectiveSpeechEngine`), and the
 * list holds the languages of that engine: Chinese, English and Japanese for `funAsrNano`, and the
 * supported locales of the state for `appleSpeech`, each with a mark when the last reported state
 * marks its speech assets as not installed. The language is the preferred language
 * (`preferredSpeechLanguage`) when the list holds it, and the first language of the list
 * otherwise.
 *
 * The dialog shows one note of the download for the language whenever the last reported state of
 * the engines marks its assets as not installed (`downloadNote`). That state can be old: a job of
 * `appleSpeech` can install the assets, and a read of the engines with refresh, which follows each
 * open of the dialog and each end of such a job, can still run. So the note says what macOS does
 * if the assets are still missing, with or without a read that runs. Rust starts a recognition
 * with the last state that it knows, so Recognize stays enabled during the read, and the note
 * shows before a click.
 *
 * The dialog reads the admission for its view, and again when the user clicks Recognize, from the
 * stores at that moment. The module has no React, DOM or store dependency.
 */

import { effectiveSpeechEngine } from "@/features/speech/effectiveEngine";
import { preferredSpeechLanguage } from "@/features/speech/preferredLanguage";
import type { SpeechEngineState } from "@/features/speech/store";
import {
  SPEECH_LANGUAGES,
  type SpeechEngine,
  type SpeechEngineChoice,
  type SpeechEngineStatus,
  type SpeechLanguage,
} from "@/features/speech/types";
import type { SupportedLanguage } from "@/i18n/types";

/** Why the dialog offers no Recognize, in the order in which the dialog tests them. */
export const RECOGNIZE_SPEECH_BLOCKS = [
  "noSegments",
  "loadingSettings",
  "settingsFailed",
  "noPreset",
  "noRequest",
  "checkingEngines",
  "engineStateFailed",
  "noEngine",
] as const;

export type RecognizeSpeechBlock = (typeof RECOGNIZE_SPEECH_BLOCKS)[number];

/**
 * The preset of a recognition: `ready` when the settings give one, `none` when the settings
 * document gives none, and with no document known, `failed` when the settings store reports an
 * error (a read that failed) and `loading` otherwise.
 */
export type RecognitionPresetState = "ready" | "none" | "loading" | "failed";

/** One language of the list of the dialog. */
export interface SpeechLanguageOption {
  readonly language: SpeechLanguage;
  /**
   * True when the last reported state of the engines marks the speech assets of the language as
   * not installed. If they are still missing, macOS downloads them before a recognition.
   */
  readonly needsDownload: boolean;
}

/** What the dialog can do now. */
export type RecognizeSpeechAdmission =
  | { readonly kind: "blocked"; readonly reason: RecognizeSpeechBlock }
  | {
      readonly kind: "ready";
      readonly engine: SpeechEngine;
      /** The languages of the engine, in the order of `SPEECH_LANGUAGES`. Never empty. */
      readonly languages: readonly SpeechLanguageOption[];
      /** The language that a click on Recognize sends. One of `languages`. */
      readonly language: SpeechLanguage;
      /**
       * True when the dialog shows the note of the download: the last reported state of the
       * engines marks the speech assets of `language` as not installed (`needsDownload`).
       */
      readonly downloadNote: boolean;
    };

/** The facts that the admission reads. */
export interface RecognizeSpeechFacts {
  /** The number of the segments of the export. */
  readonly segmentCount: number;
  /** The state of the preset that the setup step of the export would use. */
  readonly preset: RecognitionPresetState;
  /** True when the request of the recognition can be built (`recognitionScope`). */
  readonly hasRequest: boolean;
  /** The state of the engines of this window. */
  readonly engines: Pick<SpeechEngineState, "status" | "phase">;
  /** The engine preference. */
  readonly engineChoice: SpeechEngineChoice;
  /** The stored language, or null (`speechLanguagePreferenceStore`). */
  readonly storedLanguage: SpeechLanguage | null;
  /** The language of the interface. */
  readonly interfaceLanguage: SupportedLanguage;
}

/**
 * The languages of `engine` with `status`: the three languages for `funAsrNano`, and the
 * supported locales of `appleSpeech`, in the order of `SPEECH_LANGUAGES`. Empty for an
 * `appleSpeech` that is not available.
 */
export function speechLanguagesOf(
  engine: SpeechEngine,
  status: SpeechEngineStatus,
): SpeechLanguageOption[] {
  if (engine === "funAsrNano") {
    return SPEECH_LANGUAGES.map((language) => ({ language, needsDownload: false }));
  }
  const apple = status.appleSpeech;
  if (!apple.available) {
    return [];
  }
  return SPEECH_LANGUAGES.flatMap((language) => {
    const locale = apple.locales.find((entry) => entry.language === language);
    return locale === undefined || !locale.supported
      ? []
      : [{ language, needsDownload: !locale.installed }];
  });
}

/** What the dialog can do with `facts`. See the module comment. */
export function admitRecognition(
  facts: RecognizeSpeechFacts,
): RecognizeSpeechAdmission {
  if (facts.segmentCount === 0) {
    return { kind: "blocked", reason: "noSegments" };
  }
  switch (facts.preset) {
    case "loading":
      return { kind: "blocked", reason: "loadingSettings" };
    case "failed":
      return { kind: "blocked", reason: "settingsFailed" };
    case "none":
      return { kind: "blocked", reason: "noPreset" };
    case "ready":
      break;
  }
  if (!facts.hasRequest) {
    return { kind: "blocked", reason: "noRequest" };
  }
  const { status, phase } = facts.engines;
  if (status === null) {
    switch (phase) {
      case "error":
        return { kind: "blocked", reason: "engineStateFailed" };
      case "unsupported":
        return { kind: "blocked", reason: "noEngine" };
      default:
        return { kind: "blocked", reason: "checkingEngines" };
    }
  }
  const engine = effectiveSpeechEngine(facts.engineChoice, status);
  const languages = engine === null ? [] : speechLanguagesOf(engine, status);
  if (engine === null || languages.length === 0) {
    return { kind: "blocked", reason: "noEngine" };
  }
  const preferred = preferredSpeechLanguage(
    facts.storedLanguage,
    facts.interfaceLanguage,
  );
  const selected =
    languages.find((option) => option.language === preferred) ?? languages[0];
  return {
    kind: "ready",
    engine,
    languages,
    language: selected.language,
    downloadNote: selected.needsDownload,
  };
}
