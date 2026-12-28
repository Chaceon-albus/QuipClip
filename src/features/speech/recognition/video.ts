/**
 * The request of a recognition of one whole video (ADR 091, "The recognition of one video").
 *
 * The request has one source and one piece, and the segment count 1. The preset is
 * `RECOGNITION_PRESET`, a fixed preset in the code, so the settings and the export presets do not
 * change a recognition.
 *
 * The module has no React, DOM or store dependency.
 */

import {
  effectiveAudioStreamOf,
  type AudioStreamOverride,
} from "@/features/media/audioStream";
import type { ImportMediaResult, MediaProbe } from "@/features/media/types";
import type { ExportSource } from "@/features/export/types";
import type { Preset } from "@/features/settings/types";
import {
  assertPositiveTimeBase,
  I64_MAX,
  isPtsString,
  isTickCountString,
  isValidApproximateDuration,
  ptsFromBigInt,
  ptsToBigInt,
  tickCountToBigInt,
} from "@/lib/time";
import type { Pts } from "@/types/project";
import { recognitionStreamsOf } from "./request";
import type { RecognitionScope } from "./types";

/**
 * The preset of each recognition (ADR 091): 48000 Hz, stereo, 30 frames per second, and no gain.
 *
 * Rust makes the plan of an export from it and runs only the audio, so no encoder runs and no
 * file gets the container. Rust checks each field all the same, as it checks a preset of the
 * settings, so each field has a value that it accepts. The user never sees the preset.
 */
export const RECOGNITION_PRESET: Preset = {
  id: "speech-recognition",
  name: "Speech Recognition",
  container: "mp4",
  defaultStreams: "videoAndAudio",
  videoEncoder: "libx264",
  audioEncoder: "aac",
  audioSampleRate: 48000,
  audioChannels: "stereo",
  audioGainTenthsDb: 0,
  adjustAudioGainByDefault: false,
  quality: { kind: "crf", value: 20 },
  resolution: "source",
  frameRate: { n: 30, d: 1 },
  pixelFormat: "yuv420p",
  videoOptions: [],
  audioOptions: [],
};

/** The facts of a probe that give the range of a recognition. */
export type VideoRangeProbe = Pick<
  MediaProbe,
  | "videoTimeBase"
  | "videoStartPts"
  | "videoEndPts"
  | "videoDurationTicks"
  | "approximateDurationSeconds"
>;

/** The half-open range `[inPts, outPts)` that a recognition of a whole video reads. */
export interface VideoRange {
  readonly inPts: Pts;
  readonly outPts: Pts;
}

/**
 * The whole ticks of `seconds`, rounded up, or null when `seconds` is not a duration or the count
 * is not a safe integer. The caller checks the time base.
 */
function ticksRoundedUp(
  seconds: number | null,
  timeBase: MediaProbe["videoTimeBase"],
): bigint | null {
  if (!isValidApproximateDuration(seconds)) {
    return null;
  }
  const ticks = Math.ceil((seconds * timeBase.d) / timeBase.n);
  return Number.isSafeInteger(ticks) ? BigInt(ticks) : null;
}

/**
 * The range that a recognition of the video of `probe` reads (ADR 091), or null when the length of
 * the video is not known.
 *
 * The In PTS is the start PTS of the video. The Out PTS is the first of these that the probe gives
 * and that is after the In PTS:
 *
 * 1. `videoEndPts`.
 * 2. The start plus `videoDurationTicks`.
 * 3. The start plus `approximateDurationSeconds`, rounded up to a tick. The Out PTS is not an edit
 *    boundary, so it can come from the approximate value (ADR 002, ADR 091).
 *
 * The duration of the web view is not one of them, so a video with only that duration has no
 * range.
 */
export function recognizedRangeOf(probe: VideoRangeProbe): VideoRange | null {
  const { videoTimeBase, videoStartPts, videoEndPts, videoDurationTicks } = probe;
  if (!isPtsString(videoStartPts)) {
    return null;
  }
  try {
    assertPositiveTimeBase(videoTimeBase);
  } catch {
    return null;
  }
  const start = ptsToBigInt(videoStartPts);
  const approximate = ticksRoundedUp(probe.approximateDurationSeconds, videoTimeBase);
  const candidates = [
    isPtsString(videoEndPts) ? ptsToBigInt(videoEndPts) : null,
    isTickCountString(videoDurationTicks)
      ? start + tickCountToBigInt(videoDurationTicks)
      : null,
    approximate === null ? null : start + approximate,
  ];
  for (const end of candidates) {
    if (end !== null && end > start && end <= I64_MAX) {
      return { inPts: videoStartPts, outPts: ptsFromBigInt(end) };
    }
  }
  return null;
}

/**
 * The scope of the recognition of the whole video of the source `sourceId`, or null when the
 * length of the video is not known (`recognizedRangeOf`).
 *
 * The source has its path, its revision, and `audioStream` only when the user chose an audio track
 * for it (ADR 070). An audio source has `audioOnly` (ADR 109). The recognition always checks the
 * revision.
 */
export function videoRecognitionScope(
  sourceId: string,
  media: ImportMediaResult,
  override: AudioStreamOverride | undefined,
): RecognitionScope | null {
  const range = recognizedRangeOf(media.probe);
  if (range === null) {
    return null;
  }
  const source: ExportSource = {
    id: sourceId,
    path: media.path,
    expectedRevision: { size: media.size, mtime: media.mtime },
  };
  if (override !== undefined) {
    source.audioStream = { ...override };
  }
  if (media.probe.audioOnly === true) {
    source.audioOnly = true;
  }
  return {
    sources: [source],
    pieces: [{ sourceId, inPts: range.inPts, outPts: range.outPts }],
    segmentCount: 1,
    preset: RECOGNITION_PRESET,
    streams: recognitionStreamsOf([source]),
    effectiveAudio: { [sourceId]: effectiveAudioStreamOf(media.probe, override) },
  };
}
