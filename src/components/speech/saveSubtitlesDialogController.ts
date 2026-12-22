/**
 * The Save Subtitles dialog (ADR 091, "Save Subtitles"): one store, and one controller that alone
 * writes it.
 *
 * The item Save Subtitles… of the File menus opens the dialog, and so does the button Save
 * Subtitles… at the end of a recognition, with the recognized video selected. The native File menu
 * keeps its item enabled (ADR 026), so the open itself tests that a video on the timeline has a
 * result with a cue, and does nothing otherwise.
 *
 * Save runs these steps:
 *
 * 1. It does nothing while a save runs, so a second click starts no second save. It also does
 *    nothing when the form has nothing to save.
 * 2. It sends the cues of the form and the suggested name to `save_subtitles`. The page instance
 *    runs the call through `trackSystemFileDialog`, because Rust opens the save dialog of the
 *    system.
 * 3. After a save that succeeded, the dialog closes. After a cancel of the save dialog of the
 *    system, it stays open and shows nothing new (`client.ts`). After a failure, it stays open and
 *    shows the failure.
 *
 * A close does nothing while a save runs: the page cannot stop the save dialog of the system, and
 * a failure needs the dialog to show it.
 *
 * The module has no React, DOM or Tauri dependency, and it imports no page instance:
 * `saveSubtitlesDialogPage.ts` makes the dialog of the page. So the match prompt and the title bar
 * can read the store with no import cycle.
 */

import { createStore, type StoreApi } from "zustand/vanilla";
import type { SubtitleSaveResult } from "@/features/speech/subtitles/client";
import type {
  SaveSubtitlesRequest,
  SubtitleSaveFailure,
} from "@/features/speech/subtitles/types";
import {
  DEFAULT_SUBTITLE_FORM,
  saveSubtitlesRequestOf,
  selectedVideoOf,
  type SubtitledVideo,
  type SubtitleForm,
} from "./saveSubtitlesModel";

/** The phase of the dialog. */
export type SaveSubtitlesPhase =
  | { readonly kind: "closed" }
  | {
      readonly kind: "open";
      readonly form: SubtitleForm;
      /**
       * The source that the user chose in the list, or that the end of a recognition gave. Null
       * selects the first video (`selectedVideoOf`).
       */
      readonly sourceId: string | null;
      /**
       * True from the click on Save until the answer of Rust: Rust checks the request, shows the
       * save dialog of the system and writes the file.
       */
      readonly saving: boolean;
      /** The failure of the last save, or null. */
      readonly failure: SubtitleSaveFailure | null;
    };

export interface SaveSubtitlesDialogState {
  readonly phase: SaveSubtitlesPhase;
}

export type SaveSubtitlesDialogStore = StoreApi<SaveSubtitlesDialogState>;

const CLOSED: SaveSubtitlesDialogState = { phase: { kind: "closed" } };

/** Creates a store of the dialog, closed. */
export function createSaveSubtitlesDialogStore(): SaveSubtitlesDialogStore {
  return createStore<SaveSubtitlesDialogState>()(() => CLOSED);
}

/**
 * The store of the dialog of the page. The title bar and the gate of the match prompt read it, so
 * they know the dialog before React draws it.
 */
export const saveSubtitlesDialogStore: SaveSubtitlesDialogStore =
  createSaveSubtitlesDialogStore();

/** True while the dialog of `state` is open. A save runs only while it is open. */
export function isSaveSubtitlesDialogOpen(state: SaveSubtitlesDialogState): boolean {
  return state.phase.kind !== "closed";
}

export interface SaveSubtitlesDialogDependencies {
  readonly store: SaveSubtitlesDialogStore;
  /** True on the one target of the recognition of speech, macOS. */
  readonly isSupported: () => boolean;
  /** The videos on the timeline that have a result with a cue now (`subtitledVideosOf`). */
  readonly readVideos: () => readonly SubtitledVideo[];
  /** Sends the request to `save_subtitles` (`saveSubtitles`, which never throws). */
  readonly save: (request: SaveSubtitlesRequest) => Promise<SubtitleSaveResult>;
}

/** The dialog of a page. */
export interface SaveSubtitlesDialog {
  readonly store: SaveSubtitlesDialogStore;
  /**
   * Opens the dialog with the video of `sourceId` selected, or with the first video. Nothing when
   * the dialog is open, on a target with no speech recognition, or when no video on the timeline
   * has a result with a cue. Nothing either when `sourceId` names no such video.
   */
  readonly open: (sourceId?: string) => void;
  /** Selects the video of `sourceId`. Nothing while a save runs. */
  readonly chooseVideo: (sourceId: string) => void;
  /**
   * Save, by the steps of the module comment. The promise settles at the end of the save, or at
   * once when no save starts.
   */
  readonly save: () => Promise<void>;
  /** Closes the dialog. Nothing while a save runs. */
  readonly close: () => void;
}

/** Creates the dialog over `dependencies`. */
export function createSaveSubtitlesDialog(
  dependencies: SaveSubtitlesDialogDependencies,
): SaveSubtitlesDialog {
  const { store } = dependencies;

  /** The open phase with no save, or null. */
  const idlePhase = (): Extract<SaveSubtitlesPhase, { kind: "open" }> | null => {
    const { phase } = store.getState();
    return phase.kind === "open" && !phase.saving ? phase : null;
  };

  const save = async (): Promise<void> => {
    const phase = idlePhase();
    if (phase === null) {
      return;
    }
    const request = saveSubtitlesRequestOf(
      phase.form,
      selectedVideoOf(dependencies.readVideos(), phase.sourceId),
    );
    if (request === null) {
      return;
    }
    store.setState({ phase: { ...phase, saving: true, failure: null } });
    let answer: SubtitleSaveResult;
    try {
      answer = await dependencies.save(request);
    } catch {
      // The client never throws. This ends the save if a call throws all the same, and it shows
      // the failure with no detail, as a rejection of no known code.
      answer = { kind: "failed", failure: { code: "unknown", detail: null } };
    }
    // Nothing else writes the phase while a save runs.
    switch (answer.kind) {
      case "saved":
        store.setState(CLOSED);
        return;
      case "canceled":
        store.setState({ phase: { ...phase, saving: false, failure: null } });
        return;
      case "failed":
        store.setState({ phase: { ...phase, saving: false, failure: answer.failure } });
        return;
    }
  };

  return {
    store,
    open: (sourceId) => {
      if (
        !dependencies.isSupported() ||
        isSaveSubtitlesDialogOpen(store.getState()) ||
        selectedVideoOf(dependencies.readVideos(), sourceId ?? null) === null
      ) {
        return;
      }
      store.setState({
        phase: {
          kind: "open",
          form: DEFAULT_SUBTITLE_FORM,
          sourceId: sourceId ?? null,
          saving: false,
          failure: null,
        },
      });
    },
    chooseVideo: (sourceId) => {
      const phase = idlePhase();
      if (phase !== null) {
        store.setState({ phase: { ...phase, sourceId } });
      }
    },
    save,
    close: () => {
      if (idlePhase() !== null) {
        store.setState(CLOSED);
      }
    },
  };
}
