/**
 * The video that the Recognize Speech dialog recognizes (ADR 091, "The recognition of one
 * video"): the scope of its request, the key of its audio, and its duration as text.
 *
 * The dialog reads it from the import of the source, the audio stream override of the source and
 * the timecode format of the interface. It reads no setting, no preset and no segment.
 *
 * The duration is the length of the range that the recognition reads, in the timecode format of
 * that source (ADR 028). When the probe gives no exact end, it comes from the approximate
 * duration.
 */

import type { AudioStreamOverride } from "@/features/media/audioStream";
import type { ImportMediaResult } from "@/features/media/types";
import { resolveTimecodeDisplay } from "@/features/playback/timecodeDisplay";
import type { RecognitionScope } from "@/features/speech/recognition/types";
import {
  videoRecognitionScope,
  type VideoRange,
} from "@/features/speech/recognition/video";
import { recognizedAudioKey } from "@/features/speech/result/result";
import { ptsToBigInt } from "@/lib/time";
import {
  formatElapsedTickSpan,
  timecodePlaceholder,
  type TimecodeFormat,
} from "@/lib/timecode";
import type { Pts, Rational } from "@/types/project";

/** A video whose length is known, so QuipClip can recognize it. */
export interface RecognizeSpeechVideo {
  /** The scope of the request (`videoRecognitionScope`). */
  readonly scope: RecognitionScope;
  /** The key of the audio of the request (`recognizedAudioKey`). */
  readonly audioKey: string;
  /** The start PTS of the video, which is the In PTS of the request. */
  readonly videoStartPts: Pts;
  readonly videoTimeBase: Rational;
  /** The duration of the video, as the dialog shows it. */
  readonly duration: string;
}

/** The text of the duration of `range` for the source of `media` in the format `format`. */
function durationText(
  range: VideoRange,
  media: ImportMediaResult,
  format: TimecodeFormat,
): string {
  const display = resolveTimecodeDisplay(format, media.probe);
  const ticks = ptsToBigInt(range.outPts) - ptsToBigInt(range.inPts);
  const span = formatElapsedTickSpan(0n, ticks, media.probe.videoTimeBase, display);
  return span?.duration ?? timecodePlaceholder(display);
}

/**
 * The video of the source `sourceId`, or null when its length is not known
 * (`videoRecognitionScope`). `media` is undefined for a source that the page does not hold, and
 * the answer is then null too: the page has no length for it.
 */
export function recognizeSpeechVideoOf(
  sourceId: string,
  media: ImportMediaResult | undefined,
  override: AudioStreamOverride | undefined,
  format: TimecodeFormat,
): RecognizeSpeechVideo | null {
  if (media === undefined) {
    return null;
  }
  const scope = videoRecognitionScope(sourceId, media, override);
  if (scope === null) {
    return null;
  }
  const [piece] = scope.pieces;
  return {
    scope,
    audioKey: recognizedAudioKey(media, override),
    videoStartPts: piece.inPts,
    videoTimeBase: media.probe.videoTimeBase,
    duration: durationText(piece, media, format),
  };
}
