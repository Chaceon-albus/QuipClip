/**
 * Pure presenter for the stream switches of the export setup step (ADR 036).
 *
 * The preset summary of the step has a Video group and an Audio group. A switch at the end of
 * each heading chooses whether the export writes that stream. This module presents the two
 * switches and applies the choice to the summary: the Container row names the file that the
 * export writes, and a group whose stream the export does not write shows one line in place
 * of its rows. It also presents the switch at the end of the Encoder row of the Audio group that
 * asks for a copy of the audio, where the step offers one (ADR 048). Pure module with no React
 * dependencies.
 */

import { presentContainer } from "@/components/settings/presetPresenter";
import {
  exportOutputExtension,
  resolveExportStreams,
  sourceHasAudio,
  sourceHasVideo,
  type ExportStreamChoice,
  type ExportStreamKind,
  type StreamSource,
} from "@/features/export/streamChoice";
import type { ExportStreams } from "@/features/export/types";
import type { PresetContainer } from "@/features/settings/types";
import type {
  PresetSummaryGroupView,
  PresetSummaryRowView,
  PresetSummaryView,
} from "./exportSetupPresenter";

/** The reason that a switch cannot change, as the key of its tooltip. */
export type StreamSwitchLockKey =
  | "export.setup.keepOneStream"
  | "export.setup.sourceHasNoAudio"
  | "export.setup.videoRequired"
  | "export.setup.sourceHasNoVideo"
  | "export.setup.audioRequired";

/** One switch at the end of a group heading of the preset summary. */
export type StreamSwitchView = {
  readonly kind: ExportStreamKind;
  /** True when the export writes the stream. */
  readonly checked: boolean;
  /** The accessible name of the switch. */
  readonly labelKey: "export.setup.exportVideo" | "export.setup.exportAudio";
  /**
   * Why the switch cannot change, or null when the user can switch it. A locked switch
   * carries `aria-disabled` and not `disabled`, so it keeps the focus and its tooltip, which
   * shows this text. It ignores a toggle.
   */
  readonly lockKey: StreamSwitchLockKey | null;
};

/** The switch of each group of the preset summary. */
export type StreamSwitchesView = Readonly<Record<ExportStreamKind, StreamSwitchView>>;

/**
 * Presents the two switches for the choice of the user and the source.
 *
 * Each switch shows the streams that the export writes (`resolveExportStreams`), so the
 * switches never claim a stream that the export does not write.
 *
 * - The last switch that is on is locked, with `keepOneStream`: the export writes at least
 *   one stream.
 * - With a source that has no audio stream, the audio switch is off and locked, with
 *   `sourceHasNoAudio`. The video switch is then locked with `videoRequired`, which names the
 *   missing audio, because "at least the video or the audio" would offer a choice that the
 *   source does not have.
 * - With an audio source (ADR 109), the same applies with the streams exchanged: the video switch
 *   is off and locked with `sourceHasNoVideo`, and the audio switch is locked with
 *   `audioRequired`.
 *
 * @param choice The switches as the user set them.
 * @param source The probe of the open source, or null with no source. With no source, the
 *   audio is not known to be missing.
 */
export function presentStreamSwitches(
  choice: ExportStreamChoice,
  source: StreamSource | null,
): StreamSwitchesView {
  const streams = resolveExportStreams(choice, source);
  const video = streams !== "audioOnly";
  const audio = streams !== "videoOnly";
  let videoLockKey: StreamSwitchLockKey | null = null;
  let audioLockKey: StreamSwitchLockKey | null = null;
  if (!sourceHasVideo(source)) {
    videoLockKey = "export.setup.sourceHasNoVideo";
    audioLockKey = "export.setup.audioRequired";
  } else if (!sourceHasAudio(source)) {
    videoLockKey = "export.setup.videoRequired";
    audioLockKey = "export.setup.sourceHasNoAudio";
  } else if (!audio) {
    videoLockKey = "export.setup.keepOneStream";
  } else if (!video) {
    audioLockKey = "export.setup.keepOneStream";
  }
  return {
    video: {
      kind: "video",
      checked: video,
      labelKey: "export.setup.exportVideo",
      lockKey: videoLockKey,
    },
    audio: {
      kind: "audio",
      checked: audio,
      labelKey: "export.setup.exportAudio",
      lockKey: audioLockKey,
    },
  };
}

