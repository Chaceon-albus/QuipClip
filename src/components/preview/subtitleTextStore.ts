/**
 * The store of the subtitle on the preview (ADR 091, "The subtitle on the preview").
 *
 * It follows the playback store, the clips, the media, the audio stream overrides and the
 * recognition results, and it holds only the text to show, or null. The playback store changes on
 * each frame, and this store changes only when the text changes. So a frame renders the overlay
 * through this store only when the text changes. A render of the preview pane renders the overlay
 * too, and the pane does not subscribe to this store.
 *
 * The store finds the result of the source of the attached clip when one of the other stores
 * changes, and it keeps the answer. So a frame of a playback makes no key and no lookup.
 *
 * The rules are pure: `subtitleTextStep.ts` keeps the text during a seek, and
 * `subtitleCueModel.ts` finds the text of a frame.
 */

import { useStore } from "zustand";
import { createStore, type StoreApi } from "zustand/vanilla";
import {
  audioOverrideStore,
  type AudioOverrideStore,
} from "@/features/media/audioOverrideStore";
import { getSourceRevisionKey } from "@/features/media/sourceIdentity";
import { mediaStore, type MediaStore } from "@/features/media/store";
import { playbackStore, type PlaybackStore } from "@/features/playback/store";
import { attachedClipOf } from "@/features/sequence/virtualMedia";
import { resultOfSource } from "@/features/speech/result/result";
import {
  recognitionResultStore,
  type RecognitionResultStore,
} from "@/features/speech/result/store";
import type { SpeechRecognitionResult } from "@/features/speech/result/types";
import { timelineStore, type TimelineStore } from "@/features/timeline/store";
import {
  NO_SUBTITLE,
  stepSubtitleText,
  type SubtitleTextState,
} from "./subtitleTextStep";

/** The stores that the subtitle follows, injected for tests. */
export interface SubtitleTextDependencies {
  readonly playback: PlaybackStore;
  readonly timeline: TimelineStore;
  readonly media: MediaStore;
  readonly audioOverrides: AudioOverrideStore;
  readonly results: RecognitionResultStore;
}

/** The state of the store: the text of the subtitle, or null with no subtitle. */
export interface SubtitleTextStoreState {
  readonly text: string | null;
}

/** The source of the attached clip. */
interface ClipSource {
  /** The revision key that the playback store gives the source. */
  readonly revisionKey: string;
  /** The result that the source has now, or null. */
  readonly result: SpeechRecognitionResult | null;
}

/** Creates the store of the subtitle over the stores of `dependencies`. */
export function createSubtitleTextStore(
  dependencies: SubtitleTextDependencies,
): StoreApi<SubtitleTextStoreState> {
  const { playback, timeline, media, audioOverrides, results } = dependencies;
  const store = createStore<SubtitleTextStoreState>()(() => ({ text: null }));

  const readClipSource = (): ClipSource | null => {
    const clip = attachedClipOf(timeline.getState());
    const file =
      clip === undefined ? undefined : media.getState().sources[clip.sourceId];
    return clip === undefined || file === undefined
      ? null
      : {
          revisionKey: getSourceRevisionKey(file),
          result: resultOfSource(
            results.getState().results,
            file,
            audioOverrides.getState().overrides[clip.sourceId],
          ),
        };
  };

  let clipSource = readClipSource();
  let shown: SubtitleTextState = NO_SUBTITLE;

  /** Finds the text again, with the source that the store keeps. */
  const refresh = (): void => {
    const real = playback.getState();
    shown = stepSubtitleText(shown, {
      playback: real,
      // The attached clip changes before the element does. Until the playback store attaches the
      // source of the new clip, the element still shows the source of the clip before it.
      result:
        clipSource !== null && clipSource.revisionKey === real.attachedSourceRevisionKey
          ? clipSource.result
          : null,
    });
    if (shown.text !== store.getState().text) {
      store.setState({ text: shown.text });
    }
  };

  /** Reads the source of the attached clip again, and then finds the text again. */
  const refreshSource = (): void => {
    clipSource = readClipSource();
    refresh();
  };

  playback.subscribe(refresh);
  timeline.subscribe((state, previous) => {
    if (
      state.clips !== previous.clips ||
      state.attachedClipId !== previous.attachedClipId
    ) {
      refreshSource();
    }
  });
  media.subscribe((state, previous) => {
    if (state.sources !== previous.sources) {
      refreshSource();
    }
  });
  audioOverrides.subscribe(refreshSource);
  results.subscribe(refreshSource);
  refresh();
  return store;
}

/** The production store of the subtitle on the preview. */
export const subtitleTextStore: StoreApi<SubtitleTextStoreState> =
  createSubtitleTextStore({
    playback: playbackStore,
    timeline: timelineStore,
    media: mediaStore,
    audioOverrides: audioOverrideStore,
    results: recognitionResultStore,
  });

const selectText = (state: SubtitleTextStoreState): string | null => state.text;

/** The text of the subtitle on the preview, or null. A change of it renders the component. */
export function useSubtitleText(): string | null {
  return useStore(subtitleTextStore, selectText);
}
