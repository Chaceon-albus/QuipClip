/**
 * The requests of the subtitle window in the main window (ADR 094): the answer to each request, the
 * second answer after a call that failed, and the rules of an export and of an import.
 */

import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { PieceStartsResult } from "@/features/speech/pieceStarts/client";
import type { PieceStartsRequest } from "@/features/speech/pieceStarts/types";
import { editSubtitle } from "@/features/speech/result/edit";
import { numberOfResult, numberOfSubtitles } from "@/features/speech/result/number";
import { recognizedAudioKey } from "@/features/speech/result/result";
import { createRecognitionResultStore } from "@/features/speech/result/store";
import type { SpeechRecognitionResult } from "@/features/speech/result/types";
import type { ExportedSubtitles } from "@/features/speech/result/unexported";
import type {
  AnswerSubtitlesRequestResult,
  SubtitleEditRequest,
  SubtitleImportRequest,
  SubtitlesAnswer,
  SubtitlesRequest,
  TakeSubtitlesRequestResult,
} from "@/features/speech/subtitlesWindow";
import {
  createRecognizeSpeechDialogStore,
  type RecognizeSpeechDialogState,
  type RecognizeSpeechPhase,
  type RecognizeSpeechTarget,
} from "./recognizeSpeechDialogController";
import type { EditedVideoChoice, SaveSubtitlesOffer } from "./saveSubtitlesModel";
import {
  pts,
  SECOND_STREAM,
  testImported,
  testPreset,
  testResult,
  testVideo,
} from "./speechTestSupport";
import {
  createSubtitlesWindowRequests,
  type RecognizableVideo,
  type TimelineVideo,
} from "./subtitlesWindowRequests";

const MEDIA_A = testImported("/a.mp4", 10, 1);
const KEY_A = recognizedAudioKey(MEDIA_A, undefined);

const SCOPE: PieceStartsRequest = {
  sources: [],
  pieces: [{ sourceId: "A", inPts: pts("0"), outPts: pts("2000") }],
  segmentCount: 1,
  preset: testPreset(),
};

/** An edited video of one piece, with one part whose text is `text`. */
const readyWith = (
  text: string,
  videosWithoutSubtitles = 0,
  exported: readonly ExportedSubtitles[] = [],
): EditedVideoChoice => ({
  kind: "ready",
  scope: SCOPE,
  parts: [
    { text, firstPiece: 0, startInPieceMs: 100, lastPiece: 0, endInPieceMs: 900 },
  ],
  exported,
  videosWithoutSubtitles,
});

const IMPORT: SubtitleImportRequest = {
  kind: "import",
  sourceId: "A",
  cues: [
    { startMs: 100, endMs: 900, text: "new" },
    { startMs: 1000, endMs: 1500, text: "newer" },
  ],
  replaces: null,
};

const FAILED_CALL: AnswerSubtitlesRequestResult = {
  kind: "failed",
  failure: { code: "unknown", detail: "the response is too large" },
};

