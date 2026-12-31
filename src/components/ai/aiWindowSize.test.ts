import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { McpStatusView } from "@/features/mcp/statusMonitor";
import type { McpStatus } from "@/features/mcp/types";
import {
  AI_FIT_WAIT_MS,
  AI_REVEAL_WAIT_MS,
  AI_SCROLL_SETTLE_MS,
  AI_WIDTH_SETTLE_MS,
  isAiContentReady,
  startAiWindowSize,
} from "./aiWindowSize";

/** Runs the promises that are ready, and no timer. */
const flush = () => vi.advanceTimersByTimeAsync(0);

/** A page of 556 by 592 with its observer. `answer` ends the oldest fit that waits. */
function setUp({ contentHeight = 410 }: { contentHeight?: number } = {}) {
  const page = { width: 556, viewHeight: 592, contentHeight };
  const style = { overflowY: "" };
  const scroller = {
    style,
    get clientHeight() {
      return Math.round(page.viewHeight);
    },
    getBoundingClientRect: () => ({ width: page.width, height: page.viewHeight }),
  } as unknown as HTMLElement;
  const content = {
    getBoundingClientRect: () => ({ width: page.width, height: page.contentHeight }),
  } as unknown as HTMLElement;

  const observed = new Set<Element>();
  let notify = () => {};
  class FakeResizeObserver {
    constructor(callback: () => void) {
      notify = callback;
    }
    observe(target: Element): void {
      observed.add(target);
    }
    disconnect(): void {
      observed.clear();
    }
  }
  vi.stubGlobal("ResizeObserver", FakeResizeObserver);

  const waiting: ((fitted: boolean) => void)[] = [];
  const fit = vi.fn(
    (_height: number) =>
      new Promise<boolean>((resolve) => {
        waiting.push(resolve);
      }),
  );
  const show = vi.fn(() => Promise.resolve());
  const attention = { handler: null as (() => void) | null };
  const size = startAiWindowSize({
    scroller,
    content,
    fit,
    show,
    onAttention: (handler) => {
      attention.handler = handler;
      return () => {
        attention.handler = null;
      };
    },
  });

  return {
    attention,
    fit,
    observed,
    show,
    size,
    style,
    heights: () => fit.mock.calls.map(([height]) => height),
    /** Changes the page, and reports it as the browser does. */
    change: (next: Partial<typeof page>) => {
      Object.assign(page, next);
      if (observed.size > 0) {
        notify();
      }
    },
    answer: async (fitted = true) => {
      waiting.shift()?.(fitted);
      await flush();
    },
  };
}

beforeEach(() => {
  vi.useFakeTimers();
});

afterEach(() => {
  vi.useRealTimers();
  vi.unstubAllGlobals();
});

describe("the first show of the AI window", () => {
  it("comes after the fit to the first content", async () => {
    const { answer, heights, show, size } = setUp({ contentHeight: 410.4 });
    size.reveal();
    await flush();
    expect(heights()).toEqual([411]);
    expect(show).not.toHaveBeenCalled();
    await answer();
    expect(show).toHaveBeenCalledTimes(1);
    // The time limit passes later, and a second call can come.
    size.reveal();
    await vi.advanceTimersByTimeAsync(AI_REVEAL_WAIT_MS);
    expect(show).toHaveBeenCalledTimes(1);
  });

  it("waits for the height of the newest content", async () => {
    const { answer, change, heights, show, size } = setUp({ contentHeight: 120 });
    // The observer reports the page that has no status yet.
    change({});
    change({ contentHeight: 410 });
    size.reveal();
    await answer();
    expect(heights()).toEqual([120, 410]);
    expect(show).not.toHaveBeenCalled();
    await answer();
    expect(show).toHaveBeenCalledTimes(1);
  });

  it("does not wait for a status that never comes", async () => {
    const { show } = setUp();
    await vi.advanceTimersByTimeAsync(AI_REVEAL_WAIT_MS - 1);
    expect(show).not.toHaveBeenCalled();
    await vi.advanceTimersByTimeAsync(1);
    expect(show).toHaveBeenCalledTimes(1);
  });

  it("comes after a fit that failed, and during a fit with no answer", async () => {
    const failed = setUp();
    failed.size.reveal();
    await failed.answer(false);
    expect(failed.show).toHaveBeenCalledTimes(1);

    const silent = setUp();
    silent.size.reveal();
    await vi.advanceTimersByTimeAsync(AI_REVEAL_WAIT_MS);
    expect(silent.show).toHaveBeenCalledTimes(1);
  });
});

