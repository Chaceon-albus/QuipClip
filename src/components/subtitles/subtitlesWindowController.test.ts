/**
 * The list, the selection, the current subtitle and the menus of the subtitle window (ADR 091,
 * ADR 094). `subtitlesWindowEdits.test.ts` has the field, the deletion and the order of the requests.
 */

import { afterEach, describe, expect, it, vi } from "vitest";
import type {
  SubtitlesRecognition,
  SubtitleVideo,
  SubtitlesWindowCallResult,
} from "@/features/speech/subtitlesWindow";
import { createSubtitleFilesController } from "./subtitleFilesController";
import { createSubtitleListViewport, type ScheduleTimer } from "./subtitleListViewport";
import { createSubtitlesWindowController } from "./subtitlesWindowController";
import type { SubtitlesKeyEvent, SubtitlesKeyFocus } from "./subtitlesWindowKeys";
import { doubleClickRow, testGroup, testList, testRows } from "./subtitlesTestSupport";

afterEach(() => {
  vi.restoreAllMocks();
});

const DONE: SubtitlesWindowCallResult = { kind: "done" };

function setUp(answer: SubtitlesWindowCallResult = DONE) {
  const jump = vi.fn(() => Promise.resolve(answer));
  const runShortcut = vi.fn(() => Promise.resolve(answer));
  /** The timers that run, in the order of their starts. */
  const scheduled: (() => void)[] = [];
  const schedule: ScheduleTimer = (callback) => {
    scheduled.push(callback);
    return () => {
      scheduled.splice(scheduled.indexOf(callback), 1);
    };
  };
  const files = createSubtitleFilesController();
  const viewport = createSubtitleListViewport(schedule);
  const reveal = vi.spyOn(viewport, "reveal");
  const controller = createSubtitlesWindowController({
    platform: "macos",
    files,
    jump,
    runShortcut,
    viewport,
    schedule,
  });
  const press = (
    key: string,
    code = key,
    options: Partial<SubtitlesKeyEvent> = {},
    focus: SubtitlesKeyFocus = "list",
  ) =>
    controller.pressKey(
      {
        key,
        code,
        ctrlKey: false,
        metaKey: false,
        altKey: false,
        shiftKey: false,
        repeat: false,
        isComposing: false,
        keyCode: 0,
        defaultPrevented: false,
        ...options,
      },
      focus,
    );
  return {
    controller,
    state: controller.store.getState,
    jump,
    runShortcut,
    files,
    reveal,
    press,
    scheduled,
  };
}

/** Five rows of the clip a, then five rows of the clip b. */
const LIST = testList([testGroup("a", testRows(5)), testGroup("b", testRows(5))], {
  revision: 7,
});

describe("the list", () => {
  it("starts with no answer, and shows the first list", () => {
    const { controller, state } = setUp();
    expect(state()).toEqual({
      phase: "loading",
      videos: [],
      recognition: "unknown",
      selected: null,
      current: null,
      follows: true,
      menu: null,
      barMenu: null,
      field: null,
      editFailure: null,
      recognizeFailure: null,
    });
    controller.showList(LIST);
    expect(state().phase).toBe("list");
    expect(controller.viewport.getView().model).toMatchObject({
      revision: 7,
      rowCount: 10,
    });
  });

  it("shows an empty list when Rust has none, and the failure of a first read", () => {
    const { controller, state } = setUp();
    controller.readWithoutList("failed");
    expect(state().phase).toBe("unread");
    controller.readWithoutList("empty");
    expect(state().phase).toBe("list");
    expect(controller.viewport.getView().model.rowCount).toBe(0);
  });

  it("keeps its list after a later read that failed", () => {
    const { controller, state } = setUp();
    controller.showList(LIST);
    controller.readWithoutList("failed");
    expect(state().phase).toBe("list");
    expect(controller.viewport.getView().model.rowCount).toBe(10);
  });
});

describe("the selection after a new list", () => {
  it("stays on the same cue", () => {
    const { controller, state } = setUp();
    controller.showList(LIST);
    controller.select(6);
    controller.showList(testList([testGroup("b", testRows(5))], { revision: 8 }));
    expect(state().selected).toBe(1);
  });

  it("goes away with its cue", () => {
    const { controller, state } = setUp();
    controller.showList(LIST);
    controller.select(6);
    controller.showList(testList([testGroup("a", testRows(5))], { revision: 8 }));
    expect(state().selected).toBeNull();
  });
});

