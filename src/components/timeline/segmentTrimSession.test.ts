import { describe, expect, it, vi } from "vitest";
import {
  createOneClipTimelineStore,
  TEST_SEQUENCE_SOURCE_ID,
} from "@/features/timeline/storeTestSupport";
import { getSourceRevisionKey } from "@/features/media";
import {
  createPlaybackStore,
  getDisplayedElapsedSeconds,
  type PlaybackMediaElement,
  type PlaybackSource,
  type PlaybackStore,
} from "@/features/playback";
import { scrubCue } from "@/features/playback/cue";
import { aimed } from "@/features/playback/seekTestSupport";
import type { ImportMediaResult } from "@/features/media/types";
import { createSequencePlayback, virtualMediaOf } from "@/features/sequence";
import {
  TIMELINE_GUTTER_WIDTH_PX,
  type TimelineStore,
  type TimelineStoreState,
} from "@/features/timeline";
import type { SequenceSource } from "@/features/timeline/sequence";
import { createTimelineStore } from "@/features/timeline/store";
import type { Clip, Pts, Rational, TickCount } from "@/types/project";
import { planScrubSeek } from "./scrubSeekPlan";
import type { SnapBoundary } from "./scrubSnap";
import {
  calculateTrimPreviewLayout,
  clampTrimPts,
  collectTrimSnapBoundaries,
  isTrimCurrent,
  keepOutAtEnd,
  resolveTrimTarget,
  shownTrimTarget,
  TRIM_FRAME_WAIT_MS,
  type SegmentTrimProbe,
  type TrimSample,
  type TrimSamplePlace,
  type TrimSequence,
  type TrimTarget,
} from "./segmentTrim";
import {
  createSegmentTrimSession,
  type SegmentTrimClock,
  type SegmentTrimSession,
} from "./segmentTrimSession";

const pts = (value: string) => value as Pts;

const SOURCE_ID = TEST_SEQUENCE_SOURCE_ID;
const tb90k: Rational = { n: 1, d: 90_000 };
const fps25: Rational = { n: 25, d: 1 };
/** One nominal frame at 25 fps on a 1/90000 time base. */
const FRAME = 3600;

/** A constant 25 fps on a 1/90000 time base: the frame grid is exact. */
const gridSource: PlaybackSource = {
  path: "/media/clip.mp4",
  size: 1_048_576,
  mtime: 1_724_976_000,
  videoTimeBase: tb90k,
  videoStartPts: pts("0"),
  avgFrameRate: fps25,
  rFrameRate: fps25,
  approximateDurationSeconds: 10,
};

/** A variable rate: no exact frame grid. */
const vfrSource: PlaybackSource = {
  ...gridSource,
  path: "/media/vfr.mp4",
  rFrameRate: { n: 50, d: 1 },
};

/** 23.976 fps on a 1/24 time base: a coarse time base, no exact frame grid. */
const coarseSource: PlaybackSource = {
  ...gridSource,
  path: "/media/coarse.mp4",
  videoTimeBase: { n: 1, d: 24 },
  avgFrameRate: { n: 24000, d: 1001 },
  rFrameRate: { n: 24000, d: 1001 },
};

/** A WAV file of 3 s (ADR 109). One step has 480 samples. */
const wavSource: PlaybackSource = {
  ...gridSource,
  path: "/media/clip.wav",
  videoTimeBase: { n: 1, d: 48_000 },
  videoDurationTicks: "144000" as TickCount,
  avgFrameRate: { n: 100, d: 1 },
  rFrameRate: { n: 100, d: 1 },
  approximateDurationSeconds: 3,
  audioOnly: true,
};

/** An MP3 in an AVI, with 40 ticks of about 26 ms. Each tick is a step (ADR 109). */
const aviSource: PlaybackSource = {
  ...wavSource,
  path: "/media/clip.avi",
  videoTimeBase: { n: 1152, d: 44_100 },
  videoDurationTicks: "40" as TickCount,
  avgFrameRate: { n: 44_100, d: 1152 },
  rFrameRate: { n: 44_100, d: 1152 },
  approximateDurationSeconds: (40 * 1152) / 44_100,
};

/** A media element that records each assignment of `currentTime` and starts a seek. */
interface FakeVideo extends PlaybackMediaElement {
  seeking: boolean;
  readonly seeks: number[];
  /** Moves the element as a playback does, with no seek. */
  playOnTo: (seconds: number) => void;
}

function createFakeVideo(): FakeVideo {
  let time = 0;
  const seeks: number[] = [];
  return {
    seeking: false,
    seeks,
    readyState: 4,
    duration: 10,
    get currentTime() {
      return time;
    },
    set currentTime(value: number) {
      time = value;
      seeks.push(value);
      this.seeking = true;
    },
    playOnTo: (seconds) => {
      time = seconds;
    },
    play: () => Promise.resolve(),
    pause: () => {},
  };
}

/** A clock whose timers run only when the test says so. */
function createManualClock() {
  const timers = new Map<number, { callback: () => void; delayMs: number }>();
  let next = 1;
  const clock: SegmentTrimClock = {
    setTimeout: (callback, delayMs) => {
      const handle = next++;
      timers.set(handle, { callback, delayMs });
      return handle;
    },
    clearTimeout: (handle) => {
      timers.delete(handle as number);
    },
  };
  const runAll = () => {
    const pending = [...timers.values()];
    timers.clear();
    for (const { callback } of pending) {
      callback();
    }
  };
  const delays = () => [...timers.values()].map(({ delayMs }) => delayMs);
  return { clock, runAll, delays };
}

interface Harness {
  readonly playback: PlaybackStore;
  readonly timeline: TimelineStore;
  readonly video: FakeVideo;
  readonly session: SegmentTrimSession;
  readonly probe: SegmentTrimProbe;
  readonly timers: ReturnType<typeof createManualClock>;
  /**
   * Finishes every running and queued seek of the element, then reports a frame at
   * `mediaTime` as presented, as the preview does from RVFC.
   */
  readonly present: (mediaTime: number) => void;
  /** Finishes every running and queued seek of the element, with no frame. */
  readonly finishSeeks: () => void;
  /** Hides or shows the document, as the panel reports it to the session. */
  readonly setVisible: (visible: boolean) => void;
  /** The extent of the ruler that the panel passes to the session. */
  readonly total: number;
  readonly segmentA: () => { inPts: string; outPts: string };
}

/**
 * A calibrated source with segment a from frame 25 to 49 (1 s to 2 s), and segment b from frame
 * 75 to 99 (3 s to 4 s). The anchor frame (PTS 0) is on screen, and no seek is pending.
 */
function createHarness(
  options: {
    source?: PlaybackSource;
    calibrate?: boolean;
    visible?: boolean;
    /** Segment a, as In and Out PTS. Frames 25 to 49 of a 25 fps source by default. */
    segmentA?: readonly [string, string];
    /** The extent of the ruler, 10 s by default. */
    total?: number;
  } = {},
): Harness {
  const source = options.source ?? gridSource;
  const [aIn, aOut] = options.segmentA ?? ["90000", "180000"];
  const identity = getSourceRevisionKey(source);
  const playback = createPlaybackStore();
  const video = createFakeVideo();
  playback.getState().attach(source, video);
  playback.getState().syncReady(identity, video);
  if (options.calibrate !== false) {
    playback.getState().syncPresentedFrame(identity, 0, 1, video);
  }

  const timeline = createOneClipTimelineStore(
    {
      segments: [
        { id: "a", sourceId: SOURCE_ID, inPts: pts(aIn), outPts: pts(aOut) },
        { id: "b", sourceId: SOURCE_ID, inPts: pts("270000"), outPts: pts("360000") },
      ],
    },
    { generateId: () => "unused" },
  );

  const timers = createManualClock();
  let visible = options.visible ?? true;
  const session = createSegmentTrimSession({
    playback,
    timeline,
    clock: timers.clock,
    isVisible: () => visible,
  });
  const setVisible = (next: boolean) => {
    visible = next;
    session.visibilityChanged(next);
  };
  let presentedFrames = 1;
  const finishSeeks = () => {
    // Each seeked event can start a queued seek, which then needs its own seeked event.
    for (let guard = 0; video.seeking && guard < 8; guard++) {
      video.seeking = false;
      playback.getState().syncSeeked(identity, video);
    }
  };
  const present = (mediaTime: number) => {
    finishSeeks();
    presentedFrames += 1;
    playback.getState().syncPresentedFrame(identity, mediaTime, presentedFrames, video);
  };
  const segmentA = () => {
    const a = timeline.getState().segments.find((segment) => segment.id === "a");
    if (a === undefined) {
      throw new Error("segment a is missing");
    }
    return { inPts: a.inPts, outPts: a.outPts };
  };
  const probe: SegmentTrimProbe = {
    videoStartPts: source.videoStartPts,
    videoTimeBase: source.videoTimeBase,
    videoDurationTicks: source.videoDurationTicks,
    avgFrameRate: source.avgFrameRate,
    rFrameRate: source.rFrameRate,
    audioOnly: source.audioOnly,
  };
  return {
    playback,
    timeline,
    video,
    session,
    probe,
    timers,
    present,
    finishSeeks,
    setVisible,
    total: options.total ?? 10,
    segmentA,
  };
}

function beginOut(h: Harness): void {
  expect(
    h.session.begin({
      segmentId: "a",
      edge: "out",
      hasActiveSource: true,
      totalDurationSeconds: h.total,
      probe: h.probe,
    }),
  ).toBe(true);
}

/** The last `currentTime` that the element received. */
function lastSeek(h: Harness): number | undefined {
  return h.video.seeks[h.video.seeks.length - 1];
}

/** The middle of nominal frame `index`, in seconds: the time that seekToFrameIndex seeks to. */
function frameMiddle(index: number): number {
  return (index * FRAME + FRAME / 2) / 90_000;
}

const GUTTER = TIMELINE_GUTTER_WIDTH_PX;
type LaneBox = TrimSamplePlace["lane"];

/**
 * The samples of a drag of a video edge, each on its own lane, with the calls of the timeline panel. It has no
 * `keepOutAtEnd`, because no drag here starts with the playhead at the end of a clip. The view has 1000 px.
 * `playback` is the store that the session reads.
 */
function dragOn(
  session: SegmentTrimSession,
  playback: PlaybackStore,
  timeline: TimelineStore,
  totalDurationSeconds: number,
) {
  let last: TrimSample | null = null;
  const sample = (
    phase: "scrub" | "final",
    pointerX: number,
    lane: LaneBox,
    total = totalDurationSeconds,
  ) => {
    const trim = session.getDraggingTrim();
    if (trim === null) {
      throw new Error("no trim drags");
    }
    const { videoStartPts, videoTimeBase } = trim;
    const place: TrimSamplePlace = {
      pointerX,
      lane,
      container: { left: 0, right: GUTTER + 1000 },
      totalDurationSeconds: total,
    };
    const { segments, clips, virtual } = timeline.getState();
    const snaps = collectTrimSnapBoundaries({
      trim,
      segments,
      totalDurationSeconds: total,
    });
    const plan = planScrubSeek({
      ...place,
      phase,
      isDragSample: true,
      canSeek: true,
      canSeekExactly: true,
      canSeekApproximately: false,
      videoStartPts,
      videoTimeBase,
      videoDurationTicks: null,
      boundaries: snaps.boundaries,
      isSnapSuppressed: false,
      previousLaneX: null,
      previousDirection: 0,
    });
    const drawn = getDisplayedElapsedSeconds(
      playback.getState(),
      videoStartPts,
      videoTimeBase,
    );
    const axis = clips.length > 1 ? virtual : null;
    const shown =
      phase === "final" ? shownTrimTarget(trim, last, place, drawn, axis) : null;
    const target = shown ?? resolveTrimTarget(trim, plan.request, plan.snap, snaps);
    last = { ...place, target };
    return target;
  };
  return {
    scrub: (pointerX: number, lane: LaneBox) => {
      session.scrub(sample("scrub", pointerX, lane));
    },
    /** `total` is the extent at the release, when it changed during the drag. */
    release: (pointerX: number, lane: LaneBox, total?: number) => {
      session.release(sample("final", pointerX, lane, total));
    },
    cancel: (pointerX: number, lane: LaneBox) => {
      session.abandon(sample("final", pointerX, lane));
    },
  };
}

