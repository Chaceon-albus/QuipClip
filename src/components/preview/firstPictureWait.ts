/**
 * The wait for the first frame callback of a native MP4 whose import gives the time of its first
 * picture (`firstPictureTime`, ADR 107, ADR 108). The element starts with one paused seek to that
 * picture (`primeFirstFrame`), and WKWebView has two faults there:
 *
 * - A second seek that starts before the callback of the first picture often shows nothing: the
 *   first picture stays. So the store gets the `seeked` of the element, which starts a queued seek,
 *   only behind that callback. Between the two, the caller holds the new seeks of the store
 *   (`PlaybackState.holdSeeks`).
 * - Some elements bring no frame callback at all, for no later seek and no playback. It was 13 of 33
 *   elements where the first picture is a keyframe, as when the cut lies a little before one, and 1 of
 *   about 50 elsewhere. A new request for the callback frees the element: the later seeks bring
 *   theirs. The first picture gets one only sometimes, so the store gets the `seeked` then too.
 */

/** How long after `seeked` the first frame callback can still come, in milliseconds. */
export const FIRST_CALLBACK_WAIT_MS = 100;

export interface FirstPictureWait {
  /** Takes a `seeked`. True when the store must not get it yet. */
  readonly holdsSeeked: () => boolean;
  /** Takes a frame callback. True when the store must now get the `seeked` that waited. */
  readonly endsAtFrame: () => boolean;
  /** Ends the wait. True when a `seeked` waited. */
  readonly cancel: () => boolean;
}

/**
 * Starts the wait.
 *
 * @param onLost Runs when no frame callback came `FIRST_CALLBACK_WAIT_MS` after a `seeked`. The caller
 *   requests the callback again and gives the `seeked` to the store.
 */
export function createFirstPictureWait(onLost: () => void): FirstPictureWait {
  let waits = true;
  let timer: ReturnType<typeof setTimeout> | null = null;
  const stopTimer = (): boolean => {
    const ran = timer !== null;
    if (timer !== null) {
      clearTimeout(timer);
      timer = null;
    }
    return ran;
  };
  const end = (): boolean => {
    waits = false;
    return stopTimer();
  };
  return {
    holdsSeeked: () => {
      if (waits) {
        stopTimer();
        timer = setTimeout(() => {
          timer = null;
          onLost();
        }, FIRST_CALLBACK_WAIT_MS);
      }
      return waits;
    },
    endsAtFrame: end,
    cancel: end,
  };
}
