/**
 * The time and the cue of a frame (ADR 091, "The subtitle on the preview" and "The current
 * subtitle").
 */

import { describe, expect, it } from "vitest";
import type { RecognitionCue } from "@/features/speech/recognition";
import type { SpeechRecognitionResult } from "@/features/speech/result";
import type { Pts, Rational } from "@/types/project";
import { cueOfFrame } from "./subtitleCueModel";

const pts = (value: string | number | bigint) => String(value) as Pts;

/** 25 fps: one tick is one frame of 40 ms. */
const FRAMES: Rational = { n: 1, d: 25 };

const cue = (startMs: number, endMs: number, text: string): RecognitionCue => ({
  startMs,
  endMs,
  text,
});

/** The result of a video that starts at `start`, with the time base `videoTimeBase`. */
function resultOf(
  cues: readonly RecognitionCue[],
  start: string | number | bigint = 0,
  videoTimeBase: Rational = FRAMES,
): SpeechRecognitionResult {
  return {
    engine: "funAsrNano",
    language: "en",
    audioKey: "key",
    videoStartPts: pts(start),
    videoTimeBase,
    cues,
  };
}

const textAt = (result: SpeechRecognitionResult, framePts: string | number | bigint) =>
  cueOfFrame(result, pts(framePts))?.text ?? null;

const cueAt = (result: SpeechRecognitionResult, framePts: string | number | bigint) =>
  cueOfFrame(result, pts(framePts))?.cue ?? null;

describe("the time of the frame", () => {
  it("counts from the start PTS of the video", () => {
    const result = resultOf([cue(0, 40, "start"), cue(2000, 2040, "2 s later")], 1000);
    expect(textAt(result, 1000)).toBe("start");
    expect(textAt(result, 1001)).toBeNull();
    expect(textAt(result, 1050)).toBe("2 s later");
  });

  it("counts from a start PTS below 0", () => {
    const result = resultOf([cue(0, 40, "start"), cue(1000, 1040, "text")], -50);
    expect(textAt(result, -50)).toBe("start");
    expect(textAt(result, -26)).toBeNull();
    expect(textAt(result, -25)).toBe("text");
    expect(textAt(result, -24)).toBeNull();
    // The PTS 0 is 2 s after the start.
    expect(textAt(resultOf([cue(2000, 2040, "zero")], -50), 0)).toBe("zero");
  });

  it("gives no subtitle before the start of the video", () => {
    const result = resultOf([cue(0, 1000, "text")], 10);
    expect(textAt(result, 9)).toBeNull();
    expect(textAt(result, 10)).toBe("text");
  });

  it("uses the video time base of the result", () => {
    // Frame 30 is at 1001 ms.
    const result = resultOf([cue(1001, 1002, "text")], 0, { n: 1001, d: 30_000 });
    expect(textAt(result, 29)).toBeNull();
    expect(textAt(result, 30)).toBe("text");
    expect(textAt(result, 31)).toBeNull();
  });

  it("gives no subtitle for a PTS that is not a valid PTS string", () => {
    const result = resultOf([cue(0, 60_000, "text")]);
    expect(textAt(result, "")).toBeNull();
    expect(textAt(result, "110.5")).toBeNull();
  });

  it("has no arithmetic error at any whole millisecond, also at 100 hours", () => {
    // The arithmetic on numbers misses some of these times: 1001 frames of 1/1000 s are
    // 1000.9999999999999 ms.
    expect(1.001 * 1000).toBeLessThan(1001);
    const millisecond: Rational = { n: 1, d: 1000 };
    for (const base of [0, 100 * 3_600_000]) {
      for (let offset = 1; offset <= 5000; offset += 1) {
        const startMs = base + offset;
        const result = resultOf(
          [
            cue(startMs - 1, startMs, "before"),
            cue(startMs, startMs + 1, "at"),
            cue(startMs + 1, startMs + 2, "after"),
          ],
          -7,
          millisecond,
        );
        expect(textAt(result, startMs - 7), String(startMs)).toBe("at");
      }
    }
  });

  it("keeps the cue before for a frame that lies less than a microsecond before the next cue", () => {
    // 1999999.5 microseconds and 2 s, in a time base of 1/2000000.
    const result = resultOf([cue(0, 2000, "before"), cue(2000, 3000, "next")], 0, {
      n: 1,
      d: 2_000_000,
    });
    expect(textAt(result, 3_999_999)).toBe("before");
    expect(textAt(result, 4_000_000)).toBe("next");
  });

  it("does not take a frame a few microseconds before a cue as a frame of the cue", () => {
    // 1/90000 s is 11.1 microseconds, and 90 ticks are 1 ms.
    const result = resultOf([cue(1000, 2000, "text")], 0, { n: 1, d: 90_000 });
    expect(textAt(result, 89_999)).toBeNull();
    expect(textAt(result, 90_000)).toBe("text");
    expect(textAt(result, 179_999)).toBe("text");
    expect(textAt(result, 180_000)).toBeNull();
  });

  it("is exact for PTS values above 2^53, where a number cannot hold each PTS", () => {
    const base = 2n ** 60n;
    expect(Number(base + 1n)).toBe(Number(base));
    const result = resultOf([cue(400, 440, "frame 10")], base);
    expect(textAt(result, base + 9n)).toBeNull();
    expect(textAt(result, base + 10n)).toBe("frame 10");
    expect(textAt(result, base + 11n)).toBeNull();
  });
});

