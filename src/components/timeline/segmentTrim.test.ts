import { describe, expect, it } from "vitest";
import {
  audioStepRate,
  audioStepTicks,
  lastAudioStep,
  nominalFrameAt,
} from "@/features/media/audioSource";
import type { ImportMediaResult } from "@/features/media/types";
import type { PresentedFrame } from "@/features/playback";
import {
  audioSequence,
  playAudioSequence,
  wav,
} from "@/features/sequence/audioTestSupport";
import { virtualMediaOf } from "@/features/sequence/virtualMedia";
import { TIMELINE_GUTTER_WIDTH_PX } from "@/features/timeline";
import type { SequenceSource } from "@/features/timeline/sequence";
import { createTimelineStore } from "@/features/timeline/store";
import {
  buildVirtualTimeline,
  junctionPtsOf,
  type VirtualClip,
  type VirtualTimeline,
} from "@/features/timeline/virtualTime";
import type { Pts, Rational, Segment, TickCount } from "@/types/project";
import { planScrubSeek } from "./scrubSeekPlan";
import type { SnapBoundary } from "./scrubSnap";
import {
  areClipsInPlace,
  beginTrimAwait,
  calculateTrimLastFrameIndex,
  calculateTrimLimitPts,
  calculateTrimPreviewLayout,
  canCommitTrim,
  canTrimEdgeOf,
  clampTrimPts,
  collectTrimSnapBoundaries,
  createTrimSnapBoundaryCache,
  isTrimCurrent,
  isWithinTrimLimit,
  keepOutAtEnd,
  planSegmentTrimStart,
  planTrimCancel,
  planTrimRelease,
  rebaseTrimAwait,
  resolveTrimAwait,
  resolveTrimEdgeSpan,
  resolveTrimGridRate,
  resolveTrimStartPlayhead,
  resolveTrimTarget,
  shownTrimTarget,
  trimFrameIndexOf,
  trimNearestFrameIndexOf,
  trimScrubLeadSeconds,
  trimScrubPts,
  type SegmentTrim,
  type SegmentTrimPlayback,
  type SegmentTrimProbe,
  type SegmentTrimStartInput,
  type TrimAwait,
  type TrimPreviewEdges,
  type TrimReleasePlan,
  type TrimSample,
  type TrimSamplePlace,
  type TrimSequence,
  type TrimSnapSet,
  type TrimTarget,
} from "./segmentTrim";

const pts = (value: string) => value as Pts;

const SOURCE_ID = "source-1";
const REVISION = "/clip.mp4:100:200";

const tb90k: Rational = { n: 1, d: 90_000 };
const fps25: Rational = { n: 25, d: 1 };
/** One nominal frame at 25 fps on a 1/90000 time base. */
const FRAME = 3600;
/** The extent of the ruler: 10 s, 250 frames. Frame 249 is the last one. */
const TOTAL = 10;
const LAST_FRAME_PTS = String(249 * FRAME);

/** A constant 25 fps on a 1/90000 time base: the frame grid is exact. */
const gridProbe: SegmentTrimProbe = {
  videoStartPts: pts("0"),
  videoTimeBase: tb90k,
  avgFrameRate: fps25,
  rFrameRate: fps25,
};

/** The average and the real rate differ: a variable rate. */
const vfrProbe: SegmentTrimProbe = { ...gridProbe, rFrameRate: { n: 50, d: 1 } };

/** 23.976 fps on a 1/24 time base: one tick is almost a whole frame, a coarse time base. */
const coarseProbe: SegmentTrimProbe = {
  videoStartPts: pts("0"),
  videoTimeBase: { n: 1, d: 24 },
  avgFrameRate: { n: 24000, d: 1001 },
  rFrameRate: { n: 24000, d: 1001 },
};

function segment(
  id: string,
  inPts: string,
  outPts: string,
  sourceId = SOURCE_ID,
): Segment {
  return { id, sourceId, inPts: pts(inPts), outPts: pts(outPts) };
}

/** Segment a is frames 25 to 49 (1 s to 2 s). Segment b meets it at 2 s, as after a split. */
const segments: readonly Segment[] = [
  segment("a", "90000", "180000"),
  segment("b", "180000", "270000"),
  segment("c", "360000", "450000"),
  segment("foreign", "0", "900000", "source-2"),
];

function frame(mediaTime: number, inferred: string): PresentedFrame {
  return { mediaTime, inferredSourcePts: pts(inferred) };
}

/** A ready, paused source with frame 75 (3 s, PTS 270000) on screen and no seek pending. */
function playback(overrides: Partial<SegmentTrimPlayback> = {}): SegmentTrimPlayback {
  return {
    calibrationStatus: "ready",
    presentedFrame: frame(3, "270000"),
    seekTargetSeconds: null,
    approximateBrowserTimeSeconds: 3,
    attachedSourceRevisionKey: REVISION,
    isReady: true,
    isPlaying: false,
    ...overrides,
  };
}

function startInput(
  overrides: Partial<SegmentTrimStartInput> = {},
): SegmentTrimStartInput {
  return {
    segmentId: "a",
    edge: "out",
    segments,
    sourceId: SOURCE_ID,
    hasActiveSource: true,
    playback: playback(),
    probe: gridProbe,
    totalDurationSeconds: TOTAL,
    ...overrides,
  };
}

function startTrim(overrides: Partial<SegmentTrimStartInput> = {}): SegmentTrim {
  const trim = planSegmentTrimStart(startInput(overrides));
  if (trim === null) {
    throw new Error("the trim did not start");
  }
  return trim;
}

function snapAt(value: string): SnapBoundary {
  const seconds = Number(value) / 90_000;
  return { pts: pts(value), elapsedSeconds: seconds, ratio: seconds / TOTAL };
}

/** A target from the pointer position. */
function pointer(value: string): TrimTarget {
  return { pts: pts(value), snap: null, writesAtOnce: false };
}

/** A snap whose release writes its PTS at once. */
function exactSnap(value: string): TrimTarget {
  return { pts: pts(value), snap: snapAt(value), writesAtOnce: true };
}

function waitPlan(plan: TrimReleasePlan): Extract<TrimReleasePlan, { kind: "wait" }> {
  if (plan.kind !== "wait") {
    throw new Error(`expected a wait, got ${plan.kind}`);
  }
  return plan;
}

function snapsOf(trim: SegmentTrim): TrimSnapSet {
  return collectTrimSnapBoundaries({ trim, segments, totalDurationSeconds: TOTAL });
}

const NO_SNAPS: TrimSnapSet = {
  junctionPts: new Set(),
  boundaries: [],
  storedPts: new Set(),
  exactPts: new Set(),
};

/** The lane of one sample, and what it can snap to (`sampleAt`). */
interface SampleLane {
  readonly laneWidthPx: number;
  readonly totalDurationSeconds: number;
  readonly segments?: readonly Segment[];
  readonly isSnapSuppressed?: boolean;
}

/** The target of a sample `laneX` px from the start of a lane, with the calls of the timeline panel. */
function sampleAt(trim: SegmentTrim, laneX: number, lane: SampleLane): TrimTarget {
  const { laneWidthPx, totalDurationSeconds } = lane;
  const snaps = collectTrimSnapBoundaries({
    trim,
    segments: lane.segments ?? [],
    totalDurationSeconds,
  });
  const plan = planScrubSeek({
    pointerX: TIMELINE_GUTTER_WIDTH_PX + laneX,
    phase: "final",
    isDragSample: true,
    canSeek: true,
    canSeekExactly: true,
    canSeekApproximately: false,
    lane: { left: TIMELINE_GUTTER_WIDTH_PX, width: laneWidthPx },
    container: { left: 0, right: TIMELINE_GUTTER_WIDTH_PX + laneWidthPx },
    totalDurationSeconds,
    videoStartPts: trim.videoStartPts,
    videoTimeBase: trim.videoTimeBase,
    videoDurationTicks: null,
    boundaries: snaps.boundaries,
    isSnapSuppressed: lane.isSnapSuppressed ?? false,
    previousLaneX: null,
    previousDirection: 0,
  });
  const target = keepOutAtEnd({
    trim,
    target: resolveTrimTarget(trim, plan.request, plan.snap, snaps),
    snap: plan.snap,
    snaps,
    laneWidthPx,
    totalDurationSeconds,
  });
  if (target === null) {
    throw new Error("no target");
  }
  return target;
}

/** The PTS that a release on this target writes at once, or null when it writes none at once. */
function writtenPts(
  trim: SegmentTrim,
  target: TrimTarget,
  now: SegmentTrimPlayback,
): Pts | null {
  const plan = planTrimRelease(trim, target, now);
  return plan.kind === "write" ? plan.pts : null;
}

describe("calculateTrimLimitPts", () => {
  const a = segment("a", "90000", "180000");

  it("stops the In edge one nominal frame before the Out, and the Out one after the In", () => {
    expect(calculateTrimLimitPts("in", a, fps25, tb90k)).toBe(String(180000 - FRAME));
    expect(calculateTrimLimitPts("out", a, fps25, tb90k)).toBe(String(90000 + FRAME));
  });

  it("rounds the frame down for the In edge and up for the Out edge", () => {
    // 30000/1001 fps on a 1/1000 time base: one frame is 33.37 ticks.
    const ms = segment("m", "968", "1001");
    const rate = { n: 30000, d: 1001 };
    const tb = { n: 1, d: 1000 };
    expect(calculateTrimLimitPts("in", ms, rate, tb)).toBe("968");
    expect(calculateTrimLimitPts("out", ms, rate, tb)).toBe("1002");
  });

  it("lets the In edge reach a segment of one frame at 29.97 fps on a 1/1000 time base", () => {
    // Frame 30 starts at 1001 ms and frame 29 at 968 ms, as a container rounds them to the
    // millisecond. A limit rounded up (1001 - 34 = 967) would keep the In off frame 29.
    const trim = startTrim({
      segments: [segment("a", "0", "1001")],
      edge: "in",
      probe: {
        videoStartPts: pts("0"),
        videoTimeBase: { n: 1, d: 1000 },
        avgFrameRate: { n: 30000, d: 1001 },
        rFrameRate: { n: 30000, d: 1001 },
      },
      playback: playback({ presentedFrame: frame(0, "0") }),
    });
    expect(isWithinTrimLimit(trim, pts("968"))).toBe(true);
    expect(isWithinTrimLimit(trim, pts("969"))).toBe(false);
  });

  it("uses one tick without a nominal frame rate", () => {
    expect(calculateTrimLimitPts("in", a, null, tb90k)).toBe("179999");
    expect(calculateTrimLimitPts("out", a, null, tb90k)).toBe("90001");
  });

  it("gives no limit for an invalid pair, an invalid time base, or a limit outside i64", () => {
    expect(
      calculateTrimLimitPts("in", segment("x", "5", "5"), fps25, tb90k),
    ).toBeNull();
    expect(calculateTrimLimitPts("in", a, fps25, { n: 0, d: 1 })).toBeNull();
    const nearMin = segment("x", "-9223372036854775808", "-9223372036854775000");
    expect(calculateTrimLimitPts("in", nearMin, fps25, tb90k)).toBeNull();
  });
});

describe("resolveTrimGridRate", () => {
  it("gives the nominal rate of an exact frame grid", () => {
    expect(resolveTrimGridRate(gridProbe)).toEqual(fps25);
  });

  it("gives no rate for a variable rate, a coarse time base, or no probe", () => {
    expect(resolveTrimGridRate(vfrProbe)).toBeNull();
    expect(resolveTrimGridRate(coarseProbe)).toBeNull();
    expect(
      resolveTrimGridRate({ ...gridProbe, avgFrameRate: null, rFrameRate: null }),
    ).toBeNull();
    expect(resolveTrimGridRate(null)).toBeNull();
  });
});

/** The rates and time bases where the frame boundary margin is one tick (ADR 028). */
const oneTickMargin: readonly {
  readonly label: string;
  readonly probe: SegmentTrimProbe;
  readonly lastFrame: bigint;
  /** The nominal start of the last frame, rounded up to a tick. */
  readonly lastFramePts: string;
  /** A segment that ends a few frames into the source. */
  readonly segment: Segment;
  /** A segment whose In is the last frame. */
  readonly lastSegment: Segment;
}[] = [
  {
    label: "29.97 fps on 1/1000, 10010 ticks",
    probe: {
      videoStartPts: pts("0"),
      videoTimeBase: { n: 1, d: 1000 },
      videoDurationTicks: "10010" as TickCount,
      avgFrameRate: { n: 30000, d: 1001 },
      rFrameRate: { n: 30000, d: 1001 },
    },
    lastFrame: 299n,
    lastFramePts: "9977",
    segment: segment("a", "0", "1001"),
    lastSegment: segment("a", "9977", "10010"),
  },
  {
    label: "30 fps on 1/1000, 10000 ticks",
    probe: {
      videoStartPts: pts("0"),
      videoTimeBase: { n: 1, d: 1000 },
      videoDurationTicks: "10000" as TickCount,
      avgFrameRate: { n: 30, d: 1 },
      rFrameRate: { n: 30, d: 1 },
    },
    lastFrame: 299n,
    lastFramePts: "9967",
    segment: segment("a", "0", "1000"),
    lastSegment: segment("a", "9967", "10000"),
  },
  {
    label: "23.976 fps on 1/600, 25025 ticks",
    probe: {
      videoStartPts: pts("0"),
      videoTimeBase: { n: 1, d: 600 },
      videoDurationTicks: "25025" as TickCount,
      avgFrameRate: { n: 24000, d: 1001 },
      rFrameRate: { n: 24000, d: 1001 },
    },
    lastFrame: 999n,
    lastFramePts: "25000",
    segment: segment("a", "0", "751"),
    lastSegment: segment("a", "25000", "25025"),
  },
];

