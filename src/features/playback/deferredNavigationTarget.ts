/**
 * Where a navigation request goes that waits for the calibration anchor (ADR 003, ADR 022): the
 * frames that its steps reach, its display target while it waits, and the seek that it runs as
 * once the calibration settles.
 *
 * Every function here computes from the request and from the facts of the attachment, and it
 * changes nothing. `navigationRequests.ts` keeps the request, and `deferredNavigationRun.ts` runs
 * it.
 */

import { elapsedSecondsToPts, isPtsString, ptsElapsedSeconds } from "@/lib/time";
import { frameBoundaryMarginSeconds } from "@/lib/timecode";
import type { Pts } from "@/types/project";
import { getNominalFrameRate, hasExactFrameGrid } from "./frameGrid";
import {
  uncalibratedStepGeometry,
  type BrowserTimeline,
  type UncalibratedStepGeometry,
} from "./frameStepGeometry";
import { NOMINAL_STEP_EDGE_TOLERANCE_SECONDS } from "./seekGeometry";
import type { PlaybackMediaElement, PlaybackSource, PlaybackState } from "./types";

/**
 * A seek to a PTS. `displaySeconds` is the display target while the seek runs, in place of the
 * elapsed seconds of `pts`. Only the replacement of an element sets it (replacePreviewElement,
 * ADR 070): it sends the new element to the destination of a frame seek, the middle of the frame,
 * and the playhead keeps the nominal start of that frame, as during the frame seek itself.
 */
type PtsSeek = {
  readonly kind: "pts";
  readonly pts: Pts;
  readonly scrub: boolean;
  readonly displaySeconds?: number;
  /** The direction of the frame step that the seek shows (`SeekOptions.stepCue`). */
  readonly stepCue?: 1 | -1;
};

/**
 * The absolute seek of a navigation that the store deferred during calibration.
 * `keepBrowserTimeline` is the seek option of that name (see SeekOptions).
 */
export type DeferredSeek =
  | {
      readonly kind: "approximate";
      readonly seconds: number;
      readonly scrub: boolean;
      readonly keepBrowserTimeline: boolean;
    }
  | PtsSeek;

/**
 * The seek that a deferred seek runs as once the calibration settles: a PTS on the calibrated
 * mapping, or seconds from the start of the source on the approximate clock.
 */
export type SettledSeek =
  | { readonly kind: "approximate"; readonly seconds: number; readonly scrub: boolean }
  | PtsSeek;

/**
 * A navigation request that arrived while the calibration anchor was still open (ADR 003).
 *
 * The latest absolute seek replaces every earlier request, as a queued seek does (ADR 022).
 * Nominal steps add up instead: ADR 021 makes each key press one step, so three presses are a
 * step of three frames, and the latest press alone would drop two of them. The steps count
 * from the seek, or from the position the element holds when there is no seek.
 */
export interface DeferredNavigation {
  /** The latest absolute seek, or null when the steps count from the element position. */
  readonly seek: DeferredSeek | null;
  /** The net number of nominal frames of the steps after that seek. */
  readonly frames: number;
}

/** What the store has attached, at the moment that a request is placed on it. */
export interface NavigationAttachment {
  readonly source: PlaybackSource | null;
  readonly element: PlaybackMediaElement | null;
  /** The media time of videoStartPts (ADR 003), or null without a calibration. */
  readonly calibratedMediaTime: number | null;
  readonly timeline: BrowserTimeline;
}

/**
 * The position on the browser media timeline that seekApproximate moves the element to, or
 * null when there is none.
 *
 * The caller passes seconds elapsed from the start of the source, the axis the ruler and the
 * approximate clock both use, so the origin of the browser media timeline goes back on. The
 * element stops a seek at its own duration.
 */
export function approximateSeekTarget(
  seconds: number,
  { originSeconds, durationSeconds }: BrowserTimeline,
): number | null {
  let target = seconds + originSeconds;
  if (durationSeconds !== null) {
    target = Math.min(target, durationSeconds);
  }
  return Number.isFinite(target) && target >= 0 ? target : null;
}

