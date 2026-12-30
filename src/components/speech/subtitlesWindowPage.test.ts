/**
 * The subtitle window of the page of the main window (ADR 091): the list of the stores of the page,
 * the changes that send a new one, the revisions, and the input that the page takes.
 */

import { invoke } from "@tauri-apps/api/core";
import { afterEach, beforeAll, beforeEach, describe, expect, it, vi } from "vitest";
import { nativeContextMenuState } from "@/components/layout/nativeContextMenuState";
import { NO_SUBTITLE } from "@/components/preview/subtitleTextStep";
import { subtitleTextStore } from "@/components/preview/subtitleTextStore";
import { audioOverrideStore } from "@/features/media/audioOverrideStore";
import { mediaStore } from "@/features/media/store";
import { sequencePlayback } from "@/features/sequence/playback";
import { timecodePreferenceStore } from "@/features/settings/timecodePreference";
import { recognitionResultStore } from "@/features/speech/result/store";
import type { SpeechRecognitionResult } from "@/features/speech/result/types";
import { timelineStore } from "@/features/timeline/store";
import { i18n, initI18n } from "@/i18n";
import { trackSystemFileDialog } from "@/lib/systemFileDialog";
import {
  recognizeSpeechDialogStore,
  type RecognizeSpeechPhase,
} from "./recognizeSpeechDialogController";
import {
  nextSubtitleListRevision,
  readSubtitleListFacts,
  readSubtitlesRecognition,
  subscribeToSubtitleListFacts,
  subscribeToSubtitlesWindowState,
  subtitlesWindow,
  takesSubtitlesWindowInput,
} from "./subtitlesWindowPage";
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

const A = { ...testImported("/one/a.mp4", 10, 1), fileName: "a.mp4" };
const B = { ...testImported("/two/a.mp4", 20, 2), fileName: "a.mp4" };

/** Stores `result`, as a recognition that finished does. */
function keep(result: SpeechRecognitionResult): void {
  const results = recognitionResultStore.getState();
  expect(results.keep(result, results.removals)).toBe(true);
}

beforeAll(async () => {
  await initI18n({ storage: null });
});

beforeEach(async () => {
  vi.mocked(invoke).mockReset();
  await i18n.changeLanguage("en");
  timecodePreferenceStore.setState({ format: "frames" });
  const loaded = timelineStore
    .getState()
    .loadSequence(TWO_CLIPS, [testSource("A"), testSource("B")], []);
  expect(loaded.ok).toBe(true);
  mediaStore.setState({ sources: { A, B } });
  keep(testResult(A));
});

afterEach(async () => {
  timelineStore.getState().reset();
  mediaStore.setState({ sources: {} });
  audioOverrideStore.setState({ overrides: {} });
  recognitionResultStore.getState().removeAll();
  recognizeSpeechDialogStore.setState({
    open: false,
    phase: { kind: "idle" },
    target: null,
  });
  timecodePreferenceStore.setState({ format: "frames" });
  await i18n.changeLanguage("en");
});

describe("readSubtitleListFacts", () => {
  it("reads the clips, the places, the names and the format of the ruler", () => {
    keep(testResult(B));
    expect(readSubtitleListFacts()).toMatchObject({
      display: { format: "frames", rate: { n: 25, d: 1 } },
      clips: [
        { clipId: "a1", videoName: "a.mp4 (one)", startSeconds: 0 },
        { clipId: "b1", videoName: "a.mp4 (two)", startSeconds: 10 },
      ],
    });
    timecodePreferenceStore.setState({ format: "milliseconds" });
    expect(readSubtitleListFacts().display).toEqual({ format: "milliseconds" });
  });
});

describe("subscribeToSubtitleListFacts", () => {
  it("hears each change of the state that the list reads, and nothing after the stop", async () => {
    const listener = vi.fn();
    const stop = subscribeToSubtitleListFacts(listener);
    const changes: [string, () => void | Promise<unknown>][] = [
      ["a clip", () => timelineStore.getState().removeClip(1)],
      ["a result", () => keep(testResult(B))],
      [
        "an audio track",
        () => audioOverrideStore.setState({ overrides: { A: SECOND_STREAM } }),
      ],
      [
        "a name",
        () => mediaStore.setState({ sources: { A: { ...A, fileName: "c.mp4" }, B } }),
      ],
      [
        "the format",
        () => timecodePreferenceStore.setState({ format: "milliseconds" }),
      ],
      ["the language", () => i18n.changeLanguage("zh-CN")],
    ];
    for (const [name, change] of changes) {
      listener.mockClear();
      await change();
      expect(listener, name).toHaveBeenCalled();
    }
    stop();
    listener.mockClear();
    timecodePreferenceStore.setState({ format: "frames" });
    await i18n.changeLanguage("en");
    keep(testResult(A));
    expect(listener).not.toHaveBeenCalled();
  });

  it("does not hear a change of the segments", () => {
    const listener = vi.fn();
    const stop = subscribeToSubtitleListFacts(listener);
    timelineStore.setState({ currentSegmentId: "x" });
    stop();
    expect(listener).not.toHaveBeenCalled();
  });
});

