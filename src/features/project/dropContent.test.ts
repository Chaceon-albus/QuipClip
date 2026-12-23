import { describe, expect, it, vi } from "vitest";
import { createAudioOverrideStore } from "@/features/media/audioOverrideStore";
import {
  NO_UNEXPORTED_SUBTITLES,
  type UnexportedSubtitles,
} from "@/features/speech/result/unexported";
import type { SpeechRecognitionResult } from "@/features/speech/result/types";
import type { SequenceSource } from "@/features/timeline/sequence";
import { createTimelineStore } from "@/features/timeline/store";
import type { Pts, TickCount } from "@/types/project";
import { projectContentOf } from "./document";
import {
  confirmWorkToLose,
  hasChangesToSaveNow,
  hasWorkToLoseNow,
  type DropContentAnswer,
  type DropContentLoss,
  type WorkToLoseRead,
} from "./dropContent";
import { flush, held } from "./projectTestSupport";
import type { ProjectSaveResult } from "./saveStep";
import { createProjectStore } from "./store";

/** The read of a project with or without work to lose, whose subtitles have no changes. */
const WORK: WorkToLoseRead = {
  kind: "read",
  workToLose: true,
  subtitles: NO_UNEXPORTED_SUBTITLES,
};
const NO_WORK: WorkToLoseRead = { ...WORK, workToLose: false };

/** A fake save step, a fake prompt and a fake autosave test with its read. */
function harness(answers: DropContentAnswer[], reads: WorkToLoseRead[]) {
  const calls: string[] = [];
  const saves: ProjectSaveResult[] = [];
  const saveStep = {
    save: vi.fn(() => {
      calls.push("save");
      return Promise.resolve(
        saves.shift() ?? ({ status: "saved", path: "/p.qcproj", bound: true } as const),
      );
    }),
    whenIdle: vi.fn(() => {
      calls.push("whenIdle");
      return Promise.resolve();
    }),
  };
  const ask = vi.fn((_loss: DropContentLoss) => {
    calls.push("ask");
    return Promise.resolve(answers.shift() ?? "cancel");
  });
  const test = vi.fn(() => {
    calls.push("test");
    return Promise.resolve(reads.shift() ?? NO_WORK);
  });
  const beforeAsk = vi.fn(() => {
    calls.push("beforeAsk");
  });
  return { calls, saves, saveStep, ask, test, beforeAsk };
}

describe("confirmWorkToLose", () => {
  it("continues with no work to lose, and asks nothing", async () => {
    const h = harness([], [NO_WORK]);
    await expect(confirmWorkToLose(h)).resolves.toEqual({
      kind: "continue",
      dontSave: false,
    });
    expect(h.calls).toEqual(["whenIdle", "test"]);
  });

  it("continues with dontSave after Don't Save, and stops after Cancel", async () => {
    const dontSave = harness(["dontSave"], [WORK]);
    await expect(confirmWorkToLose(dontSave)).resolves.toEqual({
      kind: "continue",
      dontSave: true,
    });
    expect(dontSave.saveStep.save).not.toHaveBeenCalled();
    const cancel = harness(["cancel"], [WORK]);
    await expect(confirmWorkToLose(cancel)).resolves.toEqual({
      kind: "stop",
      saveError: null,
    });
    expect(cancel.saveStep.save).not.toHaveBeenCalled();
  });

  it("saves, tests again, and continues when no work is left", async () => {
    const h = harness(["save"], [WORK, NO_WORK]);
    await expect(confirmWorkToLose(h)).resolves.toEqual({
      kind: "continue",
      dontSave: false,
    });
    expect(h.calls).toEqual([
      "whenIdle",
      "test",
      "beforeAsk",
      "ask",
      "save",
      "whenIdle",
      "test",
    ]);
    expect(h.saveStep.save).toHaveBeenCalledWith("save");
  });

  it("asks again while a save left work to lose", async () => {
    const h = harness(["save", "save", "dontSave"], [WORK, WORK, WORK]);
    await expect(confirmWorkToLose(h)).resolves.toEqual({
      kind: "continue",
      dontSave: true,
    });
    expect(h.ask).toHaveBeenCalledTimes(3);
    expect(h.saveStep.save).toHaveBeenCalledTimes(2);
  });

  it("waits for a save that runs at the end of a test, and tests again (ADR 089)", async () => {
    const h = harness([], [{ kind: "saveRuns" }, NO_WORK]);
    await expect(confirmWorkToLose(h)).resolves.toEqual({
      kind: "continue",
      dontSave: false,
    });
    expect(h.calls).toEqual(["whenIdle", "test", "whenIdle", "test"]);
  });

  it("answers blocked and stale from the read at the end of a test, and asks nothing", async () => {
    const blocked = harness(["dontSave"], [{ kind: "blocked" }]);
    await expect(confirmWorkToLose(blocked)).resolves.toEqual({ kind: "blocked" });
    const stale = harness(["dontSave"], [{ kind: "stale" }]);
    await expect(confirmWorkToLose(stale)).resolves.toEqual({ kind: "stale" });
    expect(blocked.ask).not.toHaveBeenCalled();
    expect(stale.ask).not.toHaveBeenCalled();
  });

  it("stops after a canceled save dialog, and after a failed save with its error", async () => {
    const canceled = harness(["save"], [WORK]);
    canceled.saves.push({ status: "canceled" });
    await expect(confirmWorkToLose(canceled)).resolves.toEqual({
      kind: "stop",
      saveError: null,
    });
    const failed = harness(["save"], [WORK]);
    failed.saves.push({ status: "failed", error: { kind: "noClip" } });
    await expect(confirmWorkToLose(failed)).resolves.toEqual({
      kind: "stop",
      saveError: { kind: "noClip" },
    });
  });

  it("waits for the save step that runs before it tests", async () => {
    const h = harness([], [NO_WORK]);
    const running = held<void>();
    h.saveStep.whenIdle.mockReturnValueOnce(running.promise);
    const result = confirmWorkToLose(h);
    await flush();
    expect(h.test).not.toHaveBeenCalled();
    running.resolve();
    await expect(result).resolves.toEqual({ kind: "continue", dontSave: false });
  });
});

