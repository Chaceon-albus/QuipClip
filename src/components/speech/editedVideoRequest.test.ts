/**
 * The edited video that the main window has now (ADR 091, "The times of the edited video"): its
 * preset and the state of that preset, its scope, its pieces, the read of the settings, and the
 * facts of its suggested file name.
 */

import { invoke } from "@tauri-apps/api/core";
import { afterEach, describe, expect, it, vi } from "vitest";
import { runExportFlow } from "@/components/layout/exportFlowController";
import { mediaStore } from "@/features/media";
import { projectStore } from "@/features/project/store";
import { createSettingsStore, settingsStore } from "@/features/settings/store";
import { SettingsError, type LoadSettingsResult } from "@/features/settings/types";
import { editedVideoPieces } from "@/features/speech/editedVideo";
import { createTimelineStore, timelineStore } from "@/features/timeline/store";
import {
  editedVideoOf,
  editedVideoPresetOf,
  editedVideoPresetStateOf,
  loadSettingsWhenMissing,
  readEditedVideoNow,
  readSubtitleNameFacts,
} from "./editedVideoRequest";
import {
  pts,
  testFacts,
  testImported,
  testPreset,
  testSegment,
  testSettings,
  testSource,
  TWO_CLIPS,
  TWO_SEGMENTS,
  twoClipTimeline,
} from "./speechTestSupport";

// The settings store of the page reads the settings file through this command.
vi.mock("@tauri-apps/api/core", () => ({
  invoke: vi.fn(),
}));

/** A promise and the functions that settle it. */
function deferred<T>() {
  let resolve!: (value: T) => void;
  let reject!: (error: unknown) => void;
  const promise = new Promise<T>((onResolve, onReject) => {
    resolve = onResolve;
    reject = onReject;
  });
  return { promise, resolve, reject };
}

describe("the preset of the edited video", () => {
  it("is the preset that the setup step uses with no choice: the active preset, else the first", () => {
    const first = testPreset({ id: "first", name: "First" });
    const second = testPreset({ id: "second", name: "Second" });
    expect(
      editedVideoPresetOf({
        ...testSettings([first, second]),
        activePresetId: "second",
      }),
    ).toBe(second);
    expect(
      editedVideoPresetOf({ ...testSettings([first, second]), activePresetId: "gone" }),
    ).toBe(first);
    expect(editedVideoPresetOf(testSettings([]))).toBeNull();
    expect(editedVideoPresetOf(null)).toBeNull();
  });

  it("does not test the pair of the container and the audio encoder: the page writes no video file", () => {
    // The setup step blocks an export with video and audio of this pair (ADR 023).
    const movFlac = testPreset({ container: "mov", audioEncoder: "flac" });
    expect(editedVideoPresetOf(testSettings([movFlac]))).toBe(movFlac);
    expect(
      editedVideoOf(testFacts(twoClipTimeline(), { settings: testSettings([movFlac]) }))
        .scope,
    ).not.toBeNull();
  });
});

describe("the state of the preset of the edited video", () => {
  const preset = testPreset();

  it("is ready with a preset, also after a later failed write of the settings", () => {
    expect(editedVideoPresetStateOf(testSettings(), "ready", preset)).toBe("ready");
    expect(editedVideoPresetStateOf(testSettings(), "error", preset)).toBe("ready");
  });

  it("is none when the settings document gives no preset", () => {
    for (const status of ["ready", "error", "saving"] as const) {
      expect(editedVideoPresetStateOf(testSettings([]), status, null)).toBe("none");
    }
  });

  it("is loading with no settings document until a read fails, and failed after it", () => {
    for (const status of ["idle", "loading"] as const) {
      expect(editedVideoPresetStateOf(null, status, null)).toBe("loading");
    }
    expect(editedVideoPresetStateOf(null, "error", null)).toBe("failed");
  });

  it("is the state that the main window has now", () => {
    const timeline = twoClipTimeline();
    expect(editedVideoOf(testFacts(timeline)).presetState).toBe("ready");
    expect(
      editedVideoOf(testFacts(timeline, { settings: testSettings([]) })).presetState,
    ).toBe("none");
    expect(
      editedVideoOf(testFacts(timeline, { settings: null, settingsStatus: "loading" })),
    ).toMatchObject({ presetState: "loading", scope: null });
    expect(
      editedVideoOf(testFacts(timeline, { settings: null, settingsStatus: "error" }))
        .presetState,
    ).toBe("failed");
  });
});

