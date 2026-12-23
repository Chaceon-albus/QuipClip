/**
 * The videos of Save Subtitles, the choice Edited video, the form that the dialog selects, and the
 * request of each form (ADR 091).
 */

import { describe, expect, it } from "vitest";
import { editSubtitle, type SpeechRecognitionResult } from "@/features/speech/result";
import type { Rational } from "@/types/project";
import { editedVideoOf, type EditedVideoFacts } from "./editedVideoRequest";
import {
  editedVideoChoiceOf,
  editedVideoRequest,
  exportedOriginalVideo,
  isFormEnabled,
  originalVideoOffsetMs,
  originalVideoRequest,
  originalVideoSubtitles,
  selectedFormOf,
  selectedVideoOf,
  subtitledVideosOf,
  type EditedVideoChoice,
  type SaveSubtitlesOffer,
  type SubtitledVideo,
  type SubtitledVideoFacts,
} from "./saveSubtitlesModel";
import {
  PREFERRED_AUDIO,
  pts,
  SECOND_STREAM,
  testFacts,
  testImported,
  testResult,
  testSegment,
  testSettings,
  testVideo,
  twoClipTimeline,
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
      {
        sourceId: "A",
        name: "a.mp4",
        label: { name: "a.mp4", detail: null },
        result: testResult(A),
        formatStartTime: null,
      },
      {
        sourceId: "B",
        name: "b.mov",
        label: { name: "b.mov", detail: null },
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

  it("have a label that tells them apart from each video on the timeline, and keep the name of the file", () => {
    const other = { ...testImported("/other/a.mp4", 40, 4), fileName: "a.mp4" };
    const [a, b] = subtitledVideosOf(facts({ sources: { A, B, C: other } }));
    // The other video has no result, so it is not in the list. Its name still counts.
    expect(a).toMatchObject({
      name: "a.mp4",
      label: { name: "a.mp4", detail: { folder: "/", clipNumber: null } },
    });
    expect(b.label).toEqual({ name: "b.mov", detail: null });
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
    ...testVideo("B"),
    name: "b.part.mov",
    result: testResult(B, { videoStartPts: pts("750"), cues }),
    formatStartTime: { n: 1, d: 2 },
  };

  const moved = [
    { startMs: 250, endMs: 1250, text: "one\ntwo" },
    { startMs: 1750, endMs: 3250, text: "three" },
  ];

  it("has all cues with one offset, and the name of the file of the video with .srt", () => {
    expect(originalVideoRequest(video, "srt")).toStrictEqual({
      format: "srt",
      cues: moved,
      suggestedName: "b.part.srt",
    });
  });

  it("has the facts of the video in a request for JSON, and the name with .json (ADR 094)", () => {
    // The file has the name of the video, also when the label has more than the name.
    const label = { name: video.name, detail: { folder: "/", clipNumber: 2 } };
    expect(originalVideoRequest({ ...video, label }, "json")).toStrictEqual({
      format: "json",
      cues: moved,
      suggestedName: "b.part.json",
      video: "b.part.mov",
      engine: "funAsrNano",
      language: "en",
    });
  });

  it("has no engine and no language for the result of an import (ADR 094)", () => {
    const result = { ...video.result, engine: null, language: null };
    expect(originalVideoSubtitles({ ...video, result }, "json")).toMatchObject({
      video: "b.part.mov",
      engine: null,
      language: null,
    });
  });

  it("keeps the times of the cues with no offset", () => {
    expect(
      originalVideoRequest({ ...video, formatStartTime: null }, "srt").cues,
    ).toEqual(cues);
  });
});

/**
 * The choice Edited video for the sequence of `speechTestSupport.ts`, whose pieces are `A` from 1 s
 * to 2 s, `A` from 8 s to 10 s, and `B` from 0 s to 1/30 s.
 */
function choiceOf(
  videos: readonly Pick<SubtitledVideo, "sourceId" | "result">[],
  overrides: Partial<EditedVideoFacts> = {},
): EditedVideoChoice {
  return editedVideoChoiceOf(
    editedVideoOf(testFacts(twoClipTimeline(), overrides)),
    new Map(videos.map(({ sourceId, result }) => [sourceId, result])),
  );
}

/** A video of the source `sourceId` of the sequence with one cue from `startMs` to `endMs`. */
const videoWithCue = (sourceId: "A" | "B", startMs: number, endMs: number) =>
  testVideo(sourceId, {
    result: testResult(A, {
      videoTimeBase: { n: 1, d: sourceId === "A" ? 1000 : 90_000 },
      cues: [{ startMs, endMs, text: sourceId }],
    }),
  });

describe("the choice Edited video", () => {
  const videoA = videoWithCue("A", 1200, 1800);

  it("has the scope of the export and the parts of the cues in the marked segments", () => {
    const choice = choiceOf([videoA, videoWithCue("B", 0, 1000)]);
    expect(choice).toMatchObject({ kind: "ready", videosWithoutSubtitles: 0 });
    if (choice.kind !== "ready") {
      throw new Error("the choice is not ready");
    }
    expect(choice.scope.pieces).toHaveLength(3);
    // The cut of the piece of `B` leaves 33 ms of its cue.
    expect(choice.parts).toEqual([
      {
        text: "A",
        firstPiece: 0,
        startInPieceMs: 200,
        lastPiece: 0,
        endInPieceMs: 800,
      },
    ]);
  });

  it("counts the videos of the marked segments that have no result with a cue, each one once", () => {
    expect(choiceOf([videoA])).toMatchObject({
      kind: "ready",
      videosWithoutSubtitles: 1,
    });
    // `A` has two pieces.
    expect(choiceOf([videoWithCue("B", 0, 30)])).toMatchObject({
      kind: "ready",
      videosWithoutSubtitles: 1,
    });
    expect(choiceOf([])).toEqual({
      kind: "blocked",
      reason: "noSubtitles",
      videosWithoutSubtitles: 2,
    });
  });

  it("counts the videos with no subtitles also when it is blocked by the preset or the scope", () => {
    for (const [reason, overrides] of [
      ["loadingSettings", { settings: null, settingsStatus: "loading" }],
      ["settingsFailed", { settings: null, settingsStatus: "error" }],
      ["noPreset", { settings: testSettings([]) }],
      ["noScope", { sources: { A } }],
    ] as const) {
      expect(choiceOf([videoA], overrides)).toEqual({
        kind: "blocked",
        reason,
        videosWithoutSubtitles: 1,
      });
      expect(choiceOf([videoA, videoWithCue("B", 0, 30)], overrides)).toMatchObject({
        reason,
        videosWithoutSubtitles: 0,
      });
    }
  });

  it("does not count a segment that is not a segment of the export", () => {
    // The segment `z` starts on the second clip and ends on the first one, so the export leaves it
    // out. It is the only segment on `B`.
    const segments = [
      testSegment("x", "a1", "1000", "a1", "2000"),
      testSegment("z", "b1", "1000", "a1", "2000"),
    ];
    const timeline = { ...twoClipTimeline().getState(), sequenceSegments: segments };
    expect(choiceOf([videoA], { timeline })).toMatchObject({
      kind: "ready",
      videosWithoutSubtitles: 0,
    });
  });

  it("is blocked when the segments have no cue, or only short rests of cues", () => {
    for (const cue of [
      [3000, 4000],
      [0, 1299],
      [1701, 2500],
    ]) {
      expect(choiceOf([videoWithCue("A", cue[0], cue[1])])).toEqual({
        kind: "blocked",
        reason: "noSubtitles",
        videosWithoutSubtitles: 1,
      });
    }
  });

  it("is blocked with no segment, and by the state of the settings", () => {
    const reasonOf = (choice: EditedVideoChoice) =>
      choice.kind === "blocked" ? choice.reason : null;
    const noSettings = { settings: null, settingsStatus: "loading" } as const;
    // The segments come before the settings.
    const timeline = twoClipTimeline([]).getState();
    expect(reasonOf(choiceOf([videoA], { ...noSettings, timeline }))).toBe(
      "noSegments",
    );
    expect(reasonOf(choiceOf([videoA], noSettings))).toBe("loadingSettings");
    expect(
      reasonOf(choiceOf([videoA], { ...noSettings, settingsStatus: "idle" })),
    ).toBe("loadingSettings");
    expect(
      reasonOf(choiceOf([videoA], { ...noSettings, settingsStatus: "error" })),
    ).toBe("settingsFailed");
    expect(reasonOf(choiceOf([videoA], { settings: testSettings([]) }))).toBe(
      "noPreset",
    );
    // The page has no file of a source, so it cannot build the request.
    expect(reasonOf(choiceOf([videoA], { sources: { A } }))).toBe("noScope");
  });
});

describe("the subtitles that a file has (ADR 095)", () => {
  const CUES = [
    { startMs: 0, endMs: 900, text: "before the segment" },
    { startMs: 1200, endMs: 1800, text: "in the segment x" },
    { startMs: 1800, endMs: 2500, text: "a short rest in x" },
    { startMs: 8000, endMs: 9000, text: "in the segment y" },
  ];
  const first = testResult(A, { cues: CUES });

  /** `first` after the deletion of each cue of `indexes`. */
  const without = (...indexes: number[]): SpeechRecognitionResult =>
    indexes.reduce<SpeechRecognitionResult>((result, index) => {
      const edit = editSubtitle(result, CUES[index], null);
      if (edit.kind !== "edited") {
        throw new Error(edit.kind);
      }
      return edit.result;
    }, first);

  /** The result and the texts of the covered cues of each entry of the choice. */
  const exportedOf = (choice: EditedVideoChoice) => {
    if (choice.kind !== "ready") {
      throw new Error("the choice is not ready");
    }
    return choice.exported.map(({ result, covered }) => ({
      result,
      covered: [...(covered ?? [])].map(({ text }) => text),
    }));
  };

  it("are all subtitles of the result for Original video", () => {
    expect(exportedOriginalVideo({ result: first })).toEqual([
      { result: first, covered: null },
    ]);
  });

  it("are those of the marked segments for Edited video, by the rule of its cues", () => {
    expect(exportedOf(choiceOf([{ sourceId: "A", result: first }]))).toEqual([
      { result: first, covered: ["in the segment x", "in the segment y"] },
    ]);
  });

  it("have a deleted subtitle when the file would have it without the deletion", () => {
    const edited = without(0, 1);
    expect(exportedOf(choiceOf([{ sourceId: "A", result: edited }]))).toEqual([
      { result: edited, covered: ["in the segment x", "in the segment y"] },
    ]);
  });

  it("have the deleted subtitles of a video that has none left, when another video gives cues", () => {
    const empty = without(0, 1, 2, 3);
    const other = videoWithCue("B", 0, 30);
    const choice = choiceOf([{ sourceId: "A", result: empty }, other]);
    // The video with no subtitle left counts as one with no subtitles.
    expect(choice.videosWithoutSubtitles).toBe(1);
    expect(exportedOf(choice)).toEqual([
      { result: empty, covered: ["in the segment x", "in the segment y", "B"] },
      { result: other.result, covered: ["in the segment x", "in the segment y", "B"] },
    ]);
  });

  it("have one entry for two sources of one file", () => {
    const choice = choiceOf([
      { sourceId: "A", result: first },
      { sourceId: "B", result: first },
    ]);
    expect(exportedOf(choice).map(({ result }) => result)).toEqual([first]);
  });
});

describe("the request of the edited video", () => {
  it("has the cues with the times of the export, and the name that the caller gives", () => {
    const parts = [
      {
        text: "A",
        firstPiece: 1,
        startInPieceMs: 200,
        lastPiece: 1,
        endInPieceMs: 800,
      },
    ];
    expect(editedVideoRequest(parts, [0, 1.5], "talk.srt")).toStrictEqual({
      format: "srt",
      cues: [{ startMs: 1700, endMs: 2300, text: "A" }],
      suggestedName: "talk.srt",
    });
  });
});

describe("the form that the dialog selects", () => {
  const ready = choiceOf([videoWithCue("A", 1200, 1800)]);
  const blocked: EditedVideoChoice = {
    kind: "blocked",
    reason: "loadingSettings",
    videosWithoutSubtitles: 0,
  };
  const videos = [testVideo("A")];
  const both: SaveSubtitlesOffer = { editedVideo: ready, videos };
  const originalOnly: SaveSubtitlesOffer = { editedVideo: blocked, videos };
  const none: SaveSubtitlesOffer = { editedVideo: blocked, videos: [] };

  it("is Edited video when it is enabled and Original video otherwise, before a choice", () => {
    expect(selectedFormOf(null, both)).toBe("editedVideo");
    expect(selectedFormOf(null, originalOnly)).toBe("originalVideo");
    expect(selectedFormOf(null, none)).toBe("originalVideo");
  });

  it("is the choice of the user while it is enabled", () => {
    expect(selectedFormOf("originalVideo", both)).toBe("originalVideo");
    expect(selectedFormOf("originalVideo", originalOnly)).toBe("originalVideo");
    expect(selectedFormOf("editedVideo", both)).toBe("editedVideo");
  });

  it("follows the first rule again when the choice becomes disabled", () => {
    expect(selectedFormOf("editedVideo", originalOnly)).toBe("originalVideo");
    expect(selectedFormOf("originalVideo", { editedVideo: ready, videos: [] })).toBe(
      "editedVideo",
    );
  });

  it("enables Original video while a video has a subtitle", () => {
    expect(isFormEnabled("originalVideo", originalOnly)).toBe(true);
    expect(isFormEnabled("originalVideo", none)).toBe(false);
    expect(isFormEnabled("editedVideo", both)).toBe(true);
    expect(isFormEnabled("editedVideo", originalOnly)).toBe(false);
  });
});