describe("calculateTrimLastFrameIndex", () => {
  it.each(oneTickMargin)(
    "names the last frame with a margin of one tick: $label",
    (grid) => {
      const rate = resolveTrimGridRate(grid.probe);
      expect(rate).not.toBeNull();
      if (rate !== null) {
        expect(calculateTrimLastFrameIndex(grid.probe, rate, null)).toBe(
          grid.lastFrame,
        );
      }
    },
  );

  it("names the frame count of the extent minus one", () => {
    expect(calculateTrimLastFrameIndex(gridProbe, fps25, TOTAL)).toBe(249n);
    // The reported duration in ticks wins over the extent of the ruler.
    const reported = { ...gridProbe, videoDurationTicks: "450000" as TickCount };
    expect(calculateTrimLastFrameIndex(reported, fps25, TOTAL)).toBe(124n);
  });

  it("is unknown without an extent", () => {
    expect(calculateTrimLastFrameIndex(gridProbe, fps25, null)).toBeNull();
    expect(calculateTrimLastFrameIndex(gridProbe, fps25, 0)).toBeNull();
  });

  describe("a WebM without videoDurationTicks, whose ruler ends a little after the video", () => {
    // The ruler uses the container duration, and the audio runs a few milliseconds longer
    // than the video.
    const webm: SegmentTrimProbe = {
      videoStartPts: pts("0"),
      videoTimeBase: { n: 1, d: 1000 },
      avgFrameRate: fps25,
      rFrameRate: fps25,
    };
    const fps2997: Rational = { n: 30000, d: 1001 };
    const webm2997: SegmentTrimProbe = {
      ...webm,
      avgFrameRate: fps2997,
      rFrameRate: fps2997,
    };

    it("keeps the cap on the last frame: 25 fps with a total of 10.01 s", () => {
      expect(calculateTrimLastFrameIndex(webm, fps25, 10.01)).toBe(249n);
      expect(calculateTrimLastFrameIndex(webm, fps25, 10.017)).toBe(249n);
    });

    it("keeps the cap on the last frame: 29.97 fps, 2 ms after the video", () => {
      // 300 frames end at 10.010 s.
      expect(calculateTrimLastFrameIndex(webm2997, fps2997, 10.012)).toBe(299n);
    });

    it("takes the rule of the video stream when the probe reports the extent in ticks", () => {
      // 376 ticks: frame 9 covers only 360 to 376, and it is still the last frame. The same
      // extent from the ruler is approximate and names frame 8.
      const reported: SegmentTrimProbe = {
        ...webm,
        videoDurationTicks: "376" as TickCount,
      };
      expect(calculateTrimLastFrameIndex(reported, fps25, 0.376)).toBe(9n);
      expect(calculateTrimLastFrameIndex(webm, fps25, 0.376)).toBe(8n);
    });
  });
});

describe("planSegmentTrimStart", () => {
  it("records the boundaries, the range, the grid and the playhead of the start", () => {
    expect(startTrim({ edge: "out" })).toEqual({
      segmentId: "a",
      edge: "out",
      sourceId: SOURCE_ID,
      axis: null,
      sourceRevisionKey: REVISION,
      videoStartPts: "0",
      videoTimeBase: tb90k,
      gridRate: fps25,
      originalPts: "180000",
      fixedPts: "90000",
      limitPts: "93600",
      lastFrameIndex: 249n,
      maxPts: LAST_FRAME_PTS,
      startPlayheadPts: "270000",
      startPlayheadIsFrame: true,
    });
    expect(startTrim({ edge: "in" })).toMatchObject({
      originalPts: "90000",
      fixedPts: "180000",
      limitPts: "176400",
      maxPts: null,
    });
  });

  it("never starts a trim off the exact frame grid, so the edge press stays the click", () => {
    expect(planSegmentTrimStart(startInput({ probe: vfrProbe }))).toBeNull();
    expect(
      planSegmentTrimStart(
        startInput({
          probe: coarseProbe,
          segments: [segment("a", "24", "48")],
          playback: playback({ presentedFrame: frame(0, "0") }),
        }),
      ),
    ).toBeNull();
  });

  it("needs the condition of Mark In and Mark Out: an active source and a ready calibration", () => {
    expect(planSegmentTrimStart(startInput({ hasActiveSource: false }))).toBeNull();
    for (const calibrationStatus of ["calibrating", "unavailable"] as const) {
      expect(
        planSegmentTrimStart(startInput({ playback: playback({ calibrationStatus }) })),
      ).toBeNull();
    }
  });

  it("needs a segment of the active source and a source with a start PTS", () => {
    expect(planSegmentTrimStart(startInput({ segmentId: "ghost" }))).toBeNull();
    expect(planSegmentTrimStart(startInput({ segmentId: "foreign" }))).toBeNull();
    expect(planSegmentTrimStart(startInput({ sourceId: null }))).toBeNull();
    expect(planSegmentTrimStart(startInput({ probe: null }))).toBeNull();
    expect(
      planSegmentTrimStart(
        startInput({ probe: { ...gridProbe, videoStartPts: null } }),
      ),
    ).toBeNull();
    expect(
      planSegmentTrimStart(
        startInput({ playback: playback({ attachedSourceRevisionKey: null }) }),
      ),
    ).toBeNull();
    expect(
      planSegmentTrimStart(startInput({ segments: [segment("a", "180000", "90000")] })),
    ).toBeNull();
  });

  it("gives an Out edge on the last frame no room, so the press stays the click", () => {
    // The In is on frame 249, the last frame of the extent, and the stored Out lies less than
    // half a frame after it, so the Out does not raise the last frame.
    const last = [segment("a", LAST_FRAME_PTS, "897000")];
    expect(planSegmentTrimStart(startInput({ segments: last }))).toBeNull();
    // The In edge of that segment can still move.
    expect(
      planSegmentTrimStart(startInput({ segments: last, edge: "in" })),
    ).not.toBeNull();
  });

  it("raises the last frame of an Out edge to a stored Out after the end of the extent", () => {
    // A stored Out is a frame that the browser showed. An Out on frame 250 says that the extent
    // of 10 s ends before the end of the last frame, so the Out edge can stay on its frame.
    const trim = startTrim({ segments: [segment("a", LAST_FRAME_PTS, "900000")] });
    expect(trim.lastFrameIndex).toBe(250n);
    expect(trim.maxPts).toBe("900000");
    expect(trim.limitPts).toBe("900000");
  });

  it("takes the drawn position as the start while a grid step is pending", () => {
    // A frame step shows the nominal start of its target while it runs, and not the frame on
    // screen, so the snap target and the Escape return stay where the playhead was drawn.
    const trim = startTrim({
      playback: playback({
        presentedFrame: frame(3, "270000"),
        seekTargetSeconds: 3.04,
      }),
    });
    expect(trim.startPlayheadPts).toBe("273600");
    expect(trim.startPlayheadIsFrame).toBe(false);
  });
});

describe("resolveTrimStartPlayhead", () => {
  it("takes the frame on screen only when no seek is pending", () => {
    expect(resolveTrimStartPlayhead(playback(), pts("0"), tb90k)).toEqual({
      pts: "270000",
      isFrame: true,
    });
    expect(
      resolveTrimStartPlayhead(playback({ seekTargetSeconds: 0.5 }), pts("0"), tb90k),
    ).toEqual({ pts: "45000", isFrame: false });
  });

  it("takes the approximate clock with no frame and no target", () => {
    expect(
      resolveTrimStartPlayhead(
        playback({ presentedFrame: null, approximateBrowserTimeSeconds: 2 }),
        pts("0"),
        tb90k,
      ),
    ).toEqual({ pts: "180000", isFrame: false });
  });
});

describe("the frame grid of a trim", () => {
  const trim = startTrim();

  it("names the nominal frame of a target by the ADR 028 rule", () => {
    // A whole number of ticks for each frame: the frame starts lie on the tick grid.
    expect(trimFrameIndexOf(trim, pts("180000"))).toBe(50n);
    expect(trimFrameIndexOf(trim, pts("183599"))).toBe(50n);
    expect(trimFrameIndexOf(trim, pts("183600"))).toBe(51n);
    expect(trimFrameIndexOf(trim, pts("179999"))).toBe(49n);
    expect(trimFrameIndexOf(trim, pts("-1"))).toBeNull();
  });

  it("counts a real frame start one tick before its nominal start as its own frame", () => {
    // 29.97 fps on a 1/1000 time base: frame 30 starts at 1001 ms, and a container can round
    // a start down by up to one tick.
    const ntscMs: Rational = { n: 30000, d: 1001 };
    const ms = startTrim({
      segments: [segment("a", "0", "2002")],
      probe: {
        videoStartPts: pts("0"),
        videoTimeBase: { n: 1, d: 1000 },
        avgFrameRate: ntscMs,
        rFrameRate: ntscMs,
      },
      playback: playback({ presentedFrame: frame(0, "0") }),
    });
    expect(trimFrameIndexOf(ms, pts("1000"))).toBe(30n);
    expect(trimFrameIndexOf(ms, pts("999"))).toBe(29n);
  });

  it("rounds a presented frame to the nearest nominal frame", () => {
    expect(trimNearestFrameIndexOf(trim, pts("180000"))).toBe(50n);
    expect(trimNearestFrameIndexOf(trim, pts("180001"))).toBe(50n);
    expect(trimNearestFrameIndexOf(trim, pts("179999"))).toBe(50n);
    expect(trimNearestFrameIndexOf(trim, pts("181800"))).toBe(51n);
    expect(trimNearestFrameIndexOf(trim, pts("181799"))).toBe(50n);
    expect(trimNearestFrameIndexOf(trim, pts("-1"))).toBeNull();
  });

  it("counts frames from the start PTS of the source", () => {
    const shifted = startTrim({
      segments: [segment("a", "91000", "181000")],
      probe: { ...gridProbe, videoStartPts: pts("1000") },
    });
    expect(trimFrameIndexOf(shifted, pts("181000"))).toBe(50n);
    expect(trimNearestFrameIndexOf(shifted, pts("181000"))).toBe(50n);
    expect(shifted.maxPts).toBe(String(1000 + 249 * FRAME));
  });
});

describe("the range of a trim", () => {
  it("keeps the Out edge between its limit and the last frame, and the In at or before its limit", () => {
    const out = startTrim({ edge: "out" });
    expect(isWithinTrimLimit(out, pts("93600"))).toBe(true);
    expect(isWithinTrimLimit(out, pts("93599"))).toBe(false);
    expect(isWithinTrimLimit(out, pts(LAST_FRAME_PTS))).toBe(true);
    expect(isWithinTrimLimit(out, pts("896401"))).toBe(false);
    expect(clampTrimPts(out, pts("10"))).toBe("93600");
    expect(clampTrimPts(out, pts("500000"))).toBe("500000");
    // The end of the lane, and a pointer past it, stop on the last frame.
    expect(clampTrimPts(out, pts("900000"))).toBe(LAST_FRAME_PTS);
    expect(clampTrimPts(out, pts("990000"))).toBe(LAST_FRAME_PTS);

    const inEdge = startTrim({ edge: "in" });
    expect(isWithinTrimLimit(inEdge, pts("176400"))).toBe(true);
    expect(isWithinTrimLimit(inEdge, pts("176401"))).toBe(false);
    expect(clampTrimPts(inEdge, pts("900000"))).toBe("176400");
  });

  it("has no cap on the Out edge without an extent", () => {
    const out = startTrim({ totalDurationSeconds: null });
    expect(out.maxPts).toBeNull();
    expect(isWithinTrimLimit(out, pts("990000"))).toBe(true);
  });
});

describe("isTrimCurrent", () => {
  it("holds while the calibration, the element and the source of the start hold", () => {
    const trim = startTrim();
    expect(isTrimCurrent(trim, playback())).toBe(true);
    expect(isTrimCurrent(trim, playback({ calibrationStatus: "unavailable" }))).toBe(
      false,
    );
    expect(isTrimCurrent(trim, playback({ isReady: false }))).toBe(false);
    expect(isTrimCurrent(trim, playback({ attachedSourceRevisionKey: "other" }))).toBe(
      false,
    );
  });
});

/** The axis of clips that meet at these ticks. The last clip ends at the end of the extent. */
function axisOf(...junctions: readonly number[]): VirtualTimeline {
  const facts = [...junctions, TOTAL * 90_000].map((end, index): SequenceSource => {
    const ticks = String(end - (junctions[index - 1] ?? 0));
    return {
      id: `source ${index}`,
      videoTimeBase: tb90k,
      videoStartPts: pts("0"),
      videoEndPts: pts(ticks),
      videoDurationTicks: ticks as TickCount,
      approximateDurationSeconds: null,
    };
  });
  const axis = buildVirtualTimeline(
    facts.map(({ id }, index) => ({ id: `clip ${index}`, sourceId: id })),
    new Map(facts.map((one) => [one.id, one])),
  );
  if (axis === null) {
    throw new Error("the clips have no axis");
  }
  return axis;
}

function sequenceWith(axis: VirtualTimeline): TrimSequence {
  return { virtual: axis, sources: {}, attachedClipId: null };
}

