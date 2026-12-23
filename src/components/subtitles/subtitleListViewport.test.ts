/** The scroll view of the subtitle list, on a fake document. */

import { describe, expect, it, vi } from "vitest";
import type { SubtitleGroup } from "@/features/speech/subtitlesWindow";
import { createSubtitleListModel } from "./subtitleListModel";
import {
  createSubtitleListViewport,
  MIN_OVERSCAN_PX,
  OVERSCAN_PX,
  type SubtitleListPort,
} from "./subtitleListViewport";
import {
  MAX_PASSES,
  testGroup,
  testList,
  testRow,
  testRows,
} from "./subtitlesTestSupport";

/** The estimate of the height of a row with a short text. */
const ESTIMATE = 32;

const modelOf = (groups: readonly SubtitleGroup[], truncated = false) =>
  createSubtitleListModel(testList(groups, { truncated }));

/** The heights in the document: the estimates are wrong for two rows of three. */
const unevenHeight = (item: number): number => ESTIMATE + (item % 3) * 20;

/**
 * A document of 400 by 300 pixels that draws each view of the viewport, as the component does. The
 * item `item` has the height `heightOf(item)` in it.
 */
function setUp(heightOf: (item: number) => number = unevenHeight) {
  const size = { width: 400, height: 300 };
  const measured = { heightOf };
  let scrollTop = 0;
  let settle: (() => void) | null = null;
  const viewport = createSubtitleListViewport((callback) => {
    settle = callback;
    return () => {
      settle = null;
    };
  });
  let drawn = viewport.getView();
  let passes = 0;

  const limit = (top: number): number =>
    Math.max(0, Math.min(top, drawn.height - size.height));
  const setScrollTop = vi.fn((top: number) => {
    scrollTop = limit(top);
  });
  const port: SubtitleListPort = {
    size: () => size,
    scrollTop: () => scrollTop,
    setScrollTop,
    itemHeights: () =>
      Array.from(
        { length: drawn.end - drawn.first },
        (_, index) =>
          [drawn.first + index, measured.heightOf(drawn.first + index)] as const,
      ),
  };

  /** Draws until no newer view waits. */
  const draw = () => {
    passes = 0;
    while (drawn !== viewport.getView()) {
      passes += 1;
      if (passes > MAX_PASSES) {
        throw new Error("The passes do not end.");
      }
      drawn = viewport.getView();
      scrollTop = limit(scrollTop);
      viewport.committed(drawn);
    }
  };

  /** The place of each item in the document, from the top edge of the visible part. */
  const places = (): Map<number, number> => {
    const result = new Map<number, number>();
    let top = drawn.top - scrollTop;
    for (let item = drawn.first; item < drawn.end; item += 1) {
      result.set(item, top);
      top += measured.heightOf(item);
    }
    return result;
  };

  const attach = () => {
    const release = viewport.attach(port);
    draw();
    return release;
  };
  const detach = attach();
  setScrollTop.mockClear();
  return {
    viewport,
    size,
    measured,
    setScrollTop,
    draw,
    attach,
    detach,
    places,
    place: (item: number) => places().get(item),
    /** The items that are in the visible part, also in part. */
    visible: () =>
      [...places()]
        .filter(([item, top]) => top < size.height && top + measured.heightOf(item) > 0)
        .map(([item]) => item),
    scrollTop: () => scrollTop,
    drawn: () => drawn,
    /** The views that the last change needed. */
    passes: () => passes,
    show: (...args: Parameters<typeof modelOf>) => {
      viewport.setModel(modelOf(...args));
      draw();
    },
    reveal: (row: number) => {
      viewport.reveal(row);
      draw();
    },
    /** Moves the element. Its scroll event comes later, with `scrollTo` or `scrolled`. */
    moveElement: (top: number) => {
      scrollTop = top;
    },
    /** A scroll whose cause the page does not know. */
    scrollTo: (top: number) => {
      scrollTop = limit(top);
      viewport.scrolled();
      draw();
    },
    /** A press on the scroll bar, and then a drag to each position. */
    drag: (...tops: number[]) => {
      viewport.pressed(true);
      for (const top of tops) {
        scrollTop = limit(top);
        viewport.scrolled();
        draw();
      }
    },
    /** One step of a wheel or of a trackpad, also in the momentum. */
    wheelBy: (distance: number) => {
      viewport.wheeled();
      scrollTop = limit(scrollTop + distance);
      viewport.scrolled();
      draw();
    },
    resize: (width: number, height: number) => {
      size.width = width;
      size.height = height;
      viewport.resized();
      draw();
    },
    isSettling: () => settle !== null,
    settle: () => {
      const callback = settle;
      settle = null;
      callback?.();
      draw();
    },
  };
}

type FakeDocument = ReturnType<typeof setUp>;

/** Expects that the drawn items fill the visible part. */
function expectFilled({ places, visible, size, measured }: FakeDocument): void {
  const items = visible();
  const last = items[items.length - 1];
  expect(places().get(items[0])).toBeLessThanOrEqual(0);
  expect((places().get(last) ?? 0) + measured.heightOf(last)).toBeGreaterThanOrEqual(
    size.height,
  );
}

/** True when the item is completely in the visible part. */
function isInView({ place, size, measured }: FakeDocument, item: number): boolean {
  const top = place(item);
  return top !== undefined && top >= 0 && top + measured.heightOf(item) <= size.height;
}

