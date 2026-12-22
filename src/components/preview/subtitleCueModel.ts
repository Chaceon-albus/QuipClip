/**
 * The pure rules that find the subtitle of a frame of the preview (ADR 091, "The subtitle on the
 * preview").
 *
 * 1. The time of the frame: its PTS less the start PTS of the video (`frameTimeMs`).
 * 2. The cue that shows at that time (`cueAt`).
 *
 * The result is the result of the source of the frame. The time does not depend on a segment, on a
 * clip or on a program play.
 *
 * The module has no React, DOM or store dependency.
 */

import type { RecognitionCue } from "@/features/speech/recognition/types";
import type { SpeechRecognitionResult } from "@/features/speech/result/types";
import { isPtsString, ptsToBigInt } from "@/lib/time";
import type { Pts } from "@/types/project";

/**
 * Step 1: the time of the frame from the start PTS of the video, in whole milliseconds, or null for
 * a frame before the start.
 *
 * The arithmetic is exact, and the time rounds down. The times of a cue are whole milliseconds, so
 * the time rounded down is at or after the start of a cue exactly when the time itself is, and it is
 * before the end of a cue exactly when the time itself is. A frame that lies less than a
 * millisecond before a cue therefore still shows the cue before.
 */
function frameTimeMs(
  { videoStartPts, videoTimeBase }: SpeechRecognitionResult,
  pts: Pts,
): number | null {
  const ticks = ptsToBigInt(pts) - ptsToBigInt(videoStartPts);
  if (ticks < 0n) {
    return null;
  }
  return Number((ticks * BigInt(videoTimeBase.n) * 1000n) / BigInt(videoTimeBase.d));
}

/**
 * Step 2: the cue that starts at or before `timeMs` and ends after it, or null.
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

/**
 * The text of the subtitle of the frame at `pts`, or null when the frame has no subtitle. `pts` is
 * in the video time base of the source of `result`.
 */
export function subtitleTextOfFrame(
  result: SpeechRecognitionResult,
  pts: Pts,
): string | null {
  if (!isPtsString(pts)) {
    return null;
  }
  const timeMs = frameTimeMs(result, pts);
  return timeMs === null ? null : (cueAt(result.cues, timeMs)?.text ?? null);
}
