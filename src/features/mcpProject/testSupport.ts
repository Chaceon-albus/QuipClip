/** Helpers of the tests of this feature. Nothing of the application imports this file. */

import { createAudioOverrideStore } from "@/features/media/audioOverrideStore";
import { createMediaStore } from "@/features/media/store";
import type {
  ImportMediaResult,
  ListedAudioStream,
  MediaProbe,
} from "@/features/media/types";
import { createPlaybackStore } from "@/features/playback/store";
import {
  createProjectStore,
  installProjectSequenceRule,
} from "@/features/project/store";
import { recognizedAudioKey } from "@/features/speech/result/result";
import {
  createRecognitionResultStore,
  installRecognitionResultRemoval,
} from "@/features/speech/result/store";
import type { SpeechRecognitionResult } from "@/features/speech/result/types";
import type { SequenceSource } from "@/features/timeline/sequence";
import { createTimelineStore } from "@/features/timeline/store";
import { createWaveformDataRegistry } from "@/features/waveform/data";
import { createWaveformStore } from "@/features/waveform/store";
import type { Pts, SequenceSegment } from "@/types/project";
import { createMcpProjectReader } from "./reader";
import type { McpProjectStores } from "./stores";
import type {
  McpProjectSnapshot,
  McpReadResult,
  McpTranscript,
  McpWaveform,
} from "./types";

/** A start that a JavaScript number cannot hold. */
export const START = 9_007_199_254_740_993n;

/** The PTS of `ticks` after the start of a file of the tests. */
export const at = (ticks: number): Pts => String(START + BigInt(ticks)) as Pts;

const stream = (index: number, language: string): ListedAudioStream => ({
  index,
  codec: "aac",
  sampleRate: 48_000,
  channels: 2,
  default: index === 1,
  language,
  title: null,
});

export const ENGLISH = stream(1, "eng");
export const JAPANESE = stream(2, "jpn");

/** A file of 10 seconds with a variable frame rate, a time base of 1/90000 and two audio streams. */
export function mediaFile(
  name: string,
  probe: Partial<MediaProbe> = {},
): ImportMediaResult {
  const { index, codec, sampleRate, channels } = ENGLISH;
  return {
    path: `/Users/someone/Private/${name}`,
    fileName: name,
    size: 1024,
    mtime: 1_724_976_000,
    probe: {
      formatNames: ["mov", "mp4"],
      formatLongName: null,
      videoCodec: "h264",
      videoProfile: null,
      pixelFormat: null,
      bitDepth: null,
      width: 1920,
      height: 1080,
      videoStreamIndex: 0,
      videoTimeBase: { n: 1, d: 90_000 },
      videoStartPts: at(0),
      videoEndPts: at(900_000),
      videoDurationTicks: null,
      approximateDurationSeconds: 10,
      avgFrameRate: { n: 28_731, d: 1000 },
      rFrameRate: { n: 30, d: 1 },
      reportedFrameCount: null,
      sampleAspectRatio: null,
      rotation: 0,
      audio: { index, codec, sampleRate, channels },
      audioStreams: [ENGLISH, JAPANESE],
      ...probe,
    },
  };
}

/** A segment from a tick of one clip to a tick of the same or of another clip. */
export function segment(
  id: string,
  [inClipId, inTicks]: readonly [string, number],
  [outClipId, outTicks]: readonly [string, number],
): SequenceSegment {
  return { id, inClipId, inPts: at(inTicks), outClipId, outPts: at(outTicks) };
}

export interface FixtureOptions {
  /** The files, by source ID. */
  readonly files: Readonly<Record<string, ImportMediaResult>>;
  /** The clips: the clip ID and the source ID. */
  readonly clips: readonly (readonly [clipId: string, sourceId: string])[];
  readonly segments?: readonly SequenceSegment[];
}

/** A reader over stores of its own, with the rules between them that the page has. */
export function createFixture({ files, clips, segments = [] }: FixtureOptions) {
  const sequenceSources: Record<string, SequenceSource> = {};
  for (const [id, { probe }] of Object.entries(files)) {
    sequenceSources[id] = {
      id,
      videoTimeBase: probe.videoTimeBase,
      videoStartPts: probe.videoStartPts,
      videoEndPts: probe.videoEndPts,
      videoDurationTicks: probe.videoDurationTicks,
      approximateDurationSeconds: probe.approximateDurationSeconds,
      ...(probe.audioOnly === true ? { audioOnly: true } : {}),
    };
  }
  const timeline = createTimelineStore(
    {},
    {
      clips: clips.map(([id, sourceId]) => ({ id, sourceId })),
      sequenceSources,
      sequenceSegments: segments,
      attachedClipId: clips[0]?.[0] ?? null,
      generation: 1,
    },
  );
  const project = createProjectStore({
    sequenceHasClips: () => timeline.getState().clips.length > 0,
  });
  installProjectSequenceRule(project, timeline);
  const results = createRecognitionResultStore(timeline);
  installRecognitionResultRemoval(results, timeline);
  const stores: McpProjectStores = {
    timeline,
    project,
    results,
    media: createMediaStore({}, { sources: files }),
    audioOverrides: createAudioOverrideStore(),
    waveforms: createWaveformStore(),
    waveformData: createWaveformDataRegistry(),
    playback: createPlaybackStore(),
  };
  let projects = 0;
  const reader = createMcpProjectReader({
    stores,
    generateId: () => `project-${++projects}`,
  });

  const valueOf = (result: McpReadResult): object => {
    if (!result.ok) {
      throw new Error(result.error);
    }
    return result.value;
  };
  return {
    stores,
    reader,
    project: (fields: object = {}) =>
      valueOf(reader.read({ tool: "get_project", ...fields })) as McpProjectSnapshot,
    /** Reads one clip at the revision of this moment. */
    readClip: (tool: string, clipId: string, fields: object = {}): McpReadResult =>
      reader.read({ tool, ...reader.current(), clipId, ...fields }),
    transcript: (clipId: string, fields: object = {}) =>
      valueOf(
        reader.read({
          tool: "read_transcript",
          ...reader.current(),
          clipId,
          ...fields,
        }),
      ) as McpTranscript,
    waveform: (clipId: string, fields: object) =>
      valueOf(
        reader.read({ tool: "get_waveform", ...reader.current(), clipId, ...fields }),
      ) as McpWaveform,
    /** Stores subtitles with one cue of a second for each text, for a stream of a file. */
    keepSubtitles: (
      sourceId: string,
      texts: readonly string[],
      audio?: ListedAudioStream,
    ): SpeechRecognitionResult => {
      const media = files[sourceId];
      const result: SpeechRecognitionResult = {
        engine: null,
        language: null,
        audioKey: recognizedAudioKey(media, audio),
        videoStartPts: at(0),
        videoTimeBase: media.probe.videoTimeBase,
        cues: texts.map((text, index) => ({
          startMs: index * 1000,
          endMs: index * 1000 + 900,
          text,
        })),
      };
      results.getState().keep(result, results.getState().removals);
      return result;
    },
  };
}
