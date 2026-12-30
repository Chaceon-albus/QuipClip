import { describe, expect, it } from "vitest";
import {
  encodeSubtitleList,
  parseCurrentSubtitle,
  parseSubtitleJump,
  parseSubtitleList,
  parseSubtitlesShortcut,
} from "./protocol";
import {
  SUBTITLES_RECOGNITION_STEPS,
  SUBTITLES_SHORTCUT_ACTIONS,
  type SubtitleList,
} from "./types";

const LIST: SubtitleList = {
  revision: 1798020000000000,
  truncated: true,
  groups: [
    {
      clipId: "clip-1",
      subtitles: 3,
      videoName: "a.mp4",
      rows: [
        { startMs: 1200, endMs: 2500, label: "00:00:01:06", text: "Hello" },
        { startMs: 2500, endMs: 4000, label: "00:00:02:15", text: "a\nb" },
      ],
    },
    {
      clipId: "clip-2",
      subtitles: 7,
      videoName: null,
      rows: [{ startMs: 0, endMs: 900, label: "00:01:00:00", text: "你好" }],
    },
  ],
  videos: [
    { sourceId: "source-1", name: "a.mp4", hasSubtitles: true, canRecognize: true },
    { sourceId: "source-2", name: "b.mp4", hasSubtitles: false, canRecognize: false },
  ],
};

/** The JSON of `LIST`, as the module comment of `list.rs` describes it. */
const WIRE = {
  revision: 1798020000000000,
  truncated: true,
  groups: [
    {
      clipId: "clip-1",
      subtitles: 3,
      videoName: "a.mp4",
      rows: [
        [1200, 2500, "00:00:01:06", "Hello"],
        [2500, 4000, "00:00:02:15", "a\nb"],
      ],
    },
    {
      clipId: "clip-2",
      subtitles: 7,
      videoName: null,
      rows: [[0, 900, "00:01:00:00", "你好"]],
    },
  ],
  videos: [
    { sourceId: "source-1", name: "a.mp4", hasSubtitles: true, canRecognize: true },
    { sourceId: "source-2", name: "b.mp4", hasSubtitles: false, canRecognize: false },
  ],
};

describe("the JSON of a list", () => {
  it("has a row as an array of the start, the end, the label and the text", () => {
    expect(encodeSubtitleList(LIST)).toStrictEqual(WIRE);
  });

  it("reads back as the same list", () => {
    expect(parseSubtitleList(JSON.parse(JSON.stringify(WIRE)))).toStrictEqual(LIST);
  });

  it("has no key that the types do not name", () => {
    // Rust refuses another key, so a wider object of the main window must not add one.
    const wide = {
      ...LIST,
      other: 1,
      groups: LIST.groups.map((group) => ({ ...group, sourceId: "a" })),
      videos: LIST.videos.map((video) => ({ ...video, clipId: "a" })),
    };
    expect(encodeSubtitleList(wide)).toStrictEqual(WIRE);
  });

  it("can have no group and no video", () => {
    const empty = { revision: 1, truncated: false, groups: [], videos: [] };
    expect(parseSubtitleList(empty)).toStrictEqual(empty);
  });

  it("is refused in each other shape", () => {
    const group = WIRE.groups[1];
    const withGroup = (change: object) => ({
      ...WIRE,
      groups: [{ ...group, ...change }],
    });
    const withRow = (row: unknown) => withGroup({ rows: [row] });
    const withVideo = (change: object) => ({
      ...WIRE,
      videos: [{ ...WIRE.videos[0], ...change }],
    });
    for (const value of [
      null,
      undefined,
      "list",
      [],
      {},
      { ...WIRE, revision: -1 },
      { ...WIRE, revision: 1.5 },
      { ...WIRE, revision: Number.MAX_SAFE_INTEGER + 1 },
      { ...WIRE, revision: "1" },
      { ...WIRE, truncated: 0 },
      { ...WIRE, groups: {} },
      { ...WIRE, groups: [null] },
      { ...WIRE, groups: [["clip-1", 3, null, []]] },
      { ...WIRE, videos: undefined },
      { ...WIRE, videos: {} },
      { ...WIRE, videos: [null] },
      withVideo({ sourceId: null }),
      withVideo({ name: null }),
      withVideo({ hasSubtitles: 1 }),
      withGroup({ clipId: 1 }),
      withGroup({ subtitles: undefined }),
      withGroup({ subtitles: "7" }),
      withGroup({ subtitles: -1 }),
      withGroup({ subtitles: 1.5 }),
      withGroup({ videoName: undefined }),
      withGroup({ rows: [] }),
      withGroup({ rows: null }),
      withRow({ startMs: 0, endMs: 1, label: "", text: "" }),
      withRow([0, 900, "00:01:00:00"]),
      withRow([0, 900, "00:01:00:00", "a", 1]),
      withRow([-1, 900, "00:01:00:00", "a"]),
      withRow([0, 0.5, "00:01:00:00", "a"]),
      withRow([0, 900, 60, "a"]),
      withRow([0, 900, "00:01:00:00", null]),
    ]) {
      expect(parseSubtitleList(value), JSON.stringify(value)).toBeNull();
    }
  });
});

