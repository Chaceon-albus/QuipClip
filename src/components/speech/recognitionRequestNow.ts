/**
 * The request of a recognition of speech that the main window would make now (ADR 085, "The
 * audio of a recognition" and "The result").
 *
 * A recognition reads the audio of the whole export with the preset that the setup step of the
 * export dialog would use: the active preset of the settings, or the first preset when no active
 * preset is in the library (`resolveSetupPresetId` with no choice of the user). The scope comes
 * from `recognitionScope`, from the same stores as the export and the measurement of its audio.
 *
 * The Recognize Speech dialog reads it to admit a recognition and to make its request. The test
 * of a current result reads it too (`isRecognitionResultCurrent`): `readRecognitionScopeNow` for a
 * test at one moment, and `useRecognitionResultCurrent` for a control that follows the stores. The
 * subtitle on the preview tests for each frame of a program play, so it has a test that keeps the
 * key of the request (`createRecognitionResultCurrentTest`), and `subscribeRecognitionStoreFacts`
 * tells it when a fact of the request changes.
 *
 * The duration that the Recognize Speech dialog shows is the shown total of the marked segments
 * of the export, as the summary sentence of the export setup step and the Export tooltip show it
 * (ADR 066), in the timecode format of the sequence (ADR 028): `formatRecognitionDuration`. It is
 * not the length of the audio that the recognition reads, which can be longer: in an export with
 * video, each piece before the last lasts the longer of its audio and of its video (see the module
 * comment of `src-tauri/src/speech/recognition/starts.rs`). For example, two pieces of 500 ms of
 * audio with 13 frames each at 25 fps give 1.020 s of audio, not 1.000 s.
 */

import { useMemo } from "react";
import { useStore } from "zustand";
import { resolveTimecodeDisplay } from "@/features/playback";
import { resolveSetupPresetId } from "@/components/export/exportSetupPresenter";
import {
  recognitionScope,
  type MediaFlowDescriptor,
} from "@/components/layout/exportFlowController";
import {
  audioOverrideStore,
  mediaStore,
  type AudioStreamOverride,
} from "@/features/media";
import type { ImportMediaResult, MediaProbe } from "@/features/media/types";
import { attachedMediaStore } from "@/features/sequence/attachedMedia";
import { sequenceMediaStore } from "@/features/sequence/media";
import { settingsStore } from "@/features/settings/store";
import { timecodePreferenceStore } from "@/features/settings/timecodePreference";
import type { Preset, Settings, SettingsStatus } from "@/features/settings/types";
import type { TimecodeFormat } from "@/lib/timecode";
import type { RecognitionScope } from "@/features/speech/recognition/types";
import {
  isRecognitionResultCurrent,
  recognitionAudioKey,
  recognitionRequestPieces,
  recognitionResultStore,
  type RecognitionRequestPiece,
  type SpeechRecognitionResult,
} from "@/features/speech/result";
import {
  formatSegmentTotal,
  selectExportSegmentCount,
  timelineStore,
  totalExportSegments,
  type ExportSegmentTotalInput,
  type TimelineState,
} from "@/features/timeline";
import type { RecognitionPresetState } from "./recognizeSpeechAdmission";

/** The facts of the stores that the request of a recognition reads. */
export interface RecognitionStoreFacts {
  readonly timeline: Pick<
    TimelineState,
    "clips" | "sequenceSegments" | "sequenceSources" | "segments" | "sourceId"
  >;
  /** The imported media of the sources, by source ID. */
  readonly sources: Readonly<Record<string, ImportMediaResult>>;
  /** The media of the attached clip. */
  readonly media: MediaFlowDescriptor | null;
  readonly audioOverrides: Readonly<Record<string, AudioStreamOverride>>;
  /** The settings document, or null while the page has none. */
  readonly settings: Settings | null;
  /** The status of the settings store. */
  readonly settingsStatus: SettingsStatus;
}

/** The request that the main window would make now. */
export interface RecognitionRequestNow {
  /** The number of the segments of the export (`selectExportSegmentCount`, ADR 066). */
  readonly segmentCount: number;
  /** The preset that the setup step would use now, or null when the settings give none. */
  readonly preset: Preset | null;
  /** The state of that preset (`recognitionPresetStateOf`). */
  readonly presetState: RecognitionPresetState;
  /** The scope of the request, or null with no preset or when the request cannot be built. */
  readonly scope: RecognitionScope | null;
  /**
   * The pieces of the request as the result records them (`recognitionRequestPieces`), or null
   * with no scope or when the segments of the export do not give the pieces of the scope.
   */
  readonly pieces: readonly RecognitionRequestPiece[] | null;
}

