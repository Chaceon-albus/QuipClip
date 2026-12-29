import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { createStore } from "zustand/vanilla";
import { recognizeSpeechDialogStore } from "@/components/speech/recognizeSpeechDialogController";
import {
  cancelExport as clientCancelExport,
  createExportQueueStore,
  createExportStore,
  exportQueueStore,
  exportStore,
  type ExportRequest,
  type ExportProgressEvent,
  type ExportSubmission,
} from "@/features/export";
import type { ProjectContent } from "@/features/project/document";
import type {
  DropContentAnswer,
  DropContentLoss,
} from "@/features/project/dropContent";
import {
  createOpenProjectStore,
  createProjectOpenStep,
  type OpenProjectOptions,
  type OpenProjectResult,
  type ProjectOpenStep,
  type RestoreEntry,
  type RestoreProjectOptions,
  type RestoreProjectResult,
} from "@/features/project/openStep";
import {
  createOpenStepAutosaveFake,
  held,
  mediaAt,
  type Held,
} from "@/features/project/projectTestSupport";
import { createMediaStore, mediaStore } from "@/features/media/store";
import { ImportMediaError, type ImportMediaResult } from "@/features/media/types";
import { importClips, type ImportClipsReport } from "@/features/sequence/importClips";
import { createTimelineStore, timelineStore } from "@/features/timeline/store";
import type { LoadProjectResult } from "@/features/project/types";
import type { ProjectSaveError, ProjectSaveResult } from "@/features/project/saveStep";
import { createProjectSaveErrorStore } from "@/features/project/saveErrorStore";
import { projectStore } from "@/features/project/store";
import { settingsWindowDraftStore } from "@/features/settings/settingsWindowDraft";
import {
  SECOND_STREAM,
  testImported,
  testResult,
  testSource,
  TWO_CLIPS,
} from "@/components/speech/speechTestSupport";
import { editSubtitle } from "@/features/speech/result/edit";
import { recognizedAudioKey } from "@/features/speech/result/result";
import { recognitionResultStore } from "@/features/speech/result/store";
import type { SpeechRecognitionResult } from "@/features/speech/result/types";
import {
  NO_UNEXPORTED_SUBTITLES,
  type UnexportedSubtitles,
} from "@/features/speech/result/unexported";
import type { Pts } from "@/types/project";
import {
  countQueuedExports,
  decideQuit,
  presentQuitPrompt,
  type QuitGuardInput,
  type QuitLoss,
} from "./quitGuard";
import {
  bringWindowForward,
  createQuitGuard,
  QUIT_TRIM_WAIT_MS,
  readQuitGuardInput,
  type QuitGuardAutosave,
  type QuitGuardDependencies,
  type QuitGuardQueueState,
} from "./quitGuardController";
import type {
  AutosaveEntrySummary,
  AutosaveReadResult,
} from "@/features/recovery/autosaveTypes";
import { createPresetDraft } from "@/features/settings/presetDocument";
import { canShowMatchPrompt } from "./matchPromptController";
import { createOpenAction } from "./openAction";
import {
  isSystemFileDialogOpen,
  subscribeSystemFileDialog,
} from "@/lib/systemFileDialog";
import { reportingSaveStep } from "./projectOpenStep";

/** The content of the session in the inputs of these tests. */
const CONTENT = "content-0" as ProjectContent;

/** The facts of a read whose autosave test failed, with no trim that waits (ADR 089). */
const FAILS = { holds: false, trimWaits: false, trimReleases: 0 } as const;

/** The entry that the fake autosave names in `discardAutosaves` in each quit. */
const TO_REMOVE = "00000000000000d1";

/** The entry of the project of the fake autosave. */
const PROJECT_ENTRY = "00000000000000e0";

/** `input` with the content `content`, as after an edit of the session. */
function withContent(input: QuitGuardInput, content: string): QuitGuardInput {
  return {
    ...input,
    project: { ...input.project, content: content as ProjectContent },
  };
}

function createInput(overrides: Partial<QuitGuardInput> = {}): QuitGuardInput {
  return {
    timeline: { segmentCount: 0, hasPendingIn: false },
    project: {
      hasChangesToSave: false,
      isModifiedFile: false,
      fileName: null,
      identity: 0,
      content: CONTENT,
    },
    subtitles: NO_UNEXPORTED_SUBTITLES,
    exportStatus: "idle",
    exportTracking: false,
    unsavedPresetName: null,
    queuedExports: 0,
    recognitionJob: null,
    ...overrides,
  };
}

const TWO_SEGMENTS = { segmentCount: 2, hasPendingIn: false };

/** A project with no file whose sequence has two segments: it has changes to save. */
const WITH_SEGMENTS = createInput({
  timeline: TWO_SEGMENTS,
  project: {
    hasChangesToSave: true,
    isModifiedFile: false,
    fileName: null,
    identity: 0,
    content: CONTENT,
  },
});

/** A project with a file that is modified, on a sequence with two segments (ADR 072). */
const MODIFIED_FILE = createInput({
  timeline: TWO_SEGMENTS,
  project: {
    hasChangesToSave: true,
    isModifiedFile: true,
    fileName: "cut.qcproj",
    identity: 0,
    content: CONTENT,
  },
});

/** The same project after a save: it has its file and no changes to save. */
const SAVED_FILE = createInput({
  timeline: TWO_SEGMENTS,
  project: {
    hasChangesToSave: false,
    isModifiedFile: false,
    fileName: "cut.qcproj",
    identity: 0,
    content: CONTENT,
  },
});

/** A loss other than the project: the quit dialog has its plain form. */
const WITH_DRAFT = createInput({ unsavedPresetName: "Archive" });

// The guard only passes the result through, so any value stands for it.
const IMPORT_RESULT = ["clip-1"];

/** A confirm_quit that never settles, as when the application ends before it answers. */
function neverSettles(): Promise<unknown> {
  return new Promise(() => undefined);
}

/**
 * A fake save step. `run` starts a step of another caller, as a save of the Save action, which
 * runs until `finish`. `save` answers with the next queued answer, or with a held promise when
 * no answer is queued. A queued `busy` answers as the real step does: another step runs, and
 * it holds until `finish`, so a flow that does not wait for it fails its test.
 */
function createSaveStep() {
  let running: Promise<void> | null = null;
  let endRunning: () => void = () => {};
  const run = () => {
    running = new Promise<void>((resolve) => {
      endRunning = () => {
        running = null;
        resolve();
      };
    });
  };
  const answers: ProjectSaveResult[] = [];
  const pending: ReturnType<typeof held<ProjectSaveResult>>[] = [];
  const save = vi.fn((_mode: "save" | "saveAs"): Promise<ProjectSaveResult> => {
    const next = answers.shift();
    if (next !== undefined) {
      if (next.status === "busy" && running === null) {
        run();
      }
      return Promise.resolve(next);
    }
    const answer = held<ProjectSaveResult>();
    pending.push(answer);
    return answer.promise;
  });
  return {
    save,
    isRunning: () => running !== null,
    whenIdle: () => running ?? Promise.resolve(),
    /** Queues the answer of the next `save`. */
    answer: (result: ProjectSaveResult) => {
      answers.push(result);
    },
    /** The held answers of the calls of `save` with no queued answer. */
    pending,
    /** Starts a step of another caller, which runs until `finish`. */
    run,
    finish: () => {
      endRunning();
    },
  };
}

const SAVED: ProjectSaveResult = {
  status: "saved",
  path: "/p/cut.qcproj",
  bound: true,
};
const SAVE_ERROR: ProjectSaveError = { kind: "invalidName", path: "/p/cut.txt" };

/** The loss of a quit that loses nothing. */
const NO_LOSS: QuitLoss = {
  project: null,
  subtitles: NO_UNEXPORTED_SUBTITLES,
  exportActive: false,
  queuedExports: 0,
  recognitionJob: null,
  unsavedPreset: null,
};

/** Lets each pending promise callback run. */
async function flush(): Promise<void> {
  for (let index = 0; index < 10; index += 1) {
    await Promise.resolve();
  }
}

/**
 * A fake autosave controller (ADR 089). The autosave test reads at once with `holds`, as with an
 * empty line, until `deferTests`: each test then waits until the test settles it (`tests`).
 * `suspend` answers `resume`. `quitDiscardList` names `TO_REMOVE`, and the entry of the project
 * when the answer "Don't Save" holds.
 */
function createAutosaveFake() {
  let holds = false;
  let deferred = false;
  const tests: Held<void>[] = [];
  // A mock loses the type parameter of the test, so the test is a plain function that records
  // each call.
  const testCalls = vi.fn((_maxMs: number | undefined) => undefined);
  const resume = vi.fn();
  const autosave = {
    token: vi.fn((): string | null => "9"),
    suspend: vi.fn(() => resume),
    close: vi.fn(),
    runAutosaveTest: <T>(read: (holds: boolean) => T, maxMs?: number): Promise<T> => {
      testCalls(maxMs);
      if (!deferred) {
        return Promise.resolve(read(holds));
      }
      const wait = held<void>();
      tests.push(wait);
      return wait.promise.then(() => read(holds));
    },
    quitDiscardList: vi.fn((dontSaveHolds: boolean): string[] =>
      dontSaveHolds ? [TO_REMOVE, PROJECT_ENTRY] : [TO_REMOVE],
    ),
  } satisfies QuitGuardAutosave;
  return {
    autosave,
    resume,
    tests,
    testCalls,
    /** Sets whether the autosave holds the work at the end of each test. */
    setHolds: (next: boolean) => {
      holds = next;
    },
    /** Each later test waits until the test settles it. */
    deferTests: () => {
      deferred = true;
    },
  };
}

function setup(input: QuitGuardInput, overrides: QuitGuardDependencies = {}) {
  let current = input;
  const confirmQuit = vi.fn(neverSettles);
  const autosaveFake = createAutosaveFake();
  const importPaths = vi.fn(
    (
      _paths: readonly string[],
      _index: number | null,
      _report: ((report: ImportClipsReport) => void) | null,
    ) => Promise.resolve<unknown>(IMPORT_RESULT),
  );
  const clearTimeline = vi.fn();
  const saveStep = createSaveStep();
  // The save errors, in a store as the page has it.
  const saveErrors = createProjectSaveErrorStore();
  const reportSaveError = vi.fn((error: ProjectSaveError) => {
    saveErrors.getState().report(error);
  });
  const focusWindow = vi.fn();
  // The number of the trims that the user released (`readTrimReleases`).
  let trimReleases = 0;
  const guard = createQuitGuard({
    readInput: () => current,
    confirmQuit,
    importPaths,
    clearTimeline,
    saveStep,
    reportSaveError,
    readSaveFailures: () => saveErrors.getState().failures,
    readTrimReleases: () => trimReleases,
    focusWindow,
    autosave: autosaveFake.autosave,
    ...overrides,
  });
  return {
    guard,
    confirmQuit,
    autosaveFake,
    importPaths,
    clearTimeline,
    saveStep,
    reportSaveError,
    focusWindow,
    /** Shows a save error, as a save that failed does. */
    showSaveError: (error: ProjectSaveError) => {
      saveErrors.getState().report(error);
    },
    /** Closes the dialog of the save error, as the user does. */
    dismissSaveError: () => {
      saveErrors.getState().dismiss();
    },
    setInput: (next: QuitGuardInput) => {
      current = next;
    },
    /** Counts one more trim that the user released. */
    releaseTrim: () => {
      trimReleases += 1;
    },
  };
}

describe("requestQuit", () => {
  it("quits at once and shows no prompt when nothing would be lost", () => {
    const { guard, confirmQuit } = setup(createInput());

    guard.requestQuit();

    expect(confirmQuit).toHaveBeenCalledTimes(1);
    expect(guard.store.getState().prompt).toBeNull();
  });

  it("shows the quit prompt with the loss when work would be lost", () => {
    const { guard, confirmQuit } = setup(
      createInput({ exportStatus: "running", unsavedPresetName: "Archive" }),
    );

    guard.requestQuit();

    expect(confirmQuit).not.toHaveBeenCalled();
    expect(guard.store.getState().prompt).toEqual({
      kind: "quit",
      loss: {
        project: null,
        subtitles: NO_UNEXPORTED_SUBTITLES,
        exportActive: true,
        queuedExports: 0,
        recognitionJob: null,
        unsavedPreset: "Archive",
      },
    });
  });

  // A quit can start while the Settings window has the focus, for example from Cmd+Q.
  it("brings the main window forward at each read of the losses, and when the prompt opens (ADR 089)", () => {
    const focusWindow = vi.fn();
    const asking = setup(WITH_SEGMENTS, { focusWindow });
    asking.guard.requestQuit();
    expect(focusWindow).toHaveBeenCalledTimes(2);

    // A trim gets its frame only while the window shows, so the read that quits at once brings
    // the window forward too.
    const quiet = vi.fn();
    const quitting = setup(createInput(), { focusWindow: quiet });
    quitting.guard.requestQuit();
    expect(quiet).toHaveBeenCalledTimes(1);
  });

  it("does not replace an open quit prompt on a second request", () => {
    const { guard, confirmQuit, setInput } = setup(WITH_SEGMENTS);

    guard.requestQuit();
    const first = guard.store.getState().prompt;
    // The work changes, and a second close request arrives while the prompt is open.
    setInput(createInput());
    guard.requestQuit();

    expect(guard.store.getState().prompt).toBe(first);
    expect(confirmQuit).not.toHaveBeenCalled();
  });

  it("ignores every request after the quit started", () => {
    const { guard, confirmQuit, setInput } = setup(createInput());

    guard.requestQuit();
    setInput(WITH_SEGMENTS);
    guard.requestQuit();

    expect(confirmQuit).toHaveBeenCalledTimes(1);
    expect(guard.store.getState().prompt).toBeNull();
  });

  it("ignores a later request after confirm_quit resolved", async () => {
    // Rust only queues the exit, so the command can answer before the application ends.
    const confirmQuit = vi.fn(() => Promise.resolve(null));
    const { guard, setInput } = setup(createInput(), { confirmQuit });

    guard.requestQuit();
    await Promise.resolve();
    await Promise.resolve();
    setInput(WITH_SEGMENTS);
    guard.requestQuit();

    expect(confirmQuit).toHaveBeenCalledTimes(1);
    expect(guard.store.getState().prompt).toBeNull();
  });

  it("ignores a later request after a confirmed quit resolved", async () => {
    const confirmQuit = vi.fn(() => Promise.resolve(null));
    const { guard } = setup(WITH_DRAFT, { confirmQuit });

    guard.requestQuit();
    guard.confirm();
    await Promise.resolve();
    await Promise.resolve();
    guard.requestQuit();

    expect(confirmQuit).toHaveBeenCalledTimes(1);
    expect(guard.store.getState().prompt).toBeNull();
  });

  it("runs the decision again after confirm_quit failed", async () => {
    const confirmQuit = vi.fn(() => Promise.reject(new Error("no runtime")));
    const { guard } = setup(createInput(), { confirmQuit });

    guard.requestQuit();
    // Let the rejection reach the guard.
    await Promise.resolve();
    await Promise.resolve();
    guard.requestQuit();

    expect(confirmQuit).toHaveBeenCalledTimes(2);
  });

  it("takes the place of an open clear prompt, and nothing clears", () => {
    const { guard, clearTimeline } = setup(WITH_SEGMENTS);

    guard.requestClear();
    expect(guard.store.getState().prompt?.kind).toBe("clear");

    guard.requestQuit();

    expect(guard.store.getState().prompt?.kind).toBe("quit");
    guard.cancel();
    expect(clearTimeline).not.toHaveBeenCalled();
  });
});

