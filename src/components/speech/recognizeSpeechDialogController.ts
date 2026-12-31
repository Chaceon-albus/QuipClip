/**
 * The Recognize Speech dialog (ADR 085, "Recognize Speech…", and ADR 091, "The recognition of one
 * video") and the recognition that it starts, which can run behind the editor (ADR 110): one store,
 * and one controller that alone writes it.
 *
 * # The dialog and the recognition
 *
 * `open` says whether the dialog shows, and `phase` says how the recognition is. A close hides the
 * dialog, and a recognition that runs continues. The status bar shows it then
 * (`RecognitionStatusIndicator`), and also its outcome, until the user opens the dialog and closes it
 * or dismisses the outcome.
 *
 * # The video
 *
 * The open of the dialog fixes the source whose video the dialog recognizes (`target`). Each
 * recognition of the dialog reads that one video. One recognition runs at a time, so an open while
 * one runs, also for another source, shows that recognition and keeps its target. The target stays
 * after a close, so the dialog keeps its text during its close animation.
 *
 * # The phases
 *
 * - `idle`: no recognition runs, and no outcome waits. An open dialog shows what it can do now. That is
 *   not part of the phase: the view and `recognize` read it from the stores each time
 *   (`admitRecognition`), so the dialog says why it offers no Recognize (`blocked`), or shows the
 *   engine and the languages (`ready`). It follows each change of the state of the engines and of
 *   the engine preference.
 * - `running`: a recognition runs. The phase holds the identity of the job, the engine, the
 *   language, the duration of the video and the key of its audio that Recognize fixed, the last
 *   progress, and the phase before the start. An import and an edit of the subtitles of the same audio
 *   are refused in this phase (ADR 094, ADR 110, `recognizedAudioNow`).
 * - `canceling`: the page asked for the cancel of the job, and it waits for the end of the job or for
 *   the refusal of its start. `cause` says why (`RecognitionStopCause`). Rust frees the slot of the
 *   recognitions before it sends the end, so a Recognize before the end could be refused with `busy`.
 *   Recognize is not enabled. The wait has a limit (`CANCEL_END_WAIT_MS`).
 * - `ended`: the outcome of the last recognition, as it was at its end: the count of the cues,
 *   `discarded` after a removal, or an error.
 *
 * # The events
 *
 * Each job has a number, one more than the job before it. Each call of a job, from the reply of
 * its start, from its channel or from its timer, acts only while the phase is `running` or
 * `canceling` with that number. A call of any other job does nothing to the phase. So:
 *
 * - The progress of the check of the audio (ADR 097), and the progress of the recognition: the
 *   phase `running` keeps the last one of each.
 * - The end `finished`: the page builds the result, and stores it unless one of the events that
 *   remove all results came after the start (`keep` with the count of the removals at the start).
 *   The result has the key of the request, also when the audio track of the source changed after
 *   the start. The phase becomes `ended` with the count of the cues.
 * - The end `failed`, and a refusal of the start: the phase becomes `ended` with the error, and
 *   with the engine and the language that Recognize fixed for the job. A change of the engine
 *   choice during the job does not change them. For `engineUnavailable`, the controller also
 *   requests a read of the state of the engines with refresh (`refreshEngines`).
 * - The end `canceled`: the phase goes back to the phase before the start.
 * - Cancel: the controller cancels the job, and the phase becomes `canceling`. The end of the job,
 *   with any status, then takes the phase back to the phase before the start, and the page does
 *   not store a result of it, as the client asks. A refusal of the start does the same, because a
 *   refused start gets no end, and it shows no error. So does the end of the wait. A refusal with `engineUnavailable` still
 *   requests the read of the state of the engines first. (A start reply of the wrong shape gets
 *   both a refusal and an end: see below.)
 * - A removal of all results (the open of a project file, the Continue of an autosave entry, or Clear
 *   Timeline) while a job runs: the page could not store its result, so the controller cancels the job.
 *   The end of the wait then gives the outcome `discarded`. A removal while an outcome waits behind the
 *   editor drops that outcome.
 * - An Undo or a Redo that gives the audio of the job a result with changes that no file has, when the
 *   audio had no such changes at the start: the dialog did not say that the recognition replaces them
 *   (`replacesChanges`), so the controller cancels the job, as for a removal.
 * - A close (Escape, the close button of the dialog, or a button of the footer): while a job runs or
 *   ends, it hides the dialog, and the phase before the start becomes `idle`, so an older outcome does
 *   not come back behind the editor. Otherwise the phase becomes `idle`.
 * - A read of the state of the engines that ends late changes the engine store only. A job that
 *   runs keeps the engine and the language that it started with.
 *
 * # A start with no dialog
 *
 * `startBehind` starts a recognition while the dialog is closed, for an MCP client. The job is a job
 * as each other one: the status bar shows it, the dialog can open on it, and the same events stop it.
 * No user reads a note before this start, so it refuses each start that needs one: the replacement of
 * changes that no file has, and a download of speech assets. The state of the engines can be old, so
 * the request also says `localOnly`: the job fails when macOS must install assets after all.
 *
 * Each end of a job of `appleSpeech`, also an end that the phase does not take, requests a read of
 * the state of the engines with refresh: the job can install the assets of its locale. Rust
 * decides whether the read starts a new probe of the Apple worker.
 *
 * A start reply of the wrong shape gives two calls: the client rejects the start with
 * `invalidResponse`, and it also ends the job as failed with `invalidResponse`, before or after
 * the rejection. The first of the two ends the phase. The second comes to a phase that is not
 * `running` or `canceling` with that number, so it leaves the phase as it is. When the second
 * is the end of a job of `appleSpeech`, it still requests the read of the engines, as each end of
 * such a job does.
 *
 * The module has no React, DOM or Tauri dependency, and it imports no page instance:
 * `recognizeSpeechDialogPage.ts` makes the dialog of the page. So the match prompt, the title bar, the
 * status bar and the quit guard can read the store of the dialog with no import cycle.
 */

