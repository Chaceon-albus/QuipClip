import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { createSettleWait, SETTLE_FRAMES, SETTLE_LIMIT_MS } from "./settleWait";

describe("createSettleWait (ADR 108)", () => {
  /** The callbacks that wait for the next animation frame, by their handle. */
  const waiting = new Map<number, FrameRequestCallback>();

  /** Runs one animation frame. */
  const nextFrame = () => {
    const callbacks = [...waiting.values()];
    waiting.clear();
    callbacks.forEach((callback) => callback(0));
  };

  beforeEach(() => {
    let last = 0;
    waiting.clear();
    vi.useFakeTimers();
    vi.stubGlobal("requestAnimationFrame", (callback: FrameRequestCallback) => {
      last += 1;
      waiting.set(last, callback);
      return last;
    });
    vi.stubGlobal("cancelAnimationFrame", (handle: number) => waiting.delete(handle));
  });
  afterEach(() => {
    vi.unstubAllGlobals();
    vi.useRealTimers();
  });

  it("ends behind the second animation frame, one time", () => {
    const onSettled = vi.fn();
    const wait = createSettleWait(onSettled);
    expect(waiting.size).toBe(0);
    expect(wait.runs()).toBe(false);

    wait.start();
    expect(SETTLE_FRAMES).toBe(2);
    nextFrame();
    expect(onSettled).not.toHaveBeenCalled();
    expect(wait.runs()).toBe(true);
    nextFrame();
    expect(onSettled).toHaveBeenCalledTimes(1);
    expect(wait.runs()).toBe(false);

    // Neither the timer nor a later frame ends it again.
    vi.advanceTimersByTime(SETTLE_LIMIT_MS * 10);
    nextFrame();
    expect(onSettled).toHaveBeenCalledTimes(1);
  });

  it.each([0, 1])(
    "ends at the limit in a page that gets %i animation frames",
    (frames) => {
      const onSettled = vi.fn();
      const wait = createSettleWait(onSettled);
      wait.start();
      for (let frame = 0; frame < frames; frame++) {
        nextFrame();
      }
      vi.advanceTimersByTime(SETTLE_LIMIT_MS - 1);
      expect(onSettled).not.toHaveBeenCalled();
      vi.advanceTimersByTime(1);
      expect(onSettled).toHaveBeenCalledTimes(1);
      expect(wait.runs()).toBe(false);

      // The page is visible again.
      nextFrame();
      nextFrame();
      expect(onSettled).toHaveBeenCalledTimes(1);
    },
  );

  it("calls nothing after a cancel, which tells whether the wait ran", () => {
    const onSettled = vi.fn();
    const wait = createSettleWait(onSettled);
    expect(wait.cancel()).toBe(false);
    wait.start();
    nextFrame();
    expect(wait.cancel()).toBe(true);
    expect(wait.cancel()).toBe(false);
    expect(wait.runs()).toBe(false);
    nextFrame();
    nextFrame();
    vi.advanceTimersByTime(SETTLE_LIMIT_MS * 10);
    expect(onSettled).not.toHaveBeenCalled();
  });

  it("waits the whole time again when it starts again", () => {
    const onSettled = vi.fn();
    const wait = createSettleWait(onSettled);
    wait.start();
    nextFrame();
    vi.advanceTimersByTime(SETTLE_LIMIT_MS - 1);
    wait.start();
    nextFrame();
    vi.advanceTimersByTime(SETTLE_LIMIT_MS - 1);
    expect(onSettled).not.toHaveBeenCalled();
    nextFrame();
    expect(onSettled).toHaveBeenCalledTimes(1);
  });

  it("can start again from its own end", () => {
    const onSettled = vi.fn();
    const wait = createSettleWait(() => {
      onSettled();
      if (onSettled.mock.calls.length === 1) {
        wait.start();
      }
    });
    wait.start();
    nextFrame();
    nextFrame();
    expect(onSettled).toHaveBeenCalledTimes(1);
    expect(wait.runs()).toBe(true);
    nextFrame();
    nextFrame();
    expect(onSettled).toHaveBeenCalledTimes(2);
    expect(wait.runs()).toBe(false);
  });
});
