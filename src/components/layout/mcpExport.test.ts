/**
 * The export of an MCP client. The tests run the flow on the production timeline and media stores, and on
 * export stores of their own with a backend that the test drives.
 */

import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import {
  createExportQueueStore,
  createExportScopeStore,
  createExportStore,
  ExportError,
  exportRecoveryGate,
  type ExportProgressEvent,
  type ExportRequest,
} from "@/features/export";
import type { WorkflowTask } from "@/features/mcpProject/workflow";
import { mediaStore } from "@/features/media";
import type { ImportMediaResult } from "@/features/media/types";
import { createPresetDraft } from "@/features/settings/presetDocument";
import type { Preset, Settings } from "@/features/settings/types";
import { timelineStore } from "@/features/timeline";
import type { Pts } from "@/types/project";
import {
  listMcpExportPresets,
  runMcpExport,
  type McpExportDependencies,
  type McpExportOptions,
} from "./mcpExport";

const pts = (value: string) => value as Pts;

const AUDIO = { index: 1, codec: "aac", sampleRate: 48000, channels: 2 };

function preset(id: string, overrides: Partial<Preset> = {}): Preset {
  return { ...createPresetDraft(id, `Preset ${id}`), ...overrides };
}

const SETTINGS: Settings = {
  schemaVersion: 5,
  revision: 7,
  ffmpegPath: "/private/ffmpeg",
  activePresetId: "main",
  presets: [
    preset("first"),
    preset("main", { videoOptions: [{ name: "preset", value: "slow" }] }),
    preset("lossless", { container: "mkv", audioEncoder: "flac" }),
    preset("mismatch", { container: "mov", audioEncoder: "flac" }),
  ],
};

/** One clip of the file `/media/a.mp4` with the segments `x` and `y`. `y` is selected. */
function loadProject(probe: Record<string, unknown> = {}): void {
  timelineStore.setState({
    clips: [{ id: "c1", sourceId: "A" }],
    segments: [
      { id: "x", sourceId: "s", inPts: pts("0"), outPts: pts("1000") },
      { id: "y", sourceId: "s", inPts: pts("2000"), outPts: pts("3000") },
    ],
    sourceId: "s",
    selectedSegmentIds: ["y"],
  });
  mediaStore.setState({
    sources: {
      A: {
        path: "/media/a.mp4",
        fileName: "a.mp4",
        size: 10,
        mtime: 1,
        probe: { formatNames: ["mov", "mp4"], audio: AUDIO, ...probe },
      } as unknown as ImportMediaResult,
    },
  });
}

function createTask() {
  const abort = new AbortController();
  const cancels: (() => unknown)[] = [];
  const state = { current: true };
  const progress = vi.fn<(fraction: number) => void>();
  const task: WorkflowTask = {
    current: () => state.current,
    progress,
    onCancel: (cancel) => {
      cancels.push(cancel);
      if (abort.signal.aborted) {
        cancel();
      }
    },
    signal: abort.signal,
    keepProject: () => {
      throw new Error("An export must not keep a project.");
    },
  };
  return {
    task,
    state,
    progress,
    cancels,
    cancel: () => {
      abort.abort();
      for (const cancel of cancels) {
        cancel();
      }
    },
  };
}

