/**
 * The state model of the Recognize Speech dialog (ADR 085, "Recognize Speech…", and ADR 091): the
 * video of an open, the phases, the identity of a job, the one result of each order of the start
 * reply, the progress, the end and Cancel, a recognition behind the editor (ADR 110), and the way to
 * Save Subtitles.
 */

import { describe, expect, it, vi } from "vitest";
import { createI18nInstance } from "@/i18n";
import type { RecognitionHandlers } from "@/features/speech/recognition/client";
import {
  RECOGNITION_START_ERROR_CODES,
  RecognitionError,
  type RecognitionEnd,
  type RecognitionScope,
  type RecognitionStarted,
} from "@/features/speech/recognition/types";
import {
  createRecognitionResultStore,
  installRecognitionResultRemoval,
  recognizedAudioKey,
} from "@/features/speech/result";
import { editSubtitle } from "@/features/speech/result/edit";
import type { SpeechEngine, SpeechLanguage } from "@/features/speech/types";
import type { TimelineStore } from "@/features/timeline/store";
import type { RecognizeSpeechAdmission } from "./recognizeSpeechAdmission";
import {
  createRecognizeSpeechDialog,
  createRecognizeSpeechDialogStore,
  isRecognizeSpeechDialogOpen,
  recognizedAudioNow,
  runningRecognitionJob,
  type RecognizeSpeechNow,
  type RecognizeSpeechPhase,
  type RecognizeSpeechTarget,
  type StartRecognition,
} from "./recognizeSpeechDialogController";
import {
  failedOutcomeMessage,
  presentRecognizeSpeechOutcome,
  type TranslateText,
} from "./recognizeSpeechPresenter";
import {
  recognizeSpeechVideoOf,
  type RecognizeSpeechVideo,
} from "./recognizeSpeechVideo";
import {
  SECOND_STREAM,
  testImported,
  testSource,
  twoClipTimeline,
} from "./speechTestSupport";

/** One job that the fake start made. */
interface FakeJob {
  readonly scope: RecognitionScope;
  readonly engine: SpeechEngine;
  readonly language: SpeechLanguage;
  readonly handlers: RecognitionHandlers;
  readonly cancel: ReturnType<typeof vi.fn>;
  readonly resolve: (started: RecognitionStarted) => void;
  readonly reject: (error: unknown) => void;
}

/** The video of the source `sourceId`, as the dialog reads it. */
function videoOf(
  sourceId: string,
  media: ReturnType<typeof testImported>,
  override?: typeof SECOND_STREAM,
): RecognizeSpeechVideo {
  const video = recognizeSpeechVideoOf(sourceId, media, override, "milliseconds");
  if (video === null) {
    throw new Error("the test video has no length");
  }
  return video;
}

const MEDIA_A = testImported("/a.mp4", 10, 1);
const VIDEO_A = videoOf("A", MEDIA_A);
const VIDEO_B = videoOf("B", testImported("/b.mov", 20, 2));

const TARGET: RecognizeSpeechTarget = {
  sourceId: "A",
  clipId: "clip-a",
  name: "a.mp4",
};

const READY: RecognizeSpeechAdmission = {
  kind: "ready",
  engine: "funAsrNano",
  languages: [
    { language: "zh", needsDownload: false },
    { language: "en", needsDownload: false },
    { language: "ja", needsDownload: false },
  ],
  language: "en",
  downloadNote: false,
};

const APPLE_READY: RecognizeSpeechAdmission = {
  ...READY,
  engine: "appleSpeech",
  language: "ja",
};

/** The engine and the language that a click on Recognize fixes with `READY`. */
const READY_JOB = { engine: "funAsrNano", language: "en" } as const;

const FINISHED: RecognitionEnd = {
  status: "finished",
  cues: [
    { startMs: 0, endMs: 500, text: "a" },
    { startMs: 600, endMs: 900, text: "b" },
  ],
  starts: [0],
  lengthSeconds: 3.04,
};

/** Waits until the promise callbacks that are queued now ran. */
const flush = () => new Promise<void>((resolve) => setTimeout(resolve, 0));

/** The outcome of a job of `READY` with `cueCount` cues. */
const finishedOutcome = (cueCount: number) =>
  ({
    kind: "finished",
    cueCount,
    audioKey: VIDEO_A.audioKey,
    ...READY_JOB,
    duration: "00:00:10.000",
  }) as const;

function harness(options: { supported?: boolean; timeline?: TimelineStore } = {}) {
  const jobs: FakeJob[] = [];
  const start: StartRecognition = (scope, engine, language, handlers) => {
    let resolve!: (started: RecognitionStarted) => void;
    let reject!: (error: unknown) => void;
    const started = new Promise<RecognitionStarted>((onResolve, onReject) => {
      resolve = onResolve;
      reject = onReject;
    });
    const cancel = vi.fn();
    jobs.push({ scope, engine, language, handlers, cancel, resolve, reject });
    return { started, cancel };
  };
  let now: RecognizeSpeechNow = {
    admission: READY,
    video: VIDEO_A,
  };
  const readNow = vi.fn((_sourceId: string) => now);
  const refreshEngines = vi.fn();
  const storeLanguage = vi.fn();
  const openSpeechSettings = vi.fn();
  const openSaveSubtitles = vi.fn();
  const results = createRecognitionResultStore(options.timeline ?? null);
  if (options.timeline !== undefined) {
    installRecognitionResultRemoval(results, options.timeline);
  }
  const store = createRecognizeSpeechDialogStore();
  const dialog = createRecognizeSpeechDialog({
    store,
    isSupported: () => options.supported ?? true,
    readNow,
    refreshEngines,
    results,
    start,
    storeLanguage,
    openSpeechSettings,
    openSaveSubtitles,
  });
  return {
    dialog,
    store,
    results,
    jobs,
    readNow,
    refreshEngines,
    storeLanguage,
    openSpeechSettings,
    openSaveSubtitles,
    phase: () => store.getState().phase,
    isOpen: () => store.getState().open,
    /** The results in the order in which they came. */
    kept: () => [...results.getState().results.values()],
    setNow: (next: Partial<RecognizeSpeechNow>) => {
      now = { ...now, ...next };
    },
    job: (index: number): FakeJob => {
      const job = jobs[index];
      if (job === undefined) {
        throw new Error(`no job ${index}`);
      }
      return job;
    },
  };
}

