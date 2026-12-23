/**
 * The results of the recognitions of speech of the session (ADR 091, "The results"), and the results
 * that the imports of subtitle files give (ADR 094, "The import").
 *
 * The store holds one result for each key of a recognized audio (`recognizedAudioKey`), and a
 * count of the removals. The rules:
 *
 * - A recognition that finishes stores its result (`keep`), in place of the result with the same
 *   key. A recognition that fails or that the user cancels does not call `keep`, so each result
 *   stays.
 * - An import stores its result in the same way. The controller of the requests of the subtitle
 *   window decides when an import can replace a result (`subtitlesWindowRequests.ts`).
 * - The open of a project file, the Continue of an autosave entry (ADR 089, "Continue an entry"),
 *   and Clear Timeline remove all results. Each of the three changes `replacements` of the
 *   timeline store, and `installRecognitionResultRemoval` removes the results at each such change.
 *   That is the one place of the rule. Nothing else removes a result: after a removal of a clip or
 *   a change of an audio track, the result stays, and the source finds it again after an Undo or a
 *   change back.
 * - A removal adds one to `removals`, also when no result was there. The page reads `removals`
 *   when it makes a request, and `keep` stores the result of that request only while `removals`
 *   has not changed since then. So a recognition that ends after one of the three events stores
 *   nothing.
 *
 * Neither the project file nor the autosave holds a result.
 */

import { useStore } from "zustand";
import { createStore, type StoreApi } from "zustand/vanilla";
import { timelineStore, type TimelineStore } from "@/features/timeline/store";
import type { SpeechRecognitionResult } from "./types";

export interface RecognitionResultState {
  /** The result of each recognized audio, by its key. */
  readonly results: ReadonlyMap<string, SpeechRecognitionResult>;
  /** The number of removals since the store was made. */
  readonly removals: number;
}

export interface RecognitionResultActions {
  /**
   * Stores `result` under its key, in place of the result with that key, when no removal came
   * after the page read `removalsAtRequest` from `removals`. Returns true when it stored the
   * result.
   */
  readonly keep: (
    result: SpeechRecognitionResult,
    removalsAtRequest: number,
  ) => boolean;
  /** Removes all results, and adds one to `removals`. */
  readonly removeAll: () => void;
}

export type RecognitionResultStoreState = RecognitionResultState &
  RecognitionResultActions;

export type RecognitionResultStore = StoreApi<RecognitionResultStoreState>;

/** Creates a store with no result. */
export function createRecognitionResultStore(): RecognitionResultStore {
  return createStore<RecognitionResultStoreState>()((set, get) => ({
    results: new Map(),
    removals: 0,
    keep: (result, removalsAtRequest) => {
      const { results, removals } = get();
      if (removals !== removalsAtRequest) {
        return false;
      }
      set({ results: new Map(results).set(result.audioKey, result) });
      return true;
    },
    removeAll: () => {
      set({ results: new Map(), removals: get().removals + 1 });
    },
  }));
}

/**
 * Installs the rule of removal on a pair of stores: each change of `replacements` of `timeline`
 * removes all results of `results`, during the same synchronous `setState` of the timeline store.
 * Returns the function that removes the rule.
 */
export function installRecognitionResultRemoval(
  results: RecognitionResultStore,
  timeline: TimelineStore,
): () => void {
  return timeline.subscribe((state, previous) => {
    if (state.replacements !== previous.replacements) {
      results.getState().removeAll();
    }
  });
}

/** The results of this page. */
export const recognitionResultStore: RecognitionResultStore =
  createRecognitionResultStore();

installRecognitionResultRemoval(recognitionResultStore, timelineStore);

/** Subscribes a component to the results of this page. */
export function useRecognitionResultStore<T>(
  selector: (state: RecognitionResultStoreState) => T,
): T {
  return useStore(recognitionResultStore, selector);
}
