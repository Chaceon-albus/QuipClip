/**
 * Whether a source can calibrate, and whether a new element can calibrate it after a loss (ADR 003,
 * ADR 063).
 *
 * This module owns the denials of precise editing, the cause of the last loss, and the one automatic
 * recalibration of a source. It starts no reload and publishes nothing: the store does both, and it
 * derives `canRecalibrate` from the rules here.
 */

import { getSourceRevisionKey, isPositiveRational } from "@/features/media";
import { isPtsString } from "@/lib/time";
import type { CalibrationStatus, PlaybackSource } from "./types";

/** The recovery rules of one store. */
export interface CalibrationRecovery {
  /**
   * True when the source can calibrate at all: it has a valid videoStartPts and a valid time base,
   * and the store holds no denial of it (ADR 003, ADR 063). The attach, isRecoverable and
   * syncAnchorWaitExpired read this one rule, so a reload never starts for a source that a new
   * element cannot calibrate.
   */
  readonly canCalibrate: (source: PlaybackSource | null) => boolean;
  /**
   * True when the calibration `status` of the attached `source` is recoverable (ADR 063): it is
   * unavailable because the element never took an anchor, and the source can calibrate.
   */
  readonly isRecoverable: (
    source: PlaybackSource | null,
    status: CalibrationStatus,
  ) => boolean;
  /**
   * Turns precise editing off for the source of `sourceRevisionKey`, for every later attachment of
   * it (ADR 003). The caller gives the key of the event that brought the evidence, because a listener
   * can replace the attached source while that event runs.
   */
  readonly deny: (sourceRevisionKey: string) => void;
  /**
   * Records the cause of a loss of the calibration. `recoverable` is true only when the wait for the
   * first frame ran out and the source had no automatic recalibration left (syncAnchorWaitExpired).
   */
  readonly noteLoss: (recoverable: boolean) => void;
  /** Records a calibration that is ready, which permits one more automatic recalibration. */
  readonly noteReady: () => void;
  /** Uses the automatic recalibration of the source. Returns false when none is left. */
  readonly takeAutomatic: (source: PlaybackSource) => boolean;
  /** Starts with an attachment of `source`, which has no loss of its own yet. */
  readonly attachSource: (source: PlaybackSource) => void;
  /** Forgets the loss of the attachment. The source keeps its denial and its used allowance. */
  readonly detachSource: () => void;
  /**
   * Forgets the loss, and permits a new automatic recalibration of every source (ADR 063). The
   * denials stay: ADR 003 denies precise editing for the source, and a source keeps the same
   * revision key until the file on disk changes.
   */
  readonly reset: () => void;
}

/** Creates the recovery rules of one store, with no denial and no loss. */
export function createCalibrationRecovery(): CalibrationRecovery {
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

  const canCalibrate = (source: PlaybackSource | null): boolean =>
    source !== null &&
    source.videoStartPts !== null &&
    isPtsString(source.videoStartPts) &&
    isPositiveRational(source.videoTimeBase) &&
    !precisionDeniedSources.has(getSourceRevisionKey(source));

  return {
    canCalibrate,
    isRecoverable: (source, status) =>
      status === "unavailable" && waitExpiredLoss && canCalibrate(source),
    deny: (sourceRevisionKey) => {
      precisionDeniedSources.add(sourceRevisionKey);
    },
    noteLoss: (recoverable) => {
      waitExpiredLoss = recoverable;
    },
    noteReady: () => {
      automaticRecalibrationSpent = null;
    },
    takeAutomatic: (source) => {
      const key = getSourceRevisionKey(source);
      if (automaticRecalibrationSpent === key) {
        return false;
      }
      automaticRecalibrationSpent = key;
      return true;
    },
    attachSource: (source) => {
      // An attach that starts unavailable has no valid start, no valid time base, or a denied
      // source, and none of those is recoverable.
      waitExpiredLoss = false;
      // A different source gets its own automatic recalibration (ADR 063). The new element of
      // a reload of the same source does not.
      if (automaticRecalibrationSpent !== getSourceRevisionKey(source)) {
        automaticRecalibrationSpent = null;
      }
    },
    detachSource: () => {
      waitExpiredLoss = false;
    },
    reset: () => {
      waitExpiredLoss = false;
      automaticRecalibrationSpent = null;
    },
  };
}
