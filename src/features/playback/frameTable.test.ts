import { describe, expect, it } from "vitest";
import {
  isLastFrame,
  mergeFrameStarts,
  realFrameStep,
  staysInFrame,
} from "./frameTable";

/** Half a frame interval at 30 fps, the bound of a target in its frame. */
const HALF_30 = 1 / 60;

/** Frames of 50 ms, as in a stretch of 20 fps in a recording probed at 30 fps. */
const TWENTY_FPS = [10, 10.05, 10.1, 10.15, 10.2];

describe("isLastFrame", () => {
  const table = (start: number | null) => ({
    frameStarts: () => [11.933, 11.967],
    lastFrameStart: () => start,
  });

  it("names the last frame, also when the frame callback rounds its time", () => {
    expect(isLastFrame(table(11.967), 11.967, 2e-6)).toBe(true);
    expect(isLastFrame(table(11.967), 11.967001, 2e-6)).toBe(true);
    expect(isLastFrame(table(11.967), 11.966999, 2e-6)).toBe(true);
  });

  it("does not name a frame one tick of 1/90000 s before or after it", () => {
    const start = 178_300 / 90_000;
    expect(isLastFrame(table(start), 178_300 / 90_000, 2e-6)).toBe(true);
    expect(isLastFrame(table(start), 178_299 / 90_000, 2e-6)).toBe(false);
    expect(isLastFrame(table(start), 178_301 / 90_000, 2e-6)).toBe(false);
  });

  it("names no frame while the table does not know the last one", () => {
    expect(isLastFrame(null, 11.967, 2e-6)).toBe(false);
    expect(isLastFrame({ frameStarts: () => [11.967] }, 11.967, 2e-6)).toBe(false);
    expect(isLastFrame(table(null), 11.967, 2e-6)).toBe(false);
    expect(isLastFrame(table(null), 0, 2e-6)).toBe(false);
  });
});

describe("realFrameStep", () => {
  it("reaches the next and the previous real frame from the frame on screen", () => {
    expect(realFrameStep(TWENTY_FPS, 10.05, 1, HALF_30)).toEqual({
      start: 10.1,
      target: 10.1 + HALF_30,
    });
    expect(realFrameStep(TWENTY_FPS, 10.1, -1, HALF_30)).toEqual({
      start: 10.05,
      target: 10.05 + HALF_30,
    });
    expect(realFrameStep(TWENTY_FPS, 10, 3, HALF_30)?.start).toBe(10.15);
  });

  it("counts from the frame that holds a time inside it, or a time a little before its start", () => {
    expect(realFrameStep(TWENTY_FPS, 10.07, 1, HALF_30)?.start).toBe(10.1);
    // A target of an earlier step lies inside its frame, so a held key goes on frame by frame.
    const first = realFrameStep(TWENTY_FPS, 10, 1, HALF_30);
    expect(realFrameStep(TWENTY_FPS, first?.target ?? 0, 1, HALF_30)?.start).toBe(10.1);
    // A frame start that a float holds a little below its value still names that frame.
    expect(realFrameStep(TWENTY_FPS, 10.1 - 5e-7, 1, HALF_30)?.start).toBe(10.15);
  });

  it("aims halfway to the next frame when that is closer than the bound", () => {
    const starts = [0, 0.02, 0.04];
    expect(realFrameStep(starts, 0, 1, HALF_30)).toEqual({ start: 0.02, target: 0.03 });
  });

  it("keeps a target in front of a hole out of the hole", () => {
    const starts = [0, 0.033, 5];
    expect(realFrameStep(starts, 0, 1, HALF_30)?.target).toBeCloseTo(
      0.033 + HALF_30,
      9,
    );
    expect(realFrameStep(starts, 0.033, 1, HALF_30)?.start).toBe(5);
  });

  it("aims the bound into a last known frame", () => {
    expect(realFrameStep(TWENTY_FPS, 10.15, 1, HALF_30)).toEqual({
      start: 10.2,
      target: 10.2 + HALF_30,
    });
  });

  it("aims half the interval in front of a last known frame when that is shorter", () => {
    // 60 fps frames in a source that the probe gives as 30 fps.
    const starts = [0, 1 / 60, 2 / 60];
    expect(realFrameStep(starts, 1 / 60, 1, HALF_30)?.target).toBeCloseTo(
      2 / 60 + 1 / 120,
      12,
    );
    expect(realFrameStep([5], 5, 0, HALF_30)).toBeNull();
  });

  it("knows no frame outside the table", () => {
    // Past the last frame, before the first frame, and past the data after the last frame.
    expect(realFrameStep(TWENTY_FPS, 10.2, 1, HALF_30)).toBeNull();
    expect(realFrameStep(TWENTY_FPS, 10, -1, HALF_30)).toBeNull();
    expect(realFrameStep(TWENTY_FPS, 9.99, 1, HALF_30)).toBeNull();
    expect(realFrameStep(TWENTY_FPS, 10.3, -1, HALF_30)).toBeNull();
    // Within the interval in front of the last frame, the last frame still holds the time.
    expect(realFrameStep(TWENTY_FPS, 10.24, -1, HALF_30)?.start).toBe(10.15);
    expect(realFrameStep([], 10, 1, HALF_30)).toBeNull();
  });

  it("refuses a step it cannot make", () => {
    expect(realFrameStep(TWENTY_FPS, 10, 0, HALF_30)).toBeNull();
    expect(realFrameStep(TWENTY_FPS, Number.NaN, 1, HALF_30)).toBeNull();
    expect(realFrameStep(TWENTY_FPS, 10, 1.5, HALF_30)).toBeNull();
    expect(realFrameStep(TWENTY_FPS, 10, 1, 0)).toBeNull();
  });
});