/** Export stores on a backend that gives the runs `run-1`, `run-2` and so on. */
function createBackend(overrides: Partial<McpExportDependencies> = {}) {
  const handlers: ((event: ExportProgressEvent) => void)[] = [];
  let runs = 0;
  const startExport = vi.fn((_request: ExportRequest) => {
    runs += 1;
    return Promise.resolve({ runId: `run-${runs}`, queued: runs > 1 });
  });
  const cancelExport = vi.fn((_runId: string) => Promise.resolve(true));
  const api = {
    startExport,
    cancelExport,
    subscribeExportProgress: (handler: (event: ExportProgressEvent) => void) => {
      handlers.push(handler);
      return Promise.resolve(() => {});
    },
  };
  const exportStore = createExportStore(api);
  const queueStore = createExportQueueStore({ ...api, exportStore });
  const scopeStore = createExportScopeStore({
    shownRunIds: () => queueStore.getState().order,
  });
  const dependencies: McpExportDependencies = {
    exportStore,
    queueStore,
    scopeStore,
    getSettings: () => SETTINGS,
    loadSettings: () => Promise.resolve(),
    readSourceRevision: (path) => Promise.resolve({ path, size: 10, mtime: 1 }),
    isUserSettingUp: () => false,
    ...overrides,
  };
  return {
    startExport,
    cancelExport,
    exportStore,
    queueStore,
    scopeStore,
    dependencies,
    emit: (event: ExportProgressEvent) => {
      for (const handler of [...handlers]) {
        handler(event);
      }
    },
  };
}

type Backend = ReturnType<typeof createBackend>;

/** Starts an export and waits until the module follows its run. */
async function startRun(
  backend: Backend,
  options: Partial<McpExportOptions> = {},
): Promise<ReturnType<typeof createTask> & { result: Promise<string | null> }> {
  const handle = createTask();
  const result = runMcpExport(
    { outputPath: "/out/new.mp4", ...options },
    handle.task,
    backend.dependencies,
  );
  await vi.waitFor(() => {
    expect(handle.cancels).toHaveLength(1);
  });
  return { ...handle, result };
}

/** A wait that the test ends. */
function createHold() {
  let release = (): void => {};
  let fail = (_error: Error): void => {};
  const held = new Promise<void>((resolve, reject) => {
    release = resolve;
    fail = reject;
  });
  return { held, release: () => release(), fail: (error: Error) => fail(error) };
}

/** Lets everything run that waits for nothing of the test. */
const settle = () => new Promise<void>((resolve) => setTimeout(resolve, 0));

function finished(runId: string): ExportProgressEvent {
  return { event: "finished", runId, outputPath: "/out/new.mp4", frames: 100 };
}

const initialTimeline = timelineStore.getState();
const initialMedia = mediaStore.getState();
beforeEach(() => {
  loadProject();
});
afterEach(() => {
  timelineStore.setState(initialTimeline, true);
  mediaStore.setState(initialMedia, true);
});