describe("the items in the document", () => {
  it("has only the items near the visible part of 100,000 rows", () => {
    const page = setUp();
    page.show([testGroup("a", testRows(100_000, "Yes."))]);
    expect(page.drawn()).toMatchObject({ first: 0, top: 0 });
    expect(page.drawn().height).toBeGreaterThanOrEqual(100_000 * ESTIMATE);
    for (const top of [0, 5_000, 1_600_000, 3_000_000, 1e9, 0]) {
      page.scrollTo(top);
      expectFilled(page);
      const { first, end } = page.drawn();
      expect(end - first).toBeLessThan(
        (page.size.height + 2 * OVERSCAN_PX) / ESTIMATE + 3,
      );
    }
  });

  it("keeps its items during a short scroll", () => {
    const page = setUp();
    page.show([testGroup("a", testRows(1000, "Yes."))]);
    page.scrollTo(10_000);
    const { first, end } = page.drawn();
    page.scrollTo(10_000 + (OVERSCAN_PX - MIN_OVERSCAN_PX) / 4);
    expect(page.drawn()).toMatchObject({ first, end });
  });

  it("never ends on the name of a video", () => {
    // The range grows by one row at a time, so one of these windows ends it on the second name.
    for (let height = 300; height < 300 + 3 * ESTIMATE; height += 8) {
      const page = setUp(() => ESTIMATE);
      page.resize(400, height);
      page.show([
        testGroup("a", testRows(28, "Yes.")),
        testGroup("b", testRows(300, "Yes."), "b.mp4"),
      ]);
      // The item 28 is the name, and the item 29 is the first row after it.
      expect(page.drawn().end, String(height)).not.toBe(29);
    }
  });

  it("draws all items of a short list", () => {
    const page = setUp(() => ESTIMATE);
    page.show([testGroup("a", testRows(3), "a.mp4")], true);
    expect(page.drawn()).toMatchObject({ first: 0, end: 5, top: 0 });
  });
});

describe("a scroll of the user", () => {
  it("does not move the visible rows when new rows above have other heights", () => {
    const page = setUp();
    page.show([testGroup("a", testRows(5000, "Yes."))]);
    page.scrollTo(80_000);
    page.setScrollTop.mockClear();
    for (let step = 0; step < 200; step += 1) {
      const before = page.places();
      page.wheelBy(-37);
      expectFilled(page);
      for (const item of page.visible()) {
        const old = before.get(item);
        if (old !== undefined) {
          expect(page.place(item)).toBe(old + 37);
        }
      }
    }
    // A write of the scroll position does not stop the momentum, and works against the scroll.
    expect(page.setScrollTop).not.toHaveBeenCalled();
  });

  it("corrects the scroll position when the user stopped, and moves no row", () => {
    const page = setUp();
    page.show([testGroup("a", testRows(5000, "Yes."))]);
    page.scrollTo(80_000);
    page.settle();
    for (let step = 0; step < 40; step += 1) {
      page.wheelBy(-100);
    }
    const [item] = page.visible();
    const place = page.place(item);
    const before = page.scrollTop();
    page.setScrollTop.mockClear();
    page.settle();
    expect(page.setScrollTop).toHaveBeenCalled();
    expect(page.scrollTop()).not.toBe(before);
    expect(page.place(item)).toBe(place);
  });

  it("reaches the first row with a wheel, and moves no row on the way", () => {
    const page = setUp();
    page.show([testGroup("a", testRows(5000, "Yes."))]);
    page.scrollTo(4_000);
    // The rows are higher than their estimates, so the position 0 comes before the first row.
    while (page.scrollTop() > 0) {
      const before = page.places();
      const distance = Math.min(90, page.scrollTop());
      page.wheelBy(-distance);
      // Most of the rows that were in view stay in view.
      expect(before.has(page.visible()[1])).toBe(true);
      for (const item of page.visible()) {
        const old = before.get(item);
        if (old !== undefined) {
          expect(page.place(item)).toBe(old + distance);
        }
      }
    }
    expect(page.drawn()).toMatchObject({ first: 0, top: 0 });
    expect(page.place(0)).toBe(0);
  });

  it("reaches the last item with a wheel", () => {
    const page = setUp();
    page.show([testGroup("a", testRows(5000, "Yes."))], true);
    page.scrollTo(150_000);
    for (let step = 0; step < 300; step += 1) {
      page.wheelBy(200);
    }
    expect(page.drawn().end).toBe(5001);
    expect((page.place(5000) ?? 0) + unevenHeight(5000)).toBe(page.size.height);
  });

  it("keeps its distance at an end when the cause is not known", () => {
    const page = setUp();
    page.show([testGroup("a", testRows(200, "Yes."))]);
    page.scrollTo(page.drawn().height - page.size.height - 250);
    page.settle();
    // The last rows are higher than their estimates, so this end is not the end of the list.
    const before = page.places();
    const [item] = page.visible();
    const from = page.scrollTop();
    page.scrollTo(1e9);
    expect(page.place(item)).toBe((before.get(item) ?? 0) - (page.scrollTop() - from));
  });

  it("keeps a movement whose event did not come before the scroll stopped", () => {
    const page = setUp();
    page.show([testGroup("a", testRows(5000, "Yes."))]);
    page.scrollTo(80_000);
    page.settle();
    for (let step = 0; step < 40; step += 1) {
      page.scrollTo(page.scrollTop() - 100);
    }
    const [, item] = page.visible();
    const place = page.place(item) ?? 0;
    page.moveElement(page.scrollTop() + 32);
    page.settle();
    expect(page.place(item)).toBe(place - 32);
    // The movement was a scroll, so the module waits for its end.
    expect(page.isSettling()).toBe(true);
    page.settle();
    expect(page.place(item)).toBe(place - 32);
  });

  it("does not take a position that the module set for a scroll", () => {
    const page = setUp();
    page.show([testGroup("a", testRows(100, "Yes."))]);
    page.reveal(50);
    page.viewport.scrolled();
    expect(page.isSettling()).toBe(false);
  });
});

