import { describe, expect, it, vi } from "vitest";
import type { InvokeFn } from "@/lib/ipc";
import {
  openSubtitleFile,
  openSubtitleFileResultOfError,
  saveSubtitles,
  subtitleSaveResultOfError,
} from "./client";
import {
  BACKEND_OPEN_SUBTITLE_FILE_ERROR_CODES,
  BACKEND_SUBTITLE_SAVE_ERROR_CODES,
  type SaveSubtitlesRequest,
} from "./types";

const REQUEST: SaveSubtitlesRequest = {
  format: "srt",
  cues: [{ startMs: 0, endMs: 1500, text: "Hello" }],
  suggestedName: "talk.srt",
};

/**
 * An invoke that answers `answer`, or rejects with it when `rejects` is true. Tauri rejects with
 * the plain object that the Rust command returned, not with an `Error`.
 */
function invokeWith(answer: unknown, rejects = false) {
  const invoke = vi.fn((..._args: unknown[]): Promise<unknown> =>
    Promise.resolve(answer),
  );
  if (rejects) {
    invoke.mockRejectedValue(answer);
  }
  return invoke;
}

/** `mock` as the invoke of the client. */
function asInvoke(mock: ReturnType<typeof invokeWith>): InvokeFn {
  return mock as unknown as InvokeFn;
}

describe("saveSubtitles (ADR 085)", () => {
  it("sends the request to save_subtitles, and answers with the path that Rust wrote", async () => {
    const invoke = invokeWith({ path: "/work/talk.srt" });
    await expect(saveSubtitles(REQUEST, asInvoke(invoke))).resolves.toEqual({
      kind: "saved",
      path: "/work/talk.srt",
    });
    expect(invoke).toHaveBeenCalledTimes(1);
    expect(invoke).toHaveBeenCalledWith("save_subtitles", { request: REQUEST });
  });

  it("answers invalidResponse for an answer that is not a record with a path", async () => {
    for (const answer of [
      null,
      undefined,
      "/work/talk.srt",
      {},
      { path: "" },
      { path: 5 },
      { outputPath: "/work/talk.srt" },
    ]) {
      await expect(
        saveSubtitles(REQUEST, asInvoke(invokeWith(answer))),
      ).resolves.toEqual({
        kind: "failed",
        failure: { code: "invalidResponse", detail: null },
      });
    }
  });

  it("answers a cancel for the code canceled, with no failure", async () => {
    await expect(
      saveSubtitles(REQUEST, asInvoke(invokeWith({ code: "canceled" }, true))),
    ).resolves.toEqual({ kind: "canceled" });
  });

  it("keeps each code of Rust and its detail", async () => {
    for (const code of BACKEND_SUBTITLE_SAVE_ERROR_CODES) {
      if (code === "canceled") {
        continue;
      }
      await expect(
        saveSubtitles(
          REQUEST,
          asInvoke(invokeWith({ code, detail: "Disk full (os error 28)" }, true)),
        ),
      ).resolves.toEqual({
        kind: "failed",
        failure: { code, detail: "Disk full (os error 28)" },
      });
      // No detail, an empty detail and a detail that is not a text give no detail.
      for (const detail of [undefined, "", 7]) {
        expect(subtitleSaveResultOfError({ code, detail })).toEqual({
          kind: "failed",
          failure: { code, detail: null },
        });
      }
    }
  });
});

describe("subtitleSaveResultOfError", () => {
  it("gives unknown for a record with no code of the command, and keeps its detail", () => {
    expect(subtitleSaveResultOfError({ code: "readFailed", detail: "text" })).toEqual({
      kind: "failed",
      failure: { code: "unknown", detail: "text" },
    });
    // A code of the page is not a code of Rust.
    expect(subtitleSaveResultOfError({ code: "invalidResponse" })).toEqual({
      kind: "failed",
      failure: { code: "unknown", detail: null },
    });
    expect(subtitleSaveResultOfError({})).toEqual({
      kind: "failed",
      failure: { code: "unknown", detail: null },
    });
  });

  it("gives unknown with the text of a refusal of the Tauri layer as its detail", () => {
    expect(
      subtitleSaveResultOfError("Command save_subtitles not allowed by ACL"),
    ).toEqual({
      kind: "failed",
      failure: { code: "unknown", detail: "Command save_subtitles not allowed by ACL" },
    });
    expect(subtitleSaveResultOfError("")).toEqual({
      kind: "failed",
      failure: { code: "unknown", detail: null },
    });
  });

  it("gives unknown with no detail for a local error of the page", () => {
    const error = Object.assign(new TypeError("x is undefined"), {
      code: "writeFailed",
    });
    expect(subtitleSaveResultOfError(error)).toEqual({
      kind: "failed",
      failure: { code: "unknown", detail: null },
    });
    for (const value of [null, undefined, 5]) {
      expect(subtitleSaveResultOfError(value)).toEqual({
        kind: "failed",
        failure: { code: "unknown", detail: null },
      });
    }
  });
});

describe("openSubtitleFile (ADR 094)", () => {
  const FILE = {
    fileName: "talk.srt",
    cues: [{ startMs: 0, endMs: 1500, text: "Hello" }],
  };

  it("sends no argument, and answers with the name and the cues of the file", async () => {
    const invoke = invokeWith(FILE);
    await expect(openSubtitleFile(asInvoke(invoke))).resolves.toEqual({
      kind: "opened",
      file: FILE,
    });
    expect(invoke.mock.calls).toEqual([["open_subtitle_file", undefined]]);
  });

  it("answers invalidResponse for an answer of another shape", async () => {
    for (const answer of [
      null,
      "talk.srt",
      { cues: FILE.cues },
      { ...FILE, fileName: null },
      { fileName: "talk.srt" },
      { ...FILE, cues: [] },
      { ...FILE, cues: [{ startMs: 5, endMs: 5, text: "Hello" }] },
    ]) {
      await expect(openSubtitleFile(asInvoke(invokeWith(answer)))).resolves.toEqual({
        kind: "failed",
        failure: { code: "invalidResponse", detail: null },
      });
    }
  });

  it("answers a cancel for the code canceled, and keeps each other code and its detail", async () => {
    for (const code of BACKEND_OPEN_SUBTITLE_FILE_ERROR_CODES) {
      await expect(
        openSubtitleFile(asInvoke(invokeWith({ code, detail: "a fault" }, true))),
      ).resolves.toEqual(
        code === "canceled"
          ? { kind: "canceled" }
          : { kind: "failed", failure: { code, detail: "a fault" } },
      );
    }
  });

  it("gives unknown for a rejection that names no code of the command", () => {
    // `writeFailed` is a code of the save only.
    expect(openSubtitleFileResultOfError({ code: "writeFailed" })).toEqual({
      kind: "failed",
      failure: { code: "unknown", detail: null },
    });
    expect(openSubtitleFileResultOfError("not allowed by ACL")).toEqual({
      kind: "failed",
      failure: { code: "unknown", detail: "not allowed by ACL" },
    });
    expect(openSubtitleFileResultOfError(new Error("local"))).toEqual({
      kind: "failed",
      failure: { code: "unknown", detail: null },
    });
  });
});
