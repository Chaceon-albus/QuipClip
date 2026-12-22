/**
 * The result that a source of the page has now (ADR 091, "The results"): `resultOfSource` over the
 * results, the media and the audio stream overrides of the page.
 */

import { useMemo } from "react";
import { useStore } from "zustand";
import { audioOverrideStore } from "@/features/media/audioOverrideStore";
import { mediaStore } from "@/features/media/store";
import { resultOfSource } from "./result";
import { recognitionResultStore } from "./store";
import type { SpeechRecognitionResult } from "./types";

/** The result that the source `sourceId` has now, or null, for a component. */
export function useResultOfSource(sourceId: string): SpeechRecognitionResult | null {
  const results = useStore(recognitionResultStore, (state) => state.results);
  const media = useStore(mediaStore, (state) => state.sources[sourceId]);
  const override = useStore(audioOverrideStore, (state) => state.overrides[sourceId]);
  return useMemo(
    () => resultOfSource(results, media, override),
    [results, media, override],
  );
}