function harness() {
  let offer: SaveSubtitlesOffer = {
    editedVideo: readyWith("one"),
    videos: [testVideo("A"), testVideo("B")],
  };
  let name: string | null = "talk.srt";
  let starts: PieceStartsResult = { kind: "starts", starts: [1.5] };
  let recognized: string | null = null;
  const videos: Record<string, TimelineVideo> = {
    A: { media: MEDIA_A, override: undefined },
  };
  /** The clips of the timeline, each with its source. */
  const clips: Record<string, string> = { a1: "A", a2: "A" };
  let takesEdit = true;
  let isOnTop = true;
  const results = createRecognitionResultStore();
  const dialog = createRecognizeSpeechDialogStore();
  const recognizable: Record<string, RecognizableVideo> = {};
  /** What the open of the dialog and the main window did, in order. */
  const effects: unknown[] = [];
  /** The texts of the video A at each call of `sendList`. The first of these lists has the revision 11. */
  const sentLists: (readonly string[] | undefined)[] = [];
  const loadSettings = vi.fn(() => Promise.resolve());
  const readStarts = vi.fn((_request: PieceStartsRequest) => Promise.resolve(starts));
  const readRecognizedAudio = vi.fn(() => recognized);
  const answers: SubtitlesAnswer[] = [];
  /** The number of the request of each answer. */
  const answered: number[] = [];
  /** What the calls of the answer give, in their order. After the last one, each call succeeds. */
  const outcomes: (AnswerSubtitlesRequestResult | Error)[] = [];
  const take = vi.fn<(number: number) => Promise<TakeSubtitlesRequestResult>>();
  const requests = createSubtitlesWindowRequests({
    take,
    answer: (number, answer) => {
      answered.push(number);
      answers.push(answer);
      const outcome = outcomes.shift() ?? { kind: "answered" };
      return outcome instanceof Error
        ? Promise.reject(outcome)
        : Promise.resolve(outcome);
    },
    loadSettings,
    readOffer: () => offer,
    readEditedVideoName: () => name,
    readStarts,
    readVideo: (sourceId) => videos[sourceId] ?? null,
    readClipVideo: (clipId) => videos[clips[clipId] ?? ""] ?? null,
    takesEdit: () => takesEdit,
    isRecognizeSpeechOnTop: () => isOnTop,
    sendList: () => {
      const stored = results.getState().results.get(KEY_A);
      return 10 + sentLists.push(stored?.cues.map(({ text }) => text));
    },
    readRecognizedAudio,
    recognizeSpeech: {
      store: dialog,
      open: (target) => {
        effects.push(target);
      },
      show: () => {
        effects.push("show");
      },
    },
    readRecognizable: (sourceId) => recognizable[sourceId] ?? null,
    bringForward: () => {
      effects.push("forward");
    },
    results,
  });
  return {
    requests,
    results,
    take,
    loadSettings,
    readStarts,
    readRecognizedAudio,
    sentLists,
    answers,
    answered,
    outcomes,
    videos,
    recognizable,
    effects,
    setDialog: (next: Partial<RecognizeSpeechDialogState>) => {
      dialog.setState(next);
    },
    setIsOnTop: (value: boolean) => {
      isOnTop = value;
    },
    setTakesEdit: (next: boolean) => {
      takesEdit = next;
    },
    setOffer: (next: Partial<SaveSubtitlesOffer>) => {
      offer = { ...offer, ...next };
    },
    setName: (next: string | null) => {
      name = next;
    },
    setStarts: (next: PieceStartsResult) => {
      starts = next;
    },
    setRecognized: (next: string | null) => {
      recognized = next;
    },
    keep: (result: SpeechRecognitionResult) => {
      const { keep, removals } = results.getState();
      expect(keep(result, removals)).toBe(true);
      return result;
    },
    stored: () => results.getState().results.get(KEY_A),
    /** Serves `request`, and gives the last answer to it. */
    ask: async (request: SubtitlesRequest): Promise<SubtitlesAnswer | undefined> => {
      take.mockResolvedValueOnce({ kind: "request", request });
      await requests.serve(1);
      return answers[answers.length - 1];
    },
  };
}

beforeEach(() => {
  vi.spyOn(console, "error").mockImplementation(() => undefined);
});

afterEach(() => {
  vi.restoreAllMocks();
});

describe("the answer to a request", () => {
  it("goes for the number of the request, one time", async () => {
    const h = harness();
    h.take.mockResolvedValue({ kind: "request", request: IMPORT });
    await h.requests.serve(7);
    expect(h.take).toHaveBeenCalledWith(7);
    expect(h.answers).toEqual([{ kind: "imported", count: 2, leftOut: 0 }]);
    expect(h.answered).toEqual([7]);
  });

  it("does not go for a request that is no longer there", async () => {
    const h = harness();
    h.take.mockResolvedValue({ kind: "none" });
    await h.requests.serve(7);
    expect(h.answers).toEqual([]);
  });

  it("is a failure for a request of another shape, and for a take that failed or threw", async () => {
    const h = harness();
    h.take.mockResolvedValueOnce({ kind: "unreadable" });
    await h.requests.serve(1);
    h.take.mockResolvedValueOnce({
      kind: "failed",
      failure: { code: "unknown", detail: "no response" },
    });
    await h.requests.serve(2);
    h.take.mockRejectedValueOnce(new Error("broken"));
    await h.requests.serve(3);
    expect(h.answers).toEqual([
      { kind: "failed", detail: null },
      { kind: "failed", detail: "no response" },
      { kind: "failed", detail: "broken" },
    ]);
    expect(h.answered).toEqual([1, 2, 3]);
  });

  it("is a failure with the diagnostic when the work throws", async () => {
    const h = harness();
    h.readRecognizedAudio.mockImplementation(() => {
      throw new Error("no store");
    });
    expect(await h.ask(IMPORT)).toEqual({ kind: "failed", detail: "no store" });
    h.readStarts.mockRejectedValueOnce(new Error("no starts"));
    expect(await h.ask({ kind: "export", form: "editedVideo" })).toEqual({
      kind: "failed",
      detail: "no starts",
    });
    expect(h.answers).toHaveLength(2);
  });

  it("is also there when the work throws a value that has no text", async () => {
    const h = harness();
    h.readStarts.mockRejectedValueOnce(Object.create(null));
    expect(await h.ask({ kind: "export", form: "editedVideo" })).toMatchObject({
      kind: "failed",
    });
    h.take.mockRejectedValueOnce(Object.create(null));
    await h.requests.serve(2);
    expect(h.answers).toHaveLength(2);
    expect(h.answers[1]).toMatchObject({ kind: "failed" });
    expect(h.answered).toEqual([1, 2]);
  });

  it("goes again as it was for an import, and not a third time", async () => {
    const h = harness();
    h.outcomes.push(FAILED_CALL, FAILED_CALL);
    await h.ask(IMPORT);
    const imported = { kind: "imported", count: 2, leftOut: 0 };
    expect(h.answers).toEqual([imported, imported]);
    expect(h.answered).toEqual([1, 1]);
  });

  it("goes again as a short failure for an export", async () => {
    const h = harness();
    h.outcomes.push(FAILED_CALL, new Error("still broken"));
    await h.ask({
      kind: "export",
      form: "originalVideo",
      sourceId: "A",
      format: "srt",
    });
    expect(h.answers).toMatchObject([
      { kind: "ready" },
      { kind: "failed", detail: "the response is too large" },
    ]);
    // A call that threw counts as a call that failed.
    h.outcomes.push(new Error("too large"));
    await h.ask({ kind: "export", form: "editedVideo" });
    expect(h.answers.slice(2)).toMatchObject([
      { kind: "ready" },
      { kind: "failed", detail: "too large" },
    ]);
    expect(h.answered).toEqual([1, 1, 1, 1]);
  });

  it("does not go again when nobody waits for it", async () => {
    const h = harness();
    h.outcomes.push({ kind: "notWaiting" });
    await h.ask(IMPORT);
    expect(h.answers).toHaveLength(1);
  });
});