describe("the cue of the frame", () => {
  it("shows on the first frame at or after the start of the cue, and not on the frame at its end", () => {
    const result = resultOf([cue(400, 800, "text")]);
    expect(textAt(result, 9)).toBeNull();
    expect(textAt(result, 10)).toBe("text");
    expect(textAt(result, 19)).toBe("text");
    expect(textAt(result, 20)).toBeNull();
    // A cue 1 ms later starts one frame later and ends one frame later.
    const later = resultOf([cue(401, 801, "text")]);
    expect(textAt(later, 10)).toBeNull();
    expect(textAt(later, 11)).toBe("text");
    expect(textAt(later, 20)).toBe("text");
    expect(textAt(later, 21)).toBeNull();
  });

  it("is none before the first cue, in a gap between two cues, after the last cue, and with no cue", () => {
    const result = resultOf([cue(400, 800, "one"), cue(1200, 1600, "two")]);
    expect(textAt(result, 0)).toBeNull();
    expect(textAt(result, 25)).toBeNull();
    expect(textAt(result, 30)).toBe("two");
    expect(textAt(result, 40)).toBeNull();
    expect(textAt(resultOf([]), 10)).toBeNull();
  });

  it("stays the current cue in the pause after it, until the next cue starts", () => {
    const result = resultOf([cue(400, 800, "one"), cue(1200, 1600, "two")]);
    const cues = [0, 9, 10, 19, 20, 29, 30, 39, 40, 9000].map((frame) =>
      cueAt(result, frame),
    );
    expect(cues).toEqual([null, null, 0, 0, 0, 0, 1, 1, 1, 1]);
    expect(cueOfFrame(result, pts(25))).toEqual({ cue: 0, text: null });
  });

  it("has no current cue before the first cue, before the video and with no cue", () => {
    expect(cueAt(resultOf([cue(0, 400, "one")], 10), 9)).toBeNull();
    expect(cueAt(resultOf([cue(0, 400, "one")], 10), 10)).toBe(0);
    expect(cueAt(resultOf([]), 10)).toBeNull();
    expect(cueAt(resultOf([cue(0, 400, "one")]), "1.5")).toBeNull();
  });

  it("changes from one cue to the next at the time where the two touch", () => {
    const result = resultOf([cue(0, 400, "one"), cue(400, 800, "two")]);
    expect(textAt(result, 9)).toBe("one");
    expect(textAt(result, 10)).toBe("two");
  });

  it("finds each cue of short lists of several lengths, and reads few cues of a long list", () => {
    for (const count of [1, 2, 3, 4, 7, 8, 9]) {
      const cues = Array.from({ length: count }, (_, index) =>
        cue(index * 80, index * 80 + 40, `cue ${index}`),
      );
      const result = resultOf(cues);
      for (let index = 0; index < count; index += 1) {
        expect(textAt(result, index * 2)).toBe(`cue ${index}`);
        expect(textAt(result, index * 2 + 1)).toBeNull();
      }
    }
    let reads = 0;
    const many = Array.from({ length: 50_000 }, (_, index) => ({
      get startMs() {
        reads += 1;
        return index * 40;
      },
      endMs: index * 40 + 40,
      text: `cue ${index}`,
    }));
    expect(textAt(resultOf(many), 43_210)).toBe("cue 43210");
    expect(reads).toBeLessThan(20);
  });
});