import { createStore, type StoreApi } from "zustand/vanilla";
import type {
  RecognitionHandlers,
  RecognitionJob,
} from "@/features/speech/recognition/client";
import {
  RecognitionError,
  type RecognitionErrorCode,
  type RecognitionPreparing,
  type RecognitionProgress,
  type RecognitionStartScope,
} from "@/features/speech/recognition/types";
import { buildRecognitionResult } from "@/features/speech/result/result";
import type {
  RecognitionResultStore,
  RecognitionResultStoreState,
} from "@/features/speech/result/store";
import type { RecognitionRecord } from "@/features/speech/result/types";
import type { SpeechEngine, SpeechLanguage } from "@/features/speech/types";
import type {
  RecognizeSpeechAdmission,
  RecognizeSpeechBlock,
} from "./recognizeSpeechAdmission";
import type { RecognizeSpeechVideo } from "./recognizeSpeechVideo";

/** The source whose video the dialog recognizes. */
export interface RecognizeSpeechTarget {
  readonly sourceId: string;
  /** The clip whose menu opened the dialog. The focus goes back to that menu. */
  readonly clipId: string;
  /** The name of the file of the video. */
  readonly name: string;
}

/** The outcome of the last recognition of the dialog. */
export type RecognizeSpeechOutcome =
  /**
   * The recognition finished, and the page stored its result. `audioKey` is the key of that result.
   * `engine`, `language` and `duration` are those of the job. A later event that removes the results
   * (Clear Timeline, for example) does not change this outcome while the dialog shows it.
   */
  | {
      readonly kind: "finished";
      readonly cueCount: number;
      readonly audioKey: string;
      readonly engine: SpeechEngine;
      readonly language: SpeechLanguage;
      readonly duration: string;
    }
  /**
   * The page stopped the recognition and stored no result. `cause` is `removal` after an event that
   * removes the results (the open of a project file, the restore of an autosave entry, or Clear
   * Timeline), and `changes` after an Undo or a Redo that gave changes that no file has.
   */
  | { readonly kind: "discarded"; readonly cause: "removal" | "changes" }
  /**
   * The start was refused, or the recognition failed. `engine` and `language` are those of the
   * job, which Recognize fixed.
   */
  | {
      readonly kind: "failed";
      readonly code: RecognitionErrorCode;
      readonly detail: string | null;
      readonly engine: SpeechEngine;
      readonly language: SpeechLanguage;
    };

