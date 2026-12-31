import { describe, expect, it, vi } from "vitest";
import {
  createMcpPairingMonitor,
  MCP_ANSWER_WAIT_MS,
  MCP_CODE_CHECK_MS,
  MCP_DISCONNECT_WAIT_MS,
  MCP_PAIRING_INTERVAL_MS,
  MCP_PAIRING_OFF,
} from "./pairingMonitor";
import { MCP_STATUS_RETRY_MS } from "./statusMonitor";
import type { McpPairing } from "./types";

const FIRST_CODE = "QC-K7MX-8256-3941";
const NEXT_CODE = "QC-K7MX-0000-0001";
const CODEX = { id: "a1", client: "Codex", connectedAtMs: 1_000 };
const CURSOR = { id: "b2", client: "Cursor", connectedAtMs: 2_000 };

const pairingOf = (change: Partial<McpPairing> = {}): McpPairing => ({
  code: FIRST_CODE,
  remainingMs: 120_000,
  connections: [],
  ...change,
});

/** Lets each promise that can settle do so. */
const settle = () =>
  new Promise<void>((resolve) => {
    setTimeout(resolve, 0);
  });

/** An answer that arrives when the test calls `answer`. */
function defer<T>() {
  let answer: (value: T) => void = () => {};
  const promise = new Promise<T>((resolve) => {
    answer = resolve;
  });
  return {
    promise,
    answer: (value: T) => {
      answer(value);
    },
  };
}

function createHarness() {
  const rust = { pairing: pairingOf() as McpPairing | null };
  const page = { isHidden: false, attend: null as (() => void) | null };
  const clock = { nowMs: 0 };
  const timers = new Set<{ callback: () => void; delayMs: number; dueMs: number }>();
  const read = vi.fn(() => Promise.resolve(rust.pairing));
  const refresh = vi.fn((): Promise<McpPairing | null> => {
    rust.pairing = pairingOf({ code: NEXT_CODE });
    return Promise.resolve(rust.pairing);
  });
  const revoke = vi.fn((_id: string): Promise<boolean | null> => Promise.resolve(true));
  const monitor = createMcpPairingMonitor({
    read,
    refresh,
    revoke,
    now: () => clock.nowMs,
    isPageHidden: () => page.isHidden,
    onAttention: (handler) => {
      page.attend = handler;
      return () => {
        page.attend = null;
      };
    },
    startTimer: (callback, delayMs) => {
      const own = { callback, delayMs, dueMs: clock.nowMs + delayMs };
      timers.add(own);
      return () => {
        timers.delete(own);
      };
    },
  });
  return {
    monitor,
    rust,
    page,
    read,
    refresh,
    revoke,
    state: () => monitor.store.getState(),
    delay: () => [...timers][0]?.delayMs ?? null,
    /** Moves the clock, runs each timer that is due and lets the answers arrive. */
    tick: async (passedMs = MCP_PAIRING_INTERVAL_MS) => {
      clock.nowMs += passedMs;
      for (const own of [...timers]) {
        if (own.dueMs <= clock.nowMs) {
          timers.delete(own);
          own.callback();
        }
      }
      await settle();
    },
    pass: (passedMs: number) => {
      clock.nowMs += passedMs;
    },
  };
}

