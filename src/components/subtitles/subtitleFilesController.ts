/**
 * The import and the export of the subtitle window (ADR 094, "The import" and "The export"): the steps
 * of one task, the question before a replacement, and the notice at the end.
 *
 * One task runs at a time. It ends with its notice, and an export that wrote a file ends after step 3. A
 * start does nothing while another task runs. The start removes the notice of the task before it.
 *
 * An import:
 *
 * 1. Rust opens the open dialog of the system on this window, and reads the file.
 * 2. The main window gets the cues for the video, and stores them.
 * 3. When the video has subtitles, the main window changes nothing and gives the number of them, with
 *    the number that names the stored result, and whether it has changes that no file has. The question
 *    then shows, and Replace sends the request again with the last two facts. The main window can have
 *    another result by then, or such changes that the question did not name, and the question starts
 *    again with the facts of the new answer.
 *
 * An export:
 *
 * 1. The main window makes the cues and the suggested name of the file.
 * 2. Rust opens the save dialog of the system on this window, and writes the file. The notice shows then.
 * 3. The main window gets the number of its answer, so it knows that a file has these subtitles (ADR 095,
 *    "The changes that no file has"). It knows only its last export, so no other export starts before the
 *    answer. A report that fails gives no notice: the file is written, and the main window then still
 *    asks before it drops the changes.
 *
 * A cancel of the question or of a dialog of the system ends the task with no notice. Each other end
 * gives a notice: what the task did, or the step that failed with its failure.
 *
 * The user can close the window while a task runs. The page is gone then, and Rust and the main window
 * end their steps on their own.
 *
 * The module has no React, DOM or Tauri dependency of its own.
 */

import { createStore, type StoreApi } from "zustand/vanilla";
import type { EditedVideoBlock } from "@/features/speech/editedVideo/types";
import type { PieceStartsFailure } from "@/features/speech/pieceStarts/failure";
import {
  openSubtitleFile,
  saveSubtitles,
  type OpenSubtitleFileResult,
  type SubtitleSaveResult,
} from "@/features/speech/subtitles/client";
import {
  saveRequestOfVideo,
  type OpenSubtitleFileFailure,
  type SaveSubtitlesRequest,
  type SubtitleSaveFailure,
} from "@/features/speech/subtitles/types";
import {
  askMainWindow,
  type AskMainWindowResult,
  type OriginalVideoBlock,
  type SubtitleExportAnswer,
  type SubtitleExportRequest,
  type SubtitleImportAnswer,
  type SubtitleImportBlock,
  type SubtitleImportRequest,
  type SubtitleVideo,
  type SubtitlesExportedAnswer,
  type SubtitlesExportedRequest,
  type SubtitlesToReplace,
  type SubtitlesWindowFailure,
} from "@/features/speech/subtitlesWindow";
import { errorText } from "@/lib/errorText";

/** The question whether an import can replace the subtitles of a video. */
export interface ReplaceSubtitlesQuestion {
  readonly sourceId: string;
  /** The name of the video at the start of the import. */
  readonly videoName: string;
  /** The number of the subtitles that the video has, from the answer of the main window. */
  readonly count: number;
  /** True when these subtitles have changes that no file has, from the same answer. */
  readonly hasChanges: boolean;
  readonly fileName: string;
}

/** The step of an import that failed. */
export type SubtitleImportFailure =
  /** `open_subtitle_file` read no cues. */
  | ({ readonly step: "file" } & OpenSubtitleFileFailure)
  /** The main window refused the import, and changed nothing. */
  | { readonly step: "refused"; readonly reason: SubtitleImportBlock }
  /** The main window gave no answer that the page can read. */
  | ({ readonly step: "request" } & SubtitlesWindowFailure)
  /** The work of the main window failed. */
  | { readonly step: "work"; readonly detail: string | null };

/** The step of an export that failed. */
export type SubtitleExportFailure =
  /** The main window has no cues for the form of the request. */
  | {
      readonly step: "refused";
      readonly form: "editedVideo";
      readonly reason: EditedVideoBlock;
    }
  | {
      readonly step: "refused";
      readonly form: "originalVideo";
      readonly reason: OriginalVideoBlock;
    }
  /** `export_piece_starts` failed. */
  | ({ readonly step: "starts" } & PieceStartsFailure)
  /** The main window gave no answer that the page can read. */
  | ({ readonly step: "request" } & SubtitlesWindowFailure)
  /** The work of the main window failed. */
  | { readonly step: "work"; readonly detail: string | null }
  /** `save_subtitles` wrote no file. */
  | ({ readonly step: "file" } & SubtitleSaveFailure);

