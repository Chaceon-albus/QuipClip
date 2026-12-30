import { describe, expect, it } from "vitest";
import {
  MAX_SUBTITLE_ROWS,
  MAX_SUBTITLE_TEXT_CHARACTERS,
} from "@/features/speech/subtitlesWindow";
import { editSubtitle } from "@/features/speech/result/edit";
import { numberOfSubtitles } from "@/features/speech/result/number";
import type { SpeechRecognitionResult } from "@/features/speech/result/types";
import { buildVirtualTimeline } from "@/features/timeline/virtualTime";
import { MILLISECONDS_TIMECODE_DISPLAY, type TimecodeDisplay } from "@/lib/timecode";
import type { Clip } from "@/types/project";
import {
  sameSubtitleListFacts,
  subtitleGroupsOf,
  subtitleListFactsOf,
  subtitleRowAt,
  subtitleRowOf,
  type SubtitleListState,
} from "./subtitlesWindowList";
import {
  SECOND_STREAM,
  testImported,
  testResult,
  testSource,
  TWO_CLIPS,
} from "./speechTestSupport";

const FRAMES: TimecodeDisplay = {
  format: "frames",
  rate: { n: 25, d: 1 },
  videoTimeBase: { n: 1, d: 1000 },
};
const A = { ...testImported("/one/a.mp4", 10, 1), fileName: "a.mp4" };
const B = { ...testImported("/two/b.mp4", 20, 2), fileName: "b.mp4" };
const SOURCES = new Map([
  ["A", testSource("A")],
  ["B", testSource("B")],
]);

const resultsOf = (...results: SpeechRecognitionResult[]) =>
  new Map(results.map((result) => [result.audioKey, result]));
const RESULT_A = testResult(A, {
  cues: [
    { startMs: 0, endMs: 900, text: "zero" },
    { startMs: 990, endMs: 2000, text: "one" },
  ],
});
const RESULT_B = testResult(B, { cues: [{ startMs: 500, endMs: 900, text: "two" }] });

const translate = (key: string, values: Readonly<Record<string, string | number>>) =>
  `${key} ${JSON.stringify(values)}`;

function stateOf(
  clips: readonly Clip[],
  overrides: Partial<SubtitleListState> = {},
): SubtitleListState {
  return {
    clips,
    virtual: buildVirtualTimeline(clips, SOURCES),
    sources: { A, B },
    audioOverrides: {},
    results: resultsOf(RESULT_A, RESULT_B),
    display: FRAMES,
    ...overrides,
  };
}

const factsOf = (state: SubtitleListState) => subtitleListFactsOf(state, translate);
const listOf = (state: SubtitleListState) => subtitleGroupsOf(factsOf(state));
const labelsOf = (state: SubtitleListState) =>
  listOf(state).groups.map(({ rows }) => rows.map(({ label }) => label));

