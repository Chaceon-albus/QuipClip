/**
 * The Save Subtitles dialog of the page (ADR 091, "Save Subtitles"): the videos and the edited video
 * of the stores of the page, the read of the settings, and the two commands. Only the call of
 * `save_subtitles` counts as a file dialog of the system.
 */

import { invoke } from "@tauri-apps/api/core";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { audioOverrideStore } from "@/features/media/audioOverrideStore";
import { mediaStore } from "@/features/media/store";
import { settingsStore } from "@/features/settings/store";
import { editSubtitle } from "@/features/speech/result/edit";
import { recognitionResultStore } from "@/features/speech/result/store";
import type { SpeechRecognitionResult } from "@/features/speech/result/types";
import { readUnexportedSubtitles } from "@/features/speech/result/unexportedNow";
import { timelineStore } from "@/features/timeline/store";
import { TEST_MACOS, TEST_PLATFORMS } from "@/lib/platformTestSupport";
import { isSystemFileDialogOpen } from "@/lib/systemFileDialog";
import {
  readSaveSubtitlesOffer,
  readSubtitledVideos,
  saveSubtitlesDialog,
} from "./saveSubtitlesDialogPage";
import {
  SECOND_STREAM,
  testImported,
  testResult,
  testSegment,
  testSettings,
  testSource,
  TWO_CLIPS,
} from "./speechTestSupport";

vi.mock("@tauri-apps/api/core", () => ({
  invoke: vi.fn(),
}));

const A = testImported("/a.mp4", 10, 1);
const B = testImported("/b.mov", 20, 2);

/** Stores `result`, as a recognition that finished does. */
function keep(result: SpeechRecognitionResult): void {
  const results = recognitionResultStore.getState();
  expect(results.keep(result, results.removals)).toBe(true);
}

const phase = () => saveSubtitlesDialog.store.getState().phase;
const videoIds = () => readSubtitledVideos().map((video) => video.sourceId);

beforeEach(() => {
  vi.stubGlobal("navigator", { userAgent: TEST_MACOS.userAgent });
  vi.mocked(invoke).mockReset();
  settingsStore.setState({ settings: testSettings(), status: "ready" });
  const loaded = timelineStore
    .getState()
    .loadSequence(TWO_CLIPS, [testSource("A"), testSource("B")], []);
  expect(loaded.ok).toBe(true);
  mediaStore.setState({ sources: { A, B } });
});

afterEach(() => {
  saveSubtitlesDialog.close();
  timelineStore.getState().clearTimeline();
  mediaStore.setState({ sources: {} });
  audioOverrideStore.getState().replaceOverrides({});
  settingsStore.getState().reset();
  vi.unstubAllGlobals();
});

describe("the videos of the page", () => {
  it("follow the results, the audio tracks and the clips", () => {
    expect(videoIds()).toEqual([]);
    keep(testResult(B));
    keep(testResult(A));
    expect(videoIds()).toEqual(["A", "B"]);
    audioOverrideStore.getState().replaceOverrides({ A: SECOND_STREAM });
    expect(videoIds()).toEqual(["B"]);
    audioOverrideStore.getState().replaceOverrides({});
    expect(videoIds()).toEqual(["A", "B"]);
    // The removal of a clip keeps its result, so an Undo finds it again.
    timelineStore.getState().removeClip(0);
    expect(videoIds()).toEqual(["B"]);
    timelineStore.getState().undo();
    expect(videoIds()).toEqual(["A", "B"]);
    // The Undo of Clear Timeline brings the results back with the clips (ADR 095).
    timelineStore.getState().clearTimeline();
    expect(videoIds()).toEqual([]);
    timelineStore.getState().undo();
    expect(timelineStore.getState().clips).toHaveLength(2);
    expect(videoIds()).toEqual(["A", "B"]);
    timelineStore.getState().redo();
    expect(videoIds()).toEqual([]);
  });
});