describe("areClipsInPlace", () => {
  it("compares the clips of the start with the ones of the axis now", () => {
    const trim = startTrim({ sequence: sequenceWith(axisOf(126_000, 270_000)) });
    expect(areClipsInPlace(trim, axisOf(126_000, 270_000))).toBe(true);
    expect(areClipsInPlace(trim, axisOf(126_000, 270_000, 360_000))).toBe(true);
    for (const now of [axisOf(126_000, 270_001), axisOf(126_000), null]) {
      expect(areClipsInPlace(trim, now)).toBe(false);
    }
  });

  it("is true for a trim that started with one clip", () => {
    for (const now of [axisOf(126_000), axisOf(), null]) {
      expect(areClipsInPlace(startTrim(), now)).toBe(true);
    }
  });
});

describe("collectTrimSnapBoundaries", () => {
  const collect = (trim: SegmentTrim) =>
    snapsOf(trim).boundaries.map(({ pts: v }) => v);

  it("snaps an Out edge to the other boundaries and the start frame", () => {
    const trim = startTrim({
      edge: "out",
      playback: playback({ presentedFrame: frame(2.5, "225000") }),
    });
    // The In of a lies beyond the limit. The Out that the trim moves is no target, but the In
    // of b shares that PTS and stays.
    expect(collect(trim)).toEqual(["180000", "225000", "270000", "360000", "450000"]);
    // Each of them writes its PTS at once: the start is the frame on screen.
    expect([...snapsOf(trim).exactPts].sort()).toEqual(
      ["180000", "225000", "270000", "360000", "450000", "90000"].sort(),
    );
  });

  it("snaps an In edge only on its side of the limit, and never to its own boundary", () => {
    expect(collect(startTrim({ edge: "in" }))).toEqual([]);
    // The In of b is no target, but the Out of a shares that PTS and stays.
    expect(collect(startTrim({ segmentId: "b", edge: "in" }))).toEqual([
      "90000",
      "180000",
    ]);
  });

  it("keeps a drawn start as a target, but not as a value to write at once", () => {
    const trim = startTrim({
      playback: playback({
        presentedFrame: frame(2, "180000"),
        seekTargetSeconds: 2.5,
      }),
    });
    expect(collect(trim)).toContain("225000");
    expect(snapsOf(trim).exactPts.has("225000")).toBe(false);
  });

  it("leaves out a boundary after the last frame of the source", () => {
    // Segment z ends at the end of the source, after the last frame (frame 249).
    const ends = [segment("a", "90000", "180000"), segment("z", "450000", "900000")];
    const trim = startTrim({ segments: ends });
    expect(
      collectTrimSnapBoundaries({
        trim,
        segments: ends,
        totalDurationSeconds: TOTAL,
      }).boundaries.map(({ pts: value }) => value),
    ).toEqual(["270000", "450000"]);
  });

  it("gives nothing without a usable extent", () => {
    expect(
      collectTrimSnapBoundaries({
        trim: startTrim(),
        segments,
        totalDurationSeconds: null,
      }).boundaries,
    ).toEqual([]);
  });

  it("builds the list again only when an input changes identity", () => {
    const read = createTrimSnapBoundaryCache();
    const source = { trim: startTrim(), segments, totalDurationSeconds: TOTAL };
    const first = read(source);
    expect(read({ ...source })).toBe(first);
    expect(read({ ...source, trim: startTrim() })).not.toBe(first);
  });

  it("snaps to each junction in the range of the trim, and writes its PTS at once", () => {
    const sequence = sequenceWith(axisOf(45_000, 126_000, 270_000));
    const out = snapsOf(startTrim({ edge: "out", sequence }));
    // The first junction is in front of the limit. The third junction shares the PTS of the Out of b.
    expect(out.boundaries.map(({ pts: value }) => value)).toEqual([
      "126000",
      "180000",
      "270000",
      "360000",
      "450000",
    ]);
    expect(out.exactPts.has("126000")).toBe(true);
    // A junction is no stored boundary (`keepOutAtEnd`).
    expect(out.storedPts.has("126000")).toBe(false);
    expect(out.storedPts.has("270000")).toBe(true);
    const inTrim = startTrim({ edge: "in", sequence });
    const both = snapsOf(inTrim);
    expect(both.boundaries.map(({ pts: value }) => value)).toEqual(["45000", "126000"]);
    const targetAt = (value: string) => {
      const snap = snapAt(value);
      return resolveTrimTarget(inTrim, { kind: "pts", pts: snap.pts }, snap, both);
    };
    const target = targetAt("126000");
    expect(target).toEqual({ ...exactSnap("126000"), atJunction: true });
    // The seek goes to the PTS of the junction, and not to its nominal frame.
    expect(planTrimRelease(inTrim, target, playback())).toEqual({
      kind: "write",
      pts: "126000",
      seek: { kind: "pts", pts: "126000" },
    });
    expect(targetAt("90000")?.atJunction).toBeUndefined();
  });
});

describe("resolveTrimTarget", () => {
  const trim = startTrim({ edge: "out" });
  const snaps = snapsOf(trim);

  it("keeps a snap in the range, and marks a stored one to write at once", () => {
    const snap = snapAt("360000");
    expect(
      resolveTrimTarget(trim, { kind: "pts", pts: snap.pts }, snap, snaps),
    ).toEqual({
      pts: "360000",
      snap,
      writesAtOnce: true,
    });
  });

  it("clamps a pointer target to the range, and a clamped target has no snap", () => {
    expect(
      resolveTrimTarget(trim, { kind: "pts", pts: pts("12345") }, null, snaps),
    ).toEqual(pointer("93600"));
    expect(
      resolveTrimTarget(trim, { kind: "pts", pts: pts("900000") }, null, snaps),
    ).toEqual(pointer(LAST_FRAME_PTS));
    const beyond = snapAt("90000");
    expect(
      resolveTrimTarget(trim, { kind: "pts", pts: beyond.pts }, beyond, snaps),
    ).toEqual(pointer("93600"));
  });

  it("gives no target without a PTS request", () => {
    expect(resolveTrimTarget(trim, null, null, snaps)).toBeNull();
    expect(
      resolveTrimTarget(trim, { kind: "seconds", seconds: 2 }, null, snaps),
    ).toBeNull();
  });
});

describe("shownTrimTarget", () => {
  const trim = startTrim();
  /** The pointer is at 4.4 s, on a lane with 125 px for each second. */
  const place: TrimSamplePlace = {
    pointerX: 650,
    lane: { left: 100, width: 1250 },
    container: { left: 4, right: 1100 },
    totalDurationSeconds: TOTAL,
  };
  const target = pointer("396000");
  const last: TrimSample = { ...place, target };
  /** The time that the playhead shows for that target. */
  const DRAWN = 4.4;
  /** The same pointer on a lane with 100 px for each second. It is at 5.5 s there. */
  const moved: TrimSamplePlace = { ...place, lane: { left: 100, width: 1000 } };

  it.each<[string, Partial<TrimSamplePlace>]>([
    ["the lane has another width", { lane: { left: 100, width: 1000 } }],
    ["the lane has another left edge", { lane: { left: 60, width: 1250 } }],
    ["the view has another left edge", { container: { left: 8, right: 1100 } }],
    ["the view has another right edge", { container: { left: 4, right: 1000 } }],
  ])("gives the target of the sample before when %s", (_, change) => {
    const now = { ...place, ...change };
    expect(shownTrimTarget(trim, last, now, DRAWN, null)).toBe(target);
  });

  it("gives none when the lane has another extent", () => {
    for (const totalDurationSeconds of [4, 11]) {
      for (const now of [place, moved]) {
        const other = { ...now, totalDurationSeconds };
        expect(shownTrimTarget(trim, last, other, DRAWN, null)).toBeNull();
      }
    }
  });

  it("gives none when the lane and its view are the same, also when the pointer moved by 1 px", () => {
    for (const pointerX of [650, 651]) {
      const now: TrimSamplePlace = {
        pointerX,
        lane: { left: 100, width: 1250 },
        container: { left: 4, right: 1100 },
        totalDurationSeconds: TOTAL,
      };
      expect(shownTrimTarget(trim, last, now, DRAWN, null)).toBeNull();
    }
  });

  it.each<[string, number, TrimTarget | null]>([
    [
      "gives the target with the pointer 2.9 px to the right of its last place",
      2.9,
      target,
    ],
    [
      "gives the target with the pointer 2.9 px to the left of its last place",
      -2.9,
      target,
    ],
    ["gives none with the pointer 3 px to the right of its last place", 3, null],
    ["gives none with the pointer 3 px to the left of its last place", -3, null],
  ])("%s", (_, distancePx, expected) => {
    const now = { ...moved, pointerX: 650 + distancePx };
    expect(shownTrimTarget(trim, last, now, DRAWN, null)).toBe(expected);
  });

  it("gives none for a video when the playhead is at least 1 µs from where the scrub went", () => {
    for (const drawn of [DRAWN - 0.04, DRAWN + 0.04, 0, Number.NaN]) {
      expect(shownTrimTarget(trim, last, moved, drawn, null)).toBeNull();
    }
    // On a sequence, the time of a seek target is the sum of two doubles.
    expect(shownTrimTarget(trim, last, moved, DRAWN + 1e-9, null)).toBe(target);
    // An In that the drag took to 0 s. Then a pan moves the lane 40 px to the left.
    const inTrim = startTrim({ edge: "in" });
    const start = pointer("0");
    const atStart: TrimSample = { ...place, pointerX: 100, target: start };
    const panned: TrimSamplePlace = {
      ...place,
      pointerX: 100,
      lane: { left: 60, width: 1250 },
    };
    expect(shownTrimTarget(inTrim, atStart, panned, 0.9e-6, null)).toBe(start);
    expect(shownTrimTarget(inTrim, atStart, panned, 1e-6, null)).toBeNull();
  });

  it("gives a target that keeps the Out at each place of the playhead", () => {
    const keeps: TrimTarget = { ...exactSnap("396000"), keepsOut: true };
    const kept: TrimSample = { ...last, target: keeps };
    expect(shownTrimTarget(trim, kept, moved, 0, null)).toBe(keeps);
  });

  it("gives none when the drag has no sample yet, or when the last one had no target", () => {
    expect(shownTrimTarget(trim, null, moved, DRAWN, null)).toBeNull();
    const empty: TrimSample = { ...last, target: null };
    expect(shownTrimTarget(trim, empty, moved, DRAWN, null)).toBeNull();
  });
});

describe("planTrimRelease", () => {
  const trim = startTrim({ edge: "out" });
  /** The scrub seek of the drag is pending, and its frame 75 (3 s) is on screen. */
  const scrubbed = playback({ seekTargetSeconds: 3.01 });

  it("writes the frame on screen at once when it rounds to the frame of the target", () => {
    // Target 273000 lies in frame 75, the frame on screen. The scrub target never clears, so
    // this is the release after a pause on a frame.
    expect(planTrimRelease(trim, pointer("273000"), scrubbed)).toEqual({
      kind: "write",
      pts: "270000",
      seek: { kind: "frame", frameIndex: 75n },
    });
    // With no seek pending, it sends no seek.
    expect(planTrimRelease(trim, pointer("273000"), playback())).toEqual({
      kind: "write",
      pts: "270000",
      seek: null,
    });
  });

  it("seeks to the target frame and waits for it when the frame on screen is another one", () => {
    expect(planTrimRelease(trim, pointer("275000"), scrubbed)).toEqual({
      kind: "wait",
      frameIndex: 76n,
    });
    expect(
      planTrimRelease(trim, pointer("275000"), playback({ presentedFrame: null })),
    ).toEqual({ kind: "wait", frameIndex: 76n });
  });

  it("keeps the frame inside the range", () => {
    // The limit of the In is frame 49, the frame before the Out at frame 50.
    const inEdge = startTrim({ edge: "in" });
    expect(
      waitPlan(planTrimRelease(inEdge, pointer("176400"), scrubbed)).frameIndex,
    ).toBe(49n);
    // Frame 26 is the first frame after the In at frame 25.
    expect(waitPlan(planTrimRelease(trim, pointer("93600"), scrubbed)).frameIndex).toBe(
      26n,
    );
  });

  it.each(oneTickMargin)(
    "stops an Out edge at the end of the source on the last frame: $label",
    (grid) => {
      const trim = startTrim({
        probe: grid.probe,
        segments: [grid.segment],
        playback: playback({ presentedFrame: frame(0, "0") }),
        totalDurationSeconds: null,
      });
      expect(trim.lastFrameIndex).toBe(grid.lastFrame);
      expect(trim.maxPts).toBe(grid.lastFramePts);
      const extent = String(grid.probe.videoDurationTicks);
      for (const end of [extent, String(Number(extent) + 500)]) {
        expect(clampTrimPts(trim, pts(end))).toBe(grid.lastFramePts);
        expect(
          waitPlan(planTrimRelease(trim, pointer(end), playback())).frameIndex,
        ).toBe(grid.lastFrame);
      }
      // The Out edge of a segment whose In is the last frame has no room. Its stored Out at the
      // end of the extent raises the last frame by one, but the limit, the In plus the
      // rounded-up interval, lies one tick after the nominal start of that frame.
      expect(
        planSegmentTrimStart(
          startInput({
            probe: grid.probe,
            segments: [grid.lastSegment],
            playback: playback({ presentedFrame: frame(0, "0") }),
            totalDurationSeconds: null,
          }),
        ),
      ).toBeNull();
    },
  );

  it("stops an Out edge at the end of the source on the last frame", () => {
    // The end of the lane maps to the end of the extent, where no frame starts: frame 250
    // does not exist, and a seek to it would show frame 249.
    for (const end of ["900000", "990000"]) {
      expect(waitPlan(planTrimRelease(trim, pointer(end), scrubbed)).frameIndex).toBe(
        249n,
      );
    }
  });

  it("writes a snap at once and seeks to its frame with seekToFrameIndex", () => {
    expect(planTrimRelease(trim, exactSnap("360000"), scrubbed)).toEqual({
      kind: "write",
      pts: "360000",
      seek: { kind: "frame", frameIndex: 100n },
    });
  });

  it("writes the start frame at once, with no seek while it is still on screen", () => {
    expect(planTrimRelease(trim, exactSnap("270000"), playback())).toEqual({
      kind: "write",
      pts: "270000",
      seek: null,
    });
  });

  it("commits a snap to a drawn start through its frame, and never writes it at once", () => {
    const drawn: TrimTarget = {
      pts: pts("225000"),
      snap: snapAt("225000"),
      writesAtOnce: false,
    };
    expect(planTrimRelease(trim, drawn, scrubbed)).toEqual({
      kind: "wait",
      frameIndex: 62n,
    });
  });

  it("drops a release with no target, a lost calibration, or a new source", () => {
    expect(planTrimRelease(trim, null, playback())).toEqual({ kind: "drop" });
    expect(
      planTrimRelease(
        trim,
        pointer("230000"),
        playback({ calibrationStatus: "unavailable" }),
      ),
    ).toEqual({ kind: "drop" });
    expect(
      planTrimRelease(
        trim,
        pointer("230000"),
        playback({ attachedSourceRevisionKey: "other" }),
      ),
    ).toEqual({ kind: "drop" });
  });
});