describe("an export of the edited video", () => {
  const request: SubtitlesRequest = { kind: "export", form: "editedVideo" };

  it("has the cues with the times of the export, the name and the videos with no subtitles", async () => {
    const h = harness();
    h.setOffer({ editedVideo: readyWith("one", 2) });
    expect(await h.ask(request)).toEqual({
      kind: "ready",
      form: "editedVideo",
      number: 1,
      cues: [{ startMs: 1600, endMs: 2400, text: "one" }],
      suggestedName: "talk.srt",
      videosWithoutSubtitles: 2,
    });
    expect(h.readStarts).toHaveBeenCalledWith(SCOPE);
  });

  it("waits for the read of the settings, and then takes all facts at one time", async () => {
    const h = harness();
    h.setOffer({
      editedVideo: {
        kind: "blocked",
        reason: "loadingSettings",
        videosWithoutSubtitles: 0,
      },
    });
    let ended = (): void => undefined;
    h.loadSettings.mockReturnValueOnce(
      new Promise((resolve) => {
        ended = resolve;
      }),
    );
    // A change of the stores while Rust computes the starts does not change the cues or the name.
    h.readStarts.mockImplementationOnce(() => {
      h.setOffer({ editedVideo: readyWith("three", 4) });
      h.setName("third.srt");
      return Promise.resolve({ kind: "starts", starts: [0] });
    });
    const answer = h.ask(request);
    await new Promise((resolve) => setTimeout(resolve, 0));
    expect(h.answers).toEqual([]);
    h.setOffer({ editedVideo: readyWith("two", 1) });
    h.setName("second.srt");
    ended();
    expect(await answer).toEqual({
      kind: "ready",
      form: "editedVideo",
      number: 1,
      cues: [{ startMs: 100, endMs: 900, text: "two" }],
      suggestedName: "second.srt",
      videosWithoutSubtitles: 1,
    });
  });

  it("gives the reason of the Save Subtitles dialog, and asks for no start then", async () => {
    const h = harness();
    h.setOffer({
      editedVideo: {
        kind: "blocked",
        reason: "settingsFailed",
        videosWithoutSubtitles: 0,
      },
    });
    expect(await h.ask(request)).toEqual({
      kind: "refused",
      form: "editedVideo",
      reason: "settingsFailed",
    });
    expect(h.readStarts).not.toHaveBeenCalled();
  });

  it("gives the failure of export_piece_starts", async () => {
    const h = harness();
    const failure = { code: "noAudio", detail: "stream 1" } as const;
    h.setStarts({ kind: "failed", failure });
    expect(await h.ask(request)).toEqual({
      kind: "startsFailed",
      form: "editedVideo",
      failure,
    });
  });
});

describe("an export of an original video", () => {
  const requestOf = (sourceId: string): SubtitlesRequest => ({
    kind: "export",
    form: "originalVideo",
    sourceId,
    format: "json",
  });

  it("has the cues of the video of the request, the name and the facts", async () => {
    const h = harness();
    expect(await h.ask(requestOf("B"))).toEqual({
      kind: "ready",
      form: "originalVideo",
      number: 1,
      cues: [{ startMs: 0, endMs: 1000, text: "B" }],
      suggestedName: "b.json",
      video: "b.mp4",
      engine: "funAsrNano",
      language: "en",
    });
    // Only the edited video needs the settings.
    expect(h.loadSettings).not.toHaveBeenCalled();
  });

  it("never takes another video in place of one that has no subtitles or that is gone", async () => {
    const h = harness();
    h.setOffer({ videos: [testVideo("B")] });
    expect(await h.ask(requestOf("A"))).toEqual({
      kind: "refused",
      form: "originalVideo",
      reason: "noSubtitles",
    });
    delete h.videos.A;
    expect(await h.ask(requestOf("A"))).toEqual({
      kind: "refused",
      form: "originalVideo",
      reason: "notOnTimeline",
    });
  });
});