/** How the last task ended. */
export type SubtitleFilesNotice =
  | {
      readonly kind: "imported";
      /** The number of the subtitles that the import gave to the video. */
      readonly count: number;
      /** The number of the cues of the file that end at or before the first video frame. */
      readonly leftOut: number;
    }
  | {
      readonly kind: "exported";
      /** The path of the file that Rust wrote. */
      readonly path: string;
      /**
       * The number of the videos of the marked segments that have no subtitles. It is 0 for the form
       * Original video.
       */
      readonly videosWithoutSubtitles: number;
    }
  | { readonly kind: "importFailed"; readonly failure: SubtitleImportFailure }
  | { readonly kind: "exportFailed"; readonly failure: SubtitleExportFailure };

export interface SubtitleFilesState {
  /** True while a task runs, also in step 3 of an export. It disables the two buttons of the bar. */
  readonly isRunning: boolean;
  /** The open question, or null. */
  readonly question: ReplaceSubtitlesQuestion | null;
  /** The notice of the last task, or null. An export in step 3 already has its notice. */
  readonly notice: SubtitleFilesNotice | null;
}

/** What the controller calls. A test passes fakes. */
export interface SubtitleFilesDependencies {
  /** Lets the user choose a subtitle file, and reads it (`openSubtitleFile`). */
  readonly openFile?: () => Promise<OpenSubtitleFileResult>;
  /** Writes a file at a path that the user chooses (`saveSubtitles`). */
  readonly saveFile?: (request: SaveSubtitlesRequest) => Promise<SubtitleSaveResult>;
  /** Asks the main window for the cues of an export (`askMainWindow`). */
  readonly askExport?: (
    request: SubtitleExportRequest,
  ) => Promise<AskMainWindowResult<SubtitleExportAnswer>>;
  /** Says to the main window that the file of an export is written (`askMainWindow`). */
  readonly reportExport?: (
    request: SubtitlesExportedRequest,
  ) => Promise<AskMainWindowResult<SubtitlesExportedAnswer>>;
  /** Gives the cues of a file to the main window (`askMainWindow`). */
  readonly askImport?: (
    request: SubtitleImportRequest,
  ) => Promise<AskMainWindowResult<SubtitleImportAnswer>>;
}

export interface SubtitleFilesController {
  readonly store: StoreApi<SubtitleFilesState>;
  /** Imports a file for `video`. The promise resolves at the end of the task, and at once when another task runs. */
  readonly importFor: (
    video: Pick<SubtitleVideo, "sourceId" | "name">,
  ) => Promise<void>;
  /** Exports what `request` names. The promise resolves as that of `importFor`. */
  readonly exportAs: (request: SubtitleExportRequest) => Promise<void>;
  /** Replace: agrees to `question`. Nothing when it is not the open question. */
  readonly replace: (question: ReplaceSubtitlesQuestion) => void;
  /** Cancel: ends the import of `question`. Nothing when it is not the open question. */
  readonly keep: (question: ReplaceSubtitlesQuestion) => void;
  readonly closeNotice: () => void;
}

const IDLE: SubtitleFilesState = { isRunning: false, question: null, notice: null };

/** What a task gives at its end. */
interface TaskEnd {
  readonly notice: SubtitleFilesNotice | null;
  /** The number of the export whose file the task wrote, for step 3 of the export. */
  readonly written?: number;
}

