/**
 * Where a segment playback stops, and what a presented frame or a position means for that stop
 * (ADR 026).
 *
 * Every function here is pure. `segmentStop.ts` reads the state of the store, decides with these
 * rules, and pauses or seeks back.
 */

import { isPositiveRational } from "@/features/media";
import { capAudioStep, lastAudioStep } from "@/features/media/audioSource";
import {
  isPtsString,
  isTickCountString,
  ptsElapsedSeconds,
  ptsToMediaTime,
} from "@/lib/time";
import {
  frameBoundaryMarginSeconds,
  frameIndexOfTicks,
  lastFrameIndexOfExtent,
} from "@/lib/timecode";
import type { Pts, Rational } from "@/types/project";
import { getNominalFrameRate, hasExactFrameGrid } from "./frameGrid";
import type { PlaybackSource, PlaybackStop } from "./types";

/** The probe facts that the stop of a segment playback reads (canPlaySegment). */
export type PlaybackStopSource = Pick<
  PlaybackSource,
  | "videoStartPts"
  | "videoTimeBase"
  | "videoDurationTicks"
  | "avgFrameRate"
  | "rFrameRate"
  | "audioOnly"
>;

/**
 * The last frame of a segment, where a segment playback stops (ADR 026).
 *
 * - `frame`: on the frame grid (hasExactFrameGrid), the ADR 028 index of the last frame, counted
 *   from the calibrated first frame.
 * - `tick`: off the grid no frame boundary is known. The last frame is the frame that holds the
 *   last tick before the Out, `outPts - 1`. `fps` is the nominal rate, or null without one.
 */
export type PlaybackStopTarget =
  | { readonly kind: "frame"; readonly fps: Rational; readonly lastFrame: number }
  | {
      readonly kind: "tick";
      readonly fps: Rational | null;
      readonly out: bigint;
      readonly lastTick: Pts;
    };

/**
 * The last frame of the half-open segment `[inPts, outPts)` (ADR 002), or null when the segment
 * holds no frame of the source: a PTS that does not parse, `inPts >= outPts`, an Out at or before
 * `videoStartPts`, an invalid time base, or an In at or after the end of the extent when the probe
 * gives the extent in ticks, `videoStartPts + videoDurationTicks`. An Out after that end is valid,
 * as long as the In lies before it: on the grid the stop is the last frame of the extent, and off
 * the grid the end of the media ends the playback. On the frame grid it is also null when the
 * last frame lies before the ADR 028 frame of the In, the frame that the seek to the In shows: an
 * extent that ends before the segment, or a segment that ends no more than the margin after a
 * frame start, such as a segment of one tick on a grid whose margin is one tick.
 *
 * On the frame grid the last frame is the last nominal frame whose start lies before the Out by
 * more than the frame boundary margin of ADR 028: `lastFrameIndexOfExtent` of the ticks from
 * `videoStartPts` to the Out, the rule that End uses for the extent (ADR 026). For an Out that a
 * frame presented, which lies within one tick of its nominal start, that is the index of the Out
 * minus one. For an Out at the end of the extent it is the frame that End goes to, also when that
 * frame is shorter than an interval, where the index of the Out minus one would name the frame
 * before it. An Out past the end of the extent in ticks stops on the last frame of the extent.
 * An index past the safe integers goes by the tick instead.
 */
export function playbackStopTarget(
  source: PlaybackStopSource,
  inPts: Pts,
  outPts: Pts,
): PlaybackStopTarget | null {
  const { videoStartPts, videoTimeBase, videoDurationTicks } = source;
  if (
    !isPtsString(inPts) ||
    !isPtsString(outPts) ||
    !isPtsString(videoStartPts) ||
    !isPositiveRational(videoTimeBase)
  ) {
    return null;
  }
  const start = BigInt(videoStartPts);
  const inValue = BigInt(inPts);
  const out = BigInt(outPts);
  if (inValue >= out || out <= start) {
    return null;
  }
  // A segment that starts at or after the end of the extent in ticks holds no frame of the
  // extent, on the grid or off it.
  if (
    isTickCountString(videoDurationTicks) &&
    inValue >= start + BigInt(videoDurationTicks)
  ) {
    return null;
  }
  const fps = getNominalFrameRate(source);
  if (fps !== null && hasExactFrameGrid(source)) {
    // An audio source always has a last step. A video that is not longer than the margin has no last
    // frame.
    const reachesEnd =
      isTickCountString(videoDurationTicks) &&
      out - start >= BigInt(videoDurationTicks);
    let last =
      (reachesEnd ? lastAudioStep(source) : null) ??
      lastFrameIndexOfExtent(out - start, videoTimeBase, fps);
    if (last === null) {
      // No frame starts before the Out by more than the margin.
      return null;
    }
    if (isTickCountString(videoDurationTicks)) {
      const extentLast = lastFrameIndexOfExtent(
        BigInt(videoDurationTicks),
        videoTimeBase,
        fps,
      );
      if (extentLast !== null && extentLast < last) {
        last = extentLast;
      }
    }
    // The last frame must not lie before the frame that the seek to the In shows. Otherwise the
    // first frame of the playback would meet the stop, and the stop would seek out of the
    // segment.
    const inIndex =
      inValue <= start
        ? 0n
        : frameIndexOfTicks(inValue - start, videoTimeBase, fps, videoTimeBase);
    if (inIndex === null || last < capAudioStep(inIndex, source)) {
      return null;
    }
    if (last <= BigInt(Number.MAX_SAFE_INTEGER)) {
      return { kind: "frame", fps, lastFrame: Number(last) };
    }
  }
  return { kind: "tick", fps, out, lastTick: (out - 1n).toString() as Pts };
}

