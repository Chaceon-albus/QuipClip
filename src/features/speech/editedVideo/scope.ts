/**
 * The scope of the edited video and its pieces (ADR 091, "The times of the edited video").
 *
 * The edited video is the whole export with video and audio, or with only audio when its sources
 * are audio sources (ADR 109). `export_piece_starts` takes its sources, its pieces, its segment
 * count and its preset, and gives the start of each piece. The page builds the scope from the
 * stores with `editedVideoScope` (`components/layout/exportFlowController.ts`).
 *
 * The module has no React, DOM or store dependency.
 */

import {
  resolveExportScope,
  WHOLE_EXPORT_SCOPE,
  type ExportScopeInput,
} from "@/features/export/scope";
import type { LoudnessScope } from "@/features/loudness/types";
import { recognitionStreamsOf } from "../recognition/request";
import type { RecognitionScope } from "../recognition/types";
import type { EditedVideoPiece } from "./types";

/**
 * The scope of the edited video from the scope of the measurement of the whole export: the same
 * sources, pieces, segment count, preset and effective streams, with the streams of a recognition
 * (`recognitionStreamsOf`). So the times of a video are those of an export with video and audio,
 * also when the preset starts with one stream only (ADR 091).
 */
export function editedVideoScopeOf(scope: LoudnessScope): RecognitionScope {
  return {
    sources: scope.sources,
    pieces: scope.pieces,
    segmentCount: scope.segmentCount,
    preset: scope.preset,
    streams: recognitionStreamsOf(scope.sources),
    effectiveAudio: scope.effectiveAudio,
  };
}

/**
 * The pieces of the edited video of `scope`, each with the source of its clip and its PTS. Null
 * when the segments of the export in `timeline` do not give the pieces of `scope`.
 *
 * `timeline` must be the state from which the page built `scope`. The pieces of the whole export
 * (`resolveExportScope`) give the clip, the source of the clip and the PTS of each piece, in the
 * order of the export, which is the order of the pieces of the scope. The answer is null when the
 * two lists differ in length or in a PTS, when a piece has no clip, or when one id of a source of
 * the scope stands for two sources of clips.
 */
export function editedVideoPieces(
  timeline: ExportScopeInput,
  scope: RecognitionScope,
): EditedVideoPiece[] | null {
  const exportPieces = resolveExportScope(
    timeline,
    WHOLE_EXPORT_SCOPE,
  ).segments.flatMap((segment) => segment.pieces);
  if (exportPieces.length !== scope.pieces.length) {
    return null;
  }
  // The id that the scope gives a source, and the source of the clips that it stands for.
  const sourceOfScopeId = new Map<string, string>();
  const pieces: EditedVideoPiece[] = [];
  for (const [index, requested] of scope.pieces.entries()) {
    const { clipId, sourceId, inPts, outPts } = exportPieces[index];
    if (clipId === null || inPts !== requested.inPts || outPts !== requested.outPts) {
      return null;
    }
    const known = sourceOfScopeId.get(requested.sourceId);
    if (known !== undefined && known !== sourceId) {
      return null;
    }
    sourceOfScopeId.set(requested.sourceId, sourceId);
    pieces.push({ sourceId, inPts, outPts });
  }
  return pieces;
}