describe("confirmWorkToLose and the changes of subtitles that no file has (ADR 095)", () => {
  const resultOf = (audioKey: string): SpeechRecognitionResult => ({
    engine: null,
    language: null,
    audioKey,
    videoStartPts: "0" as Pts,
    videoTimeBase: { n: 1, d: 1000 },
    cues: [],
  });
  const A = resultOf("a");
  const B = resultOf("b");
  /** One change in each of `results`: the first subtitle has the text `text`. */
  const changesOf = (
    text: string,
    ...results: SpeechRecognitionResult[]
  ): UnexportedSubtitles => ({
    videos: results.length,
    changes: new Map(results.map((result) => [result, new Map([[0, text]])])),
  });
  const subtitlesOf = (...results: SpeechRecognitionResult[]): UnexportedSubtitles =>
    changesOf("ONE", ...results);
  /** The read of a project with these subtitles. */
  const readOf = (
    workToLose: boolean,
    ...results: SpeechRecognitionResult[]
  ): WorkToLoseRead => ({
    kind: "read",
    workToLose,
    subtitles: subtitlesOf(...results),
  });

  it("asks for them with no work to lose, and continue is not Don't Save", async () => {
    const h = harness(["continue"], [readOf(false, A)]);
    await expect(confirmWorkToLose(h)).resolves.toEqual({
      kind: "continue",
      dontSave: false,
    });
    expect(h.ask.mock.calls).toEqual([
      [{ workToLose: false, subtitles: subtitlesOf(A) }],
    ]);
    // The answer covers the changes that the prompt named, and no new read comes.
    expect(h.calls).toEqual(["whenIdle", "test", "beforeAsk", "ask"]);
  });

  it("stops after Cancel", async () => {
    const h = harness(["cancel"], [readOf(false, A)]);
    await expect(confirmWorkToLose(h)).resolves.toEqual({
      kind: "stop",
      saveError: null,
    });
    expect(h.saveStep.save).not.toHaveBeenCalled();
  });

  it("names them in the save prompt, and does not ask again for them after Save", async () => {
    const h = harness(["save"], [readOf(true, A, B), readOf(false, A, B)]);
    await expect(confirmWorkToLose(h)).resolves.toEqual({
      kind: "continue",
      dontSave: false,
    });
    expect(h.ask.mock.calls).toEqual([
      [{ workToLose: true, subtitles: subtitlesOf(A, B) }],
    ]);
  });

  it("asks again after Save for another change, and then for no change of that prompt", async () => {
    // A Redo during the write gives the same subtitle another text.
    const redone: WorkToLoseRead = {
      kind: "read",
      workToLose: false,
      subtitles: changesOf("Uno", A),
    };
    const h = harness(["save", "continue"], [readOf(true, A), redone, redone]);
    await expect(confirmWorkToLose(h)).resolves.toEqual({
      kind: "continue",
      dontSave: false,
    });
    expect(h.ask.mock.calls).toEqual([
      [{ workToLose: true, subtitles: subtitlesOf(A) }],
      [{ workToLose: false, subtitles: changesOf("Uno", A) }],
    ]);
    expect(h.saveStep.save).toHaveBeenCalledOnce();
  });

  it("does not ask again after Save when an Undo took one of the changes back", async () => {
    const h = harness(["save"], [readOf(true, A, B), readOf(false, B)]);
    await expect(confirmWorkToLose(h)).resolves.toEqual({
      kind: "continue",
      dontSave: false,
    });
    expect(h.ask).toHaveBeenCalledOnce();
  });

  it("names them again when the save left work to lose", async () => {
    const h = harness(["save", "dontSave"], [readOf(true, A), readOf(true, A)]);
    await expect(confirmWorkToLose(h)).resolves.toEqual({
      kind: "continue",
      dontSave: true,
    });
    expect(h.ask).toHaveBeenCalledTimes(2);
    expect(h.ask).toHaveBeenLastCalledWith({
      workToLose: true,
      subtitles: subtitlesOf(A),
    });
  });
});

