/**
 * The key of a recognized audio, the result that a source has now, and the build of a result from
 * the `finished` end of a recognition (ADR 091, "The results").
 */

import { describe, expect, it } from "vitest";
import type { AudioStreamOverride } from "@/features/media/audioStream";
import type { Pts } from "@/types/project";
import {
  buildRecognitionResult,
  recognizedAudioKey,
  resultOfSource,
  type RecognizedMedia,
} from "./result";
import type { RecognitionRecord, SpeechRecognitionResult } from "./types";

const FIRST_STREAM: AudioStreamOverride = {
  index: 1,
  codec: "aac",
  sampleRate: 48000,
  channels: 2,
};
const SECOND_STREAM: AudioStreamOverride = {
  index: 2,
  codec: "opus",
  sampleRate: 48000,
  channels: 1,
};

/** A file whose probe prefers `FIRST_STREAM`. */
const MEDIA: RecognizedMedia = {
  path: "/a.mp4",
  size: 10,
  mtime: 1,
  probe: { formatNames: ["mov", "mp4"], audio: FIRST_STREAM },
};

const RECORD: RecognitionRecord = {
  engine: "appleSpeech",
  language: "ja",
  audioKey: recognizedAudioKey(MEDIA, undefined),
  videoStartPts: "-500" as Pts,
  videoTimeBase: { n: 1, d: 1000 },
};

const CUES = [
  { startMs: 100, endMs: 900, text: "one" },
  { startMs: 1500, endMs: 3000, text: "two" },
];

function resultWith(audioKey: string, text = "text"): SpeechRecognitionResult {
  return { ...RECORD, audioKey, cues: [{ startMs: 0, endMs: 1000, text }] };
}

const mapOf = (...results: SpeechRecognitionResult[]) =>
  new Map(results.map((result) => [result.audioKey, result]));

describe("recognizedAudioKey", () => {
  it("changes with the path, the size, the time, the kind and the effective audio stream", () => {
    const keys = [
      recognizedAudioKey(MEDIA, undefined),
      recognizedAudioKey({ ...MEDIA, path: "/b.mp4" }, undefined),
      recognizedAudioKey({ ...MEDIA, size: 11 }, undefined),
      recognizedAudioKey({ ...MEDIA, mtime: 2 }, undefined),
      recognizedAudioKey(MEDIA, SECOND_STREAM),
      recognizedAudioKey(MEDIA, { ...SECOND_STREAM, index: 3 }),
      recognizedAudioKey(MEDIA, { ...SECOND_STREAM, codec: "aac" }),
      recognizedAudioKey(MEDIA, { ...SECOND_STREAM, sampleRate: 44100 }),
      recognizedAudioKey(MEDIA, { ...SECOND_STREAM, channels: 2 }),
      recognizedAudioKey(
        { ...MEDIA, probe: { ...MEDIA.probe, audio: null } },
        undefined,
      ),
      // ADR 109: the times of an audio source have the time base of its audio.
      recognizedAudioKey(
        { ...MEDIA, probe: { ...MEDIA.probe, audioOnly: true } },
        undefined,
      ),
    ];
    expect(new Set(keys).size).toBe(keys.length);
  });

  it("is the same with no override and with an override of the preferred stream", () => {
    expect(recognizedAudioKey(MEDIA, FIRST_STREAM)).toBe(
      recognizedAudioKey(MEDIA, undefined),
    );
  });

  it("does not depend on other facts of the import", () => {
    const more = { ...MEDIA, fileName: "other.mp4" };
    expect(recognizedAudioKey(more, undefined)).toBe(
      recognizedAudioKey(MEDIA, undefined),
    );
  });
});

describe("resultOfSource", () => {
  it("is null with no result, with no media and with the result of another key", () => {
    const own = resultWith(recognizedAudioKey(MEDIA, undefined));
    expect(resultOfSource(new Map(), MEDIA, undefined)).toBeNull();
    expect(resultOfSource(mapOf(own), undefined, undefined)).toBeNull();
    expect(
      resultOfSource(mapOf(own), { ...MEDIA, path: "/b.mp4" }, undefined),
    ).toBeNull();
    expect(resultOfSource(mapOf(own), { ...MEDIA, mtime: 2 }, undefined)).toBeNull();
    expect(resultOfSource(mapOf(own), MEDIA, undefined)).toBe(own);
  });

  it("follows a change of the audio track, and finds the first result again after a change back", () => {
    const first = resultWith(recognizedAudioKey(MEDIA, undefined), "first track");
    const alone = mapOf(first);
    expect(resultOfSource(alone, MEDIA, undefined)).toBe(first);
    // The new track has no result.
    expect(resultOfSource(alone, MEDIA, SECOND_STREAM)).toBeNull();
    // The change back sets the override of the preferred stream, or removes the override.
    expect(resultOfSource(alone, MEDIA, FIRST_STREAM)).toBe(first);
    expect(resultOfSource(alone, MEDIA, undefined)).toBe(first);

    const second = resultWith(recognizedAudioKey(MEDIA, SECOND_STREAM), "second track");
    const both = mapOf(first, second);
    expect(resultOfSource(both, MEDIA, SECOND_STREAM)).toBe(second);
    expect(resultOfSource(both, MEDIA, undefined)).toBe(first);
  });

  it("gives a result with no cue", () => {
    const empty = { ...resultWith(recognizedAudioKey(MEDIA, undefined)), cues: [] };
    expect(resultOfSource(mapOf(empty), MEDIA, undefined)).toBe(empty);
  });
});

describe("buildRecognitionResult", () => {
  it("keeps the engine, the language, the key, the start and the time base of the video, and the cues", () => {
    const built = buildRecognitionResult(RECORD, {
      cues: CUES,
      starts: [0],
      lengthSeconds: 3.04,
    });
    expect(built).toEqual({ ...RECORD, cues: CUES });
    // The cues and the time base are copies.
    expect(built?.cues[0]).not.toBe(CUES[0]);
    expect(built?.videoTimeBase).not.toBe(RECORD.videoTimeBase);
  });

  it("keeps a result with no cue", () => {
    expect(
      buildRecognitionResult(RECORD, { cues: [], starts: [0], lengthSeconds: 1 }),
    ).toEqual({ ...RECORD, cues: [] });
  });

  it("is null when the end does not have one start of 0", () => {
    for (const starts of [[], [0, 1], [0.5]]) {
      expect(
        buildRecognitionResult(RECORD, { cues: CUES, starts, lengthSeconds: 3 }),
        JSON.stringify(starts),
      ).toBeNull();
    }
  });
});
