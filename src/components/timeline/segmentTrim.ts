/**
 * The pure model of the drag trim of a segment edge (ADR 030, with ADR 002, ADR 003, ADR 022
 * and ADR 028).
 *
 * A press on the edge hit area of a segment that moves past the drag threshold trims that
 * edge. The drag moves the playhead as a scrub does, and the release commits a frame that the
 * browser presented, or a step of an audio source (ADR 109).
 *
 * The trim exists only on the exact frame grid: a ready calibration, a constant rate, and a
 * grid that is exact for the time base (`hasExactFrameGrid`, ADR 022). There each nominal frame
 * names one real frame, and a presented frame rounds to its own nominal frame, so the frame of
 * the release target can be recognized when it arrives. On any other source an edge press is
 * the click of ADR 007, and the user moves a boundary with Mark In and Mark Out.
 *
 * A written boundary is always one of these values, and never a PTS from a pixel position:
 *
 * - The stored PTS of the boundary that the drag snapped to, or the PTS of the frame that was on
 *   screen at the start of the trim, when the drag snapped to the playhead there.
 * - The PTS of the junction that the drag snapped to (ADR 052).
 * - The PTS of a presented frame that rounds to the nominal frame of the release target.
 * - The PTS of the step that holds the release target, in an audio source (ADR 109). The rule of the
 *   steps gives it, and the player reports the same PTS, so the write waits for no report.
 * - The stored Out, unchanged, when a drag brings it back to the end of its clip (`keepOutAtEnd`).
 *
 * A pixel position only chooses a seek target. The browser chooses the frame, and the rule of the steps
 * chooses the step of an audio source.
 *
 * On a sequence of several clips with no shared frame grid (ADR 052), the trim uses the grid of
 * the clip that holds the moving edge (`TrimClipGrid`), and the edge stays inside that clip. A
 * sequence whose clips share one grid trims on that grid, across the junctions.
 *
 * An audio source has the steps of ADR 109 as its frames, and it knows its exact end. An edge there
 * goes only to the start of a step or to a stored boundary, and an Out that is at the exact end can
 * stay there (`planAudioTrimStart`).
 *
 * The functions take plain facts and return decisions, so the tests need no store and no
 * document. `segmentTrimSession.ts` runs them against the stores, and the timeline panel feeds
 * the samples of its pointer gesture to that session.
 */

import { isTargetOnScreen } from "@/components/layout/shortcutCommands";
import {
  audioStepOfTicks,
  audioStepTicks,
  lastAudioStep,
} from "@/features/media/audioSource";
import {
  getDisplayedElapsedSeconds,
  getNominalFrameRate,
  hasExactFrameGrid,
  type PlaybackState,
} from "@/features/playback";
import type { SequencePlaybackState } from "@/features/sequence/playback";
import { findCurrentSegment } from "@/features/timeline";
import {
  clipAtVirtualPts,
  junctionPtsOf,
  keepsClipPlaces,
  nearestSourcePts,
  toVirtualPts,
  type VirtualClip,
  type VirtualTimeline,
} from "@/features/timeline/virtualTime";
import {
  assertPositiveTimeBase,
  elapsedSecondsToPts,
  isPtsString,
  isTickCountString,
  isValidSegmentRange,
  ptsElapsedSeconds,
  ptsFromBigInt,
  ptsToBigInt,
  tickCountToBigInt,
} from "@/lib/time";
import {
  frameIndexOfTicks,
  lastFrameIndexOfApproximateExtent,
  lastFrameIndexOfExtent,
} from "@/lib/timecode";
import type { Pts, Rational, Segment, TickCount } from "@/types/project";
import {
  DRAWN_TOLERANCE_SECONDS,
  type ScrubSeekPlanInput,
  type ScrubSeekRequest,
} from "./scrubSeekPlan";
import {
  buildSnapBoundaries,
  SCRUB_SNAP_THRESHOLD_PX,
  type SnapBoundary,
} from "./scrubSnap";
import type { SegmentEdge } from "./segmentEdges";
import { SCRUB_MOVE_THRESHOLD_PX } from "./timelineScrub";

/**
 * How long a released trim waits for a frame of its target frame, in milliseconds of visible
 * time, counted from the release. The count starts at the release and not at the `seeked`
 * event, so a seek that never completes is bounded too. A hidden or minimized window presents
 * no frames, so the session counts only while the document is visible, as the wait for the
 * calibration anchor does (ADR 003). After it, the trim is dropped, and the timeline says so
 * (ADR 030).
 */
export const TRIM_FRAME_WAIT_MS = 3000;

/** The probe facts that a trim reads. The probe of the open media satisfies it as it is. */
export interface SegmentTrimProbe {
  readonly videoStartPts: Pts | null | undefined;
  readonly videoTimeBase: Rational | null | undefined;
  /** The exact end of the one clip, when it is known. A trim on a sequence of several clips does not read it. */
  readonly videoEndPts?: Pts | null;
  readonly videoDurationTicks?: TickCount | null;
  readonly avgFrameRate?: Rational | null;
  readonly rFrameRate?: Rational | null;
  readonly audioOnly?: boolean;
}

/** The playback facts that a trim reads. The playback store state satisfies it as it is. */
export type SegmentTrimPlayback = Pick<
  PlaybackState,
  | "calibrationStatus"
  | "presentedFrame"
  | "seekTargetSeconds"
  | "approximateBrowserTimeSeconds"
  | "attachedSourceRevisionKey"
  | "isReady"
  | "isPlaying"
> & {
  /**
   * True during a cold switch of the sequence: from a navigation to another clip until the source
   * of that clip is calibrated (`SequencePlaybackState.switching`, ADR 052). Absent means false.
   */
  readonly switching?: boolean;
  /** The step at the displayed position, on a sequence of audio clips (`SequencePlaybackState`). */
  readonly displayedStepPts?: SequencePlaybackState["displayedStepPts"];
};

/**
 * The frame grid of the clip that holds the moving edge, on a sequence of several clips with no
 * shared frame grid (ADR 052). Every PTS here is on the axis of the lane, the virtual axis.
 */
export interface TrimClipGrid {
  readonly clipId: string;
  /** The PTS of frame 0 of the grid: the first frame of the source of the clip. */
  readonly originPts: Pts;
  /** The video time base of the source of the clip. It sets the frame boundary margin. */
  readonly videoTimeBase: Rational;
  /** The ticks of the lane for one tick of `videoTimeBase`. */
  readonly scale: bigint;
  /** The PTS where the clip starts. */
  readonly startPts: Pts;
  /** The PTS where the clip ends, or null when the extent of the clip is not known. */
  readonly endPts: Pts | null;
}

/**
 * The sequence facts that a trim on the grid of a clip reads: the virtual axis, and the probe of
 * each source by source ID. A trim on a shared grid reads only the axis (`startsAtClipEnd`,
 * `SegmentTrim.axis`).
 */
export interface TrimSequence {
  readonly virtual: VirtualTimeline;
  readonly sources: Readonly<Record<string, { readonly probe: SegmentTrimProbe }>>;
  /**
   * The clip that the preview shows, or null during a cold switch. A trim on the grid of a clip
   * starts only on an edge of this clip: the drag stays inside the clip, so it never attaches
   * another one, and the calibration holds to the release.
   */
  readonly attachedClipId: string | null;
}

/** The steps of the audio source that has the moving edge, on the axis of the lane (ADR 109). */
export interface TrimAudioSteps {
  /** The PTS of step 0: the start of the source. */
  readonly originPts: Pts;
  /** The time base of the source. */
  readonly timeBase: Rational;
  /** The ticks of the lane for one tick of `timeBase`. */
  readonly scale: bigint;
  /** The last step of the source (`lastAudioStep`). */
  readonly last: bigint;
}

/** One trim of one segment edge, as it was recorded at its start. */
export interface SegmentTrim {
  readonly segmentId: string;
  readonly edge: SegmentEdge;
  /** The active source of the timeline at the start. */
  readonly sourceId: string;
  /**
   * The axis of the sequence at the start, or null for one clip. The PTS values and the range of the trim come
   * from it, so the trim writes nothing while one of its clips has another place (`areClipsInPlace`).
   */
  readonly axis: VirtualTimeline | null;
  /**
   * The revision key of the playback source at the start. A different key means that the
   * source changed, and the trim is dropped.
   */
  readonly sourceRevisionKey: string;
  /** The start PTS of the lane. The snap targets and the playhead count from it. */
  readonly videoStartPts: Pts;
  /** The time base of the lane. */
  readonly videoTimeBase: Rational;
  /**
   * The nominal frame rate of the exact frame grid (`resolveTrimGridRate`): of the one source,
   * or of the clip of `clip`.
   */
  readonly gridRate: Rational;
  /**
   * The grid of the clip that holds the moving edge, on a sequence of several clips with no
   * shared frame grid. Absent for the one source, and for a sequence with one shared grid: the
   * frames then count from `videoStartPts`.
   */
  readonly clip?: TrimClipGrid;
  /** The steps of an audio source. Absent for a video. */
  readonly steps?: TrimAudioSteps;
  /**
   * The earliest seek target, on the grid of a clip: the start of the clip. For the In edge in an
   * audio source, the first step. Absent for the one video and for a shared grid.
   */
  readonly minPts?: Pts;
  /**
   * The exact end of the one audio source (ADR 109). It is no start of a step. An Out there is like
   * an Out on the junction at the end of a clip (`trimEndPts`).
   */
  readonly endPts?: Pts;
  /** The stored boundary that the trim moves, at the start. */
  readonly originalPts: Pts;
  /** The stored boundary of the other edge, at the start. The preview holds it still. */
  readonly fixedPts: Pts;
  /**
   * The limit of every seek target of the trim (`calculateTrimLimitPts`, and `audioTrimRange` for an
   * audio source). The In edge seeks at or before it, the Out edge at or after it.
   */
  readonly limitPts: Pts;
  /**
   * The last nominal frame of the source extent (`calculateTrimLastFrameIndex`). For the Out
   * edge of a video it is at least the frame of the stored Out, a frame that the browser showed,
   * because an extent can end before the end of the last frame. The Out edge stops at it, and on
   * the grid of a clip (`clip`) the In edge too. Null when the extent is not known.
   */
  readonly lastFrameIndex: bigint | null;
  /**
   * For the Out edge, the latest seek target: the nominal start of `lastFrameIndex`.
   * An Out edge dragged to the end of the source stops on the last frame, and the result is the
   * Out that Mark Out on the last frame gives (ADR 007). When the edge starts at the end of an
   * audio source or of a clip, the target is that end. Null when the extent is not known. Null
   * for the In edge too, except on the grid of the clip of a video, where the In stops on the last
   * frame of the clip.
   */
  readonly maxPts: Pts | null;
  /**
   * The PTS of the playhead where it was drawn at the start (`resolveTrimStartPlayhead`): the
   * frame on screen when no seek was pending, and otherwise the drawn position. Null when the
   * position has no PTS. The drag can snap to it, and `Escape` returns the playhead there.
   */
  readonly startPlayheadPts: Pts | null;
  /**
   * True when `startPlayheadPts` is the PTS of the frame on screen. A snap to it is then exact
   * (`TrimSnapSet.exactPts`). False in each other case, for example during a pending seek.
   */
  readonly startPlayheadIsFrame: boolean;
  /**
   * True when the trim starts at the end of a clip: the Out is at the exact end, and the playhead is on
   * the last frame, by the rule of `startsAtClipEnd`, or on the last step of an audio source. A snap to
   * that playhead can then leave the Out where it is (`keepOutAtEnd`). Absent means false.
   */
  readonly startsAtEnd?: boolean;
}

