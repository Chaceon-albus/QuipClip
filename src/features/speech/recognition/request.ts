/**
 * The request of a recognition of speech (ADR 085, "The commands").
 *
 * A recognition reads one whole video (ADR 091). The page builds its scope
 * (`videoRecognitionScope`), and this module turns it into the request that Rust decodes.
 */

import type { SpeechEngine, SpeechLanguage } from "../types";
import type { RecognitionRequest, RecognitionScope } from "./types";

/**
 * The request of `start_speech_recognition`: the five fields of the scope, the engine, the
 * language and the number, and nothing more, because Rust refuses another key. `effectiveAudio`
 * stays on the page.
 */
export function buildRecognitionRequest(
  scope: RecognitionScope,
  engine: SpeechEngine,
  language: SpeechLanguage,
  sequence: number,
): RecognitionRequest {
  return {
    sources: scope.sources,
    pieces: scope.pieces,
    segmentCount: scope.segmentCount,
    preset: scope.preset,
    streams: "videoAndAudio",
    engine,
    language,
    sequence,
  };
}
