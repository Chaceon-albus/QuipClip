/**
 * The wire types of `export_piece_starts` (ADR 091, "The times of the edited video").
 *
 * The page sends the sources, the pieces and the preset of an export. Rust plans that export as a
 * recognition does, encodes nothing, and answers with the start of each piece in the audio of the
 * export, by the rule of ADR 085 "The start of each piece". Save Subtitles moves the cues of a
 * video to the times of the edited video with these starts. Rust writes the command in
 * `src-tauri/src/commands/export_piece_starts.rs`. `failure.ts` has the codes of a failure.
 */

import type { RecognitionScope } from "../recognition/types";

export * from "./failure";

/**
 * The request of `export_piece_starts`, as Rust decodes it: the fields of the scope of a
 * recognition of the whole export that decide its plan. The sources decide the streams
 * (`recognitionStreamsOf`), so the request does not name them. Rust refuses another key.
 */
export type PieceStartsRequest = Pick<
  RecognitionScope,
  "sources" | "pieces" | "segmentCount" | "preset"
>;
