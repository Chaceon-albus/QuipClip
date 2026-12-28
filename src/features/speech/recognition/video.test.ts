/** The request of a recognition of one whole video (ADR 091, "The recognition of one video"). */

import { describe, expect, it } from "vitest";
import type { ImportMediaResult, MediaProbe } from "@/features/media/types";
import { validatePresetFields } from "@/features/settings/limits";
import { isPreset } from "@/features/settings/validation";
import type { Pts, TickCount } from "@/types/project";
import {
  RECOGNITION_PRESET,
  recognizedRangeOf,
  videoRecognitionScope,
  type VideoRangeProbe,
} from "./video";

const pts = (value: string) => value as Pts;
const ticks = (value: string) => value as TickCount;

/** A video of 10 s from the PTS 1000 in 1/1000, whose probe gives every fact. */
function probe(overrides: Partial<VideoRangeProbe> = {}): VideoRangeProbe {
  return {
    videoTimeBase: { n: 1, d: 1000 },
    videoStartPts: pts("1000"),
    videoEndPts: pts("11000"),
    videoDurationTicks: ticks("10001"),
    approximateDurationSeconds: 10.002,
    ...overrides,
  };
}

describe("the range of a recognition", () => {
  it("is from the start PTS to the end PTS of the video", () => {
    expect(recognizedRangeOf(probe())).toEqual({ inPts: "1000", outPts: "11000" });
  });

  it("ends at the start plus the exact duration with no end PTS after the start", () => {
    for (const videoEndPts of [null, pts("1000"), pts("999")]) {
      expect(recognizedRangeOf(probe({ videoEndPts })), String(videoEndPts)).toEqual({
        inPts: "1000",
        outPts: "11001",
      });
    }
  });

  it("ends at the start plus the approximate duration with no exact end after the start", () => {
    for (const videoDurationTicks of [null, ticks("0")]) {
      expect(
        recognizedRangeOf(probe({ videoEndPts: null, videoDurationTicks })),
        String(videoDurationTicks),
      ).toEqual({ inPts: "1000", outPts: "11002" });
    }
  });

  it("rounds the approximate duration up to a tick", () => {
    const only = (approximateDurationSeconds: number) =>
      recognizedRangeOf(
        probe({
          videoEndPts: null,
          videoDurationTicks: null,
          approximateDurationSeconds,
        }),
      )?.outPts;
    expect(only(10)).toBe("11000");
    expect(only(10.0001)).toBe("11001");
    expect(only(0.0001)).toBe("1001");
    // The time base has a numerator that is not 1: 10 s are 299.7 ticks of 1001/30000 s.
    expect(
      recognizedRangeOf({
        videoTimeBase: { n: 1001, d: 30_000 },
        videoStartPts: pts("0"),
        videoEndPts: null,
        videoDurationTicks: null,
        approximateDurationSeconds: 10,
      }),
    ).toEqual({ inPts: "0", outPts: "300" });
  });

  it("is null when no fact gives an end after the start", () => {
    const zero = {
      videoEndPts: pts("1000"),
      videoDurationTicks: ticks("0"),
    };
    for (const approximateDurationSeconds of [null, 0, -1, Number.NaN, Infinity]) {
      expect(
        recognizedRangeOf(probe({ ...zero, approximateDurationSeconds })),
        String(approximateDurationSeconds),
      ).toBeNull();
    }
    expect(
      recognizedRangeOf(
        probe({
          videoEndPts: null,
          videoDurationTicks: null,
          approximateDurationSeconds: null,
        }),
      ),
    ).toBeNull();
  });

  it("is null with no start PTS, also when each other fact is known", () => {
    expect(recognizedRangeOf(probe({ videoStartPts: null }))).toBeNull();
  });

  it("starts at a start PTS below 0", () => {
    const negative = probe({ videoStartPts: pts("-500"), videoEndPts: null });
    expect(recognizedRangeOf(negative)).toEqual({ inPts: "-500", outPts: "9501" });
    // The end can be at or below 0 too.
    expect(recognizedRangeOf({ ...negative, videoEndPts: pts("-100") })).toEqual({
      inPts: "-500",
      outPts: "-100",
    });
  });

  it("refuses a time base that is not positive, and an end above the range of a PTS", () => {
    expect(recognizedRangeOf(probe({ videoTimeBase: { n: 0, d: 1000 } }))).toBeNull();
    const last = String(2n ** 63n - 1n);
    expect(
      recognizedRangeOf(
        probe({
          videoStartPts: pts(last),
          videoEndPts: null,
          approximateDurationSeconds: null,
        }),
      ),
    ).toBeNull();
  });
});

describe("the preset of a recognition", () => {
  it("is 48000 Hz, stereo, 30 frames per second and no gain, with video and audio", () => {
    expect(RECOGNITION_PRESET).toMatchObject({
      defaultStreams: "videoAndAudio",
      audioSampleRate: 48000,
      audioChannels: "stereo",
      audioGainTenthsDb: 0,
      adjustAudioGainByDefault: false,
      frameRate: { n: 30, d: 1 },
    });
  });

  it("is a preset that the settings accept, so Rust accepts each field", () => {
    expect(isPreset(RECOGNITION_PRESET)).toBe(true);
    expect(validatePresetFields(RECOGNITION_PRESET)).toEqual([]);
  });
});

describe("the scope of a recognition", () => {
  const media = {
    path: "/a.mp4",
    fileName: "a.mp4",
    size: 10,
    mtime: 1,
    probe: {
      ...probe(),
      formatNames: ["mov", "mp4"],
      audio: { index: 1, codec: "aac", sampleRate: 48000, channels: 2 },
    } as unknown as MediaProbe,
  } satisfies ImportMediaResult;

  it("has one source and one piece, the segment count 1 and the fixed preset", () => {
    expect(videoRecognitionScope("A", media, undefined)).toEqual({
      sources: [{ id: "A", path: "/a.mp4", expectedRevision: { size: 10, mtime: 1 } }],
      pieces: [{ sourceId: "A", inPts: "1000", outPts: "11000" }],
      segmentCount: 1,
      preset: RECOGNITION_PRESET,
      streams: "videoAndAudio",
      effectiveAudio: {
        A: { index: 1, codec: "aac", sampleRate: 48000, channels: 2 },
      },
    });
  });

  it("names the audio stream only for a source that has an override", () => {
    const override = { index: 2, codec: "opus", sampleRate: 48000, channels: 1 };
    const scope = videoRecognitionScope("A", media, override);
    expect(scope?.sources[0].audioStream).toEqual(override);
    expect(scope?.sources[0].audioStream).not.toBe(override);
    expect(videoRecognitionScope("A", media, undefined)?.sources[0]).not.toHaveProperty(
      "audioStream",
    );
  });

  it("tells Rust that the source is an audio source, and asks for no video (ADR 109)", () => {
    const audio = { ...media, probe: { ...media.probe, audioOnly: true } };
    const scope = videoRecognitionScope("A", audio, undefined);
    const expected = videoRecognitionScope("A", media, undefined)!;
    expect(scope).toEqual({
      ...expected,
      sources: [{ ...expected.sources[0], audioOnly: true }],
      streams: "audioOnly",
    });
  });

  it("is null for a video with no known length", () => {
    const unknown = { ...media, probe: { ...media.probe, videoStartPts: null } };
    expect(videoRecognitionScope("A", unknown, undefined)).toBeNull();
  });
});