describe("the list of the subtitles", () => {
  it("has the rows of each clip with a result, in the order of the timeline", () => {
    const clips = [...TWO_CLIPS, { id: "a2", sourceId: "A" }];
    expect(listOf(stateOf(clips))).toEqual({
      truncated: false,
      groups: [
        {
          clipId: "a1",
          subtitles: numberOfSubtitles(RESULT_A),
          videoName: "a.mp4",
          rows: [
            { startMs: 0, endMs: 900, label: "00:00:00:00", text: "zero" },
            { startMs: 990, endMs: 2000, label: "00:00:01:00", text: "one" },
          ],
        },
        {
          clipId: "b1",
          subtitles: numberOfSubtitles(RESULT_B),
          videoName: "b.mp4",
          rows: [{ startMs: 500, endMs: 900, label: "00:00:10:13", text: "two" }],
        },
        {
          clipId: "a2",
          subtitles: numberOfSubtitles(RESULT_A),
          videoName: "a.mp4",
          rows: [
            { startMs: 0, endMs: 900, label: "00:00:20:00", text: "zero" },
            { startMs: 990, endMs: 2000, label: "00:00:21:00", text: "one" },
          ],
        },
      ],
    });
  });

  it("has the same number of the subtitles after an edit, and another one for another audio (ADR 095)", () => {
    const numbersOf = (results: ReadonlyMap<string, SpeechRecognitionResult>) =>
      listOf(stateOf(TWO_CLIPS, { results })).groups.map(({ subtitles }) => subtitles);
    const before = numbersOf(resultsOf(RESULT_A, RESULT_B));
    expect(new Set(before).size).toBe(2);
    const edit = editSubtitle(RESULT_A, { startMs: 0, endMs: 900 }, "ZERO");
    if (edit.kind !== "edited") {
      throw new Error(`the edit gave ${edit.kind}`);
    }
    expect(numbersOf(resultsOf(edit.result, RESULT_B))).toEqual(before);
    // Another recognition with the same cues.
    const again = numbersOf(resultsOf({ ...RESULT_A }, RESULT_B));
    expect(again[0]).not.toBe(before[0]);
    expect(again[1]).toBe(before[1]);
  });

  it("leaves out a clip with no result, with no cue, and with no media", () => {
    const empty = testResult(B, { cues: [] });
    expect(
      listOf(stateOf(TWO_CLIPS, { results: resultsOf(RESULT_A, empty) })).groups,
    ).toHaveLength(1);
    expect(listOf(stateOf(TWO_CLIPS, { sources: { B } })).groups).toHaveLength(1);
    // The result is for the preferred audio track, and the source has another one now.
    expect(
      listOf(stateOf(TWO_CLIPS, { audioOverrides: { A: SECOND_STREAM } })).groups,
    ).toMatchObject([{ clipId: "b1" }]);
    expect(listOf(stateOf(TWO_CLIPS, { results: new Map() }))).toEqual({
      groups: [],
      truncated: false,
    });
    expect(listOf(stateOf([], { virtual: null })).groups).toEqual([]);
  });

  it("has no name with one clip, and keeps the name when another clip has no result", () => {
    const only = [{ id: "a1", sourceId: "A" }];
    expect(listOf(stateOf(only)).groups).toMatchObject([{ videoName: null }]);
    expect(
      listOf(stateOf(TWO_CLIPS, { results: resultsOf(RESULT_A) })).groups,
    ).toMatchObject([{ videoName: "a.mp4" }]);
  });

  it("tells equal file names apart with the text of the Save Subtitles dialog", () => {
    const other = { ...testImported("/two/a.mp4", 20, 2), fileName: "a.mp4" };
    const state = stateOf(TWO_CLIPS, {
      sources: { A, B: other },
      results: resultsOf(RESULT_A, testResult(other)),
    });
    expect(listOf(state).groups.map(({ videoName }) => videoName)).toEqual([
      'videoLabel.folder {"name":"a.mp4","folder":"one"}',
      'videoLabel.folder {"name":"a.mp4","folder":"two"}',
    ]);
  });

  it("names the frame of the jump in the format of the ruler", () => {
    const only = [{ id: "a1", sourceId: "A" }];
    // The cue starts at 990 ms, and the jump goes to frame 25, at 1000 ms.
    expect(labelsOf(stateOf(only))).toEqual([["00:00:00:00", "00:00:01:00"]]);
    expect(labelsOf(stateOf(only, { display: MILLISECONDS_TIMECODE_DISPLAY }))).toEqual(
      [["00:00:00.000", "00:00:01.000"]],
    );
  });

  it("names the start of the cue with no exact frame grid", () => {
    const variable = testImported("/one/a.mp4", 10, 1, {
      avgFrameRate: { n: 24, d: 1 },
    });
    const state = stateOf([{ id: "a1", sourceId: "A" }], {
      sources: { A: variable },
      display: MILLISECONDS_TIMECODE_DISPLAY,
    });
    expect(labelsOf(state)).toEqual([["00:00:00.000", "00:00:00.990"]]);
  });

  it("starts the one clip at 0, and shows no time for a clip whose place is not known", () => {
    expect(labelsOf(stateOf([{ id: "a1", sourceId: "A" }], { virtual: null }))).toEqual(
      [["00:00:00:00", "00:00:01:00"]],
    );
    expect(labelsOf(stateOf(TWO_CLIPS, { virtual: null }))).toEqual([
      ["--:--:--:--", "--:--:--:--"],
      ["--:--:--:--"],
    ]);
  });

  it("cuts a long text, and divides no character", () => {
    const long = "字".repeat(MAX_SUBTITLE_TEXT_CHARACTERS - 1) + "😀😀";
    const results = resultsOf(
      testResult(A, {
        cues: [
          { startMs: 0, endMs: 1, text: long },
          { startMs: 1, endMs: 2, text: "😀".repeat(MAX_SUBTITLE_TEXT_CHARACTERS) },
        ],
      }),
    );
    const { groups } = listOf(stateOf([{ id: "a1", sourceId: "A" }], { results }));
    const [cut, whole] = groups[0]?.rows ?? [];
    expect(cut?.text).toBe(long.slice(0, -2));
    expect(cut?.text.endsWith("😀")).toBe(true);
    expect(whole?.text).toBe("😀".repeat(MAX_SUBTITLE_TEXT_CHARACTERS));
  });

  it("keeps the first rows of a list that is too long, and makes no empty group", () => {
    const cuesOf = (count: number) =>
      Array.from({ length: count }, (_, index) => ({
        startMs: index,
        endMs: index + 1,
        text: "x",
      }));
    const sizesOf = (a: number, b: number) => {
      const { groups, truncated } = listOf(
        stateOf(TWO_CLIPS, {
          results: resultsOf(
            testResult(A, { cues: cuesOf(a) }),
            testResult(B, { cues: cuesOf(b) }),
          ),
        }),
      );
      return { rows: groups.map(({ rows }) => rows.length), truncated };
    };
    expect(sizesOf(MAX_SUBTITLE_ROWS - 1, 1)).toEqual({
      rows: [MAX_SUBTITLE_ROWS - 1, 1],
      truncated: false,
    });
    expect(sizesOf(MAX_SUBTITLE_ROWS - 1, 2)).toEqual({
      rows: [MAX_SUBTITLE_ROWS - 1, 1],
      truncated: true,
    });
    expect(sizesOf(MAX_SUBTITLE_ROWS, 1)).toEqual({
      rows: [MAX_SUBTITLE_ROWS],
      truncated: true,
    });
  });
});

