/**
 * The heights and the places of the items of the subtitle list.
 *
 * A text can wrap, so the rows have different heights, and only the items in the document have a
 * height that the page can measure. Each other item has an estimate from the length of its text and
 * the width of the list. The estimates are near the real heights, so the scroll bar has about the
 * right length, and a measured height moves the items after it only a little.
 *
 * A place is a number of pixels from the top of the first item. A new height computes the places
 * after it again. That is one addition for each item, so 100,000 items need no other structure.
 *
 * The module is pure.
 */

import { lastIndexAtMost, type SubtitleListModel } from "./subtitleListModel";

/** An item and its height in pixels. */
export type ItemHeight = readonly [item: number, height: number];

/** The height of one line of the text of a row in `SubtitleList.tsx`, in pixels. */
export const LINE_HEIGHT = 20;
/** The room above and below the text of a row, together, in pixels. */
export const ROW_PADDING_Y = 12;

/**
 * The other sizes of `SubtitleList.tsx`, in pixels. Only the estimates use them. A wrong value makes the
 * scroll bar less exact. After a key that moves the selection, it can also give a wrong answer to
 * "is the current subtitle in view?", because that look does not wait for the measured heights
 * (`subtitleFollow.ts`).
 */
const ROW_PADDING_X = 24;
const LABEL_GAP = 12;
const LABEL_CHARACTER_WIDTH = 7.2;
const TEXT_SIZE = 14;
const NAME_HEIGHT = 32;
const END_HEIGHT = 40;

/** The width of a Latin letter as a part of the text size. A Han character has the full size. */
const NARROW_CHARACTER_EMS = 0.5;

/** The first code unit of the wide scripts: Hangul Jamo, and after it the CJK blocks. */
const FIRST_WIDE_CODE_UNIT = 0x1100;

/** The layout of the items of one list. */
export interface SubtitleItemLayout {
  /** The place of the item, or the height of the complete list for the number after the last item. */
  readonly top: (item: number) => number;
  /** The height of the complete list. */
  readonly total: () => number;
  /**
   * The item at the place `y`. A place before the first item gives the first item, and a place after
   * the last item gives the last item. It gives 0 for a list with no item.
   */
  readonly itemAt: (y: number) => number;
  /** Takes the measured heights. Returns true when a height changed. */
  readonly setHeights: (heights: Iterable<ItemHeight>) => boolean;
  /** Takes a new width of the list. The height of each row is an estimate again. */
  readonly setWidth: (width: number) => void;
}

/** The width of `text` on one line as a part of the text size, and its number of line feeds. */
function measureText(text: string): { ems: number; feeds: number } {
  let ems = 0;
  let feeds = 0;
  for (let index = 0; index < text.length; index += 1) {
    const unit = text.charCodeAt(index);
    if (unit === 10) {
      feeds += 1;
    } else {
      ems += unit >= FIRST_WIDE_CODE_UNIT ? 1 : NARROW_CHARACTER_EMS;
    }
  }
  return { ems, feeds };
}

/** Creates the layout of `model` in a list that is `width` pixels wide. */
export function createSubtitleItemLayout(
  model: SubtitleListModel,
  width: number,
): SubtitleItemLayout {
  const { itemCount } = model;
  // The width of the text of each row, and its lines when nothing wraps. An item that is not a row
  // has 0 lines, and its height does not depend on the width.
  const textEms = new Float32Array(itemCount);
  const textLines = new Uint16Array(itemCount);
  const heights = new Float64Array(itemCount);
  // `tops[item]` is the place of the item, and the last value is the height of the list.
  const tops = new Float64Array(itemCount + 1);

  for (const { videoName, rows, firstItem } of model.groups) {
    let item = firstItem;
    if (videoName !== null) {
      heights[item] = NAME_HEIGHT;
      item += 1;
    }
    for (const { text } of rows) {
      const { ems, feeds } = measureText(text);
      textEms[item] = ems;
      textLines[item] = feeds + 1;
      item += 1;
    }
  }
  if (model.truncated) {
    heights[itemCount - 1] = END_HEIGHT;
  }

  const placeFrom = (first: number): void => {
    for (let item = first; item < itemCount; item += 1) {
      tops[item + 1] = tops[item] + heights[item];
    }
  };

  const setWidth = (next: number): void => {
    const textWidth =
      next - ROW_PADDING_X - LABEL_GAP - model.labelLength * LABEL_CHARACTER_WIDTH;
    const emsPerLine = Math.max(1, textWidth / TEXT_SIZE);
    for (let item = 0; item < itemCount; item += 1) {
      if (textLines[item] > 0) {
        const wrapped = Math.max(0, Math.ceil(textEms[item] / emsPerLine) - 1);
        heights[item] = (textLines[item] + wrapped) * LINE_HEIGHT + ROW_PADDING_Y;
      }
    }
    placeFrom(0);
  };
  setWidth(width);

  return {
    top: (item) => tops[item],
    total: () => tops[itemCount],
    itemAt: (y) =>
      Math.max(
        0,
        lastIndexAtMost(itemCount, (item) => tops[item], y),
      ),
    setHeights: (measured) => {
      let first = itemCount;
      for (const [item, height] of measured) {
        if (heights[item] !== height) {
          heights[item] = height;
          first = Math.min(first, item);
        }
      }
      placeFrom(first);
      return first < itemCount;
    },
    setWidth,
  };
}