describe("staysInFrame", () => {
  const starts = [10, 10.05, 10.1];

  it("stays in the frame of the start position on either side", () => {
    expect(staysInFrame(starts, 10.02, 10.023)).toBe(true);
    expect(staysInFrame(starts, 10.02, 10.017)).toBe(true);
    // A move after a frame start keeps that frame.
    expect(staysInFrame(starts, 10.05, 10.053)).toBe(true);
  });

  it("leaves the frame across a frame start, or within 0.1 ms of one", () => {
    expect(staysInFrame(starts, 10.048, 10.051)).toBe(false);
    expect(staysInFrame(starts, 10.04695, 10.04995)).toBe(false);
    // A move back from a frame start reaches the frame before it.
    expect(staysInFrame(starts, 10.05, 10.047)).toBe(false);
    expect(staysInFrame(starts, 10.05305, 10.05005)).toBe(false);
  });

  it("reads a start position up to 0.1 µs before a frame start as that frame", () => {
    // A target converted on another path than the frame start, such as 64.16 s against
    // 64.16000000000008 s.
    const table = [64.12, 64.16000000000008, 64.2];
    expect(staysInFrame(table, 64.16, 64.163)).toBe(true);
    expect(staysInFrame(table, 64.16, 64.157)).toBe(false);
    // One 90 kHz tick before a frame start is the frame before it.
    expect(staysInFrame(starts, 10.049989, 10.052989)).toBe(false);
    expect(staysInFrame(starts, 10.049989, 10.046989)).toBe(true);
    // So is the aim of a seek to that tick on a clock of 1/720000, 0.6 ticks before the start.
    const aim = 10.05 - 0.6 / 720000;
    expect(staysInFrame(starts, aim, aim + 0.003)).toBe(false);
    expect(staysInFrame(starts, aim, aim - 0.003)).toBe(true);
  });

  it("asks for both ends of the frame when bounded", () => {
    const fast = [10, 10.01, 10.02];
    expect(staysInFrame(fast, 10.005, 10.008, true)).toBe(true);
    expect(staysInFrame(fast, 10.005, 10.002, true)).toBe(true);
    // No frame start after the last frame, and none before the first one.
    expect(staysInFrame(fast, 10.025, 10.028, true)).toBe(false);
    expect(staysInFrame(fast, 10.025, 10.028)).toBe(true);
    expect(staysInFrame(fast, 9.995, 9.992, true)).toBe(false);
  });

  it("stays where no frame start is known, and refuses a time that is not finite", () => {
    expect(staysInFrame([], 10.048, 10.051)).toBe(true);
    expect(staysInFrame(starts, 12, 12.003)).toBe(true);
    expect(staysInFrame(starts, Number.NaN, 10)).toBe(false);
  });
});

describe("mergeFrameStarts", () => {
  it("sorts the starts and leaves out a start that repeats one", () => {
    expect(mergeFrameStarts([0.1, 0.2], [0.166, 0.133, 0.2, 0.20001])).toEqual([
      0.1, 0.133, 0.166, 0.2,
    ]);
    expect(mergeFrameStarts([], [Number.NaN, 0.5])).toEqual([0.5]);
  });
});