/**
 * The switch at the end of the Encoder row of the Audio group that asks for a copy of the audio
 * (ADR 048).
 */
export type CopyAudioSwitchView = {
  /** True when the user asked for the copy. */
  readonly checked: boolean;
  /** The visible label of the switch, which is also its accessible name. */
  readonly labelKey: "export.setup.copyAudio";
  /**
   * The reason of a locked switch, or null. While the Adjust switch is on, the export encodes its
   * audio, so the switch stays in its place, off and locked, and its tooltip gives this reason
   * (ADR 061).
   */
  readonly lockKey: "export.setup.copyLockedByAdjust" | null;
};

/**
 * Presents the switch that asks for a copy of the audio, or null when the setup step does not
 * offer the copy (`canCopyAudio`). The step then shows no switch, and the request asks for an
 * encode, whatever the choice holds.
 *
 * The switch shows the choice of the user and not the resolved mode: while it shows and Adjust
 * is off, the two agree (`resolveExportAudioMode`). While Adjust is on, the switch is off and
 * locked.
 *
 * @param chosen The choice of the user (`copyAudio` of the stream choice).
 * @param offered True when the step offers the copy.
 * @param adjustGain True while the Adjust switch of the Gain row is on (ADR 061).
 */
export function presentCopyAudioSwitch(
  chosen: boolean,
  offered: boolean,
  adjustGain = false,
): CopyAudioSwitchView | null {
  if (!offered) {
    return null;
  }
  return adjustGain
    ? {
        checked: false,
        labelKey: "export.setup.copyAudio",
        lockKey: "export.setup.copyLockedByAdjust",
      }
    : { checked: chosen, labelKey: "export.setup.copyAudio", lockKey: null };
}

/**
 * The Container row of an audio-only export: the extension of the file and the name of its
 * format, ".m4a (MP4)" for an MP4 or a MOV preset and ".mka (MKV)" for an MKV preset (ADR
 * 036), with the container names that the rest of the summary uses. Both are technical
 * identifiers, passed through untranslated.
 */
function presentAudioOnlyContainerRow(
  row: PresetSummaryRowView,
  container: PresetContainer,
): PresetSummaryRowView {
  return {
    ...row,
    valueKey: "export.setup.audioOnlyContainer",
    valueValues: {
      extension: `.${exportOutputExtension(container, "audioOnly")}`,
      format: presentContainer(container === "mkv" ? "mkv" : "mp4"),
    },
  };
}

/** True when the export writes the stream of the group. */
function writesGroup(
  id: PresetSummaryGroupView["id"],
  streams: ExportStreams,
): boolean {
  return id === "video" ? streams !== "audioOnly" : streams !== "videoOnly";
}

/**
 * The group of a stream that the export does not write: one muted line in place of its rows.
 * A group that already shows a note keeps it. That is the note of a source with no audio or
 * with no video, which also says why the export does not write that stream.
 */
function presentUnexportedGroup(group: PresetSummaryGroupView): PresetSummaryGroupView {
  if (group.rows.length === 0 && group.noteKey !== undefined) {
    return group;
  }
  return { ...group, rows: [], noteKey: "export.setup.notExported" };
}

/**
 * Applies the streams that the export writes to the preset summary of
 * `presentPresetSummary`.
 *
 * - The Container row names the output: the container of the preset, or for an audio-only
 *   export the extension and the format of the audio file.
 * - A group whose stream the export does not write shows "Not exported" in place of its rows.
 *
 * @param summary The summary of the selected preset.
 * @param container The container of the selected preset.
 * @param streams The streams that the export writes (`resolveExportStreams`).
 */
export function presentStreamSummary(
  summary: PresetSummaryView,
  container: PresetContainer,
  streams: ExportStreams,
): PresetSummaryView {
  return {
    container:
      streams === "audioOnly"
        ? presentAudioOnlyContainerRow(summary.container, container)
        : summary.container,
    groups: summary.groups.map((group) =>
      writesGroup(group.id, streams) ? group : presentUnexportedGroup(group),
    ),
  };
}
