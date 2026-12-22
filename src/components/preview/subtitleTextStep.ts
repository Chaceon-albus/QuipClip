/**
 * The pure rule of the subtitle on the preview over time (ADR 085, "The subtitle on the
 * preview", and ADR 091): which text shows after each change of the playback, and which cue is
 * current (ADR 091, "The current subtitle").
 *
 * The two belong to the picture on the screen. After the playback store accepts a seek, it can
 * hold no confirmed frame for a short time: `presentedFrame` is null. The store sets it again when
 * the callback of a frame comes, or, for a paused seek that ends on the last confirmed frame, at the
 * end of the seek with no callback. Until then the two stay as they were. So a frame step or a held
 * step key inside one cue does not turn the subtitle off and on. The rule in each step:
 *
 * - **No subtitle and no current cue** with no result for the picture (`clip` is null), with no
 *   attached element that is ready, while the calibration is not ready (no PTS names a frame then,
 *   ADR 003), during a decode stall, and during a recalibration.
 * - **A frame is presented**: the text and the cue of that frame (`cueOfFrame`), also while a seek
 *   is pending. During a scrub, a frame can arrive while the target of a later seek is still set.
 *   In the pause after a cue, the frame has no text, and the cue stays current.
 * - **No frame, and a seek is pending** (`seekTargetSeconds`): the last text and the last cue stay
 *   while the element, its source and the result are the same as when the two were found. The end
 *   of the seek alone does not change that. Unless the seek fails, the target stays set until the
 *   store confirms a frame, and with no confirmed frame nothing says that the picture changed. The
 *   cue keeps the clip for which it was found: when the seek goes to another clip of the same
 *   source, the picture still belongs to the clip before.
 * - **No frame and no pending seek**, as after a seek that failed: no subtitle and no current cue.
 *
 * A step that finds the same again returns the state before it. So a frame with the same text and
 * the same cue changes nothing.
 *
 * The module has no React, DOM or store dependency.
 */

import type { PlaybackState } from "@/features/playback/types";
import type { SpeechRecognitionResult } from "@/features/speech/result/types";
import { cueOfFrame } from "./subtitleCueModel";

/**
 * The playback facts that the subtitle reads. They are facts of the playback store itself, on the
 * axis of the source, not of the sequence playback, which maps a PTS to the virtual axis.
 */
export type SubtitlePlayback = Pick<
  PlaybackState,
  | "presentedFrame"
  | "calibrationStatus"
  | "isAttached"
  | "isReady"
  | "decodeStall"
  | "isRecalibrating"
  | "seekTargetSeconds"
  | "attachedSourceRevisionKey"
  | "reloadGeneration"
>;

/** The attached clip, and the result of its source. */
export interface RecognizedClip {
  readonly clipId: string;
  readonly result: SpeechRecognitionResult;
}

/** What one step reads. */
export interface SubtitleStepInput {
  readonly playback: SubtitlePlayback;
  /**
   * The attached clip with its result, while the attached element shows the file of that clip: the
   * two have the same revision key. Null with no result, and while the element shows another file.
   * During the change to a clip of another source, the attached clip is the new clip already, and
   * the element is still the element of the clip before.
   */
  readonly clip: RecognizedClip | null;
}

/** The last cue of a clip that starts at or before the frame on the preview. */
export interface CurrentCue extends RecognizedClip {
  /** The number of the cue in the result, from 0. */
  readonly cue: number;
}

/** The text on the preview, the current cue, and what the two were found for. */
export type SubtitleTextState =
  | { readonly text: null; readonly current: null }
  | {
      /** Null in the pause after the current cue. */
      readonly text: string | null;
      /** The same object while the clip, the result and the number are the same. */
      readonly current: CurrentCue;
      /** The revision key of the source of the element. */
      readonly revisionKey: string | null;
      /** The count of the reloads: a reload gives a new element for the same source. */
      readonly reloadGeneration: number;
    };

/** The state with no subtitle and no current cue, and the state at the start. */
export const NO_SUBTITLE: SubtitleTextState = { text: null, current: null };

/** The state after `previous` with the facts of `input`. */
export function stepSubtitleText(
  previous: SubtitleTextState,
  input: SubtitleStepInput,
): SubtitleTextState {
  const { playback, clip } = input;
  if (
    clip === null ||
    !playback.isAttached ||
    !playback.isReady ||
    playback.calibrationStatus !== "ready" ||
    playback.decodeStall !== null ||
    playback.isRecalibrating
  ) {
    return NO_SUBTITLE;
  }
  const { clipId, result } = clip;
  const { reloadGeneration, attachedSourceRevisionKey: revisionKey } = playback;
  const isSameElement =
    previous.current !== null &&
    previous.revisionKey === revisionKey &&
    previous.reloadGeneration === reloadGeneration &&
    previous.current.result === result;
  if (playback.presentedFrame === null) {
    return isSameElement && playback.seekTargetSeconds !== null
      ? previous
      : NO_SUBTITLE;
  }
  const found = cueOfFrame(result, playback.presentedFrame.inferredSourcePts);
  if (found === null) {
    return NO_SUBTITLE;
  }
  const { cue, text } = found;
  const isSameCue =
    previous.current !== null &&
    previous.current.clipId === clipId &&
    previous.current.result === result &&
    previous.current.cue === cue;
  if (isSameElement && isSameCue && previous.text === text) {
    return previous;
  }
  return {
    text,
    current: isSameCue ? previous.current : { clipId, result, cue },
    revisionKey,
    reloadGeneration,
  };
}