describe("an extent that ends before the last frame", () => {
  // A WebM file at 25 fps on a 1/1000 time base, with no videoDurationTicks. Its Matroska
  // Duration is the start of the last block, and not its end: 9.96 s for frames 0 to 249. The
  // extent of the ruler then holds 249 frames, and its last frame is frame 248 at 9920.
  const webmProbe: SegmentTrimProbe = {
    videoStartPts: pts("0"),
    videoTimeBase: { n: 1, d: 1000 },
    avgFrameRate: fps25,
    rFrameRate: fps25,
  };
  const DURATION = 9.96;
  /** Segment a ends with a stored Out on frame 249, the last frame of the source. */
  const onLastFrame = segment("a", "4000", "9960");
  const scrubbed = playback({ seekTargetSeconds: 9.5 });

  function startWebmTrim(
    overrides: Partial<SegmentTrimStartInput> = {},
    totalDurationSeconds = DURATION,
  ): SegmentTrim {
    return startTrim({
      probe: webmProbe,
      segments: [onLastFrame],
      playback: playback({ presentedFrame: frame(9.96, "9960") }),
      totalDurationSeconds,
      ...overrides,
    });
  }

  it("raises the last frame of an Out edge to the frame of the stored Out", () => {
    expect(calculateTrimLastFrameIndex(webmProbe, fps25, DURATION)).toBe(248n);
    const trim = startWebmTrim();
    expect(trim.lastFrameIndex).toBe(249n);
    expect(trim.maxPts).toBe("9960");
  });

  it("keeps the Out edge on the last frame when the ruler ends a little after the video", () => {
    // A container duration of 10.01 s: the audio runs 10 ms longer than the 250 frames.
    const trim = startWebmTrim({}, 10.01);
    expect(trim.lastFrameIndex).toBe(249n);
    expect(trim.maxPts).toBe("9960");
  });

  it("does not move the stored Out back on the first move of the drag", () => {
    const trim = startWebmTrim();
    const snaps = collectTrimSnapBoundaries({
      trim,
      segments: [onLastFrame],
      totalDurationSeconds: DURATION,
    });
    // The end of the lane is the stored Out. A pointer past the end stops there too.
    for (const at of ["9960", "9990"]) {
      expect(
        resolveTrimTarget(trim, { kind: "pts", pts: pts(at) }, null, snaps),
      ).toEqual(pointer("9960"));
    }
    expect(clampTrimPts(trim, pts("9950"))).toBe("9950");
  });

  it("releases an Out edge at the end of the lane on the frame of the stored Out", () => {
    const trim = startWebmTrim();
    expect(waitPlan(planTrimRelease(trim, pointer("9960"), scrubbed)).frameIndex).toBe(
      249n,
    );
  });

  it("keeps the cap of the extent for a stored Out before the last frame", () => {
    const trim = startWebmTrim({ segments: [segment("a", "4000", "8000")] });
    expect(trim.lastFrameIndex).toBe(248n);
    expect(trim.maxPts).toBe("9920");
    expect(clampTrimPts(trim, pts("9960"))).toBe("9920");
  });

  it("does not stop an In edge at the last frame of the extent", () => {
    // A Duration of 9.92 s: the extent holds 248 frames, and its last frame is frame 247. The
    // In of segment a can still move to frame 248, the frame before the Out on frame 249.
    const trim = startWebmTrim({ edge: "in" }, 9.92);
    expect(trim.lastFrameIndex).toBe(247n);
    expect(waitPlan(planTrimRelease(trim, pointer("9920"), scrubbed)).frameIndex).toBe(
      248n,
    );
  });
});

describe("beginTrimAwait", () => {
  const trim = startTrim();
  const plan = waitPlan(
    planTrimRelease(trim, pointer("275000"), playback({ seekTargetSeconds: 3 })),
  );
  // seekToFrameIndex shows the nominal start of frame 76 as the display target.
  const after = playback({ presentedFrame: null, seekTargetSeconds: 3.04 });

  it("waits for frame J, with the display target of the seek", () => {
    expect(beginTrimAwait(trim, plan, after)).toEqual({
      trim,
      frameIndex: 76n,
      awaitedTargetSeconds: 3.04,
    });
  });

  it("does not wait on a source that can no longer commit, or during playback", () => {
    expect(
      beginTrimAwait(trim, plan, { ...after, calibrationStatus: "unavailable" }),
    ).toBeNull();
    expect(beginTrimAwait(trim, plan, { ...after, isPlaying: true })).toBeNull();
  });

  it("waits through a cold switch, and takes the target of the release once it ends", () => {
    // The release came while the next clip loads: its seek has no target yet.
    const switching = {
      ...after,
      calibrationStatus: "calibrating" as const,
      isReady: false,
      seekTargetSeconds: null,
      switching: true,
    };
    const awaiting = beginTrimAwait(trim, plan, switching);
    expect(awaiting?.duringSwitch).toBe(true);
    if (awaiting === null) {
      throw new Error("no wait");
    }
    // A new target during the switch does not drop the trim.
    const seeking = { ...switching, seekTargetSeconds: 3.04 };
    expect(resolveTrimAwait(awaiting, seeking)).toEqual({ kind: "wait" });
    expect(rebaseTrimAwait(awaiting, seeking)).toBe(awaiting);
    // The switch ends with the target of the release seek. It becomes the awaited target, and a
    // later request drops the trim again.
    const settled = { ...after, seekTargetSeconds: 3.04, switching: false };
    const rebased = rebaseTrimAwait(awaiting, settled);
    expect(rebased).toEqual({ trim, frameIndex: 76n, awaitedTargetSeconds: 3.04 });
    expect(resolveTrimAwait(rebased, settled)).toEqual({ kind: "wait" });
    expect(resolveTrimAwait(rebased, { ...settled, seekTargetSeconds: 5 })).toEqual({
      kind: "drop",
    });
  });
});

describe("resolveTrimAwait", () => {
  const trim = startTrim();
  const awaiting: TrimAwait = { trim, frameIndex: 76n, awaitedTargetSeconds: 3.04 };
  const pending = playback({ presentedFrame: null, seekTargetSeconds: 3.04 });

  it("writes a frame on screen that rounds to J, also while the target is set", () => {
    expect(
      resolveTrimAwait(awaiting, { ...pending, presentedFrame: frame(3.04, "273600") }),
    ).toEqual({ kind: "write", pts: "273600" });
    // A real start one tick after the nominal start still rounds to frame 76.
    expect(
      resolveTrimAwait(awaiting, {
        ...pending,
        presentedFrame: frame(3.04, "273601"),
        seekTargetSeconds: null,
      }),
    ).toEqual({ kind: "write", pts: "273601" });
  });

  it("writes a frame of J whichever callback put it on screen", () => {
    // A late callback of the drag that arrives out of order, or the frame on screen at the
    // first check after the seek: a frame of index J is frame J on the exact grid.
    const early = frame(3.04, "273600");
    expect(resolveTrimAwait(awaiting, { ...pending, presentedFrame: early })).toEqual({
      kind: "write",
      pts: "273600",
    });
  });

  it("never writes a late frame of another frame, even when it clears the target", () => {
    // A callback for the frame of the scrub, composited before the seek completed, arrives
    // after it and clears the display target. It is not the frame that the user chose.
    expect(
      resolveTrimAwait(awaiting, {
        ...pending,
        presentedFrame: frame(3, "270000"),
        seekTargetSeconds: null,
      }),
    ).toEqual({ kind: "wait" });
  });

  it("drops a wait that a later request replaced", () => {
    expect(resolveTrimAwait(awaiting, { ...pending, seekTargetSeconds: 5 })).toEqual({
      kind: "drop",
    });
  });

  it("keeps the wait when the target clears with no frame of J", () => {
    expect(resolveTrimAwait(awaiting, { ...pending, seekTargetSeconds: null })).toEqual(
      {
        kind: "wait",
      },
    );
    expect(resolveTrimAwait(awaiting, pending)).toEqual({ kind: "wait" });
  });

  it("drops a wait on a calibration loss, a new source, a lost element or playback", () => {
    for (const change of [
      { calibrationStatus: "unavailable" as const },
      { attachedSourceRevisionKey: "other" },
      { isReady: false },
      { isPlaying: true },
    ]) {
      expect(
        resolveTrimAwait(awaiting, {
          ...pending,
          presentedFrame: frame(3.04, "273600"),
          ...change,
        }),
      ).toEqual({ kind: "drop" });
    }
  });
});

describe("canCommitTrim", () => {
  const trim = startTrim({ edge: "out" });

  it("allows a write while the segment holds the boundaries of the start", () => {
    expect(canCommitTrim(trim, segments, SOURCE_ID, pts("273600"))).toBe(true);
  });

  it("refuses a segment that changed, went away or left the source", () => {
    expect(
      canCommitTrim(trim, [segment("a", "90000", "200000")], SOURCE_ID, pts("273600")),
    ).toBe(false);
    expect(
      canCommitTrim(trim, [segment("a", "95000", "180000")], SOURCE_ID, pts("273600")),
    ).toBe(false);
    expect(canCommitTrim(trim, [], SOURCE_ID, pts("273600"))).toBe(false);
    expect(canCommitTrim(trim, segments, "source-2", pts("273600"))).toBe(false);
  });

  it("refuses a write that breaks inPts < outPts", () => {
    expect(canCommitTrim(trim, segments, SOURCE_ID, pts("90000"))).toBe(false);
    expect(
      canCommitTrim(startTrim({ edge: "in" }), segments, SOURCE_ID, pts("180000")),
    ).toBe(false);
  });
});

describe("planTrimCancel", () => {
  it("returns to the frame of the start through its nominal frame", () => {
    const trim = startTrim();
    expect(
      planTrimCancel(trim, playback({ presentedFrame: null, seekTargetSeconds: 2.5 })),
    ).toEqual({ kind: "frame", frameIndex: 75n });
  });

  it("returns to the frame of the drawn position when a seek was pending at the start", () => {
    // A grid step to frame 76 was pending, and the playhead was drawn at its nominal start.
    const trim = startTrim({
      playback: playback({
        presentedFrame: frame(3, "270000"),
        seekTargetSeconds: 3.04,
      }),
    });
    expect(
      planTrimCancel(trim, playback({ presentedFrame: null, seekTargetSeconds: 2.5 })),
    ).toEqual({ kind: "frame", frameIndex: 76n });
  });

  it("sends no seek when the start frame is still on screen with no seek pending", () => {
    expect(planTrimCancel(startTrim(), playback())).toBeNull();
  });

  it("sends no seek without a start PTS or without the calibration", () => {
    const trim = startTrim();
    expect(planTrimCancel({ ...trim, startPlayheadPts: null }, playback())).toBeNull();
    expect(
      planTrimCancel(trim, playback({ calibrationStatus: "unavailable" })),
    ).toBeNull();
  });
});

