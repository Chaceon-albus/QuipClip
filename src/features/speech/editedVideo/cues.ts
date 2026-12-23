/**
 * The cues of the edited video (ADR 091, "The times of the edited video"), from the pieces of the
 * export, the results of their sources and the starts of the pieces.
 *
 * `editedVideoParts` does steps 1 to 3 of the record. It needs no start, so the Save Subtitles
 * dialog can test that the edited video has a subtitle before it asks Rust for the starts.
 * `editedVideoCues` does steps 4 and 5. `cuesInEditedVideo` gives the cues that have a part after step
 * 3.
 *
 * The arithmetic of steps 1 to 3 is exact (ADR 002). It counts the time of a source from the start
 * PTS of its video, in whole units of 1 / `d` milliseconds, where `d` is the denominator of the
 * video time base. Each PTS and each millisecond is a whole number of these units. The starts of
 * the pieces are numbers of seconds, so step 4 computes with numbers.
 *
 * The module has no React, DOM or store dependency.
 */

import { ptsToBigInt } from "@/lib/time";
import type { Pts } from "@/types/project";
import type { RecognitionCue } from "../recognition/types";
import type { SpeechRecognitionResult } from "../result/types";
import type { SubtitleCueWire } from "../subtitles/types";
import type { EditedVideoPart, EditedVideoPiece } from "./types";

/** Step 3 removes a part that a cut made shorter than this, in milliseconds of the source. */
const MIN_CUT_PART_MS = 300;

/** A part of a cue during steps 1 and 2. The times are in the units of the module comment. */
interface CuePart {
  readonly cue: RecognitionCue;
  /** The number of units in a millisecond. */
  readonly unitsPerMs: bigint;
  readonly start: bigint;
  end: bigint;
  readonly firstPiece: number;
  /** The In of the first piece. */
  readonly firstIn: bigint;
  lastPiece: number;
  /** The In of the last piece. */
  lastIn: bigint;
}

/** True when `piece` starts on the source of `before`, at the PTS at which `before` ends. */
function continues(before: EditedVideoPiece | undefined, piece: EditedVideoPiece) {
  // A PTS is a canonical text (ADR 002), so equal texts are equal times.
  return before?.sourceId === piece.sourceId && before.outPts === piece.inPts;
}

/**
 * The index of the first cue of `cues` that ends after `time`, or the number of the cues. The cues
 * are in the order of their starts and do not overlap, so a binary search finds it: a result can
 * hold thousands of cues, and an export hundreds of pieces.
 */
function firstCueAfter(
  cues: readonly RecognitionCue[],
  time: bigint,
  unitsPerMs: bigint,
): number {
  let low = 0;
  let high = cues.length;
  while (low < high) {
    const middle = Math.floor((low + high) / 2);
    if (BigInt(cues[middle].endMs) * unitsPerMs > time) {
      high = middle;
    } else {
      low = middle + 1;
    }
  }
  return low;
}

/** Step 3: true for a part that a cut made shorter than `MIN_CUT_PART_MS`. */
function isShortRest({ cue, unitsPerMs, start, end }: CuePart): boolean {
  const isCut =
    start !== BigInt(cue.startMs) * unitsPerMs ||
    end !== BigInt(cue.endMs) * unitsPerMs;
  return isCut && end - start < BigInt(MIN_CUT_PART_MS) * unitsPerMs;
}

/**
 * Steps 1 to 3: the parts of the cues that lie in `pieces`, in the order of the export. `results`
 * holds the result of each source that has one, by source ID. A piece of another source gives no
 * part.
 *
 * 1. Each cue that overlaps a piece gives a part, cut to the piece.
 * 2. Where a piece continues the piece before it (`continues`), the two parts of one cue at that
 *    join are one part.
 * 3. A part that a cut made shorter than `MIN_CUT_PART_MS` goes. A cue that no cut changed stays,
 *    also a shorter one.
 */