const snapAt = (value: string): SnapBoundary => {
  const seconds = Number(value) / 90_000;
  return { pts: pts(value), elapsedSeconds: seconds, ratio: seconds / 10 };
};

describe("segmentTrimSession: the start", () => {
  it("selects the segment at the start and changes nothing during the drag", () => {
    const h = createHarness();
    beginOut(h);
    expect(h.timeline.getState().currentSegmentId).toBe("a");
    expect(h.session.getView()).toEqual({
      segmentId: "a",
      edge: "out",
      fixedPts: "90000",
      targetPts: null,
      phase: "dragging",
    });
    expect(h.session.isDragging()).toBe(true);

    const view = h.session.getView();
    h.session.scrub({ pts: pts("270000"), snap: null, writesAtOnce: false });
    expect(h.playback.getState().seekTargetSeconds).toBe(3);
    // The preview of a video follows the playhead, so a sample does not change the view.
    expect(h.session.getView()).toBe(view);
    h.present(3);
    h.session.scrub({ pts: pts("315000"), snap: null, writesAtOnce: false });
    expect(h.segmentA()).toEqual({ inPts: "90000", outPts: "180000" });
    expect(h.timeline.getState().canUndo).toBe(false);
  });

  it("never starts off the exact frame grid: a variable rate or a coarse time base", () => {
    for (const source of [vfrSource, coarseSource]) {
      const h = createHarness({ source });
      const input = {
        segmentId: "a",
        edge: "out" as const,
        hasActiveSource: true,
        totalDurationSeconds: 10,
        probe: h.probe,
      };
      expect(h.session.canBegin(input)).toBe(false);
      expect(h.session.begin(input)).toBe(false);
      // Nothing changed: the edge press stays the click of ADR 007.
      expect(h.timeline.getState().currentSegmentId).toBeNull();
      expect(h.session.getView()).toBeNull();
      expect(h.session.isDragging()).toBe(false);
    }
  });

  it("does not start without a ready calibration, and changes nothing then", () => {
    const h = createHarness({ calibrate: false });
    const input = {
      segmentId: "a",
      edge: "out" as const,
      hasActiveSource: true,
      totalDurationSeconds: 10,
      probe: h.probe,
    };
    expect(h.session.canBegin(input)).toBe(false);
    expect(h.session.begin(input)).toBe(false);
    expect(h.timeline.getState().currentSegmentId).toBeNull();
  });
});

// ADR 074: the start of a trim takes the playback from a program play.
describe("segmentTrimSession: a program play", () => {
  function inputOf(h: Harness) {
    return {
      segmentId: "a",
      edge: "out" as const,
      hasActiveSource: true,
      totalDurationSeconds: h.total,
      probe: h.probe,
    };
  }

  it("ends the run at the start, and records the playhead of the paused playback", () => {
    const h = createHarness();
    const calls: string[] = [];
    const session = createSegmentTrimSession({
      playback: h.playback,
      timeline: h.timeline,
      clock: h.timers.clock,
      isVisible: () => true,
      endProgramPlay: () => {
        calls.push("end");
        // The run paused on the frame at 2 s.
        h.present(2);
        return true;
      },
    });
    expect(session.begin(inputOf(h))).toBe(true);
    expect(calls).toEqual(["end"]);
    expect(session.getDraggingTrim()?.startPlayheadPts).toBe("180000");
  });

  it("ends no run for a press that cannot start a trim", () => {
    const h = createHarness({ calibrate: false });
    const endProgramPlay = vi.fn(() => true);
    const session = createSegmentTrimSession({
      playback: h.playback,
      timeline: h.timeline,
      clock: h.timers.clock,
      isVisible: () => true,
      endProgramPlay,
    });
    expect(session.begin(inputOf(h))).toBe(false);
    expect(endProgramPlay).not.toHaveBeenCalled();
  });
});

describe("segmentTrimSession: the armed edge press and the dialogs (ADR 065)", () => {
  it("locks Rename Segment from the armed press to the end of the drag", () => {
    const h = createHarness();
    expect(h.session.isLocked()).toBe(false);
    h.session.armPress({ segmentId: "a", edge: "out" });
    expect(h.session.isPressArmed()).toBe(true);
    expect(h.session.isLocked()).toBe(true);
    // The press crosses the drag threshold and becomes a trim.
    beginOut(h);
    h.session.armPress(null);
    expect(h.session.isPressArmed()).toBe(false);
    expect(h.session.isLocked()).toBe(true);
    h.session.drop();
    expect(h.session.isLocked()).toBe(false);
  });

  it("tells its listeners when a press is armed and when it ends (ADR 069)", () => {
    // The button of Export Frame shows itself disabled while a press is armed.
    const h = createHarness();
    const listener = vi.fn();
    const unsubscribe = h.session.subscribe(listener);
    h.session.armPress({ segmentId: "a", edge: "out" });
    expect(listener).toHaveBeenCalledTimes(1);
    // A second press on another edge is still an armed press.
    h.session.armPress({ segmentId: "a", edge: "in" });
    expect(listener).toHaveBeenCalledTimes(1);
    h.session.armPress(null);
    expect(listener).toHaveBeenCalledTimes(2);
    h.session.armPress(null);
    expect(listener).toHaveBeenCalledTimes(2);
    unsubscribe();
  });

  it("does not let an armed press become a trim while a modal dialog is open", () => {
    const h = createHarness();
    const input = {
      segmentId: "a",
      edge: "out" as const,
      hasActiveSource: true,
      totalDurationSeconds: h.total,
      probe: h.probe,
      isModalOpen: true,
    };
    expect(h.session.canBegin(input)).toBe(false);
    expect(h.session.begin(input)).toBe(false);
    expect(h.session.isDragging()).toBe(false);
    expect(h.timeline.getState().currentSegmentId).toBeNull();
    expect(h.session.begin({ ...input, isModalOpen: false })).toBe(true);
  });
});

describe("segmentTrimSession: the release", () => {
  it("seeks to the target frame and commits a frame that rounds to it, as one undo step", () => {
    const h = createHarness();
    beginOut(h);
    h.session.scrub({ pts: pts("270000"), snap: null, writesAtOnce: false });
    h.present(3); // frame 75, the frame of the scrub
    // The target 275000 lies in frame 76.
    h.session.release({ pts: pts("275000"), snap: null, writesAtOnce: false });
    // seekToFrameIndex aims at the middle of frame 76, and shows its nominal start.
    expect(lastSeek(h)).toBeCloseTo(frameMiddle(76), 9);
    expect(h.playback.getState().seekTargetSeconds).toBeCloseTo(76 / 25, 9);
    expect(h.session.getView()?.phase).toBe("committing");
    expect(h.segmentA().outPts).toBe("180000");

    h.present(3.04); // frame 76
    expect(h.segmentA()).toEqual({ inPts: "90000", outPts: "273600" });
    expect(h.session.getView()).toBeNull();
    expect(h.session.getNoticeCount()).toBe(0);
    h.timeline.getState().undo();
    expect(h.segmentA()).toEqual({ inPts: "90000", outPts: "180000" });
    expect(h.timeline.getState().canUndo).toBe(false);
  });

  it("writes at once when the frame on screen rounds to the target frame", () => {
    // The scrub target never clears, so a release after a pause on a frame must not wait.
    const h = createHarness();
    beginOut(h);
    h.session.scrub({ pts: pts("273600"), snap: null, writesAtOnce: false });
    h.present(3.04); // frame 76 is on screen, and the scrub target stays
    expect(h.playback.getState().seekTargetSeconds).not.toBeNull();
    h.session.release({ pts: pts("274500"), snap: null, writesAtOnce: false });
    expect(h.segmentA().outPts).toBe("273600");
    expect(h.session.getView()).toBeNull();
    // The seek to frame 76 still ends the drag on that frame, and not on a keyframe.
    expect(lastSeek(h)).toBeCloseTo(frameMiddle(76), 9);
  });

  it("waits through a late frame of another frame, and never writes it", () => {
    // The frame of the scrub, composited before the release seek completed, reaches a callback
    // after it and clears the target.
    const h = createHarness();
    beginOut(h);
    h.session.scrub({ pts: pts("270000"), snap: null, writesAtOnce: false });
    h.present(3);
    h.session.release({ pts: pts("275000"), snap: null, writesAtOnce: false });
    h.present(3); // frame 75 again
    expect(h.playback.getState().seekTargetSeconds).toBeNull();
    expect(h.segmentA().outPts).toBe("180000");
    expect(h.session.getView()?.phase).toBe("committing");
    // The frame of the target still commits.
    h.playback
      .getState()
      .syncPresentedFrame(getSourceRevisionKey(gridSource), 3.04, 99, h.video);
    expect(h.segmentA().outPts).toBe("273600");
  });

  it("drops the trim visibly when no frame of the target arrives within 3 s of the release", () => {
    const h = createHarness();
    beginOut(h);
    h.session.scrub({ pts: pts("270000"), snap: null, writesAtOnce: false });
    h.present(3);
    h.session.release({ pts: pts("275000"), snap: null, writesAtOnce: false });
    // The bound starts at the release, before any seeked event.
    expect(h.timers.delays()).toEqual([TRIM_FRAME_WAIT_MS]);
    expect(TRIM_FRAME_WAIT_MS).toBe(3000);
    h.present(3); // only a frame of another frame arrives
    h.timers.runAll();
    expect(h.session.getView()).toBeNull();
    expect(h.session.getNoticeCount()).toBe(1);
    expect(h.segmentA().outPts).toBe("180000");
    // A frame that arrives later changes nothing.
    h.playback
      .getState()
      .syncPresentedFrame(getSourceRevisionKey(gridSource), 3.04, 99, h.video);
    expect(h.segmentA().outPts).toBe("180000");
  });

  it("counts each release, also of a trim that then fails (ADR 089)", () => {
    const h = createHarness();
    expect(h.session.getReleaseCount()).toBe(0);
    // A release with no trim that drags counts nothing.
    h.session.release({ pts: pts("275000"), snap: null, writesAtOnce: false });
    expect(h.session.getReleaseCount()).toBe(0);
    beginOut(h);
    expect(h.session.getReleaseCount()).toBe(0);
    h.session.release({ pts: pts("275000"), snap: null, writesAtOnce: false });
    // The count goes up at the release, while the trim waits for its frame.
    expect(h.session.getView()?.phase).toBe("committing");
    expect(h.session.getReleaseCount()).toBe(1);
    h.timers.runAll();
    expect(h.session.getNoticeCount()).toBe(1);
    expect(h.session.getReleaseCount()).toBe(1);
    beginOut(h);
    h.session.release({ pts: pts("275000"), snap: null, writesAtOnce: false });
    expect(h.session.getReleaseCount()).toBe(2);
  });

  it("bounds a seek that never completes too", () => {
    const h = createHarness();
    beginOut(h);
    h.session.release({ pts: pts("275000"), snap: null, writesAtOnce: false });
    expect(h.video.seeking).toBe(true);
    h.timers.runAll();
    expect(h.session.getNoticeCount()).toBe(1);
    expect(h.session.getView()).toBeNull();
  });

  it("writes a snap at once, and still seeks the element there", () => {
    const h = createHarness();
    beginOut(h);
    h.session.scrub({ pts: pts("260000"), snap: null, writesAtOnce: false });
    h.session.release({
      pts: pts("270000"),
      snap: snapAt("270000"),
      writesAtOnce: true,
    });
    expect(h.segmentA()).toEqual({ inPts: "90000", outPts: "270000" });
    expect(h.session.getView()).toBeNull();
    expect(h.timers.delays()).toEqual([]);
    expect(h.playback.getState().seekTargetSeconds).toBe(3);
  });

  it("writes the frame on screen at once when the target is on screen and no seek is pending", () => {
    const h = createHarness();
    expect(
      h.session.begin({
        segmentId: "a",
        edge: "in",
        hasActiveSource: true,
        totalDurationSeconds: 10,
        probe: h.probe,
      }),
    ).toBe(true);
    const seeksBefore = h.video.seeks.length;
    // The anchor frame, frame 0, is on screen, and the target lies in frame 0.
    h.session.release({ pts: pts("1000"), snap: null, writesAtOnce: false });
    expect(h.video.seeks.length).toBe(seeksBefore);
    expect(h.segmentA()).toEqual({ inPts: "0", outPts: "180000" });
  });

  it("sends no scrub seek after the release", () => {
    const h = createHarness();
    beginOut(h);
    h.session.release({ pts: pts("275000"), snap: null, writesAtOnce: false });
    const seeks = h.video.seeks.length;
    h.session.scrub({ pts: pts("300000"), snap: null, writesAtOnce: false });
    expect(h.video.seeks.length).toBe(seeks);
  });
});

