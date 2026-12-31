/**
 * The bounds of a frame step on the browser media timeline, and the frames that a step can reach
 * inside them (ADR 022, ADR 026).
 *
 * Every function here is pure. `frameStepTarget.ts` finds the target of a step with these rules,
 * and the store counts the steps of a deferred navigation with them.
 */

import { nominalFrameAt } from "@/features/media/audioSource";
import { I64_MAX, isPtsString, isTickCountString, ptsToMediaTime } from "@/lib/time";
import type { Pts, Rational } from "@/types/project";
import { extentLastFrameIndex, hasExactFrameGrid } from "./frameGrid";
import { NOMINAL_STEP_EDGE_TOLERANCE_SECONDS } from "./seekGeometry";
import type { PlaybackSource } from "./types";

/** The browser media timeline of the attached element, the axis of currentTime. */
export interface BrowserTimeline {
  /** The start of the timeline, which ADR 003 does not require to be 0. */
  readonly originSeconds: number;
  /** The duration that the element reports, or null when it reports none. */
  readonly durationSeconds: number | null;
}

/** The first and the last position that a frame step can go to, on the browser media timeline. */
export interface NominalStepBounds {
  readonly lower: number;
  readonly upper: number;
}

/**
 * The bounds of a nominal step, as positions on the browser media timeline, the axis of
 * currentTime, which ADR 003 does not require to start at 0.
 *
 * The lower bound is the start of that timeline, or the calibrated first frame when it lies
 * later, because no frame precedes the one videoStartPts names. A target below the start
 * would never equal the position the next press reads back, because the browser moves it to
 * the start, so each press would seek again.
 *
 * The probe prefers the duration of the video stream, which counts from the first video
 * frame, so the approximate duration goes on the lower bound. The element stops a seek at
 * its own duration, an end position that caps any overshoot of that sum and that can be
 * rounded to the clock of the web view. Clamp to it as seekApproximate does, so that the
 * element reports back exactly the clamp value and the edge check of the step fires on the
 * next step. Without either duration there is no upper bound.
 */
export function nominalStepBounds(
  source: PlaybackSource,
  calibratedOrigin: number | null,
  { originSeconds, durationSeconds }: BrowserTimeline,
): NominalStepBounds {
  const lower =
    calibratedOrigin === null
      ? originSeconds
      : Math.max(originSeconds, calibratedOrigin);
  const approximateDuration = source.approximateDurationSeconds;
  const approximateEnd =
    typeof approximateDuration === "number" &&
    Number.isFinite(approximateDuration) &&
    approximateDuration > 0
      ? lower + approximateDuration
      : Number.POSITIVE_INFINITY;
  const upper =
    durationSeconds === null
      ? approximateEnd
      : Math.min(approximateEnd, durationSeconds);
  return { lower, upper };
}

/** The frames that a step without a calibration can reach, and where they are. */
export interface UncalibratedStepGeometry extends NominalStepBounds {
  readonly fps: Rational;
  /** The position that the steps start from, inside the bounds. */
  readonly stepStart: number;
  /** The nominal frame that contains `stepStart`, counted from the lower bound. */
  readonly startFrame: number;
  /** The last frame that a step reaches, or infinity when nothing bounds the steps. */
  readonly lastFrame: number;
  /** True when the steps use the frame grid once a calibration holds (hasExactFrameGrid). */
  readonly onGrid: boolean;
}

/**
 * The frames that a step from `start` can reach while no calibration names the first frame, or
 * null when the start frame is not a safe integer.
 *
 * The frames are counted on the nominal grid from the lower bound of a step without a
 * calibration, the start of the browser media timeline, where ADR 003 expects the first frame.
 */
export function uncalibratedStepGeometry(
  source: PlaybackSource,
  fps: Rational,
  start: number,
  timeline: BrowserTimeline,
): UncalibratedStepGeometry | null {
  const { lower, upper } = nominalStepBounds(source, null, timeline);
  const stepStart = Math.max(Math.min(start, upper), lower);
  // The ADR 028 rule: the nominal frame that contains a position, rounded down after the
  // frame boundary margin, as the step on the grid names frames.
  const startFrame = nominalFrameAt(source, stepStart - lower, fps);
  // The frame that contains the end position is the last frame a step reaches: a step past
  // it clamps to the end, inside that same frame. With the extent in ticks, the last frame
  // of the extent comes first, as it bounds a step after the anchor
  // (startsAtLastFrameOfExtent): the frame that holds the end position by the margin is
  // then the frame after it, which does not exist.
  const endFrame = Number.isFinite(upper)
    ? nominalFrameAt(source, upper - lower, fps)
    : Number.POSITIVE_INFINITY;
  const extentLast = extentLastFrameIndex(source, fps);
  const lastFrame = Math.max(
    startFrame,
    extentLast === null ? endFrame : Math.min(endFrame, extentLast),
  );
  if (!Number.isSafeInteger(startFrame)) {
    return null;
  }
  return {
    fps,
    lower,
    upper,
    stepStart,
    startFrame,
    lastFrame,
    onGrid: hasExactFrameGrid(source),
  };
}

/**
 * True when a frame step starts at or after the last frame of the extent that
 * `videoDurationTicks` reports, on a calibrated source (ADR 026). frameStepMovesNothing reads it
 * for a forward step that the end position clamped, which then cannot show a later frame.
 *
 * - On the frame grid, the start frame is at or after the last nominal frame of the extent,
 *   `lastFrameIndexOfExtent`, the frame that End goes to.
 * - Off the grid, no frame boundary is known. The start position is at or after the media
 *   time of the last tick of the extent, the target of End. The frame that holds that tick
 *   holds every later position, so the step would show the same frame.
 *
 * False without a calibration or without a valid extent in ticks: the edge rule then keeps
 * its other tests only.
 *
 * @param startFrame The frame the step starts from on the grid, or null off the grid.
 * @param startPosition The position the step starts from on the browser media timeline.
 */
export function startsAtLastFrameOfExtent(
  source: PlaybackSource,
  fps: Rational,
  calibratedOrigin: number | null,
  startFrame: number | null,
  startPosition: number,
): boolean {
  const extent = source.videoDurationTicks;
  const startPts = source.videoStartPts;
  if (
    calibratedOrigin === null ||
    !isTickCountString(extent) ||
    startPts === null ||
    !isPtsString(startPts)
  ) {
    return false;
  }
  if (startFrame !== null) {
    const lastFrame = extentLastFrameIndex(source, fps);
    return lastFrame !== null && startFrame >= lastFrame;
  }
  const extentTicks = BigInt(extent);
  if (extentTicks < 1n) {
    return false;
  }
  const lastTick = BigInt(startPts) + extentTicks - 1n;
  if (lastTick > I64_MAX) {
    return false;
  }
  const lastTickTime = ptsToMediaTime(
    lastTick.toString() as Pts,
    startPts,
    calibratedOrigin,
    source.videoTimeBase,
  );
  return (
    lastTickTime !== null &&
    startPosition >= lastTickTime - NOMINAL_STEP_EDGE_TOLERANCE_SECONDS
  );
}
