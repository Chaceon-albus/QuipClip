/**
 * The texts of the notice of an edit or of a deletion that changed nothing (ADR 095, "After the answer",
 * ADR 011). The function returns catalog keys, and does not call the i18n runtime.
 *
 * Four of the reasons have a complete text. After a request that failed, the notice has the same message
 * as after an import or an export (`subtitleFilesPresenter.ts`), with a title. The main window can have
 * made the change then, unless it did not take the request (`noAnswer`), and the title says so.
 *
 * The module has no React, DOM or store dependency.
 */

import {
  failureView,
  SUBTITLE_REQUEST_ERROR_KEYS,
  SUBTITLE_WORK_FAILED_KEY,
  type SubtitlesNoticeView,
} from "./subtitleFilesPresenter";
import type { SubtitleEditFailure } from "./subtitlesWindowController";

/** What the notice shows for `failure`. */
export function presentSubtitleEditFailure(
  failure: SubtitleEditFailure,
): SubtitlesNoticeView {
  switch (failure.step) {
    case "gone":
      return failureView(null, ["subtitleEditError.gone"], null);
    case "tooLong":
      return failureView(null, ["subtitleEditError.tooLong"], null);
    case "busy":
      return failureView(null, ["subtitleEditError.busy"], null);
    case "recognitionRuns":
      return failureView(null, ["subtitleEditError.recognitionRuns"], null);
    case "request":
      return failureView(
        failure.code === "noAnswer"
          ? "subtitleEditError.title"
          : "subtitleEditError.unconfirmed",
        [SUBTITLE_REQUEST_ERROR_KEYS[failure.code]],
        failure.detail,
      );
    case "work":
      return failureView(
        "subtitleEditError.unconfirmed",
        [SUBTITLE_WORK_FAILED_KEY],
        failure.detail,
      );
  }
}
