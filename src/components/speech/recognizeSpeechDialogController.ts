/**
 * The Recognize Speech dialog (ADR 085, "Recognize Speech…"): one store, and one controller that
 * alone writes it.
 *
 * # The phases
 *
 * - `closed`: the dialog does not show.
 * - `open`: the dialog shows what it can do now, and no outcome. It is the phase after the open,
 *   and the phase to which a job that started in it goes back after a `canceled` end, or after
 *   Cancel, also when the canceled job then finishes or its start is refused. What it can do is not
 *   part of the phase: the view and `recognize` read it from the stores each time
 *   (`admitRecognition`), so the dialog says why it offers no Recognize (`blocked`), or shows the
 *   engine and the languages (`ready`). It follows each change of the settings, of the state of
 *   the engines and of the engine preference.
 * - `running`: a recognition runs. The phase holds the identity of the job, the engine, the
 *   language and the duration (the shown total of the marked segments) that Recognize fixed, the
 *   last progress, and the phase before the start.
 * - `canceling`: the user canceled the job, and the page waits for its end. Rust frees the slot
 *   of the recognitions before it sends the end, so a Recognize before the end could be refused
 *   with `busy`. The dialog shows that it cancels, and Recognize is not enabled.
 * - `ended`: the phase `open` with the outcome of the last recognition, as it was at its end: the
 *   count of the cues, `discarded`, or an error. The dialog offers Recognize again when the
 *   admission allows it, as in `open`. For example, after `discarded`, or after a Clear Timeline
 *   that removed a stored result, the timeline can have no segment, and the dialog then says
 *   why it offers no Recognize. The outcome stays as it was.
 *
 * # The events
 *
 * Each job has a number, one more than the job before it. Each call of a job, from the reply of
 * its start, from its channel or from its timer, acts only while the phase is `running` or
 * `canceling` with that number. A call of any other job does nothing to the phase. So:
 *
 * - Progress: the phase `running` keeps it.
 * - The end `finished`: the page builds the result, and stores it unless one of the events that
 *   remove the result came after the start (`replace` with the count of the removals at the
 *   start). The phase becomes `ended` with the count of the cues, or with `discarded` when the
 *   result was not stored.
 * - The end `failed`, and a refusal of the start: the phase becomes `ended` with the error, and
 *   with the engine and the language that Recognize fixed for the job. A change of the engine
 *   choice during the job does not change them. For `engineUnavailable`, the controller also
 *   requests a read of the state of the engines with refresh (`refreshEngines`).
 * - The end `canceled`: the phase goes back to the phase before the start.
 * - Cancel: the controller cancels the job, and the phase becomes `canceling`. The end of the job,
 *   with any status, then takes the phase back to the phase before the start, and the page does
 *   not store a result of it, as the client asks. A refusal of the start does the same, because a
 *   refused start gets no end, and it shows no error. A refusal with `engineUnavailable` still
 *   requests the read of the state of the engines first. (A start reply of the wrong shape gets
 *   both a refusal and an end: see below.)
 * - A close (Escape, the close button of the dialog, or Close in the footer): it cancels a job
 *   that runs, and the phase becomes `closed`. A reply of the start that comes after it, a
 *   progress and an end do nothing to the phase.
 * - A read of the state of the engines that ends late changes the engine store only. A job that
 *   runs keeps the engine and the language that it started with.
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
 * Two cases are left as they are. A close during `canceling`, a new open and a quick Recognize
 * can get `busy` while Rust still holds the slot of the canceled job, and the message of `busy`
 * is then true: another recognition runs. The phase `canceling` has no timer, because Rust always
 * sends the end of a job that it accepted, and a close leaves the phase.
 *
 * The module has no React, DOM or Tauri dependency, and it imports no page instance:
 * `recognizeSpeechDialogPage.ts` makes the dialog of the page. So the match prompt and the title
 * bar can read the store of the dialog with no import cycle.
 */

import { createStore, type StoreApi } from "zustand/vanilla";
import type {
  RecognitionHandlers,
  RecognitionJob,
} from "@/features/speech/recognition/client";
import {
  RecognitionError,
  type RecognitionErrorCode,
  type RecognitionProgress,
  type RecognitionScope,
} from "@/features/speech/recognition/types";
import {
  buildRecognitionResult,
  recognitionAudioKey,
} from "@/features/speech/result/result";
import type { RecognitionResultStore } from "@/features/speech/result/store";
import type { RecognitionRequestRecord } from "@/features/speech/result/types";
import type { SpeechEngine, SpeechLanguage } from "@/features/speech/types";
import type { RecognitionRequestNow } from "./recognitionRequestNow";
import type { RecognizeSpeechAdmission } from "./recognizeSpeechAdmission";