/** A phase with no job. */
export type RecognizeSpeechRest =
  | { readonly kind: "idle" }
  | { readonly kind: "ended"; readonly outcome: RecognizeSpeechOutcome };

/** What a job keeps from the click on Recognize. */
export interface RecognizeSpeechJobFacts {
  /** The number of the job. */
  readonly job: number;
  readonly engine: SpeechEngine;
  readonly language: SpeechLanguage;
  /** The duration of the video as the dialog showed it (`RecognizeSpeechVideo`). */
  readonly duration: string;
  /**
   * The phase before the start, to which the phase goes back after a Cancel. It is `idle` after a
   * close.
   */
  readonly before: RecognizeSpeechRest;
}

/**
 * Why the page canceled a job: Cancel of the user, a removal of all results, or an Undo or a Redo that
 * gave changes that no file has.
 */
export type RecognitionStopCause = "user" | "removal" | "changes";

/** The phase of the recognition. See the module comment. */
export type RecognizeSpeechPhase =
  | RecognizeSpeechRest
  | (RecognizeSpeechJobFacts & {
      readonly kind: "running";
      /** The key of the audio that the job reads, and so of the result that its end stores. */
      readonly audioKey: string;
      /**
       * True when the result of that audio had changes that no file has at the start. The dialog said
       * then that the recognition replaces them.
       */
      readonly replacesChanges: boolean;
      /** The last progress of the check of the audio, or null before the first (ADR 097). */
      readonly preparing: RecognitionPreparing | null;
      /** The last progress of the job, or null before the first. */
      readonly progress: RecognitionProgress | null;
    })
  | (RecognizeSpeechJobFacts & {
      readonly kind: "canceling";
      readonly cause: RecognitionStopCause;
    });

export interface RecognizeSpeechDialogState {
  /** True while the dialog shows. */
  readonly open: boolean;
  readonly phase: RecognizeSpeechPhase;
  /** The number of the last job, or 0 before the first. */
  readonly jobs: number;
  /** The source of the last open, or null before the first. */
  readonly target: RecognizeSpeechTarget | null;
}

export type RecognizeSpeechDialogStore = StoreApi<RecognizeSpeechDialogState>;

const IDLE: RecognizeSpeechRest = { kind: "idle" };

const CLOSED: RecognizeSpeechDialogState = {
  open: false,
  phase: IDLE,
  jobs: 0,
  target: null,
};

/** Creates a store of the dialog, closed and with no recognition. */
export function createRecognizeSpeechDialogStore(): RecognizeSpeechDialogStore {
  return createStore<RecognizeSpeechDialogState>()(() => CLOSED);
}

/**
 * The store of the dialog of the page. The title bar and the gate of the match prompt read it, so
 * they know the dialog before React draws it. The status bar and the quit guard read the recognition.
 */
export const recognizeSpeechDialogStore: RecognizeSpeechDialogStore =
  createRecognizeSpeechDialogStore();

/** True while the dialog of `state` is open. */
export function isRecognizeSpeechDialogOpen(
  state: RecognizeSpeechDialogState,
): boolean {
  return state.open;
}

/**
 * The number of the job whose end can store a result, or null. A quit loses that job (ADR 110). After
 * Cancel and after a stop of the page, no result comes.
 */
export function runningRecognitionJob({
  phase,
}: Pick<RecognizeSpeechDialogState, "phase">): number | null {
  return phase.kind === "running" ? phase.job : null;
}

/**
 * The key of the audio whose result the end of the job of `state` can store (`recognizedAudioKey`),
 * or null. After Cancel and after a stop of the page no result of the job goes into the store, so the
 * answer is null then, also while the job still ends.
 */
export function recognizedAudioNow({
  phase,
}: Pick<RecognizeSpeechDialogState, "phase">): string | null {
  return phase.kind === "running" ? phase.audioKey : null;
}

/** What the dialog reads from the stores when the user clicks Recognize. */
export interface RecognizeSpeechNow {
  readonly admission: RecognizeSpeechAdmission;
  /** The video of the source, or null when its length is not known. */
  readonly video: RecognizeSpeechVideo | null;
}