describe("a drag of the scroll bar", () => {
  /** A list whose rows above the position 3,000 are higher than their estimates. */
  const setUpDrag = () => {
    const page = setUp();
    page.show([testGroup("a", testRows(5000, "Yes."))], true);
    return page;
  };

  it("shows the first row at the top", () => {
    const page = setUpDrag();
    page.drag(4_000, 400);
    expect(page.drawn().first).toBeGreaterThan(0);
    page.drag(0);
    expect(page.scrollTop()).toBe(0);
    expect(page.place(0)).toBe(0);
    page.settle();
    expect(page.scrollTop()).toBe(0);
    expect(page.place(0)).toBe(0);
  });

  it("shows the last item at the end", () => {
    const page = setUpDrag();
    page.drag(1e9);
    page.settle();
    expect((page.place(5000) ?? 0) + unevenHeight(5000)).toBe(page.size.height);
  });

  it("shows the first row also right after a wheel, and after the user held it still", () => {
    const page = setUpDrag();
    page.scrollTo(4_000);
    page.wheelBy(100);
    expect(page.isSettling()).toBe(true);
    page.drag(3_000, 2_000, 1_000);
    page.settle();
    // The same press goes on.
    page.scrollTo(400);
    page.scrollTo(0);
    expect(page.scrollTop()).toBe(0);
    expect(page.place(0)).toBe(0);
  });

  it("is over with the next wheel, press or key", () => {
    for (const end of [
      (page: FakeDocument) => page.viewport.wheeled(),
      (page: FakeDocument) => page.viewport.pressed(false),
      (page: FakeDocument) => page.reveal(100),
    ]) {
      const page = setUpDrag();
      page.drag(4_000);
      end(page);
      page.scrollTo(4_000);
      page.settle();
      page.scrollTo(1_500);
      page.scrollTo(0);
      // The rows above the position 0 come into reach, and no row moved away.
      expect(page.scrollTop()).toBeGreaterThan(0);
    }
  });

  it("does not take the bounce of a web view for an end", () => {
    const page = setUpDrag();
    page.drag(500);
    page.settle();
    page.drag(300);
    page.setScrollTop.mockClear();
    page.settle();
    page.setScrollTop.mockClear();
    page.moveElement(-20);
    page.viewport.scrolled();
    page.draw();
    expect(page.setScrollTop).not.toHaveBeenCalled();
  });
});

describe("the passes of one change", () => {
  // The estimate of these rows is 1,792 pixels high, and the page gives them one line.
  const invisible = "A" + "\u200b".repeat(999);
  const setUpLowRows = () => {
    const page = setUp(() => ESTIMATE);
    page.resize(280, 2_000);
    page.show([
      testGroup("a", testRows(200, "Yes.")),
      testGroup("b", testRows(5_000, invisible)),
    ]);
    return page;
  };

  it("are few when the estimates are much too high", () => {
    for (const change of [
      (page: FakeDocument) => page.drag(1e9),
      (page: FakeDocument) => page.scrollTo(1e9),
      (page: FakeDocument) => page.reveal(5_199),
      (page: FakeDocument) => page.reveal(2_500),
    ]) {
      const page = setUpLowRows();
      change(page);
      expect(page.passes()).toBeLessThan(13);
      const items = page.drawn().end - page.drawn().first;
      expect(items).toBeLessThan(500);
      page.show([testGroup("b", testRows(5_000, invisible))]);
      expect(page.passes()).toBeLessThan(13);
      page.resize(281, 2_000);
      expect(page.passes()).toBeLessThan(13);
    }
  });

  it("still reach the goal", () => {
    const page = setUpLowRows();
    page.drag(1e9);
    expect((page.place(5_199) ?? 0) + ESTIMATE).toBe(page.size.height);
    page.reveal(2_500);
    expect(isInView(page, 2_500)).toBe(true);
    expectFilled(page);
  });

  it("are two for a usual change", () => {
    const page = setUp();
    page.show([testGroup("a", testRows(5000, "Yes."))]);
    page.reveal(4000);
    expect(page.passes()).toBe(2);
  });
});