describe("the row of the current subtitle", () => {
  it("is marked only on the list of its revision", () => {
    const { controller, state } = setUp();
    controller.showCurrent({ revision: 7, row: 6, recognition: null });
    expect(state().current).toBeNull();
    controller.showList(LIST);
    expect(state().current).toBe(6);
    controller.showCurrent({ revision: 7, row: 3, recognition: null });
    expect(state().current).toBe(3);
    // The message of a list before this one came late.
    controller.showCurrent({ revision: 6, row: 1, recognition: null });
    expect(state().current).toBe(3);
    controller.showCurrent({ revision: 7, row: null, recognition: null });
    expect(state().current).toBeNull();
  });

  it("stays on the same cue after a new list, until the row of that list comes", () => {
    const { controller, state } = setUp();
    controller.showList(LIST);
    controller.showCurrent({ revision: 7, row: 6, recognition: null });
    controller.showList(testList([testGroup("b", testRows(5))], { revision: 8 }));
    expect(state().current).toBe(1);
    controller.showCurrent({ revision: 8, row: 2, recognition: null });
    expect(state().current).toBe(2);
    controller.showList(testList([testGroup("a", testRows(5))], { revision: 9 }));
    expect(state().current).toBeNull();
  });

  it("waits for its list, and the mark stays on its cue until then", () => {
    const { controller, state } = setUp();
    controller.showList(LIST);
    controller.showCurrent({ revision: 7, row: 6, recognition: null });
    controller.showCurrent({ revision: 9, row: 0, recognition: null });
    expect(state().current).toBe(6);
    // A list between the two.
    controller.showList(testList([testGroup("b", testRows(5))], { revision: 8 }));
    expect(state().current).toBe(1);
    controller.showList({ ...LIST, revision: 9 });
    expect(state().current).toBe(0);
    // The message is used one time.
    controller.showCurrent({ revision: 9, row: 4, recognition: null });
    controller.showList({ ...LIST, revision: 10 });
    expect(state().current).toBe(4);
  });

  it("drops a row whose list never came", () => {
    const { controller, state } = setUp();
    controller.showCurrent({ revision: 6, row: 3, recognition: null });
    controller.showList(LIST);
    expect(state().current).toBeNull();
  });

  it("is null for a row that the list of its revision does not have", () => {
    const { controller, state } = setUp();
    // The row comes before its list, and then after it.
    controller.showCurrent({ revision: 7, row: 10, recognition: null });
    controller.showList(LIST);
    expect(state().current).toBeNull();
    controller.showCurrent({ revision: 7, row: 9, recognition: null });
    expect(state().current).toBe(9);
    controller.showCurrent({ revision: 7, row: 10, recognition: null });
    expect(state().current).toBeNull();

    controller.showCurrent({ revision: 8, row: 0, recognition: null });
    controller.showList(testList([], { revision: 8 }));
    expect(state().current).toBeNull();
    controller.showCurrent({ revision: 8, row: 0, recognition: null });
    expect(state().current).toBeNull();
    controller.showList({ ...LIST, revision: 9 });
    expect(state().current).toBeNull();
  });

  it("does not depend on the selection", () => {
    const { controller, state } = setUp();
    controller.showList(LIST);
    controller.select(2);
    controller.showCurrent({ revision: 7, row: 6, recognition: null });
    expect(state()).toMatchObject({ selected: 2, current: 6 });
    controller.select(6);
    controller.showCurrent({ revision: 7, row: 7, recognition: null });
    expect(state()).toMatchObject({ selected: 6, current: 7 });
  });
});

