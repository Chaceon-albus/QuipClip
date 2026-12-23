import { describe, expect, it } from "vitest";
import type { Pts } from "@/types/project";
import { numberOfResult } from "./number";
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
