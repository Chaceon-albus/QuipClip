/**
 * The distances in seconds that the playback store applies to media times: the tolerances of the
 * calibration and of the frame steps, the aim of a seek to a PTS, and the offset of the repair of
 * a seek (ADR 003, ADR 022, ADR 046).
 *
 * Every function here is pure: it reads the probe facts of a source and no playback state.
 */

import { getNominalFrameRate, halfFrameSeconds, hasExactFrameGrid } from "./frameGrid";
import type { PlaybackSource } from "./types";

/**
 * Largest accepted distance in seconds, both between the start of the media timeline and the
 * position the attached element held at attach time, and between the position the element is
 * known to hold while nothing has moved it and the mediaTime of the first RVFC callback after
 * the attach (ADR 003 step 4).
 *
 * A first callback outside those bounds does not identify the frame that videoStartPts names.
 * It comes from an element that already played and was attached again, or from a loop that was
 * registered in a passive effect and missed the first presented frame. Calibration is refused
 * in that case, and the preview falls back to the approximate clock.
 *
 * The value is far above one frame interval, because the failure it rejects is tens of seconds.
 */
export const ANCHOR_TOLERANCE_SECONDS = 1.0;

/**
 * Largest distance in seconds between the mediaTime values of two successive frame callbacks
 * that the duplicate PTS rule of ADR 003 does not read as two distinct frames
 * (syncPresentedFrame, ADR 083). A pair that infers one PTS and lies this close does not deny
 * precise editing. Each callback still infers its own PTS, as before.
 *
 * WebKit on macOS can report one frame two times with two different values after a seek that
 * ends while the element plays. The first callback gives the target of the seek, cut down to
 * the time scale of WebKit, 1e-7 seconds. A later callback can give the time of the frame. When
 * the target is the start of the frame, and the double of the target lies just below it, the
 * two values are 1e-7 seconds apart, and they infer the same PTS. Before this tolerance, that
 * pair denied precise editing for the source until the page loaded again.
 *
 * The value is 0.1 ms. It is 1000 times the time scale of WebKit. It is also far below the
 * interval between two real frames: 1 ms at 1000 fps, and 4 ms for the shortest frames that
 * ADR 046 describes.
 *
 * The rule compares the difference of the two double values with the double of 0.1 ms. Two
 * decimal times that lie exactly 0.1 ms apart can lie a little more or a little less than that
 * as doubles, for example 0.08 and 0.0801, so such a pair can fall on either side. The measured
 * pairs lie 1e-7 seconds apart, far from this limit.
 */
export const SAME_PRESENTATION_TOLERANCE_SECONDS = 1e-4;

/**
 * Largest distance in seconds between the clamped target of a nominal step and the position the
 * step starts from, at which the step counts as a step that cannot move the source.
 *
 * The bounds are positions on the browser media timeline. The lower bound is its origin, or the
 * calibrated first frame when that lies later. The upper bound is the lower bound plus the
 * approximate duration, or the duration the element reports when that is smaller. At an edge
 * the clamp returns the bound itself, and the start position is that same bound read back from
 * the element or from the pending seek. The two values can differ by the aim of a seek to a PTS,
 * at most 3 microseconds (SEEK_AIM_SECONDS), and by the rounding of the position that the element
 * reports, 1 microsecond in Chromium. The value is 5 microseconds, which covers both. It is also
 * far below one frame interval (about 1 ms at 1000 fps, 33 ms at 30 fps), so a step that moves one
 * real frame never falls inside it.
 *
 * A start position outside the bounds needs no tolerance for a step further outward: a step
 * never moves against its direction, so its target is then the start position itself.
 */
export const NOMINAL_STEP_EDGE_TOLERANCE_SECONDS = 5e-6;

/**
 * How far behind the start of the target tick a seek to a PTS sends the element, in seconds
 * (seekAimSeconds, ADR 022).
 *
 * The PTS of a frame converts to a double, and the web view converts that double to its own time:
 * WebKit to 1e-7 seconds, and Chromium to whole microseconds. On a time base such as 1/90000 or
 * 1/15360 the result can lie just before the frame, and the web view then shows the frame before
 * it. In Chromium the start of the frame and the calibrated first frame can each be 0.5 µs off,
 * and the cut of the target takes up to 1 µs more, 2 µs in sum. The value lies above that sum.
 */
export const SEEK_AIM_SECONDS = 3e-6;