describe("an import", () => {
  it("stores the cues as the result of the audio track that the source has at the request", async () => {
    const h = harness();
    h.videos.A = { media: MEDIA_A, override: SECOND_STREAM };
    expect(await h.ask(IMPORT)).toEqual({ kind: "imported", count: 2, leftOut: 0 });
    const key = recognizedAudioKey(MEDIA_A, SECOND_STREAM);
    expect([...h.results.getState().results.keys()]).toEqual([key]);
    expect(h.results.getState().results.get(key)).toMatchObject({
      engine: null,
      language: null,
      cues: IMPORT.cues,
    });
  });

  it("gives the number of the cues that it left out, and of those that the video has now", async () => {
    const h = harness();
    h.videos.A = {
      media: testImported("/a.mp4", 10, 1, {
        // The video starts 950 ms after the container.
        videoStartPts: pts("950"),
        formatStartTime: { n: 0, d: 1 },
      }),
      override: undefined,
    };
    expect(await h.ask(IMPORT)).toEqual({ kind: "imported", count: 1, leftOut: 1 });
    expect(h.stored()?.cues).toEqual([{ startMs: 50, endMs: 550, text: "newer" }]);
  });

  it("asks before it replaces subtitles, and changes nothing until then", async () => {
    const h = harness();
    const before = h.keep(testResult(MEDIA_A));
    const question = {
      kind: "hasSubtitles",
      count: 1,
      result: numberOfResult(before),
      hasChanges: false,
    } as const;
    expect(await h.ask(IMPORT)).toEqual(question);
    expect(h.stored()).toBe(before);
    const { result, hasChanges } = question;
    expect(await h.ask({ ...IMPORT, replaces: { result, hasChanges } })).toEqual({
      kind: "imported",
      count: 2,
      leftOut: 0,
    });
    expect(h.stored()?.cues).toEqual(IMPORT.cues);
  });

  it("asks again when the video has another result by then", async () => {
    const h = harness();
    const first = numberOfResult(h.keep(testResult(MEDIA_A)));
    const second = h.keep(
      testResult(MEDIA_A, {
        cues: [
          { startMs: 0, endMs: 1, text: "x" },
          { startMs: 1, endMs: 2, text: "y" },
          { startMs: 2, endMs: 3, text: "z" },
        ],
      }),
    );
    const replaces = { result: first, hasChanges: true };
    expect(await h.ask({ ...IMPORT, replaces })).toEqual({
      kind: "hasSubtitles",
      count: 3,
      result: numberOfResult(second),
      hasChanges: false,
    });
    expect(h.stored()).toBe(second);
  });

  it("asks nothing when the result has no cue, or when it is gone by then", async () => {
    const h = harness();
    const empty = h.keep(testResult(MEDIA_A, { cues: [] }));
    expect(await h.ask(IMPORT)).toMatchObject({ kind: "imported" });
    expect(h.stored()).not.toBe(empty);
    h.results.getState().removeAll();
    const replaces = { result: numberOfResult(empty), hasChanges: false };
    expect(await h.ask({ ...IMPORT, replaces })).toMatchObject({ kind: "imported" });
  });

  it("is refused for each reason, in the order of the checks, and the result stays", async () => {
    const h = harness();
    const before = h.keep(testResult(MEDIA_A));
    // Each step removes the reason of the step before it.
    const late = { ...IMPORT, cues: [{ startMs: 0, endMs: 100, text: "early" }] };
    const noStart = testImported("/a.mp4", 10, 1, { videoStartPts: null });
    const lateStart = testImported("/a.mp4", 10, 1, {
      videoStartPts: pts("950"),
      formatStartTime: { n: 0, d: 1 },
    });
    delete h.videos.A;
    h.setRecognized(KEY_A);
    expect(await h.ask(late)).toEqual({ kind: "refused", reason: "notOnTimeline" });
    h.videos.A = { media: noStart, override: undefined };
    expect(await h.ask(late)).toEqual({ kind: "refused", reason: "recognitionRuns" });
    // A recognition of another audio does not count.
    h.setRecognized("another audio");
    expect(await h.ask(late)).toEqual({ kind: "refused", reason: "noStartPts" });
    h.videos.A = { media: lateStart, override: undefined };
    expect(await h.ask(late)).toEqual({ kind: "refused", reason: "noCueLeft" });
    expect(h.stored()).toBe(before);
    // Only then comes the question.
    expect(await h.ask(IMPORT)).toMatchObject({ kind: "hasSubtitles" });
  });
});

