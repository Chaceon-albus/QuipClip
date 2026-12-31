import { describe, expect, it, vi } from "vitest";
import type { EventSubscribe } from "@/lib/ipc";
import type { StartTimer } from "@/lib/timers";
import {
  createMcpStatusMonitor,
  MCP_STATUS_IDLE_MS,
  MCP_STATUS_INTERVAL_MS,
  MCP_STATUS_RETRY_MS,
} from "./statusMonitor";
import type { McpStatus } from "./types";

const OFF: McpStatus = {
  revision: 0,
  running: false,
  url: null,
  busy: false,
  error: null,
};
const on = (revision: number): McpStatus => ({
  revision,
  running: true,
  url: "http://127.0.0.1:49152/mcp",
  busy: false,
  error: null,
});

async function flush(): Promise<void> {
  for (let turn = 0; turn < 10; turn += 1) {
    await Promise.resolve();
  }
}

/**
 * A monitor on fakes. The test answers each read, sends the event and runs the timer. `subscription`
 * is the answer to the subscription, or undefined for one that works.
 */
function createHarness(subscription?: Promise<() => void>) {
  const answers: ((status: McpStatus | null) => void)[] = [];
  const read = vi.fn(
    () =>
      new Promise<McpStatus | null>((resolve) => {
        answers.push(resolve);
      }),
  );
  const page = { hidden: false };
  const unlisten = vi.fn();
  let send: ((payload: unknown) => void) | null = null;
  const subscribe: EventSubscribe = (handler) => {
    send = handler;
    return subscription ?? Promise.resolve(unlisten);
  };
  const attention = new Set<() => void>();
  let timer: { callback: () => void; delayMs: number } | null = null;
  const startTimer: StartTimer = (callback, delayMs) => {
    const started = { callback, delayMs };
    timer = started;
    return () => {
      if (timer === started) {
        timer = null;
      }
    };
  };
  const monitor = createMcpStatusMonitor({
    read,
    subscribe,
    startTimer,
    isPageHidden: () => page.hidden,
    onAttention: (handler) => {
      attention.add(handler);
      return () => {
        attention.delete(handler);
      };
    },
  });
  return {
    monitor,
    read,
    page,
    unlisten,
    /** Answers the oldest read that waits. */
    answer: async (status: McpStatus | null) => {
      answers.shift()?.(status);
      await flush();
    },
    change: async () => {
      send?.(null);
      await flush();
    },
    /** The window gets the focus, or the visibility of its page changes. */
    attend: async () => {
      for (const handler of [...attention]) {
        handler();
      }
      await flush();
    },
    delay: () => timer?.delayMs ?? null,
    elapse: async () => {
      const due = timer;
      timer = null;
      due?.callback();
      await flush();
    },
  };
}

