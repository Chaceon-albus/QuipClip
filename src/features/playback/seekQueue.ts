/**
 * The seek requests of the playback store (ADR 022): one seek runs on the element at a time, and
 * the latest request waits for it in the queue.
 *
 * This module owns the requests, and the two waits that keep a request in the queue with no seek
 * in front of it: the hold after a `seeked` (ADR 046 measurement 31), and the wait for an element
 * that played to settle (ADR 108). `issuedSeek.ts` owns the seek that the element got, and its
 * repair. The actions of the store check a request and publish its display target.
 */

import { replacesStarvingSeek } from "./bufferedSeek";
import type { IssuedSeek, SeekEntry } from "./issuedSeek";
import { firstPictureSeek } from "./knownAnchor";
import type { ScrubBurst } from "./scrubBurst";
import { SEEK_REPAIR_MATCH_SECONDS } from "./seekGeometry";
import type { PlaybackMediaElement, PlaybackSource, PlaybackState } from "./types";

/**
 * The parts of the store that the queue uses.
 *
 * The pause, a seek and a write can each run a listener that seeks again or replaces the element.
 * So `get` and `attachedSource` give the values of the moment of the call.
 */
export interface SeekQueueStore {
  readonly get: () => PlaybackState;
  readonly set: (partial: Partial<PlaybackState>) => void;
  readonly attachedSource: () => PlaybackSource | null;
  /** Invalidates a pending play promise and pauses the element. It writes no state. */
  readonly pausePlaySession: (element: PlaybackMediaElement) => void;
  readonly issuedSeek: IssuedSeek;
  readonly scrubBurst: ScrubBurst;
}

/** The seek requests of one store. */
export interface SeekQueue {
  /** The request that waits in the queue, or null. */
  readonly queuedSeek: () => SeekEntry | null;
  /** The last request that dispatchSeek accepted, or null after a play or a failed seek. */
  readonly lastAcceptedSeek: () => SeekEntry | null;
  /**
   * The pending target that a play and a frame step start from (ADR 022): the request in the queue,
   * or a scrub seek that is the last request, because its fastSeek can land on another place.
   */
  readonly pendingSeek: () => SeekEntry | null;
  /** The media time that the pending display target stands for, or null (ADR 070). */
  readonly seekDestination: () => number | null;

  /**
   * Sends a request to the element, or puts it into the queue. Returns false when it drops the
   * request, and when the seek fails, which it publishes.
   *
   * `keepPlaying` is the result of seekKeepsPlaying, and `overGap` is the option of SeekOptions.
   */
  readonly dispatchSeek: (
    element: PlaybackMediaElement,
    mediaTime: number,
    scrub: boolean,
    keepPlaying?: boolean,
    overGap?: boolean,
  ) => boolean;
  /** Starts the request that waits in the queue. Does nothing when none waits. */
  readonly startQueuedSeek: (element: PlaybackMediaElement) => void;
  /**
   * Sends the pending target as an exact seek for a play that follows at once. Returns false when
   * the seek fails, which it publishes.
   */
  readonly flushSeekForPlay: (
    source: PlaybackSource,
    element: PlaybackMediaElement,
  ) => boolean;
  /**
   * Runs `steps` with `entry` in the queue, so the frame steps count from it, and sends nothing.
   * Returns true when `steps` left `entry` there, and takes it out again.
   */
  readonly runWithQueuedTarget: (entry: SeekEntry, steps: () => void) => boolean;

  /** Serves a seek to `mediaTime` whose data came late (repairSeek, ADR 046 measurement 26). */
  readonly repairLateSeek: (
    element: PlaybackMediaElement,
    mediaTime: number,
    videoAfter: boolean,
  ) => void;
  /** Serves a seek to `mediaTime` that WebKit did not end (ADR 046 measurement 30). */
  readonly repairStalledSeek: (
    element: PlaybackMediaElement,
    mediaTime: number,
    videoAfter: boolean,
  ) => void;

  /** Holds the new requests of the element in the queue (holdSeeks). */
  readonly holdSeeks: (element: PlaybackMediaElement) => void;
  /** Ends the hold of the element. Returns false when the store does not hold its requests. */
  readonly endHold: (element: PlaybackMediaElement) => boolean;
  /** Takes the function that settles the element, or null (setSeekSettler). */
  readonly setSettler: (settle: (() => void) | null) => void;
  /** Records that the element plays, so its next paused seek waits for it to settle. */
  readonly notePlay: () => void;
  /** True while a request waits for the element to settle, up to the end of the hold. */
  readonly isSettling: (element: PlaybackMediaElement) => boolean;

