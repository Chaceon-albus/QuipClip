/** The piece, the time and the cue of a frame (ADR 085, "The subtitle on the preview"). */

import { describe, expect, it } from "vitest";
import type { ProgramPiece } from "@/features/sequence/programParts";
import type { RecognitionCue } from "@/features/speech/recognition";
import type {
  RecognitionResultPiece,
  SpeechRecognitionResult,
} from "@/features/speech/result";
import type { Pts, Rational } from "@/types/project";
import { subtitleTextOfFrame, type SubtitleCueInput } from "./subtitleCueModel";

const pts = (value: string | number | bigint) => String(value) as Pts;

/** 25 fps: one tick is one frame of 40 ms. */
const FRAMES: Rational = { n: 1, d: 25 };

/** A piece of the segment `s1` on the clip `a1` of the source `A`, unless `more` says else. */
function piece(
  inPts: string | number | bigint,
  outPts: string | number | bigint,
  startSeconds: number,
  more: Partial<RecognitionResultPiece> = {},
): RecognitionResultPiece {
  return {
    segmentId: "s1",
    clipId: "a1",
    sourceId: "A",
    inPts: pts(inPts),
    outPts: pts(outPts),
    videoTimeBase: FRAMES,
    startSeconds,
    // The rules do not read the end of a piece in the audio.
    endSeconds: startSeconds,
    ...more,
  };
}

const cue = (startMs: number, endMs: number, text: string): RecognitionCue => ({
  startMs,
  endMs,
  text,
});

function resultOf(
  pieces: readonly RecognitionResultPiece[],
  cues: readonly RecognitionCue[],
): SpeechRecognitionResult {
  return { engine: "funAsrNano", language: "en", audioKey: "key", pieces, cues };
}

/** The piece of the program with the fields of `entry`, at `position`. */
function programPiece(
  entry: RecognitionResultPiece,
  position: number,
  more: Partial<ProgramPiece> = {},
): ProgramPiece {
  const { segmentId, clipId, sourceId, inPts, outPts } = entry;
  return { segmentId, clipId, sourceId, inPts, outPts, position, ...more };
}

/** The text at `framePts` of `A`, with no program play and a current result by default. */
function textAt(
  result: SpeechRecognitionResult,
  framePts: string | number | bigint,
  more: Partial<Omit<SubtitleCueInput, "result" | "frame">> & {
    readonly sourceId?: string;
  } = {},
): string | null {
  const { sourceId = "A", ...rest } = more;
  return subtitleTextOfFrame({
    result,
    frame: { sourceId, pts: pts(framePts) },
    programPiece: null,
    isCurrent: true,
    ...rest,
  });
}

describe("the piece of the frame with no program play", () => {
  // Two pieces read the frames 100 to 149 of A: the audio of the export holds them two times.
  const result = resultOf(
    [
      piece(100, 200, 0),
      piece(0, 50, 4, { segmentId: "s2", clipId: "b1", sourceId: "B" }),
      piece(50, 150, 6, { segmentId: "s3" }),
    ],
    [cue(0, 2000, "first"), cue(4000, 6000, "of B"), cue(6000, 10_000, "third")],
  );

  it("is the first piece in the export order that has the source and holds the PTS", () => {
    expect(textAt(result, 110)).toBe("first");
    // Frame 60 is only in the third piece.
    expect(textAt(result, 60)).toBe("third");
    expect(textAt(result, 10, { sourceId: "B" })).toBe("of B");
  });

  it("is no piece for a PTS or a source that no piece has", () => {
    expect(textAt(result, 49)).toBeNull();
    expect(textAt(result, 200)).toBeNull();
    expect(textAt(result, 60, { sourceId: "B" })).toBeNull();
    expect(textAt(result, 110, { sourceId: "C" })).toBeNull();
    expect(textAt(resultOf([], [cue(0, 1000, "text")]), 0)).toBeNull();
  });

  it("holds its In frame and not its Out frame", () => {
    const one = resultOf([piece(100, 200, 0)], [cue(0, 60_000, "text")]);
    expect(textAt(one, 99)).toBeNull();
    expect(textAt(one, 100)).toBe("text");
    expect(textAt(one, 199)).toBe("text");
    expect(textAt(one, 200)).toBeNull();
  });

  it("does not depend on whether the result is current", () => {
    for (const frame of [10, 60, 110, 160, 200]) {
      expect(textAt(result, frame, { isCurrent: false })).toBe(textAt(result, frame));
    }
    expect(textAt(result, 110, { isCurrent: false })).toBe("first");
  });

  it("is no piece for a PTS that is not a valid PTS string", () => {
    expect(textAt(result, "")).toBeNull();
    expect(textAt(result, "110.5")).toBeNull();
  });
});