describe("the recognition that runs (ADR 111)", () => {
  const recognitionAt = (percent: number | null): SubtitlesRecognition => ({
    name: "a.mp4",
    step: percent === null ? "starting" : "recognizing",
    percent,
  });
  const EMPTY = testList([], { revision: 7 });

  it("comes with the list of its message, and each later message changes it", () => {
    const { controller, state } = setUp();
    controller.showCurrent({ revision: 7, row: null, recognition: recognitionAt(3) });
    expect(state().recognition).toBe("unknown");
    controller.showList(EMPTY);
    expect(state().recognition).toEqual(recognitionAt(3));
    controller.showCurrent({ revision: 7, row: null, recognition: recognitionAt(4) });
    expect(state().recognition).toEqual(recognitionAt(4));
    controller.showCurrent({ revision: 7, row: null, recognition: null });
    expect(state().recognition).toBeNull();
  });

  it("stays until the list with its subtitles is there, whichever of the two comes first", () => {
    const done = testList([testGroup("a", testRows(5))], { revision: 8 });
    for (const listFirst of [true, false]) {
      const { controller, state } = setUp();
      controller.showList(EMPTY);
      controller.showCurrent({
        revision: 7,
        row: null,
        recognition: recognitionAt(99),
      });
      /** What the page shows after each change of its state: the progress, the list or the guide. */
      const shown: string[] = [];
      controller.store.subscribe(({ recognition }) => {
        const { rowCount } = controller.viewport.getView().model;
        shown.push(rowCount > 0 ? "list" : recognition === null ? "guide" : "progress");
      });
      const steps = [
        () => {
          controller.showList(done);
        },
        () => {
          controller.showCurrent({ revision: 8, row: 2, recognition: null });
        },
      ];
      for (const step of listFirst ? steps : [...steps].reverse()) {
        step();
      }
      expect(state()).toMatchObject({ recognition: null, current: 2 });
      expect(shown).toContain("list");
      expect(shown).not.toContain("guide");
    }
  });

  it("shows with its revision that the page needs a list", () => {
    const { controller } = setUp();
    expect(controller.needsList()).toBe(true);
    controller.showList(EMPTY);
    expect(controller.needsList()).toBe(false);
    controller.showCurrent({ revision: 8, row: null, recognition: null });
    expect(controller.needsList()).toBe(true);
    controller.showList(testList([], { revision: 8 }));
    expect(controller.needsList()).toBe(false);
  });

  it("applies to a newer list than the one of its message, whose row does not", () => {
    const { controller, state } = setUp();
    controller.showList(LIST);
    controller.showCurrent({ revision: 6, row: 1, recognition: recognitionAt(null) });
    expect(state()).toMatchObject({
      recognition: recognitionAt(null),
      current: null,
    });
    controller.showCurrent({ revision: 9, row: 1, recognition: recognitionAt(10) });
    controller.showList({ ...LIST, revision: 10 });
    expect(state()).toMatchObject({ recognition: recognitionAt(10), current: null });
  });
});

/** The estimate of the height of each row on the page of `setUpPage`. */
const ROW_HEIGHT = 32;
/** The height of the page. Ten rows with the height of the estimate fit in it. */
const PAGE_HEIGHT = 10 * ROW_HEIGHT;

/**
 * A window with no list, on a page that is not attached. The measured height of each row is
 * `rowHeight`.
 */
function setUpClosedPage(rowHeight = ROW_HEIGHT) {
  const window = setUp();
  const { controller, scheduled } = window;
  const { viewport } = controller;
  let scrollTop = 0;
  let drawn = viewport.getView();
  const draw = () => {
    while (drawn !== viewport.getView()) {
      drawn = viewport.getView();
      viewport.committed(drawn);
    }
  };
  return {
    ...window,
    /** The 100 rows of the revision 7. */
    list: testList([testGroup("a", testRows(100, "Yes."))], { revision: 7 }),
    draw,
    attach: () => {
      viewport.attach({
        size: () => ({ width: 400, height: PAGE_HEIGHT }),
        scrollTop: () => scrollTop,
        setScrollTop: (top) => {
          scrollTop = Math.max(0, Math.min(top, drawn.height - PAGE_HEIGHT));
        },
        itemHeights: () =>
          Array.from(
            { length: drawn.end - drawn.first },
            (_, index) => [drawn.first + index, rowHeight] as const,
          ),
      });
      draw();
    },
    /** The first row in view, and the part of it above the edge. */
    top: () => {
      draw();
      return scrollTop / rowHeight;
    },
    setCurrent: (row: number | null, revision = 7) => {
      controller.showCurrent({ revision, row, recognition: null });
      draw();
    },
    /** Moves the list as the user does. Its scroll event does not come. */
    moveElement: (row: number) => {
      scrollTop = row * rowHeight;
    },
    /** Moves the list as the user does. The scroll does not end. */
    scrollTo: (row: number) => {
      scrollTop = row * rowHeight;
      viewport.scrolled();
      draw();
    },
    /** Lets the last timer that was started run out: the one of a scroll or of the pointer. */
    runTimer: () => {
      scheduled.pop()?.();
      draw();
    },
  };
}