describe("the open and the close of the dialog", () => {
  it("opens closed dialogs only on a target with speech recognition, and requests a read of the engines with refresh at each open", () => {
    const off = harness({ supported: false });
    off.dialog.open(TARGET);
    expect(off.isOpen()).toBe(false);
    expect(off.refreshEngines).not.toHaveBeenCalled();

    const h = harness();
    expect(isRecognizeSpeechDialogOpen(h.store.getState())).toBe(false);
    h.dialog.open(TARGET);
    expect(h.phase()).toEqual({ kind: "idle" });
    expect(isRecognizeSpeechDialogOpen(h.store.getState())).toBe(true);
    expect(h.refreshEngines).toHaveBeenCalledTimes(1);
    // A second open while it is open does nothing.
    h.dialog.open(TARGET);
    expect(h.refreshEngines).toHaveBeenCalledTimes(1);
    h.dialog.close();
    expect(h.isOpen()).toBe(false);
    h.dialog.open(TARGET);
    expect(h.refreshEngines).toHaveBeenCalledTimes(2);
  });

  it("fixes the video at the open, keeps it after the close, and takes the video of the next open", () => {
    const h = harness();
    expect(h.store.getState().target).toBeNull();
    h.dialog.open(TARGET);
    expect(h.store.getState().target).toEqual(TARGET);
    // An open while the dialog is open does not change the video.
    const other: RecognizeSpeechTarget = {
      sourceId: "B",
      clipId: "clip-b",
      name: "b.mov",
    };
    h.dialog.open(other);
    expect(h.store.getState().target).toEqual(TARGET);
    h.dialog.recognize();
    expect(h.readNow).toHaveBeenLastCalledWith("A");
    h.job(0).handlers.onEnd(FINISHED);
    // The close animation still shows the name.
    h.dialog.close();
    expect(h.store.getState().target).toEqual(TARGET);
    h.dialog.open(other);
    expect(h.store.getState().target).toEqual(other);
    h.setNow({ video: VIDEO_B });
    h.dialog.recognize();
    expect(h.readNow).toHaveBeenLastCalledWith("B");
    expect(h.job(1).scope).toBe(VIDEO_B.scope);
  });

  it("forgets the outcome at the close", async () => {
    const h = harness();
    h.dialog.open(TARGET);
    h.dialog.recognize();
    h.job(0).resolve({ jobId: 1 });
    h.job(0).handlers.onEnd({ status: "failed", code: "workerFailed", detail: null });
    await flush();
    expect(h.phase().kind).toBe("ended");
    h.dialog.close();
    h.dialog.open(TARGET);
    expect(h.phase()).toEqual({ kind: "idle" });
  });
});

describe("Recognize", () => {
  it("does nothing while the dialog is closed, or when the admission offers no Recognize", () => {
    const h = harness();
    h.dialog.recognize();
    expect(h.jobs).toHaveLength(0);
    h.dialog.open(TARGET);
    h.setNow({ admission: { kind: "blocked", reason: "checkingEngines" } });
    h.dialog.recognize();
    expect(h.jobs).toHaveLength(0);
    expect(h.phase()).toEqual({ kind: "idle" });
    // A video whose length is not known has no request.
    h.setNow({ admission: { kind: "blocked", reason: "noLength" }, video: null });
    h.dialog.recognize();
    h.setNow({ admission: READY });
    h.dialog.recognize();
    expect(h.jobs).toHaveLength(0);
    expect(h.storeLanguage).not.toHaveBeenCalled();
  });

  it("fixes the engine, the language and the duration of the admission at the click", () => {
    const h = harness();
    h.dialog.open(TARGET);
    h.setNow({ admission: APPLE_READY });
    h.dialog.recognize();
    expect(h.jobs).toHaveLength(1);
    expect(h.job(0)).toMatchObject({
      scope: VIDEO_A.scope,
      engine: "appleSpeech",
      language: "ja",
    });
    expect(h.job(0).scope).toMatchObject({
      sources: [{ id: "A", path: "/a.mp4" }],
      pieces: [{ sourceId: "A", inPts: "0", outPts: "10000" }],
      segmentCount: 1,
    });
    expect(h.phase()).toEqual({
      kind: "running",
      job: 1,
      engine: "appleSpeech",
      language: "ja",
      duration: "00:00:10.000",
      audioKey: VIDEO_A.audioKey,
      replacesChanges: false,
      preparing: null,
      progress: null,
      before: { kind: "idle" },
    });
    // A change of the engines or of the video while the job runs does not change the job.
    h.setNow({
      admission: { kind: "blocked", reason: "noEngine" },
      video: { ...VIDEO_A, duration: "00:00:00.000" },
    });
    h.dialog.open(TARGET);
    expect(h.phase()).toMatchObject({
      kind: "running",
      engine: "appleSpeech",
      language: "ja",
      duration: "00:00:10.000",
    });
    // A second click while it runs starts nothing, also with an admission that allows it.
    h.setNow({ admission: READY });
    h.dialog.recognize();
    expect(h.jobs).toHaveLength(1);
    expect(h.phase()).toMatchObject({ kind: "running", job: 1 });
  });

  it("stores the language of the recognition as the last language", () => {
    const h = harness();
    h.dialog.open(TARGET);
    // The admission sends the default English: no language was stored before.
    h.dialog.recognize();
    expect(h.storeLanguage).toHaveBeenCalledWith("en");
    h.job(0).handlers.onEnd(FINISHED);
    h.setNow({ admission: APPLE_READY });
    h.dialog.recognize();
    expect(h.storeLanguage).toHaveBeenLastCalledWith("ja");
    expect(h.storeLanguage).toHaveBeenCalledTimes(2);
  });

  it("starts at once while a slow read of the engines runs, with the note of the download", () => {
    const h = harness();
    h.dialog.open(TARGET);
    // The read after the open has not ended: the last reported state marks the download.
    h.setNow({ admission: { ...APPLE_READY, downloadNote: true } });
    h.dialog.recognize();
    expect(h.jobs).toHaveLength(1);
    expect(h.job(0)).toMatchObject({ engine: "appleSpeech", language: "ja" });
  });

  it("keeps the progress of its job, in any order with the start reply", async () => {
    const h = harness();
    h.dialog.open(TARGET);
    h.dialog.recognize();
    h.job(0).handlers.onProgress({ doneSeconds: 1, totalSeconds: 4 });
    expect(h.phase()).toMatchObject({ progress: { doneSeconds: 1, totalSeconds: 4 } });
    h.job(0).resolve({ jobId: 7 });
    await flush();
    h.job(0).handlers.onProgress({ doneSeconds: 2, totalSeconds: 4 });
    expect(h.phase()).toMatchObject({
      kind: "running",
      progress: { doneSeconds: 2, totalSeconds: 4 },
    });
  });
});

describe("the preparation of a job (ADR 097, ADR 112)", () => {
  const COPY = { step: "readingAudio", doneSeconds: 5, totalSeconds: 8 } as const;
  const CHECK = { step: "checkingAudio", doneSeconds: 1, totalSeconds: 8 } as const;

  it("keeps the last value of its job, beside the progress of the recognition", () => {
    const h = harness();
    h.dialog.open(TARGET);
    h.dialog.recognize();
    for (const preparing of [COPY, CHECK]) {
      h.job(0).handlers.onPreparing(preparing);
      expect(h.phase()).toMatchObject({ kind: "running", preparing, progress: null });
    }
    h.job(0).handlers.onPreparing({ ...CHECK, doneSeconds: 8 });
    h.job(0).handlers.onProgress({ doneSeconds: 2, totalSeconds: 4 });
    expect(h.phase()).toMatchObject({
      kind: "running",
      preparing: { ...CHECK, doneSeconds: 8 },
      progress: { doneSeconds: 2, totalSeconds: 4 },
    });
  });

  it("changes nothing after Cancel, after the end, and for another job", () => {
    const h = harness();
    h.dialog.open(TARGET);
    h.dialog.recognize();
    h.dialog.cancel();
    const canceling = h.phase();
    expect(canceling.kind).toBe("canceling");
    h.job(0).handlers.onPreparing(CHECK);
    expect(h.phase()).toBe(canceling);
    h.job(0).handlers.onEnd({ status: "canceled" });
    h.job(0).handlers.onPreparing(CHECK);
    expect(h.phase()).toEqual({ kind: "idle" });
    h.dialog.recognize();
    h.job(0).handlers.onPreparing(CHECK);
    expect(h.phase()).toMatchObject({ kind: "running", job: 2, preparing: null });
  });
});

