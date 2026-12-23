/** The result of a subtitle file (ADR 094), and its agreement with the save of the same video. */

import { describe, expect, it } from "vitest";
import type { MediaProbe } from "@/features/media/types";
import { recognizedAudioKey } from "@/features/speech/result";
import { SUBTITLE_FORMATS } from "@/features/speech/subtitles";
import { cuesFromFirstFrame, importedSubtitlesOf } from "./importSubtitlesModel";
import { originalVideoSubtitles, subtitledVideosOf } from "./saveSubtitlesModel";
import { pts, SECOND_STREAM, testImported, testResult } from "./speechTestSupport";

const CUES = [
  { startMs: 0, endMs: 400, text: "one" },
  { startMs: 400, endMs: 1500, text: "two\nlines" },
  { startMs: 2000, endMs: 3000, text: "three" },
];

/** A video whose first frame is 500 ms after the start of the container. */
const LATE = { formatStartTime: { n: 1, d: 1 }, videoStartPts: pts("1500") };

describe("cuesFromFirstFrame", () => {
  it("subtracts the offset from each time", () => {
    expect(cuesFromFirstFrame(CUES.slice(2), 500)).toEqual({
      cues: [{ startMs: 1500, endMs: 2500, text: "three" }],
      leftOut: 0,
    });
    expect(cuesFromFirstFrame(CUES, 0)).toEqual({ cues: CUES, leftOut: 0 });
  });

  it("starts a cue at the first frame, and leaves out and counts a cue that ends there", () => {
    // The offset is the end of the first cue, so that cue shows on no frame.
    expect(cuesFromFirstFrame(CUES, 400)).toEqual({
      cues: [
        { startMs: 0, endMs: 1100, text: "two\nlines" },
        { startMs: 1600, endMs: 2600, text: "three" },
      ],
      leftOut: 1,
    });
    // One millisecond of the first cue is left.
    expect(cuesFromFirstFrame(CUES, 399)).toEqual({
      cues: [
        { startMs: 0, endMs: 1, text: "one" },
        { startMs: 1, endMs: 1101, text: "two\nlines" },
        { startMs: 1601, endMs: 2601, text: "three" },
      ],
      leftOut: 0,
    });
    expect(cuesFromFirstFrame(CUES, 3000)).toEqual({ cues: [], leftOut: 3 });
  });
});

describe("importedSubtitlesOf", () => {
  it("gives a result with no engine and no language, for the audio stream of the source now", () => {
    const media = testImported("/a.mp4", 10, 1, LATE);
    expect(importedSubtitlesOf(CUES, media, SECOND_STREAM)).toEqual({
      kind: "result",
      result: {
        engine: null,
        language: null,
        audioKey: recognizedAudioKey(media, SECOND_STREAM),
        videoStartPts: "1500",
        videoTimeBase: { n: 1, d: 1000 },
        cues: [
          { startMs: 0, endMs: 1000, text: "two\nlines" },
          { startMs: 1500, endMs: 2500, text: "three" },
        ],
      },
      leftOut: 1,
    });
  });

  it("refuses a video with no start PTS, and cues that all end before the first frame", () => {
    const noStart = testImported("/a.mp4", 10, 1, { ...LATE, videoStartPts: null });
    expect(importedSubtitlesOf(CUES, noStart, undefined)).toEqual({
      kind: "refused",
      reason: "noStartPts",
    });
    const media = testImported("/a.mp4", 10, 1, LATE);
    expect(importedSubtitlesOf(CUES.slice(0, 1), media, undefined)).toEqual({
      kind: "refused",
      reason: "noCueLeft",
    });
  });

  it("gives the cues of an export of the same video back", () => {
    const probes: Partial<MediaProbe>[] = [
      {},
      LATE,
      // The container starts after the video, or below 0.
      { formatStartTime: { n: 2, d: 1 }, videoStartPts: pts("1500") },
      { formatStartTime: { n: -1, d: 3 }, videoStartPts: pts("-100") },
      // The offset is not a whole number of milliseconds.
      {
        formatStartTime: { n: 7, d: 5 },
        videoStartPts: pts("129003"),
        videoTimeBase: { n: 1, d: 90_000 },
      },
    ];
    for (const probe of probes) {
      for (const override of [undefined, SECOND_STREAM]) {
        for (const format of SUBTITLE_FORMATS) {
          const media = testImported("/a.mp4", 10, 1, probe);
          const { videoStartPts, videoTimeBase } = media.probe;
          const result = testResult(
            media,
            { videoStartPts: videoStartPts ?? undefined, videoTimeBase, cues: CUES },
            override,
          );
          const [video] = subtitledVideosOf({
            clips: [{ sourceId: "A" }],
            sources: { A: media },
            audioOverrides: override === undefined ? {} : { A: override },
            results: new Map([[result.audioKey, result]]),
          });
          const { cues } = originalVideoSubtitles(video, format);
          expect(importedSubtitlesOf(cues, media, override)).toEqual({
            kind: "result",
            result: { ...result, engine: null, language: null },
            leftOut: 0,
          });
        }
      }
    }
  });
});
