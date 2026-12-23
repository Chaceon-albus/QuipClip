/**
 * The catalog keys of what can stop a save of subtitles (ADR 011): each reason why QuipClip cannot
 * make the subtitles of the edited video, and each failure code of `save_subtitles` and of
 * `export_piece_starts`.
 *
 * The Save Subtitles dialog of the main window shows them (`saveSubtitlesPresenter.ts`), and so does
 * the notice of an export in the subtitle window (ADR 094). The page of the subtitle window must not
 * reach the modules of the editor, so this module imports only the types of the codes.
 */

import type { EditedVideoBlock } from "@/features/speech/editedVideo/types";
import type { PieceStartsFailureCode } from "@/features/speech/pieceStarts/failure";
import type { SubtitleSaveFailureCode } from "@/features/speech/subtitles/types";

/** The reason why QuipClip cannot save the form Edited video now. */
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
