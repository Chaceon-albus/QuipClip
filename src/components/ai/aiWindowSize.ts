/**
 * Fits the height of the AI window to its content, and shows the window after the first fit (ADR 120).
 *
 * The page measures the content, and Rust changes the window (`fit_ai_window`). Only a new height of the
 * content or a new width of the window sends a height. A new height of the window alone sends none, so a
 * fit never causes the next one, and the user can still drag the bottom edge.
 */

import { fitAiWindow } from "@/features/mcp/client";
import type { McpPairingState } from "@/features/mcp/pairingMonitor";
import { subscribeToAttention, type McpStatusView } from "@/features/mcp/statusMonitor";
import { startTimeout, withDeadline, type StartTimer } from "@/lib/timers";
import { showAiWindow } from "./aiWindowSetup";

/** The longest time that the window stays hidden for its first content and fit, in milliseconds. */
export const AI_REVEAL_WAIT_MS = 600;

/** The time after which a fit with no answer failed, in milliseconds. */
export const AI_FIT_WAIT_MS = 2_000;

/**
 * The time without a new width after which the height follows, in milliseconds. During a drag of an
 * edge, the system sets the old height again at each step, so a fit at each step would jitter.
 */
export const AI_WIDTH_SETTLE_MS = 120;

/**
 * The time from the end of a fit until the page decides whether it must scroll, in milliseconds. The
 * new height reaches the page a moment after the answer of Rust.
 */
export const AI_SCROLL_SETTLE_MS = 150;

/**
 * True when the page has the content that the window can open with: the status, and also the pairing
 * for a server that runs. A status that cannot be read has a message of its own.
 */
export function isAiContentReady(
  { phase, status }: McpStatusView,
  pairing: Pick<McpPairingState, "phase">,
): boolean {
  if (status === null) {
    return phase === "unreadable";
  }
  return (
    !status.running ||
    status.busy ||
    pairing.phase === "ready" ||
    pairing.phase === "unavailable"
  );
}

/** What the fit measures and calls. A test passes fakes. */
export interface AiWindowSizeOptions {
  /** The element that fills the window. It scrolls only while the window is too low. */
  readonly scroller: HTMLElement;
  /** The element with the natural height of the content. Its width must not follow a scroll bar. */
  readonly content: HTMLElement;
  /** Sets the height, and answers false when the window kept its old one. It does not reject. */
  readonly fit?: (height: number) => Promise<boolean>;
  readonly show?: () => Promise<void>;
  readonly startTimer?: StartTimer;
  /** Reports the focus of the window and a change of the visibility, until the release runs. */
  readonly onAttention?: (handler: () => void) => () => void;
}

export interface AiWindowSize {
  /**
   * Fits the window to the content that the page has now, and then shows it. The window also shows after
   * `AI_REVEAL_WAIT_MS` without this call. It shows only once.
   */
  readonly reveal: () => void;
  readonly stop: () => void;
}

export function startAiWindowSize({
  scroller,
  content,
  fit = (height) => fitAiWindow(height),
  show = () => showAiWindow(),
  startTimer = startTimeout,
  onAttention = subscribeToAttention,
}: AiWindowSizeOptions): AiWindowSize {
  const measureWidth = () => scroller.getBoundingClientRect().width;
  // A height such as 410.00001 comes from the arithmetic of the layout.
  const measureHeight = () => Math.ceil(content.getBoundingClientRect().height - 0.01);

  let isActive = true;
  let isShown = false;
  let width = measureWidth();
  /** The last height that Rust got, or null when the next height goes to Rust in each case. */
  let sentHeight: number | null = null;
  let hasFailed = false;
  /** True when the window got attention while the current fit waited for its answer. */
  let hadAttention = false;
  let sending: Promise<void> | null = null;
  let stopWidthTimer: (() => void) | null = null;
  let stopScrollTimer: (() => void) | null = null;

  /** Sends one height at a time. The changes during a fit give one more fit, with the last height. */
  const sendHeights = async () => {
    while (isActive && stopWidthTimer === null) {
      const height = measureHeight();
      if (height <= 0 || height === sentHeight) {
        return;
      }
      sentHeight = height;
      hasFailed = !(await withDeadline(
        fit(height),
        AI_FIT_WAIT_MS,
        () => false,
        startTimer,
      ));
      if (hasFailed && hadAttention) {
        // The window came back before the failure was known, so the same height goes to Rust again.
        sentHeight = null;
      }
      hadAttention = false;
    }
  };

  const updateScroll = () => {
    stopScrollTimer = null;
    // A fraction of a pixel can be missing at a scale such as 125%.
    const isTooLow = measureHeight() > scroller.clientHeight + 1;
    scroller.style.overflowY = isTooLow ? "auto" : "hidden";
  };

  const send = (): Promise<void> => {
    stopScrollTimer?.();
    stopScrollTimer = null;
    sending ??= sendHeights().then(() => {
      sending = null;
      if (isActive) {
        stopScrollTimer?.();
        stopScrollTimer = startTimer(updateScroll, AI_SCROLL_SETTLE_MS);
      }
    });
    return sending;
  };

  const sendAgain = () => {
    sentHeight = null;
    void send();
  };

  const onChange = () => {
    const newWidth = measureWidth();
    if (newWidth !== width) {
      width = newWidth;
      stopWidthTimer?.();
      stopWidthTimer = startTimer(() => {
        stopWidthTimer = null;
        sendAgain();
      }, AI_WIDTH_SETTLE_MS);
    } else if (stopWidthTimer === null) {
      void send();
    }
  };

  const showOnce = () => {
    if (isActive && !isShown) {
      isShown = true;
      stopRevealTimer();
      void show();
    }
  };
  const stopRevealTimer = startTimer(showOnce, AI_REVEAL_WAIT_MS);

  // The window grows a moment after its content, and no scroll bar must flash until then.
  scroller.style.overflowY = "hidden";
  const observer = new ResizeObserver(onChange);
  observer.observe(content);
  observer.observe(scroller);
  // A minimized window takes no height, so a fit that failed runs again when the window comes back. The
  // result of a fit that waits is not known yet, so `sendHeights` decides at its end.
  const releaseAttention = onAttention(() => {
    if (sending !== null) {
      hadAttention = true;
    } else if (hasFailed) {
      sendAgain();
    }
  });

  return {
    // A hidden page can report no size to the observer, so this measures the content itself.
    reveal: () => {
      void send().then(showOnce);
    },
    stop: () => {
      isActive = false;
      observer.disconnect();
      releaseAttention();
      stopRevealTimer();
      stopWidthTimer?.();
      stopScrollTimer?.();
      // The style sheet lets the page scroll.
      scroller.style.overflowY = "";
    },
  };
}
