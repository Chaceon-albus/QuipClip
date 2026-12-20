/**
 * The typed IPC client of `start_recovery` (ADR 073), which the autosave of ADR 089 keeps: the
 * session of a page and its token. The clients of the autosave commands are in
 * `autosaveClient.ts`.
 *
 * `startRecovery` throws a `RecoveryCommandError`, because the command has no answer that holds
 * a failure.
 */

import { BACKEND_COMMANDS, invokeCommand, type InvokeFn } from "@/lib/ipc";
import type { RecoveryStartResult } from "./types";
import {
  normalizeRecoveryCommandError,
  validateRecoveryStartResult,
} from "./validation";

/** Options of the recovery client. */
export interface RecoveryClientOptions {
  /** Optional custom invoke function, for dependency injection in tests. */
  invoke?: InvokeFn;
}

/**
 * Invokes `start_recovery` with no argument. It reads no file.
 *
 * @returns The token of the recovery session of the page.
 * @throws RecoveryCommandError if the backend rejects or returns data of the wrong shape.
 */
export async function startRecovery(
  options: RecoveryClientOptions = {},
): Promise<RecoveryStartResult> {
  const invoke = options.invoke ?? invokeCommand;
  try {
    const rawResult = await invoke<unknown>(BACKEND_COMMANDS.START_RECOVERY);
    return validateRecoveryStartResult(rawResult);
  } catch (error) {
    throw normalizeRecoveryCommandError(error);
  }
}