/**
 * True when `playSegment` can play the segment `[inPts, outPts)` on the source: the segment holds
 * a frame (playbackStopTarget). The window keyboard layer tests the same rule (ADR 026). The
 * action also needs an attached, ready element and a ready calibration, which the caller tests.
 */
export function canPlaySegment(
  source: PlaybackStopSource,
  inPts: Pts,
  outPts: Pts,
): boolean {
  return playbackStopTarget(source, inPts, outPts) !== null;
}

/**
 * The prediction of the last frame off the frame grid: true when the Out lies less than one and
 * a half nominal intervals after the start of the frame at `pts`. The next frame is expected one
 * interval later, so it would then be the Out or a later frame. The comparison is exact:
 * `(out - pts) * timeBase < 3 / (2 * rate)`.
 *
 * On the frame grid the same rule would name the last frame exactly, because a real frame start
 * lies less than one tick, and so less than half an interval, from its nominal start. Off the grid
 * it is a prediction, and the store pauses on a predicted frame with no seek, as on a proven one:
 * when the prediction is right, which is the usual case, that frame already holds the last tick
 * before the Out, and a seek to that tick would land on the frame on screen (ADR 022). A late
 * prediction lets the playback reach the Out, and the store seeks back from the Out frame. An early
 * one pauses one frame or more before the last frame. When the element has moved on before the
 * pause took effect, the browser presents a later frame. A later frame before the Out lies in the
 * segment at or before the real last frame, and it keeps the stop; it can still lie before the
 * real last frame. A later frame in the seek-back window is pulled back. When the element has not
 * moved on, the playback rests on the early frame. The half interval splits the two errors: a
 * frame is taken as the last frame when the Out is nearer to one interval after it than to two.
 */
function isPredictedLastFrame(
  pts: bigint,
  out: bigint,
  timeBase: Rational,
  fps: Rational,
): boolean {
  return (
    2n * (out - pts) * BigInt(timeBase.n) * BigInt(fps.n) <
    3n * BigInt(timeBase.d) * BigInt(fps.d)
  );
}

/**
 * The least distance in seconds past the Out that two rules of a segment playback read (ADR 026).
 * Each rule also uses one nominal interval when that is longer (playbackStopWindowSeconds).
 *
 * - The seek-back window of the "stopped" phase. A frame callback runs after the browser
 *   presented the frame, and the pause runs later still, so the paused position can lie some
 *   frames past the last frame: at 50 or 60 fps the delay of a callback is close to one frame.
 *   When the browser then presents the frame at that position, a frame that lies at most this
 *   distance past the Out is a frame of that delay, and the store seeks back from it. When the
 *   element paused after the Out, the window can also end at the paused position plus this same
 *   distance (stopWindowEndSeconds).
 * - The backstop of syncBrowserTime. A window that is hidden or minimized presents no frames, so
 *   no frame callback comes, and the sound would play past the Out. The approximate clock stops
 *   the playback when its position lies this distance past the Out. On a visible window the frame
 *   callbacks come for every frame, and the distance keeps two or more of them between the Out
 *   and the backstop at the usual rates.
 *
 * The picture follows the element clock while the decoder keeps up. When decoding lags, as with a
 * heavy file that a web view decodes in software, the picture can trail the clock by more than
 * this distance.
 */
const PLAYBACK_STOP_BACKSTOP_SECONDS = 0.1;

/** The distance past the Out of the seek-back window and of the backstop, in seconds. */
function playbackStopWindowSeconds(fps: Rational | null): number {
  return Math.max(PLAYBACK_STOP_BACKSTOP_SECONDS, fps === null ? 0 : fps.d / fps.n);
}

