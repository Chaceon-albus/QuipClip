/**
 * The wire types of the state of the speech engines (ADR 085, "The engines"), as the command
 * `speech_engine_status` gives them (`src-tauri/src/speech/status.rs`).
 */

/** The two engines of a recognition. */
export const SPEECH_ENGINES = ["appleSpeech", "funAsrNano"] as const;

export type SpeechEngine = (typeof SPEECH_ENGINES)[number];

/**
 * The values of the engine preference. `automatic` is the default, and it means `funAsrNano`.
 * `SPEECH_ENGINE_VALUES` in `src-tauri/src/commands/preferences.rs` lists the same values.
 */
export const SPEECH_ENGINE_CHOICES = [
  "automatic",
  "appleSpeech",
  "funAsrNano",
] as const;

export type SpeechEngineChoice = (typeof SPEECH_ENGINE_CHOICES)[number];

/** The languages of a recognition, by the code of their ISO 639-1 name, in this order. */
export const SPEECH_LANGUAGES = ["zh", "en", "ja"] as const;

export type SpeechLanguage = (typeof SPEECH_LANGUAGES)[number];

/** The locale of each language that the Apple worker takes (ADR 085). */
export const APPLE_SPEECH_LOCALES: Readonly<Record<SpeechLanguage, string>> = {
  zh: "zh-CN",
  en: "en-US",
  ja: "ja-JP",
};

/**
 * Why `appleSpeech` is not available. `unsupportedTarget` is first: the target is Windows, which
 * does not have the engine (ADR 092). The others are in the order of the conditions of ADR 085:
 * the version of macOS could not be read, it is lower than 26.0, the probe of the Apple worker
 * failed, `SpeechTranscriber.isAvailable` is false, or no locale of the three is supported.
 */
export const APPLE_SPEECH_REASONS = [
  "unsupportedTarget",
  "macosVersionUnknown",
  "macosTooOld",
  "probeFailed",
  "speechUnavailable",
  "noSupportedLocale",
] as const;

export type AppleSpeechReason = (typeof APPLE_SPEECH_REASONS)[number];

/** The most UTF-8 bytes of the `detail` of `probeFailed`, `MAX_DETAIL` in `status.rs`. */
export const MAX_APPLE_SPEECH_DETAIL = 1024;

/**
 * The state of the Fun-ASR-Nano model on the disk: nothing at the place of the model directory;
 * no available model, and QuipClip cannot confirm that the place is empty (Remove Model can delete
 * what is there); or an available model.
 */
export const SPEECH_MODEL_STATES = ["missing", "incomplete", "available"] as const;

export type SpeechModelState = (typeof SPEECH_MODEL_STATES)[number];

/** The state of one language of `appleSpeech`. */
export interface AppleSpeechLocale {
  readonly language: SpeechLanguage;
  /** The locale of the language, `APPLE_SPEECH_LOCALES[language]`. */
  readonly locale: string;
  readonly supported: boolean;
  /**
   * False for a supported locale that is not installed: macOS downloads its assets before a
   * recognition. Always false for a locale that is not supported.
   */
  readonly installed: boolean;
}

/** The state of `appleSpeech`. */
export type AppleSpeechStatus =
  | {
      readonly available: true;
      /** The three languages in the order of `SPEECH_LANGUAGES`; at least one is supported. */
      readonly locales: readonly AppleSpeechLocale[];
    }
  | {
      readonly available: false;
      readonly reason: AppleSpeechReason;
      /**
       * The cause of `probeFailed` in English, for a diagnostic (ADR 011), such as the error
       * of the system when the worker did not start. At most `MAX_APPLE_SPEECH_DETAIL` UTF-8
       * bytes. Absent with each other reason.
       */
      readonly detail?: string;
      /**
       * The three languages when the probe gave a line (`speechUnavailable`,
       * `noSupportedLocale`), else empty.
       */
      readonly locales: readonly AppleSpeechLocale[];
    };

/** The state of `funAsrNano`. The engine is available when the model is `available`. */
export interface FunAsrNanoStatus {
  readonly model: SpeechModelState;
}

/** The answer of `speech_engine_status`. */
export interface SpeechEngineStatus {
  readonly appleSpeech: AppleSpeechStatus;
  readonly funAsrNano: FunAsrNanoStatus;
}

/** Stable error codes of `speech_engine_status`, mirroring `SpeechStatusErrorCode` in Rust. */
export const BACKEND_SPEECH_STATUS_ERROR_CODES = [
  "unsupportedTarget",
  "commandExecutionFailed",
] as const;

/** Every code the frontend handles: the backend codes and the fallback `unknown`. */
export const SPEECH_STATUS_ERROR_CODES = [
  ...BACKEND_SPEECH_STATUS_ERROR_CODES,
  "unknown",
] as const;

export type SpeechStatusErrorCode = (typeof SPEECH_STATUS_ERROR_CODES)[number];

/** A rejection of `speech_engine_status`, with its stable code (ADR 011). */
export class SpeechStatusError extends Error {
  readonly code: SpeechStatusErrorCode;
  /** A technical diagnostic, for the log only. */
  declare readonly detail?: string;

  constructor(code: SpeechStatusErrorCode, detail?: string) {
    super(detail ? `${code}: ${detail}` : code);
    this.name = "SpeechStatusError";
    this.code = code;
    if (detail !== undefined) {
      this.detail = detail;
    }
    Object.setPrototypeOf(this, new.target.prototype);
  }
}