  /** Drops the request in the queue, the last accepted one and the pending destination. */
  readonly dropRequests: () => void;
  /** Forgets the last accepted request at a play. The pending destination stays. */
  readonly forgetAcceptedSeek: () => void;
  /** Ends both waits of the element, for an attach, a detach and a reset. */
  readonly forgetElement: () => void;
}

/** Creates the queue of one store, with no request in it. */
export function createSeekQueue({
  get,
  set,
  attachedSource,
  pausePlaySession,
  issuedSeek,
  scrubBurst,
}: SeekQueueStore): SeekQueue {
  // Queued seek target for coalescing rapid seeks. A media element aborts a running seek when
  // currentTime is assigned again, so a fast series of seeks never presents a frame; one seek
  // in flight with the latest request winning makes each seek complete (ADR 022).
  let queuedSeek: SeekEntry | null = null;
  // Last accepted seek request (queued or issued). Used to de-duplicate successive scrub samples
  // that target the exact same media time, while never dropping an exact seek (ADR 022).
  // It is also the key that keeps the target while a scrub seek is the last request, and the
  // pending target for play and seekNominal.
  let lastAcceptedSeek: SeekEntry | null = null;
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

  const pendingSeek = (): SeekEntry | null =>
    queuedSeek ?? (lastAcceptedSeek?.scrub === true ? lastAcceptedSeek : null);

  /**
   * The destination is the queued seek, else the last accepted seek, else the issued
   * destination (pendingSeekDestination). Play flushes a queued seek to the element and clears
   * the first two, while the display target stays until the frame comes, so the third keeps
   * the seek. None of the three can name an older seek than the display target: every seek
   * that sets the display target on a ready calibration goes through dispatchSeek, which
   * writes the last accepted seek and the issued destination before it queues the seek or
   * sends it, and a queued seek is that same seek. The position of the element is no
   * fallback: a `seeked` before the frame callback lets a playing element move on while the
   * target still waits, and the position would then be seconds after the seek.
   */
  const seekDestination = (): number | null =>
    queuedSeek?.mediaTime ?? lastAcceptedSeek?.mediaTime ?? pendingSeekDestination;

  /**
   * Publishes a seek that the element refused, and drops what the queue knows of it. A failed
   * seek leaves the element paused, so `playing` tells that the seek kept the playback running
   * (SeekOptions.keepPlaying). The store then does not report a pause while the element plays on.
   */
  const publishFailedSeek = (element: PlaybackMediaElement, playing: boolean): void => {
    lastAcceptedSeek = null;
    pendingSeekDestination = null;
    scrubBurst.forget();
    if (playing) {
      pausePlaySession(element);
    }
    set({
      isPlaying: false,
      error: "seekFailed",
      seekTargetSeconds: null,
      presentedFrame: null,
    });
  };

  /**
   * Puts `entry` into the queue and asks the preview to settle the element, when `entry` is the
   * first paused seek behind a playback (setSeekSettler, ADR 108). Returns true when it waits.
   * The hold of the seeks keeps it there, and releaseSeekHold starts it.
   */
  const waitsToSettle = (element: PlaybackMediaElement, entry: SeekEntry): boolean => {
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
      issuedSeek.issueSeek(element, nextEntry);
    } catch {
      publishFailedSeek(element, get().isPlaying);
      return;
    }
    if (nextEntry.scrub) {
      scrubBurst.requestScrubBurst(nextEntry.mediaTime);
    }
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
      (lastAcceptedSeek?.scrub === true || attachedSource()?.audioOnly !== true)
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
      scrubBurst.startFrom(mediaTime);
    }

    if (!keepPlaying) {
      pausePlaySession(element);
    }

    // A request during the hold after a `seeked` waits in the queue too, and the release of
    // the hold starts it (holdSeeks, ADR 046 measurement 31).
    const held = seekHoldElement === element && element.seeking !== true;
    if (
      !overGap &&
      (held ||
        (element.seeking === true &&
          !replacesStarvingSeek(attachedSource(), element, mediaTime, scrub)))
    ) {
      queuedSeek = { mediaTime, scrub };
      return true;
    }
    if (!overGap && waitsToSettle(element, { mediaTime, scrub })) {
      return true;
    }

    try {
      issuedSeek.issueSeek(element, { mediaTime, scrub });
      queuedSeek = null;
    } catch {
      queuedSeek = null;
      publishFailedSeek(element, keepPlaying);
      return false;
    }

    if (scrub) {
      scrubBurst.requestScrubBurst(mediaTime);
    }
    return true;
  };

  const flushSeekForPlay = (
    source: PlaybackSource,
    element: PlaybackMediaElement,
  ): boolean => {
    // WebKit plays a new element of an MP4 with hidden pictures from its next keyframe, unless a
    // seek came first (ADR 107). A request for the frame where the element stands sends no seek,
    // such as a jump to the first frame of the next clip, so the play sends one.
    const pending =
      pendingSeek() ?? (issuedSeek.hasIssuedSeek() ? null : firstPictureSeek(source));
    if (pending === null) {
      return true;
    }
    const nextMediaTime = pending.mediaTime;
    queuedSeek = null;
    try {
      // A queued seek or issued scrub seek must be flushed as EXACT before playing, so
      // playback starts at the last target and not at a keyframe (ADR 022).
      issuedSeek.issueSeek(element, { mediaTime: nextMediaTime, scrub: false });
      // The playback starts from this seek and moves the position (repairSeek).
      issuedSeek.keepPlaying();
    } catch {
      publishFailedSeek(element, false);
      return false;
    }
    lastAcceptedSeek = null;
    // The flushed seek is the destination of the pending target until its frame comes.
    pendingSeekDestination = nextMediaTime;
    return true;
  };

  const runWithQueuedTarget = (entry: SeekEntry, steps: () => void): boolean => {
    queuedSeek = entry;
    steps();
    // A step that moved took the queue, also when its own seek waits there now.
    if (queuedSeek !== entry) {
      return false;
    }
    queuedSeek = null;
    return true;
  };

  const repairLateSeek = (
    element: PlaybackMediaElement,
    mediaTime: number,
    videoAfter: boolean,
  ): void => {
    const atTarget =
      Math.abs(element.currentTime - mediaTime) <= SEEK_REPAIR_MATCH_SECONDS;
    // A seek that waits in the queue behind a seek that WebKit did not end is a new seek too,
    // and the user asked for it. It starts instead of the repair.
    if ((atTarget || issuedSeek.isIssuedTarget(mediaTime)) && queuedSeek !== null) {
      startQueuedSeek(element);
      return;
    }
    issuedSeek.repairLateSeek(element, mediaTime, atTarget, videoAfter);
  };

  const repairStalledSeek = (
    element: PlaybackMediaElement,
    mediaTime: number,
    videoAfter: boolean,
  ): void => {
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
    // new seek that the user asked for, so it starts. Otherwise the last seek gets its repair.
    const entry = queuedSeek;
    if (entry === null) {
      issuedSeek.repairStalledSeek(element, mediaTime, videoAfter);
      return;
    }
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
    const offset = issuedSeek.safeOffset(element, entry.mediaTime, videoAfter);
    if (offset === null) {
      startQueuedSeek(element);
      return;
    }
    queuedSeek = null;
    if (!issuedSeek.issueAsRepair(element, entry, offset)) {
      queuedSeek = entry;
      return;
    }
    // A scrub sample that starts asks for its burst, as startQueuedSeek does (ADR 022).
    if (entry.scrub) {
      scrubBurst.requestScrubBurst(entry.mediaTime);
    }
  };

  return {
    queuedSeek: () => queuedSeek,
    lastAcceptedSeek: () => lastAcceptedSeek,
    pendingSeek,
    seekDestination,
    dispatchSeek,
    startQueuedSeek,
    flushSeekForPlay,
    runWithQueuedTarget,
    repairLateSeek,
    repairStalledSeek,
    holdSeeks: (element) => {
      seekHoldElement = element;
    },
    endHold: (element) => {
      if (seekHoldElement !== element) {
        return false;
      }
      seekHoldElement = null;
      return true;
    },
    setSettler: (settle) => {
      settleElement = settle;
    },
    notePlay: () => {
      playedSinceSettle = true;
    },
    isSettling: (element) =>
      settleElement !== null && seekHoldElement === element && queuedSeek !== null,
    dropRequests: () => {
      queuedSeek = null;
      lastAcceptedSeek = null;
      pendingSeekDestination = null;
    },
    forgetAcceptedSeek: () => {
      lastAcceptedSeek = null;
    },
    forgetElement: () => {
      seekHoldElement = null;
      settleElement = null;
      playedSinceSettle = false;
    },
  };
}
