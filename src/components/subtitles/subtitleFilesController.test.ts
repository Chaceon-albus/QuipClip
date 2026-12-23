/**
 * The import and the export of the subtitle window (ADR 094): the steps, one task at a time, the
 * question before a replacement, and the notice.
 */

import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type {
  OpenSubtitleFileResult,
  SubtitleSaveResult,
} from "@/features/speech/subtitles/client";
import type { SaveSubtitlesRequest } from "@/features/speech/subtitles/types";
import type {
  AskMainWindowResult,
  SubtitleExportAnswer,
  SubtitleExportRequest,
  SubtitleImportAnswer,
  SubtitleImportRequest,
} from "@/features/speech/subtitlesWindow";
import {
  createSubtitleFilesController,
  type ReplaceSubtitlesQuestion,
} from "./subtitleFilesController";

const CUES = [
  { startMs: 0, endMs: 1000, text: "one" },
  { startMs: 1000, endMs: 2000, text: "two" },
];

const VIDEO = { sourceId: "A", name: "a.mp4" };

const OPENED: OpenSubtitleFileResult = {
  kind: "opened",
  file: { fileName: "talk.srt", cues: CUES },
};

const EDITED: SubtitleExportRequest = { kind: "export", form: "editedVideo" };

const EDITED_READY: SubtitleExportAnswer = {
  kind: "ready",
  form: "editedVideo",
  cues: CUES,
  suggestedName: "talk.srt",
  videosWithoutSubtitles: 2,
};

const answered = <A>(answer: A): AskMainWindowResult<A> => ({ kind: "answer", answer });

function setUp() {
  const openFile = vi.fn<() => Promise<OpenSubtitleFileResult>>(() =>
    Promise.resolve(OPENED),
  );
  const saveFile = vi.fn<
    (request: SaveSubtitlesRequest) => Promise<SubtitleSaveResult>
  >(() => Promise.resolve({ kind: "saved", path: "/out/talk.srt" }));
  const askExport = vi.fn<
    (
      request: SubtitleExportRequest,
    ) => Promise<AskMainWindowResult<SubtitleExportAnswer>>
  >(() => Promise.resolve(answered(EDITED_READY)));
  const askImport = vi.fn<
    (
      request: SubtitleImportRequest,
    ) => Promise<AskMainWindowResult<SubtitleImportAnswer>>
  >(() => Promise.resolve(answered({ kind: "imported", count: 2, leftOut: 0 })));
  const files = createSubtitleFilesController({
    openFile,
    saveFile,
    askExport,
    askImport,
  });
  const state = files.store.getState;
  /** Waits until the question shows, and gives it. */
  const question = async (): Promise<ReplaceSubtitlesQuestion> => {
    await vi.waitFor(() => {
      expect(state().question).not.toBeNull();
    });
    const open = state().question;
    if (open === null) {
      throw new Error("no question");
    }
    return open;
  };
  return { files, state, openFile, saveFile, askExport, askImport, question };
}

beforeEach(() => {
  vi.spyOn(console, "error").mockImplementation(() => undefined);
});

afterEach(() => {
  vi.restoreAllMocks();
});

describe("an import", () => {
  it("opens a file, gives its cues to the main window, and shows what came in", async () => {
    const { files, state, askImport } = setUp();
    askImport.mockResolvedValueOnce(
      answered({ kind: "imported", count: 1, leftOut: 1 }),
    );
    await files.importFor(VIDEO);
    expect(askImport.mock.calls).toEqual([
      [{ kind: "import", sourceId: "A", cues: CUES, replaces: null }],
    ]);
    expect(state()).toEqual({
      isRunning: false,
      question: null,
      notice: { kind: "imported", count: 1, leftOut: 1 },
    });
  });

  it("ends with no notice after a cancel of the open dialog", async () => {
    const { files, state, openFile, askImport } = setUp();
    openFile.mockResolvedValueOnce({ kind: "canceled" });
    await files.importFor(VIDEO);
    expect(askImport).not.toHaveBeenCalled();
    expect(state()).toEqual({ isRunning: false, question: null, notice: null });
  });

  it("names the step that failed", async () => {
    const { files, state, openFile, askImport } = setUp();
    openFile.mockResolvedValueOnce({
      kind: "failed",
      failure: { code: "notText", detail: "byte 3" },
    });
    await files.importFor(VIDEO);
    expect(state().notice).toEqual({
      kind: "importFailed",
      failure: { step: "file", code: "notText", detail: "byte 3" },
    });
    askImport.mockResolvedValueOnce(
      answered({ kind: "refused", reason: "recognitionRuns" }),
    );
    await files.importFor(VIDEO);
    expect(state().notice).toEqual({
      kind: "importFailed",
      failure: { step: "refused", reason: "recognitionRuns" },
    });
    askImport.mockResolvedValueOnce({
      kind: "failed",
      failure: { code: "noAnswer", detail: null },
    });
    await files.importFor(VIDEO);
    expect(state().notice).toEqual({
      kind: "importFailed",
      failure: { step: "request", code: "noAnswer", detail: null },
    });
    askImport.mockResolvedValueOnce(answered({ kind: "failed", detail: "broken" }));
    await files.importFor(VIDEO);
    expect(state().notice).toEqual({
      kind: "importFailed",
      failure: { step: "work", detail: "broken" },
    });
  });
});