/** The inputs of `planSegmentTrimStart`. */
export interface SegmentTrimStartInput {
  readonly segmentId: string;
  readonly edge: SegmentEdge;
  /** The segments of the project, in project order. */
  readonly segments: readonly Segment[];
  /** The active source of the timeline. */
  readonly sourceId: string | null;
  /** True while media is open and its element is attached and ready (`isSourceActive`). */
  readonly hasActiveSource: boolean;
  readonly playback: SegmentTrimPlayback;
  /** The probe of the open media, or null while no media is open. */
  readonly probe: SegmentTrimProbe | null;
  /** The source extent of the ruler (ADR 007), or null when it is not known. */
  readonly totalDurationSeconds: number | null;
  /**
   * The sequence, while it has several clips. When its probe has no exact frame grid, the trim
   * uses the grid of the clip of the moving edge (`TrimClipGrid`). A trim on a shared grid finds the
   * end of the clip in it (`startsAtClipEnd`). Each trim keeps its axis (`SegmentTrim.axis`). Absent or
   * null otherwise.
   */
  readonly sequence?: TrimSequence | null;
}

/**
 * One nominal frame in ticks of the time base, rounded up (`ceil`) or down (`floor`) to a whole
 * tick, and never less than one tick. Without a nominal frame rate (ADR 003) it is one tick.
 * Returns null for a time base that is not positive.
 */
function nominalFrameTicks(
  frameRate: Rational | null,
  timeBase: Rational,
  rounding: "ceil" | "floor",
): bigint | null {
  try {
    assertPositiveTimeBase(timeBase);
  } catch {
    return null;
  }
  if (frameRate === null) {
    return 1n;
  }
  // One nominal frame is frameRate.d / frameRate.n seconds, and one tick is
  // timeBase.n / timeBase.d seconds. The quotient is exact in BigInt.
  const numerator = BigInt(frameRate.d) * BigInt(timeBase.d);
  const denominator = BigInt(frameRate.n) * BigInt(timeBase.n);
  const ticks =
    rounding === "ceil"
      ? (numerator + denominator - 1n) / denominator
      : numerator / denominator;
  return ticks < 1n ? 1n : ticks;
}

/**
 * The limit of the seek target of a trim (ADR 030): the In edge stops one nominal frame before
 * the Out, and the Out edge stops one nominal frame after the In.
 *
 * The nominal frame is the interval of the nominal frame rate (`getNominalFrameRate`, ADR 003)
 * in ticks. For the In edge it is rounded down, and for the Out edge up, each to at least one
 * tick. A real frame start lies within one tick of its nominal start, so the frame just before
 * the Out starts at or after `outPts` minus the rounded-down interval, and the In can reach it:
 * a segment of one frame stays possible at 29.97 fps on a 1/1000 time base. The frame just after
 * the In starts at or before `inPts` plus the rounded-up interval. With no nominal frame rate
 * the limit is one tick from the other edge. The commit still refuses a result that breaks
 * `inPts < outPts` (ADR 002).
 *
 * Returns null when the segment is not a valid pair, when the time base is not positive, or
 * when the limit leaves the signed 64-bit range.
 *
 * @param timeBase The video time base of the source of the grid. The interval rounds to its
 *   ticks, the ticks of the real frame starts.
 * @param scale The ticks of the segment PTS for one tick of `timeBase`: 1 for the one source, and
 *   the scale of the clip on the virtual axis of a sequence (`TrimClipGrid.scale`).
 */
export function calculateTrimLimitPts(
  edge: SegmentEdge,
  segment: Pick<Segment, "inPts" | "outPts">,
  frameRate: Rational | null,
  timeBase: Rational,
  scale = 1n,
): Pts | null {
  if (!isValidSegmentRange(segment.inPts, segment.outPts)) {
    return null;
  }
  const ticks = nominalFrameTicks(
    frameRate,
    timeBase,
    edge === "in" ? "floor" : "ceil",
  );
  if (ticks === null || scale < 1n) {
    return null;
  }
  const step = ticks * scale;
  const limit =
    edge === "in"
      ? ptsToBigInt(segment.outPts) - step
      : ptsToBigInt(segment.inPts) + step;
  try {
    return ptsFromBigInt(limit);
  } catch {
    return null;
  }
}

/**
 * The nominal frame rate of a source whose frame grid is exact, or null for any other source.
 * The test is `hasExactFrameGrid`, the test of the nominal step and of `seekToFrameIndex`
 * (ADR 022): a nominal rate that is not variable, and a grid that is exact for the time base
 * (ADR 028). A trim needs it, and a ready calibration too.
 */
export function resolveTrimGridRate(probe: SegmentTrimProbe | null): Rational | null {
  if (probe === null || !probe.videoTimeBase) {
    return null;
  }
  const rate = getNominalFrameRate(probe);
  if (
    rate === null ||
    !hasExactFrameGrid({
      avgFrameRate: probe.avgFrameRate,
      rFrameRate: probe.rFrameRate,
      videoTimeBase: probe.videoTimeBase,
    })
  ) {
    return null;
  }
  return rate;
}

/** The source extent in ticks, and whether the video stream reported it. */
interface TrimExtent {
  readonly ticks: bigint;
  /**
   * True for `videoDurationTicks`, false for the approximate extent of the ruler. The two take
   * different last-frame rules (`calculateTrimLastFrameIndex`).
   */
  readonly reported: boolean;
}

/**
 * The source extent in ticks: `videoDurationTicks` when the probe reports it, and otherwise the
 * extent of the ruler in the nearest ticks, the conversion that a pointer at the end of the lane
 * uses (`calculatePtsFromClientX`). Null when neither is known.
 *
 * The fallback is approximate. Without `videoDurationTicks`, as for every Matroska and WebM
 * file, the extent of the ruler comes from the container duration or from the duration of the
 * element (ADR 007), and it can disagree with the video frames in either direction:
 *
 * - It can end after the last video frame, usually by a few milliseconds, because the audio runs
 *   longer. The rounding of `lastFrameIndexOfApproximateExtent` absorbs an end up to half a frame
 *   late. A later end makes the cap of the Out edge name a frame that the source does not have,
 *   the browser shows the frame before it, and an Out trim to the very end of such a source fails
 *   with the notice and writes nothing. The way to that Out is End and Mark Out (ADR 026).
 * - It can end before the end of the last frame, as a Matroska Duration written as the start of
 *   the last block does. The cap then names the frame before the last one. A stored Out is a
 *   frame that the browser showed, so `planSegmentTrimStart` raises the cap of the Out edge to at
 *   least the frame of the stored Out. The drag then does not move a stored Out on the last frame
 *   back on its first move. A stored Out before the last frame can still not reach the last frame
 *   by a drag, and End and Mark Out is again the way to it.
 */
function extentTicks(
  probe: SegmentTrimProbe,
  timeBase: Rational,
  totalDurationSeconds: number | null,
): TrimExtent | null {
  const reported = probe.videoDurationTicks;
  if (reported && isTickCountString(reported)) {
    const ticks = tickCountToBigInt(reported);
    if (ticks > 0n) {
      return { ticks, reported: true };
    }
  }
  if (
    typeof totalDurationSeconds !== "number" ||
    !Number.isFinite(totalDurationSeconds) ||
    totalDurationSeconds <= 0
  ) {
    return null;
  }
  const end = elapsedSecondsToPts(totalDurationSeconds, "0" as Pts, timeBase);
  return end === null ? null : { ticks: ptsToBigInt(end), reported: false };
}

/**
 * The last nominal frame of the source extent. When the extent agrees with the video frames, a
 * frame of this index is the last frame that the browser can present, so an Out edge at the end
 * of the source waits for it, and not for the frame after it, which does not exist.
 *
 * - For `videoDurationTicks`, the extent of the video stream, it is `lastFrameIndexOfExtent`:
 *   the last frame that starts inside the extent by more than the frame boundary margin, also a
 *   last frame shorter than an interval. End goes to the same frame (ADR 026).
 * - For the approximate extent of the ruler, it is `lastFrameIndexOfApproximateExtent`: the
 *   extent in whole frames, rounded to the nearest, minus one. That extent usually ends a few
 *   milliseconds after the video, and the rounding keeps such an end on the last frame.
 *
 * `extentTicks` names the cases where the extent disagrees with the video frames. Null when the
 * extent is not known, or holds no frame.
 */
export function calculateTrimLastFrameIndex(
  probe: SegmentTrimProbe,
  gridRate: Rational,
  totalDurationSeconds: number | null,
): bigint | null {
  const timeBase = probe.videoTimeBase;
  if (!timeBase) {
    return null;
  }
  const extent = extentTicks(probe, timeBase, totalDurationSeconds);
  if (extent === null) {
    return null;
  }
  return extent.reported
    ? lastFrameIndexOfExtent(extent.ticks, timeBase, gridRate)
    : lastFrameIndexOfApproximateExtent(extent.ticks, timeBase, gridRate);
}

/**
 * The PTS of the nominal start of a frame, rounded up to a whole tick. On an exact frame grid its
 * frame by the rule of the frame timecode (ADR 028) is that frame, for one of two reasons:
 *
 * - On a whole-tick grid, the nominal start lies on a tick, so the PTS is the nominal start, and
 *   the margin of one microsecond is less than an interval.
 * - On any other exact grid, the PTS lies less than one tick after the nominal start, and the
 *   margin is one tick. One tick is less than half an interval, so the PTS plus the margin stays
 *   before the start of the next frame.
 */
function nominalFrameStartPts(
  videoStartPts: Pts,
  timeBase: Rational,
  gridRate: Rational,
  frameIndex: bigint,
): Pts | null {
  const numerator = frameIndex * BigInt(gridRate.d) * BigInt(timeBase.d);
  const denominator = BigInt(gridRate.n) * BigInt(timeBase.n);
  try {
    return ptsFromBigInt(
      ptsToBigInt(videoStartPts) + (numerator + denominator - 1n) / denominator,
    );
  } catch {
    return null;
  }
}

/**
 * The nominal frame that contains a PTS, by the rule of the frame timecode (ADR 028): the
 * index of the frame that contains the elapsed time plus the frame boundary margin. Null for a
 * PTS before the start of the source. It is the frame that `seekToFrameIndex` names with the
 * same index, because frame 0 of both starts at the frame that `videoStartPts` names.
 */
