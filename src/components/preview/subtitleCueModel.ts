/**
 * The pure rules that find the subtitle of a frame of the preview (ADR 085, "The subtitle on the
 * preview").
 *
 * 1. The piece of the frame in the recognition result (`pieceOfFrame`).
 * 2. The time of the frame in the audio of the export (`frameTimeMs`).
 * 3. The cue that shows at that time (`cueAt`).
 *
 * The rules use the time of the source, so a frame can have a subtitle also when the result is not
 * current. `isCurrent` only changes how step 1 finds the piece while a program play runs.
 *
 * The module has no React, DOM or store dependency.
 */

import type { ProgramPiece } from "@/features/sequence/programParts";
import type { RecognitionCue } from "@/features/speech/recognition";
import type {
  RecognitionResultPiece,
  SpeechRecognitionResult,
} from "@/features/speech/result/types";
import { isPtsString, ptsToBigInt } from "@/lib/time";
import type { Pts } from "@/types/project";

/** The frame on screen. */
export interface SubtitleFrame {
  /** The source of the element that shows the frame, as the media store names it. */
  readonly sourceId: string;
  /** The PTS of the frame, in the video time base of that source. */
  readonly pts: Pts;
}

/** What the subtitle of a frame depends on. */
export interface SubtitleCueInput {
  readonly result: SpeechRecognitionResult;
  readonly frame: SubtitleFrame;
  /**
   * The piece of the program that the part of Play Program or Play Joins comes from while one of
   * them runs (`ProgramRunState.piece`, ADR 074), or null with no run.
   */
  readonly programPiece: ProgramPiece | null;
  /**
   * Whether the result is current (`isRecognitionResultCurrent`). Only a frame with a
   * `programPiece` reads it.
   */
  readonly isCurrent: boolean;
}

/** True when the PTS `pts` is in the half-open range of the piece (ADR 002). */
function holdsPts(piece: RecognitionResultPiece, pts: bigint): boolean {
  return ptsToBigInt(piece.inPts) <= pts && pts < ptsToBigInt(piece.outPts);
}

/**
 * The piece of the result that the part of a program play comes from, or null.
 *
 * - The result is current: the piece at the same position. The key of a current result holds the
 *   files, the ranges and the order of the pieces, but no id of a segment or of a clip. So the
 *   ids can differ, for example after the user deletes a segment and marks the same range again.
 * - The result is not current: the piece with the same segment, clip, source, In and Out. The
 *   position can then name another piece.
 */
function pieceOfProgram(
  result: SpeechRecognitionResult,
  piece: ProgramPiece,
  isCurrent: boolean,
): RecognitionResultPiece | null {
  if (isCurrent) {
    return result.pieces[piece.position] ?? null;
  }
  return (
    result.pieces.find(
      (candidate) =>
        candidate.segmentId === piece.segmentId &&
        candidate.clipId === piece.clipId &&
        candidate.sourceId === piece.sourceId &&
        candidate.inPts === piece.inPts &&
        candidate.outPts === piece.outPts,
    ) ?? null
  );
}

/**
 * Step 1: the piece of the result that holds the frame, or null.
 *
 * While a program play runs, it is the piece of the part that plays, and only when it holds the
 * frame. The frame of another source is not a frame of that part: during the change to the next
 * clip, the picture of the clip before can still be on the screen. With no program play, it is the
 * first piece in the export order that has the source of the frame and holds its PTS.
 */
function pieceOfFrame(
  { result, frame, programPiece, isCurrent }: SubtitleCueInput,
  pts: bigint,
): RecognitionResultPiece | null {
  if (programPiece !== null) {
    if (programPiece.sourceId !== frame.sourceId) {
      return null;
    }
    const piece = pieceOfProgram(result, programPiece, isCurrent);
    return piece !== null && holdsPts(piece, pts) ? piece : null;
  }
  return (
    result.pieces.find(
      (piece) => piece.sourceId === frame.sourceId && holdsPts(piece, pts),
    ) ?? null
  );
}

/**
 * The largest error of the arithmetic of `frameTimeMs`, as a part of the time, rounded up: eight
 * parts in 2^53.
 */
const TIME_ERROR = 2 ** -50;

/**
 * Step 2: the time of the frame in the audio of the export, in milliseconds.
 *
 * The difference of the two PTS is exact, because it is a difference of bigint values. The start
 * of the piece is a number of seconds, and the rest is arithmetic on numbers, so the time has a
 * small error. The times of a cue are whole milliseconds, and the comparison with them must not
 * depend on that error: a piece that starts at 1.001 s starts at 1000.9999999999999 ms in that
 * arithmetic, and its first frame would miss a cue that starts at 1001 ms. So a time next to a
 * whole millisecond becomes that millisecond.
 *
 * Each step rounds its value to a double, by at most one part in 2^53. Rust makes the start with
 * three such steps: the two terms of an exact fraction, and their quotient. The time from the start
 * of the piece takes at most three steps too. The sum and the product with 1000 add one each. No
 * value is negative, so the error of the time is about five parts in 2^53 at most, and `TIME_ERROR`
 * is more than that. A larger limit would be wrong, because a frame can truly lie close before a
 * cue. With audio at 44100 Hz and video at 30000/1001 fps, a frame can be 0.00045 ms before a whole
 * millisecond, and a source with a time base of 1/1000000 can come much closer. Such a frame still
 * shows the cue before.
 */
function frameTimeMs(piece: RecognitionResultPiece, pts: bigint): number {
  const ticks = Number(pts - ptsToBigInt(piece.inPts));
  const seconds =
    piece.startSeconds + (ticks * piece.videoTimeBase.n) / piece.videoTimeBase.d;
  const timeMs = seconds * 1000;
  const wholeMs = Math.round(timeMs);
  return Math.abs(timeMs - wholeMs) <= timeMs * TIME_ERROR ? wholeMs : timeMs;
}

/**
 * Step 3: the cue that starts at or before `timeMs` and ends after it, or null.
 *
 * The cues are in the order of their starts, and they do not overlap, so only the last cue that
 * starts at or before the time can hold it. A binary search finds it: a result can hold thousands
 * of cues, and the preview asks for each frame of a playback.
 */
function cueAt(cues: readonly RecognitionCue[], timeMs: number): RecognitionCue | null {
  // `low` ends as the number of the cues that start at or before the time.
  let low = 0;
  let high = cues.length;
  while (low < high) {
    const middle = Math.floor((low + high) / 2);
    if (cues[middle].startMs <= timeMs) {
      low = middle + 1;
    } else {
      high = middle;
    }
  }
  if (low === 0) {
    return null;
  }
  const cue = cues[low - 1];
  return timeMs < cue.endMs ? cue : null;
}

/** The text of the subtitle of the frame, or null when the frame has no subtitle. */
export function subtitleTextOfFrame(input: SubtitleCueInput): string | null {
  if (!isPtsString(input.frame.pts)) {
    return null;
  }
  const pts = ptsToBigInt(input.frame.pts);
  const piece = pieceOfFrame(input, pts);
  if (piece === null) {
    return null;
  }
  return cueAt(input.result.cues, frameTimeMs(piece, pts))?.text ?? null;
}
