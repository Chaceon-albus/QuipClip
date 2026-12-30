/**
 * The state of the subtitle window (ADR 091, "The subtitle window"): the list, the selection, the
 * current subtitle, the menu of a subtitle, the menus of the bar, the field of a subtitle (ADR 095), and
 * the recognition that runs in the main window (ADR 111).
 *
 * The main window owns the subtitles and sends each list. This module keeps the selection, the field
 * and an open menu on the same cue when a new list comes.
 *
 * # The requests
 *
 * The module asks the main window to go to a subtitle, to run the action of a key press, and to change
 * a subtitle, and to open its Recognize Speech dialog. It also starts the import and the export of the
 * bar, whose steps are in `subtitleFilesController.ts`. Each of these goes through one queue
 * (`subtitleRequestOrder.ts`). Each one but the save of a field goes through the one function `request`,
 * which saves an open field first. A view calls only the methods of this module, so no request can go past
 * the queue.
 *
 * An edit, a deletion and the open of a field do nothing while an import or an export runs. The question
 * of an import is a part of that time. When the turn of a deletion comes in that time, the queue drops the
 * requests after it too, because the user made them for a list without the subtitle.
 *
 * A key acts on the subtitle that is selected at the press, also when its request waits. When the list still
 * has that subtitle and a deletion of it did not end yet, the key acts on the one that gets the selection
 * after it. So quick presses of Delete delete one subtitle after another. While a field waits to open, a key
 * without Ctrl or Cmd does nothing, because it can be meant for the text. A press of the pointer on a row, a
 * menu that opens, and each later request drop the open of that field.
 *
 * A press of the pointer on a row saves an open field and selects the row at once. An answer or a new list
 * can move the rows before the release, and on Windows a menu opens at the release. So the menu of a right
 * click is for the subtitle of its press, and a double click goes to the subtitle of its first press.
 *
 * # The field and the deletion
 *
 * The page has one field at most. This module holds its text, because the list removes the element of
 * the field when its row leaves the document. The field saves with Enter, when the focus goes to another
 * part of the window, when a scroll of the user takes its row out of the document, and before each
 * request. When another change takes the row out of the document, the list goes back to it.
 *
 * The answer `edited` has a revision. The main window made each list with that revision, or with a higher
 * one, after the change. When the answer comes before such a list, the page shows the change itself until
 * the list comes: the new text, or the list without the rows. It drops each older list. When the list comes
 * first, the answer does not change the rows again. When a new list does not have the cue of a running
 * deletion, the next row gets the selection. No notice comes then, because the answer decides.
 *
 * The number of a row in a jump counts in the last list of the main window, and the main window takes
 * the jump only with the revision of that list. So a jump that comes after an edit waits for the list
 * that has the edit. It waits for `LIST_WAIT_MS` at most.
 *
 * # The current subtitle
 *
 * The main window also decides which row is current, and sends it with the revision of its list.
 * The two come apart. A row of a newer list waits for that list. When the list comes first, the
 * mark stays on the same cue until its row comes. A row number that its list does not have is no
 * current subtitle. `subtitleFollow.ts` decides when the list scrolls to the current row.
 *
 * The same message has the recognition that runs. It applies to the list of its revision and to each newer
 * one. So at the end of a recognition, the page shows the progress until the list with the new subtitles
 * is there.
 *
 * # The rows
 *
 * The rows on screen come from the view of `subtitleListViewport.ts`, which holds the model of the
 * list. The numbers of the rows in this state count in that model, and the two change together.
 *
 * While a menu or the question of an import is open, no key press does anything here
 * (`subtitlesWindowKeys.ts`). So this module knows which menu is open, and asks for the question.
 *
 * The module has no React, DOM or Tauri dependency of its own.
 */

import { createStore, type StoreApi } from "zustand/vanilla";
import type { ShortcutPlatform } from "@/components/layout/shortcutBindings";
import { cleanSubtitleText } from "@/features/speech/subtitles/text";
import {
  askMainWindow,
  jumpToSubtitle,
  runSubtitlesShortcut,
  type AskMainWindowResult,
  type CurrentSubtitle,
  type SubtitleCueName,
  type SubtitleEditAnswer,
  type SubtitleEditRequest,
  type SubtitleExportRequest,
  type SubtitleJump,
  type SubtitleList,
  type SubtitleRecognizeAnswer,
  type SubtitleRecognizeBlock,
  type SubtitleRecognizeRequest,
  type SubtitleVideo,
  type SubtitlesRecognition,
  type SubtitlesShortcut,
  type SubtitlesWindowCallResult,
  type SubtitlesWindowFailure,
} from "@/features/speech/subtitlesWindow";
import { errorText } from "@/lib/errorText";
import { withDeadline } from "@/lib/timers";
import type { SubtitleFilesController } from "./subtitleFilesController";
import { createSubtitleFollow } from "./subtitleFollow";
import { LINE_HEIGHT, ROW_PADDING_Y } from "./subtitleItemLayout";
import {
  createSubtitleListModel,
  cueNameOfRow,
  findSameSubtitle,
  isSameSubtitle,
  itemOfRow,
  moveSubtitleSelection,
  rowOfCue,
  rowsOfSubtitle,
  rowThatStays,
  subtitleOfRow,
  withoutSubtitle,
  withSubtitleText,
  type SubtitleListModel,
} from "./subtitleListModel";
import {
  createSubtitleListViewport,
  defaultSchedule,
  type ScheduleTimer,
  type SubtitleListViewport,
} from "./subtitleListViewport";
import {
  createSubtitleRequestOrder,
  type SubtitleRequest,
} from "./subtitleRequestOrder";
import type { SubtitlesBarMenu } from "./subtitlesBarModel";
import {
  decideSubtitlesKey,
  type SubtitlesKeyEvent,
  type SubtitlesKeyFocus,
} from "./subtitlesWindowKeys";

