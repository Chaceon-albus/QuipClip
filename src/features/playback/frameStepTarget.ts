/**
 * Where a frame step goes: the target of its seek, the edge where it moves nothing, and its
 * display target (ADR 022, ADR 026, ADR 109).
 *
 * Every function here computes from the facts that the step starts from (FrameStepStart), and it
 * changes nothing. `frameStep.ts` reads those facts from the store, and it sends the seek.
 */

import { nominalFrameAt } from "@/features/media/audioSource";
import type { Rational } from "@/types/project";
import {
  extentLastFrameIndex,
  frameAimSeconds,
  hasExactFrameGrid,
  latestFrameIndex,
  nominalFrameMiddleSeconds,
} from "./frameGrid";
import { startsAtLastFrameOfExtent, type NominalStepBounds } from "./frameStepGeometry";
import { realFrameStep, type FrameTable, type RealFrameStep } from "./frameTable";
import {
  NOMINAL_STEP_EDGE_TOLERANCE_SECONDS,
  SEEKED_FRAME_TOLERANCE_SECONDS,
} from "./seekGeometry";
import type { PlaybackMediaElement, PlaybackSource, PresentedFrame } from "./types";

/**
 * The frame that a frame step goes to: a step of `deltaFrames` nominal frames from the frame it
 * starts from (seekNominal), or nominal frame `frameIndex` of the grid (seekToFrameIndex).
 * `held` is the option of seekNominal: the step repeats a held key or a held step button
 * (FrameStepOptions). `nominalFrames` is true for the steps of a deferred navigation, which count
 * nominal frames, as a deferred frame index does, so they never move by real frames.
 * `keepPlaying` is the option of seekToFrameIndex (SeekOptions). A relative step always pauses,
 * because a frame step means that the user stops to look at frames.
 */
export type FrameStepRequest =
  | {
      readonly kind: "relative";
      readonly deltaFrames: number;
      readonly held: boolean;
      readonly nominalFrames: boolean;
    }
  | {
      readonly kind: "absolute";
      readonly frameIndex: number;
      readonly keepPlaying: boolean;
    };

/**
 * The facts that a frame step starts from, at the moment it starts. The positions are on the
 * browser media timeline.
 */
export interface FrameStepStart {
  readonly source: PlaybackSource;
  /** The nominal frame rate of the source (getNominalFrameRate). */
  readonly fps: Rational;
  readonly isPlaying: boolean;
  /**
   * The calibrated first frame, while the calibration holds, or null. It is the frame
   * videoStartPts names, so it is the start of nominal frame 0 and of the axis on which an
   * inferred PTS reports elapsed seconds.
   */
  readonly calibratedOrigin: number | null;
  /**
   * The frame on screen while the step counts from it: no seek is pending and no display target
   * is set. Null when the step counts from `stepStart`.
   */
  readonly onScreen: PresentedFrame | null;
  /**
   * The real start position: the pending target when one exists, and currentTime when none
   * exists. The element can stand outside the bounds.
   */
  readonly position: number;
  /**
   * The start position moved into the bounds. A step forward from a position before the
   * calibrated first frame therefore reaches the frame after it, and not the frame already on
   * screen, which can produce no RVFC callback (ADR 022).
   */
  readonly stepStart: number;
  /** See nominalStepBounds. The edge test relies on the element reporting a clamp value back. */
  readonly bounds: NominalStepBounds;
}

/** The frames of a step on the nominal grid. */
interface FrameStepGrid {
  /** The media time at which nominal frame 0 starts: the calibrated first frame. */
  readonly origin: number;
  readonly startFrame: number;
  readonly targetFrame: number;
  /** The nominal frame that contains a position on the browser media timeline. */
  readonly frameIndexAt: (browserTime: number) => number;
}

/** What a step aims at, before the bounds apply. */
interface FrameStepAim {
  /** The media time of the aim. */
  readonly unclampedTime: number;
  /**
   * The sign of the step: the sign of the relative step, or for an absolute target the side of
   * the start frame on which the target frame lies, and 0 when it is the start frame.
   */
  readonly direction: number;
  /** The nominal frames of a step on the frame grid, or null. */
  readonly grid: FrameStepGrid | null;
  /** The real frame that the step reaches when it moves by real frames, or null. */
  readonly real: RealFrameStep | null;
}

/** The target of a frame step. */
export interface FrameStepTarget extends FrameStepAim {
  /** The media time that the step seeks to. */
  readonly time: number;
}

