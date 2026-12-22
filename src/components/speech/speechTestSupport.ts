/**
 * Test support for the Recognize Speech dialog, the results of the recognitions and Save
 * Subtitles: a settings document with one preset, the sources of a sequence, a timeline store that
 * holds them, imported files, a result, a video of Save Subtitles, and the facts of the stores
 * that the edited video reads (`editedVideoOf`).
 *
 * The sequence has the clips `a1` of source `A` and `b1` of source `B`. The segment `x` lies on
 * `a1`, and the segment `y` starts on `a1` and ends on `b1`, so the export has three pieces:
 * `x` on `A`, then `y` on `A`, then `y` on `B`.
 */

import type { AudioStreamOverride } from "@/features/media/audioStream";
import type { ImportMediaResult, MediaProbe } from "@/features/media/types";
import type { Preset, Settings } from "@/features/settings/types";
import type { SequenceSource } from "@/features/timeline/sequence";
import { createTimelineStore, type TimelineStore } from "@/features/timeline/store";
import type { Clip, Pts, SequenceSegment, TickCount } from "@/types/project";
import { recognizedAudioKey } from "@/features/speech/result/result";
import type { SpeechRecognitionResult } from "@/features/speech/result/types";
import type { EditedVideoFacts } from "./editedVideoRequest";
import type { SubtitledVideo } from "./saveSubtitlesModel";

export const pts = (value: string) => value as Pts;

/** A preset that the setup step can use. */
export function testPreset(overrides: Partial<Preset> = {}): Preset {
  return {
    id: "default",
    name: "Default",
    container: "mp4",
    defaultStreams: "videoAndAudio",
    videoEncoder: "libx264",
    audioEncoder: "aac",
    audioBitrate: 320,
    audioSampleRate: "source",
    audioChannels: "source",
    audioGainTenthsDb: 0,
    adjustAudioGainByDefault: false,
    quality: { kind: "crf", value: 20 },
    resolution: "source",
    frameRate: "source",
    pixelFormat: "yuv420p",
    videoOptions: [],
    audioOptions: [],
    ...overrides,
  };
}

/**
 * A settings document with `presets`. Its active preset id is the id of `presets[0]`, or
 * `default` with no preset, which then names no preset.
 */
export function testSettings(presets: Preset[] = [testPreset()]): Settings {
  return {
    schemaVersion: 5,
    revision: 1,
    activePresetId: presets[0]?.id ?? "default",
    presets,
  };
}

/**
 * The facts of a sequence source with 10 s of video, in `timeBase` (1/1000 by default). The time
 * base must have the numerator 1.
 */
export function testSource(id: string, timeBase = { n: 1, d: 1000 }): SequenceSource {
  if (timeBase.n !== 1) {
    throw new Error("testSource needs a time base with the numerator 1");
  }
  return {
    id,
    videoTimeBase: timeBase,
    videoStartPts: pts("0"),
    videoEndPts: pts(String(10 * timeBase.d)),
    videoDurationTicks: String(10 * timeBase.d) as TickCount,
    approximateDurationSeconds: 10,
  };
}

/** The audio stream that the probe of each test source prefers. */
export const PREFERRED_AUDIO = {
  index: 1,
  codec: "aac",
  sampleRate: 48000,
  channels: 2,
};

/** The override of the second audio stream of a source (ADR 070). */
export const SECOND_STREAM: AudioStreamOverride = {
  index: 2,
  codec: "opus",
  sampleRate: 48000,
  channels: 1,
};

/**
 * An imported file with 10 s of video at 25 fps from the PTS 0, in 1/1000, and with a probe that
 * has an audio stream. `probe` replaces facts of the probe.
 */
export function testImported(
  path: string,
  size: number,
  mtime: number,
  probe: Partial<MediaProbe> = {},
): ImportMediaResult {
  const facts = {
    formatNames: ["mov", "mp4", "m4a", "3gp", "3g2", "mj2"],
    audio: PREFERRED_AUDIO,
    videoTimeBase: { n: 1, d: 1000 },
    videoStartPts: "0",
    videoEndPts: "10000",
    videoDurationTicks: "10000",
    approximateDurationSeconds: 10,
    avgFrameRate: { n: 25, d: 1 },
    rFrameRate: { n: 25, d: 1 },
    formatStartTime: null,
    ...probe,
  } as unknown as MediaProbe;
  return { path, fileName: path.slice(1), size, mtime, probe: facts };
}

/** A result of `media` with the override `override`, with one cue unless `overrides` says else. */
export function testResult(
  media: ImportMediaResult,
  overrides: Partial<SpeechRecognitionResult> = {},
  override?: AudioStreamOverride,
): SpeechRecognitionResult {
  return {
    engine: "funAsrNano",
    language: "en",
    audioKey: recognizedAudioKey(media, override),
    videoStartPts: pts("0"),
    videoTimeBase: { n: 1, d: 1000 },
    cues: [{ startMs: 1000, endMs: 2000, text: "one" }],
    ...overrides,
  };
}

/**
 * A video of Save Subtitles of the source `sourceId`: the file `/<id>.mp4`, with the id in lower
 * case, and one cue from 0 to 1 s whose text is the id.
 */
export function testVideo(
  sourceId: string,
  overrides: Partial<SubtitledVideo> = {},
): SubtitledVideo {
  const name = `${sourceId.toLowerCase()}.mp4`;
  return {
    sourceId,
    name,
    label: { name, detail: null },
    result: testResult(testImported(`/${name}`, 10, 1), {
      cues: [{ startMs: 0, endMs: 1000, text: sourceId }],
    }),
    formatStartTime: null,
    ...overrides,
  };
}

export function testSegment(
  id: string,
  inClipId: string,
  inPts: string,
  outClipId: string,
  outPts: string,
): SequenceSegment {
  return { id, inClipId, inPts: pts(inPts), outClipId, outPts: pts(outPts) };
}

export const TWO_CLIPS: readonly Clip[] = [
  { id: "a1", sourceId: "A" },
  { id: "b1", sourceId: "B" },
];

export const TWO_SEGMENTS: readonly SequenceSegment[] = [
  testSegment("x", "a1", "1000", "a1", "2000"),
  testSegment("y", "a1", "8000", "b1", "3000"),
];

/** A timeline store that holds the sequence of the module comment. */
export function twoClipTimeline(
  segments: readonly SequenceSegment[] = TWO_SEGMENTS,
  sources: readonly SequenceSource[] = [
    testSource("A"),
    testSource("B", { n: 1, d: 90000 }),
  ],
): TimelineStore {
  const store = createTimelineStore();
  const loaded = store.getState().loadSequence(TWO_CLIPS, sources, segments);
  if (!loaded.ok) {
    throw new Error("the test sequence did not load");
  }
  return store;
}

/** The facts of the stores for `timeline`, with the imported files of `A` and `B`. */
export function testFacts(
  timeline: TimelineStore,
  overrides: Partial<EditedVideoFacts> = {},
): EditedVideoFacts {
  return {
    timeline: timeline.getState(),
    sources: {
      A: testImported("/a.mp4", 10, 1),
      B: testImported("/b.mov", 20, 2),
    },
    media: null,
    audioOverrides: {},
    settings: testSettings(),
    settingsStatus: "ready",
    ...overrides,
  };
}