describe("the end of a job", () => {
  it("stores the result of a finished job, and shows the count of the cues", async () => {
    const h = harness();
    h.dialog.open(TARGET);
    h.dialog.recognize();
    h.job(0).resolve({ jobId: 1 });
    await flush();
    h.job(0).handlers.onEnd(FINISHED);
    expect(h.phase()).toEqual({
      kind: "ended",
      outcome: finishedOutcome(2),
    });
    expect(h.kept()).toEqual([
      {
        engine: "funAsrNano",
        language: "en",
        audioKey: recognizedAudioKey(MEDIA_A, undefined),
        videoStartPts: "0",
        videoTimeBase: { n: 1, d: 1000 },
        cues: FINISHED.status === "finished" ? FINISHED.cues : [],
      },
    ]);
    // A late message of the same job does nothing.
    h.job(0).handlers.onProgress({ doneSeconds: 4, totalSeconds: 4 });
    h.job(0).handlers.onEnd({ status: "failed", code: "workerFailed", detail: null });
    expect(h.phase()).toEqual({
      kind: "ended",
      outcome: finishedOutcome(2),
    });
  });

  it("counts zero cues as a finished recognition", () => {
    const h = harness();
    h.dialog.open(TARGET);
    h.dialog.recognize();
    h.job(0).handlers.onEnd({ ...FINISHED, cues: [] });
    expect(h.phase()).toEqual({
      kind: "ended",
      outcome: finishedOutcome(0),
    });
    expect(h.kept().map((result) => result.cues)).toEqual([[]]);
  });

  it("takes the end also before the start reply, and the reply after it changes nothing", async () => {
    const h = harness();
    h.dialog.open(TARGET);
    h.dialog.recognize();
    h.job(0).handlers.onEnd(FINISHED);
    expect(h.phase()).toMatchObject({ kind: "ended", outcome: { kind: "finished" } });
    h.job(0).resolve({ jobId: 1 });
    await flush();
    expect(h.phase()).toMatchObject({ kind: "ended", outcome: { kind: "finished" } });
  });

  it("stores the result under the key of the request, also after a change of the audio track during the job", () => {
    const h = harness();
    h.dialog.open(TARGET);
    h.dialog.recognize();
    // The user can change the track while the recognition runs behind the editor.
    h.setNow({ video: videoOf("A", MEDIA_A, SECOND_STREAM) });
    h.job(0).handlers.onEnd(FINISHED);
    expect([...h.results.getState().results.keys()]).toEqual([
      recognizedAudioKey(MEDIA_A, undefined),
    ]);
    // A recognition of the other track gives a second result.
    h.dialog.recognize();
    h.job(1).handlers.onEnd({ ...FINISHED, cues: [] });
    expect([...h.results.getState().results.keys()]).toEqual([
      recognizedAudioKey(MEDIA_A, undefined),
      recognizedAudioKey(MEDIA_A, SECOND_STREAM),
    ]);
  });

  it("replaces the result of the same video with a new one", () => {
    const h = harness();
    h.dialog.open(TARGET);
    h.dialog.recognize();
    h.job(0).handlers.onEnd(FINISHED);
    h.setNow({ admission: APPLE_READY });
    h.dialog.recognize();
    h.job(1).handlers.onEnd({ ...FINISHED, cues: [] });
    expect(h.kept()).toMatchObject([
      { engine: "appleSpeech", language: "ja", cues: [] },
    ]);
  });

  it("keeps the result of the last job after a failure, and shows the error with its detail", () => {
    const h = harness();
    h.dialog.open(TARGET);
    h.dialog.recognize();
    h.job(0).handlers.onEnd(FINISHED);
    const kept = h.kept();
    h.dialog.recognize();
    expect(h.phase()).toMatchObject({
      kind: "running",
      job: 2,
      before: {
        kind: "ended",
        outcome: finishedOutcome(2),
      },
    });
    h.job(1).handlers.onEnd({
      status: "failed",
      code: "modelLoadFailed",
      detail: "no file",
    });
    expect(h.phase()).toEqual({
      kind: "ended",
      outcome: {
        kind: "failed",
        ...READY_JOB,
        code: "modelLoadFailed",
        detail: "no file",
      },
    });
    expect(kept).toHaveLength(1);
    expect(h.kept()).toEqual(kept);
    // Only the open read the engines: the jobs were jobs of Fun-ASR-Nano.
    expect(h.refreshEngines).toHaveBeenCalledTimes(1);
  });

  it("reads the engines again after a failure with engineUnavailable", () => {
    const h = harness();
    h.dialog.open(TARGET);
    h.dialog.recognize();
    h.job(0).handlers.onEnd({
      status: "failed",
      code: "engineUnavailable",
      detail: null,
    });
    expect(h.phase()).toMatchObject({
      kind: "ended",
      outcome: { kind: "failed", ...READY_JOB, code: "engineUnavailable" },
    });
    expect(h.refreshEngines).toHaveBeenCalledTimes(2);
  });

  it("treats a finished end with the wrong starts as a response of the wrong shape", () => {
    const h = harness();
    h.dialog.open(TARGET);
    h.dialog.recognize();
    h.job(0).handlers.onEnd({ ...FINISHED, starts: [0, 1] });
    expect(h.phase()).toEqual({
      kind: "ended",
      outcome: { kind: "failed", ...READY_JOB, code: "invalidResponse", detail: null },
    });
    expect(h.kept()).toEqual([]);
  });

  it("goes back to the phase before the start at a canceled end that the page did not ask for", () => {
    const h = harness();
    h.dialog.open(TARGET);
    h.dialog.recognize();
    h.job(0).handlers.onEnd({ status: "failed", code: "audioFailed", detail: null });
    h.dialog.recognize();
    h.job(1).handlers.onEnd({ status: "canceled" });
    expect(h.phase()).toEqual({
      kind: "ended",
      outcome: { kind: "failed", ...READY_JOB, code: "audioFailed", detail: null },
    });
  });

  it("cancels the job and stores no result when the timeline is replaced or cleared during it", () => {
    // The open of a project file and the Continue of an autosave entry load a whole sequence.
    for (const event of ["load", "clear"] as const) {
      const timeline = twoClipTimeline();
      const h = harness({ timeline });
      h.dialog.open(TARGET);
      h.dialog.recognize();
      if (event === "clear") {
        timeline.getState().clearTimeline();
      } else {
        const { clips, sequenceSources, sequenceSegments, loadSequence } =
          timeline.getState();
        loadSequence(clips, Object.values(sequenceSources), sequenceSegments);
      }
      expect(h.job(0).cancel, event).toHaveBeenCalledTimes(1);
      expect(h.phase(), event).toMatchObject({ kind: "canceling", cause: "removal" });
      // The recognition can finish before Rust reads the cancel.
      h.job(0).handlers.onEnd(FINISHED);
      expect(h.phase(), event).toEqual({
        kind: "ended",
        outcome: { kind: "discarded", cause: "removal" },
      });
      expect(h.kept(), event).toEqual([]);
    }
  });
});

