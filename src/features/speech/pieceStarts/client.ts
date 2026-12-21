/**
 * The page side of `export_piece_starts` (ADR 091, "The times of the edited video").
 *
 * The client never throws. It answers with the starts of the pieces, or with the failure in the
 * codes of `types.ts`.
 */

import { BACKEND_COMMANDS, invokeCommand, type InvokeFn } from "@/lib/ipc";
import { parseRecognitionStarts } from "../recognition/protocol";
import {
  BACKEND_PIECE_STARTS_ERROR_CODES,
  type PieceStartsFailure,
  type PieceStartsFailureCode,
  type PieceStartsRequest,
} from "./types";

/** The answer of one command. */
export type PieceStartsResult =
  /**
   * The start of each piece of the request in the audio of the export, in seconds, in the order of
   * the pieces of the request.
   */
  | { readonly kind: "starts"; readonly starts: readonly number[] }
  | { readonly kind: "failed"; readonly failure: PieceStartsFailure };

const BACKEND_CODES: ReadonlySet<string> = new Set(BACKEND_PIECE_STARTS_ERROR_CODES);

function isRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === "object" && value !== null;
}

function isBackendCode(value: unknown): value is PieceStartsFailureCode {
  return typeof value === "string" && BACKEND_CODES.has(value);
}

/** `value` when it is a text that is not empty, else null. */
function textOrNull(value: unknown): string | null {
  return typeof value === "string" && value.length > 0 ? value : null;
}

/**
 * The failure of a rejected `export_piece_starts`. A rejection of Rust carries one of its codes
 * and an optional detail. A rejection that names no code of the command, such as a refusal of the
 * Tauri layer, has the code `unknown`, and its text, when it is a text, is the detail (ADR 011). A
 * local `Error` of the page gives no detail, so no English sentence of the page shows.
 */
export function pieceStartsFailureOfError(error: unknown): PieceStartsFailure {
  if (isRecord(error) && !(error instanceof Error)) {
    return {
      code: isBackendCode(error.code) ? error.code : "unknown",
      detail: textOrNull(error.detail),
    };
  }
  return { code: "unknown", detail: textOrNull(error) };
}

/**
 * The starts of an answer for `pieces` pieces, or null when the answer does not have its shape.
 * The starts pass the check of the starts of a recognition (`parseRecognitionStarts`), and the
 * first start is 0, because the export starts with its first piece. An export has at least one
 * piece, so an empty list does not have the shape.
 */
export function parsePieceStarts(
  answer: unknown,
  pieces: number,
): readonly number[] | null {
  if (!isRecord(answer)) {
    return null;
  }
  const starts = parseRecognitionStarts(answer.starts, pieces);
  return starts !== null && starts[0] === 0 ? starts : null;
}

/**
 * Reads the start of each piece of an export. The scope of a recognition of the same export is a
 * `request` too: only the four fields that Rust takes go to Rust, because Rust refuses another
 * key. An answer of the wrong shape is the failure `invalidResponse`.
 */
export async function readPieceStarts(
  request: PieceStartsRequest,
  invoke?: InvokeFn,
): Promise<PieceStartsResult> {
  const { sources, pieces, segmentCount, preset } = request;
  let answer: unknown;
  try {
    answer = await invokeCommand<unknown>(
      BACKEND_COMMANDS.EXPORT_PIECE_STARTS,
      { request: { sources, pieces, segmentCount, preset } },
      invoke,
    );
  } catch (error) {
    return { kind: "failed", failure: pieceStartsFailureOfError(error) };
  }
  const starts = parsePieceStarts(answer, pieces.length);
  return starts === null
    ? { kind: "failed", failure: { code: "invalidResponse", detail: null } }
    : { kind: "starts", starts };
}