describe("the height of the AI window", () => {
  it("follows the content in both directions", async () => {
    const { answer, change, heights } = setUp();
    for (const contentHeight of [410, 720, 410]) {
      change({ contentHeight });
      await answer();
      change({ viewHeight: contentHeight });
    }
    expect(heights()).toEqual([410, 720, 410]);
  });

  it("sends one height at a time, and only the last one of many changes", async () => {
    const { answer, change, fit, heights } = setUp();
    change({});
    for (const contentHeight of [720, 410, 720, 650]) {
      change({ contentHeight });
    }
    await flush();
    expect(fit).toHaveBeenCalledTimes(1);
    await answer();
    expect(heights()).toEqual([410, 650]);
    await answer();
    expect(fit).toHaveBeenCalledTimes(2);
  });

  it("sends nothing when only the height of the window changes", async () => {
    const { answer, change, fit } = setUp();
    change({});
    await answer();
    // The end of the fit, and then a drag of the bottom edge.
    for (const viewHeight of [410, 500, 350]) {
      change({ viewHeight });
      await vi.advanceTimersByTimeAsync(AI_SCROLL_SETTLE_MS);
    }
    expect(fit).toHaveBeenCalledTimes(1);
  });

  it("waits for the end of a drag of the width", async () => {
    const { answer, change, heights } = setUp();
    change({});
    await answer();
    for (const [width, contentHeight] of [
      [500, 430],
      [450, 450],
      [400, 480],
    ]) {
      change({ width, contentHeight });
      await vi.advanceTimersByTimeAsync(AI_WIDTH_SETTLE_MS - 1);
    }
    expect(heights()).toEqual([410]);
    await vi.advanceTimersByTimeAsync(1);
    expect(heights()).toEqual([410, 480]);
    await answer();
    // The system set the old height again during the drag, so the same height goes to Rust too.
    change({ width: 390 });
    await vi.advanceTimersByTimeAsync(AI_WIDTH_SETTLE_MS);
    expect(heights()).toEqual([410, 480, 480]);
  });

  it("tries a failed fit again when the window comes back", async () => {
    const { answer, attention, change, heights } = setUp();
    change({});
    await answer(false);
    await vi.advanceTimersByTimeAsync(10_000);
    expect(heights()).toEqual([410]);
    attention.handler?.();
    await answer();
    expect(heights()).toEqual([410, 410]);
    attention.handler?.();
    await flush();
    expect(heights()).toEqual([410, 410]);
  });

  it("tries a fit again one time when the window comes back before the fit fails", async () => {
    const { answer, attention, change, heights } = setUp();
    change({ contentHeight: 720 });
    // A window that comes back can report its visibility and its focus.
    attention.handler?.();
    attention.handler?.();
    await flush();
    expect(heights()).toEqual([720]);
    await answer(false);
    expect(heights()).toEqual([720, 720]);
    await answer(false);
    await vi.advanceTimersByTimeAsync(10_000);
    expect(heights()).toEqual([720, 720]);
    attention.handler?.();
    expect(heights()).toEqual([720, 720, 720]);
  });

  it("tries a fit with no answer again one time when the window came back", async () => {
    const { attention, change, heights } = setUp();
    change({ contentHeight: 720 });
    attention.handler?.();
    await vi.advanceTimersByTimeAsync(AI_FIT_WAIT_MS - 1);
    expect(heights()).toEqual([720]);
    await vi.advanceTimersByTimeAsync(1);
    expect(heights()).toEqual([720, 720]);
    await vi.advanceTimersByTimeAsync(10_000);
    expect(heights()).toEqual([720, 720]);
  });

  it("does not repeat a fit that works when the window comes back during it", async () => {
    const { answer, attention, change, heights } = setUp();
    change({ contentHeight: 720 });
    attention.handler?.();
    await answer();
    expect(heights()).toEqual([720]);
    // The attention during the first fit does not count for the next one.
    change({ contentHeight: 410 });
    await answer(false);
    expect(heights()).toEqual([720, 410]);
    attention.handler?.();
    attention.handler?.();
    await answer();
    expect(heights()).toEqual([720, 410, 410]);
  });

  it("waits for the end of a drag before it tries a fit again", async () => {
    const { answer, attention, change, heights } = setUp();
    change({ contentHeight: 720 });
    attention.handler?.();
    change({ width: 500 });
    await answer(false);
    await vi.advanceTimersByTimeAsync(AI_WIDTH_SETTLE_MS - 1);
    expect(heights()).toEqual([720]);
    await vi.advanceTimersByTimeAsync(1);
    await answer();
    expect(heights()).toEqual([720, 720]);
  });

  it("continues after a fit with no answer", async () => {
    const { change, heights } = setUp();
    change({});
    change({ contentHeight: 720 });
    await vi.advanceTimersByTimeAsync(AI_FIT_WAIT_MS);
    expect(heights()).toEqual([410, 720]);
  });
});