export function trimFrameIndexOf(trim: SegmentTrim, pts: Pts): bigint | null {
  if (!isPtsString(pts)) {
    return null;
  }
  if (trim.steps !== undefined) {
    const value = ptsToBigInt(pts);
    return value < ptsToBigInt(trim.steps.originPts)
      ? null
      : audioStepOf(trim.steps, value);
  }
  // On the grid of a clip, frame 0 is the first frame of its source, and the margin is the one
  // of its own time base, as the timecode of that source names its frames.
  return frameIndexOfTicks(
    ptsToBigInt(pts) - ptsToBigInt(trim.clip?.originPts ?? trim.videoStartPts),
    trim.videoTimeBase,
    trim.gridRate,
    trim.clip?.videoTimeBase ?? trim.videoTimeBase,
  );
}

/**
 * The nominal frame of a presented frame, rounded to the nearest frame, with a tie away from
 * zero (ADR 002). On an exact grid a real frame start lies within one tick of its nominal
 * start, so the rounding names its own frame, as the nominal step does (ADR 022). Null for a
 * PTS before the start of the source.
 */
export function trimNearestFrameIndexOf(trim: SegmentTrim, pts: Pts): bigint | null {
  return nearestFrameIndexOf(
    trim.clip?.originPts ?? trim.videoStartPts,
    trim.videoTimeBase,
    trim.gridRate,
    pts,
  );
}

/** `trimNearestFrameIndexOf` for the grid of a trim that is not planned yet. */
function nearestFrameIndexOf(
  videoStartPts: Pts,
  timeBase: Rational,
  gridRate: Rational,
  pts: Pts,
): bigint | null {
  if (!isPtsString(pts)) {
    return null;
  }
  const ticks = ptsToBigInt(pts) - ptsToBigInt(videoStartPts);
  if (ticks < 0n) {
    return null;
  }
  // frames = ticks * timeBase * rate, as the exact quotient numerator / denominator.
  const numerator = ticks * BigInt(timeBase.n) * BigInt(gridRate.n);
  const denominator = BigInt(timeBase.d) * BigInt(gridRate.d);
  return (2n * numerator + denominator) / (2n * denominator);
}

/**
 * The step of an audio source that a seek to `pts` shows, and that Mark In and Mark Out then mark. The
 * sequence gives such a seek the last tick of the source at or before `pts`, and the player counts the
 * step from that tick (ADR 109). A PTS before the start of the source gives step 0.
 */
function audioStepOf(steps: TrimAudioSteps, pts: bigint): bigint {
  return audioStepOfTicks(
    (pts - ptsToBigInt(steps.originPts)) / steps.scale,
    steps.timeBase,
    steps.last,
  );
}

/** The PTS of a step of an audio source: the value that Mark In and Mark Out write there. */
function audioStepPts(steps: TrimAudioSteps, step: bigint): bigint {
  return (
    ptsToBigInt(steps.originPts) + audioStepTicks(step, steps.timeBase) * steps.scale
  );
}

/** The playhead at the start of a trim (`resolveTrimStartPlayhead`). */
export interface TrimStartPlayhead {
  readonly pts: Pts | null;
  /** True when `pts` is the PTS of the frame on screen. */
  readonly isFrame: boolean;
}

/**
 * The playhead at the start of a trim, where it was drawn (`getDisplayedElapsedSeconds`,
 * ADR 022): the frame on screen when no seek is pending, and otherwise the display target, or
 * the approximate clock. A drawn position that is not a frame is the nearest tick to its time, or
 * the step there on a sequence of audio clips (ADR 109). It is only a seek target, and never a written
 * value.
 */
export function resolveTrimStartPlayhead(
  playback: SegmentTrimPlayback,
  videoStartPts: Pts,
  videoTimeBase: Rational,
): TrimStartPlayhead {
  const frame = playback.presentedFrame;
  if (
    frame !== null &&
    playback.seekTargetSeconds === null &&
    isPtsString(frame.inferredSourcePts)
  ) {
    return { pts: frame.inferredSourcePts, isFrame: true };
  }
  if (playback.displayedStepPts != null) {
    return { pts: playback.displayedStepPts, isFrame: false };
  }
  const seconds = getDisplayedElapsedSeconds(playback, videoStartPts, videoTimeBase);
  if (!Number.isFinite(seconds) || seconds < 0) {
    return { pts: null, isFrame: false };
  }
  return {
    pts: elapsedSecondsToPts(seconds, videoStartPts, videoTimeBase),
    isFrame: false,
  };
}

/**
 * Plans the start of a trim, or returns null when the press stays a click (ADR 030, ADR 007).
 *
 * The trim needs the condition of Mark In and Mark Out, an active source and a ready
 * calibration, and an exact frame grid (`resolveTrimGridRate`). It also needs a segment of the
 * active source with a valid PTS pair, a source that reports `videoStartPts`, a limit
 * (`calculateTrimLimitPts`), and room for the edge to move: an Out edge whose limit lies after
 * the nominal start of its last frame (`SegmentTrim.lastFrameIndex`) has none.
 */
export function planSegmentTrimStart(input: SegmentTrimStartInput): SegmentTrim | null {
  const { edge, playback, probe } = input;
  const gridRate = resolveTrimGridRate(probe);
  if (
    !input.hasActiveSource ||
    playback.calibrationStatus !== "ready" ||
    playback.attachedSourceRevisionKey === null ||
    input.sourceId === null ||
    probe === null ||
    !probe.videoStartPts ||
    !isPtsString(probe.videoStartPts) ||
    !probe.videoTimeBase ||
    (edge !== "in" && edge !== "out")
  ) {
    return null;
  }
  const current = findCurrentSegment(input.segments, input.segmentId, input.sourceId);
  if (current === null) {
    return null;
  }
  const { segment } = current;
  const startPts = probe.videoStartPts;
  const timeBase = probe.videoTimeBase;
  const place: TrimPlace = {
    segment,
    edge,
    sourceId: input.sourceId,
    axis: input.sequence?.virtual ?? null,
    sourceRevisionKey: playback.attachedSourceRevisionKey,
    laneStartPts: startPts,
    laneTimeBase: timeBase,
    playback,
  };
  if (gridRate === null) {
    // The probe of a sequence has a rate only while its clips share one frame grid. Without
    // one, the trim uses the grid of the clip of the edge (ADR 052).
    const sequence = input.sequence;
    return sequence == null || sequence.virtual.clips.length < 2
      ? null
      : planClipTrimStart(place, sequence);
  }
  if (probe.audioOnly === true) {
    return planAudioTrimStart(place, probe, gridRate);
  }
  const limitPts = calculateTrimLimitPts(edge, segment, gridRate, timeBase);
  if (limitPts === null) {
    return null;
  }
  const extentLastFrameIndex = calculateTrimLastFrameIndex(
    probe,
    gridRate,
    input.totalDurationSeconds,
  );
  // An extent can end before the end of the last frame (`extentTicks`). A stored Out is a frame
  // that the browser showed, so the cap of the Out edge is at least its frame.
  const storedOutFrameIndex =
    edge === "out"
      ? nearestFrameIndexOf(startPts, timeBase, gridRate, segment.outPts)
      : null;
  const lastFrameIndex =
    extentLastFrameIndex !== null &&
    storedOutFrameIndex !== null &&
    storedOutFrameIndex > extentLastFrameIndex
      ? storedOutFrameIndex
      : extentLastFrameIndex;
  const maxPts =
    edge === "out" && lastFrameIndex !== null
      ? nominalFrameStartPts(startPts, timeBase, gridRate, lastFrameIndex)
      : null;
  if (maxPts !== null && ptsToBigInt(maxPts) < ptsToBigInt(limitPts)) {
    return null;
  }
  const start = resolveTrimStartPlayhead(playback, startPts, timeBase);
  return {
    segmentId: segment.id,
    edge,
    sourceId: input.sourceId,
    axis: input.sequence?.virtual ?? null,
    sourceRevisionKey: playback.attachedSourceRevisionKey,
    videoStartPts: startPts,
    videoTimeBase: timeBase,
    gridRate,
    originalPts: edge === "in" ? segment.inPts : segment.outPts,
    fixedPts: edge === "in" ? segment.outPts : segment.inPts,
    limitPts,
    lastFrameIndex,
    maxPts,
    startPlayheadPts: start.pts,
    startPlayheadIsFrame: start.isFrame,
    ...(startsAtClipEnd(place, probe, input.sequence, gridRate, start)
      ? { startsAtEnd: true }
      : {}),
  };
}

/**
 * True when the trim of a video starts at the end of a clip (`SegmentTrim.startsAtEnd`): the Out is at the
 * exact end of the clip, and the playhead is on the last frame of the clip.
 *
 * Only the frame on screen counts. While a seek is pending, the frame that it brings is not known yet. The
 * frame counts as the last one when it is in the clip and starts less than one and a half nominal frames in
 * front of the end. A last frame of the nominal length starts one nominal frame in front of the end, within
 * the rounding to ticks. Where the frames at the end are irregular, a frame in front of the last one can
 * count too, and a last frame of one and a half nominal frames or more does not count.
 *
 * @param probe The probe of the one clip. On a sequence of several clips, this function reads the end of the
 *   clip from the sequence, and not from the probe.
 * @param gridRate The nominal frame rate of the grid of the trim.
 */
function startsAtClipEnd(
  { segment, edge, laneStartPts, laneTimeBase }: TrimPlace,
  probe: SegmentTrimProbe,
  sequence: TrimSequence | null | undefined,
  gridRate: Rational,
  playhead: TrimStartPlayhead,
): boolean {
  if (edge !== "out" || !playhead.isFrame || playhead.pts === null) {
    return false;
  }
  let start = ptsToBigInt(laneStartPts);
  let end: bigint;
  if (sequence == null) {
    if (!isPtsString(probe.videoEndPts)) {
      return false;
    }
    end = ptsToBigInt(probe.videoEndPts);
  } else {
    const clip = edgeClipOf(sequence.virtual, segment, edge);
    if (clip === null || clip.durationTicks === null || !clip.exactDuration) {
      return false;
    }
    start += clip.startTicks;
    end = start + clip.durationTicks;
  }
  const frame = ptsToBigInt(playhead.pts);
  const distance = end - frame;
  return (
    ptsToBigInt(segment.outPts) === end &&
    frame >= start &&
    distance > 0n &&
    // distance * timeBase < 3 / (2 * rate), as the exact products.
    2n * distance * BigInt(laneTimeBase.n) * BigInt(gridRate.n) <
      3n * BigInt(laneTimeBase.d) * BigInt(gridRate.d)
  );
}

/** The edge of a trim and its lane, for `planClipTrimStart` and `planAudioTrimStart`. */
interface TrimPlace {
  readonly segment: Segment;
  readonly edge: SegmentEdge;
  readonly sourceId: string;
  readonly axis: VirtualTimeline | null;
  readonly sourceRevisionKey: string;
  /** The start PTS of the lane: of the one source, or the origin of the virtual axis. */
  readonly laneStartPts: Pts;
  /** The time base of the lane: of the one source, or the virtual time base. */
  readonly laneTimeBase: Rational;
  readonly playback: SegmentTrimPlayback;
}

/** `ptsFromBigInt`, or null for a value outside the signed 64-bit range. */
function ptsOrNull(value: bigint): Pts | null {
  try {
    return ptsFromBigInt(value);
  } catch {
    return null;
  }
}

