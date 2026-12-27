import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { createFirstPictureWait, FIRST_CALLBACK_WAIT_MS } from "./firstPictureWait";

describe("createFirstPictureWait (ADR 107)", () => {
  beforeEach(() => {
    vi.useFakeTimers();
  });
  afterEach(() => {
    vi.useRealTimers();
  });

  it("holds the seeked in front of the first frame callback, which gives it to the store", () => {
    const onLost = vi.fn();
    const wait = createFirstPictureWait(onLost);

    expect(wait.holdsSeeked()).toBe(true);
    expect(wait.endsAtFrame()).toBe(true);

    // Later events go their usual way.
    expect(wait.holdsSeeked()).toBe(false);
    expect(wait.endsAtFrame()).toBe(false);
    vi.advanceTimersByTime(FIRST_CALLBACK_WAIT_MS * 10);
    expect(onLost).not.toHaveBeenCalled();
  });

  it("holds nothing when the frame callback comes first", () => {
    const wait = createFirstPictureWait(vi.fn());
    expect(wait.endsAtFrame()).toBe(false);
    expect(wait.holdsSeeked()).toBe(false);
  });

  it("reports the loss of the callback behind each seeked until one comes", () => {
    const onLost = vi.fn();
    const wait = createFirstPictureWait(onLost);
    vi.advanceTimersByTime(FIRST_CALLBACK_WAIT_MS * 10);
    expect(onLost).not.toHaveBeenCalled();

    wait.holdsSeeked();
    vi.advanceTimersByTime(FIRST_CALLBACK_WAIT_MS - 1);
    expect(onLost).not.toHaveBeenCalled();
    vi.advanceTimersByTime(1);
    expect(onLost).toHaveBeenCalledTimes(1);

    expect(wait.holdsSeeked()).toBe(true);
    vi.advanceTimersByTime(FIRST_CALLBACK_WAIT_MS);
    expect(onLost).toHaveBeenCalledTimes(2);
    // The store has that seeked, so the frame callback does not give it again.
    expect(wait.endsAtFrame()).toBe(false);
  });

  it("counts from the last seeked", () => {
    const onLost = vi.fn();
    const wait = createFirstPictureWait(onLost);
    wait.holdsSeeked();
    vi.advanceTimersByTime(FIRST_CALLBACK_WAIT_MS - 1);
    wait.holdsSeeked();
    vi.advanceTimersByTime(FIRST_CALLBACK_WAIT_MS - 1);
    expect(onLost).not.toHaveBeenCalled();
    vi.advanceTimersByTime(1);
    expect(onLost).toHaveBeenCalledTimes(1);
  });

  it("reports nothing after its end, which tells whether a seeked waited", () => {
    const onLost = vi.fn();
    const wait = createFirstPictureWait(onLost);
    wait.holdsSeeked();
    expect(wait.cancel()).toBe(true);
    expect(wait.cancel()).toBe(false);
    vi.advanceTimersByTime(FIRST_CALLBACK_WAIT_MS * 10);
    expect(onLost).not.toHaveBeenCalled();
    expect(createFirstPictureWait(onLost).cancel()).toBe(false);
  });
});
