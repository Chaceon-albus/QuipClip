/**
 * The pure rules of the results of the recognitions of speech (ADR 091, "The results").
 *
 * - `recognizedAudioKey`: the key of the audio of a source now.
 * - `recognizedFileKey`: the start of the keys of all audio tracks of a file.
 * - `resultOfSource`: the result that a source has now.
 * - `buildRecognitionResult`: the result of a request and of its `finished` end.
 *
 * The module has no React, DOM or store dependency.
 */

import {
  effectiveAudioStreamOf,
  type AudioStreamOverride,
} from "@/features/media/audioStream";
import type { ImportMediaResult, MediaProbe } from "@/features/media/types";
import type { RecognitionResult } from "../recognition/types";
import type { RecognitionRecord, SpeechRecognitionResult } from "./types";

/** The facts of an imported file that decide its key. */
export type RecognizedMedia = Pick<ImportMediaResult, "path" | "size" | "mtime"> & {
  readonly probe: Pick<MediaProbe, "audio" | "audioOnly" | "formatNames">;
};

/**
 * The key of the audio of the source of `media` with the audio stream override `override`: the
 * path and the revision of the file, true for an audio source, whose result has the time base of its
 * audio (ADR 109), and its effective audio stream (ADR 070).
 *
 * It holds the effective stream, not the override. So a source with no override and a source with
 * an override of its preferred stream have one key, and a change of the audio track and a change
 * back give the first key again. It holds no id, so two sources of one revision of a file have one
 * key.
 */
export function recognizedAudioKey(
  media: RecognizedMedia,
  override: AudioStreamOverride | undefined,
): string {
  const stream = effectiveAudioStreamOf(media.probe, override);
  return JSON.stringify([
    media.path,
    media.size,
    media.mtime,
    media.probe.audioOnly === true,
    stream === null
      ? null
      : [stream.index, stream.codec, stream.sampleRate, stream.channels],
  ]);
}

/**
 * The start of the key of each audio stream of the file of `media` (`recognizedAudioKey`), which no key
 * of another file or of another revision has. So the keys that start with it are the keys of all audio
 * tracks of that file.
 */
export function recognizedFileKey(
  media: Pick<RecognizedMedia, "path" | "size" | "mtime">,
): string {
  // The comma ends the last number, so `12` is not the start of `123`.
  return `${JSON.stringify([media.path, media.size, media.mtime]).slice(0, -1)},`;
}

/**
 * The result that the source of `media` has now: the result with the key that the source has now,
 * or null. `media` is undefined for a source that the page does not hold.
 *
 * Each call makes the key. A caller that asks for each frame keeps the answer, and asks again only
 * after a change of the results, of the media or of the overrides.
 */
export function resultOfSource(
  results: ReadonlyMap<string, SpeechRecognitionResult>,
  media: RecognizedMedia | undefined,
  override: AudioStreamOverride | undefined,
): SpeechRecognitionResult | null {
  if (media === undefined || results.size === 0) {
    return null;
  }
  return results.get(recognizedAudioKey(media, override)) ?? null;
}

/**
 * The result of the request of `record` from its `finished` end, or null when the end does not
 * have one start of 0. The request has one piece, so that piece starts at 0 in the audio of the
 * recognition, and a time of a cue is the time from the start PTS of the video (ADR 091).
 */
export function buildRecognitionResult(
  record: RecognitionRecord,
  finished: RecognitionResult,
): SpeechRecognitionResult | null {
  if (finished.starts.length !== 1 || finished.starts[0] !== 0) {
    return null;
  }
  return {
    engine: record.engine,
    language: record.language,
    audioKey: record.audioKey,
    videoStartPts: record.videoStartPts,
    videoTimeBase: { n: record.videoTimeBase.n, d: record.videoTimeBase.d },
    cues: finished.cues.map((cue) => ({ ...cue })),
  };
}
