/**
 * The rules of an audio source on the page (ADR 109): a source whose file has audio and no pictures.
 */

import { isTickCountString, ptsToBigInt, roundedQuotient } from "@/lib/time";
import {
  frameBoundaryMarginSeconds,
  frameIndexOfTicks,
  isFrameGridExact,
  lastFrameIndexOfExtent,
} from "@/lib/timecode";
import type { Pts, Rational, TickCount } from "@/types/project";

/** One step is 10 ms. */
const STEP_RATE: Rational = Object.freeze({ n: 100, d: 1 });

/**
 * The steps of an audio source whose times have `timeBase`. For the page, a step is a frame at this
 * rate. It is no fact of the file, so the backend does not send it, and the project file does not have
 * it.
 *
 * One step is 10 ms. Where one tick is about half of that or longer, as for an MP3 in an AVI, a step of
 * 10 ms has no tick of its own (`isFrameGridExact`). Each tick is a step there.
 */
export function audioStepRate(timeBase: Rational): Rational {
  return isFrameGridExact(STEP_RATE, timeBase)
    ? STEP_RATE
    : { n: timeBase.d, d: timeBase.n };
}

/**
 * The ticks from the start PTS of an audio source to the PTS of a step: the tick that is nearest to the
 * start of the step. A mark on the step has this PTS.
 */
export function audioStepTicks(step: bigint, timeBase: Rational): bigint {
  const rate = audioStepRate(timeBase);
  return roundedQuotient(
    step * BigInt(rate.d) * BigInt(timeBase.d),
    BigInt(rate.n) * BigInt(timeBase.n),
  );
}

/** `audioStepTicks` in seconds. */
export function audioStepSeconds(step: number, timeBase: Rational): number {
  const ticks = audioStepTicks(BigInt(step), timeBase);
  return (Number(ticks) * timeBase.n) / timeBase.d;
}

/**
 * A place that is nearer than 1 ns to the start of a sample or of a step is at that start. The error of a
 * double is less in a source of up to 30 days.
 */
export const PLACE_TOLERANCE_SECONDS = 1e-9;

/**
 * The ticks from the start PTS of an audio source to a place, `seconds` behind the start, or null for a
 * place that is not the time of a PTS. The page keeps the time of a PTS as a double, and this finds the
 * PTS again. A tick can be 1 ns, so only the last digits of the double can differ. With such ticks, the
 * start of a sample can be as near as that to the next PTS. It then counts as that PTS, which gives the
 * next sample.
 */
export function audioTicksAt(seconds: number, timeBase: Rational): bigint | null {
  const ticks = Math.round((seconds * timeBase.d) / timeBase.n);
  if (!Number.isSafeInteger(ticks)) {
    return null;
  }
  const distance = Math.abs((ticks * timeBase.n) / timeBase.d - seconds);
  return distance <= seconds * 2 ** -50 ? BigInt(ticks) : null;
}

/**
 * The step that holds a place in an audio source, `seconds` behind its start (ADR 028). The caller applies
 * the last step.
 *
 * Where 10 ms is not a whole number of ticks, the PTS directly in front of a step can be exactly at the
 * margin of that step. With doubles alone, such a place can come out in either step. So this counts from
 * the PTS of the place with whole numbers.
 */
export function audioStepAt(seconds: number, timeBase: Rational): number {
  const rate = audioStepRate(timeBase);
  const ticks = audioTicksAt(seconds, timeBase);
  const step =
    ticks === null ? null : frameIndexOfTicks(ticks, timeBase, rate, timeBase);
  if (step !== null) {
    return Number(step);
  }
  const margin = frameBoundaryMarginSeconds(rate, timeBase) + PLACE_TOLERANCE_SECONDS;
  return Math.floor(((seconds + margin) * rate.n) / rate.d);
}

/** The facts of a source that give its last step. The probe of the source has them. */
export interface AudioExtentSource {
  readonly audioOnly?: boolean;
  readonly videoTimeBase: Rational;
  readonly videoDurationTicks?: TickCount | null;
}