/** A window with the 100 rows of the revision 7 on its page. */
function setUpPage(rowHeight?: number) {
  const page = setUpClosedPage(rowHeight);
  page.attach();
  page.controller.showList(page.list);
  page.draw();
  return page;
}

describe("the following of the current subtitle", () => {
  it("scrolls when the current row leaves the window, and stands still before that", () => {
    const { top, setCurrent } = setUpPage();
    const tops: number[] = [];
    for (let row = 0; row < 24; row += 1) {
      setCurrent(row);
      tops.push(top());
    }
    // A row starts at a quarter of the height: 2.5 rows from the top.
    expect([...new Set(tops)]).toEqual([0, 7.5, 14.5]);
    expect(tops.indexOf(7.5)).toBe(10);
    // The row 17 is only partly in view.
    expect(tops.indexOf(14.5)).toBe(17);
  });

  it("does not scroll while the user reads another place, and does again with the button", () => {
    const { controller, state, top, setCurrent, scrollTo, runTimer } = setUpPage();
    setCurrent(3);
    scrollTo(50);
    expect(state().follows).toBe(false);
    runTimer();
    setCurrent(4);
    setCurrent(20);
    expect(top()).toBe(50);
    controller.goToCurrent();
    expect(top()).toBe(17.5);
    expect(state().follows).toBe(true);
    setCurrent(40);
    expect(top()).toBe(37.5);
  });

  it("waits while the user scrolls", () => {
    const { state, top, setCurrent, scrollTo, runTimer } = setUpPage();
    setCurrent(3);
    scrollTo(1);
    setCurrent(30);
    expect(top()).toBe(1);
    expect(state().follows).toBe(true);
    runTimer();
    expect(top()).toBe(27.5);
  });

  it("counts a scroll whose event did not come for the row that was current then", () => {
    const { state, top, setCurrent, moveElement, runTimer } = setUpPage();
    setCurrent(3);
    // The row 3 stays in view.
    moveElement(1);
    setCurrent(30);
    expect(top()).toBe(1);
    expect(state().follows).toBe(true);
    runTimer();
    expect(top()).toBe(27.5);

    // This scroll hides the row 30, so it ends the following.
    moveElement(50);
    setCurrent(70);
    runTimer();
    expect(top()).toBe(50);
    expect(state().follows).toBe(false);
  });

  it("waits after a move and a press of the pointer in the list", () => {
    for (const isPress of [false, true]) {
      const { controller, top, setCurrent, runTimer } = setUpPage();
      controller.pointerAt(10, 20, isPress);
      setCurrent(30);
      expect(top()).toBe(0);
      runTimer();
      expect(top()).toBe(27.5);
    }
  });

  it("does not wait for a pointer that stands still, unless it presses", () => {
    const { controller, top, setCurrent, runTimer } = setUpPage();
    controller.pointerAt(10, 20, false);
    runTimer();
    controller.pointerAt(10, 20, false);
    setCurrent(30);
    expect(top()).toBe(27.5);
    controller.pointerAt(10, 20, true);
    setCurrent(60);
    expect(top()).toBe(27.5);
  });

  it("takes a scroll whose event did not come before the end of the wait and before a click", () => {
    const { controller, state, top, setCurrent, moveElement, runTimer } = setUpPage();
    controller.pointerAt(10, 20, false);
    setCurrent(30);
    moveElement(50);
    runTimer();
    expect(top()).toBe(50);
    expect(state().follows).toBe(false);
    moveElement(51);
    controller.goToCurrent();
    expect(top()).toBe(27.5);
    expect(state().follows).toBe(true);
  });

  it("waits while the menu of a row is open", () => {
    const { controller, top, setCurrent } = setUpPage();
    controller.openMenu(2, 0, 0);
    setCurrent(30);
    expect(top()).toBe(0);
    controller.closeMenu();
    expect(top()).toBe(27.5);
  });

  it("goes on when a new list closes the menu", () => {
    const { controller, list, top, setCurrent } = setUpPage();
    setCurrent(1);
    controller.openMenu(2, 0, 0);
    setCurrent(30);
    controller.showList({ ...list, revision: 8 });
    expect(top()).toBe(27.5);
  });

  it("does not scroll for a new list with the same cue", () => {
    const { controller, list, top, setCurrent, scrollTo, runTimer } = setUpPage();
    setCurrent(9);
    // A part of the row 9 is in view.
    scrollTo(9.5);
    runTimer();
    controller.showList({ ...list, revision: 8 });
    setCurrent(9, 8);
    expect(top()).toBe(9.5);
    setCurrent(8, 8);
    expect(top()).toBe(5.5);
  });

  it("looks at the measured rows of a new list, not at the estimates", () => {
    // The page shows five rows, and the estimate of the row 8 is in view.
    const high = setUpPage(2 * ROW_HEIGHT);
    high.setCurrent(1);
    high.setCurrent(8, 8);
    high.controller.showList({ ...high.list, revision: 8 });
    expect(high.top()).toBe(6.75);
    expect(high.state().follows).toBe(true);

    // The page shows 20 rows, and the estimate of the row 15 is out of view.
    const low = setUpPage(ROW_HEIGHT / 2);
    low.setCurrent(1);
    low.setCurrent(15, 8);
    low.controller.showList({ ...low.list, revision: 8 });
    expect(low.top()).toBe(0);
    expect(low.state().follows).toBe(true);
  });

  it("looks at the first current row when the page is there", () => {
    for (const [row, top] of [
      [9, 0],
      [10, 7.5],
    ] as const) {
      const page = setUpClosedPage();
      const showAtQuarter = vi.spyOn(page.controller.viewport, "showAtQuarter");
      page.setCurrent(row);
      page.controller.showList(page.list);
      page.draw();
      // The page can also stay away, and then nothing scrolls.
      expect(showAtQuarter).not.toHaveBeenCalled();
      expect(page.state()).toMatchObject({ current: row, follows: true });
      page.attach();
      expect(page.top(), String(row)).toBe(top);
      expect(showAtQuarter).toHaveBeenCalledTimes(top === 0 ? 0 : 1);
    }
  });

  it("does not start again by the estimate of a new list", () => {
    const { controller, list, state, top, setCurrent, scrollTo, runTimer } = setUpPage(
      2 * ROW_HEIGHT,
    );
    setCurrent(50);
    scrollTo(0);
    runTimer();
    expect(state().follows).toBe(false);
    // The estimate of the row 8 is in view, and the row is not.
    setCurrent(8, 8);
    controller.showList({ ...list, revision: 8 });
    expect(top()).toBe(0);
    expect(state().follows).toBe(false);
  });

  it("looks at the measured rows during a scroll, not at the estimates", () => {
    // The estimate gives a row half of its height, so it puts ten rows in view, and five are.
    const answers = new Set<boolean>();
    for (let row = 20; row < 60; row += 1) {
      const { controller, state, setCurrent, scrollTo, runTimer } = setUpPage(
        2 * ROW_HEIGHT,
      );
      setCurrent(1);
      scrollTo(7);
      runTimer();
      setCurrent(row);
      expect(state().follows).toBe(false);
      scrollTo(25);
      const isInView = controller.viewport.rowView(row) !== "none";
      expect(state().follows, String(row)).toBe(isInView);
      answers.add(isInView);
    }
    expect(answers.size).toBe(2);
  });

  it("ends with a key that moves the selection away, and starts with one that comes back", () => {
    const { controller, state, press, top, setCurrent } = setUpPage();
    setCurrent(3);
    controller.select(8);
    press("ArrowDown");
    expect(state().follows).toBe(true);
    press("End");
    expect(state().follows).toBe(false);
    setCurrent(4);
    expect(top()).toBe(90);
    press("Home");
    expect(state().follows).toBe(true);
  });
});