/**
 * The preset that the setup step of the export dialog would use with no choice of the user: the
 * active preset, or the first preset when no active preset is in the library. Null while the
 * settings are not loaded or hold no preset.
 */
export function recognitionPresetOf(settings: Settings | null): Preset | null {
  const id = resolveSetupPresetId(settings, null);
  return settings?.presets.find((preset) => preset.id === id) ?? null;
}

/**
 * The state of the preset of a recognition: `ready` with a preset, `none` when the settings
 * document gives no preset, and with no document `failed` after a read of the settings that
 * failed (`status` is `error`), else `loading`.
 *
 * The store of the settings gets its document from its own reads and from the documents that
 * another window writes. With a document, the status does not count: a read or a write that
 * failed can leave the status `error` with a document, and the dialog then uses the document.
 */
export function recognitionPresetStateOf(
  settings: Settings | null,
  status: SettingsStatus,
  preset: Preset | null,
): RecognitionPresetState {
  if (preset !== null) {
    return "ready";
  }
  if (settings !== null) {
    return "none";
  }
  return status === "error" ? "failed" : "loading";
}

/** The request of a recognition of the stores of `facts`. */
export function recognitionRequestOf(
  facts: RecognitionStoreFacts,
): RecognitionRequestNow {
  const { timeline } = facts;
  const preset = recognitionPresetOf(facts.settings);
  const scope =
    preset === null
      ? null
      : recognitionScope({
          timeline: {
            clips: timeline.clips,
            sequenceSegments: timeline.sequenceSegments,
            sequenceSources: timeline.sequenceSources,
          },
          sources: facts.sources,
          media: facts.media,
          segments: timeline.segments,
          sourceId: timeline.sourceId,
          preset,
          // `recognitionScope` always checks the revisions (ADR 085).
          skipSourceRevisionCheck: false,
          audioOverrides: facts.audioOverrides,
        });
  return {
    segmentCount: selectExportSegmentCount(timeline),
    preset,
    presetState: recognitionPresetStateOf(facts.settings, facts.settingsStatus, preset),
    scope,
    pieces: scope === null ? null : recognitionRequestPieces(timeline, scope),
  };
}

/** The facts of the stores of this page now. */
export function readRecognitionStoreFacts(): RecognitionStoreFacts {
  return {
    timeline: timelineStore.getState(),
    sources: mediaStore.getState().sources,
    media: attachedMediaStore.getState().media,
    audioOverrides: audioOverrideStore.getState().overrides,
    settings: settingsStore.getState().settings,
    settingsStatus: settingsStore.getState().status,
  };
}

/** The facts that `recognitionRequestOf` reads, as one list. */
function factValues(facts: RecognitionStoreFacts): readonly unknown[] {
  const { timeline } = facts;
  return [
    timeline.clips,
    timeline.sequenceSegments,
    timeline.sequenceSources,
    timeline.segments,
    timeline.sourceId,
    facts.sources,
    facts.media,
    facts.audioOverrides,
    facts.settings,
    facts.settingsStatus,
  ];
}

/** True when two lists of `factValues` hold the same values. */
function sameFactValues(left: readonly unknown[], right: readonly unknown[]): boolean {
  return left.every((value, index) => Object.is(value, right[index]));
}

/**
 * Calls `listener` after each change of a fact that the request of a recognition reads
 * (`readRecognitionStoreFacts`), and so after each change that can make a result current or not
 * current. A change of another field of the stores, such as the selection, does not call it.
 * Returns the function that ends the subscription.
 */
export function subscribeRecognitionStoreFacts(listener: () => void): () => void {
  let values = factValues(readRecognitionStoreFacts());
  const check = (): void => {
    const next = factValues(readRecognitionStoreFacts());
    if (!sameFactValues(next, values)) {
      values = next;
      listener();
    }
  };
  const ends = [
    timelineStore.subscribe(check),
    mediaStore.subscribe(check),
    attachedMediaStore.subscribe(check),
    audioOverrideStore.subscribe(check),
    settingsStore.subscribe(check),
  ];
  return () => {
    for (const end of ends) {
      end();
    }
  };
}