/**
 * The aim of a relative step by real frames, or null when the step does not move by them.
 *
 * A source that plays through a MediaSource knows where each frame of its buffered data
 * starts (syncFrameTable, ADR 046). While a calibration holds, a relative step moves by
 * those frames and not by the nominal grid. A live recording can change its frame rate,
 * and its timestamps can drift from the grid, so a grid target can lie inside the frame on
 * screen, and the next press would then aim at the same place and do nothing (ADR 022). The
 * step counts from the frame on screen when no seek is pending, no display target is set
 * and a frame is on screen, as on the grid, and otherwise from the start position. It aims
 * inside the frame it reaches, at most half a nominal interval after its start. Where the
 * table does not know the frame it counts from or the frame it reaches, as beyond the
 * appended data, the step keeps the grid or the relative target. So does a step to a
 * frame outside the bounds, as a frame that the extent leaves out: the clamp, the edge rules
 * and the display of the grid then apply (ADR 026). The steps of a deferred navigation count
 * nominal frames (FrameStepRequest), so they keep the grid too.
 */
function realStepAim(
  request: FrameStepRequest,
  { fps, calibratedOrigin, onScreen, stepStart, bounds }: FrameStepStart,
  frameTable: FrameTable | null,
): FrameStepAim | null {
  if (
    request.kind !== "relative" ||
    calibratedOrigin === null ||
    frameTable === null ||
    request.nominalFrames
  ) {
    return null;
  }
  const real = realFrameStep(
    frameTable.frameStarts(),
    onScreen === null ? stepStart : onScreen.mediaTime,
    request.deltaFrames,
    fps.d / (2 * fps.n),
  );
  return real !== null && real.target >= bounds.lower && real.target <= bounds.upper
    ? {
        unclampedTime: real.target,
        direction: Math.sign(request.deltaFrames),
        grid: null,
        real,
      }
    : null;
}

/**
 * The aim of a step on the nominal grid, whose frame 0 starts at `origin`, or null when a frame
 * index is not a safe integer.
 *
 * On the grid, a video aims at the middle of the target frame, not at its nominal start.
 * A container such as Matroska stores each PTS rounded to the millisecond, so a real frame
 * can start after its nominal start, and a seek to the nominal start then presents the
 * frame before it again. The middle lies half an interval from both ends of the frame.
 */
function gridStepAim(
  request: FrameStepRequest,
  { source, fps, onScreen, stepStart }: FrameStepStart,
  origin: number,
): FrameStepAim | null {
  // The nominal frame that contains a browser position. The position is converted once, to
  // elapsed seconds on the grid.
  //
  // The frame boundary margin of the timecode (ADR 028) comes from the same rate and time
  // base, so the step and the timecode name the same frame for the same position. It is
  // one tick when the interval is not a whole number of ticks, so a frame start that the
  // container rounded early, also against a rounded first PTS, still counts as its own
  // frame. On an exact grid it is less than half an interval minus 1 us, so the target of
  // the step before never reads as the next frame.
  const frameIndexAt = (browserTime: number): number =>
    nominalFrameAt(source, browserTime - origin, fps);

  // The start frame:
  // - With no seek pending, no display target and a frame on screen, it is that frame.
  //   RVFC reports the real start of the frame, which lies less than one tick from its
  //   nominal start, and on an exact grid one tick is less than half an interval, so
  //   rounding to the nearest frame is exact. currentTime can instead stand anywhere in
  //   the frame after a click, a drag or a pause, up to a tick before the next real start,
  //   where the rule below would name the next frame.
  // - A display target that is still set means that the last seek has not reported its
  //   frame. The frame on screen can then be the frame from before that seek: its late
  //   callback can arrive while the seek runs. Starting from it would aim at the frame of
  //   the pending target, and the edge rule would drop the press.
  // - Otherwise it is the frame of the start position. A pending or reached target of an
  //   earlier step on a video is the middle of its frame, half an interval from each
  //   boundary, so a held key advances exactly one frame for each press and never drifts
  //   (ADR 021). Each target comes from a whole frame index and not from the earlier target
  //   plus an interval, so no rounding error accumulates. A frame start from seekToPts, or
  //   from a step on an audio source, lies within one tick of its nominal start, which the
  //   margin covers.
  let startFrame: number;
  if (onScreen !== null) {
    const exactFrame = ((onScreen.mediaTime - origin) * fps.n) / fps.d;
    // A tie breaks away from zero (ADR 002).
    startFrame = exactFrame < 0 ? -Math.round(-exactFrame) : Math.round(exactFrame);
  } else {
    startFrame = frameIndexAt(stepStart);
  }
  const wantedFrame =
    request.kind === "absolute" ? request.frameIndex : startFrame + request.deltaFrames;
  if (!Number.isSafeInteger(startFrame) || !Number.isSafeInteger(wantedFrame)) {
    return null;
  }
  const targetFrame =
    source.audioOnly === true
      ? Math.max(0, Math.min(wantedFrame, latestFrameIndex(source)))
      : wantedFrame;
  return {
    unclampedTime: origin + frameAimSeconds(source, targetFrame, fps),
    direction: Math.sign(wantedFrame - startFrame),
    grid: { origin, startFrame, targetFrame, frameIndexAt },
    real: null,
  };
}

