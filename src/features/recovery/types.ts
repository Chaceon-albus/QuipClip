/**
 * Wire types of the recovery commands (ADR 073) that the autosave of ADR 089 keeps: the session
 * of `start_recovery`, and the statuses, the file states and the error codes that the autosave
 * commands share (`autosaveTypes.ts`). The Rust side is `src-tauri/src/recovery/mod.rs`.
 */

import type { ProjectCommandError } from "@/features/project/types";

/**
 * What an entry holds after a command that changes it (`CurrentFile` in Rust). The commands of
 * ADR 073 answered it for `current.json`.
 *
 * - `written`: the state that this command wrote.
 * - `nothing`: no file.
 * - `notKnown`: a step failed and the backend cannot say, or the process is not the owner.
 */
export const RECOVERY_FILE_STATES = ["written", "nothing", "notKnown"] as const;

export type RecoveryFileState = (typeof RECOVERY_FILE_STATES)[number];

/**
 * How a recovery command ended (`RecoveryStatus` in Rust).
 *
 * - `done`: the command did its work.
 * - `notOwner`: the process is not the owner, or the data directory is not known. The command
 *   changed nothing.
 * - `staleSession`: the token is not the token of the session, or the recovery ended at a
 *   confirmed quit. The command changed nothing.
 * - `refused`: the backend refused the document, by a rule of a project file or by the size
 *   limit. Only a command that writes a document, such as `write_autosave`, answers it.
 * - `failed`: a step failed. `error` says which.
 */
export const RECOVERY_STATUSES = [
  "done",
  "notOwner",
  "staleSession",
  "refused",
  "failed",
] as const;

export type RecoveryStatus = (typeof RECOVERY_STATUSES)[number];

/** The statuses of a command that takes no document. */
export type RecoveryStatusWithoutDocument = Exclude<RecoveryStatus, "refused">;

/** Error codes of the Rust recovery commands (`RecoveryErrorCode` in Rust). */
export const BACKEND_RECOVERY_ERROR_CODES = [
  "invalidOfferId",
  "offerNotFound",
  "renameFailed",
  "readFailed",
  "writeFailed",
  "removeFailed",
  "invalidRecoveryFile",
  "unsupportedRecoveryVersion",
  "documentRefused",
  "commandExecutionFailed",
  // `finish_restore` came with no `state` argument. Only an explicit null means "nothing".
  "missingRestoreState",
] as const;

export type BackendRecoveryErrorCode = (typeof BACKEND_RECOVERY_ERROR_CODES)[number];

/**
 * Every error code of a recovery command, with the fallback `unknown` for a rejection of the
 * command and for an answer of the wrong shape.
 */
export const RECOVERY_ERROR_CODES = [
  ...BACKEND_RECOVERY_ERROR_CODES,
  "unknown",
] as const;

export type RecoveryErrorCode = (typeof RECOVERY_ERROR_CODES)[number];

/** A failure of a recovery command, with a stable code and the untranslated facts. */
export class RecoveryCommandError extends Error {
  /** Stable semantic error code for localization and error classification. */
  readonly code: RecoveryErrorCode;
  /** Optional raw diagnostic text from the operating system. */
  readonly detail?: string;
  /**
   * The error of the document, with the codes of the project commands: for `documentRefused`,
   * and for an `invalidRecoveryFile` whose document is the cause.
   */
  readonly project?: ProjectCommandError;

  constructor(options: {
    code: RecoveryErrorCode;
    detail?: string;
    project?: ProjectCommandError;
  }) {
    super(options.detail ? `${options.code}: ${options.detail}` : options.code);
    this.name = "RecoveryCommandError";
    this.code = options.code;
    if (options.detail !== undefined) {
      this.detail = options.detail;
    }
    if (options.project !== undefined) {
      this.project = options.project;
    }
    Object.setPrototypeOf(this, new.target.prototype);
  }
}

/** The answer of `start_recovery`. */
export type RecoveryStartResult = {
  /** The token of the recovery session of the page, as a decimal string. */
  token: string;
};
