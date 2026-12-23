/**
 * An export and an import of the same video between the two windows (ADR 094, "The files"): the
 * controller of the subtitle window, the requests of the main window, and the clients of both, with a
 * fake Rust between them. The fake passes each value on as JSON text, as the IPC does.
 *
 * The fake keeps the cues of the file. The tests of Rust show that a file gives the cues that it got.
 */

import { invoke } from "@tauri-apps/api/core";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { editSubtitle } from "@/features/speech/result/edit";
import { recognitionResultStore } from "@/features/speech/result/store";
import type { SpeechRecognitionResult } from "@/features/speech/result/types";
import { readUnexportedSubtitles } from "@/features/speech/result/unexportedNow";
import { mediaStore } from "@/features/media/store";
import { timelineStore } from "@/features/timeline/store";
import { readSubtitledVideos } from "@/components/speech/saveSubtitlesDialogPage";
import {
  pts,
  testImported,
  testResult,
  testSource,
  TWO_CLIPS,
  TWO_SEGMENTS,
} from "@/components/speech/speechTestSupport";
import { subtitlesWindowRequests } from "@/components/speech/subtitlesWindowRequestsPage";
import { createSubtitleFilesController } from "./subtitleFilesController";

vi.mock("@tauri-apps/api/core", () => ({
  invoke: vi.fn(),
}));

/** The picture of this file starts 1.4 s after its container, so the times in a file differ. */
const LATE = testImported("/a.mp4", 10, 1, {
  videoStartPts: pts("2400"),
  videoEndPts: pts("12400"),
  formatStartTime: { n: 1, d: 1 },
});

const CUES = [
  { startMs: 0, endMs: 700, text: "one" },
  { startMs: 700, endMs: 701, text: "two\nlines, “quoted” 字幕 🎬" },
  { startMs: 5000, endMs: 9999, text: "three" },
];

const copyOf = (value: unknown): unknown => JSON.parse(JSON.stringify(value));

/** The argument of a command that has one, by its name in `lib/ipc.ts`. */
interface CommandArguments {
  readonly request?: Record<string, unknown>;
  readonly answer?: { readonly number: number; readonly answer: unknown };
}

/** A fake Rust with one file. It passes the requests of the subtitle window to the main window. */
function fakeRust() {
  const waiting = new Map<
    number,
    { readonly request: unknown; readonly resolve: (answer: unknown) => void }
  >();
  /** The request that `save_subtitles` got last. */
  let file: Record<string, unknown> = {};
  let last = 0;
  /** The kind of the requests that never come to the main window, or null. */
  let refused: string | null = null;
  vi.mocked(invoke).mockImplementation((name, args) => {
    const { request, answer } = copyOf(args ?? {}) as CommandArguments;
    switch (name) {
      case "ask_main_window":
        if (request?.kind === refused) {
          return Promise.reject(new Error("no answer"));
        }
        return new Promise((resolve) => {
          last += 1;
          waiting.set(last, { request, resolve });
          void subtitlesWindowRequests.serve(last);
        });
      case "take_subtitles_request":
        return Promise.resolve(waiting.get(Number(request?.number))?.request ?? null);
      case "answer_subtitles_request": {
        const number = answer?.number ?? 0;
        const call = waiting.get(number);
        waiting.delete(number);
        call?.resolve(answer?.answer);
        return Promise.resolve(call !== undefined);
      }
      case "save_subtitles":
        file = request ?? {};
        return Promise.resolve({ path: `/out/${String(file.suggestedName)}` });
      case "open_subtitle_file":
        return Promise.resolve({ fileName: file.suggestedName, cues: file.cues });
      default:
        return Promise.reject(new Error(`no command ${name}`));
    }
  });
  return {
    file: () => file,
    /** Refuses each request of `kind`, or none with null. */
    refuse: (kind: string | null) => {
      refused = kind;
    },
  };
}

function store(result: SpeechRecognitionResult): void {
  const { keep, removals } = recognitionResultStore.getState();
  expect(keep(result, removals)).toBe(true);
}

/**
 * Gives the first subtitle of `result` the text `text`, as an edit in the subtitle window does, and gives
 * the new result. A result that is not in the store yet comes there first, as a recognition.
 */
function retype(
  result: SpeechRecognitionResult,
  text: string,
): SpeechRecognitionResult {
  if (readSubtitledVideos().every((video) => video.result !== result)) {
    store(result);
  }
  const changed = editSubtitle(result, result.cues[0], text);
  if (changed.kind !== "edited") {
    throw new Error(changed.kind);
  }
  expect(recognitionResultStore.getState().edit(result, changed.result)).toBe(true);
  return changed.result;
}

beforeEach(() => {
  const loaded = timelineStore
    .getState()
    .loadSequence(TWO_CLIPS, [testSource("A"), testSource("B")], TWO_SEGMENTS);
  expect(loaded.ok).toBe(true);
  mediaStore.setState({
    sources: { A: LATE, B: testImported("/b.mov", 20, 2) },
  });
});

afterEach(() => {
  timelineStore.getState().clearTimeline();
  mediaStore.setState({ sources: {} });
  recognitionResultStore.getState().removeAll();
  vi.mocked(invoke).mockReset();
});

