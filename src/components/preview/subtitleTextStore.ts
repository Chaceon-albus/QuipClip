/**
 * The store of the subtitle on the preview (ADR 085, "The subtitle on the preview").
 *
 * It follows the playback store, the program play, the clips, the media and the recognition
 * result, and it holds only the text to show, or null. The playback store changes on each frame,
 * and this store changes only when the text changes. So a frame renders the overlay through this
 * store only when the text changes. A render of the preview pane renders the overlay too, and the
 * pane does not subscribe to this store.
 *
 * The rules are pure: `subtitleTextStep.ts` keeps the text during a seek, and
 * `subtitleCueModel.ts` finds the text of a frame.
 */

import { useStore } from "zustand";
import { createStore, type StoreApi } from "zustand/vanilla";
import {
  createRecognitionResultCurrentTest,
  subscribeRecognitionStoreFacts,
} from "@/components/speech/recognitionRequestNow";
import { getSourceRevisionKey } from "@/features/media/sourceIdentity";
import { mediaStore, type MediaStore } from "@/features/media/store";
import { playbackStore, type PlaybackStore } from "@/features/playback/store";
import { sequencePlayback, type SequencePlayback } from "@/features/sequence/playback";
import { attachedClipOf } from "@/features/sequence/virtualMedia";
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
  readonly sequence: SequencePlayback["store"];
  readonly timeline: TimelineStore;
  readonly media: MediaStore;
  readonly results: RecognitionResultStore;
  /**
   * Whether a result is current now. The store asks only while a program play runs, at each
   * change of the playback, so the answer must be cheap while nothing changed.
   */
  readonly isResultCurrent: (result: SpeechRecognitionResult) => boolean;
  /**
   * Calls the listener after each change that can change the answer of `isResultCurrent`, such as
   * a change of the audio stream of a source or of the preset.
   */
  readonly subscribeToCurrentFacts: (listener: () => void) => void;
}

/** The state of the store: the text of the subtitle, or null with no subtitle. */
export interface SubtitleTextStoreState {
  readonly text: string | null;
}

/** The source of the attached clip: its id, and the revision key that the playback store gives it. */
interface ClipSource {
  readonly sourceId: string;
  readonly revisionKey: string;
}

/**
 * Creates the store of the subtitle over the stores of `dependencies`.
 *
 * Whether the result is current counts only while a program play runs. A change of a fact that
 * decides it then finds the text of the frame on screen again, with no new frame: a play that
 * waits for data can present no frame for some time. With no program play, the listener of those
 * facts does nothing.
 */
export function createSubtitleTextStore(
  dependencies: SubtitleTextDependencies,
): StoreApi<SubtitleTextStoreState> {
  const { playback, sequence, timeline, media, results } = dependencies;
  const store = createStore<SubtitleTextStoreState>()(() => ({ text: null }));

  const readClipSource = (): ClipSource | null => {
    const clip = attachedClipOf(timeline.getState());
    const file =
      clip === undefined ? undefined : media.getState().sources[clip.sourceId];
    return clip === undefined || file === undefined
      ? null
      : { sourceId: clip.sourceId, revisionKey: getSourceRevisionKey(file) };
  };

  let clipSource = readClipSource();
  let shown: SubtitleTextState = NO_SUBTITLE;

  const refresh = (): void => {
    const real = playback.getState();
    const { result } = results.getState();
    const programPiece = sequence.getState().programRun?.piece ?? null;
    shown = stepSubtitleText(shown, {
      playback: real,
      // The attached clip changes before the element does. Until the playback store attaches the
      // source of the new clip, the element still shows the source of the clip before it.
      sourceId:
        clipSource !== null && clipSource.revisionKey === real.attachedSourceRevisionKey
          ? clipSource.sourceId
          : null,
      result,
      programPiece,
      isCurrent:
        result !== null &&
        programPiece !== null &&
        dependencies.isResultCurrent(result),
    });
    if (shown.text !== store.getState().text) {
      store.setState({ text: shown.text });
    }
  };

  playback.subscribe(refresh);
  results.subscribe(refresh);
  // The sequence playback changes with each frame too. Only its program play counts here.
  sequence.subscribe((state, previous) => {
    if (state.programRun !== previous.programRun) {
      refresh();
    }
  });
  timeline.subscribe((state, previous) => {
    if (
      state.clips !== previous.clips ||
      state.attachedClipId !== previous.attachedClipId
    ) {
      clipSource = readClipSource();
      refresh();
    }
  });
  media.subscribe((state, previous) => {
    if (state.sources !== previous.sources) {
      clipSource = readClipSource();
      refresh();
    }
  });
  dependencies.subscribeToCurrentFacts(() => {
    if (sequence.getState().programRun !== null) {
      refresh();
    }
  });
  refresh();
  return store;
}

/** The production store of the subtitle on the preview. */
export const subtitleTextStore: StoreApi<SubtitleTextStoreState> =
  createSubtitleTextStore({
    playback: playbackStore,
    sequence: sequencePlayback.store,
    timeline: timelineStore,
    media: mediaStore,
    results: recognitionResultStore,
    isResultCurrent: createRecognitionResultCurrentTest(),
    subscribeToCurrentFacts: subscribeRecognitionStoreFacts,
  });

const selectText = (state: SubtitleTextStoreState): string | null => state.text;

/** The text of the subtitle on the preview, or null. A change of it renders the component. */
export function useSubtitleText(): string | null {
  return useStore(subtitleTextStore, selectText);
}
