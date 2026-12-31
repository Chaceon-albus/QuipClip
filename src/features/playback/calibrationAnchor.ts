/**
 * The calibration anchor of the attached element (ADR 003): the media time of `videoStartPts`, the
 * guard that refuses a first frame callback of another frame, the start of the browser media
 * timeline, and the last frame that a callback confirmed on the anchor.
 *
 * This module owns these facts of one attachment. It reads the position of an element and moves
 * none, and it publishes nothing. The store and `framePresentation.ts` write the calibration status.
 * `knownAnchor.ts` gives the anchor that a source has before its first frame.
 */

import type { Pts } from "@/types/project";
import {
  ANCHOR_TOLERANCE_SECONDS,
  SAME_PRESENTATION_TOLERANCE_SECONDS,
} from "./seekGeometry";
import type { PlaybackMediaElement, PresentedFrame } from "./types";

/**
 * The anchor of one store.
 *
 * A write of the store can run a listener that replaces the element. So a caller reads `mediaTime`,
 * `timelineOriginSeconds` and `lastFrame` again behind each write.
 */
export interface CalibrationAnchor {
  /** The media time of videoStartPts, or null without an anchor. */
  readonly mediaTime: () => number | null;
  /** The start of the browser media timeline, in seconds. It is 0 until the metadata loads. */
  readonly timelineOriginSeconds: () => number;
  /** The last frame that a frame callback confirmed on this anchor, or null. */
  readonly lastFrame: () => PresentedFrame | null;
  /** True while the first frame callback can take the anchor: no anchor, and no seek before it. */
  readonly awaitsFirstFrame: () => boolean;
  /** True when `position` lies further behind the baseline than the guard permits. */
  readonly isPastBaseline: (position: number) => boolean;

  /** Starts with a new element, with no anchor, from the position that the element holds. */
  readonly attachElement: (element: PlaybackMediaElement) => void;
  /** Forgets the element, for a detach and a reset. */
  readonly forget: () => void;
  /**
   * Takes the baseline of the guard and the origin of the browser media timeline from an element
   * whose metadata has loaded. Loaded metadata is the first moment the browser reports the true
   * start of that timeline, so the position of the element is taken while the anchor is still open
   * and nothing has moved the element. An element that stood past the tolerance of the guard at its
   * attach already played, so its position is not the start of its timeline: it keeps the baseline
   * of the attach, and the guard refuses its first frame.
   */
  readonly takeTimelineStart: (element: PlaybackMediaElement) => void;
  /**
   * Takes the known anchor of a source (knownAnchor): the calibration of ADR 003 with the anchor
   * at `anchor`, which is also the origin of the browser media timeline.
   */
  readonly takeKnown: (anchor: number) => void;
  /**
   * Anchors `startPts` on the first frame that the element presents after it loads at the beginning
   * of the source (ADR 003 step 4). Returns that frame, or null when the guard refuses it.
   *
   * An element that already played and was attached again presents another frame first, and binding
   * videoStartPts to that frame offsets every later inferred PTS. The element can also leave the
   * start before the first callback arrives. The ruler and the step keys act as soon as metadata
   * loads, which is before the anchor. The store defers their seeks until the anchor is taken
   * (deferNavigation), so they leave the element where it is. A seek that still reaches the element
   * before the anchor is recorded (noteSeek), because the browser moves currentTime on its own when
   * metadata loads and a position alone cannot separate the two.
   */
  readonly takeFirstFrame: (mediaTime: number, startPts: Pts) => PresentedFrame | null;
  /**
   * Records a later frame as the last one. Returns false, and records nothing, when it is a distinct
   * presented frame with the PTS of the last one (ADR 003).
   *
   * Two callbacks that are not further apart than the tolerance are not distinct frames for this
   * rule: WebKit can report one frame two times with two values after a seek that ends while the
   * element plays (ADR 083).
   */
  readonly recordFrame: (frame: PresentedFrame) => boolean;
  /**
   * Drops the anchor and the last frame, because the calibration no longer holds. The element stays
   * attached, so the origin of its timeline and the baseline stay.
   */
  readonly drop: () => void;
  /** Refuses the first-frame anchor behind a seek that the element got before it. */
  readonly noteSeek: () => void;
}

