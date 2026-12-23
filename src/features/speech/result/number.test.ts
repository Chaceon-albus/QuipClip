import { describe, expect, it } from "vitest";
import type { Pts } from "@/types/project";
import { keepNumberOfSubtitles, numberOfResult, numberOfSubtitles } from "./number";
import type { SpeechRecognitionResult } from "./types";

const RESULT: SpeechRecognitionResult = {
  engine: null,
  language: null,
  audioKey: "key",
  videoStartPts: "0" as Pts,
  videoTimeBase: { n: 1, d: 1000 },
  cues: [{ startMs: 0, endMs: 1000, text: "one" }],
};

describe("numberOfResult (ADR 094)", () => {
  it("names one object, and gives another object another number", () => {
    // The import of one file two times gives equal results.
    const same = { ...RESULT };
    const first = numberOfResult(RESULT);
    const second = numberOfResult(same);
    expect(second).not.toBe(first);
    expect(numberOfResult(RESULT)).toBe(first);
    expect(numberOfResult(same)).toBe(second);
    for (const number of [first, second]) {
      expect(Number.isSafeInteger(number) && number > 0).toBe(true);
    }
  });
});

describe("numberOfSubtitles (ADR 095)", () => {
  it("stays through a chain of edits, while each result has its own number", () => {
    const recognized = { ...RESULT };
    const first = { ...RESULT };
    const second = { ...RESULT };
    keepNumberOfSubtitles(first, recognized);
    keepNumberOfSubtitles(second, first);
    const subtitles = numberOfSubtitles(recognized);
    expect(numberOfSubtitles(first)).toBe(subtitles);
    expect(numberOfSubtitles(second)).toBe(subtitles);
    expect(new Set([recognized, first, second].map(numberOfResult)).size).toBe(3);
    expect(numberOfSubtitles(second)).toBe(subtitles);
  });

  it("is another one for each recognition and each import, also with the same cues", () => {
    const one = { ...RESULT };
    const other = { ...RESULT };
    const edited = { ...RESULT };
    keepNumberOfSubtitles(edited, one);
    // The two kinds of numbers share one count, so no edit can meet the number of another result.
    const numbers = [
      numberOfSubtitles(one),
      numberOfResult(edited),
      numberOfSubtitles(other),
    ];
    expect(new Set(numbers).size).toBe(3);
    for (const number of numbers) {
      expect(Number.isSafeInteger(number) && number > 0).toBe(true);
    }
  });
});
