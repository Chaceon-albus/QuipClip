/**
 * The texts of Save Subtitles (ADR 085, "Save Subtitles…"): the state of the item of the File
 * menu of the title bar, the catalog key of the message of each failure code (ADR 011), and the
 * view of a save that succeeded in the Recognize Speech dialog.
 *
 * The module has no React, DOM or store dependency.
 */

import type { RecognitionScope } from "@/features/speech/recognition/types";
import { isRecognitionResultCurrent } from "@/features/speech/result/result";
import type { SpeechRecognitionResult } from "@/features/speech/result/types";
import type { SubtitleSaveFailureCode } from "@/features/speech/subtitles/types";
import type { RecognizeSpeechPhase } from "./recognizeSpeechDialogController";
import type { SubtitleSaveDone } from "./subtitleSaveController";

/** The item Save Subtitles… of the File menu of the title bar. */
export interface SaveSubtitlesMenuItemView {
  /** True on macOS. The other targets recognize no speech, so they have no item. */
  readonly shown: boolean;
  /** True on macOS while the result of the page is current (`isRecognitionResultCurrent`). */
  readonly enabled: boolean;
}

/**
 * The item of the title bar on the platform of `isMac`, for the result of the page `result` and
 * the scope of the request that the page would make now `scopeNow`.
 */
export function presentSaveSubtitlesMenuItem(
  isMac: boolean,
  result: SpeechRecognitionResult | null,
  scopeNow: RecognitionScope | null,
): SaveSubtitlesMenuItemView {
  return {
    shown: isMac,
    enabled: isMac && isRecognitionResultCurrent(result, scopeNow),
  };
}

/** The button Save Subtitles… of the Recognize Speech dialog. */
export interface SaveSubtitlesButtonView {
  /** True while the dialog shows the outcome `finished`. */
  readonly shown: boolean;
  /** True while it shows and the result of the page is current (`isRecognitionResultCurrent`). */
  readonly enabled: boolean;
}

/**
 * The button of the dialog in the phase `phase`, for the result of the page `result` and the
 * scope of the request that the page would make now `scopeNow`. The dialog reads both from the
 * stores at each render, so the button follows each change of the settings and of the timeline.
 */
export function presentSaveSubtitlesButton(
  phase: RecognizeSpeechPhase,
  result: SpeechRecognitionResult | null,
  scopeNow: RecognitionScope | null,
): SaveSubtitlesButtonView {
  const shown = phase.kind === "ended" && phase.outcome.kind === "finished";
  return { shown, enabled: shown && isRecognitionResultCurrent(result, scopeNow) };
}

/** The title of the error dialog. */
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

/**
 * The name of the file of the save that the Recognize Speech dialog shows, or null for none. The
 * dialog shows it while it shows the outcome `finished` and the result store holds the result
 * that the save wrote: `resultNumber` is the number of the result of the store now
 * (`resultNumberOf`), or null with no result. Another result that replaces that result, or a
 * removal of the result, ends it. The start of a later recognition does not: after a cancel of
 * that recognition, the dialog shows the outcome `finished` and the name again.
 */
export function savedSubtitleFileName(
  phase: RecognizeSpeechPhase,
  saved: SubtitleSaveDone | null,
  resultNumber: number | null,
): string | null {
  if (
    phase.kind !== "ended" ||
    phase.outcome.kind !== "finished" ||
    saved === null ||
    resultNumber === null ||
    saved.resultNumber !== resultNumber
  ) {
    return null;
  }
  return saved.fileName;
}
