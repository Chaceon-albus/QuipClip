/**
 * The navigation request that the playback store keeps in place of a seek, and the reload that
 * takes a request to a new element (ADR 003, ADR 022, ADR 039, ADR 063).
 *
 * This module owns the request that waits, the phase of the reload, and the counts that tell
 * whether a navigation or an attachment is still the latest one. It touches no element and
 * publishes nothing. The store pauses the element, writes the public fields and raises
 * `reloadGeneration`. `deferredNavigationTarget.ts` finds where a request goes, and
 * `deferredNavigationRun.ts` runs it.
 */

import type { DeferredNavigation } from "./deferredNavigationTarget";

/**
 * The reload of the preview after a decode stall (decodeStall, reloadGeneration), or of a
 * recalibration (ADR 063). A media element does not play or seek again after a decode error, so
 * the preview replaces it with a new element for the same source. A recalibration replaces an
 * element that can play, so that a new element calibrates from its own first frame.
 *
 * An attach of another source, a detach of an element with no reload, a reset, a loss of
 * readiness and a failed seek drop the reload or its request.
 */
export interface PreviewReload {
  readonly sourceRevisionKey: string;
  /**
   * The latest navigation request, in the form of a deferred navigation, or null when the new
   * element loads at the start. A failed seek drops it, and the reload continues: the new element
   * then loads at the start.
   */
  readonly request: DeferredNavigation | null;
  /**
   * The phase follows the reload:
   * - "requested": the generation rose for this reload. The old element is still attached, or
   *   the detach of that element kept the reload for the new element. While the old element is
   *   attached in this phase, it is either stalled or it waits for its replacement by a
   *   recalibration (isRetired).
   * - "loading": the new element of the same source is attached, and the request waits for its
   *   metadata. syncReady then moves the request into the deferred navigation (handOffReload), so
   *   it runs at the calibration anchor (ADR 003, ADR 022), or at once when the calibration is
   *   unavailable.
   */
  readonly phase: "requested" | "loading";
  /**
   * True for the reload of a recalibration, and the public field isRecalibrating reports it until
   * the new element is ready. The replacement of an element for a new audio stream
   * (replacePreviewElement, ADR 070) takes that path too.
   */
  readonly recalibration: boolean;
}

/**
 * The navigations and the attachments up to one moment. A caller takes it before a step that can
 * run a listener, and asks after that step what changed.
 */
export interface NavigationMark {
  readonly revision: number;
  readonly attachment: number;
}

/** The navigation requests of one store. */
export interface NavigationRequests {
  /** The request that waits for the calibration anchor, or null. */
  readonly waiting: () => DeferredNavigation | null;
  /** The reload that is in progress, or null. */
  readonly reload: () => PreviewReload | null;

  /**
   * Marks a navigation of the user. It runs only when the store accepts a request or drops one on
   * purpose, before it publishes anything: in deferNavigation, requestReload, startRecalibration
   * and dropWaitingNavigation, in a failed seek, and where play and a play of the element drop the
   * deferred navigation. A command that the store refuses, such as a frame index that is not a
   * frame, therefore leaves a waiting request alone.
   */
  readonly beginNavigation: () => void;
  /** Counts a change of the attachment: every attach of an element, every detach and a reset. */
  readonly noteAttachmentChange: () => void;
  /** The navigations and the attachments up to now. */
  readonly mark: () => NavigationMark;
  /** How many navigations of the user came after `mark`. */
  readonly navigationsSince: (mark: NavigationMark) => number;
  /** True when no attach, detach or reset came after `mark`. */
  readonly isSameAttachment: (mark: NavigationMark) => boolean;

  /**
   * Keeps `entry` for the calibration anchor, in place of the request that waits. Returns true when
   * it waits. A step back to the position the element holds leaves nothing to do, so nothing waits
   * then.
   */
  readonly defer: (entry: DeferredNavigation) => boolean;
  /** Drops the request that waits for the anchor. Returns true when one waited. */
  readonly dropWaiting: () => boolean;
  /** Takes the request that waits out, to run it. */
  readonly takeWaiting: () => DeferredNavigation | null;

