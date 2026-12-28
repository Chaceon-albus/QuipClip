/**
 * The times of an audio source in its player (ADR 109): its samples at 48000 Hz, its steps, and the
 * media time, which is 0 at the start PTS.
 *
 * Sample `n` of a PCM window lies at `n / 48000` seconds of the absolute source time. The start PTS
 * can lie between two samples. The player counts from the sample nearest to it, so each window has
 * a whole number of samples, and `phase` keeps the distance, at most half a sample.
 *
 * The store sends an edit point and a step as the media time of a PTS, a double. The player finds the PTS
 * again. It gets the sample and the step of a PTS, and the step of a sample, with whole numbers only. So
 * a playback that stops at a PTS and one that starts there agree, and the step is the one that the page
 * has for this place (ADR 028).
 */

import type { MediaProbe } from "@/features/media";
import {
  audioStepAt,
  audioStepRate,
  audioStepSeconds,
  audioTicksAt,
  PLACE_TOLERANCE_SECONDS,
} from "@/features/media/audioSource";
import { PCM_SAMPLE_RATE } from "@/features/playback/mse/pcmCue";
import {
  isPtsString,
  isTickCountString,
  ptsToBigInt,
  roundedQuotient,
} from "@/lib/time";
import { frameIndexOfTicks, lastFrameIndexOfExtent } from "@/lib/timecode";
import type { Pts, Rational } from "@/types/project";

/** The facts of the probe that give the times of the source. */
export type AudioTimelineSource = Pick<
  MediaProbe,
  "videoStartPts" | "videoTimeBase" | "videoDurationTicks"
>;

/** A place where the playback stops: an Out, or the end of the source. */
export interface AudioLimit {
  /** The first sample that does not play. */
  readonly sample: number;
  readonly mediaTime: number;
  /** The last step in front of the place. */
  readonly lastStep: number;
}

export interface AudioTimeline {
  /** The media time of the exact end of the source. */
  readonly durationSeconds: number;
  readonly end: AudioLimit;
  /**
   * The Out of a segment playback as a limit. Null for an Out at the end of the source or behind
   * it, where the playback ends as without an Out.
   */
  readonly outAt: (outPts: Pts) => AudioLimit | null;
  /** The first sample that a playback from a media time plays: the first one that is not in front of it. */
  readonly sampleAt: (mediaTime: number) => number;
  /** The media time of the start of a sample, and 0 for one in front of the start PTS. */
  readonly mediaTimeOf: (sample: number) => number;
  /** The absolute source time of the media time 0, which is the time of the start PTS. */
  readonly originSeconds: number;
  /** The absolute source time of a sample, for the request of a window. */
  readonly sourceSecondsOf: (sample: number) => number;
  /** The step that holds a media time (ADR 028). The caller applies the last step. */
  readonly stepAt: (mediaTime: number) => number;
  /** The step that holds the start of a sample, as `stepAt`. */
  readonly stepOfSample: (sample: number) => number;
  /** The media time of the PTS of a step: the tick nearest to its start. */
  readonly stepMediaTime: (step: number) => number;
}

/**
 * The ticks of a source are fewer than this. So the four roundings from a PTS to its media time and back
 * make an error of a quarter of a tick at most, and the player finds each PTS again. With a tick of 1 ns,
 * the limit is more than 6 days.
 */
const TICK_LIMIT = 2 ** 49;
/** The backend takes no sample that is as far as this from the time 0 (`sample_of` in Rust). */
const SAMPLE_LIMIT = 2 ** 51;

/** The first whole number that is not less than `numerator / denominator`, for a positive denominator. */
function ceiledQuotient(numerator: bigint, denominator: bigint): bigint {
  // A division of two `bigint` values rounds toward zero.
  return (numerator > 0n ? numerator + denominator - 1n : numerator) / denominator;
}

/**
 * Returns the times of a source, or null when the player cannot count them: no length, or a time that is
 * too large. The page does not import such a source (`isMediaProbe`).
 */
export function createAudioTimeline(source: AudioTimelineSource): AudioTimeline | null {
  const {
    videoStartPts: startPts,
    videoTimeBase: timeBase,
    videoDurationTicks: durationTicks,
  } = source;
  if (!isPtsString(startPts) || !isTickCountString(durationTicks)) {
    return null;
  }
  const rate = audioStepRate(timeBase);
  // A PTS is at sample `pts * scale / denominator` of the absolute source time.
  const scale = BigInt(timeBase.n) * BigInt(PCM_SAMPLE_RATE);
  const denominator = BigInt(timeBase.d);
  const start = ptsToBigInt(startPts);
  const origin = roundedQuotient(start * scale, denominator);
  const phase = Number(start * scale - origin * denominator) / Number(denominator);

  /** The time of one part. A tick and a sample have a whole number of parts. */
  const partTimeBase: Rational = { n: 1, d: PCM_SAMPLE_RATE * timeBase.d };

  const secondsOf = (ticks: bigint): number =>
    (Number(ticks) * timeBase.n) / timeBase.d;
  /** The first sample that is not in front of a PTS. */
  const sampleOfTicks = (ticks: bigint): number =>
    Number(ceiledQuotient((start + ticks) * scale, denominator) - origin);
  const limitAt = (ticks: bigint): AudioLimit => {
    // An extent that is not longer than the margin of ADR 028 has no last frame. It has step 0 here.
    const lastStep = lastFrameIndexOfExtent(ticks, timeBase, rate) ?? 0n;
    return {
      sample: sampleOfTicks(ticks),
      mediaTime: secondsOf(ticks),
      lastStep: Number(lastStep),
    };
  };

  const length = BigInt(durationTicks);
  const end = limitAt(length);
  if (
    length <= 0n ||
    length >= TICK_LIMIT ||
    !Number.isSafeInteger(partTimeBase.d) ||
    Math.abs(Number(origin)) >= SAMPLE_LIMIT ||
    Math.abs(Number(origin) + end.sample) >= SAMPLE_LIMIT
  ) {
    return null;
  }
  return {
    durationSeconds: end.mediaTime,
    end,
    outAt: (outPts) => {
      const ticks = isPtsString(outPts) ? ptsToBigInt(outPts) - start : length;
      return ticks >= length ? null : limitAt(ticks);
    },
    sampleAt: (mediaTime) => {
      const ticks = audioTicksAt(mediaTime, timeBase);
      return ticks === null
        ? Math.max(
            0,
            Math.ceil((mediaTime - PLACE_TOLERANCE_SECONDS) * PCM_SAMPLE_RATE + phase),
          )
        : sampleOfTicks(ticks);
    },
    mediaTimeOf: (sample) => Math.max(0, (sample - phase) / PCM_SAMPLE_RATE),
    originSeconds: (Number(origin) + phase) / PCM_SAMPLE_RATE,
    sourceSecondsOf: (sample) => (Number(origin) + sample) / PCM_SAMPLE_RATE,
    stepAt: (mediaTime) => audioStepAt(mediaTime, timeBase),
    stepOfSample: (sample) => {
      const parts = (origin + BigInt(sample)) * denominator - start * scale;
      // Sample 0 can lie in front of the start PTS.
      return Number(frameIndexOfTicks(parts, partTimeBase, rate, timeBase) ?? 0n);
    },
    stepMediaTime: (step) => audioStepSeconds(step, timeBase),
  };
}
