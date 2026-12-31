import { describe, expect, it, vi } from "vitest";
import type { RecognizeSpeechAdmission } from "@/components/speech/recognizeSpeechAdmission";
import {
  createRecognizeSpeechDialog,
  createRecognizeSpeechDialogStore,
  type RecognizeSpeechNow,
} from "@/components/speech/recognizeSpeechDialogController";
import { recognizeSpeechVideoOf } from "@/components/speech/recognizeSpeechVideo";
import { testImported, testResult } from "@/components/speech/speechTestSupport";
import type { WorkflowTask } from "@/features/mcpProject/workflow";
import type { RecognitionHandlers } from "@/features/speech/recognition/client";
import {
  RecognitionError,
  type RecognitionEnd,
} from "@/features/speech/recognition/types";
import { createRecognitionResultStore } from "@/features/speech/result";
import { editSubtitle } from "@/features/speech/result/edit";
import { createMcpTranscription, runMcpTranscription } from "./mcpTranscription";

const MEDIA = testImported("/a.mp4", 10, 1);
const TARGET = { sourceId: "A", clipId: "a1", name: "a.mp4" };
const READY: RecognizeSpeechAdmission = {
  kind: "ready",
  engine: "funAsrNano",
  languages: [{ language: "en", needsDownload: false }],
  language: "en",
  downloadNote: false,
};
const FINISHED: RecognitionEnd = {
  status: "finished",
  cues: [{ startMs: 0, endMs: 500, text: "new" }],
  starts: [0],
  lengthSeconds: 10,
};

const flush = () => new Promise<void>((resolve) => setTimeout(resolve, 0));

/** Only the open of a project uses `keepProject`. */
const keepProject: WorkflowTask["keepProject"] = () => {
  throw new Error("A transcription must not keep a project.");
};

function harness() {
  const facts = { busy: false, supported: true, current: true, hasAudio: true };
  let now: RecognizeSpeechNow = {
    admission: READY,
    video: recognizeSpeechVideoOf("A", MEDIA, undefined, "milliseconds"),
  };
  const jobs: {
    handlers: RecognitionHandlers;
    cancel: ReturnType<typeof vi.fn>;
    reject: (error: unknown) => void;
  }[] = [];
  const results = createRecognitionResultStore();
  const storeLanguage = vi.fn();
  const dialog = createRecognizeSpeechDialog({
    store: createRecognizeSpeechDialogStore(),
    isSupported: () => true,
    readNow: () => now,
    refreshEngines: vi.fn(),
    results,
    start: (_scope, _engine, _language, handlers) => {
      const cancel = vi.fn();
      const started = new Promise<never>((_resolve, reject) => {
        jobs.push({ handlers, cancel, reject });
      });
      return { started, cancel };
    },
    storeLanguage,
    openSpeechSettings: vi.fn(),
    openSaveSubtitles: vi.fn(),
  });
  const refreshEngines = vi.fn(() => Promise.resolve(true));
  const transcribe = createMcpTranscription({
    isSupported: () => facts.supported,
    isBusy: () => facts.busy,
    readClip: (clipId) =>
      clipId === "a1" ? { target: TARGET, hasAudio: facts.hasAudio } : null,
    refreshEngines,
    dialog,
  });
  const abort = new AbortController();
  const progress = vi.fn();
  const cancels: (() => void)[] = [];
  const task: WorkflowTask = {
    current: () => facts.current,
    progress,
    onCancel: (cancel) => {
      cancels.push(cancel);
    },
    signal: abort.signal,
    keepProject,
  };
  return {
    abort,
    cancels,
    dialog,
    facts,
    jobs,
    progress,
    refreshEngines,
    results,
    storeLanguage,
    run: (clipId = "a1") => transcribe(clipId, task),
    setAdmission: (admission: RecognizeSpeechAdmission) => {
      now = { ...now, admission };
    },
  };
}

