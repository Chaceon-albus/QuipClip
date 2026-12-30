/**
 * The requests that the subtitle window sends to the main window, and their answers (ADR 094, "The
 * requests to the main window"; ADR 095, "The change in the main window"; ADR 111, "The request
 * `recognize`").
 *
 * The main window is the only owner of the results, so the subtitle window asks it for the cues of an
 * export, says when their file is written, gives it the cues of an import, and asks it for the change of
 * a cue and for the open of its Recognize Speech dialog. Rust passes a request and its answer on, and it does not read them. `requestProtocol.ts` has
 * the checked readers, and `requestClient.ts` the commands.
 *
 * `kind` names the request, and `SubtitlesAnswers` has the answers of each kind. A new kind needs a
 * member of `SubtitlesRequest`, a member of `SubtitlesAnswers`, and the two readers that
 * `requestProtocol.ts` then asks for.
 */

import type { EditedVideoBlock } from "../editedVideo/types";
import type { PieceStartsFailure } from "../pieceStarts/failure";
import type {
  SubtitleCueWire,
  SubtitleFileFacts,
  SubtitleFormat,
  SubtitlesToSave,
} from "../subtitles/types";
import type { SubtitleCueName } from "./types";

/**
 * Asks for the cues of a file (ADR 094, "The export"). The form Edited video is always SubRip. The
 * request for the form Original video names the format, because the suggested name has its extension.
 */
export type SubtitleExportRequest =
  | { readonly kind: "export"; readonly form: "editedVideo" }
  | {
      readonly kind: "export";
      readonly form: "originalVideo";
      readonly sourceId: string;
      readonly format: SubtitleFormat;
    };

/** The subtitles that an import replaces, as the question to the user names them. */
export interface SubtitlesToReplace {
  /** The number that names the stored result (`numberOfResult`). */
  readonly result: number;
  /** True when the stored result has changes that no file has (ADR 095). */
  readonly hasChanges: boolean;
}

/** Gives the cues of a file to a video (ADR 094, "The import"). */
export interface SubtitleImportRequest {
  readonly kind: "import";
  readonly sourceId: string;
  /** The cues of the file, at least one, with the times of the file (`OpenedSubtitleFile`). */
  readonly cues: readonly SubtitleCueWire[];
  /**
   * The subtitles that the user agreed to replace, from the answer `hasSubtitles`, or null before the
   * question.
   */
  readonly replaces: SubtitlesToReplace | null;
}

/**
 * Changes the text of one cue, or deletes the cue (ADR 095). It names the cue as the list does. The
 * main window cleans the text (`cleanSubtitleText`).
 */
export interface SubtitleEditRequest extends SubtitleCueName {
  readonly kind: "edit";
  /** The new text. Null deletes the cue, and so does a text that is empty when it is clean. */
  readonly text: string | null;
}

/**
 * Says that the file of an export is written (ADR 095, "The changes that no file has"). The subtitle
 * window writes the file, so the main window does not know it otherwise.
 */
export interface SubtitlesExportedRequest {
  readonly kind: "exported";
  /** The number of the answer that gave the cues of the file (`ExportNumber`). */
  readonly number: number;
}

/**
 * Asks the main window to open its Recognize Speech dialog and to come forward (ADR 111). While a
 * recognition runs, the dialog opens on that recognition, whatever the source is.
 */
export interface SubtitleRecognizeRequest {
  readonly kind: "recognize";
  /** The source of the file to recognize, or null for the recognition that runs. */
  readonly sourceId: string | null;
}

/** A request of the subtitle window. */
export type SubtitlesRequest =
  | SubtitleExportRequest
  | SubtitlesExportedRequest
  | SubtitleImportRequest
  | SubtitleEditRequest
  | SubtitleRecognizeRequest;

/**
 * The answer when the work of the main window failed in a way that has no reason of its own, or when
 * the main window could not read the request. It answers a request of each kind. It is short, so the
 * main window also sends it when the call of a large answer failed.
 */
export interface SubtitlesRequestFailed {
  readonly kind: "failed";
  /** The untranslated diagnostic (ADR 011), or null. */
  readonly detail: string | null;
}

/** Why the main window has no cues of the form Original video for an export. */
export const ORIGINAL_VIDEO_BLOCKS = ["notOnTimeline", "noSubtitles"] as const;

export type OriginalVideoBlock = (typeof ORIGINAL_VIDEO_BLOCKS)[number];

/** The number of an export, in the answer that gives its cues. */
export interface ExportNumber {
  /** It names the export in `SubtitlesExportedRequest`. The page of the main window counts them. */
  readonly number: number;
}

/** The answer to an export. `form` is the form of the request. */
export type SubtitleExportAnswer =
  | ({
      readonly kind: "ready";
      readonly form: "editedVideo";
      /** The number of the videos of the marked segments that have no subtitles. */
      readonly videosWithoutSubtitles: number;
    } & ExportNumber &
      SubtitlesToSave)
  | ({
      readonly kind: "ready";
      readonly form: "originalVideo";
    } & ExportNumber &
      SubtitlesToSave &
      SubtitleFileFacts)
  | {
      readonly kind: "refused";
      readonly form: "editedVideo";
      readonly reason: EditedVideoBlock;
    }
  | {
      readonly kind: "refused";
      readonly form: "originalVideo";
      readonly reason: OriginalVideoBlock;
    }
  /** `export_piece_starts` failed, which only the form Edited video needs. */
  | {
      readonly kind: "startsFailed";
      readonly form: "editedVideo";
      readonly failure: PieceStartsFailure;
    }
  | SubtitlesRequestFailed;

