/**
 * The frame step of the playback store (ADR 022, ADR 026): the seek of a step, its cue and its
 * display target, or the pause of a step at an edge.
 *
 * `frameStepTarget.ts` finds where a step goes. This module reads the facts that a step starts
 * from, and it applies the result to the store and to the element. It keeps no state.
 */

import type { Rational } from "@/types/project";
import { scrubCue } from "./cue";
import { nominalStepBounds, type BrowserTimeline } from "./frameStepGeometry";
import {
  frameStepDisplaySeconds,
  frameStepMovesNothing,
  frameStepTarget,
  type FrameStepRequest,
  type FrameStepStart,
} from "./frameStepTarget";
import type { FrameTable } from "./frameTable";
import type { IssuedSeek } from "./issuedSeek";
import type { SeekQueue } from "./seekQueue";
import type {
  FrameStepOutcome,
  PlaybackMediaElement,
  PlaybackSource,
  PlaybackState,
  PlaybackStoreState,
} from "./types";

/** What the store knows of the attached element, for a frame step. */
export interface FrameStepAttachment {
  /** The media time of videoStartPts (ADR 003), or null without a calibration. */
  readonly calibratedMediaTime: number | null;
  readonly timeline: BrowserTimeline;
  /** The real video frames of a MediaSource source, or null (syncFrameTable). */
  readonly frameTable: FrameTable | null;
}

/**
 * The parts of the store that a frame step uses.
 *
 * The seek of a step, its cue and a write can each run a listener that changes the store. So `get`
 * and `attachment` give the values of the moment of the call.
 */
export interface FrameStepStore {
  readonly get: () => PlaybackStoreState;
  readonly set: (partial: Partial<PlaybackState>) => void;
  readonly attachment: () => FrameStepAttachment;
  /** True when a seek keeps the playback running (SeekOptions.keepPlaying). */
  readonly seekKeepsPlaying: (
    element: PlaybackMediaElement,
    scrub: boolean,
    keepPlaying: boolean | undefined,
  ) => boolean;
  readonly issuedSeek: IssuedSeek;
  readonly seekQueue: SeekQueue;
}

/**
 * Runs one frame step and tells what it did. It counts from the presented frame and the display
 * target of `state`, which the caller read before the step.
 */
export type StepToFrame = (
  request: FrameStepRequest,
  state: PlaybackState,
  source: PlaybackSource,
  element: PlaybackMediaElement,
  fps: Rational,
) => FrameStepOutcome;

/**
 * Creates the frame step of seekNominal and seekToFrameIndex once the calibration has left
 * "calibrating", on the frame grid or off it (ADR 022). The caller checks the source, the
 * element, the readiness and the nominal rate, and passes them.
 *
 * A relative request steps `deltaFrames` frames from the frame the step starts from. An
 * absolute request goes to nominal frame `frameIndex` of the grid, and only on the grid; off
 * it the request does nothing. Both share every rule of `frameStepTarget.ts`: the start frame,
 * the aim in the target frame, the clamps, the edge no-op and the display target. The absolute
 * request takes its direction from the start frame, so a target that is the start frame is the
 * edge no-op of ADR 022 and ADR 026: a seek to the frame on screen, or to the frame of the
 * pending exact seek, does nothing. During playback that rule still holds while the element is
 * inside the start frame, and the request only pauses. Once the element has left the start
 * frame, an absolute request seeks back to it.
 *
 * An audio source is always on the grid, with its steps as the frames (ADR 109). Its first and
 * its last step are exact. So its clamps and its edge compare steps, and no position of the
 * element. After a segment, the player stands at the Out, which can be the start of the step
 * behind the one on screen. A step forward goes there, though the position does not change. An
 * absolute request does not come here: `seekToFrameIndex` seeks to the PTS of the step.
 *
 * An absolute request with `keepPlaying`, while the store plays, never pauses: its seek plays
 * on, and its edge no-op does nothing at all (seekKeepsPlaying). A relative step always
 * pauses.
 */