/**
 * How long a jump waits for the list that has the edit before it, in milliseconds. That list can come after
 * the answer. The main window ignores a jump with an older list, so the page drops a jump whose list did not
 * come in this time.
 */
export const LIST_WAIT_MS = 1000;

/**
 * The longest wait for the answer to a request for a recognition, in milliseconds. Rust gives the answer
 * `noAnswer` after 10 seconds when the main window did not take the request. After a request that it took,
 * the main window answers at once, so a longer wait means that the answer got lost. The later requests must
 * not wait for it.
 */
export const RECOGNIZE_WAIT_MS = 15_000;

/** The open menu of a subtitle. */
export interface SubtitleMenu {
  /** Counts the openings. Each opening is a new menu on the page, with its own place. */
  readonly opening: number;
  readonly row: number;
  /** The place of the pointer in the window, in pixels. */
  readonly x: number;
  readonly y: number;
}

/** What a press of a mouse button has (`MouseEvent`). */
export interface SubtitlePress {
  /** 0 for the left button, 1 for the middle one, and 2 for the right one. */
  readonly button: number;
  readonly ctrlKey: boolean;
  /** The number of the press in a series of quick ones: 2 for the second press of a double click. */
  readonly detail: number;
}

/** An item of the menu of a subtitle. */
export type SubtitleMenuItem = "goTo" | "editText" | "delete";

/** The open field of a subtitle (ADR 095, "The field"). */
export interface SubtitleField {
  /** Counts the openings. Each opening is a new field on the page. */
  readonly opening: number;
  readonly cue: SubtitleCueName;
  /**
   * The row of the cue. It is null when a new list does not have the cue and the answer to the save did
   * not come yet.
   */
  readonly row: number | null;
  /** The text of the subtitle when the field opened. */
  readonly before: string;
  /** The text in the field. */
  readonly draft: string;
  /** True from the save to the answer. The field takes no input then. */
  readonly isSaving: boolean;
}

/** Why an edit or a deletion changed nothing. */
export type SubtitleEditFailure =
  /** The list did not have the row of the subtitle at that time. */
  | { readonly step: "gone" }
  /** The clean text has too many characters. */
  | { readonly step: "tooLong" }
  /** The main window takes no edit now. */
  | { readonly step: "busy" }
  /** A recognition of the audio of the subtitle runs. */
  | { readonly step: "recognitionRuns" }
  /** The main window gave no answer that the page can read. */
  | ({ readonly step: "request" } & SubtitlesWindowFailure)
  /** The work of the main window failed. */
  | { readonly step: "work"; readonly detail: string | null };

/** The reasons of a refused request for a recognition that the notice shows. */
export type ShownRecognizeBlock = Exclude<SubtitleRecognizeBlock, "notRunning">;

/** Why the main window did not open its Recognize Speech dialog (ADR 111). */
export type SubtitleRecognizeFailure =
  | { readonly step: "refused"; readonly reason: ShownRecognizeBlock }
  /** The main window gave no answer that the page can read. */
  | ({ readonly step: "request" } & SubtitlesWindowFailure)
  /** The main window took the request, and its answer did not come in `RECOGNIZE_WAIT_MS`. */
  | { readonly step: "wait" }
  /** The work of the main window failed. */
  | { readonly step: "work"; readonly detail: string | null };

export interface SubtitlesWindowState {
  /**
   * `loading` until the first read ends, `list` while the window has a list, and `unread` after a
   * read that failed while the window has none.
   */
  readonly phase: "loading" | "list" | "unread";
  /** The videos of the timeline, from the last list. Empty while the window has none. */
  readonly videos: readonly SubtitleVideo[];
  /**
   * The recognition that runs in the main window, or null with none. `unknown` before the first message of
   * the main window.
   */
  readonly recognition: SubtitlesRecognition | "unknown" | null;
  /** The selected row, or null. */
  readonly selected: number | null;
  /** The row of the current subtitle, or null. */
  readonly current: number | null;
  /** False while the user reads another place of the list than the current subtitle. */
  readonly follows: boolean;
  /** The menu of a subtitle, or null while it is closed. */
  readonly menu: SubtitleMenu | null;
  /** The open menu of the bar or of the guide, or null. */
  readonly barMenu: SubtitlesBarMenu | null;
  /** The field of a subtitle, or null while it is closed. */
  readonly field: SubtitleField | null;
  /**
   * Why the last edit or deletion changed nothing, or null. The notice of an import or an export is in
   * the store of `subtitleFilesController.ts`. The page has one of these two and of `recognizeFailure` at
   * most.
   */
  readonly editFailure: SubtitleEditFailure | null;
  /** Why the last request for a recognition opened no dialog, or null. */
  readonly recognizeFailure: SubtitleRecognizeFailure | null;
}

