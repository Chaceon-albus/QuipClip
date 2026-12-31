/**
 * How the preview reads the media of the attached clip: the audio stream, the path, and the
 * descriptions that the playback store and the remux windows take.
 */

import {
  audioOverrideStore,
  getGeneratedSourceId,
  previewAudioStreamOf,
  type AudioProbe,
  type AudioStreamOverride,
  type ImportMediaResult,
} from "@/features/media";
import type { PlaybackSource } from "@/features/playback";
import type { MseSource } from "@/features/playback/mse/controller";
import { ANCHOR_MEDIA_TIME } from "@/features/playback/mse/timeline";
import { previewPathOfMedia, type PreviewPath } from "./previewPath";

/**
 * The audio stream of `media` that the preview reads: its effective stream under `overrides`
 * (ADR 070). The default reads the override store now, as the ref callback of an element does
 * when it starts the windows.
 */
export function previewStreamOf(
  media: ImportMediaResult,
  overrides: Readonly<
    Record<string, AudioStreamOverride>
  > = audioOverrideStore.getState().overrides,
): AudioProbe | null {
  const sourceId = getGeneratedSourceId(media);
  return previewAudioStreamOf(
    media.probe,
    sourceId === null ? undefined : overrides[sourceId],
  );
}

/**
 * How the preview plays a source: the element opens it, or a MediaSource plays it (ADR 046).
 * `stream` is the audio stream that the windows read, whose codec decides between a copy and a
 * transcode of the audio.
 */
export function previewPathOf(
  media: ImportMediaResult,
  stream: AudioProbe | null = previewStreamOf(media),
): PreviewPath {
  return previewPathOfMedia(media, stream);
}

/**
 * The source as the remux windows of a MediaSource source need it (ADR 046). `stream` is the
 * stream whose codec chose `path.audio`, and the windows map it (ADR 070).
 */
export function toMseSource(
  media: ImportMediaResult,
  path: Extract<PreviewPath, { kind: "mediaSource" }>,
  stream: AudioProbe | null,
  rescanConfig: boolean,
): MseSource {
  return {
    path: media.path,
    size: media.size,
    mtime: media.mtime,
    container: path.container,
    formatStartTime: media.probe.formatStartTime ?? null,
    videoStartSeconds: path.videoStartSeconds,
    durationSeconds: path.durationSeconds,
    audio: path.audio,
    audioCodec: stream?.codec ?? null,
    audioStreamIndex: stream?.index ?? null,
    videoStreamIndex: media.probe.videoStreamIndex,
    pcm: stream !== null,
    rescanConfig,
  };
}

/**
 * Builds the timing descriptor the playback store attaches, or null when no media is open.
 */
export function toPlaybackSource(
  media: ImportMediaResult | null,
): PlaybackSource | null {
  if (!media) {
    return null;
  }
  // The anchor of a MediaSource source is known before its first frame (ADR 046), and so is the anchor
  // of an audio source (ADR 109), and of an MP4 whose import gives the time of its first picture (ADR
  // 107, ADR 108).
  const path = previewPathOf(media).kind;
  const first = media.firstPictureTime;
  return {
    path: media.path,
    size: media.size,
    mtime: media.mtime,
    videoTimeBase: media.probe.videoTimeBase,
    videoStartPts: media.probe.videoStartPts,
    videoDurationTicks: media.probe.videoDurationTicks,
    approximateDurationSeconds: media.probe.approximateDurationSeconds,
    avgFrameRate: media.probe.avgFrameRate,
    rFrameRate: media.probe.rFrameRate,
    reportedFrameCount: media.probe.reportedFrameCount,
    mediaSource: path === "mediaSource",
    audioOnly: path === "audio",
    anchorMediaTime:
      path !== "native"
        ? ANCHOR_MEDIA_TIME
        : first === undefined
          ? null
          : first.n / first.d,
  };
}
