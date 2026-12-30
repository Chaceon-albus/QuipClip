/**
 * The requests of the subtitle window over the stores of the page (ADR 094, ADR 095): the video of a
 * source, the read of the settings, an import and an edit that each part of the page sees at once,
 * the times at which the page takes no edit, and Undo of an edit.
 */

import { invoke } from "@tauri-apps/api/core";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { nativeContextMenuState } from "@/components/layout/nativeContextMenuState";
import { quitGuard } from "@/components/layout/quitGuardController";
import { runShortcutAction } from "@/components/layout/useKeyboardShortcuts";
import { subtitleTextStore } from "@/components/preview/subtitleTextStore";
import { segmentTrimSession } from "@/components/timeline/segmentTrimSession";
import { audioOverrideStore } from "@/features/media/audioOverrideStore";
import { getSourceRevisionKey } from "@/features/media/sourceIdentity";
import { mediaStore } from "@/features/media/store";
import { playbackStore } from "@/features/playback/store";
import { projectContentOf } from "@/features/project/document";
import { isProjectModified, projectStore } from "@/features/project/store";
import { numberOfSubtitles } from "@/features/speech/result/number";
import { settingsStore } from "@/features/settings/store";
import { recognitionResultStore } from "@/features/speech/result/store";
import type {
  SubtitleEditRequest,
  SubtitlesRequest,
  SubtitlesToReplace,
} from "@/features/speech/subtitlesWindow";
import { timelineStore } from "@/features/timeline/store";
import { TEST_LINUX, TEST_MACOS } from "@/lib/platformTestSupport";
import { trackSystemFileDialog } from "@/lib/systemFileDialog";
import {
  recognizeSpeechDialogStore,
  type RecognizeSpeechPhase,
} from "./recognizeSpeechDialogController";
import { readSubtitledVideos } from "./saveSubtitlesDialogPage";
import { originalVideoRequest } from "./saveSubtitlesModel";
import {
  pts,
  SECOND_STREAM,
  testImported,
  testResult,
  testSettings,
  testSource,
  TWO_CLIPS,
  TWO_SEGMENTS,
} from "./speechTestSupport";
import { readSubtitleListFacts } from "./subtitlesWindowPage";
import { subtitleGroupsOf } from "./subtitlesWindowList";
import {
  readClipVideo,
  isRecognizeSpeechOnTop,
  readRecognizableVideo,
  readTimelineVideo,
  subtitlesWindowRequests,
} from "./subtitlesWindowRequestsPage";

vi.mock("@tauri-apps/api/core", () => ({
  invoke: vi.fn(),
}));

const A = testImported("/a.mp4", 10, 1);
const B = testImported("/b.mov", 20, 2);

const IMPORT: SubtitlesRequest = {
  kind: "import",
  sourceId: "A",
  cues: [{ startMs: 100, endMs: 900, text: "new" }],
  replaces: null,
};

/** Serves `request` through a fake Rust, and gives the answers and the names of the commands. */
async function serve(
  request: SubtitlesRequest,
  commands: Record<string, () => unknown> = {},
) {
  const answers: unknown[] = [];
  const names: string[] = [];
  vi.mocked(invoke).mockImplementation((name, args) => {
    names.push(name);
    switch (name) {
      case "take_subtitles_request":
        return Promise.resolve(request);
      case "answer_subtitles_request":
        answers.push((args as { answer: unknown }).answer);
        return Promise.resolve(true);
      default: {
        const command = commands[name];
        return command === undefined
          ? Promise.reject(new Error(`no command ${name}`))
          : Promise.resolve().then(command);
      }
    }
  });
  await subtitlesWindowRequests.serve(3);
  return { answers, names };
}

beforeEach(() => {
  settingsStore.setState({ settings: testSettings(), status: "ready" });
  const loaded = timelineStore
    .getState()
    .loadSequence(TWO_CLIPS, [testSource("A"), testSource("B")], TWO_SEGMENTS);
  expect(loaded.ok).toBe(true);
  mediaStore.setState({ sources: { A, B } });
});

afterEach(() => {
  timelineStore.getState().clearTimeline();
  mediaStore.setState({ sources: {} });
  audioOverrideStore.getState().replaceOverrides({});
  settingsStore.getState().reset();
  recognizeSpeechDialogStore.setState({ open: false, phase: { kind: "idle" } });
  vi.mocked(invoke).mockReset();
});

