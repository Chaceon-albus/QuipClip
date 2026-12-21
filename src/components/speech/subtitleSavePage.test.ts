/**
 * Save Subtitles of the page (ADR 085, "Save Subtitles…"): the suggested name from the stores of
 * the page, and the call of `save_subtitles` as a file dialog of the system.
 */

import { invoke } from "@tauri-apps/api/core";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { mediaStore } from "@/features/media";
import { projectStore } from "@/features/project/store";
import { settingsStore } from "@/features/settings/store";
import { recognitionAudioKey } from "@/features/speech/result/result";
import { recognitionResultStore } from "@/features/speech/result/store";
import type { SpeechRecognitionResult } from "@/features/speech/result/types";
import { timelineStore } from "@/features/timeline";
import { isSystemFileDialogOpen } from "@/lib/systemFileDialog";
import { recognizeSpeechDialogStore } from "./recognizeSpeechDialogController";
import { readRecognitionScopeNow } from "./recognitionRequestNow";
import {
  testImported,
  testSettings,
  testSource,
  TWO_CLIPS,
  TWO_SEGMENTS,
} from "./speechTestSupport";
import { subtitleSaveStore } from "./subtitleSaveController";
import { readSubtitleNameFacts, subtitleSave } from "./subtitleSavePage";

vi.mock("@tauri-apps/api/core", () => ({
  invoke: vi.fn(),
}));

const MAC = "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7)";
const WINDOWS = "Mozilla/5.0 (Windows NT 10.0; Win64; x64)";

/** Puts the sequence of `speechTestSupport` and its files into the stores of the page. */
function loadPageStores(): void {
  const loaded = timelineStore
    .getState()
    .loadSequence(
      TWO_CLIPS,
      [testSource("A"), testSource("B", { n: 1, d: 90000 })],
      [...TWO_SEGMENTS],
    );
  if (!loaded.ok) {
    throw new Error("the test sequence did not load");
  }
  mediaStore.setState({
    sources: {
      A: testImported("/a.mp4", 10, 1),
      B: testImported("/b.mov", 20, 2),
    },
  });
  settingsStore.setState({ settings: testSettings(), status: "ready" });
}

/**
 * Stores a result that is current for the stores of the page now, with one cue of `text`, as a
 * recognition that finished does (`replace`), and answers it.
 */
function storeCurrentResult(text = "Hello"): SpeechRecognitionResult {
  const scope = readRecognitionScopeNow();
  if (scope === null) {
    throw new Error("the page stores give no scope");
  }
  const result: SpeechRecognitionResult = {
    engine: "appleSpeech",
    language: "en",
    audioKey: recognitionAudioKey(scope),
    pieces: [],
    cues: [{ startMs: 0, endMs: 1000, text }],
  };
  const results = recognitionResultStore.getState();
  expect(results.replace(result, results.removals)).toBe(true);
  return result;
}

beforeEach(() => {
  vi.mocked(invoke).mockReset();
  loadPageStores();
});

afterEach(() => {
  vi.unstubAllGlobals();
  timelineStore.getState().clearTimeline();
  subtitleSaveStore.setState({ busy: false, failure: null, saved: null });
});

describe("the suggested name of the page", () => {
  it("reads the name of the file of the first source with no project file", () => {
    expect(readSubtitleNameFacts()).toEqual({
      projectFileName: null,
      proposedPath: null,
      firstSourceFileName: "a.mp4",
    });
  });

  it("reads the name of the project file", () => {
    const original = projectStore.getState();
    projectStore.setState({ file: { path: "/work/talk.qcproj", name: "talk.qcproj" } });
    try {
      expect(readSubtitleNameFacts().projectFileName).toBe("talk.qcproj");
    } finally {
      projectStore.setState({ file: original.file });
    }
  });
});

describe("the save of the page", () => {
  it("sends save_subtitles as a file dialog of the system, and keeps the saved file", async () => {
    vi.stubGlobal("navigator", { userAgent: MAC });
    storeCurrentResult();
    let openDuringCall = false;
    vi.mocked(invoke).mockImplementation((command) => {
      openDuringCall = isSystemFileDialogOpen();
      expect(command).toBe("save_subtitles");
      return Promise.resolve({ path: "/work/a.srt" });
    });
    await subtitleSave.start();
    expect(openDuringCall).toBe(true);
    expect(isSystemFileDialogOpen()).toBe(false);
    expect(vi.mocked(invoke)).toHaveBeenCalledWith("save_subtitles", {
      request: {
        cues: [{ startMs: 0, endMs: 1000, text: "Hello" }],
        suggestedName: "a.srt",
      },
    });
    expect(subtitleSaveStore.getState()).toEqual({
      busy: false,
      failure: null,
      saved: {
        fileName: "a.srt",
        resultNumber: recognitionResultStore.getState().storedResults,
      },
    });
  });

  it("keeps no cue of a saved result after a later recognition and Clear Timeline", async () => {
    vi.stubGlobal("navigator", { userAgent: MAC });
    vi.mocked(invoke).mockResolvedValue({ path: "/work/a.srt" });
    // Save A.
    storeCurrentResult("cue of A");
    await subtitleSave.start();
    expect(subtitleSaveStore.getState().saved?.fileName).toBe("a.srt");
    // Recognize B: its result takes the place of A.
    storeCurrentResult("cue of B");
    // Clear Timeline removes the result.
    timelineStore.getState().clearTimeline();
    expect(recognitionResultStore.getState().result).toBeNull();
    for (const state of [
      subtitleSaveStore.getState(),
      recognitionResultStore.getState(),
      recognizeSpeechDialogStore.getState(),
    ]) {
      const text = JSON.stringify(state);
      expect(text).not.toContain("cue of A");
      expect(text).not.toContain("cue of B");
    }
  });

  it("sends nothing on Windows", async () => {
    vi.stubGlobal("navigator", { userAgent: WINDOWS });
    storeCurrentResult();
    await subtitleSave.start();
    expect(vi.mocked(invoke)).not.toHaveBeenCalled();
  });

  it("sends nothing when the result is not current", async () => {
    vi.stubGlobal("navigator", { userAgent: MAC });
    storeCurrentResult();
    // A change of the preset changes the key of the request.
    settingsStore.setState({
      settings: testSettings([
        { ...testSettings().presets[0], audioSampleRate: 48000 },
      ]),
    });
    await subtitleSave.start();
    expect(vi.mocked(invoke)).not.toHaveBeenCalled();
  });

  it("shows a failure of the command in the error dialog", async () => {
    vi.stubGlobal("navigator", { userAgent: MAC });
    storeCurrentResult();
    vi.mocked(invoke).mockRejectedValue({ code: "permissionDenied" });
    await subtitleSave.start();
    expect(subtitleSaveStore.getState().failure).toEqual({
      code: "permissionDenied",
      detail: null,
    });
  });
});
