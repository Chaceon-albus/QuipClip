/**
 * Pure parsers of the replies and the channel messages of the recognition of speech (ADR 085).
 *
 * Each parser accepts exactly the shape that Rust sends (`speech/recognition/job.rs` and
 * `commands/speech_recognition.rs`), and refuses every other shape and every error name that it
 * does not know. A parser of one shape gives null for a refusal. The sorter of the channel
 * messages, `parseRecognitionMessage`, gives `{ kind: "invalid" }` for a message that no shape
 * accepts. `toRecognitionError` gives each error that it does not know as
 * `commandExecutionFailed`. No parser throws.
 */

import {
  RECOGNITION_END_ERROR_CODES,
  RECOGNITION_PREPARING_STEPS,
  RECOGNITION_START_ERROR_CODES,
  RecognitionError,
  type RecognitionCue,
  type RecognitionEnd,
  type RecognitionEndErrorCode,
  type RecognitionPreparing,
  type RecognitionProgress,
  type RecognitionStarted,
  type RecognitionStartErrorCode,
} from "./types";

const START_ERROR_CODES: ReadonlySet<string> = new Set(RECOGNITION_START_ERROR_CODES);
// Only the codes that a recognition can send. A canceled recognition ends with the status
// `canceled`, never with a code.
const END_ERROR_CODES: ReadonlySet<string> = new Set<string>(
  RECOGNITION_END_ERROR_CODES,
);

const PREPARING_KEYS = ["doneSeconds", "step", "totalSeconds", "type"];
const PROGRESS_KEYS = ["doneSeconds", "totalSeconds", "type"];
const END_KEYS = [
  "code",
  "cues",
  "detail",
  "lengthSeconds",
  "starts",
  "status",
  "type",
];
const CUE_KEYS = ["endMs", "startMs", "text"];

/** One channel message, sorted by its kind. */
export type RecognitionMessage =
  | { readonly kind: "preparing"; readonly preparing: RecognitionPreparing }
  | { readonly kind: "progress"; readonly progress: RecognitionProgress }
  | { readonly kind: "end"; readonly end: RecognitionEnd }
  | { readonly kind: "invalid" };

function isRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === "object" && value !== null && !Array.isArray(value);
}

/** True when `record` has exactly the keys `keys`, which are sorted. */
function hasKeys(record: Record<string, unknown>, keys: readonly string[]): boolean {
  const own = Object.keys(record).sort();
  return own.length === keys.length && own.every((key, index) => key === keys[index]);
}

function isCount(value: unknown): value is number {
  return typeof value === "number" && Number.isSafeInteger(value) && value >= 0;
}

/** A finite number of 0 or more. */
function isSeconds(value: unknown): value is number {
  return typeof value === "number" && Number.isFinite(value) && value >= 0;
}

/** A string, null, or undefined when the value is neither. */
function stringOrNull(value: unknown): string | null | undefined {
  if (value === null) {
    return null;
  }
  return typeof value === "string" ? value : undefined;
}

/**
 * A message of the preparation, or null when the message does not have its shape: a known step and two
 * finite numbers, with a total above 0 and the seconds done from 0 to the total.
 */
export function parseRecognitionPreparing(
  message: unknown,
): RecognitionPreparing | null {
  if (
    !isRecord(message) ||
    !hasKeys(message, PREPARING_KEYS) ||
    message.type !== "preparing" ||
    !isSeconds(message.doneSeconds) ||
    !isSeconds(message.totalSeconds) ||
    message.totalSeconds === 0 ||
    message.doneSeconds > message.totalSeconds
  ) {
    return null;
  }
  const step = RECOGNITION_PREPARING_STEPS.find((known) => known === message.step);
  if (step === undefined) {
    return null;
  }
  return {
    step,
    doneSeconds: message.doneSeconds,
    totalSeconds: message.totalSeconds,
  };
}

/**
 * A progress message, or null when the message does not have its shape: two finite numbers of
 * 0 or more, with the seconds done not more than the seconds of the audio.
 */
export function parseRecognitionProgress(message: unknown): RecognitionProgress | null {
  if (
    !isRecord(message) ||
    !hasKeys(message, PROGRESS_KEYS) ||
    message.type !== "progress" ||
    !isSeconds(message.doneSeconds) ||
    !isSeconds(message.totalSeconds) ||
    message.doneSeconds > message.totalSeconds
  ) {
    return null;
  }
  return { doneSeconds: message.doneSeconds, totalSeconds: message.totalSeconds };
}

/** A cue, or null when it does not have its shape: whole milliseconds, start before end, text. */
export function parseRecognitionCue(value: unknown): RecognitionCue | null {
  if (
    !isRecord(value) ||
    !hasKeys(value, CUE_KEYS) ||
    !isCount(value.startMs) ||
    !isCount(value.endMs) ||
    value.startMs >= value.endMs ||
    typeof value.text !== "string" ||
    value.text.length === 0
  ) {
    return null;
  }
  return { startMs: value.startMs, endMs: value.endMs, text: value.text };
}

