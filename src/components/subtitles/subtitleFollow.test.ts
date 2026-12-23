/** The rules by which the list follows the current subtitle (ADR 091). */

import { describe, expect, it, vi } from "vitest";
import { createSubtitleFollow, POINTER_WAIT_MS } from "./subtitleFollow";
import type { RowView } from "./subtitleListViewport";

/** The following over a list whose current row the test puts in view or out of view. */
function setUp() {
  const page = {
    /** The part of the current row in view, or null with no current subtitle. */
    view: null as RowView | null,
    measured: true,
    held: false,
    follows: true,
  };
  let endWait: (() => void) | null = null;
  const delays: number[] = [];
  const scroll = vi.fn(() => {
    page.view = "all";
  });
  const follow = createSubtitleFollow({
    rowView: () => page.view,
    isMeasured: () => page.measured,
    scrollToRow: scroll,
    isHeld: () => page.held,
    onChange: (follows) => {
      expect(follows).not.toBe(page.follows);
      page.follows = follows;
    },
    schedule: (callback, delayMs) => {
      delays.push(delayMs);
      endWait = callback;
      return () => {
        endWait = null;
      };
    },
  });
  return {
    page,
    follow,
    scroll,
    delays,
    /** Makes another row current, with this part of it in view. */
    change: (view: RowView | null) => {
      page.view = view;
      follow.currentChanged();
    },
    /** Moves the list as the user does, and stops, with this part of the current row in view. */
    scrollBy: (view: RowView | null) => {
      page.held = true;
      page.view = view;
      follow.userMoved();
      page.held = false;
      follow.lookAgain();
    },
    /** Ends the measurement of the list, with this part of the current row in view. */
    measure: (view: RowView | null) => {
      page.measured = true;
      page.view = view;
      follow.measured();
    },
    /** Lets the time after the last move of the pointer go by. */
    endWait: () => {
      const callback = endWait;
      endWait = null;
      callback?.();
    },
    isWaiting: () => endWait !== null,
  };
}

describe("the following of the current subtitle", () => {
  it("scrolls from the start to a row that is not completely in view", () => {
    for (const view of ["none", "part"] as const) {
      const { change, scroll, page } = setUp();
      change(view);
      expect(scroll, view).toHaveBeenCalledOnce();
      expect(page.follows).toBe(true);
    }
  });

  it("does not scroll to a row in view, and with no current subtitle", () => {
    const { change, scroll, page } = setUp();
    change("all");
    change(null);
    expect(scroll).not.toHaveBeenCalled();
    expect(page.follows).toBe(true);
    change("none");
    expect(scroll).toHaveBeenCalledOnce();
  });

  it("ends when the user moved the current row out of view", () => {
    for (const view of ["none", null] as const) {
      const { change, scroll, scrollBy, page } = setUp();
      change("all");
      scrollBy(view);
      expect(page.follows, String(view)).toBe(false);
      change("none");
      change("part");
      expect(scroll).not.toHaveBeenCalled();
      expect(page.follows).toBe(false);
    }
  });

  it("goes on while a part of the current row is in view", () => {
    const { change, scroll, scrollBy, page } = setUp();
    change("all");
    scrollBy("part");
    expect(page.follows).toBe(true);
    // The scroll of the user stands. Only the next subtitle scrolls the list.
    expect(scroll).not.toHaveBeenCalled();
    change("none");
    expect(scroll).toHaveBeenCalledOnce();
  });

  it("starts again when a scroll brings the current row into view", () => {
    const { change, scroll, scrollBy, page } = setUp();
    scrollBy("none");
    scrollBy("part");
    expect(page.follows).toBe(true);
    expect(scroll).not.toHaveBeenCalled();
    change("none");
    expect(scroll).toHaveBeenCalledOnce();
  });

  it("starts again when a scroll to a field brings the current row into view", () => {
    for (const view of ["part", "all"] as const) {
      const { follow, scroll, scrollBy, page } = setUp();
      scrollBy("none");
      follow.fieldShown();
      expect(page.follows).toBe(false);
      page.view = view;
      follow.fieldShown();
      expect(page.follows, view).toBe(true);
      expect(scroll).not.toHaveBeenCalled();
    }
  });

  it("does not end with a scroll to a field, and a due scroll stays due", () => {
    const { change, follow, scroll, page } = setUp();
    change("all");
    page.held = true;
    page.view = "none";
    follow.fieldShown();
    expect(page.follows).toBe(true);
    change("none");
    follow.fieldShown();
    page.held = false;
    follow.rowReleased();
    expect(scroll).toHaveBeenCalledOnce();
  });

  it("starts again when the current subtitle moves to a row that is completely in view", () => {
    const { change, scroll, scrollBy, page } = setUp();
    scrollBy("none");
    change("part");
    expect(page.follows).toBe(false);
    change("all");
    expect(page.follows).toBe(true);
    expect(scroll).not.toHaveBeenCalled();
    change("none");
    expect(scroll).toHaveBeenCalledOnce();
  });

  it("starts again with the button, which scrolls at once", () => {
    const { change, follow, scroll, scrollBy, page } = setUp();
    change("all");
    scrollBy("none");
    // The pointer went over the list on its way to the button.
    follow.pointerMoved();
    follow.show();
    expect(scroll).toHaveBeenCalledOnce();
    expect(page.follows).toBe(true);
  });
});

