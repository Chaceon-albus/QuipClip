import { describe, expect, it } from "vitest";
import {
  parseRecognitionCue,
  parseRecognitionEnd,
  parseRecognitionMessage,
  parseRecognitionPreparing,
  parseRecognitionProgress,
  parseRecognitionStarted,
  parseRecognitionStartError,
  parseRecognitionStarts,
  toRecognitionError,
} from "./protocol";
import {
  RECOGNITION_END_ERROR_CODES,
  RECOGNITION_PREPARING_STEPS,
  RecognitionError,
} from "./types";

const CUE = { startMs: 500, endMs: 1250, text: "你好" };

/** A finished end of a recognition of two pieces, as Rust writes it. */
const FINISHED = {
  type: "end",
  status: "finished",
  code: null,
  detail: null,
  cues: [CUE, { startMs: 1250, endMs: 3000, text: "hello" }],
  starts: [0, 30.04],
  lengthSeconds: 50.04,
};

const NO_RESULT = { cues: null, starts: null, lengthSeconds: null };

describe("recognition protocol (ADR 085)", () => {
  it("reads a progress message, and refuses one of another shape", () => {
    expect(
      parseRecognitionProgress({ type: "progress", doneSeconds: 1.5, totalSeconds: 3 }),
    ).toEqual({ doneSeconds: 1.5, totalSeconds: 3 });
    expect(
      parseRecognitionProgress({ type: "progress", doneSeconds: 3, totalSeconds: 3 }),
    ).toEqual({ doneSeconds: 3, totalSeconds: 3 });
    for (const bad of [
      { type: "progress", doneSeconds: -1, totalSeconds: 3 },
      { type: "progress", doneSeconds: 4, totalSeconds: 3 },
      { type: "progress", doneSeconds: Number.NaN, totalSeconds: 3 },
      { type: "progress", doneSeconds: 1, totalSeconds: Number.POSITIVE_INFINITY },
      { type: "progress", doneSeconds: "1", totalSeconds: 3 },
      { type: "progress", doneSeconds: 1 },
      { type: "progress", doneSeconds: 1, totalSeconds: 3, extra: 0 },
      { type: "progress", readUs: 1, totalUs: 3 },
      { type: "end", doneSeconds: 1, totalSeconds: 3 },
      null,
      [],
    ]) {
      expect(parseRecognitionProgress(bad)).toBeNull();
    }
  });

  it("reads a message of the preparation, and refuses another shape (ADR 097, ADR 112)", () => {
    const message = {
      type: "preparing",
      step: "checkingAudio",
      doneSeconds: 1.5,
      totalSeconds: 3,
    };
    for (const step of RECOGNITION_PREPARING_STEPS) {
      expect(parseRecognitionMessage({ ...message, step }, 2)).toEqual({
        kind: "preparing",
        preparing: { step, doneSeconds: 1.5, totalSeconds: 3 },
      });
    }
    expect(parseRecognitionPreparing({ ...message, doneSeconds: 0 })).not.toBeNull();
    expect(parseRecognitionPreparing({ ...message, doneSeconds: 3 })).not.toBeNull();
    for (const bad of [
      { ...message, doneSeconds: -1 },
      { ...message, doneSeconds: 4 },
      { ...message, doneSeconds: Number.NaN },
      { ...message, doneSeconds: "1" },
      { ...message, doneSeconds: 0, totalSeconds: 0 },
      { ...message, totalSeconds: Number.POSITIVE_INFINITY },
      { ...message, totalSeconds: null },
      { ...message, extra: 0 },
      { ...message, step: "starting" },
      { ...message, step: null },
      { type: "preparing", doneSeconds: 1.5, totalSeconds: 3 },
      { type: "preparing", step: "checkingAudio", totalSeconds: 3 },
      { type: "preparing", step: "checkingAudio", readUs: 1, totalUs: 3 },
      { ...message, type: "Preparing" },
    ]) {
      expect(parseRecognitionPreparing(bad)).toBeNull();
      expect(parseRecognitionMessage(bad, 2)).toEqual({ kind: "invalid" });
    }
    const progress = { type: "progress", doneSeconds: 1.5, totalSeconds: 3 };
    expect(parseRecognitionPreparing(progress)).toBeNull();
    expect(parseRecognitionMessage(progress, 2).kind).toBe("progress");
    // A progress of the recognition has no step.
    expect(parseRecognitionMessage({ ...progress, step: "checkingAudio" }, 2)).toEqual({
      kind: "invalid",
    });
  });

  it("reads a cue of whole milliseconds that starts before its end and has text", () => {
    expect(parseRecognitionCue(CUE)).toEqual(CUE);
    expect(parseRecognitionCue({ startMs: 0, endMs: 1, text: "a" })).toEqual({
      startMs: 0,
      endMs: 1,
      text: "a",
    });
    // The cap of the times of the cues in Rust (`MAX_TIME_MS` of `cues.rs`) is 2^53 - 1.
    const cap = {
      startMs: Number.MAX_SAFE_INTEGER - 1,
      endMs: Number.MAX_SAFE_INTEGER,
      text: "a",
    };
    expect(parseRecognitionCue(cap)).toEqual(cap);
    expect(parseRecognitionCue({ ...cap, startMs: 0 })).toEqual({ ...cap, startMs: 0 });
    expect(
      parseRecognitionCue({ ...cap, endMs: Number.MAX_SAFE_INTEGER + 1 }),
    ).toBeNull();
    for (const bad of [
      { ...CUE, startMs: 1.5 },
      { ...CUE, endMs: 1250.5 },
      { ...CUE, startMs: -1 },
      { ...CUE, endMs: CUE.startMs },
      { ...CUE, endMs: CUE.startMs - 1 },
      { ...CUE, text: "" },
      { ...CUE, text: 7 },
      { ...CUE, startMs: "500" },
      { ...CUE, extra: true },
      { startMs: 0, endMs: 1 },
      null,
    ]) {
      expect(parseRecognitionCue(bad)).toBeNull();
    }
  });

  it("reads one start of 0 or more for each piece, in the order of the pieces", () => {
    expect(parseRecognitionStarts([0, 1.5, 1.5, 9], 4)).toEqual([0, 1.5, 1.5, 9]);
    expect(parseRecognitionStarts([], 0)).toEqual([]);
    for (const [starts, pieces] of [
      [[0, 1.5], 3],
      [[0, 1.5, 2], 2],
      [[0, 2, 1.5], 3],
      [[-0.5, 1], 2],
      [[0, Number.NaN], 2],
      [[0, Number.POSITIVE_INFINITY], 2],
      [[0, "1"], 2],
      [null, 0],
      [{ 0: 0 }, 1],
    ] as const) {
      expect(parseRecognitionStarts(starts, pieces)).toBeNull();
    }
  });

  it("reads a finished end with its cues, its starts and its length", () => {
    expect(parseRecognitionEnd(FINISHED, 2)).toEqual({
      status: "finished",
      cues: FINISHED.cues,
      starts: [0, 30.04],
      lengthSeconds: 50.04,
    });
    // A recognition of no speech has no cue.
    expect(parseRecognitionEnd({ ...FINISHED, cues: [] }, 2)).toMatchObject({
      status: "finished",
      cues: [],
    });
    for (const bad of [
      // The starts of another count of pieces.
      [FINISHED, 3],
      [{ ...FINISHED, cues: [CUE, { ...CUE, text: "" }] }, 2],
      [{ ...FINISHED, cues: null }, 2],
      [{ ...FINISHED, starts: null }, 2],
      [{ ...FINISHED, lengthSeconds: null }, 2],
      [{ ...FINISHED, lengthSeconds: -1 }, 2],
      [{ ...FINISHED, lengthSeconds: Number.NaN }, 2],
      [{ ...FINISHED, code: "workerFailed" }, 2],
      [{ ...FINISHED, detail: "x" }, 2],
    ] as const) {
      expect(parseRecognitionEnd(bad[0], bad[1])).toBeNull();
    }
  });

  it("reads a failed end with a code of the run or of the export preparation", () => {
    const failed = { ...FINISHED, ...NO_RESULT, status: "failed" };
    for (const code of [
      "noAudio",
      "engineUnavailable",
      "workerStartFailed",
      "workerFailed",
      "modelLoadFailed",
      "audioFailed",
      "invalidSegment",
      "ffmpegSpawnFailed",
      "commandExecutionFailed",
      ...RECOGNITION_END_ERROR_CODES,
    ]) {
      expect(parseRecognitionEnd({ ...failed, code, detail: "why" }, 2)).toEqual({
        status: "failed",
        code,
        detail: "why",
      });
    }
    expect(parseRecognitionEnd({ ...failed, code: "audioFailed" }, 2)).toEqual({
      status: "failed",
      code: "audioFailed",
      detail: null,
    });
    for (const bad of [
      { ...failed, code: null },
      { ...failed, code: "canceled" },
      { ...failed, code: "somethingNew" },
      { ...failed, code: "busy" },
      // Codes of an export that a recognition cannot send.
      { ...failed, code: "outputReadOnly" },
      { ...failed, code: "sourceHasNoAudio" },
      { ...failed, code: "frameCountMismatch" },
      { ...failed, code: "invalidPreset" },
      { ...failed, code: "workerFailed", cues: [] },
      { ...failed, code: "workerFailed", lengthSeconds: 1 },
      { ...failed, code: "workerFailed", detail: 3 },
    ]) {
      expect(parseRecognitionEnd(bad, 2)).toBeNull();
    }
  });

  it("reads a canceled end that carries nothing", () => {
    const canceled = { ...FINISHED, ...NO_RESULT, status: "canceled" };
    expect(parseRecognitionEnd(canceled, 2)).toEqual({ status: "canceled" });
    expect(parseRecognitionEnd({ ...canceled, code: "canceled" }, 2)).toBeNull();
    expect(parseRecognitionEnd({ ...canceled, detail: "x" }, 2)).toBeNull();
    expect(parseRecognitionEnd({ ...canceled, cues: [] }, 2)).toBeNull();
    expect(parseRecognitionEnd({ ...canceled, status: "complete" }, 2)).toBeNull();
    const { lengthSeconds: _, ...missing } = canceled;
    expect(parseRecognitionEnd(missing, 2)).toBeNull();
  });

  it("sorts each message by its kind", () => {
    expect(
      parseRecognitionMessage({ type: "progress", doneSeconds: 0, totalSeconds: 1 }, 2),
    ).toEqual({ kind: "progress", progress: { doneSeconds: 0, totalSeconds: 1 } });
    expect(parseRecognitionMessage(FINISHED, 2).kind).toBe("end");
    expect(parseRecognitionMessage(FINISHED, 1)).toEqual({ kind: "invalid" });
    expect(parseRecognitionMessage("garbage", 2)).toEqual({ kind: "invalid" });
  });

  it("reads the reply and the refusals of the start", () => {
    expect(parseRecognitionStarted({ jobId: 4 })).toEqual({ jobId: 4 });
    for (const bad of [
      { jobId: 0 },
      { jobId: -1 },
      { jobId: 1.5 },
      { jobId: 1, x: 1 },
      4,
    ]) {
      expect(parseRecognitionStarted(bad)).toBeNull();
    }
    for (const code of [
      "unsupportedTarget",
      "invalidRequest",
      "busy",
      "superseded",
      "closed",
      "engineUnavailable",
    ]) {
      expect(parseRecognitionStartError({ code })).toEqual({ code, detail: null });
    }
    expect(
      parseRecognitionStartError({ code: "engineUnavailable", detail: "no model" }),
    ).toEqual({ code: "engineUnavailable", detail: "no model" });
    expect(parseRecognitionStartError({ code: "workerFailed" })).toBeNull();
    expect(parseRecognitionStartError({ code: "busy", detail: 1 })).toBeNull();
    expect(parseRecognitionStartError({ code: "busy", extra: 1 })).toBeNull();
    expect(toRecognitionError({ code: "busy" })).toEqual(new RecognitionError("busy"));
    expect(toRecognitionError(new Error("lost")).code).toBe("commandExecutionFailed");
    // `String` throws for an object whose `toString` is not a function.
    expect(toRecognitionError({ toString: null })).toEqual(
      new RecognitionError(
        "commandExecutionFailed",
        "the error cannot be converted to text",
      ),
    );
    const kept = new RecognitionError("closed");
    expect(toRecognitionError(kept)).toBe(kept);
  });
});