describe("the videos of the list (ADR 094)", () => {
  const videosOf = (state: SubtitleListState) => factsOf(state).videos;
  const video = (sourceId: string, name: string, hasSubtitles: boolean) => ({
    sourceId,
    name,
    hasSubtitles,
    canRecognize: true,
  });

  it("are each video of the timeline once, in the order of the first clips", () => {
    const clips = [
      { id: "b1", sourceId: "B" },
      { id: "a1", sourceId: "A" },
      { id: "b2", sourceId: "B" },
    ];
    expect(videosOf(stateOf(clips))).toEqual([
      video("B", "b.mp4", true),
      video("A", "a.mp4", true),
    ]);
    // A timeline with one clip has the name too, and its group has none.
    expect(videosOf(stateOf([{ id: "a1", sourceId: "A" }]))).toEqual([
      video("A", "a.mp4", true),
    ]);
    expect(videosOf(stateOf([], { virtual: null }))).toEqual([]);
  });

  it("hold a video with no result, with no cue, and with another audio track", () => {
    const states: Partial<SubtitleListState>[] = [
      { results: resultsOf(RESULT_A) },
      { results: resultsOf(RESULT_A, testResult(B, { cues: [] })) },
      { audioOverrides: { B: SECOND_STREAM } },
    ];
    for (const overrides of states) {
      expect(videosOf(stateOf(TWO_CLIPS, overrides))).toEqual([
        video("A", "a.mp4", true),
        video("B", "b.mp4", false),
      ]);
    }
  });

  it("say whether a recognition can read them, as the menu of a clip does (ADR 111)", () => {
    const silent = { ...B, probe: { ...B.probe, audio: null } };
    const canRecognize = (state: Partial<SubtitleListState>) =>
      videosOf(stateOf(TWO_CLIPS, state)).map((other) => other.canRecognize);
    expect(canRecognize({})).toEqual([true, true]);
    expect(canRecognize({ sources: { A, B: silent } })).toEqual([true, false]);
  });

  it("have the names of the Save Subtitles dialog", () => {
    const other = { ...testImported("/two/a.mp4", 20, 2), fileName: "a.mp4" };
    expect(videosOf(stateOf(TWO_CLIPS, { sources: { A, B: other } }))).toEqual([
      video("A", 'videoLabel.folder {"name":"a.mp4","folder":"one"}', true),
      video("B", 'videoLabel.folder {"name":"a.mp4","folder":"two"}', false),
    ]);
  });

  it("have subtitles also when the list has no room for their rows", () => {
    const cues = Array.from({ length: MAX_SUBTITLE_ROWS }, (_, index) => ({
      startMs: index,
      endMs: index + 1,
      text: "x",
    }));
    const facts = factsOf(
      stateOf(TWO_CLIPS, { results: resultsOf(testResult(A, { cues }), RESULT_B) }),
    );
    expect(subtitleGroupsOf(facts).groups.map(({ clipId }) => clipId)).toEqual(["a1"]);
    expect(facts.videos.map(({ hasSubtitles }) => hasSubtitles)).toEqual([true, true]);
  });
});