describe("confirm and cancel of the quit prompt", () => {
  it("quits on confirm and closes the prompt", () => {
    const { guard, confirmQuit } = setup(WITH_DRAFT);

    guard.requestQuit();
    guard.confirm();

    expect(confirmQuit).toHaveBeenCalledTimes(1);
    expect(guard.store.getState().prompt).toBeNull();
  });

  it("changes nothing on cancel, and asks again on the next request", () => {
    const { guard, confirmQuit } = setup(WITH_DRAFT);

    guard.requestQuit();
    guard.cancel();

    expect(confirmQuit).not.toHaveBeenCalled();
    expect(guard.store.getState().prompt).toBeNull();

    guard.requestQuit();
    expect(guard.store.getState().prompt?.kind).toBe("quit");
  });

  it("ignores the cancel that Radix sends after the confirm button", () => {
    const { guard, confirmQuit } = setup(WITH_DRAFT);

    guard.requestQuit();
    guard.confirm();
    guard.cancel();

    expect(confirmQuit).toHaveBeenCalledTimes(1);
    expect(guard.store.getState().prompt).toBeNull();
  });

  it("does nothing on a confirm with no prompt open", () => {
    const { guard, confirmQuit, clearTimeline } = setup(WITH_SEGMENTS);

    guard.confirm();

    expect(confirmQuit).not.toHaveBeenCalled();
    expect(clearTimeline).not.toHaveBeenCalled();
  });
});

describe("requestOpen", () => {
  it("imports at once, also when the sequence has segments (ADR 052)", async () => {
    const { guard, importPaths } = setup(WITH_SEGMENTS);

    await expect(guard.requestOpen("/videos/next.mp4")).resolves.toBe(IMPORT_RESULT);

    expect(importPaths).toHaveBeenCalledWith(
      ["/videos/next.mp4"],
      null,
      expect.any(Function),
    );
    expect(guard.store.getState().prompt).toBeNull();
  });

  it("passes several paths and a junction through", async () => {
    const { guard, importPaths } = setup(createInput());

    await guard.requestOpen(["/videos/a.mp4", "/videos/b.mp4"], 2);

    expect(importPaths).toHaveBeenCalledWith(
      ["/videos/a.mp4", "/videos/b.mp4"],
      2,
      expect.any(Function),
    );
  });

  it("imports nothing while a prompt is open", async () => {
    const { guard, importPaths } = setup(WITH_SEGMENTS);

    guard.requestClear();
    await expect(guard.requestOpen("/videos/next.mp4")).resolves.toEqual([]);

    expect(importPaths).not.toHaveBeenCalled();
  });
});

describe("requestClear", () => {
  it("clears at once when the sequence has no segment", () => {
    const { guard, clearTimeline } = setup(createInput());

    guard.requestClear();

    expect(clearTimeline).toHaveBeenCalledTimes(1);
    expect(guard.store.getState().prompt).toBeNull();
  });

  it("asks first when the sequence has segments, and clears on confirm", () => {
    const { guard, clearTimeline } = setup(WITH_SEGMENTS);

    guard.requestClear();
    expect(clearTimeline).not.toHaveBeenCalled();
    expect(guard.store.getState().prompt).toEqual({
      kind: "clear",
      change: { form: "plain", segments: 2, pendingIn: false },
    });

    guard.confirm();
    guard.cancel();
    expect(clearTimeline).toHaveBeenCalledTimes(1);
    expect(guard.store.getState().prompt).toBeNull();
  });

  it("clears nothing on cancel", () => {
    const { guard, clearTimeline } = setup(WITH_SEGMENTS);

    guard.requestClear();
    guard.cancel();

    expect(clearTimeline).not.toHaveBeenCalled();
    expect(guard.store.getState().prompt).toBeNull();
  });
});
describe("the quit prompt for a live export after a failed Stop request", () => {
  /**
   * A real export store with a Stop that waits for the run id of its start. After the answer
   * the store sends `cancel_export` through the real client to an IPC layer that rejects.
   */
  async function stopWhileTheStartWaits() {
    let emit!: (event: ExportProgressEvent) => void;
    let answerStart: (start: ExportSubmission) => void = () => {};
    const startFn = vi.fn(
      () =>
        new Promise<ExportSubmission>((resolve) => {
          answerStart = resolve;
        }),
    );
    const store = createExportStore({
      subscribeExportProgress: (handler) => {
        emit = handler;
        return Promise.resolve(() => {});
      },
      startExport: startFn,
      cancelExport: (runId) =>
        clientCancelExport(runId, { invoke: vi.fn().mockRejectedValue("IPC closed") }),
    });
    const starting = store.getState().startExport({
      sources: [{ id: "source", path: "/videos/open.mp4" }],
      outputPath: "/videos/out.mp4",
      pieces: [{ sourceId: "source", inPts: "0" as Pts, outPts: "1000" as Pts }],
      segmentCount: 1,
      preset: createPresetDraft("default", "Test preset"),
      streams: "videoAndAudio",
      audioMode: "encode",
    });
    await vi.waitFor(() => {
      expect(startFn).toHaveBeenCalled();
    });
    const stopping = store.getState().cancelExport();
    return {
      store,
      starting,
      stopping,
      emit: (event: ExportProgressEvent) => {
        emit(event);
      },
      answerStart: (start: ExportSubmission) => {
        answerStart(start);
      },
    };
  }

  /** Answers the start, and lets the Stop request for the named run fail. */
  async function failTheStopAfterTheAnswer() {
    const fixture = await stopWhileTheStartWaits();
    fixture.answerStart({ runId: "run-kept", queued: false });
    await fixture.starting;
    await expect(fixture.stopping).resolves.toBe(false);
    expect(fixture.store.getState()).toMatchObject({
      status: "failed",
      runId: "run-kept",
      tracking: true,
    });
    return fixture;
  }

  function inputOf(store: ReturnType<typeof createExportStore>): QuitGuardInput {
    const { status, tracking } = store.getState();
    return createInput({ exportStatus: status, exportTracking: tracking });
  }

  it("asks first while the Stop still waits for the run id", async () => {
    const { store } = await stopWhileTheStartWaits();
    expect(store.getState()).toMatchObject({ status: "preparing", tracking: true });
    const { guard, confirmQuit } = setup(createInput(), {
      readInput: () => inputOf(store),
    });

    guard.requestQuit();

    expect(confirmQuit).not.toHaveBeenCalled();
    expect(guard.store.getState().prompt?.kind).toBe("quit");
  });

  it("asks first, names the export, and quits on confirm", async () => {
    const { store } = await failTheStopAfterTheAnswer();
    const { guard, confirmQuit } = setup(createInput(), {
      readInput: () => inputOf(store),
    });

    guard.requestQuit();

    expect(confirmQuit).not.toHaveBeenCalled();
    expect(guard.store.getState().prompt).toEqual({
      kind: "quit",
      loss: {
        project: null,
        subtitles: NO_UNEXPORTED_SUBTITLES,
        exportActive: true,
        queuedExports: 0,
        recognitionJob: null,
        unsavedPreset: null,
      },
    });

    // Rust then cancels the run that holds the export slot (ADR 017).
    guard.confirm();
    expect(confirmQuit).toHaveBeenCalledTimes(1);
  });

  it("quits at once when the kept run has ended and nothing else would be lost", async () => {
    const { store, emit } = await failTheStopAfterTheAnswer();
    const { guard, confirmQuit } = setup(createInput(), {
      readInput: () => inputOf(store),
    });

    // Still live once the start answered.
    guard.requestQuit();
    expect(guard.store.getState().prompt?.kind).toBe("quit");
    guard.cancel();

    emit({ event: "failed", runId: "run-kept", code: "ffmpegProcessFailed" });
    guard.requestQuit();

    expect(guard.store.getState().prompt).toBeNull();
    expect(confirmQuit).toHaveBeenCalledTimes(1);
  });
});

describe("readQuitGuardInput", () => {
  it("reads the status and the tracking of the production export store", () => {
    // The production store has no injected client, so the test writes its public state.
    exportStore.setState({ status: "failed", tracking: true });
    try {
      const input = readQuitGuardInput();
      expect(input).toMatchObject({ exportStatus: "failed", exportTracking: true });
      expect(decideQuit(input, FAILS).loss.exportActive).toBe(true);
    } finally {
      exportStore.getState().reset();
    }
    expect(readQuitGuardInput()).toMatchObject({
      exportStatus: "idle",
      exportTracking: false,
    });
  });

  it("reads the unsaved preset draft that the Settings window reported", () => {
    settingsWindowDraftStore.setState({ unsavedPresetName: "Web 1080p" });
    try {
      const input = readQuitGuardInput();
      expect(input.unsavedPresetName).toBe("Web 1080p");
      expect(decideQuit(input, FAILS).loss.unsavedPreset).toBe("Web 1080p");
    } finally {
      settingsWindowDraftStore.setState({ unsavedPresetName: null });
    }
    expect(readQuitGuardInput().unsavedPresetName).toBeNull();
  });

  it("reads the facts of the production project (ADR 072)", () => {
    expect(readQuitGuardInput().project).toEqual({
      hasChangesToSave: false,
      isModifiedFile: false,
      fileName: null,
      identity: projectStore.getState().identity,
      content: expect.any(String) as unknown,
    });
    // The test writes the public state. The located mark makes the project modified.
    projectStore.setState({
      file: { path: "/p/cut.qcproj", name: "cut.qcproj" },
      located: true,
    });
    try {
      expect(readQuitGuardInput().project).toEqual({
        hasChangesToSave: true,
        isModifiedFile: true,
        fileName: "cut.qcproj",
        identity: projectStore.getState().identity,
        content: expect.any(String) as unknown,
      });
      projectStore.setState({ located: false });
      // The empty sequence is the saved content, so the project is not modified.
      expect(readQuitGuardInput().project).toEqual({
        hasChangesToSave: false,
        isModifiedFile: false,
        fileName: "cut.qcproj",
        identity: projectStore.getState().identity,
        content: expect.any(String) as unknown,
      });
    } finally {
      projectStore.getState().closeProject(false);
    }
  });
});

describe("the changes of subtitles that no file has (ADR 095)", () => {
  const A = testImported("/a.mp4", 10, 1);
  const B = testImported("/b.mov", 20, 2);

  beforeEach(() => {
    const loaded = timelineStore
      .getState()
      .loadSequence(TWO_CLIPS, [testSource("A"), testSource("B")], []);
    expect(loaded.ok).toBe(true);
    mediaStore.setState({ sources: { A, B } });
  });

  afterEach(() => {
    timelineStore.getState().clearTimeline();
    mediaStore.setState({ sources: {} });
  });

  /** The result of the video `media` with one subtitle, as a recognition stores it. */
  function recognize(
    media: typeof A,
    override?: typeof SECOND_STREAM,
  ): SpeechRecognitionResult {
    const { keep, removals } = recognitionResultStore.getState();
    const result = testResult(media, {
      audioKey: recognizedAudioKey(media, override),
    });
    expect(keep(result, removals)).toBe(true);
    return result;
  }

  /** Gives the one subtitle of `result` the text, as the subtitle window does. */
  function edit(
    result: SpeechRecognitionResult,
    text: string,
  ): SpeechRecognitionResult {
    const changed = editSubtitle(result, result.cues[0], text);
    if (changed.kind !== "edited") {
      throw new Error(changed.kind);
    }
    expect(recognitionResultStore.getState().edit(result, changed.result)).toBe(true);
    return changed.result;
  }

  /** `videos` videos, whose `results` have the text `ONE` for their one subtitle. */
  const changesOf = (
    videos: number,
    ...results: SpeechRecognitionResult[]
  ): UnexportedSubtitles => ({
    videos,
    changes: new Map(results.map((result) => [result, new Map([[1000, "ONE"]])])),
  });
  /** One video with such a change. Each call is another recognition of it. */
  const changeOfA = () => changesOf(1, testResult(A));

  const subtitles = () => readQuitGuardInput().subtitles;

  it("are read from the stores of the page: a video counts once, and only on the timeline", () => {
    const ofA = recognize(A);
    const ofTrackOfA = recognize(A, SECOND_STREAM);
    const ofB = recognize(B);
    expect(subtitles()).toEqual(NO_UNEXPORTED_SUBTITLES);

    edit(ofA, "ONE");
    edit(ofTrackOfA, "ONE");
    expect(subtitles()).toEqual(changesOf(1, ofA, ofTrackOfA));
    const changedB = edit(ofB, "ONE");
    expect(subtitles().videos).toBe(2);

    timelineStore.getState().removeClip(0);
    expect(subtitles()).toEqual(changesOf(1, ofB));
    recognitionResultStore.getState().noteExport([{ result: changedB, covered: null }]);
    expect(subtitles().videos).toBe(0);
    timelineStore.getState().undo();
    expect(subtitles().videos).toBe(1);
  });

  it("ask at a quit, and do not ask again after an export of the same state", () => {
    const { guard, confirmQuit } = setup(createInput(), {
      readInput: () => createInput({ subtitles: subtitles() }),
    });
    const first = recognize(A);
    const changed = edit(first, "ONE");

    guard.requestQuit();
    expect(guard.store.getState().prompt).toMatchObject({
      kind: "quit",
      loss: { project: null, subtitles: { videos: 1 } },
    });
    // The plain dialog has no Don't Save.
    guard.discard();
    expect(guard.store.getState().prompt).not.toBeNull();
    guard.cancel();
    expect(confirmQuit).not.toHaveBeenCalled();

    recognitionResultStore.getState().noteExport([{ result: changed, covered: null }]);
    guard.requestQuit();
    expect(guard.store.getState().prompt).toBeNull();
    expect(confirmQuit).toHaveBeenCalledOnce();
  });

  it("quit with no question after an Undo to the text of the recognition", () => {
    const { guard, confirmQuit } = setup(createInput(), {
      readInput: () => createInput({ subtitles: subtitles() }),
    });
    edit(recognize(A), "ONE");
    timelineStore.getState().undo();
    guard.requestQuit();
    expect(guard.store.getState().prompt).toBeNull();
    expect(confirmQuit).toHaveBeenCalledOnce();
  });

  it("are covered by the confirm of the dialog, and another change in the meantime is not", () => {
    const { guard, confirmQuit, setInput } = setup(
      createInput({ subtitles: changeOfA() }),
    );
    guard.requestQuit();
    setInput(createInput({ subtitles: changeOfA() }));
    guard.confirm();
    expect(confirmQuit).not.toHaveBeenCalled();
    expect(guard.store.getState().prompt?.kind).toBe("quit");
    guard.confirm();
    expect(confirmQuit).toHaveBeenCalledOnce();
  });

  it("do not ask again when an Undo or a late export report comes during the write", async () => {
    const { noteExport } = recognitionResultStore.getState();
    const one = edit(recognize(A), "ONE");
    noteExport([{ result: one, covered: null }]);
    const uno = edit(one, "Uno");
    let input = MODIFIED_FILE;
    const { guard, confirmQuit, saveStep } = setup(createInput(), {
      readInput: () => ({ ...input, subtitles: subtitles() }),
    });
    guard.requestQuit();
    expect(guard.store.getState().prompt).toMatchObject({
      loss: { subtitles: { videos: 1 } },
    });
    guard.confirm();
    // The export has `Uno`, and it ends after the Undo to `ONE`, which an older file has.
    timelineStore.getState().undo();
    noteExport([{ result: uno, covered: null }]);
    input = SAVED_FILE;
    saveStep.pending[0]?.resolve(SAVED);
    await flush();
    expect(guard.store.getState().prompt).toBeNull();
    expect(confirmQuit).toHaveBeenCalledOnce();
  });

  it("do not ask again after Save, and other ones do", async () => {
    for (const redo of [false, true]) {
      const listed = changeOfA();
      const { guard, confirmQuit, saveStep, setInput } = setup({
        ...MODIFIED_FILE,
        subtitles: listed,
      });
      guard.requestQuit();
      guard.confirm();
      const other = changeOfA();
      setInput({ ...SAVED_FILE, subtitles: redo ? other : listed });
      saveStep.pending[0]?.resolve(SAVED);
      await flush();

      expect(confirmQuit).toHaveBeenCalledTimes(redo ? 0 : 1);
      expect(guard.store.getState().prompt).toEqual(
        redo ? { kind: "quit", loss: { ...NO_LOSS, subtitles: other } } : null,
      );
    }
  });

  it("do not change Clear Timeline", () => {
    const { guard, clearTimeline } = setup(createInput({ subtitles: changeOfA() }));
    guard.requestClear();
    expect(guard.store.getState().prompt).toBeNull();
    expect(clearTimeline).toHaveBeenCalledOnce();
  });

  it("have a plain prompt before an open and a restore, whose answer is not Don't Save", async () => {
    const loss: DropContentLoss = {
      workToLose: false,
      subtitles: changeOfA(),
    };
    for (const restore of [false, true]) {
      const open = createOpenStepFake();
      const { guard } = setup(MODIFIED_FILE, { createOpenStep: open.createOpenStep });
      void (restore
        ? guard.requestRestore(ENTRY)
        : guard.requestOpen("/p/other.qcproj"));

      const canceled = open.ask(loss);
      expect(guard.store.getState().prompt).toEqual({
        kind: "open",
        project: null,
        subtitles: loss.subtitles,
        ...(restore ? { restore: true } : {}),
      });
      guard.discard();
      expect(guard.store.getState().prompt).not.toBeNull();
      guard.cancel();
      await expect(canceled).resolves.toBe("cancel");

      const agreed = open.ask(loss);
      guard.confirm();
      await expect(agreed).resolves.toBe("continue");
      expect(guard.store.getState().prompt).toBeNull();

      const saved = open.ask({ ...loss, workToLose: true });
      expect(guard.store.getState().prompt).toMatchObject({
        project: { fileName: "cut.qcproj" },
        subtitles: loss.subtitles,
      });
      guard.confirm();
      await expect(saved).resolves.toBe("save");
    }
  });
});

