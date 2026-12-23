/**
 * The types of the edited video (ADR 091, "The times of the edited video"): the pieces of the
 * whole export, the parts of the cues that lie in them, and the reasons why QuipClip cannot save
 * the subtitles of the edited video. Save Subtitles makes the cues with the times of the export from
 * the parts.
 */

import type { Pts } from "@/types/project";

/**
 * One piece of the whole export, with the source from which it comes. The pieces are in the order
 * of the export, which is the order of the pieces of the scope of the export.
 */
export interface EditedVideoPiece {
  /**
   * The id of the source of the clip, as the media store and the sequence name it. The page takes
   * it from the clip, not from the scope. The scope often names the source by the same id, but the
   * scope of a sequence of one clip names it by an id that the page made for the request (the
   * virtual source).
   */
  readonly sourceId: string;
  /** The first PTS of the piece, in the video time base of its source. */
  readonly inPts: Pts;
  /** The PTS after the piece (ADR 002), in the video time base of its source. */
  readonly outPts: Pts;
}

/**
 * The part of one cue that the edited video has: a cue, or the rest of a cue that a cut made
 * shorter. It lies in one piece, or in several pieces that follow each other without a cut.
 */
export interface EditedVideoPart {
  readonly text: string;
  /** The number of the piece in which the part starts, from 0. */
  readonly firstPiece: number;
  /** The start of the part less the In of that piece, in milliseconds of the source. */
  readonly startInPieceMs: number;
  /** The number of the piece in which the part ends, from 0. */
  readonly lastPiece: number;
  /** The end of the part less the In of that piece, in milliseconds of the source. */
  readonly endInPieceMs: number;
}

/**
 * Why QuipClip cannot save the subtitles of the edited video now, in the order in which it tests the
 * reasons (`editedVideoChoiceOf`). The Save Subtitles dialog shows the reason, and the answer to an
 * export of the subtitle window names it (ADR 094).
 */
export const EDITED_VIDEO_BLOCKS = [
  "noSegments",
  "loadingSettings",
  "settingsFailed",
  "noPreset",
  "noScope",
  "noSubtitles",
] as const;

export type EditedVideoBlock = (typeof EDITED_VIDEO_BLOCKS)[number];
