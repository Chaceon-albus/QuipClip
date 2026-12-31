/**
 * Playback store managing active media element attachment, readiness lifecycle,
 * synchronous playback, PTS calibration, RVFC presentation, seekToPts, and nominal seek hints.
 *
 * Implements ADR 002, ADR 003, and ADR 007 with strict source-element concurrency guards.
 */

import { useStore } from "zustand";
import { createStore, type StoreApi } from "zustand/vanilla";
import { getSourceRevisionKey, isPositiveRational } from "@/features/media";
import { audioStepPts, nominalFrameAt } from "@/features/media/audioSource";
import {
  assertPositiveTimeBase,
  elapsedSecondsToPts,
  I64_MAX,
  isPtsString,
  isTickCountString,
  mediaTimeToPts,
  ptsElapsedSeconds,
  ptsFromBigInt,
  ptsToMediaTime,
} from "@/lib/time";
import { frameBoundaryMarginSeconds } from "@/lib/timecode";
import type { Pts, Rational } from "@/types/project";
import { scrubCue } from "./cue";
import {
  extentLastFrameIndex,
  frameAimSeconds,
  getNominalFrameRate,
  halfFrameSeconds,
  hasExactFrameGrid,
  latestFrameIndex,
  nominalFrameMiddleSeconds,
} from "./frameGrid";
import {
  isLastFrame,
  realFrameStep,
  staysInFrame,
  type FrameTable,
} from "./frameTable";
import { isAtMediaEnd } from "./mediaEnd";
import {
  ANCHOR_TOLERANCE_SECONDS,
  firstFrameToleranceSeconds,
  NOMINAL_STEP_EDGE_TOLERANCE_SECONDS,
  repairOffset,
  SAME_PRESENTATION_TOLERANCE_SECONDS,
  SEEK_REPAIR_MATCH_SECONDS,
  SEEK_REPAIR_OFFSET_SECONDS,
  seekAimSeconds,
  SEEKED_FRAME_TOLERANCE_SECONDS,
} from "./seekGeometry";
import { createSegmentStop } from "./segmentStop";
import { canPlaySegment, stopFrameIndexOfPts } from "./segmentStopTarget";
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
  PresentedFrame,
  SeekOptions,
} from "./types";

// The pure rules that other modules read through the store.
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
 * The media time of `videoStartPts` when the mapping of the source is known before its first
 * frame, or null for a source that the first frame callback anchors (ADR 003). A source that plays
 * through a MediaSource has a known anchor (ADR 046). On macOS, so has an MP4 that hides pictures in
 * front of its first one (ADR 107), and one with no edit list whose first picture starts behind 0
 * (ADR 108).
 */
function knownAnchor(source: PlaybackSource | null): number | null {
  const anchor = source?.anchorMediaTime;
  return typeof anchor === "number" && Number.isFinite(anchor) ? anchor : null;
}

/**
 * True when `time` lies in the buffered data of the element. An element that reports no
 * buffered ranges counts as buffered, so the rule of a starving seek never applies to it.
 */
function isBufferedAt(element: PlaybackMediaElement, time: number): boolean {
  const ranges = element.buffered;
  if (ranges === undefined) {
    return true;
  }
  try {
    for (let index = 0; index < ranges.length; index++) {
      if (ranges.start(index) <= time && time <= ranges.end(index)) {
        return true;
      }
    }
  } catch {
    return true;
  }
  return false;
}

/**
 * The part around the target of a seek that waits for a remux window, in which a newer request
 * waits in the queue of ADR 022 (ADR 046). The window starts at the keyframe at or before the
 * waiting target, so a target a little before it arrives with the same window. The preview
 * waits for a running window when a target lies at most 10 s after the data that it appended
 * (`WAIT_AHEAD_SECONDS` of the MediaSource controller), so the forward part is the same 10 s. A
 * forward frame step and the exact seek at the release of a drag stay inside this part. A
 * backward frame step stays inside for its first second only.
 */
const STARVING_SEEK_KEEP_BEHIND_SECONDS = 1;
const STARVING_SEEK_KEEP_AHEAD_SECONDS = 10;

/**
 * The playback rate of the muted play that shows the first frame (`primeFirstFrame`).
 *
 * At a quarter of the normal rate, each frame stays on screen four times as long. A frame callback
 * that a busy main thread delays is then less likely to report the second frame as the first one,
 * and the pause in that callback lands on the first frame. A source whose first frame starts one
 * frame interval after 0 shows it within about 70 ms at 60 fps, and one that starts 0.5 s after 0
 * within 2 s.
 */
export const FIRST_FRAME_PRIMING_RATE = 0.25;

/**
 * The frame that a frame step goes to: a step of `deltaFrames` nominal frames from the frame it
 * starts from (seekNominal), or nominal frame `frameIndex` of the grid (seekToFrameIndex).
 * `held` is the option of seekNominal: the step repeats a held key or a held step button
 * (FrameStepOptions). `keepPlaying` is the option of seekToFrameIndex (SeekOptions). A relative
 * step always pauses, because a frame step means that the user stops to look at frames.
 */
type FrameStepRequest =
  | {
      readonly kind: "relative";
      readonly deltaFrames: number;
      readonly held: boolean;
    }
  | {
      readonly kind: "absolute";
      readonly frameIndex: number;
      readonly keepPlaying: boolean;
    };

/**
 * A seek to a PTS. `displaySeconds` is the display target while the seek runs, in place of the
 * elapsed seconds of `pts`. Only the replacement of an element sets it (replacePreviewElement,
 * ADR 070): it sends the new element to the destination of a frame seek, the middle of the frame,
 * and the playhead keeps the nominal start of that frame, as during the frame seek itself.
 */
type PtsSeek = {
  readonly kind: "pts";
  readonly pts: Pts;
  readonly scrub: boolean;
  readonly displaySeconds?: number;
  /** The direction of the frame step that the seek shows (`SeekOptions.stepCue`). */
  readonly stepCue?: 1 | -1;
};

/**
 * The absolute seek of a navigation that the store deferred during calibration.
 * `keepBrowserTimeline` is the seek option of that name (see SeekOptions).
 */
type DeferredSeek =
  | {
      readonly kind: "approximate";
      readonly seconds: number;
      readonly scrub: boolean;
      readonly keepBrowserTimeline: boolean;
    }
  | PtsSeek;

/**
 * The seek that a deferred seek runs as once the calibration settles: a PTS on the calibrated
 * mapping, or seconds from the start of the source on the approximate clock.
 */
type SettledSeek =
  | { readonly kind: "approximate"; readonly seconds: number; readonly scrub: boolean }
  | PtsSeek;

/**
 * A navigation request that arrived while the calibration anchor was still open (ADR 003).
 *
 * The latest absolute seek replaces every earlier request, as a queued seek does (ADR 022).
 * Nominal steps add up instead: ADR 021 makes each key press one step, so three presses are a
 * step of three frames, and the latest press alone would drop two of them. The steps count
 * from the seek, or from the position the element holds when there is no seek.
 */