describe("the question of an import", () => {
  it("has the number of the answer, and Replace sends the number of the result", async () => {
    const { files, state, askImport, question } = setUp();
    askImport.mockResolvedValueOnce(
      answered({ kind: "hasSubtitles", count: 312, result: 7 }),
    );
    const done = files.importFor(VIDEO);
    const first = await question();
    expect(first).toEqual({
      sourceId: "A",
      videoName: "a.mp4",
      count: 312,
      fileName: "talk.srt",
    });
    // The task goes on until the answer, so the buttons stay disabled.
    expect(state().isRunning).toBe(true);
    files.replace(first);
    expect(state().question).toBeNull();
    await done;
    expect(askImport).toHaveBeenLastCalledWith({
      kind: "import",
      sourceId: "A",
      cues: CUES,
      replaces: 7,
    });
    expect(state().notice).toEqual({ kind: "imported", count: 2, leftOut: 0 });
  });

  it("starts again when the main window has another result by then", async () => {
    const { files, askImport, question } = setUp();
    askImport
      .mockResolvedValueOnce(answered({ kind: "hasSubtitles", count: 312, result: 7 }))
      .mockResolvedValueOnce(answered({ kind: "hasSubtitles", count: 5, result: 8 }));
    const done = files.importFor(VIDEO);
    const first = await question();
    files.replace(first);
    const second = await question();
    expect(second).toMatchObject({ count: 5 });
    // A late click for the first question does not answer the second one.
    files.replace(first);
    files.keep(first);
    expect(files.store.getState().question).toBe(second);
    files.replace(second);
    await done;
    expect(askImport.mock.calls.map(([{ replaces }]) => replaces)).toEqual([
      null,
      7,
      8,
    ]);
  });

  it("ends the import with no notice after Cancel", async () => {
    const { files, state, askImport, question } = setUp();
    askImport.mockResolvedValueOnce(
      answered({ kind: "hasSubtitles", count: 1, result: 7 }),
    );
    const done = files.importFor(VIDEO);
    files.keep(await question());
    await done;
    expect(askImport).toHaveBeenCalledOnce();
    expect(state()).toEqual({ isRunning: false, question: null, notice: null });
  });
});

