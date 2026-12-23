/**
 * The results of the recognitions of speech of the session (ADR 091, "The results"), the results that
 * the imports of subtitle files give (ADR 094, "The import"), and their edits (ADR 095).
 *
 * The store holds one result for each key of a recognized audio (`recognizedAudioKey`), and a
 * count of the removals. The rules:
 *
 * - A recognition that finishes stores its result (`keep`), in place of the result with the same
 *   key. A recognition that fails or that the user cancels does not call `keep`, so each result
 *   stays.
 * - An import stores its result in the same way. The controller of the requests of the subtitle
 *   window decides when an import can replace a result (`subtitlesWindowRequests.ts`).
 * - An edit of a cue stores the result with the change in place of the result before it (`edit`). It is
 *   one step of the history of the timeline store, and Undo stores the result before it again. A
 *   result that `keep` stores removes the steps of the results with its key, so no step can write
 *   over it.
 * - The open of a project file, the Continue of an autosave entry (ADR 089, "Continue an entry"),
 *   and Clear Timeline remove all results. Each of the three changes `replacements` of the
 *   timeline store, and `installRecognitionResultRemoval` removes the results at each such change.
 *   That is the one place of the rule. After a removal of a clip or a change of an audio track, the
 *   result stays, and the source finds it again after an Undo or a change back.
 * - Undo of Clear Timeline brings the results back that the clear removed, and Redo removes them
 *   again (ADR 095). A key that got another result in the meantime keeps that one. This also holds
 *   for a Clear Timeline that finds no clip and no segment: when it removes a result, it is a step of
 *   the history. So a step of an edit never meets a result that is gone.
 * - A removal adds one to `removals`, also when no result was there. The Redo of a Clear Timeline that
 *   removed a result also adds one. The page reads `removals` when it makes a request, and `keep` stores
 *   the result of that request only while `removals` has not changed since then. So a recognition that
 *   ends after one of the three events stores nothing. An Undo does not take `removals` back.
 * - After an export wrote its file, `noteExport` keeps the states that the file has, for each chain of
 *   edits (ADR 095, "The changes that no file has"). It never makes a change that no file has out of the
 *   state that a subtitle has at that moment. No Undo takes the states back, because the file stays. A
 *   new recognition and a new import start a chain that no file has.
 *
 * Neither the project file nor the autosave holds a result.
 */

import { useStore } from "zustand";
import { createStore, type StoreApi } from "zustand/vanilla";
import { timelineStore, type TimelineStore } from "@/features/timeline/store";
import { firstResultOf } from "./number";
import type { SpeechRecognitionResult } from "./types";
import {
  unexportedChangesOf,
  writtenStatesAfter,
  type ExportedSubtitles,
  type SubtitleChanges,
  type WrittenStates,
} from "./unexported";

export interface RecognitionResultState {
  /** The result of each recognized audio, by its key. */
  readonly results: ReadonlyMap<string, SpeechRecognitionResult>;
  /** The number of removals since the store was made. */
  readonly removals: number;
  /**
   * The number of calls of `noteExport` since the store was made. Such a call can change the answers of
   * `unexportedChanges`, and the new number tells the subscribers.
   */
  readonly exports: number;
}

export interface RecognitionResultActions {
  /**
   * Stores `result` under its key, in place of the result with that key, when no removal came
   * after the page read `removalsAtRequest` from `removals`. Returns true when it stored the
   * result. The edits of the results with that key are then no steps of the history any more.
   */
  readonly keep: (
    result: SpeechRecognitionResult,
    removalsAtRequest: number,
  ) => boolean;
  /**
   * Stores `after` in place of `before`, as one step of the history (ADR 095). `after` has the key of
   * `before` (`editSubtitle`). Returns false, and changes nothing, when `before` is not a stored
   * result.
   */
  readonly edit: (
    before: SpeechRecognitionResult,
    after: SpeechRecognitionResult,
  ) => boolean;
  /** Removes all results, and adds one to `removals`. */
  readonly removeAll: () => void;
  /** Keeps the states that an export wrote to its file. It changes no result. */
  readonly noteExport: (exported: readonly ExportedSubtitles[]) => void;
  /** The changes of the subtitles of `result` that no file has (`unexported.ts`). */
  readonly unexportedChanges: (result: SpeechRecognitionResult) => SubtitleChanges;
}