describe("the edited video that the main window has now", () => {
  it("counts the segments of the export, and has a scope and the pieces of each segment in the order of the export", () => {
    const edited = editedVideoOf(testFacts(twoClipTimeline()));
    expect(edited.segmentCount).toBe(2);
    expect(edited.scope?.preset.id).toBe("default");
    expect(edited.scope?.streams).toBe("videoAndAudio");
    expect(
      edited.scope?.pieces.map((piece) => [piece.sourceId, piece.inPts, piece.outPts]),
    ).toEqual([
      ["A", "1000", "2000"],
      ["A", "8000", "10000"],
      ["B", "0", "3000"],
    ]);
    // `A` has two pieces.
    expect(edited.sourceIds).toEqual(["A", "B"]);
    // A segment that crosses the end of a clip gives one piece on each clip.
    expect(edited.pieces).toEqual([
      { sourceId: "A", inPts: "1000", outPts: "2000" },
      { sourceId: "A", inPts: "8000", outPts: "10000" },
      { sourceId: "B", inPts: "0", outPts: "3000" },
    ]);
  });

  it("has the pieces in the export order when it is not the order of the timeline", () => {
    const timeline = twoClipTimeline();
    timeline.getState().reorderExportSegments(["y", "x"]);
    const edited = editedVideoOf(testFacts(timeline));
    expect(edited.pieces?.map((piece) => [piece.sourceId, piece.inPts])).toEqual([
      ["A", "8000"],
      ["B", "0"],
      ["A", "1000"],
    ]);
    expect(edited.pieces?.map((piece) => piece.inPts)).toEqual(
      edited.scope?.pieces.map((piece) => piece.inPts),
    );
  });

  it("names the source of the clip with one clip, not the virtual source of the scope", () => {
    const timeline = createTimelineStore();
    timeline
      .getState()
      .loadSequence(
        [{ id: "a1", sourceId: "A" }],
        [testSource("A")],
        [testSegment("x", "a1", "1000", "a1", "2000")],
      );
    const edited = editedVideoOf(
      testFacts(timeline, {
        media: { path: "/a.mp4", size: 10, mtime: 1, fileName: "a.mp4" },
      }),
    );
    // The scope names the virtual source of the sequence.
    expect(edited.scope?.pieces[0]?.sourceId).toBe(timeline.getState().sourceId);
    expect(edited.sourceIds).toEqual(["A"]);
    expect(edited.pieces).toEqual([{ sourceId: "A", inPts: "1000", outPts: "2000" }]);
  });

  it("is an export of only audio for audio clips, whatever the preset says (ADR 109)", () => {
    const sources = [testSource("A"), testSource("B", { n: 1, d: 90000 })].map(
      (source) => ({ ...source, audioOnly: true }),
    );
    const probe = { audioOnly: true };
    const files = {
      A: testImported("/a.m4a", 10, 1, probe),
      B: testImported("/b.wav", 20, 2, probe),
    };
    for (const defaultStreams of ["videoAndAudio", "videoOnly"] as const) {
      const edited = editedVideoOf(
        testFacts(twoClipTimeline(TWO_SEGMENTS, sources), {
          sources: files,
          settings: testSettings([testPreset({ defaultStreams })]),
        }),
      );
      expect(edited.scope?.streams).toBe("audioOnly");
      expect(edited.scope?.sources.map((source) => source.audioOnly)).toEqual([
        true,
        true,
      ]);
      expect(edited.sourceIds).toEqual(["A", "B"]);
      expect(edited.pieces).toHaveLength(3);
    }
    // One clip: the page builds the request from the attached file.
    const one = createTimelineStore();
    const segments = [testSegment("x", "a1", "1000", "a1", "2000")];
    one.getState().loadSequence([TWO_CLIPS[0]], [sources[0]], segments);
    const { scope } = editedVideoOf(testFacts(one, { sources: files, media: files.A }));
    expect(scope?.streams).toBe("audioOnly");
    expect(scope?.sources.map((source) => source.audioOnly)).toEqual([true]);
  });

  it("has no scope and no pieces with no preset or with no segment", () => {
    const noPreset = editedVideoOf(
      testFacts(twoClipTimeline(), { settings: testSettings([]) }),
    );
    expect(noPreset).toMatchObject({
      segmentCount: 2,
      presetState: "none",
      scope: null,
      pieces: null,
    });
    const empty = editedVideoOf(testFacts(twoClipTimeline([])));
    expect(empty).toMatchObject({
      segmentCount: 0,
      sourceIds: [],
      scope: null,
      pieces: null,
    });
  });

  it("has the sources of the segments in each state of the preset, and with no scope", () => {
    const sourceIds = ["A", "B"];
    for (const [presetState, overrides] of [
      ["none", { settings: testSettings([]) }],
      ["loading", { settings: null, settingsStatus: "loading" }],
      ["failed", { settings: null, settingsStatus: "error" }],
      // The page has no file of a source.
      ["ready", { sources: {} }],
    ] as const) {
      expect(editedVideoOf(testFacts(twoClipTimeline(), overrides))).toMatchObject({
        presetState,
        sourceIds,
        scope: null,
      });
    }
  });

  it("has no pieces when the timeline does not give the pieces of the scope", () => {
    const timeline = twoClipTimeline();
    const { scope } = editedVideoOf(testFacts(timeline));
    if (scope === null) {
      throw new Error("no scope");
    }
    const state = timeline.getState();
    // A piece with another In, and a piece with another Out.
    for (const change of [{ inPts: pts("999") }, { outPts: pts("2001") }]) {
      const moved = {
        ...scope,
        pieces: scope.pieces.map((piece, index) =>
          index === 0 ? { ...piece, ...change } : piece,
        ),
      };
      expect(editedVideoPieces(state, moved)).toBeNull();
    }
    // One piece more, and one piece less, than the timeline gives.
    expect(
      editedVideoPieces(state, {
        ...scope,
        pieces: [...scope.pieces, scope.pieces[0]],
      }),
    ).toBeNull();
    expect(
      editedVideoPieces(state, { ...scope, pieces: scope.pieces.slice(0, -1) }),
    ).toBeNull();
    // One id of the scope for two sources of clips.
    const merged = {
      ...scope,
      pieces: scope.pieces.map((piece) => ({ ...piece, sourceId: "A" })),
    };
    expect(editedVideoPieces(state, merged)).toBeNull();
    expect(editedVideoPieces(state, scope)).not.toBeNull();
  });
});