describe("the save prompt of the quit (ADR 072)", () => {
  it("shows the save prompt for a project with changes to save", () => {
    const { guard, focusWindow } = setup(MODIFIED_FILE);

    guard.requestQuit();

    expect(guard.store.getState().prompt).toEqual({
      kind: "quit",
      loss: {
        project: {
          fileName: "cut.qcproj",
          identity: 0,
          content: CONTENT,
          cause: "modified",
          modified: true,
          trimReleases: 0,
        },
        subtitles: NO_UNEXPORTED_SUBTITLES,
        exportActive: false,
        queuedExports: 0,
        recognitionJob: null,
        unsavedPreset: null,
      },
    });
    // Once for the read of the losses (ADR 089), and once when the prompt opens.
    expect(focusWindow).toHaveBeenCalledTimes(2);
  });

  it("quits with no question for a saved project that is not modified", () => {
    const { guard, confirmQuit } = setup(SAVED_FILE);

    guard.requestQuit();

    expect(guard.store.getState().prompt).toBeNull();
    expect(confirmQuit).toHaveBeenCalledTimes(1);
  });

  it("quits after Don't Save, and runs no save", () => {
    const { guard, confirmQuit, saveStep } = setup(MODIFIED_FILE);

    guard.requestQuit();
    guard.discard();

    expect(saveStep.save).not.toHaveBeenCalled();
    expect(confirmQuit).toHaveBeenCalledTimes(1);
    expect(guard.store.getState().prompt).toBeNull();
  });

  it("saves on Save, with no test of the conditions of the action, and then quits", async () => {
    const { guard, confirmQuit, saveStep, setInput } = setup(MODIFIED_FILE);

    guard.requestQuit();
    guard.confirm();
    // The prompt closes while the save runs, and the quit waits for it.
    expect(guard.store.getState().prompt).toBeNull();
    expect(saveStep.save).toHaveBeenCalledExactlyOnceWith("save");
    expect(confirmQuit).not.toHaveBeenCalled();

    setInput(SAVED_FILE);
    saveStep.pending[0]?.resolve(SAVED);
    await flush();

    expect(confirmQuit).toHaveBeenCalledTimes(1);
    expect(guard.store.getState().prompt).toBeNull();
  });

  it("shows the prompt again when the project still has changes to save after the write", async () => {
    // An edit during the write leaves the project modified.
    const { guard, confirmQuit, saveStep } = setup(MODIFIED_FILE);
    saveStep.answer(SAVED);

    guard.requestQuit();
    guard.confirm();
    await flush();

    expect(confirmQuit).not.toHaveBeenCalled();
    expect(guard.store.getState().prompt).toMatchObject({
      kind: "quit",
      loss: { project: { fileName: "cut.qcproj" } },
    });
  });

  it("shows the prompt again for a new loss after the write, also with no project left", async () => {
    const { guard, confirmQuit, saveStep, setInput } = setup(MODIFIED_FILE);

    guard.requestQuit();
    guard.confirm();
    // A preset draft of the Settings window starts while Save writes.
    setInput({ ...SAVED_FILE, unsavedPresetName: "Archive" });
    saveStep.pending[0]?.resolve(SAVED);
    await flush();

    expect(confirmQuit).not.toHaveBeenCalled();
    expect(guard.store.getState().prompt).toEqual({
      kind: "quit",
      loss: {
        project: null,
        subtitles: NO_UNEXPORTED_SUBTITLES,
        exportActive: false,
        queuedExports: 0,
        recognitionJob: null,
        unsavedPreset: "Archive",
      },
    });
    // The plain dialog now: Quit quits.
    guard.confirm();
    expect(confirmQuit).toHaveBeenCalledTimes(1);
  });

  it("asks again for a speech recognition that the user started during the write (ADR 110)", async () => {
    const { guard, confirmQuit, saveStep, setInput } = setup({
      ...MODIFIED_FILE,
      recognitionJob: 1,
    });

    guard.requestQuit();
    guard.confirm();
    // The recognition of the prompt ended during the write, and another one started.
    setInput({ ...SAVED_FILE, recognitionJob: 2 });
    saveStep.pending[0]?.resolve(SAVED);
    await flush();

    expect(confirmQuit).not.toHaveBeenCalled();
    expect(guard.store.getState().prompt).toEqual({
      kind: "quit",
      loss: { ...NO_LOSS, recognitionJob: 2 },
    });
  });

  it("ends the quit when the user cancels the save dialog", async () => {
    const { guard, confirmQuit, saveStep, reportSaveError } = setup(WITH_SEGMENTS);
    saveStep.answer({ status: "canceled" });

    guard.requestQuit();
    guard.confirm();
    await flush();

    expect(confirmQuit).not.toHaveBeenCalled();
    expect(reportSaveError).not.toHaveBeenCalled();
    expect(guard.store.getState().prompt).toBeNull();
    // The flow ended, so a new request asks again.
    guard.requestQuit();
    expect(guard.store.getState().prompt?.kind).toBe("quit");
  });

  it("ends the quit and reports the error of a save that failed", async () => {
    const { guard, confirmQuit, saveStep, reportSaveError } = setup(MODIFIED_FILE);
    saveStep.answer({ status: "failed", error: SAVE_ERROR });

    guard.requestQuit();
    guard.confirm();
    await flush();

    expect(confirmQuit).not.toHaveBeenCalled();
    expect(reportSaveError).toHaveBeenCalledExactlyOnceWith(SAVE_ERROR);
    expect(guard.store.getState().prompt).toBeNull();
  });

  it("goes on after busy, as after saved, once the step that runs ends", async () => {
    const { guard, confirmQuit, saveStep, setInput } = setup(MODIFIED_FILE);
    saveStep.answer({ status: "busy" });

    guard.requestQuit();
    guard.confirm();
    setInput(SAVED_FILE);
    await flush();
    // Another step runs, and the quit waits for it before it reads the losses.
    expect(saveStep.isRunning()).toBe(true);
    expect(confirmQuit).not.toHaveBeenCalled();
    expect(guard.store.getState().prompt).toBeNull();

    saveStep.finish();
    await flush();
    expect(confirmQuit).toHaveBeenCalledTimes(1);
  });

  it("waits for a save step that runs before its first decision", async () => {
    const { guard, confirmQuit, saveStep, setInput } = setup(MODIFIED_FILE);
    saveStep.run();

    guard.requestQuit();
    expect(guard.store.getState().prompt).toBeNull();
    expect(confirmQuit).not.toHaveBeenCalled();
    // A second request while the flow waits does nothing.
    guard.requestQuit();

    setInput(SAVED_FILE);
    saveStep.finish();
    await flush();

    expect(confirmQuit).toHaveBeenCalledTimes(1);
    expect(saveStep.save).not.toHaveBeenCalled();
  });

  it("does nothing on a request while Save of the prompt runs", async () => {
    const { guard, saveStep, focusWindow } = setup(MODIFIED_FILE);

    guard.requestQuit();
    guard.confirm();
    guard.requestQuit();
    await flush();

    expect(saveStep.save).toHaveBeenCalledTimes(1);
    expect(guard.store.getState().prompt).toBeNull();
    // Only the first read and its prompt brought the window forward.
    expect(focusWindow).toHaveBeenCalledTimes(2);
  });

  it("asks again after a plain Quit when a loss appeared that the dialog did not list", () => {
    const { guard, confirmQuit, setInput, focusWindow } = setup(WITH_DRAFT);

    guard.requestQuit();
    setInput({ ...WITH_DRAFT, queuedExports: 1 });
    guard.confirm();

    expect(confirmQuit).not.toHaveBeenCalled();
    expect(guard.store.getState().prompt).toMatchObject({
      kind: "quit",
      loss: { unsavedPreset: "Archive", queuedExports: 1 },
    });
    // Each of the two reads and each of the two prompts brought the window forward.
    expect(focusWindow).toHaveBeenCalledTimes(4);
    guard.confirm();
    expect(confirmQuit).toHaveBeenCalledTimes(1);
  });

  it("asks again after Don't Save for a loss that the dialog did not list", () => {
    const { guard, confirmQuit, setInput } = setup(MODIFIED_FILE);

    guard.requestQuit();
    setInput({ ...MODIFIED_FILE, unsavedPresetName: "Archive" });
    guard.discard();

    expect(confirmQuit).not.toHaveBeenCalled();
    expect(guard.store.getState().prompt).toMatchObject({
      kind: "quit",
      loss: { project: { fileName: "cut.qcproj" }, unsavedPreset: "Archive" },
    });
  });

  it("quits after a plain Quit when a listed loss went", () => {
    const { guard, confirmQuit, setInput } = setup(WITH_DRAFT);

    guard.requestQuit();
    setInput(createInput());
    guard.confirm();

    expect(confirmQuit).toHaveBeenCalledTimes(1);
  });

  it("does nothing on Don't Save of a plain dialog, which has no such button", () => {
    const { guard, confirmQuit } = setup(WITH_DRAFT);

    guard.requestQuit();
    const prompt = guard.store.getState().prompt;
    guard.discard();

    expect(confirmQuit).not.toHaveBeenCalled();
    expect(guard.store.getState().prompt).toBe(prompt);
  });

  it("ignores the dismissal of a prompt that a button replaced", () => {
    // Radix sends the dismissal after the button, with the prompt of the last render.
    const { guard, setInput } = setup(WITH_DRAFT);

    guard.requestQuit();
    const first = guard.store.getState().prompt ?? undefined;
    setInput({ ...WITH_DRAFT, queuedExports: 1 });
    guard.confirm();
    const second = guard.store.getState().prompt;
    guard.cancel(first);

    expect(second).not.toBeNull();
    expect(guard.store.getState().prompt).toBe(second);
    guard.cancel(second ?? undefined);
    expect(guard.store.getState().prompt).toBeNull();
  });
});

