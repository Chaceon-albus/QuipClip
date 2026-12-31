import { afterEach, describe, expect, it, vi } from "vitest";
import type { InvokeFn, UnlistenFn } from "@/lib/ipc";
import { startMcpReadBridge } from "./bridge";
import { createMcpProjectReader, type McpProjectReader } from "./reader";
import { createFixture, mediaFile, segment } from "./testSupport";

const CURRENT = { tool: "current_project" };
const STALE = { ok: false, error: "staleProject" };
const INVALID = { ok: false, error: "invalidRequest" };
const PRIVATE = "/Users/someone/Private/Secret.mp4";

/** The ID of the request `number`, in the form of Rust. */
const idOf = (number: number) => number.toString(16).padStart(32, "0");

/** Lets the take and the answer of each event end. */
const settle = () => new Promise<void>((resolve) => setTimeout(resolve, 0));

/** The event of the main window, and the commands that take its request and answer it. */
function createBackend() {
  const handlers = new Set<(payload: unknown) => void>();
  const subscriptions: (() => void)[] = [];
  const waiting = new Map<string, unknown>();
  /** The commands that fail. */
  const refused = new Set<string>();
  const invoke = vi.fn(
    (command: string, args?: Record<string, unknown>): Promise<unknown> => {
      if (refused.has(command)) {
        return Promise.reject(new Error(PRIVATE));
      }
      if (command !== "take_mcp_read") {
        return Promise.resolve(true);
      }
      const id = args?.id as string;
      const request = waiting.get(id) ?? null;
      waiting.delete(id);
      return Promise.resolve(request);
    },
  );
  let requests = 0;

  const send = (payload: unknown) => {
    for (const handler of [...handlers]) {
      handler(payload);
    }
  };
  return {
    invoke,
    handlers,
    refused,
    send,
    /** Puts each subscription in place that waits. */
    subscribeNow: async () => {
      for (const resolve of subscriptions.splice(0)) {
        resolve();
      }
      await settle();
    },
    options: {
      invoke: invoke as unknown as InvokeFn,
      subscribe: (handler: (payload: unknown) => void) => {
        handlers.add(handler);
        return new Promise<UnlistenFn>((resolve) => {
          subscriptions.push(() => {
            resolve(() => {
              handlers.delete(handler);
            });
          });
        });
      },
    },
    /** Holds the next take, and gives the function that ends it with a request. */
    holdTake: () => {
      let give!: (request: unknown) => void;
      invoke.mockImplementationOnce(
        () =>
          new Promise((resolve) => {
            give = resolve;
          }),
      );
      return (request: unknown) => give(request);
    },
    /** Sends the event of a request, and gives the results that came back for it. */
    ask: async (request: unknown): Promise<unknown[]> => {
      const id = idOf(++requests);
      const before = invoke.mock.calls.length;
      waiting.set(id, request);
      send({ id });
      await settle();
      return invoke.mock.calls
        .slice(before)
        .filter(([command]) => command !== "take_mcp_read")
        .map(([command, args]) => {
          expect(command).toBe("answer_mcp_read");
          expect(Object.keys(args ?? {}).sort()).toEqual(["id", "result"]);
          expect(args?.id).toBe(id);
          return args?.result;
        });
    },
  };
}

/** A bridge over the stores of a project with one file and one segment. */
function createHarness() {
  const { stores, keepSubtitles } = createFixture({
    files: { "source-a": mediaFile("Secret.mp4") },
    clips: [["c1", "source-a"]],
    segments: [segment("s1", ["c1", 0], ["c1", 90_000])],
  });
  const backend = createBackend();
  let projects = 0;
  const createReader = vi.fn(() =>
    createMcpProjectReader({ stores, generateId: () => `open-${++projects}` }),
  );
  const follow = vi.spyOn(stores.timeline, "subscribe");
  const start = () => startMcpReadBridge({ ...backend.options, createReader });
  return { ...backend, stores, keepSubtitles, createReader, follow, start };
}

afterEach(() => {
  vi.restoreAllMocks();
});

