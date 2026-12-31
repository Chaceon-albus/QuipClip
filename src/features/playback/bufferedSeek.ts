/**
 * What the buffered data of an element means for its seeks (ADR 046): whether a place has data,
 * and whether a new request replaces a seek that waits for data.
 *
 * Every function here is pure: it reads the source and the element, and no playback state.
 */

import type { PlaybackMediaElement, PlaybackSource } from "./types";

/**
 * True when `time` lies in the buffered data of the element. An element with no `buffered`
 * property, or whose ranges throw when their intervals are read, counts as buffered, so the rule
 * of a starving seek never applies to it. Empty ranges hold no time, so they give false.
 */
export function isBufferedAt(element: PlaybackMediaElement, time: number): boolean {
  const ranges = element.buffered;
  if (ranges === undefined) {
    return true;
  }
  try {
    for (let index = 0; index < ranges.length; index++) {
      if (ranges.start(index) <= time && time <= ranges.end(index)) {
        return true;
      }
    }
  } catch {
    return true;
  }
  return false;
}

/**
 * The part around the target of a seek that waits for a remux window, in which a newer request
 * waits in the queue of ADR 022 (ADR 046). The window starts at the keyframe at or before the
 * waiting target, so a target a little before it arrives with the same window. The preview
 * waits for a running window when a target lies at most 10 s after the data that it appended
 * (`WAIT_AHEAD_SECONDS` of the MediaSource controller), so the forward part is the same 10 s. A
 * forward frame step and the exact seek at the release of a drag stay inside this part. A
 * backward frame step stays inside for its first second only.
 */
const STARVING_SEEK_KEEP_BEHIND_SECONDS = 1;
const STARVING_SEEK_KEEP_AHEAD_SECONDS = 10;

/**
 * True when a request replaces the running seek at once instead of waiting behind it (ADR
 * 046). On a MediaSource source, a seek outside the buffered data waits for a remux window.
 * A newer request that is not a scrub sample, and whose target that window does not deliver,
 * then replaces it, so a click elsewhere does not wait for the window of the previous one. A
 * request whose target is buffered replaces it too, because it completes at once: the seek
 * over the gap before the first keyframe of a file is such a request, and the seek that it
 * replaces never completes. A scrub sample still waits, so a drag shows a picture each time
 * a window arrives (ADR 022).
 */
export function replacesStarvingSeek(
  source: PlaybackSource | null,
  element: PlaybackMediaElement,
  mediaTime: number,
  scrub: boolean,
): boolean {
  if (scrub || source?.mediaSource !== true) {
    return false;
  }
  const waiting = element.currentTime;
  if (
    typeof waiting !== "number" ||
    !Number.isFinite(waiting) ||
    isBufferedAt(element, waiting)
  ) {
    return false;
  }
  const distance = mediaTime - waiting;
  return (
    distance < -STARVING_SEEK_KEEP_BEHIND_SECONDS ||
    distance > STARVING_SEEK_KEEP_AHEAD_SECONDS ||
    isBufferedAt(element, mediaTime)
  );
}
