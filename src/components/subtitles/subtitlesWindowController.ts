/**
 * The state of the subtitle window (ADR 091, "The subtitle window"): the list, the selection, the
 * current subtitle and the menu of a subtitle.
 *
 * The main window owns the subtitles and sends each list. This module keeps the selection on the
 * same cue when a new list comes, and asks the main window to go to a subtitle or to run the action
 * of a key press. It waits for no answer: the main window decides what it does.
 *
 * The main window also decides which row is current, and sends it with the revision of its list.
 * The two come apart. A row of a newer list waits for that list. When the list comes first, the
 * mark stays on the same cue until its row comes. A row number that its list does not have is no
 * current subtitle. `subtitleFollow.ts` decides when the list scrolls to the current row.
 *
 * The rows on screen come from the view of `subtitleListViewport.ts`, which holds the model of the
 * list. The numbers of the rows in this state count in that model, and the two change together.
 *
 * The module has no React, DOM or Tauri dependency of its own.
 */

import { createStore, type StoreApi } from "zustand/vanilla";
import type { ShortcutPlatform } from "@/components/layout/shortcutBindings";
import {
  jumpToSubtitle,
  runSubtitlesShortcut,
  type CurrentSubtitle,
  type SubtitleJump,
  type SubtitleList,
  type SubtitlesShortcut,
  type SubtitlesWindowCallResult,
} from "@/features/speech/subtitlesWindow";
import { createSubtitleFollow } from "./subtitleFollow";
import {
  createSubtitleListModel,
  findSameSubtitle,
  moveSubtitleSelection,
} from "./subtitleListModel";
import {
  createSubtitleListViewport,
  defaultSchedule,
  type ScheduleTimer,
  type SubtitleListViewport,
} from "./subtitleListViewport";
import { decideSubtitlesKey, type SubtitlesKeyEvent } from "./subtitlesWindowKeys";

/** The open menu of a subtitle. */
export interface SubtitleMenu {
  /** Counts the openings. Each opening is a new menu on the page, with its own place. */
  readonly opening: number;
  readonly row: number;
  /** The place of the pointer in the window, in pixels. */
  readonly x: number;
  readonly y: number;
}

export interface SubtitlesWindowState {
  /**
   * `loading` until the first read ends, `list` while the window has a list, and `unread` after a
   * read that failed while the window has none.
   */
  readonly phase: "loading" | "list" | "unread";
  /** The selected row, or null. */
  readonly selected: number | null;
  /** The row of the current subtitle, or null. */
  readonly current: number | null;
  /** False while the user reads another place of the list than the current subtitle. */
  readonly follows: boolean;
  /** The menu, or null while it is closed. */
  readonly menu: SubtitleMenu | null;
}

/** What the controller calls. A test passes fakes. */
export interface SubtitlesWindowDependencies {
  readonly platform: ShortcutPlatform;
  readonly jump?: (jump: SubtitleJump) => Promise<SubtitlesWindowCallResult>;
  readonly runShortcut?: (
    shortcut: SubtitlesShortcut,
  ) => Promise<SubtitlesWindowCallResult>;
  readonly viewport?: SubtitleListViewport;
  /** Starts the timer of the wait after a move of the pointer. */
  readonly schedule?: ScheduleTimer;
}

export interface SubtitlesWindowController {
  readonly store: StoreApi<SubtitlesWindowState>;
  readonly viewport: SubtitleListViewport;
  /** Shows a new list. The caller drops a list that is not newer than the one before it. */
  readonly showList: (list: SubtitleList) => void;
  /** Marks the current row now, or when the list of its revision comes. */
  readonly showCurrent: (current: CurrentSubtitle) => void;
  /** The button Show Current Subtitle: scrolls to the current row, and follows from there. */
  readonly goToCurrent: () => void;
  /** Reports a move or a press of the pointer in the list, with its place in the window. */
  readonly pointerAt: (x: number, y: number, isPress: boolean) => void;
  /** Reports a read that gave no list: Rust has none, or the read failed. */
  readonly readWithoutList: (outcome: "empty" | "failed") => void;
  /** Selects the row, and does not scroll. */
  readonly select: (row: number) => void;
  /** Goes to the subtitle of the row in the main window. */
  readonly jump: (row: number) => void;
  /** Selects the row, and opens its menu at the pointer. */
  readonly openMenu: (row: number, x: number, y: number) => void;
  readonly closeMenu: () => void;
  /** The item of the menu: goes to the subtitle of its row. Nothing while the menu is closed. */
  readonly jumpFromMenu: () => void;
  /**
   * Acts on a key press. Returns true when the page takes it. `isOnButton` is true while the button
   * Show Current Subtitle has the focus.
   */
  readonly pressKey: (event: SubtitlesKeyEvent, isOnButton: boolean) => boolean;
}

/** Writes a call that failed to the console. The window has no message for it. */
function report(what: string, call: Promise<SubtitlesWindowCallResult>): void {
  void call.then((result) => {
    if (result.kind === "failed") {
      console.error(what, result.failure);
    }
  });
}

