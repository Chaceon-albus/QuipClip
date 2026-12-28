/**
 * The failures of `export_piece_starts` (ADR 091, "The times of the edited video").
 *
 * They are apart from the request in `types.ts`, because the subtitle window reads them in the answer
 * to an export (ADR 094), and its page must not reach the types of the editor that the request needs.
 * `types.ts` exports them too, for the main window.
 */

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
  "sourceKindChanged",
  "sourceFrameRateUnknown",
  "sourceAudioRateUnknown",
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
