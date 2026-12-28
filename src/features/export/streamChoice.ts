/**
 * The choice of the output streams in the export setup step (ADR 036), and of a copy of the
 * audio (ADR 048).
 *
 * The setup step shows one switch for the video and one for the audio. The user can turn one
 * off but never both. Where the step offers a copy of the audio (`canCopyAudio`), a third switch
 * asks for it, and it is off by default. The choice lasts for the session, and nothing stores it
 * in the settings file or in the web view. `bindStreamChoiceToMedia` turns both streams on and
 * the copy off again each time the open media changes, so a choice made for one file never
 * applies to the next.
 *
 * A preset gives the default of the two stream switches, its `defaultStreams` (ADR 087). The
 * store keeps the default that the switches started from, as the id of the preset and its
 * default (`streamsBasis`). When the setup step shows a preset whose default the store did not
 * take, the switches are the default of that preset (`resolveStreamChoice`), and the step gives
 * the default to the store (`adoptStreamsDefault`). This occurs for another preset, for a changed
 * default of the same preset, and for the first preset after the media changed. A turn of a
 * switch by the user applies to the switches that the step shows, and it lasts until one of
 * these occurs. The reset of the media turns both streams on and clears the basis, so the next
 * preset gives its default again. A default does not change the copy of the audio: the copy
 * keeps its choice while the step does not offer it (ADR 048).
 *
 * The Adjust switch of the Gain row (ADR 061) lasts for the session in the same way. An Adjust
 * switch that is on needs an encode of the audio, so the store never holds it and the copy both
 * on: a turn of Adjust to on turns the copy off, and a turn of the copy to on does nothing while
 * Adjust is on.
 *
 * A preset can turn the Adjust switch on by default (ADR 080). The store keeps the default that
 * the switch started from, as the id of the preset and its default (`adjustGainBasis`). When the
 * setup step shows a preset whose default the store did not take, the switch is the default of
 * that preset (`resolveAdjustGain`), and the step gives the default to the store
 * (`adoptAdjustGainDefault`). This occurs for another preset, for a changed default of the same
 * preset, and for the first preset after the media changed. A turn of the switch by the user
 * lasts until one of these occurs. The reset of the media turns the switch off and clears the
 * basis, so the next preset gives its default again.
 *
 * The streams basis and the Adjust basis are independent: a changed `defaultStreams` does not
 * change the Adjust switch, and a changed `adjustAudioGainByDefault` does not change the stream
 * switches. Another preset gives both of its defaults.
 */

import { useStore } from "zustand";
import { createStore, type StoreApi } from "zustand/vanilla";
import { mediaStore } from "@/features/media/store";
import type { MediaProbe, MediaState } from "@/features/media/types";
import type { Preset, PresetContainer } from "@/features/settings/types";
import type { ExportStreams } from "./types";

/** A stream of the source that the setup step can switch on or off. */
export type ExportStreamKind = "video" | "audio";

/** The switches of the setup step: true for each stream that the user wants to export. */
export type ExportStreamChoice = Readonly<Record<ExportStreamKind, boolean>>;

/** The default choice: the video and the audio. */
export const BOTH_EXPORT_STREAMS: ExportStreamChoice = { video: true, audio: true };

/** The facts of a source that say which streams it can give. Null when no source is open. */
export type StreamSource = Pick<MediaProbe, "audio" | "audioOnly">;

/**
 * True when the source can give an audio stream: the probe reports one, or no source is open
 * and nothing is known. The preset summary uses the same rule for its note on a source with
 * no audio.
 */
export function sourceHasAudio(source: StreamSource | null): boolean {
  return source === null || source.audio !== null;
}

/**
 * True when the source can give a video stream: it is not an audio source (ADR 109), or no source
 * is open and nothing is known.
 */
export function sourceHasVideo(source: StreamSource | null): boolean {
  return source?.audioOnly !== true;
}

/**
 * The streams that the export writes, for the choice of the user and the source.
 *
 * - An audio source writes the audio only, whatever the choice, because it has no video (ADR 109).
 * - A source with no audio stream writes the video only, whatever the choice, because the
 *   backend refuses an audio-only export of such a source (`sourceHasNoAudio`).
 * - With the audio off, the export writes the video only.
 * - With the video off, it writes the audio only.
 *
 * The store never holds a choice with both streams off. For a source with video, such a choice gives
 * the video only, so the result always names at least one stream.
 */
