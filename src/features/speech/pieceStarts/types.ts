/**
 * The wire types of `export_piece_starts` (ADR 091, "The times of the edited video").
 *
 * The page sends the sources, the pieces and the preset of an export. Rust plans that export as a
 * recognition does, encodes nothing, and answers with the start of each piece in the audio of the
 * export, by the rule of ADR 085 "The start of each piece". Save Subtitles moves the cues of a
 * video to the times of the edited video with these starts. Rust writes the command in
 * `src-tauri/src/commands/export_piece_starts.rs`.
 */

import type { RecognitionScope } from "../recognition/types";

/**
 * The codes of a failed `export_piece_starts`, as Rust sends them: the Rust
 * `PieceStartsErrorCode`, in its order. `types.test.ts` reads the Rust enum.
 */
export const BACKEND_PIECE_STARTS_ERROR_CODES = [
  "unsupportedTarget",
  "invalidRequest",
  "noAudio",
  "appDataUnavailable",
  "ffmpegPairMissing",
  "ffprobeSpawnFailed",
  "ffprobeProcessFailed",
  "ffprobeParseFailed",
  "ffprobeTimedOut",
  "preparationTimedOut",
  "noSegments",
  "tooManySegments",
  "invalidSources",
  "invalidSegmentCount",
  "invalidSegment",
  "sourcePathInvalid",
  "sourceNotFound",
  "sourceNotFile",
  "sourceRevisionMismatch",
  "audioStreamChanged",
  "sourceFrameRateUnknown",
  "sourceAudioRateUnknown",
  "audioGapTooLong",
  "commandExecutionFailed",
  "piecesOutOfOrder",
  "tooManySources",
] as const;

/**
 * The codes of a failure of the read of the starts: the codes of Rust, and two codes that the page
 * itself gives. `invalidResponse` is for an answer of Rust of the wrong shape. `unknown` is for a
 * rejection that names no code of the command, as a refusal of the Tauri layer does.
 */
export const PIECE_STARTS_FAILURE_CODES = [
  ...BACKEND_PIECE_STARTS_ERROR_CODES,
  "invalidResponse",
  "unknown",
] as const;

export type PieceStartsFailureCode = (typeof PIECE_STARTS_FAILURE_CODES)[number];

/** A failed read: its code, and the untranslated diagnostic (ADR 011), or null. */
export interface PieceStartsFailure {
  readonly code: PieceStartsFailureCode;
  readonly detail: string | null;
}

/**
 * The request of `export_piece_starts`, as Rust decodes it: the fields of the scope of a
 * recognition of the whole export that decide its plan. The streams are always `videoAndAudio`, so
 * the request does not name them. Rust refuses another key.
 */
export type PieceStartsRequest = Pick<
  RecognitionScope,
  "sources" | "pieces" | "segmentCount" | "preset"
>;
