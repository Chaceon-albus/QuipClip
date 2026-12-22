/** The videos of Save Subtitles, and the request of the form Original video (ADR 091). */

import { describe, expect, it } from "vitest";
import type { SpeechRecognitionResult } from "@/features/speech/result";
import type { Rational } from "@/types/project";
import {
  originalVideoOffsetMs,
  saveSubtitlesRequestOf,
  selectedVideoOf,
  subtitledVideosOf,
  type SubtitledVideo,
  type SubtitledVideoFacts,
} from "./saveSubtitlesModel";
import {
  PREFERRED_AUDIO,
  pts,
  SECOND_STREAM,
  testImported,
  testResult,
} from "./speechTestSupport";

const A = testImported("/a.mp4", 10, 1);
const B = testImported("/b.mov", 20, 2, { formatStartTime: { n: 1, d: 2 } });
const C = testImported("/c.mkv", 30, 3);

const mapOf = (...results: SpeechRecognitionResult[]) =>
  new Map(results.map((result) => [result.audioKey, result]));

/** The clips of the sources of `ids`, in this order. */
const clipsOf = (...ids: string[]) => ids.map((sourceId) => ({ sourceId }));

function facts(overrides: Partial<SubtitledVideoFacts> = {}): SubtitledVideoFacts {
  return {
    clips: clipsOf("A", "B", "C"),
    sources: { A, B, C },
    audioOverrides: {},
    results: mapOf(testResult(A), testResult(B)),
    ...overrides,
  };
}

const idsOf = (videos: readonly SubtitledVideo[]) =>
  videos.map((video) => video.sourceId);

describe("the videos that Save Subtitles can save", () => {
  it("are the sources on the timeline that have a result with a cue, with their names", () => {
    const videos = subtitledVideosOf(facts());
    expect(videos).toEqual([
      { sourceId: "A", name: "a.mp4", result: testResult(A), formatStartTime: null },
      {
        sourceId: "B",
        name: "b.mov",
        result: testResult(B),
        formatStartTime: { n: 1, d: 2 },
      },
    ]);
  });

  it("are in the order of their first clips, each one once", () => {
    expect(
      idsOf(subtitledVideosOf(facts({ clips: clipsOf("B", "A", "B", "A") }))),
    ).toEqual(["B", "A"]);
  });

  it("do not hold a video with a result that has no cue", () => {
    const results = mapOf(testResult(A, { cues: [] }), testResult(B));
    expect(idsOf(subtitledVideosOf(facts({ results })))).toEqual(["B"]);
    expect(
      subtitledVideosOf(facts({ results: mapOf(testResult(A, { cues: [] })) })),
    ).toEqual([]);
  });

  it("do not hold a video that is not on the timeline, and hold it again after the Undo of the removal", () => {
    expect(idsOf(subtitledVideosOf(facts({ clips: clipsOf("B") })))).toEqual(["B"]);
    expect(subtitledVideosOf(facts({ clips: [] }))).toEqual([]);
    expect(idsOf(subtitledVideosOf(facts({ clips: clipsOf("A", "B") })))).toEqual([
      "A",
      "B",
    ]);
  });

  it("follow the audio track of a source, and a change back", () => {
    const changed = facts({ audioOverrides: { A: SECOND_STREAM } });
    expect(idsOf(subtitledVideosOf(changed))).toEqual(["B"]);
    expect(
      idsOf(subtitledVideosOf(facts({ audioOverrides: { A: PREFERRED_AUDIO } }))),
    ).toEqual(["A", "B"]);
    const second = testResult(A, { language: "ja" }, SECOND_STREAM);
    const both = subtitledVideosOf({
      ...changed,
      results: mapOf(testResult(A), second),
    });
    expect(both.map((video) => video.result)).toEqual([second]);
  });

  it("are none with no media for a source", () => {
    expect(subtitledVideosOf(facts({ sources: {} }))).toEqual([]);
  });
});

