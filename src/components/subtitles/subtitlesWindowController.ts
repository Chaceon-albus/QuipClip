/**
 * The state of the subtitle window (ADR 091, "The subtitle window"): the list, the selection and
 * the menu of a subtitle.
 *
 * The main window owns the subtitles and sends each list. This module keeps the selection on the
 * same cue when a new list comes, and asks the main window to go to a subtitle or to run the action
 * of a key press. It waits for no answer: the main window decides what it does.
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
  type SubtitleJump,
  type SubtitleList,
  type SubtitlesShortcut,
  type SubtitlesWindowCallResult,
} from "@/features/speech/subtitlesWindow";
import {
  createSubtitleListModel,
  findSameSubtitle,
  moveSubtitleSelection,
} from "./subtitleListModel";
import {
  createSubtitleListViewport,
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
}

export interface SubtitlesWindowController {
  readonly store: StoreApi<SubtitlesWindowState>;
  readonly viewport: SubtitleListViewport;
  /** Shows a new list. The caller drops a list that is not newer than the one before it. */
  readonly showList: (list: SubtitleList) => void;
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
  /** Acts on a key press. Returns true when the page takes it. */
  readonly pressKey: (event: SubtitlesKeyEvent) => boolean;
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
}: SubtitlesWindowDependencies): SubtitlesWindowController {
  const store = createStore<SubtitlesWindowState>()(() => ({
    phase: "loading",
    selected: null,
    menu: null,
  }));

  let openings = 0;

  const jump = (row: number): void => {
    const { revision } = viewport.getView().model;
    report("Failed to go to the subtitle:", sendJump({ revision, row }));
  };

  return {
    store,
    viewport,
    showList: (list) => {
      const before = viewport.getView().model;
      const { selected } = store.getState();
      const model = createSubtitleListModel(list);
      viewport.setModel(model);
      store.setState({
        phase: "list",
        selected: selected === null ? null : findSameSubtitle(model, before, selected),
        menu: null,
      });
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
    },
    jumpFromMenu: () => {
      const { menu } = store.getState();
      if (menu !== null) {
        jump(menu.row);
      }
    },
    pressKey: (event) => {
      const { menu, selected } = store.getState();
      const decision = decideSubtitlesKey(event, platform, menu !== null);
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
