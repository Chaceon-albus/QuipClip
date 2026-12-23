import { describe, expect, it } from "vitest";
import { parseSubtitleCues } from "./cues";

const ONE = { startMs: 0, endMs: 1000, text: "one" };
const TWO = { startMs: 1000, endMs: 1001, text: "two\nlines" };

describe("parseSubtitleCues (ADR 094)", () => {
  it("takes cues in the order of their starts that do not overlap", () => {
    expect(parseSubtitleCues([ONE, TWO])).toEqual([ONE, TWO]);
    // The first cue can start after 0.
    expect(parseSubtitleCues([TWO])).toEqual([TWO]);
  });

  it("refuses each other value", () => {
    for (const value of [
      null,
      undefined,
      {},
      // A list with no cue is no subtitles.
      [],
      [null],
      [{ ...ONE, startMs: -1 }],
      [{ ...ONE, endMs: 0 }],
      [{ ...ONE, endMs: 0.5 }],
      [{ ...ONE, text: "" }],
      [{ startMs: 0, endMs: 1 }],
      // An overlap, and another order.
      [ONE, { ...TWO, startMs: 999 }],
      [TWO, ONE],
    ]) {
      expect(parseSubtitleCues(value), JSON.stringify(value)).toBeNull();
    }
  });
});
