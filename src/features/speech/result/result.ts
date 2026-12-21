/**
 * The pure rules of the result of a recognition of speech (ADR 085, "The result").
 *
 * - `recognitionAudioKey`: the key of the audio of a request, as the loudness cache of ADR 061
 *   computes it.
 * - `recognitionRequestPieces`: the pieces of a request as the page records them when it makes
 *   the request, each with its segment, its clip, the source of its clip, its PTS and the video
 *   time base of that source. The record of the request (`RecognitionRequestRecord`) adds the
 *   engine, the language and the key.
 * - `buildRecognitionResult`: the result of a request and of its `finished` end.
 * - `isRecognitionResultCurrent`: whether the request that the main window would make now has the
 *   key of the result.
 *
 * The module has no React, DOM or store dependency.
 */

import {
  resolveExportScope,
  WHOLE_EXPORT_SCOPE,
  type ExportScopeInput,
} from "@/features/export/scope";
import { loudnessIdentity } from "@/features/loudness/cache";
import type { RecognitionResult, RecognitionScope } from "../recognition/types";
import type {
  RecognitionRequestPiece,
  RecognitionRequestRecord,
  RecognitionResultPiece,
  SpeechRecognitionResult,
} from "./types";

/**
 * The key of the audio of `scope`: `loudnessIdentity` of the loudness cache (ADR 061). It holds
 * the path, the revision and the effective audio stream of each source, the pieces in order, the
 * sample rate and the channels of the preset, the streams and the frame rate. When each source
 * has a revision, it is the cache key of the measurement (`loudnessCacheKey`).
 */
export function recognitionAudioKey(scope: RecognitionScope): string {
  return loudnessIdentity(scope);
}

/**
 * The pieces of the request of `scope`, as the page records them, or null when the segments of
 * the export in `timeline` do not give the pieces of `scope`.
 *
 * `timeline` must be the state from which the page built `scope`. The pieces of the whole export
 * (`resolveExportScope`) give the segment, the clip, the source of the clip and the PTS of each
 * piece, in the order of the export, which is the order of the pieces of the request. The answer
 * is null when the two lists differ in length or in a PTS, when a piece has no clip, when one id
 * of a source of the request stands for two sources of clips, or when the sequence has no source
 * of the id of a piece.
 */
export function recognitionRequestPieces(
  timeline: ExportScopeInput,
  scope: RecognitionScope,
): RecognitionRequestPiece[] | null {
  const exportPieces = resolveExportScope(
    timeline,
    WHOLE_EXPORT_SCOPE,
  ).segments.flatMap((segment) =>
    segment.pieces.map((piece) => ({ segmentId: segment.id, piece })),
  );
  if (exportPieces.length !== scope.pieces.length) {
    return null;
  }
  // The id that the request gives a source, and the source of the clips that it stands for.
  const sourceOfRequestId = new Map<string, string>();
  const pieces: RecognitionRequestPiece[] = [];
  for (const [index, requested] of scope.pieces.entries()) {
    const { segmentId, piece } = exportPieces[index];
    if (
      piece.clipId === null ||
      piece.inPts !== requested.inPts ||
      piece.outPts !== requested.outPts
    ) {
      return null;
    }
    const known = sourceOfRequestId.get(requested.sourceId);
    if (known !== undefined && known !== piece.sourceId) {
      return null;
    }
    sourceOfRequestId.set(requested.sourceId, piece.sourceId);
    const source = timeline.sequenceSources[piece.sourceId];
    if (source === undefined) {
      return null;
    }
    pieces.push({
      segmentId,
      clipId: piece.clipId,
      sourceId: piece.sourceId,
      inPts: piece.inPts,
      outPts: piece.outPts,
      videoTimeBase: { n: source.videoTimeBase.n, d: source.videoTimeBase.d },
    });
  }
  return pieces;
}

/**
 * The result of the request of `record` from its `finished` end, or null when the end has not
 * one start for each piece. The start of each piece is its start in `finished`. Its end is the
 * start of the next piece, or the length of the audio for the last piece, and never before its
 * start.
 */
export function buildRecognitionResult(
  record: RecognitionRequestRecord,
  finished: RecognitionResult,
): SpeechRecognitionResult | null {
  const { starts, lengthSeconds } = finished;
  if (starts.length !== record.pieces.length) {
    return null;
  }
  const pieces: RecognitionResultPiece[] = record.pieces.map((piece, index) => {
    const startSeconds = starts[index];
    const next = index + 1 < starts.length ? starts[index + 1] : lengthSeconds;
    return { ...piece, startSeconds, endSeconds: Math.max(startSeconds, next) };
  });
  return {
    engine: record.engine,
    language: record.language,
    audioKey: record.audioKey,
    pieces,
    cues: finished.cues.map((cue) => ({ ...cue })),
  };
}

/**
 * True when `result` is current (ADR 085, "The result"): `scopeNow`, the scope of the request
 * that the main window would make now, exists and has the key of the result. A change of a
 * segment, of a source, of the audio stream of a source or of the preset can change the key. A
 * change of a field outside the key, such as the name of the preset, keeps it. A change of a field
 * of the key changes it also when the audio stays the same: for example, a change of the sample
 * rate of the preset from the rate of the source to 48000 Hz, with a source of 48000 Hz.
 */
export function isRecognitionResultCurrent(
  result: SpeechRecognitionResult | null,
  scopeNow: RecognitionScope | null,
): boolean {
  return (
    result !== null &&
    scopeNow !== null &&
    recognitionAudioKey(scopeNow) === result.audioKey
  );
}
