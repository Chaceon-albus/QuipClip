/**
 * Whether a frame that a frame callback confirmed is the frame at a position of the element (ADR
 * 022).
 *
 * The function here is pure. `framePresentation.ts` reads it when a seek ended.
 */

import { frameBoundaryMarginSeconds } from "@/lib/timecode";
import {
  extentLastFrameIndex,
  getNominalFrameRate,
  hasExactFrameGrid,
} from "./frameGrid";
import { isLastFrame, type FrameTable } from "./frameTable";
import { SEEKED_FRAME_TOLERANCE_SECONDS } from "./seekGeometry";
import { stopFrameIndexOfPts } from "./segmentStopTarget";
import type { PlaybackSource, PresentedFrame } from "./types";

/** What the store knows of the frames of the attached element. */
export interface FramePositionGeometry {
  readonly source: PlaybackSource;
  /** The media time of the calibrated first frame while the calibration holds, or null. */
  readonly calibratedOrigin: number | null;
  /** The real video frames of a MediaSource source, or null (syncFrameTable). */
  readonly frameTable: FrameTable | null;
}

/**
 * True when `frame`, a frame that RVFC reported, holds the position of the element, on a
 * calibrated source (ADR 022). settleSeekTarget reads it in the "ready" state, for presentedFrame,
 * and, when that is null, for the last frame that a frame callback confirmed. The HTML
 * specification does not order the frame callback of a seek against the end of the seek, so
 * the only callback of a paused seek can run while the element still reports `seeking`. That
 * callback sets presentedFrame and keeps the display target, and a paused element may present
 * no later frame to clear it. A seek that lands on the frame on screen may bring no callback
 * at all, and every seek sets presentedFrame to null.
 *
 * The test reads the position, not the order of the callbacks. After the seek the browser
 * shows the frame that holds the position, so a frame that holds it is the frame on screen,
 * whether its callback came from this seek or from an earlier one. A late callback of a frame
 * from before the seek therefore counts only when the seek landed on that same frame, and
 * then no later callback may come. settleSeekTarget applies the same test to the last frame that a
 * callback confirmed when presentedFrame is null, and a frame that passes becomes
 * presentedFrame again. Each wrong result below then also enables the edit actions on a frame
 * that is not on screen, until the callback of the frame on screen arrives.
 *
 * The times carry the rounding of the web view (SEEKED_FRAME_TOLERANCE_SECONDS). The result
 * is false when one tick of the video time base is not longer than twice the tolerance: a
 * frame one tick before or after the position is then within the rounding, and a seek to the
 * last tick before a frame, as the seek back of a segment playback to `outPts - 1` makes
 * (ADR 026), would take the late callback of that frame. Otherwise the frame must not start
 * after the position by more than the tolerance, so a frame one tick or more after the
 * position does not count. The last frame of the file, when the frame table knows it
 * (isLastFrame), then holds the position, because no frame follows it. For every other frame:
 *
 * - On the frame grid, the ADR 028 index of the frame is the index of the position, by the
 *   rule of the frame step (stepToFrame), with the tolerance added to the position for its
 *   rounding. A real frame start lies less than one tick from its nominal start, and less
 *   than the margin before it, so the index of the position is never below the index of the
 *   frame that holds it, and an earlier frame has a lower index. The middle target of a step
 *   and the stored PTS of a boundary both have the index of their frame. Seconds alone cannot
 *   tell this: a container that rounds each PTS can start the next frame less than one
 *   interval after a frame start, so the late callback of the frame before a stored PTS would
 *   count.
 *
 *   The last frame of the extent in ticks also holds the positions of the next index, the
 *   index of the end of the extent. Three seeks land on that index or on the next one and show
 *   that frame: a step that the end position clamped, Go to Out on an Out at the end of the
 *   extent, and a click at the right end of the ruler. When the last frame is shorter than an
 *   interval, the end position has the index of the last frame itself, and the equality above
 *   holds. A position of a later index does not count: the extent can
 *   leave out frames of the source (isLastFrameOnScreen), and a seek past the extent can show
 *   one of them. Such a frame in the index after the extent is the one case left where the
 *   late callback of the last frame of the extent clears the target, or where that frame is
 *   restored as the last confirmed frame, on a frame that is not on screen. The callback of
 *   the frame that the seek shows then comes, because it is another frame, and it corrects
 *   presentedFrame.
 * - Off the grid no frame boundary is known, and a frame can be shorter than the nominal
 *   interval: at a variable rate, and on a coarse time base, where two frames can start one
 *   tick apart. Every frame starts on a tick of the video time base, and no two frames start
 *   less than one tick apart, so the frame holds the position when it starts less than one
 *   tick minus the tolerance before it. A seek to the PTS of a frame lands on its start, and
 *   the late callback of the frame before it lies one tick or more before that position. A
 *   step and End off the grid land later in their frame, so their target stays until the
 *   next frame, as before.
 *
 * Without a nominal rate the result is false, as before.
 */
export function presentedFrameHoldsPosition(
  { source, calibratedOrigin, frameTable }: FramePositionGeometry,
  frame: PresentedFrame | null,
  position: number,
): boolean {
  const fps = getNominalFrameRate(source);
  const tolerance = SEEKED_FRAME_TOLERANCE_SECONDS;
  const tickSeconds = source.videoTimeBase.n / source.videoTimeBase.d;
  if (
    frame === null ||
    calibratedOrigin === null ||
    fps === null ||
    typeof position !== "number" ||
    !Number.isFinite(position) ||
    !(tickSeconds > 2 * tolerance) ||
    frame.mediaTime > position + tolerance
  ) {
    return false;
  }
  if (isLastFrame(frameTable, frame.mediaTime, tolerance)) {
    return true;
  }
  if (!hasExactFrameGrid(source)) {
    return position - frame.mediaTime < tickSeconds - tolerance;
  }
  const frameIndex = stopFrameIndexOfPts(source, fps, frame.inferredSourcePts);
  if (frameIndex < 0) {
    return false;
  }
  const marginSeconds = frameBoundaryMarginSeconds(fps, source.videoTimeBase);
  const positionIndex = Math.floor(
    ((position - calibratedOrigin + marginSeconds + tolerance) * fps.n) / fps.d,
  );
  if (positionIndex === frameIndex) {
    return true;
  }
  // The last frame of the extent, and a position of the index after it only.
  return (
    positionIndex === frameIndex + 1 && frameIndex === extentLastFrameIndex(source, fps)
  );
}
