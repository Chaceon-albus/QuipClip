/**
 * The field of a subtitle, the deletion, and the order of the requests of the subtitle window
 * (ADR 095). A test answers each edit itself, so it decides whether the answer or the new list comes
 * first.
 */

import { afterEach, describe, expect, it, vi } from "vitest";
import type { ShortcutPlatform } from "@/components/layout/shortcutBindings";
import { MAX_CUE_TEXT_CHARACTERS } from "@/features/speech/subtitles/text";
import type {
  AskMainWindowResult,
  SubtitleEditAnswer,
  SubtitleEditRequest,
  SubtitleGroup,
  SubtitleJump,
  SubtitleList,
  SubtitleRecognizeAnswer,
  SubtitleRecognizeBlock,
  SubtitleRecognizeRequest,
  SubtitlesShortcut,
  SubtitlesWindowCallResult,
  SubtitleVideo,
} from "@/features/speech/subtitlesWindow";
import { createSubtitleFilesController } from "./subtitleFilesController";
import { createSubtitleListModel, subtitleOfRow } from "./subtitleListModel";
import { createSubtitleListViewport, SETTLE_MS } from "./subtitleListViewport";
import {
  createSubtitlesWindowController,
  LIST_WAIT_MS,
  RECOGNIZE_WAIT_MS,
  type SubtitlePress,
  type SubtitlesWindowController,
} from "./subtitlesWindowController";
import type { SubtitlesKeyEvent, SubtitlesKeyFocus } from "./subtitlesWindowKeys";
import {
  doubleClickRow,
  LEFT_PRESS,
  MAX_PASSES,
  testGroup,
  testList,
  testRow,
  testRows,
} from "./subtitlesTestSupport";

afterEach(() => {
  vi.restoreAllMocks();
});

const VIDEOS: readonly SubtitleVideo[] = [
  { sourceId: "A", name: "a.mp4", hasSubtitles: true, canRecognize: true },
  { sourceId: "B", name: "b.mp4", hasSubtitles: false, canRecognize: true },
];

/** The height of a row on the page, and of the visible part, in pixels. Ten rows fit in it. */
const ROW_HEIGHT = 32;
const PAGE_HEIGHT = 10 * ROW_HEIGHT;

/** The answers of the main window that change nothing, but `gone`. */
const FAILURES: readonly (readonly [
  AskMainWindowResult<SubtitleEditAnswer>,
  Record<string, unknown>,
])[] = [
  [{ kind: "answer", answer: { kind: "tooLong" } }, { step: "tooLong" }],
  [{ kind: "answer", answer: { kind: "busy" } }, { step: "busy" }],
  [
    { kind: "answer", answer: { kind: "failed", detail: "broken" } },
    { step: "work", detail: "broken" },
  ],
  [
    { kind: "failed", failure: { code: "noAnswer", detail: null } },
    { step: "request", code: "noAnswer", detail: null },
  ],
];

/** The subtitles of the second video, in the rows 5 to 9 of the usual list. */
const B = testGroup("b", testRows(5), null, 2);