describe.each(["srt", "json"] as const)(
  "an export of an original video as %s, and an import of the file for that video",
  (format) => {
    const exportA = {
      kind: "export",
      form: "originalVideo",
      sourceId: "A",
      format,
    } as const;

    it("give the same subtitles again", async () => {
      const rust = fakeRust();
      const files = createSubtitleFilesController();
      store(testResult(LATE, { videoStartPts: pts("2400"), cues: CUES }));
      const [before] = readSubtitledVideos();

      await files.exportAs(exportA);
      expect(files.store.getState().notice).toEqual({
        kind: "exported",
        path: `/out/a.${format}`,
        videosWithoutSubtitles: 0,
      });
      // The times of the file count from the start of the container.
      expect(rust.file()).toMatchObject({
        format,
        cues: CUES.map(({ startMs, endMs, text }) => ({
          startMs: startMs + 1400,
          endMs: endMs + 1400,
          text,
        })),
      });

      // As after a quit: the video is open again, and it has no subtitles.
      recognitionResultStore.getState().removeAll();
      expect(readSubtitledVideos()).toEqual([]);
      await files.importFor({ sourceId: "A", name: "a.mp4" });
      expect(files.store.getState().notice).toEqual({
        kind: "imported",
        count: 3,
        leftOut: 0,
      });
      const [after] = readSubtitledVideos();
      expect(after).toEqual({
        ...before,
        result: { ...before.result, engine: null, language: null },
      });
      expect(after.result.cues).toEqual(CUES);

      // An export of the imported subtitles gives the same cues again.
      const first = rust.file().cues;
      await files.exportAs(exportA);
      expect(rust.file().cues).toEqual(first);
    });
  },
);

describe("an export of subtitles that the user edited (ADR 095)", () => {
  it("tells the main window that a file has the changes, and a report that fails does not", async () => {
    const files = createSubtitleFilesController();
    const first = testResult(LATE, { videoStartPts: pts("2400"), cues: CUES });
    retype(first, "ONE");
    expect(readUnexportedSubtitles()).toEqual({
      videos: 1,
      changes: new Map([[first, new Map([[CUES[0].startMs, "ONE"]])]]),
    });
    const request = {
      kind: "export",
      form: "originalVideo",
      sourceId: "A",
      format: "srt",
    } as const;

    const rust = fakeRust();
    const consoleError = vi.spyOn(console, "error").mockImplementation(() => undefined);
    rust.refuse("exported");
    await files.exportAs(request);
    expect(files.store.getState().notice).toMatchObject({ kind: "exported" });
    expect(readUnexportedSubtitles().videos).toBe(1);
    expect(consoleError).toHaveBeenCalled();
    consoleError.mockRestore();

    rust.refuse(null);
    await files.exportAs(request);
    expect(readUnexportedSubtitles().videos).toBe(0);
    // Undo gives the text of the recognition, and Redo the text of the file.
    timelineStore.getState().undo();
    expect(readUnexportedSubtitles().videos).toBe(0);
    timelineStore.getState().redo();
    expect(readUnexportedSubtitles().videos).toBe(0);
  });
});

describe("an import for a video that has subtitles", () => {
  it("replaces them only after Replace, with the number of the main window", async () => {
    fakeRust();
    const files = createSubtitleFilesController();
    store(testResult(LATE, { videoStartPts: pts("2400"), cues: CUES }));
    await files.exportAs({
      kind: "export",
      form: "originalVideo",
      sourceId: "A",
      format: "json",
    });
    // A new recognition gave another result, and the list of the window does not have it yet.
    const other = testResult(LATE, { videoStartPts: pts("2400") });
    store(other);
    const done = files.importFor({ sourceId: "A", name: "a.mp4" });
    await vi.waitFor(() => {
      expect(files.store.getState().question).toMatchObject({ count: 1 });
    });
    expect(readSubtitledVideos()[0].result).toBe(other);
    const { question } = files.store.getState();
    if (question !== null) {
      files.replace(question);
    }
    await done;
    expect(readSubtitledVideos()[0].result.cues).toEqual(CUES);
  });

  it("asks again when the subtitles have changes that the question did not name", async () => {
    fakeRust();
    const files = createSubtitleFilesController();
    const { noteExport } = recognitionResultStore.getState();
    const one = retype(
      testResult(LATE, { videoStartPts: pts("2400"), cues: CUES }),
      "ONE",
    );
    await files.exportAs({
      kind: "export",
      form: "originalVideo",
      sourceId: "A",
      format: "json",
    });
    const uno = retype(one, "Uno");
    noteExport([{ result: uno, covered: null }]);
    /** Waits for a question that names changes or not, and gives it. */
    const questionWith = async (hasChanges: boolean) => {
      await vi.waitFor(() => {
        expect(files.store.getState().question).toMatchObject({ hasChanges });
      });
      const { question } = files.store.getState();
      if (question === null) {
        throw new Error("no question");
      }
      return question;
    };

    const done = files.importFor({ sourceId: "A", name: "a.mp4" });
    const question = await questionWith(false);
    // The main window has the same result after an Undo, an export and a Redo, but no file has it.
    timelineStore.getState().undo();
    noteExport([{ result: one, covered: null }]);
    timelineStore.getState().redo();
    files.replace(question);
    const again = await questionWith(true);
    expect(readSubtitledVideos()[0].result).toBe(uno);
    files.replace(again);
    await done;
    expect(readSubtitledVideos()[0].result.cues[0].text).toBe("ONE");
  });
});
