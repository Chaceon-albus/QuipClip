/**
 * The Save Subtitles dialog (ADR 091, "Save Subtitles"): one store, and one controller that alone
 * writes it.
 *
 * The item Save Subtitles… of the File menus opens the dialog, and so does the button Save
 * Subtitles… at the end of a recognition, with the recognized video selected in the list of
 * Original video. The native File menu keeps its item enabled (ADR 026), so the open itself tests
 * that a video on the timeline has a result with a cue, and does nothing otherwise. The open reads
 * the settings when the page has none, because Edited video needs an export preset.
 *
 * The store keeps the form that the user chose, not the form that the dialog selects:
 * `selectedFormOf` gives that one from the choice and from what the page can save at that moment.
 * So the end of the read of the settings can change the selection.
 *
 * A change of the results of the page cannot, for example the end of a recognition behind the editor
 * (ADR 110). When the selected form would change, the store keeps that form as if the user chose it
 * (`resultsChanged`), so the dialog selects the other form only while that one is disabled. The start
 * of a save does the same, because the results can change during the save. The store also keeps the
 * video of the open.
 *
 * Save runs these steps:
 *
 * 1. It does nothing while a save runs, so a second click starts no second save. It also does
 *    nothing when the selected form has nothing to save.
 * 2. It reads what the page can save one time (`readOffer`). All facts of this save come from that
 *    read, so a later change of a store does not change the file.
 * 3. For Edited video only, it asks Rust for the start of each piece of the export
 *    (`export_piece_starts`). The user can close the dialog during this step. Save then ignores
 *    the answer, also when the dialog is open again when the answer comes.
 * 4. It sends the cues of the form and the suggested name to `save_subtitles`. The page instance
 *    runs the call through `trackSystemFileDialog`, because Rust opens the save dialog of the
 *    system.
 * 5. After a save that succeeded, it reports the subtitles that the file has, from the read of step 2
 *    (`noteExport`; ADR 095, "The changes that no file has"), and the dialog closes. After a cancel of
 *    the save dialog of the system, it stays open and shows nothing new (`client.ts`). After a failure
 *    of step 3 or 4, it stays open and shows the failure.
 *
 * A close does nothing during step 4: the page cannot stop the save dialog of the system, and a
 * failure needs the dialog to show it.
 *
 * The module has no React, DOM or Tauri dependency, and it imports no page instance:
 * `saveSubtitlesDialogPage.ts` makes the dialog of the page. So the match prompt and the title bar
 * can read the store with no import cycle.
 */

import { createStore, type StoreApi } from "zustand/vanilla";
import type { PieceStartsResult } from "@/features/speech/pieceStarts/client";
import type {
  PieceStartsFailure,
  PieceStartsRequest,
} from "@/features/speech/pieceStarts/types";
import type { ExportedSubtitles } from "@/features/speech/result/unexported";
import type { SubtitleSaveResult } from "@/features/speech/subtitles/client";
import type {
  SaveSubtitlesRequest,
  SubtitleSaveFailure,
} from "@/features/speech/subtitles/types";
import {
  editedVideoRequest,
  exportedOriginalVideo,
  originalVideoRequest,
  selectedFormOf,
  selectedVideoOf,
  type EditedVideoChoice,
  type SaveSubtitlesOffer,
  type SubtitleForm,
} from "./saveSubtitlesModel";

/** The step of a save that runs: the read of the starts of the pieces, or `save_subtitles`. */
export type SaveSubtitlesStep = "starts" | "file";

/** A failed save: the step that failed, and the failure of its command. */
export type SaveSubtitlesFailure =
  | ({ readonly step: "starts" } & PieceStartsFailure)
  | ({ readonly step: "file" } & SubtitleSaveFailure);

