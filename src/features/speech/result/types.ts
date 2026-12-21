/**
 * The types of the result of a recognition of speech (ADR 085, "The result").
 *
 * The main window keeps at most one result, for the session (`recognitionResultStore`). Two parts
 * of the page read the text of its cues: Save Subtitles writes them to a file (`subtitleSave`),
 * and the preview shows the cue of the frame on screen (`subtitleTextStore`).
 */

import type { Pts, Rational } from "@/types/project";
import type { RecognitionCue } from "../recognition/types";
import type { SpeechEngine, SpeechLanguage } from "../types";

/**
 * One piece of the request of a recognition, as the page recorded it when it made the request.
 * The pieces are in the order of the export, the order of the pieces of the request.
 */
export interface RecognitionRequestPiece {
  /** The id of the segment of the export from which the piece comes. */
  readonly segmentId: string;
  /** The id of the clip of the piece. */
  readonly clipId: string;
  /**
   * The id of the source of the clip, as the media store and the sequence name it. The page takes
   * it from the clip, not from the request. The request often names the source by the same id,
   * but a request of a sequence of one clip names it by an id that the page made for the request
   * (the virtual source).
   */
  readonly sourceId: string;
  /** The first PTS of the piece, in the video time base of its source. */
  readonly inPts: Pts;
  /** The PTS after the piece (ADR 002), in the video time base of its source. */
  readonly outPts: Pts;
  /** The video time base of the source, from the sequence source of `sourceId`. */
  readonly videoTimeBase: Rational;
}

/** What the page records when it makes the request of a recognition. */
export interface RecognitionRequestRecord {
  readonly engine: SpeechEngine;
  readonly language: SpeechLanguage;
  /** The key of the audio of the request (`recognitionAudioKey`). */
  readonly audioKey: string;
  /** The pieces of the request, in its order. */
  readonly pieces: readonly RecognitionRequestPiece[];
}

/** One piece of a result: the piece of the request, and its place in the audio of the export. */
export interface RecognitionResultPiece extends RecognitionRequestPiece {
  /** The start of the piece in the audio of the export, in seconds, from `finished`. */
  readonly startSeconds: number;
  /**
   * The end of the piece in the audio of the export, in seconds: the start of the next piece, or
   * the length of the audio for the last piece. Never before `startSeconds`.
   */
  readonly endSeconds: number;
}

/** The result of a recognition that finished (ADR 085, "The result"). */
export interface SpeechRecognitionResult {
  readonly engine: SpeechEngine;
  readonly language: SpeechLanguage;
  /**
   * The key of the audio of the request. The result is current while the request that the main
   * window would make now has the same key (`isRecognitionResultCurrent`).
   */
  readonly audioKey: string;
  /** The pieces, in the order of the export. */
  readonly pieces: readonly RecognitionResultPiece[];
  /** The cues, in the order of their starts, with their times in the audio of the export. */
  readonly cues: readonly RecognitionCue[];
}
