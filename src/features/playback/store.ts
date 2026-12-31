/**
 * Playback store managing active media element attachment, readiness lifecycle,
 * synchronous playback, PTS calibration, RVFC presentation, seekToPts, and nominal seek hints.
 *
 * Implements ADR 002, ADR 003, and ADR 007 with strict source-element concurrency guards.
 *
 * `seekQueue.ts` schedules the seeks of the element, `issuedSeek.ts` sends and repairs them,
 * `frameStep.ts` steps to a frame, and `segmentStop.ts` stops a segment playback.
 * `navigationRequests.ts` keeps a navigation that waits for the calibration or for a new element,
 * and `deferredNavigationRun.ts` runs it.
 *
 * `calibrationAnchor.ts` keeps the anchor and its guard, `firstFrameCheck.ts` checks a known anchor,
 * and `calibrationRecovery.ts` keeps the denials and decides whether a new element can calibrate a
 * source. `firstFramePriming.ts` plays a paused element to its first frame, and
 * `framePresentation.ts` publishes what each presented frame does to the calibration.
 */

import { useStore } from "zustand";
import { createStore, type StoreApi } from "zustand/vanilla";
import { getSourceRevisionKey } from "@/features/media";
import { audioStepPts } from "@/features/media/audioSource";
import {
  isPtsString,
  ptsElapsedSeconds,
  ptsFromBigInt,
  ptsToMediaTime,
} from "@/lib/time";
import type { Pts } from "@/types/project";
import { createCalibrationAnchor } from "./calibrationAnchor";
import { createCalibrationRecovery } from "./calibrationRecovery";
import { scrubCue } from "./cue";
import { createDeferredNavigationRun } from "./deferredNavigationRun";
import {
  approximateSeekTarget,
  deferredDisplaySeconds,
  deferredStepGeometry,
  type DeferredNavigation,
  type DeferredSeek,
  type NavigationAttachment,
} from "./deferredNavigationTarget";
import { createFirstFrameCheck } from "./firstFrameCheck";
import { createFirstFramePriming } from "./firstFramePriming";
import { getNominalFrameRate, hasExactFrameGrid } from "./frameGrid";
import { createFramePresentation } from "./framePresentation";
import { createFrameStep, type StepToFrame } from "./frameStep";
import type { BrowserTimeline } from "./frameStepGeometry";
import type { FrameTable } from "./frameTable";
import { createIssuedSeek } from "./issuedSeek";
import { knownAnchor } from "./knownAnchor";
import { isAtMediaEnd } from "./mediaEnd";
import { createNavigationRequests } from "./navigationRequests";
import {
  approximateReloadTarget,
  exactNavigation,
  replacementTarget,
} from "./reloadTarget";
import { createScrubBurst } from "./scrubBurst";
import { NOMINAL_STEP_EDGE_TOLERANCE_SECONDS, seekAimSeconds } from "./seekGeometry";
import { createSeekQueue } from "./seekQueue";
import { createSegmentStop } from "./segmentStop";
import { canPlaySegment } from "./segmentStopTarget";
import type {
  CalibrationStatus,
  FrameIndexSeekOptions,
  FrameStepOptions,
  FrameStepOutcome,
  PlaybackErrorCode,
  PlaybackMediaElement,
  PlaybackSource,
  PlaybackState,
  PlaybackStop,
  PlaybackStoreState,
  SeekOptions,
} from "./types";

// The pure rules that other modules read through the store.
export { FIRST_FRAME_PRIMING_RATE } from "./firstFramePriming";
export {
  getNominalFrameRate,
  hasExactFrameGrid,
  hasNominalFrameRate,
  hasVariableFrameRate,
} from "./frameGrid";
export {
  ANCHOR_TOLERANCE_SECONDS,
  NOMINAL_STEP_EDGE_TOLERANCE_SECONDS,
  SAME_PRESENTATION_TOLERANCE_SECONDS,
  SEEK_AIM_SECONDS,
  SEEK_REPAIR_OFFSET_SECONDS,
} from "./seekGeometry";
export { canPlaySegment, type PlaybackStopSource } from "./segmentStopTarget";

/**
 * Factory function creating a vanilla Zustand store instance for playback state.
 *
 * The attached HTMLVideoElement/PlaybackMediaElement, active PlaybackSource, and calibration
 * anchor are kept strictly in the store factory closure to ensure that the public state
 * remains fully serializable.
 *
 * @param initialState Optional initial state overrides for testing.
 */
