/**
 * The nominal frame rate of a source and the frame grid that it gives (ADR 022, ADR 028).
 *
 * Every function here is pure: it reads the probe facts of a source and no playback state.
 */

import { isPositiveRational } from "@/features/media";
import { audioStepSeconds, lastAudioStep } from "@/features/media/audioSource";
import { isTickCountString, rationalsEqual } from "@/lib/time";
import { isFrameGridExact, lastFrameIndexOfExtent } from "@/lib/timecode";
import type { Rational } from "@/types/project";
import type { PlaybackSource } from "./types";

/**
 * Chooses valid avgFrameRate then rFrameRate for nominal navigation hints.
 * Returns null when neither frame rate is valid (ADR 003).
 */
export function getNominalFrameRate(
  source: Pick<PlaybackSource, "avgFrameRate" | "rFrameRate">,
): Rational | null {
  if (
    source.avgFrameRate &&
    Number.isSafeInteger(source.avgFrameRate.n) &&
    source.avgFrameRate.n > 0 &&
    Number.isSafeInteger(source.avgFrameRate.d) &&
    source.avgFrameRate.d > 0
  ) {
    return source.avgFrameRate;
  }
  if (
    source.rFrameRate &&
    Number.isSafeInteger(source.rFrameRate.n) &&
    source.rFrameRate.n > 0 &&
    Number.isSafeInteger(source.rFrameRate.d) &&
    source.rFrameRate.d > 0
  ) {
    return source.rFrameRate;
  }
  return null;
}

/**
 * True when the source reports a valid average frame rate and a valid real frame rate, and the
 * two differ. The source then has a variable frame rate: the frame timecode falls back to
 * milliseconds (ADR 028), and a nominal frame step does not use the frame grid (ADR 022).
 */
export function hasVariableFrameRate(
  source: Pick<PlaybackSource, "avgFrameRate" | "rFrameRate">,
): boolean {
  const { avgFrameRate, rFrameRate } = source;
  return (
    isPositiveRational(avgFrameRate) &&
    isPositiveRational(rFrameRate) &&
    !rationalsEqual(avgFrameRate, rFrameRate)
  );
}

/** True when the source reports a frame rate the nominal step can use. */
export function hasNominalFrameRate(
  source: Pick<PlaybackSource, "avgFrameRate" | "rFrameRate"> | null | undefined,
): boolean {
  if (!source) {
    return false;
  }
  return getNominalFrameRate(source) !== null;
}

/**
 * True when the source meets the two conditions of the frame grid that do not depend on the
 * calibration (ADR 022): the rate is constant, and the grid is exact on the video time base
 * (isFrameGridExact). A nominal step, and seekToFrameIndex, use the grid when this holds and the
 * calibration is also ready, because frame 0 of the grid starts at the calibrated first frame.
 */
export function hasExactFrameGrid(
  source: Pick<PlaybackSource, "avgFrameRate" | "rFrameRate" | "videoTimeBase">,
): boolean {
  const fps = getNominalFrameRate(source);
  return (
    fps !== null &&
    !hasVariableFrameRate(source) &&
    isFrameGridExact(fps, source.videoTimeBase)
  );
}

/**
 * Half the nominal frame interval of the source, the tolerance of the self-check of a known
 * anchor (ADR 046). Without a nominal rate it is 20 ms, half a frame at 25 fps.
 */
export function halfFrameSeconds(source: PlaybackSource): number {
  const rate = getNominalFrameRate(source);
  return rate === null ? 0.02 : rate.d / rate.n / 2;
}

/**
 * Seconds from the start of nominal frame 0 to the middle of nominal frame `frameIndex`:
 * (frameIndex + 1/2) * frameRate.d / frameRate.n, written as
 * ((2 * frameIndex + 1) * frameRate.d) / (2 * frameRate.n).
 *
 * The numerator and the denominator are integers. While both are safe integers, both are exact
 * doubles, and the one division rounds the exact rational quotient once.
 */
export function nominalFrameMiddleSeconds(
  frameIndex: number,
  frameRate: Rational,
): number {
  return ((2 * frameIndex + 1) * frameRate.d) / (2 * frameRate.n);
}

/**
 * Seconds from the start of frame 0 to the place in frame `frameIndex` where a step on the frame grid
 * puts the element: the middle of the frame, which no rounding of a container or of a web view moves
 * to another frame. An audio source has neither rounding. So a step there goes to the PTS of the step, and a
 * playback from it leaves nothing out (ADR 109).
 */
export function frameAimSeconds(
  { audioOnly, videoTimeBase }: Pick<PlaybackSource, "audioOnly" | "videoTimeBase">,
  frameIndex: number,
  frameRate: Rational,
): number {
  return audioOnly === true
    ? audioStepSeconds(frameIndex, videoTimeBase)
    : nominalFrameMiddleSeconds(frameIndex, frameRate);
}

/**
 * The latest nominal frame of a position in a source: the last step of an audio source, or no limit for a
 * video (`lastAudioStep`).
 */
export function latestFrameIndex(source: PlaybackSource): number {
  const last = lastAudioStep(source);
  return last === null ? Number.POSITIVE_INFINITY : Number(last);
}

/**
 * The index of the last nominal frame of the extent that the probe reports in ticks
 * (`lastFrameIndexOfExtent`), the frame that End goes to on the frame grid (ADR 026), or null
 * when the source reports no valid extent in ticks, or the index is not a safe integer.
 *
 * A frame step reads it so that the last frame a step reaches, and the frame that a step
 * clamped at the end shows, are that frame, and not the nominal frame that holds the end
 * position. The end position lies one interval after the start of the last frame, so the
 * frame that holds it by the ADR 028 margin is the frame after the last one, which does not
 * exist.
 */
export function extentLastFrameIndex(
  source: PlaybackSource,
  fps: Rational,
): number | null {
  const extent = source.videoDurationTicks;
  if (!isTickCountString(extent)) {
    return null;
  }
  const index = lastFrameIndexOfExtent(BigInt(extent), source.videoTimeBase, fps);
  return index !== null && index <= BigInt(Number.MAX_SAFE_INTEGER)
    ? Number(index)
    : null;
}