describe("the state of the engines after a job of macOS Speech Recognition", () => {
  const ENDS: readonly RecognitionEnd[] = [
    FINISHED,
    { status: "failed", code: "workerFailed", detail: null },
    { status: "failed", code: "engineUnavailable", detail: null },
    { status: "canceled" },
  ];

  it("requests one read of the engines with refresh after each end", () => {
    for (const end of ENDS) {
      const h = harness();
      h.dialog.open(TARGET);
      h.setNow({ admission: APPLE_READY });
      h.dialog.recognize();
      expect(h.refreshEngines).toHaveBeenCalledTimes(1);
      h.job(0).handlers.onEnd(end);
      expect(h.refreshEngines, end.status).toHaveBeenCalledTimes(2);
    }
  });

  it("reads them also after the end of a job that the user canceled, or that ran behind the editor", () => {
    const h = harness();
    h.dialog.open(TARGET);
    h.setNow({ admission: APPLE_READY });
    h.dialog.recognize();
    h.dialog.cancel();
    h.job(0).handlers.onEnd({ status: "canceled" });
    expect(h.refreshEngines).toHaveBeenCalledTimes(2);
    h.dialog.recognize();
    h.dialog.close();
    h.job(1).handlers.onEnd(FINISHED);
    expect(h.refreshEngines).toHaveBeenCalledTimes(3);
  });

  it("does not read them after the end of a job of Fun-ASR-Nano", () => {
    const h = harness();
    h.dialog.open(TARGET);
    h.dialog.recognize();
    h.job(0).handlers.onEnd(FINISHED);
    expect(h.refreshEngines).toHaveBeenCalledTimes(1);
  });
});

describe("a refused start", () => {
  it("shows each refusal of the start as an error, and offers Recognize again", async () => {
    for (const code of RECOGNITION_START_ERROR_CODES) {
      const h = harness();
      h.dialog.open(TARGET);
      h.dialog.recognize();
      h.job(0).reject(new RecognitionError(code, "why"));
      await flush();
      expect(h.phase()).toEqual({
        kind: "ended",
        outcome: { kind: "failed", ...READY_JOB, code, detail: "why" },
      });
      // `engineUnavailable` also reads the engines again.
      expect(h.refreshEngines).toHaveBeenCalledTimes(
        code === "engineUnavailable" ? 2 : 1,
      );
      h.dialog.recognize();
      expect(h.jobs).toHaveLength(2);
    }
  });

  it("shows an error that is not a RecognitionError as commandExecutionFailed", async () => {
    const h = harness();
    h.dialog.open(TARGET);
    h.dialog.recognize();
    h.job(0).reject(new Error("lost"));
    await flush();
    expect(h.phase()).toEqual({
      kind: "ended",
      outcome: {
        kind: "failed",
        ...READY_JOB,
        code: "commandExecutionFailed",
        detail: "lost",
      },
    });
  });

  it("shows a start reply of the wrong shape once, and its later end does nothing", async () => {
    const h = harness();
    h.dialog.open(TARGET);
    h.dialog.recognize();
    h.job(0).reject(new RecognitionError("invalidResponse"));
    await flush();
    const after = h.phase();
    expect(after).toEqual({
      kind: "ended",
      outcome: { kind: "failed", ...READY_JOB, code: "invalidResponse", detail: null },
    });
    h.job(0).handlers.onEnd({
      status: "failed",
      code: "invalidResponse",
      detail: null,
    });
    expect(h.phase()).toBe(after);
  });

  it("ignores a refusal that comes after the end of its job", async () => {
    const h = harness();
    h.dialog.open(TARGET);
    h.dialog.recognize();
    h.job(0).handlers.onEnd(FINISHED);
    h.job(0).reject(new RecognitionError("busy"));
    await flush();
    expect(h.phase()).toMatchObject({ kind: "ended", outcome: { kind: "finished" } });
  });
});

