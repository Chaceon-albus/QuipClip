/**
 * The store of the subtitle on the preview and of the current cue (ADR 091, "The subtitle on the
 * preview" and "The current subtitle").
 *
 * It follows the playback store, the clips, the media, the audio stream overrides and the
 * recognition results. It holds the text to show, or null, and the current cue, or null, for the
 * mark of the subtitle window. The playback store changes on each frame, and this store changes
 * only when the text or the cue changes, or the element. The overlay reads only the text, so a
 * frame renders it through this store only when the text changes. A render of the preview pane
 * renders the overlay too, and the pane does not subscribe to this store.
 *
 * The store finds the result of the source of the attached clip when one of the other stores
 * changes, and it keeps the answer. So a frame of a playback makes no key and no lookup.
 *
 * A seek to another clip of the same source first changes the attached clip and then starts, in one
 * task (`navigate` in `features/sequence/playback.ts`). Between the two, the old frame is still
 * there, and it is not a frame of the new clip. So the store takes such a clip only after the task:
 * the cue then stays on the clip before until the frame of the seek comes. A jump that needs no
 * seek leaves the frame on the screen, and that frame is then a frame of the new clip.
 *
 * The rules are pure: `subtitleTextStep.ts` keeps the text and the cue during a seek, and
 * `subtitleCueModel.ts` finds the two for a frame.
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

/** The attached clip, and its source. */
interface ClipSource {
  readonly clipId: string;
  /** The revision key that the playback store gives the source. */
  readonly revisionKey: string;
  /** The result that the source has now, or null. */
  readonly result: SpeechRecognitionResult | null;
}

/** Creates the store of the subtitle over the stores of `dependencies`. */
export function createSubtitleTextStore(
  dependencies: SubtitleTextDependencies,
): StoreApi<SubtitleTextState> {
  const { playback, timeline, media, audioOverrides, results } = dependencies;
  const store = createStore<SubtitleTextState>()(() => NO_SUBTITLE);

  const readClipSource = (): ClipSource | null => {
    const clip = attachedClipOf(timeline.getState());
    const file =
      clip === undefined ? undefined : media.getState().sources[clip.sourceId];
    return clip === undefined || file === undefined
      ? null
      : {
          clipId: clip.id,
          revisionKey: getSourceRevisionKey(file),
          result: resultOfSource(
            results.getState().results,
            file,
            audioOverrides.getState().overrides[clip.sourceId],
          ),
        };
  };

  let clipSource = readClipSource();

  /** Finds the text and the cue again, with the source that the store keeps. */
  const refresh = (): void => {
    const real = playback.getState();
    // The attached clip changes before the element does. Until the playback store attaches the
    // source of the new clip, the element still shows the source of the clip before it.
    const clip =
      clipSource !== null &&
      clipSource.result !== null &&
      clipSource.revisionKey === real.attachedSourceRevisionKey
        ? { clipId: clipSource.clipId, result: clipSource.result }
        : null;
    // The step gives the same state again when nothing changed, and the store then publishes
    // nothing.
    store.setState(stepSubtitleText(store.getState(), { playback: real, clip }), true);
  };

  /** Reads the source of the attached clip again, and then finds the text and the cue again. */
  const refreshSource = (): void => {
    clipSource = readClipSource();
    refresh();
  };

  /** True when the attached clip is now another clip with the source and the result of the last. */
  const isOtherClipOfSource = (): boolean => {
    const next = readClipSource();
    return (
      clipSource !== null &&
      next !== null &&
      next.clipId !== clipSource.clipId &&
      next.revisionKey === clipSource.revisionKey &&
      next.result === clipSource.result
    );
  };

  playback.subscribe(refresh);
  timeline.subscribe((state, previous) => {
    if (
      state.clips !== previous.clips ||
      state.attachedClipId !== previous.attachedClipId
    ) {
      if (isOtherClipOfSource()) {
        // The text of the frame is the same on the two clips, so only the cue waits.
        queueMicrotask(refreshSource);
      } else {
        refreshSource();
      }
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

/** The production store of the subtitle on the preview and of the current cue. */
export const subtitleTextStore: StoreApi<SubtitleTextState> = createSubtitleTextStore({
  playback: playbackStore,
  timeline: timelineStore,
  media: mediaStore,
  audioOverrides: audioOverrideStore,
  results: recognitionResultStore,
});

const selectText = (state: SubtitleTextState): string | null => state.text;

/** The text of the subtitle on the preview, or null. A change of it renders the component. */
export function useSubtitleText(): string | null {
  return useStore(subtitleTextStore, selectText);
}