describe("the bridge of the MCP reads", () => {
  it("makes one reader at the first request for the project, and keeps it", async () => {
    const { ask, createReader, follow, start } = createHarness();
    start();
    expect(createReader).not.toHaveBeenCalled();
    expect(follow).not.toHaveBeenCalled();

    const project = { ok: true, value: { projectId: "open-1", revision: 1 } };
    expect(await ask(CURRENT)).toEqual([project]);
    // Another start of the server for the same project must not change its identifier.
    expect(await ask(CURRENT)).toEqual([project]);
    expect(createReader).toHaveBeenCalledTimes(1);
    expect(follow).toHaveBeenCalledTimes(1);
  });

  it("takes the request with the ID of the event, and then answers it", async () => {
    const { ask, invoke, start } = createHarness();
    start();
    const [result] = await ask(CURRENT);
    expect(invoke.mock.calls).toEqual([
      ["take_mcp_read", { id: idOf(1) }],
      ["answer_mcp_read", { id: idOf(1), result }],
    ]);
  });

  it("answers nothing for a read that does not wait any more", async () => {
    const { ask, createReader, invoke, send, start } = createHarness();
    start();
    // The time of this read is over.
    send({ id: idOf(99) });
    await settle();
    expect(createReader).not.toHaveBeenCalled();

    await ask(CURRENT);
    // The same event again: Rust gave its request before.
    send({ id: idOf(1) });
    await settle();
    expect(invoke.mock.calls.map(([command]) => command)).toEqual([
      "take_mcp_read",
      "take_mcp_read",
      "answer_mcp_read",
      "take_mcp_read",
    ]);
  });

  it("answers the three reads from the stores", async () => {
    const { ask, keepSubtitles, start } = createHarness();
    keepSubtitles("source-a", ["hello"]);
    start();
    await ask(CURRENT);

    const version = { projectId: "open-1", revision: 1 };
    const clip = { ...version, clipId: "c1" };
    const [project] = await ask({ tool: "get_project", ...version });
    expect(project).toMatchObject({
      ok: true,
      value: { ...version, kind: "video", segments: { items: [{ id: "s1" }] } },
    });
    expect(JSON.stringify(project)).not.toMatch(/Users|Secret|source-a/);
    expect(await ask({ tool: "read_transcript", ...clip })).toMatchObject([
      { ok: true, value: { ...clip, cues: { items: [{ text: "hello" }] } } },
    ]);
    expect(
      await ask({ tool: "get_waveform", ...clip, startMs: 0, durationMs: 1000 }),
    ).toEqual([{ ok: false, error: "waveformUnavailable" }]);
  });

  it("gives the path of a file only as the answer of resolve_media", async () => {
    const { ask, start, stores } = createHarness();
    start();
    const media = {
      tool: "resolve_media",
      projectId: "open-1",
      revision: 1,
      clipId: "c1",
    };
    // From before a reload of the page.
    expect(await ask(media)).toEqual([STALE]);
    expect(await ask({ ...media, clipId: null })).toEqual([INVALID]);

    await ask(CURRENT);
    expect(await ask(media)).toMatchObject([
      { ok: true, value: { projectId: "open-1", source: { path: PRIVATE } } },
    ]);
    for (const [request, refusal] of [
      [
        { ...media, clipId: "gone" },
        { ok: false, error: "clipNotFound" },
      ],
      [{ ...media, startMs: 0 }, INVALID],
      [{ ...media, tool: "get_frame" }, INVALID],
    ] as const) {
      expect(await ask(request)).toEqual([refusal]);
    }
    stores.timeline.getState().renameSegment("s1", "Intro");
    expect(await ask(media)).toEqual([STALE]);
  });

  it("refuses an old revision after an edit, and the old project after a replacement", async () => {
    const { ask, start, stores } = createHarness();
    start();
    await ask(CURRENT);
    stores.timeline.getState().renameSegment("s1", "Intro");
    expect(
      await ask({ tool: "get_project", projectId: "open-1", revision: 1 }),
    ).toEqual([STALE]);
    expect(await ask({ tool: "get_project", projectId: "open-1" })).toMatchObject([
      { ok: true, value: { projectId: "open-1", revision: 2 } },
    ]);

    stores.timeline.getState().clearTimeline();
    expect(await ask({ tool: "get_project", projectId: "open-1" })).toEqual([STALE]);
    // The next start of the server gets the project that is open now.
    const [now] = (await ask(CURRENT)) as [{ value: { projectId: string } }];
    expect(now.value.projectId).not.toBe("open-1");
    expect(
      await ask({ tool: "get_project", projectId: now.value.projectId }),
    ).toMatchObject([{ ok: true, value: { kind: null } }]);
  });

  it("refuses a request whose project was replaced during its take", async () => {
    const { ask, holdTake, invoke, send, start, stores } = createHarness();
    start();
    await ask(CURRENT);
    const give = holdTake();
    send({ id: idOf(7) });
    stores.timeline.getState().clearTimeline();
    give({ tool: "get_project", projectId: "open-1" });
    await settle();
    expect(invoke).toHaveBeenLastCalledWith("answer_mcp_read", {
      id: idOf(7),
      result: STALE,
    });
  });

  it("refuses a read from before a reload of the page, and follows no store for it", async () => {
    const { ask, createReader, start } = createHarness();
    start();
    expect(await ask({ tool: "get_project", projectId: "old" })).toEqual([STALE]);
    expect(await ask({ tool: "remove_clip" })).toEqual([INVALID]);
    expect(createReader).not.toHaveBeenCalled();
  });

  it("refuses each request that is not one of the reads", async () => {
    const { ask, start } = createHarness();
    start();
    await ask(CURRENT);
    for (const request of [
      "get_project",
      [],
      ["current_project"],
      {},
      { tool: "set_project" },
      { tool: "constructor" },
      { ...CURRENT, projectId: "open-1" },
      { tool: "get_project", path: "/Users" },
    ]) {
      expect(await ask(request)).toEqual([INVALID]);
    }
  });

  it("ignores a payload that is not a valid ID alone", async () => {
    const { invoke, send, start } = createHarness();
    start();
    for (const payload of [
      undefined,
      null,
      "text",
      [],
      {},
      { request: CURRENT },
      // The event must never carry the request.
      { id: idOf(1), request: CURRENT },
      { id: 1 },
      { id: "" },
      { id: "a".repeat(31) },
      { id: "A".repeat(32) },
      { id: `${"a".repeat(32)}\n` },
    ]) {
      send(payload);
    }
    await settle();
    expect(invoke).not.toHaveBeenCalled();
  });

  it("tells and logs nothing of an error of the reader or of a command", async () => {
    const { ask, options, refused } = createBackend();
    const logs = (["error", "warn", "log"] as const).map((level) =>
      vi.spyOn(console, level).mockImplementation(() => {}),
    );
    const reader: McpProjectReader = {
      read: () => {
        throw new Error(PRIVATE);
      },
      resolveMedia: () => {
        throw new Error(PRIVATE);
      },
      current: () => ({ projectId: "open-1", revision: 1 }),
      isCurrent: () => true,
      dispose: () => {},
    };
    startMcpReadBridge({ ...options, createReader: () => reader });

    // A rejection with no handler would fail the test run here.
    refused.add("take_mcp_read");
    expect(await ask(CURRENT)).toEqual([]);
    refused.clear();
    refused.add("answer_mcp_read");
    expect(await ask(CURRENT)).toHaveLength(1);
    refused.clear();
    for (const tool of ["get_project", "resolve_media"]) {
      expect(await ask({ tool })).toEqual([{ ok: false, error: "readerDisposed" }]);
    }
    for (const log of logs) {
      expect(log).not.toHaveBeenCalled();
    }
  });

  it("takes and answers nothing after the release, and ends the reader", async () => {
    const { ask, createReader, handlers, invoke, start, subscribeNow } =
      createHarness();
    const release = start();
    await subscribeNow();
    await ask(CURRENT);
    const reader = createReader.mock.results[0]?.value as McpProjectReader;
    expect(reader.read({ tool: "get_project" })).toMatchObject({ ok: true });
    const [handler] = handlers;

    release();
    expect(handlers.size).toBe(0);
    expect(reader.read({ tool: "get_project" })).toEqual({
      ok: false,
      error: "readerDisposed",
    });
    // An event that was already on its way.
    handlers.add(handler);
    invoke.mockClear();
    await ask(CURRENT);
    await ask({ tool: "get_project", projectId: "open-1" });
    expect(invoke).not.toHaveBeenCalled();
  });

  it("answers nothing and makes no reader when a take ends after the release", async () => {
    const { ask, createReader, holdTake, invoke, send, start } = createHarness();
    const release = start();
    const give = holdTake();
    send({ id: idOf(7) });
    release();
    // The next mount does not get the request of the first one.
    start();
    give(CURRENT);
    await settle();
    expect(invoke.mock.calls).toEqual([["take_mcp_read", { id: idOf(7) }]]);
    expect(createReader).not.toHaveBeenCalled();

    expect(await ask(CURRENT)).toHaveLength(1);
    expect(createReader).toHaveBeenCalledTimes(1);
  });

  it("answers one time after the two mounts of StrictMode", async () => {
    const { ask, createReader, handlers, start, subscribeNow } = createHarness();
    // StrictMode releases the first mount before its subscription is in place.
    start()();
    start();
    await subscribeNow();
    expect(handlers.size).toBe(1);
    expect(await ask(CURRENT)).toHaveLength(1);
    expect(createReader).toHaveBeenCalledTimes(1);
  });
});