/** Starts a recognition (`startSpeechRecognition` with the options of the page). */
export type StartRecognition = (
  scope: RecognitionStartScope,
  engine: SpeechEngine,
  language: SpeechLanguage,
  handlers: RecognitionHandlers,
) => RecognitionJob;

export interface RecognizeSpeechDialogDependencies {
  readonly store: RecognizeSpeechDialogStore;
  /**
   * True on a platform that recognizes speech (`isSpeechPlatform`). The dialog opens only there.
   */
  readonly isSupported: () => boolean;
  /** Reads the admission and the video of the source `sourceId` from the stores now. */
  readonly readNow: (sourceId: string) => RecognizeSpeechNow;
  /**
   * Requests a read of the state of the engines with refresh (`refresh` of
   * `SpeechEngineActions`). Rust decides whether the read starts a new probe of the Apple worker.
   */
  readonly refreshEngines: () => void;
  /** The results of the page. */
  readonly results: RecognitionResultStore;
  readonly start: StartRecognition;
  /** Stores the last language of the dialog. */
  readonly storeLanguage: (language: SpeechLanguage) => void;
  /** Opens the Speech tab of the Settings window. */
  readonly openSpeechSettings: () => void;
  /** Opens the Save Subtitles dialog with the video of the source `sourceId` selected. */
  readonly openSaveSubtitles: (sourceId: string) => void;
}

/** Why `startBehind` started nothing. */
export type RecognizeSpeechRefusal =
  | RecognizeSpeechBlock
  | "unsupportedTarget"
  /** The dialog is open, or a recognition runs or ends. */
  | "busy"
  /** The speech assets of the language are not installed, so macOS would download them. */
  | "needsDownload"
  /** The subtitles of the audio have changes that no file has (ADR 095). */
  | "unexportedChanges";

/** The answer of `startBehind`. */
export type RecognizeSpeechBehind =
  | { readonly kind: "refused"; readonly reason: RecognizeSpeechRefusal }
  | {
      readonly kind: "started";
      /** The number of the job. */
      readonly job: number;
      /** Resolves with the phase after the job: its outcome, or `idle` after a cancel. */
      readonly ended: Promise<RecognizeSpeechRest>;
      /** Cancels this job while it runs. It never cancels another job. */
      readonly cancel: () => void;
    };

/** The dialog of a page. */
export interface RecognizeSpeechDialog {
  readonly store: RecognizeSpeechDialogStore;
  /**
   * Opens the dialog for the video of `target`, and requests a read of the state of the engines
   * with refresh. An outcome that waits goes away. While a job runs or ends, it opens the dialog on
   * that job instead (`show`). Nothing when the dialog is open, or on a target with no speech
   * recognition.
   */
  readonly open: (target: RecognizeSpeechTarget) => void;
  /**
   * Opens the dialog on the job that runs or ends, or on the outcome that waits. For an outcome, it
   * also requests a read of the state of the engines with refresh, because the dialog can offer
   * Recognize then. Nothing when the dialog is open, or in the phase `idle`.
   */
  readonly show: () => void;
  /**
   * Recognize: reads the admission and the video now, stores the language of the admission as
   * the last language, and starts a recognition with the engine and the language of the
   * admission. Nothing unless the dialog is open, the phase is `idle` or `ended`, and the
   * admission offers Recognize.
   */
  readonly recognize: () => void;
  /**
   * Starts a recognition of the video of `target` with the dialog closed, with the engine and the
   * language of the admission now. It stores no language, because the user chose none. An outcome that
   * waits goes away. A refusal changes nothing. See the module comment.
   */
  readonly startBehind: (target: RecognizeSpeechTarget) => RecognizeSpeechBehind;
  /** Cancel: cancels the job that runs, and waits for its end (`canceling`). */
  readonly cancel: () => void;
  /** Closes the dialog. A job that runs continues, and an outcome goes away. */
  readonly close: () => void;
  /** Drops the outcome that waits behind the editor. Nothing while the dialog is open. */
  readonly dismiss: () => void;
  /**
   * Stores the language that the user chose. Nothing unless the dialog is open and the phase is
   * `idle` or `ended`.
   */
  readonly chooseLanguage: (language: SpeechLanguage) => void;
  /** Opens the Speech tab of the Settings window. */
  readonly openSpeechSettings: () => void;
  /**
   * Save Subtitles…: closes the dialog, and opens the Save Subtitles dialog with the recognized
   * video selected (ADR 091). Nothing unless the phase is `ended` with the outcome `finished`.
   */
  readonly saveSubtitles: () => void;
}