describe("readTimelineVideo", () => {
  it("gives the media and the audio track of a source that a clip has, and nothing else", () => {
    audioOverrideStore.getState().replaceOverrides({ A: SECOND_STREAM });
    expect(readTimelineVideo("A")).toEqual({ media: A, override: SECOND_STREAM });
    expect(readTimelineVideo("B")).toEqual({ media: B, override: undefined });
    // The media stay for an Undo after the removal of a clip.
    timelineStore.getState().removeClip(0);
    expect(mediaStore.getState().sources.A).toBe(A);
    expect(readTimelineVideo("A")).toBeNull();
    expect(readTimelineVideo("C")).toBeNull();
    expect(readClipVideo("a1")).toBeNull();
    expect(readClipVideo("b1")).toEqual({ media: B, override: undefined });
  });
});

describe("the Recognize Speech dialog for the subtitle window (ADR 111)", () => {
  const recognize = async (sourceId: string | null): Promise<unknown> => {
    const { answers } = await serve({ kind: "recognize", sourceId });
    expect(answers).toHaveLength(1);
    return (answers[0] as { answer: unknown }).answer;
  };
  const BUSY = { kind: "refused", reason: "busy" };

  beforeEach(() => {
    vi.stubGlobal("navigator", { userAgent: TEST_MACOS.userAgent });
  });

  afterEach(() => {
    vi.unstubAllGlobals();
    recognizeSpeechDialogStore.setState({ target: null });
  });

  it("is for the first clip of the file, and needs an audio track as the menu of the clip does", () => {
    const [a1, b1] = TWO_CLIPS;
    const loaded = timelineStore
      .getState()
      .loadSequence(
        [a1, b1, { ...b1, id: "b2" }],
        [testSource("A"), testSource("B")],
        [],
      );
    expect(loaded.ok).toBe(true);
    expect(readRecognizableVideo("B")).toEqual({
      target: { sourceId: "B", clipId: "b1", name: B.fileName },
      hasAudio: true,
    });
    mediaStore.setState({
      sources: { A, B: { ...B, probe: { ...B.probe, audio: null } } },
    });
    expect(readRecognizableVideo("B")?.hasAudio).toBe(false);
    vi.stubGlobal("navigator", { userAgent: TEST_LINUX.userAgent });
    expect(readRecognizableVideo("A")?.hasAudio).toBe(false);
    timelineStore.getState().removeClip(0);
    expect(readRecognizableVideo("A")).toBeNull();
    expect(readRecognizableVideo("C")).toBeNull();
  });

  it("opens for the file, and a second request for it finds it open", async () => {
    expect(await recognize("B")).toEqual({ kind: "opened" });
    const opened = recognizeSpeechDialogStore.getState();
    expect(opened).toMatchObject({
      open: true,
      phase: { kind: "idle" },
      target: { sourceId: "B", clipId: "b1", name: B.fileName },
    });
    expect(await recognize("B")).toEqual({ kind: "opened" });
    expect(await recognize("A")).toEqual(BUSY);
    expect(recognizeSpeechDialogStore.getState()).toBe(opened);
  });

  it("does not open while a menu is open, or from the start to the end of a flow of the quit guard", async () => {
    const menu = nativeContextMenuState.open();
    expect(await recognize("B")).toEqual(BUSY);
    menu.close();
    // The timeline has segments, so Clear Timeline asks.
    quitGuard.requestClear();
    expect(await recognize("B")).toEqual(BUSY);
    quitGuard.cancel();
    expect(recognizeSpeechDialogStore.getState().open).toBe(false);
    expect(await recognize("B")).toEqual({ kind: "opened" });
  });
});

describe("isRecognizeSpeechOnTop", () => {
  /** The number of the dialogs and menus that the document has, with the open Recognize Speech dialog. */
  const setLayers = (length: number) => {
    vi.stubGlobal("document", { querySelectorAll: () => ({ length }) });
  };
  afterEach(() => {
    vi.unstubAllGlobals();
  });

  it("is true for the dialog alone, and false with another dialog or a menu over it", async () => {
    setLayers(1);
    expect(isRecognizeSpeechOnTop()).toBe(true);
    setLayers(2);
    expect(isRecognizeSpeechOnTop()).toBe(false);
    setLayers(1);
    const menu = nativeContextMenuState.open();
    expect(isRecognizeSpeechOnTop()).toBe(false);
    menu.close();
    const dialog = trackSystemFileDialog(() => {
      expect(isRecognizeSpeechOnTop()).toBe(false);
      return Promise.resolve();
    });
    await dialog;
    expect(isRecognizeSpeechOnTop()).toBe(true);
  });

  it("is false during a flow of the quit guard, also in a step with no dialog", () => {
    setLayers(1);
    const canOpen = vi.spyOn(quitGuard, "canOpen").mockReturnValue(false);
    expect(isRecognizeSpeechOnTop()).toBe(false);
    canOpen.mockRestore();
    expect(isRecognizeSpeechOnTop()).toBe(true);
  });
});