/** The phase of the dialog. */
export type SaveSubtitlesPhase =
  | { readonly kind: "closed" }
  | {
      readonly kind: "open";
      /**
       * The form that the user chose, or that the dialog keeps after a change of the results or a save.
       * Null before that (`selectedFormOf`).
       */
      readonly form: SubtitleForm | null;
      /**
       * The source that the user chose in the list, that the end of a recognition gave, or that was the
       * first one at the open. A recognition behind the editor can end while the dialog is open, and
       * give another first video (ADR 110). The selection stays then.
       */
      readonly sourceId: string;
      /** True when the end of a recognition opened the dialog with its source. */
      readonly fromRecognition: boolean;
      /** The step of the save that runs, or null. */
      readonly saving: SaveSubtitlesStep | null;
      /** The failure of the last save, or null. */
      readonly failure: SaveSubtitlesFailure | null;
    };

type OpenPhase = Extract<SaveSubtitlesPhase, { kind: "open" }>;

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

/** True while the dialog of `state` is open. A save dialog of the system needs it open. */
export function isSaveSubtitlesDialogOpen(state: SaveSubtitlesDialogState): boolean {
  return state.phase.kind !== "closed";
}

export interface SaveSubtitlesDialogDependencies {
  readonly store: SaveSubtitlesDialogStore;
  /**
   * True on a platform that recognizes speech (`isSpeechPlatform`). The dialog opens only there.
   */
  readonly isSupported: () => boolean;
  /** Reads the settings when the page has none (`loadSettingsWhenMissing`). */
  readonly loadSettings: () => void;
  /** What the page can save now. */
  readonly readOffer: () => SaveSubtitlesOffer;
  /** The suggested name of the file of the edited video now (`suggestedSubtitleFileName`). */
  readonly readEditedVideoName: () => string | null;
  /** Asks `export_piece_starts` for the starts (`readPieceStarts`, which never throws). */
  readonly readStarts: (request: PieceStartsRequest) => Promise<PieceStartsResult>;
  /** Sends the request to `save_subtitles` (`saveSubtitles`, which never throws). */
  readonly save: (request: SaveSubtitlesRequest) => Promise<SubtitleSaveResult>;
  /** Keeps the subtitles that a written file has (`RecognitionResultActions.noteExport`). */
  readonly noteExport: (exported: readonly ExportedSubtitles[]) => void;
}

/** The dialog of a page. */
export interface SaveSubtitlesDialog {
  readonly store: SaveSubtitlesDialogStore;
  /**
   * Opens the dialog with the video of `sourceId` selected, or with the first video, and with no
   * choice of a form. Nothing when the dialog is open, on a target with no speech recognition, or
   * when no video on the timeline has a result with a cue. Nothing either when `sourceId` names no
   * such video.
   */
  readonly open: (sourceId?: string) => void;
  /**
   * Takes a change of the results of the page: `before` and `after` are what the page can save on its
   * two sides. The selected form stays selected while `after` has it enabled. Nothing while a save
   * runs, because the store keeps the form of the save.
   */
  readonly resultsChanged: (
    before: SaveSubtitlesOffer,
    after: SaveSubtitlesOffer,
  ) => void;
  /** Chooses `form`. Nothing while a save runs. */
  readonly chooseForm: (form: SubtitleForm) => void;
  /**
   * Selects the video of `sourceId`. The list belongs to Original video, so this also chooses that
   * form. Nothing while a save runs.
   */
  readonly chooseVideo: (sourceId: string) => void;
  /**
   * Save, by the steps of the module comment. The promise settles at the end of the save, or at
   * once when no save starts.
   */
  readonly save: () => Promise<void>;
  /** Closes the dialog. Nothing while `save_subtitles` runs. */
  readonly close: () => void;
}

