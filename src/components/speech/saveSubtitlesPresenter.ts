/**
 * The texts and the controls of Save Subtitles (ADR 091, "Save Subtitles"): the item of the File
 * menu of the title bar, the button at the end of a recognition, and the catalog keys of each form
 * of the file and of a failure (ADR 011). `subtitleFailureKeys.ts` has the key of each reason that
 * disables Edited video and of each failure code.
 *
 * The module has no React, DOM or store dependency.
 */

import type { RecognizeSpeechPhase } from "./recognizeSpeechDialogController";
import type { SaveSubtitlesFailure } from "./saveSubtitlesDialogController";
import type { SubtitledVideo, SubtitleForm } from "./saveSubtitlesModel";
import {
  PIECE_STARTS_ERROR_KEYS,
  SUBTITLE_SAVE_ERROR_KEYS,
} from "./subtitleFailureKeys";

/** The item Save Subtitles… of the File menu of the title bar. */
export interface SaveSubtitlesMenuItemView {
  /** True when the platform recognizes speech (`isSpeechPlatform`). Else there is no item. */
  readonly shown: boolean;
  /** True while the item shows and a video on the timeline has a result with a cue. */
  readonly enabled: boolean;
}

/**
 * The item of the title bar for the videos of `subtitledVideosOf`. `recognizesSpeech` says whether
 * the platform recognizes speech (`isSpeechPlatform`).
 */
export function presentSaveSubtitlesMenuItem(
  recognizesSpeech: boolean,
  videos: readonly SubtitledVideo[],
): SaveSubtitlesMenuItemView {
  return { shown: recognizesSpeech, enabled: recognizesSpeech && videos.length > 0 };
}

/** The button Save Subtitles… of the Recognize Speech dialog. */
export interface SaveSubtitlesButtonView {
  /** True while the dialog shows the outcome `finished`. */
  readonly shown: boolean;
  /** True while it shows and the video has a subtitle for the audio that the recognition read. */
  readonly enabled: boolean;
}

/**
 * The button of the Recognize Speech dialog in the phase `phase`, for the video of the source
 * `sourceId` and the videos of `subtitledVideosOf`.
 *
 * The button is enabled while the source has a subtitle for the audio that the recognition read. That
 * subtitle can come from an import after the recognition (ADR 094). The button is not enabled while the
 * source has another audio track than the one that the recognition read.
 */
export function presentSaveSubtitlesButton(
  phase: RecognizeSpeechPhase,
  sourceId: string,
  videos: readonly SubtitledVideo[],
): SaveSubtitlesButtonView {
  if (phase.kind !== "ended" || phase.outcome.kind !== "finished") {
    return { shown: false, enabled: false };
  }
  const { audioKey } = phase.outcome;
  return {
    shown: true,
    enabled: videos.some(
      (video) => video.sourceId === sourceId && video.result.audioKey === audioKey,
    ),
  };
}

/** The name and the description of each form of the file. */
export const SUBTITLE_FORM_KEYS: Readonly<
  Record<SubtitleForm, { readonly name: string; readonly description: string }>
> = {
  editedVideo: {
    name: "saveSubtitles.editedVideo.name",
    description: "saveSubtitles.editedVideo.description",
  },
  originalVideo: {
    name: "saveSubtitles.originalVideo.name",
    description: "saveSubtitles.originalVideo.description",
  },
};

/** The message of `failure`, from the codes of the command that failed. */
export function saveSubtitlesFailureKey(failure: SaveSubtitlesFailure): string {
  switch (failure.step) {
    case "starts":
      return PIECE_STARTS_ERROR_KEYS[failure.code];
    case "file":
      return SUBTITLE_SAVE_ERROR_KEYS[failure.code];
  }
}
