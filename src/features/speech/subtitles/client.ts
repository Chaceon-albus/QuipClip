/**
 * The page side of `save_subtitles` (ADR 085, "Save Subtitles…").
 *
 * The client never throws. It answers with the path that Rust wrote, with `canceled` when the
 * save dialog gave no path, or with the failure in the codes of `types.ts`, so the controller has
 * one place that turns an answer into what the page shows.
 */

import { BACKEND_COMMANDS, invokeCommand, type InvokeFn } from "@/lib/ipc";
import {
  BACKEND_SUBTITLE_SAVE_ERROR_CODES,
  type SaveSubtitlesRequest,
  type SubtitleSaveFailure,
  type SubtitleSaveFailureCode,
} from "./types";

/** The answer of one command. */
export type SubtitleSaveResult =
  /** Rust wrote the file at `path`. */
  | { readonly kind: "saved"; readonly path: string }
  /**
   * The save dialog gave no path, and Rust wrote nothing: the user canceled the dialog, or the
   * system could not show it. Rust cannot tell the two apart (`commands/subtitles.rs`).
   */
  | { readonly kind: "canceled" }
  | { readonly kind: "failed"; readonly failure: SubtitleSaveFailure };

/** The codes of Rust that are a failure: each one but `canceled`. */
const BACKEND_FAILURE_CODES: ReadonlySet<string> = new Set(
  BACKEND_SUBTITLE_SAVE_ERROR_CODES.filter((code) => code !== "canceled"),
);

function isRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === "object" && value !== null;
}

function isBackendFailureCode(value: unknown): value is SubtitleSaveFailureCode {
  return typeof value === "string" && BACKEND_FAILURE_CODES.has(value);
}

/** `value` when it is a text that is not empty, else null. */
function textOrNull(value: unknown): string | null {
  return typeof value === "string" && value.length > 0 ? value : null;
}

/**
 * The answer of a rejected `save_subtitles`. A rejection of Rust carries one of its codes and an
 * optional detail: `canceled` is no failure, and each other code is a failure with that code. A
 * rejection that names no code of the command, such as a refusal of the Tauri layer, is a failure
 * with the code `unknown`, and its text, when it is a text, is the detail (ADR 011). A local
 * `Error` of the page gives no detail, so no English sentence of the page shows.
 */
export function subtitleSaveResultOfError(error: unknown): SubtitleSaveResult {
  if (isRecord(error) && !(error instanceof Error)) {
    if (error.code === "canceled") {
      return { kind: "canceled" };
    }
    return {
      kind: "failed",
      failure: {
        code: isBackendFailureCode(error.code) ? error.code : "unknown",
        detail: textOrNull(error.detail),
      },
    };
  }
  return {
    kind: "failed",
    failure: { code: "unknown", detail: textOrNull(error) },
  };
}

/**
 * Sends one request, and answers with the path of the file, with `canceled`, or with the
 * failure. An answer that is not a record with a `path` text that is not empty is the failure
 * `invalidResponse`.
 */
export async function saveSubtitles(
  request: SaveSubtitlesRequest,
  invoke?: InvokeFn,
): Promise<SubtitleSaveResult> {
  let answer: unknown;
  try {
    answer = await invokeCommand<unknown>(
      BACKEND_COMMANDS.SAVE_SUBTITLES,
      { request },
      invoke,
    );
  } catch (error) {
    return subtitleSaveResultOfError(error);
  }
  if (isRecord(answer) && typeof answer.path === "string" && answer.path.length > 0) {
    return { kind: "saved", path: answer.path };
  }
  return { kind: "failed", failure: { code: "invalidResponse", detail: null } };
}
