/**
 * The muted play that shows the first frame of a native source (primeFirstFrame, ADR 003).
 *
 * WKWebView presents no frame of a paused element before a seek or a play, so the first frame
 * callback that takes the anchor would wait for a play of the user. This module owns the play and
 * what it changes on the element, and it gives that back at the end. The store decides when a source
 * needs the play, and it publishes nothing for it: the priming is not a playback of the user.
 */

import type { PlaybackMediaElement } from "./types";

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

/** The parts of the store that the priming uses. */
export interface FirstFramePrimingStore {
  /** Tells the seek queue that the element plays, so its next paused seek waits (ADR 108). */
  readonly notePlay: () => void;
  /** True when a position lies further behind the start than the anchor guard permits (ADR 003). */
  readonly isPastBaseline: (position: number) => boolean;
}

/** The priming play of one store. */
export interface FirstFramePriming {
  /**
   * Plays the element muted, at FIRST_FRAME_PRIMING_RATE. Does nothing while a priming runs, or for
   * an element that does not expose `muted` and `playbackRate`.
   *
   * `readMuted` reads the mute preference of the user at the end of the priming.
   */
  readonly start: (element: PlaybackMediaElement, readMuted: () => boolean) => void;
  /**
   * Ends the priming play and gives the element back its rate and the sound that the user chose.
   * `pause` first pauses the element, so the sound does not come back on a playing element. Without
   * `pause`, the element plays on, as the playback of the user. Does nothing when no priming runs.
   */
  readonly end: (pause: boolean) => void;
  /** True while the priming plays `element`. */
  readonly runsOn: (element: PlaybackMediaElement | null) => boolean;
  /**
   * True when the priming play moved `element` further than the anchor guard permits, and no
   * frame came. The guard would refuse a first frame from there, so the calibration cannot take its
   * anchor on this element. syncBrowserTime and syncAnchorWaitExpired test the same rule.
   */
  readonly hasDrifted: (element: PlaybackMediaElement) => boolean;
}

/** Creates the priming of one store, with no play running. */
export function createFirstFramePriming({
  notePlay,
  isPastBaseline,
}: FirstFramePrimingStore): FirstFramePriming {
  // The priming that runs, or null. The record keeps what the priming changed on the element, to
  // give it back when the priming ends:
  // - `rate`: the playback rate before the priming.
  // - `readMuted`: reads the mute preference of the user at that moment. The preference can
  //   change while the priming runs, so the value from before the priming can be out of date.
  let priming: {
    readonly element: PlaybackMediaElement;
    readonly rate: number;
    readonly readMuted: () => boolean;
  } | null = null;

  const end = (pause: boolean): void => {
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

  const start = (element: PlaybackMediaElement, readMuted: () => boolean): void => {
    if (
      priming !== null ||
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
      notePlay();
      result = element.play();
    } catch {
      end(true);
      return;
    }
    if (result && typeof result.then === "function") {
      result.catch(() => {
        // A play that fails shows no frame. The pause that ends the priming at its first
        // frame also rejects the play, and then a newer priming may run.
        if (priming === record) {
          end(true);
        }
      });
    }
  };

  const runsOn = (element: PlaybackMediaElement | null): boolean =>
    priming !== null && priming.element === element;

  return {
    start,
    end,
    runsOn,
    hasDrifted: (element) =>
      runsOn(element) &&
      typeof element.currentTime === "number" &&
      isPastBaseline(element.currentTime),
  };
}