describe("the piece of the frame while a program play runs", () => {
  const first = piece(100, 200, 0);
  const second = piece(50, 150, 4, { segmentId: "s2" });
  const result = resultOf(
    [first, second],
    [cue(0, 4000, "first"), cue(4000, 8000, "second")],
  );

  it("is the piece that plays, not the first piece that holds the frame", () => {
    for (const isCurrent of [true, false]) {
      expect(
        textAt(result, 110, { programPiece: programPiece(first, 0), isCurrent }),
      ).toBe("first");
      expect(
        textAt(result, 110, { programPiece: programPiece(second, 1), isCurrent }),
      ).toBe("second");
    }
  });

  it("is found by the position when the result is current, whatever the ids are", () => {
    const marked = programPiece(second, 1, { segmentId: "new", clipId: "a2" });
    expect(textAt(result, 110, { programPiece: marked, isCurrent: true })).toBe(
      "second",
    );
    expect(textAt(result, 110, { programPiece: marked, isCurrent: false })).toBeNull();
  });

  it("is found by the ids and the range when the result is not current, whatever the position is", () => {
    // The user removed the first segment, so the piece moved to position 0.
    const moved = programPiece(second, 0);
    expect(textAt(result, 110, { programPiece: moved, isCurrent: false })).toBe(
      "second",
    );
    expect(textAt(result, 110, { programPiece: moved, isCurrent: true })).toBe("first");
  });

  it("needs each of the five fields when the result is not current", () => {
    const changes: readonly Partial<ProgramPiece>[] = [
      { segmentId: "s1" },
      { clipId: "a2" },
      { inPts: pts(51) },
      { outPts: pts(149) },
    ];
    for (const change of changes) {
      expect(
        textAt(result, 110, {
          programPiece: programPiece(second, 1, change),
          isCurrent: false,
        }),
        JSON.stringify(change),
      ).toBeNull();
    }
    // Here the frame has the source of the piece that plays, and the result has another source.
    expect(
      textAt(result, 110, {
        sourceId: "B",
        programPiece: programPiece(second, 1, { sourceId: "B" }),
        isCurrent: false,
      }),
    ).toBeNull();
  });

  it("is no piece when the piece that plays does not hold the frame, though another piece does", () => {
    for (const isCurrent of [true, false]) {
      const input = { programPiece: programPiece(second, 1), isCurrent };
      expect(textAt(result, 160, input)).toBeNull();
      expect(textAt(result, 150, input)).toBeNull();
      expect(textAt(result, 149, input)).toBe("second");
      expect(textAt(result, 49, input)).toBeNull();
    }
    expect(textAt(result, 160)).toBe("first");
  });

  it("is no piece for a frame of another source, as at a change of the clip", () => {
    const onB = piece(50, 150, 4, { clipId: "b1", sourceId: "B" });
    const two = resultOf([first, onB], result.cues);
    for (const isCurrent of [true, false]) {
      const input = { programPiece: programPiece(onB, 1), isCurrent };
      expect(textAt(two, 110, { ...input, sourceId: "A" })).toBeNull();
      expect(textAt(two, 110, { ...input, sourceId: "B" })).toBe("second");
    }
  });

  it("is no piece for a position that the result does not have", () => {
    expect(textAt(result, 110, { programPiece: programPiece(first, 2) })).toBeNull();
  });

  it("gives a head and a tail of Play Joins the times of the whole piece", () => {
    // A piece of 10 s from frame 1000. Its head plays the first 2 s, and its tail the last 2 s.
    const long = piece(1000, 1250, 30);
    const joins = resultOf(
      [long],
      [cue(30_000, 32_000, "head"), cue(38_000, 40_000, "tail")],
    );
    for (const isCurrent of [true, false]) {
      const input = { programPiece: programPiece(long, 0), isCurrent };
      expect(textAt(joins, 1000, input)).toBe("head");
      expect(textAt(joins, 1049, input)).toBe("head");
      expect(textAt(joins, 1200, input)).toBe("tail");
      expect(textAt(joins, 1249, input)).toBe("tail");
      expect(textAt(joins, 1100, input)).toBeNull();
    }
  });
});