/** Creates the anchor of one store, with no element attached. */
export function createCalibrationAnchor(): CalibrationAnchor {
  let calibratedMediaTime: number | null = null;
  // The PTS of this frame was inferred from its mediaTime when its callback ran (ADR 003).
  let lastFrame: PresentedFrame | null = null;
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
  // (deferNavigation), so no action of the store can make this true in that state, and a
  // test calls every action before the anchor to hold that invariant. The flag stays as defence
  // in depth: issueSeek, where the store moves the element for a request, sets it whenever no
  // anchor exists (noteSeekBeforeAnchor), so a seek path that does not defer still cannot bind
  // videoStartPts to a wrong frame. repairSeek moves the element only 3 ms from a target that
  // issueSeek sent. A seek that the store does not send, such as the browser moving currentTime
  // on its own when metadata loads, is not recorded here; the position tests of the anchor guard
  // cover it.
  let seekedBeforeCalibration = false;

  /** Starts with no anchor at the position of a new element, or at null with no element. */
  const startAt = (startTime: number | null): void => {
    calibratedMediaTime = null;
    lastFrame = null;
    attachedStartTime = startTime;
    anchorBaselineTime = startTime;
    // The position an element holds before its metadata loads does not report the start of
    // the media timeline, so the origin waits for takeTimelineStart.
    browserTimelineOriginSeconds = 0;
    seekedBeforeCalibration = false;
  };

  /** True when the element already played before its attach. */
  const movedBeforeAttach = (): boolean =>
    attachedStartTime !== null && attachedStartTime > ANCHOR_TOLERANCE_SECONDS;

  return {
    mediaTime: () => calibratedMediaTime,
    timelineOriginSeconds: () => browserTimelineOriginSeconds,
    lastFrame: () => lastFrame,
    awaitsFirstFrame: () => calibratedMediaTime === null && !seekedBeforeCalibration,
    isPastBaseline: (position) =>
      anchorBaselineTime !== null &&
      position - anchorBaselineTime > ANCHOR_TOLERANCE_SECONDS,

    attachElement: (element) => {
      // Record where the element stands, so the first RVFC callback can be checked against it.
      // The application reaches attach from the ref callback of a node React has just created,
      // which reports readyState 0, so the guard must have a baseline for that element too.
      startAt(
        typeof element.currentTime === "number" && Number.isFinite(element.currentTime)
          ? element.currentTime
          : null,
      );
    },
    forget: () => {
      startAt(null);
    },
    takeTimelineStart: (element) => {
      if (
        calibratedMediaTime === null &&
        !seekedBeforeCalibration &&
        !movedBeforeAttach() &&
        typeof element.currentTime === "number" &&
        Number.isFinite(element.currentTime)
      ) {
        anchorBaselineTime = element.currentTime;
        browserTimelineOriginSeconds = Math.max(0, element.currentTime);
      }
    },
    takeKnown: (anchor) => {
      calibratedMediaTime = anchor;
      anchorBaselineTime = anchor;
      browserTimelineOriginSeconds = Math.max(0, anchor);
      lastFrame = null;
    },
    takeFirstFrame: (mediaTime, startPts) => {
      const movedAfterAttach =
        anchorBaselineTime !== null &&
        Math.abs(mediaTime - anchorBaselineTime) > ANCHOR_TOLERANCE_SECONDS;
      if (movedBeforeAttach() || movedAfterAttach || seekedBeforeCalibration) {
        return null;
      }
      calibratedMediaTime = mediaTime;
      lastFrame = { mediaTime, inferredSourcePts: startPts };
      return lastFrame;
    },
    recordFrame: (frame) => {
      if (
        lastFrame !== null &&
        Math.abs(frame.mediaTime - lastFrame.mediaTime) >
          SAME_PRESENTATION_TOLERANCE_SECONDS &&
        frame.inferredSourcePts === lastFrame.inferredSourcePts
      ) {
        return false;
      }
      lastFrame = frame;
      return true;
    },
    drop: () => {
      calibratedMediaTime = null;
      lastFrame = null;
    },
    noteSeek: () => {
      if (calibratedMediaTime === null) {
        // The element left the baseline of the anchor guard before any anchor, so a later first
        // callback cannot identify videoStartPts. Defence in depth: while the calibration is
        // open, no action reaches this line (see seekedBeforeCalibration).
        seekedBeforeCalibration = true;
      }
    },
  };
}
