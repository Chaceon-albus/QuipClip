/** The cues of the edited video (ADR 091, "The times of the edited video", steps 1 to 5). */

import { describe, expect, it } from "vitest";
import type { Pts, Rational } from "@/types/project";
import type { RecognitionCue } from "../recognition/types";
import type { SpeechRecognitionResult } from "../result/types";
import { cuesInEditedVideo, editedVideoCues, editedVideoParts } from "./cues";
import type { EditedVideoPart, EditedVideoPiece } from "./types";

const MS: Rational = { n: 1, d: 1000 };

function cue(startMs: number, endMs: number, text: string): RecognitionCue {
  return { startMs, endMs, text };
}

/** A result with `cues`, for a video that starts at `start` in `videoTimeBase`. */
function resultOf(
  cues: readonly RecognitionCue[],
  start = "0",
  videoTimeBase = MS,
): SpeechRecognitionResult {
  return {
    engine: "funAsrNano",
    language: "zh",
    audioKey: "key",
    videoStartPts: start as Pts,
    videoTimeBase,
    cues,
  };
}

function piece(
  sourceId: string,
  inPts: number | string,
  outPts: number | string,
): EditedVideoPiece {
  return { sourceId, inPts: String(inPts) as Pts, outPts: String(outPts) as Pts };
}

/** The parts of `pieces` for a source `A` with `cues`, in milliseconds from the PTS 0. */
const partsOfA = (
  cues: readonly RecognitionCue[],
  ...pieces: readonly EditedVideoPiece[]
) => editedVideoParts(pieces, new Map([["A", resultOf(cues)]]));

/** The text, the first piece with the start, and the last piece with the end, of each part. */
const shortOf = (parts: readonly EditedVideoPart[]) =>
  parts.map((part) => [
    part.text,
    part.firstPiece,
    part.startInPieceMs,
    part.lastPiece,
    part.endInPieceMs,
  ]);