describe("the presets for a client", () => {
  const listOf = (settings: Settings) =>
    listMcpExportPresets({
      getSettings: () => settings,
      loadSettings: () => Promise.resolve(),
    });

  it("hold no encoder option and no path", async () => {
    const list = await listOf(SETTINGS);
    expect(list.activePresetId).toBe("main");
    expect(list.presets).toHaveLength(4);
    expect(list.presets[1]).toStrictEqual({
      id: "main",
      name: "Preset main",
      container: "mp4",
      defaultStreams: "videoAndAudio",
      videoEncoder: "libx264",
      audioEncoder: "aac",
    });
    expect(JSON.stringify(list)).not.toMatch(/slow|private/);
  });

  it("name the preset that an export without a preset takes", async () => {
    const list = await listOf({ ...SETTINGS, activePresetId: "gone" });
    expect(list.activePresetId).toBe("first");
    expect(await listOf({ ...SETTINGS, presets: [] })).toStrictEqual({
      activePresetId: null,
      presets: [],
    });
  });

  it("wait for the settings of a page that has none yet", async () => {
    let settings: Settings | null = null;
    const list = await listMcpExportPresets({
      getSettings: () => settings,
      loadSettings: async () => {
        await Promise.resolve();
        settings = SETTINGS;
      },
    });
    expect(list.presets).toHaveLength(4);
  });

  it("are no empty list when the page cannot read the settings", async () => {
    // The store keeps the error of a read, and its load does not reject.
    await expect(
      listMcpExportPresets({
        getSettings: () => null,
        loadSettings: () => Promise.resolve(),
      }),
    ).rejects.toThrow();
  });

  it("give a short ID in the place of one that no request can hold", async () => {
    const longest = "x".repeat(200);
    const [first, second] = [`${longest}1`, `${longest}2`];
    const settings: Settings = {
      ...SETTINGS,
      activePresetId: second,
      presets: [preset(first), preset(longest), preset(second)],
    };
    const list = await listOf(settings);
    const [firstAlias = "", kept, secondAlias = ""] = list.presets.map(({ id }) => id);
    expect(kept).toBe(longest);
    expect(list.activePresetId).toBe(secondAlias);
    expect(new Set([firstAlias, longest, secondAlias]).size).toBe(3);
    for (const alias of [firstAlias, secondAlias]) {
      expect(alias).toMatch(/^[0-9a-f-]{36}$/);
    }

    // Another order gives the same IDs, and each one still names its own preset.
    const reordered = { ...settings, presets: [...settings.presets].reverse() };
    expect((await listOf(reordered)).presets.map(({ id }) => id)).toEqual([
      secondAlias,
      longest,
      firstAlias,
    ]);
    const backend = createBackend({ getSettings: () => reordered });
    const { result } = await startRun(backend, { presetId: firstAlias });
    backend.emit(finished("run-1"));
    expect(await result).toBeNull();
    expect(backend.startExport.mock.calls[0]?.[0].preset).toStrictEqual(
      settings.presets[0],
    );

    // The alias of a preset that is gone names no other one.
    const without = { ...settings, presets: settings.presets.slice(1) };
    expect(
      await runMcpExport(
        { outputPath: "/out/new.mp4", presetId: firstAlias },
        createTask().task,
        createBackend({ getSettings: () => without }).dependencies,
      ),
    ).toBe("presetNotFound");
  });
});

describe("the request of a client", () => {
  it("creates a new file from the whole export with the default preset", async () => {
    const backend = createBackend();
    const { result } = await startRun(backend);
    backend.emit(finished("run-1"));
    expect(await result).toBeNull();
    expect(backend.startExport).toHaveBeenCalledExactlyOnceWith({
      sources: [
        { id: "s", path: "/media/a.mp4", expectedRevision: { size: 10, mtime: 1 } },
      ],
      pieces: [
        { sourceId: "s", inPts: "0", outPts: "1000" },
        { sourceId: "s", inPts: "2000", outPts: "3000" },
      ],
      segmentCount: 2,
      outputPath: "/out/new.mp4",
      preset: SETTINGS.presets[1],
      streams: "videoAndAudio",
      audioMode: "encode",
      newBatch: true,
      createOnly: true,
    });
  });

  it("changes a copy of the preset only", async () => {
    const before = structuredClone(SETTINGS);
    const backend = createBackend();
    const { result } = await startRun(backend, {
      presetId: "first",
      width: 1280,
      height: 720,
      fps: 25,
      audioBitrate: 192,
      audioGainTenthsDb: -15,
    });
    backend.emit(finished("run-1"));
    expect(await result).toBeNull();
    expect(backend.startExport.mock.calls[0]?.[0].preset).toStrictEqual({
      ...SETTINGS.presets[0],
      resolution: { w: 1280, h: 720 },
      frameRate: { n: 25, d: 1 },
      audioBitrate: 192,
      audioGainTenthsDb: -15,
    });
    expect(SETTINGS).toStrictEqual(before);
  });

  it("takes the selected segments and keeps their scope with the run", async () => {
    const backend = createBackend();
    const { result } = await startRun(backend, {
      scope: "selected",
      audioMode: "copy",
    });
    backend.emit(finished("run-1"));
    expect(await result).toBeNull();
    expect(backend.startExport.mock.calls[0]?.[0]).toMatchObject({
      pieces: [{ sourceId: "s", inPts: "2000", outPts: "3000" }],
      segmentCount: 1,
      audioMode: "copy",
    });
    expect(backend.scopeStore.getState().runScope("run-1")).toMatchObject({
      kind: "list",
      record: [{ id: "y" }],
    });
  });

  it("keeps the selection of the request while the page waits", async () => {
    const settings = createHold();
    const backend = createBackend({ loadSettings: () => settings.held });
    const openGate = exportRecoveryGate.close();
    const { task, cancels } = createTask();
    const result = runMcpExport(
      { outputPath: "/out/new.mp4", scope: "selected" },
      task,
      backend.dependencies,
    );
    timelineStore.setState({ selectedSegmentIds: ["x"] });
    openGate();
    await settle();
    timelineStore.setState({ selectedSegmentIds: [] });
    settings.release();
    await vi.waitFor(() => {
      expect(cancels).toHaveLength(1);
    });
    backend.emit(finished("run-1"));
    expect(await result).toBeNull();
    expect(backend.startExport.mock.calls[0]?.[0].pieces).toEqual([
      { sourceId: "s", inPts: "2000", outPts: "3000" },
    ]);
  });

  it("writes audio only from an audio project", async () => {
    loadProject({ audioOnly: true });
    const backend = createBackend();
    const { result } = await startRun(backend, { outputPath: "/out/new.M4A" });
    backend.emit(finished("run-1"));
    expect(await result).toBeNull();
    expect(backend.startExport.mock.calls[0]?.[0]).toMatchObject({
      streams: "audioOnly",
      sources: [{ audioOnly: true }],
    });
  });

  it("writes video only from a source with no audio when it names no streams", async () => {
    loadProject({ audio: null });
    const backend = createBackend();
    const { result } = await startRun(backend);
    backend.emit(finished("run-1"));
    expect(await result).toBeNull();
    expect(backend.startExport.mock.calls[0]?.[0].streams).toBe("videoOnly");
  });
});