describe("calculateTrimPreviewLayout", () => {
  /** The edges of the trim of a video. */
  const edges = (edge: "in" | "out", fixedPts: string): TrimPreviewEdges => ({
    edge,
    fixedPts: pts(fixedPts),
    targetPts: null,
  });

  it("spans from the fixed edge to the displayed position", () => {
    expect(
      calculateTrimPreviewLayout(edges("out", "90000"), 3, pts("0"), tb90k, TOTAL),
    ).toEqual({
      leftPercent: 10,
      widthPercent: 20,
      left: "10%",
      width: "20%",
    });
    expect(
      calculateTrimPreviewLayout(edges("in", "180000"), 0.5, pts("0"), tb90k, TOTAL),
    ).toEqual({ leftPercent: 5, widthPercent: 15, left: "5%", width: "15%" });
  });

  it("spans to the target of an audio source, at each place of the playhead (ADR 109)", () => {
    const out = { ...edges("out", "90000"), targetPts: pts("270000") };
    const start = { ...edges("in", "180000"), targetPts: pts("45000") };
    for (const displayed of [0, 0.5, 3, 9]) {
      expect(
        calculateTrimPreviewLayout(out, displayed, pts("0"), tb90k, TOTAL),
      ).toMatchObject({ leftPercent: 10, widthPercent: 20 });
      expect(
        calculateTrimPreviewLayout(start, displayed, pts("0"), tb90k, TOTAL),
      ).toMatchObject({ leftPercent: 5, widthPercent: 15 });
    }
  });

  it("ends an Out edge at the end of the source on the start of the last frame", () => {
    // The seek target stops at the last frame, so the display target, and the preview, do too.
    const trim = startTrim();
    const end = clampTrimPts(trim, pts("900000"));
    const layout = calculateTrimPreviewLayout(
      edges("out", trim.fixedPts),
      Number(end) / 90_000,
      pts("0"),
      tb90k,
      TOTAL,
    );
    expect(layout?.leftPercent).toBeCloseTo(10, 9);
    expect(layout?.widthPercent).toBeCloseTo(99.6 - 10, 9);
  });

  it("draws nothing for a box of no width or without a time axis", () => {
    const at = (seconds: number, total: number) =>
      calculateTrimPreviewLayout(
        edges("out", "90000"),
        seconds,
        pts("0"),
        tb90k,
        total,
      );
    expect(at(0.5, TOTAL)).toBeNull();
    expect(at(1, TOTAL)).toBeNull();
    expect(at(3, 0)).toBeNull();
    expect(at(Number.NaN, TOTAL)).toBeNull();
    expect(
      calculateTrimPreviewLayout(edges("out", "90000"), 3, null, tb90k, TOTAL),
    ).toBeNull();
  });
});

describe("the trim state machine", () => {
  it("starts, moves, snaps, clamps, releases, waits and commits a frame of the target", () => {
    const trim = startTrim({ edge: "out" });
    const snaps = snapsOf(trim);
    // Snap: the In of b, a stored boundary.
    const inOfB = snaps.boundaries.find((snap) => snap.pts === "180000") ?? null;
    expect(
      resolveTrimTarget(trim, { kind: "pts", pts: pts("180000") }, inOfB, snaps)
        ?.writesAtOnce,
    ).toBe(true);
    // Clamp: a drag past the other edge stops one frame after the In.
    expect(
      resolveTrimTarget(trim, { kind: "pts", pts: pts("0") }, null, snaps)?.pts,
    ).toBe("93600");

    // Release on frame 59 while the scrub seek of the drag is pending.
    const target = resolveTrimTarget(
      trim,
      { kind: "pts", pts: pts("215000") },
      null,
      snaps,
    );
    const before = playback({
      presentedFrame: frame(2, "180000"),
      seekTargetSeconds: 2.3,
    });
    const plan = waitPlan(planTrimRelease(trim, target, before));
    expect(plan).toEqual({ kind: "wait", frameIndex: 59n });

    const after = { ...before, presentedFrame: null, seekTargetSeconds: 59 / 25 };
    const awaiting = beginTrimAwait(trim, plan, after);
    if (awaiting === null) {
      throw new Error("the wait did not start");
    }
    expect(resolveTrimAwait(awaiting, after)).toEqual({ kind: "wait" });
    // Frame 59 arrives, with its real start one tick after its nominal start.
    expect(
      resolveTrimAwait(awaiting, { ...after, presentedFrame: frame(2.36, "212401") }),
    ).toEqual({ kind: "write", pts: "212401" });
  });
});

describe("a trim on the grid of a clip (ADR 052)", () => {
  // Two clips on one virtual axis of 1/90000. Clip a1 is 25 fps and 10.0011 s long, so it is
  // not a whole number of frames, and the sequence has no shared frame grid. Clip b1 is 30 fps
  // (3000 ticks a frame) and 10 s long, from 900100.
  const JUNCTION = 900_100;
  const B_FRAME = 3000;
  const fps30: Rational = { n: 30, d: 1 };
  const b = (frameIndex: number) => String(JUNCTION + frameIndex * B_FRAME);

  const SEQUENCE_PROBE: SegmentTrimProbe = {
    videoStartPts: pts("0"),
    videoTimeBase: tb90k,
    avgFrameRate: null,
    rFrameRate: null,
  };

  /** The sequence, with clip b1 on screen unless `attachedClipId` says otherwise. */
  function sequenceOf(
    clipB: Partial<VirtualClip> = {},
    attachedClipId: string | null = "b1",
  ): TrimSequence {
    return {
      attachedClipId,
      virtual: {
        timeBase: tb90k,
        originPts: pts("0"),
        clips: [
          {
            clipId: "a1",
            sourceId: "A",
            index: 0,
            startTicks: 0n,
            durationTicks: BigInt(JUNCTION),
            scale: 1n,
            rangeStart: 0n,
            exactDuration: true,
          },
          {
            clipId: "b1",
            sourceId: "B",
            index: 1,
            startTicks: BigInt(JUNCTION),
            durationTicks: 900_000n,
            scale: 1n,
            rangeStart: 0n,
            exactDuration: true,
            ...clipB,
          },
        ],
        totalTicks: BigInt(JUNCTION) + 900_000n,
        exact: true,
      },
      sources: {
        A: { probe: gridProbe },
        B: { probe: { ...gridProbe, avgFrameRate: fps30, rFrameRate: fps30 } },
      },
    };
  }

  const sequenceSegments: readonly Segment[] = [
    // Inside b1: frames 30 to 59 of b1.
    segment("x", b(30), b(60)),
    // Across the junction: frame 200 of a1 to frame 15 of b1.
    segment("y", "720000", b(15)),
    // Its Out is on the junction: frame 240 of a1 to the end of a1.
    segment("z", "864000", String(JUNCTION)),
    // Its In is on the junction, so the In belongs to b1.
    segment("j", String(JUNCTION), b(10)),
    // Its Out lies past the end of b1, in no clip.
    segment("p", b(290), b(301)),
  ];

  function sequenceTrim(
    segmentId: string,
    edge: "in" | "out",
    overrides: Partial<SegmentTrimStartInput> = {},
  ): SegmentTrim {
    return startTrim({
      segmentId,
      edge,
      segments: sequenceSegments,
      probe: SEQUENCE_PROBE,
      totalDurationSeconds: (JUNCTION + 900_000) / 90_000,
      sequence: sequenceOf(),
      ...overrides,
    });
  }

  it("uses the grid of the clip of the edge, and keeps the edge inside that clip", () => {
    const trim = sequenceTrim("x", "out");
    expect(trim.clip?.clipId).toBe("b1");
    expect(trim.gridRate).toEqual(fps30);
    // One frame of b1 after the In, the start of b1, and the start of its last frame, 299.
    expect(trim.limitPts).toBe(b(31));
    expect(trim.minPts).toBe(String(JUNCTION));
    expect(trim.lastFrameIndex).toBe(299n);
    expect(trim.maxPts).toBe(b(299));
    expect(trimFrameIndexOf(trim, pts(b(60)))).toBe(60n);
    expect(trimNearestFrameIndexOf(trim, pts(b(60)))).toBe(60n);
  });

  it("stops the In edge at the start of its clip", () => {
    const trim = sequenceTrim("x", "in");
    expect(trim.clip?.clipId).toBe("b1");
    expect(isWithinTrimLimit(trim, pts(String(JUNCTION - 1)))).toBe(false);
    expect(clampTrimPts(trim, pts("800000"))).toBe(String(JUNCTION));
    // The In stops one frame of b1 before the Out.
    expect(clampTrimPts(trim, pts(b(80)))).toBe(b(59));
  });

  it("takes the clip of the last frame for an Out, so an Out on a junction stays in its clip", () => {
    const onA = { sequence: sequenceOf({}, "a1") };
    expect(sequenceTrim("y", "out").clip?.clipId).toBe("b1");
    expect(sequenceTrim("z", "out", onA).clip?.clipId).toBe("a1");
    expect(sequenceTrim("y", "in", onA).clip?.clipId).toBe("a1");
  });

  it("lets the Out of a segment across the junction go back to the start of its clip", () => {
    const trim = sequenceTrim("y", "out");
    // The limit lies one frame of b1 after the In, in a1, so the start of b1 bounds the Out.
    expect(clampTrimPts(trim, pts("850000"))).toBe(String(JUNCTION));
    // The In lies before frame 0 of b1, so it sets no frame bound there: frame 0 of b1 is the
    // release frame, the Out on the junction.
    const target: TrimTarget = {
      pts: pts(String(JUNCTION)),
      snap: null,
      writesAtOnce: false,
    };
    expect(planTrimRelease(trim, target, playback())).toEqual({
      kind: "wait",
      frameIndex: 0n,
    });
  });

  it("names the release frame on the grid of the clip", () => {
    const trim = sequenceTrim("x", "out");
    const target: TrimTarget = { pts: pts(b(70)), snap: null, writesAtOnce: false };
    expect(planTrimRelease(trim, target, playback())).toEqual({
      kind: "wait",
      frameIndex: 70n,
    });
  });

  it("rounds the limit in the ticks of the source of the clip", () => {
    // Clip b1 has a millisecond time base at 29.97 fps, so one of its ticks is 90 ticks of the
    // axis. One frame is 33.37 ms: 33 ms down for the In, and 34 ms up for the Out.
    const fine: TrimSequence = {
      ...sequenceOf({ scale: 90n }),
      sources: {
        A: { probe: gridProbe },
        B: {
          probe: {
            videoStartPts: pts("0"),
            videoTimeBase: { n: 1, d: 1000 },
            avgFrameRate: { n: 30000, d: 1001 },
            rFrameRate: { n: 30000, d: 1001 },
          },
        },
      },
    };
    const w = segment("w", String(JUNCTION + 1000 * 90), String(JUNCTION + 2000 * 90));
    const input = { segments: [w], sequence: fine };
    expect(sequenceTrim("w", "out", input).limitPts).toBe(String(JUNCTION + 1034 * 90));
    expect(sequenceTrim("w", "in", input).limitPts).toBe(String(JUNCTION + 1967 * 90));
  });

  it("returns to a playhead in another clip by its PTS", () => {
    // The playhead was on frame 10 of a1 at the start.
    const trim = sequenceTrim("x", "out", {
      playback: playback({ presentedFrame: frame(0.4, "36000") }),
    });
    expect(
      planTrimCancel(trim, playback({ presentedFrame: frame(10.5, b(12)) })),
    ).toEqual({ kind: "pts", pts: "36000" });
  });

  it("keeps the trim of a sequence with one shared grid on that grid", () => {
    const trim = sequenceTrim("x", "out", { probe: gridProbe });
    expect(trim.clip).toBeUndefined();
    expect(trim.minPts).toBeUndefined();
  });

  it("starts no trim in a clip with no exact grid, or with no sequence", () => {
    const vfrB: TrimSequence = {
      ...sequenceOf(),
      sources: { A: { probe: gridProbe }, B: { probe: vfrProbe } },
    };
    expect(
      planSegmentTrimStart(
        startInput({
          segmentId: "x",
          edge: "out",
          segments: sequenceSegments,
          probe: SEQUENCE_PROBE,
          sequence: vfrB,
        }),
      ),
    ).toBeNull();
    expect(
      planSegmentTrimStart(
        startInput({
          segmentId: "x",
          edge: "out",
          segments: sequenceSegments,
          probe: SEQUENCE_PROBE,
        }),
      ),
    ).toBeNull();
  });

  it("starts no trim on an edge of a clip that is not on screen, or during a cold switch", () => {
    for (const attached of ["a1", null]) {
      expect(
        planSegmentTrimStart(
          startInput({
            segmentId: "x",
            edge: "out",
            segments: sequenceSegments,
            probe: SEQUENCE_PROBE,
            sequence: sequenceOf({}, attached),
          }),
        ),
      ).toBeNull();
    }
  });

  it("never takes a frame of the next clip for the last frame of the grid", () => {
    // Frame 250, the last frame of a1, starts at 900000 and is 100 ticks long. The first frame of
    // b1 starts at 900100 and rounds to frame 250 of a1 too, but it is no frame of a1.
    const trim = sequenceTrim("z", "out", { sequence: sequenceOf({}, "a1") });
    expect(trim.lastFrameIndex).toBe(250n);
    const target: TrimTarget = { pts: pts("900000"), snap: null, writesAtOnce: false };
    const onB = playback({ presentedFrame: frame(10.0012, String(JUNCTION)) });
    expect(planTrimRelease(trim, target, onB)).toEqual({
      kind: "wait",
      frameIndex: 250n,
    });
    const awaiting: TrimAwait = { trim, frameIndex: 250n, awaitedTargetSeconds: null };
    expect(resolveTrimAwait(awaiting, onB)).toEqual({ kind: "wait" });
    expect(
      resolveTrimAwait(awaiting, playback({ presentedFrame: frame(10, "900000") })),
    ).toEqual({ kind: "write", pts: "900000" });
  });

  it("writes the junction at the end of the clip at once, and keeps a stored Out there", () => {
    const sequence = sequenceOf({}, "a1");
    const trim = sequenceTrim("z", "out", { sequence });
    // The stored Out is the junction, so the cap is the junction, and a drag does not pull it
    // back to the last frame.
    expect(trim.maxPts).toBe(String(JUNCTION));
    const target = resolveTrimTarget(
      trim,
      { kind: "pts", pts: pts("950000") },
      null,
      NO_SNAPS,
    );
    expect(target).toEqual({ pts: String(JUNCTION), snap: null, writesAtOnce: true });
    // The playhead shows the last tick of the clip then. After the lane moved, the final sample takes this
    // target.
    const place: TrimSamplePlace = {
      pointerX: 900,
      lane: { left: 100, width: 1250 },
      container: null,
      totalDurationSeconds: 20,
    };
    const moved = { ...place, lane: { left: 100, width: 1000 } };
    const last: TrimSample = { ...place, target };
    const shownAt = (drawn: number) =>
      shownTrimTarget(trim, last, moved, drawn / 90_000, sequence.virtual);
    expect(shownAt(JUNCTION - 1)).toBe(target);
    expect(shownAt(JUNCTION)).toBeNull();
    if (target === null) {
      throw new Error("no target");
    }
    // No frame of a1 names the junction. The release writes it, and its exact seek goes to the
    // last tick of a1, because a seek to the junction would attach b1.
    expect(planTrimRelease(trim, target, playback())).toEqual({
      kind: "write",
      pts: String(JUNCTION),
      seek: { kind: "pts", pts: String(JUNCTION - 1) },
    });
    // With the last frame of a1 on screen and no seek pending, no seek is needed.
    expect(
      planTrimRelease(trim, target, playback({ presentedFrame: frame(10, "900000") })),
    ).toEqual({ kind: "write", pts: String(JUNCTION), seek: null });
    // The scrub to the junction seeks to the last tick of a1 instead.
    expect(trimScrubPts(trim, target)).toBe(String(JUNCTION - 1));
    const inside: TrimTarget = { pts: pts("880000"), snap: null, writesAtOnce: false };
    expect(trimScrubPts(trim, inside)).toBe("880000");
    // The snap indicator of a video compares the playhead with the boundary itself.
    expect(trimScrubLeadSeconds(trim, target)).toBe(0);
  });

  it("shows the resize cursor on every edge of the lane grid, and on none during a stall", () => {
    const base = { canUsePreciseSeek: true, isDecodeStalled: false, sequence: null };
    const all = resolveTrimEdgeSpan({ ...base, hasLaneGrid: true });
    expect(all).toEqual({ kind: "all" });
    const [x] = sequenceSegments;
    expect(canTrimEdgeOf(all, x, "in")).toBe(true);
    const stalled = resolveTrimEdgeSpan({
      ...base,
      hasLaneGrid: true,
      isDecodeStalled: true,
    });
    expect(stalled).toEqual({ kind: "none" });
    expect(canTrimEdgeOf(stalled, x, "out")).toBe(false);
  });

  it("shows the resize cursor only on the edges of the clip on screen", () => {
    const span = (attached: string | null, sequence = sequenceOf({}, attached)) =>
      resolveTrimEdgeSpan({
        hasLaneGrid: false,
        canUsePreciseSeek: true,
        isDecodeStalled: false,
        sequence,
      });
    expect(span("b1")).toEqual({
      kind: "clip",
      startPts: String(JUNCTION),
      endPts: String(JUNCTION + 900_000),
    });
    expect(span(null)).toEqual({ kind: "none" });
    const vfrB: TrimSequence = {
      ...sequenceOf({}, "b1"),
      sources: { A: { probe: gridProbe }, B: { probe: vfrProbe } },
    };
    expect(span("b1", vfrB)).toEqual({ kind: "none" });
    expect(
      resolveTrimEdgeSpan({
        hasLaneGrid: false,
        canUsePreciseSeek: false,
        isDecodeStalled: false,
        sequence: sequenceOf({}, "b1"),
      }),
    ).toEqual({ kind: "none" });

    // The cursor agrees with the trim start on every edge: an Out on the junction counts for
    // the clip before it.
    for (const attached of ["a1", "b1"]) {
      for (const seg of sequenceSegments) {
        for (const edge of ["in", "out"] as const) {
          const starts =
            planSegmentTrimStart(
              startInput({
                segmentId: seg.id,
                edge,
                segments: sequenceSegments,
                probe: SEQUENCE_PROBE,
                totalDurationSeconds: (JUNCTION + 900_000) / 90_000,
                sequence: sequenceOf({}, attached),
              }),
            ) !== null;
          expect([
            attached,
            seg.id,
            edge,
            canTrimEdgeOf(span(attached), seg, edge),
          ]).toEqual([attached, seg.id, edge, starts]);
        }
      }
    }
    // Segment z ends on the junction: its Out belongs to a1.
    const [, , z] = sequenceSegments;
    expect(canTrimEdgeOf(span("a1"), z, "out")).toBe(true);
    expect(canTrimEdgeOf(span("b1"), z, "out")).toBe(false);
  });

  it("stops the In at the last frame of its clip when the Out lies in a later clip", () => {
    const trim = sequenceTrim("y", "in", { sequence: sequenceOf({}, "a1") });
    // The limit lies in b1, one frame before the Out. The In stops on frame 250 of a1.
    expect(trim.limitPts).toBe(String(JUNCTION + 15 * B_FRAME - FRAME));
    expect(trim.maxPts).toBe("900000");
    expect(clampTrimPts(trim, pts("940000"))).toBe("900000");
  });
});