describe("Cancel", () => {
  it("cancels the job and waits for its end, with no Recognize, and then goes back to the phase before the start with no result", async () => {
    const h = harness();
    h.dialog.open(TARGET);
    h.dialog.recognize();
    h.job(0).resolve({ jobId: 1 });
    await flush();
    h.job(0).handlers.onProgress({ doneSeconds: 1, totalSeconds: 3 });
    h.dialog.cancel();
    expect(h.job(0).cancel).toHaveBeenCalledTimes(1);
    expect(h.phase()).toEqual({
      kind: "canceling",
      cause: "user",
      job: 1,
      engine: "funAsrNano",
      language: "en",
      duration: "00:00:10.000",
      before: { kind: "idle" },
    });
    // Recognize, a second Cancel and a language choice do nothing while the dialog waits.
    h.dialog.recognize();
    h.dialog.cancel();
    h.dialog.chooseLanguage("ja");
    expect(h.jobs).toHaveLength(1);
    expect(h.job(0).cancel).toHaveBeenCalledTimes(1);
    expect(h.storeLanguage).toHaveBeenCalledTimes(1);
    // The cancel came after the last read of the cancel flag in Rust, so the job finished.
    h.job(0).handlers.onProgress({ doneSeconds: 3, totalSeconds: 3 });
    expect(h.phase().kind).toBe("canceling");
    h.job(0).handlers.onEnd(FINISHED);
    expect(h.phase()).toEqual({ kind: "idle" });
    expect(h.kept()).toEqual([]);
    // Recognize works again.
    h.dialog.recognize();
    expect(h.jobs).toHaveLength(2);
  });

  it("goes back to the phase before the start at each status of the end", () => {
    const ENDS: readonly RecognitionEnd[] = [
      { status: "canceled" },
      { status: "failed", code: "workerFailed", detail: "x" },
      { ...FINISHED, starts: [] },
    ];
    for (const end of ENDS) {
      const h = harness();
      h.dialog.open(TARGET);
      h.dialog.recognize();
      h.job(0).handlers.onEnd(FINISHED);
      const ended = h.phase();
      h.dialog.recognize();
      h.dialog.cancel();
      h.job(1).handlers.onEnd(end);
      expect(h.phase(), end.status).toBe(ended);
      expect(h.kept()).toHaveLength(1);
      expect(h.kept()[0].cues).toHaveLength(2);
    }
  });

  it("ends the wait at a refusal of the start, which gets no end, with no error", async () => {
    const h = harness();
    h.dialog.open(TARGET);
    h.dialog.recognize();
    h.dialog.cancel();
    h.job(0).reject(new RecognitionError("busy"));
    await flush();
    expect(h.phase()).toEqual({ kind: "idle" });
    // Only the open read the engines.
    expect(h.refreshEngines).toHaveBeenCalledTimes(1);
  });

  it("still reads the engines again at a refusal with engineUnavailable after Cancel, with no error", async () => {
    // Another process removed the model of Fun-ASR-Nano, and Rust refuses the start.
    const h = harness();
    h.dialog.open(TARGET);
    h.dialog.recognize();
    h.dialog.cancel();
    let refreshesAtReturn: number | null = null;
    h.store.subscribe((state) => {
      if (state.phase.kind === "idle") {
        refreshesAtReturn = h.refreshEngines.mock.calls.length;
      }
    });
    h.job(0).reject(new RecognitionError("engineUnavailable", "no model"));
    await flush();
    expect(h.phase()).toEqual({ kind: "idle" });
    expect(h.refreshEngines).toHaveBeenCalledTimes(2);
    // The read was requested before the phase went back.
    expect(refreshesAtReturn).toBe(2);
    expect(h.kept()).toEqual([]);
  });

  it("ends the wait once for a start reply of the wrong shape, in each order of its two calls", async () => {
    const first = harness();
    first.dialog.open(TARGET);
    first.dialog.recognize();
    first.dialog.cancel();
    first.job(0).reject(new RecognitionError("invalidResponse"));
    await flush();
    expect(first.phase()).toEqual({ kind: "idle" });
    first.dialog.recognize();
    first
      .job(0)
      .handlers.onEnd({ status: "failed", code: "invalidResponse", detail: null });
    expect(first.phase()).toMatchObject({ kind: "running", job: 2 });

    const second = harness();
    second.dialog.open(TARGET);
    second.dialog.recognize();
    second.dialog.cancel();
    second
      .job(0)
      .handlers.onEnd({ status: "failed", code: "invalidResponse", detail: null });
    expect(second.phase()).toEqual({ kind: "idle" });
    second.dialog.recognize();
    second.job(0).reject(new RecognitionError("invalidResponse"));
    await flush();
    expect(second.phase()).toMatchObject({ kind: "running", job: 2 });
  });

  it("waits for a lost end for a limited time, and a late end then does nothing", () => {
    vi.useFakeTimers();
    try {
      const h = harness();
      h.dialog.open(TARGET);
      h.dialog.recognize();
      h.dialog.cancel();
      // The 10 seconds of ADR 110.
      vi.advanceTimersByTime(9_999);
      expect(h.phase().kind).toBe("canceling");
      vi.advanceTimersByTime(1);
      expect(h.phase()).toEqual({ kind: "idle" });
      h.dialog.recognize();
      h.job(0).handlers.onEnd(FINISHED);
      expect(h.phase()).toMatchObject({ kind: "running", job: 2 });
      expect(h.kept()).toEqual([]);

      // The wait of a job whose end came does nothing to the next job, also when that one waits.
      h.dialog.cancel();
      h.job(1).handlers.onEnd({ status: "canceled" });
      vi.advanceTimersByTime(9_999);
      h.dialog.recognize();
      h.dialog.cancel();
      vi.advanceTimersByTime(1);
      expect(h.phase()).toMatchObject({ kind: "canceling", job: 3 });

      // After a removal, the end of the wait gives the reason too.
      h.job(2).handlers.onEnd({ status: "canceled" });
      h.dialog.recognize();
      h.results.getState().removeAll();
      vi.advanceTimersByTime(10_000);
      expect(h.phase()).toEqual({
        kind: "ended",
        outcome: { kind: "discarded", cause: "removal" },
      });
    } finally {
      vi.useRealTimers();
    }
  });

  it("goes on waiting behind the editor after a close, and shows no older outcome at its end", () => {
    const h = harness();
    h.dialog.open(TARGET);
    h.dialog.recognize();
    // The dialog offers Recognize again after a failure.
    h.job(0).handlers.onEnd({ status: "failed", code: "workerFailed", detail: null });
    h.dialog.recognize();
    h.dialog.cancel();
    h.dialog.close();
    expect(h.store.getState()).toMatchObject({
      open: false,
      phase: { kind: "canceling", job: 2, before: { kind: "idle" } },
    });
    expect(h.job(1).cancel).toHaveBeenCalledTimes(1);
    h.job(1).handlers.onEnd(FINISHED);
    expect(h.phase()).toEqual({ kind: "idle" });
    expect(h.kept()).toEqual([]);
  });

  it("does nothing with no job", () => {
    const h = harness();
    h.dialog.cancel();
    h.dialog.open(TARGET);
    h.dialog.cancel();
    expect(h.phase()).toEqual({ kind: "idle" });
  });
});

// An import of subtitles for this audio is refused, because the end of the job would replace it.
describe("the audio that a recognition reads now (ADR 094)", () => {
  it("is the audio of the job that runs, also after a change of the audio track", () => {
    const h = harness();
    const now = () => recognizedAudioNow(h.store.getState());
    expect(now()).toBeNull();
    h.dialog.open(TARGET);
    expect(now()).toBeNull();
    h.dialog.recognize();
    expect(now()).toBe(VIDEO_A.audioKey);
    h.setNow({ video: videoOf("A", MEDIA_A, SECOND_STREAM) });
    h.job(0).handlers.onProgress({ doneSeconds: 1, totalSeconds: 4 });
    expect(now()).toBe(VIDEO_A.audioKey);
    h.job(0).handlers.onEnd(FINISHED);
    expect(h.kept()).toMatchObject([{ audioKey: VIDEO_A.audioKey }]);
    expect(now()).toBeNull();
  });

  it("is nothing after Cancel and after a removal of the results, because the page stores no result then", () => {
    const h = harness();
    const now = () => recognizedAudioNow(h.store.getState());
    h.dialog.open(TARGET);
    h.dialog.recognize();
    h.dialog.cancel();
    expect(now()).toBeNull();
    h.job(0).handlers.onEnd(FINISHED);
    expect(h.kept()).toEqual([]);
    h.dialog.recognize();
    h.results.getState().removeAll();
    expect(now()).toBeNull();
    h.job(1).handlers.onEnd(FINISHED);
    expect(h.kept()).toEqual([]);
  });

  it("stays the audio of the job after a close, because its end stores a result", () => {
    const h = harness();
    h.dialog.open(TARGET);
    h.dialog.recognize();
    h.dialog.close();
    expect(recognizedAudioNow(h.store.getState())).toBe(VIDEO_A.audioKey);
  });
});