/** The outcome of the last recognition of the dialog. */
export type RecognizeSpeechOutcome =
  /**
   * The recognition finished, and the page stored its result. A later event that removes the
   * result (Clear Timeline, for example) does not change this outcome.
   */
  | { readonly kind: "finished"; readonly cueCount: number }
  /**
   * The recognition finished after an event that removes the result (the open of a project file,
   * the restore of an autosave entry, or Clear Timeline), so the page did not store its result.
   */
  | { readonly kind: "discarded" }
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

/** A phase of an open dialog with no job. */
export type RecognizeSpeechRest =
  | { readonly kind: "open" }
  | { readonly kind: "ended"; readonly outcome: RecognizeSpeechOutcome };

/** What a job keeps from the click on Recognize. */
export interface RecognizeSpeechJobFacts {
  /** The number of the job. */
  readonly job: number;
  readonly engine: SpeechEngine;
  readonly language: SpeechLanguage;
  /**
   * The shown total of the marked segments of the request (`readRecognitionDurationNow`). It is
   * not the length of the audio that the recognition reads.
   */
  readonly duration: string;
  /** The phase before the start, to which the dialog goes back after a Cancel. */
  readonly before: RecognizeSpeechRest;
}

/** The phase of the dialog. See the module comment. */
export type RecognizeSpeechPhase =
  | { readonly kind: "closed" }
  | RecognizeSpeechRest
  | (RecognizeSpeechJobFacts & {
      readonly kind: "running";
      /** The last progress of the job, or null before the first. */
      readonly progress: RecognitionProgress | null;
    })
  | (RecognizeSpeechJobFacts & { readonly kind: "canceling" });

export interface RecognizeSpeechDialogState {
  readonly phase: RecognizeSpeechPhase;
  /** The number of the last job, or 0 before the first. */
  readonly jobs: number;
}

export type RecognizeSpeechDialogStore = StoreApi<RecognizeSpeechDialogState>;

const CLOSED: RecognizeSpeechDialogState = { phase: { kind: "closed" }, jobs: 0 };

/** Creates a store of the dialog, closed. */
export function createRecognizeSpeechDialogStore(): RecognizeSpeechDialogStore {
  return createStore<RecognizeSpeechDialogState>()(() => CLOSED);
}

/**
 * The store of the dialog of the page. The title bar and the gate of the match prompt read it, so
 * they know the dialog before React draws it.
 */
export const recognizeSpeechDialogStore: RecognizeSpeechDialogStore =
  createRecognizeSpeechDialogStore();

/** True while the dialog of `state` is open. */
export function isRecognizeSpeechDialogOpen(
  state: RecognizeSpeechDialogState,
): boolean {
  return state.phase.kind !== "closed";
}

/** What the dialog reads from the stores when the user clicks Recognize. */
export interface RecognizeSpeechNow {
  readonly admission: RecognizeSpeechAdmission;
  readonly request: Pick<RecognitionRequestNow, "scope" | "pieces">;
  /**
   * The shown total of the marked segments of the request (`readRecognitionDurationNow`). It is
   * not the length of the audio that the recognition reads.
   */
  readonly duration: string;
}

/** Starts a recognition (`startSpeechRecognition` with the options of the page). */
export type StartRecognition = (
  scope: RecognitionScope,
  engine: SpeechEngine,
  language: SpeechLanguage,
  handlers: RecognitionHandlers,
) => RecognitionJob;

export interface RecognizeSpeechDialogDependencies {
  readonly store: RecognizeSpeechDialogStore;
  /** True on a target that has speech recognition (macOS). The dialog opens only there. */
  readonly isSupported: () => boolean;
  /** Reads the admission, the request and the duration from the stores now. */
  readonly readNow: () => RecognizeSpeechNow;
  /** Reads the settings when the page has no settings document. */
  readonly loadMissingSettings: () => void;
  /**
   * Requests a read of the state of the engines with refresh (`refresh` of
   * `SpeechEngineActions`). Rust decides whether the read starts a new probe of the Apple worker.
   */
  readonly refreshEngines: () => void;
  /** The result of the page. */
  readonly results: RecognitionResultStore;
  readonly start: StartRecognition;
  /** Stores the last language of the dialog. */
  readonly storeLanguage: (language: SpeechLanguage) => void;
  /** Opens the Speech tab of the Settings window. */
  readonly openSpeechSettings: () => void;
}

