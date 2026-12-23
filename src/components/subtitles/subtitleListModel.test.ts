/** The numbers of the items and the rows of the subtitle list (ADR 091, "The list"). */

import { describe, expect, it } from "vitest";
import type { SubtitleGroup } from "@/features/speech/subtitlesWindow";
import {
  createSubtitleListModel,
  cueNameOfRow,
  EMPTY_SUBTITLE_LIST_MODEL,
  findNearSubtitle,
  findSameSubtitle,
  isSameSubtitle,
  itemOfRow,
  itemsToShowWithRow,
  lastIndexAtMost,
  moveSubtitleSelection,
  rowAtOrAfterItem,
  rowAtOrBeforeItem,
  rowOfCue,
  rowsOfSubtitle,
  rowThatStays,
  subtitleListItemAt,
  subtitleOfRow,
  withoutSubtitle,
  withSubtitleText,
} from "./subtitleListModel";
import { testGroup, testList, testRow, testRows } from "./subtitlesTestSupport";

const modelOf = (groups: readonly SubtitleGroup[], truncated = false) =>
  createSubtitleListModel(testList(groups, { truncated }));

/**
 * The items: 0 the name a.mp4, 1 and 2 the rows 0 and 1, 3 the name b.mp4, 4 to 6 the rows 2 to 4,
 * and 7 the line at the end.
 */
const TWO_VIDEOS = modelOf(
  [testGroup("a", testRows(2), "a.mp4"), testGroup("b", testRows(3), "b.mp4", 2)],
  true,
);

/** The rows 0 to 2 and 5 to 7 are two clips of one video, and the rows 3 and 4 are another video. */
const TWO_CLIPS_OF_A = modelOf([
  testGroup("a1", testRows(3)),
  testGroup("b", testRows(2), null, 2),
  testGroup("a2", testRows(3)),
]);

describe("createSubtitleListModel", () => {
  it("counts the names, the rows and the line at the end as items", () => {
    expect(TWO_VIDEOS.rowCount).toBe(5);
    expect(TWO_VIDEOS.itemCount).toBe(8);
    expect(
      Array.from({ length: 8 }, (_, item) => {
        const found = subtitleListItemAt(TWO_VIDEOS, item);
        return found.kind === "row"
          ? found.row
          : found.kind === "name"
            ? found.group.videoName
            : "end";
      }),
    ).toEqual(["a.mp4", 0, 1, "b.mp4", 2, 3, 4, "end"]);
  });

  it("has no item for a name that the list does not have", () => {
    const model = modelOf([testGroup("a", testRows(2)), testGroup("b", testRows(1))]);
    expect(model.itemCount).toBe(3);
    expect(subtitleListItemAt(model, 2)).toMatchObject({ kind: "row", row: 2 });
  });

  it("keeps the rows of the message", () => {
    const rows = testRows(3);
    expect(modelOf([testGroup("a", rows)]).groups[0].rows).toBe(rows);
  });

  it("gives the length of the longest time label", () => {
    const long = { ...testRow(0), label: "100:00:00.000" };
    expect(modelOf([testGroup("a", [testRow(0), long])]).labelLength).toBe(13);
  });

  it("has no line at the end of a list with no row", () => {
    expect(modelOf([], true)).toMatchObject({ itemCount: 0, truncated: false });
  });
});

describe("the numbers of the items and the rows", () => {
  it("finds the subtitle and the item of a row", () => {
    expect([0, 1, 2, 3, 4].map((row) => itemOfRow(TWO_VIDEOS, row))).toEqual([
      1, 2, 4, 5, 6,
    ]);
    expect(subtitleOfRow(TWO_VIDEOS, 3).startMs).toBe(2000);
  });

  it("finds the nearest row in each direction from an item that is not a row", () => {
    expect([0, 3, 7].map((item) => rowAtOrAfterItem(TWO_VIDEOS, item))).toEqual([
      0, 2, 4,
    ]);
    expect([0, 3, 7].map((item) => rowAtOrBeforeItem(TWO_VIDEOS, item))).toEqual([
      0, 1, 4,
    ]);
  });

  it("shows the name with the first row of a video, and the end line with the last row", () => {
    expect(itemsToShowWithRow(TWO_VIDEOS, 0)).toEqual({ first: 0, last: 1 });
    expect(itemsToShowWithRow(TWO_VIDEOS, 1)).toEqual({ first: 2, last: 2 });
    expect(itemsToShowWithRow(TWO_VIDEOS, 2)).toEqual({ first: 3, last: 4 });
    expect(itemsToShowWithRow(TWO_VIDEOS, 4)).toEqual({ first: 6, last: 7 });
  });
});

