/**
 * The pure rules that find the cue and the subtitle of a frame of the preview (ADR 091, "The
 * subtitle on the preview" and "The current subtitle").
 *
 * 1. The time of the frame: its PTS less the start PTS of the video (`frameTimeMs`).
 * 2. The last cue that starts at or before that time (`lastCueAt`). It is the current cue, also in
 *    the pause after its end.
 * 3. The text of that cue, while the time is before its end.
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
 * Step 2: the number of the last cue that starts at or before `timeMs`, or -1 when there is none.
 *
 * The cues are in the order of their starts. A binary search finds the cue: a result can hold
 * thousands of cues, and the preview asks for each frame of a playback.
 */
function lastCueAt(cues: readonly RecognitionCue[], timeMs: number): number {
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
  return low - 1;
}

/** The cue of a frame. */
export interface FrameCue {
  /** The number of the cue in its result, from 0. */
  readonly cue: number;
  /** The text of the subtitle of the frame, or null when the cue ended at or before the frame. */
  readonly text: string | null;
}

/**
 * The last cue that starts at or before the frame at `pts`, or null when there is none. `pts` is in
 * the video time base of the source of `result`.
 *
 * The cues do not overlap, so only that cue can hold the frame, and its text is the subtitle.
 */
export function cueOfFrame(result: SpeechRecognitionResult, pts: Pts): FrameCue | null {
  if (!isPtsString(pts)) {
    return null;
  }
  const timeMs = frameTimeMs(result, pts);
  const cue = timeMs === null ? -1 : lastCueAt(result.cues, timeMs);
  if (timeMs === null || cue === -1) {
    return null;
  }
  const { text, endMs } = result.cues[cue];
  return { cue, text: timeMs < endMs ? text : null };
}