describe("the save prompt of Clear Timeline (ADR 072)", () => {
  it("shows the save form for a project with a file that is modified", () => {
    const { guard, clearTimeline } = setup(MODIFIED_FILE);

    guard.requestClear();

    expect(clearTimeline).not.toHaveBeenCalled();
    expect(guard.store.getState().prompt).toEqual({
      kind: "clear",
      change: { form: "save", fileName: "cut.qcproj", pendingIn: false },
    });
  });

  it("clears on Don't Save, and ends on Cancel", () => {
    const dontSave = setup(MODIFIED_FILE);
    dontSave.guard.requestClear();
    dontSave.guard.discard();
    expect(dontSave.clearTimeline).toHaveBeenCalledTimes(1);
    expect(dontSave.saveStep.save).not.toHaveBeenCalled();

    const cancel = setup(MODIFIED_FILE);
    cancel.guard.requestClear();
    cancel.guard.cancel();
    expect(cancel.clearTimeline).not.toHaveBeenCalled();
    expect(cancel.guard.store.getState().prompt).toBeNull();
  });

  it("saves on Save, and then clears with no second question", async () => {
    const { guard, clearTimeline, saveStep, setInput } = setup(MODIFIED_FILE);

    guard.requestClear();
    guard.confirm();
    expect(saveStep.save).toHaveBeenCalledExactlyOnceWith("save");
    expect(clearTimeline).not.toHaveBeenCalled();

    // The saved project has segments: the plain form would ask, and after Save it does not.
    setInput(SAVED_FILE);
    saveStep.pending[0]?.resolve(SAVED);
    await flush();

    expect(clearTimeline).toHaveBeenCalledTimes(1);
    expect(guard.store.getState().prompt).toBeNull();
  });

  it("shows the save form again while the project is still modified after the write", async () => {
    const { guard, clearTimeline, saveStep } = setup(MODIFIED_FILE);
    saveStep.answer(SAVED);

    guard.requestClear();
    guard.confirm();
    await flush();

    expect(clearTimeline).not.toHaveBeenCalled();
    expect(guard.store.getState().prompt).toMatchObject({
      kind: "clear",
      change: { form: "save" },
    });
  });

  it("ends when the user cancels the save dialog, and reports a save that failed", async () => {
    const canceled = setup(MODIFIED_FILE);
    canceled.saveStep.answer({ status: "canceled" });
    canceled.guard.requestClear();
    canceled.guard.confirm();
    await flush();
    expect(canceled.clearTimeline).not.toHaveBeenCalled();
    expect(canceled.reportSaveError).not.toHaveBeenCalled();

    const failed = setup(MODIFIED_FILE);
    failed.saveStep.answer({ status: "failed", error: SAVE_ERROR });
    failed.guard.requestClear();
    failed.guard.confirm();
    await flush();
    expect(failed.clearTimeline).not.toHaveBeenCalled();
    expect(failed.reportSaveError).toHaveBeenCalledExactlyOnceWith(SAVE_ERROR);
    // The flow ended, so a new Clear Timeline asks again.
    failed.guard.requestClear();
    expect(failed.guard.store.getState().prompt?.kind).toBe("clear");
  });

  it("waits for a save step that runs, and then decides", async () => {
    const { guard, clearTimeline, saveStep, setInput } = setup(MODIFIED_FILE);
    saveStep.run();

    guard.requestClear();
    expect(guard.store.getState().prompt).toBeNull();
    // The flow runs, so a second Clear Timeline and an import do nothing.
    guard.requestClear();
    await expect(guard.requestOpen("/videos/next.mp4")).resolves.toEqual([]);

    setInput(createInput());
    saveStep.finish();
    await flush();

    expect(clearTimeline).toHaveBeenCalledTimes(1);
  });

  it("waits after busy for the step that runs, and then clears", async () => {
    const { guard, clearTimeline, saveStep, setInput } = setup(MODIFIED_FILE);
    saveStep.answer({ status: "busy" });

    guard.requestClear();
    guard.confirm();
    setInput(SAVED_FILE);
    await flush();
    expect(saveStep.isRunning()).toBe(true);
    expect(clearTimeline).not.toHaveBeenCalled();

    saveStep.finish();
    await flush();
    expect(clearTimeline).toHaveBeenCalledTimes(1);
  });

  it("decides again after Save when the project closed during the write", async () => {
    // During the write the last clip goes and an Undo brings it back: the project has no file
    // now, and the sequence has segments that the file does not have.
    const { guard, clearTimeline, saveStep, setInput } = setup(MODIFIED_FILE);

    guard.requestClear();
    guard.confirm();
    setInput(WITH_SEGMENTS);
    saveStep.pending[0]?.resolve({
      status: "saved",
      path: "/p/cut.qcproj",
      bound: false,
    });
    await flush();

    expect(clearTimeline).not.toHaveBeenCalled();
    expect(guard.store.getState().prompt).toEqual({
      kind: "clear",
      change: { form: "plain", segments: 2, pendingIn: false },
    });
    // Clear of the plain form clears.
    guard.confirm();
    expect(clearTimeline).toHaveBeenCalledTimes(1);
  });

  it("clears after Save when nothing is left to ask, and with no segment", async () => {
    const { guard, clearTimeline, saveStep, setInput } = setup(MODIFIED_FILE);

    guard.requestClear();
    guard.confirm();
    setInput(createInput());
    saveStep.pending[0]?.resolve(SAVED);
    await flush();

    expect(clearTimeline).toHaveBeenCalledTimes(1);
  });

  it("reports a failed save of a flow that a quit dropped, and the quit does not hide it", async () => {
    const { guard, clearTimeline, saveStep, reportSaveError, setInput, confirmQuit } =
      setup(MODIFIED_FILE);

    guard.requestClear();
    guard.confirm();
    saveStep.run();
    guard.requestQuit();
    setInput(SAVED_FILE);
    saveStep.pending[0]?.resolve({ status: "failed", error: SAVE_ERROR });
    await flush();

    expect(reportSaveError).toHaveBeenCalledExactlyOnceWith(SAVE_ERROR);
    expect(clearTimeline).not.toHaveBeenCalled();
    saveStep.finish();
    await flush();
    expect(clearTimeline).not.toHaveBeenCalled();
    // The error came while the quit waited, so the quit ends with no quit and no prompt, and the
    // save error dialog shows. The user can quit again after it.
    expect(confirmQuit).not.toHaveBeenCalled();
    expect(guard.store.getState().prompt).toBeNull();
    guard.requestQuit();
    expect(confirmQuit).toHaveBeenCalledTimes(1);
  });

  it("quits after the wait when the step ended with no new save error", async () => {
    const { guard, confirmQuit, saveStep, setInput, showSaveError } = setup(SAVED_FILE);
    // An error of an earlier save still shows. It did not come during the wait.
    showSaveError(SAVE_ERROR);
    saveStep.run();

    guard.requestQuit();
    expect(confirmQuit).not.toHaveBeenCalled();
    setInput(SAVED_FILE);
    saveStep.finish();
    await flush();

    expect(confirmQuit).toHaveBeenCalledTimes(1);
  });

  it("ends the quit when a save that it waited for fails, as a Save of the menu", async () => {
    const { guard, confirmQuit, saveStep, showSaveError } = setup(SAVED_FILE);
    saveStep.run();

    guard.requestQuit();
    // The Save action reports its error, and then the step ends.
    showSaveError({ kind: "noClip" });
    saveStep.finish();
    await flush();

    expect(confirmQuit).not.toHaveBeenCalled();
    expect(guard.store.getState().prompt).toBeNull();
  });

  it("never clears after a quit dropped it, also when its save ends later", async () => {
    const { guard, clearTimeline, saveStep, setInput, confirmQuit } =
      setup(MODIFIED_FILE);

    guard.requestClear();
    guard.confirm();
    // The quit drops the flow that waits for its save. The quit waits for the save too.
    saveStep.run();
    guard.requestQuit();
    expect(guard.store.getState().prompt).toBeNull();

    setInput(SAVED_FILE);
    saveStep.pending[0]?.resolve(SAVED);
    saveStep.finish();
    await flush();

    expect(clearTimeline).not.toHaveBeenCalled();
    expect(confirmQuit).toHaveBeenCalledTimes(1);
  });

  it("does nothing on a request while a quit flow runs", () => {
    const { guard, clearTimeline } = setup(MODIFIED_FILE);

    guard.requestQuit();
    guard.requestClear();

    expect(guard.store.getState().prompt?.kind).toBe("quit");
    expect(clearTimeline).not.toHaveBeenCalled();
  });
});

describe("the speech recognition in the quit guard (ADR 110)", () => {
  it("reads the recognition that runs, also behind the editor, and not one that ends after a cancel", () => {
    const job = {
      job: 3,
      engine: "funAsrNano",
      language: "en",
      duration: "00:00:10",
      before: { kind: "idle" },
    } as const;
    try {
      recognizeSpeechDialogStore.setState({
        open: false,
        phase: {
          ...job,
          kind: "running",
          audioKey: "a",
          replacesChanges: false,
          preparing: null,
          progress: null,
        },
      });
      expect(readQuitGuardInput().recognitionJob).toBe(3);
      recognizeSpeechDialogStore.setState({
        phase: { ...job, kind: "canceling", cause: "user" },
      });
      expect(readQuitGuardInput().recognitionJob).toBeNull();
    } finally {
      recognizeSpeechDialogStore.setState({ phase: { kind: "idle" } });
    }
  });
});

describe("the queued exports in the quit guard", () => {
  function createQueue(state: Partial<QuitGuardQueueState> = {}) {
    return createStore<QuitGuardQueueState>()(() => ({
      waiting: [],
      removing: [],
      enqueuing: 0,
      ...state,
    }));
  }

  it("reads the waiting runs and the submissions for the queue of the injected store", () => {
    const queue = createQueue({ waiting: ["run-2", "run-3"], enqueuing: 1 });
    expect(readQuitGuardInput(queue).queuedExports).toBe(3);
  });

  it("does not count a waiting run that the user removes", () => {
    const queue = createQueue({ waiting: ["run-2", "run-3"], removing: ["run-3"] });
    expect(readQuitGuardInput(queue).queuedExports).toBe(1);
  });

  it("reads the production queue store by default", () => {
    // The production store has no injected client, so the test writes its public state.
    exportQueueStore.setState({ waiting: ["run-2"], enqueuing: 1 });
    try {
      expect(readQuitGuardInput().queuedExports).toBe(2);
    } finally {
      exportQueueStore.setState({ waiting: [], enqueuing: 0 });
    }
    expect(readQuitGuardInput().queuedExports).toBe(0);
  });

  it("asks before a quit while exports wait, and quits at once when none wait", () => {
    const queue = createQueue({ waiting: ["run-2"] });
    const confirmQuit = vi.fn(() => Promise.resolve());
    const guard = createQuitGuard({
      queueStore: queue,
      confirmQuit,
      focusWindow: () => {},
    });

    // The close button of the window and an exit request both call `requestQuit`.
    guard.requestQuit();
    expect(confirmQuit).not.toHaveBeenCalled();
    expect(guard.store.getState().prompt).toMatchObject({
      kind: "quit",
      loss: { queuedExports: 1 },
    });
    guard.cancel();

    // A submission for the queue that has no answer counts too.
    queue.setState({ waiting: [], enqueuing: 1 });
    guard.requestQuit();
    expect(guard.store.getState().prompt).toMatchObject({
      kind: "quit",
      loss: { queuedExports: 1 },
    });
    guard.cancel();

    queue.setState({ enqueuing: 0 });
    guard.requestQuit();
    expect(guard.store.getState().prompt).toBeNull();
    expect(confirmQuit).toHaveBeenCalledTimes(1);
  });
});

describe("the quit prompt with the real export stores", () => {
  function request(outputPath: string): ExportRequest {
    return {
      sources: [{ id: "source", path: "/media/source.mp4" }],
      outputPath,
      pieces: [{ sourceId: "source", inPts: "0" as Pts, outPts: "1000" as Pts }],
      segmentCount: 1,
      preset: createPresetDraft("mp4-h264", "Test preset"),
      streams: "videoAndAudio",
      audioMode: "encode",
    };
  }

  /** A real export store and queue store whose `start_export` answers when the test says. */
  function setupStores() {
    const answers: Array<(submission: ExportSubmission) => void> = [];
    const start = vi.fn(
      () =>
        new Promise<ExportSubmission>((resolve) => {
          answers.push(resolve);
        }),
    );
    const subscribe = () => Promise.resolve(() => {});
    const cancel = () => Promise.resolve(true);
    const store = createExportStore({
      subscribeExportProgress: subscribe,
      startExport: start,
      cancelExport: cancel,
    });
    const queue = createExportQueueStore({
      exportStore: store,
      startExport: start,
      cancelExport: cancel,
      subscribeExportProgress: subscribe,
    });
    const guard = createQuitGuard({
      readInput: () => {
        const { status, tracking } = store.getState();
        return createInput({
          exportStatus: status,
          exportTracking: tracking,
          queuedExports: countQueuedExports(queue.getState()),
        });
      },
      confirmQuit: () => Promise.resolve(),
      focusWindow: () => {},
    });
    return { start, answers, queue, guard };
  }

  function promptLines(guard: ReturnType<typeof createQuitGuard>): string[] {
    const prompt = guard.store.getState().prompt;
    return prompt?.kind === "quit"
      ? presentQuitPrompt(prompt.loss).lines.map((line) => line.key)
      : [];
  }

  it("names only the live export while a direct start waits for its answer", async () => {
    const { start, answers, queue, guard } = setupStores();
    const starting = queue.getState().submit(request("/out/a.mp4"));
    await vi.waitFor(() => {
      expect(start).toHaveBeenCalledTimes(1);
    });
    expect(queue.getState()).toMatchObject({ submitting: 1, enqueuing: 0 });

    guard.requestQuit();
    expect(promptLines(guard)).toEqual(["quitGuard.loss.export"]);
    guard.cancel();

    answers[0]?.({ runId: "run-1", queued: false });
    await starting;
  });

  it("names the queued export while a submission for the queue waits for its answer", async () => {
    const { start, answers, queue, guard } = setupStores();
    const starting = queue.getState().submit(request("/out/a.mp4"));
    await vi.waitFor(() => {
      expect(start).toHaveBeenCalledTimes(1);
    });
    answers[0]?.({ runId: "run-1", queued: false });
    await starting;

    const queuing = queue.getState().submit(request("/out/b.mp4"));
    await vi.waitFor(() => {
      expect(start).toHaveBeenCalledTimes(2);
    });
    expect(queue.getState()).toMatchObject({ submitting: 1, enqueuing: 1 });

    guard.requestQuit();
    expect(promptLines(guard)).toEqual([
      "quitGuard.loss.export",
      "quitGuard.loss.queued",
    ]);
    guard.cancel();

    answers[1]?.({ runId: "run-2", queued: true });
    await queuing;
    expect(queue.getState()).toMatchObject({
      submitting: 0,
      enqueuing: 0,
      waiting: ["run-2"],
    });
  });
});

/** The loss of an open that shows its save prompt, with no changes of subtitles. */
const PROJECT_LOSS: DropContentLoss = {
  workToLose: true,
  subtitles: NO_UNEXPORTED_SUBTITLES,
};

type Ask = (loss: DropContentLoss) => Promise<DropContentAnswer>;

/**
 * A fake open step. `open` holds its answer until the test settles it, and the step counts as
 * opening until then. `ask` calls the prompt that the guard gave to the factory.
 */
function createOpenStepFake() {
  let ask: Ask = () => Promise.resolve("cancel");
  let opening = false;
  const results: Held<OpenProjectResult>[] = [];
  const restores: Held<RestoreProjectResult>[] = [];
  const step: ProjectOpenStep = {
    store: createOpenProjectStore(),
    open: vi.fn((_path: string, _options?: OpenProjectOptions) => {
      opening = true;
      const answer = held<OpenProjectResult>();
      results.push(answer);
      return answer.promise.finally(() => {
        opening = false;
      });
    }),
    restore: vi.fn((_entry: RestoreEntry, _options?: RestoreProjectOptions) => {
      opening = true;
      const answer = held<RestoreProjectResult>();
      restores.push(answer);
      return answer.promise.finally(() => {
        opening = false;
      });
    }),
    continueAutosave: vi.fn(() => false),
    openSavedFile: vi.fn(() => false),
    locate: vi.fn(() => Promise.resolve(false)),
    locateFile: vi.fn(() => Promise.resolve(false)),
    confirm: vi.fn(() => false),
    cancel: vi.fn(() => {
      opening = false;
    }),
    isOpening: () => opening,
  };
  return {
    step,
    createOpenStep: (next: Ask) => {
      ask = next;
      return step;
    },
    ask: (loss: DropContentLoss = PROJECT_LOSS) => ask(loss),
    results,
    restores,
  };
}

describe("requestOpen with a project file (ADR 072, One Open action)", () => {
  it("opens one project file with the open step, and imports nothing", async () => {
    const open = createOpenStepFake();
    const { guard, importPaths } = setup(WITH_SEGMENTS, {
      createOpenStep: open.createOpenStep,
    });

    const request = guard.requestOpen(["/p/cut.qcproj"], 2);
    expect(open.step.open).toHaveBeenCalledWith("/p/cut.qcproj", {});
    expect(importPaths).not.toHaveBeenCalled();
    open.results[0]?.resolve({ status: "opened", path: "/p/cut.qcproj" });

    await expect(request).resolves.toEqual({ status: "opened", path: "/p/cut.qcproj" });
  });

  it("gives the guard the open step that it made", () => {
    const open = createOpenStepFake();
    const { guard } = setup(createInput(), { createOpenStep: open.createOpenStep });

    expect(guard.openStep).toBe(open.step);
  });

  it("opens nothing for a project file with a video, and reports projectNotAlone", async () => {
    const open = createOpenStepFake();
    const reportOpenError = vi.fn();
    const { guard, importPaths } = setup(createInput(), {
      createOpenStep: open.createOpenStep,
      reportOpenError,
    });

    await expect(guard.requestOpen(["/p/cut.qcproj", "/v/a.mp4"])).resolves.toEqual([]);

    expect(open.step.open).not.toHaveBeenCalled();
    expect(importPaths).not.toHaveBeenCalled();
    expect(reportOpenError).toHaveBeenCalledTimes(1);
    expect(reportOpenError.mock.calls[0]?.[0]).toMatchObject({
      code: "projectNotAlone",
    });
  });

  it("opens nothing for two project files", async () => {
    const open = createOpenStepFake();
    const reportOpenError = vi.fn();
    const { guard } = setup(createInput(), {
      createOpenStep: open.createOpenStep,
      reportOpenError,
    });

    await guard.requestOpen(["/p/a.qcproj", "/p/b.qcproj"]);

    expect(open.step.open).not.toHaveBeenCalled();
    expect(reportOpenError).toHaveBeenCalledTimes(1);
  });

  it("does not report the save error of a stopped open: the save step of the page did", async () => {
    // `createPageOpenStep` gives the open step a save step that reports a failed save itself,
    // so a second report here would show the error two times.
    const open = createOpenStepFake();
    const { guard, reportSaveError } = setup(WITH_SEGMENTS, {
      createOpenStep: open.createOpenStep,
    });

    const request = guard.requestOpen("/p/cut.qcproj");
    open.results[0]?.resolve({ status: "stopped", saveError: SAVE_ERROR });
    await request;

    expect(reportSaveError).not.toHaveBeenCalled();
  });

  it("shows nothing more for each other result", async () => {
    const open = createOpenStepFake();
    const { guard, reportSaveError } = setup(WITH_SEGMENTS, {
      createOpenStep: open.createOpenStep,
    });
    const results: OpenProjectResult[] = [
      { status: "stopped", saveError: null },
      { status: "canceled" },
      { status: "blocked" },
      { status: "failed", error: { kind: "entriesDiffer", entryIds: ["a", "b"] } },
    ];
    for (const [index, result] of results.entries()) {
      const request = guard.requestOpen("/p/cut.qcproj");
      open.results[index]?.resolve(result);
      await request;
    }

    expect(reportSaveError).not.toHaveBeenCalled();
    expect(guard.store.getState().prompt).toBeNull();
  });

  it("opens nothing while a prompt is open, or while a flow runs", async () => {
    const open = createOpenStepFake();
    const { guard } = setup(WITH_SEGMENTS, { createOpenStep: open.createOpenStep });

    guard.requestClear();
    await guard.requestOpen("/p/cut.qcproj");
    guard.cancel();
    guard.requestQuit();
    guard.confirm();
    await guard.requestOpen("/p/cut.qcproj");

    expect(open.step.open).not.toHaveBeenCalled();
  });
});