export type RecognitionResultStoreState = RecognitionResultState &
  RecognitionResultActions;

export type RecognitionResultStore = StoreApi<RecognitionResultStoreState>;

/** The tag of the steps of the history that edit the results with the key `audioKey`. */
function stepTagOf(audioKey: string): string {
  return `subtitles:${audioKey}`;
}

/**
 * Creates a store with no result. The edits are steps of the history of `timeline`. With no
 * `timeline`, an edit is no step, and Undo does not know it.
 */
export function createRecognitionResultStore(
  timeline: TimelineStore | null = null,
): RecognitionResultStore {
  /** What the exports wrote, by the first result of the chain. The map keeps no result in memory. */
  const written = new WeakMap<SpeechRecognitionResult, WrittenStates>();
  return createStore<RecognitionResultStoreState>()((set, get) => {
    /** Stores `to` in place of `from`, and returns false when `from` is not a stored result. */
    const swap = (
      from: SpeechRecognitionResult,
      to: SpeechRecognitionResult,
    ): boolean => {
      const { results } = get();
      if (results.get(from.audioKey) !== from) {
        return false;
      }
      set({ results: new Map(results).set(to.audioKey, to) });
      return true;
    };
    return {
      results: new Map(),
      removals: 0,
      exports: 0,
      keep: (result, removalsAtRequest) => {
        const { results, removals } = get();
        if (removals !== removalsAtRequest) {
          return false;
        }
        set({ results: new Map(results).set(result.audioKey, result) });
        timeline?.getState().removeOutsideSteps(stepTagOf(result.audioKey));
        return true;
      },
      edit: (before, after) => {
        if (!swap(before, after)) {
          return false;
        }
        timeline?.getState().addOutsideStep({
          tag: stepTagOf(before.audioKey),
          undo: () => {
            swap(after, before);
          },
          redo: () => {
            swap(before, after);
          },
        });
        return true;
      },
      removeAll: () => {
        set({ results: new Map(), removals: get().removals + 1 });
      },
      noteExport: (exported) => {
        const { results, exports } = get();
        for (const subtitles of exported) {
          const first = firstResultOf(subtitles.result);
          const now = results.get(first.audioKey) ?? null;
          written.set(first, writtenStatesAfter(written.get(first), subtitles, now));
        }
        set({ exports: exports + 1 });
      },
      unexportedChanges: (result) =>
        unexportedChangesOf(result, written.get(firstResultOf(result))),
    };
  });
}

/**
 * Installs the rule of removal on a pair of stores: each change of `replacements` of `timeline`
 * removes all results of `results`, during the same synchronous `setState` of the timeline store.
 * When the change is a Clear Timeline, its step of the history brings these results back at Undo, and
 * removes them again at Redo. See the module comment. Returns the function that removes the rule.
 */
export function installRecognitionResultRemoval(
  results: RecognitionResultStore,
  timeline: TimelineStore,
): () => void {
  return timeline.subscribe((state, previous) => {
    if (state.replacements === previous.replacements) {
      return;
    }
    const removed = results.getState().results;
    results.getState().removeAll();
    if (removed.size === 0) {
      return;
    }
    timeline.getState().joinClear({
      undo: () => {
        // A result that is there now came after the clear, so it stays.
        results.setState((now) => ({ results: new Map([...removed, ...now.results]) }));
      },
      redo: () => {
        results.setState((now) => ({
          results: new Map(
            [...now.results].filter(([key, result]) => removed.get(key) !== result),
          ),
          removals: now.removals + 1,
        }));
      },
    });
  });
}

/** The results of this page. */
export const recognitionResultStore: RecognitionResultStore =
  createRecognitionResultStore(timelineStore);

installRecognitionResultRemoval(recognitionResultStore, timelineStore);

/** Subscribes a component to the results of this page. */
export function useRecognitionResultStore<T>(
  selector: (state: RecognitionResultStoreState) => T,
): T {
  return useStore(recognitionResultStore, selector);
}
