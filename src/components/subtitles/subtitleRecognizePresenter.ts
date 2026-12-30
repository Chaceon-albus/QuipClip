/**
 * The texts of the notice when the main window did not open its Recognize Speech dialog (ADR 111, "The
 * request `recognize`", ADR 011). The function returns catalog keys, and does not call the i18n runtime.
 *
 * Each refusal has a complete text. After a request that failed, the notice has the same message as after
 * an import or an export (`subtitleFilesPresenter.ts`), with a title. The main window can have opened the
 * dialog when its answer got lost, so the title then says only that the window could not confirm it.
 *
 * The module has no React, DOM or store dependency.
 */

import {
  failureView,
  SUBTITLE_REQUEST_ERROR_KEYS,
  SUBTITLE_WORK_FAILED_KEY,
  type SubtitlesNoticeView,
} from "./subtitleFilesPresenter";
import type {
  ShownRecognizeBlock,
  SubtitleRecognizeFailure,
} from "./subtitlesWindowController";

/** The message of each reason that the notice shows. */
const BLOCK_KEYS: Readonly<Record<ShownRecognizeBlock, string>> = {
  busy: "subtitleRecognizeError.busy",
  notOnTimeline: "subtitleVideoBlock.notOnTimeline",
  noAudio: "subtitleRecognizeError.noAudio",
};

/** What the notice shows for `failure`. */
export function presentSubtitleRecognizeFailure(
  failure: SubtitleRecognizeFailure,
): SubtitlesNoticeView {
  const unconfirmed = (key: string, detail: string | null) =>
    failureView("subtitleRecognizeError.unconfirmed", [key], detail);
  switch (failure.step) {
    case "refused":
      return failureView(null, [BLOCK_KEYS[failure.reason]], null);
    case "request": {
      const key = SUBTITLE_REQUEST_ERROR_KEYS[failure.code];
      // After `noAnswer`, the main window did not take the request.
      return failure.code === "noAnswer"
        ? failureView("subtitleRecognizeError.title", [key], failure.detail)
        : unconfirmed(key, failure.detail);
    }
    case "wait":
      return unconfirmed(SUBTITLE_REQUEST_ERROR_KEYS.noAnswer, null);
    case "work":
      return unconfirmed(SUBTITLE_WORK_FAILED_KEY, failure.detail);
  }
}
