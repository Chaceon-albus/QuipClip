/**
 * The changes of subtitles that no file has (`unexported.ts`), over the results, the timeline and the
 * media of the page.
 */

import { useStore, type StoreApi } from "zustand";
import { mediaStore } from "@/features/media/store";
import { timelineStore } from "@/features/timeline/store";
import {
  recognitionResultStore,
  type RecognitionResultState,
  type RecognitionResultStoreState,
} from "./store";
import type { SpeechRecognitionResult } from "./types";
import {
  unexportedSubtitlesOf,
  type UnexportedSubtitles,
  type UnexportedSubtitlesFacts,
} from "./unexported";

/** The stores that `readUnexportedSubtitles` reads. */
export interface UnexportedSubtitlesStores {
  readonly timeline: Pick<
    StoreApi<Pick<UnexportedSubtitlesFacts, "clips">>,
    "getState"
  >;
  readonly media: Pick<StoreApi<Pick<UnexportedSubtitlesFacts, "sources">>, "getState">;
  readonly results: Pick<
    StoreApi<
      Pick<RecognitionResultState, "results"> &
        Pick<RecognitionResultStoreState, "unexportedChanges">
    >,
    "getState"
  >;
}

/** The videos on the timeline of the page whose subtitles have changes that no file has now. */
export function readUnexportedSubtitles({
  timeline = timelineStore,
  media = mediaStore,
  results = recognitionResultStore,
}: Partial<UnexportedSubtitlesStores> = {}): UnexportedSubtitles {
  const { results: stored, unexportedChanges } = results.getState();
  return unexportedSubtitlesOf({
    clips: timeline.getState().clips,
    sources: media.getState().sources,
    results: stored,
    changesOf: unexportedChanges,
  });
}

/**
 * True while `result` has a change that no file has, for a component. An export of the subtitle window
 * can end while the component shows, and the answer follows it.
 */
export function useHasUnexportedChanges(
  result: SpeechRecognitionResult | null,
): boolean {
  return useStore(
    recognitionResultStore,
    (state) => result !== null && state.unexportedChanges(result).size > 0,
  );
}