describe("a new size", () => {
  /** Scrolls 5 pixels into the row 30, whose height is 20 pixels more than its estimate. */
  const scrollIntoRow30 = () => {
    const page = setUp((item) => (item === 30 ? ESTIMATE + 20 : ESTIMATE));
    page.show([testGroup("a", testRows(300, "Yes."))]);
    // The first step measures the row 30 below the visible part.
    page.scrollTo(500);
    page.scrollTo(30 * ESTIMATE + 5);
    page.settle();
    expect(page.place(31)).toBe(ESTIMATE + 20 - 5);
    return page;
  };

  it("moves no row when the width changes by one pixel and no text wraps again", () => {
    const page = scrollIntoRow30();
    const before = page.places();
    page.resize(401, 300);
    for (const item of page.visible()) {
      expect(page.place(item)).toBe(before.get(item));
    }
  });

  it("moves no row when the same list comes again", () => {
    const page = scrollIntoRow30();
    const before = page.places();
    page.show([testGroup("a", testRows(300, "Yes."))]);
    for (const item of page.visible()) {
      expect(page.place(item)).toBe(before.get(item));
    }
  });

  it("moves no row at the end of the list, where the last rows are higher than estimated", () => {
    const page = setUp((item) => (item >= 297 ? ESTIMATE + 60 : ESTIMATE));
    page.show([testGroup("a", testRows(300, "Yes."))]);
    page.reveal(299);
    const before = page.places();
    expect(page.place(299)).toBe(page.size.height - ESTIMATE - 60);
    page.resize(401, 300);
    for (const item of page.visible()) {
      expect(page.place(item)).toBe(before.get(item));
    }
    page.show([testGroup("a", testRows(300, "Yes."))]);
    expect(page.place(299)).toBe(before.get(299));
  });

  it("keeps a row that fills the window and is higher than its estimate", () => {
    // The text has an estimate of 47 lines, and the page gives it more.
    const rows = testRows(300, "Yes.");
    rows[30] = testRow(60_000, "\n".repeat(46));
    const page = setUp((item) => (item === 30 ? 1_832 : ESTIMATE));
    page.resize(265, 240);
    page.show([testGroup("a", rows)]);
    page.reveal(30);
    page.scrollTo(page.scrollTop() + 1_582);
    page.settle();
    expect(page.visible()).toEqual([30]);
    page.show([testGroup("a", rows)]);
    expect(page.place(30)).toBe(-1_582);
    page.resize(266, 240);
    expect(page.place(30)).toBe(-1_582);
  });

  it("measures again for a key when two rows changed by opposite amounts", () => {
    // The block keeps its height, so no event tells it.
    const page = setUp(() => ESTIMATE);
    page.show([testGroup("a", testRows(300, "Yes."))]);
    expect(page.viewport.rowsInView()).toEqual({ first: 0, last: 8 });
    page.measured.heightOf = (item) =>
      item === 2 ? ESTIMATE + 20 : item === 12 ? ESTIMATE - 20 : ESTIMATE;
    page.reveal(8);
    expect(page.place(8)).toBe(page.size.height - ESTIMATE);
    page.reveal(0);
    expect(page.viewport.rowsInView()).toEqual({ first: 0, last: 7 });
    page.measured.heightOf = () => ESTIMATE;
    expect(page.viewport.rowsInView()).toEqual({ first: 0, last: 8 });
  });

  it("keeps the first visible row at its place when the texts wrap in another way", () => {
    const page = setUp();
    page.show([testGroup("a", testRows(1000, "Yes."))]);
    page.scrollTo(20_000);
    page.settle();
    const item = page.visible()[1];
    const place = page.place(item);
    page.measured.heightOf = (other) => unevenHeight(other) + 40;
    page.resize(280, 240);
    expect(page.place(item)).toBe(place);
    expectFilled(page);
  });

  it("draws the items at the scroll event that comes before the report of the size", () => {
    const page = setUp();
    page.show([testGroup("a", testRows(1000, "Yes."))]);
    page.size.height = 3000;
    page.scrollTo(100);
    expectFilled(page);
  });

  it("keeps a place that waits for the commit when another size comes before it", () => {
    const page = setUp(() => ESTIMATE);
    page.show([testGroup("a", testRows(1000, "Yes."))]);
    page.scrollTo(9000);
    page.settle();
    const [first] = page.visible();
    const place = page.place(first);
    // The rows above the visible part get other heights, for example after a font loaded.
    page.measured.heightOf = (item) => (item < first ? ESTIMATE + 8 : ESTIMATE);
    page.viewport.resized();
    page.size.height += 100;
    page.viewport.resized();
    page.draw();
    expect(page.place(first)).toBe(place);
  });

  it("draws more items in a higher window", () => {
    const page = setUp();
    page.show([testGroup("a", testRows(1000, "Yes."))]);
    page.resize(400, 2000);
    expectFilled(page);
  });
});

describe("a new list", () => {
  /** The rows of the clip a. */
  const rows = testRows(300, "Yes.");

  it("keeps the rows at their place when a clip comes before them", () => {
    const page = setUp(() => ESTIMATE);
    page.show([testGroup("a", rows)]);
    page.scrollTo(3_210);
    const item = page.visible()[1];
    const place = page.place(item);
    page.show([testGroup("z", testRows(500, "Yes.")), testGroup("a", rows)]);
    expect(page.place(500 + item)).toBe(place);
  });

  it("uses the next row that stays when the first visible cue goes away", () => {
    const page = setUp(() => ESTIMATE);
    page.show([testGroup("a", rows)]);
    page.scrollTo(3_210);
    const item = page.visible()[1];
    const next = page.place(item + 1);
    page.show([
      testGroup(
        "a",
        rows.filter((_, row) => row !== item),
      ),
    ]);
    expect(page.place(item)).toBe(next);
  });

  it("stays near the time when all cues are new", () => {
    const page = setUp(() => ESTIMATE);
    page.show([testGroup("a", rows)]);
    page.scrollTo(3_210);
    const item = page.visible()[1];
    const place = page.place(item);
    page.show([
      testGroup(
        "a",
        rows.map(({ startMs }) => testRow(startMs + 150, "Yes.")),
      ),
    ]);
    expect(page.place(item)).toBe(place);
  });

  it("starts from the position of the element when its scroll event did not come yet", () => {
    const changes: [change: (page: FakeDocument) => void, scrollTop: number][] = [
      [(page) => page.show([testGroup("a", rows)]), 3_328],
      [(page) => page.resize(401, 300), 3_328],
      // The row 101 was in view before the element moved.
      [(page) => page.reveal(101), 101 * ESTIMATE],
    ];
    for (const [change, scrollTop] of changes) {
      const page = setUp(() => ESTIMATE);
      page.show([testGroup("a", rows)]);
      page.scrollTo(3_200);
      page.settle();
      page.moveElement(3_328);
      change(page);
      expect(page.scrollTop()).toBe(scrollTop);
      page.viewport.scrolled();
      page.draw();
      expect(page.scrollTop()).toBe(scrollTop);
    }
  });

  it("shows a new name above the first row when the list is at its top", () => {
    const page = setUp(() => ESTIMATE);
    page.show([testGroup("a", rows)]);
    page.show([testGroup("a", rows, "a.mp4")]);
    expect(page.scrollTop()).toBe(0);
    expect(page.place(0)).toBe(0);
  });

  it("starts at the top after a list with no row", () => {
    const page = setUp(() => ESTIMATE);
    page.show([testGroup("a", rows)]);
    page.scrollTo(3_210);
    page.show([]);
    expect(page.viewport.rowsInView()).toBeNull();
    page.show([testGroup("a", rows)]);
    expect(page.scrollTop()).toBe(0);
  });
});