/** What the controller calls. A test passes fakes. */
export interface SubtitlesWindowDependencies {
  readonly platform: ShortcutPlatform;
  /** The import and the export of the page. */
  readonly files: Pick<
    SubtitleFilesController,
    "store" | "importFor" | "exportAs" | "closeNotice"
  >;
  readonly jump?: (jump: SubtitleJump) => Promise<SubtitlesWindowCallResult>;
  readonly runShortcut?: (
    shortcut: SubtitlesShortcut,
  ) => Promise<SubtitlesWindowCallResult>;
  /** Asks the main window for a change of a subtitle (`askMainWindow`). */
  readonly askEdit?: (
    request: SubtitleEditRequest,
  ) => Promise<AskMainWindowResult<SubtitleEditAnswer>>;
  /** Asks the main window for its Recognize Speech dialog (`askMainWindow`). */
  readonly askRecognize?: (
    request: SubtitleRecognizeRequest,
  ) => Promise<AskMainWindowResult<SubtitleRecognizeAnswer>>;
  readonly viewport?: SubtitleListViewport;
  /** Starts the timer of the wait after a move of the pointer, and of the wait of a jump. */
  readonly schedule?: ScheduleTimer;
}

export interface SubtitlesWindowController {
  readonly store: StoreApi<SubtitlesWindowState>;
  readonly viewport: SubtitleListViewport;
  /** Shows a new list. The caller drops a list that is not newer than the one before it. */
  readonly showList: (list: SubtitleList) => void;
  /**
   * Marks the current row and takes the recognition that runs, now or when the list of the revision comes.
   */
  readonly showCurrent: (current: CurrentSubtitle) => void;
  /** True while the page has no list, or has a message of the current row of a newer list. */
  readonly needsList: () => boolean;
  /** The button Show Current Subtitle: scrolls to the current row, and follows from there. */
  readonly goToCurrent: () => void;
  /** Reports a move or a press of the pointer in the list, with its place in the window. */
  readonly pointerAt: (x: number, y: number, isPress: boolean) => void;
  /** Reports a read that gave no list: Rust has none, or the read failed. */
  readonly readWithoutList: (outcome: "empty" | "failed") => void;
  /**
   * Reports each press of a mouse button in the window: on the row `row`, or on no row. The left and the
   * right button save an open field and select the row. The second press of a double click keeps the subtitle
   * of the first one, when that one was on a row.
   */
  readonly press: (row: number | null, press: SubtitlePress) => void;
  /** Saves an open field and selects the row. It does not scroll. */
  readonly select: (row: number) => void;
  /**
   * Goes to the subtitle of a double click in the main window. Nothing when the double click was on no row,
   * and when the list does not have its subtitle any more.
   */
  readonly doubleClick: () => void;
  /**
   * Opens the menu of a subtitle at the pointer, and selects the subtitle. `event` is the one that asks for
   * the menu (`contextmenu`). When a press of a button caused it, the menu is for the subtitle of that press.
   * With no such press, or when the press was on no row, it is for the subtitle of `row`, the row of the
   * event. Returns false for an event that belongs to no subtitle. The web view can then show its own menu.
   */
  readonly openMenu: (
    row: number | null,
    x: number,
    y: number,
    event?: Pick<SubtitlePress, "button" | "ctrlKey">,
  ) => boolean;
  readonly closeMenu: () => void;
  /** Runs an item of the menu for the subtitle of its row. Nothing while the menu is closed. */
  readonly chooseFromMenu: (item: SubtitleMenuItem) => void;
  /**
   * Scrolls the list to show a part of the row of the field: from `start` to `end` pixels below the top of
   * the row. Nothing while no field takes input.
   */
  readonly showInField: (start: number, end: number) => void;
  /** Takes the text that the user typed in the field. */
  readonly typeInField: (draft: string) => void;
  /**
   * Saves the text of the field, and closes the field after the answer. When the text is that of the
   * open of the field, it only closes the field. Nothing while no field is open, and during a save.
   */
  readonly saveField: () => void;
  /** Opens or closes a menu of the bar or of the guide. The open of one closes the other one. */
  readonly setBarMenu: (menu: SubtitlesBarMenu, isOpen: boolean) => void;
  /**
   * Runs `action` for an item of the menu `menu` of `setBarMenu`. Nothing while the menu is closed: its
   * items stay on the page until it faded out, and a new list can put another item under the pointer.
   */
  readonly chooseFromBarMenu: (menu: SubtitlesBarMenu, action: () => void) => void;
  /**
   * Asks the main window for its Recognize Speech dialog, after the requests before it: for the video of
   * `sourceId`, or with null on the recognition that runs. The main window decides by its own state, so the
   * request is right also when that state changed after the click. Nothing while an import or an export runs.
   */
  readonly recognize: (sourceId: string | null) => void;
  /** Imports a file for `video`, after the requests before it (`SubtitleFilesController.importFor`). */
  readonly importFor: (video: Pick<SubtitleVideo, "sourceId" | "name">) => void;
  /** Exports what `request` names, after the requests before it (`SubtitleFilesController.exportAs`). */
  readonly exportAs: (request: SubtitleExportRequest) => void;
  /** Closes the notice, whatever it is about. */
  readonly closeNotice: () => void;
  /**
   * Acts on a key press while `focus` has the focus (`subtitlesKeyFocusOf`). Returns true when the
   * page takes it.
   */
  readonly pressKey: (event: SubtitlesKeyEvent, focus: SubtitlesKeyFocus) => boolean;
}