describe("a recognition behind the editor (ADR 110)", () => {
  const OTHER: RecognizeSpeechTarget = {
    sourceId: "B",
    clipId: "clip-b",
    name: "b.mov",
  };

  /** A dialog that the user closed while job 1 runs. */
  function hidden(timeline?: TimelineStore) {
    const h = harness({ timeline });
    h.dialog.open(TARGET);
    h.dialog.recognize();
    h.dialog.close();
    return h;
  }

  it("continues after a close, and keeps its outcome until the user opens and closes the dialog", async () => {
    const h = hidden();
    expect(h.isOpen()).toBe(false);
    expect(h.job(0).cancel).not.toHaveBeenCalled();
    h.job(0).resolve({ jobId: 1 });
    await flush();
    h.job(0).handlers.onProgress({ doneSeconds: 1, totalSeconds: 2 });
    expect(h.phase()).toMatchObject({
      kind: "running",
      job: 1,
      progress: { doneSeconds: 1, totalSeconds: 2 },
    });
    h.job(0).handlers.onEnd(FINISHED);
    expect(h.phase()).toEqual({ kind: "ended", outcome: finishedOutcome(2) });
    expect(h.kept()).toHaveLength(1);
    h.dialog.show();
    expect(h.isOpen()).toBe(true);
    expect(h.phase()).toEqual({ kind: "ended", outcome: finishedOutcome(2) });
    h.dialog.close();
    expect(h.store.getState()).toMatchObject({ open: false, phase: { kind: "idle" } });
  });

  it("shows a refusal of the start as its outcome", async () => {
    const h = hidden();
    h.job(0).reject(new RecognitionError("busy"));
    await flush();
    expect(h.phase()).toMatchObject({
      kind: "ended",
      outcome: { kind: "failed", code: "busy" },
    });
  });

  it("is the recognition that each open shows, also an open for another file", () => {
    const h = hidden();
    h.dialog.open(OTHER);
    expect(h.store.getState()).toMatchObject({
      open: true,
      phase: { kind: "running", job: 1 },
      target: TARGET,
    });
    h.dialog.recognize();
    expect(h.jobs).toHaveLength(1);
    // Only the first open read the engines: the dialog offers no Recognize now.
    expect(h.refreshEngines).toHaveBeenCalledTimes(1);
    h.dialog.cancel();
    h.dialog.close();
    h.dialog.open(OTHER);
    expect(h.store.getState()).toMatchObject({
      open: true,
      phase: { kind: "canceling", job: 1 },
      target: TARGET,
    });
    h.dialog.close();
    h.job(0).handlers.onEnd({ status: "canceled" });
    h.dialog.open(OTHER);
    expect(h.store.getState()).toMatchObject({
      open: true,
      phase: { kind: "idle" },
      target: OTHER,
    });
  });

  it("shows no older outcome after a close and then a Cancel", () => {
    const h = harness();
    h.dialog.open(TARGET);
    h.dialog.recognize();
    h.job(0).handlers.onEnd({ status: "failed", code: "noAudio", detail: null });
    h.dialog.recognize();
    h.dialog.close();
    h.dialog.show();
    h.dialog.cancel();
    h.job(1).handlers.onEnd({ status: "canceled" });
    expect(h.phase()).toEqual({ kind: "idle" });
  });

  it("drops an outcome that waits at a new open and at a dismissal, and not the outcome of an open dialog", () => {
    const h = hidden();
    h.dialog.dismiss();
    expect(h.phase().kind).toBe("running");
    h.job(0).handlers.onEnd(FINISHED);
    h.dialog.open(OTHER);
    expect(h.store.getState()).toMatchObject({
      phase: { kind: "idle" },
      target: OTHER,
    });
    h.dialog.recognize();
    h.dialog.close();
    h.job(1).handlers.onEnd(FINISHED);
    h.dialog.show();
    h.dialog.dismiss();
    expect(h.phase().kind).toBe("ended");
    h.dialog.close();
    h.dialog.open(TARGET);
    h.dialog.recognize();
    h.dialog.close();
    h.job(2).handlers.onEnd(FINISHED);
    h.dialog.dismiss();
    expect(h.store.getState()).toMatchObject({ open: false, phase: { kind: "idle" } });
    expect(h.kept()).toHaveLength(1);
  });

  it("opens nothing at a show with no recognition, and reads the engines again only for an outcome", () => {
    const h = harness();
    h.dialog.show();
    expect(h.isOpen()).toBe(false);
    h.dialog.open(TARGET);
    h.dialog.recognize();
    h.dialog.close();
    h.dialog.show();
    expect(h.refreshEngines).toHaveBeenCalledTimes(1);
    h.dialog.close();
    h.job(0).handlers.onEnd({ status: "failed", code: "noAudio", detail: null });
    h.dialog.show();
    expect(h.refreshEngines).toHaveBeenCalledTimes(2);
  });

  it("starts nothing and stores no language while the dialog is closed", () => {
    const h = hidden();
    h.job(0).handlers.onEnd(FINISHED);
    h.dialog.recognize();
    h.dialog.chooseLanguage("ja");
    h.dialog.saveSubtitles();
    expect(h.jobs).toHaveLength(1);
    expect(h.storeLanguage).toHaveBeenCalledTimes(1);
    expect(h.openSaveSubtitles).not.toHaveBeenCalled();
  });

  it("is a loss of a quit while its end can store a result", () => {
    const h = harness();
    const job = () => runningRecognitionJob(h.store.getState());
    expect(job()).toBeNull();
    h.dialog.open(TARGET);
    h.dialog.recognize();
    h.dialog.close();
    expect(job()).toBe(1);
    h.dialog.show();
    h.dialog.cancel();
    expect(job()).toBeNull();
    h.job(0).handlers.onEnd({ status: "canceled" });
    h.dialog.recognize();
    expect(job()).toBe(2);
    h.job(1).handlers.onEnd(FINISHED);
    expect(job()).toBeNull();
  });

  it("stops at Clear Timeline, and says so behind the editor, also when the start is refused", async () => {
    const timeline = twoClipTimeline();
    const h = hidden(timeline);
    timeline.getState().clearTimeline();
    expect(h.job(0).cancel).toHaveBeenCalledTimes(1);
    h.job(0).reject(new RecognitionError("superseded"));
    await flush();
    expect(h.store.getState()).toMatchObject({
      open: false,
      phase: { kind: "ended", outcome: { kind: "discarded", cause: "removal" } },
    });
  });

  it("drops an outcome that waits at a removal of the results, and an open dialog keeps its outcome", () => {
    const h = hidden();
    h.job(0).handlers.onEnd(FINISHED);
    h.results.getState().removeAll();
    expect(h.phase()).toEqual({ kind: "idle" });
    h.dialog.open(TARGET);
    h.dialog.recognize();
    h.job(1).handlers.onEnd(FINISHED);
    h.results.getState().removeAll();
    expect(h.phase()).toEqual({ kind: "ended", outcome: finishedOutcome(2) });
  });

  describe("and the changes of the subtitles of the same audio", () => {
    /** Stores a result of the audio of `TARGET`, and edits it when `edited`. */
    function withResult(edited: boolean) {
      const timeline = twoClipTimeline();
      const h = harness({ timeline });
      h.dialog.open(TARGET);
      h.dialog.recognize();
      h.job(0).handlers.onEnd(FINISHED);
      // The main window takes no edit while a dialog is open.
      h.dialog.close();
      const editFirstCue = () => {
        const [before] = h.kept();
        const edit = editSubtitle(before, { startMs: 0, endMs: 500 }, "a corrected");
        if (edit.kind !== "edited") {
          throw new Error(`the test edit gave ${edit.kind}`);
        }
        expect(h.results.getState().edit(before, edit.result)).toBe(true);
      };
      if (edited) {
        editFirstCue();
      }
      /** Opens a new setup from the menu of the clip, starts, and hides the dialog. */
      const start = () => {
        h.dialog.open(TARGET);
        h.dialog.recognize();
        h.dialog.close();
      };
      return { h, timeline, editFirstCue, start };
    }

    it("stops when Undo of Clear Timeline brings back changes that the dialog did not name", () => {
      const { h, timeline, start } = withResult(true);
      const [edited] = h.kept();
      timeline.getState().clearTimeline();
      // The user opens the same file again. Each open is one step of the undo history.
      expect(
        timeline
          .getState()
          .insertClips(0, [{ id: "a2", sourceId: "A" }], [testSource("A")]),
      ).toBe(true);
      start();
      expect(h.phase()).toMatchObject({ kind: "running", replacesChanges: false });
      timeline.getState().undo();
      expect(h.job(1).cancel).not.toHaveBeenCalled();
      timeline.getState().undo();
      expect(h.job(1).cancel).toHaveBeenCalledTimes(1);
      expect(h.phase()).toMatchObject({ kind: "canceling", cause: "changes" });
      h.job(1).handlers.onEnd(FINISHED);
      expect(h.phase()).toEqual({
        kind: "ended",
        outcome: { kind: "discarded", cause: "changes" },
      });
      expect(h.kept()).toEqual([edited]);
    });

    it("stops when Redo of an edit gives changes that the dialog did not name", () => {
      const { h, timeline, start } = withResult(true);
      timeline.getState().undo();
      start();
      timeline.getState().redo();
      expect(h.phase()).toMatchObject({ kind: "canceling", cause: "changes" });
    });

    it("continues at an Undo and a Redo of changes that the dialog named, and then replaces them", () => {
      const { h, timeline, start } = withResult(true);
      start();
      expect(h.phase()).toMatchObject({ kind: "running", replacesChanges: true });
      timeline.getState().undo();
      timeline.getState().redo();
      expect(h.phase().kind).toBe("running");
      h.job(1).handlers.onEnd({ ...FINISHED, cues: [] });
      expect(h.kept().map((result) => result.cues)).toEqual([[]]);
    });

    it("continues at a change of the subtitles of another audio", () => {
      const { h, editFirstCue, start } = withResult(false);
      h.setNow({ video: VIDEO_B });
      start();
      editFirstCue();
      expect(h.phase()).toMatchObject({ kind: "running", audioKey: VIDEO_B.audioKey });
    });
  });
});