describe("an export", () => {
  it("saves the cues of the edited video as SubRip, and shows the file", async () => {
    const { files, state, askExport, saveFile } = setUp();
    await files.exportAs(EDITED);
    expect(askExport.mock.calls).toEqual([[EDITED]]);
    expect(saveFile.mock.calls).toEqual([
      [{ format: "srt", cues: CUES, suggestedName: "talk.srt" }],
    ]);
    expect(state().notice).toEqual({
      kind: "exported",
      path: "/out/talk.srt",
      videosWithoutSubtitles: 2,
    });
  });

  it("saves an original video in the format of the request", async () => {
    const { files, state, askExport, saveFile } = setUp();
    const facts = {
      cues: CUES,
      suggestedName: "a.json",
      video: "a.mp4",
      engine: "appleSpeech",
      language: "zh",
    } as const;
    askExport.mockResolvedValue(
      answered({ kind: "ready", form: "originalVideo", ...facts }),
    );
    const request = { kind: "export", form: "originalVideo", sourceId: "A" } as const;
    await files.exportAs({ ...request, format: "json" });
    expect(saveFile).toHaveBeenLastCalledWith({ format: "json", ...facts });
    await files.exportAs({ ...request, format: "srt" });
    expect(saveFile).toHaveBeenLastCalledWith({
      format: "srt",
      cues: CUES,
      suggestedName: "a.json",
    });
    expect(state().notice).toMatchObject({ videosWithoutSubtitles: 0 });
  });

  it("ends with no notice after a cancel of the save dialog", async () => {
    const { files, state, saveFile } = setUp();
    saveFile.mockResolvedValueOnce({ kind: "canceled" });
    await files.exportAs(EDITED);
    expect(state()).toEqual({ isRunning: false, question: null, notice: null });
  });

  it("names the step that failed, and saves nothing then", async () => {
    const { files, state, askExport, saveFile } = setUp();
    const failureAfter = async (
      answer: AskMainWindowResult<SubtitleExportAnswer>,
    ): Promise<unknown> => {
      askExport.mockResolvedValueOnce(answer);
      await files.exportAs(EDITED);
      return state().notice;
    };
    expect(
      await failureAfter(
        answered({ kind: "refused", form: "editedVideo", reason: "noPreset" }),
      ),
    ).toEqual({
      kind: "exportFailed",
      failure: { step: "refused", form: "editedVideo", reason: "noPreset" },
    });
    expect(
      await failureAfter(
        answered({ kind: "refused", form: "originalVideo", reason: "noSubtitles" }),
      ),
    ).toEqual({
      kind: "exportFailed",
      failure: { step: "refused", form: "originalVideo", reason: "noSubtitles" },
    });
    expect(
      await failureAfter(
        answered({
          kind: "startsFailed",
          form: "editedVideo",
          failure: { code: "noAudio", detail: "stream 1" },
        }),
      ),
    ).toEqual({
      kind: "exportFailed",
      failure: { step: "starts", code: "noAudio", detail: "stream 1" },
    });
    expect(
      await failureAfter(answered({ kind: "failed", detail: "too large" })),
    ).toEqual({
      kind: "exportFailed",
      failure: { step: "work", detail: "too large" },
    });
    expect(
      await failureAfter({
        kind: "failed",
        failure: { code: "superseded", detail: null },
      }),
    ).toEqual({
      kind: "exportFailed",
      failure: { step: "request", code: "superseded", detail: null },
    });
    expect(saveFile).not.toHaveBeenCalled();
    saveFile.mockResolvedValueOnce({
      kind: "failed",
      failure: { code: "writeFailed", detail: "disk full" },
    });
    await files.exportAs(EDITED);
    expect(state().notice).toEqual({
      kind: "exportFailed",
      failure: { step: "file", code: "writeFailed", detail: "disk full" },
    });
  });
});

describe("the tasks", () => {
  it("run one at a time, from the start to the notice", async () => {
    const { files, state, openFile, askExport } = setUp();
    let end = (_result: OpenSubtitleFileResult): void => undefined;
    openFile.mockReturnValueOnce(
      new Promise((resolve) => {
        end = resolve;
      }),
    );
    const done = files.importFor(VIDEO);
    expect(state().isRunning).toBe(true);
    await files.importFor(VIDEO);
    await files.exportAs(EDITED);
    expect(openFile).toHaveBeenCalledOnce();
    expect(askExport).not.toHaveBeenCalled();
    end({ kind: "canceled" });
    await done;
    expect(state().isRunning).toBe(false);
    await files.exportAs(EDITED);
    expect(askExport).toHaveBeenCalledOnce();
  });

  it("remove the notice of the task before them, and the close button removes it too", async () => {
    const { files, state, openFile } = setUp();
    await files.importFor(VIDEO);
    expect(state().notice).not.toBeNull();
    openFile.mockResolvedValueOnce({ kind: "canceled" });
    const done = files.importFor(VIDEO);
    expect(state().notice).toBeNull();
    await done;
    expect(state().notice).toBeNull();
    await files.exportAs(EDITED);
    expect(state().notice).not.toBeNull();
    files.closeNotice();
    expect(state().notice).toBeNull();
  });

  it("end with a failure when a step throws", async () => {
    const { files, state, openFile, saveFile } = setUp();
    openFile.mockRejectedValueOnce(new Error("broken"));
    await files.importFor(VIDEO);
    expect(state()).toMatchObject({
      isRunning: false,
      notice: {
        kind: "importFailed",
        failure: { step: "work", detail: "broken" },
      },
    });
    saveFile.mockRejectedValueOnce(new Error("no save"));
    await files.exportAs(EDITED);
    expect(state()).toMatchObject({
      isRunning: false,
      notice: {
        kind: "exportFailed",
        failure: { step: "work", detail: "no save" },
      },
    });
    // A thrown value can have no text, and the buttons must work again also then.
    openFile.mockRejectedValueOnce(Object.create(null));
    await files.importFor(VIDEO);
    expect(state()).toMatchObject({
      isRunning: false,
      notice: { kind: "importFailed", failure: { step: "work" } },
    });
  });
});
