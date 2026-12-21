import { describe, expect, it, vi } from "vitest";
import {
  createSpeechStatusRefresh,
  SPEECH_STATUS_READ_INTERVAL_MS,
} from "./speechStatusRefresh";

function deferred() {
  let resolve!: () => void;
  let reject!: (error: unknown) => void;
  const promise = new Promise<void>((res, rej) => {
    resolve = res;
    reject = rej;
  });
  return { promise, resolve, reject };
}

/** Lets the promise callbacks that are queued now run. */
async function settle(): Promise<void> {
  for (let i = 0; i < 5; i++) {
    await Promise.resolve();
  }
}

/** A controller with a clock, reads and timers that the test moves. */
function setup(visible: boolean) {
  let time = 10_000;
  const reads: ReturnType<typeof deferred>[] = [];
  const read = vi.fn(() => {
    const next = deferred();
    reads.push(next);
    return next.promise;
  });
  const timers: { at: number; run: () => void; stopped: boolean }[] = [];
  const schedule = vi.fn((run: () => void, ms: number) => {
    const timer = { at: time + ms, run, stopped: false };
    timers.push(timer);
    return () => {
      timer.stopped = true;
    };
  });
  const refresh = createSpeechStatusRefresh({
    read,
    visible,
    now: () => time,
    schedule,
  });
  /** Moves the clock, and runs no timer. */
  const advance = (ms: number) => {
    time += ms;
  };
  /** Runs each timer that is due. */
  const runDue = () => {
    for (const timer of timers.splice(0)) {
      if (timer.stopped) {
        continue;
      }
      if (timer.at <= time) {
        timer.run();
      } else {
        timers.push(timer);
      }
    }
  };
  /** Moves the clock, and runs each timer that is due. */
  const tick = (ms: number) => {
    advance(ms);
    runDue();
  };
  /** Ends each read in flight, and moves the clock past the interval. */
  const later = async () => {
    for (const pending of reads) {
      pending.resolve();
    }
    await settle();
    tick(SPEECH_STATUS_READ_INTERVAL_MS);
  };
  /** The timers that wait and are not stopped. */
  const waiting = () => timers.filter((timer) => !timer.stopped).length;
  return { refresh, read, reads, later, tick, advance, runDue, schedule, waiting };
}