// ADR 030: a zoom, a resize or a pan moves the lane under a pointer that rests.
describe("segmentTrimSession: a lane that moves during the drag", () => {
  /** 125 px for each second. The view shows 8 s of the 10 s. */
  const ZOOMED: LaneBox = { left: GUTTER, width: 1250 };
  /** 100 px for each second, after Zoom to Fit. */
  const FITTED: LaneBox = { left: GUTTER, width: 1000 };
  /** The lane of `ZOOMED` after a pan of 1.2 s. */
  const PANNED: LaneBox = { left: GUTTER - 150, width: 1250 };

  /** A drag of the Out of segment a from 6 s. */
  function dragOut() {
    const h = createHarness({ segmentA: ["90000", "540000"] });
    beginOut(h);
    return {
      ...h,
      ...dragOn(h.session, h.playback, h.timeline, h.total),
      /** The PTS that the playhead shows, and with it the edge of the preview. */
      shown: () =>
        Math.round(
          getDisplayedElapsedSeconds(h.playback.getState(), pts("0"), tb90k) * 90_000,
        ),
    };
  }

  it.each<[string, LaneBox]>([
    ["Zoom to Fit", FITTED],
    ["a pan", PANNED],
  ])("writes the frame that the preview shows after %s", (_, moved) => {
    const h = dragOut();
    // The pointer is at 4.416 s, in frame 110.
    h.scrub(GUTTER + 552, ZOOMED);
    h.present(4.4);
    expect(h.shown()).toBe(397_440);
    h.release(GUTTER + 552, moved);
    expect(h.segmentA().outPts).toBe(String(110 * FRAME));
  });

  it("writes the boundary that the preview shows, also when the pointer moves by 2 px", () => {
    const h = dragOut();
    // The In of segment b is at 3 s, 5 px in front of the pointer.
    h.scrub(GUTTER + 380, ZOOMED);
    expect(h.shown()).toBe(270_000);
    h.release(GUTTER + 382, PANNED);
    expect(h.segmentA().outPts).toBe("270000");
  });

  it("goes to a pointer that moved by 5 px, on the new lane", () => {
    const h = dragOut();
    h.scrub(GUTTER + 552, ZOOMED);
    // 5.57 s.
    h.release(GUTTER + 557, FITTED);
    h.present(5.56);
    expect(h.segmentA().outPts).toBe(String(139 * FRAME));
  });

  it("goes to the pointer on the new lane when a key moved the playhead", () => {
    const h = dragOut();
    h.scrub(GUTTER + 552, ZOOMED);
    // Back by 1 s, from frame 110 to frame 85 (ADR 037). The preview goes there with the playhead.
    h.playback.getState().seekToFrameIndex(85, { keepPlaying: true });
    expect(h.shown()).toBe(85 * FRAME);
    // 5.52 s.
    h.release(GUTTER + 552, FITTED);
    h.present(5.52);
    expect(h.segmentA().outPts).toBe(String(138 * FRAME));
  });

  it("seeks to the target that the preview shows when the drag is cancelled", () => {
    const h = dragOut();
    h.scrub(GUTTER + 552, ZOOMED);
    h.finishSeeks();
    const seeks = h.video.seeks.length;
    h.cancel(GUTTER + 552, FITTED);
    expect(h.video.seeks).toHaveLength(seeks + 1);
    expect(lastSeek(h)).toBeCloseTo(aimed(4.416), 9);
    expect(h.shown()).toBe(397_440);
    expect(h.segmentA().outPts).toBe("540000");
  });
});

describe("segmentTrimSession: an audio source (ADR 109)", () => {
  /** The harness for one segment of an audio file. */
  function createAudioHarness(source: PlaybackSource, inPts: string, outPts: string) {
    const total = source.approximateDurationSeconds ?? 0;
    const h = createHarness({ source, segmentA: [inPts, outPts], total });
    const { videoStartPts, videoTimeBase } = source;
    /** The place of the playhead, in seconds. */
    const shown = () =>
      getDisplayedElapsedSeconds(h.playback.getState(), videoStartPts, videoTimeBase);
    return {
      ...h,
      shown,
      /** The edge of the preview of the trim that moves, in percent of the source, or null for no box. */
      previewEnd: () => {
        const view = h.session.getView();
        if (view === null) {
          throw new Error("no trim");
        }
        const layout = calculateTrimPreviewLayout(
          view,
          shown(),
          videoStartPts,
          videoTimeBase,
          total,
        );
        return layout === null ? null : layout.leftPercent + layout.widthPercent;
      },
      /** Drags the Out to a place of the pointer, and returns the target. */
      dragTo: (place: number) => {
        if (!h.session.isDragging()) {
          beginOut(h);
        }
        const trim = h.session.getDraggingTrim();
        if (trim === null) {
          throw new Error("no trim");
        }
        const request = { kind: "pts", pts: pts(String(place)) } as const;
        const target = resolveTrimTarget(trim, request, null, {
          boundaries: [],
          storedPts: new Set(),
          exactPts: new Set(),
          junctionPts: new Set(),
        });
        h.session.scrub(target);
        return target;
      },
      /** The player ends its seeks and reports the step of its position. */
      report: () => {
        h.finishSeeks();
        h.present(Math.floor((h.video.currentTime + 1e-9) * 100) / 100);
      },
    };
  }

  it("shows the step that the release writes, also behind a jump during a playback", () => {
    const request = vi.spyOn(scrubCue, "request").mockImplementation(() => {});
    const h = createAudioHarness(wavSource, "0", "96480");
    h.playback.getState().play();
    h.video.playOnTo(1);
    h.report();
    // A jump to 2 s, which plays on to 2.5 s.
    h.playback.getState().seekToPts(pts("96000"), { keepPlaying: true });
    h.report();
    h.video.playOnTo(2.5);
    h.report();
    h.playback.getState().pause();
    expect(h.shown()).toBe(2.5);

    // The pointer is at 2.002 s.
    const target = h.dragTo(96_096);
    expect(h.shown()).toBe(2);
    h.report();
    expect(h.shown()).toBe(2);
    // The drag did not move away from the jump, so it makes no sound (ADR 022).
    expect(request).not.toHaveBeenCalled();
    h.dragTo(98_880);
    expect(request.mock.calls).toEqual([[2.06, 1, "drag"]]);
    h.dragTo(96_096);
    h.report();
    h.session.release(target);
    expect(h.segmentA()).toEqual({ inPts: "0", outPts: "96000" });
    request.mockRestore();
  });

  it("shows the exact end each time that a drag goes there", () => {
    const h = createAudioHarness(wavSource, "0", "144000");
    for (const place of [144_000, 144_000]) {
      const target = h.dragTo(place);
      // The playhead is at the last tick, and not at the start of the last step.
      expect(h.shown()).toBe(143_999 / 48_000);
      h.report();
      expect(h.shown()).toBe(143_999 / 48_000);
      expect(h.previewEnd()).toBe(100);
      h.session.release(target);
      h.report();
      expect(h.shown()).toBe(2.99);
      expect(h.segmentA()).toEqual({ inPts: "0", outPts: "144000" });
    }
  });

  it("shows an Out in front of the last step and one behind it at two places", () => {
    // The last step has 26 ms, and both targets put the player at its start.
    const h = createAudioHarness(aviSource, "30", "40");
    for (const place of [40, 39, 40]) {
      expect(h.dragTo(place)?.pts).toBe(String(place));
      expect(h.shown()).toBe((39 * 1152) / 44_100);
      expect(h.previewEnd()).toBeCloseTo((100 * place) / 40, 9);
    }
    h.dragTo(35);
    expect(h.previewEnd()).toBeCloseTo((100 * 35) / 40, 9);

    // A segment of the last step alone has a box.
    const last = createAudioHarness(aviSource, "39", "40");
    last.dragTo(40);
    expect(last.previewEnd()).toBeCloseTo(100, 9);
  });

  it("shows the target of the trim when the playhead leaves it", () => {
    for (const [place, percent] of [
      [144_000, 100],
      [96_096, (100 * 96_000) / 144_000],
    ]) {
      const h = createAudioHarness(wavSource, "0", "144000");
      // The edge stays at its place until the first sample.
      beginOut(h);
      expect(h.previewEnd()).toBe(100);
      const target = h.dragTo(place);
      h.report();
      // A key moves the playhead back by 1 s while the pointer rests (ADR 037). A window of the player
      // that fails moves it too.
      h.playback.getState().seekToPts(pts("48000"));
      expect(h.shown()).toBe(1);
      expect(h.previewEnd()).toBeCloseTo(percent, 9);
      h.report();
      expect(h.previewEnd()).toBeCloseTo(percent, 9);
      h.session.release(target);
      expect(h.segmentA()).toEqual({ inPts: "0", outPts: String(target?.pts) });
    }
  });
});

