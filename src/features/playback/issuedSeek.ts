/**
 * The last seek that the store sent to the attached element, and the repair of that seek in
 * WKWebView (ADR 022, ADR 046).
 *
 * This module owns what the store knows of that seek: its target, the way it went to the element,
 * whether it ended, and where a repair left the element. `seekQueue.ts` owns the requests, and it
 * decides which one the element gets. `seekRepairOffset.ts` gives the place of a repair.
 */

import { SEEK_REPAIR_MATCH_SECONDS } from "./seekGeometry";
import {
  lateRepairOffset,
  safeRepairOffset,
  type SeekRepairGeometry,
} from "./seekRepairOffset";
import type { PlaybackMediaElement } from "./types";

/** A seek to a place on the browser media timeline. A scrub seek can go to a near keyframe. */
export interface SeekEntry {
  readonly mediaTime: number;
  readonly scrub: boolean;
}

/** The parts of the store that a seek of the element reads and tells. */
export interface IssuedSeekStore {
  readonly isPlaying: () => boolean;
  /** The facts of the attachment at the moment of the call. */
  readonly repairGeometry: () => SeekRepairGeometry;
  /** Opens the doubt of the stop of a segment playback again (ADR 074). */
  readonly forgetStopConfirmation: () => void;
  /**
   * Tells the self-check of the first frame where a seek or a repair goes (ADR 046). A repair tells
   * it before it moves the element, and a seek only when the element got it.
   */
  readonly noteMoveBeforeFirstFrame: (entry: SeekEntry) => void;
  /** Tells the anchor guard that the element got a seek (ADR 003). A repair does not tell it. */
  readonly noteSeekBeforeAnchor: () => void;
}

/** The last seek of one store. */
export interface IssuedSeek {
  /** Sends a seek to the element (ADR 022). An exception of the element goes to the caller. */
  readonly issueSeek: (element: PlaybackMediaElement, entry: SeekEntry) => void;
  /**
   * True when the store tried to seek the attached element, even if the element threw an exception.
   * It does not show that the seek succeeded.
   */
  readonly hasIssuedSeek: () => boolean;
  /** True when the last seek went to `mediaTime`, to within SEEK_REPAIR_MATCH_SECONDS. */
  readonly isIssuedTarget: (mediaTime: number) => boolean;
  /** Records that a playback moves the element on from the last seek, so no late repair follows. */
  readonly keepPlaying: () => void;
  /** Records that the element ended the last seek. */
  readonly markSeekEnded: () => void;
  /** The position of `element` for the rules of the seeks. */
  readonly repairedPosition: (element: PlaybackMediaElement) => number;
  /**
   * Repairs a seek to `mediaTime` whose data came late, with no request in the queue (repairSeek).
   * `atTarget` is true when the element still aims at `mediaTime`.
   */
  readonly repairLateSeek: (
    element: PlaybackMediaElement,
    mediaTime: number,
    atTarget: boolean,
    videoAfter: boolean,
  ) => void;
  /** Repairs the last seek once when WebKit did not end it at `mediaTime` (repairStalledSeek). */
  readonly repairStalledSeek: (
    element: PlaybackMediaElement,
    mediaTime: number,
    videoAfter: boolean,
  ) => void;
  /** The offset of a repair to `mediaTime` that is safe now, or null (safeRepairOffset). */
  readonly safeOffset: (
    element: PlaybackMediaElement,
    mediaTime: number,
    videoAfter: boolean,
  ) => number | null;
  /**
   * Sends `entry` as the repair of the last seek, `offset` from its own target. It then is the last
   * seek. Returns false when the element refused it, and the last seek stays.
   */
  readonly issueAsRepair: (
    element: PlaybackMediaElement,
    entry: SeekEntry,
    offset: number,
  ) => boolean;
  /** Forgets where a repair left the element. */
  readonly forgetRepairLanding: () => void;
  /** Forgets the last seek and its repair, for an attach, a detach and a reset. */
  readonly forget: () => void;
}

