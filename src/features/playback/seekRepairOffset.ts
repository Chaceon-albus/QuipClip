/**
 * How far from its target the repair of a seek goes, and to which side (ADR 046). `issuedSeek.ts`
 * sends the repairs.
 *
 * Every function here is pure: it reads the facts of the attachment and the buffered ranges of
 * the element, and it changes nothing. `repairOffset` of `seekGeometry.ts` gives the side of the
 * nominal grid alone.
 */

import { isBufferedAt } from "./bufferedSeek";
import { staysInFrame, type FrameTable } from "./frameTable";
import { repairOffset, SEEK_REPAIR_OFFSET_SECONDS } from "./seekGeometry";
import type { PlaybackMediaElement, PlaybackSource } from "./types";

/** What the store knows of the frames around the target of a repair. */
export interface SeekRepairGeometry {
  readonly source: PlaybackSource | null;
  /** The media time of the calibrated first frame while the calibration holds, or null. */
  readonly calibratedOrigin: number | null;
  /** The real video frames of a MediaSource source, or null (syncFrameTable). */
  readonly frameTable: FrameTable | null;
}

/**
 * The offset that the nominal grid gives to a repair of a seek to `mediaTime`, or null when
 * the nominal frame is too short for one (ADR 046). The frame grid needs the calibration, so
 * without it the repair goes after the target, or before it when no video follows the target
 * (repairOffset).
 */
function preferredRepairOffset(
  { source, calibratedOrigin }: SeekRepairGeometry,
  mediaTime: number,
  videoAfter: boolean,
): number | null {
  if (source === null) {
    return null;
  }
  return calibratedOrigin !== null
    ? repairOffset(source, mediaTime - calibratedOrigin, videoAfter)
    : videoAfter
      ? SEEK_REPAIR_OFFSET_SECONDS
      : -SEEK_REPAIR_OFFSET_SECONDS;
}

/**
 * The offset of the repair of a seek to `mediaTime` that WebKit did not end
 * (repairStalledSeek), or null when no seek 3 ms away is safe now (ADR 046, measurement 30).
 *
 * A source that plays through a MediaSource has two rules more than the nominal grid. The
 * landing must lie in the buffered ranges: in a hole the element waits, and the page moves a
 * paused element across the hole. It must also stay in the frame of the target by the real
 * frame starts of the controller (staysInFrame), which off the grid can lie less than 3 ms
 * after the target. The side of the nominal grid comes first, and the other side when the
 * first one breaks a rule. Where the nominal frame is too short, a side counts only when the
 * frame starts show both ends of the real frame.
 */
export function safeRepairOffset(
  geometry: SeekRepairGeometry,
  element: PlaybackMediaElement,
  mediaTime: number,
  videoAfter: boolean,
): number | null {
  const preferred = preferredRepairOffset(geometry, mediaTime, videoAfter);
  if (geometry.source?.mediaSource !== true) {
    return preferred;
  }
  // A nominal frame too short for a seek 3 ms away gives no side, and its real frame can
  // still hold one. The frame starts must then prove both ends of the frame.
  const bounded = preferred === null;
  const first =
    preferred ??
    (videoAfter ? SEEK_REPAIR_OFFSET_SECONDS : -SEEK_REPAIR_OFFSET_SECONDS);
  const starts = geometry.frameTable?.frameStarts() ?? [];
  for (const offset of [first, -first]) {
    const landed = mediaTime + offset;
    if (
      isBufferedAt(element, landed) &&
      staysInFrame(starts, mediaTime, landed, bounded)
    ) {
      return offset;
    }
  }
  return null;
}

/**
 * The offset of the late repair of a seek to `mediaTime` (repairSeek), or null when its frame
 * is too short for one (ADR 046).
 *
 * The side of the nominal grid stays until the frame starts show that it leaves the frame of
 * the target, as after a gap that moved the frames off the grid. The safe side then replaces
 * it. With no safe side, the nominal one stays. It can show a frame beside the target, but a
 * seek with no repair can show a frame seconds away, or never end (measurement 26).
 */
export function lateRepairOffset(
  geometry: SeekRepairGeometry,
  element: PlaybackMediaElement,
  mediaTime: number,
  videoAfter: boolean,
): number | null {
  const nominal = preferredRepairOffset(geometry, mediaTime, videoAfter);
  const starts = geometry.frameTable?.frameStarts() ?? [];
  return nominal !== null && staysInFrame(starts, mediaTime, mediaTime + nominal)
    ? nominal
    : (safeRepairOffset(geometry, element, mediaTime, videoAfter) ?? nominal);
}
