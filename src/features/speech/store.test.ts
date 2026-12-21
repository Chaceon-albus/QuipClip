import { describe, expect, it, vi } from "vitest";
import type { EventSubscribe } from "@/lib/ipc";
import { effectiveSpeechEngine } from "./effectiveEngine";
import { createSpeechEngineStore, startSpeechEngineSync } from "./store";
import { SpeechStatusError, type SpeechEngineStatus } from "./types";

function status(model: "missing" | "available", apple = false): SpeechEngineStatus {
  return {
    appleSpeech: apple
      ? {
          available: true,
          locales: [
            { language: "zh", locale: "zh-CN", supported: true, installed: true },
            { language: "en", locale: "en-US", supported: true, installed: true },
            { language: "ja", locale: "ja-JP", supported: true, installed: false },
          ],
        }
      : { available: false, reason: "probeFailed", locales: [] },
    funAsrNano: { model },
  };
}

/** A read whose answer the test gives, so a test can order two reads. */
function deferredReads() {
  const calls: {
    refresh: boolean;
    resolve: (value: SpeechEngineStatus) => void;
    reject: (error: unknown) => void;
  }[] = [];
  const read = (refresh: boolean) =>
    new Promise<SpeechEngineStatus>((resolve, reject) => {
      calls.push({ refresh, resolve, reject });
    });
  return { calls, read };
}

/** A fake of the event: the test sends a payload to each listener. */
function createEvent() {
  const handlers = new Set<(payload: unknown) => void>();
  const subscribe: EventSubscribe = (handler) => {
    handlers.add(handler);
    return Promise.resolve(() => {
      handlers.delete(handler);
    });
  };
  return {
    subscribe,
    send: (payload: unknown) => {
      for (const handler of handlers) {
        handler(payload);
      }
    },
    count: () => handlers.size,
  };
}

async function flushPromises(): Promise<void> {
  for (let i = 0; i < 5; i++) {
    await Promise.resolve();
  }
}