describe("the parts of the cues in the pieces (steps 1 to 3)", () => {
  it("are the cues that overlap a piece, with their times from the In of the piece", () => {
    const cues = [
      cue(0, 1000, "before"),
      cue(1000, 2000, "at the In"),
      cue(2500, 3500, "inside"),
      cue(4000, 5000, "at the Out"),
      cue(5000, 6000, "after"),
    ];
    expect(shortOf(partsOfA(cues, piece("A", 1000, 5000)))).toEqual([
      ["at the In", 0, 0, 0, 1000],
      ["inside", 0, 1500, 0, 2500],
      ["at the Out", 0, 3000, 0, 4000],
    ]);
  });

  it("are cut to the piece at both ends, and one cue can be cut at both", () => {
    const cues = [cue(500, 1500, "first"), cue(2500, 3500, "last")];
    expect(shortOf(partsOfA(cues, piece("A", 1000, 3000)))).toEqual([
      ["first", 0, 0, 0, 500],
      ["last", 0, 1500, 0, 2000],
    ]);
    expect(shortOf(partsOfA([cue(0, 9000, "long")], piece("A", 1000, 3000)))).toEqual([
      ["long", 0, 0, 0, 2000],
    ]);
  });

  it("are one part over several pieces that follow each other", () => {
    const cues = [cue(500, 3600, "long"), cue(3600, 3700, "next")];
    expect(
      shortOf(
        partsOfA(
          cues,
          piece("A", 0, 1000),
          piece("A", 1000, 1100),
          piece("A", 1100, 2000),
          piece("A", 2000, 4000),
        ),
      ),
    ).toEqual([
      ["long", 0, 500, 3, 1600],
      ["next", 3, 1600, 3, 1700],
    ]);
  });

  it("test the length of a joined part, not of its rests in each piece", () => {
    // The join leaves 100 ms on each side, and no cut changed the cue.
    expect(
      shortOf(
        partsOfA(
          [cue(900, 1100, "short")],
          piece("A", 0, 1000),
          piece("A", 1000, 2000),
        ),
      ),
    ).toEqual([["short", 0, 900, 1, 100]]);
    // The In cuts the cue. Its rest has 100 ms in the first piece and 199 ms in the second one.
    const rest = (endMs: number) =>
      partsOfA([cue(500, endMs, "cut")], piece("A", 900, 1000), piece("A", 1000, 2000));
    expect(rest(1199)).toEqual([]);
    expect(shortOf(rest(1200))).toEqual([["cut", 0, 0, 1, 200]]);
  });

  it("are two parts over a join that leaves out or repeats a part of the video", () => {
    const cues = [cue(0, 5000, "long")];
    expect(
      shortOf(partsOfA(cues, piece("A", 0, 1000), piece("A", 1001, 3000))),
    ).toEqual([
      ["long", 0, 0, 0, 1000],
      ["long", 1, 0, 1, 1999],
    ]);
    // The second piece starts before the end of the first one.
    expect(shortOf(partsOfA(cues, piece("A", 0, 1000), piece("A", 999, 3000)))).toEqual(
      [
        ["long", 0, 0, 0, 1000],
        ["long", 1, 0, 1, 2001],
      ],
    );
  });

  it("are two parts for the same range of a video in two segments", () => {
    const cues = [cue(1000, 2000, "one"), cue(2500, 6000, "two")];
    expect(
      shortOf(partsOfA(cues, piece("A", 1000, 3000), piece("A", 1000, 3000))),
    ).toEqual([
      ["one", 0, 0, 0, 1000],
      ["two", 0, 1500, 0, 2000],
      ["one", 1, 0, 1, 1000],
      ["two", 1, 1500, 1, 2000],
    ]);
  });

  it("follow the order of the export, not the order of the video", () => {
    const cues = [cue(0, 1000, "one"), cue(5000, 6000, "two")];
    const parts = partsOfA(cues, piece("A", 5000, 7000), piece("A", 0, 2000));
    expect(shortOf(parts)).toEqual([
      ["two", 0, 0, 0, 1000],
      ["one", 1, 0, 1, 1000],
    ]);
  });

  it("join only on the source of the piece before", () => {
    const results = new Map([
      ["A", resultOf([cue(0, 4000, "a")])],
      ["B", resultOf([cue(0, 4000, "b")])],
    ]);
    // A segment that crosses two clips gives two pieces, and the PTS of one source says nothing
    // about another source.
    expect(
      shortOf(
        editedVideoParts([piece("A", 1000, 2000), piece("B", 2000, 3000)], results),
      ),
    ).toEqual([
      ["a", 0, 0, 0, 1000],
      ["b", 1, 0, 1, 1000],
    ]);
    // A piece of another source is between the two pieces of `A`.
    expect(
      shortOf(
        editedVideoParts(
          [piece("A", 1000, 2000), piece("B", 0, 1000), piece("A", 2000, 3000)],
          results,
        ),
      ),
    ).toEqual([
      ["a", 0, 0, 0, 1000],
      ["b", 1, 0, 1, 1000],
      ["a", 2, 0, 2, 1000],
    ]);
  });

  it("are none for a source with no result", () => {
    const pieces = [piece("B", 0, 1000), piece("A", 0, 1000), piece("B", 1000, 2000)];
    expect(shortOf(partsOfA([cue(0, 1000, "one")], ...pieces))).toEqual([
      ["one", 1, 0, 1, 1000],
    ]);
    expect(editedVideoParts(pieces, new Map())).toEqual([]);
    expect(editedVideoParts([], new Map([["A", resultOf([])]]))).toEqual([]);
  });

  it("do not hold a rest of less than 300 ms, at each end of a piece", () => {
    const cues = [
      cue(0, 1299, "end"),
      cue(1300, 5000, "whole"),
      cue(5701, 9000, "start"),
    ];
    expect(shortOf(partsOfA(cues, piece("A", 1000, 6000)))).toEqual([
      ["whole", 0, 300, 0, 4000],
    ]);
    // A rest of exactly 300 ms stays.
    const exact = [cue(0, 1300, "end"), cue(5700, 9000, "start")];
    expect(shortOf(partsOfA(exact, piece("A", 1000, 6000)))).toEqual([
      ["end", 0, 0, 0, 300],
      ["start", 0, 4700, 0, 5000],
    ]);
  });

  it("hold a cue that no cut changed, also a very short one", () => {
    const cues = [cue(1000, 1001, "at the In"), cue(1999, 2000, "at the Out")];
    expect(shortOf(partsOfA(cues, piece("A", 1000, 2000)))).toEqual([
      ["at the In", 0, 0, 0, 1],
      ["at the Out", 0, 999, 0, 1000],
    ]);
  });

  it("count from the start PTS of the video, which can be below 0", () => {
    const cues = [cue(1000, 2000, "one")];
    for (const start of [-500, 90_000]) {
      expect(
        shortOf(
          editedVideoParts(
            [piece("A", start + 800, start + 3000)],
            new Map([["A", resultOf(cues, String(start))]]),
          ),
        ),
      ).toEqual([["one", 0, 200, 0, 1200]]);
    }
  });

  it("measure the 300 ms exactly in the time base of the video", () => {
    const timeBase = { n: 1, d: 90_000 };
    /** The number of the parts of a cue that ends at 1000 ms, for an In at `inPts`. */
    const count = (inPts: string) =>
      editedVideoParts(
        [piece("A", inPts, "900000")],
        new Map([["A", resultOf([cue(0, 1000, "one")], "0", timeBase)]]),
      ).length;
    // 700 ms is the PTS 63000. One tick later leaves 299.99 ms, which rounds to 300 ms.
    expect(count("63000")).toBe(1);
    expect(count("63001")).toBe(0);
  });

  it("find the overlap exactly for a PTS above 2^53, where a number cannot hold it", () => {
    const start = 2n ** 60n + 1n;
    const at = (ticks: bigint) => String(start + ticks);
    const results = new Map([
      ["A", resultOf([cue(1000, 2000, "one"), cue(2000, 3000, "two")], at(0n))],
    ]);
    expect(
      shortOf(editedVideoParts([piece("A", at(1000n), at(2000n))], results)),
    ).toEqual([["one", 0, 0, 0, 1000]]);
  });

  it("give the time in the piece when it is not a whole number of milliseconds", () => {
    // 1001 ticks of 1001/30000 s are 33400.0333... ms.
    const result = resultOf([cue(34_000, 35_000, "one")], "0", { n: 1001, d: 30_000 });
    const [part] = editedVideoParts([piece("A", 1001, 3000)], new Map([["A", result]]));
    expect(part.startInPieceMs).toBeCloseTo(34_000 - 1_002_001 / 30, 6);
    expect(part.endInPieceMs).toBeCloseTo(35_000 - 1_002_001 / 30, 6);
  });
});