/**
 * The first and the last place of an edge in an audio source (ADR 109), or null when it has none. Its
 * places are the starts of the steps, and the exact end for an Out that is there already. The In stays
 * in front of the Out, and the Out behind the In.
 *
 * The two bounds are places too, and not the distance of one step from the other edge. The Out can be
 * at the exact end, less than one step behind the In. Where 10 ms is not a whole number of ticks, the
 * starts of two steps are not always the same number of ticks apart. With a distance, the edge could go
 * to the other side of its own place.
 */
function audioTrimRange(
  edge: SegmentEdge,
  segment: Pick<Segment, "inPts" | "outPts">,
  steps: TrimAudioSteps,
  end: bigint,
): { readonly first: bigint; readonly last: bigint } | null {
  const inPts = ptsToBigInt(segment.inPts);
  const outPts = ptsToBigInt(segment.outPts);
  if (edge === "in") {
    let step = audioStepOf(steps, outPts);
    while (step > 0n && audioStepPts(steps, step) >= outPts) {
      step -= 1n;
    }
    const last = audioStepPts(steps, step);
    return last < outPts ? { first: audioStepPts(steps, 0n), last } : null;
  }
  // An In in an earlier clip lies in front of step 0, and the Out can then go to the start of the clip.
  let step = audioStepOf(steps, inPts);
  while (step <= steps.last && audioStepPts(steps, step) <= inPts) {
    step += 1n;
  }
  const first = step > steps.last ? end : audioStepPts(steps, step);
  const last = outPts === end ? end : audioStepPts(steps, steps.last);
  return first <= last ? { first, last } : null;
}

/**
 * Plans the trim of an edge in an audio source (ADR 109), the one source or the source of a clip.
 *
 * Every target of the drag is the place that Mark In and Mark Out give for a seek to the pointer
 * (`resolveTrimTarget`), in the range of `audioTrimRange`. Returns null when the edge has no place, or
 * when a value leaves the range of a PTS.
 *
 * @param probe The probe of the source that has the edge.
 * @param clip The clip of that source in a sequence of several clips. Absent for the one source.
 */
function planAudioTrimStart(
  place: TrimPlace,
  probe: SegmentTrimProbe,
  gridRate: Rational,
  clip?: TrimClipGrid,
): SegmentTrim | null {
  const { segment, edge, laneStartPts, laneTimeBase } = place;
  const { videoTimeBase, videoDurationTicks } = probe;
  if (
    !videoTimeBase ||
    !isTickCountString(videoDurationTicks) ||
    !isValidSegmentRange(segment.inPts, segment.outPts)
  ) {
    return null;
  }
  const last = lastAudioStep({ audioOnly: true, videoTimeBase, videoDurationTicks });
  if (last === null) {
    return null;
  }
  const steps: TrimAudioSteps = {
    originPts: clip?.originPts ?? laneStartPts,
    timeBase: videoTimeBase,
    scale: clip?.scale ?? 1n,
    last,
  };
  const endPts = ptsOrNull(
    ptsToBigInt(steps.originPts) + tickCountToBigInt(videoDurationTicks) * steps.scale,
  );
  const range =
    endPts === null ? null : audioTrimRange(edge, segment, steps, ptsToBigInt(endPts));
  const firstPts = range === null ? null : ptsOrNull(range.first);
  const lastPts = range === null ? null : ptsOrNull(range.last);
  if (endPts === null || firstPts === null || lastPts === null) {
    return null;
  }
  const playhead = resolveTrimStartPlayhead(place.playback, laneStartPts, laneTimeBase);
  // A pending seek counts too, because its step is known before it ends (ADR 109). The rule of the steps
  // also gives a step to a place outside the source, so the range comes first.
  const start = playhead.pts === null ? null : ptsToBigInt(playhead.pts);
  const startsAtEnd =
    edge === "out" &&
    segment.outPts === endPts &&
    start !== null &&
    start >= ptsToBigInt(steps.originPts) &&
    start < ptsToBigInt(endPts) &&
    audioStepOf(steps, start) === last;
  return {
    segmentId: segment.id,
    edge,
    sourceId: place.sourceId,
    axis: place.axis,
    sourceRevisionKey: place.sourceRevisionKey,
    videoStartPts: laneStartPts,
    videoTimeBase: laneTimeBase,
    gridRate,
    ...(clip === undefined ? {} : { clip }),
    steps,
    endPts,
    ...(edge === "in"
      ? { minPts: firstPts, limitPts: lastPts, maxPts: null }
      : { limitPts: firstPts, maxPts: lastPts }),
    originalPts: edge === "in" ? segment.inPts : segment.outPts,
    fixedPts: edge === "in" ? segment.outPts : segment.inPts,
    lastFrameIndex: last,
    startPlayheadPts: playhead.pts,
    startPlayheadIsFrame: playhead.isFrame,
    ...(startsAtEnd ? { startsAtEnd } : {}),
  };
}

/**
 * The clip that holds the moving edge: the clip of the In, and for the Out the clip of the last
 * frame of the segment, one tick before the Out. A junction belongs to the later clip
 * (`clipAtVirtualPts`), so an Out on a junction belongs to the clip before it. Null when that
 * position lies outside every clip.
 */
function edgeClipOf(
  virtual: VirtualTimeline,
  segment: Pick<Segment, "inPts" | "outPts">,
  edge: SegmentEdge,
): VirtualClip | null {
  const value =
    edge === "in" ? ptsToBigInt(segment.inPts) : ptsToBigInt(segment.outPts) - 1n;
  const pts = ptsOrNull(value);
  const clip = pts === null ? null : clipAtVirtualPts(virtual, pts);
  if (clip === null) {
    return null;
  }
  const start = ptsToBigInt(virtual.originPts) + clip.startTicks;
  const inside =
    value >= start &&
    (clip.durationTicks === null || value < start + clip.durationTicks);
  return inside ? clip : null;
}

/**
 * Plans a trim on the grid of the clip that holds the moving edge (ADR 052, ADR 030). The rules
 * of `planSegmentTrimStart` apply on that grid, and the edge stays inside the clip:
 *
 * - The In edge goes from the start of the clip to the limit, and no later than the start of the
 *   last frame of the clip.
 * - The Out edge goes from the limit, and no earlier than the start of the clip, to the start of
 *   the last frame of the clip. As for one source, a stored Out after that frame raises the cap
 *   to its own frame, and the cap stays before the end of the clip.
 * - A stored Out on the junction at the end of the clip is the one form of ADR 052 for a segment
 *   that ends with the clip. It is no frame of the clip, because the next clip starts there. The
 *   cap of the Out edge is then that junction, which a release writes at once
 *   (`resolveTrimTarget`). So a drag never moves that Out back by itself (ADR 030).
 *
 * The trim starts only on an edge of the clip that the preview shows (`TrimSequence`), and only a
 * frame inside the clip counts as a frame of its grid (`isClipFramePts`).
 *
 * The limit is one nominal frame of the clip from the other edge, rounded in the ticks of the
 * source of the clip (`calculateTrimLimitPts`). Returns null when the clip has no exact frame grid,
 * when the edge has no room, or when a value leaves the range of a PTS.
 *
 * An audio source has rules of its own for the range (`planAudioTrimStart`).
 */
function planClipTrimStart(
  place: TrimPlace,
  sequence: TrimSequence,
): SegmentTrim | null {
  const { segment, edge, laneTimeBase } = place;
  const clip = edgeClipOf(sequence.virtual, segment, edge);
  const probe = clip === null ? undefined : sequence.sources[clip.sourceId]?.probe;
  const gridRate = probe === undefined ? null : resolveTrimGridRate(probe);
  if (
    clip === null ||
    clip.clipId !== sequence.attachedClipId ||
    probe === undefined ||
    gridRate === null ||
    clip.rangeStart === null ||
    !probe.videoStartPts ||
    !isPtsString(probe.videoStartPts) ||
    !probe.videoTimeBase
  ) {
    return null;
  }
  const clipTimeBase = probe.videoTimeBase;
  const start = ptsToBigInt(sequence.virtual.originPts) + clip.startTicks;
  const origin =
    start + (ptsToBigInt(probe.videoStartPts) - clip.rangeStart) * clip.scale;
  const end = clip.durationTicks === null ? null : start + clip.durationTicks;
  const originPts = ptsOrNull(origin);
  const startPts = ptsOrNull(start);
  const endPts = end === null ? null : ptsOrNull(end);
  if (originPts === null || startPts === null || (end !== null && endPts === null)) {
    return null;
  }
  const grid: TrimClipGrid = {
    clipId: clip.clipId,
    originPts,
    videoTimeBase: clipTimeBase,
    scale: clip.scale,
    startPts,
    endPts,
  };
  if (probe.audioOnly === true) {
    return planAudioTrimStart(place, probe, gridRate, grid);
  }
  const limitPts = calculateTrimLimitPts(
    edge,
    segment,
    gridRate,
    clipTimeBase,
    clip.scale,
  );
  if (limitPts === null) {
    return null;
  }

  // The last frame of the clip on its grid. The extent counts from frame 0 of the grid, in ticks
  // of the source, so the rules of `calculateTrimLastFrameIndex` apply as for one source: an
  // exact extent takes the rule of a reported extent, and an estimate the rule of an approximate
  // one.
  let extentLastFrameIndex: bigint | null = null;
  if (end !== null && end > origin) {
    const extentTicks = (end - origin) / clip.scale;
    extentLastFrameIndex = clip.exactDuration
      ? lastFrameIndexOfExtent(extentTicks, clipTimeBase, gridRate)
      : lastFrameIndexOfApproximateExtent(extentTicks, clipTimeBase, gridRate);
  }
  const onJunction =
    edge === "out" && end !== null && ptsToBigInt(segment.outPts) === end;
  const storedOutFrameIndex =
    edge === "out" && !onJunction
      ? nearestFrameIndexOf(originPts, laneTimeBase, gridRate, segment.outPts)
      : null;
  const lastFrameIndex =
    extentLastFrameIndex !== null &&
    storedOutFrameIndex !== null &&
    storedOutFrameIndex > extentLastFrameIndex
      ? storedOutFrameIndex
      : extentLastFrameIndex;
  let maxPts = onJunction
    ? endPts
    : lastFrameIndex === null
      ? null
      : nominalFrameStartPts(originPts, laneTimeBase, gridRate, lastFrameIndex);
  // A cap rounds up to a tick, and a raised cap can then reach the end of the clip. The cap then
  // stops on the stored Out, a frame of the clip, or for the In on the last tick of the clip. A
  // clip too short to hold a whole frame has no last frame, and its last tick bounds both edges.
  if (!onJunction && maxPts !== null && end !== null && ptsToBigInt(maxPts) >= end) {
    maxPts = edge === "out" ? segment.outPts : ptsOrNull(end - 1n);
  } else if (maxPts === null && end !== null) {
    maxPts = ptsOrNull(end - 1n);
  }

  // The edge needs room inside the clip and inside the limit.
  const limit = ptsToBigInt(limitPts);
  const lower = edge === "in" ? start : limit > start ? limit : start;
  const cap = maxPts === null ? null : ptsToBigInt(maxPts);
  const upper = edge === "in" ? (cap !== null && cap < limit ? cap : limit) : cap;
  if (upper !== null && upper < lower) {
    return null;
  }

  const playhead = resolveTrimStartPlayhead(
    place.playback,
    place.laneStartPts,
    laneTimeBase,
  );
  return {
    segmentId: segment.id,
    edge,
    sourceId: place.sourceId,
    axis: place.axis,
    sourceRevisionKey: place.sourceRevisionKey,
    videoStartPts: place.laneStartPts,
    videoTimeBase: laneTimeBase,
    gridRate,
    clip: grid,
    minPts: startPts,
    originalPts: edge === "in" ? segment.inPts : segment.outPts,
    fixedPts: edge === "in" ? segment.outPts : segment.inPts,
    limitPts,
    lastFrameIndex,
    maxPts,
    startPlayheadPts: playhead.pts,
    startPlayheadIsFrame: playhead.isFrame,
    ...(startsAtClipEnd(place, probe, sequence, gridRate, playhead)
      ? { startsAtEnd: true }
      : {}),
  };
}

