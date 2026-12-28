import { describe, expect, it } from "vitest";
import type { Pts, Segment, TickCount } from "@/types/project";
import { getDisplayedElapsedSeconds } from "@/features/playback/presentation";
import {
  calculatePendingInRegionLayoutFromSeconds,
  calculatePercentFromPts,
  calculatePlayheadLayout,
  calculatePtsFromClientX,
  calculateSegmentDurationRational,
  calculateSegmentLayout,
  calculateSegmentTimelinePositions,
  calculateTotalDurationRational,
  canMarkIn,
  canMarkOut,
  canSplitCurrentSegment,
  findCurrentSegment,
  findSegmentAtPts,
  findSelectedSegments,
  getActiveSourceSegmentEntries,
  getCurrentSegmentTarget,
  getSegmentBounds,
  getTimelineDurationSeconds,
  markInFinishesSegment,
  markOutFinishesSegment,
  planFinishSegment,
  splitSegment,
} from "./math";

const pts = (value: string) => value as Pts;
const ticks = (value: string) => value as TickCount;
const frame = (value: string) => ({
  mediaTime: 1,
  inferredSourcePts: pts(value),
});

describe("timeline PTS editing", () => {
  const segments: Segment[] = [
    { id: "a", sourceId: "source-a", inPts: pts("-100"), outPts: pts("0") },
    { id: "b", sourceId: "source-a", inPts: pts("50"), outPts: pts("100") },
    { id: "c", sourceId: "source-b", inPts: pts("-100"), outPts: pts("100") },
  ];

  it("enables marks only for ready calibrated presentation state", () => {
    expect(canMarkIn("ready", frame("20"), true)).toBe(true);
    expect(canMarkIn("calibrating", frame("20"), true)).toBe(false);
    expect(canMarkIn("unavailable", frame("20"), true)).toBe(false);
    expect(canMarkIn("ready", null, true)).toBe(false);
    // No current segment: Mark In starts a pending mark, so it stays enabled.
    expect(canMarkIn("ready", frame("20"), true, getCurrentSegmentTarget(null))).toBe(
      true,
    );
  });

  it("uses the presented PTS itself as the exclusive Out boundary", () => {
    expect(canMarkOut("ready", frame("21"), pts("20"), true)).toBe(true);
    expect(canMarkOut("ready", frame("20"), pts("20"), true)).toBe(false);
    expect(canMarkOut("ready", frame("19"), pts("20"), true)).toBe(false);
  });

  it("resolves the current segment only for a known ID of the active source", () => {
    expect(findCurrentSegment(segments, "b", "source-a")).toEqual({
      index: 1,
      segment: segments[1],
    });
    expect(findCurrentSegment(segments, null, "source-a")).toBeNull();
    expect(findCurrentSegment(segments, "missing", "source-a")).toBeNull();
    // Segment "c" belongs to source-b. ADR 002 forbids reading its PTS on this timeline.
    expect(findCurrentSegment(segments, "c", "source-a")).toBeNull();
    expect(findCurrentSegment(segments, "b", null)).toBeNull();
  });

  it("resolves the selected segments of the active source in project order (ADR 045)", () => {
    // The selection order does not matter: the result follows the array, the export order.
    expect(findSelectedSegments(segments, ["b", "a"], "source-a")).toEqual([
      { index: 0, segment: segments[0] },
      { index: 1, segment: segments[1] },
    ]);
    // An unknown ID and a segment of another source drop out.
    expect(findSelectedSegments(segments, ["missing", "c", "b"], "source-a")).toEqual([
      { index: 1, segment: segments[1] },
    ]);
    expect(findSelectedSegments(segments, [], "source-a")).toEqual([]);
    expect(findSelectedSegments(segments, ["a"], null)).toEqual([]);
  });

  it("finds the one segment of the active source that holds a PTS, half open", () => {
    // The In belongs to the segment and the Out does not (ADR 002).
    expect(findSegmentAtPts(segments, "source-a", pts("50"))).toEqual({
      index: 1,
      segment: segments[1],
    });
    expect(findSegmentAtPts(segments, "source-a", pts("99"))?.segment.id).toBe("b");
    expect(findSegmentAtPts(segments, "source-a", pts("100"))).toBeNull();
    // A negative PTS compares exactly, and PTS 0 is the Out of "a".
    expect(findSegmentAtPts(segments, "source-a", pts("-1"))?.segment.id).toBe("a");
    expect(findSegmentAtPts(segments, "source-a", pts("0"))).toBeNull();
    // Segment "c" of source-b holds 20, but it is not on this timeline.
    expect(findSegmentAtPts(segments, "source-a", pts("20"))).toBeNull();
    expect(findSegmentAtPts(segments, "source-b", pts("20"))?.segment.id).toBe("c");
    expect(findSegmentAtPts(segments, null, pts("60"))).toBeNull();
    expect(findSegmentAtPts(segments, "source-a", pts("6O"))).toBeNull();
  });

  it("finds no segment where segments overlap, and skips one that does not parse", () => {
    const overlapping: Segment[] = [
      { id: "x", sourceId: "source-a", inPts: pts("0"), outPts: pts("100") },
      { id: "y", sourceId: "source-a", inPts: pts("50"), outPts: pts("150") },
      { id: "bad", sourceId: "source-a", inPts: pts("01"), outPts: pts("200") },
    ];
    expect(findSegmentAtPts(overlapping, "source-a", pts("49"))?.segment.id).toBe("x");
    // Both hold 50 to 99, and ADR 007 refuses a guess between them.
    expect(findSegmentAtPts(overlapping, "source-a", pts("50"))).toBeNull();
    expect(findSegmentAtPts(overlapping, "source-a", pts("99"))).toBeNull();
    expect(findSegmentAtPts(overlapping, "source-a", pts("100"))).toEqual({
      index: 1,
      segment: overlapping[1],
    });
    expect(findSegmentAtPts(overlapping, "source-a", pts("160"))).toBeNull();
  });

  it("parses the current segment bounds and rejects a malformed PTS", () => {
    const target = getCurrentSegmentTarget(
      findCurrentSegment(segments, "b", "source-a"),
    );
    expect(target).toEqual({
      hasSegment: true,
      bounds: { sourceId: "source-a", lo: 50n, hi: 100n },
    });
    expect(getCurrentSegmentTarget(null)).toEqual({ hasSegment: false, bounds: null });
    // A current segment that cannot be parsed is still a current segment.
    expect(
      getCurrentSegmentTarget({
        index: 0,
        segment: {
          id: "bad",
          sourceId: "source-a",
          inPts: pts("01"),
          outPts: pts("100"),
        },
      }),
    ).toEqual({ hasSegment: true, bounds: null });
  });

  it("disables every boundary action on a current segment that cannot be parsed", () => {
    // The store reads this state as "adjust the current segment" and rejects the mark,
    // so an enabled button here would do nothing.
    const target = getCurrentSegmentTarget({
      index: 0,
      segment: {
        id: "bad",
        sourceId: "source-a",
        inPts: pts("01"),
        outPts: pts("100"),
      },
    });

    expect(canMarkIn("ready", frame("60"), true, target)).toBe(false);
    // Not even at or after the Out: the In of the segment does not parse.
    expect(canMarkIn("ready", frame("100"), true, target)).toBe(false);
    expect(canMarkIn("ready", frame("120"), true, target)).toBe(false);
    expect(markInFinishesSegment("ready", frame("120"), true, target)).toBe(false);
    expect(canMarkOut("ready", frame("60"), null, true, target)).toBe(false);
    // A pending mark cannot rescue it either: the store never holds both at once.
    expect(canMarkOut("ready", frame("60"), pts("20"), true, target)).toBe(false);
    expect(canSplitCurrentSegment(target, "ready", frame("60"), true)).toBe(false);
  });

  it("moves a boundary only while it changes the segment and keeps inPts < outPts", () => {
    // The current segment is "b", the half-open interval [50, 100).
    const target = getCurrentSegmentTarget(
      findCurrentSegment(segments, "b", "source-a"),
    );

    expect(canMarkIn("ready", frame("60"), true, target)).toBe(true);
    // An earlier In point is a legal move; only an empty result is forbidden.
    expect(canMarkIn("ready", frame("-5"), true, target)).toBe(true);
    expect(canMarkIn("ready", frame("50"), true, target)).toBe(false);

    // The store invariant keeps the pending mark null while a segment is current.
    expect(canMarkOut("ready", frame("90"), null, true, target)).toBe(true);
    expect(canMarkOut("ready", frame("200"), null, true, target)).toBe(true);
    // On the Out, Mark Out finishes the segment, so it is enabled there too.
    expect(canMarkOut("ready", frame("100"), null, true, target)).toBe(true);
    expect(canMarkOut("ready", frame("50"), null, true, target)).toBe(false);
    expect(canMarkOut("ready", frame("20"), null, true, target)).toBe(false);
  });

  it("finishes the current segment with Mark Out on its Out, and only there", () => {
    // The current segment is "b", the half-open interval [50, 100).
    const target = getCurrentSegmentTarget(
      findCurrentSegment(segments, "b", "source-a"),
    );
    const finishes = (value: string) =>
      markOutFinishesSegment("ready", frame(value), true, target);

    expect(finishes("100")).toBe(true);
    expect(canMarkOut("ready", frame("100"), null, true, target)).toBe(true);
    // Before and after the Out, Mark Out moves it. At or before the In it is disabled.
    for (const value of ["99", "101", "200", "50", "20"]) {
      expect(finishes(value)).toBe(false);
    }
    // No current segment, a segment that does not parse, a pending seek and an inactive
    // source never finish.
    expect(markOutFinishesSegment("ready", frame("100"), true, null)).toBe(false);
    const malformed = getCurrentSegmentTarget({
      index: 0,
      segment: { id: "x", sourceId: "source-a", inPts: pts("x"), outPts: pts("100") },
    });
    expect(markOutFinishesSegment("ready", frame("100"), true, malformed)).toBe(false);
    expect(markOutFinishesSegment("ready", null, true, target)).toBe(false);
    expect(markOutFinishesSegment("calibrating", frame("100"), true, target)).toBe(
      false,
    );
    expect(markOutFinishesSegment("ready", frame("100"), false, target)).toBe(false);
    // The comparison is exact, with BigInt, beyond the safe integer range of a number.
    const large = getCurrentSegmentTarget({
      index: 0,
      segment: {
        id: "large",
        sourceId: "source-a",
        inPts: pts("9007199254740990"),
        outPts: pts("9007199254740993"),
      },
    });
    expect(
      markOutFinishesSegment("ready", frame("9007199254740992"), true, large),
    ).toBe(false);
    expect(
      markOutFinishesSegment("ready", frame("9007199254740993"), true, large),
    ).toBe(true);
  });

  it("plans Finish Segment from the segment in progress and the frame on screen", () => {
    const target = getCurrentSegmentTarget(
      findCurrentSegment(segments, "b", "source-a"),
    );
    const none = getCurrentSegmentTarget(null);

    // Nothing in progress, or no active source: nothing to do.
    expect(planFinishSegment("ready", frame("60"), null, true, none)).toBeNull();
    expect(planFinishSegment("ready", frame("60"), pts("50"), false, none)).toBeNull();
    // A selection of several segments only ends, whatever the frame (ADR 045).
    for (const shown of [frame("60"), null]) {
      expect(planFinishSegment("ready", shown, null, true, none, 2)).toEqual({
        kind: "end",
      });
    }
    expect(planFinishSegment("ready", frame("60"), null, false, none, 2)).toBeNull();
    // A current segment only ends, whatever the frame.
    for (const shown of [frame("60"), frame("100"), null]) {
      expect(planFinishSegment("ready", shown, null, true, target)).toEqual({
        kind: "end",
      });
    }
    // A pending In and a frame after it: the segment ends at that frame.
    expect(planFinishSegment("ready", frame("60"), pts("50"), true, none)).toEqual({
      kind: "complete",
      outPts: "60",
    });
    // A frame on or before the In: no segment can end there, so the mark is dropped.
    for (const value of ["50", "20"]) {
      expect(planFinishSegment("ready", frame(value), pts("50"), true, none)).toEqual({
        kind: "end",
      });
    }
    // No frame on screen: wait while the calibration holds or is still open, so a pending seek
    // does not drop the mark. With no calibration, no frame can ever be marked.
    expect(planFinishSegment("ready", null, pts("50"), true, none)).toBeNull();
    expect(planFinishSegment("calibrating", null, pts("50"), true, none)).toBeNull();
    expect(planFinishSegment("unavailable", null, pts("50"), true, none)).toEqual({
      kind: "end",
    });
  });

  it("finishes the current segment with Mark In at or after its Out", () => {
    // The current segment is "b", the half-open interval [50, 100).
    const target = getCurrentSegmentTarget(
      findCurrentSegment(segments, "b", "source-a"),
    );
    const finishes = (value: string) =>
      markInFinishesSegment("ready", frame(value), true, target);

    // On the In boundary, nothing changes, so Mark In is disabled.
    expect(canMarkIn("ready", frame("50"), true, target)).toBe(false);
    expect(finishes("50")).toBe(false);
    // Inside the segment and before it, Mark In moves the In and does not finish.
    expect(canMarkIn("ready", frame("75"), true, target)).toBe(true);
    expect(finishes("75")).toBe(false);
    expect(canMarkIn("ready", frame("20"), true, target)).toBe(true);
    expect(finishes("20")).toBe(false);
    // The last frame of the segment is before the exclusive Out (ADR 002).
    expect(canMarkIn("ready", frame("99"), true, target)).toBe(true);
    expect(finishes("99")).toBe(false);
    // At the Out, the frame on screen after Mark Out, and after it, Mark In finishes.
    expect(canMarkIn("ready", frame("100"), true, target)).toBe(true);
    expect(finishes("100")).toBe(true);
    expect(canMarkIn("ready", frame("120"), true, target)).toBe(true);
    expect(finishes("120")).toBe(true);

    // The comparison is exact, with BigInt, beyond the safe integer range of a number.
    const large = getCurrentSegmentTarget({
      index: 0,
      segment: {
        id: "large",
        sourceId: "source-a",
        inPts: pts("9007199254740990"),
        outPts: pts("9007199254740993"),
      },
    });
    expect(markInFinishesSegment("ready", frame("9007199254740992"), true, large)).toBe(
      false,
    );
    expect(markInFinishesSegment("ready", frame("9007199254740993"), true, large)).toBe(
      true,
    );
  });

  it("never finishes a segment while Mark In is disabled or nothing is current", () => {
    const target = getCurrentSegmentTarget(
      findCurrentSegment(segments, "b", "source-a"),
    );
    expect(markInFinishesSegment("calibrating", frame("120"), true, target)).toBe(
      false,
    );
    expect(markInFinishesSegment("unavailable", frame("120"), true, target)).toBe(
      false,
    );
    expect(markInFinishesSegment("ready", null, true, target)).toBe(false);
    expect(markInFinishesSegment("ready", frame("120"), false, target)).toBe(false);
    expect(markInFinishesSegment("ready", frame("12O"), true, target)).toBe(false);

    // No current segment: Mark In starts a pending mark and is enabled at every frame.
    const none = getCurrentSegmentTarget(null);
    for (const value of ["20", "50", "100", "120"]) {
      expect(canMarkIn("ready", frame(value), true, none)).toBe(true);
      expect(markInFinishesSegment("ready", frame(value), true, none)).toBe(false);
      expect(markInFinishesSegment("ready", frame(value), true)).toBe(false);
    }
  });

  it("splits only a strict interior PTS of the current segment", () => {
    // The current segment is "a", the half-open interval [-100, 0).
    const target = getCurrentSegmentTarget(
      findCurrentSegment(segments, "a", "source-a"),
    );

    expect(canSplitCurrentSegment(target, "ready", frame("-50"), true)).toBe(true);
    expect(canSplitCurrentSegment(target, "ready", frame("-100"), true)).toBe(false);
    expect(canSplitCurrentSegment(target, "ready", frame("0"), true)).toBe(false);
    // A PTS inside a different segment is not a split point of the current one.
    expect(canSplitCurrentSegment(target, "ready", frame("75"), true)).toBe(false);
    expect(canSplitCurrentSegment(null, "ready", frame("-50"), true)).toBe(false);
    expect(canSplitCurrentSegment(target, "calibrating", frame("-50"), true)).toBe(
      false,
    );
    expect(canSplitCurrentSegment(target, "ready", null, true)).toBe(false);
    expect(canSplitCurrentSegment(target, "ready", frame("-50"), false)).toBe(false);

    const [left, right] = splitSegment(segments[0], pts("-25"), "right");
    expect(left).toEqual({
      id: "a",
      sourceId: "source-a",
      inPts: pts("-100"),
      outPts: pts("-25"),
    });
    expect(right).toEqual({
      id: "right",
      sourceId: "source-a",
      inPts: pts("-25"),
      outPts: pts("0"),
    });
  });

  it("models one presented frame using the following distinct PTS", () => {
    const [left] = splitSegment(
      { id: "one", sourceId: "source-a", inPts: pts("9000"), outPts: pts("12000") },
      pts("9001"),
      "rest",
    );
    expect(left).toMatchObject({ inPts: "9000", outPts: "9001" });
  });

  it("selects only active-source overlays without changing project indices", () => {
    expect(getActiveSourceSegmentEntries(segments, "source-a")).toEqual([
      { segment: segments[0], projectIndex: 0 },
      { segment: segments[1], projectIndex: 1 },
    ]);
    expect(getActiveSourceSegmentEntries(segments, "source-b")).toEqual([
      { segment: segments[2], projectIndex: 2 },
    ]);
  });

  it("drops a malformed or unordered segment from the precomputed bounds", () => {
    const malformed: Segment[] = [
      ...segments,
      { id: "bad", sourceId: "source-a", inPts: pts("01"), outPts: pts("100") },
      { id: "empty", sourceId: "source-a", inPts: pts("200"), outPts: pts("200") },
    ];
    expect(getSegmentBounds(malformed)).toEqual([
      { sourceId: "source-a", lo: -100n, hi: 0n },
      { sourceId: "source-a", lo: 50n, hi: 100n },
      { sourceId: "source-b", lo: -100n, hi: 100n },
      { sourceId: "source-a", lo: 200n, hi: 200n },
    ]);
    // An unordered pair survives the parse but can never contain a PTS.
    const unordered = getCurrentSegmentTarget(
      findCurrentSegment(malformed, "empty", "source-a"),
    );
    expect(unordered.bounds).toEqual({ sourceId: "source-a", lo: 200n, hi: 200n });
    expect(canSplitCurrentSegment(unordered, "ready", frame("200"), true)).toBe(false);
  });
});

