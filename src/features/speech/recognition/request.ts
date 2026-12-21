/**
 * The request of a recognition of speech (ADR 085, "The audio of a recognition").
 *
 * A recognition reads the audio of the whole export, as the measurement of loudness does
 * (ADR 061). The page builds the scope as it builds the scope of the measurement
 * (`recognitionScope` in `components/layout/exportFlowController.ts`), and this module turns it
 * into the request that Rust decodes.
 */

import type { LoudnessScope } from "@/features/loudness/types";
import type { SpeechEngine, SpeechLanguage } from "../types";
import type { RecognitionRequest, RecognitionScope } from "./types";

/**
 * The scope of a recognition from the scope of the measurement of the whole export: the same
 * sources, pieces, segment count, preset and effective streams, with the streams
 * `videoAndAudio`.
 */
export function recognitionScopeOf(scope: LoudnessScope): RecognitionScope {
  return {
    sources: scope.sources,
    pieces: scope.pieces,
    segmentCount: scope.segmentCount,
    preset: scope.preset,
    streams: "videoAndAudio",
    effectiveAudio: scope.effectiveAudio,
  };
}

/**
 * The request of `start_speech_recognition`: the five fields of the scope, the engine, the
 * language and the number, and nothing more, because Rust refuses another key. The page keeps
 * `effectiveAudio` for the key of a result, and does not send it.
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