export function createFrameStep({
  get,
  set,
  attachment,
  seekKeepsPlaying,
  issuedSeek,
  seekQueue,
}: FrameStepStore): StepToFrame {
  return (request, state, source, element, fps) => {
    const pending = seekQueue.pendingSeek();
    const position = pending?.mediaTime ?? issuedSeek.repairedPosition(element);
    if (typeof position !== "number" || !Number.isFinite(position)) {
      return "none";
    }

    const { calibratedMediaTime, timeline, frameTable } = attachment();
    const calibratedOrigin =
      state.calibrationStatus === "ready" ? calibratedMediaTime : null;
    const bounds = nominalStepBounds(source, calibratedOrigin, timeline);
    const start: FrameStepStart = {
      source,
      fps,
      isPlaying: state.isPlaying,
      calibratedOrigin,
      onScreen:
        pending === null && state.seekTargetSeconds === null
          ? state.presentedFrame
          : null,
      position,
      stepStart: Math.max(Math.min(position, bounds.upper), bounds.lower),
      bounds,
    };
    const target = frameStepTarget(request, start, element, frameTable);
    if (target === null) {
      return "none";
    }

    // A held backward step plays no cue, and it stops the cue that sounds (FrameStepOptions).
    // Audio does not play backwards, so each backward request would seek the cue and play a
    // forward snippet over the frame just left, with no fade, and a held key or a held step
    // button would sound as a stutter. A single backward step, and the first step of a hold,
    // keep their cue (ADR 019).
    const silencesCue =
      request.kind === "relative" && request.held && target.direction < 0;
    // A jump with keepPlaying while the store plays seeks and plays on (seekKeepsPlaying). A
    // jump is an exact seek, never a scrub seek.
    const keepsPlaying =
      request.kind === "absolute" &&
      seekKeepsPlaying(element, false, request.keepPlaying);

    // A step at the first or the last frame of the source cannot move it. Such a step does
    // nothing to the position. It dispatches no seek, keeps presentedFrame and
    // seekTargetSeconds, and requests no cue. A seek that lands on the frame already on
    // screen can produce no RVFC callback (ADR 022), so dispatching it would leave
    // presentedFrame null and the edit actions disabled, and each press would play the
    // ADR 019 cue again at the same position. Before the anchor is taken, the step does not
    // reach this line: its action defers it, with the same edge rule on the frames it counts.
    // ADR 021 makes each key press one step; at an edge there is no frame to step to, so a
    // press that does not move keeps that rule.
    //
    // A pending scrub target does not count: fastSeek lands on a keyframe and not on its
    // target, so an exact seek is still required (ADR 022).
    if (pending?.scrub !== true && frameStepMovesNothing(request, start, target)) {
      // A frame step means that the user stops to look at frames (ADR 019, ADR 022), so an
      // edge press during playback still pauses, as the seek path does. pause stops the cue
      // and invalidates a pending play promise, and it does not touch presentedFrame. A held
      // backward press at the first frame also stops the cue: the step that reached that
      // frame can still sound. A jump that keeps playing moves nothing here, so the playback
      // goes on: the element is still inside the frame that the jump names.
      if (keepsPlaying) {
        return "edge";
      }
      if (state.isPlaying) {
        get().pause();
      } else if (silencesCue) {
        scrubCue.stop();
      }
      return "edge";
    }

    // The step stays exact: it assigns currentTime through the helper with scrub false
    // (ADR 019, ADR 022).
    if (!seekQueue.dispatchSeek(element, target.time, false, keepsPlaying)) {
      return "none";
    }

    // A relative step is a frame step, and it requests the cue (ADR 019), except a held
    // backward step, which stops it (silencesCue). An absolute target is a jump, as a click on
    // the ruler is, and it requests none: seekToFrameIndex stopped the cue as seekToPts does.
    if (silencesCue) {
      scrubCue.stop();
    } else if (request.kind === "relative") {
      // A frame step: the default kind of the request, whose long lag limit keeps a held key
      // continuous (ADR 019).
      scrubCue.request(target.time, target.direction > 0 ? 1 : -1);
    }

    // Do not update inferred PTS optimistically after assigning currentTime.
    //
    // The seek ran since the step read the attachment, so the start of the timeline is read
    // again here.
    const seekTargetSeconds = frameStepDisplaySeconds(
      start,
      target,
      attachment().timeline.originSeconds,
    );
    set({
      isPlaying: keepsPlaying,
      error: null,
      presentedFrame: null,
      seekTargetSeconds,
    });
    return "stepped";
  };
}
