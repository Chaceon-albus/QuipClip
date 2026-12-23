/**
 * The types of the result of a recognition of speech (ADR 091, "The results"). An import of a
 * subtitle file also gives a result (ADR 094).
 *
 * The main window keeps one result for each audio, for the session (`recognitionResultStore`). Three
 * parts of the page read the text of its cues: Save Subtitles writes them to a file
 * (`saveSubtitlesDialog`), the preview shows the cue of the frame on screen (`subtitleTextStore`),
 * and the subtitle window lists them (`subtitlesWindowList`).
 */

import type { Pts, Rational } from "@/types/project";
import type { RecognitionCue } from "../recognition/types";
import type { SpeechEngine, SpeechLanguage } from "../types";

/** What the page records when it makes the request of a recognition of one video. */
export interface RecognitionRecord {
  readonly engine: SpeechEngine;
  readonly language: SpeechLanguage;
  /** The key of the audio of the request (`recognizedAudioKey`). */
  readonly audioKey: string;
  /** The start PTS of the video, which is the In PTS of the request. */
  readonly videoStartPts: Pts;
  /** The video time base of the source. */
  readonly videoTimeBase: Rational;
}

/**
 * The result of a recognition that finished (ADR 091, "The results"), or of an import of a subtitle
 * file (ADR 094).
 */
export interface SpeechRecognitionResult extends Omit<
  RecognitionRecord,
  "engine" | "language"
> {
  /** The engine of the recognition, or null for the result of an import. */
  readonly engine: SpeechEngine | null;
  /** The language of the recognition, or null for the result of an import. */
  readonly language: SpeechLanguage | null;
  /**
   * The cues, in the order of their starts. Each time counts from the start PTS of the video, in
   * whole milliseconds.
   */
  readonly cues: readonly RecognitionCue[];
}
