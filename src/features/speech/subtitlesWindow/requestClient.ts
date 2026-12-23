/**
 * The commands of the requests of the subtitle window (ADR 094, "The requests to the main window").
 *
 * The page of the subtitle window calls `askMainWindow`. The main window hears the number of the
 * request (`startSubtitlesRequestListener`), and calls `takeSubtitlesRequest` and then
 * `answerSubtitlesRequest`. No client throws: each one answers with its result, or with the failure
 * in the codes of `types.ts`. Rust writes the commands in
 * `src-tauri/src/commands/subtitles_window.rs`, and its module `requests` has the rules of the time
 * and of the end of a request.
 */

import { BACKEND_COMMANDS, invokeCommand, type InvokeFn } from "@/lib/ipc";
import { subtitlesWindowFailureOfError, type SubtitlesWindowFailed } from "./client";
import { parseSubtitlesAnswer, parseSubtitlesRequest } from "./requestProtocol";
import type { SubtitlesAnswer, SubtitlesAnswerTo, SubtitlesRequest } from "./requests";

export type AskMainWindowResult<Answer> =
  | { readonly kind: "answer"; readonly answer: Answer }
  /**
   * The main window gave no answer that the page can read. The code is `noAnswer` when it did not
   * take the request in time. After another code, the main window can have done the work.
   */
  | SubtitlesWindowFailed;

export type TakeSubtitlesRequestResult =
  | { readonly kind: "request"; readonly request: SubtitlesRequest }
  /** Rust has no such request: it has its answer, its time is over, or it never was. */
  | { readonly kind: "none" }
  /**
   * The request does not have the shape of a request. The subtitle window waits for its answer, so
   * the main window answers it with `failed`.
   */
  | { readonly kind: "unreadable" }
  | SubtitlesWindowFailed;

export type AnswerSubtitlesRequestResult =
  /** Rust gave the answer to the call that waits for it. */
  | { readonly kind: "answered" }
  /** No call waits for the answer. */
  | { readonly kind: "notWaiting" }
  | SubtitlesWindowFailed;

function failedWith(error: unknown): SubtitlesWindowFailed {
  return { kind: "failed", failure: subtitlesWindowFailureOfError(error) };
}

const INVALID_RESPONSE: SubtitlesWindowFailed = {
  kind: "failed",
  failure: { code: "invalidResponse", detail: null },
};

/** Sends `request` to the main window, and waits for its answer. */
export async function askMainWindow<R extends SubtitlesRequest>(
  request: R,
  invoke?: InvokeFn,
): Promise<AskMainWindowResult<SubtitlesAnswerTo<R>>> {
  try {
    const value = await invokeCommand<unknown>(
      BACKEND_COMMANDS.ASK_MAIN_WINDOW,
      { request },
      invoke,
    );
    const answer = parseSubtitlesAnswer(request, value);
    return answer === null ? INVALID_RESPONSE : { kind: "answer", answer };
  } catch (error) {
    return failedWith(error);
  }
}

/**
 * Takes the request with the number `number`, for the main window. Rust gives the same request again
 * until its answer comes.
 */
export async function takeSubtitlesRequest(
  number: number,
  invoke?: InvokeFn,
): Promise<TakeSubtitlesRequestResult> {
  try {
    const value = await invokeCommand<unknown>(
      BACKEND_COMMANDS.TAKE_SUBTITLES_REQUEST,
      { request: { number } },
      invoke,
    );
    if (value === null) {
      return { kind: "none" };
    }
    const request = parseSubtitlesRequest(value);
    return request === null ? { kind: "unreadable" } : { kind: "request", request };
  } catch (error) {
    return failedWith(error);
  }
}

/** Answers the request with the number `number`, for the main window. */
export async function answerSubtitlesRequest(
  number: number,
  answer: SubtitlesAnswer,
  invoke?: InvokeFn,
): Promise<AnswerSubtitlesRequestResult> {
  try {
    const waited = await invokeCommand<unknown>(
      BACKEND_COMMANDS.ANSWER_SUBTITLES_REQUEST,
      { answer: { number, answer } },
      invoke,
    );
    if (typeof waited !== "boolean") {
      return INVALID_RESPONSE;
    }
    return { kind: waited ? "answered" : "notWaiting" };
  } catch (error) {
    return failedWith(error);
  }
}