describe("the edited video of the page", () => {
  /** Two segments on `A`, from 0 s to 2 s and from 1 s to 3 s. */
  function markSegments(): void {
    const loaded = timelineStore
      .getState()
      .loadSequence(
        TWO_CLIPS,
        [testSource("A"), testSource("B")],
        [
          testSegment("x", "a1", "0", "a1", "2000"),
          testSegment("y", "a1", "1000", "a1", "3000"),
        ],
      );
    expect(loaded.ok).toBe(true);
  }

  it("follows the segments, the results and the settings", () => {
    keep(testResult(A));
    expect(readSaveSubtitlesOffer().editedVideo).toMatchObject({
      reason: "noSegments",
    });
    // The load removes the results.
    markSegments();
    expect(readSaveSubtitlesOffer().editedVideo).toMatchObject({
      reason: "noSubtitles",
      videosWithoutSubtitles: 1,
    });
    keep(testResult(A));
    expect(readSaveSubtitlesOffer().editedVideo).toMatchObject({
      kind: "ready",
      videosWithoutSubtitles: 0,
    });
    settingsStore.getState().reset();
    expect(readSaveSubtitlesOffer().editedVideo).toMatchObject({
      reason: "loadingSettings",
    });
  });

  it("reads the settings at the open when the page has none, and then offers the edited video", async () => {
    markSegments();
    keep(testResult(A));
    settingsStore.getState().reset();
    vi.mocked(invoke).mockImplementation((command) => {
      expect(command).toBe("load_settings");
      return Promise.resolve({ settings: testSettings(), seeded: false });
    });
    saveSubtitlesDialog.open();
    expect(readSaveSubtitlesOffer().editedVideo).toMatchObject({
      reason: "loadingSettings",
    });
    await vi.waitFor(() => {
      expect(readSaveSubtitlesOffer().editedVideo.kind).toBe("ready");
    });
    expect(vi.mocked(invoke)).toHaveBeenCalledTimes(1);
  });

  describe("while a recognition behind the editor ends (ADR 110)", () => {
    /** The commands that Save sends, after the open and the changes of `during`. */
    async function savedAfter(during: () => void | Promise<void>): Promise<unknown[]> {
      saveSubtitlesDialog.open();
      await during();
      const calls: unknown[] = [];
      vi.mocked(invoke).mockImplementation((command, args) => {
        calls.push(command === "save_subtitles" ? args : command);
        return Promise.reject(new Error("the test saves nothing"));
      });
      await saveSubtitlesDialog.save();
      return calls;
    }
    const original = (suggestedName: string) => [
      { request: expect.objectContaining({ suggestedName }) as unknown },
    ];

    it("keeps the original file of the open when the marked segments get their first subtitles", async () => {
      markSegments();
      keep(testResult(B));
      expect(
        await savedAfter(() => {
          keep(testResult(A));
          expect(readSaveSubtitlesOffer().editedVideo.kind).toBe("ready");
        }),
      ).toEqual(original("b.srt"));
    });

    it("keeps it also when the read of the settings ends first", async () => {
      markSegments();
      keep(testResult(B));
      settingsStore.getState().reset();
      vi.mocked(invoke).mockResolvedValue({ settings: testSettings(), seeded: false });
      expect(
        await savedAfter(async () => {
          await vi.waitFor(() => {
            expect(readSaveSubtitlesOffer().editedVideo).toMatchObject({
              reason: "noSubtitles",
            });
          });
          keep(testResult(A));
        }),
      ).toEqual(original("b.srt"));
    });

    it("lets the end of the read of the settings select the edited version, also with a new result", async () => {
      markSegments();
      keep(testResult(B));
      settingsStore.getState().reset();
      let load!: (answer: unknown) => void;
      vi.mocked(invoke).mockReturnValue(
        new Promise((resolve) => {
          load = resolve;
        }),
      );
      expect(
        await savedAfter(async () => {
          keep(testResult(A));
          expect(readSaveSubtitlesOffer().editedVideo).toMatchObject({
            reason: "loadingSettings",
          });
          load({ settings: testSettings(), seeded: false });
          await vi.waitFor(() => {
            expect(readSaveSubtitlesOffer().editedVideo.kind).toBe("ready");
          });
        }),
      ).toEqual(["export_piece_starts"]);
    });

    it("does not go back to the edited version after an import took its subtitles away", async () => {
      const loaded = timelineStore
        .getState()
        .loadSequence(
          TWO_CLIPS,
          [testSource("A"), testSource("B")],
          [
            testSegment("x", "a1", "0", "a1", "2000"),
            testSegment("y", "b1", "0", "b1", "2000"),
          ],
        );
      expect(loaded.ok).toBe(true);
      keep(testResult(A));
      expect(
        await savedAfter(() => {
          expect(readSaveSubtitlesOffer().editedVideo.kind).toBe("ready");
          // No cue of the import is inside the segment of `A`.
          keep(testResult(A, { cues: [{ startMs: 5000, endMs: 6000, text: "late" }] }));
          expect(readSaveSubtitlesOffer().editedVideo.kind).toBe("blocked");
          keep(testResult(B));
          expect(readSaveSubtitlesOffer().editedVideo.kind).toBe("ready");
        }),
      ).toEqual(original("a.srt"));
    });

    it("keeps the edited version of the open when a new result replaces its subtitles", async () => {
      markSegments();
      keep(testResult(A));
      expect(await savedAfter(() => keep(testResult(A)))).toEqual([
        "export_piece_starts",
      ]);
    });
  });

  it("sends export_piece_starts, which opens no file dialog, and then save_subtitles", async () => {
    markSegments();
    keep(testResult(A));
    const calls: [command: string, fileDialogOpen: boolean][] = [];
    vi.mocked(invoke).mockImplementation((command) => {
      calls.push([command, isSystemFileDialogOpen()]);
      return Promise.resolve(
        command === "export_piece_starts"
          ? { starts: [0, 2] }
          : { path: "/work/a.srt" },
      );
    });
    saveSubtitlesDialog.open();
    await saveSubtitlesDialog.save();
    expect(calls).toEqual([
      ["export_piece_starts", false],
      ["save_subtitles", true],
    ]);
    const [starts, save] = vi.mocked(invoke).mock.calls.map(([, args]) => args);
    expect(starts).toMatchObject({
      request: {
        pieces: [
          { sourceId: "A", inPts: "0", outPts: "2000" },
          { sourceId: "A", inPts: "1000", outPts: "3000" },
        ],
        segmentCount: 2,
      },
    });
    // The cue from 1 s to 2 s is in both segments.
    expect(save).toEqual({
      request: {
        format: "srt",
        cues: [
          { startMs: 1000, endMs: 2000, text: "one" },
          { startMs: 2000, endMs: 3000, text: "one" },
        ],
        suggestedName: "a.srt",
      },
    });
    expect(phase()).toEqual({ kind: "closed" });
  });

  it("shows a failure of export_piece_starts in the dialog, and sends no save_subtitles", async () => {
    markSegments();
    keep(testResult(A));
    vi.mocked(invoke).mockRejectedValue({ code: "sourceNotFound", detail: "/a.mp4" });
    saveSubtitlesDialog.open();
    await saveSubtitlesDialog.save();
    expect(vi.mocked(invoke)).toHaveBeenCalledTimes(1);
    expect(phase()).toMatchObject({
      kind: "open",
      saving: null,
      failure: { step: "starts", code: "sourceNotFound", detail: "/a.mp4" },
    });
  });
});

