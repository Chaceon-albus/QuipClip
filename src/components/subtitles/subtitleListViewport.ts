/**
 * The scroll view of the subtitle list: which items are in the document, and where they are.
 *
 * The document holds one block with the items near the visible part, inside an element with the
 * height of the complete list. The items follow each other in the block in the normal way, so a
 * wrong estimate of a height (`subtitleItemLayout.ts`) never makes two rows overlap. It can only
 * move the block.
 *
 * # The commits
 *
 * `getView` gives what the component draws. After each commit, and before the paint, the component
 * calls `committed`: this module then sets the scroll position that waits, measures the items in
 * the document, and publishes a new view when a height changed. So the user sees no step between.
 *
 * A pass is one such view and its measurement. An estimate that is much too high gives a view with
 * too few items, and the next pass then needs more of them. So after a pass that found a new
 * height, a pass that must choose items again takes them from a range that is two times higher. The
 * estimate of a text has a limit, because the text has one, so a change needs about ten passes at
 * most. React permits 50.
 *
 * # The rows that the user reads do not move
 *
 * When the user scrolls up, new items come into the document above the visible part. Their measured
 * heights differ from the estimates, and all items after them get a new place. A new scroll position
 * at that moment works against the scroll of the user: its momentum runs outside the page, and
 * WebKit on macOS keeps the momentum across a write of the position. So the block keeps its place
 * instead: `shift` is the distance between the place of an item in the layout and its place in the
 * document. The shift goes away when the user stopped for `SETTLE_MS`, when the first item is in the
 * document, or when the scroll position reaches 0 before the first item does: the scroll position
 * and the block then move by the same distance in one commit.
 *
 * # The goals
 *
 * A change that is not a scroll of the user sets the scroll position at once. A new width and a new
 * list keep the first visible row at its place, a key shows a row, and the following of the current
 * subtitle puts a row at a quarter of the height (`subtitleFollow.ts`). The heights around that
 * place can still be estimates then. So the module keeps a goal, which computes the position from
 * the layout, and uses it again after each pass until no height changes. The element limits a
 * position to the height of its content, and the goal also corrects a limit that came from an
 * estimate.
 *
 * A drag of the scroll bar goes to a place, and each other scroll goes by a distance. So a drag to
 * an end of the scroll bar has the first or the last item as its goal, and each other scroll only
 * keeps the rows at their place. A drag starts with a press on the scroll bar (`pressed`), and a
 * click beside its thumb is the same to this module. A drag does not end after a time, because the
 * user can hold the scroll bar still. It does not end with the release of the pointer, because the
 * last scroll event can come after that. It is over with the next wheel, the next press on a row, or
 * the next key that scrolls. When a web view does not report the press, a drag is a scroll like each
 * other one.
 *
 * The momentum of a scroll can move the list away from the row of a key. The module then shows that
 * row one more time when the scroll stops.
 *
 * # The fractions of a pixel
 *
 * WebKit on macOS gives the scroll position in whole pixels. WebView2 on Windows can give a
 * fraction when the scale of the display is not a whole number, such as 125 %. The height of the
 * visible part is rounded to a whole number, so it can then be less than the real height. A row at
 * an edge of the visible part seems to be cut by less than one pixel in these cases. The module
 * counts such a row as completely in view (`ROUNDING_PX`).
 *
 * # The limits
 *
 * A web view gives an element at most about 33.5 million pixels. A list of 100,000 rows reaches
 * that only with more than 15 lines in each row, on average. The rows after that height would be
 * out of reach. The module does not handle that list.
 *
 * The module has no React or DOM dependency. The component gives it the document as a port.
 */

import {
  createSubtitleItemLayout,
  type ItemHeight,
  type SubtitleItemLayout,
} from "./subtitleItemLayout";
import {
  EMPTY_SUBTITLE_LIST_MODEL,
  findNearSubtitle,
  findSameSubtitle,
  itemOfRow,
  itemsToShowWithRow,
  rowAtOrAfterItem,
  rowAtOrBeforeItem,
  subtitleListItemAt,
  type NumberRange,
  type SubtitleListModel,
} from "./subtitleListModel";

/**
 * The height of the items above and below the visible part when the module chooses new items. See the
 * module comment for the passes that need more.
 */
export const OVERSCAN_PX = 600;

/** The module chooses new items when less than this height is left above or below. */
export const MIN_OVERSCAN_PX = 200;

/** The time after the last scroll event after which the user has stopped, in milliseconds. */
export const SETTLE_MS = 150;

/** A row that passes an edge of the visible part by less than this is not cut there. */
const ROUNDING_PX = 1;