describe("the cues that the edited video has (ADR 095)", () => {
  it("are those with a part after step 3, each one once", () => {
    const cues = [
      cue(0, 1000, "before"),
      cue(1000, 2000, "whole"),
      cue(2000, 3000, "a rest of 299 ms"),
      cue(3000, 4000, "in two segments"),
      cue(9000, 9500, "after"),
    ];
    const pieces = [
      piece("A", 1000, 2299),
      piece("A", 3000, 3500),
      piece("A", 3400, 4000),
    ];
    const results = new Map([["A", resultOf(cues)]]);
    expect([...cuesInEditedVideo(pieces, results)]).toEqual([cues[1], cues[3]]);
    expect(cuesInEditedVideo([], results).size).toBe(0);
    expect(cuesInEditedVideo(pieces, new Map()).size).toBe(0);
  });

  it("do not depend on the texts, so they are the same before and after an edit", () => {
    const cues = [cue(1000, 2000, "one"), cue(2000, 3000, "two")];
    const edited = cues.map((entry) => ({ ...entry, text: "" }));
    const pieces = [piece("A", 1500, 2500)];
    const startsOf = (entries: readonly RecognitionCue[]) =>
      [...cuesInEditedVideo(pieces, new Map([["A", resultOf(entries)]]))].map(
        ({ startMs }) => startMs,
      );
    expect(startsOf(cues)).toEqual([1000, 2000]);
    expect(startsOf(edited)).toEqual(startsOf(cues));
  });
});