/** A window with `list` on its page, with a fake main window. */
function setUp(
  list: SubtitleList = testList([testGroup("a", testRows(5)), B], {
    revision: 7,
    videos: VIDEOS,
  }),
  platform: ShortcutPlatform = "macos",
) {
  /** Each call to the main window and each task of the bar, in order. */
  const calls: unknown[] = [];
  const answers: ((answer: AskMainWindowResult<SubtitleEditAnswer>) => void)[] = [];
  const recognizeAnswers: ((
    answer: AskMainWindowResult<SubtitleRecognizeAnswer>,
  ) => void)[] = [];
  const timers: { readonly callback: () => void; readonly delayMs: number }[] = [];
  const schedule = (callback: () => void, delayMs: number) => {
    const timer = { callback, delayMs };
    timers.push(timer);
    return () => {
      const index = timers.indexOf(timer);
      if (index >= 0) {
        timers.splice(index, 1);
      }
    };
  };
  const done = (call: unknown): Promise<SubtitlesWindowCallResult> => {
    calls.push(call);
    return Promise.resolve({ kind: "done" });
  };
  const files = createSubtitleFilesController({
    openFile: () => {
      calls.push("import");
      return Promise.resolve({ kind: "canceled" });
    },
    askExport: ({ form }) => {
      calls.push(`export ${form}`);
      return new Promise(() => undefined);
    },
  });
  const viewport = createSubtitleListViewport(schedule);
  const controller = createSubtitlesWindowController({
    platform,
    files,
    jump: (jump: SubtitleJump) => done(jump),
    runShortcut: ({ action }: SubtitlesShortcut) => done(action),
    askEdit: (request: SubtitleEditRequest) => {
      calls.push(request);
      return new Promise((resolve) => answers.push(resolve));
    },
    askRecognize: (request: SubtitleRecognizeRequest) => {
      calls.push(request);
      return new Promise((resolve) => recognizeAnswers.push(resolve));
    },
    viewport,
    schedule,
  });

  /**
   * The heights of the rows that differ from `ROW_HEIGHT`, the height of the visible part, and whether the
   * element takes no scroll position.
   */
  const page = {
    heights: new Map<number, number>(),
    height: PAGE_HEIGHT,
    isStuck: false,
  };
  /** The revision of the newest list of the main window. */
  let newest = list.revision;
  let scrollTop = 0;
  let drawn = viewport.getView();
  const draw = () => {
    for (let passes = 1; drawn !== viewport.getView(); passes += 1) {
      if (passes > MAX_PASSES) {
        throw new Error("The passes do not end.");
      }
      drawn = viewport.getView();
      viewport.committed(drawn);
    }
  };
  viewport.attach({
    size: () => ({ width: 400, height: page.height }),
    scrollTop: () => scrollTop,
    setScrollTop: (top) => {
      if (!page.isStuck) {
        scrollTop = Math.max(0, Math.min(top, drawn.height - page.height));
      }
    },
    itemHeights: () =>
      Array.from({ length: drawn.end - drawn.first }, (_, index) => {
        const item = drawn.first + index;
        return [item, page.heights.get(item) ?? ROW_HEIGHT] as const;
      }),
  });
  controller.showList(list);
  draw();

  const state = controller.store.getState;
  const press = (
    key: string,
    focus: SubtitlesKeyFocus = "list",
    options: Partial<SubtitlesKeyEvent> = {},
  ) => {
    const taken = controller.pressKey(
      {
        key,
        code: key.length === 1 ? `Key${key.toUpperCase()}` : key,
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
    draw();
    return taken;
  };
  return {
    controller,
    state,
    files,
    calls,
    timers,
    press,
    undo: (focus?: SubtitlesKeyFocus) => press("z", focus, { metaKey: true }),
    /** The texts of the rows on screen. */
    texts: () => {
      const { model } = viewport.getView();
      return Array.from(
        { length: model.rowCount },
        (_, row) => subtitleOfRow(model, row).text,
      );
    },
    /** Presses a button of the mouse on the row, or on no row. `press` names another than the left one. */
    pointerDown: (row: number | null, press: Partial<SubtitlePress> = {}) => {
      controller.press(row, { ...LEFT_PRESS, ...press });
      draw();
    },
    /** Opens the field of the row, and types `draft`. */
    type: (row: number, draft: string) => {
      controller.select(row);
      press("F2");
      controller.typeInField(draft);
    },
    /**
     * Gives the answer to the oldest edit with none, and lets the page act on it. `edited` names the list
     * `revision` for the change. Without that number, it is a list that did not come yet.
     */
    answer: async (
      answer: AskMainWindowResult<SubtitleEditAnswer> | "edited" | "gone",
      revision?: number,
    ) => {
      if (answer === "edited") {
        newest = revision ?? newest + 1;
        answers.shift()?.({
          kind: "answer",
          answer: { kind: "edited", revision: newest },
        });
      } else {
        answers.shift()?.(
          answer === "gone" ? { kind: "answer", answer: { kind: "gone" } } : answer,
        );
      }
      // The answer passes some promises.
      await new Promise((resolve) => setTimeout(resolve));
      draw();
    },
    /** Gives the answer to the oldest request for a recognition, and lets the page act on it. */
    answerRecognize: async (answer: AskMainWindowResult<SubtitleRecognizeAnswer>) => {
      recognizeAnswers.shift()?.(answer);
      await new Promise((resolve) => setTimeout(resolve));
    },
    /** Shows the newest list, which is one after the list on screen when no answer named it. */
    show: (groups: readonly SubtitleGroup[], options: Partial<SubtitleList> = {}) => {
      newest = Math.max(newest, viewport.getView().model.revision + 1);
      controller.showList(
        testList(groups, { revision: newest, videos: VIDEOS, ...options }),
      );
      draw();
    },
    /** Gives the current row of the list on screen. */
    showCurrent: (row: number) => {
      controller.showCurrent({
        revision: viewport.getView().model.revision,
        row,
        recognition: null,
      });
      draw();
    },
    /** Moves the list as the user does. */
    scrollTo: (row: number) => {
      scrollTop = row * ROW_HEIGHT;
      viewport.scrolled();
      draw();
    },
    /** True while a scroll of the user runs. */
    isSettling: () => timers.some(({ delayMs }) => delayMs === SETTLE_MS),
    /** Lets the scroll of the user end. */
    settle: () => {
      const index = timers.findIndex(({ delayMs }) => delayMs === SETTLE_MS);
      const [timer] = timers.splice(index, 1);
      timer.callback();
      draw();
    },
    /** Changes the sizes on the page. */
    resize: (change: (sizes: typeof page) => void) => {
      change(page);
      viewport.resized();
      draw();
    },
    /** Shows the line of the cursor as the field does, after `change` of the sizes on the page. */
    showCursor: (cursorTop: number, change?: (sizes: typeof page) => void) => {
      change?.(page);
      controller.showInField(cursorTop, cursorTop + ROW_HEIGHT);
      draw();
    },
    top: () => scrollTop / ROW_HEIGHT,
    isInDocument: (row: number) => {
      const { first, end } = viewport.getView();
      return row >= first && row < end;
    },
  };
}

/** The request for the text of a row that `testRows` gives. */
const editOf = (clipId: string, startMs: number, text: string | null) => ({
  kind: "edit",
  clipId,
  subtitles: clipId === "b" ? 2 : 1,
  startMs,
  endMs: startMs + 1000,
  text,
});

/** Five rows, with other texts for some of them. */
const rowsWith = (texts: Readonly<Record<number, string>>) =>
  testRows(5).map((row, index) => ({ ...row, text: texts[index] ?? row.text }));

/** Five rows without some of them. */
const without = (...gone: readonly number[]) =>
  testRows(5).filter((_, index) => !gone.includes(index));

describe("the field", () => {
  it("opens on the selected row with its text, and F2 does nothing with no selection", () => {
    const { controller, state, press } = setUp();
    expect(press("F2")).toBe(true);
    expect(state().field).toBeNull();
    controller.select(6);
    expect(press("F2")).toBe(true);
    expect(state().field).toMatchObject({
      cue: { clipId: "b", subtitles: 2, startMs: 2000, endMs: 3000 },
      row: 6,
      before: "at 2000",
      draft: "at 2000",
      isSaving: false,
    });
  });

  it("opens from the menu on the row of the menu, and takes no key while the menu is open", () => {
    const { controller, state, press } = setUp();
    controller.openMenu(2, 0, 0);
    controller.chooseFromMenu("editText");
    expect(state().field?.row).toBe(2);
    expect(press("Enter", "field")).toBe(false);
    controller.closeMenu();
    expect(state().field?.row).toBe(2);
    expect(press("Escape", "field")).toBe(true);
    expect(state().field).toBeNull();
  });

  it("scrolls to a selected row that is out of view, and not to one in view", () => {
    const { controller, state, press, scrollTo, top } = setUp(
      testList([testGroup("a", testRows(200))], { revision: 7 }),
    );
    controller.select(3);
    press("F2");
    expect(top()).toBe(0);
    press("Escape", "field");
    scrollTo(100);
    press("F2");
    expect(state().field?.row).toBe(3);
    expect(top()).toBe(3);
  });

  it("sends the clean text one time with Enter, and takes no input until the answer", async () => {
    const { controller, state, calls, type, press, answer, texts } = setUp();
    type(1, "  new\ttext \n\n");
    press("Enter", "field");
    expect(calls).toEqual([editOf("a", 2000, "new text")]);
    expect(state().field).toMatchObject({ isSaving: true });
    controller.typeInField("more");
    controller.saveField();
    expect(press("Enter", "field")).toBe(false);
    expect(press("Backspace", "field")).toBe(false);
    expect(state().field?.draft).toBe("  new\ttext \n\n");
    expect(calls).toHaveLength(1);
    await answer("edited");
    expect(state()).toMatchObject({ field: null, selected: 1, editFailure: null });
    expect(texts()[1]).toBe("new text");
  });

  it("closes and sends nothing when the clean text did not change, and with Escape", () => {
    const { state, calls, type, press, controller } = setUp();
    type(1, "at 2000 \n");
    press("Enter", "field");
    expect(state().field).toBeNull();
    type(1, "other");
    press("Escape", "field");
    expect(state().field).toBeNull();
    type(1, "other");
    controller.typeInField("at 2000");
    controller.saveField();
    expect(state().field).toBeNull();
    expect(calls).toEqual([]);
  });

  it("deletes the subtitle when the user removed its text", async () => {
    const { state, calls, type, press, answer, texts } = setUp();
    type(1, " \n");
    press("Enter", "field");
    expect(calls).toEqual([editOf("a", 2000, null)]);
    await answer("edited");
    expect(state()).toMatchObject({ field: null, selected: 1, editFailure: null });
    expect(texts().slice(0, 3)).toEqual(["at 0", "at 4000", "at 6000"]);
  });

  it("saves when a scroll takes its row out of the document, and comes back after a failure", async () => {
    const { state, calls, type, scrollTo, answer, isInDocument, top } = setUp(
      testList([testGroup("a", testRows(300))], { revision: 7 }),
    );
    type(5, "new");
    scrollTo(8);
    // The row is out of view and in the document.
    expect(isInDocument(5)).toBe(true);
    expect(calls).toEqual([]);
    scrollTo(150);
    expect(isInDocument(5)).toBe(false);
    expect(calls).toEqual([editOf("a", 10_000, "new")]);
    await answer(FAILURES[0][0]);
    expect(isInDocument(5)).toBe(true);
    expect(top()).toBe(5);
    expect(state().field).toMatchObject({ row: 5, draft: "new", isSaving: false });
  });

  it("closes when a scroll takes a row with the old text out of the document", () => {
    const { controller, state, calls, press, scrollTo } = setUp(
      testList([testGroup("a", testRows(300))], { revision: 7 }),
    );
    controller.select(5);
    press("F2");
    scrollTo(150);
    expect(state().field).toBeNull();
    expect(calls).toEqual([]);
  });

  it("stays open while its row loses its height, also with no text left", async () => {
    const { controller, state, calls, press, showCursor, answer, isInDocument, top } =
      setUp(testList([testGroup("a", testRows(300))], { revision: 7 }));
    controller.select(5);
    press("F2");
    controller.typeInField("line\n".repeat(249));
    showCursor(4968, ({ heights }) => heights.set(5, 5000));
    expect(top()).toBeGreaterThan(100);
    controller.typeInField("");
    showCursor(0, ({ heights }) => heights.delete(5));
    expect(isInDocument(5)).toBe(true);
    expect(state().field).toMatchObject({ row: 5, draft: "", isSaving: false });
    expect(calls).toEqual([]);
    // The user types another text.
    controller.typeInField("new");
    press("Enter", "field");
    expect(calls).toEqual([editOf("a", 10_000, "new")]);
    await answer("edited");
    expect(state().field).toBeNull();
  });

  it.each([
    ["after a scroll", true],
    ["in the last moment of a scroll", false],
  ])(
    "stays open when a new size takes its row out of the document %s, and comes back in view",
    (_, isScrollOver) => {
      const { state, calls, type, scrollTo, settle, resize, isInDocument, top } = setUp(
        testList([testGroup("a", testRows(300))], { revision: 7 }),
      );
      type(5, "");
      scrollTo(20);
      scrollTo(25);
      if (isScrollOver) {
        settle();
      }
      expect(isInDocument(5)).toBe(true);
      // The window gets higher. The list then chooses its items again, and the row is too far above.
      resize((sizes) => {
        sizes.height = 900;
      });
      expect(isInDocument(5)).toBe(true);
      expect(top()).toBe(5);
      expect(state().field).toMatchObject({ row: 5, draft: "", isSaving: false });
      expect(calls).toEqual([]);
      // The next scroll of the user saves it again.
      scrollTo(150);
      expect(calls).toEqual([editOf("a", 10_000, null)]);
    },
  );

  it("does not come back into view after the next scroll closed it", async () => {
    const { controller, state, calls, press, scrollTo, settle, resize, answer, top } =
      setUp(testList([testGroup("a", testRows(300))], { revision: 7 }));
    controller.select(5);
    press("F2");
    scrollTo(20);
    scrollTo(25);
    resize((sizes) => {
      sizes.height = 900;
    });
    expect(top()).toBe(5);
    scrollTo(150);
    expect(state().field).toBeNull();
    settle();
    expect(top()).toBe(150);
    // The same after a save that failed.
    controller.select(5);
    press("F2");
    controller.typeInField("new");
    scrollTo(150);
    await answer(FAILURES[0][0]);
    expect(top()).toBe(5);
    scrollTo(100);
    settle();
    expect(top()).toBe(100);
    expect(calls).toHaveLength(2);
  });

  it("does not come back into view after a new list and the next scroll", () => {
    const { controller, state, press, scrollTo, settle, show, isInDocument, top } =
      setUp(testList([testGroup("a", testRows(50)), B], { revision: 7 }));
    controller.select(52);
    press("F2");
    scrollTo(40);
    // The rows on screen stay at their place, and 500 rows come between them and the field.
    show([testGroup("a", testRows(50)), testGroup("c", testRows(500), null, 3), B]);
    expect(state().field?.row).toBe(552);
    expect(isInDocument(552)).toBe(true);
    scrollTo(100);
    expect(state().field).toBeNull();
    settle();
    expect(top()).toBe(100);
  });

  it("goes back one time for a change, so the passes end", () => {
    const { state, calls, type, scrollTo, settle, resize, isInDocument, top } = setUp(
      testList([testGroup("a", testRows(300))], { revision: 7 }),
    );
    type(5, "typed");
    scrollTo(20);
    scrollTo(25);
    settle();
    resize((sizes) => {
      sizes.height = 900;
      sizes.isStuck = true;
    });
    expect(isInDocument(5)).toBe(false);
    expect(state().field).toMatchObject({ row: 5, draft: "typed", isSaving: false });
    // The next change tries it again.
    resize((sizes) => {
      sizes.height = 1500;
      sizes.isStuck = false;
    });
    expect(isInDocument(5)).toBe(true);
    expect(top()).toBe(5);
    expect(calls).toEqual([]);
  });

  it("stays open when the end of the content moves the list before the new size is known", () => {
    const { state, calls, type, scrollTo, resize, isInDocument } = setUp(
      testList([testGroup("a", testRows(300))], { revision: 7 }),
    );
    type(299, "");
    resize((sizes) => {
      sizes.height = 1600;
      // The web view cannot keep the place with that height, and its scroll event comes first.
      scrollTo(300 - 1600 / ROW_HEIGHT);
    });
    expect(isInDocument(299)).toBe(true);
    expect(state().field).toMatchObject({ row: 299, draft: "", isSaving: false });
    expect(calls).toEqual([]);
  });

  it("keeps the scroll that waits when a new size moves the list", () => {
    const { controller, state, press, top, showCurrent, scrollTo, settle, resize } =
      setUp(testList([testGroup("a", testRows(100))], { revision: 7 }));
    scrollTo(90);
    settle();
    showCurrent(95);
    controller.select(97);
    press("F2");
    showCurrent(30);
    resize((sizes) => {
      sizes.height = 1600;
      // The web view cannot keep the place with that height, and its scroll event comes first.
      scrollTo(50);
    });
    expect(state().follows).toBe(true);
    press("Escape", "field");
    // A quarter of 50 rows is above the current one.
    expect(top()).toBe(17.5);
  });

  it("looks at the current subtitle again when a failure moves the list", async () => {
    const {
      state,
      type,
      press,
      scrollTo,
      settle,
      isSettling,
      answer,
      showCurrent,
      top,
    } = setUp(testList([testGroup("a", testRows(300))], { revision: 7 }));
    showCurrent(5);
    type(5, "new");
    scrollTo(150);
    settle();
    expect(state().follows).toBe(false);
    await answer(FAILURES[0][0]);
    expect(state().follows).toBe(true);
    // The current subtitle changes during the next save, and the scroll to it waits until the field closes.
    scrollTo(150);
    showCurrent(155);
    expect(state().follows).toBe(true);
    showCurrent(200);
    await answer(FAILURES[0][0]);
    expect(isSettling()).toBe(false);
    expect(top()).toBe(5);
    press("Escape", "field");
    expect(top()).toBe(197.5);
  });

  it("follows again when the line of the cursor brings the current subtitle into view", async () => {
    const {
      state,
      type,
      press,
      scrollTo,
      settle,
      resize,
      answer,
      showCurrent,
      showCursor,
      top,
    } = setUp(testList([testGroup("a", testRows(300))], { revision: 7 }));
    showCurrent(5);
    type(5, "new");
    // The row stays in the document.
    scrollTo(12);
    settle();
    expect(state()).toMatchObject({ follows: false, field: { isSaving: false } });
    press("Enter", "field");
    // While the field takes no input, it shows no line.
    showCursor(0);
    expect(top()).toBe(12);
    await answer(FAILURES[0][0]);
    showCursor(0);
    expect(top()).toBe(5);
    expect(state().follows).toBe(true);
    press("Escape", "field");
    showCurrent(30);
    expect(top()).toBe(27.5);
    // The line of the cursor of a long text takes the current subtitle out of view.
    type(22, "new");
    showCursor(12 * ROW_HEIGHT, ({ heights }) => heights.set(22, 13 * ROW_HEIGHT));
    expect(top()).toBe(25);
    expect(state().follows).toBe(true);
    press("Escape", "field");
    resize(({ heights }) => heights.delete(22));
    showCurrent(60);
    expect(top()).toBe(57.5);
  });

  it("does not make the list follow again when the list does not scroll", () => {
    const { state, type, scrollTo, settle, showCursor, showCurrent, top } = setUp(
      testList([testGroup("a", testRows(300))], { revision: 7 }),
    );
    showCurrent(50);
    scrollTo(20);
    settle();
    type(21, "new");
    const lastLine = 11 * ROW_HEIGHT;
    // This scroll does not bring the current subtitle into view.
    showCursor(lastLine, ({ heights }) => heights.set(21, 12 * ROW_HEIGHT));
    expect(top()).toBe(23);
    expect(state().follows).toBe(false);
    // The new height does, and that is no scroll (ADR 091).
    showCursor(lastLine, (sizes) => {
      sizes.height = 45 * ROW_HEIGHT;
    });
    expect(top()).toBe(23);
    expect(state().follows).toBe(false);
  });

  it("stays in view after a scroll with a key in it when a save failed", async () => {
    const {
      state,
      type,
      press,
      scrollTo,
      settle,
      isSettling,
      answer,
      isInDocument,
      top,
    } = setUp(testList([testGroup("a", testRows(300))], { revision: 7 }));
    type(13, "new");
    scrollTo(42);
    expect(state().field).toMatchObject({ isSaving: true });
    press("Home");
    expect(top()).toBe(0);
    // The momentum goes on.
    scrollTo(50);
    expect(isInDocument(13)).toBe(false);
    await answer(FAILURES[0][0]);
    expect(top()).toBe(13);
    expect(isSettling()).toBe(false);
    expect(state().field).toMatchObject({ row: 13, draft: "new", isSaving: false });
    // The rest of the momentum does not bring the row of the key back.
    scrollTo(12);
    settle();
    expect(top()).toBe(12);
    expect(state().field).toMatchObject({ row: 13, isSaving: false });
  });

  it("does not end the following when it comes back during the scroll that started it", async () => {
    const {
      state,
      type,
      press,
      scrollTo,
      settle,
      isSettling,
      answer,
      showCurrent,
      top,
    } = setUp(testList([testGroup("a", testRows(300))], { revision: 7 }));
    showCurrent(45);
    scrollTo(0);
    settle();
    type(5, "new");
    expect(state().follows).toBe(false);
    scrollTo(42);
    expect(state()).toMatchObject({ follows: true, field: { isSaving: true } });
    await answer(FAILURES[0][0]);
    expect(top()).toBe(5);
    // The scroll to the field is the end of that scroll, so no other look at the current row comes.
    expect(isSettling()).toBe(false);
    expect(state().follows).toBe(true);
    press("Escape", "field");
    showCurrent(60);
    expect(top()).toBe(57.5);
  });

  it("does not end the following when it comes back at the end of the scroll", () => {
    const { state, type, scrollTo, settle, resize, showCurrent, top } = setUp(
      testList([testGroup("a", testRows(300))], { revision: 7 }),
    );
    showCurrent(35);
    scrollTo(0);
    settle();
    type(5, "new");
    scrollTo(20);
    scrollTo(32.5);
    expect(state()).toMatchObject({ follows: true, field: { isSaving: false } });
    resize((sizes) => {
      // The end of the scroll is the first to see the new height, which takes the row out of the document.
      sizes.height += 16;
      settle();
    });
    expect(top()).toBe(5);
    expect(state().follows).toBe(true);
  });

  it("holds the scroll to the current subtitle until it closes", () => {
    const { controller, press, top, showCurrent } = setUp(
      testList([testGroup("a", testRows(100))], { revision: 7 }),
    );
    showCurrent(3);
    controller.select(2);
    press("F2");
    showCurrent(30);
    expect(top()).toBe(0);
    press("Escape", "field");
    expect(top()).toBe(27.5);
  });
});

describe("a new list while the field is open", () => {
  it.each([
    [
      "does not follow again when the current subtitle is",
      "out of view",
      105,
      85,
      false,
    ],
    ["follows again when the current subtitle is", "in view", 124, 104, true],
  ])("%s %s at the new place of the field", (_, _place, before, current, follows) => {
    const [a, b, c] = [
      testGroup("a", testRows(5)),
      testGroup("b", testRows(20)),
      testGroup("c", testRows(100)),
    ];
    const { state, type, show, showCurrent, scrollTo, settle } = setUp(
      testList([a, b, c], { revision: 7 }),
    );
    showCurrent(before);
    scrollTo(0);
    settle();
    type(6, "new");
    expect(state()).toMatchObject({ follows: false, field: { row: 6 } });
    show([a, c, b]);
    expect(state()).toMatchObject({ field: { row: 106 }, current, follows });
  });

  it("does not follow again for a subtitle that is not current any more", () => {
    const [a, b] = [testGroup("a", testRows(100)), testGroup("b", testRows(100))];
    const { controller, state, type, press, show, showCurrent, scrollTo, settle, top } =
      setUp(testList([a, b], { revision: 7 }));
    showCurrent(109);
    type(100, "new");
    scrollTo(88);
    settle();
    expect(state()).toMatchObject({ follows: false, field: { row: 100 } });
    // The row that is current now comes before its list.
    controller.showCurrent({ revision: 8, row: 10, recognition: null });
    show([b, a]);
    expect(top()).toBe(0);
    expect(state()).toMatchObject({ current: 10, follows: false, field: { row: 0 } });
    press("Escape", "field");
    expect(top()).toBe(0);
  });

  it.each([
    ["lost", "one\ntwo\nthree", ROW_HEIGHT, true],
    ["got", "one", ROW_HEIGHT + 40, false],
  ])(
    "follows by the height of the field when the text %s two lines",
    (_, text, height, follows) => {
      const [a, b] = [
        testGroup("a", testRows(100)),
        testGroup(
          "b",
          testRows(100).map((row, index) => (index === 0 ? { ...row, text } : row)),
        ),
      ];
      const { state, type, show, showCurrent, scrollTo, settle, resize, top } = setUp(
        testList([a, b], { revision: 7 }),
      );
      // The last row in view when the field is at the top and has one line.
      showCurrent(109);
      type(100, "new");
      scrollTo(88);
      settle();
      expect(state()).toMatchObject({ follows: false, field: { row: 100 } });
      // The new list has only the saved text, so its first heights are not those of the field.
      resize(({ heights }) => heights.set(0, height));
      show([b, a]);
      expect(top()).toBe(0);
      expect(state()).toMatchObject({ current: 9, follows, field: { row: 0 } });
    },
  );

  it("keeps the field on its cue with the typed text, also when the text of the cue changed", async () => {
    const { controller, state, type, show, calls, answer, texts } = setUp();
    type(6, "typed");
    // An Undo of the main window gave the cue another text, and the first video lost a subtitle.
    show([
      testGroup("a", testRows(4)),
      testGroup("b", rowsWith({ 1: "from the undo" }), null, 2),
    ]);
    expect(state()).toMatchObject({
      selected: 5,
      field: { row: 5, before: "at 2000", draft: "typed" },
      editFailure: null,
    });
    controller.saveField();
    expect(calls).toEqual([editOf("b", 2000, "typed")]);
    await answer("edited");
    expect(texts()[5]).toBe("typed");
  });

  it("compares the text with that of the open", () => {
    const { controller, state, press, show, calls } = setUp();
    controller.select(1);
    press("F2");
    show([testGroup("a", rowsWith({ 1: "from the undo" })), B]);
    press("Enter", "field");
    expect(state().field).toBeNull();
    expect(calls).toEqual([]);
  });

  it("closes the field when the cue is gone, and says so", () => {
    for (const groups of [
      [B],
      [testGroup("a", [testRow(0)]), B],
      // The other audio track has a cue with the same times.
      [testGroup("a", testRows(5), null, 3), B],
    ]) {
      const { state, type, show, calls } = setUp();
      type(1, "typed");
      show(groups);
      expect(state()).toMatchObject({ field: null, editFailure: { step: "gone" } });
      expect(calls).toEqual([]);
    }
  });

  it("closes the field with no notice when the cue is gone and the text is the old one", () => {
    const { state, type, show } = setUp();
    type(1, "at 2000 ");
    show([B]);
    expect(state()).toMatchObject({ field: null, editFailure: null });
  });

  it("keeps the row of the field in the document when many rows come above it", () => {
    const { state, type, show, isInDocument, calls } = setUp();
    type(6, "typed");
    show([testGroup("a", testRows(5)), testGroup("c", testRows(500), null, 3), B]);
    expect(state().field).toMatchObject({ row: 506, draft: "typed" });
    expect(isInDocument(506)).toBe(true);
    expect(calls).toEqual([]);
  });
});

describe("the answer to an edit", () => {
  it("shows the new text before the list comes, and the list does not change it", async () => {
    const { type, press, answer, show, texts, state } = setUp();
    type(1, "new");
    press("Enter", "field");
    expect(texts()[1]).toBe("at 2000");
    await answer("edited");
    expect(texts()[1]).toBe("new");
    show([testGroup("a", rowsWith({ 1: "new" })), B]);
    expect(texts()[1]).toBe("new");
    expect(state()).toMatchObject({ field: null, selected: 1 });
  });

  it("closes the field when the list came first, and the list decides the text", async () => {
    const { type, press, answer, show, texts, state } = setUp();
    type(1, "new");
    press("Enter", "field");
    show([testGroup("a", rowsWith({ 1: "new" })), B]);
    expect(state().field).toMatchObject({ row: 1, isSaving: true });
    // An Undo of the main window comes before the answer, which names the list with the edit.
    show([testGroup("a", testRows(5)), B]);
    await answer("edited", 8);
    expect(state().field).toBeNull();
    expect(texts()[1]).toBe("at 2000");
  });

  it("drops a list that is older than the change on screen", async () => {
    const { controller, press, answer, show, texts, state } = setUp();
    controller.select(1);
    press("Delete");
    press("Delete");
    await answer("edited");
    await answer("edited");
    expect(texts()).toHaveLength(8);
    // The list of the first deletion comes only now.
    show([testGroup("a", without(1)), B], { revision: 8 });
    expect(texts()).toHaveLength(8);
    expect(state().selected).toBe(1);
    show([testGroup("a", without(1, 2)), B], { revision: 9 });
    expect(controller.viewport.getView().model.revision).toBe(9);
    expect(texts()).toHaveLength(8);
    expect(state()).toMatchObject({ selected: 1, editFailure: null });
  });

  it("shows the change after a list that the main window made before it", async () => {
    // The main window brought the window forward at that moment, and the list of that open came first.
    const { controller, press, answer, show, texts, state } = setUp();
    controller.select(1);
    press("Delete");
    show([testGroup("a", testRows(5)), B], { revision: 8 });
    expect(state().selected).toBe(1);
    await answer("edited", 9);
    expect(texts()).toHaveLength(9);
    expect(state().selected).toBe(1);
    show([testGroup("a", without(1)), B], { revision: 9 });
    expect(texts()).toHaveLength(9);
    expect(state()).toMatchObject({ selected: 1, editFailure: null });
  });

  it("closes the field after `gone`, and says so", async () => {
    const { type, press, answer, state } = setUp();
    type(1, "new");
    press("Enter", "field");
    await answer("gone");
    expect(state()).toMatchObject({ field: null, editFailure: { step: "gone" } });
  });

  it.each(FAILURES)("keeps the field with the text after %j", async (failed, shown) => {
    const { controller, files, type, press, answer, state, calls } = setUp();
    files.store.setState({ notice: { kind: "imported", count: 1, leftOut: 0 } });
    type(1, "new ");
    press("Enter", "field");
    await answer(failed);
    expect(state().field).toMatchObject({ row: 1, draft: "new ", isSaving: false });
    expect(state().editFailure).toEqual(shown);
    // The page shows one notice.
    expect(files.store.getState().notice).toBeNull();
    // The user corrects the text.
    controller.typeInField("newer");
    press("Enter", "field");
    expect(state().editFailure).toEqual(shown);
    await answer("edited");
    expect(state()).toMatchObject({ field: null, editFailure: null });
    expect(calls).toEqual([editOf("a", 2000, "new"), editOf("a", 2000, "newer")]);
  });

  it("takes a call that throws as work that failed", async () => {
    vi.spyOn(console, "error").mockImplementation(() => undefined);
    const files = createSubtitleFilesController();
    const controller = createSubtitlesWindowController({
      platform: "macos",
      files,
      askEdit: () => Promise.reject(new Error("no bridge")),
    });
    controller.showList(testList([testGroup("a", testRows(2))]));
    controller.openMenu(0, 0, 0);
    controller.chooseFromMenu("delete");
    await new Promise((resolve) => setTimeout(resolve));
    expect(controller.store.getState().editFailure).toEqual({
      step: "work",
      detail: "no bridge",
    });
  });

  it("says nothing when a list without the cue comes during the save, until the answer", async () => {
    for (const [answered, failure] of [
      ["edited", null],
      ["gone", { step: "gone" }],
      ...FAILURES,
    ] as const) {
      const { type, press, answer, show, state } = setUp();
      type(1, "new");
      press("Enter", "field");
      show([B]);
      expect(state().field).toMatchObject({ row: null, isSaving: true });
      expect(state().editFailure).toBeNull();
      await answer(answered);
      expect(state()).toMatchObject({ field: null, editFailure: failure });
    }
  });

  it("takes the notice away with Escape, with the X, and with the next field", async () => {
    const { controller, type, press, answer, state } = setUp();
    const fail = async () => {
      type(1, "new");
      press("Enter", "field");
      await answer(FAILURES[0][0]);
      expect(state().editFailure).not.toBeNull();
    };
    await fail();
    press("Escape", "field");
    expect(state().editFailure).toBeNull();
    await fail();
    controller.closeNotice();
    expect(state()).toMatchObject({ editFailure: null, field: { draft: "new" } });
    press("Escape", "field");

    controller.select(1);
    press("Delete");
    await answer(FAILURES[0][0]);
    press("F2");
    expect(state().editFailure).toBeNull();
  });
});

describe("a deletion", () => {
  it("selects the next row with the answer, and the list after it changes nothing", async () => {
    const { controller, state, calls, press, answer, show, texts } = setUp();
    controller.select(1);
    press("Delete");
    expect(calls).toEqual([editOf("a", 2000, null)]);
    expect(state().selected).toBe(1);
    await answer("edited");
    expect(state().selected).toBe(1);
    expect(texts()).toHaveLength(9);
    expect(texts()[1]).toBe("at 4000");
    show([testGroup("a", without(1)), B]);
    expect(state()).toMatchObject({ selected: 1, editFailure: null });
    expect(texts()).toHaveLength(9);
  });

  it("selects the next row with the list, and the answer after it changes nothing", async () => {
    const { controller, state, press, answer, show, texts } = setUp();
    controller.select(1);
    press("Backspace");
    show([testGroup("a", without(1)), B]);
    expect(state()).toMatchObject({ selected: 1, editFailure: null });
    await answer("edited", 8);
    expect(state()).toMatchObject({ selected: 1, editFailure: null });
    expect(texts()).toHaveLength(9);
  });

  it("does not take a subtitle out again that an Undo brought back before the answer", async () => {
    const { controller, press, answer, show, texts } = setUp();
    controller.select(1);
    press("Delete");
    show([testGroup("a", without(1)), B]);
    show([testGroup("a", testRows(5)), B]);
    await answer("edited", 8);
    expect(texts()).toHaveLength(10);
  });

  it("deletes a subtitle again that an Undo brought back before the answer", async () => {
    const { controller, calls, press, answer, show } = setUp();
    controller.select(1);
    press("Delete");
    show([testGroup("a", without(1)), B]);
    show([testGroup("a", testRows(5)), B]);
    controller.select(1);
    press("Delete");
    await answer("edited", 8);
    expect(calls).toEqual([editOf("a", 2000, null), editOf("a", 2000, null)]);
  });

  it("selects the row before the last one, and shows no row after the only one", async () => {
    const { controller, state, press, answer, texts } = setUp(
      testList([testGroup("a", testRows(2))], { revision: 7 }),
    );
    controller.select(1);
    press("Delete");
    await answer("edited");
    expect(state().selected).toBe(0);
    press("Delete");
    await answer("edited");
    expect(state().selected).toBeNull();
    expect(texts()).toEqual([]);
    // No key asks for a subtitle that is gone.
    expect(press("Delete")).toBe(true);
    expect(state().editFailure).toBeNull();
  });

  it("deletes one subtitle for a held key", () => {
    const { controller, calls, press } = setUp();
    controller.select(1);
    press("Delete");
    press("Delete", "list", { repeat: true });
    press("Delete", "list", { repeat: true });
    expect(calls).toHaveLength(1);
  });

  it("takes one subtitle after another for quick presses", async () => {
    const { controller, state, calls, press, answer } = setUp();
    controller.select(1);
    press("Delete");
    press("Delete");
    press("Delete");
    expect(calls).toHaveLength(1);
    // No list comes between the answers.
    await answer("edited");
    await answer("edited");
    await answer("edited");
    expect(calls).toEqual([
      editOf("a", 2000, null),
      editOf("a", 4000, null),
      editOf("a", 6000, null),
    ]);
    // "at 8000" of the first video has the row now.
    expect(state().selected).toBe(1);
  });

  it("takes the subtitles before the last one for quick presses at the end", async () => {
    const { controller, state, calls, press, answer } = setUp(
      testList([testGroup("a", testRows(3))], { revision: 7 }),
    );
    controller.select(2);
    for (let presses = 0; presses < 5; presses += 1) {
      press("Backspace");
    }
    await answer("edited");
    await answer("edited");
    await answer("edited");
    expect(calls).toEqual([
      editOf("a", 4000, null),
      editOf("a", 2000, null),
      editOf("a", 0, null),
    ]);
    expect(state()).toMatchObject({ selected: null, editFailure: null });
  });

  it("takes the subtitle that was selected at the press, not the one at its turn", async () => {
    const { controller, state, calls, press, answer } = setUp();
    controller.select(1);
    press("Delete");
    press("ArrowUp");
    press("Delete");
    controller.select(6);
    press("Delete");
    press("ArrowDown");
    expect(state().selected).toBe(7);
    await answer("edited");
    await answer("edited");
    await answer("edited");
    expect(calls).toEqual([
      editOf("a", 2000, null),
      editOf("a", 0, null),
      editOf("b", 2000, null),
    ]);
    // "at 4000" of the second video, after three rows went above it.
    expect(state().selected).toBe(4);
  });

  it("counts for a key also when a list does not have the subtitle for a moment", async () => {
    const { controller, state, calls, press, answer, show } = setUp();
    controller.select(0);
    press("Delete");
    press("Delete");
    press("Delete");
    // An Undo brought other subtitles back, and the list was cut before the third one.
    show([testGroup("a", without(2)), B]);
    await answer("edited", 9);
    show([testGroup("a", without(0)), B]);
    expect(state().selected).toBe(0);
    press("F2");
    await answer("edited", 10);
    show([testGroup("a", without(0, 1)), B]);
    await answer("edited", 11);
    expect(calls).toEqual([
      editOf("a", 0, null),
      editOf("a", 2000, null),
      editOf("a", 4000, null),
    ]);
    expect(state()).toMatchObject({ field: { before: "at 6000" }, editFailure: null });
  });

  it("gives Enter the subtitle after it", async () => {
    const { controller, calls, press, answer, show } = setUp();
    controller.select(1);
    press("Delete");
    press("Enter");
    controller.select(7);
    await answer("edited");
    show([testGroup("a", without(1)), B]);
    expect(calls.slice(1)).toEqual([{ revision: 8, row: 1 }]);
  });

  it.each(FAILURES)("changes nothing after %j, and says why", async (failed, shown) => {
    const { controller, state, press, answer, texts } = setUp();
    controller.select(1);
    press("Delete");
    await answer(failed);
    expect(state()).toMatchObject({ selected: 1, field: null, editFailure: shown });
    expect(texts()).toHaveLength(10);
  });

  it("does nothing for the menu of a subtitle that the user deleted a moment before", async () => {
    const { controller, calls, state, press, answer } = setUp();
    controller.select(1);
    press("Delete");
    controller.openMenu(1, 0, 0);
    controller.chooseFromMenu("delete");
    controller.closeMenu();
    await answer("edited");
    expect(calls).toHaveLength(1);
    expect(state().editFailure).toBeNull();
  });

  it("scrolls to a selected row that is out of view", () => {
    const { controller, press, scrollTo, top } = setUp(
      testList([testGroup("a", testRows(200))], { revision: 7 }),
    );
    controller.select(3);
    scrollTo(100);
    press("Delete");
    expect(top()).toBe(3);
  });

  it("puts the mark of the current subtitle on the right row before the list comes", async () => {
    const { controller, state, press, answer } = setUp();
    controller.showCurrent({ revision: 7, row: 5, recognition: null });
    controller.select(1);
    press("Delete");
    await answer("edited");
    press("Delete");
    await answer("edited");
    expect(state().current).toBe(3);
    // The number counts in the last list, which still has the two rows.
    controller.showCurrent({ revision: 7, row: 6, recognition: null });
    expect(state().current).toBe(4);
    controller.showCurrent({ revision: 7, row: 0, recognition: null });
    expect(state().current).toBe(0);
    controller.showCurrent({ revision: 7, row: 2, recognition: null });
    expect(state().current).toBeNull();
  });
});

describe("a subtitle of a video with two clips", () => {
  /** The rows 0 to 2 and 8 to 10 are the same subtitles. */
  const TWO_CLIPS = testList(
    [testGroup("a", testRows(3)), B, testGroup("c", testRows(3))],
    {
      revision: 7,
      videos: VIDEOS,
    },
  );

  it("gets its new text in each clip before the list comes", async () => {
    const { type, press, answer, texts, state } = setUp(TWO_CLIPS);
    type(9, "new");
    press("Enter", "field");
    await answer("edited");
    expect([1, 9].map((row) => texts()[row])).toEqual(["new", "new"]);
    expect(texts().filter((text) => text === "new")).toHaveLength(2);
    expect(state()).toMatchObject({ selected: 9, field: null });
  });

  it("goes from each clip, and the marks stay on their subtitles", async () => {
    const { controller, press, answer, texts, state, showCurrent } = setUp(TWO_CLIPS);
    showCurrent(10);
    controller.select(8);
    press("Delete");
    await answer("edited");
    expect(texts().slice(0, 2)).toEqual(["at 2000", "at 4000"]);
    expect(texts().slice(7)).toEqual(["at 2000", "at 4000"]);
    expect(state()).toMatchObject({ selected: 7, current: 8 });
    // The numbers count in the last list, which has the subtitle in the rows 0 and 8.
    for (const [row, current] of [
      [9, 7],
      [8, null],
      [2, 1],
      [0, null],
      [3, 2],
    ] as const) {
      controller.showCurrent({ revision: 7, row, recognition: null });
      expect(state().current, String(row)).toBe(current);
    }
  });

  it("goes for a key in the other clip when the clip of a deletion that waits is gone", async () => {
    const { controller, calls, type, press, answer, show } = setUp(TWO_CLIPS);
    type(4, "new");
    controller.select(1);
    press("Delete");
    show([
      testGroup("b", rowsWith({ 1: "new" }), null, 2),
      testGroup("c", testRows(3)),
    ]);
    // The same subtitle.
    controller.select(6);
    press("Delete");
    await answer("edited", 8);
    expect(calls.slice(1)).toEqual([editOf("c", 2000, null)]);
  });

  it("is not the next subtitle for a quick press", async () => {
    const { controller, calls, press, answer, texts, state } = setUp(
      testList([testGroup("a", testRows(2)), testGroup("c", testRows(2))], {
        revision: 7,
      }),
    );
    controller.select(3);
    press("Delete");
    press("Delete");
    press("Delete");
    await answer("edited");
    expect(texts()).toEqual(["at 0", "at 0"]);
    expect(state().selected).toBe(1);
    await answer("edited");
    expect(calls).toEqual([editOf("c", 2000, null), editOf("c", 0, null)]);
    expect(texts()).toEqual([]);
    expect(state()).toMatchObject({ selected: null, editFailure: null });
  });
});

describe("the order", () => {
  it("sends what the user did after an edit in its order after `edited`", async () => {
    const { controller, calls, type, press, undo, answer } = setUp();
    type(1, "new");
    press("Enter", "field");
    undo("field");
    press("i");
    controller.exportAs({ kind: "export", form: "editedVideo" });
    expect(calls).toEqual([editOf("a", 2000, "new")]);
    await answer("edited");
    expect(calls.slice(1)).toEqual(["undo", "markIn", "export editedVideo"]);
  });

  it.each(["gone" as const, ...FAILURES.map(([failed]) => failed)])(
    "drops them after %j",
    async (failed) => {
      const { controller, state, calls, press, undo, answer } = setUp();
      controller.select(1);
      press("Delete");
      undo();
      press("Enter");
      controller.importFor(VIDEOS[0]);
      press("Delete");
      press("F2");
      await answer(failed);
      expect(calls).toHaveLength(1);
      expect(state().field).toBeNull();
      // Each later request runs, and a key acts on the selected subtitle again.
      undo();
      press("Delete");
      expect(calls.slice(1)).toEqual(["undo", editOf("a", 2000, null)]);
    },
  );

  it("saves an open field before each request", async () => {
    for (const request of ["import", "export", "menu"] as const) {
      const { controller, state, calls, type, answer } = setUp();
      type(1, "new");
      switch (request) {
        case "import":
          controller.importFor(VIDEOS[0]);
          break;
        case "export":
          controller.setBarMenu("export", true);
          controller.chooseFromBarMenu("export", () => {
            controller.exportAs({ kind: "export", form: "editedVideo" });
          });
          break;
        case "menu":
          controller.openMenu(3, 0, 0);
          controller.chooseFromMenu("delete");
          break;
      }
      expect(calls, request).toEqual([editOf("a", 2000, "new")]);
      expect(state().field?.isSaving).toBe(true);
      await answer("edited");
      expect(calls.slice(1), request).toEqual([
        {
          import: "import",
          export: "export editedVideo",
          menu: editOf("a", 6000, null),
        }[request],
      ]);
    }
  });

  it("opens the next field only after the answer, on the row that was selected at the press", async () => {
    const { state, type, press, answer } = setUp();
    type(1, "new");
    press("Enter", "field");
    press("ArrowDown");
    press("F2");
    expect(state().field?.row).toBe(1);
    await answer("edited");
    expect(state()).toMatchObject({ selected: 2, field: { row: 2, draft: "at 4000" } });
  });

  it("takes each key and does nothing while a field waits to open", async () => {
    const { controller, state, calls, press, answer } = setUp();
    controller.select(1);
    press("Delete");
    press("F2");
    // The user already types the new text.
    for (const key of ["Backspace", "Delete", "ArrowDown", "Enter", "F2", " ", "i"]) {
      expect(press(key), key).toBe(true);
    }
    expect(press("I", "list", { shiftKey: true })).toBe(true);
    // The keys with Cmd or Ctrl have their usual meaning.
    expect(press("Backspace", "list", { metaKey: true })).toBe(false);
    expect(press("q", "list", { metaKey: true })).toBe(false);
    await answer("edited");
    expect(state()).toMatchObject({ selected: 1, field: { row: 1, draft: "at 4000" } });
    expect(calls).toEqual([editOf("a", 2000, null)]);
    // The field has the keys now.
    expect(press("Backspace", "field")).toBe(false);
    expect(press("Escape", "field")).toBe(true);
    expect(press("Backspace")).toBe(true);
    expect(calls.slice(1)).toEqual([editOf("a", 4000, null)]);
  });

  it.each<readonly [string, (controller: SubtitlesWindowController) => void]>([
    [
      "a press on a row",
      ({ press }) => {
        press(4, LEFT_PRESS);
      },
    ],
    [
      "the menu of a subtitle",
      ({ openMenu, closeMenu }) => {
        openMenu(4, 0, 0);
        closeMenu();
      },
    ],
    [
      "a menu of the bar",
      ({ setBarMenu }) => {
        setBarMenu("export", true);
        setBarMenu("export", false);
      },
    ],
    [
      "a later request",
      ({ exportAs }) => {
        exportAs({ kind: "export", form: "editedVideo" });
      },
    ],
  ])("does not open a field after %s", async (_, act) => {
    const { controller, state, press, answer } = setUp();
    controller.select(1);
    press("Delete");
    press("F2");
    act(controller);
    // The keys act on the list again.
    press("ArrowDown");
    const { selected } = state();
    await answer("edited");
    expect(state().field).toBeNull();
    expect(state().selected).toBe((selected ?? NaN) - 1);
  });

  it("sends Undo while a field waits to open, and drops the open", async () => {
    const { controller, state, calls, press, undo, answer } = setUp();
    controller.select(1);
    press("Delete");
    press("F2");
    expect(undo()).toBe(true);
    await answer("edited");
    expect(calls.slice(1)).toEqual(["undo"]);
    expect(state().field).toBeNull();
  });

  it("forgets a Delete and an F2 during an export, also while a jump waits for its list", async () => {
    const { controller, calls, type, press, answer, show } = setUp();
    type(1, "new");
    press("Enter", "field");
    controller.exportAs({ kind: "export", form: "editedVideo" });
    await answer("edited");
    press("Enter");
    press("Delete");
    press("F2");
    // Both keys did nothing, so the later keys act on the same subtitle.
    press("Enter");
    press("i");
    show([testGroup("a", rowsWith({ 1: "new" })), B]);
    await Promise.resolve();
    const jump = { revision: 8, row: 1 };
    expect(calls.slice(1)).toEqual(["export editedVideo", jump, jump, "markIn"]);
  });

  it("drops the requests after a deletion that an export before it stops", async () => {
    const { controller, state, calls, press, undo, answer } = setUp();
    controller.select(1);
    press("Delete");
    controller.exportAs({ kind: "export", form: "editedVideo" });
    press("Delete");
    press("Enter");
    undo();
    press("F2");
    await answer("edited");
    expect(calls.slice(1)).toEqual(["export editedVideo"]);
    expect(state()).toMatchObject({ selected: 1, field: null, editFailure: null });
    // The keys act on the selected subtitle again.
    controller.showList(testList([testGroup("a", without(1)), B], { revision: 8 }));
    press("Enter");
    expect(calls.slice(2)).toEqual([{ revision: 8, row: 1 }]);
  });

  it("opens no field when an export starts before it, and the keys act again", async () => {
    const { controller, state, calls, press, answer } = setUp();
    controller.select(1);
    press("Delete");
    controller.exportAs({ kind: "export", form: "editedVideo" });
    press("F2");
    expect(press("i")).toBe(true);
    await answer("edited");
    expect(state().field).toBeNull();
    press("i");
    expect(calls.slice(1)).toEqual(["export editedVideo", "markIn"]);
  });

  it("does not start an edit while an export runs, or while the question of an import is open", () => {
    const { controller, state, calls, press, files } = setUp();
    controller.select(1);
    controller.exportAs({ kind: "export", form: "editedVideo" });
    expect(files.store.getState().isRunning).toBe(true);
    press("F2");
    press("Delete");
    controller.openMenu(2, 0, 0);
    controller.chooseFromMenu("editText");
    controller.chooseFromMenu("delete");
    expect(state().field).toBeNull();
    expect(calls).toEqual(["export editedVideo"]);
    controller.closeMenu();
    // An action does not wait for the export.
    press("i");
    expect(calls).toEqual(["export editedVideo", "markIn"]);
  });
});

describe("a press of the pointer", () => {
  const RIGHT = { button: 2, ctrlKey: false };
  const LEFT_WITH_CTRL = { button: 0, ctrlKey: true };

  it("selects the row at once, and saves an open field", () => {
    const { state, type, calls, pointerDown } = setUp();
    pointerDown(3);
    expect(state().selected).toBe(3);
    type(1, "new");
    pointerDown(4);
    expect(state()).toMatchObject({ selected: 4, field: { isSaving: true } });
    expect(calls).toEqual([editOf("a", 2000, "new")]);
  });

  it("changes nothing on no row, and with the middle button", () => {
    const { state, type, calls, pointerDown } = setUp();
    type(1, "new");
    pointerDown(null);
    pointerDown(3, { button: 1 });
    pointerDown(3, { button: 1, ctrlKey: true });
    expect(state()).toMatchObject({ selected: 1, field: { isSaving: false } });
    expect(calls).toEqual([]);
  });

  it("selects its subtitle also when the rows move before the release", async () => {
    const { controller, state, press, pointerDown, answer } = setUp();
    controller.select(1);
    press("Delete");
    // The last row. Its element goes away with the answer, so no click comes for this press.
    pointerDown(9);
    await answer("edited");
    expect(state().selected).toBe(8);
  });

  it.each([
    ["the right button", RIGHT],
    ["the left button with Ctrl", LEFT_WITH_CTRL],
    ["the left button with Ctrl right after a click", { ...LEFT_WITH_CTRL, detail: 2 }],
  ])("opens the menu of its subtitle after %s", async (_, button) => {
    const { controller, state, type, pointerDown, answer } = setUp();
    pointerDown(4);
    type(1, "");
    pointerDown(3, button);
    expect(state().selected).toBe(3);
    await answer("edited");
    // The next subtitle is in row 3 now, and the menu comes at the release on Windows.
    expect(controller.openMenu(3, 40, 50, { ...LEFT_PRESS, ...button })).toBe(true);
    expect(state()).toMatchObject({ selected: 2, menu: { row: 2, x: 40, y: 50 } });
  });

  it("opens the menu also when the release is on no row", async () => {
    const { controller, state, type, pointerDown, answer } = setUp(
      testList([testGroup("a", testRows(3))], { revision: 7 }),
    );
    type(0, "");
    pointerDown(2, RIGHT);
    await answer("edited");
    // The last row went up, and the room below it is empty.
    expect(controller.openMenu(null, 40, 50, RIGHT)).toBe(true);
    expect(state()).toMatchObject({ selected: 1, menu: { row: 1 } });
  });

  it("opens no menu when its subtitle is gone", async () => {
    const { controller, state, type, pointerDown, answer } = setUp();
    type(1, "");
    // The time of the row with the field.
    pointerDown(1, RIGHT);
    await answer("edited");
    // The page takes the event, so the menu of the web view does not open either.
    expect(controller.openMenu(1, 40, 50, RIGHT)).toBe(true);
    expect(state()).toMatchObject({ selected: 1, menu: null });
  });

  it("opens the menu of the row of the event when no press on a row opened it", () => {
    const { controller, state, pointerDown } = setUp();
    // A key or a finger opens this menu. No menu came for the press before it.
    pointerDown(3, RIGHT);
    expect(controller.openMenu(6, 40, 50, LEFT_PRESS)).toBe(true);
    expect(state()).toMatchObject({ selected: 6, menu: { row: 6 } });
    // The next press closes the menu, so it is not on a row.
    pointerDown(null, RIGHT);
    controller.closeMenu();
    expect(controller.openMenu(7, 40, 50, RIGHT)).toBe(true);
    expect(state()).toMatchObject({ selected: 7, menu: { row: 7 } });
    controller.closeMenu();
    expect(controller.openMenu(null, 40, 50, RIGHT)).toBe(false);
    expect(controller.openMenu(null, 40, 50)).toBe(false);
    expect(state().menu).toBeNull();
  });

  it("does not count for the menu of a key", () => {
    const { controller, state, calls, type, pointerDown } = setUp();
    pointerDown(2);
    type(3, "");
    // The event of WebKit for that menu names the right button. In the field, the web view opens its own menu.
    expect(controller.openMenu(null, 40, 50, RIGHT)).toBe(false);
    expect(state()).toMatchObject({ menu: null, field: { row: 3, isSaving: false } });
    expect(calls).toEqual([]);
    expect(controller.openMenu(6, 40, 50, RIGHT)).toBe(true);
    expect(state()).toMatchObject({ selected: 6, menu: { row: 6 } });
  });

  it("counts for one menu, and only until the next press", () => {
    const { controller, state, calls, pointerDown } = setUp();
    pointerDown(3, RIGHT);
    controller.openMenu(3, 40, 50, RIGHT);
    controller.closeMenu();
    controller.openMenu(6, 40, 50, RIGHT);
    expect(state()).toMatchObject({ selected: 6, menu: { row: 6 } });
    controller.closeMenu();
    // The second press of a double click changes nothing else.
    pointerDown(1);
    pointerDown(3, RIGHT);
    pointerDown(1);
    pointerDown(3, RIGHT);
    pointerDown(2, { detail: 2 });
    controller.openMenu(7, 40, 50, RIGHT);
    expect(state()).toMatchObject({ selected: 7, menu: { row: 7 } });
    controller.closeMenu();
    pointerDown(4, RIGHT);
    controller.doubleClick();
    expect(calls).toEqual([]);
  });

  it("takes the left button with Ctrl for a click on Windows", () => {
    const { controller, state, calls, pointerDown } = setUp(undefined, "windows");
    pointerDown(3, LEFT_WITH_CTRL);
    pointerDown(4, { ...LEFT_WITH_CTRL, detail: 2 });
    expect(state().selected).toBe(3);
    controller.doubleClick();
    expect(calls).toEqual([{ revision: 7, row: 3 }]);
    // The key of the menu, while the user holds Ctrl.
    expect(controller.openMenu(null, 40, 50, LEFT_WITH_CTRL)).toBe(false);
  });

  it("selects its row also as the third press at one place", async () => {
    const { controller, state, calls, type, pointerDown, answer } = setUp();
    type(1, "");
    pointerDown(3);
    pointerDown(3, { detail: 2 });
    controller.doubleClick();
    await answer("edited", 8);
    expect(state().selected).toBe(2);
    // The next subtitle is under the pointer now.
    pointerDown(3, { detail: 3 });
    expect(state().selected).toBe(3);
    expect(calls).toEqual([editOf("a", 2000, null)]);
  });

  it("keeps the subtitle of the first press for a double click", async () => {
    const { controller, state, calls, type, pointerDown, answer, show } = setUp();
    type(1, "");
    pointerDown(3);
    // The list comes before the answer, and the next subtitle is under the pointer.
    show([testGroup("a", without(1)), B]);
    pointerDown(3, { detail: 2 });
    expect(state()).toMatchObject({ selected: 2, field: { isSaving: true } });
    controller.doubleClick();
    await answer("edited", 8);
    expect(state()).toMatchObject({ selected: 2, field: null });
    expect(calls.slice(1)).toEqual([{ revision: 8, row: 2 }]);
  });

  it("goes nowhere with a double click when the subtitle of the first press is gone", async () => {
    const { controller, state, calls, type, pointerDown, answer, show } = setUp();
    type(1, "");
    pointerDown(1);
    await answer("edited");
    pointerDown(1, { detail: 2 });
    controller.doubleClick();
    show([testGroup("a", without(1)), B]);
    expect(calls).toEqual([editOf("a", 2000, null)]);
    expect(state().selected).toBe(1);
  });

  it("takes the second press for a double click when the first one was on no row", () => {
    const { controller, state, calls, pointerDown } = setUp();
    pointerDown(4);
    // This press closed a menu.
    pointerDown(null);
    pointerDown(3, { detail: 2 });
    expect(state().selected).toBe(3);
    controller.doubleClick();
    expect(calls).toEqual([{ revision: 7, row: 3 }]);
    // A double click in the field selects a word.
    pointerDown(null);
    pointerDown(null, { detail: 2 });
    controller.doubleClick();
    expect(calls).toHaveLength(1);
  });
});

describe("a jump after an edit", () => {
  it("goes at once with the list on screen while the page shows no change of its own", () => {
    const { controller, calls } = setUp();
    doubleClickRow(controller, 3);
    expect(calls).toEqual([{ revision: 7, row: 3 }]);
  });

  it("goes at once when the list with the edit came before the answer", async () => {
    const { controller, calls, type, answer, show } = setUp();
    type(1, "new");
    doubleClickRow(controller, 3);
    show([testGroup("a", rowsWith({ 1: "new" })), B]);
    await answer("edited", 8);
    expect(calls.slice(1)).toEqual([{ revision: 8, row: 3 }]);
  });

  it("waits for the list that has the edit, and the requests after it wait too", async () => {
    const { controller, calls, type, undo, answer, show } = setUp();
    type(1, " ");
    doubleClickRow(controller, 3);
    undo();
    await answer("edited");
    expect(calls).toHaveLength(1);
    show([testGroup("a", without(1)), B]);
    expect(calls.slice(1)).toEqual([{ revision: 8, row: 2 }]);
    await Promise.resolve();
    expect(calls.slice(2)).toEqual(["undo"]);
  });

  it("waits for the list of the last deletion, not for the one of the first", async () => {
    const { controller, calls, press, answer, show } = setUp();
    controller.select(1);
    press("Delete");
    press("Delete");
    press("Enter");
    await answer("edited");
    await answer("edited");
    show([testGroup("a", without(1)), B], { revision: 8 });
    expect(calls).toHaveLength(2);
    show([testGroup("a", without(1, 2)), B], { revision: 9 });
    expect(calls.slice(2)).toEqual([{ revision: 9, row: 1 }]);
  });

  it("goes nowhere when no list comes, and the requests after it run", async () => {
    const { controller, calls, timers, type, undo, answer, show } = setUp();
    type(1, "new");
    doubleClickRow(controller, 3);
    undo();
    await answer("edited");
    const timer = timers.find(({ delayMs }) => delayMs === LIST_WAIT_MS);
    timer?.callback();
    await Promise.resolve();
    expect(calls.slice(1)).toEqual(["undo"]);
    show([testGroup("a", rowsWith({ 1: "new" })), B]);
    expect(calls.slice(1)).toEqual(["undo"]);
  });
});

describe("a menu that the user opens with the click that saves the field", () => {
  it("stays open on its subtitle with the list of that edit", async () => {
    const { controller, state, calls, type, answer, show } = setUp();
    type(1, "");
    controller.openMenu(3, 40, 50);
    const opening = state().menu?.opening;
    await answer("edited");
    expect(state().menu).toEqual({ opening, row: 2, x: 40, y: 50 });
    show([testGroup("a", without(1)), B]);
    expect(state().menu).toEqual({ opening, row: 2, x: 40, y: 50 });
    controller.chooseFromMenu("goTo");
    expect(calls.slice(1)).toEqual([{ revision: 8, row: 2 }]);
    // Each other list closes it.
    show([testGroup("a", testRows(5)), B]);
    expect(state().menu).toBeNull();
  });

  it("stays open when the list comes before the answer, and closes when its subtitle goes", () => {
    const { controller, state, type, show } = setUp();
    type(1, "new");
    controller.openMenu(3, 40, 50);
    show([testGroup("a", rowsWith({ 1: "new" })), B]);
    expect(state().menu?.row).toBe(3);
    show([testGroup("a", testRows(2)), B]);
    expect(state().menu).toBeNull();
  });

  it("stays open in the bar while the videos are the same", () => {
    const { controller, state, type, show } = setUp();
    type(1, "new");
    controller.setBarMenu("export", true);
    expect(state().field?.isSaving).toBe(true);
    show([testGroup("a", rowsWith({ 1: "new" })), B], {
      videos: VIDEOS.map((video) => ({ ...video })),
    });
    expect(state().barMenu).toBe("export");
    show([B], {
      videos: [{ ...VIDEOS[0], hasSubtitles: false }, VIDEOS[1]],
    });
    expect(state().barMenu).toBeNull();
  });
});

describe("the request for a recognition (ADR 111)", () => {
  const OPENED = { kind: "answer", answer: { kind: "opened" } } as const;
  const refusedWith = (reason: SubtitleRecognizeBlock) =>
    ({ kind: "answer", answer: { kind: "refused", reason } }) as const;
  const FOR_A = { kind: "recognize", sourceId: "A" };

  it("saves an open field first, and the later requests wait for its answer", async () => {
    const { controller, calls, type, undo, answer, answerRecognize } = setUp();
    type(1, "new");
    controller.recognize("A");
    undo();
    expect(calls).toEqual([editOf("a", 2000, "new")]);
    await answer("edited");
    expect(calls.slice(1)).toEqual([FOR_A]);
    await answerRecognize(OPENED);
    expect(calls.slice(1)).toEqual([FOR_A, "undo"]);
  });

  it("names no source for the recognition that runs", () => {
    const { controller, calls } = setUp();
    controller.recognize(null);
    expect(calls).toEqual([{ kind: "recognize", sourceId: null }]);
  });

  it("names the file of the click also while a recognition runs, because the main window decides", () => {
    const { controller, calls } = setUp();
    const recognition = { name: "b.mp4", step: "recognizing", percent: 9 } as const;
    controller.showCurrent({ revision: 7, row: null, recognition });
    controller.recognize("A");
    expect(calls).toEqual([FOR_A]);
  });

  it("does not block the later requests when its answer gets lost", async () => {
    const { controller, calls, state, undo, timers, answerRecognize } = setUp();
    controller.recognize("A");
    undo();
    expect(calls).toEqual([FOR_A]);
    const wait = timers.find(({ delayMs }) => delayMs === RECOGNIZE_WAIT_MS);
    wait?.callback();
    await vi.waitFor(() => {
      expect(calls).toEqual([FOR_A, "undo"]);
    });
    expect(state().recognizeFailure).toEqual({ step: "wait" });
    // A late answer says nothing about the notice.
    await answerRecognize(refusedWith("busy"));
    expect(state().recognizeFailure).toEqual({ step: "wait" });
  });

  it("does nothing while an import or an export runs, also when it starts during the wait", async () => {
    const { controller, calls, type, answer } = setUp();
    type(1, "new");
    controller.exportAs({ kind: "export", form: "editedVideo" });
    controller.recognize("A");
    await answer("edited");
    controller.recognize("A");
    expect(calls.slice(1)).toEqual(["export editedVideo"]);
  });

  it("shows why it opened nothing in the place of each other notice, until one opens", async () => {
    const { controller, state, files, type, press, answer, answerRecognize } = setUp();
    type(1, "x");
    press("Enter", "field");
    await answer("gone");
    expect(state().editFailure).toEqual({ step: "gone" });
    controller.recognize("A");
    await answerRecognize(refusedWith("busy"));
    const busy = { step: "refused", reason: "busy" };
    expect(state()).toMatchObject({ editFailure: null, recognizeFailure: busy });
    // The notice stays during the next request, so it does not go away for a moment.
    controller.recognize("A");
    expect(state().recognizeFailure).toEqual(busy);
    await answerRecognize({
      kind: "failed",
      failure: { code: "noAnswer", detail: "why" },
    });
    expect(state().recognizeFailure).toEqual({
      step: "request",
      code: "noAnswer",
      detail: "why",
    });
    controller.recognize("A");
    await answerRecognize({
      kind: "answer",
      answer: { kind: "failed", detail: "broken" },
    });
    expect(state().recognizeFailure).toEqual({ step: "work", detail: "broken" });
    controller.recognize("A");
    await answerRecognize(OPENED);
    expect(state().recognizeFailure).toBeNull();
    // The notice of a file goes away for the one of the recognition.
    files.store.setState({ notice: { kind: "imported", count: 1, leftOut: 0 } });
    controller.recognize("A");
    await answerRecognize(refusedWith("noAudio"));
    expect(files.store.getState().notice).toBeNull();
    controller.closeNotice();
    expect(state().recognizeFailure).toBeNull();
  });

  it("gives its place to the notice of an edit and to a new import", async () => {
    const { controller, state, press, type, answer, answerRecognize } = setUp();
    controller.recognize("A");
    await answerRecognize(refusedWith("busy"));
    type(1, "x");
    press("Enter", "field");
    await answer("gone");
    expect(state()).toMatchObject({
      editFailure: { step: "gone" },
      recognizeFailure: null,
    });
    controller.recognize("A");
    await answerRecognize(refusedWith("busy"));
    controller.importFor(VIDEOS[0]);
    expect(state().recognizeFailure).toBeNull();
  });

  it("shows no notice when the recognition ended just before the click", async () => {
    const { controller, state, answerRecognize } = setUp();
    controller.recognize(null);
    await answerRecognize(refusedWith("notRunning"));
    expect(state().recognizeFailure).toBeNull();
  });

  it("shows the failure of a call that throws", async () => {
    vi.spyOn(console, "error").mockImplementation(() => undefined);
    const controller = createSubtitlesWindowController({
      platform: "macos",
      files: createSubtitleFilesController(),
      askRecognize: () => Promise.reject(new Error("no shell")),
    });
    controller.recognize("A");
    await new Promise((resolve) => setTimeout(resolve));
    expect(controller.store.getState().recognizeFailure).toMatchObject({
      step: "work",
      detail: expect.stringContaining("no shell") as string,
    });
  });
});

describe("the limit of the text", () => {
  it("belongs to the main window", () => {
    const { calls, type, press } = setUp();
    const long = "x".repeat(MAX_CUE_TEXT_CHARACTERS + 1);
    type(1, long);
    press("Enter", "field");
    expect(calls).toEqual([editOf("a", 2000, long)]);
  });
});

describe("the model of the page", () => {
  it("is the one of the next list", async () => {
    const { controller, press, answer, show } = setUp();
    controller.select(1);
    press("Delete");
    await answer("edited");
    const groups = [testGroup("a", testRows(5)), B];
    show(groups);
    expect(controller.viewport.getView().model).toEqual(
      createSubtitleListModel(testList(groups, { revision: 8, videos: VIDEOS })),
    );
  });
});