describe("the wait of the following", () => {
  it("lasts for one second after the last move of the pointer", () => {
    const { change, follow, scroll, delays, endWait, isWaiting } = setUp();
    follow.pointerMoved();
    follow.pointerMoved();
    expect(delays).toEqual([POINTER_WAIT_MS, POINTER_WAIT_MS]);
    expect(POINTER_WAIT_MS).toBe(1000);
    change("none");
    expect(scroll).not.toHaveBeenCalled();
    follow.pointerMoved();
    expect(isWaiting()).toBe(true);
    endWait();
    expect(scroll).toHaveBeenCalledOnce();
    // The wait is over.
    change("none");
    expect(scroll).toHaveBeenCalledTimes(2);
  });

  it("goes one time to the row that is current at its end", () => {
    const { change, follow, scroll, endWait, page } = setUp();
    follow.pointerMoved();
    change("none");
    change("none");
    expect(page.follows).toBe(true);
    endWait();
    expect(scroll).toHaveBeenCalledOnce();

    // The row that is current then is in view.
    follow.pointerMoved();
    change("none");
    change("all");
    endWait();
    // There is no current subtitle then.
    follow.pointerMoved();
    change("none");
    change(null);
    endWait();
    expect(scroll).toHaveBeenCalledOnce();
  });

  it("does nothing at its end for a row that was in view when it became current", () => {
    const { change, follow, scroll, endWait, page } = setUp();
    follow.pointerMoved();
    change("all");
    // A new size of the window hides the row.
    page.view = "none";
    endWait();
    expect(scroll).not.toHaveBeenCalled();
    expect(page.follows).toBe(true);
  });

  it("does nothing at its end when no scroll is due", () => {
    const { change, follow, scroll, scrollBy, endWait } = setUp();
    change("all");
    scrollBy("part");
    follow.pointerMoved();
    endWait();
    expect(scroll).not.toHaveBeenCalled();
  });

  it("ends with a scroll of the user, which cancels the due scroll", () => {
    for (const view of ["none", "part"] as const) {
      const { change, follow, scroll, scrollBy, endWait, page } = setUp();
      follow.pointerMoved();
      change("none");
      scrollBy(view);
      endWait();
      expect(scroll, view).not.toHaveBeenCalled();
      expect(page.follows, view).toBe(view === "part");
    }
  });

  it("lasts while the menu of a row is open", () => {
    const { page, change, follow, scroll, endWait } = setUp();
    follow.pointerMoved();
    page.held = true;
    change("none");
    endWait();
    expect(scroll).not.toHaveBeenCalled();
    page.held = false;
    follow.rowReleased();
    expect(scroll).toHaveBeenCalledOnce();
  });

  it("does not end with the menu before one second went by", () => {
    const { page, change, follow, scroll, endWait } = setUp();
    page.held = true;
    follow.pointerMoved();
    change("none");
    page.held = false;
    follow.rowReleased();
    expect(scroll).not.toHaveBeenCalled();
    endWait();
    expect(scroll).toHaveBeenCalledOnce();
  });

  it("lasts while the user scrolls, and the change of that time is still due at the end", () => {
    const { page, change, follow, scroll } = setUp();
    change("all");
    page.held = true;
    page.view = "part";
    follow.userMoved();
    change("none");
    expect(scroll).not.toHaveBeenCalled();
    page.held = false;
    follow.lookAgain();
    expect(scroll).toHaveBeenCalledOnce();
  });

  it("finds at the end of a scroll where the list stopped", () => {
    const { page, change, follow } = setUp();
    change("all");
    page.held = true;
    follow.userMoved();
    expect(page.follows).toBe(true);
    page.held = false;
    page.view = "none";
    follow.lookAgain();
    expect(page.follows).toBe(false);
  });
});

describe("a list that is not measured", () => {
  it("scrolls after the measurement, and only to a row that is not in view then", () => {
    for (const estimate of ["all", "part", "none"] as const) {
      for (const view of ["all", "part", "none"] as const) {
        const { page, change, measure, scroll } = setUp();
        page.measured = false;
        change(estimate);
        expect(scroll, `${estimate} ${view}`).not.toHaveBeenCalled();
        measure(view);
        expect(scroll, `${estimate} ${view}`).toHaveBeenCalledTimes(
          view === "all" ? 0 : 1,
        );
        expect(page.follows).toBe(true);
        // The look is over.
        page.view = "none";
        measure("none");
        expect(scroll, `${estimate} ${view}`).toHaveBeenCalledTimes(
          view === "all" ? 0 : 1,
        );
      }
    }
  });

  it("does not scroll before the end of the wait too", () => {
    const { page, change, follow, measure, scroll, endWait } = setUp();
    page.measured = false;
    follow.pointerMoved();
    change("none");
    endWait();
    expect(scroll).not.toHaveBeenCalled();
    follow.pointerMoved();
    measure("none");
    expect(scroll).not.toHaveBeenCalled();
    endWait();
    expect(scroll).toHaveBeenCalledOnce();
  });

  it("does not scroll for the same subtitle", () => {
    const { page, change, measure, scroll } = setUp();
    change("all");
    page.measured = false;
    measure("none");
    expect(scroll).not.toHaveBeenCalled();
    expect(page.follows).toBe(true);
  });

  it("does not start again by an estimate after the user moved away", () => {
    const { page, change, scrollBy, measure, scroll } = setUp();
    scrollBy("none");
    page.measured = false;
    change("all");
    expect(page.follows).toBe(false);
    measure("part");
    expect(page.follows).toBe(false);
    expect(scroll).not.toHaveBeenCalled();
    change("all");
    expect(page.follows).toBe(true);
  });
});
