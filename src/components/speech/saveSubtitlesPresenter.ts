/**
 * The texts and the controls of Save Subtitles (ADR 091, "Save Subtitles"): the item of the File
 * menu of the title bar, the button at the end of a recognition, and the catalog keys of each form
 * of the file, of each reason that disables Edited video, and of each failure code (ADR 011).
 *
 * The module has no React, DOM or store dependency.
 */

import type { EditedVideoBlock } from "@/features/speech/editedVideo/types";
import type { PieceStartsFailureCode } from "@/features/speech/pieceStarts/types";
import type { SubtitleSaveFailureCode } from "@/features/speech/subtitles/types";
import type { RecognizeSpeechPhase } from "./recognizeSpeechDialogController";
import type { SaveSubtitlesFailure } from "./saveSubtitlesDialogController";
import type { SubtitledVideo, SubtitleForm } from "./saveSubtitlesModel";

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
  editedVideo: {
    name: "saveSubtitles.editedVideo.name",
    description: "saveSubtitles.editedVideo.description",
  },
  originalVideo: {
    name: "saveSubtitles.originalVideo.name",
    description: "saveSubtitles.originalVideo.description",
  },
};

/** The reason that the dialog shows when it cannot offer the form Edited video. */
export const EDITED_VIDEO_BLOCK_KEYS: Readonly<Record<EditedVideoBlock, string>> = {
  noSegments: "saveSubtitles.editedVideo.block.noSegments",
  loadingSettings: "saveSubtitles.editedVideo.block.loadingSettings",
  settingsFailed: "saveSubtitles.editedVideo.block.settingsFailed",
  noPreset: "saveSubtitles.editedVideo.block.noPreset",
  noScope: "saveSubtitles.editedVideo.block.noScope",
  noSubtitles: "saveSubtitles.editedVideo.block.noSubtitles",
};

/** The note about the videos of the marked segments that have no subtitles. It takes `count`. */
export const VIDEOS_WITHOUT_SUBTITLES_KEY =
  "saveSubtitles.editedVideo.videosWithoutSubtitles";

/** The lead line of a failure. */
export const SUBTITLE_SAVE_ERROR_TITLE_KEY = "subtitleSaveError.title";

/** The message of each failure code of `save_subtitles`. */
export const SUBTITLE_SAVE_ERROR_KEYS: Readonly<
  Record<SubtitleSaveFailureCode, string>
> = {
  unsupportedTarget: "subtitleSaveError.unsupportedTarget",
  invalidRequest: "subtitleSaveError.invalidRequest",
  busy: "subtitleSaveError.busy",
  permissionDenied: "subtitleSaveError.permissionDenied",
  writeFailed: "subtitleSaveError.writeFailed",
  commandExecutionFailed: "subtitleSaveError.commandExecutionFailed",
  invalidResponse: "subtitleSaveError.invalidResponse",
  unknown: "subtitleSaveError.unknown",
};

/**
 * The message of each failure code of `export_piece_starts`. A code of the preparation of an export
 * has the text of the export when that text is true here. These texts can name the marked segments
 * and the export preset, because the edited video uses both. The other codes have a text of their
 * own: the text of the export says that an export stopped or names the request of an export.
 */
export const PIECE_STARTS_ERROR_KEYS: Readonly<Record<PieceStartsFailureCode, string>> =
  {
    unsupportedTarget: "subtitleSaveError.unsupportedTarget",
    invalidRequest: "pieceStartsError.invalidRequest",
    noAudio: "pieceStartsError.noAudio",
    appDataUnavailable: "exportError.appDataUnavailable",
    ffmpegPairMissing: "exportError.ffmpegPairMissing",
    ffprobeSpawnFailed: "exportError.ffprobeSpawnFailed",
    ffprobeProcessFailed: "exportError.ffprobeProcessFailed",
    ffprobeParseFailed: "exportError.ffprobeParseFailed",
    ffprobeTimedOut: "exportError.ffprobeTimedOut",
    preparationTimedOut: "pieceStartsError.preparationTimedOut",
    noSegments: "exportError.noSegments",
    // The export text says that too many segments are marked. One segment over many clips can also
    // give the code.
    tooManySegments: "pieceStartsError.tooManySegments",
    invalidSources: "pieceStartsError.invalidSources",
    invalidSegmentCount: "pieceStartsError.invalidSegmentCount",
    // The export text names the In and Out points. Rust also gives the code for other faults of the
    // plan (`RECOGNITION_ERROR_KEYS`).
    invalidSegment: "pieceStartsError.invalidSegment",
    sourcePathInvalid: "exportError.sourcePathInvalid",
    sourceNotFound: "exportError.sourceNotFound",
    sourceNotFile: "exportError.sourceNotFile",
    // `exportError.sourceRevisionMismatch` says that the export stopped.
    sourceRevisionMismatch: "exportError.sourceRevisionChanged",
    // `exportError.audioStreamChanged` says that the export stopped.
    audioStreamChanged: "loudnessError.audioStreamChanged",
    sourceFrameRateUnknown: "exportError.sourceFrameRateUnknown",
    sourceAudioRateUnknown: "exportError.sourceAudioRateUnknown",
    // The export text also names the gaps inside the audio, which this command does not read, and
    // it offers an export of the video only.
    audioGapTooLong: "pieceStartsError.audioGapTooLong",
    commandExecutionFailed: "pieceStartsError.commandExecutionFailed",
    // The export text names only the order of the segments. One segment over many clips of one
    // video can also give the code.
    piecesOutOfOrder: "pieceStartsError.piecesOutOfOrder",
    tooManySources: "pieceStartsError.tooManySources",
    invalidResponse: "pieceStartsError.invalidResponse",
    unknown: "subtitleSaveError.unknown",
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
