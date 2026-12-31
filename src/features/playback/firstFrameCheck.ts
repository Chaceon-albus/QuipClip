/**
 * The self-check of the known anchor of a source (ADR 046, ADR 107): the first frame callback of each
 * attached element must report the frame that the element presents first.
 *
 * This module owns the expected frame, and what can make the callback name another one. A source
 * with no known anchor has no check: the guard of `calibrationAnchor.ts` tests its first callback.
 */

import { halfFrameSeconds } from "./frameGrid";
import type { SeekEntry } from "./issuedSeek";
import { firstPictureSeek, knownAnchor } from "./knownAnchor";
import { firstFrameToleranceSeconds } from "./seekGeometry";
import type { PlaybackSource } from "./types";

/**
 * What a frame callback of a source with a known anchor reports:
 *
 * - `frame`: a frame. The callback passed the check or skipped it, or it is a later callback.
 * - `mismatch`: another frame than the expected first one, so the anchor can be wrong.
 * - `clock`: possibly the position of the clock in place of a frame, so it gives no PTS.
 */
export type CheckedCallback = "frame" | "mismatch" | "clock";

/** The self-check of one store. */
export interface FirstFrameCheck {
  /** Starts the check of a new element of `source`. */
  readonly attachSource: (source: PlaybackSource) => void;
  /** Ends the check, for a detach and a reset. */
  readonly forget: () => void;
  /**
   * Takes the media time of the first frame of a remux window (syncExpectedFirstFrame). Only the
   * first window names the first frame. A later call, after the first frame callback or after an
   * earlier window, has nothing to check.
   */
  readonly expectFrame: (mediaTime: number) => void;
  /**
   * Skips the check when a seek or the repair of a seek goes to another frame of `source` before the
   * first frame callback.
   */
  readonly noteMove: (source: PlaybackSource | null, entry: SeekEntry) => void;
  /**
   * Skips the check of a playback that starts before the first frame callback. A playing element
   * reports to its frame callback only the latest frame since the last callback, so the first
   * callback can name a later frame than the expected first frame (ADR 046).
   */
  readonly notePlay: () => void;
  /** Ends the check, because the source lost precise editing. */
  readonly cancel: () => void;
  /** Tells what a callback at `mediaTime` reports. The first callback of the element ends the check. */
  readonly checkCallback: (
    source: PlaybackSource,
    mediaTime: number,
  ) => CheckedCallback;
}

/** Creates the self-check of one store, with nothing to check. */
export function createFirstFrameCheck(): FirstFrameCheck {
  // The media time of the first frame that the first remux window of a MediaSource source
  // presents (syncExpectedFirstFrame), or the known anchor of a native source (ADR 107), and
  // whether the first frame callback still has to be compared with it (ADR 046). Only a source
  // with a known anchor runs the check.
  let expectedFirstFrame: number | null = null;
  let firstFrameCheckPending = false;
  // True when a seek of the store before that first frame callback makes the callback name
  // another frame, so the check is skipped.
  let movedBeforeFirstFrame = false;
  // True when a playback started before that first frame callback, which can then name a later
  // frame, so the check is skipped too.
  let playedBeforeFirstFrame = false;

  /**
   * True when a seek before the first frame callback still shows the expected first frame
   * (ADR 046): an exact seek into that frame, such as the seek over a start gap. The frame
   * starts at the expected time and lasts one nominal interval. The bounds lie a quarter of an
   * interval away from the start of the frame and from the start of the next frame, where the
   * seeks of the store aim, so the rounding of the times never decides. A real frame of a
   * source on milliseconds can start before its nominal start, so a seek to the next frame
   * must fall outside. A scrub seek lands on a keyframe, so it shows another frame.
   *
   * The check of a native source allows for half a tick only, and its second frame can start one tick
   * behind the first one, also when the two frame rates of the probe are equal. So only a seek to the
   * first PTS keeps that check (ADR 107).
   */
  const seekShowsExpectedFrame = (
    source: PlaybackSource | null,
    entry: SeekEntry,
  ): boolean => {
    if (entry.scrub || expectedFirstFrame === null || source === null) {
      return false;
    }
    const first = firstPictureSeek(source);
    if (first !== null) {
      return entry.mediaTime === first.mediaTime;
    }
    const half = halfFrameSeconds(source);
    return (
      entry.mediaTime > expectedFirstFrame - half / 2 &&
      entry.mediaTime < expectedFirstFrame + (3 * half) / 2
    );
  };

  return {
    attachSource: (source) => {
      // A native source starts with the picture of its known anchor. The first remux window of a
      // MediaSource source names its first frame later (expectFrame).
      expectedFirstFrame = source.mediaSource === true ? null : knownAnchor(source);
      // The player of an audio source knows its position, so its first report needs no check.
      firstFrameCheckPending =
        source.audioOnly !== true && knownAnchor(source) !== null;
      movedBeforeFirstFrame = false;
      playedBeforeFirstFrame = false;
    },
    forget: () => {
      expectedFirstFrame = null;
      firstFrameCheckPending = false;
      movedBeforeFirstFrame = false;
      playedBeforeFirstFrame = false;
    },
    expectFrame: (mediaTime) => {
      if (firstFrameCheckPending && expectedFirstFrame === null) {
        expectedFirstFrame = mediaTime;
      }
    },
    noteMove: (source, entry) => {
      if (firstFrameCheckPending && !movedBeforeFirstFrame) {
        movedBeforeFirstFrame = !seekShowsExpectedFrame(source, entry);
      }
    },
    notePlay: () => {
      if (firstFrameCheckPending) {
        playedBeforeFirstFrame = true;
      }
    },
    cancel: () => {
      firstFrameCheckPending = false;
    },
    checkCallback: (source, mediaTime) => {
      if (!firstFrameCheckPending) {
        return "frame";
      }
      firstFrameCheckPending = false;
      if (
        !movedBeforeFirstFrame &&
        !playedBeforeFirstFrame &&
        expectedFirstFrame !== null &&
        Math.abs(mediaTime - expectedFirstFrame) > firstFrameToleranceSeconds(source)
      ) {
        console.warn(
          `preview: the first frame shows at media time ${mediaTime}, not at the expected ${expectedFirstFrame}; the calibration is unavailable for this element`,
        );
        return "mismatch";
      }
      // Behind a play that starts during the first seek, WebKit can report the position of the
      // clock of a native source in place of a frame (ADR 107). So this callback gives no PTS. The
      // next one names its frame.
      return playedBeforeFirstFrame && source.mediaSource !== true ? "clock" : "frame";
    },
  };
}
