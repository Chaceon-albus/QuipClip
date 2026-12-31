import { afterEach, describe, expect, it, vi } from "vitest";
import type { InvokeFn, UnlistenFn } from "@/lib/ipc";
import type { McpActionRunner } from "./action";
import { startMcpReadBridge } from "./bridge";
import { createMcpProjectReader, type McpProjectReader } from "./reader";
import { createFixture, mediaFile, segment } from "./testSupport";
import type {
  McpWorkflowJob,
  McpWorkflowPresets,
  McpWorkflowRunners,
  WorkflowTask,
} from "./workflow";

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
      keepProject: () => false,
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

describe("the actions of the bridge", () => {
  const OWNER = "0123456789abcdef0123456789abcdef";
  const EXPIRES = 5000;
  const VERSION = { projectId: "open-1", revision: 1 };
  const HEAD = { ...VERSION, owner: OWNER, expiresAtMs: EXPIRES };
  const PLAY = { ...HEAD, tool: "control_playback", action: "play" };
  const RENAME = {
    ...HEAD,
    tool: "edit_segment",
    action: "update",
    segmentId: "s1",
    name: "Intro",
  };

  /** A bridge with a fake runner and a clock that the test moves. */
  function createActionHarness() {
    const harness = createHarness();
    const act = vi.fn<McpActionRunner>(() => ({ ok: true }));
    const clock = { now: EXPIRES - 1 };
    const start = () =>
      startMcpReadBridge({
        ...harness.options,
        createReader: harness.createReader,
        act,
        now: () => clock.now,
      });
    return { ...harness, act, clock, start };
  }

  it("does an action one time, and answers with the same revision", async () => {
    const { act, ask, send, start } = createActionHarness();
    start();
    await ask(CURRENT);
    expect(await ask(PLAY)).toEqual([
      { ok: true, value: { ...VERSION, accepted: true } },
    ]);
    // The event of the same request again: Rust gave it before.
    send({ id: idOf(2) });
    await settle();
    expect(act).toHaveBeenCalledExactlyOnceWith(
      { tool: "control_playback", control: { action: "play" } },
      OWNER,
    );
  });

  it("answers an edit with the revision after it, and refuses the old one", async () => {
    const { act, ask, start, stores } = createActionHarness();
    act.mockImplementation(() => {
      stores.timeline.getState().renameSegment("s1", "Intro");
      return { ok: true, changed: true, segmentId: "s1" };
    });
    start();
    await ask(CURRENT);
    const value = {
      projectId: "open-1",
      revision: 2,
      accepted: true,
      changed: true,
      segmentId: "s1",
    };
    expect(await ask(RENAME)).toEqual([{ ok: true, value }]);
    expect(await ask(RENAME)).toEqual([STALE]);
    expect(act).toHaveBeenCalledTimes(1);
    act.mockReturnValue({ ok: true, changed: false, segmentId: "s1" });
    expect(await ask({ ...RENAME, revision: 2 })).toEqual([
      { ok: true, value: { ...value, changed: false } },
    ]);
  });

  it("gives the name of a refusal and nothing more", async () => {
    const { act, ask, start } = createActionHarness();
    start();
    await ask(CURRENT);
    act.mockReturnValue({ ok: false, error: "busy", detail: PRIVATE } as never);
    expect(await ask(PLAY)).toEqual([{ ok: false, error: "busy" }]);
    act.mockImplementation(() => {
      throw new Error(PRIVATE);
    });
    expect(await ask(PLAY)).toEqual([{ ok: false, error: "actionUnavailable" }]);
  });

  it("does nothing for a request that is not valid, not current or too late", async () => {
    const { act, ask, clock, start } = createActionHarness();
    start();
    // From before a reload of the page.
    expect(await ask(PLAY)).toEqual([STALE]);
    await ask(CURRENT);
    for (const [request, refusal] of [
      [{ ...PLAY, owner: undefined }, INVALID],
      [{ ...PLAY, clipId: "c1" }, INVALID],
      [{ ...PLAY, projectId: "open-2" }, STALE],
      [{ ...PLAY, revision: 0 }, STALE],
      [{ ...PLAY, revision: 2 }, STALE],
    ] as const) {
      expect(await ask(request)).toEqual([refusal]);
    }
    clock.now = EXPIRES;
    expect(await ask(PLAY)).toEqual([{ ok: false, error: "timeout" }]);
    expect(act).not.toHaveBeenCalled();
  });

  it("tests the project and the time after the take", async () => {
    const { act, ask, clock, holdTake, invoke, send, start, stores } =
      createActionHarness();
    start();
    await ask(CURRENT);
    const late = holdTake();
    send({ id: idOf(7) });
    clock.now = EXPIRES;
    late(PLAY);
    await settle();
    expect(invoke).toHaveBeenLastCalledWith("answer_mcp_read", {
      id: idOf(7),
      result: { ok: false, error: "timeout" },
    });

    clock.now = 0;
    const old = holdTake();
    send({ id: idOf(8) });
    stores.timeline.getState().clearTimeline();
    old(PLAY);
    await settle();
    expect(invoke).toHaveBeenLastCalledWith("answer_mcp_read", {
      id: idOf(8),
      result: STALE,
    });
    expect(act).not.toHaveBeenCalled();
  });

  it("refuses an action when the server started again during its take", async () => {
    const { act, ask, holdTake, invoke, send, start } = createActionHarness();
    start();
    await ask(CURRENT);
    for (const [index, request] of [PLAY, RENAME].entries()) {
      const id = idOf(100 + index);
      const give = holdTake();
      send({ id });
      // The project is the same one, so only the start of the server tells the old access.
      expect(await ask(CURRENT)).toEqual([{ ok: true, value: VERSION }]);
      give(request);
      await settle();
      expect(invoke).toHaveBeenLastCalledWith("answer_mcp_read", { id, result: STALE });
    }
    expect(act).not.toHaveBeenCalled();
    expect(await ask(PLAY)).toMatchObject([{ ok: true }]);
    expect(act).toHaveBeenCalledTimes(1);
  });

  it("does nothing when the take ends after the release", async () => {
    const { act, ask, holdTake, send, start } = createActionHarness();
    const release = start();
    await ask(CURRENT);
    const give = holdTake();
    send({ id: idOf(7) });
    release();
    give(PLAY);
    await settle();
    expect(act).not.toHaveBeenCalled();
  });

  it("has no action without a runner", async () => {
    const { ask, start } = createHarness();
    start();
    await ask(CURRENT);
    expect(await ask({ ...PLAY, expiresAtMs: Date.now() + 60_000 })).toEqual([
      { ok: false, error: "actionUnavailable" },
    ]);
  });
});