describe("the open of a project is a flow of the guard (ADR 072)", () => {
  it("takes no Clear Timeline, no import and no second open until the open ends", async () => {
    const open = createOpenStepFake();
    const { guard, importPaths, clearTimeline } = setup(WITH_SEGMENTS, {
      createOpenStep: open.createOpenStep,
    });

    const request = guard.requestOpen("/p/cut.qcproj");
    expect(guard.canOpen()).toBe(false);
    guard.requestClear();
    await guard.requestOpen("/v/a.mp4");
    await guard.requestOpen("/p/other.qcproj");

    expect(clearTimeline).not.toHaveBeenCalled();
    expect(importPaths).not.toHaveBeenCalled();
    expect(open.step.open).toHaveBeenCalledTimes(1);
    expect(guard.store.getState().prompt).toBeNull();

    open.results[0]?.resolve({ status: "canceled" });
    await request;
    expect(guard.canOpen()).toBe(true);
    guard.requestClear();
    expect(guard.store.getState().prompt?.kind).toBe("clear");
  });

  it("ends when the open fails or opens, as when it is canceled", async () => {
    const open = createOpenStepFake();
    const { guard } = setup(createInput(), { createOpenStep: open.createOpenStep });

    const first = guard.requestOpen("/p/cut.qcproj");
    open.results[0]?.resolve({ status: "opened", path: "/p/cut.qcproj" });
    await first;
    expect(guard.canOpen()).toBe(true);

    const second = guard.requestOpen("/p/cut.qcproj");
    open.results[1]?.resolve({
      status: "failed",
      error: { kind: "entriesDiffer", entryIds: ["a", "b"] },
    });
    await second;
    expect(guard.canOpen()).toBe(true);
  });
});

describe("canOpen", () => {
  it("is true while no prompt shows, no flow runs and the quit did not start", () => {
    const { guard } = setup(WITH_SEGMENTS);
    expect(guard.canOpen()).toBe(true);
  });

  it("is false while a prompt shows, while a flow waits, and after the quit started", () => {
    const shown = setup(WITH_SEGMENTS);
    shown.guard.requestClear();
    expect(shown.guard.canOpen()).toBe(false);

    const waiting = setup(WITH_SEGMENTS);
    waiting.saveStep.run();
    waiting.guard.requestQuit();
    expect(waiting.guard.store.getState().prompt).toBeNull();
    expect(waiting.guard.canOpen()).toBe(false);

    const quitting = setup(createInput());
    quitting.guard.requestQuit();
    expect(quitting.guard.canOpen()).toBe(false);
  });

  it("keeps the Open action from showing its file dialog while a quit waits for a save", async () => {
    const { guard, saveStep, importPaths } = setup(WITH_SEGMENTS);
    saveStep.run();
    guard.requestQuit();
    const openDialog = vi.fn().mockResolvedValue(["/v/a.mp4"]);

    await createOpenAction({
      canOpen: () => guard.canOpen(),
      requestOpen: (paths) => guard.requestOpen(paths),
      openDialog,
      filterName: () => "Open",
    })();

    expect(openDialog).not.toHaveBeenCalled();
    expect(importPaths).not.toHaveBeenCalled();
  });
});

describe("requestMedia (ADR 024, ADR 072)", () => {
  it("imports the videos at the end of the sequence", async () => {
    const { guard, importPaths } = setup(WITH_SEGMENTS);

    await expect(guard.requestMedia(["/v/a.mp4", "/v/b.mp4"])).resolves.toBe(
      IMPORT_RESULT,
    );

    // ADR 089: the export dialog does not match its added videos.
    expect(importPaths).toHaveBeenCalledWith(["/v/a.mp4", "/v/b.mp4"], null, null);
  });

  it("opens no project and imports nothing for a request with a project file", async () => {
    const open = createOpenStepFake();
    const reportOpenError = vi.fn();
    const { guard, importPaths } = setup(WITH_SEGMENTS, {
      createOpenStep: open.createOpenStep,
      reportOpenError,
    });

    await guard.requestMedia(["/p/cut.qcproj"]);
    await guard.requestMedia(["/v/a.mp4", "/p/CUT.QCPROJ"]);

    expect(open.step.open).not.toHaveBeenCalled();
    expect(importPaths).not.toHaveBeenCalled();
    expect(reportOpenError).toHaveBeenCalledTimes(2);
    expect(reportOpenError.mock.calls[0]?.[0]).toMatchObject({
      code: "projectNotAlone",
    });
  });

  it("imports nothing while a prompt is open", async () => {
    const { guard, importPaths } = setup(WITH_SEGMENTS);

    guard.requestClear();
    await guard.requestMedia(["/v/a.mp4"]);

    expect(importPaths).not.toHaveBeenCalled();
  });
});

describe("the message of a mixed request in the line of the imports (ADR 072)", () => {
  it("does not stop an import that runs: the clip joins, and the error shows after it", async () => {
    const slow = held<ImportMediaResult>();
    const media = createMediaStore({
      importMedia: (path) =>
        path === "/v/slow.mp4"
          ? slow.promise
          : Promise.reject(new ImportMediaError({ code: "pathNotFound" })),
    });
    const timeline = createTimelineStore();
    const { guard } = setup(createInput(), {
      importPaths: (paths, index) => importClips(paths, index, { media, timeline }),
      reportOpenError: (error) => {
        media.getState().reportError(error);
      },
    });

    const importing = guard.requestOpen(["/v/slow.mp4"]);
    const mixed = guard.requestOpen(["/p/cut.qcproj", "/v/a.mp4"]);
    await flush();
    expect(media.getState().error).toBeNull();

    slow.resolve(mediaAt("/v/slow.mp4"));
    await importing;
    expect(timeline.getState().clips).toHaveLength(1);
    expect(media.getState().error).toBeNull();

    await mixed;
    expect(timeline.getState().clips).toHaveLength(1);
    expect(media.getState().error?.code).toBe("projectNotAlone");
  });
});

describe("the save prompt of the open of a project (ADR 072)", () => {
  /** A guard whose open flow runs, over a fake open step. */
  function openRunning(input: QuitGuardInput) {
    const open = createOpenStepFake();
    const context = setup(input, { createOpenStep: open.createOpenStep });
    void context.guard.requestOpen("/p/other.qcproj");
    return { ...context, open };
  }

  it("shows the save form with the name of the file of the project", () => {
    const { guard, open } = openRunning(MODIFIED_FILE);

    void open.ask();

    expect(guard.store.getState().prompt).toEqual({
      kind: "open",
      project: { fileName: "cut.qcproj" },
      subtitles: NO_UNEXPORTED_SUBTITLES,
    });
  });

  it("says that a project with no file has no file", () => {
    const { guard, open } = openRunning(WITH_SEGMENTS);

    void open.ask();

    expect(guard.store.getState().prompt).toEqual({
      kind: "open",
      project: { fileName: null },
      subtitles: NO_UNEXPORTED_SUBTITLES,
    });
  });

  it("answers Cancel at once outside an open flow", async () => {
    const open = createOpenStepFake();
    const { guard } = setup(MODIFIED_FILE, { createOpenStep: open.createOpenStep });

    await expect(open.ask()).resolves.toBe("cancel");
    expect(guard.store.getState().prompt).toBeNull();
  });

  it("answers Save, and runs no save itself: the open step runs it", async () => {
    const { guard, saveStep, open } = openRunning(MODIFIED_FILE);

    const answer = open.ask();
    const shown = guard.store.getState().prompt ?? undefined;
    guard.confirm();
    // Radix sends a dismissal after the button. It changes nothing.
    guard.cancel(shown);

    await expect(answer).resolves.toBe("save");
    expect(saveStep.save).not.toHaveBeenCalled();
    expect(guard.store.getState().prompt).toBeNull();
    // The open flow goes on during the write.
    expect(guard.canOpen()).toBe(false);
  });

  it("answers Don't Save and Cancel", async () => {
    const { guard, open } = openRunning(MODIFIED_FILE);

    const first = open.ask();
    guard.discard();
    await expect(first).resolves.toBe("dontSave");

    const second = open.ask();
    guard.cancel();
    await expect(second).resolves.toBe("cancel");
    expect(guard.store.getState().prompt).toBeNull();
  });

  it("shows again after an answer, as when changes are left after the save", async () => {
    const { guard, open } = openRunning(MODIFIED_FILE);

    const first = open.ask();
    guard.confirm();
    await first;
    void open.ask();

    expect(guard.store.getState().prompt?.kind).toBe("open");
  });

  it("answers Cancel at once while another prompt shows", async () => {
    const open = createOpenStepFake();
    const { guard } = setup(MODIFIED_FILE, { createOpenStep: open.createOpenStep });

    guard.requestClear();
    const shown = guard.store.getState().prompt;

    await expect(open.ask()).resolves.toBe("cancel");
    expect(guard.store.getState().prompt).toBe(shown);
  });

  it("answers Cancel at once after the quit started", async () => {
    const open = createOpenStepFake();
    const { guard } = setup(createInput(), { createOpenStep: open.createOpenStep });

    guard.requestQuit();

    await expect(open.ask()).resolves.toBe("cancel");
    expect(guard.store.getState().prompt).toBeNull();
  });

  it("starts no import and no Clear Timeline while it shows", async () => {
    const { guard, importPaths, clearTimeline, open } = openRunning(MODIFIED_FILE);

    void open.ask();
    await guard.requestOpen("/v/a.mp4");
    guard.requestClear();

    expect(importPaths).not.toHaveBeenCalled();
    expect(clearTimeline).not.toHaveBeenCalled();
    expect(guard.store.getState().prompt?.kind).toBe("open");
  });
});

describe("a quit stops an open (ADR 072, The open of a project)", () => {
  it("cancels an open that is before step 8, and then tests the project", () => {
    const open = createOpenStepFake();
    const { guard, confirmQuit } = setup(createInput(), {
      createOpenStep: open.createOpenStep,
    });

    void guard.requestOpen("/p/cut.qcproj");
    guard.requestQuit();

    expect(open.step.cancel).toHaveBeenCalledTimes(1);
    // The reason tells a restore that a quit stopped it (ADR 073).
    expect(open.step.cancel).toHaveBeenCalledWith("quit");
    expect(confirmQuit).toHaveBeenCalledTimes(1);
  });

  it("does not cancel when no open runs", () => {
    const open = createOpenStepFake();
    const { guard } = setup(WITH_SEGMENTS, { createOpenStep: open.createOpenStep });

    guard.requestQuit();

    expect(open.step.cancel).not.toHaveBeenCalled();
    expect(guard.store.getState().prompt?.kind).toBe("quit");
  });

  it("drops the save prompt of an open, which answers Cancel, and shows the quit prompt", async () => {
    const open = createOpenStepFake();
    const { guard } = setup(MODIFIED_FILE, { createOpenStep: open.createOpenStep });

    void guard.requestOpen("/p/other.qcproj");
    const answer = open.ask();
    guard.requestQuit();

    await expect(answer).resolves.toBe("cancel");
    expect(open.step.cancel).toHaveBeenCalledTimes(1);
    expect(guard.store.getState().prompt).toEqual({
      kind: "quit",
      loss: decideQuit(MODIFIED_FILE, FAILS).loss,
    });
  });
});

describe("the open of a project with the real open step", () => {
  /** A guard over a real open step whose commands the test holds. */
  function realOpen(input: QuitGuardInput, changes: boolean) {
    const loading = held<LoadProjectResult>();
    const loadProject = vi.fn((_path: string) => loading.promise);
    const openSave = vi.fn(() => Promise.resolve(SAVED));
    let hasChanges = changes;
    const context = setup(input, {
      createOpenStep: (ask) =>
        createProjectOpenStep({
          saveStep: {
            save: openSave,
            whenIdle: () => Promise.resolve(),
            isRunning: () => false,
          },
          ask,
          isOtherDialogOpen: () => false,
          pickFile: () => Promise.resolve(null),
          staleExportOpenStep: () => undefined,
          workToLose: () => hasChanges,
          autosave: createOpenStepAutosaveFake().autosave,
          loadProject,
          runInImportLine: (task) => task(),
        }),
    });
    return {
      ...context,
      loadProject,
      openSave,
      setChanges: (next: boolean) => {
        hasChanges = next;
      },
    };
  }

  it("stops the open while it reads the file, closes the project dialog, and then asks", async () => {
    const { guard, loadProject } = realOpen(WITH_SEGMENTS, false);

    const request = guard.requestOpen("/p/cut.qcproj");
    await flush();
    expect(loadProject).toHaveBeenCalledWith("/p/cut.qcproj");
    expect(guard.openStep.store.getState().phase.kind).toBe("loading");

    guard.requestQuit();

    expect(guard.openStep.isOpening()).toBe(false);
    expect(guard.openStep.store.getState().phase.kind).toBe("idle");
    await expect(request).resolves.toEqual({ status: "canceled" });
    expect(guard.store.getState().prompt).toEqual({
      kind: "quit",
      loss: decideQuit(WITH_SEGMENTS, FAILS).loss,
    });
  });

  it("drops its save prompt on a quit, and the open reads no file", async () => {
    const { guard, loadProject, openSave } = realOpen(MODIFIED_FILE, true);

    const request = guard.requestOpen("/p/other.qcproj");
    await flush();
    expect(guard.store.getState().prompt).toEqual({
      kind: "open",
      project: { fileName: "cut.qcproj" },
      subtitles: NO_UNEXPORTED_SUBTITLES,
    });

    guard.requestQuit();
    await flush();

    await expect(request).resolves.toEqual({ status: "canceled" });
    expect(loadProject).not.toHaveBeenCalled();
    expect(openSave).not.toHaveBeenCalled();
    expect(guard.store.getState().prompt?.kind).toBe("quit");
  });

  it("saves on Save of its prompt, and then reads the project file", async () => {
    const context = realOpen(MODIFIED_FILE, true);
    const { guard, loadProject, openSave } = context;

    void guard.requestOpen("/p/other.qcproj");
    await flush();
    context.setChanges(false);
    guard.confirm();
    await flush();

    expect(openSave).toHaveBeenCalledWith("save");
    expect(loadProject).toHaveBeenCalledWith("/p/other.qcproj");
    expect(guard.store.getState().prompt).toBeNull();
    guard.openStep.cancel();
  });

  it("reads the project file after Don't Save, and stops after Cancel", async () => {
    const first = realOpen(MODIFIED_FILE, true);
    void first.guard.requestOpen("/p/other.qcproj");
    await flush();
    first.guard.discard();
    await flush();
    expect(first.loadProject).toHaveBeenCalledTimes(1);
    first.guard.openStep.cancel();

    const second = realOpen(MODIFIED_FILE, true);
    const request = second.guard.requestOpen("/p/other.qcproj");
    await flush();
    second.guard.cancel();
    await expect(request).resolves.toEqual({ status: "stopped", saveError: null });
    expect(second.loadProject).not.toHaveBeenCalled();
  });
});