describe("a save of subtitles that the user edited (ADR 095)", () => {
  /** Gives the one subtitle of the result of `media` the text. */
  function edit(media: typeof A, text: string): void {
    const { results, edit: store } = recognitionResultStore.getState();
    const before = results.get(testResult(media).audioKey);
    if (before === undefined) {
      throw new Error("no result");
    }
    const changed = editSubtitle(before, before.cues[0], text);
    if (changed.kind !== "edited") {
      throw new Error(changed.kind);
    }
    expect(store(before, changed.result)).toBe(true);
  }

  const videosWithChanges = () => readUnexportedSubtitles().videos;

  it("ends the question for the subtitles in the file, and a failed save does not", async () => {
    keep(testResult(A));
    keep(testResult(B));
    edit(A, "ONE");
    edit(B, "ONE");
    expect(videosWithChanges()).toBe(2);
    saveSubtitlesDialog.open("A");
    vi.mocked(invoke).mockRejectedValueOnce({ code: "writeFailed", detail: "" });
    await saveSubtitlesDialog.save();
    expect(videosWithChanges()).toBe(2);
    vi.mocked(invoke).mockResolvedValue({ path: "/work/a.srt" });
    await saveSubtitlesDialog.save();
    expect(phase()).toEqual({ kind: "closed" });
    // The file of the original video has the subtitles of A only.
    expect(videosWithChanges()).toBe(1);
  });

  it("of the edited video writes what its segments give", async () => {
    // The subtitle is from 1 s to 2 s. The segment `y` has it, and `x` does not.
    for (const [segment, videos] of [
      [testSegment("x", "a1", "3000", "a1", "4000"), 1],
      [testSegment("y", "a1", "0", "a1", "2000"), 0],
    ] as const) {
      const other = testSegment("z", "b1", "0", "b1", "2000");
      const loaded = timelineStore
        .getState()
        .loadSequence(TWO_CLIPS, [testSource("A"), testSource("B")], [segment, other]);
      expect(loaded.ok).toBe(true);
      keep(testResult(A));
      keep(testResult(B));
      edit(A, "ONE");
      vi.mocked(invoke).mockImplementation((command) =>
        Promise.resolve(
          command === "export_piece_starts" ? { starts: [0, 1] } : { path: "/a.srt" },
        ),
      );
      saveSubtitlesDialog.open();
      await saveSubtitlesDialog.save();
      expect(phase()).toEqual({ kind: "closed" });
      expect(videosWithChanges()).toBe(videos);
    }
  });
});