/**
 * Where a drag on a segment edge can trim (ADR 030, ADR 052): on every edge, on the edges inside
 * one clip, or on none. The resize cursor of the edges reads it, so an edge shows that cursor only
 * when a drag on it can start a trim.
 */
export type TrimEdgeSpan =
  | { readonly kind: "all" }
  | { readonly kind: "none" }
  | {
      readonly kind: "clip";
      /** The PTS where the clip starts, on the axis of the lane. */
      readonly startPts: Pts;
      /** The PTS where the clip ends, or null when its extent is not known. */
      readonly endPts: Pts | null;
    };

const EVERY_EDGE: TrimEdgeSpan = Object.freeze({ kind: "all" });
const NO_EDGE: TrimEdgeSpan = Object.freeze({ kind: "none" });

/** The inputs of `resolveTrimEdgeSpan`. */
export interface TrimEdgeSpanInput {
  /**
   * True on the exact frame grid of the one source, or of a sequence whose clips share one grid,
   * while a precise seek is possible (`resolveTrimGridRate` of the probe of the lane).
   */
  readonly hasLaneGrid: boolean;
  /** True while a precise seek is possible. */
  readonly canUsePreciseSeek: boolean;
  readonly isDecodeStalled: boolean;
  /** The sequence while it has several clips (`TrimSequence`), or null. */
  readonly sequence: TrimSequence | null;
}

/**
 * Resolves where a drag can trim (`TrimEdgeSpan`):
 *
 * - Nowhere during a decode stall, as the trim does not start then.
 * - On every edge on the exact grid of the lane.
 * - On a sequence whose clips share no grid, on the edges inside the clip on screen, while that
 *   clip has an exact frame grid (`planClipTrimStart`). An edge is inside it by the rule of the
 *   trim: the In, and the last frame of the segment for the Out (`canTrimEdgeOf`).
 * - Nowhere else.
 */
export function resolveTrimEdgeSpan(input: TrimEdgeSpanInput): TrimEdgeSpan {
  if (input.isDecodeStalled) {
    return NO_EDGE;
  }
  if (input.hasLaneGrid) {
    return EVERY_EDGE;
  }
  const sequence = input.sequence;
  if (
    !input.canUsePreciseSeek ||
    sequence === null ||
    sequence.attachedClipId === null
  ) {
    return NO_EDGE;
  }
  const clip = sequence.virtual.clips.find(
    (entry) => entry.clipId === sequence.attachedClipId,
  );
  const probe = clip === undefined ? undefined : sequence.sources[clip.sourceId]?.probe;
  // The fixed facts that `planClipTrimStart` needs, so the cursor promises no trim it refuses.
  if (
    clip === undefined ||
    probe === undefined ||
    clip.rangeStart === null ||
    !probe.videoStartPts ||
    !isPtsString(probe.videoStartPts) ||
    resolveTrimGridRate(probe) === null
  ) {
    return NO_EDGE;
  }
  const start = ptsToBigInt(sequence.virtual.originPts) + clip.startTicks;
  const startPts = ptsOrNull(start);
  const endPts =
    clip.durationTicks === null ? null : ptsOrNull(start + clip.durationTicks);
  if (startPts === null || (clip.durationTicks !== null && endPts === null)) {
    return NO_EDGE;
  }
  return { kind: "clip", startPts, endPts };
}

/**
 * True when a drag on edge `edge` of `segment` can start a trim, by `span`. Inside a clip span, the
 * In edge counts by the In, and the Out edge by the last frame of the segment, one tick before the
 * Out, as `edgeClipOf` finds the clip of a trim. So an Out on the junction at the end of the clip
 * counts, and an Out on the junction at its start does not.
 */
export function canTrimEdgeOf(
  span: TrimEdgeSpan,
  segment: Pick<Segment, "inPts" | "outPts">,
  edge: SegmentEdge,
): boolean {
  if (span.kind !== "clip") {
    return span.kind === "all";
  }
  const boundary = edge === "in" ? segment.inPts : segment.outPts;
  if (!isPtsString(boundary)) {
    return false;
  }
  const value = ptsToBigInt(boundary) - (edge === "in" ? 0n : 1n);
  return (
    value >= ptsToBigInt(span.startPts) &&
    (span.endPts === null || value < ptsToBigInt(span.endPts))
  );
}

/**
 * True while the playback lets the trim commit: the calibration is ready, the element is ready, and
 * the playback source is the one of the start. A lost calibration or a new source drops the
 * trim with no change (ADR 030).
 *
 * A cold switch of the sequence keeps the trim current (`switching`, ADR 030 note of
 * 2026-10-28). The attach of the next clip resets its element and its calibration, and the trim
 * stays current through the whole switch. A switch ends when the calibration settles, or at a
 * playback error, so a calibration that becomes unavailable, or an error, still drops the trim.
 */
export function isTrimCurrent(
  trim: SegmentTrim,
  playback: SegmentTrimPlayback,
): boolean {
  return (
    playback.attachedSourceRevisionKey === trim.sourceRevisionKey &&
    ((playback.calibrationStatus === "ready" && playback.isReady) ||
      playback.switching === true)
  );
}

/**
 * True while each clip that the sequence had at the start of the trim has the same place on `virtual`, the axis
 * now (ADR 030). On another place, a PTS of the start can name another time, and the range of the trim can be
 * wrong. More clips can join behind them. True for a trim that started with one clip: a second clip gives the
 * playback another revision key (`isTrimCurrent`).
 */
export function areClipsInPlace(
  trim: SegmentTrim,
  virtual: VirtualTimeline | null,
): boolean {
  return (
    trim.axis === null || (virtual !== null && keepsClipPlaces(trim.axis, virtual))
  );
}

/**
 * The range of the seek targets of a trim, as the bounds of `isWithinTrimLimit`. A null bound is
 * open.
 *
 * - The In edge: from `minPts`, the start of the clip of a clip grid, to the limit, and on a clip
 *   grid no later than `maxPts`, the start of the last frame of the clip.
 * - The Out edge: from the limit, and on a clip grid no earlier than `minPts`, to `maxPts`, the
 *   start of the last frame.
 *
 * In an audio source, the two bounds are the places of `audioTrimRange`.
 */
function trimRange(trim: SegmentTrim): {
  readonly lower: Pts | null;
  readonly upper: Pts | null;
} {
  const min = trim.minPts ?? null;
  const later = (a: Pts, b: Pts | null): Pts =>
    b !== null && ptsToBigInt(b) > ptsToBigInt(a) ? b : a;
  const earlier = (a: Pts, b: Pts | null): Pts =>
    b !== null && ptsToBigInt(b) < ptsToBigInt(a) ? b : a;
  if (trim.edge === "in") {
    // The one source and an audio source keep no cap for the In: `maxPts` is null there.
    return { lower: min, upper: earlier(trim.limitPts, trim.maxPts) };
  }
  return { lower: later(trim.limitPts, min), upper: trim.maxPts };
}

/**
 * True when a PTS is inside the range of the trim (`trimRange`): for the In edge at or before the
 * limit, and for the Out edge at or after the limit and at or before the last frame of the source.
 * On the grid of a clip, both edges also stay inside the clip.
 */
export function isWithinTrimLimit(trim: SegmentTrim, pts: Pts): boolean {
  if (!isPtsString(pts)) {
    return false;
  }
  const value = ptsToBigInt(pts);
  const { lower, upper } = trimRange(trim);
  return (
    (lower === null || value >= ptsToBigInt(lower)) &&
    (upper === null || value <= ptsToBigInt(upper))
  );
}

/** Moves a PTS into the range of the trim (`isWithinTrimLimit`). */
export function clampTrimPts(trim: SegmentTrim, pts: Pts): Pts {
  if (isWithinTrimLimit(trim, pts)) {
    return pts;
  }
  const { lower, upper } = trimRange(trim);
  if (upper !== null && ptsToBigInt(pts) > ptsToBigInt(upper)) {
    return upper;
  }
  return lower ?? trim.limitPts;
}

/** The inputs of `collectTrimSnapBoundaries`. */
export interface TrimSnapSource {
  readonly trim: SegmentTrim;
  /** The segments of the project, in project order. */
  readonly segments: readonly Segment[];
  readonly totalDurationSeconds: number | null;
}

/** The snap targets of a trim (`collectTrimSnapBoundaries`). */
export interface TrimSnapSet {
  /** The boundaries that the drag can snap to, for `planScrubSeek`. */
  readonly boundaries: readonly SnapBoundary[];
  /**
   * The PTS values of the stored boundaries, and for an Out in an audio source also the exact end of
   * that source.
   */
  readonly storedPts: ReadonlySet<string>;
  /**
   * The values of `storedPts`, the junctions, and the PTS of the playhead at the start when it was the frame
   * on screen. A snap to one of them gives a target with that PTS, and a release there waits for no frame.
   */
  readonly exactPts: ReadonlySet<string>;
  /** The PTS values of the junctions (`TrimTarget.atJunction`). */
  readonly junctionPts: ReadonlySet<string>;
}

/**
 * Returns the snap targets of a trim (ADR 030).
 *
 * - The other boundaries of the active source: the In and the Out of each valid segment of
 *   the source, except the edge that the trim moves. A PTS that another boundary shares, such
 *   as the Out of a neighbour after a split, stays. A release on one writes its stored PTS.
 * - The playhead at the start, as `resolveTrimStartPlayhead` gives it (`SegmentTrim.startPlayheadPts`).
 * - Each junction that the sequence had at the start (ADR 052). Its PTS is exact, so a release on it writes
 *   this PTS, unless the target keeps the Out (`keepOutAtEnd`). The store gives the boundary its one form
 *   (`trimSegmentEdge`). On the grid of a clip, the edge stays inside that clip, so only the two ends of the
 *   clip can be targets, and its end only for an Out that was there at the start.
 * - The exact end of an audio source, for an Out that was there at the start. The last step can start
 *   less than the snap distance in front of it. So with a stored boundary on that step and no snap at the
 *   end, a drag to the right would move the Out back.
 *
 * The pending In of the scrub snap (ADR 022) is not a target: the press selects the segment,
 * and a selection clears the pending In (ADR 007). A boundary outside the range of the trim is
 * left out, because no seek of the trim can reach it, and so is a boundary outside the source
 * extent (`buildSnapBoundaries`). The list is in time order and holds each PTS once.
 */
