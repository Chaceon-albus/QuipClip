/**
 * The run of a deferred navigation once the calibration settles (ADR 003, ADR 022, ADR 063).
 *
 * `navigationRequests.ts` keeps the request, and `deferredNavigationTarget.ts` finds the seek that
 * it runs as. This module sends it through the actions of the store. It keeps no state.
 */

import { ptsToMediaTime } from "@/lib/time";
import { scrubCue } from "./cue";
import {
  approximateSeekTarget,
  ptsShowsAnchorFrame,
  settleDeferredSeek,
  type NavigationAttachment,
  type SettledSeek,
} from "./deferredNavigationTarget";
import type { NavigationRequests } from "./navigationRequests";
import type { SeekQueue } from "./seekQueue";
import type { PlaybackState, PlaybackStoreState } from "./types";

/**
 * The parts of the store that the run of a deferred navigation uses.
 *
 * A write and an action can each run a listener that navigates again or replaces the element. So
 * `get` and `attachment` give the values of the moment of the call, and the marks of `navigation`
 * tell what a listener did.
 */
export interface DeferredNavigationStore {
  readonly get: () => PlaybackStoreState;
  readonly set: (partial: Partial<PlaybackState>) => void;
  readonly attachment: () => NavigationAttachment;
  readonly navigation: NavigationRequests;
  readonly seekQueue: SeekQueue;
}

/**
 * Creates the function that runs the deferred navigation once the calibration has left
 * "calibrating", through the ordinary actions, so every rule of those actions applies: the
 * coalesced seeks, the frame grid, the clamps and the edges of a step (ADR 022). The seek goes
 * first, and the steps count from it (settleDeferredSeek). It does nothing when no request waits.
 *
 * The executed step requests the cue once, as every step does (ADR 019), and the deferred
 * presses requested none. The scrub audio element mounts only after the calibration leaves
 * "calibrating", which happens in this same call, and the PCM cue of a native source on
 * macOS is installed after it. So the element cue keeps the request until its element
 * mounts, and the router hands it to a cue that it installs in that time (ADR 078).
 *
 * A seek with steps after it gives the element one seek, not two. Its target goes in as the
 * queued seek, the pending target that seekNominal counts from (ADR 022), and the step
 * replaces it. A step that cannot move from that target, at an edge, leaves it queued; the
 * seek then runs alone. A dropped seek leaves the steps to count from the frame on screen.
 */
export function createDeferredNavigationRun({
  get,
  set,
  attachment,
  navigation,
  seekQueue,
}: DeferredNavigationStore): () => void {
  const runSeek = (settled: SettledSeek): void => {
    if (settled.kind === "pts") {
      const before = navigation.mark();
      get().seekToPts(settled.pts, {
        scrub: settled.scrub,
        ...(settled.stepCue === undefined ? {} : { stepCue: settled.stepCue }),
      });
      // A seek that seekToPts sent shows the display target of the request until its frame
      // comes, so the playhead does not move to the middle of the frame and back (ADR 070).
      // An accepted seek raises the revision once. A listener of its write that navigated
      // raised it again, and its own target then stays.
      if (
        settled.displaySeconds !== undefined &&
        navigation.navigationsSince(before) === 1 &&
        get().seekTargetSeconds !== null
      ) {
        set({ seekTargetSeconds: settled.displaySeconds });
      }
    } else {
      get().seekApproximate(settled.seconds, { scrub: settled.scrub });
    }
  };

  const runSteps = (frames: number): void => {
    navigation.runDeferredSteps(() => {
      get().seekNominal(frames);
    });
  };

  return () => {
    const entry = navigation.takeWaiting();
    if (entry === null) {
      return;
    }
    const taken = navigation.mark();
    // The deferred request and its display target go. The action that runs sets its own.
    set({ hasDeferredNavigation: false, seekTargetSeconds: null });
    // A listener of that write that navigated sent a newer request, which replaces this one
    // (beginNavigation). A listener that replaced the element took the attachment that the
    // request belongs to (noteAttachmentChange).
    if (
      navigation.navigationsSince(taken) !== 0 ||
      !navigation.isSameAttachment(taken)
    ) {
      return;
    }
    const state = get();
    const attached = attachment();
    const { source, calibratedMediaTime } = attached;
    if (
      !source ||
      !attached.element ||
      !state.isReady ||
      state.calibrationStatus === "calibrating"
    ) {
      return;
    }
    const seek =
      entry.seek === null ? null : settleDeferredSeek(entry.seek, state, attached);
    // A step across a join to the first frame of a source lands on the frame that the anchor
    // shows, so it needs no seek (settleDeferredSeek), but it is still a frame step and its
    // cue plays (ADR 078).
    if (
      seek === null &&
      entry.frames === 0 &&
      entry.seek !== null &&
      entry.seek.kind === "pts" &&
      entry.seek.stepCue !== undefined &&
      state.calibrationStatus === "ready" &&
      calibratedMediaTime !== null &&
      !state.isPlaying &&
      ptsShowsAnchorFrame(entry.seek.pts, source)
    ) {
      scrubCue.request(calibratedMediaTime, entry.seek.stepCue);
    }
    if (entry.frames === 0) {
      if (seek !== null) {
        runSeek(seek);
      }
      return;
    }
    if (seek === null) {
      runSteps(entry.frames);
      return;
    }
    const startPts = source.videoStartPts;
    const seekMediaTime =
      seek.kind === "approximate"
        ? approximateSeekTarget(seek.seconds, attached.timeline)
        : calibratedMediaTime === null || startPts === null
          ? null
          : ptsToMediaTime(
              seek.pts,
              startPts,
              calibratedMediaTime,
              source.videoTimeBase,
            );
    // An action that accepts the request raises the revision once. Any other count after it
    // means that a listener of its write navigated, or that the action refused the request,
    // and the rest of the request does not run. Nor does it run on another attachment.
    const restMayRun = (): boolean =>
      navigation.navigationsSince(taken) === 1 && navigation.isSameAttachment(taken);
    if (seekMediaTime === null) {
      runSeek(seek);
      if (restMayRun()) {
        runSteps(entry.frames);
      }
      return;
    }
    const seekStaysQueued = seekQueue.runWithQueuedTarget(
      { mediaTime: seekMediaTime, scrub: seek.scrub },
      () => {
        runSteps(entry.frames);
      },
    );
    if (seekStaysQueued && restMayRun()) {
      runSeek(seek);
    }
  };
}
