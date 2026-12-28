/**
 * The steps of a sequence of several audio clips (ADR 109).
 *
 * The page reads a sequence as one source (`virtualMediaOf`). For several audio clips, that source has no
 * rate: the steps of each clip count from its own start, and a clip is rarely a whole number of steps
 * long. So a rule that needs the step of a place on the sequence takes it from here.
 *
 * A place is a count of ticks from the start of the sequence, in the virtual time base (ADR 052). The
 * arithmetic is exact, because the preview takes a place down to a tick of the source. A place that is one
 * virtual tick early can then be in the step in front.
 */

import {
  audioStepOfTicks,
  audioStepRate,
  audioStepTicks,
  lastAudioStep,
} from "@/features/media/audioSource";
import type { VirtualTimeline } from "@/features/timeline/virtualTime";
import { roundedQuotient } from "@/lib/time";
import type { Rational, TickCount } from "@/types/project";

/** The facts of a source that its steps need. The probe of a source has them. */
export interface SequenceStepSource {
  readonly audioOnly?: boolean;
  readonly videoTimeBase: Rational | null | undefined;
  readonly videoDurationTicks?: TickCount | null;
}

export interface SequenceAudioSteps {
  /** The place where the last step of the sequence starts. End goes there. */
  readonly last: bigint;
  /**
   * The place where the step that holds a place starts. A mark there has this PTS. The junction of two
   * clips belongs to the later clip, and the end of the sequence belongs to its last step.
   */
  readonly stepAt: (ticks: bigint) => bigint;
  /**
   * The place of the step that is a whole number of `seconds` behind the step of a place, or in front of it
   * for a negative number. Null for a target that is outside the sequence.
   *
   * Inside a clip, the jump is a whole number of steps, and it stops at the first and at the last step of
   * the clip. So a jump and the same jump back return to the first step, when neither stopped there. In
   * another clip, the steps count from another start. The jump then goes to the step that a click at the
   * time of the target shows.
   */
  readonly jump: (ticks: bigint, seconds: number) => bigint | null;
}

/** One clip of the sequence, with the facts of its steps. */
interface StepClip {
  /** The place where the clip starts. A clip is a whole source, so its step 0 starts there too. */
  readonly startTicks: bigint;
  /** The virtual ticks of one tick of the source. */
  readonly scale: bigint;
  readonly timeBase: Rational;
  readonly rate: Rational;
  /** The last step (`lastAudioStep`). */
  readonly last: bigint;
}

/**
 * The steps of a sequence of several audio clips, or null for every other timeline. One audio clip has the
 * rules of `audioSource.ts`.
 *
 * @param sources The probe of each source, by source ID.
 */
export function sequenceAudioSteps(
  virtual: VirtualTimeline | null | undefined,
  sources: Readonly<Record<string, { readonly probe: SequenceStepSource }>>,
): SequenceAudioSteps | null {
  if (virtual == null || virtual.clips.length < 2 || virtual.totalTicks === null) {
    return null;
  }
  const { timeBase: laneTimeBase, totalTicks } = virtual;
  const clips: StepClip[] = [];
  for (const { sourceId, startTicks, scale } of virtual.clips) {
    const source = sources[sourceId]?.probe;
    const timeBase = source?.videoTimeBase;
    if (source === undefined || timeBase == null) {
      return null;
    }
    const last = lastAudioStep({ ...source, videoTimeBase: timeBase });
    if (last === null) {
      return null;
    }
    clips.push({ startTicks, scale, timeBase, rate: audioStepRate(timeBase), last });
  }

  /** The last clip that starts at a place or in front of it, or the first clip. */
  const clipAt = (ticks: bigint): StepClip => {
    let found = clips[0];
    for (const clip of clips) {
      if (clip.startTicks > ticks) {
        break;
      }
      found = clip;
    }
    return found;
  };
  const placeOf = (clip: StepClip, step: bigint): bigint =>
    clip.startTicks + audioStepTicks(step, clip.timeBase) * clip.scale;
  /** The step of a clip that holds a place. A place between two ticks belongs to the tick in front of it. */
  const stepOf = (clip: StepClip, ticks: bigint): bigint =>
    audioStepOfTicks((ticks - clip.startTicks) / clip.scale, clip.timeBase, clip.last);

  const lastClip = clips[clips.length - 1];
  return {
    last: placeOf(lastClip, lastClip.last),
    stepAt: (ticks) => {
      const clip = clipAt(ticks);
      return placeOf(clip, stepOf(clip, ticks));
    },
    jump: (ticks, seconds) => {
      const clip = clipAt(ticks);
      const step = stepOf(clip, ticks);
      const n = BigInt(clip.rate.n);
      const d = BigInt(clip.rate.d);
      const moved = BigInt(seconds) * n;
      // The time counts from the exact start of the step, which can lie between two ticks. So one virtual
      // tick has `parts` parts here. The place of a time is the nearest tick, as that of a pixel is.
      const parts = n * BigInt(laneTimeBase.n);
      const time =
        clip.startTicks * parts + (step * d + moved) * BigInt(laneTimeBase.d);
      const place = roundedQuotient(time, parts);
      if (place < 0n || place >= totalTicks) {
        return null;
      }
      const other = clipAt(place);
      if (other !== clip) {
        return placeOf(other, stepOf(other, place));
      }
      const target = step + roundedQuotient(moved, d);
      return placeOf(clip, target < 0n ? 0n : target > clip.last ? clip.last : target);
    },
  };
}