describe("subtitleRowOf", () => {
  const clips = [...TWO_CLIPS, { id: "a2", sourceId: "A" }];
  const facts = factsOf(stateOf(clips));
  const { groups } = subtitleGroupsOf(facts);
  const rowOf = (clipId: string, cue: number, result = RESULT_A) =>
    subtitleRowOf(facts, groups, { clipId, result, cue });

  it("is the number that finds the cue again, also for two clips of one source", () => {
    expect([rowOf("a1", 0), rowOf("a1", 1)]).toEqual([0, 1]);
    expect(rowOf("b1", 0, RESULT_B)).toBe(2);
    expect([rowOf("a2", 0), rowOf("a2", 1)]).toEqual([3, 4]);
    expect(subtitleRowAt(groups, 4)).toMatchObject({
      clipId: "a2",
      row: { text: "one" },
    });
  });

  it("is null for a clip or a result that the list does not have", () => {
    expect(rowOf("a3", 0)).toBeNull();
    expect(rowOf("a1", 0, { ...RESULT_A })).toBeNull();
    // The clip a1 has no result now, so the first group is the one of b1.
    const fewer = factsOf(stateOf(TWO_CLIPS, { results: resultsOf(RESULT_B) }));
    const list = subtitleGroupsOf(fewer);
    expect(
      subtitleRowOf(fewer, list.groups, { clipId: "a1", result: RESULT_A, cue: 0 }),
    ).toBeNull();
    expect(
      subtitleRowOf(fewer, list.groups, { clipId: "b1", result: RESULT_B, cue: 0 }),
    ).toBe(0);
  });

  it("is null for a cue after the end of a list that was cut", () => {
    const long = testResult(A, {
      cues: Array.from({ length: MAX_SUBTITLE_ROWS - 1 }, (_, index) => ({
        startMs: index * 10,
        endMs: index * 10 + 10,
        text: "x",
      })),
    });
    const cut = factsOf(
      stateOf([...TWO_CLIPS, { id: "a2", sourceId: "A" }], {
        results: resultsOf(long, RESULT_B),
      }),
    );
    const list = subtitleGroupsOf(cut);
    expect(list.truncated).toBe(true);
    const last = MAX_SUBTITLE_ROWS - 2;
    const at = (clipId: string, result: SpeechRecognitionResult, cue: number) =>
      subtitleRowOf(cut, list.groups, { clipId, result, cue });
    expect(at("a1", long, last)).toBe(last);
    expect(at("b1", RESULT_B, 0)).toBe(last + 1);
    expect(at("a2", long, 0)).toBeNull();
    const longer = factsOf(
      stateOf([{ id: "b1", sourceId: "B" }, ...clips.slice(0, 1)], {
        results: resultsOf(
          testResult(A, { cues: [...long.cues, ...RESULT_A.cues] }),
          RESULT_B,
        ),
      }),
    );
    const cutInside = subtitleGroupsOf(longer);
    const result = longer.clips[1]?.result ?? RESULT_A;
    const inside = (cue: number) =>
      subtitleRowOf(longer, cutInside.groups, { clipId: "a1", result, cue });
    expect(inside(last)).toBe(MAX_SUBTITLE_ROWS - 1);
    expect(inside(last + 1)).toBeNull();
  });
});

