/**
 * The page side of `save_subtitles` (ADR 085, "Save Subtitles…") and of `open_subtitle_file`
 * (ADR 094, "The import").
 *
 * No client throws. Each one answers with what Rust did, with `canceled` when the dialog of the
 * system gave no path, or with the failure in the codes of `types.ts`, so a controller has one place
 * that turns an answer into what the page shows.
 */

import { BACKEND_COMMANDS, invokeCommand, type InvokeFn } from "@/lib/ipc";
import { parseSubtitleCues } from "./cues";
import {
  BACKEND_OPEN_SUBTITLE_FILE_ERROR_CODES,
  BACKEND_SUBTITLE_SAVE_ERROR_CODES,
  type OpenedSubtitleFile,
  type OpenSubtitleFileFailure,
  type OpenSubtitleFileFailureCode,
  type SaveSubtitlesRequest,
  type SubtitleSaveFailure,
  type SubtitleSaveFailureCode,
} from "./types";

/** The answer of `save_subtitles`. */
export type SubtitleSaveResult =
  /** Rust wrote the file at `path`. */
  | { readonly kind: "saved"; readonly path: string }
  /**
   * The save dialog gave no path, and Rust wrote nothing: the user canceled the dialog, or the
   * system could not show it. Rust cannot tell the two apart (`commands/subtitles.rs`).
   */
  | { readonly kind: "canceled" }
  | { readonly kind: "failed"; readonly failure: SubtitleSaveFailure };

/** The answer of `open_subtitle_file`. */
export type OpenSubtitleFileResult =
  | { readonly kind: "opened"; readonly file: OpenedSubtitleFile }
  /** The open dialog gave no path, as `canceled` of a save. */
  | { readonly kind: "canceled" }
  | { readonly kind: "failed"; readonly failure: OpenSubtitleFileFailure };

/** The codes of Rust that are a failure of a save: each one but `canceled`. */
const SAVE_FAILURE_CODES: ReadonlySet<unknown> = new Set(
  BACKEND_SUBTITLE_SAVE_ERROR_CODES.filter((code) => code !== "canceled"),
);

/** The codes of Rust that are a failure of an open: each one but `canceled`. */
const OPEN_FAILURE_CODES: ReadonlySet<unknown> = new Set(
  BACKEND_OPEN_SUBTITLE_FILE_ERROR_CODES.filter((code) => code !== "canceled"),
);

function isRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === "object" && value !== null;
}

function isSaveFailureCode(value: unknown): value is SubtitleSaveFailureCode {
  return SAVE_FAILURE_CODES.has(value);
}

function isOpenFailureCode(value: unknown): value is OpenSubtitleFileFailureCode {
  return OPEN_FAILURE_CODES.has(value);
}

/** `value` when it is a text that is not empty, else null. */
function textOrNull(value: unknown): string | null {
  return typeof value === "string" && value.length > 0 ? value : null;
}

/** The answer of a rejected command whose codes of a failure are those of `isFailureCode`. */
function resultOfError<Code extends string>(
  error: unknown,
  isFailureCode: (value: unknown) => value is Code,
):
  | { readonly kind: "canceled" }
  | {
      readonly kind: "failed";
      readonly failure: {
        readonly code: Code | "unknown";
        readonly detail: string | null;
      };
    } {
  if (isRecord(error) && !(error instanceof Error)) {
    if (error.code === "canceled") {
      return { kind: "canceled" };
    }
    return {
      kind: "failed",
      failure: {
        code: isFailureCode(error.code) ? error.code : "unknown",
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
 * The answer of a rejected `save_subtitles`. A rejection of Rust carries one of its codes and an
 * optional detail: `canceled` is no failure, and each other code is a failure with that code. A
 * rejection that names no code of the command, such as a refusal of the Tauri layer, is a failure
 * with the code `unknown`, and its text, when it is a text, is the detail (ADR 011). A local
 * `Error` of the page gives no detail, so no English sentence of the page shows.
 */
export function subtitleSaveResultOfError(error: unknown): SubtitleSaveResult {
  return resultOfError(error, isSaveFailureCode);
}

/** The answer of a rejected `open_subtitle_file`, by the rules of `subtitleSaveResultOfError`. */
export function openSubtitleFileResultOfError(error: unknown): OpenSubtitleFileResult {
  return resultOfError(error, isOpenFailureCode);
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

/** The file of an answer of `open_subtitle_file`, or null when the answer has another shape. */
function parseOpenedFile(answer: unknown): OpenedSubtitleFile | null {
  if (!isRecord(answer) || typeof answer.fileName !== "string") {
    return null;
  }
  const cues = parseSubtitleCues(answer.cues);
  return cues === null ? null : { fileName: answer.fileName, cues };
}

/**
 * Lets the user choose a subtitle file, and answers with its name and its cues, with `canceled`, or
 * with the failure. An answer of another shape is the failure `invalidResponse`.
 */
export async function openSubtitleFile(
  invoke?: InvokeFn,
): Promise<OpenSubtitleFileResult> {
  let answer: unknown;
  try {
    answer = await invokeCommand<unknown>(
      BACKEND_COMMANDS.OPEN_SUBTITLE_FILE,
      undefined,
      invoke,
    );
  } catch (error) {
    return openSubtitleFileResultOfError(error);
  }
  const file = parseOpenedFile(answer);
  return file === null
    ? { kind: "failed", failure: { code: "invalidResponse", detail: null } }
    : { kind: "opened", file };
}