describe("a start with no dialog", () => {
  it("runs one job behind the editor, which the dialog can open on", async () => {
    const h = harness();
    const run = h.dialog.startBehind(TARGET);
    if (run.kind !== "started") {
      throw new Error(`the start gave ${run.reason}`);
    }
    expect(h.store.getState()).toMatchObject({
      open: false,
      target: TARGET,
      phase: { kind: "running", job: run.job, replacesChanges: false },
    });
    expect(h.storeLanguage).not.toHaveBeenCalled();
    expect(h.dialog.startBehind(TARGET)).toEqual({ kind: "refused", reason: "busy" });
    h.dialog.show();
    expect(h.isOpen()).toBe(true);
    h.dialog.close();
    h.job(0).handlers.onEnd(FINISHED);
    expect(await run.ended).toEqual({ kind: "ended", outcome: finishedOutcome(2) });
    expect(h.phase()).toEqual({ kind: "ended", outcome: finishedOutcome(2) });
    expect(h.kept()).toHaveLength(1);
  });

  it("cancels only its own job, and brings no older outcome back", async () => {
    const h = harness();
    h.dialog.open(TARGET);
    h.dialog.recognize();
    h.dialog.close();
    h.job(0).handlers.onEnd({ status: "failed", code: "noAudio", detail: null });
    const run = h.dialog.startBehind(TARGET);
    if (run.kind !== "started") {
      throw new Error(`the start gave ${run.reason}`);
    }
    run.cancel();
    expect(h.job(1).cancel).toHaveBeenCalledTimes(1);
    h.job(1).handlers.onEnd({ status: "canceled" });
    expect(await run.ended).toEqual({ kind: "idle" });
    expect(h.phase()).toEqual({ kind: "idle" });
    h.dialog.open(TARGET);
    h.dialog.recognize();
    run.cancel();
    expect(h.job(2).cancel).not.toHaveBeenCalled();
  });

  it("forbids a download that the state of the engines did not announce", async () => {
    const h = harness();
    h.setNow({ admission: APPLE_READY });
    const run = h.dialog.startBehind(TARGET);
    if (run.kind !== "started") {
      throw new Error(`the start gave ${run.reason}`);
    }
    expect(h.job(0).scope).toEqual({ ...VIDEO_A.scope, localOnly: true });
    // The assets went away after the last probe: the job fails, and the next read shows it.
    h.job(0).handlers.onEnd({
      status: "failed",
      code: "engineUnavailable",
      detail: null,
    });
    expect(await run.ended).toMatchObject({
      kind: "ended",
      outcome: { kind: "failed", code: "engineUnavailable" },
    });
    expect(h.refreshEngines).toHaveBeenCalledTimes(1);
    // Recognize of the dialog showed the note, so it can install the assets.
    h.dialog.open(TARGET);
    h.dialog.recognize();
    expect(h.job(1).scope).toBe(VIDEO_A.scope);
  });

  it("changes nothing at a refusal", () => {
    const off = harness({ supported: false });
    expect(off.dialog.startBehind(TARGET)).toEqual({
      kind: "refused",
      reason: "unsupportedTarget",
    });

    const h = harness();
    h.dialog.open(TARGET);
    expect(h.dialog.startBehind(TARGET)).toEqual({ kind: "refused", reason: "busy" });
    h.dialog.recognize();
    h.dialog.close();
    h.job(0).handlers.onEnd(FINISHED);
    const before = h.store.getState();
    h.setNow({ admission: { kind: "blocked", reason: "noEngine" } });
    expect(h.dialog.startBehind(TARGET)).toEqual({
      kind: "refused",
      reason: "noEngine",
    });
    h.setNow({ admission: { ...APPLE_READY, downloadNote: true } });
    expect(h.dialog.startBehind(TARGET)).toEqual({
      kind: "refused",
      reason: "needsDownload",
    });
    expect(h.store.getState()).toBe(before);
    expect(h.jobs).toHaveLength(1);
  });
});

describe("the other actions", () => {
  it("stores a language that the user chose only while no job runs", () => {
    const h = harness();
    h.dialog.chooseLanguage("ja");
    expect(h.storeLanguage).not.toHaveBeenCalled();
    h.dialog.open(TARGET);
    h.dialog.chooseLanguage("ja");
    expect(h.storeLanguage).toHaveBeenCalledWith("ja");
    h.dialog.recognize();
    expect(h.storeLanguage).toHaveBeenCalledTimes(2);
    h.dialog.chooseLanguage("zh");
    expect(h.storeLanguage).toHaveBeenCalledTimes(2);
  });

  it("opens the Speech tab of Settings", () => {
    const h = harness();
    h.dialog.openSpeechSettings();
    expect(h.openSpeechSettings).toHaveBeenCalledTimes(1);
  });
});