describe("the save of the original video", () => {
  it("sends save_subtitles as a file dialog of the system, and closes the dialog", async () => {
    keep(testResult(A));
    let openDuringCall = false;
    vi.mocked(invoke).mockImplementation((command) => {
      openDuringCall = isSystemFileDialogOpen();
      expect(command).toBe("save_subtitles");
      return Promise.resolve({ path: "/work/a.srt" });
    });
    saveSubtitlesDialog.open();
    expect(phase().kind).toBe("open");
    await saveSubtitlesDialog.save();
    expect(openDuringCall).toBe(true);
    expect(isSystemFileDialogOpen()).toBe(false);
    expect(vi.mocked(invoke)).toHaveBeenCalledWith("save_subtitles", {
      request: {
        format: "srt",
        cues: [{ startMs: 1000, endMs: 2000, text: "one" }],
        suggestedName: "a.srt",
      },
    });
    expect(phase()).toEqual({ kind: "closed" });
  });

  it("shows a failure of the command in the dialog", async () => {
    keep(testResult(A));
    vi.mocked(invoke).mockRejectedValue({ code: "permissionDenied" });
    saveSubtitlesDialog.open();
    await saveSubtitlesDialog.save();
    expect(phase()).toMatchObject({
      kind: "open",
      saving: null,
      failure: { step: "file", code: "permissionDenied", detail: null },
    });
  });

  it("does not open with no subtitle", () => {
    saveSubtitlesDialog.open();
    expect(phase()).toEqual({ kind: "closed" });
    keep(testResult(A, { cues: [] }));
    saveSubtitlesDialog.open();
    expect(phase()).toEqual({ kind: "closed" });
    expect(vi.mocked(invoke)).not.toHaveBeenCalled();
  });

  it.each(TEST_PLATFORMS)(
    "opens on $name only when the platform recognizes speech (ADR 092)",
    ({ userAgent, recognizesSpeech }) => {
      vi.stubGlobal("navigator", { userAgent });
      keep(testResult(A));
      saveSubtitlesDialog.open();
      expect(phase().kind).toBe(recognizesSpeech ? "open" : "closed");
      expect(vi.mocked(invoke)).not.toHaveBeenCalled();
    },
  );
});