/**
 * The frames that the steps of a deferred navigation can reach, and where they are, or null
 * when the source gives no step.
 *
 * The anchor is not known yet, so the frames are counted on the nominal grid from the lower
 * bound of a step without a calibration, the start of the browser media timeline, where ADR
 * 003 expects the first frame. The steps start from the target of the deferred seek, or
 * from the position the element holds when there is no seek. A PTS goes through the same
 * start. These values serve the display target and the edge rule of the deferred steps
 * only. The steps themselves run through seekNominal when the calibration settles, and it
 * applies its own grid, clamps and edges then (ADR 022).
 */
export function deferredStepGeometry(
  seek: DeferredSeek | null,
  { source, element, timeline }: NavigationAttachment,
): UncalibratedStepGeometry | null {
  if (!source || !element) {
    return null;
  }
  const fps = getNominalFrameRate(source);
  if (fps === null) {
    return null;
  }
  let start: number | null;
  if (seek === null) {
    start = element.currentTime;
  } else if (seek.kind === "approximate") {
    start = approximateSeekTarget(seek.seconds, timeline);
  } else {
    const elapsed =
      source.videoStartPts === null
        ? null
        : ptsElapsedSeconds(seek.pts, source.videoStartPts, source.videoTimeBase);
    start = elapsed === null ? null : timeline.originSeconds + elapsed;
  }
  if (typeof start !== "number" || !Number.isFinite(start)) {
    return null;
  }
  return uncalibratedStepGeometry(source, fps, start, timeline);
}

/**
 * The display target of a deferred navigation, in seconds from the start of the source, or
 * null when it moves nothing (ADR 022).
 *
 * A deferred seek alone shows its target as seekApproximate and seekToPts show it. A step
 * shows the nominal start of its target frame on a source where the step uses the frame
 * grid, and its relative target elsewhere, as seekNominal shows it. The target frame is
 * counted from the start of the timeline. When the calibrated first frame lies there, as it
 * does for most sources, the playhead does not move when the request runs.
 *
 * The grid display assumes that the calibration becomes ready. When it becomes unavailable
 * instead, the step runs off the grid, as the start position plus its intervals, and the
 * playhead moves when it runs. It moves by the part of a frame at which the deferred seek
 * lies, so by less than one frame, and not at all for a step from the element position,
 * which stands at the start of a frame.
 */
export function deferredDisplaySeconds(
  { seek, frames }: DeferredNavigation,
  attachment: NavigationAttachment,
): number | null {
  const { source, timeline } = attachment;
  if (frames === 0) {
    if (seek === null) {
      return null;
    }
    if (seek.kind === "approximate") {
      const target = approximateSeekTarget(seek.seconds, timeline);
      return target === null ? null : Math.max(0, target - timeline.originSeconds);
    }
    if (seek.displaySeconds !== undefined) {
      return seek.displaySeconds;
    }
    const elapsed =
      source?.videoStartPts == null
        ? null
        : ptsElapsedSeconds(seek.pts, source.videoStartPts, source.videoTimeBase);
    return elapsed === null ? null : Math.max(0, elapsed);
  }
  const geometry = deferredStepGeometry(seek, attachment);
  if (geometry === null) {
    return null;
  }
  const { fps, lower, upper, stepStart, startFrame, onGrid } = geometry;
  if (onGrid) {
    return Math.max(0, ((startFrame + frames) * fps.d) / fps.n);
  }
  const target = Math.max(Math.min(stepStart + (frames * fps.d) / fps.n, upper), lower);
  return Math.max(0, target - lower);
}

/**
 * True when a seek to the PTS shows the frame that the anchor presented, on a calibrated
 * source whose element has not moved since the anchor.
 *
 * A target at or before videoStartPts shows the first frame. On the frame grid (ADR 022), a
 * target inside nominal frame 0, counted from the calibrated first frame by the ADR 028 rule,
 * shows it too. Off the grid no frame boundary is known, so only the first test applies.
 *
 * Only the first test applies to an audio source too (ADR 109). Its player ends each seek with a
 * report, and a playback starts at the exact place of the seek.
 */
