/**
 * The IPC client of the state of the speech engines (ADR 085, "The commands").
 */

import { BACKEND_COMMANDS, invokeCommand, type InvokeFn } from "@/lib/ipc";
import { SpeechStatusError, type SpeechEngineStatus } from "./types";
import { normalizeSpeechStatusError, validateSpeechEngineStatus } from "./validation";

/** Options of the client. A test passes a fake `invoke`. */
export interface SpeechClientOptions {
  /** Calls the command. Defaults to the Tauri invoke. */
  readonly invoke?: InvokeFn;
}

/**
 * Invokes `speech_engine_status` and returns the validated state of each engine.
 *
 * With `refresh`, Rust starts a new probe of the Apple worker when no probe runs, and the answer
 * can take up to some seconds. Without it, Rust gives the last result of the probe, and only the
 * first request of the process starts one. A request while a probe runs gets the result of that
 * probe in both cases. On Windows, Rust starts no probe (ADR 092).
 *
 * @throws SpeechStatusError when the backend rejects (`unsupportedTarget` on a target that is not
 *   macOS and not Windows) or returns a malformed answer.
 */
export async function speechEngineStatus(
  refresh: boolean,
  options: SpeechClientOptions = {},
): Promise<SpeechEngineStatus> {
  const invoke = options.invoke ?? invokeCommand;
  let raw: unknown;
  try {
    raw = await invoke<unknown>(BACKEND_COMMANDS.SPEECH_ENGINE_STATUS, { refresh });
  } catch (error) {
    throw normalizeSpeechStatusError(error);
  }
  const status = validateSpeechEngineStatus(raw);
  if (status === null) {
    throw new SpeechStatusError("unknown", "malformed speech engine status");
  }
  return status;
}