describe("the time of the frame and its cue", () => {
  it("is the start of the piece and the time from its In, so an In that is not 0 does not count", () => {
    const result = resultOf(
      [piece(1000, 2000, 10)],
      [cue(10_000, 10_040, "In"), cue(12_000, 12_040, "2 s later")],
    );
    expect(textAt(result, 1000)).toBe("In");
    expect(textAt(result, 1001)).toBeNull();
    expect(textAt(result, 1050)).toBe("2 s later");
  });

  it("reads a PTS below 0", () => {
    const result = resultOf([piece(-50, 50, 0)], [cue(1000, 1040, "text")]);
    expect(textAt(result, -26)).toBeNull();
    expect(textAt(result, -25)).toBe("text");
    expect(textAt(result, -24)).toBeNull();
  });

  it("uses the video time base of the piece", () => {
    const ntsc = { videoTimeBase: { n: 1001, d: 30_000 } };
    // Frame 30 is at 1001 ms.
    const result = resultOf([piece(0, 300, 0, ntsc)], [cue(1001, 1002, "text")]);
    expect(textAt(result, 29)).toBeNull();
    expect(textAt(result, 30)).toBe("text");
    expect(textAt(result, 31)).toBeNull();
  });

  it("shows on the first frame at or after the start of the cue, and not on the frame at its end", () => {
    const result = resultOf([piece(0, 100, 0)], [cue(400, 800, "text")]);
    expect(textAt(result, 9)).toBeNull();
    expect(textAt(result, 10)).toBe("text");
    expect(textAt(result, 19)).toBe("text");
    expect(textAt(result, 20)).toBeNull();
    // A cue 1 ms later starts one frame later and ends one frame later.
    const later = resultOf([piece(0, 100, 0)], [cue(401, 801, "text")]);
    expect(textAt(later, 10)).toBeNull();
    expect(textAt(later, 11)).toBe("text");
    expect(textAt(later, 20)).toBe("text");
    expect(textAt(later, 21)).toBeNull();
  });

  it("compares a start of the piece with an arithmetic error with the whole milliseconds of a cue", () => {
    expect(1.001 * 1000).toBeLessThan(1001);
    // Each start in whole milliseconds: the In frame is the first frame of a cue that starts
    // there, and is not a frame of a cue that ends there.
    for (let startMs = 1; startMs <= 5000; startMs += 1) {
      const result = resultOf(
        [piece(0, 100, startMs / 1000)],
        [
          cue(startMs - 1, startMs, "before"),
          cue(startMs, startMs + 40, "first frame"),
          cue(startMs + 40, startMs + 80, "second frame"),
        ],
      );
      expect(textAt(result, 0), String(startMs)).toBe("first frame");
      expect(textAt(result, 1), String(startMs)).toBe("second frame");
    }
  });

  it("corrects the arithmetic error also at 100 hours of audio", () => {
    const base = 100 * 3_600_000;
    let inexact = 0;
    for (let offset = 1; offset <= 5000; offset += 1) {
      const startMs = base + offset;
      if ((startMs / 1000 + 1 / 25) * 1000 !== startMs + 40) {
        inexact += 1;
      }
      const result = resultOf(
        [piece(0, 100, startMs / 1000)],
        [
          cue(startMs, startMs + 40, "first frame"),
          cue(startMs + 40, startMs + 80, "second frame"),
        ],
      );
      expect(textAt(result, 0), String(startMs)).toBe("first frame");
      expect(textAt(result, 1), String(startMs)).toBe("second frame");
    }
    // The loop reaches times that the arithmetic does not give exactly.
    expect(inexact).toBeGreaterThan(0);
  });

  it("keeps the cue before for a frame that truly lies less than a microsecond before the next cue", () => {
    // 30000/1001 fps with audio at 44100 Hz. The second piece starts at sample 97117.
    const base = { videoTimeBase: { n: 1, d: 30_000 } };
    const result = resultOf(
      [piece(0, 66_066, 0, base), piece(66_066, 132_132, 97_117 / 44_100, base)],
      [cue(2000, 3003, "before"), cue(3003, 4000, "next")],
    );
    const timeMs = (97_117 / 44_100 + (90_090 - 66_066) / 30_000) * 1000;
    expect(3003 - timeMs).toBeGreaterThan(0.0004);
    expect(3003 - timeMs).toBeLessThan(0.0005);
    expect(textAt(result, 90_090)).toBe("before");
    expect(textAt(result, 91_091)).toBe("next");
  });

  it("keeps the cue before for a frame that truly lies less than a nanosecond before the next cue", () => {
    // A video of a variable rate, with the average rate 5903/198 and a time base of 1/1000000. The
    // first piece exports 30 frames, so the second one starts at 30 * 198 / 5903 seconds.
    const base = { videoTimeBase: { n: 1, d: 1_000_000 } };
    const result = resultOf(
      [
        piece(0, 1_000_000, 0, base),
        piece(1_000_000, 4_000_000, (30 * 198) / 5903, base),
      ],
      [cue(0, 2000, "before"), cue(2000, 3000, "next")],
    );
    const timeMs = ((30 * 198) / 5903 + 993_732 / 1_000_000) * 1000;
    expect(2000 - timeMs).toBeGreaterThan(6e-7);
    expect(2000 - timeMs).toBeLessThan(7e-7);
    expect(textAt(result, 1_993_732)).toBe("before");
    expect(textAt(result, 1_993_733)).toBe("next");
  });

  it("does not take a frame a few microseconds before a cue as a frame of the cue", () => {
    // 1/90000 s is 11.1 microseconds, and 90 ticks are 1 ms.
    const fine = { videoTimeBase: { n: 1, d: 90_000 } };
    const result = resultOf([piece(0, 900_000, 0, fine)], [cue(1000, 2000, "text")]);
    expect(textAt(result, 89_999)).toBeNull();
    expect(textAt(result, 90_000)).toBe("text");
    expect(textAt(result, 179_999)).toBe("text");
    expect(textAt(result, 180_000)).toBeNull();
  });

  it("is exact for PTS values above 2^53, where a number cannot hold each PTS", () => {
    const base = 2n ** 60n;
    expect(Number(base + 1n)).toBe(Number(base));
    // The second piece is 6 s later in the audio, so the wrong piece gives another time.
    const result = resultOf(
      [piece(base, base + 100n, 0), piece(base + 100n, base + 200n, 10)],
      [cue(400, 440, "frame 10"), cue(10_000, 10_040, "frame 100")],
    );
    expect(textAt(result, base - 1n)).toBeNull();
    expect(textAt(result, base + 9n)).toBeNull();
    expect(textAt(result, base + 10n)).toBe("frame 10");
    expect(textAt(result, base + 11n)).toBeNull();
    expect(textAt(result, base + 99n)).toBeNull();
    expect(textAt(result, base + 100n)).toBe("frame 100");
    expect(textAt(result, base + 101n)).toBeNull();
    expect(textAt(result, base + 200n)).toBeNull();
  });

  it("shows a cue that crosses a join on both sides of the join", () => {
    const left = piece(0, 100, 0);
    const right = piece(500, 600, 4, { segmentId: "s2" });
    const result = resultOf([left, right], [cue(3600, 4400, "across")]);
    expect(textAt(result, 89)).toBeNull();
    expect(textAt(result, 90)).toBe("across");
    expect(textAt(result, 99)).toBe("across");
    expect(textAt(result, 500)).toBe("across");
    expect(textAt(result, 509)).toBe("across");
    expect(textAt(result, 510)).toBeNull();
    // The same in a play of the program.
    expect(textAt(result, 99, { programPiece: programPiece(left, 0) })).toBe("across");
    expect(textAt(result, 500, { programPiece: programPiece(right, 1) })).toBe(
      "across",
    );
  });

  it("shows nothing before the first cue, in a gap between two cues, after the last cue, and with no cue", () => {
    const result = resultOf(
      [piece(0, 100, 0)],
      [cue(400, 800, "one"), cue(1200, 1600, "two")],
    );
    expect(textAt(result, 0)).toBeNull();
    expect(textAt(result, 25)).toBeNull();
    expect(textAt(result, 30)).toBe("two");
    expect(textAt(result, 40)).toBeNull();
    expect(textAt(resultOf([piece(0, 100, 0)], []), 10)).toBeNull();
  });

  it("changes from one cue to the next at the time where the two touch", () => {
    const result = resultOf(
      [piece(0, 100, 0)],
      [cue(0, 400, "one"), cue(400, 800, "two")],
    );
    expect(textAt(result, 9)).toBe("one");
    expect(textAt(result, 10)).toBe("two");
  });

  it("finds each cue of short lists of several lengths, and reads few cues of a long list", () => {
    for (const count of [1, 2, 3, 4, 7, 8, 9]) {
      const cues = Array.from({ length: count }, (_, index) =>
        cue(index * 80, index * 80 + 40, `cue ${index}`),
      );
      const result = resultOf([piece(0, 1000, 0)], cues);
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
    expect(textAt(resultOf([piece(0, 50_000, 0)], many), 43_210)).toBe("cue 43210");
    expect(reads).toBeLessThan(20);
  });
});