describe("an import into the stores of the page", () => {
  it("shows in Save Subtitles at once, with no engine and no language, also while a menu is open", async () => {
    const menu = nativeContextMenuState.open();
    const { answers } = await serve(IMPORT);
    menu.close();
    expect(answers).toEqual([
      { number: 3, answer: { kind: "imported", count: 1, leftOut: 0 } },
    ]);
    const [video] = readSubtitledVideos();
    expect(video).toMatchObject({
      sourceId: "A",
      result: { engine: null, language: null },
    });
    expect(originalVideoRequest(video, "json")).toMatchObject({
      cues: [{ startMs: 100, endMs: 900, text: "new" }],
      engine: null,
      language: null,
    });
  });

  it("is refused while a recognition of the same audio runs", async () => {
    const running: RecognizeSpeechPhase = {
      kind: "running",
      job: 1,
      engine: "funAsrNano",
      language: "en",
      duration: "00:00:10",
      audioKey: testResult(A).audioKey,
      replacesChanges: false,
      preparing: null,
      progress: null,
      before: { kind: "idle" },
    };
    recognizeSpeechDialogStore.setState({ phase: running });
    expect((await serve(IMPORT)).answers).toEqual([
      { number: 3, answer: { kind: "refused", reason: "recognitionRuns" } },
    ]);
    expect(recognitionResultStore.getState().results.size).toBe(0);
  });
});

describe("an export of the edited video of the stores of the page", () => {
  const request: SubtitlesRequest = { kind: "export", form: "editedVideo" };

  beforeEach(() => {
    const { keep, removals } = recognitionResultStore.getState();
    keep(testResult(A), removals);
  });

  it("reads no settings when the page has them", async () => {
    const { answers, names } = await serve(request, {
      export_piece_starts: () => ({ starts: [0, 1, 3] }),
    });
    expect(names).toEqual([
      "take_subtitles_request",
      "export_piece_starts",
      "answer_subtitles_request",
    ]);
    expect(answers).toMatchObject([
      { answer: { kind: "ready", suggestedName: "a.srt", videosWithoutSubtitles: 1 } },
    ]);
  });

  it("waits for a read of the settings that fails, and says so", async () => {
    settingsStore.getState().reset();
    const { answers, names } = await serve(request);
    expect(names).toContain("load_settings");
    expect(answers).toEqual([
      {
        number: 3,
        answer: { kind: "refused", form: "editedVideo", reason: "settingsFailed" },
      },
    ]);
  });
});