describe("a request that starts nothing", () => {
  async function refusalOf(
    options: Partial<McpExportOptions>,
    overrides: Partial<McpExportDependencies> = {},
    handle = createTask(),
  ): Promise<string | null> {
    const backend = createBackend(overrides);
    const failure = await runMcpExport(
      { outputPath: "/out/new.mp4", ...options },
      handle.task,
      backend.dependencies,
    );
    expect(backend.startExport).not.toHaveBeenCalled();
    // The dialog of the user shows no error of a client.
    expect(backend.exportStore.getState().status).toBe("idle");
    return failure;
  }

  it.each<[string, Partial<McpExportOptions>]>([
    ["presetNotFound", { presetId: "gone" }],
    ["containerMismatch", { presetId: "mismatch", outputPath: "/out/new.mov" }],
    ["outputExtensionMismatch", { outputPath: "/out/new.mkv" }],
    ["outputExtensionMismatch", { outputPath: "/out.mp4/new" }],
    ["outputExtensionMismatch", { streams: "audioOnly" }],
    ["invalidResolution", { width: 1280 }],
    ["invalidResolution", { width: 0, height: 720 }],
    ["invalidFrameRate", { fps: 29.97 }],
    ["invalidFrameRate", { fps: 0 }],
    ["invalidAudioBitrate", { audioBitrate: 4 }],
    ["invalidAudioGain", { audioGainTenthsDb: 201 }],
    [
      "videoOptionsUnavailable",
      { streams: "audioOnly", outputPath: "/out/new.m4a", fps: 25 },
    ],
    ["audioOptionsUnavailable", { streams: "videoOnly", audioGainTenthsDb: 10 }],
    [
      "audioOptionsUnavailable",
      { scope: "selected", audioMode: "copy", audioGainTenthsDb: 10 },
    ],
    [
      "audioOptionsUnavailable",
      { presetId: "lossless", outputPath: "/out/new.mkv", audioBitrate: 192 },
    ],
    // Two segments cannot copy their audio.
    ["audioCopyUnavailable", { audioMode: "copy" }],
  ])("gives %s for %o", async (failure, options) => {
    expect(await refusalOf(options)).toBe(failure);
  });

  it("names a stream that the source does not have", async () => {
    loadProject({ audio: null });
    expect(await refusalOf({ streams: "audioOnly", outputPath: "/out/new.m4a" })).toBe(
      "sourceHasNoAudio",
    );
    expect(await refusalOf({ streams: "videoAndAudio" })).toBe("sourceHasNoAudio");
    loadProject({ audioOnly: true });
    expect(await refusalOf({ streams: "videoOnly" })).toBe("sourceHasNoVideo");
    // The path is the one of an audio export, so only the streams can refuse it.
    expect(
      await refusalOf({ streams: "videoAndAudio", outputPath: "/out/new.m4a" }),
    ).toBe("sourceHasNoVideo");
  });

  it("needs a project, a segment and a selection", async () => {
    timelineStore.setState({ selectedSegmentIds: [] });
    expect(await refusalOf({ scope: "selected" })).toBe("noSegments");
    timelineStore.setState({ segments: [] });
    expect(await refusalOf({})).toBe("noSegments");
    mediaStore.setState({ sources: {} });
    expect(await refusalOf({})).toBe("sourceNotFound");
    expect(await refusalOf({}, { getSettings: () => null })).toBe(
      "settingsUnavailable",
    );
  });

  it("refuses an empty selection at once, also when the user selects a segment later", async () => {
    timelineStore.setState({ selectedSegmentIds: [] });
    const loadSettings = vi.fn(() => Promise.resolve());
    const failure = refusalOf({ scope: "selected" }, { loadSettings });
    timelineStore.setState({ selectedSegmentIds: ["x"] });
    expect(await failure).toBe("noSegments");
    expect(loadSettings).not.toHaveBeenCalled();
  });

  it("stops when a selected segment changes during the load of the settings", async () => {
    const settings = createHold();
    const failure = refusalOf(
      { scope: "selected" },
      { loadSettings: () => settings.held },
    );
    timelineStore.setState({
      segments: [{ id: "y", sourceId: "s", inPts: pts("2000"), outPts: pts("2500") }],
    });
    settings.release();
    expect(await failure).toBe("selectedSegmentsChanged");
  });

  it("stops when the project changes during the load of the settings", async () => {
    const settings = createHold();
    const handle = createTask();
    const failure = refusalOf({}, { loadSettings: () => settings.held }, handle);
    handle.state.current = false;
    settings.release();
    expect(await failure).toBe("staleProject");
  });

  it("ends at a cancel while the page still waits", async () => {
    // Neither wait ends before the export does.
    const settings = createHold();
    const loading = createTask();
    const failure = refusalOf({}, { loadSettings: () => settings.held }, loading);
    await settle();
    loading.cancel();
    expect(await failure).toBe("canceled");
    // The late failure of the load has a listener, so it is no unhandled rejection.
    settings.fail(new Error("/private/settings.json"));
    await settle();

    const openGate = exportRecoveryGate.close();
    try {
      const recovering = createTask();
      const waiting = refusalOf({}, {}, recovering);
      recovering.cancel();
      expect(await waiting).toBe("canceled");
    } finally {
      openGate();
    }
  });

  it("tells a cancel before each other reason", async () => {
    const unset = createTask();
    expect(
      await refusalOf(
        {},
        {
          getSettings: () => null,
          loadSettings: () => {
            unset.cancel();
            return Promise.resolve();
          },
        },
        unset,
      ),
    ).toBe("canceled");

    const broken = createTask();
    expect(
      await refusalOf(
        {},
        {
          loadSettings: () => {
            broken.cancel();
            return Promise.reject(new Error("/private/settings.json"));
          },
        },
        broken,
      ),
    ).toBe("canceled");

    // The source also changed on the disk.
    const changed = createTask();
    expect(
      await refusalOf(
        {},
        {
          readSourceRevision: (path) => {
            changed.cancel();
            return Promise.resolve({ path, size: 10, mtime: 2 });
          },
        },
        changed,
      ),
    ).toBe("canceled");
  });

  it("stops at a source that changed on the disk", async () => {
    expect(
      await refusalOf(
        {},
        {
          readSourceRevision: (path) => Promise.resolve({ path, size: 10, mtime: 2 }),
        },
      ),
    ).toBe("sourceRevisionChanged");
  });

  it("stops when the project changes or the task ends during the check of the source", async () => {
    const changed = createTask();
    expect(
      await refusalOf(
        {},
        {
          readSourceRevision: (path) => {
            changed.state.current = false;
            return Promise.resolve({ path, size: 10, mtime: 1 });
          },
        },
        changed,
      ),
    ).toBe("staleProject");

    const canceled = createTask();
    expect(
      await refusalOf(
        {},
        {
          readSourceRevision: (path) => {
            canceled.cancel();
            return Promise.resolve({ path, size: 10, mtime: 1 });
          },
        },
        canceled,
      ),
    ).toBe("canceled");
  });

  it("does not replace the export that the user sets up", async () => {
    expect(await refusalOf({}, { isUserSettingUp: () => true })).toBe("busy");
  });

  it("gives no message of an error", async () => {
    expect(
      await refusalOf(
        {},
        { loadSettings: () => Promise.reject(new Error("/private/settings.json")) },
      ),
    ).toBe("unknown");
  });
});