describe("the read of the settings for the edited video", () => {
  /** The state of the preset for the settings store `store`. */
  function presetStateOf(store: ReturnType<typeof createSettingsStore>) {
    const { settings, status } = store.getState();
    return editedVideoPresetStateOf(settings, status, editedVideoPresetOf(settings));
  }

  it("reads the settings when the page has none, and gives the read and then the preset", async () => {
    const read = deferred<LoadSettingsResult>();
    const load = vi.fn(() => read.promise);
    const store = createSettingsStore({ loadSettings: load });
    expect(presetStateOf(store)).toBe("loading");
    void loadSettingsWhenMissing(store);
    // The store sets the status at once, and calls the read from its queue.
    expect(store.getState().status).toBe("loading");
    expect(presetStateOf(store)).toBe("loading");
    await vi.waitFor(() => {
      expect(load).toHaveBeenCalledTimes(1);
    });
    read.resolve({ settings: testSettings(), seeded: false });
    await vi.waitFor(() => {
      expect(store.getState().status).toBe("ready");
    });
    expect(presetStateOf(store)).toBe("ready");
  });

  it("gives a read that failed apart from a missing preset, and reads again at the next call", async () => {
    const load = vi.fn(() => Promise.reject(new SettingsError({ code: "readFailed" })));
    const store = createSettingsStore({ loadSettings: load });
    void loadSettingsWhenMissing(store);
    await vi.waitFor(() => {
      expect(store.getState().status).toBe("error");
    });
    expect(store.getState().settings).toBeNull();
    expect(presetStateOf(store)).toBe("failed");
    void loadSettingsWhenMissing(store);
    expect(presetStateOf(store)).toBe("loading");
    await vi.waitFor(() => {
      expect(load).toHaveBeenCalledTimes(2);
    });
    await vi.waitFor(() => {
      expect(store.getState().status).toBe("error");
    });
  });

  it("reuses a read that runs: a second call during it starts no second read", async () => {
    // Read A succeeds with revision 1. A second read would fail.
    const readA = deferred<LoadSettingsResult>();
    const load = vi
      .fn<() => Promise<LoadSettingsResult>>()
      .mockImplementationOnce(() => readA.promise)
      .mockImplementation(() =>
        Promise.reject(new SettingsError({ code: "readFailed" })),
      );
    const store = createSettingsStore({ loadSettings: load });
    void loadSettingsWhenMissing(store);
    // The Settings window writes revision 2 while read A runs, and the main window adopts it.
    store.getState().adoptExternal({ ...testSettings(), revision: 2 });
    void loadSettingsWhenMissing(store);
    readA.resolve({ settings: testSettings(), seeded: false });
    await vi.waitFor(() => {
      expect(store.getState().status).toBe("ready");
    });
    await new Promise<void>((resolve) => setTimeout(resolve, 0));
    expect(load).toHaveBeenCalledTimes(1);
    expect(store.getState().settings?.revision).toBe(2);
    expect(presetStateOf(store)).toBe("ready");
  });

  it("keeps a document that another window wrote during a read that failed, and uses it", async () => {
    const readA = deferred<LoadSettingsResult>();
    const load = vi.fn(() => readA.promise);
    const store = createSettingsStore({ loadSettings: load });
    void loadSettingsWhenMissing(store);
    store.getState().adoptExternal({ ...testSettings(), revision: 2 });
    void loadSettingsWhenMissing(store);
    readA.reject(new SettingsError({ code: "readFailed" }));
    await vi.waitFor(() => {
      expect(store.getState().status).toBe("error");
    });
    expect(load).toHaveBeenCalledTimes(1);
    expect(store.getState().settings?.revision).toBe(2);
    // The failure counts only with no document.
    expect(presetStateOf(store)).toBe("ready");
  });

  it("resolves at the end of the read, with success or failure, also for a read that runs", async () => {
    const reads = [deferred<LoadSettingsResult>(), deferred<LoadSettingsResult>()];
    const load = vi
      .fn<() => Promise<LoadSettingsResult>>()
      .mockImplementationOnce(() => reads[0].promise)
      .mockImplementationOnce(() => reads[1].promise);
    const store = createSettingsStore({ loadSettings: load });
    const statuses: string[] = [];
    const wait = async () => {
      await loadSettingsWhenMissing(store);
      statuses.push(store.getState().status);
    };
    const first = [wait(), wait()];
    await new Promise<void>((resolve) => setTimeout(resolve, 0));
    expect(statuses).toEqual([]);
    reads[0].reject(new SettingsError({ code: "readFailed" }));
    await Promise.all(first);
    expect(statuses).toEqual(["error", "error"]);
    const second = wait();
    reads[1].resolve({ settings: testSettings(), seeded: false });
    await second;
    expect(statuses).toEqual(["error", "error", "ready"]);
    // With a document there is nothing to wait for.
    await wait();
    expect(load).toHaveBeenCalledTimes(2);
  });

  it("shares the read with the open step of Export, which waits for it, and keeps a document that came during it", async () => {
    // The stores of the page, with the defaults of Export. Read A succeeds with revision 1. A
    // second read would fail.
    settingsStore.getState().reset();
    const readA = deferred<unknown>();
    const invokeMock = vi.mocked(invoke);
    invokeMock.mockReset();
    let reads = 0;
    invokeMock.mockImplementation((command) => {
      if (command !== "load_settings") {
        return Promise.reject(new Error(`unexpected command ${command}`));
      }
      reads += 1;
      return reads === 1
        ? readA.promise
        : Promise.reject(new SettingsError({ code: "readFailed" }));
    });
    void loadSettingsWhenMissing(settingsStore);
    // The Settings window writes revision 2, and the main window adopts it while A runs.
    settingsStore.getState().adoptExternal({ ...testSettings(), revision: 2 });
    // The store shows the adopted document only when read A settles, so Export finds no
    // document and asks for a read.
    expect(settingsStore.getState().settings).toBeNull();
    // Export opens with no media, so it stops after the read of the settings.
    const reportError = vi.fn();
    const exported = runExportFlow({
      setModalOpen: vi.fn(),
      filterName: "Video Files",
      audioFilterName: "Audio Files",
      getExportState: () => ({ status: "idle", tracking: false }),
      getMedia: () => null,
      reportError,
      publishScope: () => undefined,
    });
    await new Promise<void>((resolve) => setTimeout(resolve, 0));
    // Export waits for read A.
    expect(reportError).not.toHaveBeenCalled();
    readA.resolve({ settings: testSettings(), seeded: false });
    await exported;
    expect(reportError).toHaveBeenCalledWith(
      expect.objectContaining({ code: "sourceNotFound" }),
    );
    expect(reads).toBe(1);
    expect(settingsStore.getState()).toMatchObject({ status: "ready", error: null });
    expect(settingsStore.getState().settings?.revision).toBe(2);
    expect(presetStateOf(settingsStore)).toBe("ready");
    settingsStore.getState().reset();
  });

  it("does not read the settings when the page has a document, also with no preset", async () => {
    const load = vi.fn(() =>
      Promise.resolve({ settings: testSettings(), seeded: false }),
    );
    for (const settings of [testSettings(), testSettings([])]) {
      const store = createSettingsStore(
        { loadSettings: load },
        { settings, status: "ready" },
      );
      void loadSettingsWhenMissing(store);
      expect(store.getState().status).toBe("ready");
    }
    await new Promise<void>((resolve) => setTimeout(resolve, 0));
    expect(load).not.toHaveBeenCalled();
    const empty = createSettingsStore(
      { loadSettings: load },
      { settings: testSettings([]), status: "ready" },
    );
    expect(presetStateOf(empty)).toBe("none");
  });
});