/** The answer to the report of a written file. */
export type SubtitlesExportedAnswer =
  /** The main window knows now which subtitles the file has. */
  | { readonly kind: "noted" }
  /**
   * The main window has no facts of an export with the number. It keeps those of one export only, the last
   * one that started, and only until its report. It changed nothing.
   */
  | { readonly kind: "unknownExport" }
  | SubtitlesRequestFailed;

/** Why the main window refuses an import. The result of the video stays. */
export const SUBTITLE_IMPORT_BLOCKS = [
  /** No clip on the timeline has the source. */
  "notOnTimeline",
  /** A recognition of the same audio runs. Its end would replace the imported subtitles. */
  "recognitionRuns",
  /** The probe of the source gives no start PTS. */
  "noStartPts",
  /** Each cue ends at or before the first video frame. */
  "noCueLeft",
] as const;

export type SubtitleImportBlock = (typeof SUBTITLE_IMPORT_BLOCKS)[number];

/** The answer to an import. */
export type SubtitleImportAnswer =
  /** The video has the subtitles now. */
  | {
      readonly kind: "imported";
      /** The number of the subtitles that the video has now. */
      readonly count: number;
      /** The number of the cues that end at or before the first video frame. */
      readonly leftOut: number;
    }
  /**
   * The video has subtitles that the request does not replace, and the main window changed nothing.
   * The same request with the two facts of `SubtitlesToReplace` in `replaces` replaces them. It gets
   * this answer again when the video has another result by then, and when `hasChanges` is false here
   * and the subtitles have changes that no file has by then.
   */
  | ({
      readonly kind: "hasSubtitles";
      /** The number of the subtitles of the stored result. */
      readonly count: number;
    } & SubtitlesToReplace)
  | { readonly kind: "refused"; readonly reason: SubtitleImportBlock }
  | SubtitlesRequestFailed;

/** Why the main window did not make the change of an edit. */
export const SUBTITLE_EDIT_BLOCKS = [
  /** The clip is not on the timeline, or its subtitles have another number or no such cue. */
  "gone",
  /** The clean text has more characters than `save_subtitles` takes. */
  "tooLong",
  /** The main window takes no edit now, for example while a dialog is open in it. */
  "busy",
  /** A recognition of the same audio runs. Its end would replace the changed subtitles (ADR 110). */
  "recognitionRuns",
] as const;

export type SubtitleEditBlock = (typeof SUBTITLE_EDIT_BLOCKS)[number];

/** The answer to an edit. After each one but `edited`, the subtitles are as they were. */
export type SubtitleEditAnswer =
  /**
   * The subtitles have the change. An edit that gives the same text changes nothing, and it has this
   * answer too.
   */
  | {
      readonly kind: "edited";
      /**
       * The main window made each list with this revision, or with a higher one, after the change. A list
       * with a lower revision can be older than the change. The first list from after the change can come
       * to the subtitle window before this answer or after it.
       *
       * The number says nothing when the subtitle window closed in the meantime. No page reads the answer
       * then.
       */
      readonly revision: number;
    }
  | { readonly kind: SubtitleEditBlock }
  | SubtitlesRequestFailed;

/** Why the main window did not open the Recognize Speech dialog (ADR 111). */
export const SUBTITLE_RECOGNIZE_BLOCKS = [
  /**
   * The main window takes no edit now, for example while a dialog is open in it. Or the Recognize Speech
   * dialog is open for another file.
   */
  "busy",
  /** No clip on the timeline has the source. */
  "notOnTimeline",
  /** The source has no audio track that a recognition can read. */
  "noAudio",
  /** The request names no source, no recognition runs, and no outcome waits. */
  "notRunning",
] as const;

export type SubtitleRecognizeBlock = (typeof SUBTITLE_RECOGNIZE_BLOCKS)[number];

/** The answer to the request for the Recognize Speech dialog. */
export type SubtitleRecognizeAnswer =
  /** The dialog is open, and the main window comes forward. */
  | { readonly kind: "opened" }
  | { readonly kind: "refused"; readonly reason: SubtitleRecognizeBlock }
  | SubtitlesRequestFailed;

/** The answers of each kind of request. */
export interface SubtitlesAnswers {
  readonly export: SubtitleExportAnswer;
  readonly exported: SubtitlesExportedAnswer;
  readonly import: SubtitleImportAnswer;
  readonly edit: SubtitleEditAnswer;
  readonly recognize: SubtitleRecognizeAnswer;
}

/** The answers to the request `R`. */
export type SubtitlesAnswerTo<R extends SubtitlesRequest> = SubtitlesAnswers[R["kind"]];

/** An answer of the main window. */
export type SubtitlesAnswer = SubtitlesAnswerTo<SubtitlesRequest>;