describe("the run of a client", () => {
  it("reports the encode, and nothing after its end", async () => {
    const backend = createBackend();
    const { result, progress } = await startRun(backend);
    backend.emit({
      event: "preparationProgress",
      runId: "run-1",
      readUs: 50,
      totalUs: 100,
    });
    expect(progress).not.toHaveBeenCalled();
    const at = (frame: number): ExportProgressEvent => ({
      event: "progress",
      runId: "run-1",
      frame,
      expectedFrames: 100,
    });
    backend.emit(at(25));
    backend.emit(at(25));
    backend.emit(at(100));
    backend.emit({ event: "publishing", runId: "run-1" });
    backend.emit(finished("run-1"));
    backend.exportStore.getState().reset();
    expect(await result).toBeNull();
    expect(progress.mock.calls).toEqual([[0.25], [0.99]]);
  });

  it("gives the code of a failure, with no detail", async () => {
    const backend = createBackend();
    const { result } = await startRun(backend);
    backend.emit({
      event: "failed",
      runId: "run-1",
      code: "outputNotWritable",
      detail: "/out/new.mp4",
    });
    expect(await result).toBe("outputNotWritable");
  });

  it("gives the code of a start that the backend refused", async () => {
    const backend = createBackend();
    backend.startExport.mockRejectedValueOnce(
      new ExportError({ code: "invalidPreset", detail: "/private" }),
    );
    expect(
      await runMcpExport(
        { outputPath: "/out/new.mp4" },
        createTask().task,
        backend.dependencies,
      ),
    ).toBe("invalidPreset");
  });

  it("stops at a cancel, and ends when the backend stopped it", async () => {
    const backend = createBackend();
    const { result, cancel } = await startRun(backend);
    cancel();
    expect(backend.cancelExport).toHaveBeenCalledExactlyOnceWith("run-1");
    backend.emit({ event: "failed", runId: "run-1", code: "canceled" });
    expect(await result).toBe("canceled");
  });

  it("tells a cancel that the backend refused, and can ask it again", async () => {
    const backend = createBackend();
    backend.cancelExport.mockResolvedValueOnce(false);
    const { result, cancels } = await startRun(backend);
    expect(await cancels[0]?.()).toBe(false);
    expect(await cancels[0]?.()).toBe(true);
    expect(backend.cancelExport.mock.calls).toEqual([["run-1"], ["run-1"]]);
    backend.emit({ event: "failed", runId: "run-1", code: "canceled" });
    expect(await result).toBe("canceled");
  });

  it("stops the run when the cancel comes before the backend answers", async () => {
    const backend = createBackend();
    const handle = createTask();
    backend.startExport.mockImplementationOnce(() => {
      handle.cancel();
      return Promise.resolve({ runId: "run-1", queued: false });
    });
    const result = runMcpExport(
      { outputPath: "/out/new.mp4" },
      handle.task,
      backend.dependencies,
    );
    await vi.waitFor(() => {
      expect(backend.cancelExport).toHaveBeenCalledExactlyOnceWith("run-1");
    });
    backend.emit({ event: "failed", runId: "run-1", code: "canceled" });
    expect(await result).toBe("canceled");
  });
});