describe("the changes that no file has (ADR 095)", () => {
  const CUES = [
    { startMs: 1000, endMs: 2000, text: "one" },
    { startMs: 2000, endMs: 3000, text: "two" },
  ];
  const EXPORT_A: SubtitlesRequest = {
    kind: "export",
    form: "originalVideo",
    sourceId: "A",
    format: "srt",
  };

  /** A harness whose video A has `CUES`. The offer follows the store. */
  function editing() {
    const h = harness();
    h.keep(testResult(MEDIA_A, { cues: CUES }));
    const stored = (): SpeechRecognitionResult => {
      const result = h.stored();
      if (result === undefined) {
        throw new Error("no result");
      }
      return result;
    };
    return {
      ...h,
      stored,
      /** Gives the cue `index` of `CUES` the text `text`, or deletes it. */
      edit: (index: number, text: string | null) => {
        const edit = editSubtitle(stored(), CUES[index], text);
        if (edit.kind !== "edited") {
          throw new Error(edit.kind);
        }
        h.results.getState().edit(stored(), edit.result);
        h.setOffer({ videos: [testVideo("A", { result: edit.result })] });
      },
      hasChanges: () => h.results.getState().unexportedChanges(stored()).size > 0,
      /** Runs an export, and gives the number of its answer. */
      exportNow: async (request: SubtitlesRequest = EXPORT_A): Promise<number> => {
        const answer = await h.ask(request);
        if (answer?.kind !== "ready") {
          throw new Error("the export is not ready");
        }
        return answer.number;
      },
      report: (number: number) => h.ask({ kind: "exported", number }),
    };
  }

  it("stay until the window says that the file is written", async () => {
    const h = editing();
    h.edit(0, "ONE");
    const number = await h.exportNow();
    expect(h.hasChanges()).toBe(true);
    expect(await h.report(number)).toEqual({ kind: "noted" });
    expect(h.hasChanges()).toBe(false);
    // One report is enough, and a second one changes nothing.
    expect(await h.report(number)).toEqual({ kind: "unknownExport" });
  });

  it("are those of the moment of the cues, not of the report", async () => {
    const h = editing();
    h.edit(0, "ONE");
    const number = await h.exportNow();
    h.edit(1, "TWO");
    await h.report(number);
    expect(h.hasChanges()).toBe(true);
    // The file has the first change.
    h.edit(1, "two");
    expect(h.hasChanges()).toBe(false);
  });

  it("follow the last export only, and another number changes nothing", async () => {
    const h = editing();
    h.edit(0, "ONE");
    const first = await h.exportNow();
    h.edit(0, "Uno");
    const second = await h.exportNow();
    expect(second).not.toBe(first);
    for (const number of [first, second + 1, 0]) {
      expect(await h.report(number)).toEqual({ kind: "unknownExport" });
    }
    expect(h.hasChanges()).toBe(true);
    expect(await h.report(second)).toEqual({ kind: "noted" });
    expect(h.hasChanges()).toBe(false);
  });

  it("follow the subtitles that the edited video has", async () => {
    const h = editing();
    const [covered] = h.stored().cues;
    h.edit(0, "ONE");
    const exportOf = async (): Promise<void> => {
      const exported = [{ result: h.stored(), covered: new Set([covered]) }];
      h.setOffer({ editedVideo: readyWith("ONE", 0, exported) });
      await h.report(await h.exportNow({ kind: "export", form: "editedVideo" }));
    };
    await exportOf();
    expect(h.hasChanges()).toBe(false);
    h.edit(1, "TWO");
    await exportOf();
    expect(h.hasChanges()).toBe(true);
  });

  it("are in the question of an import", async () => {
    const h = editing();
    h.edit(0, "ONE");
    const number = numberOfResult(h.stored());
    const question = { kind: "hasSubtitles", count: 2, result: number };
    expect(await h.ask(IMPORT)).toEqual({ ...question, hasChanges: true });
    await h.report(await h.exportNow());
    expect(await h.ask(IMPORT)).toEqual({ ...question, hasChanges: false });
  });

  it("need a question that names them before an import replaces them", async () => {
    const h = editing();
    h.edit(0, "ONE");
    const before = h.stored();
    const result = numberOfResult(before);
    // After an Undo, an export and a Redo, the result has changes that the question did not name.
    expect(await h.ask({ ...IMPORT, replaces: { result, hasChanges: false } })).toEqual(
      { kind: "hasSubtitles", count: 2, result, hasChanges: true },
    );
    expect(h.stored()).toBe(before);
    expect(
      await h.ask({ ...IMPORT, replaces: { result, hasChanges: true } }),
    ).toMatchObject({ kind: "imported" });
  });

  it("need no other question when an export wrote them after the question", async () => {
    const h = editing();
    h.edit(0, "ONE");
    const result = numberOfResult(h.stored());
    await h.report(await h.exportNow());
    expect(
      await h.ask({ ...IMPORT, replaces: { result, hasChanges: true } }),
    ).toMatchObject({ kind: "imported" });
  });

  it.each(["before", "after"] as const)(
    "follow the export that started last, when an older one gets its starts %s its report",
    async (moment) => {
      const h = editing();
      const [, unchanged] = h.stored().cues;
      h.edit(0, "ONE");
      // The older export does not have the subtitle with the change.
      const exported = [{ result: h.stored(), covered: new Set([unchanged]) }];
      h.setOffer({ editedVideo: readyWith("two", 0, exported) });
      // The user closes the window while Rust reads the starts, opens it again, and exports again.
      let giveStarts: (result: PieceStartsResult) => void = () => undefined;
      h.readStarts.mockReturnValueOnce(
        new Promise((resolve) => {
          giveStarts = resolve;
        }),
      );
      h.take.mockResolvedValueOnce({
        kind: "request",
        request: { kind: "export", form: "editedVideo" },
      });
      const abandoned = h.requests.serve(1);
      const last = await h.exportNow();
      const reportLast = async (): Promise<void> => {
        expect(await h.report(last)).toEqual({ kind: "noted" });
        expect(h.hasChanges()).toBe(false);
      };
      if (moment === "after") {
        await reportLast();
      }
      giveStarts({ kind: "starts", starts: [1.5] });
      await abandoned;
      const older = h.answers[h.answers.length - 1];
      if (older.kind !== "ready") {
        throw new Error("the older export is not ready");
      }
      expect(older.form).toBe("editedVideo");
      expect(await h.report(older.number)).toEqual({ kind: "unknownExport" });
      if (moment === "before") {
        expect(h.hasChanges()).toBe(true);
        await reportLast();
      }
      expect(await h.report(last)).toEqual({ kind: "unknownExport" });
    },
  );

  it("need a new export after one that started later and gave no subtitles", async () => {
    const h = editing();
    h.edit(0, "ONE");
    const first = await h.exportNow();
    expect(await h.ask({ ...EXPORT_A, sourceId: "C" })).toMatchObject({
      kind: "refused",
    });
    for (const number of [first, first + 1]) {
      expect(await h.report(number)).toEqual({ kind: "unknownExport" });
    }
    expect(h.hasChanges()).toBe(true);
  });

  it("get the same answer again after a call that failed", async () => {
    const h = editing();
    const number = await h.exportNow();
    h.outcomes.push(FAILED_CALL);
    await h.report(number);
    expect(h.answers.slice(1)).toEqual([{ kind: "noted" }, { kind: "noted" }]);
  });
});