describe("timeline extent precedence", () => {
  it("prefers reported duration ticks", () => {
    expect(
      getTimelineDurationSeconds({
        videoDurationTicks: ticks("90000"),
        videoTimeBase: { n: 1, d: 90000 },
        approximateDurationSeconds: 10,
        runtimeBrowserDuration: 20,
      }),
    ).toBe(1);
  });

  it("uses approximate metadata when duration ticks are null", () => {
    expect(
      getTimelineDurationSeconds({
        videoDurationTicks: null,
        videoTimeBase: { n: 1, d: 90000 },
        approximateDurationSeconds: 12.5,
        runtimeBrowserDuration: 20,
      }),
    ).toBe(12.5);
  });

  it("uses finite browser duration after unavailable persisted extents", () => {
    expect(
      getTimelineDurationSeconds({
        videoDurationTicks: null,
        approximateDurationSeconds: Number.NaN,
        runtimeBrowserDuration: 8.25,
      }),
    ).toBe(8.25);
  });

  it("falls through from zero approximate duration to runtime browser duration", () => {
    expect(
      getTimelineDurationSeconds({
        videoDurationTicks: null,
        approximateDurationSeconds: 0,
        runtimeBrowserDuration: 300,
      }),
    ).toBe(300);
  });

  it("returns null when runtime browser duration is zero", () => {
    expect(
      getTimelineDurationSeconds({
        videoDurationTicks: null,
        approximateDurationSeconds: 0,
        runtimeBrowserDuration: 0,
      }),
    ).toBeNull();
  });

  it("returns null for a fully indeterminate ruler", () => {
    expect(
      getTimelineDurationSeconds({
        videoDurationTicks: null,
        approximateDurationSeconds: null,
        runtimeBrowserDuration: Number.POSITIVE_INFINITY,
      }),
    ).toBeNull();
  });
});