describe("the reads", () => {
  it("follow a server from its start to its end, and none before", async () => {
    const harness = createHarness();
    expect(harness.delay()).toBeNull();
    harness.monitor.follow(3);
    expect(harness.state().phase).toBe("loading");
    await settle();
    expect(harness.state()).toMatchObject({ phase: "ready", code: FIRST_CODE });

    harness.rust.pairing = pairingOf({ remainingMs: 119_000, connections: [CODEX] });
    await harness.tick();
    expect(harness.state()).toMatchObject({
      remainingMs: 119_000,
      connections: [CODEX],
    });

    harness.monitor.follow(null);
    expect(harness.state()).toEqual(MCP_PAIRING_OFF);
    expect(harness.delay()).toBeNull();
    expect(harness.page.attend).toBeNull();
  });

  it("never make a new code after the use or the end of the old one", async () => {
    const harness = createHarness();
    harness.monitor.follow(3);
    await settle();
    harness.rust.pairing = pairingOf({
      code: null,
      remainingMs: 0,
      connections: [CODEX],
    });
    for (let count = 0; count < 3; count += 1) {
      await harness.tick();
    }
    expect(harness.state()).toMatchObject({ phase: "ready", code: null });
    expect(harness.refresh).not.toHaveBeenCalled();
  });

  it("do not pile up, and the code ends without an answer", async () => {
    const harness = createHarness();
    harness.monitor.follow(3);
    await settle();
    harness.read.mockImplementation(() => new Promise(() => {}));
    await harness.tick();
    await harness.tick();
    expect(harness.read).toHaveBeenCalledTimes(2);
    expect(harness.state()).toMatchObject({ code: FIRST_CODE, remainingMs: 118_000 });
    await harness.tick(118_000);
    expect(harness.state()).toMatchObject({ code: null, remainingMs: 0 });
  });

  it("start again after one with no answer, and its late answer changes nothing", async () => {
    const harness = createHarness();
    harness.monitor.follow(3);
    await settle();
    const stalled = defer<McpPairing | null>();
    harness.read.mockImplementationOnce(() => stalled.promise);
    await harness.tick();
    harness.rust.pairing = pairingOf({ connections: [CODEX] });
    await harness.tick(MCP_ANSWER_WAIT_MS);
    const current = { code: FIRST_CODE, remainingMs: 114_000, connections: [CODEX] };
    expect(harness.state()).toMatchObject(current);

    stalled.answer(pairingOf({ code: NEXT_CODE }));
    await settle();
    expect(harness.state()).toMatchObject(current);
  });

  it("wait while the page is hidden, and correct an old code when it shows", async () => {
    const harness = createHarness();
    harness.monitor.follow(3);
    await settle();
    harness.page.isHidden = true;
    await harness.tick();
    expect(harness.read).toHaveBeenCalledTimes(1);

    harness.pass(120_000);
    harness.page.isHidden = false;
    harness.page.attend?.();
    // Before the answer.
    expect(harness.state().code).toBeNull();
    expect(harness.read).toHaveBeenCalledTimes(2);
    // The answer names the same code with its whole time, and it does not come back.
    await settle();
    expect(harness.state()).toMatchObject({ code: null, remainingMs: 0 });
  });

  it("count the time of a slow answer, and never give the same code more time", async () => {
    const harness = createHarness();
    const slow = defer<McpPairing | null>();
    harness.read.mockImplementationOnce(() => slow.promise);
    harness.monitor.follow(3);
    harness.pass(30_000);
    slow.answer(pairingOf());
    await settle();
    expect(harness.state()).toMatchObject({ code: FIRST_CODE, remainingMs: 90_000 });

    // The next answer says 120 seconds again.
    await harness.tick();
    expect(harness.state().remainingMs).toBe(89_000);

    const late = defer<McpPairing | null>();
    harness.read.mockImplementationOnce(() => late.promise);
    await harness.tick();
    harness.pass(88_000);
    late.answer(pairingOf());
    await settle();
    expect(harness.state()).toMatchObject({ code: null, remainingMs: 0 });

    harness.rust.pairing = pairingOf({ code: NEXT_CODE });
    await harness.tick();
    expect(harness.state()).toMatchObject({ code: NEXT_CODE, remainingMs: 120_000 });
  });

  it("tell that no client can pair, and try again less often", async () => {
    const harness = createHarness();
    harness.rust.pairing = null;
    harness.monitor.follow(3);
    await settle();
    expect(harness.state().phase).toBe("unavailable");
    await harness.tick();
    expect(harness.delay()).toBe(MCP_STATUS_RETRY_MS);
    harness.rust.pairing = pairingOf();
    await harness.tick(MCP_STATUS_RETRY_MS);
    expect(harness.state().phase).toBe("ready");
  });

  it("change nothing after another server took the place of theirs", async () => {
    const harness = createHarness();
    const late = defer<McpPairing | null>();
    harness.read.mockImplementationOnce(() => late.promise);
    harness.monitor.follow(3);
    harness.monitor.follow(null);
    harness.rust.pairing = pairingOf({ code: NEXT_CODE });
    harness.monitor.follow(5);
    await settle();
    late.answer(pairingOf({ connections: [CODEX] }));
    await settle();
    expect(harness.state()).toMatchObject({ code: NEXT_CODE, connections: [] });
  });
});