  /**
   * Keeps `entry` as the request of a reload, for a seek on an element that does not seek again.
   * Returns true when it starts the reload, and false when it replaces the request of the reload
   * in progress, which stays the reload of a recalibration when it was one.
   */
  readonly requestReload: (
    sourceRevisionKey: string,
    entry: DeferredNavigation,
  ) => boolean;
  /** Starts the reload of a stalled element with no request (reloadStalledPreview). */
  readonly startStallReload: (sourceRevisionKey: string) => void;
  /** Starts the reload of a recalibration, in place of a reload in progress (ADR 063). */
  readonly startRecalibration: (
    sourceRevisionKey: string,
    request: DeferredNavigation | null,
  ) => void;
  /**
   * Takes the attach of an element: the request that waits goes. The new element of a reload after
   * a decode stall or of a recalibration keeps the request of the reload, which waits for the
   * metadata of the element (syncReady). Any other attach drops the reload. Returns true when the
   * reload has a request, whose display target then stays.
   */
  readonly attachElement: (sourceRevisionKey: string) => boolean;
  /**
   * Takes the detach of an element of the source: the request that waits goes. Returns true when
   * the reload stays, with its display target, for the next attach of the same source. Two detaches
   * keep it, and every other detach drops it:
   * - The detach of a stalled element whose reload started, or of an element that a
   *   recalibration retired (ADR 063). The preview attaches the new element next. While an
   *   element is attached, a reload in the "requested" phase exists only in these two cases.
   * - The detach of the new element of a reload before its metadata loads. React in StrictMode
   *   detaches and attaches again the ref of a node that it has just placed, and the request
   *   would be lost there.
   *
   * An attach of another source, a loss of readiness and a reset still drop the reload.
   */
  readonly detachElement: (sourceRevisionKey: string) => boolean;
  /**
   * Ends the reload whose new element is ready: its request becomes the request that waits.
   * Returns that request, or null when the reload has none or no new element loads.
   */
  readonly handOffReload: () => DeferredNavigation | null;
  /**
   * Drops the request that waits and the request of a reload, for a failed seek. The reload itself
   * continues, also the reload of a recalibration (ADR 063).
   */
  readonly dropRequests: () => void;
  /**
   * Drops the request that waits and the reload, for a loss of readiness, a decode stall and a
   * reset. The counts stay.
   */
  readonly clear: () => void;

  /** Runs `steps` as the steps of a deferred navigation (runsDeferredSteps). */
  readonly runDeferredSteps: (steps: () => void) => void;
  /**
   * True while the steps of a deferred navigation run. They count nominal frames, as a deferred
   * frame index does, so they keep the grid.
   */
  readonly runsDeferredSteps: () => boolean;
}

/** Creates the requests of one store, with no request and no reload in it. */
export function createNavigationRequests(): NavigationRequests {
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
  let reload: PreviewReload | null = null;
  let deferredStepsRunning = false;

  return {
    waiting: () => deferredNavigation,
    reload: () => reload,

    beginNavigation: () => {
      navigationRevision++;
    },
    noteAttachmentChange: () => {
      attachmentGeneration++;
    },
    mark: () => ({ revision: navigationRevision, attachment: attachmentGeneration }),
    navigationsSince: (mark) => navigationRevision - mark.revision,
    isSameAttachment: (mark) => attachmentGeneration === mark.attachment,

    defer: (entry) => {
      deferredNavigation = entry.seek === null && entry.frames === 0 ? null : entry;
      return deferredNavigation !== null;
    },
    dropWaiting: () => {
      const waited = deferredNavigation !== null;
      deferredNavigation = null;
      return waited;
    },
    takeWaiting: () => {
      const entry = deferredNavigation;
      deferredNavigation = null;
      return entry;
    },

    requestReload: (sourceRevisionKey, entry) => {
      const starts = reload === null;
      reload = {
        sourceRevisionKey,
        request: entry,
        phase: "requested",
        recalibration: reload?.recalibration === true,
      };
      return starts;
    },
    startStallReload: (sourceRevisionKey) => {
      reload = {
        sourceRevisionKey,
        request: null,
        phase: "requested",
        recalibration: false,
      };
    },
    startRecalibration: (sourceRevisionKey, request) => {
      reload = { sourceRevisionKey, request, phase: "requested", recalibration: true };
    },
    attachElement: (sourceRevisionKey) => {
      deferredNavigation = null;
      if (
        reload === null ||
        reload.phase !== "requested" ||
        reload.sourceRevisionKey !== sourceRevisionKey
      ) {
        reload = null;
        return false;
      }
      reload = { ...reload, phase: "loading" };
      return reload.request !== null;
    },
    detachElement: (sourceRevisionKey) => {
      deferredNavigation = null;
      if (reload === null || reload.sourceRevisionKey !== sourceRevisionKey) {
        reload = null;
        return false;
      }
      reload = { ...reload, phase: "requested" };
      return true;
    },
    handOffReload: () => {
      if (reload === null || reload.phase !== "loading") {
        return null;
      }
      const request = reload.request;
      reload = null;
      deferredNavigation = request;
      return request;
    },
    dropRequests: () => {
      deferredNavigation = null;
      if (reload !== null) {
        reload = { ...reload, request: null };
      }
    },
    clear: () => {
      deferredNavigation = null;
      reload = null;
    },

    runDeferredSteps: (steps) => {
      deferredStepsRunning = true;
      try {
        steps();
      } finally {
        deferredStepsRunning = false;
      }
    },
    runsDeferredSteps: () => deferredStepsRunning,
  };
}
