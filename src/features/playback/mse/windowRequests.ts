/**
 * The requests of the PCM windows, and the parts of the window requests that name the streams of a
 * source (ADR 070, ADR 103).
 *
 * The page reads one audio stream of a source in its remux windows and in the PCM windows of
 * the cue (`previewAudioStreamOf`). A window of a source that is not an FLV names that stream by
 * its absolute index, and FFmpeg maps it by that index.
 */

import type { Rational } from "@/types/project";
import type { WindowContainer, WindowRequest } from "./windowClient";

/**
 * The audio stream field of a window request (ADR 070): the absolute index `streamIndex` for a
 * source that is not an FLV. An FLV window maps the one audio stream of the tags that Rust
 * writes, so its request carries no index. A source with no audio stream carries none either.
 */
export function audioStreamField(
  container: WindowContainer,
  streamIndex: number | null,
): Pick<WindowRequest, "audioStreamIndex"> {
  return container === "flv" || streamIndex === null
    ? {}
    : { audioStreamIndex: streamIndex };
}

/**
 * The video stream field of a video window (ADR 103): the absolute index `streamIndex` for an MP4.
 * The windows of the other containers read the first video stream.
 */
export function videoStreamField(
  container: WindowContainer,
  streamIndex: number,
): Pick<WindowRequest, "videoStreamIndex"> {
  return container === "mp4" ? { videoStreamIndex: streamIndex } : {};
}

/** The file and the audio stream that a PCM window of the audio lane reads. */
export interface PcmWindowSource {
  readonly path: string;
  readonly size: number;
  readonly mtime: number;
  /** Not `flv`: the PCM of an FLV comes with its video windows. */
  readonly container: WindowContainer;
  /** The container start time of the probe, for the input seek of the window. */
  readonly formatStartTime: Rational | null;
  readonly audioCodec: string | null;
  /** The absolute index of the audio stream that the window decodes (`previewAudioStreamOf`). */
  readonly audioStreamIndex: number | null;
}

/** The facts of an audio source that the windows of its player read (ADR 109). */
export type PlayerWindowSource = Omit<
  PcmWindowSource,
  "container" | "audioCodec" | "audioStreamIndex"
> & {
  /** The absolute index of the audio stream that the player plays (`previewAudioStreamOf`). */
  readonly audioStreamIndex: number;
  /** The channels of the audio stream, or null when the probe does not know them. */
  readonly channels: number | null;
  /** The format names of the probe. */
  readonly formatNames: readonly string[];
};

/** The channels of the PCM of a player: mono stays mono, and each other stream becomes stereo. */
export function playerChannels(channels: number | null): 1 | 2 {
  return channels === 1 ? 1 : 2;
}

/**
 * The request of a window of the player of an audio source (ADR 109). It takes the video lane, because
 * the step cue of the same source takes the audio lane.
 */
export function playerWindowRequest(
  source: PlayerWindowSource,
  startSeconds: number,
): WindowRequest {
  return {
    path: source.path,
    size: source.size,
    mtime: source.mtime,
    lane: "video",
    container: "audio",
    start: { kind: "time", seconds: startSeconds },
    formatStartTime: source.formatStartTime,
    audio: "omit",
    pcmChannels: playerChannels(source.channels),
    mpegTs: source.formatNames.includes("mpegts"),
    audioStreamIndex: source.audioStreamIndex,
  };
}

/** The request of the PCM window of the cue that starts at `startSeconds` of the source. */
export function pcmWindowRequest(
  source: PcmWindowSource,
  startSeconds: number,
): WindowRequest {
  return {
    path: source.path,
    size: source.size,
    mtime: source.mtime,
    lane: "audio",
    container: source.container,
    start: { kind: "time", seconds: startSeconds },
    formatStartTime: source.formatStartTime,
    audio: "copy",
    audioCodec: source.audioCodec,
    ...audioStreamField(source.container, source.audioStreamIndex),
  };
}