// `workflow.test.ts` covers the rules of the jobs.
describe("the jobs of the bridge", () => {
  const VERSION = { projectId: "open-1", revision: 1 };
  const HEAD = {
    tool: "workflow",
    projectId: "open-1",
    owner: "0123456789abcdef0123456789abcdef",
    expiresAtMs: 5000,
  };
  const OPEN = {
    ...HEAD,
    operation: "open_project",
    revision: 1,
    args: { path: "/Users/someone/a.qcproj", inputRoot: "/Users/someone" },
  };
  const LIST = { ...HEAD, operation: "list_export_presets", revision: 1, args: {} };
  const PRESETS: McpWorkflowPresets = {
    activePresetId: "web",
    presets: [
      {
        id: "web",
        name: "Web",
        container: "mp4",
        defaultStreams: "videoAndAudio",
        videoEncoder: "libx264",
        audioEncoder: "aac",
      },
    ],
  };

  /** A bridge whose open of a project ends when the test says, with a clock that the test moves. */
  function createJobHarness() {
    const harness = createHarness();
    const clock = { now: 0 };
    const opens: { task: WorkflowTask; end: (code: string | null) => void }[] = [];
    const unused = () => Promise.resolve("unused");
    const listExportPresets = vi.fn<McpWorkflowRunners["listExportPresets"]>(
      () => PRESETS,
    );
    /** Holds the next list of the presets, and gives the function that ends it. */
    const holdPresets = () => {
      let give!: (presets: McpWorkflowPresets) => void;
      listExportPresets.mockImplementationOnce(
        () =>
          new Promise<McpWorkflowPresets>((resolve) => {
            give = resolve;
          }),
      );
      return (presets: McpWorkflowPresets) => give(presets);
    };
    const workflow: McpWorkflowRunners = {
      isBlocked: () => false,
      listExportPresets,
      importMedia: unused,
      openProject: (_path, _inputRoot, task) =>
        new Promise((end) => {
          opens.push({ task, end });
        }),
      saveProject: unused,
      transcribe: unused,
      exportProject: unused,
    };
    const start = () =>
      startMcpReadBridge({
        ...harness.options,
        createReader: harness.createReader,
        workflow,
        now: () => clock.now,
      });
    const replaceProject = () => harness.stores.timeline.getState().clearTimeline();
    return {
      ...harness,
      clock,
      holdPresets,
      listExportPresets,
      opens,
      replaceProject,
      start,
    };
  }

  it("opens a project for a client, which keeps its access and reads the job", async () => {
    const { ask, opens, replaceProject, start } = createJobHarness();
    start();
    // From before a reload of the page.
    expect(await ask(OPEN)).toEqual([STALE]);
    await ask(CURRENT);
    const [started] = (await ask(OPEN)) as [{ value: McpWorkflowJob }];
    expect(started).toMatchObject({ ok: true, value: { state: "running" } });

    expect(opens[0].task.keepProject(replaceProject)).toBe(true);
    opens[0].end(null);
    await settle();
    const { jobId } = started.value;
    expect(await ask({ ...HEAD, operation: "get_job", args: { jobId } })).toEqual([
      {
        ok: true,
        value: {
          jobId,
          operation: "open_project",
          state: "succeeded",
          progress: 1,
          cancellable: false,
        },
      },
    ]);
    const [project] = (await ask({ tool: "get_project", projectId: "open-1" })) as [
      { ok: true; value: { revision: number } },
    ];
    expect(project).toMatchObject({ ok: true, value: { clips: { total: 0 } } });
    expect(project.value.revision).toBeGreaterThan(1);
  });

  it("does not open a project over the access of a later start of the server", async () => {
    const { ask, opens, replaceProject, start } = createJobHarness();
    start();
    await ask(CURRENT);
    await ask(OPEN);
    // The project is the same one, so its identifier and its revision stay.
    expect(await ask(CURRENT)).toEqual([{ ok: true, value: VERSION }]);
    expect(opens[0].task.current()).toBe(true);
    expect(opens[0].task.keepProject(replaceProject)).toBe(false);
    expect(await ask({ tool: "get_project", ...VERSION })).toMatchObject([
      { ok: true, value: { clips: { total: 1 } } },
    ]);
  });

  it("starts no job when the server started again during the take", async () => {
    const { ask, holdTake, invoke, listExportPresets, opens, send, start } =
      createJobHarness();
    start();
    await ask(CURRENT);
    for (const [index, request] of [OPEN, LIST].entries()) {
      const id = idOf(100 + index);
      const give = holdTake();
      send({ id });
      expect(await ask(CURRENT)).toEqual([{ ok: true, value: VERSION }]);
      give(request);
      await settle();
      expect(invoke).toHaveBeenLastCalledWith("answer_mcp_read", { id, result: STALE });
    }
    expect(opens).toHaveLength(0);
    expect(listExportPresets).not.toHaveBeenCalled();
    // The same request of the new access starts its job.
    expect(await ask(OPEN)).toMatchObject([{ ok: true, value: { state: "running" } }]);
    expect(opens).toHaveLength(1);
  });

  it("changes nothing after the release", async () => {
    const { ask, opens, replaceProject, start } = createJobHarness();
    const release = start();
    await ask(CURRENT);
    await ask(OPEN);
    release();
    expect(opens[0].task.current()).toBe(false);
    expect(opens[0].task.keepProject(replaceProject)).toBe(false);
  });

  it("answers with the presets after their wait, and holds no other request", async () => {
    const { ask, holdPresets, invoke, start } = createJobHarness();
    start();
    await ask(CURRENT);
    const give = holdPresets();
    expect(await ask(LIST)).toEqual([]);
    expect(await ask({ tool: "get_project", ...VERSION })).toMatchObject([
      { ok: true, value: VERSION },
    ]);
    expect(await ask(OPEN)).toMatchObject([{ ok: true, value: { state: "running" } }]);

    invoke.mockClear();
    give(PRESETS);
    await settle();
    const result = { ok: true, value: PRESETS };
    expect(invoke.mock.calls).toEqual([["answer_mcp_read", { id: idOf(2), result }]]);
    expect(await ask(LIST)).toEqual([result]);
  });

  it("refuses the presets when the access or the time ended during their wait", async () => {
    const cases: readonly (readonly [
      (harness: ReturnType<typeof createJobHarness>) => unknown,
      object,
    ])[] = [
      // The next start of the server is for the same project and revision.
      [({ ask }) => ask(CURRENT), STALE],
      [
        ({ clock }) => {
          clock.now = HEAD.expiresAtMs;
        },
        { ok: false, error: "timeout" },
      ],
    ];
    for (const [change, result] of cases) {
      const harness = createJobHarness();
      const { ask, holdPresets, invoke, start } = harness;
      start();
      await ask(CURRENT);
      const give = holdPresets();
      await ask(LIST);
      await change(harness);
      give(PRESETS);
      await settle();
      expect(invoke).toHaveBeenLastCalledWith("answer_mcp_read", {
        id: idOf(2),
        result,
      });
    }
  });

  it("does not answer with presets that come after the release", async () => {
    const { ask, holdPresets, invoke, start } = createJobHarness();
    const release = start();
    await ask(CURRENT);
    const give = holdPresets();
    await ask(LIST);
    invoke.mockClear();
    release();
    give(PRESETS);
    await settle();
    expect(invoke).not.toHaveBeenCalled();
  });

  it("takes no request with the shape of another route", async () => {
    const { ask, opens, start } = createJobHarness();
    start();
    await ask(CURRENT);
    for (const request of [
      { ...OPEN, tool: "open_project" },
      { ...OPEN, path: PRIVATE },
      { ...OPEN, args: undefined },
      { ...HEAD, tool: "get_job", args: { jobId: "x" } },
    ]) {
      expect(await ask(request)).toEqual([INVALID]);
    }
    expect(opens).toHaveLength(0);
  });

  it("has no job without the runners", async () => {
    const { ask, start } = createHarness();
    start();
    await ask(CURRENT);
    expect(await ask({ ...OPEN, expiresAtMs: Date.now() + 60_000 })).toEqual([
      { ok: false, error: "actionUnavailable" },
    ]);
  });
});
