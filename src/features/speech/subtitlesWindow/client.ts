/**
 * The commands of the subtitle window (ADR 091, "The messages").
 *
 * The main window calls `openSubtitlesWindow`, `updateSubtitlesWindow` and `setCurrentSubtitle`.
 * The page of the subtitle window calls the other five. No client throws: each one answers with its
 * result, or with the failure in the codes of `types.ts`. `requestClient.ts` has the commands of the
 * requests to the main window.
 *
 * Each client calls Rust before it returns, and `jump_to_subtitle` and `run_subtitles_shortcut` are
 * synchronous commands. So the main window gets the jumps and the actions in the order in which
 * Rust gets the calls, and the page does not wait for an answer before the next call.
 */

import {
  BACKEND_COMMANDS,
  invokeCommand,
  type BackendCommand,
  type InvokeFn,
} from "@/lib/ipc";
import {
  encodeCurrentSubtitle,
  encodeSubtitleList,
  parseCurrentSubtitle,
  parseSubtitleList,
} from "./protocol";
import {
  BACKEND_SUBTITLES_WINDOW_ERROR_CODES,
  type CurrentSubtitle,
  type CurrentSubtitleMessage,
  type SubtitleJump,
  type SubtitleList,
  type SubtitlesShortcut,
  type SubtitlesWindowFailure,
  type SubtitlesWindowFailureCode,
} from "./types";

/** The answer of a command that failed. */
export interface SubtitlesWindowFailed {
  readonly kind: "failed";
  readonly failure: SubtitlesWindowFailure;
}

export type OpenSubtitlesWindowResult =
  /** The window is open: a new one, or the one that was open. */
  { readonly kind: "opened" } | SubtitlesWindowFailed;

/** The answer to a new list and to a new current row. */
export type UpdateSubtitlesWindowResult =
  /** The window is open. Rust has this list or a newer one, or this row. */
  | { readonly kind: "updated" }
  /** No window is open, so Rust kept nothing. */
  | { readonly kind: "noWindow" }
  | SubtitlesWindowFailed;

export type ReadSubtitleListResult =
  /** The stored list, or null when Rust has none. */
  { readonly kind: "list"; readonly list: SubtitleList | null } | SubtitlesWindowFailed;

export type ReadCurrentSubtitleResult =
  /** The stored current row, or null when Rust has none. */
  | { readonly kind: "current"; readonly current: CurrentSubtitle | null }
  | SubtitlesWindowFailed;

/** The answer of a command that has no result of its own. */
export type SubtitlesWindowCallResult =
  { readonly kind: "done" } | SubtitlesWindowFailed;

const BACKEND_CODES: ReadonlySet<unknown> = new Set(
  BACKEND_SUBTITLES_WINDOW_ERROR_CODES,
);

function isBackendCode(value: unknown): value is SubtitlesWindowFailureCode {
  return BACKEND_CODES.has(value);
}

/** `value` when it is a text that is not empty, else null. */
function textOrNull(value: unknown): string | null {
  return typeof value === "string" && value.length > 0 ? value : null;
}

/**
 * The failure of a rejected command. A rejection of Rust carries one of its codes and an optional
 * detail. A rejection that names no code of the commands, such as a refusal of the Tauri layer, has
 * the code `unknown`, and its text, when it is a text, is the detail (ADR 011). A local `Error` of
 * the page gives no detail, so no English sentence of the page shows.
 */
export function subtitlesWindowFailureOfError(error: unknown): SubtitlesWindowFailure {
  if (typeof error === "object" && error !== null && !(error instanceof Error)) {
    const { code, detail } = error as Record<string, unknown>;
    return {
      code: isBackendCode(code) ? code : "unknown",
      detail: textOrNull(detail),
    };
  }
  return { code: "unknown", detail: textOrNull(error) };
}

function failedWith(error: unknown): SubtitlesWindowFailed {
  return { kind: "failed", failure: subtitlesWindowFailureOfError(error) };
}

const INVALID_RESPONSE: SubtitlesWindowFailed = {
  kind: "failed",
  failure: { code: "invalidResponse", detail: null },
};

/**
 * Stores `list`, and opens the subtitle window or brings the open one forward. The main window
 * sends no update before this answers (ADR 091).
 */