describe("an edit of the stores of the page (ADR 095)", () => {
  const CUES = [
    { startMs: 1000, endMs: 2000, text: "one" },
    { startMs: 2000, endMs: 3000, text: "two" },
  ];

  /** The answer after a change. No subtitle window is open here, so no list has the change. */
  const EDITED = { kind: "edited", revision: 0 };

  const resultOfA = () =>
    recognitionResultStore.getState().results.get(testResult(A).audioKey);
  const textsOfA = () => resultOfA()?.cues.map(({ text }) => text);

  /** The request for the cue with the number `index` of the clip `a1`, as the list names it. */
  const requestFor = (index: number, text: string | null): SubtitleEditRequest => {
    const group = subtitleGroupsOf(readSubtitleListFacts()).groups.find(
      ({ clipId }) => clipId === "a1",
    );
    const row = group?.rows[index];
    if (group === undefined || row === undefined) {
      throw new Error("the list has no such row");
    }
    const { subtitles } = group;
    const { startMs, endMs } = row;
    return { kind: "edit", clipId: "a1", subtitles, startMs, endMs, text };
  };
  const edit = async (index: number, text: string | null): Promise<unknown> => {
    const { answers } = await serve(requestFor(index, text));
    expect(answers).toHaveLength(1);
    return (answers[0] as { answer: unknown }).answer;
  };
  const undo = () => runShortcutAction("undo", { repeat: false });
  const redo = () => runShortcutAction("redo", { repeat: false });

  beforeEach(() => {
    const { keep, removals } = recognitionResultStore.getState();
    keep(testResult(A, { cues: CUES }), removals);
  });

  afterEach(() => {
    vi.restoreAllMocks();
    playbackStore.getState().reset();
  });

  it("shows in the list, in Save Subtitles and on the preview, and so does a deletion", async () => {
    timelineStore.getState().setAttachedClip("a1");
    playbackStore.setState({
      attachedSourceRevisionKey: getSourceRevisionKey(A),
      isAttached: true,
      isReady: true,
      calibrationStatus: "ready",
      presentedFrame: { mediaTime: 1.5, inferredSourcePts: pts("1500") },
    });
    expect(subtitleTextStore.getState().text).toBe("one");

    expect(await edit(0, " ONE \n\n line ")).toEqual(EDITED);
    const rows = () => subtitleGroupsOf(readSubtitleListFacts()).groups[0]?.rows ?? [];
    expect(rows().map(({ text }) => text)).toEqual(["ONE\nline", "two"]);
    expect(subtitleTextStore.getState().text).toBe("ONE\nline");
    const [video] = readSubtitledVideos();
    expect(originalVideoRequest(video, "srt").cues).toEqual([
      { startMs: 1000, endMs: 2000, text: "ONE\nline" },
      CUES[1],
    ]);

    expect(await edit(0, null)).toEqual(EDITED);
    expect(rows().map(({ text }) => text)).toEqual(["two"]);
    expect(subtitleTextStore.getState().text).toBeNull();
    expect(originalVideoRequest(readSubtitledVideos()[0], "srt").cues).toEqual([
      CUES[1],
    ]);

    // A video with no cue left has no subtitles.
    expect(await edit(0, null)).toEqual(EDITED);
    expect(resultOfA()?.cues).toEqual([]);
    expect(readSubtitledVideos()).toEqual([]);
    expect(readSubtitleListFacts()).toMatchObject({
      clips: [],
      videos: [{ hasSubtitles: false }, { hasSubtitles: false }],
    });
    undo();
    expect(rows().map(({ text }) => text)).toEqual(["two"]);
  });

  it("does nothing to another audio track whose cue has the same times", async () => {
    const request = requestFor(0, "ONE");
    audioOverrideStore.getState().replaceOverrides({ A: SECOND_STREAM });
    const other = testResult(A, { cues: CUES }, SECOND_STREAM);
    const { keep, removals } = recognitionResultStore.getState();
    keep(other, removals);
    expect((await serve(request)).answers).toEqual([
      { number: 3, answer: { kind: "gone" } },
    ]);
    expect(recognitionResultStore.getState().results.get(other.audioKey)).toBe(other);
    expect(textsOfA()).toEqual(["one", "two"]);
    // With the track of the request again, the same request works.
    audioOverrideStore.getState().replaceOverrides({});
    expect((await serve(request)).answers).toEqual([{ number: 3, answer: EDITED }]);
    expect(textsOfA()).toEqual(["ONE", "two"]);
  });

  describe("gets the answer busy", () => {
    const expectBusy = async () => {
      expect(await edit(0, "ONE")).toEqual({ kind: "busy" });
      expect(await edit(0, null)).toEqual({ kind: "busy" });
      expect(textsOfA()).toEqual(["one", "two"]);
      expect(timelineStore.getState().canUndo).toBe(false);
    };

    it("while a dialog or a menu is open", async () => {
      const menu = nativeContextMenuState.open();
      await expectBusy();
      menu.close();
      expect(await edit(0, "ONE")).toEqual(EDITED);
    });

    it("while a file dialog of the system is open", async () => {
      let close: () => void = () => undefined;
      const open = trackSystemFileDialog(
        () =>
          new Promise<void>((resolve) => {
            close = resolve;
          }),
      );
      await expectBusy();
      close();
      await open;
      expect(await edit(0, "ONE")).toEqual(EDITED);
    });

    it("while a drag trims the edge of a segment", async () => {
      const dragging = vi.spyOn(segmentTrimSession, "isDragging").mockReturnValue(true);
      await expectBusy();
      // Undo does nothing then either.
      dragging.mockReturnValue(false);
      expect(await edit(0, "ONE")).toEqual(EDITED);
      dragging.mockReturnValue(true);
      undo();
      expect(textsOfA()).toEqual(["ONE", "two"]);
    });

    it("from the start to the end of a flow of the quit guard", async () => {
      // The timeline has segments, so Clear Timeline asks.
      quitGuard.requestClear();
      expect(quitGuard.store.getState().prompt).not.toBeNull();
      await expectBusy();
      quitGuard.cancel();
      expect(await edit(0, "ONE")).toEqual(EDITED);
    });
  });

  it("is taken back and made again in one order with an edit of a segment, whose selection stays", async () => {
    const nameOfX = () =>
      timelineStore.getState().sequenceSegments.find(({ id }) => id === "x")?.name;
    // The preview shows a source that is ready, as the edit of a segment needs it.
    playbackStore.setState({
      attachedSourceRevisionKey: getSourceRevisionKey(A),
      isAttached: true,
      isReady: true,
    });
    await edit(0, "first");
    timelineStore.getState().renameSegment("x", "Intro");
    await edit(1, "second");
    timelineStore.getState().selectSegment("y");
    const { clips } = timelineStore.getState();

    timelineStore.getState().undo();
    expect([textsOfA(), nameOfX()]).toEqual([["first", "two"], "Intro"]);
    expect(timelineStore.getState().selectedSegmentIds).toEqual(["y"]);
    timelineStore.getState().undo();
    expect([textsOfA(), nameOfX()]).toEqual([["first", "two"], undefined]);
    timelineStore.getState().undo();
    expect([textsOfA(), nameOfX()]).toEqual([["one", "two"], undefined]);
    timelineStore.getState().redo();
    timelineStore.getState().redo();
    timelineStore.getState().redo();
    expect([textsOfA(), nameOfX()]).toEqual([["first", "second"], "Intro"]);
    expect(timelineStore.getState().clips).toBe(clips);
  });

  it("is taken back and made again by the keys while no preview is ready", async () => {
    expect(playbackStore.getState().isReady).toBe(false);
    timelineStore.getState().renameSegment("x", "Intro");
    await edit(0, "ONE");
    undo();
    expect(textsOfA()).toEqual(["one", "two"]);
    redo();
    expect(textsOfA()).toEqual(["ONE", "two"]);
    undo();
    // The step before it is an edit of a segment, which needs the preview (ADR 026).
    undo();
    expect(timelineStore.getState().sequenceSegments[0].name).toBe("Intro");
  });

  it("comes back with Undo of Clear Timeline, and then its own Undo works", async () => {
    await edit(0, "ONE");
    const { subtitles } = requestFor(0, null);
    timelineStore.getState().clearTimeline();
    expect(recognitionResultStore.getState().results.size).toBe(0);
    undo();
    expect(timelineStore.getState().clips).toHaveLength(2);
    expect(textsOfA()).toEqual(["ONE", "two"]);
    expect(requestFor(0, null).subtitles).toBe(subtitles);
    undo();
    expect(textsOfA()).toEqual(["one", "two"]);
  });

  it("leaves the history when a recognition or an import replaces the subtitles", async () => {
    await edit(0, "ONE");
    await edit(1, "TWO");
    undo();
    const { keep, removals } = recognitionResultStore.getState();
    keep(testResult(A, { cues: CUES.slice(0, 1) }), removals);
    expect(timelineStore.getState()).toMatchObject({ canUndo: false, canRedo: false });

    await edit(0, "ONE");
    const before = resultOfA();
    if (before === undefined) {
      throw new Error("the video has a result");
    }
    const { answers } = await serve({ ...IMPORT, replaces: null });
    expect(answers).toMatchObject([{ answer: { kind: "hasSubtitles", count: 1 } }]);
    const { result, hasChanges } = (answers[0] as { answer: SubtitlesToReplace })
      .answer;
    expect(timelineStore.getState().canUndo).toBe(true);
    await serve({ ...IMPORT, replaces: { result, hasChanges } });
    expect(timelineStore.getState()).toMatchObject({ canUndo: false, canRedo: false });
    expect(textsOfA()).toEqual(["new"]);
    const after = resultOfA();
    expect(after && numberOfSubtitles(after)).not.toBe(numberOfSubtitles(before));
  });

  it("does not make the project modified, and neither do its Undo and its Redo", async () => {
    const content = () =>
      projectContentOf(
        timelineStore.getState(),
        audioOverrideStore.getState().overrides,
      );
    const { identity } = projectStore.getState();
    const file = { path: "/projects/cut.qcproj", name: "cut.qcproj" };
    expect(
      projectStore.getState().completeSave({ file, savedContent: content(), identity }),
    ).toBe(true);
    const isModified = () => isProjectModified(projectStore.getState(), content());
    expect(isModified()).toBe(false);
    await edit(0, "ONE");
    expect(isModified()).toBe(false);
    undo();
    expect(isModified()).toBe(false);
    redo();
    expect(isModified()).toBe(false);
    timelineStore.getState().renameSegment("x", "Intro");
    expect(isModified()).toBe(true);
  });
});