export function createPlaybackStore(
  initialState?: Partial<PlaybackState>,
): StoreApi<PlaybackStoreState> {
  let attachedSource: PlaybackSource | null = null;
  let attachedElement: PlaybackMediaElement | null = null;
  let activeSourceRevisionKey: string | null = null;
  let playSessionId = 0;
  // The number of the last segment playback that the store accepted (ADR 074). It only goes up,
  // and no detach or reset sets it back, so the store never gives one number two times.
  let lastSegmentPlaybackId = initialState?.segmentPlayback?.id ?? 0;
  // The navigation that waits for the calibration anchor, the reload of the preview, and the
  // counts of the navigations and of the attachments (navigationRequests.ts).
  const navigation = createNavigationRequests();
  // The real video frames of the attached element of a MediaSource source (syncFrameTable), or
  // null. A relative frame step moves by them (ADR 022, ADR 046).
  let frameTable: FrameTable | null = null;
  // The media time of videoStartPts, its guard, the start of the browser media timeline and the
  // last confirmed frame (calibrationAnchor.ts, ADR 003).
  const anchor = createCalibrationAnchor();
  // The self-check of a known anchor at the first frame callback (firstFrameCheck.ts, ADR 046).
  const firstFrameCheck = createFirstFrameCheck();
  // The denials of precise editing, the cause of the last loss of the calibration and the automatic
  // recalibration of the source (calibrationRecovery.ts, ADR 003, ADR 063).
  const recovery = createCalibrationRecovery();

  return createStore<PlaybackStoreState>()((setState, get) => {
    /**
     * Writes a partial state, together with the two fields that follow from it and from the
     * closure (ADR 063):
     *
     * - `canRecalibrate`: a recoverable calibration, a ready element, no decode stall and no
     *   reload (CalibrationRecovery.isRecoverable).
     * - `isRecalibrating`: the reload of a recalibration is in progress.
     *
     * Each of them goes into the write only when it changes, because syncPresentedFrame writes
     * once for each frame. A write that changes nothing at all is skipped. A calibration that
     * becomes ready also permits one more automatic recalibration of the source (see
     * CalibrationRecovery.noteReady). Every change of the closure that these fields read is
     * followed by a write.
     */
    const set = (partial: Partial<PlaybackState>): void => {
      const state = get();
      const calibrationStatus = partial.calibrationStatus ?? state.calibrationStatus;
      if (calibrationStatus === "ready") {
        recovery.noteReady();
      }
      const isReady = partial.isReady ?? state.isReady;
      const decodeStall =
        partial.decodeStall === undefined ? state.decodeStall : partial.decodeStall;
      const reload = navigation.reload();
      const canRecalibrate =
        recovery.isRecoverable(attachedSource, calibrationStatus) &&
        isReady &&
        decodeStall === null &&
        reload === null;
      const isRecalibrating = reload?.recalibration === true;
      if (
        canRecalibrate === state.canRecalibrate &&
        isRecalibrating === state.isRecalibrating
      ) {
        if (Object.keys(partial).length > 0) {
          setState(partial);
        }
        return;
      }
      setState({
        ...partial,
        ...(canRecalibrate !== state.canRecalibrate ? { canRecalibrate } : {}),
        ...(isRecalibrating !== state.isRecalibrating ? { isRecalibrating } : {}),
      });
    };

    /**
     * True while the attached element waits for its replacement by a recalibration: the reload
     * started, and the pane has not detached the old element yet (ADR 063). The store then treats
     * that element as a stalled one.
     */
    const isRetired = (): boolean =>
      attachedElement !== null &&
      navigation.reload()?.phase === "requested" &&
      get().decodeStall === null;

    /**
     * True while the attached element does not play or seek again: it is stalled (decodeStall,
     * ADR 039), or a recalibration retired it (ADR 063).
     */
    const isElementGone = (): boolean => get().decodeStall !== null || isRetired();

    /**
     * Drops a deferred navigation that still waits, for a navigation that the store runs at once
     * because the calibration is not "calibrating" (ADR 063, "The latest request wins at each
     * report"). The store publishes a calibration that leaves "calibrating", or a ready element,
     * before it runs the deferred navigation. A listener that seeks on that report sends the
     * latest request, so the older deferred request must not run after it. runDeferredNavigation
     * takes its entry out before it calls the actions, so its own calls drop nothing.
     */
    const dropWaitingNavigation = (): void => {
      navigation.beginNavigation();
      navigation.dropWaiting();
      if (get().hasDeferredNavigation) {
        set({ hasDeferredNavigation: false });
      }
    };

    /**
     * Invalidates a pending play promise (playSessionId) and pauses `element`. It writes no state:
     * the caller publishes `isPlaying` with its own fields.
     */
    const pausePlaySession = (element: PlaybackMediaElement): void => {
      playSessionId++;
      try {
        element.pause();
      } catch {
        // Ignore DOM exception
      }
    };

    /**
     * The handoff of a reload to its new element once that element is ready (ADR 039, ADR 063):
     * the attach of an element that already has its metadata, or syncReady. The request of the
     * reload becomes the deferred navigation before the caller publishes `isReady`, and the reload
     * ends. Returns the fields that the caller writes together with `isReady`, and whether the
     * request runs at once after that write (runDeferredNavigation).
     *
     * The request runs at the calibration anchor exactly as a request that arrived before the
     * anchor (ADR 022): the element stays at the start until the first frame callback, and a
     * target in the anchor frame is dropped there. When the calibration is not open, it runs at
     * once on the approximate path, or on the known anchor (ADR 046). A listener of the ready
     * report that seeks sends the latest request: during the calibration it replaces the deferred
     * navigation, and otherwise it runs at once and drops it (dropWaitingNavigation).
     *
     * @param calibrationStatus The status that the caller publishes with `isReady`.
     */
    const handOffReload = (
      calibrationStatus: CalibrationStatus,
    ): { readonly fields: Partial<PlaybackState>; readonly runsNow: boolean } => {
      const request = navigation.handOffReload();
      if (request === null) {
        return { fields: {}, runsNow: false };
      }
      if (calibrationStatus === "calibrating") {
        // The origin of the browser media timeline is known now, so the target shows on the
        // axis of the new element.
        return {
          fields: {
            hasDeferredNavigation: true,
            seekTargetSeconds: deferredDisplaySeconds(request, navigationAttachment()),
          },
          runsNow: false,
        };
      }
      return { fields: {}, runsNow: true };
    };

    /**
     * The one readiness routine of an attached element (ADR 003, ADR 046, ADR 063). syncReady
     * runs it at `loadedmetadata`, and attach runs it for an element that already has its
     * metadata, because no `loadedmetadata` follows for such an element. In order:
     *
     * 1. The baseline of the anchor guard and the origin of the browser media timeline
     *    (CalibrationAnchor.takeTimelineStart). No seek can precede this point, because every seek
     *    action requires isReady, and this routine grants it.
     * 2. The known anchor of a MediaSource source (ADR 046): the calibration does not wait for a
     *    first frame.
     * 3. The handoff of a reload (handOffReload), before the write.
     * 4. One write that publishes `isReady` together with `fields`, and then the request of a
     *    reload when it runs at once.
     *
     * @param status The calibration status of the attachment before this routine.
     * @param fields Other fields of the same write, such as those of an attach.
     */
    const becomeReady = (
      element: PlaybackMediaElement,
      status: CalibrationStatus,
      fields: Partial<PlaybackState>,
    ): void => {
      anchor.takeTimelineStart(element);

      // ADR 046: the remux windows of a MediaSource source keep the absolute source timestamps,
      // and the page sets `timestampOffset` so that this media time is videoStartPts. The anchor
      // is therefore known now, and the calibration does not wait for a first frame. The first
      // frame of such a source need not be the frame of videoStartPts: FFmpeg and MSE drop the
      // frames before the first keyframe. The import reads the known anchor of an MP4 from the
      // file (ADR 107, ADR 108).
      const known = knownAnchor(attachedSource);
      const anchorsNow =
        known !== null && anchor.mediaTime() === null && status === "calibrating";
      if (anchorsNow) {
        anchor.takeKnown(known);
      }
      const calibrationStatus: CalibrationStatus = anchorsNow ? "ready" : status;

      // The request of a reload moves before the write that reports the element ready. A
      // listener of that report can send a seek at once, as the sequence playback does for a
      // navigation that waits for the attach (ADR 052). That seek is the latest request, so it
      // replaces the request of the reload (ADR 022, ADR 063).
      const handoff = handOffReload(calibrationStatus);
      const handedOff = navigation.mark();
      const request = navigation.waiting();
      set({
        ...fields,
        isReady: true,
        calibrationStatus,
        ...handoff.fields,
      });
      // A listener of that write can replace the element, or send a newer request. The request
      // of the reload then belongs to nobody, and runDeferredNavigation must not take the request
      // of the listener in its place (isSameAttachment).
      if (
        handoff.runsNow &&
        navigation.isSameAttachment(handedOff) &&
        navigation.waiting() === request
      ) {
        runDeferredNavigation();
      }
    };

    /**
     * True when a seek keeps the playback running (SeekOptions.keepPlaying): the caller asked for
     * it, the seek is not a scrub seek, the store plays, and the element does not report that it
     * is paused. A scrub seek always pauses, because the picture of a drag samples the pointer
     * and does not play. An element that paused on its own before its `pause` event ran, as at
     * the end of the media, gets the pause of an ordinary seek, so the store reports the pause at
     * once.
     *
     * An engine that sets `paused` only inside the queued task of the end makes the `paused` test
     * a no-op: the seek then keeps playing. That is still correct, because that task tests the
     * end again when it runs, and the seek has moved the position away from the end, so the task
     * does not pause the element.
     */
    const seekKeepsPlaying = (
      element: PlaybackMediaElement,
      scrub: boolean,
      keepPlaying: boolean | undefined,
    ): boolean =>
      keepPlaying === true && !scrub && get().isPlaying && element.paused !== true;

    /** The browser media timeline of the attached element, at the moment of the call. */
    const browserTimeline = (): BrowserTimeline => ({
      originSeconds: anchor.timelineOriginSeconds(),
      durationSeconds: get().runtimeBrowserDurationSeconds,
    });

    /** What a request that waits is placed on, at the moment of the call. */
    const navigationAttachment = (): NavigationAttachment => ({
      source: attachedSource,
      element: attachedElement,
      calibratedMediaTime: anchor.mediaTime(),
      timeline: browserTimeline(),
    });

    /**
     * Keeps a navigation request while the calibration anchor is open, in place of a seek.
     *
     * The request stops playback, as a seek does, because a navigation means that the user
     * stops to look at frames. A seek with keepPlaying stops it too. The request cannot move the
     * element before the anchor, so a playback that ran on would move the picture away from the
     * display target of the request. The first frame of a playback takes the anchor, so such a
     * request is rare. A pause does not move the element, so the anchor keeps its baseline. The
     * display target shows where the request goes (ADR 022). presentedFrame stays null: no frame
     * is confirmed before the anchor (ADR 003).
     *
     * The priming play is the exception (primeFirstFrame). It goes on to its first frame, and
     * that frame pauses it before the anchor runs this request. A pause here would stop it on no
     * frame, and WKWebView would then present none, so the anchor would never come.
     */
    const deferNavigation = (entry: DeferredNavigation): void => {
      if (!attachedElement) {
        return;
      }
      navigation.beginNavigation();
      playSessionId++;
      if (!priming.runsOn(attachedElement)) {
        try {
          attachedElement.pause();
        } catch {
          // Ignore DOM exception
        }
      }
      const waits = navigation.defer(entry);
      set({
        isPlaying: false,
        error: null,
        presentedFrame: null,
        seekTargetSeconds: deferredDisplaySeconds(entry, navigationAttachment()),
        hasDeferredNavigation: waits,
      });
    };

    /**
     * Keeps a navigation request during a decode stall as the request of a reload, in place of
     * a seek (decodeStall). The stalled element does not seek again, so the store does not
     * touch it. The latest request wins, as a deferred seek does (ADR 022). The display target
     * shows where the request goes, and presentedFrame stays null.
     *
     * The first request of a stall raises reloadGeneration, and the preview then replaces the
     * element. A later request before the detach only replaces the request. The request runs on
     * the new element at its calibration anchor (syncReady).
     *
     * A request while a recalibration retired the element (ADR 063) replaces the request of that
     * reload in the same way. The generation already rose for it.
     */
    const requestReload = (entry: DeferredNavigation): void => {
      if (activeSourceRevisionKey === null) {
        return;
      }
      navigation.beginNavigation();
      const starts = navigation.requestReload(activeSourceRevisionKey, entry);
      set({
        error: null,
        seekTargetSeconds: deferredDisplaySeconds(entry, navigationAttachment()),
        ...(starts ? { reloadGeneration: get().reloadGeneration + 1 } : {}),
      });
    };

    /**
     * Starts a recalibration (ADR 063) in one step, the handoff: the playback, the cue, the
     * priming play, the queued seek, a deferred navigation and the stop point of a segment
     * playback end, as at a decode stall, the request and its display target stay, and
     * reloadGeneration rises once. It sets no decodeStall. From here the old element is retired
     * (isRetired) until the pane detaches it, and isRecalibrating holds until the new element is
     * ready. The new element calibrates from its own first frame, and syncReady moves the request
     * into the deferred navigation, so no time of the old element enters the PTS inference.
     * replacePreviewElement starts its reload here too (ADR 070).
     *
     * @param request The navigation for the new element, or null to load it at the start.
     * @param displaySeconds The display target of the request, in seconds from the start of the
     *   source.
     */
    const startRecalibration = (
      request: DeferredNavigation | null,
      displaySeconds: number | null,
    ): void => {
      const element = attachedElement;
      if (activeSourceRevisionKey === null || element === null) {
        return;
      }
      navigation.beginNavigation();
      scrubCue.stop();
      scrubBurst.forget();
      seekQueue.dropRequests();
      issuedSeek.forgetRepairLanding();
      navigation.dropWaiting();
      priming.end(true);
      pausePlaySession(element);
      navigation.startRecalibration(activeSourceRevisionKey, request);
      set({
        isPlaying: false,
        error: null,
        presentedFrame: null,
        playbackStop: null,
        hasDeferredNavigation: false,
        seekTargetSeconds: request === null ? null : displaySeconds,
        reloadGeneration: get().reloadGeneration + 1,
      });
    };

    /**
     * Clears the stop point of a segment playback (ADR 026). Every action that the user starts,
     * and every change of the source or of the calibration, calls it, so a playback that starts
     * later plays with no stop point. It writes only when a stop point is set.
     */
    const dropPlaybackStop = (): void => {
      if (get().playbackStop !== null) {
        set({ playbackStop: null });
      }
    };

    /**
     * Pauses the attached element, stops the cue and invalidates a pending play promise. It does
     * not touch presentedFrame. `pause` runs it after it clears the stop point, and the stop of a
     * segment playback runs it with the stop point kept.
     */
    const pauseElement = (): void => {
      scrubBurst.forget();
      scrubCue.stop();

      if (!attachedSource || !attachedElement) {
        set({ isPlaying: false });
        return;
      }

      pausePlaySession(attachedElement);
      set({ isPlaying: false });
    };

    // The stop of a segment playback (segmentStop.ts, ADR 026, ADR 074).
    const {
      applyPlaybackStop,
      applyPlaybackStopBackstop,
      endPlaybackStopAtEnd,
      stopAtStopPoint,
      forgetStopConfirmation,
    } = createSegmentStop({
      get,
      set,
      attachment: () => ({
        source: attachedSource,
        element: attachedElement,
        calibratedMediaTime: anchor.mediaTime(),
      }),
      pauseElement,
      stepToFrameIndex: (frameIndex, state, source, element, fps) =>
        stepToFrame(
          { kind: "absolute", frameIndex, keepPlaying: false },
          state,
          source,
          element,
          fps,
        ),
    });

    // The sound of a drag (scrubBurst.ts, ADR 019, ADR 022).
    const scrubBurst = createScrubBurst();

    // The last seek that the element got, and its repair (issuedSeek.ts, ADR 046).
    const issuedSeek = createIssuedSeek({
      isPlaying: () => get().isPlaying,
      repairGeometry: () => ({
        source: attachedSource,
        calibratedOrigin:
          get().calibrationStatus === "ready" ? anchor.mediaTime() : null,
        frameTable,
      }),
      forgetStopConfirmation,
      noteMoveBeforeFirstFrame: (entry) => {
        firstFrameCheck.noteMove(attachedSource, entry);
      },
      noteSeekBeforeAnchor: anchor.noteSeek,
    });

    // The requests, of which the element gets one at a time (seekQueue.ts, ADR 022).
    const seekQueue = createSeekQueue({
      get,
      set,
      attachedSource: () => attachedSource,
      pausePlaySession,
      issuedSeek,
      scrubBurst,
    });

    // The muted play to the first frame (firstFramePriming.ts, ADR 003).
    const priming = createFirstFramePriming({
      notePlay: seekQueue.notePlay,
      isPastBaseline: anchor.isPastBaseline,
    });

    // The frame step of seekNominal and seekToFrameIndex (frameStep.ts, ADR 022). The type is
    // written out, because the stop of a segment playback calls the step, and the step uses the
    // seeks, which use that stop: TypeScript cannot infer a type in that circle.
    const stepToFrame: StepToFrame = createFrameStep({
      get,
      set,
      attachment: () => ({
        calibratedMediaTime: anchor.mediaTime(),
        timeline: browserTimeline(),
        frameTable,
      }),
      seekKeepsPlaying,
      issuedSeek,
      seekQueue,
    });

    // The run of the deferred navigation once the calibration settles (deferredNavigationRun.ts,
    // ADR 003, ADR 022).
    const runDeferredNavigation = createDeferredNavigationRun({
      get,
      set,
      attachment: navigationAttachment,
      navigation,
      seekQueue,
    });

    // The frame callbacks, and the end of the calibration (framePresentation.ts, ADR 003).
    const framePresentation = createFramePresentation({
      get,
      set,
      attachment: () => ({ source: attachedSource, frameTable }),
      anchor,
      firstFrameCheck,
      recovery,
      seekQueue,
      repairedPosition: issuedSeek.repairedPosition,
      runDeferredNavigation,
      applyPlaybackStop,
    });

    /**
     * Forgets the attachment and what the store knows of it, for a detach and a reset. It touches no
     * element and publishes nothing. The caller ends the element first, decides about the reload of
     * the source (navigationRequests.ts), and then writes its own fields.
     */
    const forgetAttachment = (): void => {
      navigation.noteAttachmentChange();
      attachedSource = null;
      attachedElement = null;
      activeSourceRevisionKey = null;
      frameTable = null;
      anchor.forget();
      firstFrameCheck.forget();
      seekQueue.dropRequests();
      recovery.detachSource();
    };

    return {
      presentedFrame: initialState?.presentedFrame ?? null,
      calibrationStatus: initialState?.calibrationStatus ?? "unavailable",
      runtimeBrowserDurationSeconds:
        initialState?.runtimeBrowserDurationSeconds ?? null,
      approximateBrowserTimeSeconds:
        initialState?.approximateBrowserTimeSeconds ?? null,
      seekTargetSeconds: initialState?.seekTargetSeconds ?? null,
      hasDeferredNavigation: initialState?.hasDeferredNavigation ?? false,
      playbackStop: initialState?.playbackStop ?? null,
      segmentPlayback: initialState?.segmentPlayback ?? null,
      isPlaying: initialState?.isPlaying ?? false,
      isAttached: initialState?.isAttached ?? false,
      attachedSourceRevisionKey: initialState?.attachedSourceRevisionKey ?? null,
      isReady: initialState?.isReady ?? false,
      error: initialState?.error ?? null,
      decodeStall: initialState?.decodeStall ?? null,
      reloadGeneration: initialState?.reloadGeneration ?? 0,
      canRecalibrate: initialState?.canRecalibrate ?? false,
      isRecalibrating: initialState?.isRecalibrating ?? false,

      attach: (source: PlaybackSource, element: PlaybackMediaElement) => {
        // 1. Validate basic element and source existence
        if (
          !source ||
          typeof source.path !== "string" ||
          !element ||
          typeof element.play !== "function" ||
          typeof element.pause !== "function"
        ) {
          return;
        }

        const newIdentity = getSourceRevisionKey(source);
        const canCalibrate = recovery.canCalibrate(source);
        const initialCalibrationStatus: CalibrationStatus = canCalibrate
          ? "calibrating"
          : "unavailable";

        const isElementReady =
          typeof element.readyState === "number" &&
          (typeof HTMLMediaElement !== "undefined"
            ? element.readyState >= HTMLMediaElement.HAVE_METADATA
            : element.readyState >= 1);

        if (attachedElement === element && activeSourceRevisionKey === newIdentity) {
          attachedSource = source;
          if (isElementReady && !get().isReady) {
            // The element became ready with no syncReady, so it takes the readiness routine
            // here: the baseline, the origin, the known anchor and the handoff of a reload.
            becomeReady(element, get().calibrationStatus, {});
          } else {
            // The new source object can change what the flags read, such as its start PTS
            // (canRecalibrate). The write recomputes them, and it writes nothing when nothing
            // changes.
            set({});
          }
          return;
        }

        // The priming belongs to the attachment that this attach replaces.
        priming.end(true);
        if (attachedElement !== null && attachedElement !== element) {
          try {
            attachedElement.pause();
          } catch {
            // Ignore DOM exception on tearing down superseded element
          }
        }

        playSessionId++;
        navigation.noteAttachmentChange();
        activeSourceRevisionKey = newIdentity;
        attachedSource = source;
        attachedElement = element;
        // The controller of a new element gives its own table after this attach.
        frameTable = null;
        issuedSeek.forget();
        seekQueue.forgetElement();
        // The guard of the anchor starts from the position that the element holds now, also for an
        // element with no metadata. Its timeline starts at becomeReady.
        anchor.attachElement(element);
        firstFrameCheck.attachSource(source);
        seekQueue.dropRequests();
        scrubBurst.forget();
        recovery.attachSource(source);
        // A deferred navigation goes with the attachment before. The new element of a reload
        // after a decode stall or of a recalibration keeps the request of the reload and its
        // display target, and the request waits for the metadata of the element (syncReady).
        // The element calibrates from the start, as for a new source. Any other attach drops
        // the reload.
        const keepsRequest = navigation.attachElement(newIdentity);
        const keptTarget = keepsRequest ? get().seekTargetSeconds : null;

        const fields: Partial<PlaybackState> = {
          presentedFrame: null,
          calibrationStatus: initialCalibrationStatus,
          runtimeBrowserDurationSeconds: null,
          approximateBrowserTimeSeconds: null,
          seekTargetSeconds: keptTarget,
          hasDeferredNavigation: false,
          playbackStop: null,
          isPlaying: false,
          isAttached: true,
          attachedSourceRevisionKey: newIdentity,
          isReady: false,
          error: null,
          decodeStall: null,
        };
        // An element that already has its metadata gets no syncReady, so it takes the readiness
        // routine here, in the same write as the attach: the baseline, the origin, the known
        // anchor (ADR 046) and the handoff of a reload.
        if (isElementReady) {
          becomeReady(element, initialCalibrationStatus, fields);
        } else {
          set(fields);
        }
      },

      detach: (sourceRevisionKey: string, element: PlaybackMediaElement) => {
        if (!attachedSource || !attachedElement || !element) {
          return;
        }

        const currentIdentity = getSourceRevisionKey(attachedSource);
        if (sourceRevisionKey !== currentIdentity) {
          return;
        }

        if (attachedElement !== element) {
          return;
        }

        scrubCue.stop();
        scrubBurst.forget();
        priming.end(true);

        pausePlaySession(attachedElement);
        forgetStopConfirmation();
        issuedSeek.forget();
        seekQueue.forgetElement();
        forgetAttachment();
        // A deferred navigation goes. The reload of this source stays with its display target
        // for the next attach of the same source (detachElement).
        const keepsReload = navigation.detachElement(currentIdentity);

        set({
          presentedFrame: null,
          calibrationStatus: "unavailable",
          runtimeBrowserDurationSeconds: null,
          approximateBrowserTimeSeconds: null,
          seekTargetSeconds: keepsReload ? get().seekTargetSeconds : null,
          hasDeferredNavigation: false,
          playbackStop: null,
          isPlaying: false,
          isAttached: false,
          attachedSourceRevisionKey: null,
          isReady: false,
          decodeStall: null,
        });
      },

      syncReady: (sourceRevisionKey: string, element: PlaybackMediaElement) => {
        if (!attachedSource || !attachedElement) {
          return;
        }

        if (getSourceRevisionKey(attachedSource) !== sourceRevisionKey) {
          return;
        }

        if (attachedElement !== element) {
          return;
        }

        // The readiness routine: the baseline and the origin of the browser media timeline,
        // the known anchor (ADR 046), and the handoff of a reload before the write that reports
        // the element ready (becomeReady).
        becomeReady(element, get().calibrationStatus, {});
      },

      primeFirstFrame: (
        sourceRevisionKey: string,
        element: PlaybackMediaElement,
        readMuted: () => boolean,
      ) => {
        const state = get();
        if (
          !attachedSource ||
          attachedElement !== element ||
          getSourceRevisionKey(attachedSource) !== sourceRevisionKey ||
          !state.isReady ||
          state.isPlaying ||
          isElementGone() ||
          element.paused === false
        ) {
          return;
        }

        // WebKit starts to play a native source that hides pictures at the next keyframe (ADR 107).
        // A play of one with no edit list whose first picture starts behind 0 often brings no frame
        // callback (ADR 108). So a paused seek shows the first picture of a native source with a known
        // anchor. A request that already moves the element shows its own picture.
        if (
          attachedSource.mediaSource !== true &&
          knownAnchor(attachedSource) !== null
        ) {
          if (
            state.calibrationStatus === "ready" &&
            state.seekTargetSeconds === null &&
            attachedSource.videoStartPts !== null
          ) {
            get().seekToPts(attachedSource.videoStartPts);
          }
          return;
        }

        // Only the open first-frame anchor of a native source waits for a frame. A seek before the
        // anchor and a known anchor (ADR 046) each leave nothing to show.
        if (
          state.calibrationStatus !== "calibrating" ||
          !anchor.awaitsFirstFrame() ||
          knownAnchor(attachedSource) !== null
        ) {
          return;
        }
        priming.start(element, readMuted);
      },

      syncUnready: (sourceRevisionKey: string, element: PlaybackMediaElement) => {
        if (!attachedSource || !attachedElement) {
          return;
        }

        if (getSourceRevisionKey(attachedSource) !== sourceRevisionKey) {
          return;
        }

        // A loss of readiness of an element that a recalibration retired changes nothing: the
        // reload goes on to the new element (ADR 063).
        if (attachedElement !== element || isRetired()) {
          return;
        }

        issuedSeek.forgetRepairLanding();
        seekQueue.dropRequests();
        scrubBurst.forget();
        // A deferred navigation needs a ready element to run on, and so does the request of a
        // reload.
        navigation.clear();
        priming.end(true);
        pausePlaySession(attachedElement);

        set({
          isReady: false,
          isPlaying: false,
          seekTargetSeconds: null,
          hasDeferredNavigation: false,
          playbackStop: null,
          decodeStall: null,
        });
      },

      syncDecodeStall: (
        sourceRevisionKey: string,
        element: PlaybackMediaElement,
        cause?: "read",
      ) => {
        if (
          !attachedSource ||
          !attachedElement ||
          attachedElement !== element ||
          getSourceRevisionKey(attachedSource) !== sourceRevisionKey ||
          !get().isReady
        ) {
          return false;
        }
        issuedSeek.forgetRepairLanding();
        // An element that a recalibration retired is already being replaced (ADR 063). Its
        // error changes nothing, and the pane shows no failure panel for it.
        if (get().decodeStall !== null || isRetired()) {
          return true;
        }

        // The element does not play or seek again, so nothing may wait for it: the cue, the
        // queued seek, a deferred navigation and the stop of a segment playback all go. A
        // reload of an earlier stall has already run, so the reload starts again with this one.
        scrubCue.stop();
        scrubBurst.forget();
        seekQueue.dropRequests();
        navigation.clear();
        priming.end(true);
        pausePlaySession(element);

        // The position where the element stopped, on the axis of the approximate clock, which
        // the playhead then shows. An element that reports no position keeps the last reading
        // of that clock. An audio source stops at the step on screen. Its player can be behind the
        // start of that step, and at an Out it is in the next one (ADR 109).
        const step = attachedSource.audioOnly === true ? get().presentedFrame : null;
        const time = step?.mediaTime ?? element.currentTime;
        const atSeconds =
          typeof time === "number" && Number.isFinite(time) && time >= 0
            ? Math.max(0, time - anchor.timelineOriginSeconds())
            : (get().approximateBrowserTimeSeconds ?? 0);

        set({
          decodeStall: cause === undefined ? { atSeconds } : { atSeconds, cause },
          presentedFrame: null,
          isPlaying: false,
          seekTargetSeconds: null,
          hasDeferredNavigation: false,
          playbackStop: null,
          approximateBrowserTimeSeconds: atSeconds,
        });
        return true;
      },

      reloadStalledPreview: (sourceRevisionKey: string) => {
        if (
          get().decodeStall === null ||
          navigation.reload() !== null ||
          activeSourceRevisionKey === null ||
          activeSourceRevisionKey !== sourceRevisionKey
        ) {
          return;
        }
        navigation.startStallReload(sourceRevisionKey);
        set({ reloadGeneration: get().reloadGeneration + 1 });
      },

      recalibrate: (sourceRevisionKey: string) => {
        const state = get();
        // The rule of canRecalibrate, read again from the source that is attached now, so a
        // flag that a write has not refreshed yet cannot start a reload (ADR 063).
        if (
          !state.canRecalibrate ||
          !recovery.isRecoverable(attachedSource, state.calibrationStatus) ||
          !state.isReady ||
          state.decodeStall !== null ||
          activeSourceRevisionKey === null ||
          activeSourceRevisionKey !== sourceRevisionKey ||
          attachedElement === null ||
          navigation.reload() !== null
        ) {
          return;
        }
        // The position to go back to, in seconds from the start of the attached source: the
        // display target while a seek is pending, otherwise the approximate clock. The
        // calibration is unavailable, so both count on the axis of that clock. The request is an
        // exact seek, and it runs at the anchor of the new element (syncReady).
        const target = approximateReloadTarget(state);
        startRecalibration(target.request, target.displaySeconds);
      },

      replacePreviewElement: (sourceRevisionKey: string) => {
        const state = get();
        if (
          activeSourceRevisionKey === null ||
          activeSourceRevisionKey !== sourceRevisionKey ||
          attachedElement === null
        ) {
          return;
        }
        // A stalled element is replaced at the next seek, and an element whose replacement
        // started is retired. The preview reads the source again for the element that it
        // attaches next, so neither needs another reload (ADR 039, ADR 063).
        const reload = navigation.reload();
        if (state.decodeStall !== null || reload?.phase === "requested") {
          return;
        }
        if (reload !== null) {
          // The new element of a reload has no metadata yet. It goes too, and the request of
          // the reload, with its display target, goes on to the next element.
          startRecalibration(reload.request, state.seekTargetSeconds);
          return;
        }
        if (!state.isReady) {
          // The element has not loaded, so no position is known. A navigation of the sequence
          // waits for the attach, and it runs on the new element (ADR 052).
          startRecalibration(null, null);
          return;
        }
        const target = replacementTarget(
          state,
          navigation.waiting(),
          seekQueue.seekDestination(),
          navigationAttachment(),
        );
        startRecalibration(target.request, target.displaySeconds);
      },

      isRetiredElement: (sourceRevisionKey: string, element: PlaybackMediaElement) =>
        attachedElement === element &&
        activeSourceRevisionKey === sourceRevisionKey &&
        isRetired(),

      refusesTransportForReload: () =>
        (attachedElement !== null && isElementGone()) ||
        navigation.reload()?.recalibration === true,

      syncAnchorWaitExpired: (
        sourceRevisionKey: string,
        element: PlaybackMediaElement,
      ) => {
        const state = get();
        const entry = navigation.waiting();
        if (
          !attachedSource ||
          attachedElement !== element ||
          getSourceRevisionKey(attachedSource) !== sourceRevisionKey ||
          !state.isReady ||
          isElementGone() ||
          state.calibrationStatus !== "calibrating" ||
          entry === null
        ) {
          return;
        }
        // The priming play can have moved past the tolerance of the anchor guard before the
        // `timeupdate` that would report it. That is evidence that the first callback can come
        // late, so the calibration becomes unavailable as syncBrowserTime makes it, with no
        // recalibration and no use of the allowance (ADR 063). A source that the same element
        // attached again with metadata that cannot calibrate, such as no valid start PTS, takes
        // the same path: a new element would give nothing (CalibrationRecovery.canCalibrate).
        if (priming.hasDrifted(element) || !recovery.canCalibrate(attachedSource)) {
          get().syncPresentationUnavailable(sourceRevisionKey, element);
          return;
        }
        if (recovery.takeAutomatic(attachedSource)) {
          // The first wait that runs out for the source loads a new element, and the deferred
          // navigation goes with it, with its seek and its steps (ADR 063). The allowance goes
          // in the same step. The request is an exact seek (exactNavigation).
          startRecalibration(exactNavigation(entry), state.seekTargetSeconds);
          return;
        }
        // The source has no automatic recalibration left. The element showed no frame, and
        // nothing else is known, so the cause is recoverable: the user can start a recalibration
        // (canRecalibrate). The deferred navigation runs on the approximate path.
        priming.end(true);
        framePresentation.loseCalibration(true);
      },

      togglePlayback: () => {
        if (get().isPlaying) {
          get().pause();
        } else {
          get().play();
        }
      },

      play: () => {
        // A playback that the user starts plays with no stop point (ADR 026). playSegment sets
        // its stop point after this call. A playback moves the position, so no repair of a
        // late seek moves it back (repairSeek).
        issuedSeek.keepPlaying();
        dropPlaybackStop();
        const state = get();
        // A stalled element does not play again (decodeStall), and neither does an element that
        // a recalibration retired (ADR 063). A seek reloads the preview.
        if (!attachedSource || !attachedElement || !state.isReady || isElementGone()) {
          return;
        }

        // A play during the priming play keeps the element playing. It becomes the playback of
        // the user, with the normal rate and the sound that the user chose, and its first frames
        // can take the anchor as before (primeFirstFrame).
        priming.end(false);

        // A playing element reports to its frame callback only the latest frame since the last
        // callback, so the first callback can name a later frame than the expected first frame
        // (ADR 046).
        firstFrameCheck.notePlay();

        // A pending seek starts at once, so the playback starts at its target (ADR 022).
        if (!seekQueue.flushSeekForPlay(attachedSource, attachedElement)) {
          return;
        }

        // A navigation deferred during calibration is dropped, and playback starts where the
        // element stands. play must call the element at once to keep the user activation, so
        // it cannot wait for the anchor, and a seek before the anchor would refuse the
        // calibration for the attachment (ADR 003). What the user loses is the position that
        // the deferred request asked for, however long it waited: no deferred request moved the
        // element, so playback starts from the position it held when the request arrived. The
        // first frames of the playback can then take the anchor.
        navigation.beginNavigation();
        const droppedDeferred = navigation.dropWaiting();

        const currentSession = ++playSessionId;
        const currentIdentity = getSourceRevisionKey(attachedSource);
        const targetElement = attachedElement;

        // Optimistically update playing state and clear previous error
        set({
          isPlaying: true,
          error: null,
          ...(droppedDeferred
            ? { seekTargetSeconds: null, hasDeferredNavigation: false }
            : {}),
        });

        // The scrub records go, and the destination of a pending seek stays: the replacement of
        // the element goes back to it while its frame has not come (ADR 070).
        seekQueue.forgetAcceptedSeek();
        scrubBurst.forget();
        scrubCue.stop();

        // A listener of the write above can have changed the playback: a pause, another
        // attachment, a stall, or a recalibration that retired the element (ADR 063). The element
        // plays only while this play is still current and the element can still play. Play
        // Segment and resumeAfterSeek play through here, so the test covers them too.
        if (
          playSessionId !== currentSession ||
          attachedElement !== targetElement ||
          attachedSource === null ||
          getSourceRevisionKey(attachedSource) !== currentIdentity ||
          !get().isReady ||
          isElementGone()
        ) {
          return;
        }

        let result: Promise<void> | void;
        try {
          seekQueue.notePlay();
          result = targetElement.play();
        } catch {
          if (
            playSessionId === currentSession &&
            attachedSource &&
            getSourceRevisionKey(attachedSource) === currentIdentity &&
            attachedElement === targetElement &&
            get().isReady
          ) {
            set({ isPlaying: false, error: "playbackFailed", playbackStop: null });
          }
          return;
        }

        if (result && typeof result.then === "function") {
          result
            .then(() => {
              if (
                playSessionId === currentSession &&
                attachedSource &&
                getSourceRevisionKey(attachedSource) === currentIdentity &&
                attachedElement === targetElement &&
                get().isReady
              ) {
                set({ isPlaying: true, error: null });
              }
            })
            .catch(() => {
              if (
                playSessionId === currentSession &&
                attachedSource &&
                getSourceRevisionKey(attachedSource) === currentIdentity &&
                attachedElement === targetElement &&
                get().isReady
              ) {
                // A play that fails ends a segment playback, so its stop point goes too.
                set({ isPlaying: false, error: "playbackFailed", playbackStop: null });
              }
            });
        }
      },

      pause: () => {
        // Space, the pause button and a second Play Segment end a segment playback (ADR 026).
        dropPlaybackStop();
        priming.end(true);
        pauseElement();
      },

      resumeAfterSeek: () => {
        const state = get();
        if (
          !attachedSource ||
          !attachedElement ||
          !state.isReady ||
          state.isPlaying ||
          navigation.waiting() !== null
        ) {
          return;
        }
        // The position that play starts from: the pending seek that play starts as an exact
        // seek, or else the seek that runs, or else the position of the element. WebKit and
        // Chromium report the target of a running seek as the position, but an engine that
        // moves the position only when the seek runs would still report the end of an ended
        // element there. The target of the running seek is therefore read from the store, and
        // `ended` counts only when no seek is pending or running.
        const pending = seekQueue.pendingSeek();
        const running =
          pending === null && attachedElement.seeking === true
            ? seekQueue.lastAcceptedSeek()
            : null;
        if (pending === null && running === null && attachedElement.ended === true) {
          return;
        }
        const start =
          pending?.mediaTime ?? running?.mediaTime ?? attachedElement.currentTime;
        const elementDuration = attachedElement.duration;
        const duration =
          typeof elementDuration === "number" && Number.isFinite(elementDuration)
            ? elementDuration
            : state.runtimeBrowserDurationSeconds;
        // play on an element at its end seeks to the start of the media in WebKit and in
        // Chromium, so the playback would start again from the first frame. The playback stays
        // paused at the end instead. The player of an audio source has exact positions, and the last
        // step can be shorter than the tolerance (ADR 109).
        const tolerance =
          attachedSource.audioOnly === true ? 0 : NOMINAL_STEP_EDGE_TOLERANCE_SECONDS;
        if (
          duration !== null &&
          typeof start === "number" &&
          Number.isFinite(start) &&
          start >= duration - tolerance
        ) {
          return;
        }
        get().play();
      },

      playSegment: (inPts: Pts, outPts: Pts) => {
        const state = get();
        // A stalled element does not play again (decodeStall), and the seek to the In alone
        // would reload the preview. The same holds for an element that a recalibration retired.
        if (
          !attachedSource ||
          !attachedElement ||
          !state.isReady ||
          isElementGone() ||
          state.calibrationStatus !== "ready" ||
          anchor.mediaTime() === null ||
          !canPlaySegment(attachedSource, inPts, outPts)
        ) {
          return;
        }
        // The seek and the play clear any earlier stop point, so a second segment replaces the
        // first. play calls the element in this same call, which keeps the user activation. A
        // pending seek to the In is flushed as an exact seek before the element plays (ADR 022).
        get().seekToPts(inPts);
        if (get().error !== null) {
          return;
        }
        get().play();
        if (!get().isPlaying) {
          return;
        }
        // The store accepts the segment playback here, and only here. The number comes in the
        // same write as the stop point, so no reader sees the stop point of one playback with the
        // number of another (ADR 074).
        const stop: PlaybackStop = { inPts, outPts, phase: "playing" };
        lastSegmentPlaybackId++;
        set({
          playbackStop: stop,
          segmentPlayback: { id: lastSegmentPlaybackId, reached: false },
        });
      },

      seekToPts: (targetPts: Pts, options?: SeekOptions) => {
        // Every seek ends a segment playback (ADR 026): a click, a scrub, a trim, Home, End, Go
        // to In and Go to Out.
        dropPlaybackStop();
        const scrub = options?.scrub === true;
        if (!scrub) {
          scrubCue.stop();
        }

        // A failed request is the latest request, so it also drops the pending ones: the queued
        // seek, a navigation deferred during calibration (ADR 022), and the request of a reload
        // after a decode stall. A reload that started still loads the new element, at the start.
        const failSeek = (): void => {
          navigation.beginNavigation();
          seekQueue.dropRequests();
          scrubBurst.forget();
          // The reload itself continues, also the reload of a recalibration (ADR 063).
          navigation.dropRequests();
          playSessionId++;
          // The priming play goes on to its first frame, which pauses it, as in deferNavigation.
          if (!priming.runsOn(attachedElement)) {
            try {
              attachedElement?.pause();
            } catch {
              // Ignore DOM exception
            }
          }
          set({
            isPlaying: false,
            error: "seekFailed",
            seekTargetSeconds: null,
            hasDeferredNavigation: false,
          });
        };

        const state = get();
        // While the anchor is open the mapping is not known yet, but it will be at the first
        // presented frame, so the request is deferred and not refused.
        const deferring = state.calibrationStatus === "calibrating";
        // An element that a recalibration retired needs no mapping either: the request waits
        // for the new element, which calibrates on its own (ADR 063). After a manual
        // recalibration the old calibration is unavailable, and the request must still replace
        // the request of the reload. Only a PTS that does not parse fails then.
        const retired = isRetired();
        if (
          !attachedSource ||
          !attachedElement ||
          !state.isReady ||
          attachedSource.videoStartPts === null ||
          (!deferring &&
            !retired &&
            (state.calibrationStatus !== "ready" || anchor.mediaTime() === null))
        ) {
          failSeek();
          return;
        }

        if (!isPtsString(targetPts)) {
          failSeek();
          return;
        }

        const rawElapsed = ptsElapsedSeconds(
          targetPts,
          attachedSource.videoStartPts,
          attachedSource.videoTimeBase,
        );

        if (rawElapsed === null) {
          failSeek();
          return;
        }

        if (isElementGone()) {
          // The stalled element does not seek again, so the request reloads the preview. It runs
          // as an exact seek on the new element: the drag that a scrub sample belongs to ends
          // with the reload, so no exact seek at its release would follow a keyframe. The
          // timeline cannot seek from the attach of the new element until its metadata loads, so
          // it cancels the gesture then, and the request is the last sample before that window.
          // An element that a recalibration retired takes the request in the same way (ADR 063).
          requestReload({
            seek: { kind: "pts", pts: targetPts, scrub: false },
            frames: 0,
          });
          return;
        }

        if (deferring) {
          // The display target needs no anchor: it is the elapsed time from videoStartPts. A
          // deferred seek pauses also with keepPlaying, and it runs without the option.
          const stepCue = scrub ? undefined : options?.stepCue;
          deferNavigation({
            seek: {
              kind: "pts",
              pts: targetPts,
              scrub,
              ...(stepCue === undefined ? {} : { stepCue }),
            },
            frames: 0,
          });
          return;
        }
        dropWaitingNavigation();

        // Read after the write above, whose listener can change the anchor.
        const calibratedMediaTime = anchor.mediaTime();
        const tickStart =
          calibratedMediaTime === null
            ? null
            : ptsToMediaTime(
                targetPts,
                attachedSource.videoStartPts,
                calibratedMediaTime,
                attachedSource.videoTimeBase,
              );

        if (tickStart === null) {
          failSeek();
          return;
        }
        // The element gets the target with its aim, and reports it so. The display target further down
        // stays the time of the PTS.
        const targetMediaTime = tickStart + seekAimSeconds(attachedSource);

        // End off the frame grid (ADR 026): the target is the last tick of the extent. The frame
        // that holds every position from that tick to the end of the element is the last frame,
        // so when the element already stands there with that frame confirmed, a seek would show
        // the same frame and could bring no frame callback (ADR 022). The seek then does nothing,
        // as a nominal step at an edge does off the grid: the test reads the position only.
        //
        // The element stops a seek at its own duration, which can lie before the last tick: an
        // MP4 with B-frames and no edit list reports the composition offset as its start PTS, so
        // the calibrated mapping puts the last tick past the end of the element. The seek of End
        // then reaches the duration and not the tick, so the test compares the position with the
        // earlier of the two. The tolerance covers the rounding of the position that the element
        // reports back after the seek.
        if (options?.extentEnd === true && !scrub) {
          const pending = seekQueue.pendingSeek();
          const position = issuedSeek.repairedPosition(attachedElement);
          const runtimeDuration = state.runtimeBrowserDurationSeconds;
          const reachable =
            runtimeDuration === null ? tickStart : Math.min(tickStart, runtimeDuration);
          if (
            !state.isPlaying &&
            state.presentedFrame !== null &&
            state.seekTargetSeconds === null &&
            pending === null &&
            attachedElement.seeking !== true &&
            typeof position === "number" &&
            Number.isFinite(position) &&
            position >= reachable - NOMINAL_STEP_EDGE_TOLERANCE_SECONDS
          ) {
            return;
          }
        }

        const keepsPlaying = seekKeepsPlaying(
          attachedElement,
          scrub,
          options?.keepPlaying,
        );
        if (
          !seekQueue.dispatchSeek(attachedElement, targetMediaTime, scrub, keepsPlaying)
        ) {
          return;
        }
        // The seek of a frame step across a join requests the step cue, as the seek of a step
        // inside a clip does (ADR 078).
        const stepCue = scrub ? undefined : options?.stepCue;
        if (stepCue !== undefined) {
          scrubCue.request(targetMediaTime, stepCue);
        }

        const seekTargetSeconds = Math.max(0, rawElapsed);

        // Do not update inferred PTS optimistically after assigning currentTime.
        // Inferred PTS will update when RVFC fires for the newly presented frame.
        set({
          isPlaying: keepsPlaying,
          error: null,
          presentedFrame: null,
          seekTargetSeconds,
        });
      },

      seekNominal: (
        deltaFrames: number,
        options?: FrameStepOptions,
      ): FrameStepOutcome => {
        // A frame step ends a segment playback (ADR 026), also a step at an edge.
        dropPlaybackStop();
        if (
          typeof deltaFrames !== "number" ||
          !Number.isSafeInteger(deltaFrames) ||
          deltaFrames === 0
        ) {
          return "none";
        }

        const state = get();
        // A step counts from the frame on screen or from the position of the element, and a
        // stalled element has neither (decodeStall). An element that a recalibration retired
        // goes, so a step does nothing there either (ADR 063).
        if (!attachedSource || !attachedElement || !state.isReady || isElementGone()) {
          return "none";
        }

        const fps = getNominalFrameRate(attachedSource);
        if (!fps) {
          // Disabled when neither frame rate exists
          return "none";
        }

        if (state.calibrationStatus === "calibrating") {
          // The anchor is still open, so the step is deferred (ADR 003). The net frame count
          // takes one frame for each press (ADR 021), inside the frames that the deferred steps
          // can reach. A press past the first or the last of them is a press at an edge, which
          // moves nothing, as below: it keeps the deferred request, and it still pauses.
          const entry = navigation.waiting() ?? { seek: null, frames: 0 };
          const geometry = deferredStepGeometry(entry.seek, navigationAttachment());
          if (geometry === null) {
            return "none";
          }
          const frames = Math.min(
            Math.max(entry.frames + deltaFrames, -geometry.startFrame),
            geometry.lastFrame - geometry.startFrame,
          );
          if (!Number.isSafeInteger(frames)) {
            return "none";
          }
          if (frames === entry.frames) {
            if (state.isPlaying) {
              get().pause();
            }
            return "edge";
          }
          deferNavigation({ seek: entry.seek, frames });
          return "stepped";
        }
        dropWaitingNavigation();

        // A held backward step requests no cue (FrameStepOptions). A deferred step above requests
        // no cue when the store accepts it, held or not. It runs at the anchor as one step that
        // is not held, and that step requests its one cue (ADR 019, ADR 022).
        return stepToFrame(
          {
            kind: "relative",
            deltaFrames,
            held: options?.held === true,
            nominalFrames: navigation.runsDeferredSteps(),
          },
          state,
          attachedSource,
          attachedElement,
          fps,
        );
      },

      seekToFrameIndex: (frameIndex: number, options?: FrameIndexSeekOptions) => {
        dropPlaybackStop();
        if (
          typeof frameIndex !== "number" ||
          !Number.isSafeInteger(frameIndex) ||
          frameIndex < 0
        ) {
          return;
        }
        // A jump to a frame, as a click on the ruler is, and not a frame step: it stops the cue
        // and requests none (ADR 019).
        scrubCue.stop();

        const state = get();
        if (!attachedSource || !attachedElement || !state.isReady) {
          return;
        }
        // The player of an audio source reports each seek, also one to the step on screen. So none
        // of the rules below is necessary there: the request is a seek to the PTS of the step (ADR
        // 109).
        const stepPts = audioStepPts(attachedSource, BigInt(frameIndex));
        if (stepPts !== null) {
          get().seekToPts(ptsFromBigInt(stepPts), options);
          return;
        }
        const fps = getNominalFrameRate(attachedSource);
        if (fps === null || !hasExactFrameGrid(attachedSource)) {
          return;
        }

        // During a decode stall with a calibration, the request takes the form of a deferred
        // request below, and it becomes the request of the reload (decodeStall). The new element
        // calibrates again, so the request runs at its anchor as a deferred request does.
        // An element that a recalibration retired takes the request in the same way, also when
        // its calibration is unavailable after a manual recalibration: the request waits for the
        // new element, which calibrates on its own (ADR 063).
        const stalled =
          isRetired() ||
          (state.decodeStall !== null && state.calibrationStatus !== "unavailable");
        if (state.calibrationStatus === "calibrating" || stalled) {
          // The anchor is still open, so the request is deferred (ADR 003). Frame `frameIndex` of
          // the grid lies that many frames after the calibrated first frame, so the request is a
          // seek to the first frame followed by that many steps. At the anchor the seek to the
          // first frame is dropped, because that frame is on screen, and the steps run as one
          // nominal step from it, which on the grid aims at the middle of frame `frameIndex`, as
          // this action does (ADR 022). A later step adds to the count, and a later seek replaces
          // it. The count stays inside the frames that the deferred steps can reach, as
          // seekNominal keeps it. The request pauses also with keepPlaying, as every deferred
          // request does.
          const startPts = attachedSource.videoStartPts;
          if (startPts === null || !isPtsString(startPts)) {
            return;
          }
          const seek: DeferredSeek = { kind: "pts", pts: startPts, scrub: false };
          const geometry = deferredStepGeometry(seek, navigationAttachment());
          if (geometry === null) {
            return;
          }
          const frames = Math.min(
            frameIndex - geometry.startFrame,
            geometry.lastFrame - geometry.startFrame,
          );
          if (!Number.isSafeInteger(frames) || frames < 0) {
            return;
          }
          if (stalled) {
            requestReload({ seek, frames });
          } else {
            deferNavigation({ seek, frames });
          }
          return;
        }

        // Without a calibration the grid has no frame 0. A stalled element of such a source does
        // not seek again either.
        if (state.calibrationStatus !== "ready" || isElementGone()) {
          return;
        }
        dropWaitingNavigation();
        stepToFrame(
          { kind: "absolute", frameIndex, keepPlaying: options?.keepPlaying === true },
          state,
          attachedSource,
          attachedElement,
          fps,
        );
      },

      seekApproximate: (seconds: number, options?: SeekOptions) => {
        // The seek over a gap continues the playback that the user started (ADR 046).
        if (options?.overGap !== true) {
          dropPlaybackStop();
        }
        const scrub = options?.scrub === true;
        if (!scrub) {
          scrubCue.stop();
        }

        const state = get();
        if (
          !attachedElement ||
          !state.isReady ||
          typeof seconds !== "number" ||
          !Number.isFinite(seconds) ||
          seconds < 0
        ) {
          return;
        }

        // The caller passes seconds elapsed from the start of the source, the axis the ruler and
        // the approximate clock both use, so the origin of the browser media timeline goes back
        // on before the element is moved.
        const target = approximateSeekTarget(seconds, browserTimeline());
        if (target === null) {
          return;
        }

        if (isElementGone()) {
          // The stalled element does not seek again, so the request reloads the preview, as an
          // exact seek (see seekToPts). So does an element that a recalibration retired.
          requestReload({
            seek: {
              kind: "approximate",
              seconds,
              scrub: false,
              keepBrowserTimeline: options?.keepBrowserTimeline === true,
            },
            frames: 0,
          });
          return;
        }

        if (state.calibrationStatus === "calibrating") {
          // The ruler takes a click as soon as metadata loads, which is before the anchor, so
          // the seek is deferred until the anchor is taken (ADR 003). A scrub sample replaces the
          // one before it, and the audio of the drag starts with the first seek that runs. A
          // deferred seek pauses also with keepPlaying, and it runs without the option.
          deferNavigation({
            seek: {
              kind: "approximate",
              seconds,
              scrub,
              keepBrowserTimeline: options?.keepBrowserTimeline === true,
            },
            frames: 0,
          });
          return;
        }
        dropWaitingNavigation();

        const keepsPlaying = seekKeepsPlaying(
          attachedElement,
          scrub,
          options?.keepPlaying,
        );
        // A request that waits behind the seek that never completes, such as a click during the
        // wait, replaces that seek instead of the seek over the gap, and keeps its display
        // target (ADR 046). It goes as an exact seek, because the duplicate rule of ADR 022 drops
        // a scrub sample at the target of the last request, which a queued sample is.
        const waiting =
          options?.overGap === true && !scrub ? seekQueue.queuedSeek() : null;
        if (waiting !== null) {
          seekQueue.dispatchSeek(
            attachedElement,
            waiting.mediaTime,
            false,
            keepsPlaying,
            true,
          );
          return;
        }
        if (
          !seekQueue.dispatchSeek(
            attachedElement,
            target,
            scrub,
            keepsPlaying,
            options?.overGap === true && !scrub,
          )
        ) {
          return;
        }

        // Do not update the approximate clock optimistically after assigning currentTime, for
        // the same reason the inferred PTS waits for RVFC: the element's own `seeked` event
        // reports the position it reached.
        const seekTargetSeconds = Math.max(0, target - anchor.timelineOriginSeconds());
        set({
          isPlaying: keepsPlaying,
          error: null,
          presentedFrame: null,
          seekTargetSeconds,
        });
      },

      syncPresentedFrame: (
        sourceRevisionKey: string,
        mediaTime: number,
        _presentedFrames: number | undefined,
        element: PlaybackMediaElement,
      ) => {
        if (!attachedSource || !attachedElement) {
          return;
        }

        if (getSourceRevisionKey(attachedSource) !== sourceRevisionKey) {
          return;
        }

        if (attachedElement !== element) {
          return;
        }

        // A late callback of a stalled element names a frame from before the error, which the
        // element may no longer show, so no edit may read it (decodeStall). A callback of an
        // element that a recalibration retired must not anchor, clear the display target of the
        // reload, or permit another automatic recalibration (ADR 063).
        if (isElementGone()) {
          return;
        }

        // The priming play has shown its first frame (primeFirstFrame). The element pauses on
        // that frame before the anchor below takes it, so a navigation that the anchor runs
        // finds a paused element and does not keep it playing.
        priming.end(true);

        // A scrub seek (fastSeek) lands on a keyframe rather than the target frame.
        // Clearing seekTargetSeconds when it settles would jump the playhead and timecode
        // from the pointer to that keyframe (possibly seconds away). Therefore, clearing
        // additionally requires that the last accepted seek is not a scrub seek, which
        // pendingSeek also returns, as it does a queued one (ADR 022). The target is
        // then cleared when the exact seek at release settles. Failure and reset paths
        // still clear it unconditionally.
        //
        // The end of the priming reads the mute preference, and that read can replace the
        // attached element and seek the new one. The display target then belongs to the new
        // element, so this reads the element that is attached now, not the one of the callback.
        const settled =
          attachedElement.seeking !== true && seekQueue.pendingSeek() === null;
        framePresentation.presentFrame(
          sourceRevisionKey,
          attachedSource,
          element,
          mediaTime,
          settled,
        );
      },

      syncStopReached: (sourceRevisionKey: string, element: PlaybackMediaElement) => {
        const stop = get().playbackStop;
        if (
          stop?.phase !== "playing" ||
          !attachedSource ||
          attachedElement !== element ||
          getSourceRevisionKey(attachedSource) !== sourceRevisionKey
        ) {
          return;
        }
        stopAtStopPoint(() => {
          pauseElement();
          // A listener of the write of the pause can have replaced the stop point, as in
          // applyPlaybackStop.
          if (get().playbackStop !== stop) {
            return false;
          }
          const lastFrame = anchor.lastFrame();
          const stopped: PlaybackStop | null =
            lastFrame === null
              ? null
              : {
                  phase: "stopped",
                  inPts: stop.inPts,
                  outPts: stop.outPts,
                  restPts: lastFrame.inferredSourcePts,
                  // The player never passes the Out, so no frame needs a seek back.
                  windowEndSeconds: null,
                };
          set({ playbackStop: stopped });
          // A listener of this write can have replaced or dropped the stop point too (ADR 074).
          return get().playbackStop === stopped;
        });
      },

      syncPresentationUnavailable: (
        sourceRevisionKey: string,
        element: PlaybackMediaElement,
      ) => {
        if (
          !attachedSource ||
          !attachedElement ||
          attachedElement !== element ||
          getSourceRevisionKey(attachedSource) !== sourceRevisionKey ||
          isRetired()
        ) {
          return;
        }

        // No frame callback will take the anchor, so the priming play has nothing to wait for.
        priming.end(true);
        // The web view has no frame callbacks, the first frame of a MediaSource source did not
        // match its first window, the priming play moved too far with no frame, or the timestamps
        // of the source decrease: a new element gives nothing safe (ADR 063).
        framePresentation.loseCalibration(false);
      },

      syncExpectedFirstFrame: (
        sourceRevisionKey: string,
        element: PlaybackMediaElement,
        mediaTime: number,
      ) => {
        if (
          !attachedSource ||
          attachedElement !== element ||
          getSourceRevisionKey(attachedSource) !== sourceRevisionKey ||
          typeof mediaTime !== "number" ||
          !Number.isFinite(mediaTime)
        ) {
          return;
        }
        firstFrameCheck.expectFrame(mediaTime);
      },

      denySourcePrecision: (
        sourceRevisionKey: string,
        element: PlaybackMediaElement,
      ) => {
        if (
          !attachedSource ||
          !attachedElement ||
          attachedElement !== element ||
          getSourceRevisionKey(attachedSource) !== sourceRevisionKey
        ) {
          return;
        }
        // The denial is a property of the source, so it holds for every later attachment of it
        // (ADR 003).
        recovery.deny(sourceRevisionKey);
        firstFrameCheck.cancel();
        get().syncPresentationUnavailable(sourceRevisionKey, element);
      },

      syncFrameTable: (
        sourceRevisionKey: string,
        element: PlaybackMediaElement,
        table: FrameTable | null,
      ) => {
        if (
          !attachedSource ||
          attachedElement !== element ||
          getSourceRevisionKey(attachedSource) !== sourceRevisionKey
        ) {
          return;
        }
        frameTable = table;
      },

      repairSeek: (
        sourceRevisionKey: string,
        element: PlaybackMediaElement,
        mediaTime: number,
        videoAfter = true,
      ) => {
        if (
          !attachedSource ||
          attachedElement !== element ||
          getSourceRevisionKey(attachedSource) !== sourceRevisionKey ||
          !get().isReady ||
          isElementGone() ||
          !Number.isFinite(mediaTime)
        ) {
          return;
        }
        seekQueue.repairLateSeek(element, mediaTime, videoAfter);
      },

      repairStalledSeek: (
        sourceRevisionKey: string,
        element: PlaybackMediaElement,
        mediaTime: number,
        videoAfter = true,
      ) => {
        if (
          !attachedSource ||
          attachedElement !== element ||
          getSourceRevisionKey(attachedSource) !== sourceRevisionKey ||
          !get().isReady ||
          isElementGone() ||
          !Number.isFinite(mediaTime)
        ) {
          return;
        }
        seekQueue.repairStalledSeek(element, mediaTime, videoAfter);
      },

      holdSeeks: (sourceRevisionKey: string, element: PlaybackMediaElement) => {
        // A seek that runs needs no hold: the requests wait behind it anyway, and its own
        // `seeked` opens a new hold.
        if (
          !attachedSource ||
          attachedElement !== element ||
          getSourceRevisionKey(attachedSource) !== sourceRevisionKey ||
          !get().isReady ||
          isElementGone() ||
          element.seeking === true
        ) {
          return;
        }
        seekQueue.holdSeeks(element);
      },

      releaseSeekHold: (sourceRevisionKey: string, element: PlaybackMediaElement) => {
        if (!seekQueue.endHold(element)) {
          return;
        }
        if (
          !attachedSource ||
          attachedElement !== element ||
          getSourceRevisionKey(attachedSource) !== sourceRevisionKey ||
          isElementGone()
        ) {
          return;
        }
        // The request that waited during the hold starts now. A seek that started in the
        // meantime, as the flush of a play, keeps it in the queue until its own `seeked`.
        if (element.seeking !== true) {
          seekQueue.startQueuedSeek(element);
        }
      },

      setSeekSettler: (
        sourceRevisionKey: string,
        element: PlaybackMediaElement,
        settle: (() => void) | null,
      ) => {
        if (
          !attachedSource ||
          attachedElement !== element ||
          getSourceRevisionKey(attachedSource) !== sourceRevisionKey
        ) {
          return;
        }
        seekQueue.setSettler(settle);
      },

      syncBrowserDuration: (
        sourceRevisionKey: string,
        element: PlaybackMediaElement,
      ) => {
        if (
          !attachedSource ||
          attachedElement !== element ||
          getSourceRevisionKey(attachedSource) !== sourceRevisionKey
        ) {
          return;
        }
        const duration = element.duration;
        set({
          runtimeBrowserDurationSeconds:
            typeof duration === "number" && Number.isFinite(duration) && duration >= 0
              ? duration
              : null,
        });
      },

      syncBrowserTime: (sourceRevisionKey: string, element: PlaybackMediaElement) => {
        // The clock of a stalled element keeps the position of the stall, which the notice of
        // the preview names (decodeStall).
        // The clock of an element that a recalibration retired changes nothing either (ADR 063).
        if (
          !attachedSource ||
          attachedElement !== element ||
          getSourceRevisionKey(attachedSource) !== sourceRevisionKey ||
          isElementGone()
        ) {
          return;
        }
        const time = issuedSeek.repairedPosition(element);
        // Report seconds elapsed from the start of the source, not the raw position on the
        // browser media timeline, so this clock and an inferred source PTS name one axis. The
        // origin is 0 until metadata loads, which leaves the raw position unchanged.
        const next =
          typeof time === "number" && Number.isFinite(time) && time >= 0
            ? Math.max(0, time - anchor.timelineOriginSeconds())
            : null;
        // `timeupdate` fires while the element is paused on some browsers, so an identical
        // write would notify every subscriber for nothing.
        if (get().approximateBrowserTimeSeconds !== next) {
          set({ approximateBrowserTimeSeconds: next });
        }
        // The priming play moved the element further than the anchor guard permits, and no
        // frame came (primeFirstFrame). The guard would refuse a first frame from here, so the
        // priming stops and the calibration becomes unavailable for this attachment. That is
        // evidence that the first callback can come late, so no recalibration follows it (ADR
        // 063).
        if (priming.hasDrifted(element)) {
          get().syncPresentationUnavailable(sourceRevisionKey, element);
          return;
        }
        // A segment playback on a window that presents no frames stops here (ADR 026).
        applyPlaybackStopBackstop(element, seekQueue.queuedSeek() !== null);
      },

      syncSeeking: (sourceRevisionKey: string, element: PlaybackMediaElement) => {
        if (
          !attachedSource ||
          attachedElement !== element ||
          getSourceRevisionKey(attachedSource) !== sourceRevisionKey
        ) {
          return;
        }
        // Every seek of the store in the "stopped" phase clears the stop point before it moves
        // the element: each seek action calls dropPlaybackStop, and the seek back of the stop
        // (seekToStopFrame) clears it first. The seek over a gap keeps the stop point, but the
        // element is paused in that phase, and a paused element asks for that seek only from a
        // seek that cleared it: a seek of the store clears it before it starts, and this rule
        // clears it for a seek from outside. So a seek that starts in the "stopped" phase comes
        // from outside the store, such as the media controls of the system, and the stop is
        // over. Without this, the later frame of that seek could lie in the seek-back window and
        // be pulled back. In the "playing" phase the late `seeking` event of the seek to the In
        // still arrives after playSegment set the stop point, so that phase keeps it.
        //
        // Each seek opens the doubt of PLAYBACK_STOP_FRAME_LEAD_SECONDS again, also a seek that
        // keeps the stop point in the "playing" phase. A seek of the store already did it when it
        // started (issueSeek). This covers a seek of the system and the repair of a seek (ADR
        // 074).
        forgetStopConfirmation();
        if (get().playbackStop?.phase === "stopped") {
          set({ playbackStop: null });
        }
      },

      syncSeeked: (sourceRevisionKey: string, element: PlaybackMediaElement) => {
        // A late `seeked` of a stalled element must not clear the display target of a reload,
        // or restore a frame that the element may no longer show (decodeStall). The same holds
        // for an element that a recalibration retired (ADR 063).
        if (
          !attachedSource ||
          attachedElement !== element ||
          getSourceRevisionKey(attachedSource) !== sourceRevisionKey ||
          isElementGone()
        ) {
          return;
        }

        // A seeked task can run after a newer seek already started (seeking is true again).
        // If the element is seeking, return without touching queuedSeek or seekTargetSeconds:
        // the seeked event of the running seek will arrive and dispatch the queue.
        if (element.seeking === true) {
          return;
        }
        // The element ended its seek, and a queued seek below starts a new one.
        issuedSeek.markSeekEnded();

        if (seekQueue.queuedSeek() !== null) {
          // A late `seeked` does not end the hold of an element that settles (waitsToSettle). Its
          // release starts the seek.
          if (!seekQueue.isSettling(element)) {
            seekQueue.startQueuedSeek(element);
          }
        } else if (
          seekQueue.lastAcceptedSeek()?.scrub !== true &&
          navigation.waiting() === null &&
          get().seekTargetSeconds !== null
        ) {
          // The seek settled. A scrub seek keeps the display target because fastSeek lands on a
          // keyframe (ADR 022). A deferred navigation has not reached the element, so no seeked
          // event answers it, and its target stays until it runs.
          framePresentation.settleSeekTarget(element);
        }
      },

      syncPlay: (sourceRevisionKey: string, element: PlaybackMediaElement) => {
        if (!attachedSource || !attachedElement) {
          return;
        }

        if (getSourceRevisionKey(attachedSource) !== sourceRevisionKey) {
          return;
        }

        // The `play` event of an element that a recalibration retired changes nothing (ADR
        // 063).
        if (attachedElement !== element || isRetired()) {
          return;
        }

        // The `play` event of the priming play is not a playback of the user (primeFirstFrame).
        // It keeps the deferred navigation, and the play button stays at Play.
        if (priming.runsOn(element)) {
          return;
        }

        issuedSeek.keepPlaying();
        // The event of a play that a pause already ended comes late. A seek can have waited for that
        // play in the meantime (waitsToSettle).
        if (element.paused === false) {
          seekQueue.notePlay();
        }

        // A play that the store did not start, such as from a media key, can also make the first
        // frame callback name a later frame (ADR 046).
        firstFrameCheck.notePlay();

        // A stalled element does not play again, so a late `play` event changes nothing
        // (decodeStall). Neither does the `play` event of an element that a recalibration
        // retired (ADR 063).
        if (!get().isReady || isElementGone()) {
          return;
        }

        // The element started to play without the store, for example from a media key. A
        // navigation deferred during calibration is dropped, as play drops it: the element now
        // moves on its own, so the deferred target no longer shows where it goes.
        navigation.beginNavigation();
        const droppedDeferred = navigation.dropWaiting();
        // A segment playback that the store stopped on its last frame is over. A play that
        // starts from the element plays with no stop point (ADR 026). The `play` event of the
        // play that started the segment playback finds the "playing" phase and keeps it.
        const droppedStop = get().playbackStop?.phase === "stopped";
        set({
          isPlaying: true,
          error: null,
          ...(droppedDeferred
            ? { seekTargetSeconds: null, hasDeferredNavigation: false }
            : {}),
          ...(droppedStop ? { playbackStop: null } : {}),
        });
      },

      syncPause: (sourceRevisionKey: string, element: PlaybackMediaElement) => {
        if (!attachedSource || !attachedElement) {
          return;
        }

        if (getSourceRevisionKey(attachedSource) !== sourceRevisionKey) {
          return;
        }

        // The `pause` event of an element that a recalibration retired changes nothing (ADR
        // 063).
        if (attachedElement !== element || isRetired()) {
          return;
        }

        const endPausedSession = (): void => {
          // The event runs as a task after the pause. An element that plays again had a play
          // after that pause: Play Segment and the release of a drag during playback seek, which
          // pauses, and then play (ADR 026, ADR 035). The playback runs, so isPlaying and the
          // session of the pending play stay. Without this, the play button showed Play until
          // the `play` event, and the session of that play was dropped.
          if (element.paused === false) {
            return;
          }

          playSessionId++;
          set({ isPlaying: false });
        };

        // While a segment playback runs, a pause from the system ends it (ADR 026). The pause of
        // the stop itself never reaches this test, because the stop moves the phase to "stopped"
        // before it pauses. Two other pauses do not end it. An element that reached its end
        // sends `pause` before `ended`, and the end has its own rule. A `pause` event that finds
        // the element playing again is the late event of the seek to the In, which play
        // followed. An element that reports `ended` during a seek is not at its end
        // (isAtMediaEnd): the scrub of the system pauses it so, and that pause takes the path of
        // a pause from the system (ADR 074).
        if (get().playbackStop?.phase === "playing") {
          if (isAtMediaEnd(element)) {
            // The end of the media inside the segment playback is a stop reached. The rest of
            // this handler runs first, and stopAtStopPoint then writes it (ADR 074).
            stopAtStopPoint(() => {
              const made = endPlaybackStopAtEnd(element);
              // A listener of a write of that step can have started a new segment playback,
              // whose play session stays.
              if (get().playbackStop !== null) {
                return false;
              }
              endPausedSession();
              return made;
            });
            return;
          }
          if (element.paused !== false) {
            set({ playbackStop: null });
          }
        }

        endPausedSession();
      },

      syncEnded: (sourceRevisionKey: string, element: PlaybackMediaElement) => {
        if (!attachedSource || !attachedElement) {
          return;
        }

        if (getSourceRevisionKey(attachedSource) !== sourceRevisionKey) {
          return;
        }

        // The `ended` event of an element that a recalibration retired changes nothing (ADR
        // 063).
        if (attachedElement !== element || isRetired()) {
          return;
        }

        // A priming play that reached the end of the media shows no frame any more.
        priming.end(false);

        const endSession = (): void => {
          playSessionId++;
          set({ isPlaying: false });
        };

        // A late `ended` event of an earlier end, or an `ended` event during a seek, finds the
        // element away from its end (isAtMediaEnd), and it does not end a segment playback that
        // started after that end: the stop point stays. It still ends the play session below.
        // The preview drops such an event before it reaches the store (ADR 074), so this test is
        // a second guard.
        if (isAtMediaEnd(element) && get().playbackStop?.phase === "playing") {
          // The end of the media inside the segment playback is a stop reached. The rest of this
          // handler runs first, and stopAtStopPoint then writes it (ADR 074).
          stopAtStopPoint(() => {
            const made = endPlaybackStopAtEnd(element);
            // A listener of a write of that step can have started a new segment playback, whose
            // play session stays.
            if (get().playbackStop !== null) {
              return false;
            }
            endSession();
            return made;
          });
          return;
        }
        endSession();
      },

      dismissError: (code?: PlaybackErrorCode) => {
        const current = get().error;
        // A notice passes the code it shows, so its timer cannot clear a newer error that
        // has not rendered yet.
        if (current === null || (code !== undefined && current !== code)) {
          return;
        }
        set({ error: null });
      },

      calibrationAnchorMediaTime: () =>
        get().calibrationStatus === "ready" ? anchor.mediaTime() : null,

      reset: () => {
        forgetStopConfirmation();
        issuedSeek.forget();
        seekQueue.forgetElement();
        scrubCue.stop();
        scrubBurst.forget();
        priming.end(true);
        playSessionId++;
        if (attachedElement) {
          try {
            attachedElement.pause();
          } catch {
            // Ignore DOM exception
          }
        }
        forgetAttachment();
        navigation.clear();
        // A reset permits a new automatic recalibration of every source (ADR 063). The denials of
        // precise editing are kept: ADR 003 denies it for the source, and a source keeps the same
        // revision key until the file on disk changes. reloadGeneration is kept too: it only goes
        // up, so a key of the preview elements is never used twice.
        recovery.reset();

        set({
          presentedFrame: null,
          calibrationStatus: "unavailable",
          runtimeBrowserDurationSeconds: null,
          approximateBrowserTimeSeconds: null,
          seekTargetSeconds: null,
          hasDeferredNavigation: false,
          playbackStop: null,
          isPlaying: false,
          isAttached: false,
          attachedSourceRevisionKey: null,
          isReady: false,
          error: null,
          decodeStall: null,
        });
      },
    };
  });
}

export type PlaybackStore = ReturnType<typeof createPlaybackStore>;

/**
 * Default singleton playback store for production application use.
 */
export const playbackStore: PlaybackStore = createPlaybackStore();

const defaultSelector = (state: PlaybackStoreState): PlaybackStoreState => state;

/**
 * React hook for consuming the production playback store.
 */
export function usePlaybackStore(): PlaybackStoreState;
export function usePlaybackStore<T>(selector: (state: PlaybackStoreState) => T): T;
export function usePlaybackStore<T>(
  selector?: (state: PlaybackStoreState) => T,
): T | PlaybackStoreState {
  return useStore(
    playbackStore,
    (selector ?? defaultSelector) as (state: PlaybackStoreState) => T,
  );
}