export function collectTrimSnapBoundaries(source: TrimSnapSource): TrimSnapSet {
  const { trim } = source;
  const total = source.totalDurationSeconds;
  if (typeof total !== "number") {
    return {
      boundaries: [],
      storedPts: new Set(),
      exactPts: new Set(),
      junctionPts: new Set(),
    };
  }

  const stored: Pts[] = [];
  for (const segment of source.segments) {
    if (
      segment.sourceId !== trim.sourceId ||
      !isPtsString(segment.inPts) ||
      !isPtsString(segment.outPts) ||
      !isValidSegmentRange(segment.inPts, segment.outPts)
    ) {
      continue;
    }
    const isTrimmed = segment.id === trim.segmentId;
    if (!(isTrimmed && trim.edge === "in")) {
      stored.push(segment.inPts);
    }
    if (!(isTrimmed && trim.edge === "out")) {
      stored.push(segment.outPts);
    }
  }
  if (trim.steps !== undefined && trim.edge === "out" && trim.endPts !== undefined) {
    // The range below leaves the end out for an Out that was not there.
    stored.push(trim.endPts);
  }
  const storedPts = new Set<string>(stored);
  const junctions = trim.axis === null ? [] : junctionPtsOf(trim.axis);
  const junctionPts = new Set<string>(junctions);
  const candidates = [...stored, ...junctions];
  const exactPts = new Set<string>(candidates);
  if (trim.startPlayheadPts !== null) {
    candidates.push(trim.startPlayheadPts);
    if (trim.startPlayheadIsFrame) {
      exactPts.add(trim.startPlayheadPts);
    }
  }
  const boundaries = buildSnapBoundaries(
    candidates,
    trim.videoStartPts,
    trim.videoTimeBase,
    total,
  ).filter((boundary) => isWithinTrimLimit(trim, boundary.pts));
  return { boundaries, storedPts, exactPts, junctionPts };
}

/**
 * Returns a memoized `collectTrimSnapBoundaries`. It builds the list again only when a field
 * of its input changes identity, as `createSnapBoundaryCache` does, so a drag builds it once
 * and not once for each sample.
 */
export function createTrimSnapBoundaryCache(): (source: TrimSnapSource) => TrimSnapSet {
  let lastSource: TrimSnapSource | null = null;
  let lastSnaps: TrimSnapSet = {
    boundaries: [],
    storedPts: new Set(),
    exactPts: new Set(),
    junctionPts: new Set(),
  };
  return (source) => {
    if (
      lastSource === null ||
      lastSource.trim !== source.trim ||
      lastSource.segments !== source.segments ||
      lastSource.totalDurationSeconds !== source.totalDurationSeconds
    ) {
      lastSnaps = collectTrimSnapBoundaries(source);
      lastSource = source;
    }
    return lastSnaps;
  };
}

/** The target of one sample of a trim. */
export interface TrimTarget {
  /**
   * The place of the edge, unless `keepsOut` is true. The seek of the sample goes there too, except at the
   * end of the clip of a clip grid or of an audio source: there it goes to the tick in front of the end
   * (`trimScrubPts`).
   */
  readonly pts: Pts;
  /**
   * The boundary that the sample snapped to, or null for a target from the pointer position or
   * from the range of the trim.
   */
  readonly snap: SnapBoundary | null;
  /**
   * True when a release on this target writes at once, and waits for no frame. It writes the PTS of the
   * target, or with `keepsOut` the stored Out. This holds for:
   *
   * - a snap to a stored boundary, to a junction, or to the frame that was on screen at the start
   *   (`TrimSnapSet.exactPts`);
   * - the end of the clip of a clip grid, and the exact end of an audio source;
   * - each step of an audio source (ADR 109).
   */
  readonly writesAtOnce: boolean;
  /**
   * True for a snap to a junction (ADR 052). The release then does not seek to the middle of a nominal
   * frame: when the later clip has only one frame, that middle can be in the clip after it, and the
   * boundary has no place there. Absent means false.
   */
  readonly atJunction?: boolean;
  /**
   * True when a release on this target leaves the Out where it was at the start, and not at `pts`
   * (`keepOutAtEnd`). Absent means false.
   */
  readonly keepsOut?: boolean;
}

/**
 * The seek target of one sample of a trim, from the seek plan of the sample
 * (`planScrubSeek`), or null for no seek.
 *
 * A trim seeks only to a PTS: it needs a ready calibration, so a request in seconds on the
 * approximate clock is no target. A snap keeps the PTS of its boundary, which
 * `collectTrimSnapBoundaries` already keeps inside the range of the trim. A target from the
 * pointer position is clamped to that range (ADR 030), and it then has no snap.
 *
 * In an audio source, each target that is no stored boundary, no junction and no frame on screen becomes the
 * PTS of its step. A release writes it at once, because the player reports this PTS for the seek (ADR 109).
 */
export function resolveTrimTarget(
  trim: SegmentTrim,
  request: ScrubSeekRequest | null,
  snap: SnapBoundary | null,
  snaps: TrimSnapSet,
): TrimTarget | null {
  if (request === null || request.kind !== "pts" || !isPtsString(request.pts)) {
    return null;
  }
  if (
    snap !== null &&
    snap.pts === request.pts &&
    isWithinTrimLimit(trim, snap.pts) &&
    (trim.steps === undefined || snaps.exactPts.has(snap.pts))
  ) {
    return {
      pts: snap.pts,
      snap,
      writesAtOnce: snaps.exactPts.has(snap.pts) || isClipEndPts(trim, snap.pts),
      ...(snaps.junctionPts.has(snap.pts) ? { atJunction: true } : {}),
    };
  }
  // The junction at the end of a clip is no frame of the clip, so no frame can commit it. It is
  // the canonical Out there, so a release writes it at once (`planClipTrimStart`). The same holds
  // for the exact end of an audio source.
  const pts = clampTrimPts(trim, request.pts);
  if (isClipEndPts(trim, pts)) {
    return { pts, snap: null, writesAtOnce: true };
  }
  if (trim.steps === undefined) {
    return { pts, snap: null, writesAtOnce: false };
  }
  // The bounds of the range are places of the edge, so the step stays inside it.
  const step = audioStepOf(trim.steps, ptsToBigInt(pts));
  const stepPts = ptsFromBigInt(audioStepPts(trim.steps, step));
  return {
    pts: stepPts,
    snap: snap !== null && snap.pts === stepPts ? snap : null,
    writesAtOnce: true,
  };
}

/** The inputs of `keepOutAtEnd`. */
export interface KeepOutAtEndInput {
  readonly trim: SegmentTrim;
  /** The target of the sample (`resolveTrimTarget`). */
  readonly target: TrimTarget | null;
  /** The boundary that the sample snapped to, or null (`planScrubSeek`). */
  readonly snap: SnapBoundary | null;
  readonly snaps: TrimSnapSet;
  readonly laneWidthPx: number;
  readonly totalDurationSeconds: number | null;
}

/**
 * How much larger than the snap distance the distance in `keepOutAtEnd` can be, in pixels. It covers the
 * rounding of the calculation, so a distance of exactly the snap distance is always small enough.
 */
const KEEP_OUT_ROUNDING_PX = 1e-6;

/**
 * The target of a sample, with `keepsOut` when the drag brings the Out back to the end of its clip (ADR 030).
 *
 * Play Segment usually rests on the last frame of the segment. When the segment ends with its clip, that
 * is the last frame of the clip, and the playhead there can be a snap target of the next trim. When the lane
 * shows the whole of a long video, one frame is much narrower than one pixel. So a release on that playhead
 * would cut the last frame, and the user could not see it. The release leaves the Out where it is when all
 * of these are true:
 *
 * - The trim started at the end of the clip (`SegmentTrim.startsAtEnd`).
 * - The sample snapped to the playhead of that start (`SegmentTrim.startPlayheadPts`), and no stored boundary
 *   has this PTS.
 * - The distance from this PTS to the end is not larger than the snap distance plus `KEEP_OUT_ROUNDING_PX`.
 *   The width of the lane and the duration of the ruler convert it to pixels. When it is larger, the release
 *   is the one of each other snap.
 *
 * `keepsOut` changes the boundary that the release writes, and the edge of the preview. The snap, its
 * indicator and each seek stay those of a snap to the playhead.
 */
export function keepOutAtEnd(input: KeepOutAtEndInput): TrimTarget | null {
  const { trim, target, snap, snaps, laneWidthPx, totalDurationSeconds } = input;
  if (
    target === null ||
    snap === null ||
    totalDurationSeconds === null ||
    trim.startsAtEnd !== true ||
    snap.pts !== trim.startPlayheadPts ||
    snaps.storedPts.has(snap.pts)
  ) {
    return target;
  }
  const seconds = ptsElapsedSeconds(trim.originalPts, snap.pts, trim.videoTimeBase);
  if (seconds === null) {
    return target;
  }
  const distancePx = (seconds / totalDurationSeconds) * laneWidthPx;
  return distancePx <= SCRUB_SNAP_THRESHOLD_PX + KEEP_OUT_ROUNDING_PX
    ? { ...target, keepsOut: true }
    : target;
}

/**
 * The PTS that the scrub of a sample seeks to. It is the target, except for the junction at the
 * end of the clip of a clip grid: the sequence gives that junction to the next clip, and a seek
 * there would attach the next clip and end the trim. The scrub then seeks to the last tick of the
 * clip, which shows its last frame. The target keeps the junction, which the release writes. The
 * exact end of an audio source takes the same seek.
 */
export function trimScrubPts(trim: SegmentTrim, target: TrimTarget): Pts {
  const end = trimEndPts(trim);
  if (end === null || ptsToBigInt(target.pts) < ptsToBigInt(end)) {
    return target.pts;
  }
  return ptsOrNull(ptsToBigInt(end) - 1n) ?? target.pts;
}

/**
 * How far in front of its target a sample of an audio source draws the playhead, in seconds: one tick
 * of the source at the exact end, where the scrub goes to the last tick (`trimScrubPts`), and 0 at each
 * other target. The snap indicator reads it (`resolveSnapIndicatorRatio`). It is 0 for a video, so
 * its indicator shows only while the playhead is on the boundary itself.
 */
export function trimScrubLeadSeconds(
  trim: SegmentTrim,
  target: TrimTarget | null,
): number {
  if (
    trim.steps === undefined ||
    target === null ||
    trimScrubPts(trim, target) === target.pts
  ) {
    return 0;
  }
  const { n, d } = trim.steps.timeBase;
  return n / d;
}

/** The place of a sample of a trim: the pointer, and the lane, its view and its extent at that time. */
export type TrimSamplePlace = Pick<
  ScrubSeekPlanInput,
  "pointerX" | "lane" | "container" | "totalDurationSeconds"
>;

/** A sample of a trim: its place, and the target that it gave. */
export interface TrimSample extends TrimSamplePlace {
  readonly target: TrimTarget | null;
}