/**
 * The starts of the pieces, or null when they are not one finite number of 0 or more for each of
 * the `pieces` pieces of the request, in the order of the pieces: each start is not before the
 * start before it.
 */
export function parseRecognitionStarts(
  value: unknown,
  pieces: number,
): readonly number[] | null {
  if (!Array.isArray(value) || value.length !== pieces) {
    return null;
  }
  const starts: number[] = [];
  for (const start of value as unknown[]) {
    if (!isSeconds(start) || (starts.length > 0 && start < starts[starts.length - 1])) {
      return null;
    }
    starts.push(start);
  }
  return starts;
}

/**
 * An end message of a recognition of `pieces` pieces, or null when the message does not have its
 * shape. Rust writes each key, with null where it has no value. A finished end carries its cues,
 * the starts of the pieces and the length, and no code and no diagnostic. A failed end carries a
 * known code and no result. A canceled end carries nothing.
 */
export function parseRecognitionEnd(
  message: unknown,
  pieces: number,
): RecognitionEnd | null {
  if (!isRecord(message) || !hasKeys(message, END_KEYS) || message.type !== "end") {
    return null;
  }
  const code = stringOrNull(message.code);
  const detail = stringOrNull(message.detail);
  if (code === undefined || detail === undefined) {
    return null;
  }
  const noResult =
    message.cues === null && message.starts === null && message.lengthSeconds === null;
  switch (message.status) {
    case "finished": {
      if (code !== null || detail !== null || !Array.isArray(message.cues)) {
        return null;
      }
      const cues: RecognitionCue[] = [];
      for (const raw of message.cues as unknown[]) {
        const cue = parseRecognitionCue(raw);
        if (cue === null) {
          return null;
        }
        cues.push(cue);
      }
      const starts = parseRecognitionStarts(message.starts, pieces);
      if (starts === null || !isSeconds(message.lengthSeconds)) {
        return null;
      }
      return { status: "finished", cues, starts, lengthSeconds: message.lengthSeconds };
    }
    case "canceled":
      return code === null && detail === null && noResult
        ? { status: "canceled" }
        : null;
    case "failed":
      return code !== null && END_ERROR_CODES.has(code) && noResult
        ? { status: "failed", code: code as RecognitionEndErrorCode, detail }
        : null;
    default:
      return null;
  }
}

/** Sorts one channel message of a recognition of `pieces` pieces. */
export function parseRecognitionMessage(
  message: unknown,
  pieces: number,
): RecognitionMessage {
  const preparing = parseRecognitionPreparing(message);
  if (preparing !== null) {
    return { kind: "preparing", preparing };
  }
  const progress = parseRecognitionProgress(message);
  if (progress !== null) {
    return { kind: "progress", progress };
  }
  const end = parseRecognitionEnd(message, pieces);
  if (end !== null) {
    return { kind: "end", end };
  }
  return { kind: "invalid" };
}

/** The reply of `start_speech_recognition`, or null when it does not have its shape. */
export function parseRecognitionStarted(reply: unknown): RecognitionStarted | null {
  if (
    !isRecord(reply) ||
    !hasKeys(reply, ["jobId"]) ||
    !isCount(reply.jobId) ||
    reply.jobId === 0
  ) {
    return null;
  }
  return { jobId: reply.jobId };
}

/**
 * The error that a command of the recognition rejected with, or null when it has no known name.
 * Rust leaves out `detail` when it has none.
 */
export function parseRecognitionStartError(
  error: unknown,
): { readonly code: RecognitionStartErrorCode; readonly detail: string | null } | null {
  if (
    !isRecord(error) ||
    typeof error.code !== "string" ||
    !START_ERROR_CODES.has(error.code)
  ) {
    return null;
  }
  const known = Object.keys(error).every((key) => key === "code" || key === "detail");
  if (!known) {
    return null;
  }
  if (!("detail" in error)) {
    return { code: error.code as RecognitionStartErrorCode, detail: null };
  }
  if (typeof error.detail !== "string") {
    return null;
  }
  return { code: error.code as RecognitionStartErrorCode, detail: error.detail };
}

/** The error of a command, as a RecognitionError. */
export function toRecognitionError(error: unknown): RecognitionError {
  if (error instanceof RecognitionError) {
    return error;
  }
  const parsed = parseRecognitionStartError(error);
  if (parsed !== null) {
    return new RecognitionError(parsed.code, parsed.detail);
  }
  return new RecognitionError("commandExecutionFailed", errorText(error));
}

/** The text of `error`, or a fixed text when its conversion to text throws. */
function errorText(error: unknown): string {
  try {
    return error instanceof Error ? error.message : String(error);
  } catch {
    return "the error cannot be converted to text";
  }
}