/**
 * Creates a test of whether a result is current now, for a caller that asks very often. It gives
 * the answer of `isRecognitionResultCurrent` for the request of the stores, and it builds that
 * request and its key only when a fact of the stores is another value than at the last call.
 *
 * The test keeps the key of the request and no result: the page keeps at most one result, and a
 * removed result must not stay here.
 *
 * @param readFacts The facts of the stores now. The stores of this page by default.
 */
export function createRecognitionResultCurrentTest(
  readFacts: () => RecognitionStoreFacts = readRecognitionStoreFacts,
): (result: SpeechRecognitionResult) => boolean {
  let known: {
    readonly values: readonly unknown[];
    /** The key of the audio of the request, or null when the request has no scope. */
    readonly audioKey: string | null;
  } | null = null;
  return (result) => {
    const facts = readFacts();
    const values = factValues(facts);
    if (known === null || !sameFactValues(values, known.values)) {
      const { scope } = recognitionRequestOf(facts);
      known = { values, audioKey: scope === null ? null : recognitionAudioKey(scope) };
    }
    return known.audioKey === result.audioKey;
  };
}

/** The scope of the request that the main window would make now, or null. */
export function readRecognitionScopeNow(): RecognitionScope | null {
  return recognitionRequestOf(readRecognitionStoreFacts()).scope;
}

/** The request that the main window would make now, for a component that follows the stores. */
export function useRecognitionRequestNow(): RecognitionRequestNow {
  const clips = useStore(timelineStore, (state) => state.clips);
  const sequenceSegments = useStore(timelineStore, (state) => state.sequenceSegments);
  const sequenceSources = useStore(timelineStore, (state) => state.sequenceSources);
  const segments = useStore(timelineStore, (state) => state.segments);
  const sourceId = useStore(timelineStore, (state) => state.sourceId);
  const sources = useStore(mediaStore, (state) => state.sources);
  const media = useStore(attachedMediaStore, (state) => state.media);
  const audioOverrides = useStore(audioOverrideStore, (state) => state.overrides);
  const settings = useStore(settingsStore, (state) => state.settings);
  const settingsStatus = useStore(settingsStore, (state) => state.status);
  return useMemo(
    () =>
      recognitionRequestOf({
        timeline: { clips, sequenceSegments, sequenceSources, segments, sourceId },
        sources,
        media,
        audioOverrides,
        settings,
        settingsStatus,
      }),
    [
      clips,
      sequenceSegments,
      sequenceSources,
      segments,
      sourceId,
      sources,
      media,
      audioOverrides,
      settings,
      settingsStatus,
    ],
  );
}

/**
 * The duration of a recognition of `timeline` as the dialog shows it: the shown total of the
 * marked segments of the export in the timecode format `format` over `probe`, the probe of the
 * media of the sequence. It is not the length of the audio that the recognition reads (see the
 * module comment).
 */
export function formatRecognitionDuration(
  timeline: ExportSegmentTotalInput,
  probe: MediaProbe | null | undefined,
  format: TimecodeFormat,
): string {
  const display = resolveTimecodeDisplay(format, probe);
  return formatSegmentTotal(
    totalExportSegments(timeline, probe ?? null, display),
    display,
  );
}

/** The shown duration of the recognition that the main window would start now. */
export function readRecognitionDurationNow(): string {
  return formatRecognitionDuration(
    timelineStore.getState(),
    sequenceMediaStore.getState().media?.probe,
    timecodePreferenceStore.getState().format,
  );
}

/** The shown duration of the recognition now, for a component that follows the stores. */
export function useRecognitionDurationNow(): string {
  const probe = useStore(sequenceMediaStore, (state) => state.media?.probe);
  const format = useStore(timecodePreferenceStore, (state) => state.format);
  return useStore(timelineStore, (state) =>
    formatRecognitionDuration(state, probe, format),
  );
}

/**
 * True while the result of this page is current: it exists, and the request that the main window
 * would make now has its key (ADR 085, "The result"). It follows the stores.
 */
export function useRecognitionResultCurrent(): boolean {
  const { scope } = useRecognitionRequestNow();
  const result = useStore(recognitionResultStore, (state) => state.result);
  return useMemo(() => isRecognitionResultCurrent(result, scope), [result, scope]);
}
