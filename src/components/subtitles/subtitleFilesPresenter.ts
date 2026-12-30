/**
 * The texts of an import and of an export of the subtitle window (ADR 094, ADR 011): the notice at the
 * end of a task, and the question before a replacement. The functions return catalog keys, and do not
 * call the i18n runtime.
 *
 * A fact that the Save Subtitles dialog of the main window also shows has the same message here
 * (`subtitleFailureKeys.ts`).
 *
 * A failed import does not always leave the subtitles as they were. When the main window gave no
 * answer that the page can read, or when its work failed, the import can be complete. The notice then
 * does not say that QuipClip could not import the subtitles. The code `noAnswer` is the exception: the
 * main window did not take the request, and it cannot take it later.
 *
 * The module has no React, DOM or store dependency.
 */

import {
  EDITED_VIDEO_BLOCK_KEYS,
  PIECE_STARTS_ERROR_KEYS,
  SUBTITLE_SAVE_ERROR_KEYS,
  SUBTITLE_SAVE_ERROR_TITLE_KEY,
  VIDEOS_WITHOUT_SUBTITLES_KEY,
} from "@/components/speech/subtitleFailureKeys";
import type { OpenSubtitleFileFailureCode } from "@/features/speech/subtitles/types";
import type {
  OriginalVideoBlock,
  SubtitleImportBlock,
  SubtitleVideo,
  SubtitlesWindowFailureCode,
} from "@/features/speech/subtitlesWindow";
import type { MessageValues } from "@/i18n/countOptions";
import { splitFilePath } from "@/lib/fileName";
import type {
  ReplaceSubtitlesQuestion,
  SubtitleExportFailure,
  SubtitleFilesNotice,
  SubtitleImportFailure,
} from "./subtitleFilesController";

/** One text of the catalog, with its values. */
export interface SubtitleFilesText {
  readonly key: string;
  readonly values?: MessageValues;
}

/**
 * What the notice shows. An edit and a request for a recognition have the same notice
 * (`subtitleEditPresenter.ts`, `subtitleRecognizePresenter.ts`).
 */
export interface SubtitlesNoticeView {
  /** `success` is a status, and `failure` is an alert. */
  readonly tone: "success" | "failure";
  /** The first line of a failure, or null when the sentences after it say all. */
  readonly title: SubtitleFilesText | null;
  /** The sentences after it, at least one. */
  readonly texts: readonly SubtitleFilesText[];
  /** The path of the file that Rust wrote, or null. The notice shows only the name of the file. */
  readonly path: string | null;
  /** The untranslated diagnostic (ADR 011), or null. */
  readonly detail: string | null;
}

/** The message of each failure code of `open_subtitle_file`. */
export const OPEN_SUBTITLE_FILE_ERROR_KEYS: Readonly<
  Record<OpenSubtitleFileFailureCode, string>
> = {
  unsupportedTarget: "subtitleImportError.unsupportedTarget",
  readFailed: "subtitleImportError.readFailed",
  fileTooLarge: "subtitleImportError.fileTooLarge",
  notText: "subtitleImportError.notText",
  invalidFile: "subtitleImportError.invalidFile",
  newerVersion: "subtitleImportError.newerVersion",
  noSubtitles: "subtitleImportError.noSubtitles",
  commandExecutionFailed: "subtitleImportError.commandExecutionFailed",
  invalidResponse: "subtitleImportError.invalidResponse",
  unknown: "subtitleImportError.unknown",
};

/** The message of each reason why the main window refuses an import. */
export const SUBTITLE_IMPORT_BLOCK_KEYS: Readonly<Record<SubtitleImportBlock, string>> =
  {
    notOnTimeline: "subtitleVideoBlock.notOnTimeline",
    recognitionRuns: "subtitleImportError.block.recognitionRuns",
    noStartPts: "subtitleImportError.block.noStartPts",
    noCueLeft: "subtitleImportError.block.noCueLeft",
  };

/** The message of each reason why the main window has no cues of the form Original video. */
export const ORIGINAL_VIDEO_BLOCK_KEYS: Readonly<Record<OriginalVideoBlock, string>> = {
  notOnTimeline: "subtitleVideoBlock.notOnTimeline",
  noSubtitles: "subtitleVideoBlock.noSubtitles",
};

/** The message of each failure code of a request to the main window. */
export const SUBTITLE_REQUEST_ERROR_KEYS: Readonly<
  Record<SubtitlesWindowFailureCode, string>
> = {
  unsupportedTarget: "subtitleRequestError.unsupportedTarget",
  invalidRequest: "subtitleRequestError.invalidRequest",
  superseded: "subtitleRequestError.superseded",
  closed: "subtitleRequestError.closed",
  windowUnavailable: "subtitleRequestError.windowUnavailable",
  noAnswer: "subtitleRequestError.noAnswer",
  invalidResponse: "subtitleRequestError.invalidResponse",
  unknown: "subtitleRequestError.unknown",
};

/** The message for work of the main window that failed. */
export const SUBTITLE_WORK_FAILED_KEY = "subtitleRequestError.workFailed";

