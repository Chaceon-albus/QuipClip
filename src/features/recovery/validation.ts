/**
 * Validation of the answer of `start_recovery`, and normalization of the rejection of a recovery
 * command (ADR 073). The autosave of ADR 089 keeps the session of a page and its token. The
 * answers of the autosave commands have their own validation in `autosaveValidation.ts`.
 *
 * An answer of the wrong shape throws a `TypeError`.
 */

import {
  BACKEND_RECOVERY_ERROR_CODES,
  RECOVERY_ERROR_CODES,
  RecoveryCommandError,
  type BackendRecoveryErrorCode,
  type RecoveryErrorCode,
  type RecoveryStartResult,
} from "./types";

/** Checks whether an unknown value is an error code of the Rust recovery commands. */
export function isBackendRecoveryErrorCode(
  value: unknown,
): value is BackendRecoveryErrorCode {
  return (
    typeof value === "string" &&
    (BACKEND_RECOVERY_ERROR_CODES as readonly string[]).includes(value)
  );
}

/** Checks whether an unknown value is an error code of a recovery command. */
export function isRecoveryErrorCode(value: unknown): value is RecoveryErrorCode {
  return (
    typeof value === "string" &&
    (RECOVERY_ERROR_CODES as readonly string[]).includes(value)
  );
}

/**
 * Normalizes a rejection of a recovery command, or a local error, into a
 * `RecoveryCommandError`. A rejection comes from the IPC layer, such as an argument that the
 * backend could not read. The code is then `unknown`. A local `Error`, such as the `TypeError` of
 * a malformed answer, has no detail, so no English sentence of the page reaches the interface.
 */
export function normalizeRecoveryCommandError(error: unknown): RecoveryCommandError {
  if (error instanceof RecoveryCommandError) {
    return error;
  }
  if (typeof error === "object" && error !== null && !(error instanceof Error)) {
    const candidate = error as Record<string, unknown>;
    return new RecoveryCommandError({
      code: isRecoveryErrorCode(candidate.code) ? candidate.code : "unknown",
      detail: typeof candidate.detail === "string" ? candidate.detail : undefined,
    });
  }
  if (typeof error === "string" && error.length > 0) {
    return new RecoveryCommandError({ code: "unknown", detail: error });
  }
  return new RecoveryCommandError({ code: "unknown" });
}

function fail(message: string): never {
  throw new TypeError(`Invalid recovery command result: ${message}`);
}

/** The record of a plain object, or null for another value. */
function asRecord(value: unknown): Record<string, unknown> | null {
  return typeof value === "object" && value !== null && !Array.isArray(value)
    ? (value as Record<string, unknown>)
    : null;
}

/** Validates an answer of `start_recovery`: the token as a decimal string. */
export function validateRecoveryStartResult(value: unknown): RecoveryStartResult {
  const r = asRecord(value);
  if (
    r === null ||
    Object.keys(r).length !== 1 ||
    typeof r.token !== "string" ||
    !/^[0-9]+$/.test(r.token)
  ) {
    fail("start answer must have exactly a decimal string token");
  }
  return { token: r.token };
}
