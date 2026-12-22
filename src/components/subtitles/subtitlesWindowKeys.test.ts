/** The keys of the subtitle window (ADR 091, "The keys of the main window"). */

import { describe, expect, it } from "vitest";
import {
  decideSubtitlesKey,
  isScrollKey,
  type SubtitlesKeyDecision,
  type SubtitlesKeyEvent,
  type SubtitlesKeyTarget,
} from "./subtitlesWindowKeys";

function press(
  key: string,
  code: string,
  options: Partial<SubtitlesKeyEvent> = {},
): SubtitlesKeyEvent {
  return {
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
  };
}

const decide = (
  event: SubtitlesKeyEvent,
  target: SubtitlesKeyTarget = "list",
): SubtitlesKeyDecision => decideSubtitlesKey(event, "macos", target);

const send = (action: string, repeat = false) => ({
  kind: "send",
  shortcut: { action, repeat },
});

describe("isScrollKey", () => {
  it("is true for the keys that scroll a page, and false for a modifier alone", () => {
    for (const key of [
      "PageUp",
      "PageDown",
      "ArrowUp",
      "ArrowDown",
      "Home",
      "End",
      " ",
    ]) {
      expect(isScrollKey(key), key).toBe(true);
    }
    for (const key of ["Shift", "Meta", "Control", "Alt", "Tab", "p", "ArrowRight"]) {
      expect(isScrollKey(key), key).toBe(false);
    }
  });
});

describe("decideSubtitlesKey", () => {
  it("gives Up, Down, Home and End to the list, also while they repeat", () => {
    for (const [key, move] of [
      ["ArrowUp", "previous"],
      ["ArrowDown", "next"],
      ["Home", "first"],
      ["End", "last"],
    ] as const) {
      expect(decide(press(key, key))).toEqual({ kind: "move", move });
      expect(decide(press(key, key, { repeat: true }))).toEqual({ kind: "move", move });
    }
  });

  it("goes to the selected subtitle one time for a held Enter", () => {
    expect(decide(press("Enter", "Enter"))).toEqual({ kind: "jump" });
    expect(decide(press("Enter", "NumpadEnter"))).toEqual({ kind: "jump" });
    expect(decide(press("Enter", "Enter", { repeat: true }))).toEqual({
      kind: "consume",
    });
  });

  it("sends the actions of the main window", () => {
    expect(decide(press(" ", "Space"))).toEqual(send("togglePlayback"));
    expect(decide(press("i", "KeyI"))).toEqual(send("markIn"));
    expect(decide(press("o", "KeyO"))).toEqual(send("markOut"));
    expect(decide(press("ArrowLeft", "ArrowLeft"))).toEqual(send("stepOrJumpBack"));
    expect(decide(press("ArrowLeft", "ArrowLeft", { shiftKey: true }))).toEqual(
      send("jumpBackOneSecond"),
    );
  });

  it("follows the repeat rule of the key table", () => {
    expect(decide(press("ArrowRight", "ArrowRight", { repeat: true }))).toEqual(
      send("stepOrJumpForward", true),
    );
    // The page keeps a held Space, so it does not scroll the list.
    expect(decide(press(" ", "Space", { repeat: true }))).toEqual({ kind: "consume" });
    expect(decide(press("i", "KeyI", { repeat: true }))).toEqual({ kind: "consume" });
  });

  it("takes Undo with the modifier of the platform", () => {
    const command = press("z", "KeyZ", { metaKey: true });
    const control = press("z", "KeyZ", { ctrlKey: true });
    expect(decideSubtitlesKey(command, "macos", "list")).toEqual(send("undo"));
    expect(decideSubtitlesKey(control, "macos", "list")).toEqual({ kind: "ignore" });
    expect(decideSubtitlesKey(control, "windows", "list")).toEqual(send("undo"));
  });

  it("leaves the keys of the menu of macOS and the other actions of the table alone", () => {
    for (const event of [
      press("o", "KeyO", { metaKey: true }),
      press("w", "KeyW", { metaKey: true }),
      press("e", "KeyE", { metaKey: true }),
      press("Delete", "Delete"),
      press("p", "KeyP"),
      press("Tab", "Tab"),
      press("PageDown", "PageDown"),
    ]) {
      expect(decide(event), event.key).toEqual({ kind: "ignore" });
    }
  });

  it("does not move the selection with a modifier", () => {
    for (const modifier of ["shiftKey", "ctrlKey", "metaKey", "altKey"] as const) {
      const { kind } = decide(press("ArrowDown", "ArrowDown", { [modifier]: true }));
      expect(kind, modifier).not.toBe("move");
    }
  });

  it("leaves Enter and Space to the button that has the focus, and no other key", () => {
    for (const [key, code] of [
      ["Enter", "Enter"],
      [" ", "Space"],
    ] as const) {
      expect(decide(press(key, code)).kind, code).not.toBe("ignore");
      for (const options of [{}, { repeat: true }, { shiftKey: true }]) {
        expect(decide(press(key, code, options), "button"), code).toEqual({
          kind: "ignore",
        });
      }
    }
    expect(decide(press("ArrowDown", "ArrowDown"), "button")).toEqual({
      kind: "move",
      move: "next",
    });
    expect(decide(press("i", "KeyI"), "button")).toEqual(send("markIn"));
  });

  it("leaves a key to the open menu, to an input method and to an earlier handler", () => {
    const down = press("ArrowDown", "ArrowDown");
    expect(decide(down, "menu")).toEqual({ kind: "ignore" });
    for (const taken of [
      { isComposing: true },
      { keyCode: 229 },
      { defaultPrevented: true },
    ]) {
      expect(decide({ ...down, ...taken })).toEqual({ kind: "ignore" });
    }
  });
});