describe("segmentTrimSession: the end of the source, snaps and the bound", () => {
  it("stops an Out edge released at or past the end of the source on the last frame", () => {
    // The end of the lane maps to the end of the extent (10 s), where no frame starts. Frame
    // 249, at 9.96 s, is the last frame, and the Out is then the Out that Mark Out on it gives.
    for (const end of ["900000", "990000"]) {
      const h = createHarness();
      beginOut(h);
      h.session.scrub({ pts: pts("450000"), snap: null, writesAtOnce: false });
      h.present(5);
      h.session.release({ pts: pts(end), snap: null, writesAtOnce: false });
      expect(lastSeek(h)).toBeCloseTo(frameMiddle(249), 9);
      expect(h.playback.getState().seekTargetSeconds).toBeCloseTo(249 / 25, 9);
      h.present(9.96);
      expect(h.segmentA()).toEqual({ inPts: "90000", outPts: String(249 * FRAME) });
      expect(h.session.getNoticeCount()).toBe(0);
    }
  });

  it.each([
    {
      label: "29.97 fps on 1/1000",
      timeBase: { n: 1, d: 1000 },
      rate: { n: 30000, d: 1001 },
      extent: "10010",
      segmentA: ["1001", "2002"] as const,
      // Frame 299 starts at 9976.63 ms, stored rounded to 9977.
      lastFrame: 299,
      lastFrameSeconds: 9.977,
      lastFramePts: "9977",
    },
    {
      label: "23.976 fps on 1/600",
      timeBase: { n: 1, d: 600 },
      rate: { n: 24000, d: 1001 },
      extent: "25025",
      segmentA: ["751", "1502"] as const,
      // Frame 999 starts at 41.66625 s, stored rounded to 25000 ticks.
      lastFrame: 999,
      lastFrameSeconds: 25000 / 600,
      lastFramePts: "25000",
    },
  ])(
    "stops an Out edge at the end of the source on the last frame with a margin of one tick: $label",
    (grid) => {
      const source: PlaybackSource = {
        ...gridSource,
        path: `/media/${grid.extent}.mp4`,
        videoTimeBase: grid.timeBase,
        videoDurationTicks: grid.extent as TickCount,
        approximateDurationSeconds:
          (Number(grid.extent) * grid.timeBase.n) / grid.timeBase.d,
        avgFrameRate: grid.rate,
        rFrameRate: grid.rate,
      };
      const h = createHarness({
        source,
        segmentA: grid.segmentA,
        total: source.approximateDurationSeconds ?? 0,
      });
      beginOut(h);
      h.session.release({ pts: pts(grid.extent), snap: null, writesAtOnce: false });
      const middle = ((2 * grid.lastFrame + 1) * grid.rate.d) / (2 * grid.rate.n);
      expect(lastSeek(h)).toBeCloseTo(middle, 9);
      h.present(grid.lastFrameSeconds);
      expect(h.segmentA().outPts).toBe(grid.lastFramePts);
      expect(h.session.getNoticeCount()).toBe(0);
    },
  );

  it("fails visibly on an Out trim to an extent that ends after the last video frame", () => {
    // No videoDurationTicks: the extent of the ruler comes from the container, 10.2 s, and the
    // video ends with frame 249 at 9.96 s. The cap names frame 254, which the source does not
    // have, so the browser shows frame 249, and the trim writes nothing. End and Mark Out reach
    // that Out instead.
    const source: PlaybackSource = {
      ...gridSource,
      path: "/media/container.mkv",
      approximateDurationSeconds: 10.2,
    };
    const h = createHarness({ source, total: 10.2 });
    beginOut(h);
    h.session.release({ pts: pts("918000"), snap: null, writesAtOnce: false });
    expect(lastSeek(h)).toBeCloseTo(frameMiddle(254), 9);
    h.present(9.96);
    expect(h.segmentA().outPts).toBe("180000");
    h.timers.runAll();
    expect(h.session.getNoticeCount()).toBe(1);
    expect(h.session.getView()).toBeNull();
    expect(h.segmentA()).toEqual({ inPts: "90000", outPts: "180000" });
    expect(h.timeline.getState().canUndo).toBe(false);
  });

  it("keeps a stored Out on the last frame when the extent ends at the start of that frame", () => {
    // A WebM file at 25 fps on a 1/1000 time base, with no videoDurationTicks. Its Matroska
    // Duration, 9.96 s, is the start of the last block, frame 249, and not its end. The extent
    // names frame 248 as the last one, and the stored Out on frame 249 raises the cap to it.
    const source: PlaybackSource = {
      ...gridSource,
      path: "/media/short.webm",
      videoTimeBase: { n: 1, d: 1000 },
      approximateDurationSeconds: 9.96,
    };
    const h = createHarness({ source, segmentA: ["4000", "9960"], total: 9.96 });
    beginOut(h);
    const trim = h.session.getDraggingTrim();
    expect(trim?.maxPts).toBe("9960");
    // The first move of the drag, to the end of the lane, does not move the Out back.
    if (trim !== null) {
      expect(clampTrimPts(trim, pts("9960"))).toBe("9960");
    }
    // The release seeks to the middle of frame 249, which the duration clamps to 9.96 s.
    h.session.release({ pts: pts("9960"), snap: null, writesAtOnce: false });
    expect(lastSeek(h)).toBeCloseTo(9.96, 9);
    h.present(9.96);
    expect(h.segmentA()).toEqual({ inPts: "4000", outPts: "9960" });
    expect(h.session.getNoticeCount()).toBe(0);
    expect(h.session.getView()).toBeNull();
  });

  it("seeks to the frame of a snap with seekToFrameIndex, and writes the stored PTS", () => {
    const h = createHarness();
    beginOut(h);
    h.session.scrub({ pts: pts("350000"), snap: null, writesAtOnce: false });
    h.present(3.88);
    // The Out of b, frame 100.
    h.session.release({
      pts: pts("360000"),
      snap: snapAt("360000"),
      writesAtOnce: true,
    });
    expect(h.segmentA().outPts).toBe("360000");
    expect(lastSeek(h)).toBeCloseTo(frameMiddle(100), 9);
    expect(h.playback.getState().seekTargetSeconds).toBeCloseTo(4, 9);
  });

  it("commits a frame of the target that a callback shows while the seek still runs", () => {
    // A late callback of the drag, out of order, shows the frame of the target before the seek
    // of the release completes.
    const h = createHarness();
    beginOut(h);
    h.session.scrub({ pts: pts("270000"), snap: null, writesAtOnce: false });
    h.present(3);
    h.session.release({ pts: pts("275000"), snap: null, writesAtOnce: false });
    expect(h.video.seeking).toBe(true);
    h.playback
      .getState()
      .syncPresentedFrame(getSourceRevisionKey(gridSource), 3.04, 99, h.video);
    expect(h.segmentA().outPts).toBe("273600");
    expect(h.session.getView()).toBeNull();
  });

  it("counts only visible time for the bound, and starts it again on each return", () => {
    const h = createHarness();
    beginOut(h);
    h.session.release({ pts: pts("275000"), snap: null, writesAtOnce: false });
    expect(h.timers.delays()).toEqual([TRIM_FRAME_WAIT_MS]);
    // The window is minimized: the bound stops, and the trim does not fail.
    h.setVisible(false);
    expect(h.timers.delays()).toEqual([]);
    h.timers.runAll();
    expect(h.session.getView()?.phase).toBe("committing");
    // Back to visible: a whole bound starts again.
    h.setVisible(true);
    expect(h.timers.delays()).toEqual([TRIM_FRAME_WAIT_MS]);
    h.present(3.04);
    expect(h.segmentA().outPts).toBe("273600");
    expect(h.timers.delays()).toEqual([]);
  });

  it("starts the bound only when the document becomes visible after a hidden release", () => {
    const h = createHarness({ visible: false });
    beginOut(h);
    h.session.release({ pts: pts("275000"), snap: null, writesAtOnce: false });
    expect(h.timers.delays()).toEqual([]);
    h.setVisible(true);
    expect(h.timers.delays()).toEqual([TRIM_FRAME_WAIT_MS]);
    h.timers.runAll();
    expect(h.session.getNoticeCount()).toBe(1);
  });

  it("returns Escape to where a pending grid step drew the playhead", () => {
    const h = createHarness();
    // A step to frame 1 is pending: the playhead shows its nominal start, 0.04 s.
    h.playback.getState().seekNominal(1);
    expect(h.playback.getState().seekTargetSeconds).toBeCloseTo(0.04, 9);
    beginOut(h);
    h.session.scrub({ pts: pts("270000"), snap: null, writesAtOnce: false });
    h.present(3);
    h.session.cancel();
    expect(h.playback.getState().seekTargetSeconds).toBeCloseTo(0.04, 9);
    expect(lastSeek(h)).toBeCloseTo(frameMiddle(1), 9);
  });
});

describe("segmentTrimSession: drops after the release", () => {
  it("drops the trim visibly when the calibration becomes unavailable", () => {
    const h = createHarness();
    beginOut(h);
    h.session.release({ pts: pts("275000"), snap: null, writesAtOnce: false });
    h.playback
      .getState()
      .syncPresentationUnavailable(getSourceRevisionKey(gridSource), h.video);
    expect(h.session.getView()).toBeNull();
    expect(h.session.getNoticeCount()).toBe(1);
    expect(h.timers.delays()).toEqual([]);
    h.present(3.04);
    expect(h.segmentA().outPts).toBe("180000");
  });

  it("drops the trim visibly when the source changes", () => {
    const h = createHarness();
    beginOut(h);
    h.session.release({ pts: pts("275000"), snap: null, writesAtOnce: false });
    const other: PlaybackSource = { ...gridSource, path: "/media/other.mp4" };
    h.playback.getState().attach(other, createFakeVideo());
    expect(h.session.getView()).toBeNull();
    expect(h.session.getNoticeCount()).toBe(1);
    expect(h.segmentA().outPts).toBe("180000");
  });

  it("drops the trim visibly when a later seek replaces the seek of the release", () => {
    const h = createHarness();
    beginOut(h);
    h.session.release({ pts: pts("275000"), snap: null, writesAtOnce: false });
    h.playback.getState().seekToPts(pts("450000"));
    expect(h.session.getView()).toBeNull();
    expect(h.session.getNoticeCount()).toBe(1);
    h.present(3.04);
    expect(h.segmentA().outPts).toBe("180000");
  });

  it("drops the trim visibly when playback starts", () => {
    const h = createHarness();
    beginOut(h);
    h.session.release({ pts: pts("275000"), snap: null, writesAtOnce: false });
    h.playback.getState().play();
    expect(h.session.getView()).toBeNull();
    expect(h.session.getNoticeCount()).toBe(1);
  });

  it("drops the trim visibly when the segment changed before the frame", () => {
    // N3: an undo or an edit during the wait moves the boundary under the trim.
    const h = createHarness();
    beginOut(h);
    h.session.release({ pts: pts("275000"), snap: null, writesAtOnce: false });
    h.timeline.getState().trimSegmentEdge("a", "in", pts("100800"));
    const segmentsBefore = h.timeline.getState().segments;
    h.present(3.04);
    expect(h.timeline.getState().segments).toBe(segmentsBefore);
    expect(h.session.getView()).toBeNull();
    expect(h.session.getNoticeCount()).toBe(1);
  });

  it("drops a waiting trim visibly when a new trim starts", () => {
    const h = createHarness();
    beginOut(h);
    h.session.release({ pts: pts("275000"), snap: null, writesAtOnce: false });
    expect(
      h.session.begin({
        segmentId: "b",
        edge: "in",
        hasActiveSource: true,
        totalDurationSeconds: 10,
        probe: h.probe,
      }),
    ).toBe(true);
    expect(h.session.getNoticeCount()).toBe(1);
    expect(h.session.getView()).toMatchObject({ segmentId: "b", phase: "dragging" });
    expect(h.timers.delays()).toEqual([]);
    h.present(3.04);
    expect(h.segmentA().outPts).toBe("180000");
  });

  it("drops the trim visibly when the store refuses the boundary", () => {
    const h = createHarness();
    beginOut(h);
    h.timeline.setState({ trimSegmentEdge: () => undefined });
    h.session.release({ pts: pts("270000"), snap: null, writesAtOnce: true });
    expect(h.session.getView()).toBeNull();
    expect(h.session.getNoticeCount()).toBe(1);
  });

  it("tells whether a trim drags and can still write", () => {
    const h = createHarness();
    expect(h.session.isCurrent()).toBe(false);
    beginOut(h);
    expect(h.session.isCurrent()).toBe(true);
    h.session.release({ pts: pts("275000"), snap: null, writesAtOnce: false });
    expect(h.session.getView()?.phase).toBe("committing");
    expect(h.session.isCurrent()).toBe(false);
    beginOut(h);
    h.playback
      .getState()
      .syncPresentationUnavailable(getSourceRevisionKey(gridSource), h.video);
    expect(h.session.isDragging()).toBe(true);
    expect(h.session.isCurrent()).toBe(false);
  });

  it("drops a dragging trim visibly through fail, with no seek", () => {
    const h = createHarness();
    beginOut(h);
    const seeks = h.video.seeks.length;
    h.session.fail();
    expect(h.session.getView()).toBeNull();
    expect(h.session.getNoticeCount()).toBe(1);
    expect(h.video.seeks.length).toBe(seeks);
  });
});

