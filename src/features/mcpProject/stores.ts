/** The stores of the main window that the reader reads. It writes to none of them. */

import {
  audioOverrideStore,
  type AudioOverrideStore,
} from "@/features/media/audioOverrideStore";
import {
  effectiveAudioStreamOf,
  type AudioStreamOverride,
} from "@/features/media/audioStream";
import { mediaStore, type MediaStore } from "@/features/media/store";
import type { AudioProbe, ImportMediaResult } from "@/features/media/types";
import { playbackStore, type PlaybackStore } from "@/features/playback/store";
import { projectStore, type ProjectStore } from "@/features/project/store";
import {
  recognitionResultStore,
  type RecognitionResultStore,
} from "@/features/speech/result/store";
import { timelineStore, type TimelineStore } from "@/features/timeline/store";
import type { WaveformBuffer } from "@/features/waveform/buffer";
import { waveformData, type WaveformDataRegistry } from "@/features/waveform/data";
import {
  selectWaveformSource,
  waveformStore,
  type WaveformPhase,
  type WaveformStore,
} from "@/features/waveform/store";
import { NO_WAVEFORM_FLAGS, type WaveformFlags } from "@/features/waveform/types";

export interface McpProjectStores {
  readonly timeline: TimelineStore;
  readonly media: MediaStore;
  readonly audioOverrides: AudioOverrideStore;
  readonly results: RecognitionResultStore;
  readonly waveforms: WaveformStore;
  readonly waveformData: WaveformDataRegistry;
  readonly playback: PlaybackStore;
  readonly project: ProjectStore;
}

/** The stores of this page. */
export const PAGE_STORES: McpProjectStores = {
  timeline: timelineStore,
  media: mediaStore,
  audioOverrides: audioOverrideStore,
  results: recognitionResultStore,
  waveforms: waveformStore,
  waveformData,
  playback: playbackStore,
  project: projectStore,
};

/** A source with the audio stream that the user chose and its effective stream (ADR 070). */
export interface SourceAudio {
  readonly sourceId: string;
  readonly media: ImportMediaResult;
  readonly override: AudioStreamOverride | undefined;
  readonly stream: AudioProbe | null;
}

/** The audio of a source, or null for a source that the media store does not hold. */
export function sourceAudioOf(
  stores: McpProjectStores,
  sourceId: string,
): SourceAudio | null {
  const media = stores.media.getState().sources[sourceId];
  if (media === undefined) {
    return null;
  }
  const override = stores.audioOverrides.getState().overrides[sourceId];
  return {
    sourceId,
    media,
    override,
    stream: effectiveAudioStreamOf(media.probe, override),
  };
}

/** The envelope of the effective audio of a source (ADR 056). */
export interface SourceEnvelope {
  readonly phase: WaveformPhase;
  readonly flags: WaveformFlags;
  readonly buffer: WaveformBuffer | undefined;
}

/**
 * The envelope of a source. After a change of the effective stream (ADR 070), the page drops the buffer
 * at once, but the job of the stream before stays `running` until its end. A job gets its buffer before
 * it starts, so a job with no buffer makes nothing for the effective stream, and the source counts as
 * idle. Only a failure has no buffer of its own.
 */
export function envelopeOf(stores: McpProjectStores, sourceId: string): SourceEnvelope {
  const { phase, flags } = selectWaveformSource(stores.waveforms.getState(), sourceId);
  const buffer = stores.waveformData.get(sourceId);
  return buffer === undefined && phase !== "failed"
    ? { phase: "idle", flags: NO_WAVEFORM_FLAGS, buffer }
    : { phase, flags, buffer };
}

/** The audio of a clip on the sequence, or null. A clip that left the sequence is not found. */
export function clipAudioOf(
  stores: McpProjectStores,
  clipId: string,
): SourceAudio | null {
  const clip = stores.timeline.getState().clips.find(({ id }) => id === clipId);
  return clip === undefined ? null : sourceAudioOf(stores, clip.sourceId);
}