describe("an Out that a drag brings back to the end of its clip (ADR 030)", () => {
  interface VideoFile {
    readonly timeBase: Rational;
    readonly rate: Rational;
    readonly ticks: number;
    /** False for a file whose probe gives no `videoEndPts`. */
    readonly hasEnd?: boolean;
  }
  const ms: Rational = { n: 1, d: 1000 };
  const fps30: Rational = { n: 30, d: 1 };
  /** 250 frames in 10 s. */
  const at25: VideoFile = { timeBase: tb90k, rate: fps25, ticks: 900_000 };
  /** 300 frames in 10 s. */
  const at30: VideoFile = { timeBase: tb90k, rate: fps30, ticks: 900_000 };
  /** 60 px for each second. A frame at 25 fps has 2.4 px. */
  const PX_PER_SECOND = 60;

  /** The lane of a timeline with one clip of each file. */
  function laneOf(...files: readonly VideoFile[]) {
    const media: Record<string, ImportMediaResult> = {};
    const facts: SequenceSource[] = [];
    const clips = files.map(({ timeBase, rate, ticks, hasEnd = true }, index) => {
      const id = `/${index}.mp4`;
      const probe = {
        videoTimeBase: timeBase,
        videoStartPts: pts("0"),
        videoEndPts: hasEnd ? pts(String(ticks)) : null,
        videoDurationTicks: String(ticks) as TickCount,
        approximateDurationSeconds: (ticks * timeBase.n) / timeBase.d,
      };
      media[id] = {
        probe: { ...probe, avgFrameRate: rate, rFrameRate: rate },
      } as unknown as ImportMediaResult;
      facts.push({ id, ...probe });
      return { id: `clip ${index}`, sourceId: id };
    });
    const store = createTimelineStore();
    store.getState().insertClips(0, clips, facts);
    const timeline = store.getState();
    const { virtual } = timeline;
    const probe = virtualMediaOf(timeline, media)?.probe;
    if (virtual === null || probe === undefined) {
      throw new Error("the timeline has no axis");
    }
    const { n, d } = virtual.timeBase;
    const secondsOf = (value: string) => (Number(value) * n) / d;
    /** The PTS on the lane of a tick of a clip. */
    const at = (index: number, tick: number): string => {
      const { startTicks, scale } = virtual.clips[index];
      return String(BigInt(virtual.originPts) + startTicks + BigInt(tick) * scale);
    };
    const totalDurationSeconds = secondsOf(String(virtual.totalTicks));
    return {
      at,
      endOf: (index: number) => at(index, files[index].ticks),
      secondsOf,
      /** The playback with the frame at `value` on screen. */
      show: (value: string) =>
        playback({ presentedFrame: frame(secondsOf(value), value) }),
      view: { laneWidthPx: totalDurationSeconds * PX_PER_SECOND, totalDurationSeconds },
      /** A trim of an edge of the segment `[inPts, outPts)`. The clip `index` is on screen. */
      trim: (
        index: number,
        [inPts, outPts]: readonly [string, string],
        start: SegmentTrimPlayback,
        edge: "in" | "out" = "out",
      ) =>
        startTrim({
          segmentId: "s",
          edge,
          segments: [segment("s", inPts, outPts)],
          playback: start,
          probe,
          totalDurationSeconds,
          sequence:
            files.length > 1
              ? { virtual, sources: media, attachedClipId: `clip ${index}` }
              : null,
        }),
    };
  }
  type Lane = ReturnType<typeof laneOf>;

  /**
   * What the release writes at once when the trim of the Out of the clip `index` starts on the frame at
   * `value`, and the drag comes back to that frame.
   */
  function comeBack(lane: Lane, index: number, value: string): Pts | null {
    const start = lane.show(value);
    const trim = lane.trim(index, [lane.at(index, 0), lane.endOf(index)], start);
    const target = sampleAt(trim, lane.secondsOf(value) * PX_PER_SECOND, lane.view);
    expect(target.snap?.pts).toBe(value);
    return writtenPts(trim, target, start);
  }

  it.each<[string, Lane, number]>([
    ["the first of two clips on one frame grid", laneOf(at25, at25), 0],
    ["the last clip on one frame grid", laneOf(at25, at25), 1],
    ["the first of two clips with two frame rates", laneOf(at25, at30), 0],
    ["the last clip with two frame rates", laneOf(at30, at25), 1],
    ["the only clip", laneOf(at25), 0],
  ])("stays there when the drag snaps to the last frame: %s", (_, lane, index) => {
    const last = lane.at(index, 249 * FRAME);
    const end = lane.endOf(index);
    const trim = lane.trim(index, [lane.at(index, 0), end], lane.show(last));
    const lastX = lane.secondsOf(last) * PX_PER_SECOND;
    const frameIndex = trimNearestFrameIndexOf(trim, pts(last));
    // The end is 2.4 px behind the last frame. When it is a junction, a pointer nearer to it snaps to it.
    const isJunction =
      trim.axis !== null && junctionPtsOf(trim.axis).includes(pts(end));
    for (const offsetPx of isJunction ? [-6, -3, 0, 1] : [-6, -3, 0, 2.4, 6]) {
      const target = sampleAt(trim, lastX + offsetPx, lane.view);
      const onScreen = { kind: "write", pts: end, seek: null };
      expect(planTrimRelease(trim, target, lane.show(last))).toEqual(onScreen);
      // The snap and each seek are those of a snap to the playhead.
      expect(target.snap?.pts).toBe(last);
      expect(trimScrubPts(trim, target)).toBe(last);
      expect(trimScrubLeadSeconds(trim, target)).toBe(0);
      for (const now of [
        lane.show(lane.at(index, 0)),
        { ...lane.show(last), seekTargetSeconds: lane.secondsOf(last) },
      ]) {
        expect(planTrimRelease(trim, target, now)).toEqual({
          kind: "write",
          pts: end,
          seek: { kind: "frame", frameIndex },
        });
      }
    }
    // More than 6 px from the playhead, the pointer gives the place.
    const inside = sampleAt(trim, lastX - 7, lane.view);
    expect(inside.snap).toBeNull();
    expect(writtenPts(trim, inside, lane.show(last))).toBeNull();
    // With Alt, the drag does not snap, so the frame under the pointer counts.
    const free = sampleAt(trim, lastX + 1, { ...lane.view, isSnapSuppressed: true });
    expect(writtenPts(trim, free, lane.show(last))).toBe(last);
  });

  it.each([
    // The junction is the start of the next clip, and the release goes there.
    ["one frame grid", laneOf(at25, at25), true],
    // The trim stays in its clip, and the last frame of that clip is on screen already.
    ["two frame rates", laneOf(at25, at30), false],
  ])(
    "stays there when the drag snaps to the junction behind the last frame: %s",
    (_, lane, isSeek) => {
      const last = lane.at(0, 249 * FRAME);
      const end = pts(lane.endOf(0));
      const trim = lane.trim(0, ["0", end], lane.show(last));
      const lastX = lane.secondsOf(last) * PX_PER_SECOND;
      for (const offsetPx of [1.3, 2.4, 6, 8.4]) {
        const target = sampleAt(trim, lastX + offsetPx, lane.view);
        expect(target.snap?.pts).toBe(end);
        const seek = isSeek ? { kind: "pts", pts: end } : null;
        const plan = { kind: "write", pts: end, seek };
        expect(planTrimRelease(trim, target, lane.show(last))).toEqual(plan);
      }
    },
  );

  it("cuts the last frame with the end 6.01 px away, and not with 5.99 px", () => {
    const lane = laneOf(at25, at25);
    const last = lane.at(0, 249 * FRAME);
    const trim = lane.trim(0, ["0", lane.endOf(0)], lane.show(last));
    /** The release on the playhead, on a lane where a frame has `framePx`. */
    const release = (framePx: number) => {
      const laneWidthPx = lane.view.totalDurationSeconds * 25 * framePx;
      const target = sampleAt(trim, 249 * framePx, { ...lane.view, laneWidthPx });
      return writtenPts(trim, target, lane.show(last));
    };
    expect(release(5.99)).toBe(lane.endOf(0));
    expect(release(6.01)).toBe(last);
  });

  it("allows a millionth of a pixel more than the snap distance", () => {
    /** True when the Out stays, on a lane of 2550 px. The next clip has this number of microseconds. */
    const staysThere = (ticks: number) => {
      const us: Rational = { n: 1, d: 1_000_000 };
      const lane = laneOf(at25, { timeBase: us, rate: fps25, ticks });
      const last = lane.at(0, 249 * FRAME);
      const trim = lane.trim(0, ["0", lane.endOf(0)], lane.show(last));
      const laneWidthPx = 2550;
      const laneX =
        (lane.secondsOf(last) / lane.view.totalDurationSeconds) * laneWidthPx;
      const target = sampleAt(trim, laneX, { ...lane.view, laneWidthPx });
      const written = writtenPts(trim, target, lane.show(last));
      expect([last, lane.endOf(0)]).toContain(written);
      return written === lane.endOf(0);
    };
    // The end is 6 px away. As a product of doubles, it is 6.000000000000001 px.
    expect(staysThere(7_000_000)).toBe(true);
    // 6.0000007 px and 6.0000011 px.
    expect(staysThere(6_999_998)).toBe(true);
    expect(staysThere(6_999_997)).toBe(false);
  });

  it("goes to a boundary of another segment on the last frame, or beside it", () => {
    const lane = laneOf(at25, at25);
    const last = lane.at(0, 249 * FRAME);
    const trim = lane.trim(0, ["0", lane.endOf(0)], lane.show(last));
    for (const other of [last, lane.at(0, 248 * FRAME)]) {
      const target = sampleAt(trim, lane.secondsOf(other) * PX_PER_SECOND, {
        ...lane.view,
        segments: [segment("t", "0", other)],
      });
      expect(writtenPts(trim, target, lane.show(last))).toBe(other);
    }
  });

  it.each<[string, VideoFile, number]>([
    ["25 fps, in ticks of 1/90000 s", at25, 5399],
    ["30 fps, in ticks of 1 ms", { timeBase: ms, rate: fps30, ticks: 10_000 }, 49],
    [
      "29.97 fps, in ticks of 1/90000 s",
      { timeBase: tb90k, rate: { n: 30_000, d: 1001 }, ticks: 900_900 },
      4504,
    ],
    [
      "one tick for each frame",
      { timeBase: { n: 1, d: 25 }, rate: fps25, ticks: 250 },
      1,
    ],
  ])(
    "takes a frame less than one and a half frames in front of the end: %s",
    (_, file, most) => {
      for (const lane of [laneOf(file, file), laneOf(file)]) {
        const end = lane.endOf(0);
        const inFront = (ticks: number) => String(Number(end) - ticks);
        expect(comeBack(lane, 0, inFront(1))).toBe(end);
        expect(comeBack(lane, 0, inFront(most))).toBe(end);
        expect(comeBack(lane, 0, inFront(most + 1))).toBe(inFront(most + 1));
      }
    },
  );

  it("takes only a frame of the clip that ends there", () => {
    // Clips of 10 s, of one frame and of 10 s. The last frame of the first clip starts 16 ms in front of
    // its end, and 49 ms in front of the end of the short clip.
    const long: VideoFile = { timeBase: ms, rate: fps30, ticks: 10_000 };
    const lane = laneOf(long, { ...long, ticks: 33 }, long);
    const release = (index: number, value: string) => {
      const start = lane.show(value);
      const trim = lane.trim(index, ["9000", "10033"], start);
      const target = sampleAt(trim, lane.secondsOf(value) * PX_PER_SECOND, lane.view);
      expect(target.snap?.pts).toBe(value);
      return writtenPts(trim, target, start);
    };
    expect(release(0, "9984")).toBe("9984");
    expect(release(1, "10000")).toBe("10033");
    // A frame of the clip behind it.
    expect(release(2, "10034")).toBe("10034");
  });

  it("waits for the frame of a seek that was pending at the start", () => {
    const lane = laneOf(at25, at25);
    const last = lane.at(0, 249 * FRAME);
    const start = {
      ...lane.show(lane.at(0, 248 * FRAME)),
      seekTargetSeconds: lane.secondsOf(last),
    };
    const trim = lane.trim(0, ["0", lane.endOf(0)], start);
    const target = sampleAt(trim, lane.secondsOf(last) * PX_PER_SECOND, lane.view);
    expect(target.snap?.pts).toBe(last);
    // The release can still write another PTS, so the preview does not show the end.
    expect(target.keepsOut).not.toBe(true);
    expect(planTrimRelease(trim, target, start)).toEqual({
      kind: "wait",
      frameIndex: 249n,
    });
  });

  it("changes no trim of an In, or of an Out beside the end", () => {
    const lane = laneOf(at25, at25);
    const last = lane.at(0, 249 * FRAME);
    const release = (edge: "in" | "out", inPts: string, outPts: string) => {
      const trim = lane.trim(0, [inPts, outPts], lane.show(last), edge);
      const target = sampleAt(trim, lane.secondsOf(last) * PX_PER_SECOND, lane.view);
      return writtenPts(trim, target, lane.show(last));
    };
    expect(release("out", "0", "900000")).toBe("900000");
    expect(release("out", "0", "899999")).toBe(last);
    expect(release("out", "0", "900001")).toBe(last);
    // The In of a segment that ends with this clip, and the In at the start of the next clip.
    expect(release("in", "0", "900000")).toBe(last);
    expect(release("in", "900000", "990000")).toBe(last);
  });

  it("changes no trim of an Out at an end that is an estimate", () => {
    const estimate: VideoFile = { ...at25, hasEnd: false };
    for (const [lane, index] of [
      [laneOf(at25, estimate), 1],
      [laneOf(estimate, at30), 0],
      [laneOf(estimate), 0],
    ] as const) {
      const last = lane.at(index, 249 * FRAME);
      expect(comeBack(lane, index, last)).toBe(last);
    }
  });
});

