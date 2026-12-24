import { describe, expect, it } from "vitest";
import {
  BACKEND_EXPORT_ERROR_CODES,
  EXPORT_ERROR_CODES,
  EXPORT_STREAMS,
  ExportError,
  type ExportProgressEvent,
  type ExportSubmission,
} from "./types";
import {
  isBackendExportErrorCode,
  isExportErrorCode,
  isExportProgressEvent,
  isExportQueueSnapshot,
  isExportQueueSnapshotRun,
  isExportSubmission,
  isExportStreams,
  normalizeExportError,
  validateExportProgressEvent,
  validateExportQueueSnapshot,
  validateExportSubmission,
} from "./validation";

function createValidSubmission(
  overrides: Partial<ExportSubmission> = {},
): ExportSubmission {
  return {
    runId: "run-export-1",
    queued: false,
    ...overrides,
  };
}

describe("Export Validation & Normalization", () => {
  describe("Type Guards", () => {
    it("validates representative backend error codes and rejects non-backend values", () => {
      expect(isBackendExportErrorCode("invalidPreset")).toBe(true);
      // The START step of the flow raises it, so it is a frontend code (ADR 049).
      expect(isBackendExportErrorCode("presetNotFound")).toBe(false);
      expect(isBackendExportErrorCode("ffmpegProcessFailed")).toBe(true);
      expect(isBackendExportErrorCode("frameCountMismatch")).toBe(true);
      expect(isBackendExportErrorCode("canceled")).toBe(true);

      for (const code of BACKEND_EXPORT_ERROR_CODES) {
        expect(isBackendExportErrorCode(code)).toBe(true);
      }

      expect(isBackendExportErrorCode("dialogFailed")).toBe(false);
      expect(isBackendExportErrorCode("unknown")).toBe(false);
      expect(isBackendExportErrorCode("invalidCode")).toBe(false);
      expect(isBackendExportErrorCode(null)).toBe(false);
      expect(isBackendExportErrorCode(123)).toBe(false);
    });

    it("validates representative export error codes and rejects unrecognized values", () => {
      expect(isExportErrorCode("presetNotFound")).toBe(true);
      expect(isExportErrorCode("dialogFailed")).toBe(true);
      expect(isExportErrorCode("unknown")).toBe(true);

      for (const code of EXPORT_ERROR_CODES) {
        expect(isExportErrorCode(code)).toBe(true);
      }

      expect(isExportErrorCode("notAnErrorCode")).toBe(false);
      expect(isExportErrorCode(null)).toBe(false);
    });

    it("validates isExportSubmission type guard", () => {
      const valid = createValidSubmission();
      expect(isExportSubmission(valid)).toBe(true);

      // The answer says whether the run waits in the queue (ADR 049).
      expect(isExportSubmission({ ...valid, queued: true })).toBe(true);
      expect(isExportSubmission({ runId: "run-export-1" })).toBe(false);
      expect(isExportSubmission({ runId: "run-export-1", queued: "yes" })).toBe(false);

      // An extra field does not make the answer invalid.
      expect(
        isExportSubmission({ ...valid, outputPath: "/media/out.mp4", segmentCount: 2 }),
      ).toBe(true);

      expect(isExportSubmission(null)).toBe(false);
      expect(isExportSubmission(undefined)).toBe(false);
      expect(isExportSubmission("run-export-1")).toBe(false);
      expect(isExportSubmission({})).toBe(false);
      expect(isExportSubmission({ runId: 123 })).toBe(false);
      expect(isExportSubmission({ runId: null })).toBe(false);
      expect(isExportSubmission({ runId: "" })).toBe(false);
    });

    it("validates the stream choice", () => {
      for (const streams of EXPORT_STREAMS) {
        expect(isExportStreams(streams)).toBe(true);
      }
      for (const invalid of ["audio", "VideoOnly", "video_only", "", null, 1, {}]) {
        expect(isExportStreams(invalid)).toBe(false);
      }
    });

    it("validates isExportProgressEvent type guard", () => {
      const startedEvent: ExportProgressEvent = {
        event: "started",
        runId: "run-1",
        outputPath: "/out.mp4",
        segmentCount: 2,
        totalDurationUs: 20_000_000,
      };
      expect(isExportProgressEvent(startedEvent)).toBe(true);

      const publishingEvent: ExportProgressEvent = {
        event: "publishing",
        runId: "run-1",
      };
      expect(isExportProgressEvent(publishingEvent)).toBe(true);
      expect(isExportProgressEvent({ event: "publishing" })).toBe(false);
      expect(isExportProgressEvent({ event: "publishing", runId: 123 })).toBe(false);
      expect(isExportProgressEvent({ event: "publishing", runId: null })).toBe(false);
      expect(isExportProgressEvent({ event: "publishing", runId: undefined })).toBe(
        false,
      );

      expect(isExportProgressEvent(null)).toBe(false);
      expect(isExportProgressEvent({ event: "unknown", runId: "1" })).toBe(false);
      expect(isExportProgressEvent({ event: "finalizing", runId: "1" })).toBe(false);
      expect(isExportProgressEvent({ event: "post-processing", runId: "1" })).toBe(
        false,
      );
      expect(
        isExportProgressEvent({
          event: "progress",
          runId: "run-1",
          frame: 1,
          fps: { n: -60, d: 1 },
        }),
      ).toBe(false);
      expect(
        isExportProgressEvent({
          event: "progress",
          runId: "run-1",
          frame: 0,
          speed: { n: 0, d: 1 },
        }),
      ).toBe(true);
    });
  });

  describe("the preparing event", () => {
    it("accepts a preparing event that names its run", () => {
      expect(isExportProgressEvent({ event: "preparing", runId: "run-2" })).toBe(true);
      expect(isExportProgressEvent({ event: "preparing" })).toBe(false);
      expect(isExportProgressEvent({ event: "preparing", runId: 2 })).toBe(false);
    });
  });

  describe("the progress of the check of the audio (ADR 097)", () => {
    const event = {
      seq: 3,
      event: "preparationProgress",
      runId: "run-1",
      readUs: 40,
      totalUs: 100,
    };

    it("accepts a done part from 0 to the total", () => {
      expect(validateExportProgressEvent(event)).toEqual(event);
      for (const readUs of [0, 99, 100]) {
        expect(isExportProgressEvent({ ...event, readUs })).toBe(true);
      }
      expect(
        isExportProgressEvent({
          ...event,
          readUs: Number.MAX_SAFE_INTEGER,
          totalUs: Number.MAX_SAFE_INTEGER,
        }),
      ).toBe(true);
    });

    it("refuses a total of zero, a done part above the total, and an event with no run", () => {
      expect(isExportProgressEvent({ ...event, readUs: 0, totalUs: 0 })).toBe(false);
      expect(isExportProgressEvent({ ...event, readUs: 101 })).toBe(false);
      expect(isExportProgressEvent({ ...event, runId: undefined })).toBe(false);
    });

    it("refuses a value that is not a whole number of microseconds", () => {
      const unsafe = Number.MAX_SAFE_INTEGER + 1;
      for (const bad of [-1, 1.5, Number.NaN, Infinity, "40", null, undefined]) {
        expect(isExportProgressEvent({ ...event, readUs: bad })).toBe(false);
        expect(isExportProgressEvent({ ...event, totalUs: bad })).toBe(false);
      }
      expect(isExportProgressEvent({ ...event, totalUs: unsafe })).toBe(false);
      expect(isExportProgressEvent({ ...event, totalUs: 100.5 })).toBe(false);
    });
  });

  describe("the sequence number of an event", () => {
    it("accepts an event with a non-negative safe integer seq, and one without seq", () => {
      expect(
        isExportProgressEvent({ seq: 7, event: "preparing", runId: "run-1" }),
      ).toBe(true);
      expect(
        isExportProgressEvent({ seq: 0, event: "publishing", runId: "run-1" }),
      ).toBe(true);
      expect(
        isExportProgressEvent({
          seq: Number.MAX_SAFE_INTEGER,
          event: "failed",
          runId: "run-1",
          code: "canceled",
        }),
      ).toBe(true);
      expect(isExportProgressEvent({ event: "preparing", runId: "run-1" })).toBe(true);
    });

    it("refuses a seq that is not a non-negative safe integer", () => {
      for (const seq of [-1, 1.5, Number.MAX_SAFE_INTEGER + 1, Number.NaN, "7", null]) {
        expect(isExportProgressEvent({ seq, event: "preparing", runId: "run-1" })).toBe(
          false,
        );
      }
    });

    it("keeps the seq in the validated event", () => {
      const event = { seq: 12, event: "publishing", runId: "run-1" };
      expect(validateExportProgressEvent(event)).toEqual(event);
    });
  });

  describe("the export queue snapshot", () => {
    const waiting = {
      runId: "run-3",
      outputPath: "/out/c.mp4",
      presetName: "Fast",
      segmentCount: 1,
      streams: "videoOnly",
      phase: "waiting",
    };
    const failed = {
      runId: "run-1",
      outputPath: "/out/a.mp4",
      presetName: "Fast",
      segmentCount: 2,
      streams: "videoAndAudio",
      phase: "failed",
      error: { code: "ffmpegProcessFailed", detail: "tail", exitCode: 1 },
      endOrder: 1,
    };
    const running = {
      runId: "run-2",
      outputPath: "/out/b.mp4",
      presetName: "Slow",
      segmentCount: 3,
      streams: "audioOnly",
      phase: "running",
      frame: 12,
      expectedFrames: 40,
      elapsedMs: 2500,
    };
    const good = { seq: 4, runs: [failed, running, waiting] };

    it("accepts a good snapshot, and an empty one", () => {
      expect(isExportQueueSnapshot(good)).toBe(true);
      expect(validateExportQueueSnapshot(good)).toEqual(good);
      expect(isExportQueueSnapshot({ seq: 0, runs: [] })).toBe(true);
      for (const phase of ["preparing", "publishing"]) {
        expect(isExportQueueSnapshotRun({ ...waiting, phase })).toBe(true);
      }
      expect(isExportQueueSnapshotRun({ ...failed, phase: "canceled" })).toBe(true);
      const { error: _error, ...finished } = failed;
      expect(isExportQueueSnapshotRun({ ...finished, phase: "finished" })).toBe(true);
    });

    it("refuses an unknown phase and a run without its id", () => {
      for (const phase of ["queued", "Waiting", "", 3, undefined]) {
        expect(isExportQueueSnapshotRun({ ...waiting, phase })).toBe(false);
      }
      const { runId: _runId, ...withoutId } = waiting;
      expect(isExportQueueSnapshotRun(withoutId)).toBe(false);
      expect(isExportQueueSnapshotRun({ ...waiting, runId: "" })).toBe(false);
      expect(isExportQueueSnapshotRun({ ...waiting, streams: "both" })).toBe(false);
      expect(isExportQueueSnapshotRun({ ...waiting, presetName: null })).toBe(false);
      expect(
        isExportQueueSnapshot({ seq: 1, runs: [{ ...waiting, phase: "queued" }] }),
      ).toBe(false);
    });

    it("refuses negative and unsafe numbers", () => {
      const bad = [-1, 1.5, Number.MAX_SAFE_INTEGER + 1, Number.NaN, "5"];
      for (const value of bad) {
        expect(isExportQueueSnapshot({ seq: value, runs: [] })).toBe(false);
        expect(isExportQueueSnapshotRun({ ...running, frame: value })).toBe(false);
        expect(isExportQueueSnapshotRun({ ...running, expectedFrames: value })).toBe(
          false,
        );
        expect(isExportQueueSnapshotRun({ ...running, elapsedMs: value })).toBe(false);
        expect(isExportQueueSnapshotRun({ ...failed, endOrder: value })).toBe(false);
        expect(isExportQueueSnapshotRun({ ...waiting, segmentCount: value })).toBe(
          false,
        );
      }
      expect(isExportQueueSnapshotRun({ ...failed, endOrder: 0 })).toBe(false);
    });

    it("refuses a run that breaks the rules of the backend", () => {
      // Only an ended run has an end order, and it has no elapsed time.
      expect(isExportQueueSnapshotRun({ ...waiting, endOrder: 1 })).toBe(false);
      expect(isExportQueueSnapshotRun({ ...failed, elapsedMs: 10 })).toBe(false);
      const { endOrder: _endOrder, ...withoutOrder } = failed;
      expect(isExportQueueSnapshotRun(withoutOrder)).toBe(false);
      // Only a run that failed or was canceled has an error, with a known code.
      const { error: _error, ...withoutError } = failed;
      expect(isExportQueueSnapshotRun(withoutError)).toBe(false);
      expect(isExportQueueSnapshotRun({ ...running, error: failed.error })).toBe(false);
      expect(isExportQueueSnapshotRun({ ...failed, error: { code: "nope" } })).toBe(
        false,
      );
      expect(
        isExportQueueSnapshotRun({
          ...failed,
          error: { code: "canceled", exitCode: 2 ** 40 },
        }),
      ).toBe(false);
    });

    it("throws a TypeError for a payload that is not a snapshot", () => {
      expect(() => validateExportQueueSnapshot(null)).toThrow(TypeError);
      expect(() => validateExportQueueSnapshot({ seq: 1 })).toThrow(TypeError);
      expect(() => validateExportQueueSnapshot({ seq: 1, runs: [null] })).toThrow(
        TypeError,
      );
    });
  });

  describe("validateExportSubmission", () => {
    it("accepts a valid ExportSubmission payload", () => {
      const submission = createValidSubmission({ runId: "run-1" });
      expect(validateExportSubmission(submission)).toEqual(submission);
    });

    it("throws TypeError for invalid submission payloads", () => {
      expect(() => validateExportSubmission(null)).toThrow(TypeError);
      expect(() => validateExportSubmission({})).toThrow(TypeError);
      expect(() => validateExportSubmission({ runId: "" })).toThrow(TypeError);
      expect(() => validateExportSubmission({ runId: 1 })).toThrow(TypeError);
    });
  });

  describe("validateExportProgressEvent", () => {
    it("accepts valid 'started' event with and without expectedFrames", () => {
      const minimalStarted: ExportProgressEvent = {
        event: "started",
        runId: "run-1",
        outputPath: "/tmp/out.mp4",
        segmentCount: 1,
        totalDurationUs: 5_000_000,
      };
      expect(validateExportProgressEvent(minimalStarted)).toEqual(minimalStarted);

      const fullStarted: ExportProgressEvent = {
        ...minimalStarted,
        expectedFrames: 300,
      };
      expect(validateExportProgressEvent(fullStarted)).toEqual(fullStarted);
    });

    it("accepts valid 'progress' event with and without optional fields", () => {
      const minimalProgress: ExportProgressEvent = {
        event: "progress",
        runId: "run-1",
        frame: 120,
      };
      expect(validateExportProgressEvent(minimalProgress)).toEqual(minimalProgress);

      const fullProgress: ExportProgressEvent = {
        event: "progress",
        runId: "run-1",
        frame: 150,
        expectedFrames: 300,
        fps: { n: 60, d: 1 },
        speed: { n: 15, d: 10 },
        totalSize: 1024 * 1024,
      };
      expect(validateExportProgressEvent(fullProgress)).toEqual(fullProgress);

      const zeroSpeedProgress: ExportProgressEvent = {
        event: "progress",
        runId: "run-1",
        frame: 0,
        speed: { n: 0, d: 1 },
      };
      expect(validateExportProgressEvent(zeroSpeedProgress)).toEqual(zeroSpeedProgress);
    });

    it("accepts valid 'publishing' event", () => {
      const publishing: ExportProgressEvent = {
        event: "publishing",
        runId: "run-1",
      };
      expect(validateExportProgressEvent(publishing)).toEqual(publishing);
    });

    it("accepts valid 'finished' event", () => {
      const finished: ExportProgressEvent = {
        event: "finished",
        runId: "run-1",
        outputPath: "/tmp/out.mp4",
        frames: 300,
      };
      expect(validateExportProgressEvent(finished)).toEqual(finished);
    });

    it("accepts valid 'failed' event with and without optional fields", () => {
      const minimalFailed: ExportProgressEvent = {
        event: "failed",
        runId: "run-1",
        code: "ffmpegSpawnFailed",
      };
      expect(validateExportProgressEvent(minimalFailed)).toEqual(minimalFailed);

      const fullFailed: ExportProgressEvent = {
        event: "failed",
        runId: "run-1",
        code: "ffmpegProcessFailed",
        detail: "Segmentation fault in libx264",
        exitCode: 139,
        encoder: "libx264",
      };
      expect(validateExportProgressEvent(fullFailed)).toEqual(fullFailed);
    });

    it("accepts the two named durations of a failed audio check, and only whole microseconds", () => {
      const mismatch: ExportProgressEvent = {
        event: "failed",
        runId: "run-1",
        code: "audioDurationMismatch",
        detail: "stderr tail",
        measuredDurationUs: 9_500_000,
        expectedDurationUs: 10_000_000,
      };
      expect(validateExportProgressEvent(mismatch)).toEqual(mismatch);

      // ffprobe can report no duration at all, and the event then carries the expected one only.
      const unmeasured: ExportProgressEvent = {
        event: "failed",
        runId: "run-1",
        code: "audioDurationMismatch",
        expectedDurationUs: 10_000_000,
      };
      expect(validateExportProgressEvent(unmeasured)).toEqual(unmeasured);

      for (const field of ["measuredDurationUs", "expectedDurationUs"]) {
        for (const invalid of [
          -1,
          1.5,
          "10000000",
          null,
          Number.MAX_SAFE_INTEGER + 1,
        ]) {
          expect(
            isExportProgressEvent({ ...mismatch, [field]: invalid }),
            `${field}: ${String(invalid)}`,
          ).toBe(false);
        }
      }

      for (const code of ["sourceHasNoAudio", "outputStreamsMismatch"]) {
        expect(isExportProgressEvent({ event: "failed", runId: "run-1", code })).toBe(
          true,
        );
      }
    });

    it("rejects event when runId is missing or non-string", () => {
      expect(() =>
        validateExportProgressEvent({
          event: "started",
          outputPath: "/out.mp4",
          segmentCount: 1,
          totalDurationUs: 1000,
        }),
      ).toThrow(TypeError);

      expect(() =>
        validateExportProgressEvent({
          event: "progress",
          runId: 123,
          frame: 10,
        }),
      ).toThrow(TypeError);

      expect(() =>
        validateExportProgressEvent({
          event: "publishing",
        }),
      ).toThrow(TypeError);

      expect(() =>
        validateExportProgressEvent({
          event: "publishing",
          runId: 123,
        }),
      ).toThrow(TypeError);
    });

    it("rejects event when tag is non-string or unknown", () => {
      expect(() =>
        validateExportProgressEvent({
          event: 42,
          runId: "r",
        }),
      ).toThrow(TypeError);

      expect(() =>
        validateExportProgressEvent({
          event: "unknownTag",
          runId: "run-1",
        }),
      ).toThrow(TypeError);

      expect(() =>
        validateExportProgressEvent({
          event: "finalizing",
          runId: "run-1",
        }),
      ).toThrow(TypeError);

      expect(() =>
        validateExportProgressEvent({
          event: "post-processing",
          runId: "run-1",
        }),
      ).toThrow(TypeError);
    });

    it("rejects 'failed' event with frontend-only or unknown error code", () => {
      expect(() =>
        validateExportProgressEvent({
          event: "failed",
          runId: "run-1",
          code: "unknown",
        }),
      ).toThrow(TypeError);

      expect(() =>
        validateExportProgressEvent({
          event: "failed",
          runId: "run-1",
          code: "dialogFailed",
        }),
      ).toThrow(TypeError);

      expect(() =>
        validateExportProgressEvent({
          event: "failed",
          runId: "run-1",
          code: "nonExistentCode",
        }),
      ).toThrow(TypeError);
    });

    it("rejects malformed 'started' events with invalid fields", () => {
      // segmentCount must be positive u32 (0 is invalid)
      expect(() =>
        validateExportProgressEvent({
          event: "started",
          runId: "r",
          outputPath: "/o",
          segmentCount: 0,
          totalDurationUs: 1,
        }),
      ).toThrow(TypeError);

      // outputPath must be string
      expect(() =>
        validateExportProgressEvent({
          event: "started",
          runId: "r",
          outputPath: 123,
          segmentCount: 1,
          totalDurationUs: 1,
        }),
      ).toThrow(TypeError);

      // totalDurationUs must be non-negative
      expect(() =>
        validateExportProgressEvent({
          event: "started",
          runId: "r",
          outputPath: "/o",
          segmentCount: 1,
          totalDurationUs: -5,
        }),
      ).toThrow(TypeError);

      // totalDurationUs must be a safe integer
      expect(() =>
        validateExportProgressEvent({
          event: "started",
          runId: "r",
          outputPath: "/o",
          segmentCount: 1,
          totalDurationUs: 1.5,
        }),
      ).toThrow(TypeError);

      // expectedFrames must be non-negative u32 when present
      expect(() =>
        validateExportProgressEvent({
          event: "started",
          runId: "r",
          outputPath: "/o",
          segmentCount: 1,
          totalDurationUs: 1,
          expectedFrames: -1,
        }),
      ).toThrow(TypeError);
    });

    it("rejects malformed 'finished' events with invalid or missing frames", () => {
      // no frames key at all
      expect(() =>
        validateExportProgressEvent({
          event: "finished",
          runId: "r",
          outputPath: "/o",
          durationUs: 1,
        }),
      ).toThrow(TypeError);

      expect(() =>
        validateExportProgressEvent({
          event: "finished",
          runId: "r",
          outputPath: "/o",
        }),
      ).toThrow(TypeError);

      // frames must be non-negative u32
      expect(() =>
        validateExportProgressEvent({
          event: "finished",
          runId: "r",
          outputPath: "/o",
          durationUs: 1,
          frames: -1,
        }),
      ).toThrow(TypeError);

      expect(() =>
        validateExportProgressEvent({
          event: "finished",
          runId: "r",
          outputPath: "/o",
          frames: -1,
        }),
      ).toThrow(TypeError);

      // frames must be safe integer u32
      expect(() =>
        validateExportProgressEvent({
          event: "finished",
          runId: "r",
          outputPath: "/o",
          frames: 1.5,
        }),
      ).toThrow(TypeError);

      // outputPath must be string
      expect(() =>
        validateExportProgressEvent({
          event: "finished",
          runId: "r",
          outputPath: 123,
          frames: 100,
        }),
      ).toThrow(TypeError);
    });

    it("rejects malformed 'failed' events with non-string detail, encoder, or out-of-range exitCode", () => {
      // detail must be string when present
      expect(() =>
        validateExportProgressEvent({
          event: "failed",
          runId: "r",
          code: "canceled",
          detail: { a: 1 },
        }),
      ).toThrow(TypeError);

      // encoder must be string when present
      expect(() =>
        validateExportProgressEvent({
          event: "failed",
          runId: "r",
          code: "canceled",
          encoder: 42,
        }),
      ).toThrow(TypeError);

      // exitCode must be i32 when present
      expect(() =>
        validateExportProgressEvent({
          event: "failed",
          runId: "run-1",
          code: "ffmpegProcessFailed",
          exitCode: 2_147_483_648,
        }),
      ).toThrow(TypeError);
    });

    it("rejects malformed 'progress' events with invalid speed, expectedFrames, totalSize, or frame", () => {
      // speed must be non-negative rational (n >= 0, d > 0)
      expect(() =>
        validateExportProgressEvent({
          event: "progress",
          runId: "r",
          frame: 1,
          speed: { n: -1, d: 1 },
        }),
      ).toThrow(TypeError);

      expect(() =>
        validateExportProgressEvent({
          event: "progress",
          runId: "r",
          frame: 1,
          speed: 42,
        }),
      ).toThrow(TypeError);

      // expectedFrames must be non-negative u32 when present
      expect(() =>
        validateExportProgressEvent({
          event: "progress",
          runId: "r",
          frame: 1,
          expectedFrames: -1,
        }),
      ).toThrow(TypeError);

      expect(() =>
        validateExportProgressEvent({
          event: "progress",
          runId: "r",
          frame: 1,
          expectedFrames: 1.5,
        }),
      ).toThrow(TypeError);

      // totalSize must be non-negative safe integer when present
      expect(() =>
        validateExportProgressEvent({
          event: "progress",
          runId: "r",
          frame: 1,
          totalSize: -1,
        }),
      ).toThrow(TypeError);

      expect(() =>
        validateExportProgressEvent({
          event: "progress",
          runId: "r",
          frame: 1,
          totalSize: 1024.5,
        }),
      ).toThrow(TypeError);

      // frame must be non-negative u32
      expect(() =>
        validateExportProgressEvent({
          event: "progress",
          runId: "r",
          frame: -1,
        }),
      ).toThrow(TypeError);

      expect(() =>
        validateExportProgressEvent({
          event: "progress",
          runId: "r",
          frame: 1.5,
        }),
      ).toThrow(TypeError);
    });

    it("rejects rational fields violating rational fraction constraints or positive/non-negative rules", () => {
      // fps: non-number n
      expect(() =>
        validateExportProgressEvent({
          event: "progress",
          runId: "run-1",
          frame: 10,
          fps: { n: "30", d: 1 },
        }),
      ).toThrow(TypeError);

      // fps: non-integer n
      expect(() =>
        validateExportProgressEvent({
          event: "progress",
          runId: "run-1",
          frame: 10,
          fps: { n: 30.5, d: 1 },
        }),
      ).toThrow(TypeError);

      // fps: non-number d
      expect(() =>
        validateExportProgressEvent({
          event: "progress",
          runId: "run-1",
          frame: 10,
          fps: { n: 30, d: "1" },
        }),
      ).toThrow(TypeError);

      // fps: non-integer d
      expect(() =>
        validateExportProgressEvent({
          event: "progress",
          runId: "run-1",
          frame: 10,
          fps: { n: 30, d: 1.5 },
        }),
      ).toThrow(TypeError);

      // fps: denominator zero (d > 0 required)
      expect(() =>
        validateExportProgressEvent({
          event: "progress",
          runId: "run-1",
          frame: 10,
          fps: { n: 30, d: 0 },
        }),
      ).toThrow(TypeError);

      // fps: denominator negative (d > 0 required)
      expect(() =>
        validateExportProgressEvent({
          event: "progress",
          runId: "run-1",
          frame: 10,
          fps: { n: 30, d: -1 },
        }),
      ).toThrow(TypeError);

      // fps: null is not an object
      expect(() =>
        validateExportProgressEvent({
          event: "progress",
          runId: "run-1",
          frame: 10,
          fps: null,
        }),
      ).toThrow(TypeError);

      // fps: negative frame rate (must be strictly positive, not merely signed)
      expect(() =>
        validateExportProgressEvent({
          event: "progress",
          runId: "run-1",
          frame: 10,
          fps: { n: -60, d: 1 },
        }),
      ).toThrow(TypeError);

      // fps: zero frame rate (must be strictly positive)
      expect(() =>
        validateExportProgressEvent({
          event: "progress",
          runId: "run-1",
          frame: 10,
          fps: { n: 0, d: 1 },
        }),
      ).toThrow(TypeError);
    });
  });

  describe("normalizeExportError", () => {
    it("returns the exact same instance if already an ExportError", () => {
      const existing = new ExportError({
        code: "presetNotFound",
        detail: "Custom preset missing",
      });
      expect(normalizeExportError(existing)).toBe(existing);
    });

    it("preserves a backend code with detail, exitCode, and encoder", () => {
      const raw = {
        code: "ffmpegProcessFailed",
        detail: "Diagnostic info for ffmpegProcessFailed",
        exitCode: 1,
        encoder: "h264_videotoolbox",
      };

      const normalized = normalizeExportError(raw);

      expect(normalized).toBeInstanceOf(ExportError);
      expect(normalized.code).toBe("ffmpegProcessFailed");
      expect(normalized.detail).toBe("Diagnostic info for ffmpegProcessFailed");
      expect(normalized.exitCode).toBe(1);
      expect(normalized.encoder).toBe("h264_videotoolbox");
    });

    it("normalizes an object with a known code and preserves detail", () => {
      const normalized = normalizeExportError({
        code: "invalidSegment",
        detail: "inPts is after outPts",
      });
      expect(normalized.code).toBe("invalidSegment");
      expect(normalized.detail).toBe("inPts is after outPts");
    });

    it("normalizes an object with an unknown code to code 'unknown'", () => {
      const normalized = normalizeExportError({
        code: "somethingTotallyUnexpected",
        detail: "Crash log info",
      });
      expect(normalized.code).toBe("unknown");
      expect(normalized.detail).toBe("Crash log info");
    });

    it("normalizes plain Error instances to code 'unknown' without leaking local message into detail", () => {
      const err = new Error("boom");
      const normalized = normalizeExportError(err);
      expect(normalized.code).toBe("unknown");
      expect(normalized.detail).toBeUndefined();
      expect("detail" in normalized).toBe(false);
    });

    it("normalizes a non-empty string to code 'unknown' with string as detail", () => {
      const normalized = normalizeExportError("Pipe broken abruptly");
      expect(normalized.code).toBe("unknown");
      expect(normalized.detail).toBe("Pipe broken abruptly");
    });

    it("normalizes null, undefined, numbers, and empty strings to code 'unknown' with no detail", () => {
      expect(normalizeExportError(null).code).toBe("unknown");
      expect(normalizeExportError(null).detail).toBeUndefined();

      expect(normalizeExportError(undefined).code).toBe("unknown");
      expect(normalizeExportError(undefined).detail).toBeUndefined();

      expect(normalizeExportError(42).code).toBe("unknown");
      expect(normalizeExportError(42).detail).toBeUndefined();

      expect(normalizeExportError("").code).toBe("unknown");
      expect(normalizeExportError("").detail).toBeUndefined();
    });

    it("preserves exitCode ONLY when within Rust i32 bounds", () => {
      expect(
        normalizeExportError({
          code: "ffmpegProcessFailed",
          exitCode: 0,
        }).exitCode,
      ).toBe(0);

      expect(
        normalizeExportError({
          code: "ffmpegProcessFailed",
          exitCode: 2_147_483_647,
        }).exitCode,
      ).toBe(2_147_483_647);

      expect(
        normalizeExportError({
          code: "ffmpegProcessFailed",
          exitCode: 2_147_483_648,
        }).exitCode,
      ).toBeUndefined();
    });

    it("preserves encoder ONLY when it is a string", () => {
      expect(
        normalizeExportError({
          code: "encoderUnavailable",
          encoder: "hevc_videotoolbox",
        }).encoder,
      ).toBe("hevc_videotoolbox");

      expect(
        normalizeExportError({
          code: "encoderUnavailable",
          encoder: 123,
        }).encoder,
      ).toBeUndefined();
    });

    it("preserves the two durations ONLY when each is a whole number of microseconds", () => {
      const normalized = normalizeExportError({
        code: "audioDurationMismatch",
        measuredDurationUs: 9_500_000,
        expectedDurationUs: 10_000_000,
      });
      expect(normalized.code).toBe("audioDurationMismatch");
      expect(normalized.measuredDurationUs).toBe(9_500_000);
      expect(normalized.expectedDurationUs).toBe(10_000_000);

      const malformed = normalizeExportError({
        code: "audioDurationMismatch",
        measuredDurationUs: -1,
        expectedDurationUs: "10000000",
      });
      expect("measuredDurationUs" in malformed).toBe(false);
      expect("expectedDurationUs" in malformed).toBe(false);
    });
  });
});
