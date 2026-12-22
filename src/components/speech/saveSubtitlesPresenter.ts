/**
 * The texts and the controls of Save Subtitles (ADR 091, "Save Subtitles"): the item of the File
 * menu of the title bar, the button at the end of a recognition, and the catalog keys of each form
 * of the file and of each failure code (ADR 011).
 *
 * The module has no React, DOM or store dependency.
 */

import type { SubtitleSaveFailureCode } from "@/features/speech/subtitles/types";
import type { RecognizeSpeechPhase } from "./recognizeSpeechDialogController";
import type { SubtitledVideo, SubtitleForm } from "./saveSubtitlesModel";

/** The item Save Subtitles… of the File menu of the title bar. */
export interface SaveSubtitlesMenuItemView {
  /** True on macOS. The other targets recognize no speech, so they have no item. */
  readonly shown: boolean;
  /** True on macOS while a video on the timeline has a result with a cue. */
  readonly enabled: boolean;
}

/** The item of the title bar on the platform of `isMac`, for the videos of `subtitledVideosOf`. */
export function presentSaveSubtitlesMenuItem(
  isMac: boolean,
  videos: readonly SubtitledVideo[],
): SaveSubtitlesMenuItemView {
  return { shown: isMac, enabled: isMac && videos.length > 0 };
}

/** The button Save Subtitles… of the Recognize Speech dialog. */
export interface SaveSubtitlesButtonView {
  /** True while the dialog shows the outcome `finished`. */
  readonly shown: boolean;
  /** True while it shows and Save Subtitles can save the result of that recognition. */
  readonly enabled: boolean;
}

/**
 * The button of the Recognize Speech dialog in the phase `phase`, for the video of the source
 * `sourceId` and the videos of `subtitledVideosOf`. After a recognition that found no subtitle,
 * the video has nothing to save, so the button is not enabled. It is not enabled either when the
 * source has another result now, as after a change of its audio track.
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
  originalVideo: {
    name: "saveSubtitles.originalVideo.name",
    description: "saveSubtitles.originalVideo.description",
  },
};

/** The lead line of a failure. */
export const SUBTITLE_SAVE_ERROR_TITLE_KEY = "subtitleSaveError.title";

/** The message of each failure code. */
export const SUBTITLE_SAVE_ERROR_KEYS: Readonly<
  Record<SubtitleSaveFailureCode, string>
> = {
  unsupportedTarget: "subtitleSaveError.unsupportedTarget",
  invalidRequest: "subtitleSaveError.invalidRequest",
  permissionDenied: "subtitleSaveError.permissionDenied",
  writeFailed: "subtitleSaveError.writeFailed",
  commandExecutionFailed: "subtitleSaveError.commandExecutionFailed",
  invalidResponse: "subtitleSaveError.invalidResponse",
  unknown: "subtitleSaveError.unknown",
};