describe("the store of the speech engines", () => {
  it("starts idle, loads with no refresh, and keeps the answer", async () => {
    const read = vi.fn().mockResolvedValue(status("available"));
    const store = createSpeechEngineStore({ speechEngineStatus: read });
    expect(store.getState()).toMatchObject({
      status: null,
      phase: "idle",
      error: null,
      refreshing: false,
    });
    const loading = store.getState().load();
    expect(store.getState().phase).toBe("loading");
    expect(store.getState().refreshing).toBe(false);
    expect(await loading).toEqual(status("available"));
    expect(read).toHaveBeenCalledWith(false);
    expect(store.getState()).toMatchObject({
      status: status("available"),
      phase: "ready",
      error: null,
    });
  });

  it("asks for a probe with refresh, and shows it while it runs", async () => {
    const reads = deferredReads();
    const store = createSpeechEngineStore({ speechEngineStatus: reads.read });
    const refreshed = store.getState().refresh();
    expect(store.getState().refreshing).toBe(true);
    await flushPromises();
    expect(reads.calls.map((call) => call.refresh)).toEqual([true]);
    reads.calls[0].resolve(status("missing", true));
    expect(await refreshed).toEqual(status("missing", true));
    expect(store.getState().refreshing).toBe(false);
    expect(store.getState().status).toEqual(status("missing", true));
  });

  it("never lets an earlier read replace the answer of a later refresh", async () => {
    // A read without refresh gives the old failure of the probe, and stalls. A refresh then
    // finds Apple Speech.
    const reads = deferredReads();
    const store = createSpeechEngineStore({ speechEngineStatus: reads.read });
    const loaded = store.getState().load();
    const refreshed = store.getState().refresh();
    await flushPromises();
    const inFlightAtFirst = reads.calls.length;
    // The order of the defect: the refresh answers first, and the load last.
    reads.calls.find((call) => call.refresh)?.resolve(status("missing", true));
    reads.calls.find((call) => !call.refresh)?.resolve(status("missing"));
    await loaded;
    await flushPromises();
    reads.calls.find((call) => call.refresh)?.resolve(status("missing", true));
    await refreshed;

    expect(store.getState().status).toEqual(status("missing", true));
    expect(effectiveSpeechEngine("appleSpeech", store.getState().status)).toBe(
      "appleSpeech",
    );
    // One read at a time: the refresh started when the load ended.
    expect(inFlightAtFirst).toBe(1);
    expect(reads.calls.map((call) => call.refresh)).toEqual([false, true]);
  });

  it("applies the answers in the order of the reads when the earlier read ends first", async () => {
    const reads = deferredReads();
    const store = createSpeechEngineStore({ speechEngineStatus: reads.read });
    const loaded = store.getState().load();
    const refreshed = store.getState().refresh();
    await flushPromises();
    reads.calls[0].resolve(status("missing"));
    await loaded;
    expect(store.getState().status).toEqual(status("missing"));
    expect(store.getState().refreshing).toBe(true);
    await flushPromises();
    reads.calls[1].resolve(status("missing", true));
    await refreshed;
    expect(store.getState().status).toEqual(status("missing", true));
    expect(store.getState().refreshing).toBe(false);
  });

  it("keeps refreshing true until the last refresh ends", async () => {
    const reads = deferredReads();
    const store = createSpeechEngineStore({ speechEngineStatus: reads.read });
    const first = store.getState().refresh();
    const second = store.getState().refresh();
    await flushPromises();
    reads.calls[0].resolve(status("missing"));
    await first;
    expect(store.getState().refreshing).toBe(true);
    await flushPromises();
    reads.calls[1].reject({ code: "commandExecutionFailed" });
    expect(await second).toBeNull();
    expect(store.getState().refreshing).toBe(false);
  });

  it("sends a read that a listener asks for after the read that it hears of", async () => {
    const read = vi.fn().mockResolvedValue(status("available"));
    const store = createSpeechEngineStore({ speechEngineStatus: read });
    let asked = false;
    let refreshed: Promise<unknown> = Promise.resolve();
    store.subscribe(() => {
      if (!asked) {
        asked = true;
        refreshed = store.getState().refresh();
      }
    });
    await store.getState().load();
    await refreshed;
    expect(read.mock.calls).toEqual([[false], [true]]);
  });

  it("ends a refresh whose notification a listener broke", async () => {
    const read = vi.fn().mockResolvedValue(status("available"));
    const store = createSpeechEngineStore({ speechEngineStatus: read });
    let thrown = false;
    store.subscribe(() => {
      if (!thrown) {
        thrown = true;
        throw new Error("a listener failed");
      }
    });
    expect(() => store.getState().refresh()).toThrow("a listener failed");
    expect(store.getState().refreshing).toBe(true);
    await vi.waitFor(() => {
      expect(store.getState().refreshing).toBe(false);
    });
    expect(read.mock.calls).toEqual([[true]]);
    expect(store.getState().phase).toBe("ready");
  });

  it("sends the next read after a read that failed", async () => {
    const read = vi
      .fn()
      .mockRejectedValueOnce({ code: "commandExecutionFailed" })
      .mockResolvedValueOnce(status("available"));
    const store = createSpeechEngineStore({ speechEngineStatus: read });
    const failed = store.getState().load();
    const loaded = store.getState().load();
    expect(await failed).toBeNull();
    expect(await loaded).toEqual(status("available"));
    expect(store.getState()).toMatchObject({
      status: status("available"),
      phase: "ready",
    });
  });

  it("keeps the last answer when a read fails", async () => {
    const read = vi
      .fn()
      .mockResolvedValueOnce(status("available"))
      .mockRejectedValueOnce({ code: "commandExecutionFailed", detail: "join" });
    const store = createSpeechEngineStore({ speechEngineStatus: read });
    await store.getState().load();
    expect(await store.getState().load()).toBeNull();
    const state = store.getState();
    expect(state.phase).toBe("error");
    expect(state.status).toEqual(status("available"));
    expect(state.error).toBeInstanceOf(SpeechStatusError);
    expect(state.error?.code).toBe("commandExecutionFailed");
  });

  it("is unsupported on a target that Rust refuses", async () => {
    const read = vi.fn().mockRejectedValue({ code: "unsupportedTarget" });
    const store = createSpeechEngineStore({ speechEngineStatus: read });
    expect(await store.getState().load()).toBeNull();
    expect(store.getState()).toMatchObject({ status: null, phase: "unsupported" });
    expect(store.getState().error?.code).toBe("unsupportedTarget");
  });

  it("numbers the reads in the order of the requests, and keeps the number of the state", async () => {
    const reads = deferredReads();
    const store = createSpeechEngineStore({ speechEngineStatus: reads.read });
    expect(store.getState()).toMatchObject({ statusRead: 0, requestedReads: 0 });
    const first = store.getState().load();
    const second = store.getState().refresh();
    const third = store.getState().load();
    // Each read gets its number when it is asked, before it is sent.
    expect(store.getState()).toMatchObject({ statusRead: 0, requestedReads: 3 });
    await flushPromises();
    reads.calls[0].resolve(status("missing"));
    await first;
    expect(store.getState()).toMatchObject({
      status: status("missing"),
      statusRead: 1,
      requestedReads: 3,
    });
    await flushPromises();
    // A read that fails keeps the state and its number.
    reads.calls[1].reject({ code: "commandExecutionFailed" });
    await second;
    expect(store.getState()).toMatchObject({
      status: status("missing"),
      statusRead: 1,
    });
    await flushPromises();
    reads.calls[2].resolve(status("available"));
    await third;
    expect(store.getState()).toMatchObject({
      status: status("available"),
      statusRead: 3,
      requestedReads: 3,
    });
  });

  it("gives the number of the read that found no speech recognition", async () => {
    const read = vi
      .fn()
      .mockResolvedValueOnce(status("missing"))
      .mockRejectedValueOnce({ code: "unsupportedTarget" });
    const store = createSpeechEngineStore({ speechEngineStatus: read });
    await store.getState().load();
    await store.getState().load();
    expect(store.getState()).toMatchObject({
      status: null,
      statusRead: 2,
      phase: "unsupported",
    });
  });

  it("is ready again after an answer that follows a failure", async () => {
    const read = vi
      .fn()
      .mockRejectedValueOnce("Command speech_engine_status not allowed")
      .mockResolvedValueOnce(status("missing"));
    const store = createSpeechEngineStore({ speechEngineStatus: read });
    await store.getState().load();
    expect(store.getState().phase).toBe("error");
    expect(store.getState().error?.code).toBe("unknown");
    await store.getState().refresh();
    expect(store.getState()).toMatchObject({
      status: status("missing"),
      phase: "ready",
      error: null,
    });
  });
});