describe("the menu", () => {
  it("selects its row, and goes to it", () => {
    const { controller, state, jump } = setUp();
    controller.showList(LIST);
    controller.select(1);
    controller.openMenu(6, 40, 50);
    expect(state()).toMatchObject({ selected: 6, menu: { row: 6, x: 40, y: 50 } });
    controller.chooseFromMenu("goTo");
    expect(jump).toHaveBeenCalledExactlyOnceWith({ revision: 7, row: 6 });
  });

  it("gives each opening its own number", () => {
    const { controller, state } = setUp();
    controller.showList(LIST);
    controller.openMenu(1, 0, 0);
    const first = state().menu?.opening;
    controller.openMenu(2, 0, 0);
    expect(state().menu?.opening).not.toBe(first);
  });

  it("closes when a new list comes, and then goes nowhere", () => {
    const { controller, state, jump } = setUp();
    controller.showList(LIST);
    controller.openMenu(6, 40, 50);
    controller.showList({ ...LIST, revision: 8 });
    expect(state()).toMatchObject({ selected: 6, menu: null });
    controller.chooseFromMenu("goTo");
    expect(jump).not.toHaveBeenCalled();
  });

  it("gets the keys while it is open", () => {
    const { controller, state, press, runShortcut } = setUp();
    controller.showList(LIST);
    controller.openMenu(6, 40, 50);
    expect(press("ArrowDown")).toBe(false);
    expect(press(" ", "Space")).toBe(false);
    expect(state().selected).toBe(6);
    expect(runShortcut).not.toHaveBeenCalled();
    controller.closeMenu();
    expect(press("ArrowDown")).toBe(true);
    expect(state().selected).toBe(7);
  });
});

