/**
 * The result that the cues of a subtitle file give to a video (ADR 094, "The import").
 *
 * A time in the file counts from the start of the container, as in the form Original video of Save
 * Subtitles, and a time of a result counts from the first video frame. So an import subtracts the
 * offset that the save adds (`originalVideoOffsetMs`), and an export and an import of one video give
 * the same cues.
 *
 * - A cue that starts before the first frame starts at that frame.
 * - A cue that ends at or before the first frame is left out, and the answer has the number of these
 *   cues.
 *
 * The result has no engine and no language. It belongs to the audio stream that the source has at the
 * call (`recognizedAudioKey`), so each part of the page finds it as it finds the result of a
 * recognition.
 *
 * The module has no React, DOM or store dependency.
 */

import type { AudioStreamOverride } from "@/features/media/audioStream";
import type { MediaProbe } from "@/features/media/types";
import {
  recognizedAudioKey,
  type RecognizedMedia,
} from "@/features/speech/result/result";
import type { SpeechRecognitionResult } from "@/features/speech/result/types";
import type { SubtitleCueWire } from "@/features/speech/subtitles/types";
import type { SubtitleImportBlock } from "@/features/speech/subtitlesWindow";
import { originalVideoOffsetMs } from "./saveSubtitlesModel";

/** The facts of an imported video that decide the result of a subtitle file. */
export type SubtitledMedia = RecognizedMedia & {
  readonly probe: Pick<
    MediaProbe,
    "formatStartTime" | "videoStartPts" | "videoTimeBase"
  >;
};

export type ImportedSubtitles =
  | {
      readonly kind: "result";
      /** The result. It has a cue. */
      readonly result: SpeechRecognitionResult;
      /** The number of the cues that end at or before the first video frame. */
      readonly leftOut: number;
    }
  | {
      readonly kind: "refused";
      readonly reason: Extract<SubtitleImportBlock, "noStartPts" | "noCueLeft">;
    };

/**
 * `cues` with their times less `offsetMs`, and the number of the cues that are left out. The cues are
 * in the order of their starts and do not overlap, and the answer keeps that.
 */
export function cuesFromFirstFrame(
  cues: readonly SubtitleCueWire[],
  offsetMs: number,
): { readonly cues: readonly SubtitleCueWire[]; readonly leftOut: number } {
  const kept = cues
    .filter(({ endMs }) => endMs > offsetMs)
    .map(({ startMs, endMs, text }) => ({
      startMs: Math.max(startMs - offsetMs, 0),
      endMs: endMs - offsetMs,
      text,
    }));
  return { cues: kept, leftOut: cues.length - kept.length };
}

/**
 * The result that `cues`, with the times of a file, give to the source of `media` with the audio
 * stream override `override`, or the reason why they give none.
 */
export function importedSubtitlesOf(
  cues: readonly SubtitleCueWire[],
  media: SubtitledMedia,
  override: AudioStreamOverride | undefined,
): ImportedSubtitles {
  const { formatStartTime, videoStartPts, videoTimeBase } = media.probe;
  if (videoStartPts === null) {
    return { kind: "refused", reason: "noStartPts" };
  }
  const offsetMs = originalVideoOffsetMs({
    formatStartTime: formatStartTime ?? null,
    result: { videoStartPts, videoTimeBase },
  });
  const kept = cuesFromFirstFrame(cues, offsetMs);
  if (kept.cues.length === 0) {
    return { kind: "refused", reason: "noCueLeft" };
  }
  return {
    kind: "result",
    result: {
      engine: null,
      language: null,
      audioKey: recognizedAudioKey(media, override),
      videoStartPts,
      videoTimeBase: { n: videoTimeBase.n, d: videoTimeBase.d },
      cues: kept.cues,
    },
    leftOut: kept.leftOut,
  };
}