/**
 * The ADR 028 index of the frame at a presented PTS on the frame grid, counted from
 * videoStartPts, or -1 for a PTS before it. The index of a real frame is exact on the grid
 * (ADR 022), and this is the rule that End reads for the frame on screen (ADR 026).
 */
export function stopFrameIndexOfPts(
  source: PlaybackSource,
  fps: Rational,
  pts: Pts,
): number {
  const startPts = source.videoStartPts;
  if (startPts === null || !isPtsString(startPts) || !isPtsString(pts)) {
    return -1;
  }
  const index = frameIndexOfTicks(
    BigInt(pts) - BigInt(startPts),
    source.videoTimeBase,
    fps,
    source.videoTimeBase,
  );
  return index === null ? -1 : Number(index);
}

/**
 * True when a frame of a running segment playback meets the stop: it is the last frame of the
 * segment, or is predicted to be, or lies past it. applyPlaybackStop describes both rules. The
 * caller checks that `framePts` is a valid PTS.
 */
export function reachesStop(
  source: PlaybackSource,
  target: PlaybackStopTarget,
  framePts: Pts,
): boolean {
  if (target.kind === "frame") {
    return stopFrameIndexOfPts(source, target.fps, framePts) >= target.lastFrame;
  }
  const pts = BigInt(framePts);
  return (
    pts >= target.out - 1n ||
    (target.fps !== null &&
      isPredictedLastFrame(pts, target.out, source.videoTimeBase, target.fps))
  );
}

/**
 * True when the playback rests with a pause alone on the frame at a presented PTS, once the
 * stop is reached (applyPlaybackStop):
 *
 * - On the frame grid, the ADR 028 index of the frame is the index of the last frame.
 * - Off the grid, the frame starts before the Out. The playback reaches the stop on such a
 *   frame only when it starts at the last tick before the Out, which proves the last frame, or
 *   when the prediction names it (isPredictedLastFrame).
 *
 * The position of the element does not count. A frame callback runs after the browser
 * presented the frame, and the pause runs later still, so the paused position can lie past the
 * last frame while the picture still shows it. A seek from there could land on the frame on
 * screen, which can bring no frame callback (ADR 022). When the browser does present a later
 * frame, its callback comes in the "stopped" phase (isInStopWindow).
 */
export function isRestFrame(
  source: PlaybackSource,
  target: PlaybackStopTarget,
  framePts: Pts,
): boolean {
  if (target.kind === "frame") {
    return stopFrameIndexOfPts(source, target.fps, framePts) === target.lastFrame;
  }
  return isPtsString(framePts) && BigInt(framePts) < target.out;
}

/**
 * True when a settled frame in the "stopped" phase is a frame of the stop, which keeps it:
 *
 * - On the frame grid, the frame has the index of the last frame: the last frame shown again.
 * - Off the grid, the frame starts at or after the frame that the stop rested on, and before
 *   the Out. It is that frame shown again, or a later frame that the browser presents after the
 *   pause. After an early prediction, such a later frame lies in the segment at or before the
 *   real last frame, and it can still lie before it.
 *
 * A frame before the frame of the stop comes from a seek that the store did not make, as on
 * the grid.
 */
export function keepsStop(
  source: PlaybackSource,
  target: PlaybackStopTarget,
  stop: Extract<PlaybackStop, { phase: "stopped" }>,
  framePts: Pts,
): boolean {
  if (target.kind === "frame") {
    return stopFrameIndexOfPts(source, target.fps, framePts) === target.lastFrame;
  }
  if (!isPtsString(framePts) || !isPtsString(stop.restPts)) {
    return false;
  }
  const pts = BigInt(framePts);
  return pts >= BigInt(stop.restPts) && pts < target.out;
}

/**
 * The end of the seek-back window of a stop that rests with a pause alone, in seconds from
 * videoStartPts, or null when the Out has no safe elapsed time.
 *
 * The window reaches playbackStopWindowSeconds past the Out. When the element paused after
 * outPts, after a stall of the page or with a decoder that lags, the window reaches the
 * position where it paused, on the calibrated mapping, plus the same distance again, when that
 * is later. The frame that holds that position then lies in it. The browser normally
 * presents no later frame after the pause. The distance past the position allows for a
 * position that the web view reports as an estimate: with the media in another process, as
 * WKWebView runs it, `currentTime` right after a pause can lie a little before the position
 * where the element stops.
 *
 * `calibratedMediaTime` is the media time of videoStartPts, or null without a calibration.
 */
