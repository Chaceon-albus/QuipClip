/**
 * The request of a recognition of speech (ADR 085, "The commands").
 *
 * A recognition reads one whole video (ADR 091). The page builds its scope
 * (`videoRecognitionScope`), and this module turns it into the request that Rust decodes.
 */

import type { ExportSource } from "@/features/export/types";
import type { SpeechEngine, SpeechLanguage } from "../types";
import type {
  RecognitionRequest,
  RecognitionStartScope,
  RecognitionStreams,
} from "./types";

/**
 * The streams of a recognition of `sources`: `audioOnly` when each one is an audio source (ADR
 * 109), or else `videoAndAudio`. Rust has the same rule.
 */
export function recognitionStreamsOf(
  sources: readonly Pick<ExportSource, "audioOnly">[],
): RecognitionStreams {
  return sources.length > 0 && sources.every(({ audioOnly }) => audioOnly === true)
    ? "audioOnly"
    : "videoAndAudio";
}

/**
 * The request of `start_speech_recognition`: the five fields of the scope, the engine, the
 * language and the number, and nothing more, because Rust refuses another key. `effectiveAudio`
 * stays on the page. `localOnly` goes only when it is true.
 */
export function buildRecognitionRequest(
  scope: RecognitionStartScope,
  engine: SpeechEngine,
  language: SpeechLanguage,
  sequence: number,
): RecognitionRequest {
  return {
    sources: scope.sources,
    pieces: scope.pieces,
    segmentCount: scope.segmentCount,
    preset: scope.preset,
    streams: scope.streams,
    engine,
    language,
    sequence,
    ...(scope.localOnly === true ? { localOnly: true as const } : {}),
  };
}
