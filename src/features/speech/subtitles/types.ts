/**
 * The wire types of Save Subtitles (ADR 085, "Save Subtitles…").
 *
 * The page sends the cues of the result of a recognition and a suggested file name to
 * `save_subtitles`. Rust opens the save dialog of the system and writes the SubRip file at the
 * path that the user chose, with `.srt` added when the chosen name does not end with `.srt` in
 * any letter case. It answers with the path that it wrote. The page never sends a path. Rust
 * writes the command in `src-tauri/src/commands/subtitles.rs`.
 */

/**
 * The codes of a failed `save_subtitles`, as Rust sends them: the Rust `SubtitlesErrorCode`, in
 * its order. `types.test.ts` reads the Rust enum.
 */
export const BACKEND_SUBTITLE_SAVE_ERROR_CODES = [
  "unsupportedTarget",
  "invalidRequest",
  "canceled",
  "permissionDenied",
  "writeFailed",
  "commandExecutionFailed",
] as const;

export type BackendSubtitleSaveErrorCode =
  (typeof BACKEND_SUBTITLE_SAVE_ERROR_CODES)[number];

/**
 * The codes of a failure of Save Subtitles. Each one has a message in the catalogs. They are the
 * codes of Rust but `canceled`, which the page does not show as a failure (`client.ts`), and two
 * codes that the page itself gives: `invalidResponse` for an answer of Rust of the wrong shape,
 * and `unknown` for a rejection that names no code of the command, as a refusal of the Tauri
 * layer does. `types.test.ts` compares the two lists.
 */
export const SUBTITLE_SAVE_FAILURE_CODES = [
  "unsupportedTarget",
  "invalidRequest",
  "permissionDenied",
  "writeFailed",
  "commandExecutionFailed",
  "invalidResponse",
  "unknown",
] as const;

export type SubtitleSaveFailureCode = (typeof SUBTITLE_SAVE_FAILURE_CODES)[number];

/** A failure of Save Subtitles: its code, and the untranslated diagnostic (ADR 011), or null. */
export interface SubtitleSaveFailure {
  readonly code: SubtitleSaveFailureCode;
  readonly detail: string | null;
}

/** One cue of the request, as Rust decodes it. Rust refuses another key. */
export interface SubtitleCueWire {
  /** The start, in whole milliseconds, a safe integer of 0 or more. */
  readonly startMs: number;
  /** The end, in whole milliseconds. It is after the start. */
  readonly endMs: number;
  /** The text. A line feed starts a new line of the cue. */
  readonly text: string;
}

/** The request of `save_subtitles`, as Rust decodes it. Rust refuses another key. */
export interface SaveSubtitlesRequest {
  /** The cues, in the order of their starts. */
  readonly cues: readonly SubtitleCueWire[];
  /** The file name that the save dialog offers, or null for none. It is not a path. */
  readonly suggestedName: string | null;
}
