/**
 * The position that the new element of a reload goes back to (ADR 063, ADR 070), as the request
 * of the reload and its display target.
 *
 * Every function here is pure. The PTS and the seconds are positions of the source, so no time of
 * the old element enters the calibration of the new one.
 */

import { mediaTimeToPts, ptsElapsedSeconds } from "@/lib/time";
import type {
  DeferredNavigation,
  NavigationAttachment,
} from "./deferredNavigationTarget";
import type { PlaybackState } from "./types";

/** The request of a reload and where the playhead shows it. */
export interface ReloadTarget {
  /** The navigation for the new element, or null to load it at the start. */
  readonly request: DeferredNavigation | null;
  /** The display target of the request, in seconds from the start of the source. */
  readonly displaySeconds: number | null;
}

/**
 * The request with its scrub seek as an exact seek. The timeline ends a scrub gesture when the
 * element goes, so no exact seek at its release would follow a keyframe.
 */
export function exactNavigation(entry: DeferredNavigation): DeferredNavigation {
  return entry.seek?.scrub === true
    ? { seek: { ...entry.seek, scrub: false }, frames: entry.frames }
    : entry;
}

/**
 * The position on the axis of the approximate clock, in seconds from the start of the attached
 * source: the display target while a seek is pending, otherwise the clock. The request is an
 * exact seek. Without a position, the new element loads at the start.
 */
export function approximateReloadTarget(
  state: Pick<PlaybackState, "seekTargetSeconds" | "approximateBrowserTimeSeconds">,
): ReloadTarget {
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
}

/**
 * The position that the replacement of a ready element goes back to (replacePreviewElement,
 * ADR 070), as the request of the reload and its display target in seconds from the start of
 * the source. The latest request of the user wins, as at each reload (ADR 022, ADR 063):
 *
 * 1. A navigation that waits for the calibration anchor, with its seek and its steps. A scrub
 *    seek becomes an exact seek, as in syncAnchorWaitExpired (exactNavigation).
 * 2. A seek that is pending, on a ready calibration: the PTS of its destination, with its
 *    display target. Without a calibration, or with no destination recorded: its display
 *    target in seconds, as recalibrate takes it.
 * 3. On a ready calibration, the confirmed frame. Its PTS goes back to that frame exactly, and
 *    the display target is the start of that frame, where the playhead stands.
 * 4. The position of the approximate clock, as recalibrate takes it, or null.
 *
 * @param waiting The navigation that waits for the calibration anchor, or null.
 * @param destinationTime The media time that the pending display target stands for, or null
 *   (`SeekQueue.seekDestination`).
 */
export function replacementTarget(
  state: PlaybackState,
  waiting: DeferredNavigation | null,
  destinationTime: number | null,
  { source, calibratedMediaTime }: NavigationAttachment,
): ReloadTarget {
  if (waiting !== null) {
    return {
      request: exactNavigation(waiting),
      displaySeconds: state.seekTargetSeconds,
    };
  }
  const frame = state.presentedFrame;
  const startPts = source?.videoStartPts ?? null;
  // A pending seek on a ready calibration: its destination, the media time that the element
  // was sent to, or that waits in the queue behind a running seek. For a frame seek that is
  // the middle of the frame, while the display target is the nominal start of the frame, and
  // that start can convert to a PTS one tick before the real start of the frame. The
  // calibration of the old element maps the destination to a PTS, as it maps a presented
  // frame, and the new element presents the frame that the seek named. The playhead keeps
  // the display target.
  if (
    state.seekTargetSeconds !== null &&
    state.calibrationStatus === "ready" &&
    calibratedMediaTime !== null &&
    destinationTime !== null &&
    Number.isFinite(destinationTime) &&
    source !== null &&
    startPts !== null
  ) {
    const pts = mediaTimeToPts(
      destinationTime,
      calibratedMediaTime,
      startPts,
      source.videoTimeBase,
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
    source !== null &&
    startPts !== null
  ) {
    const elapsed = ptsElapsedSeconds(
      frame.inferredSourcePts,
      startPts,
      source.videoTimeBase,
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
  return approximateReloadTarget(state);
}
