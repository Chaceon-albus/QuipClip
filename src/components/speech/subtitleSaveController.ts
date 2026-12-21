/**
 * Save Subtitles (ADR 085, "Save Subtitles…"): one store, and one controller that alone writes
 * it.
 *
 * The item Save Subtitles… of the File menus and the button Save Subtitles… of the Recognize
 * Speech dialog run `start`. A save runs these steps:
 *
 * 1. It does nothing while a save runs (`busy`), so a second click or a second menu action
 *    starts no second save. It also does nothing on a target other than macOS, and when the
 *    result of the page is not current (`isRecognitionResultCurrent`): the native File menu keeps
 *    its item enabled (ADR 026), so the test of the click is the one that counts.
 * 2. It sends the cues of the result, and the name that the save dialog suggests, to
 *    `save_subtitles`. The page instance runs the call through `trackSystemFileDialog`, because
 *    Rust opens the save dialog of the system.
 * 3. At the end:
 *    - a save that succeeded keeps the name of the file and the number of the result that it
 *      wrote (`saved`), and not the result: no store but the result store holds a result (ADR
 *      085, "The result"). It keeps them only when the result store still holds that result at
 *      the end of the save. A save that ends after another result replaced that result, or after a
 *      removal of the result, sets `saved` to null. A replacement or a removal after the end
 *      leaves `saved` as it is, and its number then names no result of the result store. The
 *      Recognize Speech dialog shows the name while it shows the outcome `finished` and the
 *      result store holds that result. No other place shows it: after a save from a File menu,
 *      the page shows no message, as after Save As.
 *    - `canceled` shows nothing: the save dialog gave no path (`client.ts`).
 *    - a failure shows the error dialog (`failure`), with its message and its detail, from
 *      either entry point. It shows also when the result changed during the save, because the
 *      failure is of the save that the user started, and it holds no cue of the result.
 *
 * The step that ends a save sets `busy` to false in the same change of the store that sets
 * `saved` or `failure`. So after a failure, the gate of the match prompt sees no moment between
 * the end of the save and the open of the error dialog (`isSubtitleSaveActive`).
 *
 * The module has no React, DOM or Tauri dependency, and it imports no page instance:
 * `subtitleSavePage.ts` makes the controller of the page. So the match prompt and the title bar
 * can read the store with no import cycle.
 */

import { createStore, type StoreApi } from "zustand/vanilla";
import type { RecognitionScope } from "@/features/speech/recognition/types";
import { isRecognitionResultCurrent } from "@/features/speech/result/result";
import type { SpeechRecognitionResult } from "@/features/speech/result/types";
import type { SubtitleSaveResult } from "@/features/speech/subtitles/client";
import type {
  SaveSubtitlesRequest,
  SubtitleSaveFailure,
} from "@/features/speech/subtitles/types";
import { fileNameOfPath } from "@/features/project/paths";

/** A save that succeeded. */
export interface SubtitleSaveDone {
  /** The name of the file that Rust wrote, from the path of its answer. */
  readonly fileName: string;
  /**
   * The number of the result that the save wrote: `storedResults` of the result store while it
   * held that result (`resultNumberOf`).
   */
  readonly resultNumber: number;
}

export interface SubtitleSaveState {
  /** True from the start of a save to its end. */
  readonly busy: boolean;
  /** The failure that the error dialog shows, or null while the error dialog is closed. */
  readonly failure: SubtitleSaveFailure | null;
  /** The last save that succeeded, or null. */
  readonly saved: SubtitleSaveDone | null;
}

export type SubtitleSaveStore = StoreApi<SubtitleSaveState>;

const IDLE: SubtitleSaveState = { busy: false, failure: null, saved: null };

/** Creates a store with no save. */
export function createSubtitleSaveStore(): SubtitleSaveStore {
  return createStore<SubtitleSaveState>()(() => IDLE);
}

/**
 * The store of the page. The title bar and the gate of the match prompt read it, so they know the
 * error dialog before React draws it.
 */
export const subtitleSaveStore: SubtitleSaveStore = createSubtitleSaveStore();

/** True while the error dialog of `state` is open. */
export function isSubtitleSaveErrorOpen(state: SubtitleSaveState): boolean {
  return state.failure !== null;
}

/**
 * True while a save runs or its error dialog is open. A save runs from its call until its answer
 * reaches the page: Rust checks the request, shows the save dialog of the system and writes the
 * file. The error dialog can follow each of these steps.
 */
export function isSubtitleSaveActive(state: SubtitleSaveState): boolean {
  return state.busy || state.failure !== null;
}

/** What a save reads from the result store. */
export interface SubtitleSaveResultNow {
  /** The result of the page, or null. */
  readonly result: SpeechRecognitionResult | null;
  /** The number of `result` (`resultNumberOf`), or null when there is no result. */
  readonly resultNumber: number | null;
}

export interface SubtitleSaveDependencies {
  readonly store: SubtitleSaveStore;
  /** True on the one target of the recognition of speech, macOS. */
  readonly isSupported: () => boolean;
  /** The result now and its number. */
  readonly readResult: () => SubtitleSaveResultNow;
  /** The scope of the request of a recognition that the page would make now, or null. */
  readonly readScope: () => RecognitionScope | null;
  /** The name that the save dialog suggests now, or null (`suggestedSubtitleFileName`). */
  readonly readSuggestedName: () => string | null;
  /** Sends the request to `save_subtitles` (`saveSubtitles`, which never throws). */
  readonly save: (request: SaveSubtitlesRequest) => Promise<SubtitleSaveResult>;
}

export interface SubtitleSave {
  readonly store: SubtitleSaveStore;
  /**
   * Starts a save of the result of the page, under the rules of step 1 of the module comment.
   * The promise settles at the end of the save, or at once when no save starts.
   */
  readonly start: () => Promise<void>;
  /** Closes the error dialog. */
  readonly dismissFailure: () => void;
}

/** Creates the controller over the store and the commands of `dependencies`. */
export function createSubtitleSave(
  dependencies: SubtitleSaveDependencies,
): SubtitleSave {
  const { store } = dependencies;

  const start = async (): Promise<void> => {
    if (store.getState().busy || !dependencies.isSupported()) {
      return;
    }
    const { result, resultNumber } = dependencies.readResult();
    if (
      result === null ||
      resultNumber === null ||
      !isRecognitionResultCurrent(result, dependencies.readScope())
    ) {
      return;
    }
    // The request keeps only the three keys of a cue that Rust takes.
    const request: SaveSubtitlesRequest = {
      cues: result.cues.map(({ startMs, endMs, text }) => ({ startMs, endMs, text })),
      suggestedName: dependencies.readSuggestedName(),
    };
    store.setState({ busy: true });
    let answer: SubtitleSaveResult;
    try {
      answer = await dependencies.save(request);
    } catch {
      // The client never throws. This keeps `busy` from staying true if a call throws all the
      // same, and it shows the failure with no detail, as a rejection of no known code.
      answer = { kind: "failed", failure: { code: "unknown", detail: null } };
    }
    switch (answer.kind) {
      case "saved":
        store.setState({
          busy: false,
          saved:
            dependencies.readResult().resultNumber === resultNumber
              ? { fileName: fileNameOfPath(answer.path), resultNumber }
              : null,
        });
        return;
      case "canceled":
        store.setState({ busy: false });
        return;
      case "failed":
        store.setState({ busy: false, failure: answer.failure });
        return;
    }
  };

  return {
    store,
    start,
    dismissFailure: () => {
      store.setState({ failure: null });
    },
  };
}