/** Creates the controller of a window with no list. */
export function createSubtitlesWindowController({
  platform,
  jump: sendJump = (jump) => jumpToSubtitle(jump),
  runShortcut = (shortcut) => runSubtitlesShortcut(shortcut),
  viewport = createSubtitleListViewport(),
  schedule = defaultSchedule,
}: SubtitlesWindowDependencies): SubtitlesWindowController {
  const store = createStore<SubtitlesWindowState>()(() => ({
    phase: "loading",
    selected: null,
    current: null,
    follows: true,
    menu: null,
  }));

  let openings = 0;
  /** The last current row whose list did not come yet, or null. */
  let waiting: CurrentSubtitle | null = null;
  /** The last place of the pointer in the list. */
  let pointer = { x: NaN, y: NaN };

  const follow = createSubtitleFollow({
    rowView: () => {
      const { current } = store.getState();
      return current === null ? null : viewport.rowView(current);
    },
    isMeasured: viewport.isMeasured,
    scrollToRow: () => {
      const { current } = store.getState();
      if (current !== null) {
        viewport.showAtQuarter(current);
      }
    },
    isHeld: () => store.getState().menu !== null || viewport.isScrolling(),
    onChange: (follows) => {
      store.setState({ follows });
    },
    schedule,
  });
  viewport.watch((event) => {
    switch (event) {
      case "moved":
        follow.userMoved();
        break;
      case "stopped":
        follow.lookAgain();
        break;
      case "measured":
        if (viewport.isScrolling()) {
          follow.lookAgain();
        } else {
          follow.measured();
        }
        break;
    }
  });

  /** Marks the row `row` of the list on screen, or no row when the list does not have it. */
  const mark = (row: number | null): void => {
    const { rowCount } = viewport.getView().model;
    const current = row !== null && row < rowCount ? row : null;
    if (current !== store.getState().current) {
      // The scroll event of the user can still be on its way. That scroll counts for the row that
      // was current until now.
      viewport.scrolled();
      store.setState({ current });
      follow.currentChanged();
    }
  };

  const jump = (row: number): void => {
    const { revision } = viewport.getView().model;
    report("Failed to go to the subtitle:", sendJump({ revision, row }));
  };

  return {
    store,
    viewport,
    showList: (list) => {
      const before = viewport.getView().model;
      const model = createSubtitleListModel(list);
      viewport.setModel(model);
      const { selected, current } = store.getState();
      const rowNow = (row: number | null) =>
        row === null ? null : findSameSubtitle(model, before, row);
      // The same cue is no change of the current subtitle, so the list does not scroll to it.
      store.setState({
        phase: "list",
        selected: rowNow(selected),
        current: rowNow(current),
        menu: null,
      });
      if (waiting !== null && waiting.revision <= model.revision) {
        const { revision, row } = waiting;
        waiting = null;
        if (revision === model.revision) {
          mark(row);
        }
      }
      // The new list closed the menu.
      follow.menuClosed();
    },
    showCurrent: (message) => {
      const { revision } = viewport.getView().model;
      if (message.revision === revision) {
        mark(message.row);
      } else if (message.revision > revision) {
        waiting = message;
      }
    },
    goToCurrent: follow.show,
    pointerAt: (x, y, isPress) => {
      // A web view also reports a move when other rows come under a pointer that stands still.
      if (isPress || x !== pointer.x || y !== pointer.y) {
        pointer = { x, y };
        follow.pointerMoved();
      }
    },
    readWithoutList: (outcome) => {
      if (store.getState().phase !== "list") {
        // Rust keeps a list while the window is open, so no list means no subtitle.
        store.setState({ phase: outcome === "empty" ? "list" : "unread" });
      }
    },
    select: (row) => {
      store.setState({ selected: row });
    },
    jump,
    openMenu: (row, x, y) => {
      openings += 1;
      store.setState({ selected: row, menu: { opening: openings, row, x, y } });
    },
    closeMenu: () => {
      store.setState({ menu: null });
      follow.menuClosed();
    },
    jumpFromMenu: () => {
      const { menu } = store.getState();
      if (menu !== null) {
        jump(menu.row);
      }
    },
    pressKey: (event, isOnButton) => {
      const { menu, selected } = store.getState();
      const target = menu !== null ? "menu" : isOnButton ? "button" : "list";
      const decision = decideSubtitlesKey(event, platform, target);
      switch (decision.kind) {
        case "ignore":
          return false;
        case "consume":
          return true;
        case "move": {
          const row = moveSubtitleSelection(
            viewport.getView().model,
            selected,
            decision.move,
            viewport.rowsInView(),
          );
          if (row !== null) {
            store.setState({ selected: row });
            viewport.reveal(row);
            follow.userMoved();
          }
          return true;
        }
        case "jump":
          if (selected !== null) {
            jump(selected);
          }
          return true;
        case "send":
          report("Failed to send the shortcut:", runShortcut(decision.shortcut));
          return true;
      }
    },
  };
}