/**
 * The PTS of the playhead after the scrub seek of a target, or null when a sequence has no clip range
 * there. A sequence sends that seek to the tick of the clip that holds the place
 * (`SequencePlaybackState.seekToPts`). The ticks of its axis can be finer than those of the clip, for example
 * when the clips have different time bases. The tick of the clip can then start in front of the place.
 *
 * @param virtual The axis of a sequence of several clips, or null for one clip.
 */
function drawnScrubPts(
  trim: SegmentTrim,
  target: TrimTarget,
  virtual: VirtualTimeline | null,
): Pts | null {
  const place = trimScrubPts(trim, target);
  if (virtual === null) {
    return place;
  }
  const clip = clipAtVirtualPts(virtual, place);
  const tick = clip === null ? null : nearestSourcePts(virtual, clip, place);
  return clip === null || tick === null
    ? null
    : toVirtualPts(virtual, { clipId: clip.clipId, pts: tick });
}

/**
 * The target that the final sample of a trim takes from the sample before it, or null when the place of the
 * pointer counts, as in each other sample (ADR 030).
 *
 * A zoom, a resize or a pan by the user can move the lane while the pointer rests. None of them takes a
 * sample, so the playhead and the preview stay at their time. The pointer can then be at another time of the
 * lane, which the preview did not show. The final sample takes the target of the sample before it when all of
 * these are true:
 *
 * - The lane or its view is not the same as in that sample. When both are the same, the pointer always
 *   counts.
 * - The extent of the lane is the same as in that sample. In a shorter extent, the target could be behind
 *   the end.
 * - The pointer is less than the drag threshold (`SCRUB_MOVE_THRESHOLD_PX`) to the left or to the right of
 *   its place in that sample.
 * - The preview still shows that target. The preview of a video follows the playhead, so a step key can move
 *   it away from the target, and it can be at another place while another clip loads. For an audio source, and
 *   for a target that keeps the Out, the edge of the preview is the boundary that the target writes, at each
 *   place of the playhead (`TrimPreviewEdges.targetPts`).
 *
 * @param last The sample before in the same drag, or null.
 * @param now The place of the final sample.
 * @param displayedElapsedSeconds The time that the playhead shows (`getDisplayedElapsedSeconds`).
 * @param virtual The axis of a sequence of several clips, or null for one clip.
 */
export function shownTrimTarget(
  trim: SegmentTrim,
  last: TrimSample | null,
  now: TrimSamplePlace,
  displayedElapsedSeconds: number,
  virtual: VirtualTimeline | null,
): TrimTarget | null {
  if (last === null || last.target === null) {
    return null;
  }
  const isLaneSame =
    now.lane.left === last.lane.left &&
    now.lane.width === last.lane.width &&
    now.container?.left === last.container?.left &&
    now.container?.right === last.container?.right;
  if (
    isLaneSame ||
    now.totalDurationSeconds !== last.totalDurationSeconds ||
    Math.abs(now.pointerX - last.pointerX) >= SCRUB_MOVE_THRESHOLD_PX
  ) {
    return null;
  }
  const { target } = last;
  if (trim.steps !== undefined || target.keepsOut === true) {
    return target;
  }
  const drawnPts = drawnScrubPts(trim, target, virtual);
  const drawnAt =
    drawnPts === null
      ? null
      : ptsElapsedSeconds(drawnPts, trim.videoStartPts, trim.videoTimeBase);
  return drawnAt !== null &&
    Math.abs(displayedElapsedSeconds - drawnAt) < DRAWN_TOLERANCE_SECONDS
    ? target
    : null;
}

/**
 * The nominal frame of a release target, kept inside the range of the trim: for the In edge, a
 * frame before the frame of the Out, and for the Out edge, a frame after the frame of the In and
 * no later than the last frame of the source. The stored boundaries are frame starts, so their
 * nearest frame is their own frame.
 *
 * On the grid of a clip, the In edge also stops at the last frame of the clip. The In of an Out
 * edge can lie in an earlier clip, before frame 0 of the grid, and it then sets no bound inside
 * the clip.
 */
function releaseFrameIndex(trim: SegmentTrim, target: Pts): bigint | null {
  const index = trimFrameIndexOf(trim, target);
  const fixed = trimNearestFrameIndexOf(trim, trim.fixedPts);
  if (index === null) {
    return null;
  }
  const last = trim.lastFrameIndex;
  if (trim.edge === "in") {
    if (fixed === null) {
      return null;
    }
    const capped =
      trim.clip !== undefined && last !== null && index > last ? last : index;
    return capped < fixed ? capped : fixed - 1n;
  }
  const capped = last !== null && index > last ? last : index;
  if (fixed === null) {
    return trim.clip === undefined ? null : capped;
  }
  return capped > fixed ? capped : fixed + 1n;
}

/**
 * A seek that a trim sends: `seekToPts` to a PTS, or `seekToFrameIndex` to a nominal frame of
 * the grid. `seekToFrameIndex` aims at the middle of the frame and shows the nominal start of
 * the frame as the display target, so the playhead and the preview edge do not move when the
 * frame arrives, and the browser shows that frame and not the one before it (ADR 022).
 */
export type TrimSeek =
  | { readonly kind: "pts"; readonly pts: Pts }
  | { readonly kind: "frame"; readonly frameIndex: bigint };

/** What the release of a trim does (`planTrimRelease`). */
export type TrimReleasePlan =
  /** The trim makes no change. */
  | { readonly kind: "drop" }
  /** Write `pts` at once. `seek` is the seek to send, or null when none is needed. */
  | { readonly kind: "write"; readonly pts: Pts; readonly seek: TrimSeek | null }
  /**
   * Seek to nominal frame `frameIndex`, then wait for a presented frame that rounds to it
   * (`resolveTrimAwait`).
   */
  | { readonly kind: "wait"; readonly frameIndex: bigint };

const DROP: { readonly kind: "drop" } = Object.freeze({ kind: "drop" });

/**
 * True when the frame on screen rounds to nominal frame `frameIndex` and no seek is pending, so
 * a seek to that frame is not needed, and could bring no frame callback (ADR 022).
 */
function isFrameOnScreen(
  trim: SegmentTrim,
  playback: SegmentTrimPlayback,
  frameIndex: bigint,
): boolean {
  const frame = playback.presentedFrame;
  return (
    frame !== null &&
    playback.seekTargetSeconds === null &&
    isClipFramePts(trim, frame.inferredSourcePts) &&
    trimNearestFrameIndexOf(trim, frame.inferredSourcePts) === frameIndex
  );
}

/**
 * Plans the release of a trim (ADR 030). The playback state is the one before the release
 * sends any seek.
 *
 * - A trim that can no longer commit (`isTrimCurrent`), or a release with no target, makes no
 *   change.
 * - A snap to a stored boundary, or to the frame that was on screen at the start, writes its PTS
 *   at once. The release seeks to its frame with `seekToFrameIndex`, unless that frame is
 *   already on screen with no seek pending. In an audio source, every target writes its PTS at once.
 *   The seek goes to that PTS, and for the exact end to the last tick.
 * - A snap to a junction writes its PTS at once too, also where a stored boundary is. The seek goes to that
 *   PTS (`TrimTarget.atJunction`), unless a frame with that PTS is on screen with no seek pending. At the
 *   end of the clip of a clip grid, it goes to the last tick of that clip (`trimScrubPts`), unless the last
 *   frame is on screen with no seek pending.
 * - A target that keeps the Out (`keepOutAtEnd`) takes the same seek, but the release writes the stored Out
 *   again, which changes nothing.
 * - Otherwise the target names nominal frame J, the frame that contains it (ADR 028), kept
 *   inside the range of the trim. When the frame on screen rounds to J, its PTS is written at
 *   once. A pending seek, such as the scrub seek of the drag, still gets the seek to frame J, so
 *   the drag does not end on another frame (ADR 022). When the frame on screen is not frame J,
 *   the release seeks to frame J and waits for a frame that rounds to J.
 */
export function planTrimRelease(
  trim: SegmentTrim,
  target: TrimTarget | null,
  playback: SegmentTrimPlayback,
): TrimReleasePlan {
  if (target === null || !isTrimCurrent(trim, playback)) {
    return DROP;
  }
  if (target.writesAtOnce) {
    const pts = target.pts;
    const frameIndex = trimNearestFrameIndexOf(trim, pts);
    let seek: TrimSeek | null;
    if (isClipEndPts(trim, pts)) {
      // The junction at the end of the clip of a clip grid starts the next clip, and a seek there
      // would attach that clip. The drag ends with the exact seek of ADR 022 to the last tick of
      // the clip instead (`trimScrubPts`), which shows its last frame. No seek runs only while
      // that frame is on screen with no seek pending.
      const last = trim.lastFrameIndex;
      seek =
        last !== null && isFrameOnScreen(trim, playback, last)
          ? null
          : { kind: "pts", pts: trimScrubPts(trim, target) };
    } else if (isTargetOnScreen(playback, pts)) {
      seek = null;
    } else if (
      trim.steps !== undefined ||
      target.atJunction === true ||
      frameIndex === null ||
      !isClipFramePts(trim, pts)
    ) {
      // A value outside the clip of a clip grid is no frame of that grid. The seek goes to its
      // PTS, and the sequence finds its clip. An audio source has a place at each PTS. A junction is
      // the start of its later clip (`TrimTarget.atJunction`).
      seek = { kind: "pts", pts };
    } else {
      seek = isFrameOnScreen(trim, playback, frameIndex)
        ? null
        : { kind: "frame", frameIndex };
    }
    return {
      kind: "write",
      pts: target.keepsOut === true ? trim.originalPts : pts,
      seek,
    };
  }
  const frameIndex = releaseFrameIndex(trim, target.pts);
  if (frameIndex === null || frameIndex < 0n) {
    return DROP;
  }
  const frame = playback.presentedFrame;
  if (
    frame !== null &&
    isClipFramePts(trim, frame.inferredSourcePts) &&
    trimNearestFrameIndexOf(trim, frame.inferredSourcePts) === frameIndex
  ) {
    return {
      kind: "write",
      pts: frame.inferredSourcePts,
      seek: playback.seekTargetSeconds === null ? null : { kind: "frame", frameIndex },
    };
  }
  return { kind: "wait", frameIndex };
}

/** A released trim that waits for a frame of its target frame. */
export interface TrimAwait {
  readonly trim: SegmentTrim;
  /** Nominal frame J of the release. */
  readonly frameIndex: bigint;
  /**
   * The display target that the seek of the release left in the store. A later request sets
   * another one, and the trim is then dropped.
   */
  readonly awaitedTargetSeconds: number | null;
  /**
   * True when the release came during a cold switch of the sequence (ADR 052). The seek of the
   * release can then set its display target only after the attach or the calibration, so until
   * the switch ends a change of the target does not drop the trim (`rebaseTrimAwait`). Absent
   * means false.
   */
  readonly duringSwitch?: boolean;
}

/**
 * Starts the wait of a released trim, from the playback state just after the seek of the
 * release, or returns null when it cannot wait.
 */
