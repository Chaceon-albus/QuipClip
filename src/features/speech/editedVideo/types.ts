/**
 * The types of the edited video (ADR 091, "The times of the edited video"): the pieces of the
 * whole export, from which Save Subtitles makes the cues with the times of the export.
 */

import type { Pts, Rational } from "@/types/project";

/**
 * One piece of the whole export, with the clip and the source from which it comes. The pieces are
 * in the order of the export, which is the order of the pieces of the scope of the export.
 */
export interface EditedVideoPiece {
  /** The id of the segment of the export from which the piece comes. */
  readonly segmentId: string;
  /** The id of the clip of the piece. */
  readonly clipId: string;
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
  /** The video time base of the source, from the sequence source of `sourceId`. */
  readonly videoTimeBase: Rational;
}