function cuePartsOf(
  pieces: readonly EditedVideoPiece[],
  results: ReadonlyMap<string, SpeechRecognitionResult>,
): CuePart[] {
  const parts: CuePart[] = [];
  // The parts of the piece before, by their cue.
  let before = new Map<RecognitionCue, CuePart>();
  for (const [index, piece] of pieces.entries()) {
    const here = new Map<RecognitionCue, CuePart>();
    const result = results.get(piece.sourceId);
    if (result !== undefined) {
      const { cues, videoStartPts, videoTimeBase } = result;
      const unitsPerMs = BigInt(videoTimeBase.d);
      const timeOf = (pts: Pts) =>
        (ptsToBigInt(pts) - ptsToBigInt(videoStartPts)) *
        BigInt(videoTimeBase.n) *
        1000n;
      const pieceIn = timeOf(piece.inPts);
      const pieceOut = timeOf(piece.outPts);
      const joined = continues(pieces[index - 1], piece);
      for (let at = firstCueAfter(cues, pieceIn, unitsPerMs); at < cues.length; at++) {
        const cue = cues[at];
        const cueStart = BigInt(cue.startMs) * unitsPerMs;
        const cueEnd = BigInt(cue.endMs) * unitsPerMs;
        if (cueStart >= pieceOut) {
          break;
        }
        const end = cueEnd < pieceOut ? cueEnd : pieceOut;
        let part = joined ? before.get(cue) : undefined;
        if (part === undefined) {
          part = {
            cue,
            unitsPerMs,
            start: cueStart > pieceIn ? cueStart : pieceIn,
            end,
            firstPiece: index,
            firstIn: pieceIn,
            lastPiece: index,
            lastIn: pieceIn,
          };
          parts.push(part);
        } else {
          part.end = end;
          part.lastPiece = index;
          part.lastIn = pieceIn;
        }
        here.set(cue, part);
      }
    }
    before = here;
  }
  return parts.filter((part) => !isShortRest(part));
}

/** The parts of the cues of `results` that lie in `pieces`, by steps 1 to 3 (`cuePartsOf`). */
export function editedVideoParts(
  pieces: readonly EditedVideoPiece[],
  results: ReadonlyMap<string, SpeechRecognitionResult>,
): EditedVideoPart[] {
  return cuePartsOf(pieces, results).map(
    ({ cue, unitsPerMs, start, end, firstPiece, firstIn, lastPiece, lastIn }) => ({
      text: cue.text,
      firstPiece,
      startInPieceMs: Number(start - firstIn) / Number(unitsPerMs),
      lastPiece,
      endInPieceMs: Number(end - lastIn) / Number(unitsPerMs),
    }),
  );
}

/**
 * The cues of `results` that the edited video of `pieces` has, by steps 1 to 3 (`cuePartsOf`). The steps
 * read the times of a cue and not its text, so the cues before an edit tell where the edited video would
 * have a cue that the user deleted (ADR 095, "The changes that no file has").
 */
export function cuesInEditedVideo(
  pieces: readonly EditedVideoPiece[],
  results: ReadonlyMap<string, SpeechRecognitionResult>,
): ReadonlySet<RecognitionCue> {
  return new Set(cuePartsOf(pieces, results).map(({ cue }) => cue));
}

/**
 * Steps 4 and 5: the cues of `parts` with the times of the export, in whole milliseconds. `starts`
 * holds the start of each piece in the export, in seconds, in the order of the pieces.
 *
 * 4. A time is the start of its piece plus the time in the piece, rounded once. No time is below
 *    0, so `Math.round` breaks a tie away from zero (ADR 002).
 * 5. Rule 6 of "The cues" of ADR 085: a cue that ends after the start of the next cue ends at that
 *    start, a cue ends at least 1 ms after its start, and the next cue moves to that end when it
 *    must. `order` of `src-tauri/src/speech/recognition/cues.rs` applies the same rule to a
 *    recognition.
 */
export function editedVideoCues(
  parts: readonly EditedVideoPart[],
  starts: readonly number[],
): SubtitleCueWire[] {
  const cues = parts.map((part) => ({
    startMs: Math.round(starts[part.firstPiece] * 1000 + part.startInPieceMs),
    endMs: Math.round(starts[part.lastPiece] * 1000 + part.endInPieceMs),
    text: part.text,
  }));
  for (const [index, cue] of cues.entries()) {
    if (index > 0) {
      cue.startMs = Math.max(cue.startMs, cues[index - 1].endMs);
    }
    if (index + 1 < cues.length) {
      cue.endMs = Math.min(cue.endMs, cues[index + 1].startMs);
    }
    cue.endMs = Math.max(cue.endMs, cue.startMs + 1);
  }
  return cues;
}