/** Creates the record of the last seek of one store, with no seek in it. */
export function createIssuedSeek({
  isPlaying,
  repairGeometry,
  forgetStopConfirmation,
  noteMoveBeforeFirstFrame,
  noteSeekBeforeAnchor,
}: IssuedSeekStore): IssuedSeek {
  /**
   * Where a repair (`repairSeek`) left the element, 3 ms from the target of its seek. The rules of
   * `syncSeeked` read the position of the element as that target. A newer seek clears it.
   */
  let repairLanding: {
    readonly element: PlaybackMediaElement;
    readonly target: number;
    readonly landed: number;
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
  /** True when the last seek that issueSeek sent kept the playback running, or a play came later. */
  let issuedKeepsPlaying = false;

  /**
   * Issues a seek to the media element (ADR 022).
   *
   * A scrub seek uses `fastSeek` when available to jump to a nearby keyframe, allowing
   * long-GOP sources to present frames more quickly during a drag. An exact seek (click
   * or final release of a drag) ALWAYS assigns `currentTime` so playback lands on the exact
   * target frame.
   */
  const issueSeek = (element: PlaybackMediaElement, entry: SeekEntry): void => {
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
    noteMoveBeforeFirstFrame(entry);
    noteSeekBeforeAnchor();
  };

  const isIssuedTarget = (mediaTime: number): boolean =>
    issuedTarget !== null &&
    Math.abs(issuedTarget - mediaTime) <= SEEK_REPAIR_MATCH_SECONDS;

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
    noteMoveBeforeFirstFrame({ mediaTime: landed, scrub: false });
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

  const repairLateSeek = (
    element: PlaybackMediaElement,
    mediaTime: number,
    atTarget: boolean,
    videoAfter: boolean,
  ): void => {
    // WebKit can also move the position itself, near the next keyframe. The store tells that
    // from a newer seek by the target of the last seek that it sent. A newer seek is served by
    // its own data, and a playback moves the position on its own, so neither is repaired.
    // A seek to the target while WebKit still seeks there can hang (ADR 046), so that case
    // gets no repair.
    if (
      !atTarget &&
      (isPlaying() ||
        issuedKeepsPlaying ||
        !isIssuedTarget(mediaTime) ||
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
    const offset = lateRepairOffset(repairGeometry(), element, mediaTime, videoAfter);
    if (atTarget && offset === null) {
      // The nominal frame holds no seek 3 ms from its target, and the frame starts show none.
      return;
    }
    sendRepair(element, mediaTime, offset);
  };

  const safeOffset = (
    element: PlaybackMediaElement,
    mediaTime: number,
    videoAfter: boolean,
  ): number | null =>
    safeRepairOffset(repairGeometry(), element, mediaTime, videoAfter);

  const repairStalledSeek = (
    element: PlaybackMediaElement,
    mediaTime: number,
    videoAfter: boolean,
  ): void => {
    // The last seek of the store gets one repair, 3 ms from its target. A seek that the repair
    // sent lands away from that target, so it gets none. A seek that runs after the seek of the
    // store ended is not a seek of the store. With no safe place 3 ms away yet, the next ask of
    // the preview tries again, after an append made one.
    if (issuedStallRepaired || issuedSeekEnded || !isIssuedTarget(mediaTime)) {
      return;
    }
    const offset = safeOffset(element, mediaTime, videoAfter);
    if (offset !== null && sendRepair(element, mediaTime, offset)) {
      issuedStallRepaired = true;
    }
  };

  const issueAsRepair = (
    element: PlaybackMediaElement,
    entry: SeekEntry,
    offset: number,
  ): boolean => {
    const sent = { target: issuedTarget, fastSeek: issuedFastSeek };
    issuedTarget = entry.mediaTime;
    // The repair is exact unless the request and the seek that runs are both scrub samples.
    issuedFastSeek = issuedFastSeek && entry.scrub;
    if (!sendRepair(element, entry.mediaTime, offset)) {
      issuedTarget = sent.target;
      issuedFastSeek = sent.fastSeek;
      return false;
    }
    issuedStallRepaired = true;
    return true;
  };

  return {
    issueSeek,
    hasIssuedSeek: () => issuedTarget !== null,
    isIssuedTarget,
    keepPlaying: () => {
      issuedKeepsPlaying = true;
    },
    markSeekEnded: () => {
      issuedSeekEnded = true;
    },
    repairedPosition,
    repairLateSeek,
    repairStalledSeek,
    safeOffset,
    issueAsRepair,
    forgetRepairLanding: () => {
      repairLanding = null;
    },
    forget: () => {
      repairLanding = null;
      issuedFastSeek = false;
      issuedTarget = null;
      issuedStallRepaired = false;
      issuedSeekEnded = false;
      issuedKeepsPlaying = false;
    },
  };
}