describe("startSpeechEngineSync", () => {
  it("reads at the start and again on speech:engines-changed, with no refresh", async () => {
    const read = vi
      .fn()
      .mockResolvedValueOnce(status("missing"))
      .mockResolvedValueOnce(status("available"));
    const store = createSpeechEngineStore({ speechEngineStatus: read });
    const event = createEvent();
    const stop = startSpeechEngineSync({ store, subscribe: event.subscribe });
    await flushPromises();
    expect(read.mock.calls).toEqual([[false]]);
    expect(store.getState().status).toEqual(status("missing"));

    // The payload of the event is null.
    event.send(null);
    await flushPromises();
    expect(read.mock.calls).toEqual([[false], [false]]);
    expect(store.getState().status).toEqual(status("available"));

    stop();
    expect(event.count()).toBe(0);
    event.send(null);
    await flushPromises();
    expect(read).toHaveBeenCalledTimes(2);
  });

  it("keeps a refresh and the read of an event that comes during it", async () => {
    // The model is installed while a refresh runs. The read of the event must not be lost, and
    // the answer of the refresh, which has the old model state, must not replace it.
    const reads = deferredReads();
    const store = createSpeechEngineStore({ speechEngineStatus: reads.read });
    const event = createEvent();
    const stop = startSpeechEngineSync({ store, subscribe: event.subscribe });
    await flushPromises();
    reads.calls[0].resolve(status("missing"));
    await flushPromises();

    const refreshed = store.getState().refresh();
    await flushPromises();
    event.send(null);
    await flushPromises();
    expect(store.getState().refreshing).toBe(true);
    // The order of the defect: the read of the event answers first, and the refresh last.
    reads.calls
      .slice(1)
      .find((call) => !call.refresh)
      ?.resolve(status("available", true));
    reads.calls.find((call) => call.refresh)?.resolve(status("missing", true));
    await refreshed;
    await flushPromises();
    reads.calls
      .slice(1)
      .find((call) => !call.refresh)
      ?.resolve(status("available", true));
    await flushPromises();

    expect(store.getState().status).toEqual(status("available", true));
    expect(store.getState().refreshing).toBe(false);
    expect(reads.calls.map((call) => call.refresh)).toEqual([false, true, false]);
    stop();
  });

  it("still reads once when the event cannot be heard", async () => {
    const read = vi.fn().mockResolvedValue(status("missing"));
    const store = createSpeechEngineStore({ speechEngineStatus: read });
    const stop = startSpeechEngineSync({
      store,
      subscribe: () => Promise.reject(new Error("listen refused")),
    });
    await flushPromises();
    expect(read).toHaveBeenCalledTimes(1);
    expect(store.getState().phase).toBe("ready");
    stop();
  });
});