describe("a new code", () => {
  it("hides the old one at once, and an older read does not bring it back", async () => {
    const harness = createHarness();
    harness.monitor.follow(3);
    await settle();
    const lateRead = defer<McpPairing | null>();
    harness.read.mockImplementationOnce(() => lateRead.promise);
    await harness.tick();

    const lateRefresh = defer<McpPairing | null>();
    harness.refresh.mockImplementationOnce(() => lateRefresh.promise);
    const result = harness.monitor.refreshCode();
    expect(harness.state()).toMatchObject({ code: null, isRefreshing: true });
    lateRead.answer(pairingOf());
    await settle();
    expect(harness.state()).toMatchObject({ code: null, isRefreshing: true });
    // No read starts before the new code is there.
    await harness.tick();
    expect(harness.read).toHaveBeenCalledTimes(2);

    lateRefresh.answer(pairingOf({ code: NEXT_CODE }));
    await expect(result).resolves.toEqual({ kind: "code", code: NEXT_CODE });
    // The time counts from the start of the request, one second before.
    expect(harness.state()).toMatchObject({
      code: NEXT_CODE,
      remainingMs: 119_000,
      isRefreshing: false,
    });
  });

  it("works before the first read ended", async () => {
    const harness = createHarness();
    const late = defer<McpPairing | null>();
    harness.read.mockImplementationOnce(() => late.promise);
    harness.monitor.follow(3);
    await expect(harness.monitor.refreshCode()).resolves.toMatchObject({
      kind: "code",
    });
    late.answer(pairingOf());
    await settle();
    expect(harness.state()).toMatchObject({ phase: "ready", code: NEXT_CODE });
  });

  it("counts only when it is the newest one of a server that still runs", async () => {
    const harness = createHarness();
    await expect(harness.monitor.refreshCode()).resolves.toEqual({ kind: "replaced" });
    expect(harness.refresh).not.toHaveBeenCalled();

    harness.monitor.follow(3);
    await settle();
    const older = harness.monitor.refreshCode();
    const newer = harness.monitor.refreshCode();
    await expect(older).resolves.toEqual({ kind: "replaced" });
    await expect(newer).resolves.toMatchObject({ kind: "code" });

    const ended = harness.monitor.refreshCode();
    harness.monitor.follow(null);
    await expect(ended).resolves.toEqual({ kind: "replaced" });
    expect(harness.state()).toEqual(MCP_PAIRING_OFF);
  });

  it("reports a failure and keeps the clients", async () => {
    const harness = createHarness();
    harness.rust.pairing = pairingOf({ connections: [CODEX] });
    harness.monitor.follow(3);
    await settle();
    harness.refresh.mockImplementationOnce(() => Promise.resolve(null));
    await expect(harness.monitor.refreshCode()).resolves.toEqual({ kind: "failed" });
    expect(harness.state()).toMatchObject({
      isRefreshing: false,
      connections: [CODEX],
    });
  });

  it("fails without an answer, and the reads go on", async () => {
    const harness = createHarness();
    harness.monitor.follow(3);
    await settle();
    const stalled = defer<McpPairing | null>();
    harness.refresh.mockImplementationOnce(() => stalled.promise);
    const result = harness.monitor.refreshCode();
    harness.rust.pairing = pairingOf({ connections: [CODEX] });
    await harness.tick(MCP_ANSWER_WAIT_MS);
    await expect(result).resolves.toEqual({ kind: "failed" });
    // Rust still has the first code, and that code gets no more time.
    const current = {
      code: FIRST_CODE,
      remainingMs: 115_000,
      isRefreshing: false,
      connections: [CODEX],
    };
    expect(harness.state()).toMatchObject(current);

    stalled.answer(pairingOf({ code: NEXT_CODE }));
    await settle();
    expect(harness.state()).toMatchObject(current);
  });

  it("fails when its time ended before it arrived", async () => {
    const harness = createHarness();
    harness.monitor.follow(3);
    await settle();
    const late = defer<McpPairing | null>();
    harness.refresh.mockImplementationOnce(() => late.promise);
    const result = harness.monitor.refreshCode();
    harness.pass(120_000);
    late.answer(pairingOf({ code: NEXT_CODE }));
    await expect(result).resolves.toEqual({ kind: "failed" });
    expect(harness.state()).toMatchObject({ code: null, isRefreshing: false });
  });
});

