/**
 * The two numbers that name a result to the subtitle window.
 *
 * - `numberOfResult` names one stored result, so each edit changes it (ADR 094, "The import"). An
 *   import does not replace the subtitles of a video before the user agrees. The question goes to the
 *   subtitle window with the number of the result that the video has, and Replace sends that number
 *   back. The main window replaces only the result with that number. So a result that came during the
 *   question, such as the end of a recognition, starts the question again.
 * - `numberOfSubtitles` names the subtitles of one recognition or of one import (ADR 095, "The same
 *   cue"). An edit, an Undo and a Redo keep it. The list has it for each clip, and an edit names its
 *   cue with it. So an edit does not change the cue of another audio track, or of a later
 *   recognition, that has the same times.
 *
 * The numbers start again when the page loads again. The subtitle window does not live longer than the
 * page, so it holds no number of an older page.
 */

import type { SpeechRecognitionResult } from "./types";

/** The number of each result that got one. The map keeps no result in memory. */
const numbers = new WeakMap<SpeechRecognitionResult, number>();
/** The number of the subtitles of each result that came from an edit. */
const editedNumbers = new WeakMap<SpeechRecognitionResult, number>();
let last = 0;

/**
 * The number of `result`, a whole number above 0. The number belongs to the object: each call for
 * one object gives the same number, and another object has another number, also when the two hold the
 * same cues.
 */
export function numberOfResult(result: SpeechRecognitionResult): number {
  const known = numbers.get(result);
  if (known !== undefined) {
    return known;
  }
  last += 1;
  numbers.set(result, last);
  return last;
}

/**
 * The number of the subtitles of `result`, a whole number above 0: the number of the result of the
 * recognition or of the import from which the edits made `result`.
 */
export function numberOfSubtitles(result: SpeechRecognitionResult): number {
  return editedNumbers.get(result) ?? numberOfResult(result);
}

/** Gives `edited`, which an edit made from `before`, the number of the subtitles of `before`. */
export function keepNumberOfSubtitles(
  edited: SpeechRecognitionResult,
  before: SpeechRecognitionResult,
): void {
  editedNumbers.set(edited, numberOfSubtitles(before));
}