describe("the menus of the bar", () => {
  const videos: readonly SubtitleVideo[] = [
    { sourceId: "A", name: "a.mp4", hasSubtitles: true, canRecognize: true },
    { sourceId: "B", name: "b.mp4", hasSubtitles: false, canRecognize: true },
  ];

  it("open one at a time, and a late close of the other one closes nothing", () => {
    const { controller, state } = setUp();
    controller.showList({ ...LIST, videos });
    expect(state().videos).toBe(videos);
    controller.setBarMenu("guide", true);
    controller.setBarMenu("recognize", true);
    controller.setBarMenu("guide", false);
    expect(state().barMenu).toBe("recognize");
    controller.setBarMenu("import", true);
    expect(state().barMenu).toBe("import");
    controller.setBarMenu("export", true);
    controller.setBarMenu("import", false);
    expect(state().barMenu).toBe("export");
    controller.setBarMenu("export", false);
    expect(state().barMenu).toBeNull();
  });

  it.each(["recognize", "import", "export", "guide"] as const)(
    "gives each key to the open menu %s",
    (menu) => {
      const { controller, state, press, jump, runShortcut } = setUp();
      controller.showList({ ...LIST, videos });
      controller.select(1);
      controller.setBarMenu(menu, true);
      expect(press("ArrowDown")).toBe(false);
      expect(press("Enter")).toBe(false);
      expect(press(" ", "Space")).toBe(false);
      expect(press("i", "KeyI", {}, "button")).toBe(false);
      expect(state().selected).toBe(1);
      expect(jump).not.toHaveBeenCalled();
      expect(runShortcut).not.toHaveBeenCalled();
      controller.setBarMenu(menu, false);
      expect(press("ArrowDown")).toBe(true);
    },
  );

  it.each(["recognize", "import", "export", "guide"] as const)(
    "closes %s when a new list comes, and an item then chooses nothing",
    (menu) => {
      const { controller, state, press } = setUp();
      const action = vi.fn();
      controller.showList({ ...LIST, videos });
      controller.setBarMenu(menu, true);
      controller.chooseFromBarMenu(menu, action);
      expect(action).toHaveBeenCalledOnce();
      controller.showList({ ...LIST, revision: 8, videos });
      expect(state().barMenu).toBeNull();
      // The menu fades out, with the items of the new list.
      controller.chooseFromBarMenu(menu, action);
      expect(action).toHaveBeenCalledOnce();
      expect(press("ArrowDown")).toBe(true);
    },
  );
});