describe("an edit (ADR 095)", () => {
  const CUES = [
    { startMs: 1000, endMs: 2000, text: "one" },
    { startMs: 2000, endMs: 3000, text: "two" },
  ];

  /** A harness whose video has `CUES`, and the request that names the first cue. */
  function editing() {
    const h = harness();
    const before = h.keep(testResult(MEDIA_A, { cues: CUES }));
    const request: SubtitleEditRequest = {
      kind: "edit",
      clipId: "a1",
      subtitles: numberOfSubtitles(before),
      startMs: 1000,
      endMs: 2000,
      text: "ONE",
    };
    return { ...h, before, request };
  }

  it("stores the result with the new text, and keeps the number of the subtitles", async () => {
    const h = editing();
    expect(await h.ask(h.request)).toEqual({ kind: "edited", revision: 11 });
    expect(h.stored()).toEqual({
      ...h.before,
      cues: [{ ...CUES[0], text: "ONE" }, CUES[1]],
    });
    // So the same name of the cue works for the next edit, also through another clip of the video.
    expect(await h.ask({ ...h.request, clipId: "a2", text: " 1 \n\n" })).toEqual({
      kind: "edited",
      revision: 12,
    });
    expect(h.stored()?.cues[0].text).toBe("1");
  });

  it("names the list that goes to the window with the change, and sends it before the answer", async () => {
    const h = editing();
    await h.ask(h.request);
    expect(h.sentLists).toEqual([["ONE", "two"]]);
    expect(await h.ask({ ...h.request, text: null })).toEqual({
      kind: "edited",
      revision: 12,
    });
    expect(h.sentLists[1]).toEqual(["two"]);
    // An edit that changes nothing sends no list for it.
    await h.ask(h.request);
    await h.ask({ ...h.request, startMs: 2000, endMs: 3000, text: "x".repeat(1001) });
    h.setTakesEdit(false);
    await h.ask({ ...h.request, startMs: 2000, endMs: 3000 });
    expect(h.answers.slice(2)).toEqual([
      { kind: "gone" },
      { kind: "tooLong" },
      { kind: "busy" },
    ]);
    expect(h.sentLists).toHaveLength(2);
  });

  it("deletes the cue with no text, and with a text that is empty when it is clean", async () => {
    for (const text of [null, "", " \n\u3000"]) {
      const h = editing();
      expect(await h.ask({ ...h.request, text })).toEqual({
        kind: "edited",
        revision: 11,
      });
      expect(h.stored()?.cues).toEqual([CUES[1]]);
    }
  });

  it("keeps the result object for the same text, and says that the subtitle has it", async () => {
    const h = editing();
    expect(await h.ask({ ...h.request, text: "one " })).toEqual({
      kind: "edited",
      revision: 11,
    });
    expect(h.stored()).toBe(h.before);
  });

  it("finds no cue for each other name", async () => {
    const h = editing();
    for (const change of [
      { clipId: "b1" },
      { subtitles: h.request.subtitles + 1 },
      { startMs: 1001 },
      { endMs: 1999 },
    ]) {
      expect(await h.ask({ ...h.request, ...change }), JSON.stringify(change)).toEqual({
        kind: "gone",
      });
    }
    expect(h.stored()).toBe(h.before);
    h.results.getState().removeAll();
    expect(await h.ask(h.request)).toEqual({ kind: "gone" });
  });

  it("does not change the subtitles of another audio track that have a cue with the same times", async () => {
    const h = editing();
    h.videos.A = { media: MEDIA_A, override: SECOND_STREAM };
    const other = h.keep(testResult(MEDIA_A, { cues: CUES }, SECOND_STREAM));
    expect(await h.ask(h.request)).toEqual({ kind: "gone" });
    expect([...h.results.getState().results.values()]).toEqual([h.before, other]);
    expect(h.results.getState().results.get(other.audioKey)).toBe(other);
    expect(h.stored()).toBe(h.before);
  });

  it("does not change the subtitles of a later recognition or import", async () => {
    const h = editing();
    const later = h.keep(testResult(MEDIA_A, { cues: CUES }));
    expect(await h.ask(h.request)).toEqual({ kind: "gone" });
    expect(h.stored()).toBe(later);
  });

  it("refuses a text above the limit", async () => {
    const h = editing();
    expect(await h.ask({ ...h.request, text: "字".repeat(1001) })).toEqual({
      kind: "tooLong",
    });
    expect(h.stored()).toBe(h.before);
    expect(await h.ask({ ...h.request, text: "字".repeat(1000) })).toEqual({
      kind: "edited",
      revision: 11,
    });
  });

  it("changes nothing while the page takes no edit, whatever the request names", async () => {
    const h = editing();
    h.setTakesEdit(false);
    for (const change of [{}, { text: null }, { clipId: "b1" }, { text: "one" }]) {
      expect(await h.ask({ ...h.request, ...change })).toEqual({ kind: "busy" });
    }
    expect(h.stored()).toBe(h.before);
    h.setTakesEdit(true);
    expect(await h.ask(h.request)).toEqual({ kind: "edited", revision: 11 });
  });

  it("changes nothing while a recognition of the same audio runs, whose end would replace the change (ADR 110)", async () => {
    const h = editing();
    h.setRecognized(h.before.audioKey);
    for (const change of [{}, { text: null }]) {
      expect(await h.ask({ ...h.request, ...change })).toEqual({
        kind: "recognitionRuns",
      });
    }
    expect(h.stored()).toBe(h.before);
    // The other reasons come first, and a text that changes nothing needs no refusal.
    expect(await h.ask({ ...h.request, startMs: 1001 })).toEqual({ kind: "gone" });
    expect(await h.ask({ ...h.request, text: "one" })).toEqual({
      kind: "edited",
      revision: 11,
    });
    h.setRecognized("another audio");
    expect(await h.ask(h.request)).toEqual({ kind: "edited", revision: 12 });
  });

  it("gets the same answer again after a call that failed", async () => {
    const h = editing();
    h.outcomes.push(FAILED_CALL);
    await h.ask(h.request);
    const edited = { kind: "edited", revision: 11 };
    expect(h.answers).toEqual([edited, edited]);
  });
});