/**
 * The aim of a step: by real frames, on the nominal grid, or off it. Null when the request has
 * none.
 *
 * A step of ten frames (ADR 026) is one request with ten frames, so it is one target and
 * one cue.
 */
function frameStepAim(
  request: FrameStepRequest,
  start: FrameStepStart,
  frameTable: FrameTable | null,
): FrameStepAim | null {
  const real = realStepAim(request, start, frameTable);
  if (real !== null) {
    return real;
  }
  const { source, fps, calibratedOrigin, stepStart } = start;
  // The step names frames on the nominal grid only when three conditions hold:
  // - A calibration holds. Frame 0 of the grid then starts at the calibrated first frame,
  //   the origin of the elapsed seconds that the timecode shows for the presented frame
  //   (videoStartPts), so the step and the timecode count the same frames (ADR 028).
  //   Without a calibration no frame boundary is known: the start of the timeline is not
  //   one when the audio starts before the video.
  // - The frame rate is constant: the average and the real frame rate do not differ, the
  //   test the timecode uses. At a variable rate the real frames do not follow the nominal
  //   grid, and a grid target skips a frame after a dropped or a longer frame.
  // - The grid is exact on the video time base (isFrameGridExact): the interval is a whole
  //   number of ticks, or one tick is less than half the interval minus 1 us. A real frame
  //   start lies less than one tick from its nominal start on every time base, so only
  //   then does the frame on screen round to its own nominal frame. On a coarser time
  //   base, such as 1/24 at 23.976 fps, one tick is almost a whole frame.
  if (calibratedOrigin !== null && hasExactFrameGrid(source)) {
    return gridStepAim(request, start, calibratedOrigin);
  }
  // An absolute target needs the grid (seekToFrameIndex checks it first).
  if (request.kind === "absolute") {
    return null;
  }
  // Off the grid, the step moves the start position by the nominal interval, as it did
  // before the grid existed.
  return {
    unclampedTime: stepStart + (request.deltaFrames * fps.d) / fps.n,
    direction: Math.sign(request.deltaFrames),
    grid: null,
    real: null,
  };
}

/**
 * The target of a step back from a picture that WKWebView kept, or `target` itself for every
 * other step.
 *
 * WKWebView can end the last seek of a quick series of steps back on the frame of the seek
 * before it. currentTime reports the new target, but the picture and the frame callback
 * keep the frame before, with no later callback. That callback clears the display target,
 * so the frame on screen starts after the element. A step back from that frame then aims
 * at the position of the element. The first edge test (frameStepMovesNothing) reads that target
 * as an edge, for this press and for each later one, though the picture did not move. A seek to
 * the position of the element, or 3 ms from it, leaves that picture in place.
 *
 * The step therefore aims at the frame before the frame of the element. It sends one
 * ordinary seek to another frame, which moves the picture. The picture skips the frame of
 * the element once. The frame callback still names the frame that the seek shows, so a
 * mark stays exact (ADR 003, ADR 026). If the picture showed the frame of the element and
 * only its callback was lost, a step of one frame goes one frame back from that picture.
 *
 * The rule takes only that case, so every other step keeps its edge rules:
 * - A relative step back. A step forward can aim past the last video frame. When the video
 *   ends before the audio and the probe gives no extent in ticks, the element stands after
 *   that frame while it is rightly on screen. There the edge no-op must stay. A typed frame
 *   (seekToFrameIndex) keeps it too.
 * - A native source on the frame grid. Off the grid no frame boundary is known. A source
 *   that plays through a MediaSource has its own repair (ADR 046). Its real frames can be
 *   longer than the grid, so a target at the element can lie in the frame on screen.
 * - A target that no bound and no direction rule moved, an element inside the bounds, and a
 *   frame before the frame of the element inside the bounds. At the first frame the edge
 *   rule stays, and a step forward moves the picture.
 * - A paused element that does not seek, with no pending seek and no display target, so the
 *   step starts from the frame on screen.
 * - A frame on screen that starts after the position of the element, so the picture and the
 *   element disagree. A file can report a constant rate while its frames are uneven. A
 *   frame that starts in the middle of a nominal frame then rounds to the next nominal
 *   frame, and a step back from it aims at its own start. That frame holds the position of
 *   the element, so the edge no-op stays there, as before.
 */
