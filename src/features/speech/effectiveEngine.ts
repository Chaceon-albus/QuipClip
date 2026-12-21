/**
 * The engine of a recognition (ADR 085, "The engines").
 *
 * QuipClip uses the chosen engine when it is available. Otherwise it uses the other engine when
 * that engine is available. When neither is available, the feature is not available. The choice
 * `automatic` means `funAsrNano`.
 */

import type { SpeechEngine, SpeechEngineChoice, SpeechEngineStatus } from "./types";

/**
 * True when `engine` is available: `appleSpeech` when its three conditions hold, and
 * `funAsrNano` when its model is available.
 */
export function isSpeechEngineAvailable(
  status: SpeechEngineStatus,
  engine: SpeechEngine,
): boolean {
  return engine === "appleSpeech"
    ? status.appleSpeech.available
    : status.funAsrNano.model === "available";
}

/** The engine that a choice names: `automatic` means `funAsrNano`. */
export function preferredSpeechEngine(choice: SpeechEngineChoice): SpeechEngine {
  return choice === "appleSpeech" ? "appleSpeech" : "funAsrNano";
}

/**
 * The engine that a recognition uses with `choice` and `status`, or null when no engine is
 * available. A status that is not known yet (null) gives null.
 */
export function effectiveSpeechEngine(
  choice: SpeechEngineChoice,
  status: SpeechEngineStatus | null,
): SpeechEngine | null {
  if (status === null) {
    return null;
  }
  const preferred = preferredSpeechEngine(choice);
  if (isSpeechEngineAvailable(status, preferred)) {
    return preferred;
  }
  const other: SpeechEngine =
    preferred === "appleSpeech" ? "funAsrNano" : "appleSpeech";
  return isSpeechEngineAvailable(status, other) ? other : null;
}