describe("lastIndexAtMost", () => {
  it("finds the last value that is not more than the target", () => {
    const values = [1, 3, 3, 8];
    const find = (target: number) =>
      lastIndexAtMost(values.length, (index) => values[index], target);
    expect([0, 1, 2, 3, 7, 8, 9].map(find)).toEqual([-1, 0, 0, 2, 2, 3, 3]);
    expect(lastIndexAtMost(0, () => 0, 5)).toBe(-1);
  });
});

describe("findSameSubtitle", () => {
  it("finds the cue after a clip came before it and its label changed", () => {
    const next = modelOf([
      testGroup("z", testRows(10)),
      testGroup(
        "b",
        testRows(3).map((row) => ({ ...row, label: "other" })),
        null,
        2,
      ),
    ]);
    expect(findSameSubtitle(next, TWO_VIDEOS, 3)).toBe(11);
  });

  it("does not take the cue of another clip, or a cue with another start or end", () => {
    expect(
      findSameSubtitle(modelOf([testGroup("z", testRows(3))]), TWO_VIDEOS, 0),
    ).toBeNull();
    const other = (startMs: number, endMs: number) =>
      modelOf([testGroup("a", [{ ...testRow(0), startMs, endMs }])]);
    expect(findSameSubtitle(other(0, 1000), TWO_VIDEOS, 0)).toBe(0);
    expect(findSameSubtitle(other(0, 1001), TWO_VIDEOS, 0)).toBeNull();
    expect(findSameSubtitle(other(1, 1000), TWO_VIDEOS, 0)).toBeNull();
  });
});

describe("the name of a cue", () => {
  it("has the number of the subtitles, and finds the cue in a later list", () => {
    const cue = cueNameOfRow(TWO_VIDEOS, 3);
    expect(cue).toEqual({ clipId: "b", subtitles: 2, startMs: 2000, endMs: 3000 });
    expect(rowOfCue(TWO_VIDEOS, cue)).toBe(3);
    expect(rowOfCue(modelOf([testGroup("b", testRows(3), null, 2)]), cue)).toBe(1);
    // The other audio track of the video has a cue with the same times.
    expect(rowOfCue(modelOf([testGroup("b", testRows(3), null, 3)]), cue)).toBeNull();
    expect(rowOfCue(modelOf([testGroup("a", testRows(3), null, 2)]), cue)).toBeNull();
  });

  it("names the same subtitle in each clip of its video", () => {
    const cue = cueNameOfRow(TWO_CLIPS_OF_A, 1);
    expect(rowOfCue(TWO_CLIPS_OF_A, cue)).toBe(1);
    expect(rowsOfSubtitle(TWO_CLIPS_OF_A, cue)).toEqual([1, 6]);
    const rowsWithIt = [0, 1, 2, 3, 4, 5, 6, 7].filter((row) =>
      isSameSubtitle(cueNameOfRow(TWO_CLIPS_OF_A, row), cue),
    );
    expect(rowsWithIt).toEqual([1, 6]);
    expect(rowsOfSubtitle(TWO_CLIPS_OF_A, { ...cue, endMs: 2999 })).toEqual([]);
  });
});

describe("the changes of the page", () => {
  it("puts a text in one row, and keeps the list as it is", () => {
    const next = withSubtitleText(TWO_VIDEOS, cueNameOfRow(TWO_VIDEOS, 3), "new");
    expect(subtitleOfRow(next, 3)).toEqual({ ...testRow(2000), text: "new" });
    expect(subtitleOfRow(TWO_VIDEOS, 3).text).toBe("at 2000");
    expect(next.groups[0].rows).toBe(TWO_VIDEOS.groups[0].rows);
    expect(next).toMatchObject({
      revision: TWO_VIDEOS.revision,
      rowCount: 5,
      itemCount: 8,
      truncated: true,
    });
  });

  it("puts the text in each clip of the video, and takes the subtitle out of each one", () => {
    const cue = cueNameOfRow(TWO_CLIPS_OF_A, 6);
    const edited = withSubtitleText(TWO_CLIPS_OF_A, cue, "new");
    const textsOf = (model: typeof edited) =>
      model.groups.map(({ rows }) => rows.map(({ text }) => text));
    expect(textsOf(edited)).toEqual([
      ["at 0", "new", "at 4000"],
      ["at 0", "at 2000"],
      ["at 0", "new", "at 4000"],
    ]);
    expect(textsOf(withoutSubtitle(edited, cue))).toEqual([
      ["at 0", "at 4000"],
      ["at 0", "at 2000"],
      ["at 0", "at 4000"],
    ]);
  });

  it("changes nothing for a cue that the list does not have", () => {
    const cue = { ...cueNameOfRow(TWO_VIDEOS, 0), startMs: 1 };
    expect(withSubtitleText(TWO_VIDEOS, cue, "new")).toEqual(TWO_VIDEOS);
    expect(withoutSubtitle(TWO_VIDEOS, cue)).toEqual(TWO_VIDEOS);
  });

  it("takes one row out, and numbers the rows after it again", () => {
    const next = withoutSubtitle(TWO_VIDEOS, cueNameOfRow(TWO_VIDEOS, 1));
    expect(next).toMatchObject({ rowCount: 4, itemCount: 7, truncated: true });
    expect([0, 1, 2, 3].map((row) => cueNameOfRow(next, row))).toEqual(
      [0, 2, 3, 4].map((row) => cueNameOfRow(TWO_VIDEOS, row)),
    );
    expect(TWO_VIDEOS.rowCount).toBe(5);
  });

  it("takes a video out with its last row", () => {
    const one = modelOf([
      testGroup("a", testRows(1), "a.mp4"),
      testGroup("b", testRows(1), null, 2),
    ]);
    const next = withoutSubtitle(one, cueNameOfRow(one, 0));
    expect(next.groups.map(({ clipId }) => clipId)).toEqual(["b"]);
    expect(withoutSubtitle(next, cueNameOfRow(next, 0))).toMatchObject({
      rowCount: 0,
      itemCount: 0,
    });
  });
});