/** Creates the controller of a page with no task. */
export function createSubtitleFilesController({
  openFile = () => openSubtitleFile(),
  saveFile = (request) => saveSubtitles(request),
  askExport = (request) => askMainWindow(request),
  reportExport = (request) => askMainWindow(request),
  askImport = (request) => askMainWindow(request),
}: SubtitleFilesDependencies = {}): SubtitleFilesController {
  const store = createStore<SubtitleFilesState>()(() => IDLE);
  /** Ends the wait for the answer to the open question. */
  let answerQuestion: ((agreed: boolean) => void) | null = null;

  /** Shows `question`, and waits for the answer of the user. */
  const askUser = (question: ReplaceSubtitlesQuestion): Promise<boolean> =>
    new Promise((resolve) => {
      answerQuestion = resolve;
      store.setState({ question });
    });

  const endQuestion = (question: ReplaceSubtitlesQuestion, agreed: boolean): void => {
    if (store.getState().question !== question) {
      return;
    }
    const answer = answerQuestion;
    answerQuestion = null;
    store.setState({ question: null });
    answer?.(agreed);
  };

  /** Step 3 of the export with the number `number`. It never rejects. */
  const report = async (number: number): Promise<void> => {
    try {
      const asked = await reportExport({ kind: "exported", number });
      if (asked.kind === "failed") {
        console.error("Failed to report the export of the subtitles:", asked.failure);
      } else if (asked.answer.kind !== "noted") {
        console.error("Failed to report the export of the subtitles:", asked.answer);
      }
    } catch (error) {
      console.error("Failed to report the export of the subtitles:", error);
    }
  };

  /** Runs one task to its end, unless another one runs. A task that throws is a failed one. */
  const run = async (
    task: () => Promise<TaskEnd>,
    noticeOfError: (detail: string) => SubtitleFilesNotice,
  ): Promise<void> => {
    if (store.getState().isRunning) {
      return;
    }
    store.setState({ isRunning: true, notice: null });
    let end: TaskEnd;
    try {
      end = await task();
    } catch (error) {
      console.error("Failed to import or export the subtitles:", error);
      end = { notice: noticeOfError(errorText(error)) };
    }
    const { notice, written } = end;
    store.setState({ isRunning: written !== undefined, question: null, notice });
    if (written !== undefined) {
      await report(written);
      // The user can have closed the notice in the meantime, so it stays as it is.
      store.setState({ isRunning: false });
    }
  };

  const importFailed = (failure: SubtitleImportFailure): SubtitleFilesNotice => ({
    kind: "importFailed",
    failure,
  });

  const exportFailed = (failure: SubtitleExportFailure): SubtitleFilesNotice => ({
    kind: "exportFailed",
    failure,
  });

  const runImport = async ({
    sourceId,
    name,
  }: Pick<SubtitleVideo, "sourceId" | "name">): Promise<SubtitleFilesNotice | null> => {
    const opened = await openFile();
    if (opened.kind === "canceled") {
      return null;
    }
    if (opened.kind === "failed") {
      return importFailed({ step: "file", ...opened.failure });
    }
    const { fileName, cues } = opened.file;
    let replaces: SubtitlesToReplace | null = null;
    for (;;) {
      const asked = await askImport({ kind: "import", sourceId, cues, replaces });
      if (asked.kind === "failed") {
        return importFailed({ step: "request", ...asked.failure });
      }
      const { answer } = asked;
      switch (answer.kind) {
        case "imported":
          return answer;
        case "refused":
          return importFailed({ step: "refused", reason: answer.reason });
        case "failed":
          return importFailed({ step: "work", detail: answer.detail });
        case "hasSubtitles": {
          const agreed = await askUser({
            sourceId,
            videoName: name,
            count: answer.count,
            hasChanges: answer.hasChanges,
            fileName,
          });
          if (!agreed) {
            return null;
          }
          replaces = { result: answer.result, hasChanges: answer.hasChanges };
        }
      }
    }
  };

  const runExport = async (request: SubtitleExportRequest): Promise<TaskEnd> => {
    const asked = await askExport(request);
    if (asked.kind === "failed") {
      return { notice: exportFailed({ step: "request", ...asked.failure }) };
    }
    const { answer } = asked;
    switch (answer.kind) {
      case "refused":
        return {
          notice: exportFailed(
            answer.form === "editedVideo"
              ? { step: "refused", form: answer.form, reason: answer.reason }
              : { step: "refused", form: answer.form, reason: answer.reason },
          ),
        };
      case "startsFailed":
        return { notice: exportFailed({ step: "starts", ...answer.failure }) };
      case "failed":
        return { notice: exportFailed({ step: "work", detail: answer.detail }) };
      case "ready":
        break;
    }
    // The form Edited video is always SubRip. For Original video, the request has the format.
    const file: SaveSubtitlesRequest =
      answer.form === "originalVideo" && request.form === "originalVideo"
        ? saveRequestOfVideo(request.format, answer)
        : { format: "srt", cues: answer.cues, suggestedName: answer.suggestedName };
    const saved = await saveFile(file);
    switch (saved.kind) {
      case "canceled":
        return { notice: null };
      case "failed":
        return { notice: exportFailed({ step: "file", ...saved.failure }) };
      case "saved":
        return {
          notice: {
            kind: "exported",
            path: saved.path,
            videosWithoutSubtitles:
              answer.form === "editedVideo" ? answer.videosWithoutSubtitles : 0,
          },
          written: answer.number,
        };
    }
  };

  return {
    store,
    importFor: (video) =>
      run(
        async () => ({ notice: await runImport(video) }),
        (detail) => importFailed({ step: "work", detail }),
      ),
    exportAs: (request) =>
      run(
        () => runExport(request),
        (detail) => exportFailed({ step: "work", detail }),
      ),
    replace: (question) => {
      endQuestion(question, true);
    },
    keep: (question) => {
      endQuestion(question, false);
    },
    closeNotice: () => {
      store.setState({ notice: null });
    },
  };
}