describe("a run behind the export of the user", () => {
  /** The run `run-1` of the user, and then the run `run-2` of a client, which waits. */
  async function startSecond() {
    const backend = createBackend();
    await backend.queueStore.getState().submit({
      sources: [{ id: "s", path: "/media/a.mp4" }],
      pieces: [{ sourceId: "s", inPts: pts("0"), outPts: pts("1000") }],
      segmentCount: 1,
      outputPath: "/out/user.mp4",
      preset: preset("first"),
      streams: "videoAndAudio",
      audioMode: "encode",
    });
    const run = await startRun(backend);
    expect(backend.queueStore.getState().waiting).toEqual(["run-2"]);
    return { backend, ...run };
  }

  it("still creates a new file only, and the export of the user does not", async () => {
    const { backend } = await startSecond();
    const [user, client] = backend.startExport.mock.calls.map(([request]) => request);
    expect(user).not.toHaveProperty("createOnly");
    expect(client).toMatchObject({ outputPath: "/out/new.mp4", createOnly: true });
  });

  it("waits, and reads its own progress and end only", async () => {
    const { backend, result, progress } = await startSecond();
    const at = (runId: string, frame: number): ExportProgressEvent => ({
      event: "progress",
      runId,
      frame,
      expectedFrames: 100,
    });
    backend.emit(at("run-1", 50));
    backend.emit({ event: "failed", runId: "run-1", code: "ffmpegProcessFailed" });
    expect(progress).not.toHaveBeenCalled();
    backend.emit({ event: "preparing", runId: "run-2" });
    backend.emit(at("run-2", 10));
    backend.emit(finished("run-2"));
    expect(await result).toBeNull();
    expect(progress.mock.calls).toEqual([[0.1]]);
  });

  it("leaves the queue at a cancel, and the export of the user goes on", async () => {
    const { backend, result, cancel } = await startSecond();
    cancel();
    expect(backend.cancelExport).toHaveBeenCalledExactlyOnceWith("run-2");
    backend.emit({ event: "failed", runId: "run-2", code: "canceled" });
    expect(await result).toBe("canceled");
    expect(backend.exportStore.getState()).toMatchObject({
      runId: "run-1",
      tracking: true,
      cancelRequested: false,
    });
  });

  it("tells that the queue kept the run, and can ask it again", async () => {
    const { backend, result, cancels } = await startSecond();
    backend.cancelExport.mockRejectedValueOnce(new Error("/private"));
    expect(await cancels[0]?.()).toBe(false);
    expect(backend.queueStore.getState().waiting).toEqual(["run-2"]);
    expect(await cancels[0]?.()).toBe(true);
    expect(backend.cancelExport.mock.calls).toEqual([["run-2"], ["run-2"]]);
    backend.emit({ event: "failed", runId: "run-2", code: "canceled" });
    expect(await result).toBe("canceled");
  });

  it("does not take the file of a run that waits", async () => {
    const { backend } = await startSecond();
    expect(
      await runMcpExport(
        { outputPath: "/out/new.mp4" },
        createTask().task,
        backend.dependencies,
      ),
    ).toBe("outputAlreadyQueued");
    expect(backend.startExport).toHaveBeenCalledTimes(2);
  });
});
