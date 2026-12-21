/**
 * The wire types of the model of the engine `funAsrNano` (ADR 085, "The model download").
 *
 * The Speech tab of the Settings window reads the offer of the download, starts the install, reads
 * its progress and its end from a channel, cancels it, and removes the model. The download, the
 * checks, the moves into the model directory and the removal run in Rust
 * (`src-tauri/src/commands/speech_model.rs`).
 */

/** The licence of the model, with the fields of the manifest. */
export interface SpeechModelLicense {
  readonly name: string;
  /**
   * The URL of the text of the licence. The consent dialog shows it as text that the user can
   * select and copy, because the application registers no opener (ADR 029).
   */
  readonly url: string;
}

/** What `speech_model_offer` gives for the consent dialog. */
export interface SpeechModelOffer {
  /** The name of the model that the user sees, such as `Fun-ASR-Nano-2512 Q8_0`. */
  readonly name: string;
  readonly authors: string;
  readonly license: SpeechModelLicense;
  /** The sizes of the two files in all, in bytes. */
  readonly downloadSize: number;
  /** The host of each URL of the files, each host once, in the order that the download tries. */
  readonly hosts: readonly string[];
  /** The model directory, `<local_data>/models/<id>`. */
  readonly directory: string;
}

/** What `start_speech_model_install` returns when it accepted the request. */
export interface SpeechModelInstallStarted {
  readonly jobId: number;
}

/**
 * The stable error names of the install and of the offer: the `ModelInstallErrorCode` of Rust,
 * in the same order. `types.test.ts` reads the Rust enum.
 */
export const SPEECH_MODEL_INSTALL_ERROR_CODES = [
  "unsupportedTarget",
  "busy",
  "alreadyInstalled",
  "appDataUnavailable",
  "workDirectoryUnavailable",
  "networkFailed",
  "httpStatus",
  "sizeMismatch",
  "hashMismatch",
  "writeFailed",
  "canceled",
  "commandExecutionFailed",
] as const;

export type SpeechModelInstallRustErrorCode =
  (typeof SPEECH_MODEL_INSTALL_ERROR_CODES)[number];

/**
 * Every error name that the page can show for the install and for the offer: the names of Rust,
 * and `invalidResponse` for a reply or a message of the wrong shape.
 */
export type SpeechModelInstallErrorCode =
  SpeechModelInstallRustErrorCode | "invalidResponse";

/** A refused command of the install or of the offer, or an install that failed. */
export class SpeechModelInstallError extends Error {
  readonly code: SpeechModelInstallErrorCode;
  /** Untranslated diagnostic text, such as the OS error of a failed write (ADR 011). */
  readonly detail: string | null;

  constructor(code: SpeechModelInstallErrorCode, detail: string | null = null) {
    super(detail === null ? code : `${code}: ${detail}`);
    this.name = "SpeechModelInstallError";
    this.code = code;
    this.detail = detail;
    Object.setPrototypeOf(this, new.target.prototype);
  }
}

/**
 * The stable error names of the removal: the `ModelRemoveErrorCode` of Rust, in the same order.
 * `types.test.ts` reads the Rust enum.
 */
export const SPEECH_MODEL_REMOVE_ERROR_CODES = [
  "unsupportedTarget",
  "busy",
  "appDataUnavailable",
  "removeFailed",
  "commandExecutionFailed",
] as const;

export type SpeechModelRemoveRustErrorCode =
  (typeof SPEECH_MODEL_REMOVE_ERROR_CODES)[number];

/**
 * Every error name that the page can show for the removal: the names of Rust, and
 * `invalidResponse` for a reply of the wrong shape.
 */
export type SpeechModelRemoveErrorCode =
  SpeechModelRemoveRustErrorCode | "invalidResponse";

/** A removal that failed. */
export class SpeechModelRemoveError extends Error {
  readonly code: SpeechModelRemoveErrorCode;
  /** Untranslated diagnostic text, such as the OS error of a failed delete (ADR 011). */
  readonly detail: string | null;

  constructor(code: SpeechModelRemoveErrorCode, detail: string | null = null) {
    super(detail === null ? code : `${code}: ${detail}`);
    this.name = "SpeechModelRemoveError";
    this.code = code;
    this.detail = detail;
    Object.setPrototypeOf(this, new.target.prototype);
  }
}

/**
 * The steps of an install, in their order: the download of the two files, and their move into the
 * model directory. The `PhaseName` of Rust.
 */
export const SPEECH_MODEL_INSTALL_PHASES = ["download", "install"] as const;

export type SpeechModelInstallPhase = (typeof SPEECH_MODEL_INSTALL_PHASES)[number];

/**
 * A progress message. Rust sends a message of the download at most once in 250 ms, except a
 * message whose count is the full size, which goes at once.
 */
export interface SpeechModelInstallProgress {
  readonly phase: SpeechModelInstallPhase;
  /** The bytes of both files so far. Null outside the download. */
  readonly received: number | null;
  /** The sizes of both files in all. Null outside the download. */
  readonly total: number | null;
}

/** How an install ended. */
export type SpeechModelInstallEnd =
  | { readonly outcome: "installed" }
  | { readonly outcome: "canceled" }
  | {
      readonly outcome: "failed";
      readonly code: SpeechModelInstallErrorCode;
      readonly detail: string | null;
    };
