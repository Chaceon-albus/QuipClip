import { describe, expect, it } from "vitest";
import type { Pts } from "@/types/project";
import { MAX_CUE_TEXT_CHARACTERS } from "../subtitles/text";
import { editSubtitle } from "./edit";
import { numberOfResult, numberOfSubtitles } from "./number";
import type { SpeechRecognitionResult } from "./types";

const CUES = [
  { startMs: 0, endMs: 1000, text: "one" },
  { startMs: 1000, endMs: 2000, text: "two" },
  { startMs: 3000, endMs: 4000, text: "three" },
];

const RESULT: SpeechRecognitionResult = {
  engine: "funAsrNano",
  language: "zh",
  audioKey: "key",
  videoStartPts: "0" as Pts,
  videoTimeBase: { n: 1, d: 1000 },
  cues: CUES,
};

/** The result of an edit that must change something. */
function edited(
  result: SpeechRecognitionResult,
  cue: { startMs: number; endMs: number },
  text: string | null,
): SpeechRecognitionResult {
  const edit = editSubtitle(result, cue, text);
  if (edit.kind !== "edited") {
    throw new Error(`the edit gave ${edit.kind}`);
  }
  return edit.result;
}

describe("editSubtitle (ADR 095)", () => {
  it("changes the text of one cue, and keeps everything else", () => {
    const after = edited(RESULT, CUES[1], "second\nline");
    expect(after).toEqual({
      ...RESULT,
      cues: [CUES[0], { startMs: 1000, endMs: 2000, text: "second\nline" }, CUES[2]],
    });
    // The result before the edit stays as it was, for Undo.
    expect(RESULT.cues).toBe(CUES);
    expect(RESULT.cues[1].text).toBe("two");
  });

  it("finds the first and the last cue", () => {
    expect(edited(RESULT, CUES[0], "x").cues[0].text).toBe("x");
    expect(edited(RESULT, CUES[2], "x").cues[2].text).toBe("x");
  });

  it("deletes the cue with no text, and with a text that is empty when it is clean", () => {
    for (const text of [null, "", " \n\t\n\u3000", "\u0007"]) {
      expect(edited(RESULT, CUES[1], text).cues).toEqual([CUES[0], CUES[2]]);
    }
  });

  it("gives a result with no cue at the deletion of the last one", () => {
    let result = RESULT;
    for (const cue of CUES) {
      result = edited(result, cue, null);
    }
    expect(result).toEqual({ ...RESULT, cues: [] });
    expect(editSubtitle(result, CUES[0], "x")).toEqual({ kind: "gone" });
  });

  it("cleans the text, and changes nothing when the clean text is the same", () => {
    expect(edited(RESULT, CUES[0], "  a\tb \n\n c\u0000 ").cues[0].text).toBe("a b\nc");
    for (const text of ["two", " two ", "\ntwo\n\n"]) {
      expect(editSubtitle(RESULT, CUES[1], text)).toEqual({ kind: "unchanged" });
    }
  });

  it("needs a cue with the same start and the same end", () => {
    for (const cue of [
      { startMs: 1000, endMs: 1999 },
      { startMs: 999, endMs: 2000 },
      { startMs: 2000, endMs: 3000 },
      { startMs: 9000, endMs: 9500 },
    ]) {
      expect(editSubtitle(RESULT, cue, "x")).toEqual({ kind: "gone" });
      expect(editSubtitle(RESULT, cue, null)).toEqual({ kind: "gone" });
    }
    expect(editSubtitle({ ...RESULT, cues: [] }, CUES[0], "x")).toEqual({
      kind: "gone",
    });
  });

  it("refuses a clean text above the limit, and counts the clean text only", () => {
    const longest = "😀".repeat(MAX_CUE_TEXT_CHARACTERS);
    expect(edited(RESULT, CUES[0], `  ${longest}\n\n`).cues[0].text).toBe(longest);
    expect(editSubtitle(RESULT, CUES[0], `${longest}a`)).toEqual({ kind: "tooLong" });
  });

  it("keeps the number of the subtitles, and gives the result a number of its own", () => {
    const first = edited(RESULT, CUES[0], "x");
    const second = edited(first, CUES[1], null);
    expect(numberOfSubtitles(first)).toBe(numberOfSubtitles(RESULT));
    expect(numberOfSubtitles(second)).toBe(numberOfSubtitles(RESULT));
    expect(numberOfResult(second)).not.toBe(numberOfResult(first));
  });
});
