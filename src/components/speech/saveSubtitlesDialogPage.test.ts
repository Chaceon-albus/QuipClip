/**
 * The Save Subtitles dialog of the page (ADR 091, "Save Subtitles"): the videos of the stores of
 * the page, and the call of `save_subtitles` as a file dialog of the system.
 */

import { invoke } from "@tauri-apps/api/core";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { audioOverrideStore } from "@/features/media/audioOverrideStore";
import { mediaStore } from "@/features/media/store";
import { recognitionResultStore } from "@/features/speech/result/store";
import type { SpeechRecognitionResult } from "@/features/speech/result/types";
import { timelineStore } from "@/features/timeline/store";
import { isSystemFileDialogOpen } from "@/lib/systemFileDialog";
import { readSubtitledVideos, saveSubtitlesDialog } from "./saveSubtitlesDialogPage";
import {
  SECOND_STREAM,
  testImported,
  testResult,
  testSource,
  TWO_CLIPS,
} from "./speechTestSupport";

vi.mock("@tauri-apps/api/core", () => ({
  invoke: vi.fn(),
}));

const MAC = "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7)";
const WINDOWS = "Mozilla/5.0 (Windows NT 10.0; Win64; x64)";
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
  vi.stubGlobal("navigator", { userAgent: MAC });
  vi.mocked(invoke).mockReset();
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
    timelineStore.getState().clearTimeline();
    expect(videoIds()).toEqual([]);
    timelineStore.getState().undo();
    expect(timelineStore.getState().clips).toHaveLength(2);
    expect(videoIds()).toEqual([]);
  });
});

describe("the save of the page", () => {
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
      saving: false,
      failure: { code: "permissionDenied", detail: null },
    });
  });

  it("does not open with no subtitle, and does not open on Windows", () => {
    saveSubtitlesDialog.open();
    expect(phase()).toEqual({ kind: "closed" });
    keep(testResult(A, { cues: [] }));
    saveSubtitlesDialog.open();
    expect(phase()).toEqual({ kind: "closed" });
    keep(testResult(A));
    vi.stubGlobal("navigator", { userAgent: WINDOWS });
    saveSubtitlesDialog.open();
    expect(phase()).toEqual({ kind: "closed" });
    expect(vi.mocked(invoke)).not.toHaveBeenCalled();
  });
});
