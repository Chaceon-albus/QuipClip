/**
 * Asks the system for the attention of the user when a speech recognition ends while the window does
 * not have the focus (ADR 110), as `exportAttentionSync.ts` does for an export.
 */

import { isTauri } from "@tauri-apps/api/core";
import type { StoreApi } from "zustand/vanilla";
import {
  recognizeSpeechDialogStore,
  type RecognizeSpeechDialogState,
  type RecognizeSpeechPhase,
} from "@/components/speech/recognizeSpeechDialogController";
import { askForAttention, type WindowAttentionOptions } from "./windowAttention";

/**
 * True when the change ends a recognition in a result that the user waits for: the phase goes from
 * `running` to the outcome `finished` or `failed` of that recognition.
 *
 * - A recognition that the user canceled does not count, because the user chose that result. One that
 *   the page stopped does not count either, because an action of the user in the window stopped it.
 *   Both go through `canceling`.
 * - A recognition that Rust canceled goes back to the phase before its start (`before`). That phase can
 *   hold the outcome of an older recognition, which does not count again.
 */
export function endsRecognitionForAttention(
  previous: RecognizeSpeechPhase,
  next: RecognizeSpeechPhase,
): boolean {
  return (
    previous.kind === "running" &&
    next.kind === "ended" &&
    next !== previous.before &&
    (next.outcome.kind === "finished" || next.outcome.kind === "failed")
  );
}

export interface RecognitionAttentionSyncOptions extends WindowAttentionOptions {
  /** Defaults to the store of the Recognize Speech dialog of the page. */
  store?: StoreApi<RecognizeSpeechDialogState>;
  /** Defaults to `isTauri()`. When false, the sync does nothing. */
  enabled?: boolean;
}

/**
 * Subscribes to the store of the dialog, and asks for attention once at each end that counts
 * (`endsRecognitionForAttention`) while the window does not have the focus. Returns the unsubscribe
 * function.
 *
 * The focus is read at the end of the recognition, not tracked. The answer comes later, so it counts
 * only while the outcome is still the phase of the store, and no newer recognition started. The cancel
 * of a newer one can bring the same outcome back (`before`).
 */
export function startRecognitionAttentionSync(
  options: RecognitionAttentionSyncOptions = {},
): () => void {
  if (!(options.enabled ?? isTauri())) {
    return () => {};
  }
  const store = options.store ?? recognizeSpeechDialogStore;
  let stopped = false;
  const unsubscribe = store.subscribe(({ phase, jobs }, { phase: previous }) => {
    if (!endsRecognitionForAttention(previous, phase)) {
      return;
    }
    askForAttention(options, (focused) => {
      const now = store.getState();
      return !focused && !stopped && now.phase === phase && now.jobs === jobs;
    });
  });
  return () => {
    stopped = true;
    unsubscribe();
  };
}
