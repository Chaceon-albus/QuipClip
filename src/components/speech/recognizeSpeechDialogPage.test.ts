/**
 * The Recognize Speech dialog of the page (ADR 091, "The recognition of one video"): what it reads
 * from the stores for the video of a source, and the way to Save Subtitles.
 */

import { invoke } from "@tauri-apps/api/core";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { audioOverrideStore } from "@/features/media/audioOverrideStore";
import { mediaStore } from "@/features/media/store";
import { settingsStore } from "@/features/settings/store";
import { recognizedAudioKey } from "@/features/speech/result";
import { recognitionResultStore } from "@/features/speech/result/store";
import { speechEngineStore } from "@/features/speech/store";
import { timelineStore } from "@/features/timeline/store";
import { TEST_MACOS, TEST_PLATFORMS } from "@/lib/platformTestSupport";
import {
  readRecognizeSpeechNow,
  recognizeSpeechDialog,
} from "./recognizeSpeechDialogPage";
import { saveSubtitlesDialog } from "./saveSubtitlesDialogPage";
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

const A = testImported("/a.mp4", 10, 1);
const B = testImported("/b.mov", 20, 2);

const initialEngines = speechEngineStore.getState();

beforeEach(() => {
  vi.stubGlobal("navigator", { userAgent: TEST_MACOS.userAgent });
  // Each read of the engines stays pending, so the state of a test stays as the test set it.
  vi.mocked(invoke).mockReset();
  vi.mocked(invoke).mockImplementation(() => new Promise(() => undefined));
  const loaded = timelineStore
    .getState()
    .loadSequence(TWO_CLIPS, [testSource("A"), testSource("B")], []);
  expect(loaded.ok).toBe(true);
  mediaStore.setState({ sources: { A, B } });
  speechEngineStore.setState({
    status: {
      appleSpeech: { available: false, reason: "macosTooOld", locales: [] },
      funAsrNano: { model: "available" },
    },
    phase: "ready",
  });
});

afterEach(() => {
  recognizeSpeechDialog.close();
  saveSubtitlesDialog.close();
  timelineStore.getState().clearTimeline();
  mediaStore.setState({ sources: {} });
  audioOverrideStore.getState().replaceOverrides({});
  speechEngineStore.setState(initialEngines, true);
  vi.unstubAllGlobals();
});

describe("what the dialog reads from the stores", () => {
  it("reads the video of the source, with no settings document and no marked segment", () => {
    expect(settingsStore.getState().settings).toBeNull();
    expect(timelineStore.getState().sequenceSegments).toEqual([]);
    const now = readRecognizeSpeechNow("B");
    expect(now.admission).toMatchObject({ kind: "ready", engine: "funAsrNano" });
    expect(now.video?.scope).toMatchObject({
      sources: [{ id: "B", path: "/b.mov", expectedRevision: { size: 20, mtime: 2 } }],
      pieces: [{ sourceId: "B", inPts: "0", outPts: "10000" }],
      segmentCount: 1,
    });
    expect(now.video?.audioKey).toBe(recognizedAudioKey(B, undefined));
  });

  it("follows the audio track of the source", () => {
    audioOverrideStore.getState().replaceOverrides({ A: SECOND_STREAM });
    const now = readRecognizeSpeechNow("A");
    expect(now.video?.scope.sources[0].audioStream).toEqual(SECOND_STREAM);
    expect(now.video?.audioKey).toBe(recognizedAudioKey(A, SECOND_STREAM));
    expect(readRecognizeSpeechNow("B").video?.audioKey).toBe(
      recognizedAudioKey(B, undefined),
    );
  });

  it("offers no Recognize for a video with no known length, and for a source that the page does not hold", () => {
    mediaStore.setState({
      sources: { A: testImported("/a.mp4", 10, 1, { videoStartPts: null }), B },
    });
    expect(readRecognizeSpeechNow("A")).toEqual({
      admission: { kind: "blocked", reason: "noLength" },
      video: null,
    });
    expect(readRecognizeSpeechNow("gone")).toEqual({
      admission: { kind: "blocked", reason: "notOnTimeline" },
      video: null,
    });
  });

  it("offers no Recognize after the removal of the last clip of the source, whose media stay (ADR 110)", () => {
    expect(readRecognizeSpeechNow("A").admission.kind).toBe("ready");
    timelineStore.getState().removeClip(0);
    expect(mediaStore.getState().sources.A).toBeDefined();
    expect(readRecognizeSpeechNow("A").admission).toEqual({
      kind: "blocked",
      reason: "notOnTimeline",
    });
    expect(readRecognizeSpeechNow("B").admission.kind).toBe("ready");
  });
});

describe("the dialog of the page", () => {
  it("opens for a source, and reads no settings", () => {
    recognizeSpeechDialog.open({ sourceId: "B", clipId: "clip-b", name: "b.mov" });
    expect(recognizeSpeechDialog.store.getState()).toMatchObject({
      open: true,
      phase: { kind: "idle" },
      target: { sourceId: "B", clipId: "clip-b", name: "b.mov" },
    });
    expect(vi.mocked(invoke).mock.calls.map(([command]) => command)).not.toContain(
      "load_settings",
    );
  });

  it.each(TEST_PLATFORMS)(
    "opens on $name only when the platform recognizes speech (ADR 092)",
    ({ userAgent, recognizesSpeech }) => {
      vi.stubGlobal("navigator", { userAgent });
      recognizeSpeechDialog.open({ sourceId: "B", clipId: "clip-b", name: "b.mov" });
      expect(recognizeSpeechDialog.store.getState().open).toBe(recognizesSpeech);
    },
  );

  it("opens Save Subtitles with the recognized video at the end of a recognition", () => {
    const { keep, removals } = recognitionResultStore.getState();
    keep(testResult(A), removals);
    keep(testResult(B), removals);
    recognizeSpeechDialog.open({ sourceId: "B", clipId: "clip-b", name: "b.mov" });
    recognizeSpeechDialog.store.setState({
      phase: {
        kind: "ended",
        outcome: {
          kind: "finished",
          cueCount: 1,
          audioKey: testResult(B).audioKey,
          engine: "funAsrNano",
          language: "en",
          duration: "00:00:20.000",
        },
      },
    });
    recognizeSpeechDialog.saveSubtitles();
    expect(recognizeSpeechDialog.store.getState().open).toBe(false);
    expect(saveSubtitlesDialog.store.getState().phase).toMatchObject({
      kind: "open",
      sourceId: "B",
    });
  });
});
