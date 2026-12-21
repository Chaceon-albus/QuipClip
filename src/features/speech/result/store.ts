/**
 * The result of the last recognition of speech of the session (ADR 085, "The result").
 *
 * The store holds the result, or null, a count of the removals and a count of the stored results.
 * The rules:
 *
 * - A recognition that finishes replaces the result (`replace`). A recognition that fails or that
 *   the user cancels does not call `replace`, so the result stays.
 * - The open of a project file, the restore of an autosave entry (ADR 089, "Continue an entry"),
 *   and Clear Timeline remove the result. Each of the three changes `replacements` of the timeline
 *   store, and `installRecognitionResultRemoval` removes the result at each such change. That is
 *   the one place of the rule. Nothing else removes the result: an edit of the segments, of the
 *   clips or of the audio streams can make the result not current, and the result stays.
 * - A removal adds one to `removals`, also when no result was there. The page reads `removals`
 *   when it makes a request, and `replace` stores the result of that request only while
 *   `removals` has not changed since then. So a recognition that ends after one of the three
 *   events stores nothing.
 * - Each result that `replace` stores adds one to `storedResults`. So while the store holds a
 *   result, the value of `storedResults` names that result, and a reader that must know the result
 *   later keeps that number in place of the result (`subtitleSave`). The number names no result
 *   while `result` is null.
 *
 * Neither the project file nor the autosave holds the result.
 */

import { useStore } from "zustand";
import { createStore, type StoreApi } from "zustand/vanilla";
import { timelineStore, type TimelineStore } from "@/features/timeline/store";
import type { SpeechRecognitionResult } from "./types";

export interface RecognitionResultState {
  /** The result of the last recognition that finished and was stored, or null. */
  readonly result: SpeechRecognitionResult | null;
  /** The number of removals since the store was made. */
  readonly removals: number;
  /** The number of results that `replace` stored since the store was made. */
  readonly storedResults: number;
}

export interface RecognitionResultActions {
  /**
   * Stores `result` in place of the result, and adds one to `storedResults`, when no removal came
   * after the page read `removalsAtRequest` from `removals`. Returns true when it stored the
   * result.
   */
  readonly replace: (
    result: SpeechRecognitionResult,
    removalsAtRequest: number,
  ) => boolean;
  /** Removes the result, and adds one to `removals`. */
  readonly remove: () => void;
}

export type RecognitionResultStoreState = RecognitionResultState &
  RecognitionResultActions;

export type RecognitionResultStore = StoreApi<RecognitionResultStoreState>;

/** Creates a store with no result. */
export function createRecognitionResultStore(): RecognitionResultStore {
  return createStore<RecognitionResultStoreState>()((set, get) => ({
    result: null,
    removals: 0,
    storedResults: 0,
    replace: (result, removalsAtRequest) => {
      if (get().removals !== removalsAtRequest) {
        return false;
      }
      set({ result, storedResults: get().storedResults + 1 });
      return true;
    },
    remove: () => {
      set({ result: null, removals: get().removals + 1 });
    },
  }));
}

/**
 * The number that names the result of `state` (`storedResults`), or null when `state` holds no
 * result.
 */
export function resultNumberOf(state: RecognitionResultState): number | null {
  return state.result === null ? null : state.storedResults;
}

/**
 * Installs the rule of removal on a pair of stores: each change of `replacements` of `timeline`
 * removes the result of `results`, during the same synchronous `setState` of the timeline store.
 * Returns the function that removes the rule.
 */
export function installRecognitionResultRemoval(
  results: RecognitionResultStore,
  timeline: TimelineStore,
): () => void {
  return timeline.subscribe((state, previous) => {
    if (state.replacements !== previous.replacements) {
      results.getState().remove();
    }
  });
}

/** The result of this page. */
export const recognitionResultStore: RecognitionResultStore =
  createRecognitionResultStore();

installRecognitionResultRemoval(recognitionResultStore, timelineStore);

/** Subscribes a component to the result of this page. */
export function useRecognitionResultStore<T>(
  selector: (state: RecognitionResultStoreState) => T,
): T {
  return useStore(recognitionResultStore, selector);
}