describe("the trim of an audio source (ADR 109)", () => {
  const tb44k: Rational = { n: 1, d: 44_100 };
  /** One step of 10 ms. */
  const STEP = 441;
  /** 10 s and 300 samples. Step 1000 is the last one, and it has about 7 ms. */
  const END = 441_300;
  const LAST_STEP_PTS = String(1000 * STEP);
  const audioProbe: SegmentTrimProbe = {
    videoStartPts: pts("0"),
    videoTimeBase: tb44k,
    videoDurationTicks: String(END) as TickCount,
    avgFrameRate: { n: 100, d: 1 },
    rFrameRate: { n: 100, d: 1 },
    audioOnly: true,
  };

  const outTrim = (outPts: number, overrides: Partial<SegmentTrimStartInput> = {}) =>
    startTrim({
      segments: [segment("a", "44100", String(outPts))],
      probe: audioProbe,
      totalDurationSeconds: END / 44_100,
      ...overrides,
    });

  function dragTo(trim: SegmentTrim, value: number): TrimTarget {
    const target = resolveTrimTarget(
      trim,
      { kind: "pts", pts: pts(String(value)) },
      null,
      NO_SNAPS,
    );
    if (target === null) {
      throw new Error("no target");
    }
    return target;
  }

  /** A target at the PTS of a step. */
  const onStep = (value: number): TrimTarget => ({
    pts: pts(String(value)),
    snap: null,
    writesAtOnce: true,
  });

  /** A release that writes the PTS of a step, and seeks there. */
  const writesStep = (value: number): TrimReleasePlan => ({
    kind: "write",
    pts: pts(String(value)),
    seek: { kind: "pts", pts: pts(String(value)) },
  });

  it("moves an Out to the last step, and not behind it", () => {
    const trim = outTrim(220_500);
    expect(trim.lastFrameIndex).toBe(1000n);
    const target = dragTo(trim, END);
    expect(target).toEqual(onStep(1000 * STEP));
    // The player reports the PTS of the step, so the write waits for no report.
    expect(planTrimRelease(trim, target, playback())).toEqual(writesStep(1000 * STEP));
  });

  it("keeps an Out at the exact end there, until the drag moves it back", () => {
    const trim = outTrim(END);
    // The end is nearer to step 1001, but no such step exists.
    expect(trim.lastFrameIndex).toBe(1000n);
    const atEnd = dragTo(trim, END + 500);
    expect(atEnd).toEqual({ pts: String(END), snap: null, writesAtOnce: true });
    // The end has no step of its own, so the player goes to the last tick.
    expect(trimScrubPts(trim, atEnd)).toBe(String(END - 1));
    expect(trimScrubLeadSeconds(trim, atEnd)).toBe(1 / 44_100);
    expect(trimScrubLeadSeconds(trim, onStep(900 * STEP))).toBe(0);
    expect(trimScrubLeadSeconds(trim, null)).toBe(0);
    expect(planTrimRelease(trim, atEnd, playback())).toEqual({
      kind: "write",
      pts: String(END),
      seek: { kind: "pts", pts: String(END - 1) },
    });
    const onLastStep = playback({ presentedFrame: frame(10, LAST_STEP_PTS) });
    expect(planTrimRelease(trim, atEnd, onLastStep)).toEqual({
      kind: "write",
      pts: String(END),
      seek: null,
    });
    expect(planTrimRelease(trim, dragTo(trim, 900 * STEP + 5), onLastStep)).toEqual(
      writesStep(900 * STEP),
    );
  });

  /** A lane of 1400 px. A step has about 1.4 px, and the last step a little less than 1 px. */
  const lane = { laneWidthPx: 1400, totalDurationSeconds: END / 44_100 };

  it.each<[string, SegmentTrimPlayback]>([
    ["the last step on screen", playback({ presentedFrame: frame(10, LAST_STEP_PTS) })],
    [
      "a seek to the last tick",
      playback({ presentedFrame: null, seekTargetSeconds: (END - 1) / 44_100 }),
    ],
  ])(
    "keeps an Out at the exact end when a drag comes back to it, with %s",
    (_, start) => {
      const trim = outTrim(END, { playback: start });
      const release = (laneX: number) =>
        writtenPts(trim, sampleAt(trim, laneX, lane), playback());
      for (const laneX of [1500, 1400, 1399, 1398, 1394]) {
        expect(release(laneX)).toBe(String(END));
      }
      expect(release(1200)).toBe(String(Math.floor((END * 1200) / 1400 / STEP) * STEP));
      // The seek is the one of a snap to the last step.
      const target = sampleAt(trim, 1398, lane);
      expect(trimScrubPts(trim, target)).toBe(LAST_STEP_PTS);
      expect(trimScrubLeadSeconds(trim, target)).toBe(0);
      expect(planTrimRelease(trim, target, playback())).toEqual({
        kind: "write",
        pts: String(END),
        seek: { kind: "pts", pts: LAST_STEP_PTS },
      });
      // At the right end of the lane, the drag snaps to the exact end.
      for (const laneX of [1500, 1400]) {
        const atEnd = sampleAt(trim, laneX, lane);
        expect(atEnd.snap?.pts).toBe(String(END));
        expect(trimScrubPts(trim, atEnd)).toBe(String(END - 1));
      }
    },
  );

  it("cuts the last step with the end 6.005 px away, and not with 6 px", () => {
    // A source of 2 s. The last step starts at 1.99 s.
    const start = playback({ presentedFrame: frame(1.99, "87759") });
    const trim = outTrim(88_200, {
      probe: { ...audioProbe, videoDurationTicks: "88200" as TickCount },
      totalDurationSeconds: 2,
      playback: start,
    });
    const release = (laneWidthPx: number) => {
      const laneX = (1.99 / 2) * laneWidthPx;
      const target = sampleAt(trim, laneX, { laneWidthPx, totalDurationSeconds: 2 });
      return writtenPts(trim, target, start);
    };
    expect(release(1200)).toBe("88200");
    expect(release(1201)).toBe("87759");
  });

  it("keeps an Out at the exact end behind a seek to the tick in front of the last step", () => {
    // Step 1001 starts at tick 220720.5, so its PTS is 220721. The tick in front of that PTS belongs to the
    // step too, by the margin of ADR 028.
    const release = (tick: number) => {
      const start = playback({
        presentedFrame: null,
        seekTargetSeconds: tick / 22_050,
      });
      const trim = outTrim(220_900, {
        segments: [segment("a", "22050", "220900")],
        probe: {
          ...audioProbe,
          videoTimeBase: { n: 1, d: 22_050 },
          videoDurationTicks: "220900" as TickCount,
        },
        totalDurationSeconds: 220_900 / 22_050,
        playback: start,
      });
      const view = { laneWidthPx: 1400, totalDurationSeconds: 220_900 / 22_050 };
      return writtenPts(trim, sampleAt(trim, (tick / 220_900) * 1400, view), start);
    };
    expect(release(220_721)).toBe("220900");
    expect(release(220_720)).toBe("220900");
    // Step 1000.
    expect(release(220_719)).toBe("220500");
  });

  it("takes the target of the sample before it at each place of the playhead", () => {
    const trim = outTrim(END);
    const target = sampleAt(trim, 700, lane);
    const place: TrimSamplePlace = {
      pointerX: TIMELINE_GUTTER_WIDTH_PX + 700,
      lane: { left: TIMELINE_GUTTER_WIDTH_PX, width: lane.laneWidthPx },
      container: { left: 0, right: TIMELINE_GUTTER_WIDTH_PX + lane.laneWidthPx },
      totalDurationSeconds: lane.totalDurationSeconds,
    };
    const moved = { ...place, lane: { ...place.lane, width: 1000 } };
    // The playhead is at the target, or at another place, as behind a key.
    for (const drawn of [5, 0]) {
      const last: TrimSample = { ...place, target };
      expect(shownTrimTarget(trim, last, moved, drawn, null)).toBe(target);
    }
  });

  it("moves an Out to the playhead on another step, or from a step in front of it", () => {
    const release = (outPts: number, step: number) => {
      const value = String(step * STEP);
      const start = playback({ presentedFrame: frame(10, value) });
      const trim = outTrim(outPts, { playback: start });
      const laneX = (Number(value) / END) * 1400;
      return writtenPts(trim, sampleAt(trim, laneX, lane), start);
    };
    expect(release(END, 1000)).toBe(String(END));
    expect(release(END, 999)).toBe(String(999 * STEP));
    expect(release(999 * STEP, 1000)).toBe(LAST_STEP_PTS);
  });

  it("moves the In to the playhead on the last step", () => {
    const start = playback({ presentedFrame: frame(10, LAST_STEP_PTS) });
    const trim = outTrim(END, { edge: "in", playback: start });
    expect(writtenPts(trim, sampleAt(trim, 1398, lane), start)).toBe(LAST_STEP_PTS);
  });

  it("moves an Out at the exact end to a boundary of another segment on the last step", () => {
    const start = playback({ presentedFrame: frame(10, LAST_STEP_PTS) });
    const trim = outTrim(END, { playback: start });
    const segments = [segment("b", "0", LAST_STEP_PTS)];
    expect(writtenPts(trim, sampleAt(trim, 1398, { ...lane, segments }), start)).toBe(
      LAST_STEP_PTS,
    );
  });

  it("keeps an In in the last step in front of an Out at the exact end", () => {
    // The last step starts at 4410 and has 88 samples.
    const probe = { ...audioProbe, videoDurationTicks: "4498" as TickCount };
    const trim = startTrim({
      edge: "in",
      segments: [segment("a", "4410", "4498")],
      probe,
      totalDurationSeconds: 4498 / 44_100,
    });
    for (const value of [4410, 4450, 4498]) {
      expect(dragTo(trim, value)).toEqual(onStep(4410));
    }
    expect(dragTo(trim, 4409)).toEqual(onStep(3969));
    expect(dragTo(trim, -5)).toEqual(onStep(0));
    // The Out of an In in the last step has no place but the end.
    const out = startTrim({
      segments: [segment("a", "4410", "4498")],
      probe,
      totalDurationSeconds: 4498 / 44_100,
    });
    expect(dragTo(out, 0).pts).toBe("4498");
  });

  it("keeps an edge at its place where two steps do not have the same number of ticks", () => {
    // Steps of 2.2 ticks start at the ticks 0, 2, 4, 7, 9 and 11.
    const slow = (edge: "in" | "out", inPts: string, outPts: string) =>
      startTrim({
        edge,
        segments: [segment("a", inPts, outPts)],
        probe: {
          ...audioProbe,
          videoTimeBase: { n: 1, d: 220 },
          videoDurationTicks: "110" as TickCount,
        },
        totalDurationSeconds: 0.5,
      });
    expect(dragTo(slow("out", "7", "9"), 0)).toEqual(onStep(9));
    expect(dragTo(slow("out", "4", "7"), 0)).toEqual(onStep(7));
    expect(dragTo(slow("in", "7", "9"), 109)).toEqual(onStep(7));
    expect(dragTo(slow("in", "2", "4"), 109)).toEqual(onStep(2));
  });

  it.each([190, 220, 1000, 8000, 11_025, 22_050, 44_100, 14_112_000])(
    "goes to the place that the player reports, with ticks of 1/%i s",
    (d) => {
      const videoTimeBase = { n: 1, d };
      const rate = audioStepRate(videoTimeBase);
      const end = Math.floor(0.3 * d) + 1;
      const source = {
        audioOnly: true,
        videoTimeBase,
        videoDurationTicks: String(end) as TickCount,
      };
      const steps = Array.from(
        { length: Number(lastAudioStep(source)) + 1 },
        (_, step) => Number(audioStepTicks(BigInt(step), videoTimeBase)),
      );
      const trimOf = (edge: "in" | "out") =>
        startTrim({
          edge,
          segments: [segment("a", "0", String(end))],
          probe: {
            ...source,
            videoStartPts: pts("0"),
            avgFrameRate: rate,
            rFrameRate: rate,
          },
          totalDurationSeconds: end / d,
        });
      const trims = { in: trimOf("in"), out: trimOf("out") };
      for (const start of steps) {
        for (const value of [start - 2, start - 1, start, start + 1, start + 2]) {
          if (value < 0 || value > end) {
            continue;
          }
          const shown = Number(
            audioStepTicks(
              BigInt(nominalFrameAt(source, value / d, rate)),
              videoTimeBase,
            ),
          );
          expect(dragTo(trims.in, value)).toEqual(onStep(shown));
          const out = value === end ? end : Math.max(steps[1], shown);
          expect(dragTo(trims.out, value)).toEqual(onStep(out));
          // The target of a target is that target.
          expect(dragTo(trims.in, shown)).toEqual(onStep(shown));
          expect(dragTo(trims.out, out)).toEqual(onStep(out));
        }
      }
    },
  );

  it("seeks back to the step that was on screen", () => {
    // Step 73 of a source at 22050 Hz: 16096.5 ticks, so its PTS is 16097.
    const trim = startTrim({
      segments: [segment("a", "2205", "22050")],
      probe: {
        ...audioProbe,
        videoTimeBase: { n: 1, d: 22_050 },
        videoDurationTicks: "44100" as TickCount,
      },
      totalDurationSeconds: 2,
      playback: playback({ presentedFrame: frame(16_097 / 22_050, "16097") }),
    });
    expect(
      planTrimCancel(trim, playback({ presentedFrame: frame(1, "22050") })),
    ).toEqual({ kind: "frame", frameIndex: 73n });
    expect(
      planTrimCancel(
        trim,
        playback({ presentedFrame: frame(16_097 / 22_050, "16097") }),
      ),
    ).toBeNull();
  });

  it("uses the steps of the clip that has the edge, and keeps its Out at the end", () => {
    const clip = (clipId: string, index: number): VirtualClip => ({
      clipId,
      sourceId: "A",
      index,
      startTicks: BigInt(index * END),
      durationTicks: BigInt(END),
      scale: 1n,
      rangeStart: 0n,
      exactDuration: true,
    });
    const overrides = {
      probe: { ...audioProbe, avgFrameRate: null, rFrameRate: null },
      totalDurationSeconds: (2 * END) / 44_100,
      sequence: {
        attachedClipId: "b1",
        virtual: {
          timeBase: tb44k,
          originPts: pts("0"),
          clips: [clip("a1", 0), clip("b1", 1)],
          totalTicks: BigInt(2 * END),
          exact: true,
        },
        sources: { A: { probe: audioProbe } },
      },
    };
    const trim = outTrim(END + 10 * STEP, overrides);
    expect(trim.clip?.clipId).toBe("b1");
    expect(dragTo(trim, 2 * END)).toEqual(onStep(END + 1000 * STEP));
    expect(
      planTrimRelease(trim, dragTo(trim, END + 20 * STEP + 5), playback()),
    ).toEqual(writesStep(END + 20 * STEP));
    // The In is in the clip in front, so the Out can go to the start of this clip.
    expect(dragTo(trim, 0)).toEqual(onStep(END));
    const last = outTrim(2 * END, overrides);
    expect(dragTo(last, 2 * END)).toMatchObject({
      pts: String(2 * END),
      writesAtOnce: true,
    });
    // The playhead on the last step of this clip, about 1 px in front of the end.
    const start = playback({
      presentedFrame: frame(20, String(END + 1000 * STEP)),
    });
    const back = outTrim(2 * END, { ...overrides, playback: start });
    const view = { laneWidthPx: 2800, totalDurationSeconds: (2 * END) / 44_100 };
    expect(writtenPts(back, sampleAt(back, 2798, view), start)).toBe(String(2 * END));
    // The junction at 1400 px, for the Out of this segment and for an In. With no snap, the edge goes to a
    // step.
    const inTrim = outTrim(2 * END, {
      ...overrides,
      edge: "in",
      segments: [segment("a", String(END + 20 * STEP), String(2 * END))],
    });
    for (const edgeTrim of [trim, inTrim]) {
      const release = (laneX: number, isSnapSuppressed = false) => {
        const target = sampleAt(edgeTrim, laneX, { ...view, isSnapSuppressed });
        return writtenPts(edgeTrim, target, playback());
      };
      expect(release(1394)).toBe(String(END));
      expect(release(1406)).toBe(String(END));
      expect(release(1406, true)).toBe(String(END + 4 * STEP));
      expect(release(1407)).toBe(String(END + 5 * STEP));
    }
  });

  it("keeps an Out at the end of a sequence whose ticks no double names", () => {
    // 60 s at 44101 and 48001 Hz, and 4.07 s at 44100 Hz. 2 ** 53 ticks of the common time base are about
    // 96 s. The Out is at the end, as behind a Remove of the clip that followed.
    const { at, media, probe, virtual } = audioSequence(
      wav(44_101, 2_646_060),
      wav(48_001, 2_880_060),
      wav(44_100, 179_487),
    );
    expect(virtual.totalTicks).toBeGreaterThan(BigInt(Number.MAX_SAFE_INTEGER));
    const totalDurationSeconds = probe.approximateDurationSeconds;
    const place = (tick: number) => at(2, tick).toString();
    const trim = startTrim({
      segments: [segment("a", place(44_100), place(179_487))],
      probe,
      totalDurationSeconds,
      sequence: { virtual, sources: media, attachedClipId: "clip 2" },
    });
    const release = (laneX: number) => {
      // With Alt, the drag does not snap.
      const plan = planScrubSeek({
        pointerX: TIMELINE_GUTTER_WIDTH_PX + laneX,
        phase: "final",
        isDragSample: true,
        canSeek: true,
        canSeekExactly: true,
        canSeekApproximately: true,
        lane: { left: TIMELINE_GUTTER_WIDTH_PX, width: 1200 },
        container: { left: 0, right: TIMELINE_GUTTER_WIDTH_PX + 1200 },
        totalDurationSeconds,
        videoStartPts: trim.videoStartPts,
        videoTimeBase: trim.videoTimeBase,
        videoDurationTicks: probe.videoDurationTicks,
        boundaries: [],
        isSnapSuppressed: true,
        previousLaneX: 1190,
        previousDirection: 1,
      });
      const target = resolveTrimTarget(trim, plan.request, plan.snap, NO_SNAPS);
      return target === null ? null : planTrimRelease(trim, target, playback());
    };
    for (const laneX of [1200, 1300]) {
      expect(release(laneX)).toMatchObject({ kind: "write", pts: place(179_487) });
    }
    // 1180 of 1200 px: 122.0022 s, in step 200 of the third clip.
    expect(release(1180)).toMatchObject({ kind: "write", pts: place(200 * STEP) });
  });

  it("goes back to the step of a running seek, also when no double names its PTS", () => {
    // Clips of 60 s. 2 ** 53 ticks of the common time base are about 96 s.
    const sequence = audioSequence(
      wav(44_100, 2_646_000),
      wav(44_101, 2_646_060),
      wav(48_001, 1_920_040),
    );
    const { at, media, probe, virtual } = sequence;
    const player = playAudioSequence(sequence);
    player.seek(at(2, 1_000_000));
    player.present();
    for (const [tick, step] of [
      [7, 0],
      [480, 480],
      // Step 2000 has 960020 ticks in front of it. The last one is at the margin of that step (ADR 028).
      [960_018, 959_540],
      [960_019, 960_020],
    ]) {
      const trim = startTrim({
        segments: [segment("a", at(2, 0).toString(), at(2, 48_001).toString())],
        probe,
        totalDurationSeconds: 160,
        sequence: { virtual, sources: media, attachedClipId: "clip 2" },
        playback: player.seek(at(2, tick)),
      });
      expect(trim).toMatchObject({
        startPlayheadPts: at(2, step).toString(),
        startPlayheadIsFrame: false,
      });
      // The step is step 0 of the clip, or 1, 1999 or 2000.
      const moved = {
        ...playback(),
        attachedSourceRevisionKey: trim.sourceRevisionKey,
      };
      expect(planTrimCancel(trim, moved)).toEqual({
        kind: "frame",
        frameIndex: BigInt(Math.round((step * 100) / 48_001)),
      });
    }
  });

  it("goes to the place that the player has in a clip with longer ticks", () => {
    // 1 s at 22050 Hz, then 1 s at 44100 Hz. One tick of the first clip is two ticks of the lane.
    const slow = {
      ...audioProbe,
      videoTimeBase: { n: 1, d: 22_050 },
      videoDurationTicks: "22050" as TickCount,
    };
    const fast = { ...audioProbe, videoDurationTicks: "44100" as TickCount };
    const clip = {
      durationTicks: 44_100n,
      rangeStart: 0n,
      exactDuration: true,
    };
    const trim = outTrim(35_280, {
      segments: [segment("a", "8820", "35280")],
      probe: { ...audioProbe, avgFrameRate: null, rFrameRate: null },
      totalDurationSeconds: 2,
      sequence: {
        attachedClipId: "a1",
        virtual: {
          timeBase: tb44k,
          originPts: pts("0"),
          clips: [
            {
              ...clip,
              clipId: "a1",
              sourceId: "A",
              index: 0,
              startTicks: 0n,
              scale: 2n,
            },
            {
              ...clip,
              clipId: "b1",
              sourceId: "B",
              index: 1,
              startTicks: 44_100n,
              scale: 1n,
            },
          ],
          totalTicks: 88_200n,
          exact: true,
        },
        sources: { A: { probe: slow }, B: { probe: fast } },
      },
    });
    // One tick of the source, and not one of the lane.
    const atEnd: TrimTarget = { pts: pts("44100"), snap: null, writesAtOnce: true };
    expect(trimScrubLeadSeconds(trim, atEnd)).toBe(1 / 22_050);
    // The pointer is in the tick 16095 of the clip, which is in step 72. Step 73 starts at the tick 16097.
    expect(dragTo(trim, 32_191)).toEqual(onStep(31_752));
    expect(dragTo(trim, 32_192)).toEqual(onStep(32_194));
    expect(planTrimRelease(trim, dragTo(trim, 32_191), playback())).toEqual(
      writesStep(31_752),
    );
  });
});