describe("segmentTrimSession: Escape and a cancelled drag", () => {
  it("cancels with Escape: no change, the gesture ends, and the playhead returns", () => {
    const h = createHarness();
    const canceller = vi.fn();
    h.session.setDragCanceller(canceller);
    beginOut(h);
    h.session.scrub({ pts: pts("270000"), snap: null, writesAtOnce: false });
    h.present(3);
    h.session.cancel();
    expect(canceller).toHaveBeenCalledTimes(1);
    expect(h.session.getView()).toBeNull();
    expect(h.session.getNoticeCount()).toBe(0);
    // The playhead goes back to frame 0, where it stood at the start.
    expect(lastSeek(h)).toBeCloseTo(frameMiddle(0), 9);
    expect(h.playback.getState().seekTargetSeconds).toBe(0);
    h.present(0);
    expect(h.segmentA()).toEqual({ inPts: "90000", outPts: "180000" });
    expect(h.timeline.getState().canUndo).toBe(false);
  });

  it("finds no trim for a sample that the gesture sends after the cancel", () => {
    const h = createHarness();
    h.session.setDragCanceller(() => {
      expect(h.session.getDraggingTrim()).toBeNull();
      h.session.abandon({ pts: pts("315000"), snap: null, writesAtOnce: false });
    });
    beginOut(h);
    h.session.scrub({ pts: pts("270000"), snap: null, writesAtOnce: false });
    const targets: (number | null)[] = [];
    const unsubscribe = h.playback.subscribe((state) => {
      targets.push(state.seekTargetSeconds);
    });
    h.session.cancel();
    unsubscribe();
    // Only the seek back to the start ran, and not the seek of the late sample (3.5 s).
    expect(targets).toEqual([0]);
  });

  it("does nothing for Escape when no trim drags", () => {
    const h = createHarness();
    const canceller = vi.fn();
    h.session.setDragCanceller(canceller);
    h.session.cancel();
    beginOut(h);
    h.session.release({ pts: pts("275000"), snap: null, writesAtOnce: false });
    h.session.cancel();
    expect(canceller).not.toHaveBeenCalled();
    expect(h.session.getView()?.phase).toBe("committing");
  });

  it("abandons a cancelled drag with no change, no notice and one exact seek", () => {
    const h = createHarness();
    beginOut(h);
    h.session.scrub({ pts: pts("270000"), snap: null, writesAtOnce: false });
    h.session.abandon({ pts: pts("270000"), snap: null, writesAtOnce: false });
    expect(h.session.getView()).toBeNull();
    expect(h.session.getNoticeCount()).toBe(0);
    // The exact seek settles and clears the display target, which a scrub seek never does.
    h.present(3);
    expect(h.playback.getState().seekTargetSeconds).toBeNull();
    expect(h.segmentA()).toEqual({ inPts: "90000", outPts: "180000" });
  });

  it("notifies its subscribers at the start, the release and the end only", () => {
    const h = createHarness();
    const listener = vi.fn();
    const unsubscribe = h.session.subscribe(listener);
    beginOut(h);
    h.session.scrub({ pts: pts("270000"), snap: null, writesAtOnce: false });
    h.present(3);
    expect(listener).toHaveBeenCalledTimes(1);
    h.session.release({ pts: pts("275000"), snap: null, writesAtOnce: false });
    expect(listener).toHaveBeenCalledTimes(2);
    h.present(3.04);
    expect(listener).toHaveBeenCalledTimes(3);
    unsubscribe();
  });
});

describe("segmentTrimSession: a trim on the grid of a clip (ADR 052)", () => {
  /**
   * The harness source is clip a1 of a sequence with no shared grid: the probe of the lane has no
   * rate. Clip b1 follows it. The frame seeks of the trim go to `seekToClipFrame`, which runs them
   * on the playback store as the sequence playback does for an attached clip.
   */
  function createClipHarness(segmentA?: readonly [string, string]) {
    const h = createHarness({ segmentA });
    const clipSeeks: [string, number][] = [];
    const session = createSegmentTrimSession({
      playback: h.playback,
      // The store has one clip. The session reads the axis of the two clips of `sequence`.
      timeline: {
        getState: () => ({ ...h.timeline.getState(), virtual: sequence.virtual }),
      },
      clock: h.timers.clock,
      seekToClipFrame: (clipId, frameIndex) => {
        clipSeeks.push([clipId, frameIndex]);
        h.playback.getState().seekToFrameIndex(frameIndex);
      },
    });
    const probeOf = (source: PlaybackSource): SegmentTrimProbe => ({
      videoStartPts: source.videoStartPts,
      videoTimeBase: source.videoTimeBase,
      avgFrameRate: source.avgFrameRate,
      rFrameRate: source.rFrameRate,
    });
    const sequence: TrimSequence = {
      virtual: {
        timeBase: tb90k,
        originPts: pts("0"),
        clips: [
          {
            clipId: "a1",
            sourceId: "A",
            index: 0,
            startTicks: 0n,
            durationTicks: 900_000n,
            scale: 1n,
            rangeStart: 0n,
            exactDuration: true,
          },
          {
            clipId: "b1",
            sourceId: "B",
            index: 1,
            startTicks: 900_000n,
            durationTicks: 900_000n,
            scale: 1n,
            rangeStart: 0n,
            exactDuration: true,
          },
        ],
        totalTicks: 1_800_000n,
        exact: true,
      },
      sources: { A: { probe: probeOf(gridSource) }, B: { probe: probeOf(vfrSource) } },
      attachedClipId: "a1",
    };
    const laneProbe: SegmentTrimProbe = {
      videoStartPts: pts("0"),
      videoTimeBase: tb90k,
      avgFrameRate: null,
      rFrameRate: null,
    };
    return { ...h, session, clipSeeks, sequence, laneProbe };
  }

  it("seeks to the release frame of the clip and writes the frame that arrives", () => {
    const h = createClipHarness();
    expect(
      h.session.begin({
        segmentId: "a",
        edge: "out",
        hasActiveSource: true,
        totalDurationSeconds: 20,
        probe: h.laneProbe,
        sequence: h.sequence,
      }),
    ).toBe(true);
    h.session.release({ pts: pts("270000"), snap: null, writesAtOnce: false });
    // Frame 75 of a1, at 3 s.
    expect(h.clipSeeks).toEqual([["a1", 75]]);
    h.present(3);
    expect(h.segmentA()).toEqual({ inPts: "90000", outPts: "270000" });
  });

  it("starts no trim without the sequence, as the probe of the lane has no grid", () => {
    const h = createClipHarness();
    expect(
      h.session.begin({
        segmentId: "a",
        edge: "out",
        hasActiveSource: true,
        totalDurationSeconds: 20,
        probe: h.laneProbe,
      }),
    ).toBe(false);
  });

  it("never seeks onto the junction at the end of the clip during the drag", () => {
    // Segment a ends on the junction of a1 and b1, at 10 s. A seek there would attach b1.
    const h = createClipHarness(["90000", "900000"]);
    expect(
      h.session.begin({
        segmentId: "a",
        edge: "out",
        hasActiveSource: true,
        totalDurationSeconds: 20,
        probe: h.laneProbe,
        sequence: h.sequence,
      }),
    ).toBe(true);
    const junction = { pts: pts("900000"), snap: null, writesAtOnce: true };
    h.session.scrub(junction);
    // The scrub goes to the last tick of a1.
    expect(h.playback.getState().seekTargetSeconds).toBeCloseTo(899_999 / 90_000, 9);
    h.session.release(junction);
    // The release keeps the Out on the junction, with no notice. Its exact seek goes to the last
    // tick of a1 and not to b1, and the last frame of a1 then clears the display target.
    expect(h.clipSeeks).toEqual([]);
    expect(h.segmentA()).toEqual({ inPts: "90000", outPts: "900000" });
    expect(h.session.getNoticeCount()).toBe(0);
    expect(h.session.getView()).toBeNull();
    expect(lastSeek(h)).toBeCloseTo(aimed(899_999 / 90_000), 9);
    h.present(9.96);
    expect(h.playback.getState().seekTargetSeconds).toBeNull();
  });

  it("returns a cancelled drag at the junction to the last tick of the clip", () => {
    const h = createClipHarness(["90000", "900000"]);
    h.session.begin({
      segmentId: "a",
      edge: "out",
      hasActiveSource: true,
      totalDurationSeconds: 20,
      probe: h.laneProbe,
      sequence: h.sequence,
    });
    h.session.abandon({ pts: pts("900000"), snap: null, writesAtOnce: true });
    expect(lastSeek(h)).toBeCloseTo(aimed(899_999 / 90_000), 9);
  });

  it("starts no trim on the grid of a clip without a seek to the frames of a clip", () => {
    const h = createClipHarness();
    // The session of the harness has no `seekToClipFrame`.
    const input = {
      segmentId: "a",
      edge: "out" as const,
      hasActiveSource: true,
      totalDurationSeconds: 20,
      probe: h.laneProbe,
      sequence: h.sequence,
    };
    expect(createHarness().session.canBegin(input)).toBe(false);
    expect(h.session.canBegin(input)).toBe(true);
  });
});

