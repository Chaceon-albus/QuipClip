/**
 * The pure rule of the subtitle on the preview over time (ADR 085, "The subtitle on the
 * preview"): which text shows after each change of the playback.
 *
 * The text belongs to the picture on the screen. After the playback store accepts a seek, it can
 * hold no confirmed frame for a short time: `presentedFrame` is null. The store sets it again when
 * the callback of a frame comes, or, for a paused seek that ends on the last confirmed frame, at the
 * end of the seek with no callback. Until then the text stays as it was. So a frame step or a held
 * step key inside one cue does not turn the subtitle off and on. The rule in each step:
 *
 * - **No subtitle** with no result, with no attached element that is ready, with an element that
 *   shows another file than the file of the attached clip (`sourceId` is null), while the
 *   calibration is not ready (no PTS names a frame then, ADR 003), during a decode stall, and during
 *   a recalibration.
 * - **A frame is presented**: the text of that frame, also while a seek is pending. During a
 *   scrub, a frame can arrive while the target of a later seek is still set.
 * - **No frame, and a seek is pending** (`seekTargetSeconds`): the last text stays while the
 *   element, its source and the result are the same as when the text was found. The end of the seek
 *   alone does not change that. Unless the seek fails, the target stays set until the store confirms
 *   a frame, and with no confirmed frame nothing says that the picture changed.
 * - **No frame and no pending seek**, as after a seek that failed: no subtitle.
 *
 * The module has no React, DOM or store dependency.
 */

import type { PlaybackState } from "@/features/playback/types";
import type { ProgramPiece } from "@/features/sequence/programParts";
import type { SpeechRecognitionResult } from "@/features/speech/result/types";
import { subtitleTextOfFrame } from "./subtitleCueModel";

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

/** What one step reads. */
export interface SubtitleStepInput {
  readonly playback: SubtitlePlayback;
  /**
   * The source of the attached clip while the attached element shows the file of that clip: the two
   * have the same revision key. Null otherwise, also when another clip on the sequence has the
   * source of the element. During the change to a clip of another source, the attached clip is the
   * new clip already, and the element is still the element of the clip before.
   */
  readonly sourceId: string | null;
  readonly result: SpeechRecognitionResult | null;
  /** See `SubtitleCueInput`. */
  readonly programPiece: ProgramPiece | null;
  /** See `SubtitleCueInput`. */
  readonly isCurrent: boolean;
}

/** The text on the preview, and what it was found for. */
export type SubtitleTextState =
  | { readonly text: null }
  | {
      readonly text: string;
      /** The revision key of the source of the element. */
      readonly revisionKey: string | null;
      /** The count of the reloads: a reload gives a new element for the same source. */
      readonly reloadGeneration: number;
      readonly sourceId: string;
      readonly result: SpeechRecognitionResult;
    };

/** The state with no subtitle, and the state at the start. */
export const NO_SUBTITLE: SubtitleTextState = { text: null };

/** The state after `previous` with the facts of `input`. */
export function stepSubtitleText(
  previous: SubtitleTextState,
  input: SubtitleStepInput,
): SubtitleTextState {
  const { playback, sourceId, result, programPiece, isCurrent } = input;
  if (
    result === null ||
    sourceId === null ||
    !playback.isAttached ||
    !playback.isReady ||
    playback.calibrationStatus !== "ready" ||
    playback.decodeStall !== null ||
    playback.isRecalibrating
  ) {
    return NO_SUBTITLE;
  }
  const revisionKey = playback.attachedSourceRevisionKey;
  const { reloadGeneration } = playback;
  const frame = playback.presentedFrame;
  if (frame === null) {
    const holds =
      playback.seekTargetSeconds !== null &&
      previous.text !== null &&
      previous.revisionKey === revisionKey &&
      previous.reloadGeneration === reloadGeneration &&
      previous.sourceId === sourceId &&
      previous.result === result;
    return holds ? previous : NO_SUBTITLE;
  }
  const text = subtitleTextOfFrame({
    result,
    frame: { sourceId, pts: frame.inferredSourcePts },
    programPiece,
    isCurrent,
  });
  return text === null
    ? NO_SUBTITLE
    : { text, revisionKey, reloadGeneration, sourceId, result };
}