export function resolveExportStreams(
  choice: ExportStreamChoice,
  source: StreamSource | null,
): ExportStreams {
  if (!sourceHasVideo(source)) {
    return "audioOnly";
  }
  if (!sourceHasAudio(source) || !choice.audio) {
    return "videoOnly";
  }
  return choice.video ? "videoAndAudio" : "audioOnly";
}

/** The switches of the setup step for `streams`: the inverse of `resolveExportStreams`. */
export function exportStreamChoiceOf(streams: ExportStreams): ExportStreamChoice {
  switch (streams) {
    case "videoAndAudio":
      return BOTH_EXPORT_STREAMS;
    case "videoOnly":
      return { video: true, audio: false };
    case "audioOnly":
      return { video: false, audio: true };
  }
}

/**
 * The file extension of the output, with no dot.
 *
 * An audio-only export of an MP4 or a MOV preset writes an `.m4a` file, and one of an MKV
 * preset writes an `.mka` file (ADR 036). Every other export writes the extension of the
 * container. The backend does not change the extension, so the save dialog must use this one.
 */
export function exportOutputExtension(
  container: PresetContainer,
  streams: ExportStreams,
): string {
  if (streams !== "audioOnly") {
    return container;
  }
  return container === "mkv" ? "mka" : "m4a";
}

/**
 * The preset default that the stream switches of the store started from (ADR 087): the id of
 * the preset and its `defaultStreams`.
 */
export type StreamsBasis = Readonly<{
  presetId: string;
  defaultStreams: ExportStreams;
}>;

/** The default of the stream switches for `preset` (ADR 087). */
export function presetStreamsBasis(
  preset: Pick<Preset, "id" | "defaultStreams">,
): StreamsBasis {
  return { presetId: preset.id, defaultStreams: preset.defaultStreams };
}

/** True when both are null, or both name the same preset and the same default. */
function sameStreamsBasis(a: StreamsBasis | null, b: StreamsBasis | null): boolean {
  if (a === null || b === null) {
    return a === b;
  }
  return a.presetId === b.presetId && a.defaultStreams === b.defaultStreams;
}

/**
 * The stream switches that the setup step shows for the preset of `basis` (ADR 087): the choice
 * of the store when the store took the default of that preset, and else the default of the
 * preset. With no preset (`basis` null), it is the choice of the store.
 *
 * While `frozen` is true, it is the choice of the store. The setup step freezes the switches
 * while the save panel is open: the step adopts no default then, and the switches take no turn
 * (ADR 036). The request keeps the streams that the step showed at Export. An import that ends
 * while the save panel is open still resets the store (ADR 087 states this limit).
 *
 * The result is the effective choice of the step: the switches, the summary, the copy of the
 * audio, the blocker, the measurement of Adjust, the size estimate and the request all read it.
 */
export function resolveStreamChoice(
  state: Pick<ExportStreamChoiceState, "choice" | "streamsBasis">,
  basis: StreamsBasis | null,
  frozen = false,
): ExportStreamChoice {
  if (frozen || basis === null || sameStreamsBasis(state.streamsBasis, basis)) {
    return state.choice;
  }
  return exportStreamChoiceOf(basis.defaultStreams);
}

/**
 * The preset default that the Adjust switch of the store started from (ADR 080): the id of the
 * preset and its `adjustAudioGainByDefault`.
 */
export type AdjustGainBasis = Readonly<{ presetId: string; byDefault: boolean }>;

/** The default of the Adjust switch for `preset` (ADR 080). */
export function presetAdjustGainBasis(
  preset: Pick<Preset, "id" | "adjustAudioGainByDefault">,
): AdjustGainBasis {
  return { presetId: preset.id, byDefault: preset.adjustAudioGainByDefault };
}

/** True when both are null, or both name the same preset and the same default. */
function sameAdjustGainBasis(
  a: AdjustGainBasis | null,
  b: AdjustGainBasis | null,
): boolean {
  if (a === null || b === null) {
    return a === b;
  }
  return a.presetId === b.presetId && a.byDefault === b.byDefault;
}

/**
 * The Adjust switch that the setup step shows for the preset of `basis` (ADR 080): the switch of
 * the store when the store took the default of that preset, and else the default of the preset.
 * With no preset (`basis` null), it is the switch of the store.
 *
 * While `frozen` is true, it is the switch of the store. The setup step freezes the switch while
 * the save panel is open, so that the switch does not change then (ADR 061).
 */