describe("parseCurrentSubtitle", () => {
  it("takes a revision with the number of a row or with no row", () => {
    for (const row of [0, 99_999, null]) {
      const current = { revision: 5, row, recognition: null };
      expect(parseCurrentSubtitle(current)).toStrictEqual(current);
    }
  });

  it("takes each step of a recognition, with a percent or with none", () => {
    for (const step of SUBTITLES_RECOGNITION_STEPS) {
      for (const percent of [null, 0, 100]) {
        const recognition = { name: "a.mp4", step, percent };
        expect(
          parseCurrentSubtitle({
            revision: 5,
            row: null,
            recognition: { ...recognition, job: 1 },
          }),
        ).toStrictEqual({ revision: 5, row: null, recognition });
      }
    }
  });

  it("refuses each other shape", () => {
    for (const value of [
      null,
      [5, 0],
      { revision: 5, recognition: null },
      { row: 0, recognition: null },
      { revision: 5, row: -1, recognition: null },
      { revision: 5, row: 0.5, recognition: null },
      { revision: 5, row: 100_000, recognition: null },
      { revision: -1, row: null, recognition: null },
      { revision: "5", row: 0, recognition: null },
      // The message always says whether a recognition runs.
      { revision: 5, row: 0 },
      ...[
        "starting",
        {},
        { name: null, step: "starting", percent: null },
        { name: "a.mp4", step: "finished", percent: null },
        { name: "a.mp4", step: "recognizing" },
        { name: "a.mp4", step: "recognizing", percent: 101 },
        { name: "a.mp4", step: "recognizing", percent: 0.5 },
        { name: "a.mp4", step: "recognizing", percent: -1 },
        { name: "a.mp4", step: "recognizing", percent: "5" },
      ].map((recognition) => ({ revision: 5, row: 0, recognition })),
    ]) {
      expect(parseCurrentSubtitle(value), JSON.stringify(value)).toBeNull();
    }
  });
});

describe("parseSubtitleJump", () => {
  it("takes a revision and the number of a row", () => {
    for (const row of [0, 99_999]) {
      expect(parseSubtitleJump({ revision: 5, row })).toStrictEqual({
        revision: 5,
        row,
      });
    }
  });

  it("refuses each other shape", () => {
    for (const value of [
      null,
      [5, 0],
      { revision: 5 },
      { row: 0 },
      { revision: 5, row: -1 },
      { revision: 5, row: 0.5 },
      { revision: 5, row: 100_000 },
      { revision: "5", row: 0 },
    ]) {
      expect(parseSubtitleJump(value), JSON.stringify(value)).toBeNull();
    }
  });
});

describe("parseSubtitlesShortcut", () => {
  it("takes each action of the window with its repeat flag", () => {
    for (const action of SUBTITLES_SHORTCUT_ACTIONS) {
      expect(parseSubtitlesShortcut({ action, repeat: true })).toStrictEqual({
        action,
        repeat: true,
      });
    }
  });

  it("refuses each other action and each other shape", () => {
    for (const value of [
      null,
      "undo",
      ["undo", false],
      { action: "undo" },
      { action: "undo", repeat: 0 },
      { action: "exportVideo", repeat: false },
      { action: "toString", repeat: false },
      { action: 1, repeat: false },
    ]) {
      expect(parseSubtitlesShortcut(value), JSON.stringify(value)).toBeNull();
    }
  });
});