/** Writes a call that failed to the console. The window has no message for it. */
function report(what: string, call: Promise<SubtitlesWindowCallResult>): void {
  void call.then((result) => {
    if (result.kind === "failed") {
      console.error(what, result.failure);
    }
  });
}

/** True when the menus of the bar have the same items for the two lists of videos. */
function areSameVideos(
  a: readonly SubtitleVideo[],
  b: readonly SubtitleVideo[],
): boolean {
  return (
    a.length === b.length &&
    a.every(
      ({ sourceId, name, hasSubtitles, canRecognize }, index) =>
        sourceId === b[index].sourceId &&
        name === b[index].name &&
        hasSubtitles === b[index].hasSubtitles &&
        canRecognize === b[index].canRecognize,
    )
  );
}

/** Creates the controller of a window with no list. */
export function createSubtitlesWindowController({
  platform,
  files,
  jump: sendJump = (jump) => jumpToSubtitle(jump),
  runShortcut = (shortcut) => runSubtitlesShortcut(shortcut),
  askEdit = (request) => askMainWindow(request),
  askRecognize = (request) => askMainWindow(request),
  viewport = createSubtitleListViewport(),
  schedule = defaultSchedule,
}: SubtitlesWindowDependencies): SubtitlesWindowController {
  const store = createStore<SubtitlesWindowState>()(() => ({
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
  }));

  /** The number of the openings of a menu and of a field. */
  let openings = 0;
  /** The last message of the current row whose list did not come yet, or null. */
  let waiting: CurrentSubtitle | null = null;
  /** The last place of the pointer in the list. */
  let pointer = { x: NaN, y: NaN };
  /** The cue of the last press of the left button, for a double click. Null after each other press. */
  let clickedCue: SubtitleCueName | null = null;
  /** The cue of a press that opens a menu, until the event of that menu comes. Null after each other press. */
  let menuCue: SubtitleCueName | null = null;

  const order = createSubtitleRequestOrder();
  /** The edit or the deletion that has no answer yet, or null. A deletion has an empty text. */
  let change: { readonly cue: SubtitleCueName; readonly text: string } | null = null;
  /**
   * The deletions that did not end, in their order: the one that runs and the ones that wait. The one that
   * runs goes with the first list that does not have its cue.
   */
  let deletions: readonly SubtitleCueName[] = [];
  /** The cue whose field opens after the requests before it, or null. */
  let openingCue: SubtitleCueName | null = null;
  /**
   * The main window made each list with this revision, or with a higher one, after the last change of the
   * page. It is 0 before the first change.
   */
  let changedRevision = 0;
  /**
   * The rows that the page removed from its last list, in the order in which they went. Each number counts
   * in the list without the rows before it.
   */
  let removedRows: number[] = [];
  /** Sends the jump that waits for the next list, or null. */
  let jumpAfterList: (() => void) | null = null;
  /** The model in which the row numbers of the state count. */
  let listed: SubtitleListModel = viewport.getView().model;

  const model = (): SubtitleListModel => viewport.getView().model;

  /** True while the page shows a change that its last list does not have. */
  const isAhead = (): boolean => model().revision < changedRevision;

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
    isHeld: () => {
      const { menu, field } = store.getState();
      return menu !== null || field !== null || viewport.isScrolling();
    },
    onChange: (follows) => {
      store.setState({ follows });
    },
    schedule,
  });
  /** True from the move of the list back to the row of the field until the list is measured again. */
  let isGoingBack = false;
  /** True from a scroll to a part of the field until the list is measured again. */
  let isFieldShown = false;
  viewport.watch((event) => {
    switch (event) {
      case "moved":
        follow.userMoved();
        break;
      case "stopped":
        // The list can go back to the field at the same moment. Then the look comes when it is measured.
        if (!isFieldShown) {
          follow.lookAgain();
        }
        break;
      case "measured":
        isGoingBack = false;
        if (isFieldShown) {
          isFieldShown = false;
          follow.fieldShown();
        }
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
    const current = row !== null && row < model().rowCount ? row : null;
    if (current !== store.getState().current) {
      // The scroll event of the user can still be on its way. That scroll counts for the row that
      // was current until now.
      viewport.scrolled();
      store.setState({ current });
      follow.currentChanged();
    }
  };

  /** The row on screen of the row `row` of the last list, or null when the page removed it. */
  const rowOnScreen = (row: number): number | null => {
    let now = row;
    for (const removed of removedRows) {
      if (now === removed) {
        return null;
      }
      now -= now > removed ? 1 : 0;
    }
    return now;
  };

  /** True when the row is in the document, in view or near it. */
  const isInDocument = (row: number): boolean => {
    const { first, end } = viewport.getView();
    const item = itemOfRow(model(), row);
    return item >= first && item < end;
  };

  /** Scrolls to the row when it is not completely in view, as a key that moves the selection does. */
  const showRow = (row: number): void => {
    if (viewport.rowView(row) !== "all") {
      viewport.reveal(row);
      follow.userMoved();
    }
  };

  /** Shows the part of the row of the field from `start` to `end` pixels below its top. */
  const showPartOfField = (row: number, start: number, end: number): void => {
    if (viewport.revealPart(row, start, end)) {
      isFieldShown = true;
    }
  };

  /**
   * Scrolls back to the row of an open field that something else than a scroll of the user took out of the
   * document. A key shows its row again after the scroll of the user that runs (`reveal`). This does not,
   * because that scroll can save the field and close it.
   */
  const bringFieldBack = (row: number): void => {
    // The field shows the line of its cursor when it is in the document again.
    showPartOfField(row, 0, LINE_HEIGHT + ROW_PADDING_Y);
  };

  /**
   * Puts `next` on screen, and moves the row numbers of the state to it. `deleted` is the cue that a
   * deletion of the page takes out of `next`, or null.
   */
  const showModel = (
    next: SubtitleListModel,
    deleted: SubtitleCueName | null,
    state: Partial<SubtitlesWindowState>,
  ): void => {
    const before = model();
    viewport.setModel(next);
    const { selected, current, menu, field } = store.getState();
    const rowNow = (row: number | null): number | null =>
      row === null ? null : findSameSubtitle(next, before, row);
    const menuRow = rowNow(menu?.row ?? null);
    let selectedNow = rowNow(selected);
    if (
      selected !== null &&
      selectedNow === null &&
      deleted !== null &&
      isSameSubtitle(cueNameOfRow(before, selected), deleted)
    ) {
      selectedNow = rowNow(
        rowThatStays(before, selected, (row) => rowNow(row) !== null),
      );
    }
    const fieldRow = field === null ? null : rowOfCue(next, field.cue);
    // Only now, so the change of the view does not save the field.
    listed = next;
    // The same cue is no change of the current subtitle, so the list does not scroll to it.
    store.setState({
      selected: selectedNow,
      current: rowNow(current),
      menu: menu === null || menuRow === null ? null : { ...menu, row: menuRow },
      field: field === null ? null : { ...field, row: fieldRow },
      ...state,
    });
    if (field?.isSaving === false && fieldRow !== null && !isInDocument(fieldRow)) {
      bringFieldBack(fieldRow);
    }
  };

  /** Closes the field. */
  const closeField = (): void => {
    store.setState({ field: null });
    follow.rowReleased();
  };

  /** Shows why an edit or a deletion changed nothing, in the place of each other notice. */
  const showFailure = (editFailure: SubtitleEditFailure): void => {
    files.closeNotice();
    store.setState({ editFailure, recognizeFailure: null });
  };

  /** Shows why the main window opened no dialog, in the place of each other notice. */
  const showRecognizeFailure = (recognizeFailure: SubtitleRecognizeFailure): void => {
    files.closeNotice();
    store.setState({ editFailure: null, recognizeFailure });
  };

  const clearFailure = (): void => {
    const { editFailure, recognizeFailure } = store.getState();
    if (editFailure !== null || recognizeFailure !== null) {
      store.setState({ editFailure: null, recognizeFailure: null });
    }
  };

  /** Shows a change that the main window made, in each clip that has the subtitle. */
  const applyChange = (cue: SubtitleCueName, text: string): void => {
    const rows = rowsOfSubtitle(model(), cue);
    if (rows.length === 0) {
      return;
    }
    if (text === "") {
      showModel(withoutSubtitle(model(), cue), cue, {});
      // The last row first, so the number of each other row stays right.
      removedRows.push(...rows.reverse());
    } else {
      showModel(withSubtitleText(model(), cue, text), null, {});
    }
  };

  /** Forgets the requests that wait. Gives the answer that makes the queue drop them. */
  const dropWaiting = (): false => {
    deletions = [];
    openingCue = null;
    return false;
  };

  /**
   * Shows why the change was not made. A field gets its input back, with the text that the user typed.
   * When the list does not have its cue any more, the field closes. The queue drops the requests that
   * wait.
   */
  const takeFailure = (failure: SubtitleEditFailure): false => {
    showFailure(failure);
    const { field } = store.getState();
    if (field !== null) {
      if (failure.step === "gone" || field.row === null) {
        closeField();
      } else {
        // Before the end of the save: the scroll must not find an open field out of the document.
        if (!isInDocument(field.row)) {
          bringFieldBack(field.row);
        }
        store.setState({ field: { ...field, isSaving: false } });
      }
    }
    return dropWaiting();
  };

  /**
   * Asks the main window for the text `text` of the cue `cue`. An empty text deletes the cue. The
   * promise gives true when the main window made the change.
   */
  const askChange = async (cue: SubtitleCueName, text: string): Promise<boolean> => {
    change = { cue, text };
    let result: AskMainWindowResult<SubtitleEditAnswer>;
    try {
      result = await askEdit({ kind: "edit", ...cue, text: text === "" ? null : text });
    } catch (error) {
      console.error("Failed to change the subtitle:", error);
      result = { kind: "answer", answer: { kind: "failed", detail: errorText(error) } };
    }
    change = null;
    if (result.kind === "failed") {
      return takeFailure({ step: "request", ...result.failure });
    }
    const { answer } = result;
    switch (answer.kind) {
      case "edited":
        deletions = deletions.filter((other) => other !== cue);
        changedRevision = Math.max(changedRevision, answer.revision);
        if (isAhead()) {
          applyChange(cue, text);
        }
        clearFailure();
        if (store.getState().field !== null) {
          closeField();
        }
        return true;
      case "failed":
        return takeFailure({ step: "work", detail: answer.detail });
      default:
        return takeFailure({ step: answer.kind });
    }
  };

  /** True when a save of the field would change the text of its subtitle. */
  const hasNewText = ({ draft, before }: SubtitleField): boolean =>
    cleanSubtitleText(draft) !== cleanSubtitleText(before);

  const saveField = (): void => {
    const { field } = store.getState();
    if (field === null || field.isSaving) {
      return;
    }
    const text = cleanSubtitleText(field.draft);
    if (!hasNewText(field)) {
      clearFailure();
      closeField();
      return;
    }
    store.setState({ field: { ...field, isSaving: true } });
    if (text === "") {
      deletions = [...deletions, field.cue];
    }
    order.add(() => askChange(field.cue, text));
  };

  /**
   * Runs `run` after the requests before it. It saves an open field first, and drops the open of a field
   * that waits.
   */
  const request = (run: SubtitleRequest): void => {
    openingCue = null;
    saveField();
    order.add(run);
  };

  /**
   * Runs `act` for a key, with the cue of the selected row, or with the one that gets the selection after
   * the deletions that did not end. A deletion whose cue the list does not have does nothing, also when
   * another clip has the subtitle. Nothing with no such cue.
   */
  const actOnSelected = (act: (cue: SubtitleCueName) => void): void => {
    const { selected } = store.getState();
    if (selected === null) {
      return;
    }
    const nameOf = (row: number) => cueNameOfRow(model(), row);
    const goingCues = deletions.filter((cue) => rowOfCue(model(), cue) !== null);
    const row = rowThatStays(
      model(),
      selected,
      (other) => !goingCues.some((cue) => isSameSubtitle(cue, nameOf(other))),
    );
    if (row !== null) {
      act(nameOf(row));
    }
  };

  /** True while an import or an export runs. The page starts no edit and no deletion then. */
  const isTaskRunning = (): boolean => files.store.getState().isRunning;

  const openField = (row: number): void => {
    const { text } = subtitleOfRow(model(), row);
    clearFailure();
    // Before the open: the scroll must not find an open field out of the document.
    showRow(row);
    openings += 1;
    store.setState({
      selected: row,
      field: {
        opening: openings,
        cue: cueNameOfRow(model(), row),
        row,
        before: text,
        draft: text,
        isSaving: false,
      },
    });
  };

  /** Opens the field of `cue` after the requests before it. */
  const requestField = (cue: SubtitleCueName): void => {
    if (isTaskRunning()) {
      return;
    }
    saveField();
    openingCue = cue;
    order.add(() => {
      if (openingCue === cue) {
        openingCue = null;
        // A task can have started while this request waited.
        const row = isTaskRunning() ? null : rowOfCue(model(), cue);
        if (row !== null) {
          openField(row);
        }
      }
      return null;
    });
  };

  /** Deletes `cue` after the requests before it. */
  const requestDeletion = (cue: SubtitleCueName): void => {
    if (isTaskRunning()) {
      return;
    }
    deletions = [...deletions, cue];
    request(() => {
      if (isTaskRunning()) {
        // The task started while this request waited. The later requests count on the deletion.
        return Promise.resolve(dropWaiting());
      }
      const row = rowOfCue(model(), cue);
      if (row === null) {
        deletions = deletions.filter((other) => other !== cue);
        return null;
      }
      showRow(row);
      return askChange(cue, "");
    });
  };

  /** Shows the end of a request for a recognition. */
  const takeRecognizeResult = (
    result: AskMainWindowResult<SubtitleRecognizeAnswer>,
  ): void => {
    if (result.kind === "failed") {
      showRecognizeFailure({ step: "request", ...result.failure });
      return;
    }
    const { answer } = result;
    switch (answer.kind) {
      case "opened":
        clearFailure();
        break;
      case "refused":
        if (answer.reason === "notRunning") {
          // The recognition ended just before the click. The next message of the main window takes the
          // progress away.
          clearFailure();
        } else {
          showRecognizeFailure({ step: "refused", reason: answer.reason });
        }
        break;
      case "failed":
        showRecognizeFailure({ step: "work", detail: answer.detail });
        break;
    }
  };

  /**
   * Asks the main window for its Recognize Speech dialog. The later requests wait for the answer, for
   * `RECOGNIZE_WAIT_MS` at most, so the page has one notice at most. They do not depend on the answer, so the
   * promise always gives true.
   */
  const askRecognition = async (sourceId: string | null): Promise<boolean> => {
    try {
      const result =
        await withDeadline<AskMainWindowResult<SubtitleRecognizeAnswer> | null>(
          askRecognize({ kind: "recognize", sourceId }),
          RECOGNIZE_WAIT_MS,
          () => null,
          schedule,
        );
      if (result === null) {
        showRecognizeFailure({ step: "wait" });
      } else {
        takeRecognizeResult(result);
      }
    } catch (error) {
      console.error("Failed to ask for a speech recognition:", error);
      showRecognizeFailure({ step: "work", detail: errorText(error) });
    }
    return true;
  };

  /** Goes to `cue` with a list that has each edit before it. */
  const requestJump = (cue: SubtitleCueName): void => {
    const send = (): void => {
      const row = rowOfCue(model(), cue);
      if (row !== null) {
        const { revision } = model();
        report("Failed to go to the subtitle:", sendJump({ revision, row }));
      }
    };
    request(() => {
      if (!isAhead()) {
        send();
        return null;
      }
      return new Promise((resolve) => {
        const stopTimer = schedule(() => {
          jumpAfterList = null;
          resolve(true);
        }, LIST_WAIT_MS);
        jumpAfterList = () => {
          stopTimer();
          jumpAfterList = null;
          send();
          resolve(true);
        };
      });
    });
  };

  // A scroll of the user that takes the row of the field out of the document saves the field. A new size
  // of the window or of the rows must not save it, because the user can be in the middle of the text. The
  // list then goes back to the row, one time for each change. A new list also changes the view, and
  // `showModel` keeps the row in the document then.
  viewport.subscribe(() => {
    const { field } = store.getState();
    if (
      field === null ||
      field.row === null ||
      field.isSaving ||
      model() !== listed ||
      isInDocument(field.row)
    ) {
      return;
    }
    if (viewport.isMovedByUser()) {
      saveField();
    } else if (!isGoingBack) {
      isGoingBack = true;
      bringFieldBack(field.row);
    }
  });

  /**
   * True for a press that opens a menu, and for the event of that menu: the right button, and on macOS the
   * left one with Ctrl. WebKit also names the right button in the event of a menu that a key opens. That
   * event has no press before it.
   */
  const opensMenu = ({
    button,
    ctrlKey,
  }: Pick<SubtitlePress, "button" | "ctrlKey">): boolean =>
    button === 2 || (button === 0 && ctrlKey && platform === "macos");

  const select = (row: number): void => {
    openingCue = null;
    saveField();
    store.setState({ selected: row });
  };

  return {
    store,
    viewport,
    showList: (list) => {
      if (list.revision < changedRevision) {
        // It is older than a change that the page shows, and the list with that change comes too.
        return;
      }
      const next = createSubtitleListModel(list);
      const { barMenu, videos } = store.getState();
      // A menu that the user opened with the same click that saved the field must stay open when the list
      // with that edit comes. Each other new list closes the menus: their items can be other ones now.
      const isOwnList = isAhead() || change !== null;
      const keepsBarMenu = isOwnList && areSameVideos(videos, list.videos);
      const deleted = change?.text === "" ? change.cue : null;
      removedRows = [];
      showModel(next, deleted, {
        phase: "list",
        videos: list.videos,
        ...(isOwnList ? {} : { menu: null }),
        barMenu: keepsBarMenu ? barMenu : null,
      });
      if (deleted !== null && rowOfCue(next, deleted) === null) {
        // An Undo can bring the subtitle back before the answer comes. A key acts on it again then.
        deletions = deletions.filter((cue) => cue !== deleted);
      }
      if (waiting !== null && waiting.revision <= next.revision) {
        const { revision, row, recognition } = waiting;
        waiting = null;
        store.setState({ recognition });
        if (revision === next.revision) {
          mark(row);
        }
      }
      const { field } = store.getState();
      if (field?.row === null && !field.isSaving) {
        if (hasNewText(field)) {
          showFailure({ step: "gone" });
        }
        closeField();
      }
      // The new list can close the menu.
      follow.rowReleased();
      jumpAfterList?.();
    },
    showCurrent: (message) => {
      const { revision } = model();
      if (message.revision > revision) {
        waiting = message;
        return;
      }
      store.setState({ recognition: message.recognition });
      if (message.revision === revision) {
        mark(message.row === null ? null : rowOnScreen(message.row));
      }
    },
    needsList: () => store.getState().phase !== "list" || waiting !== null,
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
    press: (row, press) => {
      const isForMenu = opensMenu(press);
      const isClick = press.button === 0 && !isForMenu;
      menuCue = null;
      if (isClick && press.detail === 2 && clickedCue !== null) {
        // The rows can be other ones than at the first press.
        return;
      }
      clickedCue = null;
      if (row === null || !(isClick || isForMenu)) {
        return;
      }
      const cue = cueNameOfRow(model(), row);
      if (isForMenu) {
        menuCue = cue;
      } else {
        clickedCue = cue;
      }
      select(row);
    },
    select,
    doubleClick: () => {
      if (clickedCue !== null) {
        requestJump(clickedCue);
      }
    },
    openMenu: (row, x, y, event) => {
      const cue = event !== undefined && opensMenu(event) ? menuCue : null;
      menuCue = null;
      const menuRow = cue === null ? row : rowOfCue(model(), cue);
      if (menuRow !== null) {
        openingCue = null;
        saveField();
        openings += 1;
        store.setState({
          selected: menuRow,
          menu: { opening: openings, row: menuRow, x, y },
        });
      }
      return cue !== null || row !== null;
    },
    closeMenu: () => {
      store.setState({ menu: null });
      follow.rowReleased();
    },
    chooseFromMenu: (item) => {
      const { menu } = store.getState();
      if (menu === null) {
        return;
      }
      const cue = cueNameOfRow(model(), menu.row);
      switch (item) {
        case "goTo":
          requestJump(cue);
          break;
        case "editText":
          requestField(cue);
          break;
        case "delete":
          requestDeletion(cue);
          break;
      }
    },
    showInField: (start, end) => {
      const { field } = store.getState();
      if (field !== null && field.row !== null && !field.isSaving) {
        showPartOfField(field.row, start, end);
      }
    },
    typeInField: (draft) => {
      const { field } = store.getState();
      if (field !== null && !field.isSaving) {
        store.setState({ field: { ...field, draft } });
      }
    },
    saveField,
    setBarMenu: (menu, isOpen) => {
      if (isOpen) {
        openingCue = null;
        saveField();
        store.setState({ barMenu: menu });
      } else if (store.getState().barMenu === menu) {
        store.setState({ barMenu: null });
      }
    },
    chooseFromBarMenu: (menu, action) => {
      if (store.getState().barMenu === menu) {
        action();
      }
    },
    recognize: (sourceId) => {
      if (isTaskRunning()) {
        return;
      }
      // A task can have started while this request waited.
      request(() => (isTaskRunning() ? null : askRecognition(sourceId)));
    },
    importFor: (video) => {
      request(() => {
        clearFailure();
        void files.importFor(video);
        return null;
      });
    },
    exportAs: (what) => {
      request(() => {
        clearFailure();
        void files.exportAs(what);
        return null;
      });
    },
    closeNotice: () => {
      clearFailure();
      files.closeNotice();
    },
    pressKey: (event, focus) => {
      const { menu, barMenu, selected, field } = store.getState();
      const hasOverlay =
        menu !== null || barMenu !== null || files.store.getState().question !== null;
      if (openingCue !== null && !hasOverlay && !event.ctrlKey && !event.metaKey) {
        // The page takes the key, so the web view does not scroll the list.
        return true;
      }
      const isSaving = focus === "field" && field?.isSaving !== false;
      const decision = decideSubtitlesKey(
        event,
        platform,
        hasOverlay ? "overlay" : isSaving ? "savingField" : focus,
      );
      switch (decision.kind) {
        case "ignore":
          return false;
        case "consume":
          return true;
        case "move": {
          const row = moveSubtitleSelection(
            model(),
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
          actOnSelected(requestJump);
          return true;
        case "edit":
          actOnSelected(requestField);
          return true;
        case "delete":
          actOnSelected(requestDeletion);
          return true;
        case "saveField":
          saveField();
          return true;
        case "closeField":
          clearFailure();
          closeField();
          return true;
        case "send":
          request(() => {
            report("Failed to send the shortcut:", runShortcut(decision.shortcut));
            return null;
          });
          return true;
      }
    },
  };
}