describe("the request for the Recognize Speech dialog (ADR 111)", () => {
  const TARGET_A: RecognizeSpeechTarget = {
    sourceId: "A",
    clipId: "a1",
    name: "a.mp4",
  };
  const TARGET_B: RecognizeSpeechTarget = {
    sourceId: "B",
    clipId: "b1",
    name: "b.mp4",
  };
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
    progress: null,
  };
  const CANCELING: RecognizeSpeechPhase = { ...JOB, kind: "canceling", cause: "user" };
  const ENDED: RecognizeSpeechPhase = {
    kind: "ended",
    outcome: { kind: "discarded", cause: "removal" },
  };
  const finishedWith = (cueCount: number): RecognizeSpeechPhase => ({
    kind: "ended",
    outcome: {
      kind: "finished",
      cueCount,
      audioKey: "a",
      engine: "funAsrNano",
      language: "en",
      duration: "00:00:10",
    },
  });
  const OPENED = { kind: "opened" };
  const refused = (reason: string) => ({ kind: "refused", reason });
  const forSource = (sourceId: string | null): SubtitlesRequest => ({
    kind: "recognize",
    sourceId,
  });

  function asking() {
    const h = harness();
    h.recognizable.A = { target: TARGET_A, hasAudio: true };
    h.recognizable.B = { target: TARGET_B, hasAudio: false };
    return h;
  }

  it("opens the dialog for the file, and then brings the main window forward", async () => {
    const h = asking();
    expect(await h.ask(forSource("A"))).toEqual(OPENED);
    expect(h.effects).toEqual([TARGET_A, "forward"]);
  });

  it("refuses a file that is not on the timeline, and one with no audio", async () => {
    const h = asking();
    expect(await h.ask(forSource("C"))).toEqual(refused("notOnTimeline"));
    expect(await h.ask(forSource("B"))).toEqual(refused("noAudio"));
    expect(h.effects).toEqual([]);
  });

  it("shows the recognition that runs or ends, for each file and for none", async () => {
    for (const phase of [RUNNING, CANCELING]) {
      const h = asking();
      h.setDialog({ phase, target: TARGET_A });
      for (const sourceId of ["A", "B", "C", null]) {
        h.effects.length = 0;
        expect(await h.ask(forSource(sourceId))).toEqual(OPENED);
        expect(h.effects).toEqual(["show", "forward"]);
      }
    }
  });

  it("shows an outcome that waits and that gave no subtitles, before a new setup for each file", async () => {
    // The subtitle window does not say why it has no subtitles.
    for (const phase of [ENDED, finishedWith(0)]) {
      const h = asking();
      h.recognizable.B = { target: TARGET_B, hasAudio: true };
      h.setDialog({ phase, target: TARGET_A });
      for (const sourceId of [null, "A", "B"]) {
        h.effects.length = 0;
        expect(await h.ask(forSource(sourceId))).toEqual(OPENED);
        expect(h.effects).toEqual(["show", "forward"]);
      }
    }
  });

  it("opens a new setup for a file after a recognition that gave subtitles", async () => {
    const h = asking();
    h.recognizable.B = { target: TARGET_B, hasAudio: true };
    h.setDialog({ phase: finishedWith(1), target: TARGET_A });
    expect(await h.ask(forSource(null))).toEqual(OPENED);
    expect(await h.ask(forSource("A"))).toEqual(OPENED);
    expect(await h.ask(forSource("B"))).toEqual(OPENED);
    expect(h.effects).toEqual([
      "show",
      "forward",
      TARGET_A,
      "forward",
      TARGET_B,
      "forward",
    ]);
  });

  it("refuses a file that it cannot recognize also while an outcome waits", async () => {
    const h = asking();
    h.setDialog({ phase: ENDED, target: TARGET_A });
    delete h.recognizable.A;
    expect(await h.ask(forSource("A"))).toEqual(refused("notOnTimeline"));
    expect(await h.ask(forSource("B"))).toEqual(refused("noAudio"));
    expect(h.effects).toEqual([]);
  });

  it("is refused with no recognition to show", async () => {
    const h = asking();
    expect(await h.ask(forSource(null))).toEqual(refused("notRunning"));
    expect(h.effects).toEqual([]);
  });

  it("is refused while the page takes no edit, whatever it names", async () => {
    const h = asking();
    h.setTakesEdit(false);
    for (const phase of [{ kind: "idle" } as const, RUNNING, ENDED]) {
      h.setDialog({ phase });
      for (const sourceId of ["A", "C", null]) {
        expect(await h.ask(forSource(sourceId))).toEqual(refused("busy"));
      }
    }
    expect(h.effects).toEqual([]);
  });

  it("only brings the main window forward while the dialog is open for the file or on the recognition", async () => {
    const h = asking();
    // The open dialog is the reason why the page takes no edit.
    h.setTakesEdit(false);
    h.setDialog({ open: true, phase: { kind: "idle" }, target: TARGET_A });
    expect(await h.ask(forSource("A"))).toEqual(OPENED);
    expect(await h.ask(forSource("B"))).toEqual(refused("busy"));
    // The dialog is back at its setup after a cancel, so there is no recognition to show.
    expect(await h.ask(forSource(null))).toEqual(refused("notRunning"));
    h.setDialog({ phase: ENDED });
    expect(await h.ask(forSource(null))).toEqual(OPENED);
    h.setDialog({ phase: RUNNING });
    expect(await h.ask(forSource("B"))).toEqual(OPENED);
    expect(h.effects).toEqual(["forward", "forward", "forward"]);
  });

  it("is refused while another dialog is over the open one", async () => {
    const h = asking();
    h.setTakesEdit(false);
    h.setIsOnTop(false);
    for (const phase of [{ kind: "idle" } as const, RUNNING, ENDED]) {
      h.setDialog({ open: true, phase, target: TARGET_A });
      for (const sourceId of ["A", "B", null]) {
        expect(await h.ask(forSource(sourceId))).toEqual(refused("busy"));
      }
    }
    expect(h.effects).toEqual([]);
  });

  it("gets the same answer again after a call that failed, and opens the dialog one time", async () => {
    const h = asking();
    h.outcomes.push(FAILED_CALL);
    await h.ask(forSource("A"));
    expect(h.answers).toEqual([OPENED, OPENED]);
    expect(h.effects).toEqual([TARGET_A, "forward"]);
  });
});