export function stopWindowEndSeconds(
  source: PlaybackSource,
  target: PlaybackStopTarget,
  outPts: Pts,
  position: number,
  calibratedMediaTime: number | null,
): number | null {
  const startPts = source.videoStartPts;
  if (startPts === null || !isPtsString(startPts)) {
    return null;
  }
  const outElapsed = ptsElapsedSeconds(outPts, startPts, source.videoTimeBase);
  if (outElapsed === null) {
    return null;
  }
  const windowSeconds = playbackStopWindowSeconds(target.fps);
  const fromOut = outElapsed + windowSeconds;
  if (
    calibratedMediaTime === null ||
    typeof position !== "number" ||
    !Number.isFinite(position)
  ) {
    return fromOut;
  }
  return Math.max(fromOut, position - calibratedMediaTime + windowSeconds);
}

/**
 * True when a settled frame in the "stopped" phase lies in the seek-back window: after the
 * last frame, and at or before the frame that holds the end of the window
 * (stopWindowEndSeconds).
 *
 * - On the frame grid, its ADR 028 index lies after the index of the last frame, and at or
 *   before the index of the frame that holds the end of the window.
 * - Off the grid, it starts at or after the Out, and at or before the end of the window.
 *
 * Such a frame is a frame that the browser presented after the pause, from a position that
 * the element reached before the pause took effect. The seek back from it goes to another
 * frame than the one on screen, so it brings a frame callback. A frame past the window comes
 * from a seek that the store did not make, such as one from the media controls of the system.
 */
export function isInStopWindow(
  source: PlaybackSource,
  target: PlaybackStopTarget,
  stop: Extract<PlaybackStop, { phase: "stopped" }>,
  framePts: Pts,
): boolean {
  const startPts = source.videoStartPts;
  const windowEnd = stop.windowEndSeconds;
  if (
    !isPtsString(framePts) ||
    startPts === null ||
    !isPtsString(startPts) ||
    windowEnd === null
  ) {
    return false;
  }
  if (target.kind === "frame") {
    const index = stopFrameIndexOfPts(source, target.fps, framePts);
    if (index <= target.lastFrame) {
      return false;
    }
    // The frame that holds the end of the window, by the ADR 028 rule.
    const margin = frameBoundaryMarginSeconds(target.fps, source.videoTimeBase);
    const windowEndFrame = Math.floor(
      ((windowEnd + margin) * target.fps.n) / target.fps.d,
    );
    return index <= windowEndFrame;
  }
  if (BigInt(framePts) < target.out) {
    return false;
  }
  const elapsed = ptsElapsedSeconds(framePts, startPts, source.videoTimeBase);
  return elapsed !== null && elapsed <= windowEnd;
}

/**
 * True when the last frame of the segment is the last frame of the video: the Out lies at or
 * after the end of the extent in ticks, so no frame of the video follows the segment. On the
 * frame grid, the last frame is the last frame of the extent (the rule of End, ADR 026). Off
 * the grid, the Out lies at or after `videoStartPts + videoDurationTicks`. False when the probe
 * gives no extent in ticks.
 *
 * The element can play on after that frame, because the audio can last longer than the video.
 * The picture then keeps the last frame of the video, which is the last frame of the segment,
 * so a seek to it would land on the frame on screen.
 */
export function endsWithVideo(
  source: PlaybackSource,
  target: PlaybackStopTarget,
): boolean {
  const extent = source.videoDurationTicks;
  const startPts = source.videoStartPts;
  if (!isTickCountString(extent) || startPts === null || !isPtsString(startPts)) {
    return false;
  }
  if (target.kind === "frame") {
    const extentLast = lastFrameIndexOfExtent(
      BigInt(extent),
      source.videoTimeBase,
      target.fps,
    );
    return extentLast !== null && BigInt(target.lastFrame) >= extentLast;
  }
  return target.out >= BigInt(startPts) + BigInt(extent);
}

/**
 * True when the element stands at least playbackStopWindowSeconds past the media time of the
 * Out, on the calibrated mapping: the rule of the backstop (applyPlaybackStopBackstop).
 * `calibratedMediaTime` is the media time of videoStartPts, or null without a calibration.
 */
export function isPastStopWindow(
  source: PlaybackSource,
  target: PlaybackStopTarget,
  stop: PlaybackStop,
  position: number,
  calibratedMediaTime: number | null,
): boolean {
  const startPts = source.videoStartPts;
  if (
    calibratedMediaTime === null ||
    startPts === null ||
    typeof position !== "number" ||
    !Number.isFinite(position)
  ) {
    return false;
  }
  const outTime = ptsToMediaTime(
    stop.outPts,
    startPts,
    calibratedMediaTime,
    source.videoTimeBase,
  );
  return (
    outTime !== null && position >= outTime + playbackStopWindowSeconds(target.fps)
  );
}
