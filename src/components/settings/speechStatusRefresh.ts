/**
 * The reads of the state of the speech engines that the Speech tab asks for itself (ADR 085).
 *
 * `speech:engines-changed` reaches only the windows of the process that sends it. Another running
 * copy of QuipClip can install or remove the model, and this window then hears nothing. So the tab
 * reads the state, with no new probe, when it becomes visible, and when the window gets the focus
 * back while the tab is visible.
 *
 * One read at a time, and at most one read in `SPEECH_STATUS_READ_INTERVAL_MS`. A reason that
 * comes while a read is in flight, or within the interval after the start of the last read, is
 * kept: Rust can have read the old state for that read. When the read and the interval have
 * ended, one more read follows for all the reasons kept, if the tab still shows. So the tab that
 * shows and the window that gets the focus together give one read at once and one read later.
 *
 * The tab that is visible when the page loads asks for no read here: the sync of the engines reads
 * the state when it starts. The focus counts only after the window lost it, so the first focus of
 * the window asks for no read either.
 *
 * The module has no React and no DOM dependency, so the tests need neither.
 */

/** Two reads start at least this far apart, in milliseconds. */
export const SPEECH_STATUS_READ_INTERVAL_MS = 500;

export interface SpeechStatusRefresh {
  /** The Speech tab became visible (true) or hidden (false). */
  readonly setVisible: (visible: boolean) => void;
  /** The window lost the focus. */
  readonly blur: () => void;
  /** The window got the focus. */
  readonly focus: () => void;
  /**
   * Forgets a kept reason and stops its timer. Call it when the tab unmounts. The controller
   * works again after it, as the second mount of StrictMode needs.
   */
  readonly dispose: () => void;
}

export interface SpeechStatusRefreshOptions {
  /** Reads the state with no new probe. A failure must not reject, or it is ignored. */
  readonly read: () => Promise<unknown>;
  /** True when the Speech tab is visible when the controller starts. */
  readonly visible: boolean;
  /**
   * The clock, in milliseconds. Defaults to `performance.now`, which counts from the load of the
   * page and does not follow a change of the system clock, so the interval holds when the user
   * or the system sets the clock back.
   */
  readonly now?: () => number;
  /** Runs `run` after `ms` milliseconds, and returns the function that stops it. */
  readonly schedule?: (run: () => void, ms: number) => () => void;
}

function scheduleTimeout(run: () => void, ms: number): () => void {
  const timer = setTimeout(run, ms);
  return () => {
    clearTimeout(timer);
  };
}

/** Creates the controller of the reads. See the module comment. */
export function createSpeechStatusRefresh(
  options: SpeechStatusRefreshOptions,
): SpeechStatusRefresh {
  const now = options.now ?? (() => performance.now());
  const schedule = options.schedule ?? scheduleTimeout;
  let visible = options.visible;
  let blurred = false;
  let inFlight = false;
  let lastStart = Number.NEGATIVE_INFINITY;
  // A reason that came while a read was in flight or within the interval.
  let kept = false;
  let stopTimer: (() => void) | null = null;

  const startRead = (): void => {
    kept = false;
    inFlight = true;
    lastStart = now();
    const done = () => {
      inFlight = false;
      if (kept) {
        reason();
      }
    };
    let read: Promise<unknown>;
    try {
      read = options.read();
    } catch {
      done();
      return;
    }
    read.then(done, done);
  };

  /**
   * A reason to read: a read now, or one read when the read in flight and the interval end. A
   * hidden tab reads nothing, also for a reason kept while it was visible.
   */
  const reason = (): void => {
    if (!visible) {
      return;
    }
    if (inFlight) {
      kept = true;
      return;
    }
    const wait = lastStart + SPEECH_STATUS_READ_INTERVAL_MS - now();
    if (wait > 0) {
      kept = true;
      if (stopTimer === null) {
        stopTimer = schedule(() => {
          stopTimer = null;
          if (kept) {
            reason();
          }
        }, wait);
      }
      return;
    }
    startRead();
  };

  return {
    setVisible: (next) => {
      const shown = next && !visible;
      visible = next;
      if (shown) {
        reason();
      }
    },
    blur: () => {
      blurred = true;
    },
    focus: () => {
      if (!blurred) {
        return;
      }
      blurred = false;
      reason();
    },
    dispose: () => {
      kept = false;
      stopTimer?.();
      stopTimer = null;
    },
  };
}
