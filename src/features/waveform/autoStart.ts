/**
 * Starts the envelope of each audio source of the timeline by itself (ADR 109, "The waveform").
 *
 * No picture helps the user to find a place in an audio source. So its envelope does not wait for the
 * item of the clip menu. One job runs at a time (ADR 056). When none runs, the first clip whose audio
 * source has no envelope gets the next one. The envelope of a source does not start by itself again
 * after the user hid it or canceled its job (`isDeclined`), or while the error of its job shows as its
 * state (`failed`). The error goes when a project opens and when the user clears the timeline, so the
 * file gets another try. The envelope of a video source always waits for the menu.
 *
 * The clip menu cannot cancel a job when no clip has its source, as after Clear Timeline. So the job of
 * such an audio source ends, and the next source has its turn. When an Undo brings the clip back, the
 * envelope starts again.
 */

import type { StoreApi } from "zustand/vanilla";
import type { Clip } from "@/types/project";
import type { WaveformController, WaveformMediaSources } from "./controller";
import { selectWaveformSource, type WaveformStore } from "./store";

type ReadableStore<State> = Pick<StoreApi<State>, "getState" | "subscribe">;

export interface WaveformAutoStartDependencies {
  /** The clips of the timeline, in their order, and the count of its replacements and clears. */
  readonly timeline: ReadableStore<{
    readonly clips: readonly Clip[];
    readonly replacements: number;
  }>;
  readonly media: ReadableStore<WaveformMediaSources>;
  readonly store: Pick<WaveformStore, "getState" | "subscribe">;
  readonly controller: Pick<WaveformController, "show" | "isDeclined" | "discard">;
}

/**
 * Follows the timeline, the media and the envelopes, and starts the next envelope when one is due.
 *
 * It looks in a microtask behind the change. An import and the open of a project change several stores
 * in one step, and the open sets the audio streams that the user chose behind the clips (ADR 072).
 *
 * @returns Stops the watch. A job that runs goes on.
 */
export function startWaveformsOfAudioSources({
  timeline,
  media,
  store,
  controller,
}: WaveformAutoStartDependencies): () => void {
  let scheduled = false;
  let stopped = false;
  let seenReplacements = timeline.getState().replacements;

  const look = (): void => {
    scheduled = false;
    if (stopped) {
      return;
    }
    const { sources } = media.getState();
    const { clips, replacements } = timeline.getState();
    const isAudioSource = (sourceId: string) =>
      sources[sourceId]?.probe.audioOnly === true;
    if (replacements !== seenReplacements) {
      seenReplacements = replacements;
      for (const [sourceId, { phase }] of Object.entries(store.getState().sources)) {
        if (phase === "failed" && isAudioSource(sourceId)) {
          controller.discard(sourceId);
        }
      }
    }
    const running = store.getState().runningSourceId;
    if (
      running !== null &&
      isAudioSource(running) &&
      !clips.some(({ sourceId }) => sourceId === running)
    ) {
      controller.discard(running);
    }
    for (const { sourceId } of clips) {
      const state = store.getState();
      if (state.runningSourceId !== null) {
        return;
      }
      if (
        isAudioSource(sourceId) &&
        selectWaveformSource(state, sourceId).phase === "idle" &&
        !controller.isDeclined(sourceId)
      ) {
        controller.show(sourceId);
      }
    }
  };

  const schedule = (): void => {
    if (!scheduled) {
      scheduled = true;
      queueMicrotask(look);
    }
  };

  const unsubscribe = [
    timeline.subscribe((state, previous) => {
      if (
        state.clips !== previous.clips ||
        state.replacements !== previous.replacements
      ) {
        schedule();
      }
    }),
    media.subscribe((state, previous) => {
      if (state.sources !== previous.sources) {
        schedule();
      }
    }),
    store.subscribe((state) => {
      // The end of a job frees the slot. A change of the audio stream makes a source idle.
      if (state.runningSourceId === null) {
        schedule();
      }
    }),
  ];
  schedule();
  return () => {
    stopped = true;
    for (const stop of unsubscribe) {
      stop();
    }
  };
}