describe("exact duration math", () => {
  it("calculates exact duration from signed PTS", () => {
    expect(
      calculateSegmentDurationRational(pts("-10"), pts("20"), { n: 1, d: 6 }),
    ).toEqual({ n: 5n, d: 1n });
  });

  it("accumulates different source time bases exactly in array order", () => {
    const ordered: Segment[] = [
      { id: "b", sourceId: "b", inPts: pts("1000"), outPts: pts("1001") },
      { id: "a", sourceId: "a", inPts: pts("-20"), outPts: pts("10") },
    ];
    const bases = new Map([
      ["a", { n: 1, d: 30 }],
      ["b", { n: 1001, d: 30000 }],
    ]);

    expect(calculateTotalDurationRational(ordered, bases)).toEqual({
      n: 31001n,
      d: 30000n,
    });
    const positions = calculateSegmentTimelinePositions(ordered, bases);
    expect(positions?.map((position) => position.segmentId)).toEqual(["b", "a"]);
    expect(positions?.[0].endRational).toEqual({ n: 1001n, d: 30000n });
    expect(positions?.[1].endRational).toEqual({ n: 31001n, d: 30000n });
  });
});

describe("single-source ruler layout", () => {
  const timeBase = { n: 1, d: 1000 };

  it("lays out signed source PTS relative to videoStartPts", () => {
    const segment: Segment = {
      id: "segment",
      sourceId: "source",
      inPts: pts("-500"),
      outPts: pts("500"),
    };
    expect(calculateSegmentLayout(segment, pts("-1000"), timeBase, 2)).toEqual({
      leftPercent: 25,
      widthPercent: 50,
      left: "25%",
      width: "50%",
    });
    expect(calculatePercentFromPts(pts("0"), pts("-1000"), timeBase, 2)).toBe(50);
  });

  it("maps finite clicks to seek-request PTS and rejects unsafe conversions", () => {
    expect(calculatePtsFromClientX(50, 0, 100, 2, pts("-1000"), timeBase)).toBe("0");
    expect(
      calculatePtsFromClientX(50, 0, 100, Number.MAX_VALUE, pts("-1000"), timeBase),
    ).toBeNull();
    expect(
      calculatePtsFromClientX(Number.NaN, 0, 100, 2, pts("0"), timeBase),
    ).toBeNull();
  });

  it("gives a pointer the tick nearest to it, and a tie away from zero", () => {
    // 13229 samples at 44100 Hz: the middle of the lane is at 6614.5 ticks. In seconds, it is a little less.
    const at44k = { n: 1, d: 44_100 };
    const at = (clientX: number, left = 0, width = 1400) =>
      calculatePtsFromClientX(
        clientX,
        left,
        width,
        13_229 / 44_100,
        pts("-10"),
        at44k,
        ticks("13229"),
      );
    expect(at(700)).toBe("6605");
    expect(at(0)).toBe("-10");
    expect(at(1400)).toBe("13219");
    // Outside the lane.
    expect(at(-3)).toBe("-10");
    expect(at(1500)).toBe("13219");
    // A zoomed lane has a fraction of a pixel. 100.125 / 0.75 px of 13229 / 1000.5 ticks.
    expect(at(-899.875, -1000, 1000.5)).toBe("1314");
  });

  it("gives the right end of the lane the exact end", () => {
    // 30 s at 44101 and 48001 Hz, and 179487 samples at 44100 Hz (ADR 109). In seconds, the end is a few
    // ticks early.
    const d = 93_354_941_654_100;
    const end = 60n * BigInt(d) + 179_487n * (BigInt(d) / 44_100n);
    const total = ticks(end.toString());
    const lane = { n: 1, d };
    const seconds = Number(end) / d;
    const at = (clientX: number) =>
      calculatePtsFromClientX(clientX, 96, 1200, seconds, pts("0"), lane, total);
    expect(at(1296)).toBe(total);
    expect(at(1400)).toBe(total);
    expect(at(696)).toBe(((end + 1n) / 2n).toString());
  });

  it("goes through the seconds of the lane without an extent in ticks", () => {
    for (const extent of [null, undefined, ticks("0")]) {
      expect(calculatePtsFromClientX(50, 0, 100, 2, pts("-7"), timeBase, extent)).toBe(
        "993",
      );
    }
  });

  it("refuses a pointer behind the last PTS", () => {
    const last = pts("9223372036854775000");
    expect(calculatePtsFromClientX(80, 0, 100, 1, last, timeBase, ticks("1000"))).toBe(
      "9223372036854775800",
    );
    expect(
      calculatePtsFromClientX(100, 0, 100, 1, last, timeBase, ticks("1000")),
    ).toBeNull();
  });

  it("places the points of a lane whose ticks are shorter than a double can name", () => {
    // Audio clips of 40 s at 44100, 44101 and 48001 Hz (ADR 109): 2 ** 53 ticks are about 96 s.
    const d = 93_354_941_654_100;
    const lane = { n: 1, d };
    const at = (seconds: bigint) => pts((seconds * BigInt(d) - 5n).toString());
    const segment: Segment = {
      id: "segment",
      sourceId: "source",
      inPts: at(102n),
      outPts: at(108n),
    };
    expect(calculateSegmentLayout(segment, pts("-5"), lane, 120)).toMatchObject({
      leftPercent: 85,
      widthPercent: 5,
    });
    expect(calculatePercentFromPts(at(114n), pts("-5"), lane, 120)).toBe(95);
  });

  it("clamps the playhead to the finite UI extent", () => {
    expect(calculatePlayheadLayout(1, 2)).toEqual({ percent: 50, left: "50%" });
    expect(calculatePlayheadLayout(3, 2)).toEqual({ percent: 100, left: "100%" });
    expect(calculatePlayheadLayout(Number.NaN, 2)).toEqual({ percent: 0, left: "0%" });
  });
});

