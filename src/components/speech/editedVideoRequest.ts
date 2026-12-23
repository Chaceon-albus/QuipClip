/**
 * The scope and the pieces of the edited video that the main window has now (ADR 091, "The times
 * of the edited video"), for the choice Edited video of Save Subtitles.
 *
 * The edited video is the whole export with the preset that the setup step of the export dialog
 * would use: the active preset of the settings, or the first preset when no active preset is in
 * the library (`resolveSetupPresetId` with no choice of the user). The scope comes from
 * `editedVideoScope`, from the same stores as the export and the measurement of its audio.
 *
 * `export_piece_starts` takes the scope, and the pieces name the source and the PTS of each start
 * that it gives (`editedVideoChoiceOf`). `readEditedVideoNow` is for one moment, and
 * `useEditedVideoNow` is for a component that follows the stores. The scope needs the settings, so
 * the open of the dialog reads them when the page has none (`loadSettingsWhenMissing`). The sources
 * of the segments need no settings. `readSubtitleNameFacts` gives the facts of the file name that
 * the save dialog of the system suggests for the edited video.
 */

import { useMemo } from "react";
import { useStore } from "zustand";
import { resolveSetupPresetId } from "@/components/export/exportSetupPresenter";
import {
  editedVideoScope,
  type MediaFlowDescriptor,
} from "@/components/layout/exportFlowController";
import {
  resolveExportScope,
  scopeSourceIds,
  WHOLE_EXPORT_SCOPE,
} from "@/features/export/scope";
import {
  audioOverrideStore,
  mediaStore,
  type AudioStreamOverride,
} from "@/features/media";
import type { ImportMediaResult } from "@/features/media/types";
import { projectStore } from "@/features/project/store";
import { attachedMediaStore } from "@/features/sequence/attachedMedia";
import { settingsStore, type SettingsStore } from "@/features/settings/store";
import type { Preset, Settings, SettingsStatus } from "@/features/settings/types";
import {
  editedVideoPieces,
  type EditedVideoPiece,
} from "@/features/speech/editedVideo";
import type { RecognitionScope } from "@/features/speech/recognition/types";
import type { SubtitleNameFacts } from "@/features/speech/subtitles/fileName";
import {
  selectExportSegmentCount,
  timelineStore,
  type TimelineState,
} from "@/features/timeline";

/** The facts of the stores that the edited video reads. */
export interface EditedVideoFacts {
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

/**
 * The preset of the edited video: `ready` when the settings give one, `none` when the settings
 * document gives none, and with no document known, `failed` when the settings store reports an
 * error (a read that failed) and `loading` otherwise.
 */
export type EditedVideoPresetState = "ready" | "none" | "loading" | "failed";

/** The edited video that the main window has now. */
export interface EditedVideoNow {
  /** The number of the segments of the export (`selectExportSegmentCount`, ADR 066). */
  readonly segmentCount: number;
  /**
   * The ids of the sources that the segments of the export read, each one once. They come from the
   * timeline alone, so they are known with no preset and with no scope.
   */
  readonly sourceIds: readonly string[];
  /** The state of the preset that the setup step would use now (`editedVideoPresetStateOf`). */
  readonly presetState: EditedVideoPresetState;
  /** The scope of the edited video, or null with no preset or when it cannot be built. */
  readonly scope: RecognitionScope | null;
  /**
   * The pieces of the scope with the sources of their clips (`editedVideoPieces`), or null with
   * no scope or when the segments of the export do not give the pieces of the scope.
   */
  readonly pieces: readonly EditedVideoPiece[] | null;
}

/**
 * The preset that the setup step of the export dialog would use with no choice of the user: the
 * active preset, or the first preset when no active preset is in the library. Null while the
 * settings are not loaded or hold no preset.
 */
export function editedVideoPresetOf(settings: Settings | null): Preset | null {
  const id = resolveSetupPresetId(settings, null);
  return settings?.presets.find((preset) => preset.id === id) ?? null;
}

/**
 * The state of the preset of the edited video: `ready` with a preset, `none` when the settings
 * document gives no preset, and with no document `failed` after a read of the settings that
 * failed (`status` is `error`), else `loading`.
 *
 * The store of the settings gets its document from its own reads and from the documents that
 * another window writes. With a document, the status does not count: a read or a write that
 * failed can leave the status `error` with a document, and the page then uses the document.
 */
export function editedVideoPresetStateOf(
  settings: Settings | null,
  status: SettingsStatus,
  preset: Preset | null,
): EditedVideoPresetState {
  if (preset !== null) {
    return "ready";
  }
  if (settings !== null) {
    return "none";
  }
  return status === "error" ? "failed" : "loading";
}

/** The edited video of the stores of `facts`. */
export function editedVideoOf(facts: EditedVideoFacts): EditedVideoNow {
  const { timeline } = facts;
  const preset = editedVideoPresetOf(facts.settings);
  const scope =
    preset === null
      ? null
      : editedVideoScope({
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
          // `editedVideoScope` always checks the revisions.
          skipSourceRevisionCheck: false,
          audioOverrides: facts.audioOverrides,
        });
  return {
    segmentCount: selectExportSegmentCount(timeline),
    sourceIds: scopeSourceIds(
      resolveExportScope(timeline, WHOLE_EXPORT_SCOPE).segments,
    ),
    presetState: editedVideoPresetStateOf(facts.settings, facts.settingsStatus, preset),
    scope,
    pieces: scope === null ? null : editedVideoPieces(timeline, scope),
  };
}

/** The edited video of the stores of this page now. */
export function readEditedVideoNow(): EditedVideoNow {
  return editedVideoOf({
    timeline: timelineStore.getState(),
    sources: mediaStore.getState().sources,
    media: attachedMediaStore.getState().media,
    audioOverrides: audioOverrideStore.getState().overrides,
    settings: settingsStore.getState().settings,
    settingsStatus: settingsStore.getState().status,
  });
}

/** The edited video of the stores of this page, for a component that follows the stores. */
export function useEditedVideoNow(): EditedVideoNow {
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
      editedVideoOf({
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

/** The facts of the suggested name of the edited video in the stores of the page now. */
export function readSubtitleNameFacts(): SubtitleNameFacts {
  const { file, proposedPath } = projectStore.getState();
  const first = timelineStore.getState().clips[0];
  const source =
    first === undefined ? undefined : mediaStore.getState().sources[first.sourceId];
  return {
    projectFileName: file?.name ?? null,
    proposedPath,
    firstSourceFileName: source?.fileName ?? null,
  };
}

/**
 * Reads the settings of `settings` when it has no settings document, with the one rule of the
 * store for a caller that needs a document (`loadSettingsIfMissing`). The open step of Export
 * uses the same rule, so while a read runs, neither caller starts a second read.
 *
 * The store gets a document from two sources: its own reads, and the documents that another
 * window writes (`adoptExternal`, for `settings:changed`). It has no document before the first of
 * these, and none after a read that failed when no document came from another window during that
 * read. Each call then reads the settings again.
 *
 * A failure counts only while the store has no document (`editedVideoPresetStateOf`). A document
 * that came from another window during a read that failed stays, and the page uses it.
 *
 * The promise resolves at the end of the read, also when the read fails, and at once when the store
 * has a document. An export of the subtitle window waits for it (ADR 094).
 */
export function loadSettingsWhenMissing(
  settings: Pick<SettingsStore, "getState">,
): Promise<void> {
  // A failed read stays in the state of the store.
  return settings
    .getState()
    .loadSettingsIfMissing()
    .catch(() => undefined);
}