function leaveKeptPicture(
  request: FrameStepRequest,
  start: FrameStepStart,
  element: PlaybackMediaElement,
  target: FrameStepTarget,
): FrameStepTarget {
  const { source, fps, onScreen, position, stepStart, bounds } = start;
  const { grid } = target;
  if (
    grid !== null &&
    request.kind === "relative" &&
    target.direction < 0 &&
    source.mediaSource !== true &&
    target.time === target.unclampedTime &&
    position === stepStart &&
    Math.abs(target.time - position) < NOMINAL_STEP_EDGE_TOLERANCE_SECONDS &&
    !start.isPlaying &&
    element.paused !== false &&
    element.seeking !== true &&
    onScreen !== null &&
    onScreen.mediaTime > position + SEEKED_FRAME_TOLERANCE_SECONDS
  ) {
    const frameBefore = grid.targetFrame - 1;
    const timeBefore = grid.origin + nominalFrameMiddleSeconds(frameBefore, fps);
    if (
      Number.isSafeInteger(frameBefore) &&
      Number.isFinite(timeBefore) &&
      timeBefore >= bounds.lower &&
      timeBefore <= bounds.upper
    ) {
      return {
        ...target,
        grid: { ...grid, targetFrame: frameBefore },
        unclampedTime: timeBefore,
        time: timeBefore,
      };
    }
  }
  return target;
}

/**
 * The target of a frame step, or null when the request has none: an absolute target off the grid,
 * or a frame or a position that is not a safe number.
 */
export function frameStepTarget(
  request: FrameStepRequest,
  start: FrameStepStart,
  element: PlaybackMediaElement,
  frameTable: FrameTable | null,
): FrameStepTarget | null {
  const aim = frameStepAim(request, start, frameTable);
  if (aim === null || !Number.isFinite(aim.unclampedTime)) {
    return null;
  }
  const { source, position, stepStart, bounds } = start;
  const { unclampedTime, direction } = aim;
  const isAudio = source.audioOnly === true;
  // The clamp can pull the target to a bound: the calibrated first frame or the start of
  // the timeline, or the end position. The target of an audio source is a step inside it. Each
  // clamp, also the one of stepStart, applies the lower bound last, so a step never seeks
  // before the start of the media when bad metadata puts the upper bound below it.
  let time = isAudio
    ? unclampedTime
    : Math.max(Math.min(unclampedTime, bounds.upper), bounds.lower);
  // A step never moves against its direction when it starts outside the bounds. The rule
  // compares against the real start position, `position` (the pending target when one exists,
  // and currentTime when none exists), not against stepStart. The element can stand outside
  // the bounds: the probe reports the duration of the video stream, and the element plays to
  // the end of the container, which can lie later. A forward step from there would otherwise
  // seek back, and a backward step from a position before the calibrated first frame would
  // seek forward. Inside the bounds only a step from the frame on screen can aim behind
  // currentTime, when playback moved currentTime past that frame before its callback, and
  // the frame on screen is then the right start.
  if (
    !isAudio &&
    position !== stepStart &&
    ((direction > 0 && time < position) || (direction < 0 && time > position))
  ) {
    time = position;
  }
  return leaveKeptPicture(request, start, element, { ...aim, time });
}

