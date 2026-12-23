/**
 * The requests that the subtitle window sends to the main window, and their answers (ADR 094, "The
 * requests to the main window").
 *
 * The main window is the only owner of the results, so the subtitle window asks it for the cues of an
 * export, and gives it the cues of an import. Rust passes a request and its answer on, and it does
 * not read them. `requestProtocol.ts` has the checked readers, and `requestClient.ts` the commands.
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

/** Gives the cues of a file to a video (ADR 094, "The import"). */
export interface SubtitleImportRequest {
  readonly kind: "import";
  readonly sourceId: string;
  /** The cues of the file, at least one, with the times of the file (`OpenedSubtitleFile`). */
  readonly cues: readonly SubtitleCueWire[];
  /**
   * The number of the result that the user agreed to replace (`numberOfResult`), or null before the
   * question.
   */
  readonly replaces: number | null;
}

/** A request of the subtitle window. */
export type SubtitlesRequest = SubtitleExportRequest | SubtitleImportRequest;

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

/** The answer to an export. `form` is the form of the request. */
export type SubtitleExportAnswer =
  | ({
      readonly kind: "ready";
      readonly form: "editedVideo";
      /** The number of the videos of the marked segments that have no subtitles. */
      readonly videosWithoutSubtitles: number;
    } & SubtitlesToSave)
  | ({
      readonly kind: "ready";
      readonly form: "originalVideo";
    } & SubtitlesToSave &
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
   * The same request with `replaces` set to `result` replaces them.
   */
  | {
      readonly kind: "hasSubtitles";
      /** The number of the subtitles of the stored result. */
      readonly count: number;
      /** The number that names the stored result (`numberOfResult`). */
      readonly result: number;
    }
  | { readonly kind: "refused"; readonly reason: SubtitleImportBlock }
  | SubtitlesRequestFailed;

/** The answers of each kind of request. */
export interface SubtitlesAnswers {
  readonly export: SubtitleExportAnswer;
  readonly import: SubtitleImportAnswer;
}

/** The answers to the request `R`. */
export type SubtitlesAnswerTo<R extends SubtitlesRequest> = SubtitlesAnswers[R["kind"]];

/** An answer of the main window. */
export type SubtitlesAnswer = SubtitlesAnswerTo<SubtitlesRequest>;