describe("reveal", () => {
  it("shows a far row completely when the estimates are wrong", () => {
    const page = setUp();
    page.show([testGroup("a", testRows(5000, "Yes."))]);
    for (const row of [4000, 100, 2500, 2501, 2499]) {
      page.reveal(row);
      expect(isInView(page, row), String(row)).toBe(true);
      expectFilled(page);
    }
  });

  it("does not scroll to a row that is in view", () => {
    const page = setUp();
    page.show([testGroup("a", testRows(100, "Yes."))]);
    page.setScrollTop.mockClear();
    page.reveal(2);
    expect(page.setScrollTop).not.toHaveBeenCalled();
  });

  it("scrolls by the smallest distance for the next row", () => {
    const page = setUp(() => ESTIMATE);
    page.show([testGroup("a", testRows(100, "Yes."))]);
    page.reveal(9);
    expect(page.scrollTop()).toBe(10 * ESTIMATE - page.size.height);
    page.reveal(0);
    expect(page.scrollTop()).toBe(0);
  });

  it("shows the name with the first row, and the line at the end with the last row", () => {
    const page = setUp();
    page.show([testGroup("a", testRows(500, "Yes."), "a.mp4")], true);
    page.reveal(499);
    expect(isInView(page, 501)).toBe(true);
    expect(isInView(page, 500)).toBe(true);
    page.reveal(0);
    expect(page.scrollTop()).toBe(0);
    expect(isInView(page, 0)).toBe(true);
  });

  it("shows the start of a row that is higher than the window", () => {
    const page = setUp((item) => (item === 40 ? 900 : ESTIMATE));
    page.show([testGroup("a", testRows(100, "Yes."))]);
    page.reveal(40);
    expect(page.place(40)).toBe(0);
  });
});

describe("revealPart", () => {
  const HIGH = 900;
  /** A page whose row 40 is three times as high as the window. */
  const setUpHighRow = (rows = 100) => {
    const page = setUp((item) => (item === 40 ? HIGH : ESTIMATE));
    page.show([testGroup("a", testRows(rows, "Yes."))]);
    return {
      ...page,
      revealPart: (start: number, end: number) => {
        page.viewport.revealPart(40, start, end);
        page.draw();
      },
    };
  };

  it("shows a part of a row that is higher than the window by the smallest distance", () => {
    const page = setUpHighRow();
    page.reveal(40);
    expect(page.place(40)).toBe(0);
    page.revealPart(500, 532);
    expect(page.place(40)).toBe(300 - 532);
    // This part is in view now.
    page.setScrollTop.mockClear();
    page.revealPart(400, 432);
    expect(page.setScrollTop).not.toHaveBeenCalled();
    page.revealPart(100, 132);
    expect(page.place(40)).toBe(-100);
  });

  it("finds the part from a far place, and in a row that grew since the last pass", () => {
    const page = setUpHighRow();
    page.revealPart(HIGH - 32, HIGH);
    // The estimates of the way there decide at which edge the part is.
    const place = page.place(40) ?? NaN;
    expect(place + HIGH - 32).toBeGreaterThanOrEqual(0);
    expect(place + HIGH).toBeLessThanOrEqual(300);
    page.revealPart(0, 32);
    page.revealPart(HIGH - 32, HIGH);
    expect(page.place(40)).toBe(300 - HIGH);
    // The user typed a line, and the document already has its height.
    page.measured.heightOf = (item) => (item === 40 ? HIGH + 20 : ESTIMATE);
    page.revealPart(HIGH - 12, HIGH + 20);
    expect(page.place(40)).toBe(300 - HIGH - 20);
  });

  it("publishes no view without the row, also when the row lost its height", () => {
    const page = setUpHighRow(1000);
    page.reveal(40);
    // The user typed 1000 lines.
    page.measured.heightOf = (item) => (item === 40 ? 20_000 : ESTIMATE);
    page.revealPart(19_968, 20_000);
    const publications: (readonly [number, number])[] = [];
    page.viewport.subscribe(() => {
      const { first, end } = page.viewport.getView();
      publications.push([first, end]);
    });
    // The user removed the text. At the old scroll position, the row would be out of the document.
    page.measured.heightOf = () => ESTIMATE;
    page.revealPart(0, 32);
    expect(publications).not.toEqual([]);
    expect(publications.filter(([first, end]) => first > 40 || end <= 40)).toEqual([]);
    expect(page.place(40)).toBe(0);
  });
});