describe("subscribeToSubtitlesWindowState", () => {
  it("hears the facts and the current cue, and not the text of the preview", () => {
    const listener = vi.fn();
    const stop = subscribeToSubtitlesWindowState(listener);
    const current = { clipId: "a1", result: testResult(A), cue: 0 };
    const shown = { text: "one", current, revisionKey: "key", reloadGeneration: 0 };
    subtitleTextStore.setState(shown, true);
    expect(listener).toHaveBeenCalledOnce();
    subtitleTextStore.setState({ ...shown, text: null }, true);
    expect(listener).toHaveBeenCalledOnce();
    subtitleTextStore.setState(NO_SUBTITLE, true);
    expect(listener).toHaveBeenCalledTimes(2);
    timecodePreferenceStore.setState({ format: "milliseconds" });
    expect(listener).toHaveBeenCalledTimes(3);
    stop();
    subtitleTextStore.setState(shown, true);
    timecodePreferenceStore.setState({ format: "frames" });
    subtitleTextStore.setState(NO_SUBTITLE, true);
    expect(listener).toHaveBeenCalledTimes(3);
  });
});

describe("the recognition for the subtitle window (ADR 111)", () => {
  const JOB = {
    job: 1,
    engine: "funAsrNano",
    language: "en",
    duration: "00:00:10",
    before: { kind: "idle" },
  } as const;
  const RUNNING: RecognizeSpeechPhase = {
    ...JOB,
    kind: "running",
    audioKey: "a",
    replacesChanges: false,
    preparing: null,
    progress: { doneSeconds: 99.96, totalSeconds: 100 },
  };

  it("has the name of the file, the step and the percent of the status bar", () => {
    expect(readSubtitlesRecognition()).toBeNull();
    recognizeSpeechDialogStore.setState({
      phase: RUNNING,
      target: { sourceId: "A", clipId: "a1", name: "a.mp4" },
    });
    expect(readSubtitlesRecognition()).toEqual({
      name: "a.mp4",
      step: "recognizing",
      percent: 99,
    });
    recognizeSpeechDialogStore.setState({
      phase: { kind: "ended", outcome: { kind: "discarded", cause: "removal" } },
    });
    expect(readSubtitlesRecognition()).toBeNull();
  });

  it("tells the sender each change of the phase, and not the open of the dialog", () => {
    const listener = vi.fn();
    const stop = subscribeToSubtitlesWindowState(listener);
    recognizeSpeechDialogStore.setState({ phase: RUNNING });
    expect(listener).toHaveBeenCalledOnce();
    recognizeSpeechDialogStore.setState({ open: true });
    expect(listener).toHaveBeenCalledOnce();
    stop();
    recognizeSpeechDialogStore.setState({ phase: { kind: "idle" } });
    expect(listener).toHaveBeenCalledOnce();
  });
});

describe("nextSubtitleListRevision", () => {
  it("gives microseconds, and always rises", () => {
    const now = Date.now() + 60_000;
    const first = nextSubtitleListRevision(() => now);
    expect(first).toBe(now * 1000);
    expect(nextSubtitleListRevision(() => now)).toBe(first + 1);
    // The clock of the system went back.
    expect(nextSubtitleListRevision(() => now - 5000)).toBe(first + 2);
  });
});

describe("takesSubtitlesWindowInput", () => {
  it("is false while a native menu or a file dialog is open", async () => {
    expect(takesSubtitlesWindowInput()).toBe(true);
    const menu = nativeContextMenuState.open();
    expect(takesSubtitlesWindowInput()).toBe(false);
    menu.close();
    expect(takesSubtitlesWindowInput()).toBe(true);
    let answer = (): void => undefined;
    const dialog = trackSystemFileDialog(
      () =>
        new Promise<void>((resolve) => {
          answer = resolve;
        }),
    );
    expect(takesSubtitlesWindowInput()).toBe(false);
    answer();
    await dialog;
    expect(takesSubtitlesWindowInput()).toBe(true);
  });
});

describe("subtitlesWindow", () => {
  it("opens the window with the list, and keeps a playback running for a jump", async () => {
    vi.mocked(invoke).mockImplementation((name) =>
      Promise.resolve(name === "open_subtitles_window" ? null : true),
    );
    const attached = timelineStore.getState().attachedClipId;
    await subtitlesWindow.open();
    const calls = vi.mocked(invoke).mock.calls;
    const [command, args] = calls[0] ?? [];
    expect(command).toBe("open_subtitles_window");
    const { list } = args as { list: { revision: number } };
    expect(list).toEqual({
      revision: expect.any(Number) as number,
      truncated: false,
      groups: [
        {
          clipId: "a1",
          subtitles: expect.any(Number) as number,
          videoName: "a.mp4 (one)",
          rows: [[1000, 2000, "00:00:01:01", "one"]],
        },
      ],
      videos: [
        { sourceId: "A", name: "a.mp4 (one)", hasSubtitles: true, canRecognize: true },
        { sourceId: "B", name: "a.mp4 (two)", hasSubtitles: false, canRecognize: true },
      ],
    });
    // The preview shows no frame, so there is no current subtitle.
    expect(calls.slice(1)).toEqual([
      [
        "set_current_subtitle",
        {
          current: {
            revision: list.revision,
            row: null,
            recognition: null,
            sequence: 1,
          },
        },
      ],
    ]);
    // The jump attaches the clip of the row (`SequencePlayback.seekToClipTime`).
    timelineStore.getState().setAttachedClip("b1");
    subtitlesWindow.jump({ revision: list.revision, row: 0 });
    expect(timelineStore.getState().attachedClipId).toBe("a1");
    expect(sequencePlayback.isSwitching()).toBe(true);
    sequencePlayback.dropNavigation();
    timelineStore.getState().setAttachedClip(attached);
  });
});