/** What the component draws. Each publication makes a new object. */
export interface SubtitleListView {
  readonly model: SubtitleListModel;
  /** The first item in the document. */
  readonly first: number;
  /** The number after the last item in the document. */
  readonly end: number;
  /** The place of the block in the scroll content, in pixels. */
  readonly top: number;
  /** The height of the scroll content, in pixels. */
  readonly height: number;
}

/** How much of a row is in the visible part. */
export type RowView = "all" | "part" | "none";

/**
 * What the one watcher hears: `moved` for each movement of the user, `stopped` when the user
 * stopped, and `measured` when the list is measured again (`isMeasured`).
 */
export type SubtitleListEvent = "moved" | "stopped" | "measured";

/** The elements of the list. The component implements it, and a test passes a fake. */
export interface SubtitleListPort {
  /** The size of the visible part, without a scroll bar that takes room. */
  readonly size: () => { readonly width: number; readonly height: number };
  readonly scrollTop: () => number;
  readonly setScrollTop: (top: number) => void;
  /** The number and the height of each item in the document. */
  readonly itemHeights: () => Iterable<ItemHeight>;
}

export interface SubtitleListViewport {
  readonly getView: () => SubtitleListView;
  readonly subscribe: (listener: () => void) => () => void;
  /** Connects the elements of the list, and returns the function that disconnects them. */
  readonly attach: (port: SubtitleListPort) => () => void;
  /** Reports that the document shows `view`. */
  readonly committed: (view: SubtitleListView) => void;
  /** Reports a new size of the list, or of the items in it. */
  readonly resized: () => void;
  /** Reports a scroll event. */
  readonly scrolled: () => void;
  /**
   * Reports a press of the pointer on the scroll bar (true) or on a row (false). A key that makes
   * the web view scroll is the same as a press on a row. The row of an earlier `reveal` does not
   * come back.
   */
  readonly pressed: (isOnScrollBar: boolean) => void;
  /** Reports a wheel or a trackpad. The momentum also gives these events. */
  readonly wheeled: () => void;
  /** Shows another list. The rows that the user reads stay at their place in the window. */
  readonly setModel: (model: SubtitleListModel) => void;
  /**
   * Scrolls as little as possible to show the row completely. While the user scrolls, it does so
   * one more time when the scroll stops.
   */
  readonly reveal: (row: number) => void;
  /**
   * Scrolls as little as possible to show a part of the row: from `start` to `end`, in pixels from the
   * top of the row. A field in a row that is higher than the visible part shows its cursor in this way.
   * It publishes one view at most, and that view has the row. After a text that got much shorter, a view
   * at the old scroll position could be without it. Returns true when the list scrolls.
   *
   * When the list scrolls, this ends a scroll of the user that runs: no `stopped` comes for it, and no row of
   * `reveal` shows again after it. The next scroll event of the user starts a new one. When the part is in
   * view already, that scroll goes on, and only another row than this one does not show again.
   */
  readonly revealPart: (row: number, start: number, end: number) => boolean;
  /** Scrolls so that the row starts at a quarter of the height of the visible part. */
  readonly showAtQuarter: (row: number) => void;
  /** How much of the row is in view. It can be wrong while the list is not measured. */
  readonly rowView: (row: number) => RowView;
  /**
   * True when the document shows the last view, and the items in it have their measured heights and
   * their last place. It is false after a change until the last pass of the change ends, and while
   * no element is attached.
   */
  readonly isMeasured: () => boolean;
  /** True from a scroll of the user until the user stopped for `SETTLE_MS`, or `revealPart` ended it. */
  readonly isScrolling: () => boolean;
  /**
   * True while the place of the list comes from a scroll of the user. It ends with the scroll, and also with
   * a new size of the list and with a new list. The next scroll event of the user starts it again.
   */
  readonly isMovedByUser: () => boolean;
  /** Sets the one watcher. A scroll of this module gives no `moved` and no `stopped`. */
  readonly watch: (watcher: (event: SubtitleListEvent) => void) => void;
  /**
   * The rows that are completely in view. When none is, the first row that starts in view, or the
   * row that fills the visible part. Null for a list with no row.
   */
  readonly rowsInView: () => NumberRange | null;
}

/** The place of the visible part that a change asks for. */
interface Goal {
  /** The item that decides the place. It stays in the document until its height is measured. */
  readonly item: number;
  /** Computes the place of the layout for the top edge of the visible part. */
  readonly top: () => number;
}

/** Starts a timer, and returns the function that stops it. */
export type ScheduleTimer = (callback: () => void, delayMs: number) => () => void;

