/**
 * How the preview plays a source: the web view opens the file itself, a MediaSource plays remux
 * windows of it (ADR 046), or the audio player plays its PCM (ADR 109).
 */

import type { AudioProbe, MediaProbe } from "@/features/media";
import {
  createAudioTimeline,
  type AudioTimeline,
} from "@/features/playback/audio/audioTimeline";
import { mediaDurationFor, videoStartSeconds } from "@/features/playback/mse/timeline";
import { isMacOS, isWindows } from "@/lib/platform";
import type {
  WindowAudio,
  WindowContainer,
} from "@/features/playback/mse/windowClient";
import { findUnplayableFormat, type PreviewPlatform } from "./decodeFailure";

/** The path of a source. */
export type PreviewPath =
  /** The element opens the file through the asset protocol (ADR 003). */
  | { readonly kind: "native" }
  /** A MediaSource plays remux windows of the file. */
  | {
      readonly kind: "mediaSource";
      readonly container: WindowContainer;
      readonly audio: WindowAudio;
      /** The absolute source time of `videoStartPts`. */
      readonly videoStartSeconds: number;
      /** The `duration` of the MediaSource. */
      readonly durationSeconds: number;
    }
  /** The audio player plays PCM windows of an audio source. */
  | { readonly kind: "audio"; readonly timeline: AudioTimeline };

/** The probe fields that the choice reads. */
export type PreviewPathProbe = Pick<
  MediaProbe,
  | "audioOnly"
  | "formatNames"
  | "videoCodec"
  | "approximateDurationSeconds"
  | "videoDurationTicks"
  | "videoStartPts"
  | "videoTimeBase"
>;

export interface PreviewPathInput {
  readonly probe: PreviewPathProbe;
  /**
   * The audio stream that the windows read (`previewAudioStreamOf`: the effective stream), or null
   * when the source has no audio. Its codec decides whether a window copies or transcodes the
   * audio (ADR 070).
   */
  readonly audioStream: Pick<AudioProbe, "codec"> | null;
  /** True for an MP4 whose picture changes (`ImportMediaResult.changesPicture`). */
  readonly changesPicture?: boolean;
  /** The base name of the open file. Only its extension is read. */
  readonly fileName: string;
  readonly platform: PreviewPlatform;
  /** `MediaSource.isTypeSupported`, or null when the web view has no MediaSource. */
  readonly isTypeSupported: ((type: string) => boolean) | null;
}

/** The containers that the remux windows read, by ffprobe format name. */
const WINDOW_CONTAINERS: Readonly<Record<string, WindowContainer>> = {
  flv: "flv",
  mpegts: "mpegTs",
  matroska: "matroska",
};

/**
 * A codec string for each video codec that a window can copy. FFmpeg writes HEVC into MP4 with
 * the `hev1` sample entry. The string of the first init segment decides in the end.
 */
const VIDEO_CODECS: Readonly<Record<string, string>> = {
  h264: "avc1.640028",
  hevc: "hev1.1.6.L93.B0",
};

/** A codec string for each audio codec that a window can copy into MP4. */
const AUDIO_CODECS: Readonly<Record<string, string>> = {
  aac: "mp4a.40.2",
  opus: "opus",
  flac: "flac",
  ac3: "ac-3",
  eac3: "ec-3",
};

const NATIVE: PreviewPath = { kind: "native" };

/**
 * Chooses the path of a source. An audio source takes the audio player, because the web views seek
 * to a wrong place in some audio files (ADR 109). A video source takes the MediaSource path when the
 * platform cannot open its container, or cannot play an MP4 over a change of its picture (ADR 103),
 * the container is one that the windows read, the web view has a MediaSource that accepts the video
 * codec, and the probe gives a duration and a video start.
 * Every other source keeps the native element, which shows the decode failure panel when it
 * fails. Audio that the web view refuses is transcoded. MP3 in MP4 is refused by both web views
 * (ADR 046 measurement 15).
 */
export function choosePreviewPath(input: PreviewPathInput): PreviewPath {
  const { probe, isTypeSupported } = input;
  if (probe.audioOnly === true) {
    // The import refuses a source with no timeline (`isMediaProbe`).
    const timeline = createAudioTimeline(probe);
    return timeline === null ? NATIVE : { kind: "audio", timeline };
  }
  const format = findUnplayableFormat(
    probe.formatNames,
    input.fileName,
    input.platform,
  );
  const container = input.changesPicture
    ? "mp4"
    : format === null
      ? undefined
      : WINDOW_CONTAINERS[format];
  if (container === undefined || isTypeSupported === null) {
    return NATIVE;
  }
  const videoCodec = VIDEO_CODECS[probe.videoCodec.trim().toLowerCase()];
  if (
    videoCodec === undefined ||
    !supports(isTypeSupported, `video/mp4; codecs="${videoCodec}"`)
  ) {
    return NATIVE;
  }
  const durationSeconds = mediaDurationFor(probe.approximateDurationSeconds);
  const startSeconds = videoStartSeconds(probe.videoStartPts, probe.videoTimeBase);
  if (durationSeconds === null || startSeconds === null) {
    return NATIVE;
  }
  return {
    kind: "mediaSource",
    container,
    audio: audioOf(input.audioStream, isTypeSupported),
    videoStartSeconds: startSeconds,
    durationSeconds,
  };
}

function audioOf(
  stream: Pick<AudioProbe, "codec"> | null,
  isTypeSupported: (type: string) => boolean,
): WindowAudio {
  if (stream === null) {
    return "omit";
  }
  const { codec } = stream;
  const string = codec === null ? undefined : AUDIO_CODECS[codec.trim().toLowerCase()];
  return string !== undefined &&
    supports(isTypeSupported, `audio/mp4; codecs="${string}"`)
    ? "copy"
    : "transcode";
}

function supports(isTypeSupported: (type: string) => boolean, type: string): boolean {
  try {
    return isTypeSupported(type);
  } catch {
    return false;
  }
}

/** The platform of the web view. */
export function currentPreviewPlatform(): PreviewPlatform {
  if (isWindows()) {
    return "windows";
  }
  if (isMacOS()) {
    return "macos";
  }
  return "other";
}

/**
 * How the preview of this web view plays `media` (ADR 046), with the audio stream `audioStream`
 * (`previewAudioStreamOf`). The kind of the path does not depend on the audio stream: only the
 * copy or transcode decision of a MediaSource source does.
 */
export function previewPathOfMedia(
  media: {
    readonly probe: PreviewPathProbe;
    readonly fileName: string;
    readonly changesPicture?: boolean;
  },
  audioStream: Pick<AudioProbe, "codec"> | null,
): PreviewPath {
  return choosePreviewPath({
    probe: media.probe,
    audioStream,
    changesPicture: media.changesPicture,
    fileName: media.fileName,
    platform: currentPreviewPlatform(),
    isTypeSupported: mediaSourceSupport(),
  });
}

/** `MediaSource.isTypeSupported` of this web view, or null without a MediaSource. */
export function mediaSourceSupport(): ((type: string) => boolean) | null {
  if (
    typeof MediaSource === "undefined" ||
    typeof MediaSource.isTypeSupported !== "function"
  ) {
    return null;
  }
  return (type) => MediaSource.isTypeSupported(type);
}