export function resolveAdjustGain(
  state: Pick<ExportStreamChoiceState, "adjustGain" | "adjustGainBasis">,
  basis: AdjustGainBasis | null,
  frozen = false,
): boolean {
  if (frozen || basis === null || sameAdjustGainBasis(state.adjustGainBasis, basis)) {
    return state.adjustGain;
  }
  return basis.byDefault;
}

export type ExportStreamChoiceState = {
  /**
   * The stream switches as the store holds them. The setup step shows them while the store holds
   * the streams basis of the shown preset, while it shows no preset, and while the save panel is
   * open (`resolveStreamChoice`).
   */
  choice: ExportStreamChoice;
  /**
   * The preset default that `choice` started from (ADR 087), or null after a reset and before the
   * setup step showed a preset. `resolveStreamChoice` reads it.
   */
  streamsBasis: StreamsBasis | null;
  /**
   * True when the user asked for a copy of the audio. It asks for a copy only while the setup
   * step offers one (`resolveExportAudioMode`), so it can stay true while the step offers none,
   * and apply again when the step offers it again.
   */
  copyAudio: boolean;
  /**
   * True when the user turned on the Adjust switch of the Gain row (ADR 061): the step measures
   * the audio and the export applies the gain of the row. The store never holds it and the copy
   * of the audio both on, because a copy applies no gain.
   */
  adjustGain: boolean;
  /**
   * The preset default that `adjustGain` started from (ADR 080), or null after a reset and before
   * the setup step showed a preset. `resolveAdjustGain` reads it.
   */
  adjustGainBasis: AdjustGainBasis | null;
};

export type ExportStreamChoiceActions = {
  /**
   * Turns one stream on or off. The turn applies to the switches that the setup step shows for
   * the preset of `basis` (`resolveStreamChoice`): before the store took the default of that
   * preset, the turn starts from that default. A `basis` also becomes `streamsBasis`, so that the
   * turn lasts for the preset that the step shows (ADR 087). Without `basis`, the turn applies to
   * the choice of the store and keeps its basis.
   *
   * A change that would turn off the last stream that is on does nothing, so at least one stream
   * stays on.
   */
  setStream: (kind: ExportStreamKind, on: boolean, basis?: StreamsBasis | null) => void;
  /** Asks for a copy of the audio, or for an encode. A copy does nothing while Adjust is on. */
  setCopyAudio: (on: boolean) => void;
  /**
   * Turns the Adjust switch on or off (ADR 061). On also turns the copy of the audio off, also a
   * copy that the step does not offer now. A `basis` also becomes `adjustGainBasis`, so that the
   * turn applies to the preset that the step shows (ADR 080).
   */
  setAdjustGain: (on: boolean, basis?: AdjustGainBasis | null) => void;
  /**
   * Takes the default of the preset of `basis` (ADR 080) when the store did not take it already:
   * the switch becomes the default, and a default that is on also turns the copy of the audio
   * off. A basis that the store holds already changes nothing, so a turn by the user stays.
   */
  adoptAdjustGainDefault: (basis: AdjustGainBasis) => void;
  /**
   * Takes the default of the preset of `basis` (ADR 087) when the store did not take it already:
   * the stream switches become the default. The copy of the audio keeps its choice (ADR 048). A
   * basis that the store holds already changes nothing, so a turn by the user stays.
   */
  adoptStreamsDefault: (basis: StreamsBasis) => void;
  /**
   * Turns both streams on, and the copy of the audio and the Adjust switch off, and clears the
   * defaults that the switches started from.
   */
  reset: () => void;
};

export type ExportStreamChoiceStoreState = ExportStreamChoiceState &
  ExportStreamChoiceActions;