describe("rowThatStays", () => {
  const find = (row: number, ...gone: readonly number[]) =>
    rowThatStays({ rowCount: 5 }, row, (other) => !gone.includes(other));

  it("gives the next row that stays, or the row itself", () => {
    expect(find(2)).toBe(2);
    expect(find(2, 2)).toBe(3);
    expect(find(1, 1, 2, 3)).toBe(4);
  });

  it("gives the nearest row before when no row after it stays, and null when none stays", () => {
    expect(find(4, 4)).toBe(3);
    expect(find(3, 1, 2, 3, 4)).toBe(0);
    expect(find(2, 0, 1, 2, 3, 4)).toBeNull();
    expect(rowThatStays({ rowCount: 0 }, 0, () => true)).toBeNull();
  });
});

describe("findNearSubtitle", () => {
  const before = modelOf([
    testGroup("a", testRows(3)),
    testGroup("b", testRows(3)),
    testGroup("c", testRows(3)),
  ]);

  it("takes the row of the clip with the nearest start", () => {
    // The row 4 of `before` starts at 2000 in the clip b.
    const near = (...starts: number[]) =>
      findNearSubtitle(
        modelOf([
          testGroup("a", testRows(1)),
          testGroup(
            "b",
            starts.map((start) => testRow(start)),
          ),
        ]),
        before,
        4,
      );
    expect(near(0, 1900, 4000)).toBe(2);
    expect(near(0, 2100, 4000)).toBe(2);
    expect(near(2500, 4000)).toBe(1);
    expect(near(0, 500)).toBe(2);
  });

  it("goes to the next clip, or else to the end of the clip before", () => {
    const near = (...clips: string[]) =>
      findNearSubtitle(
        modelOf(clips.map((clip) => testGroup(clip, testRows(3)))),
        before,
        4,
      );
    expect(near("a", "c")).toBe(3);
    expect(near("a")).toBe(2);
    expect(near("new")).toBe(0);
    expect(near()).toBeNull();
  });
});

describe("moveSubtitleSelection", () => {
  const view = { first: 1, last: 3 };

  it("moves by one row and stops at the ends", () => {
    expect(moveSubtitleSelection(TWO_VIDEOS, 1, "next", view)).toBe(2);
    expect(moveSubtitleSelection(TWO_VIDEOS, 4, "next", view)).toBe(4);
    expect(moveSubtitleSelection(TWO_VIDEOS, 1, "previous", view)).toBe(0);
    expect(moveSubtitleSelection(TWO_VIDEOS, 0, "previous", view)).toBe(0);
  });

  it("goes to the first and to the last row", () => {
    expect(moveSubtitleSelection(TWO_VIDEOS, 3, "first", view)).toBe(0);
    expect(moveSubtitleSelection(TWO_VIDEOS, null, "last", view)).toBe(4);
  });

  it("starts at the rows in view with no selection", () => {
    expect(moveSubtitleSelection(TWO_VIDEOS, null, "next", view)).toBe(1);
    expect(moveSubtitleSelection(TWO_VIDEOS, null, "previous", view)).toBe(3);
  });

  it("selects nothing in a list with no row", () => {
    expect(
      moveSubtitleSelection(EMPTY_SUBTITLE_LIST_MODEL, null, "last", null),
    ).toBeNull();
  });
});
