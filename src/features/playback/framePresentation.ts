/**
 * What a presented frame does to the playback store (ADR 003, ADR 022): the first frame callback
 * takes the calibration anchor, a later one infers its PTS, and a callback that is evidence against
 * the anchor or the mapping ends the calibration.
 *
 * `calibrationAnchor.ts`, `firstFrameCheck.ts` and `calibrationRecovery.ts` own the state of the
 * calibration and decide. This module reads their answers in the order of ADR 003, publishes the
 * result, and runs a navigation that waited for it. It keeps no state. The actions of the store test
 * the source and the element first, and end the priming play.
 */

import { isPtsString, mediaTimeToPts } from "@/lib/time";
import type { CalibrationAnchor } from "./calibrationAnchor";
import type { CalibrationRecovery } from "./calibrationRecovery";
import type { FirstFrameCheck } from "./firstFrameCheck";
import type { FrameTable } from "./frameTable";
import type { IssuedSeek } from "./issuedSeek";
import { knownAnchor } from "./knownAnchor";
import { presentedFrameHoldsPosition } from "./presentedFramePosition";
import type { SeekQueue } from "./seekQueue";
import type { SegmentStop } from "./segmentStop";
import type {
  PlaybackMediaElement,
  PlaybackSource,
  PlaybackState,
  PresentedFrame,
} from "./types";

/** What the store has attached, for a presented frame. */
export interface FramePresentationAttachment {
  readonly source: PlaybackSource | null;
  /** The real video frames of a MediaSource source, or null (syncFrameTable). */
  readonly frameTable: FrameTable | null;
}

/**
 * The parts of the store that a presented frame uses.
 *
 * A write, and the navigation that waited for the anchor, can each run a listener that seeks or
 * replaces the element. So `get` and `attachment` give the values of the moment of the call.
 */
export interface FramePresentationStore {
  readonly get: () => PlaybackState;
  readonly set: (partial: Partial<PlaybackState>) => void;
  readonly attachment: () => FramePresentationAttachment;
  readonly anchor: CalibrationAnchor;
  readonly firstFrameCheck: FirstFrameCheck;
  readonly recovery: CalibrationRecovery;
  readonly seekQueue: SeekQueue;
  /** Reads the position of the element at the moment of the call (issuedSeek.ts). */
  readonly repairedPosition: IssuedSeek["repairedPosition"];
  /** Runs the navigation that waited for the anchor. It does nothing when none waits. */
  readonly runDeferredNavigation: () => void;
  readonly applyPlaybackStop: SegmentStop["applyPlaybackStop"];
}

/** The steps of the store that belong to the presented frames and to their calibration. */
export interface FramePresentation {
  /**
   * Takes a frame callback of the attached element of `source` (syncPresentedFrame). The callback
   * names a frame at `mediaTime`. `sourceRevisionKey` is the key that came with the callback. Each
   * denial goes to that key, also when a listener replaced the attached source in the meantime.
   *
   * `element` is the element of the callback. `settled` is true when no seek runs or waits. The
   * store reads it from the attached element right after the end of the priming play, which can
   * replace that element.
   */
  readonly presentFrame: (
    sourceRevisionKey: string,
    source: PlaybackSource,
    element: PlaybackMediaElement,
    mediaTime: number,
    settled: boolean,
  ) => void;
  /**
   * Clears the display target of a seek that the element ended, when the frame at the position of the
   * element is known (syncSeeked, ADR 022). Each test of a frame reads the position again, and a
   * calibration that is not ready reads none.
   */
  readonly settleSeekTarget: (element: PlaybackMediaElement) => void;
  /**
   * Ends the calibration of the attached element with no frame callback, and runs a navigation that
   * waited for the anchor on the approximate path. `recoverable` is true when a new element can
   * still calibrate the source (ADR 063).
   */
  readonly loseCalibration: (recoverable: boolean) => void;
}