describe("hasChangesToSaveNow and hasWorkToLoseNow", () => {
  it("reads the project, the content, the live segments and the autosave test", () => {
    const timeline = createTimelineStore();
    const audioOverrides = createAudioOverrideStore();
    const project = createProjectStore({ sequenceHasClips: () => true });
    const stores = { timeline, audioOverrides, project };
    expect(hasChangesToSaveNow(stores)).toBe(false);
    expect(hasWorkToLoseNow(false, stores)).toBe(false);
    const source: SequenceSource = {
      id: "a",
      videoTimeBase: { n: 1, d: 1000 },
      videoStartPts: "0" as Pts,
      videoEndPts: "10000" as Pts,
      videoDurationTicks: "10000" as TickCount,
      approximateDurationSeconds: 10,
    };
    timeline.getState().loadSequence(
      [{ id: "c1", sourceId: "a" }],
      [source],
      [
        {
          id: "s1",
          inClipId: "c1",
          inPts: "0" as Pts,
          outClipId: "c1",
          outPts: "5" as Pts,
        },
      ],
    );
    // No file and a segment: changes to save, and work to lose only when the autosave does not
    // hold it (ADR 089).
    expect(hasChangesToSaveNow(stores)).toBe(true);
    expect(hasWorkToLoseNow(false, stores)).toBe(true);
    expect(hasWorkToLoseNow(true, stores)).toBe(false);
    project.getState().completeOpen({
      file: { path: "/p.qcproj", name: "p.qcproj" },
      savedContent: projectContentOf(timeline.getState(), {}),
      located: false,
    });
    expect(hasChangesToSaveNow(stores)).toBe(false);
    expect(hasWorkToLoseNow(false, stores)).toBe(false);
    timeline.getState().renameSegment("s1", "Changed");
    expect(hasChangesToSaveNow(stores)).toBe(true);
    // A modified file is work to lose whatever the autosave holds.
    expect(hasWorkToLoseNow(true, stores)).toBe(true);
  });
});

describe("confirmWorkToLose and a cancel", () => {
  it("starts no save for an answer that comes after a cancel", async () => {
    const h = harness([], [WORK]);
    const answer = held<DropContentAnswer>();
    h.ask.mockReturnValueOnce(answer.promise);
    let canceled = false;
    const result = confirmWorkToLose({ ...h, isCanceled: () => canceled });
    await flush();
    canceled = true;
    answer.resolve("save");
    await expect(result).resolves.toEqual({ kind: "stop", saveError: null });
    expect(h.saveStep.save).not.toHaveBeenCalled();
  });

  it("does not test or ask when the action was canceled before", async () => {
    const h = harness(["save"], [WORK]);
    await expect(confirmWorkToLose({ ...h, isCanceled: () => true })).resolves.toEqual({
      kind: "stop",
      saveError: null,
    });
    expect(h.test).not.toHaveBeenCalled();
    expect(h.ask).not.toHaveBeenCalled();
    expect(h.saveStep.save).not.toHaveBeenCalled();
  });
});
