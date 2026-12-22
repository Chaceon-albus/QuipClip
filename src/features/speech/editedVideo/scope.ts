/**
 * The scope of the edited video and its pieces (ADR 091, "The times of the edited video").
 *
 * The edited video is the whole export with video and audio. `export_piece_starts` takes its
 * sources, its pieces, its segment count and its preset, and gives the start of each piece. The
 * page builds the scope from the stores with `editedVideoScope`
 * (`components/layout/exportFlowController.ts`).
 *
 * The module has no React, DOM or store dependency.
 */

import {
  resolveExportScope,
  WHOLE_EXPORT_SCOPE,
  type ExportScopeInput,
} from "@/features/export/scope";
import type { LoudnessScope } from "@/features/loudness/types";
import type { RecognitionScope } from "../recognition/types";
import type { EditedVideoPiece } from "./types";

/**
 * The scope of the edited video from the scope of the measurement of the whole export: the same
 * sources, pieces, segment count, preset and effective streams, with the streams
 * `videoAndAudio`. The times are those of an export with video and audio, also when the preset
 * starts with one stream only (ADR 091).
 */
export function editedVideoScopeOf(scope: LoudnessScope): RecognitionScope {
  return {
    sources: scope.sources,
    pieces: scope.pieces,
    segmentCount: scope.segmentCount,
    preset: scope.preset,
    streams: "videoAndAudio",
    effectiveAudio: scope.effectiveAudio,
  };
}

/**
 * The pieces of the edited video of `scope`, each with its segment, its clip, the source of its
 * clip, its PTS and the video time base of that source. Null when the segments of the export in
 * `timeline` do not give the pieces of `scope`.
 *
 * `timeline` must be the state from which the page built `scope`. The pieces of the whole export
 * (`resolveExportScope`) give the segment, the clip, the source of the clip and the PTS of each
 * piece, in the order of the export, which is the order of the pieces of the scope. The answer is
 * null when the two lists differ in length or in a PTS, when a piece has no clip, when one id of a
 * source of the scope stands for two sources of clips, or when the sequence has no source of the
 * id of a piece.
 */
export function editedVideoPieces(
  timeline: ExportScopeInput,
  scope: RecognitionScope,
): EditedVideoPiece[] | null {
  const exportPieces = resolveExportScope(
    timeline,
    WHOLE_EXPORT_SCOPE,
  ).segments.flatMap((segment) =>
    segment.pieces.map((piece) => ({ segmentId: segment.id, piece })),
  );
  if (exportPieces.length !== scope.pieces.length) {
    return null;
  }
  // The id that the scope gives a source, and the source of the clips that it stands for.
  const sourceOfScopeId = new Map<string, string>();
  const pieces: EditedVideoPiece[] = [];
  for (const [index, requested] of scope.pieces.entries()) {
    const { segmentId, piece } = exportPieces[index];
    if (
      piece.clipId === null ||
      piece.inPts !== requested.inPts ||
      piece.outPts !== requested.outPts
    ) {
      return null;
    }
    const known = sourceOfScopeId.get(requested.sourceId);
    if (known !== undefined && known !== piece.sourceId) {
      return null;
    }
    sourceOfScopeId.set(requested.sourceId, piece.sourceId);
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