/**
 * True when a step cannot move the source, because it is at the first or the last frame.
 *
 * For an audio source, that step goes to the frame that it starts from. On a video, three
 * tests find it:
 * - The target is the position the step starts from: the clamp of frameStepTarget returns it at
 *   a bound, and its no-backward rule returns it outside the bounds. The comparison uses the
 *   real start position, `position`, and not stepStart: the pending target when one exists,
 *   and currentTime when none exists. A pending exact seek to the edge therefore absorbs each
 *   later press toward that edge, and the element still receives that one seek.
 * - On the frame grid, the clamped target lies in the frame the step starts from. A step
 *   back from the middle of the first frame clamps to the start of that same frame, which
 *   is a different position and the same picture. The same holds for a step forward that
 *   the end position clamps inside the frame it starts from. Without a clamp, the target
 *   is the middle of another frame and never matches.
 * - A forward step that the end position clamped starts from the last frame of the extent
 *   (startsAtLastFrameOfExtent). The end position lies one interval after the start of the
 *   last frame, so on the grid the clamp lands in the nominal frame after it, which does
 *   not exist, and the second test misses it. The seek would show the same frame. End goes
 *   to the last frame (ADR 026), so a step forward after End reaches this test.
 *
 * An absolute target during playback does not count once the element has left the start
 * frame. The start frame is then the frame last reported, and the picture has already moved
 * past it, so a typed frame seeks back to it. While the element is still inside the start
 * frame, the edge rule applies: the step only pauses, the picture stays on that frame, and
 * presentedFrame stays valid, where a seek onto the frame on screen could bring no frame
 * callback and leave presentedFrame null (ADR 022).
 */
export function frameStepMovesNothing(
  request: FrameStepRequest,
  start: FrameStepStart,
  target: FrameStepTarget,
): boolean {
  const { source, fps, calibratedOrigin, position, bounds } = start;
  const { time, unclampedTime, direction, grid } = target;
  const leftStartFrameDuringPlayback =
    request.kind === "absolute" &&
    start.isPlaying &&
    grid !== null &&
    grid.frameIndexAt(position) !== grid.startFrame;
  if (leftStartFrameDuringPlayback) {
    return false;
  }
  if (source.audioOnly === true) {
    return grid !== null && grid.targetFrame === grid.startFrame;
  }
  const clampedAtEnd = direction > 0 && unclampedTime > bounds.upper;
  return (
    Math.abs(time - position) < NOMINAL_STEP_EDGE_TOLERANCE_SECONDS ||
    (grid !== null && grid.frameIndexAt(time) === grid.startFrame) ||
    (clampedAtEnd &&
      startsAtLastFrameOfExtent(
        source,
        fps,
        calibratedOrigin,
        grid === null ? null : grid.startFrame,
        position,
      ))
  );
}

/**
 * The display target of a step that sent its seek, in seconds (seekTargetSeconds).
 *
 * On the frame grid, the display target is the nominal start of the target frame, while
 * a video element seeks to its middle. The presented frame then reports its real start, which
 * lies within one tick of that nominal start, so the playhead and the pending In region
 * do not move back when the frame arrives, and a held key moves them one frame for each
 * press (ADR 022). The timecode names the target frame from its nominal start (ADR 028).
 * A target that the end position pulled back shows the nominal start of the frame that
 * contains it, or of the last frame of the extent when that is earlier, for the same
 * reason. A target that the lower bound raised shows as it is.
 *
 * Off the grid, the target shows as it is. It counts from the calibrated first frame
 * while a calibration holds, the origin of the elapsed seconds of the presented frame and
 * of seekToPts, and from the start of the timeline, the origin of the approximate clock,
 * without one.
 *
 * A step by real frames shows the start of the frame it reaches, which the frame callback
 * then reports, so the playhead does not move when the frame arrives.
 *
 * @param timelineOriginSeconds The start of the browser media timeline (BrowserTimeline).
 */
export function frameStepDisplaySeconds(
  { source, fps, calibratedOrigin }: FrameStepStart,
  { time, unclampedTime, grid, real }: FrameStepTarget,
  timelineOriginSeconds: number,
): number {
  if (real !== null && calibratedOrigin !== null && time === unclampedTime) {
    return Math.max(0, real.start - calibratedOrigin);
  }
  if (grid !== null && time === unclampedTime) {
    return Math.max(0, (grid.targetFrame * fps.d) / fps.n);
  }
  if (grid !== null && time < unclampedTime) {
    // The end position lies one interval after the start of the last frame, so the frame
    // that holds it by the margin is the frame after the last one. With the extent in ticks,
    // the display names the last frame of the extent instead, the frame that arrives, and the
    // playhead does not move back when it arrives.
    const extentLast = extentLastFrameIndex(source, fps);
    const shownFrame =
      extentLast === null
        ? grid.frameIndexAt(time)
        : Math.min(grid.frameIndexAt(time), extentLast);
    return Math.max(0, (shownFrame * fps.d) / fps.n);
  }
  return Math.max(0, time - (calibratedOrigin ?? timelineOriginSeconds));
}
