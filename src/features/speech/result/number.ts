/**
 * The numbers that name the results to the subtitle window (ADR 094, "The import").
 *
 * An import does not replace the subtitles of a video before the user agrees. The question goes to
 * the subtitle window with the number of the result that the video has, and Replace sends that number
 * back. The main window replaces only the result with that number. So a result that came during the
 * question, such as the end of a recognition, starts the question again.
 */

import type { SpeechRecognitionResult } from "./types";

/** The number of each result that got one. The map keeps no result in memory. */
const numbers = new WeakMap<SpeechRecognitionResult, number>();

let last = 0;

/**
 * The number of `result`, a whole number above 0. The number belongs to the object: each call for
 * one object gives the same number, and another object has another number, also when the two hold the
 * same cues. The numbers start again when the page loads again. The subtitle window does not live
 * longer than the page, so it holds no number of an older page.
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