describe("pending In region from the displayed position", () => {
  const timeBase = { n: 1, d: 1000 };
  const start = pts("-1000");
  // The In boundary at PTS -500 is 0.5 s into a 2 s source, so the region starts at 25%.
  const inPts = pts("-500");
  const layout = (
    pendingInPts: Pts | null | undefined,
    displayedSeconds: number | null | undefined,
  ) =>
    calculatePendingInRegionLayoutFromSeconds(
      pendingInPts,
      displayedSeconds,
      start,
      timeBase,
      2,
    );
  const hiddenAtIn = {
    isVisible: false,
    leftPercent: 25,
    widthPercent: 0,
    left: "25%",
    width: "0%",
  };

  it("spans from the In boundary to a later displayed position", () => {
    expect(layout(inPts, 1.5)).toEqual({
      isVisible: true,
      leftPercent: 25,
      widthPercent: 50,
      left: "25%",
      width: "50%",
    });
  });

  it.each([0.6, 1, 1.2345, 1.999, 2, 5])(
    "ends on the playhead for a displayed position of %s",
    (displayedSeconds) => {
      const region = layout(inPts, displayedSeconds);
      const playhead = calculatePlayheadLayout(displayedSeconds, 2);
      expect(region).toMatchObject({ isVisible: true });
      expect(
        (region?.leftPercent ?? Number.NaN) + (region?.widthPercent ?? Number.NaN),
      ).toBeCloseTo(playhead.percent, 10);
    },
  );

  it("hides the region when the displayed position is exactly at the In boundary", () => {
    expect(layout(inPts, 0.5)).toEqual(hiddenAtIn);
  });

  it("shows the region one tick after the In boundary", () => {
    const region = layout(inPts, 0.501);
    expect(region).toMatchObject({ isVisible: true, leftPercent: 25, left: "25%" });
    expect(region?.widthPercent).toBeCloseTo(0.05, 10);
  });

  it.each([0.499, 0.25, 0, -1])(
    "hides the region when the displayed position %s is before the In boundary",
    (displayedSeconds) => {
      expect(layout(inPts, displayedSeconds)).toEqual(hiddenAtIn);
    },
  );

  it.each([
    null,
    undefined,
    Number.NaN,
    Number.POSITIVE_INFINITY,
    Number.NEGATIVE_INFINITY,
  ])("hides the region for a displayed position of %s", (displayedSeconds) => {
    expect(layout(inPts, displayedSeconds)).toEqual(hiddenAtIn);
  });

  it("clamps the right edge to the ruler extent", () => {
    expect(layout(inPts, 3)).toEqual({
      isVisible: true,
      leftPercent: 25,
      widthPercent: 75,
      left: "25%",
      width: "75%",
    });
  });

  it("starts at the left edge for an In boundary at the start of the source", () => {
    expect(layout(start, 0)).toEqual({
      isVisible: false,
      leftPercent: 0,
      widthPercent: 0,
      left: "0%",
      width: "0%",
    });
    expect(layout(start, 0.5)).toEqual({
      isVisible: true,
      leftPercent: 0,
      widthPercent: 25,
      left: "0%",
      width: "25%",
    });
  });

  it("clamps an In boundary outside the ruler extent", () => {
    // Before the start of the source, the region starts at the left edge.
    expect(layout(pts("-2000"), 0)).toMatchObject({ isVisible: false, leftPercent: 0 });
    expect(layout(pts("-2000"), 1)).toEqual({
      isVisible: true,
      leftPercent: 0,
      widthPercent: 50,
      left: "0%",
      width: "50%",
    });
    // After the end of the source, no clamped displayed position lies after it.
    expect(layout(pts("1500"), 5)).toEqual({
      isVisible: false,
      leftPercent: 100,
      widthPercent: 0,
      left: "100%",
      width: "0%",
    });
  });

  it("returns null with no pending In", () => {
    expect(layout(null, 1.5)).toBeNull();
    expect(layout(undefined, 1.5)).toBeNull();
    expect(layout(pts("1.5"), 1.5)).toBeNull();
  });

  it("returns null with no media timing", () => {
    expect(
      calculatePendingInRegionLayoutFromSeconds(inPts, 1.5, null, timeBase, 2),
    ).toBeNull();
    expect(
      calculatePendingInRegionLayoutFromSeconds(inPts, 1.5, undefined, timeBase, 2),
    ).toBeNull();
    expect(
      calculatePendingInRegionLayoutFromSeconds(inPts, 1.5, start, null, 2),
    ).toBeNull();
    expect(
      calculatePendingInRegionLayoutFromSeconds(
        inPts,
        1.5,
        start,
        { n: 0, d: 1000 },
        2,
      ),
    ).toBeNull();
  });

  it.each([null, undefined, 0, -1, Number.NaN, Number.POSITIVE_INFINITY])(
    "returns null for a ruler extent of %s",
    (totalDurationSeconds) => {
      expect(
        calculatePendingInRegionLayoutFromSeconds(
          inPts,
          1.5,
          start,
          timeBase,
          totalDurationSeconds,
        ),
      ).toBeNull();
    },
  );

  it("stays visible while a seek waits for its RVFC callback", () => {
    // Each seek clears presentedFrame and sets the seek target (ADR 022). The region follows
    // the target, as the playhead does, so it does not disappear until the next frame.
    const displayedSeconds = getDisplayedElapsedSeconds(
      {
        seekTargetSeconds: 1.25,
        presentedFrame: null,
        calibrationStatus: "ready",
        approximateBrowserTimeSeconds: 0.25,
      },
      start,
      timeBase,
    );
    expect(layout(inPts, displayedSeconds)).toEqual({
      isVisible: true,
      leftPercent: 25,
      widthPercent: 37.5,
      left: "25%",
      width: "37.5%",
    });
  });

  it("follows the presented frame when no seek is pending", () => {
    const displayedSeconds = getDisplayedElapsedSeconds(
      {
        seekTargetSeconds: null,
        presentedFrame: frame("500"),
        calibrationStatus: "ready",
        approximateBrowserTimeSeconds: 0.25,
      },
      start,
      timeBase,
    );
    expect(layout(inPts, displayedSeconds)).toMatchObject({
      isVisible: true,
      leftPercent: 25,
      widthPercent: 50,
    });

    // Mark In writes the PTS of the presented frame, so the region is hidden directly after it.
    const atIn = getDisplayedElapsedSeconds(
      {
        seekTargetSeconds: null,
        presentedFrame: frame("-500"),
        calibrationStatus: "ready",
        approximateBrowserTimeSeconds: 0.25,
      },
      start,
      timeBase,
    );
    expect(layout(inPts, atIn)).toEqual(hiddenAtIn);
  });
});
