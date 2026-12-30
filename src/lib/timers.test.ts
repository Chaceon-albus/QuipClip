import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import {
  createRetryTimer,
  FIRST_RETRY_MS,
  LAST_RETRY_MS,
  withDeadline,
} from "./timers";

beforeEach(() => {
  vi.useFakeTimers();
});

afterEach(() => {
  vi.useRealTimers();
});

describe("createRetryTimer", () => {
  it("runs the step again, and doubles the delay after each failure up to the longest one", () => {
    const delays: number[] = [];
    let failedAt = Date.now();
    const timer = createRetryTimer(() => {
      delays.push(Date.now() - failedAt);
      failedAt = Date.now();
      timer.again();
    });
    timer.again();
    vi.advanceTimersByTime(150_000);
    expect(delays.slice(0, 7)).toEqual([
      FIRST_RETRY_MS,
      2_000,
      4_000,
      8_000,
      16_000,
      LAST_RETRY_MS,
      LAST_RETRY_MS,
    ]);
    timer.reset();
  });

  it("has one run that waits at most", () => {
    const run = vi.fn();
    const timer = createRetryTimer(run);
    timer.again();
    timer.again();
    vi.advanceTimersByTime(LAST_RETRY_MS);
    expect(run).toHaveBeenCalledTimes(1);
  });

  it("stops the run that waits at a reset, and starts with the first delay again", () => {
    const run = vi.fn();
    const timer = createRetryTimer(run);
    timer.again();
    vi.advanceTimersByTime(FIRST_RETRY_MS);
    timer.again();
    timer.reset();
    vi.advanceTimersByTime(LAST_RETRY_MS);
    expect(run).toHaveBeenCalledTimes(1);
    timer.again();
    vi.advanceTimersByTime(FIRST_RETRY_MS);
    expect(run).toHaveBeenCalledTimes(2);
  });
});

describe("withDeadline", () => {
  const late = () => "late";

  it("settles as the promise does before the limit, and stops its timer", async () => {
    await expect(withDeadline(Promise.resolve("value"), 100, late)).resolves.toBe(
      "value",
    );
    await expect(
      withDeadline(Promise.reject(new Error("broken")), 100, late),
    ).rejects.toThrow("broken");
    await Promise.resolve();
    expect(vi.getTimerCount()).toBe(0);
  });

  it("gives the late value at the limit, and ignores the promise after it", async () => {
    let end: (value: string) => void = () => undefined;
    const result = withDeadline(
      new Promise<string>((resolve) => {
        end = resolve;
      }),
      100,
      late,
    );
    vi.advanceTimersByTime(100);
    end("value");
    await expect(result).resolves.toBe("late");
  });
});