describe("createSpeechStatusRefresh", () => {
  it("reads when the tab becomes visible, and not when it stays visible or hides", async () => {
    const { refresh, read, later } = setup(false);
    refresh.setVisible(true);
    expect(read).toHaveBeenCalledTimes(1);
    await later();
    refresh.setVisible(true);
    refresh.setVisible(false);
    expect(read).toHaveBeenCalledTimes(1);
    refresh.setVisible(true);
    expect(read).toHaveBeenCalledTimes(2);
  });

  it("asks no read for the tab that is visible when the page loads", () => {
    const { refresh, read } = setup(true);
    refresh.setVisible(true);
    expect(read).not.toHaveBeenCalled();
  });

  it("reads when the window gets the focus back while the tab is visible", async () => {
    const { refresh, read, later } = setup(true);
    // The first focus of the window follows no blur.
    refresh.focus();
    expect(read).not.toHaveBeenCalled();
    refresh.blur();
    refresh.focus();
    expect(read).toHaveBeenCalledTimes(1);
    await later();
    // A second focus with no blur between.
    refresh.focus();
    expect(read).toHaveBeenCalledTimes(1);
    refresh.blur();
    refresh.focus();
    expect(read).toHaveBeenCalledTimes(2);
  });

  it("asks no read for a focus while the tab is hidden", async () => {
    const { refresh, read, later } = setup(false);
    refresh.blur();
    refresh.focus();
    expect(read).not.toHaveBeenCalled();
    await later();
    // The focus that the hidden tab heard does not count when the tab shows later.
    refresh.focus();
    expect(read).not.toHaveBeenCalled();
    refresh.setVisible(true);
    expect(read).toHaveBeenCalledTimes(1);
  });

  it("reads once more after the read in flight for a focus that came during it", async () => {
    // Rust can have read the old state for the read in flight.
    const { refresh, read, reads, tick } = setup(false);
    refresh.blur();
    refresh.setVisible(true);
    refresh.focus();
    expect(read).toHaveBeenCalledTimes(1);
    tick(SPEECH_STATUS_READ_INTERVAL_MS);
    expect(read).toHaveBeenCalledTimes(1);
    // The read ends after the interval: the kept reason reads at once.
    reads[0].resolve();
    await settle();
    expect(read).toHaveBeenCalledTimes(2);
    reads[1].resolve();
    await settle();
    tick(SPEECH_STATUS_READ_INTERVAL_MS);
    expect(read).toHaveBeenCalledTimes(2);
  });

  it("reads after the interval when a read ended early and a focus came during it", async () => {
    const { refresh, read, reads, tick } = setup(true);
    refresh.blur();
    refresh.focus();
    refresh.blur();
    refresh.focus();
    expect(read).toHaveBeenCalledTimes(1);
    tick(100);
    reads[0].resolve();
    await settle();
    expect(read).toHaveBeenCalledTimes(1);
    tick(SPEECH_STATUS_READ_INTERVAL_MS - 101);
    expect(read).toHaveBeenCalledTimes(1);
    tick(1);
    expect(read).toHaveBeenCalledTimes(2);
  });

  it("reads after the interval when the user returns to the tab within it", async () => {
    // The tab read the state, the user left it, and another copy of QuipClip installed the model.
    const { refresh, read, reads, tick, schedule } = setup(false);
    refresh.setVisible(true);
    reads[0].resolve();
    await settle();
    tick(100);
    refresh.setVisible(false);
    refresh.setVisible(true);
    expect(read).toHaveBeenCalledTimes(1);
    expect(schedule).toHaveBeenCalledWith(
      expect.any(Function),
      SPEECH_STATUS_READ_INTERVAL_MS - 100,
    );
    tick(SPEECH_STATUS_READ_INTERVAL_MS - 100);
    expect(read).toHaveBeenCalledTimes(2);
  });

  it("gives many reasons one read, and asks for one timer", async () => {
    const { refresh, read, reads, tick, schedule } = setup(true);
    refresh.blur();
    refresh.focus();
    reads[0].resolve();
    await settle();
    for (let i = 0; i < 3; i++) {
      refresh.blur();
      refresh.focus();
      refresh.setVisible(false);
      refresh.setVisible(true);
    }
    expect(schedule).toHaveBeenCalledTimes(1);
    tick(SPEECH_STATUS_READ_INTERVAL_MS);
    expect(read).toHaveBeenCalledTimes(2);
    tick(SPEECH_STATUS_READ_INTERVAL_MS);
    expect(read).toHaveBeenCalledTimes(2);
  });

  it("leaves the timer nothing to do after a reason read when the interval ended", async () => {
    const { refresh, read, reads, advance, runDue } = setup(true);
    refresh.blur();
    refresh.focus();
    reads[0].resolve();
    await settle();
    refresh.blur();
    refresh.focus();
    // The interval ends, and a focus comes before the timer runs: it reads at once.
    advance(SPEECH_STATUS_READ_INTERVAL_MS);
    refresh.blur();
    refresh.focus();
    expect(read).toHaveBeenCalledTimes(2);
    // That read serves the kept reason too, so the timer asks for no read after it.
    runDue();
    reads[1].resolve();
    await settle();
    advance(SPEECH_STATUS_READ_INTERVAL_MS);
    runDue();
    expect(read).toHaveBeenCalledTimes(2);
  });

  it("drops the kept reason when the tab hides before the read can start", async () => {
    const { refresh, read, reads, tick } = setup(true);
    refresh.blur();
    refresh.focus();
    refresh.blur();
    refresh.focus();
    refresh.setVisible(false);
    reads[0].resolve();
    await settle();
    tick(SPEECH_STATUS_READ_INTERVAL_MS);
    expect(read).toHaveBeenCalledTimes(1);
    // A reason kept within the interval is dropped when the tab hides, too.
    refresh.setVisible(true);
    expect(read).toHaveBeenCalledTimes(2);
    reads[1].resolve();
    await settle();
    refresh.blur();
    refresh.focus();
    refresh.setVisible(false);
    tick(SPEECH_STATUS_READ_INTERVAL_MS);
    expect(read).toHaveBeenCalledTimes(2);
  });

  it("starts no read while one is in flight, even after the interval", async () => {
    const { refresh, read, reads, tick } = setup(false);
    refresh.setVisible(true);
    tick(SPEECH_STATUS_READ_INTERVAL_MS * 4);
    refresh.blur();
    refresh.focus();
    refresh.blur();
    refresh.focus();
    expect(read).toHaveBeenCalledTimes(1);
    reads[0].resolve();
    await settle();
    expect(read).toHaveBeenCalledTimes(2);
  });

  it("reads again after a read that failed, also for a reason kept during it", async () => {
    const { refresh, read, reads, tick } = setup(false);
    refresh.setVisible(true);
    refresh.blur();
    refresh.focus();
    reads[0].reject(new Error("the read failed"));
    await settle();
    tick(SPEECH_STATUS_READ_INTERVAL_MS);
    expect(read).toHaveBeenCalledTimes(2);
  });

  it("goes on after a read that throws when it starts", () => {
    let time = 0;
    const read = vi.fn((): Promise<unknown> => {
      throw new Error("no read");
    });
    const refresh = createSpeechStatusRefresh({
      read,
      visible: false,
      now: () => time,
      schedule: () => () => undefined,
    });
    refresh.setVisible(true);
    time += SPEECH_STATUS_READ_INTERVAL_MS;
    refresh.setVisible(false);
    refresh.setVisible(true);
    expect(read).toHaveBeenCalledTimes(2);
  });

  it("stops the timer when the tab unmounts, and works again after it", async () => {
    const { refresh, read, reads, tick, waiting } = setup(true);
    refresh.blur();
    refresh.focus();
    reads[0].resolve();
    await settle();
    refresh.blur();
    refresh.focus();
    expect(waiting()).toBe(1);
    refresh.dispose();
    expect(waiting()).toBe(0);
    tick(SPEECH_STATUS_READ_INTERVAL_MS);
    expect(read).toHaveBeenCalledTimes(1);
    // StrictMode mounts the effects again with the same controller.
    refresh.blur();
    refresh.focus();
    expect(read).toHaveBeenCalledTimes(2);
    // A reason kept during a read is forgotten, so the end of that read reads nothing.
    refresh.blur();
    refresh.focus();
    refresh.dispose();
    reads[1].resolve();
    await settle();
    tick(SPEECH_STATUS_READ_INTERVAL_MS);
    expect(read).toHaveBeenCalledTimes(2);
  });

  it("measures the interval with performance.now, so a clock set back changes nothing", async () => {
    let wall = 1_800_000_000_000;
    let monotonic = 1_000;
    const dateNow = vi.spyOn(Date, "now").mockImplementation(() => wall);
    const performanceNow = vi
      .spyOn(performance, "now")
      .mockImplementation(() => monotonic);
    try {
      const waits: number[] = [];
      const reads: ReturnType<typeof deferred>[] = [];
      const read = vi.fn(() => {
        const next = deferred();
        reads.push(next);
        return next.promise;
      });
      const refresh = createSpeechStatusRefresh({
        read,
        visible: true,
        schedule: (_run, ms) => {
          waits.push(ms);
          return () => undefined;
        },
      });
      refresh.blur();
      refresh.focus();
      expect(read).toHaveBeenCalledTimes(1);
      reads[0].resolve();
      await settle();
      // The system clock goes back one hour, and 100 ms pass.
      wall -= 3_600_000;
      monotonic += 100;
      refresh.blur();
      refresh.focus();
      expect(waits).toEqual([SPEECH_STATUS_READ_INTERVAL_MS - 100]);
      monotonic += SPEECH_STATUS_READ_INTERVAL_MS;
      refresh.blur();
      refresh.focus();
      expect(read).toHaveBeenCalledTimes(2);
    } finally {
      dateNow.mockRestore();
      performanceNow.mockRestore();
    }
  });

  it("uses a real timer by default", async () => {
    vi.useFakeTimers();
    try {
      vi.setSystemTime(50_000);
      const read = vi.fn(() => Promise.resolve(null));
      const refresh = createSpeechStatusRefresh({ read, visible: true });
      refresh.blur();
      refresh.focus();
      await settle();
      refresh.blur();
      refresh.focus();
      expect(read).toHaveBeenCalledTimes(1);
      await vi.advanceTimersByTimeAsync(SPEECH_STATUS_READ_INTERVAL_MS);
      expect(read).toHaveBeenCalledTimes(2);
    } finally {
      vi.useRealTimers();
    }
  });
});