/** Creates the dialog over `dependencies`. */
export function createSaveSubtitlesDialog(
  dependencies: SaveSubtitlesDialogDependencies,
): SaveSubtitlesDialog {
  const { store } = dependencies;

  /** The open phase with no save, or null. */
  const idlePhase = (): OpenPhase | null => {
    const { phase } = store.getState();
    return phase.kind === "open" && phase.saving === null ? phase : null;
  };

  /**
   * Step 4 and step 5. `phase` is the phase before the save, and `exported` the subtitles that the file
   * of `request` has.
   */
  const saveFile = async (
    phase: OpenPhase,
    request: SaveSubtitlesRequest,
    exported: readonly ExportedSubtitles[],
  ): Promise<void> => {
    store.setState({ phase: { ...phase, saving: "file", failure: null } });
    let answer: SubtitleSaveResult;
    try {
      answer = await dependencies.save(request);
    } catch {
      // The client never throws. This ends the save if a call throws all the same, and it shows
      // the failure with no detail, as a rejection of no known code.
      answer = { kind: "failed", failure: { code: "unknown", detail: null } };
    }
    // Nothing else writes the phase while `save_subtitles` runs.
    switch (answer.kind) {
      case "saved":
        dependencies.noteExport(exported);
        store.setState(CLOSED);
        return;
      case "canceled":
        store.setState({ phase: { ...phase, saving: null, failure: null } });
        return;
      case "failed":
        store.setState({
          phase: {
            ...phase,
            saving: null,
            failure: { step: "file", ...answer.failure },
          },
        });
        return;
    }
  };

  /** Step 3 for the edited video, and then the steps of `saveFile`. */
  const saveEditedVideo = async (
    phase: OpenPhase,
    { scope, parts, exported }: Extract<EditedVideoChoice, { kind: "ready" }>,
  ): Promise<void> => {
    const suggestedName = dependencies.readEditedVideoName();
    const waiting: OpenPhase = { ...phase, saving: "starts", failure: null };
    store.setState({ phase: waiting });
    let answer: PieceStartsResult;
    try {
      answer = await dependencies.readStarts(scope);
    } catch {
      // As in `saveFile`: the client never throws.
      answer = { kind: "failed", failure: { code: "unknown", detail: null } };
    }
    // Only a close replaces this phase object while the read runs, and a new open makes another
    // one. So the object tells whether this save still owns the dialog.
    if (store.getState().phase !== waiting) {
      return;
    }
    if (answer.kind === "failed") {
      store.setState({
        phase: {
          ...phase,
          saving: null,
          failure: { step: "starts", ...answer.failure },
        },
      });
      return;
    }
    await saveFile(
      phase,
      editedVideoRequest(parts, answer.starts, suggestedName),
      exported,
    );
  };

  const save = async (): Promise<void> => {
    const idle = idlePhase();
    if (idle === null) {
      return;
    }
    const offer = dependencies.readOffer();
    const phase: OpenPhase = { ...idle, form: selectedFormOf(idle.form, offer) };
    switch (phase.form) {
      case "editedVideo":
        if (offer.editedVideo.kind === "ready") {
          await saveEditedVideo(phase, offer.editedVideo);
        }
        return;
      case "originalVideo": {
        const video = selectedVideoOf(offer.videos, phase.sourceId);
        if (video !== null) {
          // The dialog writes SubRip only (ADR 094).
          await saveFile(
            phase,
            originalVideoRequest(video, "srt"),
            exportedOriginalVideo(video),
          );
        }
        return;
      }
    }
  };

  /** Writes `change` into the open phase with no save, and does nothing in another phase. */
  const choose = (change: Partial<Pick<OpenPhase, "form" | "sourceId">>): void => {
    const phase = idlePhase();
    if (phase !== null) {
      store.setState({ phase: { ...phase, ...change } });
    }
  };

  return {
    store,
    open: (sourceId) => {
      if (!dependencies.isSupported() || isSaveSubtitlesDialogOpen(store.getState())) {
        return;
      }
      const video = selectedVideoOf(dependencies.readOffer().videos, sourceId ?? null);
      if (video === null) {
        return;
      }
      dependencies.loadSettings();
      store.setState({
        phase: {
          kind: "open",
          form: null,
          sourceId: video.sourceId,
          fromRecognition: sourceId !== undefined,
          saving: null,
          failure: null,
        },
      });
    },
    resultsChanged: (before, after) => {
      const phase = idlePhase();
      if (phase === null) {
        return;
      }
      const form = selectedFormOf(phase.form, before);
      if (form !== selectedFormOf(phase.form, after)) {
        choose({ form });
      }
    },
    chooseForm: (form) => {
      choose({ form });
    },
    chooseVideo: (sourceId) => {
      choose({ form: "originalVideo", sourceId });
    },
    save,
    close: () => {
      const { phase } = store.getState();
      if (phase.kind === "open" && phase.saving !== "file") {
        store.setState(CLOSED);
      }
    },
  };
}
