/**
 * The sound of a playhead drag (ADR 019, ADR 022): one audio burst for a scrub seek that moves
 * forward. This module owns the place that the direction of the next burst counts from.
 */

import { scrubCue } from "./cue";

/** The bursts of the scrub seeks of one store. */
export interface ScrubBurst {
  /** Requests the burst of a scrub seek that the element got. */
  readonly requestScrubBurst: (mediaTime: number) => void;
  /** Takes the target of an exact seek as the place that the next scrub sample counts from. */
  readonly startFrom: (mediaTime: number) => void;
  /** Forgets that place, so the next scrub sample counts as a forward one. */
  readonly forget: () => void;
}

/** Creates the bursts of one store, with no place to count from. */
export function createScrubBurst(): ScrubBurst {
  // Position of the last scrub audio burst request, or of the last backward scrub sample, which
  // stops the burst instead, or of the last exact seek when that came later. Tracks drag
  // direction and skips audio on zero-distance moves (ADR 019, ADR 022).
  let lastScrubAudioTarget: number | null = null;

  /**
   * Requests an audio burst for a scrub seek that has been issued to the element (ADR 022).
   *
   * Audio is requested only when a seek is issued to the element rather than when queued,
   * so that the burst cadence follows the picture decoding cadence. Direction reflects
   * the sign of the movement from the last burst target (1 for forward or initial, -1 for backward).
   * Zero-distance moves are skipped.
   *
   * A backward sample plays no burst and stops the one that sounds. Audio does not play
   * backwards, so each backward burst would seek and play a forward snippet over the frames the
   * drag just left, and a backward drag would sound as a stutter. The sample still becomes the
   * last burst target, so the direction of the next sample counts from it.
   */
  const requestScrubBurst = (mediaTime: number): void => {
    let direction: 1 | -1;
    if (lastScrubAudioTarget === null) {
      direction = 1;
    } else if (mediaTime > lastScrubAudioTarget) {
      direction = 1;
    } else if (mediaTime < lastScrubAudioTarget) {
      direction = -1;
    } else {
      return;
    }
    lastScrubAudioTarget = mediaTime;
    if (direction < 0) {
      scrubCue.stop();
      return;
    }
    // A drag keeps the sound near the pointer, so the controller applies the tight lag limit
    // of a drag (ADR 019).
    scrubCue.request(mediaTime, direction, "drag");
  };

  return {
    requestScrubBurst,
    startFrom: (mediaTime) => {
      lastScrubAudioTarget = mediaTime;
    },
    forget: () => {
      lastScrubAudioTarget = null;
    },
  };
}
