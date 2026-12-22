/**
 * The start of a cue on a clip (ADR 091, "A jump"): the target of the jump to that subtitle, and
 * the time that the label of its row names.
 *
 * With an exact frame grid (ADR 022), the target is a nominal frame of the source of the clip. The
 * rules prefer a frame that starts inside the cue, so the preview shows the subtitle:
 *
 * 1. A cue that starts at 0 has frame 0. No frame shows before it.
 * 2. The first frame that starts 2 ms or more after the start of the cue. The frames of some
 *    recordings start up to 1.33 ms before their nominal start (ADR 022).
 * 3. When that frame starts at or after the end of the cue, or lies after the last frame of the
 *    clip: the first frame that starts at or after the start of the cue.
 * 4. When that frame does not fit either: the frame that holds the start of the cue, or the last
 *    frame of the clip when the cue starts after it. Such a frame can start before the cue.
 *
 * With no exact grid, the target is the time of the start. The target always holds that time too,
 * because the playback needs it when the clip has no calibration. The playback chooses the seek
 * when the element of the clip is ready (`SequencePlayback.seekToClipTime`).
 *
 * All arithmetic on frames is BigInt, so a frame boundary has no rounding error (ADR 002). The
 * module has no React, DOM or store dependency.
 */

import type { MediaProbe } from "@/features/media/types";
import { getNominalFrameRate, hasExactFrameGrid } from "@/features/playback/store";
import type { ClipTime } from "@/features/sequence/playback";
import {
  isPtsString,
  isTickCountString,
  isValidApproximateDuration,
  secondsToTicks,
} from "@/lib/time";
import {
  lastFrameIndexOfApproximateExtent,
  lastFrameIndexOfExtent,
} from "@/lib/timecode";
import type { Rational } from "@/types/project";

/** The least time from the start of a cue to the nominal start of its frame, in milliseconds. */
export const CUE_FRAME_MARGIN_MS = 2;

/** The facts of the probe that decide the frame of a cue. */
export type CueStartProbe = Pick<
  MediaProbe,
  | "avgFrameRate"
  | "rFrameRate"
  | "videoTimeBase"
  | "videoStartPts"
  | "videoEndPts"
  | "videoDurationTicks"
  | "approximateDurationSeconds"
>;

/** The start of a cue on its clip. */
export interface CueStart {
  /** The target of the jump to the subtitle. */
  readonly target: ClipTime;
  /**
   * The seconds from the start of the clip that the label of the row names: the nominal start of
   * the frame of the target, or the start of the cue with no exact grid.
   */
  readonly labelSeconds: number;
}

/**
 * The last nominal frame of the source, or null when no extent is known. The extent is the first
 * one that the probe gives, in the order of a clip on the timeline (`layoutSequence`).
 */
function lastFrameOf(probe: CueStartProbe, rate: Rational): bigint | null {
  const { videoStartPts, videoEndPts, videoDurationTicks, videoTimeBase } = probe;
  if (isPtsString(videoStartPts) && isPtsString(videoEndPts)) {
    const ticks = BigInt(videoEndPts) - BigInt(videoStartPts);
    if (ticks > 0n) {
      return lastFrameIndexOfExtent(ticks, videoTimeBase, rate);
    }
  }
  if (isTickCountString(videoDurationTicks) && BigInt(videoDurationTicks) > 0n) {
    return lastFrameIndexOfExtent(BigInt(videoDurationTicks), videoTimeBase, rate);
  }
  const ticks = isValidApproximateDuration(probe.approximateDurationSeconds)
    ? secondsToTicks(probe.approximateDurationSeconds, videoTimeBase)
    : null;
  return ticks === null
    ? null
    : lastFrameIndexOfApproximateExtent(BigInt(ticks), videoTimeBase, rate);
}

/** The frame of a cue on the exact grid of `rate`. See the module comment for the rules. */
function frameOfCue(
  startMs: number,
  endMs: number,
  rate: Rational,
  lastFrame: bigint | null,
): bigint {
  if (startMs <= 0) {
    return 0n;
  }
  // Frame k starts at k * 1000 * rate.d / rate.n milliseconds.
  const n = BigInt(rate.n);
  const interval = 1000n * BigInt(rate.d);
  const firstFrameFrom = (ms: number): bigint =>
    (BigInt(ms) * n + interval - 1n) / interval;
  const fits = (frame: bigint): boolean =>
    frame * interval < BigInt(endMs) * n && (lastFrame === null || frame <= lastFrame);
  for (const ms of [startMs + CUE_FRAME_MARGIN_MS, startMs]) {
    const frame = firstFrameFrom(ms);
    if (fits(frame)) {
      return frame;
    }
  }
  const holding = (BigInt(startMs) * n) / interval;
  return lastFrame !== null && holding > lastFrame ? lastFrame : holding;
}

/**
 * The start of the cue from `startMs` to `endMs` on a clip of the source of `probe`. The two times
 * are whole milliseconds from the start PTS of the video.
 */
export function cueStartOf(
  { startMs, endMs }: { readonly startMs: number; readonly endMs: number },
  probe: CueStartProbe,
): CueStart {
  const seconds = startMs / 1000;
  const rate = getNominalFrameRate(probe);
  if (rate === null || !hasExactFrameGrid(probe)) {
    return { target: { seconds, frameIndex: null }, labelSeconds: seconds };
  }
  const frameIndex = Number(frameOfCue(startMs, endMs, rate, lastFrameOf(probe, rate)));
  return {
    target: { seconds, frameIndex },
    labelSeconds: (frameIndex * rate.d) / rate.n,
  };
}
