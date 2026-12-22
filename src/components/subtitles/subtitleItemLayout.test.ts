/** The estimates and the places of the items of the subtitle list. */

import { describe, expect, it } from "vitest";
import { createSubtitleItemLayout } from "./subtitleItemLayout";
import {
  createSubtitleListModel,
  EMPTY_SUBTITLE_LIST_MODEL,
} from "./subtitleListModel";
import { testGroup, testList, testRow } from "./subtitlesTestSupport";

/** The width of the window that Rust builds. A line then holds about 39 Latin letters. */
const WIDTH = 400;

/** The estimates of the heights of rows with these texts. */
function estimate(texts: readonly string[], width = WIDTH): number[] {
  const rows = texts.map((text, index) => testRow(index, text));
  const model = createSubtitleListModel(testList([testGroup("a", rows)]));
  const layout = createSubtitleItemLayout(model, width);
  return texts.map((_, item) => layout.top(item + 1) - layout.top(item));
}

/** A name, four rows of one line and the line at the end. */
const MODEL = createSubtitleListModel(
  testList(
    [
      testGroup(
        "a",
        [0, 1, 2, 3].map((start) => testRow(start, "Yes.")),
        "a.mp4",
      ),
    ],
    { truncated: true },
  ),
);

describe("createSubtitleItemLayout", () => {
  it("estimates the lines from the length of the text and its line feeds", () => {
    expect(estimate(["", "Yes.", "a".repeat(60), "one\ntwo\nthree"])).toEqual([
      32, 32, 52, 72,
    ]);
  });

  it("gives a Han character two times the width of a Latin letter", () => {
    expect(estimate(["a".repeat(30), "\u5b57".repeat(30)])).toEqual([32, 52]);
  });

  it("gives more lines in a narrow list", () => {
    const [wide] = estimate(["a".repeat(60)]);
    const [narrow] = estimate(["a".repeat(60)], 280);
    expect(narrow).toBeGreaterThan(wide);
    // A list with no width yet must still give a height.
    expect(estimate(["a".repeat(3)], 0)[0]).toBeGreaterThan(0);
  });

  it("puts the items one after the other", () => {
    const layout = createSubtitleItemLayout(MODEL, WIDTH);
    expect([0, 1, 2, 3, 4, 5, 6].map(layout.top)).toEqual([
      0, 32, 64, 96, 128, 160, 200,
    ]);
    expect(layout.total()).toBe(200);
  });

  it("finds the item at a place, and stays in the list", () => {
    const layout = createSubtitleItemLayout(MODEL, WIDTH);
    expect([-10, 0, 31, 32, 159, 160, 199, 1000].map(layout.itemAt)).toEqual([
      0, 0, 0, 1, 4, 5, 5, 5,
    ]);
    expect(createSubtitleItemLayout(EMPTY_SUBTITLE_LIST_MODEL, WIDTH).itemAt(5)).toBe(
      0,
    );
  });

  it("moves the items after a measured height", () => {
    const layout = createSubtitleItemLayout(MODEL, WIDTH);
    expect(
      layout.setHeights([
        [1, 32],
        [2, 52],
      ]),
    ).toBe(true);
    expect([0, 1, 2, 3, 4, 5, 6].map(layout.top)).toEqual([
      0, 32, 64, 116, 148, 180, 220,
    ]);
    expect(layout.setHeights([[2, 52]])).toBe(false);
    expect(layout.setHeights([])).toBe(false);
  });

  it("uses the estimates again after a new width", () => {
    const layout = createSubtitleItemLayout(MODEL, WIDTH);
    layout.setHeights([[2, 92]]);
    layout.setWidth(280);
    expect(layout.total()).toBe(200);
  });
});