/** The timer of the page. */
export const defaultSchedule: ScheduleTimer = (callback, delayMs) => {
  const handle = globalThis.setTimeout(callback, delayMs);
  return () => {
    globalThis.clearTimeout(handle);
  };
};

/** Creates the scroll view of an empty list. */
export function createSubtitleListViewport(
  schedule: ScheduleTimer = defaultSchedule,
): SubtitleListViewport {
  const listeners = new Set<() => void>();
  let report: (event: SubtitleListEvent) => void = () => undefined;
  let port: SubtitleListPort | null = null;
  let model = EMPTY_SUBTITLE_LIST_MODEL;
  let width = 0;
  let height = 0;
  let layout: SubtitleItemLayout = createSubtitleItemLayout(model, width);

  /** The scroll position of the element, or the one that waits for the next commit. */
  let scrollTop = 0;
  /** True while `scrollTop` waits for the next commit. */
  let scrollWaits = false;
  /** See the module comment. */
  let shift = 0;
  /** The goal until the items around it have their measured heights, or null. */
  let goal: Goal | null = null;
  /** The height above and below the visible part for the next choice of items. */
  let overscan = OVERSCAN_PX;
  /** Stops the timer that runs while the user scrolls, or null. */
  let stopSettling: (() => void) | null = null;
  /** See `isMovedByUser`. */
  let isMovedByUser = false;
  /** True from a press on the scroll bar until another way to scroll takes over. */
  let isDragging = false;
  /** The row that a key moved to while the user scrolled, until the scroll stops. */
  let rowAfterScroll: number | null = null;

  let view: SubtitleListView = { model, first: 0, end: 0, top: 0, height: 0 };
  /** The view in the document, or null. */
  let shown: SubtitleListView | null = null;

  /** The place in the layout at the top edge of the visible part. */
  const position = (): number => scrollTop - shift;

  /** Moves the visible part to the place `top` of the layout with the next commit. */
  const moveTo = (top: number): void => {
    scrollTop = Math.max(0, top);
    shift = 0;
    scrollWaits = true;
  };

  /** Moves the visible part to the place of `next`, now and after each pass. */
  const aim = (next: Goal): void => {
    goal = next;
    moveTo(next.top());
  };

  /** Moves the scroll position and the block together when the shift must go away. */
  const settleShift = (): void => {
    if (shift !== 0 && (stopSettling === null || view.first === 0 || scrollTop <= 0)) {
      moveTo(position());
    }
  };

  /** Publishes the items around the visible part, when they or their place changed. */
  const publish = (): void => {
    const top = position();
    const bottom = top + height;
    let { first, end } = view;
    const enough =
      view.model === model &&
      (first === 0 || layout.top(first) <= top - MIN_OVERSCAN_PX) &&
      (end === model.itemCount || layout.top(end) >= bottom + MIN_OVERSCAN_PX);
    if (!enough) {
      first = Math.min(layout.itemAt(top - overscan), goal?.item ?? Infinity);
      const last = Math.max(layout.itemAt(bottom + overscan), goal?.item ?? 0);
      end = Math.min(model.itemCount, last + 1);
      if (end > 0 && subtitleListItemAt(model, end - 1).kind === "name") {
        // A group in the document must have a row, and a row always follows a name.
        end += 1;
      }
    }
    const next: SubtitleListView = {
      model,
      first,
      end,
      top: layout.top(first) + shift,
      height: layout.total() + shift,
    };
    if (
      !scrollWaits &&
      next.model === view.model &&
      next.first === view.first &&
      next.end === view.end &&
      next.top === view.top &&
      next.height === view.height
    ) {
      return;
    }
    view = next;
    for (const listener of [...listeners]) {
      listener();
    }
  };

  /**
   * The item whose place must not change: the first one that starts in the visible part, or the one
   * that fills it. An item that starts above the edge can get another height, and its rest in the
   * visible part would then move the items after it.
   */
  const anchorItem = (): number => {
    const top = position();
    const item = layout.itemAt(top);
    return layout.top(item) <= top - ROUNDING_PX &&
      item + 1 < model.itemCount &&
      layout.top(item + 1) < top + height
      ? item + 1
      : item;
  };

  /** The goal that keeps the anchor at its place in the window. */
  const keepAnchor = (): Goal => {
    const item = anchorItem();
    const distance = layout.top(item) - position();
    return { item, top: () => layout.top(item) - distance };
  };

  /**
   * The place that shows the layout from `from` to `to` with the smallest move, or null when it shows.
   * A part that is higher than the visible part shows its start.
   */
  const placeToShow = (from: number, to: number): number | null => {
    const top = position();
    if (from < top || to - from > height) {
      return from === top ? null : from;
    }
    return to > top + height ? to - height : null;
  };

  /** The place that shows the row completely with the smallest move, or null when it shows. */
  const placeToReveal = (row: number): number | null => {
    const items = itemsToShowWithRow(model, row);
    const place = (first: number, last: number): number | null =>
      placeToShow(layout.top(first), layout.top(last + 1));
    const item = itemOfRow(model, row);
    const fits = layout.top(items.last + 1) - layout.top(items.first) <= height;
    return fits ? place(items.first, items.last) : place(item, item);
  };

  /**
   * Takes a new size of the list and the scroll position that comes with it, unless a position waits for the
   * next commit. Returns true for a new size. A new width keeps the anchor at its place.
   *
   * A list that gets higher can reach the end of its content, and the web view then moves it. The scroll
   * event of that move can come before the report of the new size. So a position that comes with a new size
   * is not a scroll of the user.
   */
  const readSize = (elements: SubtitleListPort): boolean => {
    const size = elements.size();
    if (size.width === width && size.height === height) {
      return false;
    }
    isMovedByUser = false;
    height = size.height;
    if (!scrollWaits) {
      scrollTop = elements.scrollTop();
    }
    if (size.width !== width) {
      const next = goal ?? keepAnchor();
      width = size.width;
      layout.setWidth(width);
      aim(next);
    }
    return true;
  };

  /**
   * Takes the size of the list, measures the items in the document when it shows the last view, and keeps
   * the anchor at its place. Then publishes what changed.
   */
  const update = (): void => {
    if (port !== null) {
      readSize(port);
    }
    let isChanged = false;
    if (port !== null && shown === view) {
      const anchor = anchorItem();
      const place = layout.top(anchor) + shift;
      isChanged = layout.setHeights(port.itemHeights());
      if (isChanged) {
        shift = place - layout.top(anchor);
      }
    }
    overscan = isChanged ? overscan * 2 : OVERSCAN_PX;
    if (goal !== null) {
      if (isChanged || scrollWaits) {
        aim(goal);
      } else {
        goal = null;
      }
    }
    settleShift();
    publish();
  };

  /**
   * A goal and a position that waits always publish a new view. So the last view in the document
   * has none of them, and `committed` measured it.
   */
  const isMeasured = (): boolean => shown === view;

  const stopTimer = (): void => {
    stopSettling?.();
    stopSettling = null;
    isMovedByUser = false;
  };

  /**
   * Takes the scroll position of the element, unless a position waits for the next commit. The
   * element can move before its scroll event comes, so each change that starts from the position
   * takes it first. Returns true when the user scrolled, and also for a new size.
   */
  const readPosition = (): boolean => {
    if (port === null || scrollWaits) {
      return false;
    }
    if (readSize(port)) {
      return true;
    }
    const top = port.scrollTop();
    if (top === scrollTop) {
      return false;
    }
    scrollTop = top;
    stopTimer();
    isMovedByUser = true;
    stopSettling = schedule(() => {
      stopSettling = null;
      isMovedByUser = false;
      if (rowAfterScroll === null) {
        readPosition();
        update();
      } else {
        reveal(rowAfterScroll);
      }
      if (stopSettling === null) {
        report("stopped");
      }
    }, SETTLE_MS);
    report("moved");
    return true;
  };

  /** Takes a scroll, and publishes the items that it needs. */
  const takeScroll = (): void => {
    if (!readPosition()) {
      return;
    }
    if (isDragging) {
      // A web view can give an end of the scroll with a rounding error of less than one pixel. A
      // position outside the range is a bounce and not an end.
      if (Math.abs(scrollTop) < 1) {
        aim({ item: 0, top: () => 0 });
      } else if (Math.abs(scrollTop + height - view.height) < 1) {
        aim({ item: model.itemCount - 1, top: () => layout.total() - height });
      }
    }
    update();
  };

  /**
   * Takes the place of the rows as the user sees it now, and publishes nothing. The items in the
   * document can have other heights since the last pass, for example after a font loaded. The user
   * already sees them at their new places, so no row moves back.
   */
  const takePlaces = (): void => {
    readPosition();
    if (port !== null && shown === view) {
      layout.setHeights(port.itemHeights());
    }
  };

  /** Takes the place of the rows for a key, and publishes the items that it needs. */
  const readPlaces = (): void => {
    takePlaces();
    update();
  };

  const reveal = (row: number): void => {
    readPlaces();
    rowAfterScroll = stopSettling === null ? null : row;
    if (placeToReveal(row) !== null) {
      aim({
        item: itemOfRow(model, row),
        top: () => placeToReveal(row) ?? position(),
      });
      publish();
    }
  };

  return {
    getView: () => view,
    subscribe: (listener) => {
      listeners.add(listener);
      return () => {
        listeners.delete(listener);
      };
    },
    attach: (elements) => {
      port = elements;
      const next = goal ?? keepAnchor();
      const size = elements.size();
      if (size.width !== width) {
        width = size.width;
        layout.setWidth(width);
      }
      height = size.height;
      // The element is new, and its scroll position is 0.
      aim(next);
      publish();
      return () => {
        if (port === elements) {
          port = null;
          shown = null;
          stopTimer();
          isDragging = false;
          rowAfterScroll = null;
        }
      };
    },
    committed: (rendered) => {
      if (port === null || rendered !== view) {
        // A newer view is on its way, and its commit does the work.
        return;
      }
      shown = rendered;
      if (scrollWaits) {
        port.setScrollTop(scrollTop);
        scrollWaits = false;
        // The element limits the position to its content.
        scrollTop = port.scrollTop();
      }
      update();
      if (isMeasured()) {
        report("measured");
      }
    },
    resized: () => {
      if (port === null) {
        return;
      }
      readPosition();
      update();
    },
    scrolled: takeScroll,
    pressed: (isOnScrollBar) => {
      isDragging = isOnScrollBar;
      rowAfterScroll = null;
    },
    wheeled: () => {
      isDragging = false;
    },
    setModel: (next) => {
      readPosition();
      isMovedByUser = false;
      const before = model;
      const top = position();
      let row: number | null = null;
      let distance = 0;
      if (before.rowCount > 0) {
        const first = rowAtOrAfterItem(before, anchorItem());
        const last = Math.max(
          first,
          rowAtOrBeforeItem(before, layout.itemAt(top + height)),
        );
        let kept = first;
        for (let old = first; old <= last && row === null; old += 1) {
          row = findSameSubtitle(next, before, old);
          kept = old;
        }
        if (row === null) {
          kept = first;
          row = findNearSubtitle(next, before, first);
        }
        distance = layout.top(itemOfRow(before, kept)) - top;
      }
      model = next;
      layout = createSubtitleItemLayout(next, width);
      rowAfterScroll = null;
      if (row === null || (row === 0 && top <= 0)) {
        // A list at its top stays at its top, so a name that is new above the first row shows.
        aim({ item: 0, top: () => 0 });
      } else {
        const item = itemOfRow(next, row);
        aim({ item, top: () => layout.top(item) - distance });
      }
      publish();
    },
    reveal: (row) => {
      isDragging = false;
      reveal(row);
    },
    revealPart: (row, start, end) => {
      isDragging = false;
      takePlaces();
      const item = itemOfRow(model, row);
      const place = (): number | null =>
        placeToShow(layout.top(item) + start, layout.top(item) + end);
      const isOutOfView = place() !== null;
      if (isOutOfView) {
        stopTimer();
        aim({ item, top: () => place() ?? position() });
      }
      if (isOutOfView || rowAfterScroll !== row) {
        rowAfterScroll = null;
      }
      update();
      return isOutOfView;
    },
    showAtQuarter: (row) => {
      readPlaces();
      rowAfterScroll = null;
      const item = itemOfRow(model, row);
      aim({ item, top: () => layout.top(item) - Math.floor(height / 4) });
      publish();
    },
    rowView: (row) => {
      takeScroll();
      const item = itemOfRow(model, row);
      const start = layout.top(item) - position();
      const end = layout.top(item + 1) - position();
      if (start > -ROUNDING_PX && end < height + ROUNDING_PX) {
        return "all";
      }
      return start < height && end > 0 ? "part" : "none";
    },
    isMeasured,
    isScrolling: () => stopSettling !== null,
    isMovedByUser: () => isMovedByUser,
    watch: (watcher) => {
      report = watcher;
    },
    rowsInView: () => {
      readPlaces();
      if (model.rowCount === 0) {
        return null;
      }
      const bottom = position() + height;
      const firstItem = anchorItem();
      const item = layout.itemAt(bottom);
      const lastItem =
        layout.top(item + 1) >= bottom + ROUNDING_PX && item > firstItem
          ? item - 1
          : item;
      const first = rowAtOrAfterItem(model, firstItem);
      return { first, last: Math.max(first, rowAtOrBeforeItem(model, lastItem)) };
    },
  };
}