describe("the scroll of the AI window", () => {
  it("is off while the window grows, and stays off when the content fits", async () => {
    const { answer, change, style } = setUp();
    change({ contentHeight: 720 });
    expect(style.overflowY).toBe("hidden");
    await answer();
    expect(style.overflowY).toBe("hidden");
    // At a scale of 125%, a part of a pixel can be missing.
    change({ viewHeight: 719.2 });
    await vi.advanceTimersByTimeAsync(AI_SCROLL_SETTLE_MS);
    expect(style.overflowY).toBe("hidden");
  });

  it("is on in a work area that is too low, with no more fits, until the content fits", async () => {
    const { answer, change, fit, style } = setUp();
    change({ contentHeight: 1400 });
    await answer();
    change({ viewHeight: 1000 });
    await vi.advanceTimersByTimeAsync(AI_SCROLL_SETTLE_MS);
    expect(style.overflowY).toBe("auto");
    await vi.advanceTimersByTimeAsync(10_000);
    expect(fit).toHaveBeenCalledTimes(1);

    change({ contentHeight: 410 });
    await answer();
    change({ viewHeight: 410 });
    await vi.advanceTimersByTimeAsync(AI_SCROLL_SETTLE_MS);
    expect(style.overflowY).toBe("hidden");
  });

  it("is on when a fit failed and when the user makes the window too low", async () => {
    const failed = setUp({ contentHeight: 720 });
    failed.change({});
    await failed.answer(false);
    await vi.advanceTimersByTimeAsync(AI_SCROLL_SETTLE_MS);
    expect(failed.style.overflowY).toBe("auto");

    const dragged = setUp();
    dragged.change({});
    await dragged.answer();
    dragged.change({ viewHeight: 320 });
    await vi.advanceTimersByTimeAsync(AI_SCROLL_SETTLE_MS);
    expect(dragged.style.overflowY).toBe("auto");
  });
});

describe("the stop of the fit", () => {
  it("releases all, and a late answer shows and sends nothing", async () => {
    const { answer, attention, change, fit, observed, show, size, style } = setUp();
    expect(observed.size).toBe(2);
    size.reveal();
    change({ contentHeight: 720 });
    size.stop();
    expect(observed.size).toBe(0);
    expect(attention.handler).toBeNull();
    expect(style.overflowY).toBe("");
    await answer();
    await vi.advanceTimersByTimeAsync(10_000);
    expect(fit).toHaveBeenCalledTimes(1);
    expect(show).not.toHaveBeenCalled();
    expect(style.overflowY).toBe("");
  });

  it("sends nothing after a fit that fails late, also when the window came back", async () => {
    const { answer, attention, change, fit, size } = setUp();
    change({ contentHeight: 720 });
    attention.handler?.();
    size.stop();
    await answer(false);
    await vi.advanceTimersByTimeAsync(10_000);
    expect(fit).toHaveBeenCalledTimes(1);
  });

  it("ends the wait for the width", async () => {
    const { change, fit, size } = setUp();
    change({ width: 400 });
    size.stop();
    await vi.advanceTimersByTimeAsync(10_000);
    expect(fit).not.toHaveBeenCalled();
  });
});

describe("isAiContentReady", () => {
  const ready = (change: Partial<McpStatus>): McpStatusView => ({
    phase: "ready",
    status: { running: false, busy: false, ...change } as McpStatus,
  });

  it("waits for the first read of the status", () => {
    expect(isAiContentReady({ phase: "loading", status: null }, { phase: "off" })).toBe(
      false,
    );
    expect(
      isAiContentReady({ phase: "unreadable", status: null }, { phase: "off" }),
    ).toBe(true);
    expect(isAiContentReady(ready({}), { phase: "off" })).toBe(true);
  });

  it("waits for the pairing of a server that runs", () => {
    const running = ready({ running: true });
    expect(isAiContentReady(running, { phase: "off" })).toBe(false);
    expect(isAiContentReady(running, { phase: "loading" })).toBe(false);
    expect(isAiContentReady(running, { phase: "ready" })).toBe(true);
    expect(isAiContentReady(running, { phase: "unavailable" })).toBe(true);
    // The monitor follows no server that changes.
    expect(
      isAiContentReady(ready({ running: true, busy: true }), { phase: "off" }),
    ).toBe(true);
  });
});
