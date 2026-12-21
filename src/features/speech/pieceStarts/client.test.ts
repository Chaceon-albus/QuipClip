import { describe, expect, it, vi } from "vitest";
import { createPresetDraft } from "@/features/settings/presetDocument";
import type { InvokeFn } from "@/lib/ipc";
import type { Pts } from "@/types/project";
import type { RecognitionScope } from "../recognition/types";
import { parsePieceStarts, pieceStartsFailureOfError, readPieceStarts } from "./client";
import { BACKEND_PIECE_STARTS_ERROR_CODES, type PieceStartsRequest } from "./types";

const REQUEST: PieceStartsRequest = {
  sources: [
    {
      id: "a",
      path: "/media/a.mp4",
      expectedRevision: { size: 1, mtime: 2 },
      audioStream: { index: 2, codec: "opus", sampleRate: 48000, channels: 1 },
    },
  ],
  pieces: [
    { sourceId: "a", inPts: "0" as Pts, outPts: "9000" as Pts },
    { sourceId: "a", inPts: "18000" as Pts, outPts: "27000" as Pts },
    { sourceId: "a", inPts: "36000" as Pts, outPts: "45000" as Pts },
  ],
  segmentCount: 3,
  preset: createPresetDraft("p", "P"),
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

describe("readPieceStarts (ADR 091)", () => {
  it("sends the request to export_piece_starts, and answers with the starts", async () => {
    const invoke = invokeWith({ starts: [0, 0.52, 1.5] });
    await expect(readPieceStarts(REQUEST, asInvoke(invoke))).resolves.toEqual({
      kind: "starts",
      starts: [0, 0.52, 1.5],
    });
    expect(invoke).toHaveBeenCalledTimes(1);
    expect(invoke).toHaveBeenCalledWith("export_piece_starts", { request: REQUEST });
  });

  it("sends only the four fields that Rust takes from the scope of a recognition", async () => {
    const scope: RecognitionScope = {
      ...REQUEST,
      streams: "videoAndAudio",
      effectiveAudio: {
        a: { index: 2, codec: "opus", sampleRate: 48000, channels: 1 },
      },
    };
    const invoke = invokeWith({ starts: [0, 1, 2] });
    await readPieceStarts(scope, asInvoke(invoke));
    expect(invoke.mock.calls[0][1]).toStrictEqual({ request: REQUEST });
  });

  it("answers invalidResponse for an answer of another shape", async () => {
    for (const answer of [null, undefined, [0, 1, 2], {}, { starts: [0, 1] }]) {
      await expect(
        readPieceStarts(REQUEST, asInvoke(invokeWith(answer))),
      ).resolves.toEqual({
        kind: "failed",
        failure: { code: "invalidResponse", detail: null },
      });
    }
  });

  it("keeps each code of Rust and its detail", async () => {
    for (const code of BACKEND_PIECE_STARTS_ERROR_CODES) {
      await expect(
        readPieceStarts(
          REQUEST,
          asInvoke(invokeWith({ code, detail: "source" }, true)),
        ),
      ).resolves.toEqual({ kind: "failed", failure: { code, detail: "source" } });
    }
  });
});

describe("parsePieceStarts", () => {
  it("takes one start for each piece, from 0, with no start before the one in front of it", () => {
    expect(parsePieceStarts({ starts: [0] }, 1)).toEqual([0]);
    // A piece with no samples and no frames gives two equal starts.
    expect(parsePieceStarts({ starts: [0, 0, 1.5, 1.5] }, 4)).toEqual([0, 0, 1.5, 1.5]);
  });

  it("refuses starts of another count, order or type", () => {
    for (const starts of [
      undefined,
      null,
      "0,1,2",
      { 0: 0, 1: 1, 2: 2, length: 3 },
      [],
      [0, 1],
      [0, 1, 2, 3],
      // The first start is not 0.
      [0.5, 1, 2],
      [-1, 0, 1],
      // A start before the one in front of it.
      [0, 2, 1],
      // A start that is not a finite number. JSON has null for one.
      [0, 1, null],
      [0, 1, "2"],
      [0, 1, Number.NaN],
      [0, 1, Number.POSITIVE_INFINITY],
    ]) {
      expect(parsePieceStarts({ starts }, 3)).toBeNull();
    }
    expect(parsePieceStarts({ starts: [] }, 0)).toBeNull();
  });
});

describe("pieceStartsFailureOfError", () => {
  it("gives no detail for an absent detail, an empty one, and one that is not a text", () => {
    for (const detail of [undefined, "", 7]) {
      expect(pieceStartsFailureOfError({ code: "noAudio", detail })).toEqual({
        code: "noAudio",
        detail: null,
      });
    }
  });

  it("gives unknown for a record with no code of the command, and keeps its detail", () => {
    // `canceled` is a code of an export, and `invalidResponse` a code of the page.
    for (const code of ["canceled", "invalidResponse", undefined]) {
      expect(pieceStartsFailureOfError({ code, detail: "text" })).toEqual({
        code: "unknown",
        detail: "text",
      });
    }
  });

  it("gives unknown with the text of a refusal of the Tauri layer as its detail", () => {
    const refusal = "Command export_piece_starts not allowed by ACL";
    expect(pieceStartsFailureOfError(refusal)).toEqual({
      code: "unknown",
      detail: refusal,
    });
  });

  it("gives unknown with no detail for a local error of the page and for any other value", () => {
    const error = Object.assign(new TypeError("x is undefined"), { code: "noAudio" });
    for (const value of [error, "", null, undefined, 5]) {
      expect(pieceStartsFailureOfError(value)).toEqual({
        code: "unknown",
        detail: null,
      });
    }
  });
});