/** The error of a refused start, as the dialog shows it. */
function refusalOf(error: unknown): {
  code: RecognitionErrorCode;
  detail: string | null;
} {
  if (error instanceof RecognitionError) {
    return { code: error.code, detail: error.detail };
  }
  return {
    code: "commandExecutionFailed",
    detail: error instanceof Error ? error.message : String(error),
  };
}

/** True when the result of the audio `audioKey` has changes that no file has (ADR 095). */
function hasUnexportedChanges(
  results: RecognitionResultStoreState,
  audioKey: string,
): boolean {
  const result = results.results.get(audioKey);
  return result !== undefined && results.unexportedChanges(result).size > 0;
}

/** The phase after the end of a canceled job, of any status. */
function restAfterCancel(
  phase: Extract<RecognizeSpeechPhase, { kind: "canceling" }>,
): RecognizeSpeechRest {
  return phase.cause === "user"
    ? phase.before
    : { kind: "ended", outcome: { kind: "discarded", cause: phase.cause } };
}

/**
 * How long the phase `canceling` waits for the end of its job, in milliseconds. Rust sends the end of
 * each job that it accepted, but a message can get lost. After the wait, the user can start a
 * recognition again. When Rust still holds the slot, that start gets `busy`.
 */
const CANCEL_END_WAIT_MS = 10_000;

