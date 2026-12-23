/**
 * The two numbers that name a result to the subtitle window, and the first result of a chain of edits.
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
 * `firstResultOf` gives the result of the recognition or of the import from which the edits made a
 * result. `numberOfSubtitles` is the number of that result, and the changes of the user are the
 * difference from it (`unexported.ts`).
 *
 * The numbers start again when the page loads again. The subtitle window does not live longer than the
 * page, so it holds no number of an older page.
 */

import type { SpeechRecognitionResult } from "./types";

/** The number of each result that got one. The map keeps no result in memory. */
const numbers = new WeakMap<SpeechRecognitionResult, number>();
/** The first result of the chain of each result that came from an edit. */
const firstResults = new WeakMap<SpeechRecognitionResult, SpeechRecognitionResult>();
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
 * The result of the recognition or of the import from which the edits made `result`. It is `result`
 * itself when no edit made it.
 */
export function firstResultOf(
  result: SpeechRecognitionResult,
): SpeechRecognitionResult {
  return firstResults.get(result) ?? result;
}

/**
 * The number of the subtitles of `result`, a whole number above 0: the number of its first result
 * (`firstResultOf`).
 */
export function numberOfSubtitles(result: SpeechRecognitionResult): number {
  return numberOfResult(firstResultOf(result));
}

/** Gives `edited`, which an edit made from `before`, the first result of `before`. */
export function keepFirstResult(
  edited: SpeechRecognitionResult,
  before: SpeechRecognitionResult,
): void {
  firstResults.set(edited, firstResultOf(before));
}