describe("a key while the user scrolls", () => {
  /** Scrolls down with the wheel, and presses Home while the momentum still runs. */
  const pressHomeInMomentum = () => {
    const page = setUp();
    page.show([testGroup("a", testRows(5000, "Yes."), "a.mp4")]);
    page.scrollTo(20_000);
    page.settle();
    page.wheelBy(100);
    page.reveal(0);
    expect(page.place(0)).toBe(0);
    page.wheelBy(80);
    page.wheelBy(40);
    expect(page.scrollTop()).toBe(120);
    return page;
  };

  it("shows the row again when the scroll stops, and only one time", () => {
    const page = pressHomeInMomentum();
    page.settle();
    expect(page.scrollTop()).toBe(0);
    expect(page.isSettling()).toBe(false);
    page.wheelBy(500);
    page.settle();
    expect(page.scrollTop()).toBe(500);
  });

  it("shows the row of the last key", () => {
    const page = pressHomeInMomentum();
    page.reveal(4999);
    page.wheelBy(-300);
    page.settle();
    expect(isInView(page, 5000)).toBe(true);
  });

  it("does not show the row again after a click", () => {
    const page = pressHomeInMomentum();
    page.viewport.pressed(false);
    page.settle();
    expect(page.scrollTop()).toBe(120);
  });

  it("does not show the row again after a new list", () => {
    const page = pressHomeInMomentum();
    page.show([testGroup("a", testRows(5000, "Yes."), "a.mp4")]);
    page.settle();
    expect(page.scrollTop()).toBe(120);
  });

  it.each([
    ["the row", 0],
    ["another row", 100],
  ])("does not show the row again after a scroll to a part of %s", (_, row) => {
    const page = pressHomeInMomentum();
    expect(page.viewport.revealPart(row, 0, ESTIMATE)).toBe(true);
    page.draw();
    // This scroll is the end of the one of the user.
    expect(page.isSettling()).toBe(false);
    expect(page.viewport.isScrolling()).toBe(false);
    expect(page.viewport.isMovedByUser()).toBe(false);
    // The name of the video is the first item.
    const place = page.place(row + 1) ?? NaN;
    expect(place).toBeGreaterThanOrEqual(0);
    expect(place + ESTIMATE).toBeLessThanOrEqual(300);
    // The momentum goes on.
    const top = page.scrollTop();
    page.wheelBy(200);
    page.settle();
    expect(page.scrollTop()).toBe(top + 200);
  });

  it("does not show the row again when a part of another row is in view", () => {
    const page = pressHomeInMomentum();
    expect(page.viewport.revealPart(5, 0, ESTIMATE)).toBe(false);
    page.settle();
    expect(page.scrollTop()).toBe(120);
  });

  it("shows the row again when a part of it was in view", () => {
    const page = setUp();
    page.show([testGroup("a", testRows(5000, "Yes."))]);
    page.scrollTo(20_000);
    page.reveal(0);
    expect(page.viewport.revealPart(0, 0, ESTIMATE)).toBe(false);
    expect(page.isSettling()).toBe(true);
    page.wheelBy(200);
    page.settle();
    expect(page.place(0)).toBe(0);
  });

  it("keeps a part in view at the end of the scroll when the row is higher than the window", () => {
    const page = setUp((item) => (item === 40 ? 900 : ESTIMATE));
    page.show([testGroup("a", testRows(100, "Yes."))]);
    page.scrollTo(2000);
    page.reveal(40);
    expect(page.isSettling()).toBe(true);
    page.viewport.revealPart(40, 868, 900);
    page.draw();
    page.settle();
    expect(page.place(40)).toBe(300 - 900);
  });

  it("does not bring a row back when the list was at rest", () => {
    const page = setUp();
    page.show([testGroup("a", testRows(5000, "Yes."))]);
    page.reveal(100);
    page.wheelBy(2_000);
    const top = page.place(page.visible()[0]);
    page.settle();
    expect(page.place(page.visible()[0])).toBe(top);
    expect(isInView(page, 100)).toBe(false);
  });
});

describe("showAtQuarter", () => {
  it("puts a far row at a quarter of the height when the estimates are wrong", () => {
    const page = setUp();
    page.show([testGroup("a", testRows(5000, "Yes."))]);
    for (const row of [4000, 100, 101, 2500]) {
      page.viewport.showAtQuarter(row);
      page.draw();
      expect(page.place(row), String(row)).toBe(75);
      expectFilled(page);
    }
  });

  it("uses a whole number of pixels, and the height of the window that the list has now", () => {
    const page = setUp();
    page.show([testGroup("a", testRows(5000, "Yes."))]);
    page.resize(400, 303);
    page.viewport.showAtQuarter(300);
    // The goal waits for the commit, and the window gets its new size before that.
    page.resize(400, 402);
    expect(page.place(300)).toBe(100);
  });

  it("stops at the two ends of the list", () => {
    const page = setUp();
    page.show([testGroup("a", testRows(5000, "Yes."), "a.mp4")]);
    page.viewport.showAtQuarter(4999);
    page.draw();
    expect((page.place(5000) ?? 0) + unevenHeight(5000)).toBe(page.size.height);
    page.viewport.showAtQuarter(0);
    page.draw();
    expect(page.scrollTop()).toBe(0);
  });

  it("goes to the row before the list is on the page", () => {
    const page = setUp();
    page.detach();
    page.viewport.setModel(modelOf([testGroup("a", testRows(5000, "Yes."))]));
    page.viewport.showAtQuarter(200);
    page.attach();
    expect(page.place(200)).toBe(75);
  });

  it("wins over the row of a key that waits for the end of a scroll", () => {
    const page = setUp();
    page.show([testGroup("a", testRows(5000, "Yes."))]);
    page.wheelBy(100);
    page.reveal(4000);
    page.viewport.showAtQuarter(100);
    page.draw();
    page.settle();
    expect(page.place(100)).toBe(75);
  });
});