describe("the edited video of the stores of the page", () => {
  const originalFile = projectStore.getState().file;

  function loadPageStores(): void {
    const loaded = timelineStore
      .getState()
      .loadSequence(
        TWO_CLIPS,
        [testSource("A"), testSource("B", { n: 1, d: 90000 })],
        [...TWO_SEGMENTS],
      );
    expect(loaded.ok).toBe(true);
    mediaStore.setState({
      sources: {
        A: testImported("/a.mp4", 10, 1),
        B: testImported("/b.mov", 20, 2),
      },
    });
    settingsStore.setState({ settings: testSettings(), status: "ready" });
  }

  afterEach(() => {
    timelineStore.getState().clearTimeline();
    mediaStore.setState({ sources: {} });
    settingsStore.getState().reset();
    projectStore.setState({ file: originalFile });
  });

  it("reads the timeline, the media and the settings", () => {
    loadPageStores();
    const edited = readEditedVideoNow();
    expect(edited).toMatchObject({ segmentCount: 2, presetState: "ready" });
    expect(edited.pieces?.map((piece) => piece.sourceId)).toEqual(["A", "A", "B"]);
  });

  it("reads the names for the suggested file name: the project file and the first source", () => {
    loadPageStores();
    expect(readSubtitleNameFacts()).toEqual({
      projectFileName: null,
      proposedPath: null,
      firstSourceFileName: "a.mp4",
    });
    projectStore.setState({ file: { path: "/work/talk.qcproj", name: "talk.qcproj" } });
    expect(readSubtitleNameFacts().projectFileName).toBe("talk.qcproj");
  });
});