describe("the check of a code", () => {
  it("asks Rust, which knows of a use before the next read", async () => {
    const harness = createHarness();
    await expect(harness.monitor.checkCode(FIRST_CODE)).resolves.toBe(false);
    harness.monitor.follow(3);
    await settle();
    await expect(harness.monitor.checkCode(FIRST_CODE)).resolves.toBe(true);
    await expect(harness.monitor.checkCode(NEXT_CODE)).resolves.toBe(false);

    harness.rust.pairing = pairingOf({ code: null, remainingMs: 0 });
    expect(harness.state().code).toBe(FIRST_CODE);
    await expect(harness.monitor.checkCode(FIRST_CODE)).resolves.toBe(false);
  });

  it("does not trust a read from before it, whichever answer comes first", async () => {
    const used = pairingOf({ code: null, remainingMs: 0, connections: [CODEX] });
    for (const first of ["poll", "check"] as const) {
      const harness = createHarness();
      harness.monitor.follow(3);
      await settle();
      const poll = defer<McpPairing | null>();
      const fresh = defer<McpPairing | null>();
      harness.read
        .mockImplementationOnce(() => poll.promise)
        .mockImplementationOnce(() => fresh.promise);
      await harness.tick();
      const ended = vi.fn();
      const check = harness.monitor.checkCode(FIRST_CODE).finally(ended);
      expect(harness.read).toHaveBeenCalledTimes(3);

      // Rust answered the poll before the client used the code.
      if (first === "poll") {
        poll.answer(pairingOf());
        await settle();
        expect(ended).not.toHaveBeenCalled();
        fresh.answer(used);
      } else {
        fresh.answer(used);
        await settle();
        poll.answer(pairingOf());
      }
      await expect(check).resolves.toBe(false);
      await settle();
      expect(harness.state()).toMatchObject({ code: null, connections: [CODEX] });
    }
  });

  it("belongs to the server of its start", async () => {
    const harness = createHarness();
    harness.monitor.follow(3);
    await settle();
    const late = defer<McpPairing | null>();
    harness.read.mockImplementationOnce(() => late.promise);
    const check = harness.monitor.checkCode(FIRST_CODE);
    harness.rust.pairing = pairingOf({ code: NEXT_CODE });
    harness.monitor.follow(5);
    await settle();
    late.answer(pairingOf());
    await expect(check).resolves.toBe(false);
    expect(harness.state().code).toBe(NEXT_CODE);
  });

  it("ends without an answer, and then follows the clock", async () => {
    const harness = createHarness();
    harness.monitor.follow(3);
    await settle();
    harness.read.mockImplementation(() => new Promise(() => {}));
    const early = harness.monitor.checkCode(FIRST_CODE);
    await harness.tick(MCP_CODE_CHECK_MS);
    await expect(early).resolves.toBe(true);

    const late = harness.monitor.checkCode(FIRST_CODE);
    await harness.tick(120_000);
    await expect(late).resolves.toBe(false);
  });

  it("does not stop the later reads when Rust never answers it", async () => {
    const harness = createHarness();
    harness.monitor.follow(3);
    await settle();
    harness.read.mockImplementationOnce(() => new Promise(() => {}));
    const check = harness.monitor.checkCode(FIRST_CODE);
    await harness.tick(MCP_CODE_CHECK_MS);
    await expect(check).resolves.toBe(true);

    harness.rust.pairing = pairingOf({
      code: null,
      remainingMs: 0,
      connections: [CODEX],
    });
    await harness.tick(MCP_ANSWER_WAIT_MS);
    expect(harness.state()).toMatchObject({ code: null, connections: [CODEX] });
  });
});