describe("rowView", () => {
  it("tells whether a row is completely, partly or not in view", () => {
    const page = setUp(() => ESTIMATE);
    page.show([testGroup("a", testRows(100, "Yes."))]);
    const views = (...rows: number[]) => rows.map((row) => page.viewport.rowView(row));
    // The rows 0 to 8 fit in 300 pixels, and the row 9 shows 12 pixels.
    expect(views(0, 8, 9, 10)).toEqual(["all", "all", "part", "none"]);
    page.scrollTo(ESTIMATE + 1);
    expect(views(0, 1, 2, 9, 10, 11)).toEqual([
      "none",
      "part",
      "all",
      "all",
      "part",
      "none",
    ]);
    page.scrollTo(ESTIMATE);
    expect(views(0, 1)).toEqual(["none", "all"]);
  });

  it("is a part for a row that fills the window", () => {
    const page = setUp(() => 1000);
    page.show([testGroup("a", testRows(100, "Yes."))]);
    page.scrollTo(300);
    expect(page.viewport.rowView(0)).toBe("part");
    expect(page.viewport.rowView(1)).toBe("none");
  });

  it("takes a movement whose event did not come, and shows the items of that place", () => {
    const page = setUp();
    page.show([testGroup("a", testRows(5000, "Yes."))]);
    page.moveElement(80_000);
    expect(page.viewport.rowView(0)).toBe("none");
    page.draw();
    expectFilled(page);
  });

  it("keeps the end of a drag whose event did not come", () => {
    const page = setUp();
    page.show([testGroup("a", testRows(5000, "Yes."))]);
    page.drag(4_000);
    page.moveElement(page.drawn().height - page.size.height);
    page.viewport.rowView(0);
    page.draw();
    page.viewport.scrolled();
    page.draw();
    expect((page.place(4999) ?? 0) + unevenHeight(4999)).toBe(page.size.height);
  });
});

describe("the report of a scroll of the user", () => {
  const setUpWatch = () => {
    const page = setUp();
    const events: string[] = [];
    page.show([testGroup("a", testRows(5000, "Yes."))]);
    page.viewport.watch((event) => {
      if (event !== "measured") {
        // The place of the scroll counts already when the report comes.
        events.push(`${event} ${page.viewport.rowView(0)}`);
      }
    });
    return { page, events };
  };

  it("comes for each movement, and one time at its end", () => {
    const { page, events } = setUpWatch();
    expect(page.viewport.isScrolling()).toBe(false);
    page.wheelBy(10);
    page.wheelBy(500);
    expect(page.viewport.isScrolling()).toBe(true);
    page.viewport.scrolled();
    expect(events).toEqual(["moved part", "moved none"]);
    page.settle();
    expect(page.viewport.isScrolling()).toBe(false);
    expect(events).toEqual(["moved part", "moved none", "stopped none"]);
  });

  it("says who moved the list last: the user, or a new size or a new list", () => {
    const { page } = setUpWatch();
    const { viewport, size } = page;
    expect(viewport.isMovedByUser()).toBe(false);
    page.wheelBy(500);
    expect(viewport.isMovedByUser()).toBe(true);
    // The items of a scroll report their size too, and the list keeps its own.
    page.resize(size.width, size.height);
    expect(viewport.isMovedByUser()).toBe(true);
    for (const change of [
      () => {
        page.resize(size.width, size.height + 1);
      },
      () => {
        page.resize(size.width - 1, size.height);
      },
      () => {
        page.show([testGroup("a", testRows(4000, "Yes."))]);
      },
      page.settle,
    ]) {
      change();
      expect(viewport.isMovedByUser()).toBe(false);
      page.wheelBy(10);
      expect(viewport.isMovedByUser()).toBe(true);
    }
    // The scroll event of a new size comes before the report of that size.
    size.height += 500;
    page.wheelBy(-10);
    expect(viewport.isScrolling()).toBe(true);
    expect(viewport.isMovedByUser()).toBe(false);
  });

  it("does not come for a move of the web view that a new size caused", () => {
    const { page, events } = setUpWatch();
    const { viewport, size } = page;
    // The scroll event comes before the report of the new size.
    size.height += 500;
    page.scrollTo(100);
    expect(events).toEqual([]);
    expect(viewport.isScrolling()).toBe(false);
    // The commit of a scroll of the user takes the next size, before the scroll event of that size.
    page.moveElement(9000);
    viewport.scrolled();
    size.height += 500;
    page.moveElement(8000);
    page.draw();
    viewport.scrolled();
    expect(events).toEqual(["moved none"]);
    expect(viewport.isMovedByUser()).toBe(false);
    // The next scroll is one of the user.
    page.wheelBy(10);
    expect(events).toHaveLength(2);
    expect(viewport.isMovedByUser()).toBe(true);
  });

  it("does not come for a scroll of the module", () => {
    const { page, events } = setUpWatch();
    page.reveal(400);
    page.viewport.scrolled();
    page.viewport.showAtQuarter(100);
    page.draw();
    page.viewport.scrolled();
    page.resize(300, 500);
    page.show([testGroup("a", testRows(400, "Yes."))]);
    page.viewport.scrolled();
    expect(events).toEqual([]);
  });

  it("does not end while a movement goes on without an event", () => {
    const { page, events } = setUpWatch();
    page.wheelBy(500);
    page.moveElement(600);
    page.settle();
    expect(events).toEqual(["moved none", "moved none"]);
    page.settle();
    expect(events[2]).toBe("stopped none");
  });

  it("ends after the row of a key shows again", () => {
    const { page, events } = setUpWatch();
    page.wheelBy(500);
    page.reveal(0);
    page.wheelBy(900);
    page.settle();
    expect(events).toEqual(["moved none", "moved none", "stopped all"]);
  });
});