interface DeferredNavigation {
  /** The latest absolute seek, or null when the steps count from the element position. */
  readonly seek: DeferredSeek | null;
  /** The net number of nominal frames of the steps after that seek. */
  readonly frames: number;
}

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
  let calibratedMediaTime: number | null = null;
  let lastPresentedMediaTime: number | null = null;
  let lastInferredPts: Pts | null = null;
  // Position the attached element held when it was attached, or null when it reported no
  // finite position. An element React has just created reports 0, and an element that already
  // played reports the position it reached, so the value separates the two whether or not
  // metadata has loaded. Used only by the anchor guard.
  let attachedStartTime: number | null = null;
  // Position the element is known to hold while nothing has moved it since the attach. It
  // starts at attachedStartTime and is taken again when metadata loads, because that is the
  // first moment the browser reports the true start of the media timeline, which ADR 003 does
  // not require to be 0. Used only by the anchor guard.
  let anchorBaselineTime: number | null = null;
  // Start of the browser media timeline, which ADR 003 does not require to be 0. It is taken
  // when metadata loads, the one moment the browser reports that start and nothing has moved
  // the element, and it is the same reading the anchor guard takes as its baseline. The
  // approximate clock subtracts it and seekApproximate adds it, so the browser clock and the
  // inferred source PTS report one axis: seconds elapsed from the start of the source. It
  // stays 0 until metadata loads, and it never reads seekable.start(0), which ADR 003 refuses
  // as a timestamp origin.
  let browserTimelineOriginSeconds = 0;
  // True when the store sent a seek to the element after the attach and before the calibration
  // anchor was taken. The frame such a seek presents is not the frame videoStartPts names, so
  // the anchor guard then refuses the anchor.
  //
  // The store defers every navigation while the calibration is "calibrating"
  // (deferredNavigation), so no action of the store can make this true in that state, and a
  // test calls every action before the anchor to hold that invariant. The flag stays as defence
  // in depth: issueSeek, where the store moves the element for a request, sets it whenever no
  // anchor exists, so a seek path that does not defer still cannot bind videoStartPts to a wrong
  // frame. repairSeek moves the element only 3 ms from a target that issueSeek sent. A seek that
  // the store does not send, such as the browser moving currentTime on its own when metadata
  // loads, is not recorded here; the position tests of the anchor guard cover it.
  let seekedBeforeCalibration = false;
  // The media time of the first frame that the first remux window of a MediaSource source
  // presents (syncExpectedFirstFrame), or the known anchor of a native source (ADR 107), and
  // whether the first frame callback still has to be compared with it (ADR 046). Only a source
  // with a known anchor runs the check.
  let expectedFirstFrame: number | null = null;
  let firstFrameCheckPending = false;
  // True when a seek of the store before that first frame callback makes the callback name
  // another frame, so the check is skipped.
  let movedBeforeFirstFrame = false;
  // True when a playback started before that first frame callback, which can then name a later
  // frame, so the check is skipped too.
  let playedBeforeFirstFrame = false;
  // The navigation request that arrived while calibrationStatus was "calibrating", or null.
  // Issuing it would move the element away from the anchor baseline before the first frame
  // callback, and the attachment could then never calibrate (ADR 003). The store keeps the
  // request here, shows its target as the display target (ADR 022), and runs it through the
  // ordinary action when the calibration leaves "calibrating": on the calibrated path when it
  // is ready, and on the approximate path when it is unavailable. It is only ever set while the
  // status is "calibrating" and an element is attached and ready. A source change, a detach, a
  // reset, a loss of readiness, a failed seek, play, and an element that starts to play on its
  // own drop it. The public field hasDeferredNavigation reports it. The store has no timer:
  // while that field is true, the preview bounds the wait for the first frame, and at the
  // bound it reports the end of the wait (syncAnchorWaitExpired). The first time for a source
  // the request then becomes the request of a recalibration (ADR 063).
  let deferredNavigation: DeferredNavigation | null = null;
  // The count of the navigations of the user: every navigation action of the store raises it
  // first (beginNavigation), and so does a play that the element starts on its own. A deferred
  // request that runDeferredNavigation took out stays replaceable until it reaches the element:
  // the store publishes before it runs the request, and a listener that navigates on that
  // publication sends the latest request, so the older one is dropped (ADR 022, ADR 063).
  let navigationRevision = 0;
  // The count of the attachments: every attach of an element, every detach and a reset raise
  // it. runDeferredNavigation runs a request that it took out only on the attachment that it was
  // taken for, so a listener that replaces the element on its publication does not move the new
  // element with an old request.
  let attachmentGeneration = 0;
  // The muted play that shows the first frame of a native source (primeFirstFrame), or null.
  // WKWebView presents no frame of a paused element before a seek or a play, so the first frame
  // callback that takes the anchor (ADR 003) would wait for a play of the user. The record keeps
  // what the priming changed on the element, to give it back when the priming ends:
  // - `rate`: the playback rate before the priming.
  // - `readMuted`: reads the mute preference of the user at that moment. The preference can
  //   change while the priming runs, so the value from before the priming can be out of date.
  let priming: {
    readonly element: PlaybackMediaElement;
    readonly rate: number;
    readonly readMuted: () => boolean;
  } | null = null;
  // The reload of the preview after a decode stall (decodeStall, reloadGeneration), or of a
  // recalibration (ADR 063), or null. A media element does not play or seek again after a
  // decode error, so the preview replaces it with a new element for the same source. A
  // recalibration replaces an element that can play, so that a new element calibrates from its
  // own first frame. `request` is the latest navigation request, in the form of a deferred
  // navigation, or null when the new element loads at the start. The phase follows the reload:
  // - "requested": the generation rose for this reload. The old element is still attached, or
  //   the detach of that element kept the reload for the new element. While the old element is
  //   attached in this phase, it is either stalled or it waits for its replacement by a
  //   recalibration (replacesElement).
  // - "loading": the new element of the same source is attached, and the request waits for its
  //   metadata. syncReady then moves the request into deferredNavigation, so it runs at the
  //   calibration anchor (ADR 003, ADR 022), or at once when the calibration is unavailable.
  // An attach of another source, a detach of an element with no reload, a reset, a loss of
  // readiness and a failed seek drop the reload or its request.
  // `recalibration` is true for the reload of a recalibration, and the public field
  // isRecalibrating reports it until the new element is ready. The replacement of an element for
  // a new audio stream (replacePreviewElement, ADR 070) takes that path too. A failed seek drops
  // the request of a reload, and the reload continues: the new element then loads at the start.
  let reload: {
    readonly sourceRevisionKey: string;
    readonly request: DeferredNavigation | null;
    readonly phase: "requested" | "loading";
    readonly recalibration: boolean;
  } | null = null;
  // Source revision keys that lost precise editing. ADR 003 denies precision per source, so the
  // denial must outlive the attachment that detected it. No recalibration removes a denial: each
  // one is evidence against the mapping of the source (ADR 063).
  const precisionDeniedSources = new Set<string>();
  // True while the calibration of the attachment is unavailable because the wait for the first
  // frame ran out and the source had no automatic recalibration left (syncAnchorWaitExpired,
  // ADR 063). That is the one recoverable cause: the element showed no frame, and nothing else is
  // known. Every other loss of the calibration is evidence against the anchor or the mapping, or
  // a property of the source or the web view, and it makes this false. So do an attach, a detach
  // and a reset. canRecalibrate reads it, together with the source and its denial
  // (isRecoverable).
  let waitExpiredLoss = false;
  // The source revision key that used its one automatic recalibration (syncAnchorWaitExpired),
  // or null. A calibration that becomes ready, the attach of a different source and a reset
  // permit one more. A manual recalibration does not, so no sequence of events reloads the
  // preview in a loop (ADR 063).
  let automaticRecalibrationSpent: string | null = null;
  // The real video frames of the attached element of a MediaSource source (syncFrameTable), or
  // null. A relative frame step moves by them (ADR 022, ADR 046).
  let frameTable: FrameTable | null = null;
  // True while runDeferredNavigation runs the steps of a deferred navigation. They count nominal
  // frames, as a deferred frame index does, so they keep the grid.
  let deferredStepsRunning = false;
  // Queued seek target for coalescing rapid seeks. A media element aborts a running seek when
  // currentTime is assigned again, so a fast series of seeks never presents a frame; one seek
  // in flight with the latest request winning makes each seek complete (ADR 022).
  let queuedSeek: { mediaTime: number; scrub: boolean } | null = null;
  // Last accepted seek request (queued or issued). Used to de-duplicate successive scrub samples
  // that target the exact same media time, while never dropping an exact seek (ADR 022).
  // It is also the key that keeps the target while a scrub seek is the last request, and the
  // pending target for play and seekNominal.
  let lastAcceptedSeek: { mediaTime: number; scrub: boolean } | null = null;
  // The media time of the last seek that dispatchSeek accepted, sent or queued, or that play
  // flushed: the destination of the pending display target (ADR 070). replacementTarget reads it
  // only while seekTargetSeconds is set on a ready calibration. Unlike lastAcceptedSeek, which is
  // bookkeeping of the scrub, play keeps it, so a seek that play overtakes still names its frame.
  // It cannot be stale where it is read: every seek that sets a display target on a ready
  // calibration goes through dispatchSeek, which writes it first. The places that clear
  // lastAcceptedSeek, other than play, clear it too, and a value that a settled seek leaves is
  // never read, because no target is pending then.
  let pendingSeekDestination: number | null = null;
  /**
   * Where a repair (`repairSeek`) left the element, 3 ms from the target of its seek. The rules of
   * `syncSeeked` read the position of the element as that target. A newer seek clears it.
   */
  let repairLanding: {
    element: PlaybackMediaElement;
    target: number;
    landed: number;
  } | null = null;
  /** True when the last seek that issueSeek sent was a scrub seek with fastSeek. */
  let issuedFastSeek = false;
  /** The target of the last seek that issueSeek sent, which repairSeek compares. */
  let issuedTarget: number | null = null;
  /**
   * True when repairStalledSeek repaired the last seek that issueSeek sent. That seek gets one
   * repair only, so a seek that decodes for longer than the wait of the preview does not restart
   * its decode again and again. issueSeek clears it.
   */
  let issuedStallRepaired = false;
  /**
   * True when the element ended the last seek that issueSeek sent (syncSeeked). A seek that runs
   * after that is not a seek of the store, such as the seek to the start of the media that a play
   * at the end makes in WebKit, so repairStalledSeek leaves it alone. issueSeek clears it.
   */
  let issuedSeekEnded = false;
  /**
   * The element whose new seeks wait in the queue, or null (holdSeeks, ADR 046 measurement 31).
   * WKWebView sometimes never ends a seek of a MediaSource source that starts 5 to 13 ms after the
   * `seeked` of the seek before it, so the preview holds the seeks of the store for a short time
   * after each `seeked`, and releaseSeekHold starts the seek that waits. The store has no timer.
   */
  let seekHoldElement: PlaybackMediaElement | null = null;
  /**
   * The function of the preview that settles the attached element (setSeekSettler, ADR 108), or
   * null. An attach, a detach and a reset drop it, so it never acts for another element.
   */
  let settleElement: (() => void) | null = null;
  /**
   * True when the attached element played, and no paused seek waited for it to settle since then
   * (waitsToSettle). The muted play of the priming counts too.
   */
  let playedSinceSettle = false;
  /** True when the last seek that issueSeek sent kept the playback running. */
  let issuedKeepsPlaying = false;
  // Position of the last scrub audio burst request, or of the last backward scrub sample, which
  // stops the burst instead, or of the last exact seek when that came later. Tracks drag
  // direction and skips audio on zero-distance moves (ADR 019, ADR 022).
  let lastScrubAudioTarget: number | null = null;

  return createStore<PlaybackStoreState>()((setState, get) => {
    /**
     * True when the calibration of the attachment is recoverable (ADR 063): it is unavailable
     * because the element never took an anchor, the source has a valid videoStartPts and time
     * base, and the store holds no denial of the source.
     */
    const isRecoverable = (calibrationStatus: CalibrationStatus): boolean =>
      calibrationStatus === "unavailable" &&
      waitExpiredLoss &&
      attachedSourceCanCalibrate();

    /**
     * True when the source that is attached now can calibrate at all: it has a valid
     * videoStartPts and a valid time base, and the store holds no denial of it (ADR 003, ADR
     * 063). isRecoverable, recalibrate and syncAnchorWaitExpired read this one rule, so a reload
     * never starts for a source that a new element cannot calibrate.
     */
    const attachedSourceCanCalibrate = (): boolean => {
      const source = attachedSource;
      return (
        source !== null &&
        source.videoStartPts !== null &&
        isPtsString(source.videoStartPts) &&
        isPositiveRational(source.videoTimeBase) &&
        !precisionDeniedSources.has(getSourceRevisionKey(source))
      );
    };

    /**
     * Writes a partial state, together with the two fields that follow from it and from the
     * closure (ADR 063):
     *
     * - `canRecalibrate`: a recoverable calibration, a ready element, no decode stall and no
     *   reload (isRecoverable).
     * - `isRecalibrating`: the reload of a recalibration is in progress.
     *
     * Each of them goes into the write only when it changes, because syncPresentedFrame writes
     * once for each frame. A write that changes nothing at all is skipped. A calibration that
     * becomes ready also permits one more automatic recalibration of the source (see
     * automaticRecalibrationSpent). Every change of the closure that these fields read is
     * followed by a write.
     */
    const set = (partial: Partial<PlaybackState>): void => {
      const state = get();
      const calibrationStatus = partial.calibrationStatus ?? state.calibrationStatus;
      if (calibrationStatus === "ready") {
        automaticRecalibrationSpent = null;
      }
      const isReady = partial.isReady ?? state.isReady;
      const decodeStall =
        partial.decodeStall === undefined ? state.decodeStall : partial.decodeStall;
      const canRecalibrate =
        isRecoverable(calibrationStatus) &&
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
      reload !== null &&
      reload.phase === "requested" &&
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
      beginNavigation();
      deferredNavigation = null;
      if (get().hasDeferredNavigation) {
        set({ hasDeferredNavigation: false });
      }
    };

    /**
     * Marks a navigation of the user (navigationRevision). It runs only when the store accepts a
     * request or drops one on purpose, before it publishes anything: in deferNavigation,
     * requestReload, startRecalibration and dropWaitingNavigation, in a failed seek, and where
     * play and a play of the element drop the deferred navigation. A command that the store
     * refuses, such as a frame index that is not a frame, therefore leaves a waiting request
     * alone.
     */
    const beginNavigation = (): void => {
      navigationRevision++;
    };

    /**
     * True when the priming play moved `element` further than the anchor guard permits, and no
     * frame came (primeFirstFrame). The guard would refuse a first frame from there, so the
     * calibration cannot take its anchor on this element. syncBrowserTime and
     * syncAnchorWaitExpired test the same rule.
     */
    const primingDrifted = (element: PlaybackMediaElement): boolean =>
      priming?.element === element &&
      anchorBaselineTime !== null &&
      typeof element.currentTime === "number" &&
      element.currentTime - anchorBaselineTime > ANCHOR_TOLERANCE_SECONDS;

    /**
     * The handoff of a reload to its new element once that element is ready (ADR 039, ADR 063):
     * the attach of an element that already has its metadata, or syncReady. The request of the
     * reload becomes the deferred navigation before the caller publishes `isReady`, and the reload
     * ends. Returns the fields that the caller writes together with `isReady`, and whether the
     * request runs at once after that write (runReloadRequest).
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
      if (reload === null || reload.phase !== "loading") {
        return { fields: {}, runsNow: false };
      }
      const request = reload.request;
      reload = null;
      deferredNavigation = request;
      if (request === null) {
        return { fields: {}, runsNow: false };
      }
      if (calibrationStatus === "calibrating") {
        // The origin of the browser media timeline is known now, so the target shows on the
        // axis of the new element.
        return {
          fields: {
            hasDeferredNavigation: true,
            seekTargetSeconds: deferredDisplaySeconds(request),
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
     * 1. The baseline of the anchor guard and the origin of the browser media timeline. Loaded
     *    metadata is the first moment the browser reports the true start of that timeline, so
     *    the position of the element is taken while the anchor is still open and nothing has
     *    moved the element. No seek can precede this point, because every seek action requires
     *    isReady, and this routine grants it. An element that stood past the tolerance of the
     *    anchor guard at its attach already played, so its position is not the start of its
     *    timeline: it keeps the baseline of the attach, and the guard refuses its first frame.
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
      const movedBeforeAttach =
        attachedStartTime !== null && attachedStartTime > ANCHOR_TOLERANCE_SECONDS;
      if (
        calibratedMediaTime === null &&
        !seekedBeforeCalibration &&
        !movedBeforeAttach &&
        typeof element.currentTime === "number" &&
        Number.isFinite(element.currentTime)
      ) {
        anchorBaselineTime = element.currentTime;
        browserTimelineOriginSeconds = Math.max(0, element.currentTime);
      }

      // ADR 046: the remux windows of a MediaSource source keep the absolute source timestamps,
      // and the page sets `timestampOffset` so that this media time is videoStartPts. The anchor
      // is therefore known now, and the calibration does not wait for a first frame. The first
      // frame of such a source need not be the frame of videoStartPts: FFmpeg and MSE drop the
      // frames before the first keyframe. The import reads the known anchor of an MP4 from the
      // file (ADR 107, ADR 108).
      const anchor = knownAnchor(attachedSource);
      const anchorsNow =
        anchor !== null && calibratedMediaTime === null && status === "calibrating";
      if (anchorsNow) {
        takeKnownAnchor(anchor);
      }
      const calibrationStatus: CalibrationStatus = anchorsNow ? "ready" : status;

      // The request of a reload moves before the write that reports the element ready. A
      // listener of that report can send a seek at once, as the sequence playback does for a
      // navigation that waits for the attach (ADR 052). That seek is the latest request, so it
      // replaces the request of the reload (ADR 022, ADR 063).
      const handoff = handOffReload(calibrationStatus);
      const attachment = attachmentGeneration;
      const request = deferredNavigation;
      set({
        ...fields,
        isReady: true,
        calibrationStatus,
        ...handoff.fields,
      });
      // A listener of that write can replace the element, or send a newer request. The request
      // of the reload then belongs to nobody, and runDeferredNavigation must not take the request
      // of the listener in its place (attachmentGeneration).
      if (
        handoff.runsNow &&
        attachmentGeneration === attachment &&
        deferredNavigation === request
      ) {
        runDeferredNavigation();
      }
    };

    /**
     * The position of `element` for the rules of the seeks: the target of a repair while the
     * element sits where the repair left it (repairSeek), and its own position otherwise.
     */
    const repairedPosition = (element: PlaybackMediaElement): number => {
      const landing = repairLanding;
      return landing !== null &&
        landing.element === element &&
        Math.abs(element.currentTime - landing.landed) <= SEEK_REPAIR_MATCH_SECONDS
        ? landing.target
        : element.currentTime;
    };

    /**
     * The offset that the nominal grid gives to a repair of a seek to `mediaTime`, or null when
     * the nominal frame is too short for one (ADR 046). The frame grid needs the calibration, so
     * without it the repair goes after the target, or before it when no video follows the target
     * (repairOffset).
     */
    const preferredRepairOffset = (
      mediaTime: number,
      videoAfter: boolean,
    ): number | null => {
      const source = attachedSource;
      if (source === null) {
        return null;
      }
      const origin = get().calibrationStatus === "ready" ? calibratedMediaTime : null;
      return origin !== null
        ? repairOffset(source, mediaTime - origin, videoAfter)
        : videoAfter
          ? SEEK_REPAIR_OFFSET_SECONDS
          : -SEEK_REPAIR_OFFSET_SECONDS;
    };

    /**
     * The offset of the repair of a seek to `mediaTime` that WebKit did not end
     * (repairStalledSeek), or null when no seek 3 ms away is safe now (ADR 046, measurement 30).
     *
     * A source that plays through a MediaSource has two rules more than the nominal grid. The
     * landing must lie in the buffered ranges: in a hole the element waits, and the page moves a
     * paused element across the hole. It must also stay in the frame of the target by the real
     * frame starts of the controller (staysInFrame), which off the grid can lie less than 3 ms
     * after the target. The side of the nominal grid comes first, and the other side when the
     * first one breaks a rule. Where the nominal frame is too short, a side counts only when the
     * frame starts show both ends of the real frame.
     */
    const safeRepairOffset = (
      element: PlaybackMediaElement,
      mediaTime: number,
      videoAfter: boolean,
    ): number | null => {
      const preferred = preferredRepairOffset(mediaTime, videoAfter);
      if (attachedSource?.mediaSource !== true) {
        return preferred;
      }
      // A nominal frame too short for a seek 3 ms away gives no side, and its real frame can
      // still hold one. The frame starts must then prove both ends of the frame.
      const bounded = preferred === null;
      const first =
        preferred ??
        (videoAfter ? SEEK_REPAIR_OFFSET_SECONDS : -SEEK_REPAIR_OFFSET_SECONDS);
      const starts = frameTable?.frameStarts() ?? [];
      for (const offset of [first, -first]) {
        const landed = mediaTime + offset;
        if (
          isBufferedAt(element, landed) &&
          staysInFrame(starts, mediaTime, landed, bounded)
        ) {
          return offset;
        }
      }
      return null;
    };

    /**
     * The offset of the late repair of a seek to `mediaTime` (repairSeek), or null when its frame
     * is too short for one (ADR 046).
     *
     * The side of the nominal grid stays until the frame starts show that it leaves the frame of
     * the target, as after a gap that moved the frames off the grid. The safe side then replaces
     * it. With no safe side, the nominal one stays. It can show a frame beside the target, but a
     * seek with no repair can show a frame seconds away, or never end (measurement 26).
     */
    const lateRepairOffset = (
      element: PlaybackMediaElement,
      mediaTime: number,
      videoAfter: boolean,
    ): number | null => {
      const nominal = preferredRepairOffset(mediaTime, videoAfter);
      const starts = frameTable?.frameStarts() ?? [];
      return nominal !== null && staysInFrame(starts, mediaTime, mediaTime + nominal)
        ? nominal
        : (safeRepairOffset(element, mediaTime, videoAfter) ?? nominal);
    };

    /**
     * Sends the repair of a seek to `mediaTime`: one seek `offset` away, or to the target itself
     * when `offset` is null. The store reads the landing of a seek 3 ms away as the target
     * (repairLanding). A scrub sample gets one fastSeek. Returns false when the element refused
     * the seek, which then keeps the seek that it has.
     */
    const sendRepair = (
      element: PlaybackMediaElement,
      mediaTime: number,
      offset: number | null,
    ): boolean => {
      const landed = mediaTime + (offset ?? 0);
      // The first frame callback after this seek can name another frame than the expected one.
      if (firstFrameCheckPending && !movedBeforeFirstFrame) {
        movedBeforeFirstFrame = !seekShowsExpectedFrame({
          mediaTime: landed,
          scrub: false,
        });
      }
      // The repair is a seek of the store too, and it opens the doubt of the stop again (ADR
      // 074).
      forgetStopConfirmation();
      try {
        if (offset === null) {
          // A frame of 6 ms and four ticks or less holds no seek 3 ms from the target, so the
          // element that WebKit moved seeks to the target itself.
          repairLanding = null;
          element.currentTime = landed;
          return true;
        }
        if (issuedFastSeek && typeof element.fastSeek === "function") {
          repairLanding = null;
          element.fastSeek(landed);
          return true;
        }
        repairLanding = { element, target: mediaTime, landed };
        element.currentTime = landed;
        return true;
      } catch {
        repairLanding = null;
        return false;
      }
    };

    /**
     * Puts `entry` into the queue and asks the preview to settle the element, when `entry` is the
     * first paused seek behind a playback (setSeekSettler, ADR 108). Returns true when it waits.
     * The hold of the seeks keeps it there, and releaseSeekHold starts it.
     */
    const waitsToSettle = (
      element: PlaybackMediaElement,
      entry: { mediaTime: number; scrub: boolean },
    ): boolean => {
      if (settleElement === null || !playedSinceSettle || element.paused !== true) {
        return false;
      }
      playedSinceSettle = false;
      queuedSeek = entry;
      seekHoldElement = element;
      settleElement();
      return true;
    };

    /**
     * Starts the seek that waits in the queue (ADR 022), as the `seeked` of the running seek does.
     * A queued seek that kept the playback running (SeekOptions.keepPlaying) starts on the element
     * that still plays, and issueSeek never pauses, so the playback goes on from its target. The
     * first paused seek behind a playback can wait once more (waitsToSettle).
     */
    const startQueuedSeek = (element: PlaybackMediaElement): void => {
      const nextEntry = queuedSeek;
      if (nextEntry === null) {
        return;
      }
      if (waitsToSettle(element, nextEntry)) {
        // The frame of the seek that ran before can be in the state. The wait does not give the
        // edit actions more time to read it (syncPresentedFrame).
        if (get().presentedFrame !== null) {
          set({ presentedFrame: null });
        }
        return;
      }
      queuedSeek = null;
      try {
        issueSeek(element, nextEntry);
      } catch {
        lastAcceptedSeek = null;
        pendingSeekDestination = null;
        lastScrubAudioTarget = null;
        if (get().isPlaying) {
          // The queued seek kept the playback running. A failed seek leaves the element
          // paused, as every failed seek does.
          playSessionId++;
          try {
            element.pause();
          } catch {
            // Ignore DOM exception
          }
        }
        set({
          isPlaying: false,
          error: "seekFailed",
          seekTargetSeconds: null,
          presentedFrame: null,
        });
        return;
      }
      if (nextEntry.scrub) {
        requestScrubBurst(nextEntry.mediaTime);
      }
    };

    /**
     * Issues a seek to the media element (ADR 022).
     *
     * A scrub seek uses `fastSeek` when available to jump to a nearby keyframe, allowing
     * long-GOP sources to present frames more quickly during a drag. An exact seek (click
     * or final release of a drag) ALWAYS assigns `currentTime` so playback lands on the exact
     * target frame.
     */
    const issueSeek = (
      element: PlaybackMediaElement,
      entry: { mediaTime: number; scrub: boolean },
    ): void => {
      repairLanding = null;
      // The seek opens the doubt of the stop again at once, before its `seeking` event runs. No
      // frame is settled between the two, because the element reports `seeking` (ADR 074).
      forgetStopConfirmation();
      issuedTarget = entry.mediaTime;
      issuedStallRepaired = false;
      issuedSeekEnded = false;
      // A seek that keeps the playback running needs no repair of a moved position: the playback
      // moves it anyway (repairSeek). A seek that pauses has paused the element first.
      issuedKeepsPlaying = element.paused === false;
      issuedFastSeek = entry.scrub && typeof element.fastSeek === "function";
      if (issuedFastSeek) {
        element.fastSeek?.(entry.mediaTime);
      } else {
        element.currentTime = entry.mediaTime;
      }
      if (firstFrameCheckPending && !movedBeforeFirstFrame) {
        movedBeforeFirstFrame = !seekShowsExpectedFrame(entry);
      }
      if (calibratedMediaTime === null) {
        // The element left the baseline of the anchor guard before any anchor, so a later first
        // callback cannot identify videoStartPts. Defence in depth: while the calibration is
        // open, no action reaches this line (see seekedBeforeCalibration).
        seekedBeforeCalibration = true;
      }
    };

    /**
     * The seek to the first PTS of a native video source with a known anchor (knownAnchor, ADR 107).
     * Null for each other source.
     */
    const firstPictureSeek = (
      source: PlaybackSource,
    ): { mediaTime: number; scrub: boolean } | null => {
      const anchor =
        source.mediaSource === true || source.audioOnly === true
          ? null
          : knownAnchor(source);
      return anchor === null
        ? null
        : { mediaTime: anchor + seekAimSeconds(source), scrub: false };
    };

    /**
     * True when a seek before the first frame callback still shows the expected first frame
     * (ADR 046): an exact seek into that frame, such as the seek over a start gap. The frame
     * starts at the expected time and lasts one nominal interval. The bounds lie a quarter of an
     * interval away from the start of the frame and from the start of the next frame, where the
     * seeks of the store aim, so the rounding of the times never decides. A real frame of a
     * source on milliseconds can start before its nominal start, so a seek to the next frame
     * must fall outside. A scrub seek lands on a keyframe, so it shows another frame.
     *
     * The check of a native source allows for half a tick only, and its second frame can start one tick
     * behind the first one, also when the two frame rates of the probe are equal. So only a seek to the
     * first PTS keeps that check (ADR 107).
     */
    const seekShowsExpectedFrame = (entry: {
      mediaTime: number;
      scrub: boolean;
    }): boolean => {
      if (entry.scrub || expectedFirstFrame === null || attachedSource === null) {
        return false;
      }
      const first = firstPictureSeek(attachedSource);
      if (first !== null) {
        return entry.mediaTime === first.mediaTime;
      }
      const half = halfFrameSeconds(attachedSource);
      return (
        entry.mediaTime > expectedFirstFrame - half / 2 &&
        entry.mediaTime < expectedFirstFrame + (3 * half) / 2
      );
    };

    /**
     * Takes the known anchor of a source (knownAnchor): the calibration of ADR 003 with the anchor
     * at `anchor`, which is also the origin of the browser media timeline.
     */
    const takeKnownAnchor = (anchor: number): void => {
      calibratedMediaTime = anchor;
      anchorBaselineTime = anchor;
      browserTimelineOriginSeconds = Math.max(0, anchor);
      lastPresentedMediaTime = null;
      lastInferredPts = null;
    };

    /**
     * Requests an audio burst for a scrub seek that has been issued to the element (ADR 022).
     *
     * Audio is requested only when a seek is issued to the element rather than when queued,
     * so that the burst cadence follows the picture decoding cadence. Direction reflects
     * the sign of the movement from the last burst target (1 for forward or initial, -1 for backward).
     * Zero-distance moves are skipped.
     *
     * A backward sample plays no burst and stops the one that sounds. Audio does not play
     * backwards, so each backward burst would seek and play a forward snippet over the frames the
     * drag just left, and a backward drag would sound as a stutter. The sample still becomes the
     * last burst target, so the direction of the next sample counts from it.
     */
    const requestScrubBurst = (mediaTime: number): void => {
      let direction: 1 | -1;
      if (lastScrubAudioTarget === null) {
        direction = 1;
      } else if (mediaTime > lastScrubAudioTarget) {
        direction = 1;
      } else if (mediaTime < lastScrubAudioTarget) {
        direction = -1;
      } else {
        return;
      }
      lastScrubAudioTarget = mediaTime;
      if (direction < 0) {
        scrubCue.stop();
        return;
      }
      // A drag keeps the sound near the pointer, so the controller applies the tight lag limit
      // of a drag (ADR 019).
      scrubCue.request(mediaTime, direction, "drag");
    };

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
      if (
        state.calibrationStatus !== "ready" ||
        state.seekTargetSeconds === null ||
        lastAcceptedSeek === null
      ) {
        return undefined;
      }
      return Math.max(0, lastAcceptedSeek.mediaTime - browserTimelineOriginSeconds);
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

    /**
     * True when a request replaces the running seek at once instead of waiting behind it (ADR
     * 046). On a MediaSource source, a seek outside the buffered data waits for a remux window.
     * A newer request that is not a scrub sample, and whose target that window does not deliver,
     * then replaces it, so a click elsewhere does not wait for the window of the previous one. A
     * request whose target is buffered replaces it too, because it completes at once: the seek
     * over the gap before the first keyframe of a file is such a request, and the seek that it
     * replaces never completes. A scrub sample still waits, so a drag shows a picture each time
     * a window arrives (ADR 022).
     */
    const replacesStarvingSeek = (
      element: PlaybackMediaElement,
      mediaTime: number,
      scrub: boolean,
    ): boolean => {
      if (scrub || attachedSource?.mediaSource !== true) {
        return false;
      }
      const waiting = element.currentTime;
      if (
        typeof waiting !== "number" ||
        !Number.isFinite(waiting) ||
        isBufferedAt(element, waiting)
      ) {
        return false;
      }
      const distance = mediaTime - waiting;
      return (
        distance < -STARVING_SEEK_KEEP_BEHIND_SECONDS ||
        distance > STARVING_SEEK_KEEP_AHEAD_SECONDS ||
        isBufferedAt(element, mediaTime)
      );
    };

    // A media element aborts a running seek when currentTime is assigned again, so a fast series
    // of seeks never presents a frame; one seek in flight with the latest request winning makes
    // each seek complete (ADR 022).
    //
    // `keepPlaying` is the result of seekKeepsPlaying. The seek then does not pause the element
    // and keeps the play session, so the pending play promise still counts. A playing element
    // that gets a new currentTime seeks and plays on from there, and a queued seek that seeked
    // starts later plays on in the same way, because issueSeek never pauses. The caller keeps
    // isPlaying true in its own update.
    const dispatchSeek = (
      element: PlaybackMediaElement,
      mediaTime: number,
      scrub: boolean,
      keepPlaying = false,
      overGap = false,
    ): boolean => {
      // Duplicate rule (ADR 022): drop a SCRUB request (no dispatch, no state change)
      // when its mediaTime equals the last accepted request's mediaTime, whether that
      // request was a scrub or exact.
      // An exact request is NEVER dropped, even when its time equals the previous
      // scrub target, because fastSeek lands on a keyframe rather than the target frame.
      // While the store plays, a scrub request is never dropped either. The rule assumes a
      // paused element that stands at the last request, but after a seek that kept playing
      // (SeekOptions.keepPlaying) the element plays on from it. The first scrub sample of a drag
      // must pause that playback and bring the picture back to the pointer.
      //
      // In an audio source, a scrub request is dropped only when the last accepted request was a scrub
      // request too (ADR 109). Behind an exact seek, the display goes to the start of the step, which
      // can be in front of the target, and a playback can go on from it and pause later. The player has
      // no keyframes, so a second seek to one place does no harm. Behind a scrub request, the display
      // keeps the target, and only play goes on from it.
      const repeats =
        scrub && lastAcceptedSeek?.mediaTime === mediaTime && !get().isPlaying;
      if (
        repeats &&
        (lastAcceptedSeek?.scrub === true || attachedSource?.audioOnly !== true)
      ) {
        return false;
      }

      lastAcceptedSeek = { mediaTime, scrub };
      pendingSeekDestination = mediaTime;
      if (!scrub || repeats) {
        // Exact seeks record their mediaTime as the baseline for scrub audio, so the first
        // scrub after pointer down measures its direction from pointer-down time and a zero
        // move makes no sound (ADR 022). An accepted repeat of an exact seek is such a move, and a
        // pause can have removed the baseline of that seek.
        lastScrubAudioTarget = mediaTime;
      }

      if (!keepPlaying) {
        playSessionId++;
        try {
          element.pause();
        } catch {
          // Ignore DOM exception
        }
      }

      // A request during the hold after a `seeked` waits in the queue too, and the release of
      // the hold starts it (holdSeeks, ADR 046 measurement 31).
      const held = seekHoldElement === element && element.seeking !== true;
      if (
        !overGap &&
        (held ||
          (element.seeking === true &&
            !replacesStarvingSeek(element, mediaTime, scrub)))
      ) {
        queuedSeek = { mediaTime, scrub };
        return true;
      }
      if (!overGap && waitsToSettle(element, { mediaTime, scrub })) {
        return true;
      }

      try {
        issueSeek(element, { mediaTime, scrub });
        queuedSeek = null;
      } catch {
        queuedSeek = null;
        lastAcceptedSeek = null;
        pendingSeekDestination = null;
        lastScrubAudioTarget = null;
        if (keepPlaying) {
          // A failed seek leaves the element paused, as every failed seek does, so the store
          // does not report a pause while the element plays on.
          playSessionId++;
          try {
            element.pause();
          } catch {
            // Ignore DOM exception
          }
        }
        set({
          isPlaying: false,
          error: "seekFailed",
          seekTargetSeconds: null,
          presentedFrame: null,
        });
        return false;
      }

      if (scrub) {
        requestScrubBurst(mediaTime);
      }
      return true;
    };

    /**
     * The bounds of a nominal step, as positions on the browser media timeline, the axis of
     * currentTime, which ADR 003 does not require to start at 0.
     *
     * The lower bound is the start of that timeline, or the calibrated first frame when it lies
     * later, because no frame precedes the one videoStartPts names. A target below the start
     * would never equal the position the next press reads back, because the browser moves it to
     * the start, so each press would seek again.
     *
     * The probe prefers the duration of the video stream, which counts from the first video
     * frame, so the approximate duration goes on the lower bound. The element stops a seek at
     * its own duration, an end position that caps any overshoot of that sum and that can be
     * rounded to the clock of the web view. Clamp to it as seekApproximate does, so that the
     * element reports back exactly the clamp value and the edge check of the step fires on the
     * next step. When the stream duration is invalid, the probe falls back to the container
     * duration, which counts from the container start, so the sum can overshoot by the distance
     * from the origin to the first frame; the element duration caps that overshoot when the
     * element reports one. Without either duration there is no upper bound.
     */
    const nominalStepBounds = (
      source: PlaybackSource,
      calibratedOrigin: number | null,
    ): { readonly lower: number; readonly upper: number } => {
      const lower =
        calibratedOrigin === null
          ? browserTimelineOriginSeconds
          : Math.max(browserTimelineOriginSeconds, calibratedOrigin);
      const approximateDuration = source.approximateDurationSeconds;
      const approximateEnd =
        typeof approximateDuration === "number" &&
        Number.isFinite(approximateDuration) &&
        approximateDuration > 0
          ? lower + approximateDuration
          : Number.POSITIVE_INFINITY;
      const runtimeDuration = get().runtimeBrowserDurationSeconds;
      const upper =
        runtimeDuration === null
          ? approximateEnd
          : Math.min(approximateEnd, runtimeDuration);
      return { lower, upper };
    };

    /**
     * The position on the browser media timeline that seekApproximate moves the element to, or
     * null when there is none.
     *
     * The caller passes seconds elapsed from the start of the source, the axis the ruler and the
     * approximate clock both use, so the origin of the browser media timeline goes back on. The
     * element stops a seek at its own duration.
     */
    const approximateSeekTarget = (seconds: number): number | null => {
      let target = seconds + browserTimelineOriginSeconds;
      const runtimeDuration = get().runtimeBrowserDurationSeconds;
      if (runtimeDuration !== null) {
        target = Math.min(target, runtimeDuration);
      }
      return Number.isFinite(target) && target >= 0 ? target : null;
    };

    /**
     * The frames that the steps of a deferred navigation can reach, and where they are, or null
     * when the source gives no step.
     *
     * The anchor is not known yet, so the frames are counted on the nominal grid from the lower
     * bound of a step without a calibration, the start of the browser media timeline, where ADR
     * 003 expects the first frame. The steps start from the target of the deferred seek, or
     * from the position the element holds when there is no seek. A PTS goes through the same
     * start. These values serve the display target and the edge rule of the deferred steps
     * only. The steps themselves run through seekNominal when the calibration settles, and it
     * applies its own grid, clamps and edges then (ADR 022).
     */
    const deferredStepGeometry = (
      seek: DeferredSeek | null,
    ): {
      readonly fps: Rational;
      readonly lower: number;
      readonly upper: number;
      readonly stepStart: number;
      readonly startFrame: number;
      readonly lastFrame: number;
      readonly onGrid: boolean;
    } | null => {
      if (!attachedSource || !attachedElement) {
        return null;
      }
      const fps = getNominalFrameRate(attachedSource);
      if (fps === null) {
        return null;
      }
      let start: number | null;
      if (seek === null) {
        start = attachedElement.currentTime;
      } else if (seek.kind === "approximate") {
        start = approximateSeekTarget(seek.seconds);
      } else {
        const elapsed =
          attachedSource.videoStartPts === null
            ? null
            : ptsElapsedSeconds(
                seek.pts,
                attachedSource.videoStartPts,
                attachedSource.videoTimeBase,
              );
        start = elapsed === null ? null : browserTimelineOriginSeconds + elapsed;
      }
      if (typeof start !== "number" || !Number.isFinite(start)) {
        return null;
      }
      const { lower, upper } = nominalStepBounds(attachedSource, null);
      const stepStart = Math.max(Math.min(start, upper), lower);
      // The ADR 028 rule: the nominal frame that contains a position, rounded down after the
      // frame boundary margin, as the step on the grid names frames.
      const startFrame = nominalFrameAt(attachedSource, stepStart - lower, fps);
      // The frame that contains the end position is the last frame a step reaches: a step past
      // it clamps to the end, inside that same frame. With the extent in ticks, the last frame
      // of the extent comes first, as it bounds a step after the anchor
      // (startsAtLastFrameOfExtent): the frame that holds the end position by the margin is
      // then the frame after it, which does not exist.
      const endFrame = Number.isFinite(upper)
        ? nominalFrameAt(attachedSource, upper - lower, fps)
        : Number.POSITIVE_INFINITY;
      const extentLast = extentLastFrameIndex(attachedSource, fps);
      const lastFrame = Math.max(
        startFrame,
        extentLast === null ? endFrame : Math.min(endFrame, extentLast),
      );
      if (!Number.isSafeInteger(startFrame)) {
        return null;
      }
      return {
        fps,
        lower,
        upper,
        stepStart,
        startFrame,
        lastFrame,
        onGrid: hasExactFrameGrid(attachedSource),
      };
    };

    /**
     * The display target of a deferred navigation, in seconds from the start of the source, or
     * null when it moves nothing (ADR 022).
     *
     * A deferred seek alone shows its target as seekApproximate and seekToPts show it. A step
     * shows the nominal start of its target frame on a source where the step uses the frame
     * grid, and its relative target elsewhere, as seekNominal shows it. The target frame is
     * counted from the start of the timeline. When the calibrated first frame lies there, as it
     * does for most sources, the playhead does not move when the request runs.
     *
     * The grid display assumes that the calibration becomes ready. When it becomes unavailable
     * instead, the step runs off the grid, as the start position plus its intervals, and the
     * playhead moves when it runs. It moves by the part of a frame at which the deferred seek
     * lies, so by less than one frame, and not at all for a step from the element position,
     * which stands at the start of a frame.
     */
    const deferredDisplaySeconds = (entry: DeferredNavigation): number | null => {
      const { seek, frames } = entry;
      if (frames === 0) {
        if (seek === null) {
          return null;
        }
        if (seek.kind === "approximate") {
          const target = approximateSeekTarget(seek.seconds);
          return target === null
            ? null
            : Math.max(0, target - browserTimelineOriginSeconds);
        }
        if (seek.displaySeconds !== undefined) {
          return seek.displaySeconds;
        }
        const elapsed =
          attachedSource?.videoStartPts == null
            ? null
            : ptsElapsedSeconds(
                seek.pts,
                attachedSource.videoStartPts,
                attachedSource.videoTimeBase,
              );
        return elapsed === null ? null : Math.max(0, elapsed);
      }
      const geometry = deferredStepGeometry(seek);
      if (geometry === null) {
        return null;
      }
      const { fps, lower, upper, stepStart, startFrame, onGrid } = geometry;
      if (onGrid) {
        return Math.max(0, ((startFrame + frames) * fps.d) / fps.n);
      }
      const target = Math.max(
        Math.min(stepStart + (frames * fps.d) / fps.n, upper),
        lower,
      );
      return Math.max(0, target - lower);
    };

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
      beginNavigation();
      playSessionId++;
      if (priming?.element !== attachedElement) {
        try {
          attachedElement.pause();
        } catch {
          // Ignore DOM exception
        }
      }
      // A step back to the position the element holds leaves nothing to do.
      deferredNavigation = entry.seek === null && entry.frames === 0 ? null : entry;
      set({
        isPlaying: false,
        error: null,
        presentedFrame: null,
        seekTargetSeconds: deferredDisplaySeconds(entry),
        hasDeferredNavigation: deferredNavigation !== null,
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
      beginNavigation();
      const raises = reload === null;
      reload = {
        sourceRevisionKey: activeSourceRevisionKey,
        request: entry,
        phase: "requested",
        recalibration: reload?.recalibration === true,
      };
      set({
        error: null,
        seekTargetSeconds: deferredDisplaySeconds(entry),
        ...(raises ? { reloadGeneration: get().reloadGeneration + 1 } : {}),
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
      beginNavigation();
      scrubCue.stop();
      lastScrubAudioTarget = null;
      queuedSeek = null;
      lastAcceptedSeek = null;
      pendingSeekDestination = null;
      repairLanding = null;
      deferredNavigation = null;
      endPriming(true);
      playSessionId++;
      try {
        element.pause();
      } catch {
        // Ignore DOM exception
      }
      reload = {
        sourceRevisionKey: activeSourceRevisionKey,
        request,
        phase: "requested",
        recalibration: true,
      };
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
     * The position that the replacement of a ready element goes back to (replacePreviewElement,
     * ADR 070), as the request of the reload and its display target in seconds from the start of
     * the source. The latest request of the user wins, as at each reload (ADR 022, ADR 063):
     *
     * 1. A navigation that waits for the calibration anchor, with its seek and its steps. A scrub
     *    seek becomes an exact seek, as in syncAnchorWaitExpired: the timeline ends a scrub
     *    gesture when the element goes, so no exact seek at its release would follow a keyframe.
     * 2. A seek that is pending, on a ready calibration: the PTS of its destination, with its
     *    display target. Without a calibration, or with no destination recorded: its display
     *    target in seconds, as recalibrate takes it.
     * 3. On a ready calibration, the confirmed frame. Its PTS goes back to that frame exactly, and
     *    the display target is the start of that frame, where the playhead stands.
     * 4. The position of the approximate clock, as recalibrate takes it, or null.
     *
     * The PTS and the seconds are positions of the source, so no time of the old element enters
     * the calibration of the new one.
     */
    const replacementTarget = (
      state: PlaybackState,
    ): {
      readonly request: DeferredNavigation | null;
      readonly displaySeconds: number | null;
    } => {
      const entry = deferredNavigation;
      if (entry !== null) {
        return {
          request:
            entry.seek?.scrub === true
              ? { seek: { ...entry.seek, scrub: false }, frames: entry.frames }
              : entry,
          displaySeconds: state.seekTargetSeconds,
        };
      }
      const frame = state.presentedFrame;
      const startPts = attachedSource?.videoStartPts ?? null;
      // A pending seek on a ready calibration: its destination, the media time that the element
      // was sent to, or that waits in the queue behind a running seek. For a frame seek that is
      // the middle of the frame, while the display target is the nominal start of the frame, and
      // that start can convert to a PTS one tick before the real start of the frame. The
      // calibration of the old element maps the destination to a PTS, as it maps a presented
      // frame, and the new element presents the frame that the seek named. The playhead keeps
      // the display target.
      //
      // The destination is the queued seek, else the last accepted seek, else the issued
      // destination (pendingSeekDestination). Play flushes a queued seek to the element and clears
      // the first two, while the display target stays until the frame comes, so the third keeps
      // the seek. None of the three can name an older seek than the display target: every seek
      // that sets the display target on a ready calibration goes through dispatchSeek, which
      // writes the last accepted seek and the issued destination before it queues the seek or
      // sends it, and a queued seek is that same seek. The position of the element is no
      // fallback: a
      // `seeked` before the frame callback lets a playing element move on while the target still
      // waits, and the position would then be seconds after the seek.
      const destinationTime =
        queuedSeek?.mediaTime ?? lastAcceptedSeek?.mediaTime ?? pendingSeekDestination;
      if (
        state.seekTargetSeconds !== null &&
        state.calibrationStatus === "ready" &&
        calibratedMediaTime !== null &&
        destinationTime !== null &&
        Number.isFinite(destinationTime) &&
        attachedSource !== null &&
        startPts !== null
      ) {
        const pts = mediaTimeToPts(
          destinationTime,
          calibratedMediaTime,
          startPts,
          attachedSource.videoTimeBase,
        );
        if (pts !== null) {
          return {
            request: {
              seek: {
                kind: "pts",
                pts,
                scrub: false,
                displaySeconds: state.seekTargetSeconds,
              },
              frames: 0,
            },
            displaySeconds: state.seekTargetSeconds,
          };
        }
      }
      if (
        state.seekTargetSeconds === null &&
        state.calibrationStatus === "ready" &&
        frame !== null &&
        attachedSource !== null &&
        startPts !== null
      ) {
        const elapsed = ptsElapsedSeconds(
          frame.inferredSourcePts,
          startPts,
          attachedSource.videoTimeBase,
        );
        if (elapsed !== null) {
          return {
            request: {
              seek: { kind: "pts", pts: frame.inferredSourcePts, scrub: false },
              frames: 0,
            },
            displaySeconds: Math.max(0, elapsed),
          };
        }
      }
      const position = state.seekTargetSeconds ?? state.approximateBrowserTimeSeconds;
      const seconds =
        position !== null && Number.isFinite(position) ? Math.max(0, position) : null;
      return seconds === null
        ? { request: null, displaySeconds: null }
        : {
            request: {
              seek: {
                kind: "approximate",
                seconds,
                scrub: false,
                keepBrowserTimeline: false,
              },
              frames: 0,
            },
            displaySeconds: seconds,
          };
    };

    /**
     * True when a seek to the PTS shows the frame that the anchor presented, on a calibrated
     * source whose element has not moved since the anchor.
     *
     * A target at or before videoStartPts shows the first frame. On the frame grid (ADR 022), a
     * target inside nominal frame 0, counted from the calibrated first frame by the ADR 028 rule,
     * shows it too. Off the grid no frame boundary is known, so only the first test applies.
     *
     * Only the first test applies to an audio source too (ADR 109). Its player ends each seek with a
     * report, and a playback starts at the exact place of the seek.
     */
    const ptsShowsAnchorFrame = (pts: Pts): boolean => {
      if (!attachedSource || !isPtsString(pts)) {
        return false;
      }
      const startPts = attachedSource.videoStartPts;
      const timeBase = attachedSource.videoTimeBase;
      if (startPts === null || !isPtsString(startPts)) {
        return false;
      }
      if (BigInt(pts) <= BigInt(startPts)) {
        return true;
      }
      const fps = getNominalFrameRate(attachedSource);
      if (
        attachedSource.audioOnly === true ||
        fps === null ||
        !hasExactFrameGrid(attachedSource)
      ) {
        return false;
      }
      const elapsed = ptsElapsedSeconds(pts, startPts, timeBase);
      if (elapsed === null) {
        return false;
      }
      const marginSeconds = frameBoundaryMarginSeconds(fps, timeBase);
      return Math.floor(((elapsed + marginSeconds) * fps.n) / fps.d) <= 0;
    };

    /**
     * The seek that a deferred seek runs as once the calibration has left "calibrating", or
     * null when it is dropped.
     *
     * Ready:
     * - A seek with `keepBrowserTimeline`, End on the approximate clock (ADR 026), stays on the
     *   browser media timeline, as the same call runs after the anchor. A target at or before
     *   the anchor frame is dropped for the reason below.
     * - Any other ruler position becomes the PTS that the same position names on a calibrated
     *   source: videoStartPts plus its seconds in ticks, the conversion of a click on the ruler
     *   once the calibration holds (calculatePtsFromClientX). The deferred seconds count from the
     *   start of the browser timeline, and the ruler of a calibrated source counts from the
     *   calibrated first frame. Without the conversion, an audio-first lead would move the
     *   playhead back by that lead when the seek runs, and the steps after it would jump by the
     *   lead times the frame rate. The seconds are the ones the display target showed, clamped
     *   to the element duration as seekApproximate clamps them.
     * - A seek to the frame that the anchor presented is dropped (ptsShowsAnchorFrame). That
     *   frame is on screen, and a seek to it can bring no frame callback (ADR 022), which would
     *   leave presentedFrame null and the edit actions disabled. During playback the frame on
     *   screen changes, so nothing is dropped.
     *
     * Unavailable: the approximate path. A PTS goes to its elapsed seconds on the approximate
     * clock, because seekToPts has no mapping there.
     */
    const settleDeferredSeek = (
      seek: DeferredSeek,
      state: PlaybackState,
    ): SettledSeek | null => {
      if (!attachedSource) {
        return null;
      }
      const startPts = attachedSource.videoStartPts;
      const timeBase = attachedSource.videoTimeBase;
      if (
        state.calibrationStatus !== "ready" ||
        calibratedMediaTime === null ||
        startPts === null ||
        !isPtsString(startPts)
      ) {
        if (seek.kind === "approximate") {
          return seek;
        }
        const elapsed =
          startPts === null ? null : ptsElapsedSeconds(seek.pts, startPts, timeBase);
        return elapsed === null
          ? null
          : { kind: "approximate", seconds: Math.max(0, elapsed), scrub: seek.scrub };
      }
      let pts: Pts;
      if (seek.kind === "approximate") {
        const target = approximateSeekTarget(seek.seconds);
        if (target === null) {
          return null;
        }
        if (seek.keepBrowserTimeline) {
          // Before or at the anchor frame, the browser shows that frame, which is on screen.
          return !state.isPlaying &&
            target <= calibratedMediaTime + NOMINAL_STEP_EDGE_TOLERANCE_SECONDS
            ? null
            : seek;
        }
        const converted = elapsedSecondsToPts(
          Math.max(0, target - browserTimelineOriginSeconds),
          startPts,
          timeBase,
        );
        if (converted === null) {
          // No safe PTS for the position: it stays on the browser timeline.
          return seek;
        }
        pts = converted;
      } else {
        pts = seek.pts;
      }
      if (!state.isPlaying && ptsShowsAnchorFrame(pts)) {
        return null;
      }
      return {
        kind: "pts",
        pts,
        scrub: seek.scrub,
        ...(seek.kind === "pts" && seek.displaySeconds !== undefined
          ? { displaySeconds: seek.displaySeconds }
          : {}),
        ...(seek.kind === "pts" && seek.stepCue !== undefined
          ? { stepCue: seek.stepCue }
          : {}),
      };
    };

    /**
     * Runs the deferred navigation once the calibration has left "calibrating", through the
     * ordinary actions, so every rule of those actions applies: the coalesced seeks, the frame
     * grid, the clamps and the edges of a step (ADR 022). The seek goes first, and the steps
     * count from it (settleDeferredSeek).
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
    const runDeferredNavigation = (): void => {
      const entry = deferredNavigation;
      if (entry === null) {
        return;
      }
      deferredNavigation = null;
      const revision = navigationRevision;
      const attachment = attachmentGeneration;
      // The deferred request and its display target go. The action that runs sets its own.
      set({ hasDeferredNavigation: false, seekTargetSeconds: null });
      // A listener of that write that navigated sent a newer request, which replaces this one
      // (navigationRevision). A listener that replaced the element took the attachment that the
      // request belongs to (attachmentGeneration).
      if (navigationRevision !== revision || attachmentGeneration !== attachment) {
        return;
      }
      const state = get();
      if (
        !attachedSource ||
        !attachedElement ||
        !state.isReady ||
        state.calibrationStatus === "calibrating"
      ) {
        return;
      }
      const seek = entry.seek === null ? null : settleDeferredSeek(entry.seek, state);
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
        ptsShowsAnchorFrame(entry.seek.pts)
      ) {
        scrubCue.request(calibratedMediaTime, entry.seek.stepCue);
      }
      const runSeek = (settled: SettledSeek): void => {
        if (settled.kind === "pts") {
          const before = navigationRevision;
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
            navigationRevision === before + 1 &&
            get().seekTargetSeconds !== null
          ) {
            set({ seekTargetSeconds: settled.displaySeconds });
          }
        } else {
          get().seekApproximate(settled.seconds, { scrub: settled.scrub });
        }
      };
      const runSteps = (frames: number): void => {
        deferredStepsRunning = true;
        try {
          get().seekNominal(frames);
        } finally {
          deferredStepsRunning = false;
        }
      };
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
      const startPts = attachedSource.videoStartPts;
      const seekMediaTime =
        seek.kind === "approximate"
          ? approximateSeekTarget(seek.seconds)
          : calibratedMediaTime === null || startPts === null
            ? null
            : ptsToMediaTime(
                seek.pts,
                startPts,
                calibratedMediaTime,
                attachedSource.videoTimeBase,
              );
      // An action that accepts the request raises the revision once. Any other count after it
      // means that a listener of its write navigated, or that the action refused the request,
      // and the rest of the request does not run. Nor does it run on another attachment.
      if (seekMediaTime === null) {
        runSeek(seek);
        if (
          navigationRevision === revision + 1 &&
          attachmentGeneration === attachment
        ) {
          runSteps(entry.frames);
        }
        return;
      }
      const placeholder = { mediaTime: seekMediaTime, scrub: seek.scrub };
      queuedSeek = placeholder;
      runSteps(entry.frames);
      if (queuedSeek === placeholder) {
        queuedSeek = null;
        if (
          navigationRevision === revision + 1 &&
          attachmentGeneration === attachment
        ) {
          runSeek(seek);
        }
      }
    };

    /**
     * True when a frame step starts at or after the last frame of the extent that
     * `videoDurationTicks` reports, on a calibrated source (ADR 026). stepToFrame reads it for a
     * forward step that the end position clamped, which then cannot show a later frame.
     *
     * - On the frame grid, the start frame is at or after the last nominal frame of the extent,
     *   `lastFrameIndexOfExtent`, the frame that End goes to.
     * - Off the grid, no frame boundary is known. The start position is at or after the media
     *   time of the last tick of the extent, the target of End. The frame that holds that tick
     *   holds every later position, so the step would show the same frame.
     *
     * False without a calibration or without a valid extent in ticks: the edge rule then keeps
     * its other tests only.
     *
     * @param startFrame The frame the step starts from on the grid, or null off the grid.
     * @param startPosition The position the step starts from on the browser media timeline.
     */
    const startsAtLastFrameOfExtent = (
      source: PlaybackSource,
      fps: Rational,
      calibratedOrigin: number | null,
      startFrame: number | null,
      startPosition: number,
    ): boolean => {
      const extent = source.videoDurationTicks;
      const startPts = source.videoStartPts;
      if (
        calibratedOrigin === null ||
        !isTickCountString(extent) ||
        startPts === null ||
        !isPtsString(startPts)
      ) {
        return false;
      }
      if (startFrame !== null) {
        const lastFrame = extentLastFrameIndex(source, fps);
        return lastFrame !== null && startFrame >= lastFrame;
      }
      const extentTicks = BigInt(extent);
      if (extentTicks < 1n) {
        return false;
      }
      const lastTick = BigInt(startPts) + extentTicks - 1n;
      if (lastTick > I64_MAX) {
        return false;
      }
      const lastTickTime = ptsToMediaTime(
        lastTick.toString() as Pts,
        startPts,
        calibratedOrigin,
        source.videoTimeBase,
      );
      return (
        lastTickTime !== null &&
        startPosition >= lastTickTime - NOMINAL_STEP_EDGE_TOLERANCE_SECONDS
      );
    };

    /**
     * The frame step of seekNominal and seekToFrameIndex once the calibration has left
     * "calibrating", on the frame grid or off it (ADR 022). The caller checks the source, the
     * element, the readiness and the nominal rate, and passes them.
     *
     * A relative request steps `deltaFrames` frames from the frame the step starts from. An
     * absolute request goes to nominal frame `frameIndex` of the grid, and only on the grid; off
     * it the request does nothing. Both share every rule below: the start frame, the aim in the
     * target frame, the clamps, the edge no-op and the display target. The absolute request takes
     * its direction from the start frame, so a target that is the start frame is the edge no-op of
     * ADR 022 and ADR 026: a seek to the frame on screen, or to the frame of the pending exact
     * seek, does nothing. During playback that rule still holds while the element is inside the
     * start frame, and the request only pauses. Once the element has left the start frame, an
     * absolute request seeks back to it.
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
    const stepToFrame = (
      request: FrameStepRequest,
      state: PlaybackState,
      source: PlaybackSource,
      element: PlaybackMediaElement,
      fps: Rational,
    ): FrameStepOutcome => {
      const pending =
        queuedSeek ?? (lastAcceptedSeek?.scrub === true ? lastAcceptedSeek : null);
      const currentBrowserTime = pending?.mediaTime ?? repairedPosition(element);
      if (
        typeof currentBrowserTime !== "number" ||
        !Number.isFinite(currentBrowserTime)
      ) {
        return "none";
      }

      // The calibrated first frame, while the calibration holds. It is the frame videoStartPts
      // names, so it is the start of nominal frame 0 and of the axis on which an inferred PTS
      // reports elapsed seconds.
      const calibratedOrigin =
        state.calibrationStatus === "ready" ? calibratedMediaTime : null;

      // The bounds on the browser media timeline (see nominalStepBounds). The edge check below
      // relies on the element reporting back exactly a clamp value.
      const { lower: lowerBound, upper: upperBound } = nominalStepBounds(
        source,
        calibratedOrigin,
      );

      // The step starts from the start position moved into the bounds. A step forward from a
      // position before the calibrated first frame therefore reaches the frame after it, and
      // not the frame already on screen, which can produce no RVFC callback (ADR 022). Each
      // clamp applies the lower bound last, so a step never seeks before the start of the
      // media when bad metadata puts the upper bound below it.
      const stepStart = Math.max(Math.min(currentBrowserTime, upperBound), lowerBound);

      // The step names frames on the nominal grid only when three conditions hold:
      // - A calibration holds. Frame 0 of the grid then starts at the calibrated first frame,
      //   the origin of the elapsed seconds that the timecode shows for the presented frame
      //   (videoStartPts), so the step and the timecode count the same frames (ADR 028).
      //   Without a calibration no frame boundary is known: the start of the timeline is not
      //   one when the audio starts before the video.
      // - The frame rate is constant: the average and the real frame rate do not differ, the
      //   test the timecode uses. At a variable rate the real frames do not follow the nominal
      //   grid, and a grid target skips a frame after a dropped or a longer frame.
      // - The grid is exact on the video time base (isFrameGridExact): the interval is a whole
      //   number of ticks, or one tick is less than half the interval minus 1 us. A real frame
      //   start lies less than one tick from its nominal start on every time base, so only
      //   then does the frame on screen round to its own nominal frame. On a coarser time
      //   base, such as 1/24 at 23.976 fps, one tick is almost a whole frame.
      //
      // On the grid, a video aims at the middle of the target frame, not at its nominal start.
      // A container such as Matroska stores each PTS rounded to the millisecond, so a real frame
      // can start after its nominal start, and a seek to the nominal start then presents the
      // frame before it again. The middle lies half an interval from both ends of the frame.
      //
      // Off the grid, the step moves the start position by the nominal interval, as it did
      // before the grid existed.
      //
      // A step of ten frames (ADR 026) is one request with ten frames, so it is one target and
      // one cue.
      const gridOrigin =
        calibratedOrigin !== null && hasExactFrameGrid(source)
          ? calibratedOrigin
          : null;
      let grid: {
        readonly startFrame: number;
        readonly targetFrame: number;
        readonly frameIndexAt: (browserTime: number) => number;
      } | null = null;
      // A source that plays through a MediaSource knows where each frame of its buffered data
      // starts (syncFrameTable, ADR 046). While a calibration holds, a relative step moves by
      // those frames and not by the nominal grid. A live recording can change its frame rate,
      // and its timestamps can drift from the grid, so a grid target can lie inside the frame on
      // screen, and the next press would then aim at the same place and do nothing (ADR 022). The
      // step counts from the frame on screen when no seek is pending, no display target is set
      // and a frame is on screen, as on the grid, and otherwise from the start position. It aims
      // inside the frame it reaches, at most half a nominal interval after its start. Where the
      // table does not know the frame it counts from or the frame it reaches, as beyond the
      // appended data, the step keeps the grid or the relative target below. So does a step to a
      // frame outside the bounds, as a frame that the extent leaves out: the clamp, the edge rules
      // and the display of the grid then apply (ADR 026). The steps of a deferred navigation count
      // nominal frames (DeferredNavigation), so they keep the grid too.
      const onScreen = state.presentedFrame;
      const realCandidate =
        request.kind === "relative" &&
        calibratedOrigin !== null &&
        frameTable !== null &&
        !deferredStepsRunning
          ? realFrameStep(
              frameTable.frameStarts(),
              pending === null && state.seekTargetSeconds === null && onScreen !== null
                ? onScreen.mediaTime
                : stepStart,
              request.deltaFrames,
              fps.d / (2 * fps.n),
            )
          : null;
      const real =
        realCandidate !== null &&
        realCandidate.target >= lowerBound &&
        realCandidate.target <= upperBound
          ? realCandidate
          : null;
      const isAudio = source.audioOnly === true;
      let unclampedTarget: number;
      // The sign of the step: the sign of the relative step, or for an absolute target the side
      // of the start frame on which the target frame lies, and 0 when it is the start frame.
      let direction: number;
      if (real !== null && request.kind === "relative") {
        unclampedTarget = real.target;
        direction = Math.sign(request.deltaFrames);
      } else if (gridOrigin === null) {
        // An absolute target needs the grid (seekToFrameIndex checks it first).
        if (request.kind === "absolute") {
          return "none";
        }
        unclampedTarget = stepStart + (request.deltaFrames * fps.d) / fps.n;
        direction = Math.sign(request.deltaFrames);
      } else {
        // The nominal frame that contains a browser position. The position is converted once, to
        // elapsed seconds on the grid.
        //
        // The frame boundary margin of the timecode (ADR 028) comes from the same rate and time
        // base, so the step and the timecode name the same frame for the same position. It is
        // one tick when the interval is not a whole number of ticks, so a frame start that the
        // container rounded early, also against a rounded first PTS, still counts as its own
        // frame. On an exact grid it is less than half an interval minus 1 us, so the target of
        // the step before never reads as the next frame.
        const frameIndexAt = (browserTime: number): number =>
          nominalFrameAt(source, browserTime - gridOrigin, fps);

        // The start frame:
        // - With no seek pending, no display target and a frame on screen, it is that frame.
        //   RVFC reports the real start of the frame, which lies less than one tick from its
        //   nominal start, and on an exact grid one tick is less than half an interval, so
        //   rounding to the nearest frame is exact. currentTime can instead stand anywhere in
        //   the frame after a click, a drag or a pause, up to a tick before the next real start,
        //   where the rule below would name the next frame.
        // - A display target that is still set means that the last seek has not reported its
        //   frame. The frame on screen can then be the frame from before that seek: its late
        //   callback can arrive while the seek runs. Starting from it would aim at the frame of
        //   the pending target, and the edge rule would drop the press.
        // - Otherwise it is the frame of the start position. A pending or reached target of an
        //   earlier step on a video is the middle of its frame, half an interval from each
        //   boundary, so a held key advances exactly one frame for each press and never drifts
        //   (ADR 021). Each target comes from a whole frame index and not from the earlier target
        //   plus an interval, so no rounding error accumulates. A frame start from seekToPts, or
        //   from a step on an audio source, lies within one tick of its nominal start, which the
        //   margin covers.
        const presented = state.presentedFrame;
        let startFrame: number;
        if (
          pending === null &&
          state.seekTargetSeconds === null &&
          presented !== null
        ) {
          const exactFrame = ((presented.mediaTime - gridOrigin) * fps.n) / fps.d;
          // A tie breaks away from zero (ADR 002).
          startFrame =
            exactFrame < 0 ? -Math.round(-exactFrame) : Math.round(exactFrame);
        } else {
          startFrame = frameIndexAt(stepStart);
        }
        const wantedFrame =
          request.kind === "absolute"
            ? request.frameIndex
            : startFrame + request.deltaFrames;
        direction = Math.sign(wantedFrame - startFrame);
        if (!Number.isSafeInteger(startFrame) || !Number.isSafeInteger(wantedFrame)) {
          return "none";
        }
        const targetFrame = isAudio
          ? Math.max(0, Math.min(wantedFrame, latestFrameIndex(source)))
          : wantedFrame;
        unclampedTarget = gridOrigin + frameAimSeconds(source, targetFrame, fps);
        grid = { startFrame, targetFrame, frameIndexAt };
      }
      if (!Number.isFinite(unclampedTarget)) {
        return "none";
      }
      // The clamp can pull the target to a bound: the calibrated first frame or the start of
      // the timeline, or the end position. The target of an audio source is a step inside it.
      let targetTime = isAudio
        ? unclampedTarget
        : Math.max(Math.min(unclampedTarget, upperBound), lowerBound);
      // A step never moves against its direction when it starts outside the bounds. The rule
      // compares against the real start position, currentBrowserTime (the pending target when
      // one exists, and currentTime when none exists), not against stepStart. The element can
      // stand outside the bounds: the probe reports the duration of the video stream, and the
      // element plays to the end of the container, which can lie later. A forward step from
      // there would otherwise seek back, and a backward step from a position before the
      // calibrated first frame would seek forward. Inside the bounds only a step from the frame
      // on screen can aim behind currentTime, when playback moved currentTime past that frame
      // before its callback, and the frame on screen is then the right start.
      if (
        !isAudio &&
        currentBrowserTime !== stepStart &&
        ((direction > 0 && targetTime < currentBrowserTime) ||
          (direction < 0 && targetTime > currentBrowserTime))
      ) {
        targetTime = currentBrowserTime;
      }

      // WKWebView can end the last seek of a quick series of steps back on the frame of the seek
      // before it. currentTime reports the new target, but the picture and the frame callback
      // keep the frame before, with no later callback. That callback clears the display target,
      // so the frame on screen starts after the element. A step back from that frame then aims
      // at the position of the element. The first edge test below reads that target as an edge,
      // for this press and for each later one, though the picture did not move. A seek to the
      // position of the element, or 3 ms from it, leaves that picture in place.
      //
      // The step therefore aims at the frame before the frame of the element. It sends one
      // ordinary seek to another frame, which moves the picture. The picture skips the frame of
      // the element once. The frame callback still names the frame that the seek shows, so a
      // mark stays exact (ADR 003, ADR 026). If the picture showed the frame of the element and
      // only its callback was lost, a step of one frame goes one frame back from that picture.
      //
      // The rule takes only that case, so every other step keeps its edge rules:
      // - A relative step back. A step forward can aim past the last video frame. When the video
      //   ends before the audio and the probe gives no extent in ticks, the element stands after
      //   that frame while it is rightly on screen. There the edge no-op must stay. A typed frame
      //   (seekToFrameIndex) keeps it too.
      // - A native source on the frame grid. Off the grid no frame boundary is known. A source
      //   that plays through a MediaSource has its own repair (ADR 046). Its real frames can be
      //   longer than the grid, so a target at the element can lie in the frame on screen.
      // - A target that no bound and no direction rule moved, an element inside the bounds, and a
      //   frame before the frame of the element inside the bounds. At the first frame the edge
      //   rule stays, and a step forward moves the picture.
      // - A paused element that does not seek, with no pending seek and no display target, so the
      //   step starts from the frame on screen.
      // - A frame on screen that starts after the position of the element, so the picture and the
      //   element disagree. A file can report a constant rate while its frames are uneven. A
      //   frame that starts in the middle of a nominal frame then rounds to the next nominal
      //   frame, and a step back from it aims at its own start. That frame holds the position of
      //   the element, so the edge no-op stays there, as before.
      if (
        grid !== null &&
        gridOrigin !== null &&
        request.kind === "relative" &&
        direction < 0 &&
        source.mediaSource !== true &&
        targetTime === unclampedTarget &&
        currentBrowserTime === stepStart &&
        Math.abs(targetTime - currentBrowserTime) <
          NOMINAL_STEP_EDGE_TOLERANCE_SECONDS &&
        !state.isPlaying &&
        element.paused !== false &&
        element.seeking !== true &&
        pending === null &&
        state.seekTargetSeconds === null &&
        state.presentedFrame !== null &&
        state.presentedFrame.mediaTime >
          currentBrowserTime + SEEKED_FRAME_TOLERANCE_SECONDS
      ) {
        const frameBefore = grid.targetFrame - 1;
        const targetBefore = gridOrigin + nominalFrameMiddleSeconds(frameBefore, fps);
        if (
          Number.isSafeInteger(frameBefore) &&
          Number.isFinite(targetBefore) &&
          targetBefore >= lowerBound &&
          targetBefore <= upperBound
        ) {
          grid = { ...grid, targetFrame: frameBefore };
          unclampedTarget = targetBefore;
          targetTime = targetBefore;
        }
      }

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
      // For an audio source, that step goes to the frame that it starts from. On a video, three
      // tests find it:
      // - The target is the position the step starts from: the rules above return it at a
      //   bound, and the no-backward rule returns it outside the bounds. The comparison uses
      //   the real start position, currentBrowserTime, and not stepStart: the pending target
      //   when one exists, and currentTime when none exists. A pending exact seek to the edge
      //   therefore absorbs each later press toward that edge, and the element still receives
      //   that one seek.
      // - On the frame grid, the clamped target lies in the frame the step starts from. A step
      //   back from the middle of the first frame clamps to the start of that same frame, which
      //   is a different position and the same picture. The same holds for a step forward that
      //   the end position clamps inside the frame it starts from. Without a clamp, the target
      //   is the middle of another frame and never matches.
      // - A forward step that the end position clamped starts from the last frame of the extent
      //   (startsAtLastFrameOfExtent). The end position lies one interval after the start of the
      //   last frame, so on the grid the clamp lands in the nominal frame after it, which does
      //   not exist, and the second test misses it. The seek would show the same frame. End goes
      //   to the last frame (ADR 026), so a step forward after End reaches this test.
      // A pending scrub target does not count: fastSeek lands on a keyframe and not on its
      // target, so an exact seek is still required (ADR 022).
      // An absolute target during playback does not count once the element has left the start
      // frame. The start frame is then the frame last reported, and the picture has already moved
      // past it, so a typed frame seeks back to it. While the element is still inside the start
      // frame, the edge rule applies: the step only pauses, the picture stays on that frame, and
      // presentedFrame stays valid, where a seek onto the frame on screen could bring no frame
      // callback and leave presentedFrame null (ADR 022).
      const leftStartFrameDuringPlayback =
        request.kind === "absolute" &&
        state.isPlaying &&
        grid !== null &&
        grid.frameIndexAt(currentBrowserTime) !== grid.startFrame;
      const clampedAtEnd = direction > 0 && unclampedTarget > upperBound;
      const movesNothing = isAudio
        ? grid !== null && grid.targetFrame === grid.startFrame
        : Math.abs(targetTime - currentBrowserTime) <
            NOMINAL_STEP_EDGE_TOLERANCE_SECONDS ||
          (grid !== null && grid.frameIndexAt(targetTime) === grid.startFrame) ||
          (clampedAtEnd &&
            startsAtLastFrameOfExtent(
              source,
              fps,
              calibratedOrigin,
              grid === null ? null : grid.startFrame,
              currentBrowserTime,
            ));
      // A held backward step plays no cue, and it stops the cue that sounds (FrameStepOptions).
      // Audio does not play backwards, so each backward request would seek the cue and play a
      // forward snippet over the frame just left, with no fade, and a held key or a held step
      // button would sound as a stutter. A single backward step, and the first step of a hold,
      // keep their cue (ADR 019).
      const silencesCue = request.kind === "relative" && request.held && direction < 0;
      // A jump with keepPlaying while the store plays seeks and plays on (seekKeepsPlaying). A
      // jump is an exact seek, never a scrub seek.
      const keepsPlaying =
        request.kind === "absolute" &&
        seekKeepsPlaying(element, false, request.keepPlaying);
      if (pending?.scrub !== true && !leftStartFrameDuringPlayback && movesNothing) {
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
      if (!dispatchSeek(element, targetTime, false, keepsPlaying)) {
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
        scrubCue.request(targetTime, direction > 0 ? 1 : -1);
      }

      // Do not update inferred PTS optimistically after assigning currentTime.
      //
      // On the frame grid, the display target is the nominal start of the target frame, while
      // a video element seeks to its middle. The presented frame then reports its real start, which
      // lies within one tick of that nominal start, so the playhead and the pending In region
      // do not move back when the frame arrives, and a held key moves them one frame for each
      // press (ADR 022). The timecode names the target frame from its nominal start (ADR 028).
      // A target that the end position pulled back shows the nominal start of the frame that
      // contains it, or of the last frame of the extent when that is earlier, for the same
      // reason. A target that the lower bound raised shows as it is.
      //
      // Off the grid, the target shows as it is. It counts from the calibrated first frame
      // while a calibration holds, the origin of the elapsed seconds of the presented frame and
      // of seekToPts, and from the start of the timeline, the origin of the approximate clock,
      // without one.
      //
      // A step by real frames shows the start of the frame it reaches, which the frame callback
      // then reports, so the playhead does not move when the frame arrives.
      let seekTargetSeconds: number;
      if (
        real !== null &&
        calibratedOrigin !== null &&
        targetTime === unclampedTarget
      ) {
        seekTargetSeconds = Math.max(0, real.start - calibratedOrigin);
      } else if (grid !== null && targetTime === unclampedTarget) {
        seekTargetSeconds = Math.max(0, (grid.targetFrame * fps.d) / fps.n);
      } else if (grid !== null && targetTime < unclampedTarget) {
        // The end position lies one interval after the start of the last frame, so the frame
        // that holds it by the margin is the frame after the last one. With the extent in ticks,
        // the display names the last frame of the extent instead, the frame that arrives, and the
        // playhead does not move back when it arrives.
        const extentLast = extentLastFrameIndex(source, fps);
        const shownFrame =
          extentLast === null
            ? grid.frameIndexAt(targetTime)
            : Math.min(grid.frameIndexAt(targetTime), extentLast);
        seekTargetSeconds = Math.max(0, (shownFrame * fps.d) / fps.n);
      } else {
        seekTargetSeconds = Math.max(
          0,
          targetTime - (calibratedOrigin ?? browserTimelineOriginSeconds),
        );
      }
      set({
        isPlaying: keepsPlaying,
        error: null,
        presentedFrame: null,
        seekTargetSeconds,
      });
      return "stepped";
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
      lastScrubAudioTarget = null;
      scrubCue.stop();

      if (!attachedSource || !attachedElement) {
        set({ isPlaying: false });
        return;
      }

      playSessionId++;
      try {
        attachedElement.pause();
      } catch {
        // Ignore DOM exception
      }
      set({ isPlaying: false });
    };

    /**
     * Ends the priming play (primeFirstFrame) and gives the element back its rate and the sound
     * that the user chose. `pause` first pauses the element, so the sound does not come back on a
     * playing element. Without `pause`, the element plays on, as the playback of the user. Does
     * nothing when no priming runs.
     */
    const endPriming = (pause: boolean): void => {
      const current = priming;
      if (current === null) {
        return;
      }
      priming = null;
      const element = current.element;
      try {
        if (pause) {
          element.pause();
        }
        element.playbackRate = current.rate;
        element.muted = current.readMuted();
      } catch {
        // Ignore DOM exception
      }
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
        calibratedMediaTime,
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

    /**
     * True when `frame`, a frame that RVFC reported, holds the position of the element, on a
     * calibrated source (ADR 022). syncSeeked reads it in the "ready" state, for presentedFrame,
     * and, when that is null, for the last frame that a frame callback confirmed. The HTML
     * specification does not order the frame callback of a seek against the end of the seek, so
     * the only callback of a paused seek can run while the element still reports `seeking`. That
     * callback sets presentedFrame and keeps the display target, and a paused element may present
     * no later frame to clear it. A seek that lands on the frame on screen may bring no callback
     * at all, and every seek sets presentedFrame to null.
     *
     * The test reads the position, not the order of the callbacks. After the seek the browser
     * shows the frame that holds the position, so a frame that holds it is the frame on screen,
     * whether its callback came from this seek or from an earlier one. A late callback of a frame
     * from before the seek therefore counts only when the seek landed on that same frame, and
     * then no later callback may come. syncSeeked applies the same test to the last frame that a
     * callback confirmed when presentedFrame is null, and a frame that passes becomes
     * presentedFrame again. Each wrong result below then also enables the edit actions on a frame
     * that is not on screen, until the callback of the frame on screen arrives.
     *
     * The times carry the rounding of the web view (SEEKED_FRAME_TOLERANCE_SECONDS). The result
     * is false when one tick of the video time base is not longer than twice the tolerance: a
     * frame one tick before or after the position is then within the rounding, and a seek to the
     * last tick before a frame, as the seek back of a segment playback to `outPts - 1` makes
     * (ADR 026), would take the late callback of that frame. Otherwise the frame must not start
     * after the position by more than the tolerance, so a frame one tick or more after the
     * position does not count. The last frame of the file, when the frame table knows it
     * (isLastFrame), then holds the position, because no frame follows it. For every other frame:
     *
     * - On the frame grid, the ADR 028 index of the frame is the index of the position, by the
     *   rule of the frame step (stepToFrame), with the tolerance added to the position for its
     *   rounding. A real frame start lies less than one tick from its nominal start, and less
     *   than the margin before it, so the index of the position is never below the index of the
     *   frame that holds it, and an earlier frame has a lower index. The middle target of a step
     *   and the stored PTS of a boundary both have the index of their frame. Seconds alone cannot
     *   tell this: a container that rounds each PTS can start the next frame less than one
     *   interval after a frame start, so the late callback of the frame before a stored PTS would
     *   count.
     *
     *   The last frame of the extent in ticks also holds the positions of the next index, the
     *   index of the end of the extent. Three seeks land on that index or on the next one and show
     *   that frame: a step that the end position clamped, Go to Out on an Out at the end of the
     *   extent, and a click at the right end of the ruler. When the last frame is shorter than an
     *   interval, the end position has the index of the last frame itself, and the equality above
     *   holds. A position of a later index does not count: the extent can
     *   leave out frames of the source (isLastFrameOnScreen), and a seek past the extent can show
     *   one of them. Such a frame in the index after the extent is the one case left where the
     *   late callback of the last frame of the extent clears the target, or where that frame is
     *   restored as the last confirmed frame, on a frame that is not on screen. The callback of
     *   the frame that the seek shows then comes, because it is another frame, and it corrects
     *   presentedFrame.
     * - Off the grid no frame boundary is known, and a frame can be shorter than the nominal
     *   interval: at a variable rate, and on a coarse time base, where two frames can start one
     *   tick apart. Every frame starts on a tick of the video time base, and no two frames start
     *   less than one tick apart, so the frame holds the position when it starts less than one
     *   tick minus the tolerance before it. A seek to the PTS of a frame lands on its start, and
     *   the late callback of the frame before it lies one tick or more before that position. A
     *   step and End off the grid land later in their frame, so their target stays until the
     *   next frame, as before.
     *
     * Without a nominal rate the result is false, as before.
     */
    const presentedFrameHoldsPosition = (
      state: PlaybackState,
      frame: PresentedFrame | null,
      source: PlaybackSource,
      position: number,
    ): boolean => {
      const origin = calibratedMediaTime;
      const fps = getNominalFrameRate(source);
      const tolerance = SEEKED_FRAME_TOLERANCE_SECONDS;
      const tickSeconds = source.videoTimeBase.n / source.videoTimeBase.d;
      if (
        frame === null ||
        origin === null ||
        fps === null ||
        state.calibrationStatus !== "ready" ||
        typeof position !== "number" ||
        !Number.isFinite(position) ||
        !(tickSeconds > 2 * tolerance) ||
        frame.mediaTime > position + tolerance
      ) {
        return false;
      }
      if (isLastFrame(frameTable, frame.mediaTime, tolerance)) {
        return true;
      }
      if (!hasExactFrameGrid(source)) {
        return position - frame.mediaTime < tickSeconds - tolerance;
      }
      const frameIndex = stopFrameIndexOfPts(source, fps, frame.inferredSourcePts);
      if (frameIndex < 0) {
        return false;
      }
      const marginSeconds = frameBoundaryMarginSeconds(fps, source.videoTimeBase);
      const positionIndex = Math.floor(
        ((position - origin + marginSeconds + tolerance) * fps.n) / fps.d,
      );
      if (positionIndex === frameIndex) {
        return true;
      }
      // The last frame of the extent, and a position of the index after it only.
      return (
        positionIndex === frameIndex + 1 &&
        frameIndex === extentLastFrameIndex(source, fps)
      );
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

        let hasValidTimeBase = true;
        try {
          assertPositiveTimeBase(source.videoTimeBase);
        } catch {
          hasValidTimeBase = false;
        }

        const newIdentity = getSourceRevisionKey(source);
        const isPrecisionDenied = precisionDeniedSources.has(newIdentity);
        const hasValidStartPts =
          source.videoStartPts !== null && isPtsString(source.videoStartPts);
        const initialCalibrationStatus: CalibrationStatus =
          hasValidStartPts && hasValidTimeBase && !isPrecisionDenied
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
        endPriming(true);
        if (attachedElement !== null && attachedElement !== element) {
          try {
            attachedElement.pause();
          } catch {
            // Ignore DOM exception on tearing down superseded element
          }
        }

        playSessionId++;
        attachmentGeneration++;
        activeSourceRevisionKey = newIdentity;
        attachedSource = source;
        attachedElement = element;
        // The controller of a new element gives its own table after this attach.
        frameTable = null;
        repairLanding = null;
        issuedFastSeek = false;
        issuedTarget = null;
        issuedStallRepaired = false;
        issuedSeekEnded = false;
        seekHoldElement = null;
        settleElement = null;
        playedSinceSettle = false;
        issuedKeepsPlaying = false;
        calibratedMediaTime = null;
        lastPresentedMediaTime = null;
        lastInferredPts = null;
        // Record where the element stands, so the first RVFC callback can be checked against it.
        // The application reaches attach from the ref callback of a node React has just created,
        // which reports readyState 0, so the guard must have a baseline for that element too.
        const startTime =
          typeof element.currentTime === "number" &&
          Number.isFinite(element.currentTime)
            ? element.currentTime
            : null;
        attachedStartTime = startTime;
        anchorBaselineTime = startTime;
        // The position an element holds before its metadata loads does not report the start of
        // the media timeline, so the origin waits for syncReady.
        browserTimelineOriginSeconds = 0;
        seekedBeforeCalibration = false;
        // A native source starts with the picture of its known anchor. The first remux window of a
        // MediaSource source names its first frame later (syncExpectedFirstFrame).
        expectedFirstFrame = source.mediaSource === true ? null : knownAnchor(source);
        // The player of an audio source knows its position, so its first report needs no check.
        firstFrameCheckPending =
          source.audioOnly !== true && knownAnchor(source) !== null;
        movedBeforeFirstFrame = false;
        playedBeforeFirstFrame = false;
        deferredNavigation = null;
        queuedSeek = null;
        lastAcceptedSeek = null;
        pendingSeekDestination = null;
        lastScrubAudioTarget = null;
        // A new attachment has no loss of its own yet. An attach that starts unavailable has no
        // valid start, no valid time base, or a denied source, and none of those is recoverable.
        waitExpiredLoss = false;
        // A different source gets its own automatic recalibration (ADR 063). The new element of
        // a reload of the same source does not.
        if (automaticRecalibrationSpent !== newIdentity) {
          automaticRecalibrationSpent = null;
        }
        // The new element of a reload after a decode stall or of a recalibration keeps the
        // request of the reload and its display target, and the request waits for the metadata
        // of the element (syncReady). The element calibrates from the start, as for a new
        // source. Any other attach drops the reload.
        let keptTarget: number | null = null;
        if (
          reload !== null &&
          reload.phase === "requested" &&
          reload.sourceRevisionKey === newIdentity
        ) {
          reload = { ...reload, phase: "loading" };
          keptTarget = reload.request === null ? null : get().seekTargetSeconds;
        } else {
          reload = null;
        }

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
        lastScrubAudioTarget = null;
        endPriming(true);

        playSessionId++;
        try {
          attachedElement.pause();
        } catch {
          // Ignore DOM exception
        }
        attachmentGeneration++;
        attachedSource = null;
        attachedElement = null;
        frameTable = null;
        repairLanding = null;
        forgetStopConfirmation();
        issuedFastSeek = false;
        issuedTarget = null;
        issuedStallRepaired = false;
        issuedSeekEnded = false;
        seekHoldElement = null;
        settleElement = null;
        playedSinceSettle = false;
        issuedKeepsPlaying = false;
        activeSourceRevisionKey = null;
        calibratedMediaTime = null;
        lastPresentedMediaTime = null;
        lastInferredPts = null;
        attachedStartTime = null;
        anchorBaselineTime = null;
        browserTimelineOriginSeconds = 0;
        seekedBeforeCalibration = false;
        expectedFirstFrame = null;
        firstFrameCheckPending = false;
        movedBeforeFirstFrame = false;
        playedBeforeFirstFrame = false;
        deferredNavigation = null;
        queuedSeek = null;
        lastAcceptedSeek = null;
        pendingSeekDestination = null;
        waitExpiredLoss = false;
        // Two detaches keep the reload and its display target for the next attach of the same
        // source, and every other detach drops the reload:
        // - The detach of a stalled element whose reload started, or of an element that a
        //   recalibration retired (ADR 063). The preview attaches the new element next. While
        //   an element is attached, a reload in the "requested" phase exists only in these two
        //   cases.
        // - The detach of the new element of a reload before its metadata loads. React in
        //   StrictMode detaches and attaches again the ref of a node that it has just placed, and
        //   the request would be lost there.
        // An attach of another source, a loss of readiness and a reset still drop the reload.
        const keepsReload =
          reload !== null && reload.sourceRevisionKey === currentIdentity;
        reload =
          keepsReload && reload !== null ? { ...reload, phase: "requested" } : null;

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
          priming !== null ||
          state.calibrationStatus !== "calibrating" ||
          calibratedMediaTime !== null ||
          seekedBeforeCalibration ||
          knownAnchor(attachedSource) !== null ||
          typeof element.muted !== "boolean" ||
          typeof element.playbackRate !== "number"
        ) {
          return;
        }

        const record = { element, rate: element.playbackRate, readMuted };
        priming = record;
        let result: Promise<void> | void;
        try {
          // Muted before the play: a muted play needs no user activation, and the start of the
          // source is not heard.
          element.muted = true;
          element.playbackRate = FIRST_FRAME_PRIMING_RATE;
          playedSinceSettle = true;
          result = element.play();
        } catch {
          endPriming(true);
          return;
        }
        if (result && typeof result.then === "function") {
          result.catch(() => {
            // A play that fails shows no frame. The pause that ends the priming at its first
            // frame also rejects the play, and then a newer priming may run.
            if (priming === record) {
              endPriming(true);
            }
          });
        }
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

        repairLanding = null;
        queuedSeek = null;
        lastAcceptedSeek = null;
        pendingSeekDestination = null;
        lastScrubAudioTarget = null;
        // A deferred navigation needs a ready element to run on, and so does the request of a
        // reload.
        deferredNavigation = null;
        reload = null;
        endPriming(true);
        playSessionId++;
        try {
          attachedElement.pause();
        } catch {
          // Ignore DOM exception
        }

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
        repairLanding = null;
        // An element that a recalibration retired is already being replaced (ADR 063). Its
        // error changes nothing, and the pane shows no failure panel for it.
        if (get().decodeStall !== null || isRetired()) {
          return true;
        }

        // The element does not play or seek again, so nothing may wait for it: the cue, the
        // queued seek, a deferred navigation and the stop of a segment playback all go. A
        // reload of an earlier stall has already run, so the reload starts again with this one.
        scrubCue.stop();
        lastScrubAudioTarget = null;
        queuedSeek = null;
        lastAcceptedSeek = null;
        pendingSeekDestination = null;
        deferredNavigation = null;
        reload = null;
        endPriming(true);
        playSessionId++;
        try {
          element.pause();
        } catch {
          // Ignore DOM exception
        }

        // The position where the element stopped, on the axis of the approximate clock, which
        // the playhead then shows. An element that reports no position keeps the last reading
        // of that clock. An audio source stops at the step on screen. Its player can be behind the
        // start of that step, and at an Out it is in the next one (ADR 109).
        const step = attachedSource.audioOnly === true ? get().presentedFrame : null;
        const time = step?.mediaTime ?? element.currentTime;
        const atSeconds =
          typeof time === "number" && Number.isFinite(time) && time >= 0
            ? Math.max(0, time - browserTimelineOriginSeconds)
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
          reload !== null ||
          activeSourceRevisionKey === null ||
          activeSourceRevisionKey !== sourceRevisionKey
        ) {
          return;
        }
        reload = {
          sourceRevisionKey,
          request: null,
          phase: "requested",
          recalibration: false,
        };
        set({ reloadGeneration: get().reloadGeneration + 1 });
      },

      recalibrate: (sourceRevisionKey: string) => {
        const state = get();
        // The rule of canRecalibrate, read again from the source that is attached now, so a
        // flag that a write has not refreshed yet cannot start a reload (ADR 063).
        if (
          !state.canRecalibrate ||
          !isRecoverable(state.calibrationStatus) ||
          !state.isReady ||
          state.decodeStall !== null ||
          activeSourceRevisionKey === null ||
          activeSourceRevisionKey !== sourceRevisionKey ||
          attachedElement === null ||
          reload !== null
        ) {
          return;
        }
        // The position to go back to, in seconds from the start of the attached source: the
        // display target while a seek is pending, otherwise the approximate clock. The
        // calibration is unavailable, so both count on the axis of that clock. The request is an
        // exact seek, and it runs at the anchor of the new element (syncReady).
        const position = state.seekTargetSeconds ?? state.approximateBrowserTimeSeconds;
        const seconds =
          position !== null && Number.isFinite(position) ? Math.max(0, position) : null;
        startRecalibration(
          seconds === null
            ? null
            : {
                seek: {
                  kind: "approximate",
                  seconds,
                  scrub: false,
                  keepBrowserTimeline: false,
                },
                frames: 0,
              },
          seconds,
        );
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
        if (
          state.decodeStall !== null ||
          (reload !== null && reload.phase === "requested")
        ) {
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
        const target = replacementTarget(state);
        startRecalibration(target.request, target.displaySeconds);
      },

      isRetiredElement: (sourceRevisionKey: string, element: PlaybackMediaElement) =>
        attachedElement === element &&
        activeSourceRevisionKey === sourceRevisionKey &&
        isRetired(),

      refusesTransportForReload: () =>
        (attachedElement !== null && isElementGone()) || reload?.recalibration === true,

      syncAnchorWaitExpired: (
        sourceRevisionKey: string,
        element: PlaybackMediaElement,
      ) => {
        const state = get();
        const entry = deferredNavigation;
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
        // the same path: a new element would give nothing (attachedSourceCanCalibrate).
        if (primingDrifted(element) || !attachedSourceCanCalibrate()) {
          get().syncPresentationUnavailable(sourceRevisionKey, element);
          return;
        }
        if (automaticRecalibrationSpent !== sourceRevisionKey) {
          // The first wait that runs out for the source loads a new element, and the deferred
          // navigation goes with it, with its seek and its steps (ADR 063). The allowance goes
          // in the same step. The request is an exact seek: the timeline ends a scrub gesture
          // when the element goes, so no exact seek at its release would follow a keyframe.
          automaticRecalibrationSpent = sourceRevisionKey;
          const request: DeferredNavigation =
            entry.seek?.scrub === true
              ? { seek: { ...entry.seek, scrub: false }, frames: entry.frames }
              : entry;
          startRecalibration(request, state.seekTargetSeconds);
          return;
        }
        // The source has no automatic recalibration left. The element showed no frame, and
        // nothing else is known, so the cause is recoverable: the user can start a recalibration
        // (canRecalibrate). The deferred navigation runs on the approximate path.
        endPriming(true);
        calibratedMediaTime = null;
        lastPresentedMediaTime = null;
        lastInferredPts = null;
        waitExpiredLoss = true;
        set({
          calibrationStatus: "unavailable",
          presentedFrame: null,
          hasDeferredNavigation: false,
          playbackStop: null,
        });
        runDeferredNavigation();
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
        issuedKeepsPlaying = true;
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
        endPriming(false);

        // A playing element reports to its frame callback only the latest frame since the last
        // callback, so the first callback can name a later frame than the expected first frame
        // (ADR 046).
        if (firstFrameCheckPending) {
          playedBeforeFirstFrame = true;
        }

        // WebKit plays a new element of an MP4 with hidden pictures from its next keyframe, unless a
        // seek came first (ADR 107). A request for the frame where the element stands sends no seek,
        // such as a jump to the first frame of the next clip, so the play sends one.
        const pending =
          queuedSeek ??
          (lastAcceptedSeek?.scrub === true ? lastAcceptedSeek : null) ??
          (issuedTarget === null ? firstPictureSeek(attachedSource) : null);
        if (pending !== null) {
          const nextMediaTime = pending.mediaTime;
          queuedSeek = null;
          try {
            // A queued seek or issued scrub seek must be flushed as EXACT before playing, so
            // playback starts at the last target and not at a keyframe (ADR 022).
            issueSeek(attachedElement, { mediaTime: nextMediaTime, scrub: false });
            // The playback starts from this seek and moves the position (repairSeek).
            issuedKeepsPlaying = true;
          } catch {
            lastAcceptedSeek = null;
            pendingSeekDestination = null;
            lastScrubAudioTarget = null;
            set({
              isPlaying: false,
              error: "seekFailed",
              seekTargetSeconds: null,
              presentedFrame: null,
            });
            return;
          }
          lastAcceptedSeek = null;
          // The flushed seek is the destination of the pending target until its frame comes.
          pendingSeekDestination = nextMediaTime;
        }

        // A navigation deferred during calibration is dropped, and playback starts where the
        // element stands. play must call the element at once to keep the user activation, so
        // it cannot wait for the anchor, and a seek before the anchor would refuse the
        // calibration for the attachment (ADR 003). What the user loses is the position that
        // the deferred request asked for, however long it waited: no deferred request moved the
        // element, so playback starts from the position it held when the request arrived. The
        // first frames of the playback can then take the anchor.
        beginNavigation();
        const droppedDeferred = deferredNavigation !== null;
        deferredNavigation = null;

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
        lastAcceptedSeek = null;
        lastScrubAudioTarget = null;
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
          playedSinceSettle = true;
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
        endPriming(true);
        pauseElement();
      },

      resumeAfterSeek: () => {
        const state = get();
        if (
          !attachedSource ||
          !attachedElement ||
          !state.isReady ||
          state.isPlaying ||
          deferredNavigation !== null
        ) {
          return;
        }
        // The position that play starts from: the pending seek that play starts as an exact
        // seek, or else the seek that runs, or else the position of the element. WebKit and
        // Chromium report the target of a running seek as the position, but an engine that
        // moves the position only when the seek runs would still report the end of an ended
        // element there. The target of the running seek is therefore read from the store, and
        // `ended` counts only when no seek is pending or running.
        const pending =
          queuedSeek ?? (lastAcceptedSeek?.scrub === true ? lastAcceptedSeek : null);
        const running =
          pending === null && attachedElement.seeking === true
            ? lastAcceptedSeek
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
          calibratedMediaTime === null ||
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
          beginNavigation();
          queuedSeek = null;
          lastAcceptedSeek = null;
          pendingSeekDestination = null;
          lastScrubAudioTarget = null;
          deferredNavigation = null;
          // The reload itself continues, also the reload of a recalibration (ADR 063).
          if (reload !== null) {
            reload = { ...reload, request: null };
          }
          playSessionId++;
          // The priming play goes on to its first frame, which pauses it, as in deferNavigation.
          if (priming === null || priming.element !== attachedElement) {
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
            (state.calibrationStatus !== "ready" || calibratedMediaTime === null))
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
          const pending =
            queuedSeek ?? (lastAcceptedSeek?.scrub === true ? lastAcceptedSeek : null);
          const position = repairedPosition(attachedElement);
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
        if (!dispatchSeek(attachedElement, targetMediaTime, scrub, keepsPlaying)) {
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
          const entry = deferredNavigation ?? { seek: null, frames: 0 };
          const geometry = deferredStepGeometry(entry.seek);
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
          { kind: "relative", deltaFrames, held: options?.held === true },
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
          const geometry = deferredStepGeometry(seek);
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
        const target = approximateSeekTarget(seconds);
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
        const waiting = options?.overGap === true && !scrub ? queuedSeek : null;
        if (waiting !== null) {
          dispatchSeek(attachedElement, waiting.mediaTime, false, keepsPlaying, true);
          return;
        }
        if (
          !dispatchSeek(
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
        const seekTargetSeconds = Math.max(0, target - browserTimelineOriginSeconds);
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
        endPriming(true);

        // A scrub seek (fastSeek) lands on a keyframe rather than the target frame.
        // Clearing seekTargetSeconds when it settles would jump the playhead and timecode
        // from the pointer to that keyframe (possibly seconds away). Therefore, clearing
        // additionally requires lastAcceptedSeek?.scrub !== true (ADR 022). The target is
        // then cleared when the exact seek at release settles. Failure and reset paths
        // still clear it unconditionally.
        const settled =
          attachedElement.seeking !== true &&
          queuedSeek === null &&
          lastAcceptedSeek?.scrub !== true;

        // Write the unavailable state only when it is not already the state, or when
        // clearing a non-null seek target once settled (ADR 022). RVFC fires for every
        // presented frame, and an unchanged partial still allocates a state and notifies everyone.
        //
        // `evidence` is true when the callback gave evidence against the mapping of the source,
        // or the source cannot calibrate. The calibration is then not recoverable, so
        // canRecalibrate goes false, also when the state was already unavailable (ADR 063).
        const markUnavailable = (evidence: boolean) => {
          if (evidence) {
            waitExpiredLoss = false;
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

        if (
          typeof mediaTime !== "number" ||
          !Number.isFinite(mediaTime) ||
          mediaTime < 0
        ) {
          // An RVFC callback that reports no usable mediaTime is a property of the source,
          // so the denial holds for every later attachment of it (ADR 003).
          precisionDeniedSources.add(sourceRevisionKey);
          calibratedMediaTime = null;
          lastPresentedMediaTime = null;
          lastInferredPts = null;
          markUnavailable(true);
          return;
        }

        // If source does not have videoStartPts, precision is unavailable
        if (
          attachedSource.videoStartPts === null ||
          !isPtsString(attachedSource.videoStartPts) ||
          get().calibrationStatus === "unavailable"
        ) {
          // An attach with no valid start already made the calibration final. An unavailable
          // state keeps the kind of its cause.
          markUnavailable(false);
          return;
        }

        // A source with a known anchor (ADR 046, ADR 107) takes it at the first callback too, if that
        // callback comes before the metadata granted it, and then infers this frame as every
        // later one.
        const anchor = knownAnchor(attachedSource);
        if (anchor !== null && calibratedMediaTime === null) {
          takeKnownAnchor(anchor);
          if (get().calibrationStatus === "calibrating") {
            set({ calibrationStatus: "ready", hasDeferredNavigation: false });
            runDeferredNavigation();
          }
        }

        // The self-check of a known anchor: the first frame callback reports the frame that the
        // first window presents first, whose media time the page read from its first moof. In a
        // native source it reports the picture of the anchor (primeFirstFrame). A play, or a seek to
        // another frame, before that callback can make it name another time, and the check is then
        // skipped (playedBeforeFirstFrame, movedBeforeFirstFrame).
        if (anchor !== null && firstFrameCheckPending) {
          firstFrameCheckPending = false;
          if (
            !movedBeforeFirstFrame &&
            !playedBeforeFirstFrame &&
            expectedFirstFrame !== null &&
            Math.abs(mediaTime - expectedFirstFrame) >
              firstFrameToleranceSeconds(attachedSource)
          ) {
            // The calibration becomes unavailable for this attachment only. A reload after a
            // decode stall checks the first frame of its new element again. The mismatch is
            // evidence against the mapping, so no recalibration follows it (ADR 063).
            console.warn(
              `preview: the first frame shows at media time ${mediaTime}, not at the expected ${expectedFirstFrame}; the calibration is unavailable for this element`,
            );
            calibratedMediaTime = null;
            lastPresentedMediaTime = null;
            lastInferredPts = null;
            markUnavailable(true);
            return;
          }
          // Behind a play that starts during the first seek, WebKit can report the position of the
          // clock of a native source in place of a frame (ADR 107). So this callback gives no PTS. The
          // next one names its frame.
          if (playedBeforeFirstFrame && attachedSource.mediaSource !== true) {
            if (settled && get().seekTargetSeconds !== null) {
              set({ seekTargetSeconds: null });
            }
            return;
          }
        }

        const isFirstCallback = calibratedMediaTime === null;

        if (isFirstCallback) {
          // ADR 003 step 4 anchors videoStartPts on the first frame the element presents after it
          // loads at the beginning of the source. An element that already played and was attached
          // again presents another frame first, and binding videoStartPts to that frame offsets
          // every later inferred PTS. Refuse the anchor and fall back to the approximate clock.
          //
          // The element can also leave the start before the first callback arrives. The ruler
          // and the step keys act as soon as metadata loads, which is before the anchor. The
          // store defers their seeks until the anchor is taken (deferredNavigation), so they
          // leave the element where it is. A seek that still reaches the element before the
          // anchor is recorded, because the browser moves currentTime on its own when metadata
          // loads and a position alone cannot separate the two.
          const hasMovedBeforeAttach =
            attachedStartTime !== null && attachedStartTime > ANCHOR_TOLERANCE_SECONDS;
          const hasMovedAfterAttach =
            anchorBaselineTime !== null &&
            Math.abs(mediaTime - anchorBaselineTime) > ANCHOR_TOLERANCE_SECONDS;

          // A refused first callback is evidence that the first callback can come late on this
          // source, so no recalibration follows it (ADR 063).
          if (hasMovedBeforeAttach || hasMovedAfterAttach || seekedBeforeCalibration) {
            markUnavailable(true);
            return;
          }

          // First presented frame establishes calibration anchor
          calibratedMediaTime = mediaTime;
          const initialPts = attachedSource.videoStartPts;
          lastInferredPts = initialPts;
          lastPresentedMediaTime = mediaTime;

          set({
            calibrationStatus: "ready",
            presentedFrame: { mediaTime, inferredSourcePts: initialPts },
            hasDeferredNavigation: false,
            ...(settled ? { seekTargetSeconds: null } : {}),
          });
          // A navigation deferred while the anchor was open now runs on the calibrated path.
          runDeferredNavigation();
          return;
        }

        // Subsequent frame presentation
        if (get().calibrationStatus !== "ready") {
          if (settled && get().seekTargetSeconds !== null) {
            set({ seekTargetSeconds: null });
          }
          return;
        }

        const calibrationAnchor = calibratedMediaTime;
        if (calibrationAnchor === null) {
          markUnavailable(true);
          return;
        }

        const inferredPts = mediaTimeToPts(
          mediaTime,
          calibrationAnchor,
          attachedSource.videoStartPts,
          attachedSource.videoTimeBase,
        );

        if (inferredPts === null) {
          // The mapping of this source cannot be converted safely, which no later attachment
          // of the same file changes (ADR 003).
          precisionDeniedSources.add(sourceRevisionKey);
          markUnavailable(true);
          return;
        }

        // Detect duplicate inferred PTS on a distinct presented frame. Two callbacks that are not
        // further apart than the tolerance are not distinct frames for this rule: WebKit can
        // report one frame two times with two values after a seek that ends while the element
        // plays (ADR 083).
        const isDistinctPresentation =
          lastPresentedMediaTime !== null &&
          Math.abs(mediaTime - lastPresentedMediaTime) >
            SAME_PRESENTATION_TOLERANCE_SECONDS;

        if (isDistinctPresentation && inferredPts === lastInferredPts) {
          // Distinct RVFC presented frames inferred the same source PTS -> disable precision.
          // ADR 003 disables it for that source, so record it against the source revision key.
          precisionDeniedSources.add(sourceRevisionKey);
          markUnavailable(true);
          return;
        }

        lastPresentedMediaTime = mediaTime;
        lastInferredPts = inferredPts;

        // The last frame of a playback can come while the seek behind that playback waits
        // (waitsToSettle, ADR 108). The element is about to leave this frame, so no edit action may
        // read it. The two lines above keep it for a seek that lands on it: that seek may bring no
        // callback, and syncSeeked then restores the frame.
        if (
          settleElement !== null &&
          seekHoldElement === element &&
          queuedSeek !== null
        ) {
          return;
        }

        set({
          presentedFrame: { mediaTime, inferredSourcePts: inferredPts },
          ...(settled ? { seekTargetSeconds: null } : {}),
        });

        // A frame that arrives while a seek runs or waits can come from before that seek, such as
        // the seek to the In of a segment playback, so only a settled frame meets the stop. Its
        // media time and the position of the element are on the same timeline, so the stop
        // compares them as they are (ADR 074).
        if (settled) {
          applyPlaybackStop(inferredPts, mediaTime);
        }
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
          const stopped: PlaybackStop | null =
            lastInferredPts === null
              ? null
              : {
                  phase: "stopped",
                  inPts: stop.inPts,
                  outPts: stop.outPts,
                  restPts: lastInferredPts,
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
        endPriming(true);
        // The web view has no frame callbacks, the first frame of a MediaSource source did not
        // match its first window, the priming play moved too far with no frame, or the timestamps
        // of the source decrease: a new element gives nothing safe (ADR 063).
        waitExpiredLoss = false;
        // Read before the status changes: a pending target moves to the axis of the approximate
        // clock only when the calibration held until now.
        const retarget = timelineAxisTargetOnCalibrationLoss();
        calibratedMediaTime = null;
        lastPresentedMediaTime = null;
        lastInferredPts = null;
        set({
          calibrationStatus: "unavailable",
          presentedFrame: null,
          hasDeferredNavigation: false,
          playbackStop: null,
          ...(retarget !== undefined ? { seekTargetSeconds: retarget } : {}),
        });
        // A navigation deferred while the anchor was open now runs on the approximate path.
        runDeferredNavigation();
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
        // Only the first window names the first frame. A later call, after the first frame
        // callback or after a seek, has nothing to check.
        if (firstFrameCheckPending && expectedFirstFrame === null) {
          expectedFirstFrame = mediaTime;
        }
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
        precisionDeniedSources.add(sourceRevisionKey);
        firstFrameCheckPending = false;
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
        // WebKit can also move the position itself, near the next keyframe. The store tells that
        // from a newer seek by the target of the last seek that it sent. A newer seek is served by
        // its own data, and a playback moves the position on its own, so neither is repaired.
        // A seek to the target while WebKit still seeks there can hang (ADR 046), so that case
        // gets no repair, and a click that waits in the queue starts instead.
        const atTarget =
          Math.abs(element.currentTime - mediaTime) <= SEEK_REPAIR_MATCH_SECONDS;
        const lastSent =
          issuedTarget !== null &&
          Math.abs(issuedTarget - mediaTime) <= SEEK_REPAIR_MATCH_SECONDS;
        // A seek that waits in the queue behind a seek that WebKit did not end is a new seek too,
        // and the user asked for it.
        if ((atTarget || lastSent) && queuedSeek !== null) {
          startQueuedSeek(element);
          return;
        }
        if (
          !atTarget &&
          (get().isPlaying ||
            issuedKeepsPlaying ||
            !lastSent ||
            issuedFastSeek ||
            element.seeking === true)
        ) {
          return;
        }
        // The same seek again, so the display target and the playback stay. A seek 3 ms from the
        // target is a new seek for WebKit, and its data is buffered now. A scrub sample lands on a
        // keyframe, so one fastSeek repairs it. After WebKit moved the element, a seek back to
        // the target itself sometimes ended at once with no new frame (ADR 046, measurement 26),
        // so that repair goes 3 ms from the target too.
        const offset = lateRepairOffset(element, mediaTime, videoAfter);
        if (atTarget && offset === null) {
          // The nominal frame holds no seek 3 ms from its target, and the frame starts show none.
          return;
        }
        sendRepair(element, mediaTime, offset);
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
        // The seek ended, or a newer seek runs at another target, which the preview watches on
        // its own.
        if (
          element.seeking !== true ||
          Math.abs(element.currentTime - mediaTime) > SEEK_REPAIR_MATCH_SECONDS
        ) {
          return;
        }
        // WKWebView did not end a seek into buffered data, and every later seek of the store
        // waits in the queue behind it (ADR 046, measurement 30). A seek that waits there is a
        // new seek that the user asked for, so it starts.
        if (queuedSeek !== null) {
          const entry = queuedSeek;
          if (Math.abs(entry.mediaTime - mediaTime) > SEEK_REPAIR_MATCH_SECONDS) {
            startQueuedSeek(element);
            return;
          }
          // The seek that waits goes within 1 ms of the position, where WebKit does not seek
          // again (measurement 26), such as the exact seek at the release of a drag behind its
          // last scrub sample. It becomes the repair: one seek 3 ms from its own target, inside
          // the frame of that target, exact unless the request and the seek that runs are both
          // scrub samples. With no safe place 3 ms away, the request starts as it is, so it is
          // not lost.
          const offset = safeRepairOffset(element, entry.mediaTime, videoAfter);
          if (offset === null) {
            startQueuedSeek(element);
            return;
          }
          const sent = { target: issuedTarget, fastSeek: issuedFastSeek };
          queuedSeek = null;
          issuedTarget = entry.mediaTime;
          issuedFastSeek = issuedFastSeek && entry.scrub;
          if (!sendRepair(element, entry.mediaTime, offset)) {
            queuedSeek = entry;
            issuedTarget = sent.target;
            issuedFastSeek = sent.fastSeek;
            return;
          }
          issuedStallRepaired = true;
          // A scrub sample that starts asks for its burst, as startQueuedSeek does (ADR 022).
          if (entry.scrub) {
            requestScrubBurst(entry.mediaTime);
          }
          return;
        }
        // Otherwise the last seek of the store gets one repair, 3 ms from its target. A seek that
        // the repair sent lands away from that target, so it gets none. A seek that runs after the
        // seek of the store ended is not a seek of the store. With no safe place 3 ms away yet,
        // the next ask of the preview tries again, after an append made one.
        if (
          issuedStallRepaired ||
          issuedSeekEnded ||
          issuedTarget === null ||
          Math.abs(issuedTarget - mediaTime) > SEEK_REPAIR_MATCH_SECONDS
        ) {
          return;
        }
        const offset = safeRepairOffset(element, mediaTime, videoAfter);
        if (offset !== null && sendRepair(element, mediaTime, offset)) {
          issuedStallRepaired = true;
        }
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
        seekHoldElement = element;
      },

      releaseSeekHold: (sourceRevisionKey: string, element: PlaybackMediaElement) => {
        if (seekHoldElement !== element) {
          return;
        }
        seekHoldElement = null;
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
        if (element.seeking !== true && queuedSeek !== null) {
          startQueuedSeek(element);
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
        settleElement = settle;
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
        const time = repairedPosition(element);
        // Report seconds elapsed from the start of the source, not the raw position on the
        // browser media timeline, so this clock and an inferred source PTS name one axis. The
        // origin is 0 until metadata loads, which leaves the raw position unchanged.
        const next =
          typeof time === "number" && Number.isFinite(time) && time >= 0
            ? Math.max(0, time - browserTimelineOriginSeconds)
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
        if (primingDrifted(element)) {
          get().syncPresentationUnavailable(sourceRevisionKey, element);
          return;
        }
        // A segment playback on a window that presents no frames stops here (ADR 026).
        applyPlaybackStopBackstop(element, queuedSeek !== null);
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
        issuedSeekEnded = true;

        if (queuedSeek !== null) {
          // A late `seeked` does not end the hold of an element that settles (waitsToSettle). Its
          // release starts the seek.
          if (settleElement === null || seekHoldElement !== element) {
            startQueuedSeek(element);
          }
        } else if (
          lastAcceptedSeek?.scrub !== true &&
          deferredNavigation === null &&
          get().seekTargetSeconds !== null
        ) {
          // The seek settled. A scrub seek keeps the display target because fastSeek lands on a
          // keyframe (ADR 022). A deferred navigation has not reached the element, so no seeked
          // event answers it, and its target stays until it runs.
          //
          // In non-ready calibration states, seeked clears the target. In the ready state the
          // frame callback clears it, because a callback for an intermediate frame of a queued
          // seek can still arrive, and a cleared target would move the playhead back. When the
          // callback of the seek ran while the element still reported seeking, it kept the
          // target, and a paused element may present no later frame. seeked then clears the
          // target when the frame that the callback reported holds the position that the seek
          // reached (presentedFrameHoldsPosition). A frame from before the seek that lies
          // elsewhere keeps it, and the callback of the frame of the seek clears it later.
          const state = get();
          if (
            state.calibrationStatus !== "ready" ||
            presentedFrameHoldsPosition(
              state,
              state.presentedFrame,
              attachedSource,
              repairedPosition(element),
            )
          ) {
            set({ seekTargetSeconds: null });
          } else if (
            state.presentedFrame === null &&
            !state.isPlaying &&
            element.paused !== false &&
            lastPresentedMediaTime !== null &&
            lastInferredPts !== null
          ) {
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
            const lastFrame: PresentedFrame = {
              mediaTime: lastPresentedMediaTime,
              inferredSourcePts: lastInferredPts,
            };
            if (
              presentedFrameHoldsPosition(
                state,
                lastFrame,
                attachedSource,
                repairedPosition(element),
              )
            ) {
              set({ presentedFrame: lastFrame, seekTargetSeconds: null });
            }
          }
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
        if (priming?.element === element) {
          return;
        }

        issuedKeepsPlaying = true;
        // The event of a play that a pause already ended comes late. A seek can have waited for that
        // play in the meantime (waitsToSettle).
        if (element.paused === false) {
          playedSinceSettle = true;
        }

        // A play that the store did not start, such as from a media key, can also make the first
        // frame callback name a later frame (ADR 046).
        if (firstFrameCheckPending) {
          playedBeforeFirstFrame = true;
        }

        // A stalled element does not play again, so a late `play` event changes nothing
        // (decodeStall). Neither does the `play` event of an element that a recalibration
        // retired (ADR 063).
        if (!get().isReady || isElementGone()) {
          return;
        }

        // The element started to play without the store, for example from a media key. A
        // navigation deferred during calibration is dropped, as play drops it: the element now
        // moves on its own, so the deferred target no longer shows where it goes.
        beginNavigation();
        const droppedDeferred = deferredNavigation !== null;
        deferredNavigation = null;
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
        endPriming(false);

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
        get().calibrationStatus === "ready" ? calibratedMediaTime : null,

      reset: () => {
        repairLanding = null;
        forgetStopConfirmation();
        issuedFastSeek = false;
        issuedTarget = null;
        issuedStallRepaired = false;
        issuedSeekEnded = false;
        seekHoldElement = null;
        settleElement = null;
        playedSinceSettle = false;
        issuedKeepsPlaying = false;
        scrubCue.stop();
        lastScrubAudioTarget = null;
        endPriming(true);
        playSessionId++;
        if (attachedElement) {
          try {
            attachedElement.pause();
          } catch {
            // Ignore DOM exception
          }
        }
        attachmentGeneration++;
        attachedSource = null;
        attachedElement = null;
        frameTable = null;
        activeSourceRevisionKey = null;
        calibratedMediaTime = null;
        lastPresentedMediaTime = null;
        lastInferredPts = null;
        attachedStartTime = null;
        anchorBaselineTime = null;
        browserTimelineOriginSeconds = 0;
        seekedBeforeCalibration = false;
        expectedFirstFrame = null;
        firstFrameCheckPending = false;
        movedBeforeFirstFrame = false;
        playedBeforeFirstFrame = false;
        deferredNavigation = null;
        queuedSeek = null;
        lastAcceptedSeek = null;
        pendingSeekDestination = null;
        reload = null;
        waitExpiredLoss = false;
        // A reset permits a new automatic recalibration of every source (ADR 063).
        automaticRecalibrationSpent = null;
        // precisionDeniedSources is kept: ADR 003 denies precise editing for the source, and a
        // source keeps the same revision key until the file on disk changes. reloadGeneration is
        // kept too: it only goes up, so a key of the preview elements is never used twice.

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