export async function openSubtitlesWindow(
  list: SubtitleList,
  invoke?: InvokeFn,
): Promise<OpenSubtitlesWindowResult> {
  try {
    await invokeCommand<unknown>(
      BACKEND_COMMANDS.OPEN_SUBTITLES_WINDOW,
      { list: encodeSubtitleList(list) },
      invoke,
    );
    return { kind: "opened" };
  } catch (error) {
    return failedWith(error);
  }
}

/** Calls a command that answers whether a window is open. */
async function sendToOpenWindow(
  command: BackendCommand,
  args: Record<string, unknown>,
  invoke: InvokeFn | undefined,
): Promise<UpdateSubtitlesWindowResult> {
  try {
    const open = await invokeCommand<unknown>(command, args, invoke);
    if (typeof open !== "boolean") {
      return INVALID_RESPONSE;
    }
    return { kind: open ? "updated" : "noWindow" };
  } catch (error) {
    return failedWith(error);
  }
}

/** Sends a new list to the open subtitle window. */
export function updateSubtitlesWindow(
  list: SubtitleList,
  invoke?: InvokeFn,
): Promise<UpdateSubtitlesWindowResult> {
  return sendToOpenWindow(
    BACKEND_COMMANDS.UPDATE_SUBTITLES_WINDOW,
    { list: encodeSubtitleList(list) },
    invoke,
  );
}

/** Sends the row of the current subtitle and the recognition that runs to the open subtitle window. */
export function setCurrentSubtitle(
  current: CurrentSubtitleMessage,
  invoke?: InvokeFn,
): Promise<UpdateSubtitlesWindowResult> {
  return sendToOpenWindow(
    BACKEND_COMMANDS.SET_CURRENT_SUBTITLE,
    { current: encodeCurrentSubtitle(current) },
    invoke,
  );
}

/** Reads the stored list, for the page of the subtitle window. */
export async function readSubtitleList(
  invoke?: InvokeFn,
): Promise<ReadSubtitleListResult> {
  try {
    const answer = await invokeCommand<unknown>(
      BACKEND_COMMANDS.READ_SUBTITLE_LIST,
      undefined,
      invoke,
    );
    if (answer === null) {
      return { kind: "list", list: null };
    }
    const list = parseSubtitleList(answer);
    return list === null ? INVALID_RESPONSE : { kind: "list", list };
  } catch (error) {
    return failedWith(error);
  }
}

/** Reads the stored current row, for the page of the subtitle window. */
export async function readCurrentSubtitle(
  invoke?: InvokeFn,
): Promise<ReadCurrentSubtitleResult> {
  try {
    const answer = await invokeCommand<unknown>(
      BACKEND_COMMANDS.READ_CURRENT_SUBTITLE,
      undefined,
      invoke,
    );
    if (answer === null) {
      return { kind: "current", current: null };
    }
    const current = parseCurrentSubtitle(answer);
    return current === null ? INVALID_RESPONSE : { kind: "current", current };
  } catch (error) {
    return failedWith(error);
  }
}

/** Asks the main window to go to the subtitle of a row. */
export async function jumpToSubtitle(
  { revision, row }: SubtitleJump,
  invoke?: InvokeFn,
): Promise<SubtitlesWindowCallResult> {
  try {
    await invokeCommand<unknown>(
      BACKEND_COMMANDS.JUMP_TO_SUBTITLE,
      { jump: { revision, row } },
      invoke,
    );
    return { kind: "done" };
  } catch (error) {
    return failedWith(error);
  }
}

/** Asks the main window to run the action of a key press. */
export async function runSubtitlesShortcut(
  { action, repeat }: SubtitlesShortcut,
  invoke?: InvokeFn,
): Promise<SubtitlesWindowCallResult> {
  try {
    await invokeCommand<unknown>(
      BACKEND_COMMANDS.RUN_SUBTITLES_SHORTCUT,
      { shortcut: { action, repeat } },
      invoke,
    );
    return { kind: "done" };
  } catch (error) {
    return failedWith(error);
  }
}

/** Closes the subtitle window that calls it, with no close request. */
export async function closeSubtitlesWindow(
  invoke?: InvokeFn,
): Promise<SubtitlesWindowCallResult> {
  try {
    await invokeCommand<unknown>(
      BACKEND_COMMANDS.CLOSE_SUBTITLES_WINDOW,
      undefined,
      invoke,
    );
    return { kind: "done" };
  } catch (error) {
    return failedWith(error);
  }
}