/** Creates the dialog over `dependencies`. */
export function createRecognizeSpeechDialog(
  dependencies: RecognizeSpeechDialogDependencies,
): RecognizeSpeechDialog {
  const { store } = dependencies;
  /**
   * The job of the phase `running`, so that the page can cancel it. Null in each other phase: the
   * cancel goes once, and the phase `canceling` has nothing more to send.
   */
  let current: { readonly job: number; readonly handle: RecognitionJob } | null = null;
  /** The job of `startBehind` whose end the caller still waits for, or null. */
  let awaited: {
    readonly job: number;
    readonly resolve: (rest: RecognizeSpeechRest) => void;
  } | null = null;

  /** The phase of job `job`: the phase `running` or `canceling` with that number, or null. */
  const phaseOfJob = (
    job: number,
  ): Extract<RecognizeSpeechPhase, { kind: "running" | "canceling" }> | null => {
    const { phase } = store.getState();
    return (phase.kind === "running" || phase.kind === "canceling") && phase.job === job
      ? phase
      : null;
  };

  /** Ends the phase of job `job` with `next`, when it is the job of the phase. */
  const settle = (job: number, next: RecognizeSpeechRest): void => {
    if (phaseOfJob(job) === null) {
      return;
    }
    current = null;
    // Before the listeners hear of the end: one of them can start the next job.
    if (awaited?.job === job) {
      awaited.resolve(next);
      awaited = null;
    }
    store.setState({ phase: next });
  };

  // The engine and the language come from the phase of the job, which Recognize fixed.
  const failed = (
    job: Pick<RecognizeSpeechJobFacts, "engine" | "language">,
    code: RecognitionErrorCode,
    detail: string | null,
  ): RecognizeSpeechRest => ({
    kind: "ended",
    outcome: {
      kind: "failed",
      code,
      detail,
      engine: job.engine,
      language: job.language,
    },
  });

  /**
   * Starts the next job: `video` of `target` with `engine` in `language`. The caller checked that no
   * job runs or ends. `before` is the phase after a Cancel. `scope` is the scope of `video`, with
   * `localOnly` for a job that must download nothing.
   */
  const begin = (
    target: RecognizeSpeechTarget,
    video: RecognizeSpeechVideo,
    { engine, language }: Pick<RecognizeSpeechJobFacts, "engine" | "language">,
    before: RecognizeSpeechRest,
    scope: RecognitionStartScope = video.scope,
  ): void => {
    const { duration } = video;
    const record: RecognitionRecord = {
      engine,
      language,
      audioKey: video.audioKey,
      videoStartPts: video.videoStartPts,
      videoTimeBase: video.videoTimeBase,
    };
    // A removal of the results after this read keeps the result of this job out of the store.
    const resultsAtStart = dependencies.results.getState();
    const removalsAtStart = resultsAtStart.removals;
    const job = store.getState().jobs + 1;
    store.setState({
      target,
      phase: {
        kind: "running",
        job,
        engine,
        language,
        duration,
        audioKey: video.audioKey,
        replacesChanges: hasUnexportedChanges(resultsAtStart, video.audioKey),
        preparing: null,
        progress: null,
        before,
      },
      jobs: job,
    });
    const handle = dependencies.start(scope, engine, language, {
      onPreparing: (preparing) => {
        const now = phaseOfJob(job);
        if (now?.kind === "running") {
          store.setState({ phase: { ...now, preparing } });
        }
      },
      onProgress: (progress) => {
        const now = phaseOfJob(job);
        if (now?.kind === "running") {
          store.setState({ phase: { ...now, progress } });
        }
      },
      onEnd: (end) => {
        // The job can install the assets of its locale, also when it fails or is canceled.
        const refreshed = engine === "appleSpeech";
        if (refreshed) {
          dependencies.refreshEngines();
        }
        const now = phaseOfJob(job);
        if (now === null) {
          return;
        }
        if (now.kind === "canceling") {
          settle(job, restAfterCancel(now));
          return;
        }
        switch (end.status) {
          case "finished": {
            const result = buildRecognitionResult(record, end);
            if (result === null) {
              settle(job, failed(now, "invalidResponse", null));
              return;
            }
            const stored = dependencies.results
              .getState()
              .keep(result, removalsAtStart);
            settle(job, {
              kind: "ended",
              outcome: stored
                ? {
                    kind: "finished",
                    cueCount: result.cues.length,
                    audioKey: result.audioKey,
                    engine: now.engine,
                    language: now.language,
                    duration: now.duration,
                  }
                : { kind: "discarded", cause: "removal" },
            });
            return;
          }
          case "failed":
            settle(job, failed(now, end.code, end.detail));
            if (end.code === "engineUnavailable" && !refreshed) {
              dependencies.refreshEngines();
            }
            return;
          case "canceled":
            settle(job, now.before);
            return;
        }
      },
    });
    // The client calls no handler during the start. If a start did, and its end ended the job
    // during the call, no job is left to cancel.
    if (phaseOfJob(job)?.kind === "running") {
      current = { job, handle };
    }
    handle.started.then(
      () => undefined,
      (error: unknown) => {
        const now = phaseOfJob(job);
        if (now === null) {
          return;
        }
        const { code, detail } = refusalOf(error);
        if (code === "engineUnavailable") {
          dependencies.refreshEngines();
        }
        // A refused start gets no end, so the wait after a cancel ends here, with no error.
        settle(
          job,
          now.kind === "canceling" ? restAfterCancel(now) : failed(now, code, detail),
        );
      },
    );
  };

  const recognize = (): void => {
    const { open, phase, target } = store.getState();
    if (!open || (phase.kind !== "idle" && phase.kind !== "ended") || target === null) {
      return;
    }
    const { admission, video } = dependencies.readNow(target.sourceId);
    if (admission.kind !== "ready" || video === null) {
      return;
    }
    // The last language is the language of the last recognition, or of a later choice.
    dependencies.storeLanguage(admission.language);
    begin(target, video, admission, phase);
  };

  /**
   * Cancels the job of the phase `running` for `cause`, and waits for its end. Nothing in another
   * phase.
   */
  const cancelRunning = (cause: RecognitionStopCause): void => {
    const { phase } = store.getState();
    if (phase.kind !== "running") {
      return;
    }
    const canceled = current;
    current = null;
    canceled?.handle.cancel();
    const { job, engine, language, duration, before } = phase;
    store.setState({
      phase: { kind: "canceling", cause, job, engine, language, duration, before },
    });
    // `settle` does nothing when the end came in time. A later call of the job changes no phase and
    // stores no result.
    setTimeout(() => {
      const now = phaseOfJob(job);
      if (now?.kind === "canceling") {
        settle(job, restAfterCancel(now));
      }
    }, CANCEL_END_WAIT_MS);
  };

  const startBehind = (target: RecognizeSpeechTarget): RecognizeSpeechBehind => {
    const refused = (reason: RecognizeSpeechRefusal): RecognizeSpeechBehind => ({
      kind: "refused",
      reason,
    });
    if (!dependencies.isSupported()) {
      return refused("unsupportedTarget");
    }
    const { open, phase, jobs } = store.getState();
    if (open || phase.kind === "running" || phase.kind === "canceling") {
      return refused("busy");
    }
    const { admission, video } = dependencies.readNow(target.sourceId);
    if (admission.kind === "blocked") {
      return refused(admission.reason);
    }
    if (video === null) {
      return refused("noLength");
    }
    if (admission.downloadNote) {
      return refused("needsDownload");
    }
    if (hasUnexportedChanges(dependencies.results.getState(), video.audioKey)) {
      return refused("unexportedChanges");
    }
    const job = jobs + 1;
    const ended = new Promise<RecognizeSpeechRest>((resolve) => {
      awaited = { job, resolve };
    });
    // After a Cancel, an older outcome does not come back: it can be of another file.
    begin(target, video, admission, IDLE, { ...video.scope, localOnly: true });
    return {
      kind: "started",
      job,
      ended,
      cancel: () => {
        if (phaseOfJob(job) !== null) {
          cancelRunning("user");
        }
      },
    };
  };

  const dismiss = (): void => {
    const { open, phase } = store.getState();
    if (!open && phase.kind === "ended") {
      store.setState({ phase: IDLE });
    }
  };

  dependencies.results.subscribe((state, previous) => {
    if (state.removals !== previous.removals) {
      // The result of a job that runs cannot go into the store after a removal (`keep`).
      cancelRunning("removal");
      // An outcome behind the editor names subtitles or a file of the timeline before the removal.
      dismiss();
      return;
    }
    // The page refuses an edit of these subtitles now, so only an Undo or a Redo gives such changes.
    const { phase } = store.getState();
    if (
      phase.kind === "running" &&
      !phase.replacesChanges &&
      hasUnexportedChanges(state, phase.audioKey)
    ) {
      cancelRunning("changes");
    }
  });

  const show = (): void => {
    const { open, phase } = store.getState();
    if (open || phase.kind === "idle") {
      return;
    }
    store.setState({ open: true });
    if (phase.kind === "ended") {
      dependencies.refreshEngines();
    }
  };

  return {
    store,
    open: (target) => {
      const { open, phase } = store.getState();
      if (!dependencies.isSupported() || open) {
        return;
      }
      if (phase.kind === "running" || phase.kind === "canceling") {
        show();
        return;
      }
      store.setState({ open: true, phase: IDLE, target });
      dependencies.refreshEngines();
    },
    show,
    recognize,
    startBehind,
    cancel: () => {
      cancelRunning("user");
    },
    close: () => {
      const { open, phase } = store.getState();
      if (!open) {
        return;
      }
      store.setState({
        open: false,
        phase:
          phase.kind === "running" || phase.kind === "canceling"
            ? { ...phase, before: IDLE }
            : IDLE,
      });
    },
    dismiss,
    chooseLanguage: (language) => {
      const { open, phase } = store.getState();
      if (open && (phase.kind === "idle" || phase.kind === "ended")) {
        dependencies.storeLanguage(language);
      }
    },
    openSpeechSettings: () => {
      dependencies.openSpeechSettings();
    },
    saveSubtitles: () => {
      const { open, phase, target } = store.getState();
      if (
        !open ||
        phase.kind !== "ended" ||
        phase.outcome.kind !== "finished" ||
        target === null
      ) {
        return;
      }
      store.setState({ open: false, phase: IDLE });
      dependencies.openSaveSubtitles(target.sourceId);
    },
  };
}