/** Creates the presentation of the frames of one store. */
export function createFramePresentation({
  get,
  set,
  attachment,
  anchor,
  firstFrameCheck,
  recovery,
  seekQueue,
  repairedPosition,
  runDeferredNavigation,
  applyPlaybackStop,
}: FramePresentationStore): FramePresentation {
  /**
   * The pending display target to keep when the calibration stops holding, or undefined to
   * keep the current one (ADR 022).
   *
   * While the calibration holds, seekToPts and a nominal step report their display target
   * from the calibrated first frame, and a step reports the nominal start of its target
   * frame. Without a calibration, the playhead counts from the start of the timeline, the
   * axis of the approximate clock. A target that is still pending when the calibration
   * stops holding therefore moves to that axis: the position of the last accepted request,
   * measured from the start of the timeline. After play there is no such request; the
   * target then stays until the next seeked event or frame callback clears it.
   */
  const timelineAxisTargetOnCalibrationLoss = (): number | undefined => {
    const state = get();
    const accepted = seekQueue.lastAcceptedSeek();
    if (
      state.calibrationStatus !== "ready" ||
      state.seekTargetSeconds === null ||
      accepted === null
    ) {
      return undefined;
    }
    return Math.max(0, accepted.mediaTime - anchor.timelineOriginSeconds());
  };

  /**
   * Ends the calibration at a frame callback, or keeps it unavailable. `settled` is true when no seek
   * runs or waits, so the display target goes.
   *
   * Write the unavailable state only when it is not already the state, or when
   * clearing a non-null seek target once settled (ADR 022). RVFC fires for every
   * presented frame, and an unchanged partial still allocates a state and notifies everyone.
   * loseCalibration has no such test, because no frame callback runs it.
   *
   * `evidence` is true when the callback gave evidence against the mapping of the source,
   * or the source cannot calibrate. The calibration is then not recoverable, so
   * canRecalibrate goes false, also when the state was already unavailable (ADR 063).
   *
   * The anchor stays here. A caller drops it first where the callback makes the anchor itself wrong.
   */
  const markUnavailable = (settled: boolean, evidence: boolean): void => {
    if (evidence) {
      recovery.noteLoss(false);
    }
    const state = get();
    const shouldClearTarget = settled && state.seekTargetSeconds !== null;
    // A target that stays pending moves to the axis of the approximate clock. The write
    // happens only on the change from ready, which the first test below already covers.
    const retarget = settled ? undefined : timelineAxisTargetOnCalibrationLoss();
    if (
      state.calibrationStatus !== "unavailable" ||
      state.presentedFrame !== null ||
      shouldClearTarget ||
      (evidence && state.canRecalibrate)
    ) {
      set({
        calibrationStatus: "unavailable",
        presentedFrame: null,
        // The flag is true only while calibrating. runDeferredNavigation below reads the
        // request itself, not this flag.
        hasDeferredNavigation: false,
        // Without the calibration no presented frame names the last frame of a segment,
        // so a segment playback goes on as a normal playback (ADR 026).
        playbackStop: null,
        ...(settled
          ? { seekTargetSeconds: null }
          : retarget !== undefined
            ? { seekTargetSeconds: retarget }
            : {}),
      });
    }
    // A navigation deferred while the anchor was open now runs on the approximate path.
    runDeferredNavigation();
  };

  const loseCalibration = (recoverable: boolean): void => {
    recovery.noteLoss(recoverable);
    // Read before the status changes: a pending target moves to the axis of the approximate
    // clock only when the calibration held until now.
    const retarget = timelineAxisTargetOnCalibrationLoss();
    anchor.drop();
    set({
      calibrationStatus: "unavailable",
      presentedFrame: null,
      hasDeferredNavigation: false,
      playbackStop: null,
      ...(retarget !== undefined ? { seekTargetSeconds: retarget } : {}),
    });
    // A navigation deferred while the anchor was open now runs on the approximate path.
    runDeferredNavigation();
  };

  /** Clears the display target at a settled callback that gives no frame. */
  const clearSettledTarget = (settled: boolean): void => {
    if (settled && get().seekTargetSeconds !== null) {
      set({ seekTargetSeconds: null });
    }
  };

  const presentFrame = (
    sourceRevisionKey: string,
    source: PlaybackSource,
    element: PlaybackMediaElement,
    mediaTime: number,
    settled: boolean,
  ): void => {
    if (typeof mediaTime !== "number" || !Number.isFinite(mediaTime) || mediaTime < 0) {
      // An RVFC callback that reports no usable mediaTime is a property of the source,
      // so the denial holds for every later attachment of it (ADR 003).
      recovery.deny(sourceRevisionKey);
      anchor.drop();
      markUnavailable(settled, true);
      return;
    }

    // If source does not have videoStartPts, precision is unavailable
    if (
      source.videoStartPts === null ||
      !isPtsString(source.videoStartPts) ||
      get().calibrationStatus === "unavailable"
    ) {
      // An attach with no valid start already made the calibration final. An unavailable
      // state keeps the kind of its cause.
      markUnavailable(settled, false);
      return;
    }

    // A source with a known anchor (ADR 046, ADR 107) takes it at the first callback too, if that
    // callback comes before the metadata granted it, and then infers this frame as every
    // later one.
    const known = knownAnchor(source);
    if (known !== null && anchor.mediaTime() === null) {
      anchor.takeKnown(known);
      if (get().calibrationStatus === "calibrating") {
        set({ calibrationStatus: "ready", hasDeferredNavigation: false });
        runDeferredNavigation();
      }
    }

    // A listener of those writes can replace the attachment, so the rest reads the source again, as
    // it reads the anchor. Without a source or a start PTS, no mapping is left for this callback.
    const attached = attachment().source;
    if (attached === null || attached.videoStartPts === null) {
      return;
    }
    const startPts = attached.videoStartPts;

    // The self-check of a known anchor: the first frame callback reports the frame that the
    // first window presents first, whose media time the page read from its first moof. In a
    // native source it reports the picture of the anchor (primeFirstFrame). A play, or a seek to
    // another frame, before that callback can make it name another time, and the check is then
    // skipped (firstFrameCheck.ts).
    if (known !== null) {
      const callback = firstFrameCheck.checkCallback(attached, mediaTime);
      if (callback === "mismatch") {
        // The calibration becomes unavailable for this attachment only. A reload after a
        // decode stall checks the first frame of its new element again. The mismatch is
        // evidence against the mapping, so no recalibration follows it (ADR 063).
        anchor.drop();
        markUnavailable(settled, true);
        return;
      }
      if (callback === "clock") {
        clearSettledTarget(settled);
        return;
      }
    }

    const calibratedMediaTime = anchor.mediaTime();
    if (calibratedMediaTime === null) {
      // First presented frame establishes calibration anchor
      const firstFrame = anchor.takeFirstFrame(mediaTime, startPts);
      if (firstFrame === null) {
        // The guard refused the anchor, so the preview falls back to the approximate clock. A
        // refused first callback is evidence that the first callback can come late on this
        // source, so no recalibration follows it (ADR 063).
        markUnavailable(settled, true);
        return;
      }
      set({
        calibrationStatus: "ready",
        presentedFrame: firstFrame,
        hasDeferredNavigation: false,
        ...(settled ? { seekTargetSeconds: null } : {}),
      });
      // A navigation deferred while the anchor was open now runs on the calibrated path.
      runDeferredNavigation();
      return;
    }

    // Subsequent frame presentation
    if (get().calibrationStatus !== "ready") {
      clearSettledTarget(settled);
      return;
    }

    const inferredPts = mediaTimeToPts(
      mediaTime,
      calibratedMediaTime,
      startPts,
      attached.videoTimeBase,
    );

    if (inferredPts === null) {
      // The mapping of this source cannot be converted safely, which no later attachment
      // of the same file changes (ADR 003).
      recovery.deny(sourceRevisionKey);
      markUnavailable(settled, true);
      return;
    }

    const frame: PresentedFrame = { mediaTime, inferredSourcePts: inferredPts };
    if (!anchor.recordFrame(frame)) {
      // Distinct RVFC presented frames inferred the same source PTS -> disable precision.
      // ADR 003 disables it for that source, so record it against the source revision key.
      recovery.deny(sourceRevisionKey);
      markUnavailable(settled, true);
      return;
    }

    // The last frame of a playback can come while the seek behind that playback waits
    // (waitsToSettle, ADR 108). The element is about to leave this frame, so no edit action may
    // read it. The anchor keeps it as the last frame for a seek that lands on it: that seek may
    // bring no callback, and settleSeekTarget then restores the frame.
    if (seekQueue.isSettling(element)) {
      return;
    }

    set({
      presentedFrame: frame,
      ...(settled ? { seekTargetSeconds: null } : {}),
    });

    // A frame that arrives while a seek runs or waits can come from before that seek, such as
    // the seek to the In of a segment playback, so only a settled frame meets the stop. Its
    // media time and the position of the element are on the same timeline, so the stop
    // compares them as they are (ADR 074).
    if (settled) {
      applyPlaybackStop(inferredPts, mediaTime);
    }
  };

  const settleSeekTarget = (element: PlaybackMediaElement): void => {
    const { source, frameTable } = attachment();
    if (source === null) {
      return;
    }
    const state = get();
    // Each call reads the position again, because the element can move between the two tests
    // below. A position kept from the first test could restore a frame that the element left.
    const holdsPosition = (frame: PresentedFrame | null): boolean =>
      presentedFrameHoldsPosition(
        {
          source,
          calibratedOrigin:
            state.calibrationStatus === "ready" ? anchor.mediaTime() : null,
          frameTable,
        },
        frame,
        repairedPosition(element),
      );

    // In non-ready calibration states, seeked clears the target. In the ready state the
    // frame callback clears it, because a callback for an intermediate frame of a queued
    // seek can still arrive, and a cleared target would move the playhead back. When the
    // callback of the seek ran while the element still reported seeking, it kept the
    // target, and a paused element may present no later frame. seeked then clears the
    // target when the frame that the callback reported holds the position that the seek
    // reached (presentedFrameHoldsPosition). A frame from before the seek that lies
    // elsewhere keeps it, and the callback of the frame of the seek clears it later.
    if (state.calibrationStatus !== "ready" || holdsPosition(state.presentedFrame)) {
      set({ seekTargetSeconds: null });
      return;
    }

    // A paused seek that lands on the frame on screen may bring no frame callback, and
    // the seek set presentedFrame to null, so the edit actions would stay disabled until
    // the next seek. The last frame that a frame callback confirmed is restored when it
    // holds the position that the seek reached, by the same rule. After the seek the
    // browser shows the frame that holds the position, so that frame is the frame on
    // screen. Its PTS was inferred from its mediaTime when its callback ran, and nothing
    // here infers a PTS from currentTime (ADR 003). The bookkeeping of the distinct
    // frames is not touched: a later callback of the same frame repeats its mediaTime and
    // is not a distinct frame. Neither the store nor the element may report playback:
    // during playback the frame on screen moves on, and the callbacks of the playback
    // report it.
    const lastFrame = anchor.lastFrame();
    if (
      state.presentedFrame === null &&
      !state.isPlaying &&
      element.paused !== false &&
      lastFrame !== null &&
      holdsPosition(lastFrame)
    ) {
      // A new object, as each frame callback publishes one.
      set({ presentedFrame: { ...lastFrame }, seekTargetSeconds: null });
    }
  };

  return { presentFrame, settleSeekTarget, loseCalibration };
}