/**
 * The aim of a seek to a PTS of a source: SEEK_AIM_SECONDS, and at most 0.4 ticks.
 *
 * The target of a seek is not always the start of a frame. The seek to the last frame before an
 * Out goes to the tick before that Out, off the frame grid and across a join (ADR 026, ADR 052).
 * So the aim stays inside the tick: no frame starts between two ticks, and the frame that holds
 * the target tick is the frame that shows. Below half a tick, the target of the seek also rounds
 * back to the same PTS, as when WebKit reports it as the media time of a frame (ADR 083).
 *
 * On a time base finer than 1/133333 the aim is shorter than SEEK_AIM_SECONDS. That is enough for
 * WebKit. Chromium can still show the frame before the target there.
 *
 * The player of an audio source converts no position, so it gets no aim. With one, a playback from
 * a mark would leave out the first sample (ADR 109).
 */
export function seekAimSeconds({
  audioOnly,
  videoTimeBase: timeBase,
}: Pick<PlaybackSource, "audioOnly" | "videoTimeBase">): number {
  return audioOnly === true
    ? 0
    : Math.min(SEEK_AIM_SECONDS, (0.4 * timeBase.n) / timeBase.d);
}

/**
 * The tolerance in seconds of the test that `seeked` makes on the frame that RVFC reported last
 * (presentedFrameHoldsPosition, ADR 022). It compares three times that a web view can round to
 * the microsecond: the mediaTime of the frame, the calibrated first frame, which is itself such a
 * mediaTime, and the position that the element reads back after the seek. Each can be 0.5 µs
 * off, 1.5 µs in sum, and a web view that truncates can read the position 1 µs low. A test at
 * 1 µs would then miss the own frame of a seek in a few percent of seeks and keep the target.
 *
 * The test needs a tick of the video time base longer than twice this value. A frame one tick
 * behind the target then lies outside the tolerance, because the aim of the seek is at most 0.4 ticks
 * (seekAimSeconds).
 */
export const SEEKED_FRAME_TOLERANCE_SECONDS = 2e-6;

/**
 * How far the first frame callback can lie from the expected first frame (ADR 046, ADR 107).
 *
 * A MediaSource source allows half a frame. The known anchor of a native source is the start of its
 * first picture. A time more than half a tick away gives another PTS, so it names another picture.
 * On a clock finer than 1/250000 the rounding of the web view needs more than half a tick.
 */
export function firstFrameToleranceSeconds(source: PlaybackSource): number {
  return source.mediaSource === true
    ? halfFrameSeconds(source)
    : Math.max(
        source.videoTimeBase.n / source.videoTimeBase.d / 2,
        SEEKED_FRAME_TOLERANCE_SECONDS,
      );
}

/**
 * How far from its target `repairSeek` seeks. WKWebView ignores a seek 1 ms away from the
 * position and honors one 3 ms away (ADR 046, measurement 26). It hangs, though, on a seek back
 * to the target of a seek that it did not end, so the element stays 3 ms from the target.
 */
export const SEEK_REPAIR_OFFSET_SECONDS = 0.003;

/**
 * The offset of a repair by the nominal frame grid, or null when the nominal frame is too short
 * for one.
 *
 * On an exact frame grid (hasExactFrameGrid) the seek goes 3 ms toward the middle of the nominal
 * frame that holds the target, `elapsed` seconds after the frame of `videoStartPts`, so it stays
 * in that frame. A PTS can lie up to a tick before the nominal start of its frame, as when a
 * muxer rounds or truncates it to the millisecond, so the position inside the frame counts a tick
 * more: a seek to the start of a frame goes after it. The seek before the target then stays in
 * the frame only when the frame lasts more than 6 ms and four ticks, so a shorter frame is too
 * short. Off the grid the seek goes
 * after the target, and it can leave the frame when the target lies in the last 3 ms of a frame.
 * When no video follows the target, at the end of the file, it goes before.
 */
export function repairOffset(
  source: PlaybackSource,
  elapsed: number,
  videoAfter: boolean,
): number | null {
  if (!videoAfter) {
    return -SEEK_REPAIR_OFFSET_SECONDS;
  }
  const rate = getNominalFrameRate(source);
  if (rate === null || !hasExactFrameGrid(source)) {
    return SEEK_REPAIR_OFFSET_SECONDS;
  }
  const interval = rate.d / rate.n;
  const tick = source.videoTimeBase.n / source.videoTimeBase.d;
  if (interval <= 2 * SEEK_REPAIR_OFFSET_SECONDS + 4 * tick) {
    return null;
  }
  const inFrame = (((elapsed + tick) % interval) + interval) % interval;
  return inFrame < interval / 2
    ? SEEK_REPAIR_OFFSET_SECONDS
    : -SEEK_REPAIR_OFFSET_SECONDS;
}

/**
 * The element still aims at the target of `repairSeek` when its position lies this close to
 * it. A web view can read a position back rounded to the whole microsecond.
 */
export const SEEK_REPAIR_MATCH_SECONDS = 0.001;
