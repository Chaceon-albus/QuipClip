import { describe, expect, it, vi } from "vitest";
import type { InvokeFn } from "@/lib/ipc";
import {
  answerSubtitlesRequest,
  askMainWindow,
  takeSubtitlesRequest,
} from "./requestClient";
import type { SubtitleImportRequest, SubtitlesAnswer } from "./requests";
import { BACKEND_SUBTITLES_WINDOW_ERROR_CODES } from "./types";

const REQUEST: SubtitleImportRequest = {
  kind: "import",
  sourceId: "source-1",
  cues: [{ startMs: 0, endMs: 900, text: "a" }],
  replaces: null,
};

/**
 * An invoke that answers `answer`, or rejects with it when `rejects` is true. Tauri rejects with
 * the plain object that the Rust command returned, not with an `Error`.
 */
function invokeWith(answer: unknown, rejects = false) {
  const invoke = vi.fn((..._args: unknown[]): Promise<unknown> =>
    rejects
      ? // eslint-disable-next-line @typescript-eslint/prefer-promise-reject-errors
        Promise.reject(answer)
      : Promise.resolve(answer),
  );
  return invoke;
}

/** `mock` as the invoke of the clients. */
function asInvoke(mock: ReturnType<typeof invokeWith>): InvokeFn {
  return mock as unknown as InvokeFn;
}

const INVALID_RESPONSE = {
  kind: "failed",
  failure: { code: "invalidResponse", detail: null },
};

describe("the clients of the requests (ADR 094)", () => {
  it("answer with the code and the detail of a refusal, and never throw", async () => {
    const clients: [string, (invoke: InvokeFn) => Promise<unknown>][] = [
      ["ask_main_window", (invoke) => askMainWindow(REQUEST, invoke)],
      ["take_subtitles_request", (invoke) => takeSubtitlesRequest(1, invoke)],
      [
        "answer_subtitles_request",
        (invoke) => answerSubtitlesRequest(1, { kind: "failed", detail: null }, invoke),
      ],
    ];
    for (const [command, call] of clients) {
      for (const code of BACKEND_SUBTITLES_WINDOW_ERROR_CODES) {
        const invoke = invokeWith({ code, detail: "a fault" }, true);
        await expect(call(asInvoke(invoke))).resolves.toEqual({
          kind: "failed",
          failure: { code, detail: "a fault" },
        });
        expect(invoke.mock.calls[0][0]).toBe(command);
      }
      const throws = (() => {
        throw new Error("no runtime");
      }) as InvokeFn;
      await expect(call(throws)).resolves.toEqual({
        kind: "failed",
        failure: { code: "unknown", detail: null },
      });
    }
  });
});

describe("askMainWindow", () => {
  it("sends the request, and gives the answer of the main window", async () => {
    const answer = { kind: "imported", count: 1, leftOut: 0 };
    const invoke = invokeWith(answer);
    await expect(askMainWindow(REQUEST, asInvoke(invoke))).resolves.toEqual({
      kind: "answer",
      answer,
    });
    expect(invoke.mock.calls).toEqual([["ask_main_window", { request: REQUEST }]]);
  });

  it("answers invalidResponse for an answer that is not one to the request", async () => {
    const forEdited = { kind: "refused", form: "editedVideo", reason: "noSegments" };
    for (const answer of [null, {}, forEdited]) {
      await expect(
        askMainWindow(REQUEST, asInvoke(invokeWith(answer))),
      ).resolves.toEqual(INVALID_RESPONSE);
    }
  });
});

describe("takeSubtitlesRequest", () => {
  it("sends the number, and gives the request", async () => {
    const invoke = invokeWith(REQUEST);
    await expect(takeSubtitlesRequest(4, asInvoke(invoke))).resolves.toEqual({
      kind: "request",
      request: REQUEST,
    });
    expect(invoke.mock.calls).toEqual([
      ["take_subtitles_request", { request: { number: 4 } }],
    ]);
  });

  it("tells a request that is gone from a request that it cannot read", async () => {
    // The window waits for an answer to the second one.
    await expect(takeSubtitlesRequest(4, asInvoke(invokeWith(null)))).resolves.toEqual({
      kind: "none",
    });
    await expect(
      takeSubtitlesRequest(4, asInvoke(invokeWith({ kind: "other" }))),
    ).resolves.toEqual({ kind: "unreadable" });
  });
});

describe("answerSubtitlesRequest", () => {
  const answer: SubtitlesAnswer = {
    kind: "hasSubtitles",
    count: 5,
    result: 2,
    hasChanges: true,
  };

  it("sends the number and the answer, and tells whether a call waits for it", async () => {
    const invoke = invokeWith(true);
    await expect(answerSubtitlesRequest(4, answer, asInvoke(invoke))).resolves.toEqual({
      kind: "answered",
    });
    expect(invoke.mock.calls).toEqual([
      ["answer_subtitles_request", { answer: { number: 4, answer } }],
    ]);
    await expect(
      answerSubtitlesRequest(4, answer, asInvoke(invokeWith(false))),
    ).resolves.toEqual({ kind: "notWaiting" });
  });

  it("answers invalidResponse for an answer that is not a boolean", async () => {
    await expect(
      answerSubtitlesRequest(4, answer, asInvoke(invokeWith(null))),
    ).resolves.toEqual(INVALID_RESPONSE);
  });
});
