/**
 * The calibration anchor that a source has before its first frame (ADR 046, ADR 107, ADR 108), and
 * the seek that shows the picture of that anchor.
 *
 * Every function here is pure: it reads the probe facts of a source and no playback state.
 */

import type { SeekEntry } from "./issuedSeek";
import { seekAimSeconds } from "./seekGeometry";
import type { PlaybackSource } from "./types";

/**
 * The media time of `videoStartPts` when the mapping of the source is known before its first
 * frame, or null for a source that the first frame callback anchors (ADR 003). A source that plays
 * through a MediaSource has a known anchor (ADR 046). On macOS, so has an MP4 that hides pictures in
 * front of its first one (ADR 107), and one with no edit list whose first picture starts behind 0
 * (ADR 108).
 */
export function knownAnchor(source: PlaybackSource | null): number | null {
  const anchor = source?.anchorMediaTime;
  return typeof anchor === "number" && Number.isFinite(anchor) ? anchor : null;
}

/**
 * The seek to the first PTS of a native video source with a known anchor (knownAnchor, ADR 107).
 * Null for each other source.
 */
export function firstPictureSeek(source: PlaybackSource): SeekEntry | null {
  const anchor =
    source.mediaSource === true || source.audioOnly === true
      ? null
      : knownAnchor(source);
  return anchor === null
    ? null
    : { mediaTime: anchor + seekAimSeconds(source), scrub: false };
}