describe("the report of the measured list", () => {
  /** Keeps the place of the row 20 at each report, and the answer of `isMeasured` then. */
  const setUpWatch = () => {
    const page = setUp();
    const reports: { place: number | undefined; isMeasured: boolean }[] = [];
    page.viewport.watch((event) => {
      if (event === "measured") {
        reports.push({ place: page.place(20), isMeasured: page.viewport.isMeasured() });
      }
    });
    return { page, reports };
  };

  it("comes one time after a change, when the rows have their last place", () => {
    const { page, reports } = setUpWatch();
    page.viewport.setModel(modelOf([testGroup("a", testRows(5000, "Yes."))]));
    expect(page.viewport.isMeasured()).toBe(false);
    expect(reports).toEqual([]);
    page.draw();
    expect(page.passes()).toBeGreaterThan(1);
    expect(page.viewport.isMeasured()).toBe(true);
    // The rows 0 to 19 are above the row 20.
    const place = Array.from({ length: 20 }, (_, item) => unevenHeight(item)).reduce(
      (sum, height) => sum + height,
      0,
    );
    expect(reports).toEqual([{ place, isMeasured: true }]);

    page.viewport.showAtQuarter(20);
    expect(page.viewport.isMeasured()).toBe(false);
    page.draw();
    expect(reports.slice(1)).toEqual([{ place: 75, isMeasured: true }]);
  });

  it("comes after a new width, and not for a detached list", () => {
    const { page, reports } = setUpWatch();
    page.show([testGroup("a", testRows(50, "Yes."))]);
    reports.length = 0;
    page.resize(300, 300);
    expect(reports).toHaveLength(1);

    page.detach();
    expect(page.viewport.isMeasured()).toBe(false);
    page.show([testGroup("a", testRows(60, "Yes."))]);
    expect(reports).toHaveLength(1);
    expect(page.viewport.isMeasured()).toBe(false);
    page.attach();
    expect(reports).toHaveLength(2);
    expect(page.viewport.isMeasured()).toBe(true);
  });

  it("comes for an empty list", () => {
    const { page, reports } = setUpWatch();
    page.show([]);
    expect(reports).toHaveLength(1);
  });
});

describe("rowsInView", () => {
  it("gives the rows that are completely in view", () => {
    const page = setUp(() => ESTIMATE);
    page.show([testGroup("a", testRows(100, "Yes."), "a.mp4")]);
    // The item 0 is the name. The items 0 to 8 fit in 300 pixels.
    expect(page.viewport.rowsInView()).toEqual({ first: 0, last: 7 });
    page.scrollTo(ESTIMATE * 10 + 5);
    expect(page.viewport.rowsInView()).toEqual({ first: 10, last: 17 });
  });

  it("gives the row that fills the window", () => {
    const page = setUp(() => 1000);
    page.show([testGroup("a", testRows(100, "Yes."))]);
    page.scrollTo(300);
    expect(page.viewport.rowsInView()).toEqual({ first: 0, last: 0 });
  });
});

describe("a scroll position with a fraction, as on Windows at a scale of 125 %", () => {
  it("counts a row that an edge cuts by less than one pixel as completely in view", () => {
    const page = setUp(() => ESTIMATE);
    page.show([testGroup("a", testRows(100, "Yes."))]);
    page.scrollTo(ESTIMATE * 10 + 0.4);
    expect(page.viewport.rowView(9)).toBe("none");
    expect(page.viewport.rowView(10)).toBe("all");
    expect(page.viewport.rowsInView()?.first).toBe(10);
    page.scrollTo(ESTIMATE * 10 + 1);
    expect(page.viewport.rowView(10)).toBe("part");
    expect(page.viewport.rowsInView()?.first).toBe(11);
  });

  it("counts the last row at the end of the list as completely in view", () => {
    const page = setUp(() => ESTIMATE);
    page.show([testGroup("a", testRows(100, "Yes."))]);
    // The visible part is 300.4 pixels high, and the element gives 300.
    page.scrollTo(100 * ESTIMATE - page.size.height - 0.4);
    expect(page.viewport.rowView(99)).toBe("all");
    expect(page.viewport.rowsInView()?.last).toBe(99);
    page.scrollTo(100 * ESTIMATE - page.size.height - 1);
    expect(page.viewport.rowView(99)).toBe("part");
    expect(page.viewport.rowsInView()?.last).toBe(98);
  });
});

describe("rows with other heights since the last pass", () => {
  it("starts a key from the rows that the user sees, and moves none of them", () => {
    const page = setUp(() => ESTIMATE);
    page.show([testGroup("a", testRows(5000, "Yes."))]);
    // Row 100 starts 10 pixels above the visible part.
    page.scrollTo(100 * ESTIMATE + 10);
    page.settle();
    // Another font gives row 95 a line more and row 110 a line less, so row 100 moves down by 20.
    page.measured.heightOf = (item) =>
      ESTIMATE + (item === 95 ? 20 : item === 110 ? -20 : 0);
    expect(page.place(100)).toBe(10);
    expect(page.viewport.rowsInView()?.first).toBe(100);
    page.draw();
    expect(page.place(100)).toBe(10);
  });
});

describe("the elements", () => {
  it("stops the timer with the elements", () => {
    const page = setUp();
    page.show([testGroup("a", testRows(100, "Yes."))]);
    page.scrollTo(500);
    expect(page.isSettling()).toBe(true);
    page.detach();
    expect(page.isSettling()).toBe(false);
  });

  it("does nothing with no elements", () => {
    const viewport = createSubtitleListViewport();
    const listener = vi.fn();
    viewport.subscribe(listener);
    viewport.scrolled();
    viewport.resized();
    viewport.committed(viewport.getView());
    expect(listener).not.toHaveBeenCalled();
  });
});