/**
 * A save step whose write the test ends, as the real step: `save` starts one step, a second
 * request while it runs answers `busy`, and `whenIdle` waits for the promise that `save` gave, so
 * a reaction that the caller of `save` registered runs before the wait goes on.
 */
function createDeferredSaveStep() {
  let pending: Held<ProjectSaveResult> | null = null;
  let running: Promise<ProjectSaveResult> | null = null;
  const save = vi.fn((_mode: "save" | "saveAs"): Promise<ProjectSaveResult> => {
    if (running !== null) {
      return Promise.resolve({ status: "busy" });
    }
    const answer = held<ProjectSaveResult>();
    pending = answer;
    running = answer.promise.finally(() => {
      running = null;
    });
    return running;
  });
  return {
    save,
    isRunning: () => running !== null,
    whenIdle: async () => {
      while (running !== null) {
        await running.catch(() => undefined);
      }
    },
    /** Ends the write that runs with `result`. */
    finish: (result: ProjectSaveResult) => {
      pending?.resolve(result);
      pending = null;
    },
  };
}

describe("the open of a project with one save step for the guard and the open", () => {
  /**
   * A guard and a real open step over one deferred save step. The open step gets the save step
   * as the page gives it, which reports a failed save itself (`reportingSaveStep`).
   */
  function sharedSave(input: QuitGuardInput) {
    const saveStep = createDeferredSaveStep();
    const loading = held<LoadProjectResult>();
    const loadProject = vi.fn((_path: string) => loading.promise);
    let hasChanges = true;
    let report: (error: ProjectSaveError) => void = () => undefined;
    const context = setup(input, {
      saveStep,
      createOpenStep: (ask) =>
        createProjectOpenStep({
          saveStep: reportingSaveStep(saveStep, (error) => {
            report(error);
          }),
          ask,
          isOtherDialogOpen: () => false,
          pickFile: () => Promise.resolve(null),
          staleExportOpenStep: () => undefined,
          workToLose: () => hasChanges,
          autosave: createOpenStepAutosaveFake().autosave,
          loadProject,
          runInImportLine: (task) => task(),
        }),
    });
    report = context.reportSaveError;
    return {
      ...context,
      saveStep,
      loadProject,
      setChanges: (next: boolean) => {
        hasChanges = next;
      },
    };
  }

  it("takes no Clear Timeline during the write of Save, and the open goes on after it", async () => {
    const context = sharedSave(MODIFIED_FILE);
    const { guard, saveStep, loadProject, clearTimeline } = context;

    const request = guard.requestOpen("/p/other.qcproj");
    await flush();
    expect(guard.store.getState().prompt?.kind).toBe("open");
    guard.confirm();
    await flush();
    expect(saveStep.save).toHaveBeenCalledTimes(1);
    expect(saveStep.isRunning()).toBe(true);

    guard.requestClear();
    await guard.requestOpen("/v/a.mp4");
    expect(guard.store.getState().prompt).toBeNull();
    expect(clearTimeline).not.toHaveBeenCalled();

    context.setChanges(false);
    saveStep.finish(SAVED);
    await flush();

    expect(loadProject).toHaveBeenCalledWith("/p/other.qcproj");
    expect(guard.openStep.store.getState().phase.kind).toBe("loading");
    guard.openStep.cancel();
    await expect(request).resolves.toEqual({ status: "canceled" });
    expect(guard.canOpen()).toBe(true);
  });

  it("reports a failed write one time when a quit stopped the open during it, and does not quit", async () => {
    const { guard, saveStep, loadProject, confirmQuit, reportSaveError } =
      sharedSave(MODIFIED_FILE);

    const request = guard.requestOpen("/p/other.qcproj");
    await flush();
    guard.confirm();
    await flush();
    expect(saveStep.isRunning()).toBe(true);

    guard.requestQuit();
    await expect(request).resolves.toEqual({ status: "canceled" });
    expect(guard.store.getState().prompt).toBeNull();

    saveStep.finish({ status: "failed", error: SAVE_ERROR });
    await flush();

    expect(reportSaveError).toHaveBeenCalledTimes(1);
    expect(reportSaveError).toHaveBeenCalledWith(SAVE_ERROR);
    expect(confirmQuit).not.toHaveBeenCalled();
    expect(guard.store.getState().prompt).toBeNull();
    expect(loadProject).not.toHaveBeenCalled();
  });

  it("reports a failed write one time when the open stops on it", async () => {
    const { guard, saveStep, reportSaveError } = sharedSave(MODIFIED_FILE);

    const request = guard.requestOpen("/p/other.qcproj");
    await flush();
    guard.confirm();
    await flush();
    saveStep.finish({ status: "failed", error: SAVE_ERROR });

    await expect(request).resolves.toEqual({
      status: "stopped",
      saveError: SAVE_ERROR,
    });
    expect(reportSaveError).toHaveBeenCalledTimes(1);
  });
});

describe("the open of a project waits for a trim that waits to commit (ADR 030, ADR 072)", () => {
  it("starts the open step only after the trim settled", async () => {
    const open = createOpenStepFake();
    const trim = held<void>();
    const { guard } = setup(WITH_SEGMENTS, {
      createOpenStep: open.createOpenStep,
      waitForTrimCommit: () => trim.promise,
    });

    const request = guard.requestOpen("/p/cut.qcproj");
    await flush();
    expect(open.step.open).not.toHaveBeenCalled();
    // The wait is a part of the open flow.
    expect(guard.canOpen()).toBe(false);

    trim.resolve();
    await flush();
    expect(open.step.open).toHaveBeenCalledWith("/p/cut.qcproj", {});
    open.results[0]?.resolve({ status: "opened", path: "/p/cut.qcproj" });
    await expect(request).resolves.toEqual({ status: "opened", path: "/p/cut.qcproj" });
  });

  it("starts the open step in the same call while no trim waits", () => {
    const open = createOpenStepFake();
    const { guard } = setup(WITH_SEGMENTS, {
      createOpenStep: open.createOpenStep,
      waitForTrimCommit: () => null,
    });

    void guard.requestOpen("/p/cut.qcproj");

    expect(open.step.open).toHaveBeenCalledTimes(1);
  });

  it("stops the open on a quit during the wait, and the open step never starts", async () => {
    const open = createOpenStepFake();
    const trim = held<void>();
    const { guard } = setup(WITH_SEGMENTS, {
      createOpenStep: open.createOpenStep,
      waitForTrimCommit: () => trim.promise,
    });

    const request = guard.requestOpen("/p/cut.qcproj");
    guard.requestQuit();
    // The quit waits for the same trim before it reads the losses (ADR 089).
    expect(guard.store.getState().prompt).toBeNull();

    trim.resolve();
    await expect(request).resolves.toEqual({ status: "canceled" });
    await flush();
    expect(guard.store.getState().prompt?.kind).toBe("quit");
    expect(open.step.open).not.toHaveBeenCalled();
    expect(guard.store.getState().prompt?.kind).toBe("quit");
  });
});

describe("the quit and the autosave (ADR 089)", () => {
  it("gives confirm_quit the token and the entries to discard, holds the autosave at the call, and closes it after", async () => {
    let heldAtCall: number | null = null;
    let suspendCalls = (): number => 0;
    const confirmQuit = vi.fn((_token: string | null, _discard: readonly string[]) => {
      // The hold comes first: no command can go out between the last read and the call.
      heldAtCall = suspendCalls();
      return Promise.resolve();
    });
    const { guard, autosaveFake } = setup(createInput(), { confirmQuit });
    suspendCalls = () => autosaveFake.autosave.suspend.mock.calls.length;

    guard.requestQuit();

    expect(confirmQuit).toHaveBeenCalledWith("9", [TO_REMOVE]);
    expect(autosaveFake.autosave.quitDiscardList).toHaveBeenCalledWith(false);
    expect(heldAtCall).toBe(1);
    await flush();
    expect(autosaveFake.autosave.close).toHaveBeenCalledTimes(1);
    expect(autosaveFake.resume).not.toHaveBeenCalled();
  });

  it("gives confirm_quit null when the autosave has no token", () => {
    const { guard, confirmQuit, autosaveFake } = setup(createInput());
    autosaveFake.autosave.token.mockReturnValue(null);

    guard.requestQuit();

    expect(confirmQuit).toHaveBeenCalledWith(null, [TO_REMOVE]);
  });

  it("lets the autosave work again when confirm_quit fails", async () => {
    const { guard, autosaveFake } = setup(createInput(), {
      confirmQuit: () => Promise.reject(new Error("no shell")),
    });

    guard.requestQuit();
    await flush();

    expect(autosaveFake.resume).toHaveBeenCalledTimes(1);
    expect(autosaveFake.autosave.close).not.toHaveBeenCalled();
    expect(guard.canOpen()).toBe(true);
  });

  it("quits with no prompt for a project with no file whose autosave holds the work", () => {
    const { guard, confirmQuit, autosaveFake } = setup(WITH_SEGMENTS);
    autosaveFake.setHolds(true);

    guard.requestQuit();

    expect(guard.store.getState().prompt).toBeNull();
    expect(autosaveFake.testCalls).toHaveBeenCalledTimes(1);
    // No "Don't Save" in this flow: the entry of the project stays for a later start.
    expect(autosaveFake.autosave.quitDiscardList).toHaveBeenCalledWith(false);
    expect(confirmQuit).toHaveBeenCalledWith("9", [TO_REMOVE]);
  });

  it("asks for a project with no file when the autosave test fails, and says so", () => {
    const { guard, confirmQuit } = setup(WITH_SEGMENTS);

    guard.requestQuit();

    expect(confirmQuit).not.toHaveBeenCalled();
    const prompt = guard.store.getState().prompt;
    expect(prompt).toEqual({
      kind: "quit",
      loss: decideQuit(WITH_SEGMENTS, FAILS).loss,
    });
    if (prompt?.kind !== "quit") {
      throw new Error("no quit prompt");
    }
    expect(prompt.loss.project?.cause).toBe("notAutosaved");
    expect(presentQuitPrompt(prompt.loss).lines).toEqual([
      { key: "quitGuard.project.noFile" },
      { key: "quitGuard.project.notAutosaved" },
    ]);
  });

  it("asks for a file that is modified also when the autosave holds the work", () => {
    const { guard, confirmQuit, autosaveFake } = setup(MODIFIED_FILE);
    autosaveFake.setHolds(true);

    guard.requestQuit();

    expect(confirmQuit).not.toHaveBeenCalled();
    expect(guard.store.getState().prompt).toEqual({
      kind: "quit",
      loss: decideQuit(MODIFIED_FILE, FAILS).loss,
    });
  });

  it("does not name a pending In point, and quits at once for it", () => {
    const { guard, confirmQuit } = setup(
      createInput({ timeline: { segmentCount: 0, hasPendingIn: true } }),
    );

    guard.requestQuit();

    expect(guard.store.getState().prompt).toBeNull();
    expect(confirmQuit).toHaveBeenCalledTimes(1);
  });

  it("names the entry of the project in discardAutosaves after Don't Save that still holds", () => {
    const { guard, confirmQuit, autosaveFake } = setup(WITH_SEGMENTS);

    guard.requestQuit();
    guard.discard();

    expect(autosaveFake.autosave.quitDiscardList).toHaveBeenCalledWith(true);
    expect(confirmQuit).toHaveBeenCalledWith("9", [TO_REMOVE, PROJECT_ENTRY]);
  });

  it("asks again after Don't Save when the content changed after the prompt showed", () => {
    const { guard, confirmQuit, setInput } = setup(WITH_SEGMENTS);
    guard.requestQuit();
    expect(guard.store.getState().prompt?.kind).toBe("quit");

    // An edit lands while the prompt shows, for example a trim that committed.
    const changed = withContent(WITH_SEGMENTS, "content-1");
    setInput(changed);
    guard.discard();

    expect(confirmQuit).not.toHaveBeenCalled();
    expect(guard.store.getState().prompt).toEqual({
      kind: "quit",
      loss: decideQuit(changed, FAILS).loss,
    });

    // "Don't Save" for the content that shows now holds, and the quit names the entry.
    guard.discard();
    expect(confirmQuit).toHaveBeenCalledWith("9", [TO_REMOVE, PROJECT_ENTRY]);
  });

  it("does not name the entry of the project after Save, which lists no project", async () => {
    const { guard, confirmQuit, autosaveFake, saveStep, setInput } =
      setup(MODIFIED_FILE);
    guard.requestQuit();
    saveStep.answer(SAVED);
    setInput(SAVED_FILE);

    guard.confirm();
    await flush();

    expect(autosaveFake.autosave.quitDiscardList).toHaveBeenCalledWith(false);
    expect(confirmQuit).toHaveBeenCalledWith("9", [TO_REMOVE]);
  });

  it("quits in the same step as the end of the autosave test", async () => {
    const { guard, confirmQuit, autosaveFake } = setup(createInput());
    autosaveFake.deferTests();

    guard.requestQuit();

    expect(confirmQuit).not.toHaveBeenCalled();
    // The test is a part of the quit flow.
    expect(guard.canOpen()).toBe(false);
    guard.requestQuit();
    expect(autosaveFake.testCalls).toHaveBeenCalledTimes(1);

    autosaveFake.tests[0]?.resolve();
    await flush();
    expect(confirmQuit).toHaveBeenCalledTimes(1);
    expect(autosaveFake.autosave.suspend).toHaveBeenCalledTimes(1);
  });

  it("shows the prompt for a loss that came during the test, and tests again on its confirm", async () => {
    const { guard, confirmQuit, autosaveFake, setInput } = setup(createInput());
    autosaveFake.deferTests();

    guard.requestQuit();
    setInput(WITH_DRAFT);
    autosaveFake.tests[0]?.resolve();
    await flush();

    expect(confirmQuit).not.toHaveBeenCalled();
    expect(guard.store.getState().prompt?.kind).toBe("quit");

    // The confirm reads the losses again, with a new test.
    guard.confirm();
    expect(confirmQuit).not.toHaveBeenCalled();
    autosaveFake.tests[1]?.resolve();
    await flush();
    expect(confirmQuit).toHaveBeenCalledTimes(1);
  });
});