describe("the end of the access of a client", () => {
  /** A harness whose list has both clients. */
  async function createPaired() {
    const harness = createHarness();
    harness.rust.pairing = pairingOf({ connections: [CODEX, CURSOR] });
    harness.monitor.follow(3);
    await settle();
    return harness;
  }

  it("keeps the client in the list until Rust confirms, also during more reads", async () => {
    const harness = await createPaired();
    const revoke = defer<boolean | null>();
    harness.revoke.mockImplementationOnce(() => revoke.promise);
    const result = harness.monitor.disconnect(CODEX.id);
    await harness.tick();
    expect(harness.read).toHaveBeenCalledTimes(2);
    expect(harness.state()).toMatchObject({
      connections: [CODEX, CURSOR],
      disconnecting: [CODEX.id],
    });
    // Another press does not send the command again.
    await expect(harness.monitor.disconnect(CODEX.id)).resolves.toBe("superseded");
    expect(harness.revoke.mock.calls).toEqual([[CODEX.id]]);

    // This read started before the end, so its answer still has the client.
    const late = defer<McpPairing | null>();
    harness.read.mockImplementationOnce(() => late.promise);
    await harness.tick();
    revoke.answer(true);
    await expect(result).resolves.toBe("disconnected");
    expect(harness.state()).toMatchObject({ connections: [CURSOR], disconnecting: [] });
    late.answer(pairingOf({ connections: [CODEX, CURSOR] }));
    await settle();
    expect(harness.state().connections).toEqual([CURSOR]);

    // A read that started after the end is right, so the list never hides a client that is there.
    await harness.tick();
    expect(harness.state().connections).toEqual([CODEX, CURSOR]);
  });

  it("is also there when the client had left, but not when the command failed", async () => {
    const harness = await createPaired();
    harness.revoke.mockImplementationOnce(() => Promise.resolve(false));
    await expect(harness.monitor.disconnect(CODEX.id)).resolves.toBe("disconnected");

    harness.revoke.mockImplementationOnce(() => Promise.resolve(null));
    await expect(harness.monitor.disconnect(CURSOR.id)).resolves.toBe("failed");
    expect(harness.state()).toMatchObject({
      connections: [CURSOR],
      disconnecting: [],
      failedDisconnects: [CURSOR.id],
    });
  });

  it("comes from a read when the command does not answer", async () => {
    const harness = await createPaired();
    harness.revoke.mockImplementationOnce(() => new Promise(() => {}));
    const result = harness.monitor.disconnect(CODEX.id);
    harness.rust.pairing = pairingOf({ connections: [CURSOR] });
    await harness.tick();
    await expect(result).resolves.toBe("disconnected");
    expect(harness.state()).toMatchObject({ connections: [CURSOR], disconnecting: [] });
  });

  it("can be tried again after a wait, and the first answer then changes nothing", async () => {
    const harness = await createPaired();
    const first = defer<boolean | null>();
    const second = defer<boolean | null>();
    harness.revoke
      .mockImplementationOnce(() => first.promise)
      .mockImplementationOnce(() => second.promise);
    const stalled = harness.monitor.disconnect(CODEX.id);
    await harness.tick(MCP_DISCONNECT_WAIT_MS);
    await expect(stalled).resolves.toBe("failed");
    expect(harness.state()).toMatchObject({
      connections: [CODEX, CURSOR],
      disconnecting: [],
      failedDisconnects: [CODEX.id],
    });

    const retry = harness.monitor.disconnect(CODEX.id);
    expect(harness.state()).toMatchObject({
      disconnecting: [CODEX.id],
      failedDisconnects: [],
    });
    first.answer(null);
    await settle();
    expect(harness.state()).toMatchObject({
      disconnecting: [CODEX.id],
      failedDisconnects: [],
    });
    second.answer(true);
    await expect(retry).resolves.toBe("disconnected");
    expect(harness.state().connections).toEqual([CURSOR]);
  });

  it("keeps a failure until a read confirms that the client is gone", async () => {
    const harness = await createPaired();
    harness.revoke.mockImplementationOnce(() => Promise.resolve(null));
    await harness.monitor.disconnect(CODEX.id);
    await harness.tick();
    expect(harness.state().failedDisconnects).toEqual([CODEX.id]);

    // A read that failed confirms nothing.
    harness.rust.pairing = null;
    await harness.tick();
    expect(harness.state()).toMatchObject({
      phase: "unavailable",
      failedDisconnects: [CODEX.id],
    });
    harness.rust.pairing = pairingOf({ connections: [CURSOR] });
    await harness.tick(MCP_STATUS_RETRY_MS);
    expect(harness.state()).toMatchObject({
      connections: [CURSOR],
      failedDisconnects: [],
    });
  });

  it("has no result of its own after a change of the server", async () => {
    const harness = await createPaired();
    const late = defer<boolean | null>();
    harness.revoke.mockImplementationOnce(() => late.promise);
    const result = harness.monitor.disconnect(CODEX.id);
    harness.monitor.follow(null);
    await expect(result).resolves.toBe("superseded");
    late.answer(null);
    await settle();
    expect(harness.state()).toEqual(MCP_PAIRING_OFF);
  });
});