export function ptsShowsAnchorFrame(pts: Pts, source: PlaybackSource): boolean {
  if (!isPtsString(pts)) {
    return false;
  }
  const startPts = source.videoStartPts;
  const timeBase = source.videoTimeBase;
  if (startPts === null || !isPtsString(startPts)) {
    return false;
  }
  if (BigInt(pts) <= BigInt(startPts)) {
    return true;
  }
  const fps = getNominalFrameRate(source);
  if (source.audioOnly === true || fps === null || !hasExactFrameGrid(source)) {
    return false;
  }
  const elapsed = ptsElapsedSeconds(pts, startPts, timeBase);
  if (elapsed === null) {
    return false;
  }
  const marginSeconds = frameBoundaryMarginSeconds(fps, timeBase);
  return Math.floor(((elapsed + marginSeconds) * fps.n) / fps.d) <= 0;
}

/**
 * The seek that a deferred seek runs as once the calibration has left "calibrating", or
 * null when it is dropped.
 *
 * Ready:
 * - A seek with `keepBrowserTimeline`, End on the approximate clock (ADR 026), stays on the
 *   browser media timeline, as the same call runs after the anchor. A target at or before
 *   the anchor frame is dropped for the reason below.
 * - Any other ruler position becomes the PTS that the same position names on a calibrated
 *   source: videoStartPts plus its seconds in ticks, the conversion of a click on the ruler
 *   once the calibration holds (calculatePtsFromClientX). The deferred seconds count from the
 *   start of the browser timeline, and the ruler of a calibrated source counts from the
 *   calibrated first frame. Without the conversion, an audio-first lead would move the
 *   playhead back by that lead when the seek runs, and the steps after it would jump by the
 *   lead times the frame rate. The seconds are the ones the display target showed, clamped
 *   to the element duration as seekApproximate clamps them.
 * - A seek to the frame that the anchor presented is dropped (ptsShowsAnchorFrame). That
 *   frame is on screen, and a seek to it can bring no frame callback (ADR 022), which would
 *   leave presentedFrame null and the edit actions disabled. During playback the frame on
 *   screen changes, so nothing is dropped.
 *
 * Unavailable: the approximate path. A PTS goes to its elapsed seconds on the approximate
 * clock, because seekToPts has no mapping there.
 */
export function settleDeferredSeek(
  seek: DeferredSeek,
  state: Pick<PlaybackState, "calibrationStatus" | "isPlaying">,
  { source, calibratedMediaTime, timeline }: NavigationAttachment,
): SettledSeek | null {
  if (!source) {
    return null;
  }
  const startPts = source.videoStartPts;
  const timeBase = source.videoTimeBase;
  if (
    state.calibrationStatus !== "ready" ||
    calibratedMediaTime === null ||
    startPts === null ||
    !isPtsString(startPts)
  ) {
    if (seek.kind === "approximate") {
      return seek;
    }
    const elapsed =
      startPts === null ? null : ptsElapsedSeconds(seek.pts, startPts, timeBase);
    return elapsed === null
      ? null
      : { kind: "approximate", seconds: Math.max(0, elapsed), scrub: seek.scrub };
  }
  let pts: Pts;
  if (seek.kind === "approximate") {
    const target = approximateSeekTarget(seek.seconds, timeline);
    if (target === null) {
      return null;
    }
    if (seek.keepBrowserTimeline) {
      // Before or at the anchor frame, the browser shows that frame, which is on screen.
      return !state.isPlaying &&
        target <= calibratedMediaTime + NOMINAL_STEP_EDGE_TOLERANCE_SECONDS
        ? null
        : seek;
    }
    const converted = elapsedSecondsToPts(
      Math.max(0, target - timeline.originSeconds),
      startPts,
      timeBase,
    );
    if (converted === null) {
      // No safe PTS for the position: it stays on the browser timeline.
      return seek;
    }
    pts = converted;
  } else {
    pts = seek.pts;
  }
  if (!state.isPlaying && ptsShowsAnchorFrame(pts, source)) {
    return null;
  }
  return {
    kind: "pts",
    pts,
    scrub: seek.scrub,
    ...(seek.kind === "pts" && seek.displaySeconds !== undefined
      ? { displaySeconds: seek.displaySeconds }
      : {}),
    ...(seek.kind === "pts" && seek.stepCue !== undefined
      ? { stepCue: seek.stepCue }
      : {}),
  };
}