describe("a transcription for a client", () => {
  it("recognizes with the dialog closed, reports rising progress, and stores the result", async () => {
    const h = harness();
    const end = h.run();
    await flush();
    expect(h.refreshEngines).toHaveBeenCalledTimes(1);
    expect(h.dialog.store.getState()).toMatchObject({
      open: false,
      target: TARGET,
      phase: { kind: "running" },
    });

    const { handlers } = h.jobs[0];
    handlers.onPreparing({ step: "readingAudio", doneSeconds: 5, totalSeconds: 10 });
    handlers.onPreparing({ step: "checkingAudio", doneSeconds: 5, totalSeconds: 10 });
    handlers.onProgress({ doneSeconds: 5, totalSeconds: 10 });
    handlers.onProgress({ doneSeconds: 4, totalSeconds: 10 });
    handlers.onProgress({ doneSeconds: 10, totalSeconds: 10 });
    const fractions = h.progress.mock.calls.map(([fraction]) => fraction as number);
    expect(fractions).toHaveLength(4);
    [0.025, 0.075, 0.55, 0.99].forEach((expected, index) => {
      expect(fractions[index]).toBeCloseTo(expected);
    });

    handlers.onEnd(FINISHED);
    expect(await end).toBeNull();
    expect([...h.results.getState().results.values()]).toMatchObject([
      { cues: [{ text: "new" }] },
    ]);
    // The user chose no language.
    expect(h.storeLanguage).not.toHaveBeenCalled();
    handlers.onProgress({ doneSeconds: 10, totalSeconds: 10 });
    expect(h.progress).toHaveBeenCalledTimes(4);
  });

  it("refuses a request that cannot start, and starts no job", async () => {
    const h = harness();
    expect(await h.run("missing")).toBe("clipNotFound");
    h.facts.hasAudio = false;
    expect(await h.run()).toBe("noAudio");
    h.facts.hasAudio = true;
    h.facts.supported = false;
    expect(await h.run()).toBe("unsupportedTarget");
    h.facts.supported = true;
    h.facts.busy = true;
    expect(await h.run()).toBe("busy");
    h.facts.busy = false;
    h.facts.current = false;
    expect(await h.run()).toBe("staleProject");
    h.facts.current = true;
    expect(h.refreshEngines).not.toHaveBeenCalled();

    h.refreshEngines.mockResolvedValueOnce(false);
    expect(await h.run()).toBe("speechEngineCheckFailed");
    h.setAdmission({ kind: "blocked", reason: "noEngine" });
    expect(await h.run()).toBe("speechModelMissing");
    h.setAdmission({ ...READY, downloadNote: true });
    expect(await h.run()).toBe("speechAssetsMissing");
    expect(h.jobs).toHaveLength(0);
  });

  it("checks the project and the editor again after the read of the engines", async () => {
    for (const [change, code] of [
      [{ current: false }, "staleProject"],
      [{ busy: true }, "busy"],
    ] as const) {
      const h = harness();
      h.refreshEngines.mockImplementationOnce(() => {
        Object.assign(h.facts, change);
        return Promise.resolve(true);
      });
      expect(await h.run()).toBe(code);
      expect(h.jobs).toHaveLength(0);
    }
  });

  it("keeps subtitles with changes that no file has", async () => {
    const h = harness();
    const before = testResult(MEDIA);
    h.results.getState().keep(before, 0);
    const edit = editSubtitle(before, { startMs: 1000, endMs: 2000 }, "corrected");
    if (edit.kind !== "edited") {
      throw new Error(`the test edit gave ${edit.kind}`);
    }
    h.results.getState().edit(before, edit.result);
    expect(await h.run()).toBe("unsavedSubtitleChanges");
    expect(h.jobs).toHaveLength(0);
    expect([...h.results.getState().results.values()]).toEqual([edit.result]);
  });

  it("does not disturb the recognition of the user", async () => {
    const h = harness();
    h.dialog.open(TARGET);
    expect(await h.run()).toBe("busy");
    h.dialog.recognize();
    h.dialog.close();
    expect(await h.run()).toBe("busy");
    expect(h.jobs).toHaveLength(1);
    expect(h.jobs[0].cancel).not.toHaveBeenCalled();
  });

  it("ends a wait for the engines at an abort", async () => {
    const h = harness();
    h.refreshEngines.mockReturnValueOnce(new Promise<boolean>(() => undefined));
    const end = h.run();
    h.abort.abort();
    expect(await end).toBe("canceled");
    expect(await h.run()).toBe("canceled");
    expect(h.jobs).toHaveLength(0);
  });

  it("cancels its own job once, and stores no result of it", async () => {
    const h = harness();
    const end = h.run();
    await flush();
    h.cancels.forEach((cancel) => {
      cancel();
    });
    h.abort.abort();
    expect(h.jobs[0].cancel).toHaveBeenCalledTimes(1);
    h.jobs[0].handlers.onEnd(FINISHED);
    expect(await end).toBe("canceled");
    expect(h.results.getState().results.size).toBe(0);

    // A late cancel does not reach the next job, which is a job of the user.
    h.dialog.open(TARGET);
    h.dialog.recognize();
    h.cancels.forEach((cancel) => {
      cancel();
    });
    expect(h.jobs[1].cancel).not.toHaveBeenCalled();
  });

  it("gives the code of a failure and no detail", async () => {
    const h = harness();
    const failed = h.run();
    await flush();
    h.jobs[0].handlers.onEnd({
      status: "failed",
      code: "modelLoadFailed",
      detail: "/private/model",
    });
    expect(await failed).toBe("modelLoadFailed");

    const refused = h.run();
    await flush();
    h.jobs[1].reject(new RecognitionError("engineUnavailable", "/private/model"));
    expect(await refused).toBe("engineUnavailable");

    const removed = h.run();
    await flush();
    h.results.getState().removeAll();
    h.jobs[2].handlers.onEnd(FINISHED);
    expect(await removed).toBe("projectChanged");
    expect(h.results.getState().results.size).toBe(0);
  });

  it("continues after an edit of the project", async () => {
    const h = harness();
    const end = h.run();
    await flush();
    h.facts.current = false;
    h.jobs[0].handlers.onEnd(FINISHED);
    expect(await end).toBeNull();
    expect(h.results.getState().results.size).toBe(1);
  });

  it("reads the clips of the page", async () => {
    const task: WorkflowTask = {
      current: () => true,
      progress: vi.fn(),
      onCancel: vi.fn(),
      signal: new AbortController().signal,
      keepProject,
    };
    expect(await runMcpTranscription("missing", task)).toBe("clipNotFound");
  });
});