describe("createMcpStatusMonitor", () => {
  it("reads after it listens, and again at each change", async () => {
    const harness = createHarness();
    harness.monitor.start();
    expect(harness.read).not.toHaveBeenCalled();
    expect(harness.monitor.store.getState().phase).toBe("loading");
    await flush();
    await harness.answer(OFF);
    expect(harness.monitor.store.getState()).toEqual({ phase: "ready", status: OFF });

    await harness.change();
    await harness.answer(on(1));
    expect(harness.monitor.store.getState().status).toEqual(on(1));
    expect(harness.read).toHaveBeenCalledTimes(2);
  });

  it("sees a start and a stop with no event, and reads less often while the server is off", async () => {
    const harness = createHarness();
    harness.monitor.start();
    await flush();
    await harness.answer(OFF);
    expect(harness.delay()).toBe(MCP_STATUS_IDLE_MS);

    await harness.elapse();
    await harness.answer(on(1));
    expect(harness.monitor.store.getState().status).toEqual(on(1));
    expect(harness.delay()).toBe(MCP_STATUS_INTERVAL_MS);
    await harness.elapse();
    await harness.answer(on(1));
    expect(harness.delay()).toBe(MCP_STATUS_INTERVAL_MS);

    const stopped: McpStatus = { ...OFF, revision: 2, error: "stopped" };
    await harness.elapse();
    await harness.answer(stopped);
    expect(harness.monitor.store.getState().status).toEqual(stopped);
    expect(harness.delay()).toBe(MCP_STATUS_IDLE_MS);
  });

  it("reads often while a server that is off starts", async () => {
    const harness = createHarness();
    harness.monitor.start();
    await flush();
    await harness.answer({ ...OFF, revision: 1, busy: true });
    expect(harness.delay()).toBe(MCP_STATUS_INTERVAL_MS);
    await harness.elapse();
    await harness.answer(on(2));
    expect(harness.monitor.store.getState().status).toEqual(on(2));
  });

  it("sees a start also when the subscription fails or never answers", async () => {
    const refused = createHarness(Promise.reject(new Error("refused")));
    refused.monitor.start();
    await flush();
    await refused.answer(OFF);
    await refused.elapse();
    await refused.answer(on(1));
    expect(refused.monitor.store.getState().status).toEqual(on(1));

    const silent = createHarness(new Promise(() => {}));
    silent.monitor.start();
    await flush();
    expect(silent.read).not.toHaveBeenCalled();
    await silent.elapse();
    await silent.answer(on(1));
    expect(silent.monitor.store.getState().status).toEqual(on(1));
  });

  it("reads once when the window comes back, and not while its page is hidden", async () => {
    const harness = createHarness();
    const stop = harness.monitor.start();
    await flush();
    await harness.answer(OFF);
    harness.page.hidden = true;
    await harness.attend();
    await harness.elapse();
    expect(harness.read).toHaveBeenCalledTimes(1);
    expect(harness.delay()).toBe(MCP_STATUS_IDLE_MS);

    harness.page.hidden = false;
    // The visibility and the focus.
    await harness.attend();
    await harness.attend();
    await harness.answer(on(1));
    expect(harness.read).toHaveBeenCalledTimes(2);
    expect(harness.monitor.store.getState().status).toEqual(on(1));

    stop();
    await harness.attend();
    expect(harness.read).toHaveBeenCalledTimes(2);
  });

  it("does not read at the interval while the page is hidden", async () => {
    const harness = createHarness();
    harness.monitor.start();
    await flush();
    await harness.answer(on(1));
    harness.page.hidden = true;
    await harness.elapse();
    expect(harness.read).toHaveBeenCalledTimes(1);
    harness.page.hidden = false;
    await harness.elapse();
    expect(harness.read).toHaveBeenCalledTimes(2);
  });

  it("reads once more after a read that was in progress at a change", async () => {
    // Rust can have answered that read before the change.
    const harness = createHarness();
    harness.monitor.start();
    await flush();
    await harness.change();
    await harness.change();
    expect(harness.read).toHaveBeenCalledTimes(1);
    await harness.answer(OFF);
    expect(harness.read).toHaveBeenCalledTimes(2);
    await harness.answer(on(1));
    expect(harness.monitor.store.getState().status).toEqual(on(1));
    expect(harness.read).toHaveBeenCalledTimes(2);
  });

  it("resolves a refresh only after a read that began later", async () => {
    const harness = createHarness();
    harness.monitor.start();
    await flush();
    const done = vi.fn();
    void harness.monitor.refresh().then(done);
    await harness.answer(OFF);
    expect(done).not.toHaveBeenCalled();
    await harness.answer(on(1));
    expect(done).toHaveBeenCalledTimes(1);
  });

  it("ignores a status that is older than the one it has", async () => {
    const harness = createHarness();
    harness.monitor.start();
    await flush();
    harness.monitor.adopt(on(5));
    await harness.answer(OFF);
    expect(harness.monitor.store.getState().status).toEqual(on(5));
    harness.monitor.adopt({ ...OFF, revision: 6 });
    expect(harness.monitor.store.getState().status?.running).toBe(false);
    expect(harness.delay()).toBe(MCP_STATUS_IDLE_MS);
  });

  it("does not change its state for a status with the same revision", () => {
    const harness = createHarness();
    harness.monitor.adopt(on(1));
    const before = harness.monitor.store.getState();
    harness.monitor.adopt(on(1));
    expect(harness.monitor.store.getState()).toBe(before);
  });

  it("says that a read failed, and tries again", async () => {
    const harness = createHarness();
    harness.monitor.start();
    await flush();
    await harness.answer(on(1));
    await harness.change();
    await harness.answer(null);
    expect(harness.monitor.store.getState()).toEqual({
      phase: "unreadable",
      status: null,
    });
    expect(harness.delay()).toBe(MCP_STATUS_RETRY_MS);
    await harness.elapse();
    // The server did not change, so the revision is the same.
    await harness.answer(on(1));
    expect(harness.monitor.store.getState()).toEqual({ phase: "ready", status: on(1) });
  });

  it("stops the listener and the timer, and can start again", async () => {
    const harness = createHarness();
    const stop = harness.monitor.start();
    await flush();
    await harness.answer(on(1));
    stop();
    expect(harness.unlisten).toHaveBeenCalledTimes(1);
    expect(harness.delay()).toBeNull();

    // A read that ends after the stop starts no timer.
    const late = harness.monitor.refresh();
    await harness.answer(on(2));
    await late;
    expect(harness.delay()).toBeNull();

    harness.monitor.start();
    await flush();
    await harness.answer(on(3));
    expect(harness.delay()).toBe(MCP_STATUS_INTERVAL_MS);
  });
});