describe("the keys", () => {
  it("leaves each key to the open question of an import", () => {
    const { controller, state, press, files, runShortcut } = setUp();
    controller.showList(LIST);
    controller.select(1);
    files.store.setState({
      question: {
        sourceId: "A",
        videoName: "a.mp4",
        count: 1,
        hasChanges: false,
        fileName: "a.srt",
      },
    });
    expect(press("ArrowDown")).toBe(false);
    expect(press("Enter")).toBe(false);
    expect(press("i", "KeyI")).toBe(false);
    expect(state().selected).toBe(1);
    expect(runShortcut).not.toHaveBeenCalled();
    files.store.setState({ question: null });
    expect(press("ArrowDown")).toBe(true);
  });

  it("leaves Enter and Space to the button that has the focus", () => {
    const { controller, press, jump, runShortcut } = setUp();
    controller.showList(LIST);
    controller.select(1);
    expect(press("Enter", "Enter", {}, "button")).toBe(false);
    expect(press(" ", "Space", {}, "button")).toBe(false);
    expect(jump).not.toHaveBeenCalled();
    expect(runShortcut).not.toHaveBeenCalled();
    expect(press("ArrowDown", "ArrowDown", {}, "button")).toBe(true);
    expect(controller.store.getState().selected).toBe(2);
  });

  it("leaves Up and Down to the details of a failure, and takes the other keys there", () => {
    const { controller, press, runShortcut } = setUp();
    controller.showList(LIST);
    controller.select(1);
    expect(press("ArrowDown", "ArrowDown", {}, "details")).toBe(false);
    expect(controller.store.getState().selected).toBe(1);
    expect(press("i", "KeyI", {}, "details")).toBe(true);
    expect(runShortcut).toHaveBeenCalledOnce();
  });

  it("moves the selection and scrolls to it", () => {
    const { controller, state, press, reveal } = setUp();
    controller.showList(LIST);
    expect(press("End")).toBe(true);
    expect(state().selected).toBe(9);
    expect(press("ArrowUp")).toBe(true);
    expect(state().selected).toBe(8);
    expect(reveal.mock.calls).toEqual([[9], [8]]);
  });

  it("does not scroll for a click or a menu", () => {
    const { controller, reveal } = setUp();
    controller.showList(LIST);
    controller.select(3);
    controller.openMenu(4, 0, 0);
    expect(reveal).not.toHaveBeenCalled();
  });

  it("goes to the selected subtitle with the revision of the list on screen", () => {
    const { controller, press, jump } = setUp();
    controller.showList(LIST);
    // The page takes Enter with no selection too, and does nothing.
    expect(press("Enter")).toBe(true);
    expect(jump).not.toHaveBeenCalled();
    controller.select(4);
    press("Enter");
    controller.showList({ ...LIST, revision: 8 });
    press("Enter");
    expect(jump.mock.calls).toEqual([
      [{ revision: 7, row: 4 }],
      [{ revision: 8, row: 4 }],
    ]);
  });

  it("takes the keys of the list with no row", () => {
    const { controller, state, press } = setUp();
    controller.showList(testList([]));
    expect(press("ArrowDown")).toBe(true);
    expect(state().selected).toBeNull();
  });

  it("sends an action, keeps a held key, and leaves the other keys", () => {
    const { press, runShortcut } = setUp();
    expect(press("i", "KeyI")).toBe(true);
    expect(press("i", "KeyI", { repeat: true })).toBe(true);
    expect(press("o", "KeyO", { metaKey: true })).toBe(false);
    expect(runShortcut).toHaveBeenCalledExactlyOnceWith({
      action: "markIn",
      repeat: false,
    });
  });
});

describe("a call that failed", () => {
  it("goes to the console, and the window stays as it is", async () => {
    const error = vi.spyOn(console, "error").mockImplementation(() => undefined);
    const failure = { code: "unknown", detail: null } as const;
    const { controller, state, press } = setUp({ kind: "failed", failure });
    controller.showList(LIST);
    doubleClickRow(controller, 2);
    press("i", "KeyI");
    await Promise.resolve();
    expect(error.mock.calls).toEqual([
      ["Failed to go to the subtitle:", failure],
      ["Failed to send the shortcut:", failure],
    ]);
    expect(state().phase).toBe("list");
  });
});