export function beginTrimAwait(
  trim: SegmentTrim,
  plan: Extract<TrimReleasePlan, { kind: "wait" }>,
  after: SegmentTrimPlayback,
): TrimAwait | null {
  if (!isTrimCurrent(trim, after) || after.isPlaying) {
    return null;
  }
  return {
    trim,
    frameIndex: plan.frameIndex,
    awaitedTargetSeconds: after.seekTargetSeconds,
    ...(after.switching === true ? { duringSwitch: true } : {}),
  };
}

/** What a waiting trim does for one playback state (`resolveTrimAwait`). */
export type TrimAwaitDecision =
  /** A frame commits the trim: write `pts`, the PTS of `presentedFrame`. */
  | { readonly kind: "write"; readonly pts: Pts }
  /** Keep waiting. */
  | { readonly kind: "wait" }
  /** The trim makes no change. */
  | { readonly kind: "drop" };

/**
 * Decides a waiting trim for one playback state (ADR 030). The session asks it once just after
 * the seek of the release, and again for each later state, so each frame callback checks the
 * frame on screen once more.
 *
 * - A lost calibration, an element that is not ready, a new source, or a playback that started
 *   drops the trim.
 * - A frame on screen that rounds to frame J commits, also while the display target is still
 *   set, and whichever callback put it there: the frame of the release seek, or a late callback
 *   of the drag that arrives out of order. On the exact grid a frame of index J is frame J, so
 *   its PTS is the frame that the user chose. A frame of any other index never commits: a late
 *   callback for a frame that the element composited before the seek completed, such as a
 *   keyframe of the scrub, is not that frame.
 * - A display target that changed to another value means that a later request replaced the
 *   seek of the release, so the trim is dropped. A target that cleared keeps the wait: the store
 *   can clear it on the late callback of another frame. After a release during a cold switch
 *   (`TrimAwait.duringSwitch`), the rule waits for the end of the switch, because the seek of the
 *   release can set its target only then (`rebaseTrimAwait`). A frame of index J is still frame
 *   J, and the bound still holds.
 * - Any other state keeps the wait. The session bounds it at `TRIM_FRAME_WAIT_MS` of visible
 *   time from the release, and the timeline then says that the trim was not applied.
 */
export function resolveTrimAwait(
  awaiting: TrimAwait,
  playback: SegmentTrimPlayback,
): TrimAwaitDecision {
  if (!isTrimCurrent(awaiting.trim, playback) || playback.isPlaying) {
    return DROP;
  }
  const frame = playback.presentedFrame;
  if (
    frame !== null &&
    isClipFramePts(awaiting.trim, frame.inferredSourcePts) &&
    trimNearestFrameIndexOf(awaiting.trim, frame.inferredSourcePts) ===
      awaiting.frameIndex
  ) {
    return { kind: "write", pts: frame.inferredSourcePts };
  }
  if (
    awaiting.duringSwitch !== true &&
    playback.seekTargetSeconds !== null &&
    playback.seekTargetSeconds !== awaiting.awaitedTargetSeconds
  ) {
    return DROP;
  }
  return WAIT;
}

const WAIT: { readonly kind: "wait" } = Object.freeze({ kind: "wait" });

/**
 * The wait of a trim that the release began during a cold switch, after one more playback state.
 * Once the switch has ended and the seek of the release has set its display target, that target
 * becomes the awaited one, and the rule of a later request applies again (`resolveTrimAwait`).
 * Every other wait stays as it is.
 */
export function rebaseTrimAwait(
  awaiting: TrimAwait,
  playback: SegmentTrimPlayback,
): TrimAwait {
  if (
    awaiting.duringSwitch !== true ||
    playback.switching === true ||
    playback.seekTargetSeconds === null
  ) {
    return awaiting;
  }
  return {
    trim: awaiting.trim,
    frameIndex: awaiting.frameIndex,
    awaitedTargetSeconds: playback.seekTargetSeconds,
  };
}

/**
 * True when the stored segment still holds the boundaries of the start of the trim, so a write
 * from the trim keeps its meaning (ADR 030). An edit during the trim, such as an undo, can move
 * or remove the segment, and the limit and the preview of the trim would then be stale. The
 * write must also keep `inPts < outPts` (ADR 002).
 */
export function canCommitTrim(
  trim: SegmentTrim,
  segments: readonly Segment[],
  sourceId: string | null,
  pts: Pts,
): boolean {
  if (sourceId !== trim.sourceId || !isPtsString(pts)) {
    return false;
  }
  const current = findCurrentSegment(segments, trim.segmentId, sourceId);
  if (current === null) {
    return false;
  }
  const { inPts, outPts } = current.segment;
  const [original, fixed] = trim.edge === "in" ? [inPts, outPts] : [outPts, inPts];
  if (original !== trim.originalPts || fixed !== trim.fixedPts) {
    return false;
  }
  return trim.edge === "in"
    ? isValidSegmentRange(pts, outPts)
    : isValidSegmentRange(inPts, pts);
}

/** True when `pts` lies in the clip of a clip grid, from its start to before its end. */
function isInsideClip(clip: TrimClipGrid, pts: Pts): boolean {
  const value = ptsToBigInt(pts);
  return (
    value >= ptsToBigInt(clip.startPts) &&
    (clip.endPts === null || value < ptsToBigInt(clip.endPts))
  );
}

/**
 * True when a presented frame can be a frame of the grid of the trim. On the grid of a clip, only a
 * frame inside the clip can. A frame of the next clip can round to the last frame of the grid,
 * because the first frames of the next clip lie within half a frame of its end.
 */
function isClipFramePts(trim: SegmentTrim, pts: Pts): boolean {
  return trim.clip === undefined || (isPtsString(pts) && isInsideClip(trim.clip, pts));
}

/**
 * The end that an Out can have and no frame has: the junction at the end of the clip of a clip grid
 * (`planClipTrimStart`), or the exact end of an audio source. Null when there is none.
 */
function trimEndPts(trim: SegmentTrim): Pts | null {
  return trim.clip?.endPts ?? trim.endPts ?? null;
}

/** True when `pts` is the end of `trimEndPts`. */
function isClipEndPts(trim: SegmentTrim, pts: Pts): boolean {
  const end = trimEndPts(trim);
  return (
    trim.edge === "out" &&
    end !== null &&
    isPtsString(pts) &&
    ptsToBigInt(pts) === ptsToBigInt(end)
  );
}

/**
 * The seek of `Escape` during a trim: back to where the playhead was drawn at the start
 * (ADR 030), or null for no seek.
 *
 * The seek goes to the nominal frame of that position (`seekToFrameIndex`), as the release does:
 * the frame of the frame on screen, or the ADR 028 frame of a drawn position. The playhead then
 * shows the nominal start of that frame, which is where a pending grid step drew it. No seek
 * runs when the start has no PTS, when the trim can no longer seek exactly, or when that frame is
 * still on screen with no seek pending, because a seek onto the frame on screen could bring no
 * frame callback (ADR 022).
 */
export function planTrimCancel(
  trim: SegmentTrim,
  playback: SegmentTrimPlayback,
): TrimSeek | null {
  const pts = trim.startPlayheadPts;
  if (
    pts === null ||
    !isTrimCurrent(trim, playback) ||
    isTargetOnScreen(playback, pts)
  ) {
    return null;
  }
  // A playhead outside the clip of a clip grid has no frame on that grid. The seek then goes to
  // its PTS, and the sequence finds its clip.
  if (trim.clip !== undefined && !isInsideClip(trim.clip, pts)) {
    return { kind: "pts", pts };
  }
  const frameIndex = trim.startPlayheadIsFrame
    ? trimNearestFrameIndexOf(trim, pts)
    : trimFrameIndexOf(trim, pts);
  if (frameIndex === null) {
    return { kind: "pts", pts };
  }
  return isFrameOnScreen(trim, playback, frameIndex)
    ? null
    : { kind: "frame", frameIndex };
}

/** The box of the trim preview, in percent of the lane, as `calculateSegmentLayout` gives it. */
export interface TrimPreviewLayout {
  readonly leftPercent: number;
  readonly widthPercent: number;
  readonly left: string;
  readonly width: string;
}

/** The two edges of the preview of a trim (`calculateTrimPreviewLayout`). */
export interface TrimPreviewEdges {
  /** The edge that the trim moves. */
  readonly edge: SegmentEdge;
  /** The stored boundary of the other edge, which the preview holds still. */
  readonly fixedPts: Pts;
  /**
   * The boundary that a release at the last sample writes, in an audio source (ADR 109), and for a target
   * that keeps the Out (`keepOutAtEnd`). Null for each other target of a video, whose release can write
   * another frame than the target (`planTrimRelease`).
   */
  readonly targetPts: Pts | null;
}

/**
 * The box of the preview of a trimmed segment: from the fixed edge to the moving edge. It is display
 * only, and it never becomes an edit value.
 *
 * - Without `targetPts`, the moving edge is the displayed playhead position, which follows the display
 *   target of the seek (ADR 022, ADR 030). It uses the clamp and the expression of
 *   `calculatePlayheadLayout`, so it lies under the playhead.
 * - With `targetPts`, the moving edge is this PTS, and the place of the playhead does not count. The scrub of
 *   a drag that keeps the Out seeks to a place in front of that Out, and a step key or a failed window of the
 *   player can move the playhead while the pointer rests.
 *
 * Each edge stops at the ends of the ruler. Returns null when the time axis is not usable, or when the box
 * has no width.
 */
export function calculateTrimPreviewLayout(
  { edge, fixedPts, targetPts }: TrimPreviewEdges,
  displayedElapsedSeconds: number,
  videoStartPts: Pts | null | undefined,
  videoTimeBase: Rational | null | undefined,
  totalDurationSeconds: number | null | undefined,
): TrimPreviewLayout | null {
  if (
    !videoStartPts ||
    !videoTimeBase ||
    typeof totalDurationSeconds !== "number" ||
    !Number.isFinite(totalDurationSeconds) ||
    totalDurationSeconds <= 0
  ) {
    return null;
  }
  const fixedSeconds = ptsElapsedSeconds(fixedPts, videoStartPts, videoTimeBase);
  const movingSeconds =
    targetPts === null
      ? displayedElapsedSeconds
      : ptsElapsedSeconds(targetPts, videoStartPts, videoTimeBase);
  if (
    fixedSeconds === null ||
    movingSeconds === null ||
    !Number.isFinite(movingSeconds)
  ) {
    return null;
  }
  const clamp = (seconds: number) =>
    Math.max(0, Math.min(totalDurationSeconds, seconds));
  const fixedPercent = (clamp(fixedSeconds) / totalDurationSeconds) * 100;
  const movingPercent = (clamp(movingSeconds) / totalDurationSeconds) * 100;
  const leftPercent = edge === "in" ? movingPercent : fixedPercent;
  const rightPercent = edge === "in" ? fixedPercent : movingPercent;
  if (!(rightPercent > leftPercent)) {
    return null;
  }
  const widthPercent = rightPercent - leftPercent;
  return {
    leftPercent,
    widthPercent,
    left: `${leftPercent}%`,
    width: `${widthPercent}%`,
  };
}