describe("sameSubtitleListFacts", () => {
  it("is true for a new read of the same state", () => {
    expect(
      sameSubtitleListFacts(factsOf(stateOf(TWO_CLIPS)), factsOf(stateOf(TWO_CLIPS))),
    ).toBe(true);
  });

  it.each([
    ["the clips", stateOf([...TWO_CLIPS].reverse())],
    ["the place of a clip", stateOf(TWO_CLIPS, { virtual: null })],
    ["a result", stateOf(TWO_CLIPS, { results: resultsOf(RESULT_A) })],
    [
      "a new result with the same cues",
      stateOf(TWO_CLIPS, { results: resultsOf(RESULT_A, { ...RESULT_B }) }),
    ],
    ["the audio track", stateOf(TWO_CLIPS, { audioOverrides: { A: SECOND_STREAM } })],
    ["the format", stateOf(TWO_CLIPS, { display: MILLISECONDS_TIMECODE_DISPLAY })],
    [
      "the rate of the format",
      stateOf(TWO_CLIPS, { display: { ...FRAMES, rate: { n: 50, d: 1 } } }),
    ],
    [
      "the name of a video",
      stateOf(TWO_CLIPS, { sources: { A, B: { ...B, fileName: "c.mp4" } } }),
    ],
  ] satisfies [string, SubtitleListState][])(
    "is false after a change of %s",
    (_name, next) => {
      expect(sameSubtitleListFacts(factsOf(stateOf(TWO_CLIPS)), factsOf(next))).toBe(
        false,
      );
    },
  );
});

describe("sameSubtitleListFacts with a change of the videos only (ADR 094)", () => {
  const C = { ...testImported("/three/c.mp4", 30, 3), fileName: "c.mp4" };
  /** The facts of the clips of `ids`, where only the video A has subtitles. */
  const withSubtitlesOfA = (ids: readonly string[], sources = { A, B, C }) => {
    const clips = ids.map((sourceId, index) => ({ id: `clip-${index}`, sourceId }));
    // The place of the first clip does not depend on the clips after it.
    const virtual = buildVirtualTimeline(
      clips,
      new Map(ids.map((id) => [id, testSource(id)])),
    );
    return factsOf(stateOf(clips, { virtual, sources, results: resultsOf(RESULT_A) }));
  };
  const before = withSubtitlesOfA(["A", "B"]);

  it.each([
    ["an added video", withSubtitlesOfA(["A", "B", "C"])],
    ["a removed video", withSubtitlesOfA(["A", "C"])],
    [
      "the name of a video",
      withSubtitlesOfA(["A", "B"], { A, B: { ...B, fileName: "d.mp4" }, C }),
    ],
    [
      // A new import of the same file gives a new source with the same name.
      "the source of a video",
      {
        ...before,
        videos: before.videos.map((video) =>
          video.sourceId === "B" ? { ...video, sourceId: "B2" } : video,
        ),
      },
    ],
    [
      "whether a video has subtitles",
      {
        ...before,
        videos: before.videos.map((video) => ({ ...video, hasSubtitles: true })),
      },
    ],
    [
      "whether a recognition can read a video",
      {
        ...before,
        videos: before.videos.map((video) => ({ ...video, canRecognize: false })),
      },
    ],
  ])("is false for %s", (_name, after) => {
    // The rows do not show the change.
    expect(after.clips).toEqual(before.clips);
    expect(sameSubtitleListFacts(before, after)).toBe(false);
    expect(sameSubtitleListFacts(after, before)).toBe(false);
  });

  it("is false for another order of the videos, and true for one more clip of a video", () => {
    const three = withSubtitlesOfA(["A", "B", "C"]);
    expect(sameSubtitleListFacts(three, withSubtitlesOfA(["A", "C", "B"]))).toBe(false);
    expect(sameSubtitleListFacts(three, withSubtitlesOfA(["A", "B", "C", "B"]))).toBe(
      true,
    );
  });
});

describe("subtitleRowAt", () => {
  const { groups } = listOf(stateOf(TWO_CLIPS));

  it("counts the rows of all groups from 0", () => {
    expect([0, 1, 2].map((row) => subtitleRowAt(groups, row))).toMatchObject([
      { clipId: "a1", row: { text: "zero" } },
      { clipId: "a1", row: { text: "one" } },
      { clipId: "b1", row: { text: "two" } },
    ]);
  });

  it("gives null after the last row", () => {
    expect(subtitleRowAt(groups, 3)).toBeNull();
    expect(subtitleRowAt([], 0)).toBeNull();
  });
});