describe("the selected video", () => {
  const videos = subtitledVideosOf(facts());

  it("is the video of the choice, else the first one", () => {
    expect(selectedVideoOf(videos, "B")?.sourceId).toBe("B");
    expect(selectedVideoOf(videos, null)?.sourceId).toBe("A");
    // A video that left the list is not replaced by another one.
    expect(selectedVideoOf(videos, "C")).toBeNull();
    expect(selectedVideoOf([], null)).toBeNull();
    expect(selectedVideoOf([], "A")).toBeNull();
  });
});

describe("the offset of the original video", () => {
  /** The offset for a video that starts at `start` ticks of `videoTimeBase`. */
  const offsetOf = (
    start: string,
    videoTimeBase: Rational,
    formatStartTime: Rational | null,
  ) =>
    originalVideoOffsetMs({
      formatStartTime,
      result: { videoStartPts: pts(start), videoTimeBase },
    });

  it("is the start of the video less the start of the container", () => {
    expect(offsetOf("1500", { n: 1, d: 1000 }, { n: 1, d: 1 })).toBe(500);
    // Both starts can be below 0.
    expect(offsetOf("-100", { n: 1, d: 1000 }, { n: -1, d: 2 })).toBe(400);
  });

  it("is 0 when the container has no start, or starts with the video or after it", () => {
    expect(offsetOf("1500", { n: 1, d: 1000 }, null)).toBe(0);
    expect(offsetOf("1000", { n: 1, d: 1000 }, { n: 1, d: 1 })).toBe(0);
    expect(offsetOf("999", { n: 1, d: 1000 }, { n: 1, d: 1 })).toBe(0);
    // Less than a half millisecond rounds to 0.
    expect(offsetOf("44", { n: 1, d: 90_000 }, { n: 0, d: 1 })).toBe(0);
  });

  it("computes the difference exactly, and rounds it once", () => {
    // 126000/90000 s less 1.4 s is 0. A rounded start of each side could give another value.
    expect(offsetOf("126000", { n: 1, d: 90_000 }, { n: 7, d: 5 })).toBe(0);
    // 0.0335 s less 0.0330004 s is 0.4996 ms, so it rounds to 0. The rounded starts are 34 ms and
    // 33 ms, and their difference is 1 ms.
    expect(offsetOf("335", { n: 1, d: 10_000 }, { n: 82_501, d: 2_500_000 })).toBe(0);
    // Exactly a half rounds up: 45/90000 s is 0.5 ms.
    expect(offsetOf("45", { n: 1, d: 90_000 }, { n: 0, d: 1 })).toBe(1);
    // One frame of 1001/30000 s is 33.3667 ms.
    expect(offsetOf("1", { n: 1001, d: 30_000 }, { n: 0, d: 1 })).toBe(33);
    expect(offsetOf("2", { n: 1001, d: 30_000 }, { n: 0, d: 1 })).toBe(67);
  });

  it("is exact for a start PTS above 2^53, where a number cannot hold the PTS", () => {
    const base = 2n ** 60n;
    const formatStartTime = { n: 2 ** 50, d: 1 };
    // (2^60 + 7) / 1024 s less 2^50 s is 7/1024 s.
    expect(offsetOf(String(base + 7n), { n: 1, d: 1024 }, formatStartTime)).toBe(7);
  });
});

describe("the request of the original video", () => {
  const cues = [
    { startMs: 0, endMs: 1000, text: "one\ntwo" },
    { startMs: 1500, endMs: 3000, text: "three" },
  ];
  const video: SubtitledVideo = {
    sourceId: "B",
    name: "b.part.mov",
    result: testResult(B, { videoStartPts: pts("750"), cues }),
    formatStartTime: { n: 1, d: 2 },
  };

  it("has all cues with one offset, and the name of the file of the video with .srt", () => {
    expect(saveSubtitlesRequestOf("originalVideo", video)).toEqual({
      cues: [
        { startMs: 250, endMs: 1250, text: "one\ntwo" },
        { startMs: 1750, endMs: 3250, text: "three" },
      ],
      suggestedName: "b.part.srt",
    });
  });

  it("keeps the times of the cues with no offset", () => {
    expect(
      saveSubtitlesRequestOf("originalVideo", { ...video, formatStartTime: null })
        ?.cues,
    ).toEqual(cues);
  });

  it("is null with no video", () => {
    expect(saveSubtitlesRequestOf("originalVideo", null)).toBeNull();
  });
});
