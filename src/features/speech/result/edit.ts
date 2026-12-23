/**
 * The change of the text of one cue, and the deletion of one cue (ADR 095, "The change in the main
 * window").
 *
 * The change gives a new result, because the results are immutable. The key, the engine, the language,
 * the times and each other cue stay, and the new result keeps the first result of the chain
 * (`firstResultOf`), and so the number of the subtitles. The store holds the result before the change
 * for Undo.
 *
 * The module has no React, DOM or store dependency.
 */

import { cleanSubtitleText, isSubtitleTextTooLong } from "../subtitles/text";
import type { RecognitionCue } from "../recognition/types";
import { keepFirstResult } from "./number";
import type { SpeechRecognitionResult } from "./types";

/** What an edit gives. */
export type SubtitleEdit =
  /** The result with the change. It has no cue after the deletion of the last one. */
  | { readonly kind: "edited"; readonly result: SpeechRecognitionResult }
  /** The cue already has the text, so the result stays the same object. */
  | { readonly kind: "unchanged" }
  /** The result has no cue with the two times. */
  | { readonly kind: "gone" }
  /** The clean text has more characters than `save_subtitles` takes. */
  | { readonly kind: "tooLong" };

/** The number of the cue that starts at `startMs`, or -1. The cues are in the order of their starts. */
function indexOfStart(cues: readonly RecognitionCue[], startMs: number): number {
  let low = 0;
  let high = cues.length;
  while (low < high) {
    const middle = (low + high) >>> 1;
    if (cues[middle].startMs < startMs) {
      low = middle + 1;
    } else {
      high = middle;
    }
  }
  return cues[low]?.startMs === startMs ? low : -1;
}

/**
 * Gives the cue of `result` with the times of `cue` the clean text of `text`
 * (`cleanSubtitleText`). Null, and a text that is empty when it is clean, delete the cue.
 */
export function editSubtitle(
  result: SpeechRecognitionResult,
  cue: Pick<RecognitionCue, "startMs" | "endMs">,
  text: string | null,
): SubtitleEdit {
  const { cues } = result;
  const index = indexOfStart(cues, cue.startMs);
  if (index === -1 || cues[index].endMs !== cue.endMs) {
    return { kind: "gone" };
  }
  const clean = text === null ? "" : cleanSubtitleText(text);
  if (isSubtitleTextTooLong(clean)) {
    return { kind: "tooLong" };
  }
  if (cues[index].text === clean) {
    return { kind: "unchanged" };
  }
  const edited: SpeechRecognitionResult = {
    ...result,
    cues: [
      ...cues.slice(0, index),
      ...(clean === "" ? [] : [{ ...cues[index], text: clean }]),
      ...cues.slice(index + 1),
    ],
  };
  keepFirstResult(edited, result);
  return { kind: "edited", result: edited };
}