describe("segmentTrimSession: a trim across a cold switch (ADR 030 note of 2026-10-28)", () => {
  /**
   * A source of 10 s, or of `ticks`. By default, it has 25 fps and its PTS counts frames, so two such clips
   * share one frame grid. `start` is its first PTS.
   */
  function sequenceSource(
    path: string,
    ticksPerSecond = 25,
    rate: Rational = fps25,
    ticks = 10 * ticksPerSecond,
    start = 0,
  ) {
    const probe = {
      videoTimeBase: { n: 1, d: ticksPerSecond },
      videoStartPts: pts(String(start)),
      videoEndPts: pts(String(start + ticks)),
      videoDurationTicks: String(ticks) as TickCount,
      approximateDurationSeconds: ticks / ticksPerSecond,
      avgFrameRate: rate,
      rFrameRate: rate,
      reportedFrameCount: null,
    };
    const media = {
      path,
      fileName: path.slice(1),
      size: 1024,
      mtime: 1_724_976_000,
      probe: {
        ...probe,
        width: 1920,
        height: 1080,
        sampleAspectRatio: null,
        rotation: 0,
        audio: null,
      },
    } as unknown as ImportMediaResult;
    const playback: PlaybackSource = {
      path,
      size: 1024,
      mtime: 1_724_976_000,
      ...probe,
    };
    const facts: SequenceSource = { id: path, ...probe };
    return { media, playback, facts };
  }

  /** The source with no length of its own, so its clip takes the length that the browser gives. */
  function withNoLength({
    media,
    playback,
    facts,
  }: ReturnType<typeof sequenceSource>): ReturnType<typeof sequenceSource> {
    const none = {
      videoEndPts: null,
      videoDurationTicks: null,
      approximateDurationSeconds: null,
    };
    return {
      media: { ...media, probe: { ...media.probe, ...none } },
      playback: { ...playback, ...none },
      facts: { ...facts, ...none },
    };
  }

  /**
   * Clips a1 and b1 on the real sequence playback, with a1 attached and calibrated, and a segment
   * from frame 200 to frame 240 of a1. By default, b1 starts at frame 250 of the axis. `browserSeconds`
   * has the lengths that the browser gave. No clip uses the source C.
   */
  function createSequenceHarness(
    A = sequenceSource("/a.mp4"),
    B = sequenceSource("/b.mp4"),
    browserSeconds: Readonly<Record<string, number>> = {},
    C = sequenceSource("/c.mp4", 1000),
  ) {
    const a1: Clip = { id: "a1", sourceId: "/a.mp4" };
    const b1: Clip = { id: "b1", sourceId: "/b.mp4" };
    const playback = createPlaybackStore();
    const timeline = createTimelineStore();
    for (const [sourceId, seconds] of Object.entries(browserSeconds)) {
      timeline.getState().setBrowserDuration(sourceId, seconds);
    }
    timeline.getState().insertClips(0, [a1, b1], [A.facts, B.facts]);
    timeline.getState().setAttachedClip("a1");
    const media = { "/a.mp4": A.media, "/b.mp4": B.media, "/c.mp4": C.media };
    const sequence = createSequencePlayback({ playback, timeline, media: () => media });
    const { virtual } = timeline.getState();
    const laneProbe = virtualMediaOf(timeline.getState(), media)?.probe;
    if (virtual === null || laneProbe === undefined) {
      throw new Error("the timeline has no axis");
    }
    /** The PTS at `index / 25` s on the axis. By default, a1 has the frames 0 to 249, and b1 starts at 250. */
    const at = (index: number) =>
      pts(String(Number(virtual.originPts) + (index * virtual.timeBase.d) / 25));
    const load = (which: typeof A) => {
      const video = createFakeVideo();
      const key = getSourceRevisionKey(which.media);
      playback.getState().attach(which.playback, video);
      playback.getState().syncReady(key, video);
      return { video, key };
    };
    /**
     * Attaches a new element before its metadata, as the preview does for each source: it is not
     * ready until `ready` runs, which reports its `loadedmetadata`.
     */
    const loadUnready = (which: typeof A) => {
      const video = createFakeVideo();
      (video as { readyState: number }).readyState = 0;
      const key = getSourceRevisionKey(which.media);
      playback.getState().attach(which.playback, video);
      const ready = () => {
        (video as { readyState: number }).readyState = 4;
        playback.getState().syncReady(key, video);
      };
      return { video, key, ready };
    };
    const a = load(A);
    playback.getState().syncPresentedFrame(a.key, 0, 1, a.video);
    timeline.getState().markIn(at(200));
    timeline.getState().markOut(at(240));
    const timers = createManualClock();
    const session = createSegmentTrimSession({
      playback: sequence.store,
      timeline,
      clock: timers.clock,
      seekToClipFrame: sequence.seekToClipFrame,
      dropNavigation: sequence.dropNavigation,
    });
    const segment = () => {
      const [first] = timeline.getState().segments;
      if (first === undefined) {
        throw new Error("no segment");
      }
      return first;
    };
    return {
      a,
      A,
      B,
      C,
      playback,
      timeline,
      trimSequence: { virtual, sources: media, attachedClipId: "a1" },
      at,
      sequence,
      session,
      laneProbe,
      load,
      loadUnready,
      segment,
    };
  }

  it("keeps the trim while the next clip loads, and commits a frame of that clip", () => {
    const h = createSequenceHarness();
    expect(
      h.session.begin({
        segmentId: h.segment().id,
        edge: "out",
        hasActiveSource: true,
        totalDurationSeconds: 20,
        probe: h.laneProbe,
      }),
    ).toBe(true);
    const trim = h.session.getDraggingTrim();
    if (trim === null) {
      throw new Error("no trim");
    }
    // The drag crosses the junction to frame 10 of b1, and the preview starts to load b1.
    h.session.scrub({ pts: pts("260"), snap: null, writesAtOnce: false });
    expect(h.timeline.getState().attachedClipId).toBe("b1");
    const b = h.load(h.B);
    // The attach resets the calibration. The cold switch keeps the trim current.
    expect(h.sequence.store.getState().calibrationStatus).toBe("calibrating");
    expect(h.sequence.store.getState().switching).toBe(true);
    expect(isTrimCurrent(trim, h.sequence.store.getState())).toBe(true);
    // The release on frame 20 of b1 comes before b1 is calibrated, and waits for that frame.
    h.session.release({ pts: pts("270"), snap: null, writesAtOnce: false });
    expect(h.session.getView()?.phase).toBe("committing");
    // b1 calibrates, its seek to frame 20 runs, and frame 20 arrives.
    h.playback.getState().syncPresentedFrame(b.key, 0, 1, b.video);
    b.video.seeking = false;
    h.playback.getState().syncSeeked(b.key, b.video);
    h.playback.getState().syncPresentedFrame(b.key, 20 / 25, 2, b.video);
    expect(h.segment().outPts).toBe("270");
    expect(h.session.getNoticeCount()).toBe(0);
    expect(h.session.getView()).toBeNull();
  });

  /**
   * Moves the Out of the segment to the end of a1, and then starts a trim of that Out on the last frame of
   * a1. With `isOnly`, the user removes b1 between these two steps. Returns the target of a sample that comes
   * back to that frame, on a lane of 60 px for each second.
   */
  function beginAtEndOfA(
    h: ReturnType<typeof createSequenceHarness>,
    isOnly = false,
  ): TrimTarget | null {
    h.timeline.getState().trimSegmentEdge(h.segment().id, "out", pts("250"));
    if (isOnly) {
      h.timeline.getState().removeClip(1);
    }
    h.playback.getState().syncPresentedFrame(h.a.key, 249 / 25, 2, h.a.video);
    const { segments, virtual } = h.timeline.getState();
    const totalDurationSeconds = isOnly ? 10 : 20;
    h.session.begin({
      segmentId: h.segment().id,
      edge: "out",
      hasActiveSource: true,
      totalDurationSeconds,
      probe: isOnly ? h.A.media.probe : h.laneProbe,
      sequence:
        isOnly || virtual === null
          ? null
          : { virtual, sources: {}, attachedClipId: "a1" },
    });
    const trim = h.session.getDraggingTrim();
    if (trim === null) {
      throw new Error("no trim");
    }
    const snaps = collectTrimSnapBoundaries({ trim, segments, totalDurationSeconds });
    const snap = snaps.boundaries.find((boundary) => boundary.pts === "249") ?? null;
    const request = { kind: "pts", pts: pts("249") } as const;
    return keepOutAtEnd({
      trim,
      target: resolveTrimTarget(trim, request, snap, snaps),
      snap,
      snaps,
      laneWidthPx: totalDurationSeconds * 60,
      totalDurationSeconds,
    });
  }

  it.each([
    ["a place in the same clip", "230", false, "240"],
    ["a place in the next clip", "260", false, "240"],
    ["a place in the only clip", "230", true, "250"],
  ])(
    "leaves an Out at the end of its clip when the drag comes back from %s",
    (_, away, isOnly, undoneOut) => {
      const h = createSequenceHarness();
      const back = beginAtEndOfA(h, isOnly);
      const before = h.timeline.getState().sequenceSegments;
      expect(before[0]).toMatchObject({ outClipId: "a1", outPts: "250" });
      h.session.scrub({ pts: pts(away), snap: null, writesAtOnce: false });
      h.session.scrub(back);
      h.session.release(back);
      expect(h.timeline.getState().attachedClipId).toBe("a1");
      expect(h.timeline.getState().sequenceSegments).toBe(before);
      expect(h.session.getView()).toBeNull();
      expect(h.session.getNoticeCount()).toBe(0);
      // The trim made no undo step, so Undo takes back the edit in front of it.
      h.timeline.getState().undo();
      expect(h.timeline.getState().clips).toHaveLength(2);
      expect(h.timeline.getState().sequenceSegments[0]?.outPts).toBe(undoneOut);
    },
  );

  it("draws the preview to the end of the clip while the drag keeps the Out there", () => {
    const h = createSequenceHarness();
    const back = beginAtEndOfA(h);
    expect(h.session.getView()?.targetPts).toBeNull();
    h.session.scrub(back);
    expect(h.session.getView()?.targetPts).toBe("250");
    h.session.scrub({ pts: pts("230"), snap: null, writesAtOnce: false });
    expect(h.session.getView()?.targetPts).toBeNull();
  });

  it.each([
    ["the preview shows, with the next clip on screen", true, "260"],
    ["is under the pointer, while the next clip loads", false, "325"],
  ])("releases on the frame that %s, after the lane moved", (_, isLoaded, written) => {
    const h = createSequenceHarness();
    h.session.begin({
      segmentId: h.segment().id,
      edge: "out",
      hasActiveSource: true,
      totalDurationSeconds: 20,
      probe: h.laneProbe,
    });
    const drag = dragOn(h.session, h.sequence.store, h.timeline, 20);
    // The pointer is at 10.4 s, on frame 10 of b1. After Zoom to Fit, it is at 13 s, on frame 75.
    drag.scrub(GUTTER + 650, { left: GUTTER, width: 1250 });
    const release = () => drag.release(GUTTER + 650, { left: GUTTER, width: 1000 });
    if (!isLoaded) {
      release();
    }
    const b = h.load(h.B);
    h.playback.getState().syncPresentedFrame(b.key, 0, 1, b.video);
    b.video.seeking = false;
    h.playback.getState().syncSeeked(b.key, b.video);
    h.playback.getState().syncPresentedFrame(b.key, isLoaded ? 0.4 : 3, 2, b.video);
    if (isLoaded) {
      release();
    }
    expect(h.segment().outPts).toBe(written);
    expect(h.session.getNoticeCount()).toBe(0);
  });

  describe("with clips of two time bases", () => {
    /**
     * A drag of an Out that starts at `h.at(outIndex)`. Clip a1 has ticks of 1 ms, and the axis has ticks of
     * 1/90000 s.
     */
    function dragOut(rateOfB: Rational, outIndex: number) {
      const h = createSequenceHarness(
        sequenceSource("/a.mp4", 1000),
        sequenceSource("/b.mp4", 90_000, rateOfB),
      );
      h.timeline.getState().trimSegmentEdge(h.segment().id, "out", h.at(outIndex));
      expect(
        h.session.begin({
          segmentId: h.segment().id,
          edge: "out",
          hasActiveSource: true,
          totalDurationSeconds: 20,
          probe: h.laneProbe,
          sequence: h.trimSequence,
        }),
      ).toBe(true);
      return {
        ...h,
        ...dragOn(h.session, h.sequence.store, h.timeline, 20),
        shown: () => h.sequence.store.getState().seekTargetSeconds,
      };
    }

    it.each<[string, Rational]>([
      ["one frame rate", fps25],
      ["two frame rates", { n: 30, d: 1 }],
    ])(
      "writes the frame that the preview shows after the lane moved, with %s",
      (_, rateOfB) => {
        const h = dragOut(rateOfB, 240);
        // The pointer is at 9.2167 s, between two ticks of a1. The playhead goes to the first of them.
        h.scrub(GUTTER + 553, { left: GUTTER, width: 1200 });
        expect(h.shown()).toBe(9.216);
        // After Zoom to Fit, the pointer is at 11.06 s, in b1.
        h.release(GUTTER + 553, { left: GUTTER, width: 1000 });
        h.playback.getState().syncPresentedFrame(h.a.key, 9.2, 2, h.a.video);
        expect(h.segment().outPts).toBe(h.at(230));
        expect(h.session.getNoticeCount()).toBe(0);
      },
    );

    it("writes the frame of the next clip that the preview shows after the lane moved", () => {
      const h = dragOut(fps25, 240);
      // The pointer is at 10.4167 s, on a tick of b1. The ticks of a1 would not name this place.
      h.scrub(GUTTER + 625, { left: GUTTER, width: 1200 });
      const b = h.load(h.B);
      h.playback.getState().syncPresentedFrame(b.key, 0, 1, b.video);
      b.video.seeking = false;
      h.playback.getState().syncSeeked(b.key, b.video);
      expect(h.shown()).toBeCloseTo(937_500 / 90_000, 9);
      // After Zoom to Fit, the pointer is at 12.5 s.
      h.release(GUTTER + 625, { left: GUTTER, width: 1000 });
      h.playback.getState().syncPresentedFrame(b.key, 0.4, 2, b.video);
      expect(h.segment().outPts).toBe(h.at(260));
    });

    it("keeps the end of the clip that the preview shows after the lane moved", () => {
      const h = dragOut({ n: 30, d: 1 }, 250);
      // The view starts at 1.5 s. The pointer is at 10.3 s, and the trim stops at the end of a1. The playhead
      // goes to its last tick.
      h.scrub(GUTTER + 528, { left: GUTTER - 90, width: 1200 });
      expect(h.shown()).toBe(9.999);
      // After a pan to 0 s, the pointer is at 8.8 s. A release there would wait for its frame.
      h.release(GUTTER + 528, { left: GUTTER, width: 1200 });
      expect(h.session.getView()).toBeNull();
      expect(h.session.getNoticeCount()).toBe(0);
      expect(h.segment().outPts).toBe(h.at(250));
    });
  });

  describe("a drag to the junction of the two clips", () => {
    /** A lane of 50 px for each second. The junction is at 500 px, and a frame at 25 fps has 2 px. */
    const LANE = { left: GUTTER, width: 1000 };

    /** A clip attaches and calibrates, its seek ends, and only its first frame came. */
    function showStartOf(
      h: ReturnType<typeof createSequenceHarness>,
      which: Parameters<ReturnType<typeof createSequenceHarness>["load"]>[0],
    ) {
      const next = h.load(which);
      h.playback.getState().syncPresentedFrame(next.key, 0, 1, next.video);
      next.video.seeking = false;
      h.playback.getState().syncSeeked(next.key, next.video);
      return next;
    }

    /** Gives the segment the In and the Out at two frames of b1, with b1 on screen. */
    function moveIntoB(h: ReturnType<typeof createSequenceHarness>) {
      h.sequence.store.getState().seekToPts(h.at(290));
      showStartOf(h, h.B);
      h.timeline.getState().trimSegmentEdge(h.segment().id, "out", h.at(300));
      h.timeline.getState().trimSegmentEdge(h.segment().id, "in", h.at(290));
    }

    function begin(
      h: ReturnType<typeof createSequenceHarness>,
      edge: "in" | "out",
      totalDurationSeconds = 20,
    ) {
      const state = h.timeline.getState();
      const { sources } = h.trimSequence;
      const isStarted = h.session.begin({
        segmentId: h.segment().id,
        edge,
        hasActiveSource: true,
        totalDurationSeconds,
        probe: virtualMediaOf(state, sources)!.probe,
        sequence: {
          sources,
          virtual: state.virtual!,
          attachedClipId: state.attachedClipId,
        },
      });
      expect(isStarted).toBe(true);
      return dragOn(h.session, h.sequence.store, h.timeline, totalDurationSeconds);
    }

    const bounds = (h: ReturnType<typeof createSequenceHarness>) => {
      const [segment] = h.timeline.getState().sequenceSegments;
      return {
        in: [segment?.inClipId, segment?.inPts],
        out: [segment?.outClipId, segment?.outPts],
      };
    };

    it.each([-6, -3, 0, 6])(
      "moves an Out %i px from it to the end of the first clip, before the next clip loads",
      (offsetPx) => {
        const h = createSequenceHarness();
        const drag = begin(h, "out");
        drag.scrub(GUTTER + 500 + offsetPx, LANE);
        drag.release(GUTTER + 500 + offsetPx, LANE);
        expect(bounds(h).out).toEqual(["a1", "250"]);
        expect(h.session.getView()).toBeNull();
        // The playhead goes to the first frame of the next clip.
        expect(h.sequence.store.getState().switching).toBe(true);
        showStartOf(h, h.B);
        const { presentedFrame, switching, error } = h.sequence.store.getState();
        expect([presentedFrame?.inferredSourcePts, switching, error]).toEqual([
          "250",
          false,
          null,
        ]);
        expect(h.session.getNoticeCount()).toBe(0);
        // The trim is one undo step.
        h.timeline.getState().undo();
        expect(bounds(h).out).toEqual(["a1", "240"]);
      },
    );

    it("still moves an Out to it after the next clip loaded and got another length", () => {
      const B = withNoLength(sequenceSource("/b.mp4", 1000));
      const h = createSequenceHarness(undefined, B, { "/b.mp4": 10 });
      const drag = begin(h, "out");
      drag.scrub(GUTTER + 497, LANE);
      showStartOf(h, h.B);
      h.timeline.getState().setBrowserDuration("/b.mp4", 10.02);
      expect(h.timeline.getState().virtual?.totalTicks).toBe(20_020n);
      drag.release(GUTTER + 497, LANE, 20.02);
      expect(bounds(h).out).toEqual(["a1", "250"]);
      expect(h.session.getView()).toBeNull();
      expect(h.session.getNoticeCount()).toBe(0);
    });

    it("writes the junction that the preview shows after a zoom moved the lane", () => {
      const h = createSequenceHarness();
      const drag = begin(h, "out");
      const pointerX = GUTTER + 496;
      drag.scrub(pointerX, LANE);
      const b = showStartOf(h, h.B);
      // The zoom keeps the time at the pointer. The junction is 8 px from it now.
      drag.release(pointerX, { left: pointerX - 2 * 496, width: 2000 });
      expect(bounds(h).out).toEqual(["a1", "250"]);
      expect(b.video.seeking).toBe(false);
      expect(h.session.getView()).toBeNull();
      expect(h.session.getNoticeCount()).toBe(0);
    });

    it("still moves an Out to it after an import at the end of the sequence", () => {
      const h = createSequenceHarness();
      const drag = begin(h, "out");
      drag.scrub(GUTTER + 480, LANE);
      h.timeline.getState().insertClips(2, [{ id: "a2", sourceId: "/a.mp4" }], []);
      expect(h.session.isCurrent()).toBe(true);
      // The lane has 30 s now, and the junction is at 333.3 px.
      drag.release(GUTTER + 339, LANE, 30);
      expect(bounds(h).out).toEqual(["a1", "250"]);
      expect(h.session.getNoticeCount()).toBe(0);
    });

    describe("when a clip gets another place during the drag", () => {
      /**
       * An Out drag of the segment in a1, from 9.6 s. The clips are a1, b1 and a2, with 10 s, 5 s and 10 s. The
       * PTS of a1 and a2 starts at 5 s. The lane has 50 px for each second.
       */
      function dragOut() {
        const h = createSequenceHarness(
          sequenceSource("/a.mp4", 25, fps25, 250, 125),
          sequenceSource("/b.mp4", 25, fps25, 125),
        );
        h.timeline.getState().insertClips(2, [{ id: "a2", sourceId: "/a.mp4" }], []);
        const { key, video } = h.a;
        return {
          ...h,
          ...begin(h, "out", 25),
          before: bounds(h),
          /** The seek of a drag in a2 ends, and the frame `index` of a2 comes. */
          showInA2: (index: number) => {
            expect(h.timeline.getState().attachedClipId).toBe("a2");
            video.seeking = false;
            h.playback.getState().syncSeeked(key, video);
            h.playback.getState().syncPresentedFrame(key, index / 25, 2, video);
          },
        };
      }
      const LANE = { left: GUTTER, width: 1250 };

      type Edit = (state: TimelineStoreState, h: ReturnType<typeof dragOut>) => void;
      const edits: readonly (readonly [string, Edit])[] = [
        [
          "another clip moved to the front",
          (state, h) => {
            state.moveClip(1, 0);
            // The segment has the same PTS values, but each of them names a time that is 5 s later.
            expect(h.timeline.getState().segments).toBe(state.segments);
          },
        ],
        ["a later clip moved", (state) => state.moveClip(2, 1)],
        [
          "an import put a clip in front of a later one",
          (state) => state.insertClips(1, [{ id: "b2", sourceId: "/b.mp4" }], []),
        ],
        ["the last clip left", (state) => state.removeClip(2)],
        [
          "a clip gave the axis another time base",
          (state, h) =>
            state.insertClips(3, [{ id: "c1", sourceId: "/c.mp4" }], [h.C.facts]),
        ],
      ];
      const targets = [
        ["a junction", 746, 0],
        ["a frame behind it", 800, 25],
      ] as const;

      it.each(
        edits.flatMap(([change, edit]) =>
          targets.map(([target, laneX, index]) => ({
            change,
            edit,
            target,
            laneX,
            index,
          })),
        ),
      )("writes nothing on $target after $change", ({ edit, laneX, index }) => {
        const h = dragOut();
        const pointerX = GUTTER + laneX;
        h.scrub(pointerX, LANE);
        h.showInA2(index);
        expect(h.session.isCurrent()).toBe(true);
        edit(h.timeline.getState(), h);
        expect(h.session.isCurrent()).toBe(false);
        const seeks = h.a.video.seeks.length;
        // A zoom that keeps the time at the pointer.
        h.release(pointerX, { left: pointerX - 2 * laneX, width: 2500 });
        expect(bounds(h)).toEqual(h.before);
        expect(h.a.video.seeks.length).toBe(seeks);
        expect(h.session.getView()).toBeNull();
        expect(h.session.getNoticeCount()).toBe(1);
      });

      /** A release on frame 10 of a2, at 15.4 s, behind a scrub to its frame 135. No frame came for them yet. */
      function releaseInA2() {
        const h = dragOut();
        const lane = { left: GUTTER - 120, width: 1250 };
        h.scrub(GUTTER + 900.5, lane);
        expect(h.a.video.currentTime).toBeCloseTo(aimed(135 / 25), 9);
        h.scrub(GUTTER + 650.5, lane);
        h.release(GUTTER + 650.5, lane);
        expect(h.session.getView()?.phase).toBe("committing");
        return h;
      }

      it("writes no late frame of the drag when a clip moves while the release waits", () => {
        const h = releaseInA2();
        h.timeline.getState().moveClip(1, 0);
        // Frame 135 now has the PTS that the release waits for.
        h.playback.getState().syncPresentedFrame(h.a.key, 135 / 25, 2, h.a.video);
        const { presentedFrame } = h.sequence.store.getState();
        expect(presentedFrame?.inferredSourcePts).toBe(h.at(385));
        expect(bounds(h)).toEqual(h.before);
        expect(h.session.getView()).toBeNull();
        expect(h.session.getNoticeCount()).toBe(1);
      });

      it("ends the wait at once when a move changes the target of the pending seek, with no cold switch", () => {
        const h = releaseInA2();
        h.timeline.getState().moveClip(2, 1);
        expect(bounds(h)).toEqual(h.before);
        expect(h.session.getView()).toBeNull();
        expect(h.session.getNoticeCount()).toBe(1);
      });

      it("writes the released frame when an undo brought the clip back before the frame came", () => {
        const h = releaseInA2();
        h.timeline.getState().moveClip(1, 0);
        h.timeline.getState().undo();
        // The seek of the scrub ends, and the seek of the release goes to the middle of frame 10.
        h.a.video.seeking = false;
        h.playback.getState().syncSeeked(h.a.key, h.a.video);
        expect(h.a.video.currentTime).toBeCloseTo(10.5 / 25, 5);
        h.playback.getState().syncPresentedFrame(h.a.key, 10 / 25, 2, h.a.video);
        // Frame 10 of a2, whose PTS starts at 125.
        expect(bounds(h).out).toEqual(["a2", String(125 + 10)]);
        expect(h.session.getView()).toBeNull();
        expect(h.session.getNoticeCount()).toBe(0);
      });

      it.each(["cancel", "abandon"] as const)(
        "sends no seek for %s after that",
        (end) => {
          const h = dragOut();
          h.scrub(GUTTER + 800, LANE);
          h.showInA2(25);
          h.timeline.getState().moveClip(1, 0);
          const seeks = h.a.video.seeks.length;
          if (end === "cancel") {
            h.session.cancel();
          } else {
            h.cancel(GUTTER + 800, LANE);
          }
          expect(h.a.video.seeks.length).toBe(seeks);
          expect(h.timeline.getState().attachedClipId).toBe("a2");
          expect(h.session.getView()).toBeNull();
          expect(h.session.getNoticeCount()).toBe(0);
        },
      );

      it("writes nothing after the browser gave a shorter length of the clip in front", () => {
        const h = createSequenceHarness(
          withNoLength(sequenceSource("/a.mp4", 1000)),
          sequenceSource("/b.mp4", 1000),
          { "/a.mp4": 10 },
        );
        begin(h, "out");
        h.timeline.getState().setBrowserDuration("/a.mp4", 9.92);
        expect(h.session.isCurrent()).toBe(false);
        h.session.release({ pts: h.at(247), snap: null, writesAtOnce: false });
        expect(h.segment().outPts).toBe(h.at(240));
        expect(h.session.getNoticeCount()).toBe(1);
      });
    });

    it("takes the frame under the pointer 7 px from it", () => {
      const h = createSequenceHarness();
      const drag = begin(h, "out");
      drag.scrub(GUTTER + 493, LANE);
      drag.release(GUTTER + 493, LANE);
      expect(h.session.getView()?.phase).toBe("committing");
      h.playback.getState().syncPresentedFrame(h.a.key, 247 / 25, 2, h.a.video);
      expect(bounds(h).out).toEqual(["a1", "247"]);
    });

    it.each([-6, 0, 3, 6])(
      "moves an In %i px from it to the start of the next clip",
      (offsetPx) => {
        const h = createSequenceHarness();
        moveIntoB(h);
        const drag = begin(h, "in");
        drag.scrub(GUTTER + 500 + offsetPx, LANE);
        drag.release(GUTTER + 500 + offsetPx, LANE);
        expect(bounds(h)).toEqual({ in: ["b1", "0"], out: ["b1", "50"] });
        // The seek of the snap goes to b1, also when the pointer is over a1.
        expect(h.timeline.getState().attachedClipId).toBe("b1");
        expect(h.sequence.store.getState().switching).toBe(false);
      },
    );

    describe("with two frame rates, where an edge stays in its clip", () => {
      const create = () =>
        createSequenceHarness(
          sequenceSource("/a.mp4", 1000),
          sequenceSource("/b.mp4", 90_000, { n: 30, d: 1 }),
        );

      it.each([-6, 3, 6])(
        "moves an In %i px from it to the start of its clip",
        (offsetPx) => {
          const h = create();
          moveIntoB(h);
          const drag = begin(h, "in");
          drag.scrub(GUTTER + 500 + offsetPx, LANE);
          drag.release(GUTTER + 500 + offsetPx, LANE);
          expect(bounds(h).in).toEqual(["b1", "0"]);
          expect(h.session.getView()).toBeNull();
        },
      );

      it.each([-6, 3, 6])(
        "moves an Out of the next clip %i px from it to the end of the first clip",
        (offsetPx) => {
          const h = create();
          h.sequence.store.getState().seekToPts(h.at(290));
          showStartOf(h, h.B);
          h.timeline.getState().trimSegmentEdge(h.segment().id, "out", h.at(300));
          const drag = begin(h, "out");
          drag.scrub(GUTTER + 500 + offsetPx, LANE);
          drag.release(GUTTER + 500 + offsetPx, LANE);
          expect(bounds(h)).toEqual({ in: ["a1", "8000"], out: ["a1", "10000"] });
        },
      );

      it.each([-6, 0, 6])(
        "keeps an Out of the first clip on a frame of that clip %i px from it",
        (offsetPx) => {
          const h = create();
          const drag = begin(h, "out");
          drag.scrub(GUTTER + 500 + offsetPx, LANE);
          drag.release(GUTTER + 500 + offsetPx, LANE);
          // The junction is no target of this trim (ADR 030).
          expect(h.timeline.getState().attachedClipId).toBe("a1");
          const frameIndex = offsetPx < 0 ? 247 : 249;
          h.playback
            .getState()
            .syncPresentedFrame(h.a.key, frameIndex / 25, 2, h.a.video);
          expect(bounds(h).out).toEqual(["a1", String(frameIndex * 40)]);
        },
      );
    });
  });

  it.each([
    ["out", 5, "5000", "5500", { outClipId: "clip 5", outPts: "991" }],
    ["in", 7, "6954", "7954", { inClipId: "clip 6", inPts: "0" }],
  ] as const)(
    "writes the %s on a junction when the clip behind that junction has one frame",
    (edge, attached, inPts, outPts, written) => {
      // Clips at 120 fps with ticks of 1 ms: six with 119 frames, one with one frame, and one of 10 s. The
      // junction at 5946 ms rounds to nominal frame 714. The middle of that frame, 5954.2 ms, is in the
      // last clip.
      const lengths = [991, 991, 991, 991, 991, 991, 8, 10_000];
      const sources = lengths.map((ticks, index) =>
        sequenceSource(`/${index}.webm`, 1000, { n: 120, d: 1 }, ticks),
      );
      const clips = sources.map(({ facts }, index) => ({
        id: `clip ${index}`,
        sourceId: facts.id,
      }));
      const media = Object.fromEntries(sources.map((one) => [one.facts.id, one.media]));
      const playback = createPlaybackStore();
      const timeline = createTimelineStore();
      timeline.getState().insertClips(
        0,
        clips,
        sources.map(({ facts }) => facts),
      );
      timeline.getState().setAttachedClip(`clip ${attached}`);
      const sequence = createSequencePlayback({
        playback,
        timeline,
        media: () => media,
      });
      const video = createFakeVideo();
      const key = getSourceRevisionKey(sources[attached].media);
      playback.getState().attach(sources[attached].playback, video);
      playback.getState().syncReady(key, video);
      playback.getState().syncPresentedFrame(key, 0, 1, video);
      timeline.getState().markIn(pts(inPts));
      timeline.getState().markOut(pts(outPts));
      const { virtual, segments } = timeline.getState();
      const session = createSegmentTrimSession({
        playback: sequence.store,
        timeline,
        seekToClipFrame: sequence.seekToClipFrame,
        dropNavigation: sequence.dropNavigation,
      });
      const isStarted = session.begin({
        segmentId: segments[0].id,
        edge,
        hasActiveSource: true,
        totalDurationSeconds: 15.954,
        probe: virtualMediaOf(timeline.getState(), media)!.probe,
        sequence: {
          virtual: virtual!,
          sources: media,
          attachedClipId: `clip ${attached}`,
        },
      });
      expect(isStarted).toBe(true);
      // 100 px for each second, so the junction is at 594.6 px and the next one at 595.4 px.
      const lane = { left: GUTTER, width: 1595.4 };
      const drag = dragOn(session, sequence.store, timeline, 15.954);
      drag.scrub(GUTTER + 594, lane);
      drag.release(GUTTER + 594, lane);
      expect(timeline.getState().sequenceSegments).toMatchObject([written]);
      expect(timeline.getState().attachedClipId).toBe("clip 6");
      expect(session.getNoticeCount()).toBe(0);
    },
  );

  it("keeps the drag and the release while the new element has no metadata yet", () => {
    const h = createSequenceHarness();
    h.session.begin({
      segmentId: h.segment().id,
      edge: "out",
      hasActiveSource: true,
      totalDurationSeconds: 20,
      probe: h.laneProbe,
    });
    const trim = h.session.getDraggingTrim();
    if (trim === null) {
      throw new Error("no trim");
    }
    h.session.scrub({ pts: pts("260"), snap: null, writesAtOnce: false });
    // The preview attaches the element of b1 before its metadata.
    const b = h.loadUnready(h.B);
    expect(h.playback.getState().isReady).toBe(false);
    // A drag sample and the release in that gap wait for the element. They do not fail.
    h.session.scrub({ pts: pts("265"), snap: null, writesAtOnce: false });
    expect(h.playback.getState().error).toBeNull();
    expect(h.sequence.store.getState().switching).toBe(true);
    expect(isTrimCurrent(trim, h.sequence.store.getState())).toBe(true);
    h.session.release({ pts: pts("270"), snap: null, writesAtOnce: false });
    expect(h.session.getView()?.phase).toBe("committing");
    // The metadata arrives, b1 calibrates, the seek of the release runs, and frame 20 arrives.
    b.ready();
    h.playback.getState().syncPresentedFrame(b.key, 0, 1, b.video);
    b.video.seeking = false;
    h.playback.getState().syncSeeked(b.key, b.video);
    h.playback.getState().syncPresentedFrame(b.key, 20 / 25, 2, b.video);
    expect(h.playback.getState().error).toBeNull();
    expect(h.segment().outPts).toBe("270");
    expect(h.session.getNoticeCount()).toBe(0);
  });

  it("keeps the wait through a seek in the gap before the metadata", () => {
    const h = createSequenceHarness();
    h.session.begin({
      segmentId: h.segment().id,
      edge: "out",
      hasActiveSource: true,
      totalDurationSeconds: 20,
      probe: h.laneProbe,
    });
    h.session.scrub({ pts: pts("260"), snap: null, writesAtOnce: false });
    const b = h.loadUnready(h.B);
    h.session.release({ pts: pts("270"), snap: null, writesAtOnce: false });
    // A seek of the user in the gap replaces the seek of the release. No listener sees the
    // switch end between the drop of one navigation and the next one.
    const switching: boolean[] = [];
    const stop = h.sequence.store.subscribe((state) => {
      switching.push(state.switching);
    });
    h.sequence.store.getState().seekToPts(pts("270"));
    stop();
    expect(switching).not.toContain(false);
    expect(h.session.getView()?.phase).toBe("committing");
    // That seek shows frame 20 of b1, which commits the trim.
    b.ready();
    h.playback.getState().syncPresentedFrame(b.key, 0, 1, b.video);
    b.video.seeking = false;
    h.playback.getState().syncSeeked(b.key, b.video);
    h.playback.getState().syncPresentedFrame(b.key, 20 / 25, 2, b.video);
    expect(h.segment().outPts).toBe("270");
    expect(h.session.getNoticeCount()).toBe(0);
  });

  it("keeps the wait through a seek before the next clip attaches", () => {
    const h = createSequenceHarness();
    h.session.begin({
      segmentId: h.segment().id,
      edge: "out",
      hasActiveSource: true,
      totalDurationSeconds: 20,
      probe: h.laneProbe,
    });
    // The drag scrubs in a1 first, so a1 has a display target, and then crosses into b1.
    h.session.scrub({ pts: pts("245"), snap: null, writesAtOnce: false });
    h.session.scrub({ pts: pts("260"), snap: null, writesAtOnce: false });
    h.session.release({ pts: pts("270"), snap: null, writesAtOnce: false });
    // A seek of the user to frame 20 of b1, while a1 is still attached. No listener sees the
    // switch end between the drop of one navigation and the next one.
    const switching: boolean[] = [];
    const stop = h.sequence.store.subscribe((state) => {
      switching.push(state.switching);
    });
    h.sequence.store.getState().seekToPts(pts("270"));
    stop();
    expect(switching).not.toContain(false);
    const b = h.loadUnready(h.B);
    b.ready();
    h.playback.getState().syncPresentedFrame(b.key, 0, 1, b.video);
    b.video.seeking = false;
    h.playback.getState().syncSeeked(b.key, b.video);
    h.playback.getState().syncPresentedFrame(b.key, 20 / 25, 2, b.video);
    expect(h.segment().outPts).toBe("270");
    expect(h.session.getNoticeCount()).toBe(0);
  });

  it("returns Escape to the start while the scrub into the next clip waits", () => {
    const h = createSequenceHarness();
    h.session.begin({
      segmentId: h.segment().id,
      edge: "out",
      hasActiveSource: true,
      totalDurationSeconds: 20,
      probe: h.laneProbe,
    });
    // The first scrub goes straight into b1, so a1 keeps the frame of the start on screen.
    h.session.scrub({ pts: pts("260"), snap: null, writesAtOnce: false });
    expect(h.timeline.getState().attachedClipId).toBe("b1");
    h.session.cancel();
    // The seek into b1 is dropped, so the playhead stays on the frame of the start in a1.
    expect(h.timeline.getState().attachedClipId).toBe("a1");
    expect(h.sequence.store.getState().switching).toBe(false);
    expect(h.sequence.store.getState().presentedFrame?.inferredSourcePts).toBe("0");
    expect(h.segment().outPts).toBe("240");
  });

  it("keeps the playhead on a release that writes the frame on screen", () => {
    const h = createSequenceHarness();
    // Frame 230 of a1 is on screen at the start, so the drag can snap back to it.
    h.playback.getState().syncPresentedFrame(h.a.key, 230 / 25, 2, h.a.video);
    h.session.begin({
      segmentId: h.segment().id,
      edge: "out",
      hasActiveSource: true,
      totalDurationSeconds: 20,
      probe: h.laneProbe,
    });
    h.session.scrub({ pts: pts("260"), snap: null, writesAtOnce: false });
    // The release snaps to that frame, which writes at once, with no seek.
    h.session.release({
      pts: pts("230"),
      snap: { pts: pts("230"), elapsedSeconds: 230 / 25, ratio: 230 / 500 },
      writesAtOnce: true,
    });
    expect(h.segment().outPts).toBe("230");
    expect(h.timeline.getState().attachedClipId).toBe("a1");
    expect(h.sequence.store.getState().switching).toBe(false);
  });

  it("commits a release that comes before the next clip attaches", () => {
    const h = createSequenceHarness();
    h.session.begin({
      segmentId: h.segment().id,
      edge: "out",
      hasActiveSource: true,
      totalDurationSeconds: 20,
      probe: h.laneProbe,
    });
    h.session.scrub({ pts: pts("260"), snap: null, writesAtOnce: false });
    // The release on frame 20 of b1 comes while the seek to b1 still waits for its attach.
    h.session.release({ pts: pts("270"), snap: null, writesAtOnce: false });
    expect(h.sequence.store.getState().switching).toBe(true);
    // The seek of the release runs after the attach, and its display target is new. The trim
    // keeps waiting for frame 20 of b1, and that frame commits it.
    const b = h.load(h.B);
    h.playback.getState().syncPresentedFrame(b.key, 0, 1, b.video);
    b.video.seeking = false;
    h.playback.getState().syncSeeked(b.key, b.video);
    h.playback.getState().syncPresentedFrame(b.key, 20 / 25, 2, b.video);
    expect(h.segment().outPts).toBe("270");
    expect(h.session.getNoticeCount()).toBe(0);
  });
});
