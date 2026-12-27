/**
 * The wait in front of the first paused seek of a native element behind a playback (ADR 108,
 * `PlaybackActions.setSeekSettler`).
 *
 * WKWebView reports "the next new picture" one time for each request of the frame callback. When the
 * picture of the seek comes while the callback of the last picture of the playback is still on its
 * way, no request waits for it. The callback of the seek is then wrong or lost. So the seek waits for
 * two animation frames, and then the caller requests the callback again and starts the seek.
 */

/** How many animation frames the seek waits. With one, 1 of 31 seeks still had a wrong callback. */
export const SETTLE_FRAMES = 2;

/** The longest wait in milliseconds. A page that is not visible gets no animation frames. */
export const SETTLE_LIMIT_MS = 100;

export interface SettleWait {
  /** Starts the wait. A wait that runs starts again. */
  readonly start: () => void;
  /** True while the wait runs. */
  readonly runs: () => boolean;
  /** Ends the wait with no call of `onSettled`. True when it ran. */
  readonly cancel: () => boolean;
}

/**
 * Creates the wait. It does not run yet.
 *
 * @param onSettled Runs one time at the end of each wait: after `SETTLE_FRAMES` animation frames, or
 *   after `SETTLE_LIMIT_MS`, whichever comes first. It can start the wait again.
 */
export function createSettleWait(onSettled: () => void): SettleWait {
  let timer: ReturnType<typeof setTimeout> | null = null;
  let frame = 0;
  const cancel = (): boolean => {
    if (timer === null) {
      return false;
    }
    clearTimeout(timer);
    timer = null;
    cancelAnimationFrame(frame);
    return true;
  };
  const end = (): void => {
    cancel();
    onSettled();
  };
  const waitForFrames = (count: number): void => {
    frame = requestAnimationFrame(() => {
      if (count > 1) {
        waitForFrames(count - 1);
      } else {
        end();
      }
    });
  };
  return {
    start: () => {
      cancel();
      timer = setTimeout(end, SETTLE_LIMIT_MS);
      waitForFrames(SETTLE_FRAMES);
    },
    runs: () => timer !== null,
    cancel,
  };
}