/** The view of a failure with its title, its messages and its diagnostic. */
export function failureView(
  titleKey: string | null,
  messageKeys: readonly string[],
  detail: string | null,
): SubtitlesNoticeView {
  return {
    tone: "failure",
    title: titleKey === null ? null : { key: titleKey },
    texts: messageKeys.map((key) => ({ key })),
    path: null,
    // An empty diagnostic says nothing.
    detail: detail === "" ? null : detail,
  };
}

function presentImportFailure(failure: SubtitleImportFailure): SubtitlesNoticeView {
  const failed = (key: string, detail: string | null) =>
    failureView("subtitleImportError.title", [key], detail);
  const unconfirmed = (key: string, detail: string | null) =>
    failureView(
      "subtitleImportError.unconfirmed",
      [key, "subtitleImportError.unconfirmedHint"],
      detail,
    );
  switch (failure.step) {
    case "file":
      return failed(OPEN_SUBTITLE_FILE_ERROR_KEYS[failure.code], failure.detail);
    case "refused":
      return failed(SUBTITLE_IMPORT_BLOCK_KEYS[failure.reason], null);
    case "request": {
      const key = SUBTITLE_REQUEST_ERROR_KEYS[failure.code];
      return failure.code === "noAnswer"
        ? failed(key, failure.detail)
        : unconfirmed(key, failure.detail);
    }
    case "work":
      return unconfirmed(SUBTITLE_WORK_FAILED_KEY, failure.detail);
  }
}

/** The message and the diagnostic of a failed export. */
function exportFailureOf(
  failure: SubtitleExportFailure,
): readonly [key: string, detail: string | null] {
  switch (failure.step) {
    case "refused":
      return [
        failure.form === "editedVideo"
          ? EDITED_VIDEO_BLOCK_KEYS[failure.reason]
          : ORIGINAL_VIDEO_BLOCK_KEYS[failure.reason],
        null,
      ];
    case "starts":
      return [PIECE_STARTS_ERROR_KEYS[failure.code], failure.detail];
    case "request":
      return [SUBTITLE_REQUEST_ERROR_KEYS[failure.code], failure.detail];
    case "work":
      return [SUBTITLE_WORK_FAILED_KEY, failure.detail];
    case "file":
      return [SUBTITLE_SAVE_ERROR_KEYS[failure.code], failure.detail];
  }
}

/** What the notice shows for the end `notice` of a task. */
export function presentSubtitleFilesNotice(
  notice: SubtitleFilesNotice,
): SubtitlesNoticeView {
  switch (notice.kind) {
    case "imported": {
      const { count, leftOut } = notice;
      return {
        tone: "success",
        title: null,
        texts: [
          { key: "subtitlesWindow.notice.imported", values: { count } },
          ...(leftOut > 0
            ? [{ key: "subtitlesWindow.notice.leftOut", values: { count: leftOut } }]
            : []),
        ],
        path: null,
        detail: null,
      };
    }
    case "exported": {
      const { path, videosWithoutSubtitles } = notice;
      return {
        tone: "success",
        title: null,
        texts: [
          {
            key: "subtitlesWindow.notice.saved",
            values: { name: splitFilePath(path)?.name ?? path },
          },
          ...(videosWithoutSubtitles > 0
            ? [
                {
                  key: VIDEOS_WITHOUT_SUBTITLES_KEY,
                  values: { count: videosWithoutSubtitles },
                },
              ]
            : []),
        ],
        path,
        detail: null,
      };
    }
    case "importFailed":
      return presentImportFailure(notice.failure);
    case "exportFailed": {
      const [key, detail] = exportFailureOf(notice.failure);
      return failureView(SUBTITLE_SAVE_ERROR_TITLE_KEY, [key], detail);
    }
  }
}

/** The text of the question before a replacement. */
export interface ReplaceQuestionView {
  /** What the video has. */
  readonly current: SubtitleFilesText;
  /** That these subtitles have changes that no file has (ADR 095), or null when they have none. */
  readonly changes: SubtitleFilesText | null;
  /**
   * What Replace does. It gives no number: the import can leave out a subtitle of the file, and only the
   * main window knows which ones.
   */
  readonly incoming: SubtitleFilesText;
}

/**
 * The text of the question. `videos` holds the videos of the timeline now. The name of a video can
 * change after the start of the import, for example when another video with the same name comes.
 */
export function presentReplaceQuestion(
  question: ReplaceSubtitlesQuestion,
  videos: readonly SubtitleVideo[],
): ReplaceQuestionView {
  const video = videos.find(({ sourceId }) => sourceId === question.sourceId);
  return {
    current: {
      key: "subtitlesWindow.replace.current",
      values: { name: video?.name ?? question.videoName, count: question.count },
    },
    changes: question.hasChanges ? { key: "subtitlesWindow.replace.changes" } : null,
    incoming: {
      key: "subtitlesWindow.replace.incoming",
      values: { name: question.fileName },
    },
  };
}