describe("the quit and a trim that waits for its result (ADR 089)", () => {
  it("brings the window forward, waits for the trim, and then tests and quits", async () => {
    const trim = held<void>();
    const focusWindow = vi.fn();
    const { guard, confirmQuit, autosaveFake } = setup(WITH_SEGMENTS, {
      focusWindow,
      waitForTrimCommit: () => trim.promise,
    });
    autosaveFake.setHolds(true);

    guard.requestQuit();

    // The window comes forward before the wait, so the trim gets its frame.
    expect(focusWindow).toHaveBeenCalledTimes(1);
    expect(autosaveFake.testCalls).not.toHaveBeenCalled();
    expect(confirmQuit).not.toHaveBeenCalled();
    expect(guard.canOpen()).toBe(false);

    trim.resolve();
    await flush();
    expect(autosaveFake.testCalls).toHaveBeenCalledTimes(1);
    expect(confirmQuit).toHaveBeenCalledWith("9", [TO_REMOVE]);
  });

  it("makes the project a loss when the trim still waits after 2 s, and names the trim", async () => {
    vi.useFakeTimers();
    try {
      const trim = held<void>();
      const { guard, confirmQuit, autosaveFake } = setup(WITH_SEGMENTS, {
        waitForTrimCommit: () => trim.promise,
      });
      // The autosave holds the work, but the trim that waits is not in it.
      autosaveFake.setHolds(true);

      guard.requestQuit();
      await vi.advanceTimersByTimeAsync(QUIT_TRIM_WAIT_MS - 1);
      expect(guard.store.getState().prompt).toBeNull();
      expect(confirmQuit).not.toHaveBeenCalled();

      await vi.advanceTimersByTimeAsync(1);
      const prompt = guard.store.getState().prompt;
      expect(prompt).toEqual({
        kind: "quit",
        loss: decideQuit(WITH_SEGMENTS, {
          holds: false,
          trimWaits: true,
          trimReleases: 0,
        }).loss,
      });
      if (prompt?.kind !== "quit") {
        throw new Error("no quit prompt");
      }
      expect(presentQuitPrompt(prompt.loss).lines).toEqual([
        { key: "quitGuard.project.noFile" },
        { key: "quitGuard.project.trimWaits" },
      ]);
      // The read gave the loss with no autosave test.
      expect(autosaveFake.testCalls).not.toHaveBeenCalled();
      expect(QUIT_TRIM_WAIT_MS).toBe(2000);
    } finally {
      vi.useRealTimers();
    }
  });

  it("quits on Quit of the prompt of a trim that waits, as the user accepted the loss", async () => {
    vi.useFakeTimers();
    try {
      const trim = held<void>();
      const { guard, confirmQuit } = setup(WITH_SEGMENTS, {
        waitForTrimCommit: () => trim.promise,
      });

      guard.requestQuit();
      await vi.advanceTimersByTimeAsync(QUIT_TRIM_WAIT_MS);
      expect(guard.store.getState().prompt?.kind).toBe("quit");

      // The next read waits for the trim again, and the listed project covers its loss.
      guard.discard();
      await vi.advanceTimersByTimeAsync(QUIT_TRIM_WAIT_MS);
      expect(confirmQuit).toHaveBeenCalledWith("9", [TO_REMOVE, PROJECT_ENTRY]);
    } finally {
      vi.useRealTimers();
    }
  });

  it("asks again for a trim released after Don't Save, which then does not end in time", async () => {
    // The order of the review: the quit of a modified project, Don't Save, a trim released while
    // the next autosave test waits for a slow write, and a trim that then does not end in time.
    // The identity and the content did not change yet, but the save prompt did not list the
    // trim, so the answer does not cover it.
    vi.useFakeTimers();
    try {
      let trimming = false;
      const trim = held<void>();
      const { guard, confirmQuit, autosaveFake, releaseTrim } = setup(MODIFIED_FILE, {
        waitForTrimCommit: () => (trimming ? trim.promise : null),
        isTrimWaiting: () => trimming,
      });
      autosaveFake.deferTests();

      guard.requestQuit();
      autosaveFake.tests[0]?.resolve();
      await vi.advanceTimersByTimeAsync(0);
      expect(guard.store.getState().prompt).toEqual({
        kind: "quit",
        loss: decideQuit(MODIFIED_FILE, FAILS).loss,
      });

      guard.discard();
      await vi.advanceTimersByTimeAsync(0);
      expect(autosaveFake.testCalls).toHaveBeenCalledTimes(2);
      // The trim is released while the test waits.
      trimming = true;
      releaseTrim();
      autosaveFake.tests[1]?.resolve();
      await vi.advanceTimersByTimeAsync(0);
      // The read that would quit sees the trim, and reads again.
      expect(confirmQuit).not.toHaveBeenCalled();
      expect(guard.store.getState().prompt).toBeNull();

      await vi.advanceTimersByTimeAsync(QUIT_TRIM_WAIT_MS);
      expect(confirmQuit).not.toHaveBeenCalled();
      const prompt = guard.store.getState().prompt;
      expect(prompt).toEqual({
        kind: "quit",
        loss: decideQuit(MODIFIED_FILE, {
          holds: false,
          trimWaits: true,
          trimReleases: 1,
        }).loss,
      });
      if (prompt?.kind !== "quit") {
        throw new Error("no quit prompt");
      }
      expect(presentQuitPrompt(prompt.loss).lines).toEqual([
        { key: "quitGuard.project.file", values: { name: "cut.qcproj" } },
        { key: "quitGuard.project.trimWaits" },
      ]);

      // Don't Save of this prompt covers the same trim when it still waits.
      guard.discard();
      await vi.advanceTimersByTimeAsync(QUIT_TRIM_WAIT_MS);
      expect(confirmQuit).toHaveBeenCalledWith("9", [TO_REMOVE, PROJECT_ENTRY]);
    } finally {
      vi.useRealTimers();
    }
  });

  it("asks again when another trim was released after the prompt of a trim that waits", async () => {
    vi.useFakeTimers();
    try {
      const trim = held<void>();
      const { guard, confirmQuit, releaseTrim } = setup(WITH_SEGMENTS, {
        waitForTrimCommit: () => trim.promise,
      });
      releaseTrim();

      guard.requestQuit();
      await vi.advanceTimersByTimeAsync(QUIT_TRIM_WAIT_MS);
      expect(guard.store.getState().prompt?.kind).toBe("quit");

      // A second trim is released after the prompt showed, and it does not end in time.
      guard.discard();
      releaseTrim();
      await vi.advanceTimersByTimeAsync(QUIT_TRIM_WAIT_MS);
      expect(confirmQuit).not.toHaveBeenCalled();
      expect(guard.store.getState().prompt).toEqual({
        kind: "quit",
        loss: decideQuit(WITH_SEGMENTS, {
          holds: false,
          trimWaits: true,
          trimReleases: 2,
        }).loss,
      });
    } finally {
      vi.useRealTimers();
    }
  });

  it("reads again when a trim started to wait during the test, and quits after it", async () => {
    let trimming = false;
    const trim = held<void>();
    const { guard, confirmQuit, autosaveFake } = setup(createInput(), {
      waitForTrimCommit: () => (trimming ? trim.promise : null),
      isTrimWaiting: () => trimming,
    });
    autosaveFake.deferTests();

    guard.requestQuit();
    // A trim is released during the test.
    trimming = true;
    autosaveFake.tests[0]?.resolve();
    await flush();
    expect(confirmQuit).not.toHaveBeenCalled();
    expect(autosaveFake.testCalls).toHaveBeenCalledTimes(1);

    trimming = false;
    trim.resolve();
    await flush();
    expect(autosaveFake.testCalls).toHaveBeenCalledTimes(2);
    autosaveFake.tests[1]?.resolve();
    await flush();
    expect(confirmQuit).toHaveBeenCalledTimes(1);
  });
});

describe("the quit and a save during its waits (ADR 089)", () => {
  it("waits for a save that started during the test, and then reads again", async () => {
    const { guard, confirmQuit, autosaveFake, saveStep } = setup(createInput());
    autosaveFake.deferTests();

    guard.requestQuit();
    saveStep.run();
    autosaveFake.tests[0]?.resolve();
    await flush();
    expect(confirmQuit).not.toHaveBeenCalled();
    expect(autosaveFake.testCalls).toHaveBeenCalledTimes(1);

    saveStep.finish();
    await flush();
    expect(autosaveFake.testCalls).toHaveBeenCalledTimes(2);
    autosaveFake.tests[1]?.resolve();
    await flush();
    expect(confirmQuit).toHaveBeenCalledTimes(1);
  });

  it("waits for a save that started during the wait for a trim", async () => {
    vi.useFakeTimers();
    try {
      const trim = held<void>();
      const { guard, confirmQuit, autosaveFake, saveStep } = setup(createInput(), {
        waitForTrimCommit: () => trim.promise,
      });

      guard.requestQuit();
      saveStep.run();
      trim.resolve();
      await vi.advanceTimersByTimeAsync(0);
      expect(autosaveFake.testCalls).not.toHaveBeenCalled();
      expect(confirmQuit).not.toHaveBeenCalled();

      saveStep.finish();
      await vi.advanceTimersByTimeAsync(0);
      expect(autosaveFake.testCalls).toHaveBeenCalledTimes(1);
      expect(confirmQuit).toHaveBeenCalledTimes(1);
    } finally {
      vi.useRealTimers();
    }
  });

  it("ends the quit when a save failed during the test, as a Save of the menu", async () => {
    const { guard, confirmQuit, autosaveFake, saveStep, showSaveError } =
      setup(createInput());
    autosaveFake.deferTests();

    guard.requestQuit();
    // A save of the menu runs, fails, and reports its error during the test.
    saveStep.run();
    showSaveError(SAVE_ERROR);
    saveStep.finish();
    autosaveFake.tests[0]?.resolve();
    await flush();

    expect(confirmQuit).not.toHaveBeenCalled();
    expect(guard.store.getState().prompt).toBeNull();
    expect(guard.canOpen()).toBe(true);
  });

  it("ends the quit when a save failed during the wait for a trim", async () => {
    const trim = held<void>();
    const { guard, confirmQuit, autosaveFake, showSaveError } = setup(createInput(), {
      waitForTrimCommit: () => trim.promise,
    });

    guard.requestQuit();
    showSaveError(SAVE_ERROR);
    trim.resolve();
    await flush();

    expect(autosaveFake.testCalls).not.toHaveBeenCalled();
    expect(confirmQuit).not.toHaveBeenCalled();
    expect(guard.canOpen()).toBe(true);
  });
});

describe("bringWindowForward", () => {
  it("restores the window, and then gives it the focus", async () => {
    const calls: string[] = [];
    await bringWindowForward({
      unminimize: () => {
        calls.push("unminimize");
        return Promise.resolve();
      },
      setFocus: () => {
        calls.push("setFocus");
        return Promise.resolve();
      },
    });
    expect(calls).toEqual(["unminimize", "setFocus"]);
  });

  it("gives the focus after a restore that failed, and ends with no error", async () => {
    const calls: string[] = [];
    await expect(
      bringWindowForward({
        unminimize: () => {
          calls.push("unminimize");
          return Promise.reject(new Error("not allowed"));
        },
        setFocus: () => {
          calls.push("setFocus");
          throw new Error("no window");
        },
      }),
    ).resolves.toBeUndefined();
    expect(calls).toEqual(["unminimize", "setFocus"]);
  });

  it("gives the focus only after the restore ended", async () => {
    const calls: string[] = [];
    const restore = held<void>();
    const done = bringWindowForward({
      unminimize: () => {
        calls.push("unminimize");
        return restore.promise;
      },
      setFocus: () => {
        calls.push("setFocus");
        return Promise.resolve();
      },
    });
    await flush();
    expect(calls).toEqual(["unminimize"]);
    restore.resolve();
    await done;
    expect(calls).toEqual(["unminimize", "setFocus"]);
  });
});

describe("the answer Don't Save through later dialogs of the quit (ADR 089)", () => {
  /** The session of WITH_SEGMENTS with a preset draft that the Settings window reported. */
  const WITH_SEGMENTS_AND_DRAFT: QuitGuardInput = {
    ...WITH_SEGMENTS,
    unsavedPresetName: "Archive",
  };

  /**
   * The quit up to the plain dialog of the order of the review: the first autosave test fails,
   * the save prompt shows, a preset draft comes, the user chooses Don't Save, the next test holds
   * the work, and the new preset loss gives the plain dialog.
   */
  function toPlainDialog() {
    const context = setup(WITH_SEGMENTS);
    const { guard, autosaveFake, setInput } = context;
    guard.requestQuit();
    expect(guard.store.getState().prompt).toEqual({
      kind: "quit",
      loss: decideQuit(WITH_SEGMENTS, FAILS).loss,
    });
    setInput(WITH_SEGMENTS_AND_DRAFT);
    autosaveFake.setHolds(true);
    guard.discard();
    expect(guard.store.getState().prompt).toEqual({
      kind: "quit",
      loss: {
        project: null,
        subtitles: NO_UNEXPORTED_SUBTITLES,
        exportActive: false,
        queuedExports: 0,
        recognitionJob: null,
        unsavedPreset: "Archive",
      },
    });
    expect(context.confirmQuit).not.toHaveBeenCalled();
    return context;
  }

  it("keeps Don't Save through Quit of a plain dialog, and names the entry of the project", () => {
    const { guard, confirmQuit, autosaveFake } = toPlainDialog();

    guard.confirm();

    expect(autosaveFake.autosave.quitDiscardList).toHaveBeenLastCalledWith(true);
    expect(confirmQuit).toHaveBeenCalledWith("9", [TO_REMOVE, PROJECT_ENTRY]);
  });

  it("covers the project of Don't Save when the next test fails again", () => {
    const { guard, confirmQuit, autosaveFake } = toPlainDialog();
    autosaveFake.setHolds(false);

    guard.confirm();

    expect(guard.store.getState().prompt).toBeNull();
    expect(confirmQuit).toHaveBeenCalledWith("9", [TO_REMOVE, PROJECT_ENTRY]);
  });

  it("ends the answer when the content changed after the save prompt", () => {
    const held = toPlainDialog();
    held.setInput(withContent(WITH_SEGMENTS_AND_DRAFT, "content-1"));

    // The autosave holds the new content: the quit goes on, and the entry of the project stays.
    held.guard.confirm();
    expect(held.confirmQuit).toHaveBeenCalledWith("9", [TO_REMOVE]);

    // The autosave does not hold the new content: the save prompt shows again.
    const asking = toPlainDialog();
    const changed = withContent(WITH_SEGMENTS_AND_DRAFT, "content-1");
    asking.setInput(changed);
    asking.autosaveFake.setHolds(false);
    asking.guard.confirm();
    expect(asking.confirmQuit).not.toHaveBeenCalled();
    expect(asking.guard.store.getState().prompt).toEqual({
      kind: "quit",
      loss: decideQuit(changed, FAILS).loss,
    });
  });

  it("ends the answer at Save of a later save prompt", async () => {
    const { guard, confirmQuit, autosaveFake, saveStep, setInput } =
      setup(WITH_SEGMENTS);
    guard.requestQuit();
    // Don't Save, but the content changed meanwhile: the save prompt shows again.
    setInput(withContent(WITH_SEGMENTS, "content-1"));
    guard.discard();
    expect(guard.store.getState().prompt?.kind).toBe("quit");

    // Save, and the project has its file after the write.
    saveStep.answer(SAVED);
    setInput(SAVED_FILE);
    guard.confirm();
    await flush();

    expect(autosaveFake.autosave.quitDiscardList).toHaveBeenLastCalledWith(false);
    expect(confirmQuit).toHaveBeenCalledWith("9", [TO_REMOVE]);
  });
});