/** The dialog of a page. */
export interface RecognizeSpeechDialog {
  readonly store: RecognizeSpeechDialogStore;
  /**
   * Opens the dialog, reads the settings when the page has none (`loadMissingSettings`), and
   * requests a read of the state of the engines with refresh. Nothing when the dialog is open, or
   * on a target with no speech recognition.
   */
  readonly open: () => void;
  /**
   * Recognize: reads the admission and the request now, stores the language of the admission as
   * the last language, and starts a recognition with the engine and the language of the
   * admission. Nothing unless the phase is `open` or `ended` and the admission offers Recognize.
   */
  readonly recognize: () => void;
  /** Cancel: cancels the job that runs, and waits for its end (`canceling`). */
  readonly cancel: () => void;
  /** Closes the dialog, and cancels the job that runs. */
  readonly close: () => void;
  /**
   * Stores the language that the user chose. Nothing unless the phase is `open` or `ended`.
   */
  readonly chooseLanguage: (language: SpeechLanguage) => void;
  /** Opens the Speech tab of the Settings window. */
  readonly openSpeechSettings: () => void;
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

/** Creates the dialog over `dependencies`. */
export function createRecognizeSpeechDialog(
  dependencies: RecognizeSpeechDialogDependencies,
): RecognizeSpeechDialog {
  const { store } = dependencies;
  /**
   * The job of the phase `running`, so that Cancel and a close can cancel it. Null in each other
   * phase: Cancel sends the cancel once, and the phase `canceling` has nothing more to send.
   */
  let current: { readonly job: number; readonly handle: RecognitionJob } | null = null;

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

  const recognize = (): void => {
    const { phase, jobs } = store.getState();
    if (phase.kind !== "open" && phase.kind !== "ended") {
      return;
    }
    const { admission, request, duration } = dependencies.readNow();
    if (
      admission.kind !== "ready" ||
      request.scope === null ||
      request.pieces === null
    ) {
      return;
    }
    const { engine, language } = admission;
    // The last language is the language of the last recognition, or of a later choice.
    dependencies.storeLanguage(language);
    const scope = request.scope;
    const record: RecognitionRequestRecord = {
      engine,
      language,
      audioKey: recognitionAudioKey(scope),
      pieces: request.pieces,
    };
    // A removal of the result after this read keeps the result of this job out of the store.
    const removalsAtStart = dependencies.results.getState().removals;
    const job = jobs + 1;
    store.setState({
      phase: {
        kind: "running",
        job,
        engine,
        language,
        duration,
        progress: null,
        before: phase,
      },
      jobs: job,
    });
    const handle = dependencies.start(scope, engine, language, {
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
          settle(job, now.before);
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
              .replace(result, removalsAtStart);
            settle(job, {
              kind: "ended",
              outcome: stored
                ? { kind: "finished", cueCount: result.cues.length }
                : { kind: "discarded" },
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
        // A refused start gets no end, so the wait after Cancel ends here, with no error.
        settle(job, now.kind === "canceling" ? now.before : failed(now, code, detail));
      },
    );
  };

  /** Cancels the job of the phase `running`, and leaves `current` empty. */
  const cancelCurrent = (): void => {
    const job = current;
    current = null;
    job?.handle.cancel();
  };

  return {
    store,
    open: () => {
      if (
        !dependencies.isSupported() ||
        isRecognizeSpeechDialogOpen(store.getState())
      ) {
        return;
      }
      store.setState({ phase: { kind: "open" } });
      dependencies.loadMissingSettings();
      dependencies.refreshEngines();
    },
    recognize,
    cancel: () => {
      const { phase } = store.getState();
      if (phase.kind !== "running") {
        return;
      }
      cancelCurrent();
      const { job, engine, language, duration, before } = phase;
      store.setState({
        phase: { kind: "canceling", job, engine, language, duration, before },
      });
    },
    close: () => {
      if (!isRecognizeSpeechDialogOpen(store.getState())) {
        return;
      }
      cancelCurrent();
      store.setState({ phase: { kind: "closed" } });
    },
    chooseLanguage: (language) => {
      const { phase } = store.getState();
      if (phase.kind === "open" || phase.kind === "ended") {
        dependencies.storeLanguage(language);
      }
    },
    openSpeechSettings: () => {
      dependencies.openSpeechSettings();
    },
  };
}