describe("Save Subtitles… at the end of a recognition (ADR 091)", () => {
  it("closes the dialog, and then opens Save Subtitles with the recognized video", () => {
    const h = harness();
    h.dialog.open(TARGET);
    h.dialog.recognize();
    h.job(0).handlers.onEnd(FINISHED);
    // The other dialog opens after this one closed, so only one of the two is open.
    h.openSaveSubtitles.mockImplementation(() => {
      expect(h.isOpen()).toBe(false);
    });
    h.dialog.saveSubtitles();
    expect(h.openSaveSubtitles.mock.calls).toEqual([["A"]]);
    expect(h.store.getState()).toMatchObject({ open: false, phase: { kind: "idle" } });
    // The job ended, so the close canceled nothing.
    expect(h.job(0).cancel).not.toHaveBeenCalled();
    expect(h.kept()).toHaveLength(1);
  });

  it("does nothing in each other phase", () => {
    const h = harness();
    h.dialog.saveSubtitles();
    h.dialog.open(TARGET);
    h.dialog.saveSubtitles();
    expect(h.phase()).toEqual({ kind: "idle" });
    h.dialog.recognize();
    h.dialog.saveSubtitles();
    expect(h.phase().kind).toBe("running");
    h.dialog.cancel();
    h.dialog.saveSubtitles();
    expect(h.phase().kind).toBe("canceling");
    h.job(0).handlers.onEnd({ status: "canceled" });
    h.dialog.recognize();
    h.job(1).handlers.onEnd({ status: "failed", code: "noAudio", detail: null });
    h.dialog.saveSubtitles();
    expect(h.phase()).toMatchObject({ kind: "ended", outcome: { kind: "failed" } });
    h.dialog.recognize();
    h.results.getState().removeAll();
    h.job(2).handlers.onEnd(FINISHED);
    h.dialog.saveSubtitles();
    expect(h.phase()).toMatchObject({ kind: "ended", outcome: { kind: "discarded" } });
    expect(h.openSaveSubtitles).not.toHaveBeenCalled();
  });
});

describe("the engine and the language that a failure names", () => {
  /** The message of the failed outcome of `phase` in English and in Chinese. */
  async function messagesOf(phase: RecognizeSpeechPhase) {
    if (phase.kind !== "ended") {
      throw new Error(`no outcome in the phase ${phase.kind}`);
    }
    const view = presentRecognizeSpeechOutcome(phase.outcome);
    if (view.kind !== "failed") {
      throw new Error(`no failure in the outcome ${view.kind}`);
    }
    const i18n = await createI18nInstance({ initialPreference: "en" });
    const translate = i18n.t.bind(i18n) as unknown as TranslateText;
    const english = failedOutcomeMessage(view, translate);
    await i18n.changeLanguage("zh-CN");
    return { en: english, zh: failedOutcomeMessage(view, translate) };
  }

  it("names those of the job at a failed end, after a change of the engine choice during the job", async () => {
    // Fun-ASR-Nano and English at the click, then macOS Speech Recognition and Japanese.
    const fun = harness();
    fun.dialog.open(TARGET);
    fun.dialog.recognize();
    fun.setNow({ admission: APPLE_READY });
    fun.job(0).handlers.onEnd({ status: "failed", code: "workerFailed", detail: null });
    expect(fun.phase()).toEqual({
      kind: "ended",
      outcome: {
        kind: "failed",
        code: "workerFailed",
        detail: null,
        engine: "funAsrNano",
        language: "en",
      },
    });
    expect(await messagesOf(fun.phase())).toEqual({
      en: "QuipClip could not complete the speech recognition with Fun-ASR-Nano.",
      zh: "QuipClip 无法使用 Fun-ASR-Nano 完成语音识别。",
    });
    // A second job, with the same engine and language at its click, ends with engineUnavailable.
    fun.setNow({ admission: READY });
    fun.dialog.recognize();
    fun.setNow({ admission: APPLE_READY });
    fun
      .job(1)
      .handlers.onEnd({ status: "failed", code: "engineUnavailable", detail: null });
    expect(await messagesOf(fun.phase())).toEqual({
      en: "Fun-ASR-Nano is not available now, or it does not support English. QuipClip checks the engines again.",
      zh: "Fun-ASR-Nano 当前不可用，或不支持英语。QuipClip 会重新检查引擎。",
    });

    // macOS Speech Recognition and Japanese at the click, then Fun-ASR-Nano and English.
    const apple = harness();
    apple.dialog.open(TARGET);
    apple.setNow({ admission: APPLE_READY });
    apple.dialog.recognize();
    apple.setNow({ admission: READY });
    apple
      .job(0)
      .handlers.onEnd({ status: "failed", code: "workerFailed", detail: null });
    expect(apple.phase()).toMatchObject({
      outcome: { engine: "appleSpeech", language: "ja" },
    });
    expect(await messagesOf(apple.phase())).toEqual({
      en: "QuipClip could not complete the speech recognition with macOS Speech Recognition.",
      zh: "QuipClip 无法使用 macOS 语音识别完成语音识别。",
    });
  });

  it("names those that Recognize fixed at a refused start, after a change of the engine choice", async () => {
    const apple = harness();
    apple.dialog.open(TARGET);
    apple.setNow({ admission: APPLE_READY });
    apple.dialog.recognize();
    apple.setNow({ admission: READY });
    apple.job(0).reject(new RecognitionError("engineUnavailable", "no locale"));
    await flush();
    expect(apple.phase()).toEqual({
      kind: "ended",
      outcome: {
        kind: "failed",
        code: "engineUnavailable",
        detail: "no locale",
        engine: "appleSpeech",
        language: "ja",
      },
    });
    expect(await messagesOf(apple.phase())).toEqual({
      en: "macOS Speech Recognition is not available now, or it does not support Japanese. QuipClip checks the engines again.",
      zh: "macOS 语音识别当前不可用，或不支持日语。QuipClip 会重新检查引擎。",
    });

    const fun = harness();
    fun.dialog.open(TARGET);
    fun.dialog.recognize();
    fun.setNow({ admission: APPLE_READY });
    fun.job(0).reject(new RecognitionError("engineUnavailable"));
    await flush();
    expect(await messagesOf(fun.phase())).toEqual({
      en: "Fun-ASR-Nano is not available now, or it does not support English. QuipClip checks the engines again.",
      zh: "Fun-ASR-Nano 当前不可用，或不支持英语。QuipClip 会重新检查引擎。",
    });
  });

  it("names those of the job of a response of the wrong shape", () => {
    const h = harness();
    h.dialog.open(TARGET);
    h.setNow({ admission: APPLE_READY });
    h.dialog.recognize();
    h.setNow({ admission: READY });
    h.job(0).handlers.onEnd({ ...FINISHED, starts: [0, 1] });
    expect(h.phase()).toMatchObject({
      outcome: { code: "invalidResponse", engine: "appleSpeech", language: "ja" },
    });
  });
});