describe("a save that failed during a wait of the quit, with its error dialog closed (ADR 089)", () => {
  it("ends the quit when the save failed during the autosave test", async () => {
    const {
      guard,
      confirmQuit,
      autosaveFake,
      saveStep,
      showSaveError,
      dismissSaveError,
    } = setup(SAVED_FILE);
    autosaveFake.deferTests();

    guard.requestQuit();
    // Cmd+S: the save runs, fails, and the user closes its error before the test ends.
    saveStep.run();
    showSaveError(SAVE_ERROR);
    saveStep.finish();
    dismissSaveError();
    autosaveFake.tests[0]?.resolve();
    await flush();

    expect(confirmQuit).not.toHaveBeenCalled();
    expect(guard.store.getState().prompt).toBeNull();
    expect(guard.canOpen()).toBe(true);
  });

  it("ends the quit when the save failed during the wait for a trim", async () => {
    const trim = held<void>();
    const { guard, confirmQuit, autosaveFake, showSaveError, dismissSaveError } = setup(
      SAVED_FILE,
      { waitForTrimCommit: () => trim.promise },
    );

    guard.requestQuit();
    showSaveError(SAVE_ERROR);
    dismissSaveError();
    trim.resolve();
    await flush();

    expect(autosaveFake.testCalls).not.toHaveBeenCalled();
    expect(confirmQuit).not.toHaveBeenCalled();
    expect(guard.canOpen()).toBe(true);
  });

  it("ends the quit when the save step that it waited for failed", async () => {
    const { guard, confirmQuit, saveStep, showSaveError, dismissSaveError } =
      setup(SAVED_FILE);
    saveStep.run();

    guard.requestQuit();
    showSaveError(SAVE_ERROR);
    dismissSaveError();
    saveStep.finish();
    await flush();

    expect(confirmQuit).not.toHaveBeenCalled();
    expect(guard.canOpen()).toBe(true);
  });
});

const ENTRY: RestoreEntry = {
  id: "00000000000000a1",
  file: null,
  proposedPath: "/p/cut.qcproj",
};

/** A saved entry of a project file, as the match prompt gives it to Continue (ADR 089). */
const SAVED_ENTRY: AutosaveEntrySummary = {
  id: "00000000000000a2",
  writtenAtMs: 1_700_000_000_000,
  file: "/p/cut.qcproj",
  fileRevision: "r1",
  proposedPath: null,
  saved: true,
  segmentCount: 2,
  sourcePaths: ["/v/a.mp4"],
};

describe("the restore is a flow of the guard (ADR 089)", () => {
  it("restores with the open step and the options of the request", async () => {
    const open = createOpenStepFake();
    const { guard } = setup(createInput(), { createOpenStep: open.createOpenStep });
    const holds = () => true;

    const request = guard.requestRestore(ENTRY, { holds });
    expect(open.step.restore).toHaveBeenCalledWith(ENTRY, { holds });
    expect(guard.canOpen()).toBe(false);

    open.restores[0]?.resolve({ status: "restored" });
    await expect(request).resolves.toEqual({ status: "restored" });
    expect(guard.canOpen()).toBe(true);
  });

  it("takes no Clear Timeline and no Open while it runs", async () => {
    const open = createOpenStepFake();
    const { guard, importPaths, clearTimeline } = setup(WITH_SEGMENTS, {
      createOpenStep: open.createOpenStep,
    });

    const request = guard.requestRestore(ENTRY);
    expect(guard.canOpen()).toBe(false);
    guard.requestClear();
    await guard.requestOpen("/v/a.mp4");
    await guard.requestOpen("/p/other.qcproj");
    await expect(guard.requestRestore(ENTRY)).resolves.toEqual({ status: "blocked" });
    await expect(guard.requestOpenProject("/p/other.qcproj")).resolves.toEqual({
      status: "blocked",
    });

    expect(clearTimeline).not.toHaveBeenCalled();
    expect(importPaths).not.toHaveBeenCalled();
    expect(open.step.open).not.toHaveBeenCalled();
    expect(open.step.restore).toHaveBeenCalledTimes(1);

    open.restores[0]?.resolve({ status: "canceled", by: "user" });
    await request;
    expect(guard.canOpen()).toBe(true);
  });

  it("starts nothing while a prompt shows, or after the quit started", async () => {
    const open = createOpenStepFake();
    const { guard } = setup(WITH_SEGMENTS, { createOpenStep: open.createOpenStep });

    guard.requestClear();
    await expect(guard.requestRestore(ENTRY)).resolves.toEqual({ status: "blocked" });
    guard.cancel();

    const quitting = setup(createInput(), { createOpenStep: open.createOpenStep });
    quitting.guard.requestQuit();
    await expect(quitting.guard.requestRestore(ENTRY)).resolves.toEqual({
      status: "blocked",
    });

    expect(open.step.restore).not.toHaveBeenCalled();
  });

  it("shows the save prompt of a restore inside its flow", () => {
    const open = createOpenStepFake();
    const { guard } = setup(MODIFIED_FILE, { createOpenStep: open.createOpenStep });

    void guard.requestRestore(ENTRY);
    void open.ask();

    expect(guard.store.getState().prompt).toEqual({
      kind: "open",
      project: { fileName: "cut.qcproj" },
      subtitles: NO_UNEXPORTED_SUBTITLES,
      restore: true,
    });
  });

  it("is stopped by a quit, which cancels the open step for the quit", async () => {
    const open = createOpenStepFake();
    const { guard } = setup(MODIFIED_FILE, { createOpenStep: open.createOpenStep });

    void guard.requestRestore(ENTRY);
    const answer = open.ask();
    guard.requestQuit();

    await expect(answer).resolves.toBe("cancel");
    expect(open.step.cancel).toHaveBeenCalledWith("quit");
    expect(guard.store.getState().prompt?.kind).toBe("quit");
  });

  it("waits for a trim that waits to commit, and a quit during that wait stops it", async () => {
    const open = createOpenStepFake();
    const trim = held<void>();
    const { guard } = setup(WITH_SEGMENTS, {
      createOpenStep: open.createOpenStep,
      waitForTrimCommit: () => trim.promise,
    });

    const request = guard.requestRestore(ENTRY);
    await flush();
    expect(open.step.restore).not.toHaveBeenCalled();
    expect(guard.canOpen()).toBe(false);
    guard.requestQuit();

    trim.resolve();
    await expect(request).resolves.toEqual({ status: "canceled", by: "quit" });
    expect(open.step.restore).not.toHaveBeenCalled();
  });

  it("starts the open step after the trim settled", async () => {
    const open = createOpenStepFake();
    const trim = held<void>();
    const { guard } = setup(WITH_SEGMENTS, {
      createOpenStep: open.createOpenStep,
      waitForTrimCommit: () => trim.promise,
    });

    void guard.requestRestore(ENTRY);
    trim.resolve();
    await flush();

    expect(open.step.restore).toHaveBeenCalledTimes(1);
  });
});

describe("the open of a project file with an expected entry (ADR 089, The match at an import)", () => {
  it("opens the file with the open step and the options of the request, as an open flow", async () => {
    const open = createOpenStepFake();
    const { guard, importPaths } = setup(createInput(), {
      createOpenStep: open.createOpenStep,
    });
    const holds = () => true;

    const request = guard.requestOpenProject("/p/cut.qcproj", {
      expected: SAVED_ENTRY,
      holds,
    });
    expect(open.step.open).toHaveBeenCalledWith("/p/cut.qcproj", {
      expected: SAVED_ENTRY,
      holds,
    });
    expect(guard.canOpen()).toBe(false);
    expect(importPaths).not.toHaveBeenCalled();

    open.results[0]?.resolve({ status: "restored" });
    await expect(request).resolves.toEqual({ status: "restored" });
    expect(guard.canOpen()).toBe(true);
  });

  it("starts nothing while a prompt shows", async () => {
    const open = createOpenStepFake();
    const { guard } = setup(WITH_SEGMENTS, { createOpenStep: open.createOpenStep });

    guard.requestClear();
    await expect(guard.requestOpenProject("/p/cut.qcproj")).resolves.toEqual({
      status: "blocked",
    });
    expect(open.step.open).not.toHaveBeenCalled();
  });
});

describe("the imports that can match (ADR 089)", () => {
  const REPORT: ImportClipsReport = { startedEmpty: true, added: [] };

  it("gives the report of an import of a video request to each listener", async () => {
    const { guard, importPaths } = setup(createInput());
    const listener = vi.fn();
    const stop = guard.subscribeMatchingImports(listener);

    await guard.requestOpen("/v/a.mp4");
    const report = importPaths.mock.calls[0]?.[2];
    report?.(REPORT);
    expect(listener).toHaveBeenCalledWith(REPORT);

    stop();
    report?.(REPORT);
    expect(listener).toHaveBeenCalledTimes(1);
  });

  it("asks for no report of the videos that the export dialog adds", async () => {
    const { guard, importPaths } = setup(createInput());

    await guard.requestMedia(["/v/a.mp4"]);

    expect(importPaths).toHaveBeenCalledWith(["/v/a.mp4"], null, null);
  });
});

describe("a quit stops a restore with the real open step (ADR 089)", () => {
  it("answers canceled by quit while the entry is read, and the entry stays", async () => {
    const reading = held<AutosaveReadResult>();
    const autosaveOfStep = createOpenStepAutosaveFake();
    autosaveOfStep.autosave.readEntry.mockReturnValue(reading.promise);
    const context = setup(WITH_SEGMENTS, {
      createOpenStep: (ask) =>
        createProjectOpenStep({
          saveStep: {
            save: vi.fn(),
            whenIdle: () => Promise.resolve(),
            isRunning: () => false,
          },
          ask,
          isOtherDialogOpen: () => false,
          pickFile: () => Promise.resolve(null),
          staleExportOpenStep: () => undefined,
          workToLose: () => false,
          autosave: autosaveOfStep.autosave,
          runInImportLine: (task) => task(),
        }),
    });

    const request = context.guard.requestRestore(ENTRY);
    await flush();
    expect(autosaveOfStep.autosave.readEntry).toHaveBeenCalledWith(ENTRY.id);
    expect(context.guard.openStep.store.getState()).toMatchObject({
      phase: { kind: "loading" },
      mode: "restore",
    });

    context.guard.requestQuit();

    await expect(request).resolves.toEqual({ status: "canceled", by: "quit" });
    expect(context.guard.store.getState().prompt?.kind).toBe("quit");
    // A restore that stops before step 8 leaves the entry.
    expect(autosaveOfStep.autosave.beginStep8).not.toHaveBeenCalled();
  });
});

describe("subscribe", () => {
  it("tells a change of canOpen after the call, with no step in the middle", async () => {
    const open = createOpenStepFake();
    const { guard } = setup(WITH_SEGMENTS, { createOpenStep: open.createOpenStep });
    const heard: boolean[] = [];
    const unsubscribe = guard.subscribe(() => {
      heard.push(guard.canOpen());
    });

    guard.requestClear();
    expect(heard).toEqual([]);
    await flush();
    expect(heard).toEqual([false]);

    // The quit takes the place of the clear flow: no listener hears a free guard between them.
    guard.requestQuit();
    await flush();
    expect(heard).toEqual([false]);

    guard.cancel();
    await flush();
    expect(heard).toEqual([false, true]);

    const request = guard.requestRestore(ENTRY);
    await flush();
    open.restores[0]?.resolve({
      status: "failed",
      error: { kind: "entriesDiffer", entryIds: ["a", "b"] },
    });
    await request;
    await flush();
    expect(heard).toEqual([false, true, false, true]);

    unsubscribe();
    guard.requestClear();
    await flush();
    expect(heard).toHaveLength(4);
  });

  it("tells a quit that failed", async () => {
    const { guard } = setup(createInput(), {
      confirmQuit: () => Promise.reject(new Error("no shell")),
    });
    const heard: boolean[] = [];
    guard.subscribe(() => {
      heard.push(guard.canOpen());
    });

    guard.requestQuit();
    await flush();

    expect(heard).toEqual([false, true]);
  });
});

describe("the quit covers only the project that the user answered for (ADR 073, ADR 089)", () => {
  it("asks again when another project took the place of the listed one during the test", async () => {
    const { guard, confirmQuit, autosaveFake, setInput } = setup(MODIFIED_FILE);
    guard.requestQuit();
    expect(guard.store.getState().prompt).toEqual({
      kind: "quit",
      loss: decideQuit(MODIFIED_FILE, FAILS).loss,
    });

    // Don't Save. The test waits.
    autosaveFake.deferTests();
    guard.discard();
    expect(confirmQuit).not.toHaveBeenCalled();

    // During the test the last clip goes and Undo brings it back: the session holds another
    // project, with no file and with segments.
    const other = createInput({
      timeline: TWO_SEGMENTS,
      project: {
        hasChangesToSave: true,
        isModifiedFile: false,
        fileName: null,
        identity: 1,
        content: CONTENT,
      },
    });
    setInput(other);
    autosaveFake.tests[0]?.resolve();
    await flush();

    expect(confirmQuit).not.toHaveBeenCalled();
    expect(guard.store.getState().prompt).toEqual({
      kind: "quit",
      loss: decideQuit(other, FAILS).loss,
    });
  });

  it("quits after Don't Save when the project is still the listed one", async () => {
    const { guard, confirmQuit, autosaveFake } = setup(MODIFIED_FILE);
    guard.requestQuit();
    autosaveFake.deferTests();
    guard.discard();
    autosaveFake.tests[0]?.resolve();
    await flush();

    expect(confirmQuit).toHaveBeenCalledWith("9", [TO_REMOVE, PROJECT_ENTRY]);
  });

  it("does not name the entry of another project that took the place of the listed one", async () => {
    const { guard, confirmQuit, autosaveFake, setInput } = setup(WITH_DRAFT);
    guard.requestQuit();
    autosaveFake.deferTests();
    guard.confirm();
    // A project that the user did not answer for, whose autosave holds it.
    setInput({ ...WITH_DRAFT, project: { ...WITH_DRAFT.project, identity: 3 } });
    autosaveFake.tests[0]?.resolve();
    await flush();

    expect(confirmQuit).toHaveBeenCalledWith("9", [TO_REMOVE]);
  });
});

describe("a project from the Open dialog reaches the guard before the match prompt can show (ADR 089)", () => {
  it("leaves no moment between the end of the dialog and the start of the open flow", async () => {
    const open = createOpenStepFake();
    const { guard } = setup(createInput(), { createOpenStep: open.createOpenStep });
    const gate = () =>
      canShowMatchPrompt({
        guardFree: guard.canOpen(),
        projectDialogOpen: false,
        saveErrorOpen: false,
        exportDialogOpen: false,
        autosavesDialogOpen: false,
        recognizeSpeechDialogOpen: false,
        saveSubtitlesDialogOpen: false,
        exportOpenStepWaiting: false,
        nativeMenuOpen: false,
        otherDialogOpen: isSystemFileDialogOpen(),
      });
    const answers: boolean[] = [];
    const record = () => {
      answers.push(gate());
    };
    const stopDialog = subscribeSystemFileDialog(record);
    const stopGuard = guard.subscribe(record);
    const dialog = held<string[] | null>();
    try {
      const action = createOpenAction({
        canOpen: () => guard.canOpen(),
        requestOpen: (paths) => guard.requestOpen(paths),
        openDialog: vi.fn(() => dialog.promise) as never,
        filterName: () => "Open",
      })();
      record();
      dialog.resolve(["/p/cut.qcproj"]);
      // Each microtask between the end of the dialog and the open flow is a moment in which the
      // prompt can test the gate.
      for (let index = 0; index < 20; index += 1) {
        await Promise.resolve();
        record();
      }
      expect(open.step.open).toHaveBeenCalledWith("/p/cut.qcproj", {});
      expect(answers.length).toBeGreaterThan(2);
      expect(answers.every((answer) => !answer)).toBe(true);

      open.results[0]?.resolve({ status: "opened", path: "/p/cut.qcproj" });
      await action;
      await flush();
      expect(gate()).toBe(true);
    } finally {
      stopDialog();
      stopGuard();
    }
  });
});
