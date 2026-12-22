/** The list, the selection and the menu of the subtitle window (ADR 091). */

import { afterEach, describe, expect, it, vi } from "vitest";
import type { SubtitlesWindowCallResult } from "@/features/speech/subtitlesWindow";
import { createSubtitleListViewport } from "./subtitleListViewport";
import { createSubtitlesWindowController } from "./subtitlesWindowController";
import type { SubtitlesKeyEvent } from "./subtitlesWindowKeys";
import { testGroup, testList, testRows } from "./subtitlesTestSupport";

afterEach(() => {
  vi.restoreAllMocks();
});

const DONE: SubtitlesWindowCallResult = { kind: "done" };

function setUp(answer: SubtitlesWindowCallResult = DONE) {
  const jump = vi.fn(() => Promise.resolve(answer));
  const runShortcut = vi.fn(() => Promise.resolve(answer));
  const viewport = createSubtitleListViewport();
  const reveal = vi.spyOn(viewport, "reveal");
  const controller = createSubtitlesWindowController({
    platform: "macos",
    jump,
    runShortcut,
    viewport,
  });
  const press = (key: string, code = key, options: Partial<SubtitlesKeyEvent> = {}) =>
    controller.pressKey({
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
    });
  return {
    controller,
    state: controller.store.getState,
    jump,
    runShortcut,
    reveal,
    press,
  };
}

/** Five rows of the clip a, then five rows of the clip b. */
const LIST = testList([testGroup("a", testRows(5)), testGroup("b", testRows(5))], {
  revision: 7,
});

describe("the list", () => {
  it("starts with no answer, and shows the first list", () => {
    const { controller, state } = setUp();
    expect(state()).toEqual({ phase: "loading", selected: null, menu: null });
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

describe("the menu", () => {
  it("selects its row, and goes to it", () => {
    const { controller, state, jump } = setUp();
    controller.showList(LIST);
    controller.select(1);
    controller.openMenu(6, 40, 50);
    expect(state()).toMatchObject({ selected: 6, menu: { row: 6, x: 40, y: 50 } });
    controller.jumpFromMenu();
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
    controller.jumpFromMenu();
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

describe("the keys", () => {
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
    controller.jump(2);
    press("i", "KeyI");
    await Promise.resolve();
    expect(error.mock.calls).toEqual([
      ["Failed to go to the subtitle:", failure],
      ["Failed to send the shortcut:", failure],
    ]);
    expect(state().phase).toBe("list");
  });
});