/**
 * The last step of an audio source, or null for a video source.
 *
 * No place in an audio source has a later step (ADR 109). The rule of ADR 028 gives one for the exact end,
 * and its margin can give one for a place directly in front of the end. Such a place belongs to this
 * step. A video has no such limit, because its reported extent can leave out frames that the file has.
 */
export function lastAudioStep(source: AudioExtentSource): bigint | null {
  const { audioOnly, videoTimeBase, videoDurationTicks } = source;
  if (audioOnly !== true || !isTickCountString(videoDurationTicks)) {
    return null;
  }
  // An extent that is not longer than the margin has no last frame. Its one step is step 0.
  return (
    lastFrameIndexOfExtent(
      BigInt(videoDurationTicks),
      videoTimeBase,
      audioStepRate(videoTimeBase),
    ) ?? 0n
  );
}

/** The facts of a source that give the PTS of a step. The probe of the source has them. */
export type AudioStepSource = AudioExtentSource & {
  readonly videoStartPts: Pts | null;
};

/**
 * The PTS of a step of an audio source: the value that a mark on the step has. A step behind the last one
 * gives the last one. Null for a video source.
 */
export function audioStepPts(source: AudioStepSource, step: bigint): bigint | null {
  const last = lastAudioStep(source);
  if (last === null || source.videoStartPts === null) {
    return null;
  }
  const ticks = audioStepTicks(step > last ? last : step, source.videoTimeBase);
  return ptsToBigInt(source.videoStartPts) + ticks;
}

/** The PTS of the last step of an audio source, or null for a video source (`lastAudioStep`). */
export function lastAudioStepPts(source: AudioStepSource): bigint | null {
  const last = lastAudioStep(source);
  return last === null ? null : audioStepPts(source, last);
}

/**
 * The PTS of the step that the player reports for a place in an audio source, `seconds` behind its start.
 * Null for a video source, and for a value that is no place.
 */
export function audioStepPtsAt(
  source: AudioStepSource,
  seconds: number,
): bigint | null {
  return Number.isFinite(seconds)
    ? audioStepPts(
        source,
        BigInt(Math.max(0, audioStepAt(seconds, source.videoTimeBase))),
      )
    : null;
}

/**
 * The step that holds a tick of an audio source, `ticks` behind its start PTS (ADR 028). A tick in front of
 * the start has step 0, and no tick has a step behind `last` (`lastAudioStep`).
 */
export function audioStepOfTicks(
  ticks: bigint,
  timeBase: Rational,
  last: bigint,
): bigint {
  const step =
    ticks > 0n
      ? (frameIndexOfTicks(ticks, timeBase, audioStepRate(timeBase), timeBase) ?? 0n)
      : 0n;
  return step > last ? last : step;
}

/** The step of a place in a source, `index` by the rule of ADR 028, with the limit of `lastAudioStep`. */
export function capAudioStep(index: bigint, source: AudioExtentSource): bigint {
  const last = lastAudioStep(source);
  return last !== null && index > last ? last : index;
}

/**
 * The nominal frame that holds a place in a source, `seconds` behind frame 0, by the rule of ADR 028: the
 * place plus the frame boundary margin, times the rate, rounded down. The rate stays the exact rational of
 * the probe. An audio source has the rule of its player (`audioStepAt`), with the limit of `lastAudioStep`.
 */
export function nominalFrameAt(
  source: AudioExtentSource,
  seconds: number,
  rate: Rational,
): number {
  const { audioOnly, videoTimeBase } = source;
  if (audioOnly !== true) {
    const margin = frameBoundaryMarginSeconds(rate, videoTimeBase);
    return Math.floor(((seconds + margin) * rate.n) / rate.d);
  }
  const step = audioStepAt(seconds, videoTimeBase);
  const last = lastAudioStep(source);
  return last === null ? step : Math.min(step, Number(last));
}