describe("the cues with the times of the export (steps 4 and 5)", () => {
  function part(overrides: Partial<EditedVideoPart> = {}): EditedVideoPart {
    return {
      text: "one",
      firstPiece: 0,
      startInPieceMs: 0,
      lastPiece: 0,
      endInPieceMs: 1000,
      ...overrides,
    };
  }

  it("move with the start of the first piece and of the last piece", () => {
    const parts = [
      part({ startInPieceMs: 200, endInPieceMs: 700 }),
      part({ text: "two", startInPieceMs: 800, lastPiece: 2, endInPieceMs: 400 }),
    ];
    expect(editedVideoCues(parts, [0, 1.0213, 2.5])).toEqual([
      { startMs: 200, endMs: 700, text: "one" },
      { startMs: 800, endMs: 2900, text: "two" },
    ]);
  });

  it("round once, after the sum", () => {
    // 1000.4 ms and 0.4 ms are 1000.8 ms. Two rounded terms give 1000 ms.
    const parts = [
      part({ firstPiece: 1, startInPieceMs: 0.4, lastPiece: 1, endInPieceMs: 500 }),
    ];
    expect(editedVideoCues(parts, [0, 1.0004])).toEqual([
      { startMs: 1001, endMs: 1500, text: "one" },
    ]);
  });

  it("end at the start of the next cue at the latest", () => {
    // The first piece is 1000 ms long in the video, and 999.4 ms in the export.
    const parts = [part(), part({ text: "two", firstPiece: 1, lastPiece: 1 })];
    expect(editedVideoCues(parts, [0, 0.9994])).toEqual([
      { startMs: 0, endMs: 999, text: "one" },
      { startMs: 999, endMs: 1999, text: "two" },
    ]);
  });

  it("last at least 1 ms, and move the next cues when they must", () => {
    // Three cues whose starts round to one time.
    const parts = [
      part({ startInPieceMs: 10, endInPieceMs: 10.2 }),
      part({ text: "two", startInPieceMs: 10.2, endInPieceMs: 10.3 }),
      part({ text: "three", startInPieceMs: 10.3, endInPieceMs: 500 }),
    ];
    expect(editedVideoCues(parts, [0])).toEqual([
      { startMs: 10, endMs: 11, text: "one" },
      { startMs: 11, endMs: 12, text: "two" },
      { startMs: 12, endMs: 500, text: "three" },
    ]);
  });

  it("stay in order when the next piece starts before the last cue", () => {
    // The start of a piece is approximate (ADR 085), so it can be before a short cue at the end of
    // the piece before.
    const parts = [
      part({ startInPieceMs: 1000, endInPieceMs: 1002 }),
      part({ text: "two", firstPiece: 1, lastPiece: 1, endInPieceMs: 300 }),
    ];
    expect(editedVideoCues(parts, [0, 0.999])).toEqual([
      { startMs: 1000, endMs: 1001, text: "one" },
      { startMs: 1001, endMs: 1299, text: "two" },
    ]);
  });

  it("are none for no part", () => {
    expect(editedVideoCues([], [0])).toEqual([]);
  });

  it("follow from the pieces and their starts: two clips, a cut and a repeated range", () => {
    const pieces = [
      // A segment that crosses the end of the clip of `A`.
      piece("A", 9000, 10_000),
      piece("B", 0, 180_000),
      // The same end of `A` again, in another segment.
      piece("A", 9000, 10_000),
    ];
    const results = new Map([
      ["A", resultOf([cue(8000, 9200, "cut away"), cue(9400, 10_000, "a")])],
      [
        "B",
        resultOf([cue(0, 1500, "b"), cue(1800, 3000, "cut away")], "0", {
          n: 1,
          d: 90_000,
        }),
      ],
    ]);
    // The first piece is one sample longer than 1 s in the export.
    expect(
      editedVideoCues(editedVideoParts(pieces, results), [0, 1.00002, 3.00002]),
    ).toEqual([
      { startMs: 400, endMs: 1000, text: "a" },
      { startMs: 1000, endMs: 2500, text: "b" },
      { startMs: 3400, endMs: 4000, text: "a" },
    ]);
  });
});