export function createExportStreamChoiceStore(
  initialChoice: ExportStreamChoice = BOTH_EXPORT_STREAMS,
  initialCopyAudio = false,
  initialAdjustGain = false,
  initialAdjustGainBasis: AdjustGainBasis | null = null,
  initialStreamsBasis: StreamsBasis | null = null,
): StoreApi<ExportStreamChoiceStoreState> {
  return createStore<ExportStreamChoiceStoreState>()((set, get) => ({
    choice: initialChoice,
    streamsBasis: initialStreamsBasis,
    // The two are never on together, whatever the caller passes.
    copyAudio: initialCopyAudio && !initialAdjustGain,
    adjustGain: initialAdjustGain,
    adjustGainBasis: initialAdjustGainBasis,
    setStream: (kind, on, basis) => {
      const state = get();
      const nextBasis = basis === undefined ? state.streamsBasis : basis;
      // The switches that the step shows for the preset of the basis: the default of that
      // preset until the store takes it.
      const shown = resolveStreamChoice(state, nextBasis);
      const next: ExportStreamChoice =
        shown[kind] === on ? shown : { ...shown, [kind]: on };
      if (!next.video && !next.audio) {
        return;
      }
      if (
        next.video === state.choice.video &&
        next.audio === state.choice.audio &&
        sameStreamsBasis(state.streamsBasis, nextBasis)
      ) {
        return;
      }
      set({ choice: next, streamsBasis: nextBasis });
    },
    setCopyAudio: (on) => {
      const { copyAudio, adjustGain } = get();
      if (copyAudio === on || (on && adjustGain)) {
        return;
      }
      set({ copyAudio: on });
    },
    setAdjustGain: (on, basis) => {
      const { copyAudio, adjustGain, adjustGainBasis } = get();
      const nextBasis = basis === undefined ? adjustGainBasis : basis;
      if (
        adjustGain === on &&
        !(on && copyAudio) &&
        sameAdjustGainBasis(adjustGainBasis, nextBasis)
      ) {
        return;
      }
      set(
        on
          ? { adjustGain: true, copyAudio: false, adjustGainBasis: nextBasis }
          : { adjustGain: false, adjustGainBasis: nextBasis },
      );
    },
    adoptAdjustGainDefault: (basis) => {
      const { copyAudio, adjustGainBasis } = get();
      if (sameAdjustGainBasis(adjustGainBasis, basis)) {
        return;
      }
      set({
        adjustGain: basis.byDefault,
        adjustGainBasis: basis,
        copyAudio: copyAudio && !basis.byDefault,
      });
    },
    adoptStreamsDefault: (basis) => {
      if (sameStreamsBasis(get().streamsBasis, basis)) {
        return;
      }
      set({
        choice: exportStreamChoiceOf(basis.defaultStreams),
        streamsBasis: basis,
      });
    },
    reset: () => {
      const { choice, streamsBasis, copyAudio, adjustGain, adjustGainBasis } = get();
      if (
        !choice.video ||
        !choice.audio ||
        streamsBasis !== null ||
        copyAudio ||
        adjustGain ||
        adjustGainBasis !== null
      ) {
        set({
          choice: BOTH_EXPORT_STREAMS,
          streamsBasis: null,
          copyAudio: false,
          adjustGain: false,
          adjustGainBasis: null,
        });
      }
    },
  }));
}

export type ExportStreamChoiceStore = ReturnType<typeof createExportStreamChoiceStore>;

/**
 * Turns both streams of `choice` on, and its copy of the audio and its Adjust switch off, and
 * clears the defaults that the switches started from, again each time the media of `source`
 * changes: another file opens, the same file opens again, or the media closes. The
 * media store makes a new media object only for each of these. Returns the function that ends
 * the binding.
 */
export function bindStreamChoiceToMedia(
  source: StoreApi<Pick<MediaState, "media">>,
  choice: ExportStreamChoiceStore,
): () => void {
  return source.subscribe((state, previous) => {
    if (state.media !== previous.media) {
      choice.getState().reset();
    }
  });
}

export const exportStreamChoiceStore: ExportStreamChoiceStore =
  createExportStreamChoiceStore();

// The binding lasts for the life of the web view, the same as both stores.
bindStreamChoiceToMedia(mediaStore, exportStreamChoiceStore);

const defaultSelector = (
  state: ExportStreamChoiceStoreState,
): ExportStreamChoiceStoreState => state;

export function useExportStreamChoice(): ExportStreamChoiceStoreState;
export function useExportStreamChoice<T>(
  selector: (state: ExportStreamChoiceStoreState) => T,
): T;
export function useExportStreamChoice<T>(
  selector?: (state: ExportStreamChoiceStoreState) => T,
): T | ExportStreamChoiceStoreState {
  return useStore(
    exportStreamChoiceStore,
    (selector ?? defaultSelector) as (state: ExportStreamChoiceStoreState) => T,
  );
}
