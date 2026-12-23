/**
 * The requests of the subtitle window over the stores of the page (ADR 094): the video of a source,
 * the read of the settings, and an import that each part of the page sees at once.
 */

import { invoke } from "@tauri-apps/api/core";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { nativeContextMenuState } from "@/components/layout/nativeContextMenuState";
import { audioOverrideStore } from "@/features/media/audioOverrideStore";
import { mediaStore } from "@/features/media/store";
import { settingsStore } from "@/features/settings/store";
import { recognitionResultStore } from "@/features/speech/result/store";
import type { SubtitlesRequest } from "@/features/speech/subtitlesWindow";
import { timelineStore } from "@/features/timeline/store";
import {
  recognizeSpeechDialogStore,
  type RecognizeSpeechPhase,
} from "./recognizeSpeechDialogController";
import { readSubtitledVideos } from "./saveSubtitlesDialogPage";
import { originalVideoRequest } from "./saveSubtitlesModel";
import {
  SECOND_STREAM,
  testImported,
  testResult,
  testSettings,
  testSource,
  TWO_CLIPS,
  TWO_SEGMENTS,
} from "./speechTestSupport";
import {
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
  recognizeSpeechDialogStore.setState({ phase: { kind: "closed" } });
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
      progress: null,
      before: { kind: "open" },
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
