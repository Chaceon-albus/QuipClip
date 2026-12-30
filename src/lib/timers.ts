/**
 * The timer that runs a failed step again, and the wait for a promise with a limit.
 *
 * The module has no dependency.
 */

/** Starts a timer, and returns the function that stops it. */
export type StartTimer = (callback: () => void, delayMs: number) => () => void;

/** `setTimeout`. */
export const startTimeout: StartTimer = (callback, delayMs) => {
  const handle = setTimeout(callback, delayMs);
  return () => {
    clearTimeout(handle);
  };
};

/** The delay of `createRetryTimer` after the first failure, in milliseconds. */
export const FIRST_RETRY_MS = 1_000;

/** The longest delay of `createRetryTimer`, in milliseconds. */
export const LAST_RETRY_MS = 30_000;

export interface RetryTimer {
  /** The step failed: it runs again after the delay. One run waits at most. */
  readonly again: () => void;
  /** The step worked, or nothing needs it any more. No run waits, and the next delay is the first one. */
  readonly reset: () => void;
}

/**
 * Creates a timer for the step `run`. The first run comes `FIRST_RETRY_MS` after the failure. Each later
 * failure in a row doubles the delay, up to `LAST_RETRY_MS`. The timer never gives up, so the owner calls
 * `reset` when nothing needs the step any more.
 */
export function createRetryTimer(
  run: () => void,
  startTimer: StartTimer = startTimeout,
): RetryTimer {
  let failures = 0;
  let stop: (() => void) | null = null;
  return {
    again: () => {
      if (stop !== null) {
        return;
      }
      const delayMs = Math.min(FIRST_RETRY_MS * 2 ** failures, LAST_RETRY_MS);
      failures += 1;
      stop = startTimer(() => {
        stop = null;
        run();
      }, delayMs);
    },
    reset: () => {
      failures = 0;
      stop?.();
      stop = null;
    },
  };
}

/**
 * Settles as `promise` does. When that takes longer than `waitMs`, it gives the value of `late`, and the
 * later end of `promise` changes nothing.
 */
export function withDeadline<T>(
  promise: Promise<T>,
  waitMs: number,
  late: () => T,
  startTimer: StartTimer = startTimeout,
): Promise<T> {
  return new Promise((resolve, reject) => {
    const stop = startTimer(() => {
      resolve(late());
    }, waitMs);
    promise.then(resolve, reject).finally(stop);
  });
}
