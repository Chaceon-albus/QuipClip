/**
 * The Autosaves dialog (ADR 089, "The Autosaves dialog").
 *
 * The item "Autosaves…" of the File menu of macOS and of the File menu of the title bar opens it
 * (`open`). It does nothing in the cases in which the Open action does nothing (ADR 072): while
 * the quit guard takes no request (`canOpen`: a prompt shows, a flow runs, or the quit started).
 * The plan of its item adds the other conditions of the Open action: the macOS item does nothing
 * while a dialog, a menu or a file dialog of the system is open (`planNativeMenuCommand`).
 *
 * The dialog opens at once and reads the entries with `list_autosaves`, which runs in the line of
 * the autosave (`listEntries`). It lists the entries of the answer, the newest first, without the
 * entry of the project and without the discarded entries:
 *
 * - The process is not the owner, or the list failed and gave no entry: the dialog says that the
 *   autosaves are not available now (`unavailable`). "No entry" counts the entries that the
 *   backend answered, before the controller and the dialog leave any out (`answeredCount`). A
 *   list that failed and gave only entries that the dialog does not list is `incomplete` with no
 *   row, not `unavailable`.
 * - The list failed and gave entries: the dialog lists the valid entries that it got, and it says
 *   that some autosaves could not be read (`incomplete`).
 *
 * # The buttons
 *
 * - Restore: the dialog closes, and the restore of the selected entry starts through the quit
 *   guard (`requestRestore`), the flow that Continue of the match prompt starts. It restores an
 *   entry that is `saved` too, with no file (ADR 089, "Continue an entry").
 * - Delete: it asks first, in a confirm dialog whose Cancel has the default focus (ADR 031). On
 *   confirm, the entry goes to the entries to remove of the autosave (`addEntriesToRemove`), its
 *   row goes at once, and the match prompt takes it out of its answer (`removeEntry`). The
 *   autosave removes it with the retries of the entries to remove, and the quit names it while
 *   its removal did not succeed.
 * - Close, Escape and each other dismissal: the dialog closes, and nothing changes.
 *
 * The module has no React, DOM or Tauri dependency of its own, and it does not import the page
 * instances of the quit guard or of the match prompt: `autosavesDialogPage.ts` makes the dialog
 * of the page. So the match prompt can read the store of the dialog (`autosavesDialogStore`) for
 * its gate with no import cycle, as the project dialog does with `openProjectStore`.
 */

import { createStore, type StoreApi } from "zustand/vanilla";
import type { RestoreEntry } from "@/features/project/openStep";
import type {
  AutosaveController,
  AutosaveListAnswer,
} from "@/features/recovery/autosaveController";
import type { AutosaveEntrySummary } from "@/features/recovery/autosaveTypes";

/** What the dialog shows while it is open. */
export type AutosavesDialogContent =
  /** `list_autosaves` runs, or waits in the line. */
  | { readonly kind: "loading" }
  /**
   * The entries to show, the newest first. `incomplete` is true when the list failed and gave
   * some entries, so the dialog says that some autosaves could not be read.
   */
  | {
      readonly kind: "list";
      readonly entries: readonly AutosaveEntrySummary[];
      readonly incomplete: boolean;
    }
  /** The process is not the owner, or the list failed and gave no entry. */
  | { readonly kind: "unavailable" };

/** The state of the dialog. */
export interface AutosavesDialogState {
  /** What the dialog shows, or null while it is closed. */
  readonly content: AutosavesDialogContent | null;
  /** The `<id>` of the selected entry, or null when the dialog shows no entry. */
  readonly selected: string | null;
  /** The entry whose Delete waits for the answer of the confirm dialog, or null. */
  readonly deleting: AutosaveEntrySummary | null;
}

/** The store of the dialog. */
export type AutosavesDialogStore = StoreApi<AutosavesDialogState>;

const CLOSED: AutosavesDialogState = { content: null, selected: null, deleting: null };

/** Creates a store of the dialog, closed. */
export function createAutosavesDialogStore(): AutosavesDialogStore {
  return createStore<AutosavesDialogState>()(() => CLOSED);
}

/**
 * The store of the Autosaves dialog of the page. The title bar and the gate of the match prompt
 * read it, so they know the dialog before React draws it.
 */
export const autosavesDialogStore: AutosavesDialogStore = createAutosavesDialogStore();

/** True while the dialog of `state` is open. */
export function isAutosavesDialogOpen(state: AutosavesDialogState): boolean {
  return state.content !== null;
}

/** The facts of the session that the content of a list reads. */
export interface AutosavesListFilter {
  /** The entry of the project, which the dialog does not list. */
  readonly projectEntry: string;
  /** True for a discarded entry, which the dialog does not list. */
  readonly isDiscarded: (id: string) => boolean;
}

/**
 * What the dialog shows for the answer of `list_autosaves` (ADR 089): the valid entries, the
 * newest first, without the entry of the project and without the discarded entries. The list is
 * `incomplete` when it failed and gave entries. It is `unavailable` when the process is not the
 * owner, or when the list failed and the backend answered no entry (`answeredCount`). The
 * entries that the controller or the filter leave out do not count for that test, so a list whose
 * entries were all discarded stays a list.
 */
export function autosavesDialogContentOf(
  result: AutosaveListAnswer,
  filter: AutosavesListFilter,
): AutosavesDialogContent {
  if (
    !result.owner ||
    result.status === "notOwner" ||
    result.status === "staleSession"
  ) {
    return { kind: "unavailable" };
  }
  if (result.status === "failed" && result.answeredCount === 0) {
    return { kind: "unavailable" };
  }
  // The backend answers the newest first, and the filter keeps that order.
  const entries = result.entries.filter(
    (entry) => entry.id !== filter.projectEntry && !filter.isDiscarded(entry.id),
  );
  return {
    kind: "list",
    entries,
    incomplete: result.status !== "done" || !result.complete,
  };
}

/** A list that failed with no entry: the answer for a list that threw or rejected. */
const FAILED_LIST: AutosaveListAnswer = {
  owner: false,
  status: "failed",
  complete: false,
  entries: [],
  answeredCount: 0,
};

/**
 * The entry that takes the selection after the row `removedIndex` goes: the row that takes its
 * place, else the row before it, else none.
 */
function selectionAfterRemoval(
  rest: readonly AutosaveEntrySummary[],
  removedIndex: number,
): string | null {
  return (rest[removedIndex] ?? rest[removedIndex - 1] ?? null)?.id ?? null;
}

/** The dependencies of the dialog. */
export interface AutosavesDialogDependencies {
  /**
   * The autosave controller of the page: the list in the line, the entry of the project, the
   * discarded entries, and the entries to remove.
   */
  readonly autosave: Pick<
    AutosaveController,
    "listEntries" | "projectEntry" | "isDiscarded" | "addEntriesToRemove"
  >;
  /**
   * True when the Open action would act now: the quit guard takes a request (`canOpen`). While it
   * is false, `open` does nothing.
   */
  readonly canOpen: () => boolean;
  /** Restores an entry through the quit guard (`requestRestore`). */
  readonly restore: (entry: RestoreEntry) => Promise<unknown>;
  /** Takes an entry out of the answer of the match prompt (`removeEntry`). */
  readonly removeMatchEntry: (id: string) => void;
  /** The store of the dialog. Defaults to a new store. */
  readonly store?: AutosavesDialogStore;
}

/** The Autosaves dialog of a page. */
export interface AutosavesDialog {
  readonly store: AutosavesDialogStore;
  /**
   * Opens the dialog and puts `list_autosaves` in the line. Does nothing while the dialog is open,
   * and while the Open action would do nothing (`canOpen`).
   */
  readonly open: () => void;
  /** Selects the entry `id`. Nothing for an entry that the dialog does not list. */
  readonly select: (id: string) => void;
  /**
   * Restore: closes the dialog, and starts the restore of the selected entry. The promise ends
   * with the restore. Nothing while no entry is selected, or while the Delete confirm shows.
   */
  readonly restoreSelected: () => Promise<void>;
  /** Delete: shows the confirm for the selected entry. Nothing while no entry is selected. */
  readonly requestDelete: () => void;
  /**
   * The confirm of Delete: adds the entry to the entries to remove, takes its row out at once,
   * selects the row that takes its place, and takes the entry out of the match prompt.
   */
  readonly confirmDelete: () => void;
  /** Cancel of the Delete confirm, or its dismissal: the confirm closes, and nothing changes. */
  readonly cancelDelete: () => void;
  /** Close: closes the dialog. A list that still runs then changes nothing. */
  readonly close: () => void;
  /**
   * Escape, or each other dismissal of the dialog: Close. With `shown`, it acts only while that is
   * still the content of the dialog, so a dismissal that comes after the dialog changed does
   * nothing.
   */
  readonly cancel: (shown?: AutosavesDialogContent) => void;
}

/** Creates the Autosaves dialog over `dependencies`. */
export function createAutosavesDialog(
  dependencies: AutosavesDialogDependencies,
): AutosavesDialog {
  const store = dependencies.store ?? createAutosavesDialogStore();
  /**
   * Counts the opens and the closes. An answer of the list changes the dialog only while the
   * count is the one of its open.
   */
  let generation = 0;

  const close = (): void => {
    generation += 1;
    if (store.getState() !== CLOSED) {
      store.setState(CLOSED, true);
    }
  };

  /** The listed entries, or null while the dialog lists none. */
  const listed = (): readonly AutosaveEntrySummary[] | null => {
    const content = store.getState().content;
    return content?.kind === "list" ? content.entries : null;
  };

  /** The selected entry, or null. */
  const selectedEntry = (): AutosaveEntrySummary | null => {
    const { selected } = store.getState();
    return listed()?.find((entry) => entry.id === selected) ?? null;
  };

  /** Shows the answer of the list of the open `opened`. */
  const show = (opened: number, result: AutosaveListAnswer): void => {
    if (opened !== generation || store.getState().content === null) {
      return;
    }
    const content = autosavesDialogContentOf(result, {
      projectEntry: dependencies.autosave.projectEntry(),
      isDiscarded: (id) => dependencies.autosave.isDiscarded(id),
    });
    store.setState({
      content,
      selected: content.kind === "list" ? (content.entries[0]?.id ?? null) : null,
      deleting: null,
    });
  };

  return {
    store,
    open: () => {
      if (store.getState().content !== null || !dependencies.canOpen()) {
        return;
      }
      generation += 1;
      const opened = generation;
      store.setState({ content: { kind: "loading" }, selected: null, deleting: null });
      let answer: Promise<AutosaveListAnswer>;
      try {
        answer = dependencies.autosave.listEntries();
      } catch {
        // The controller does not throw. A throw counts as a list that failed with no entry.
        answer = Promise.resolve(FAILED_LIST);
      }
      answer.then(
        (result) => {
          show(opened, result);
        },
        () => {
          show(opened, FAILED_LIST);
        },
      );
    },
    select: (id) => {
      const state = store.getState();
      if (state.deleting !== null || state.selected === id) {
        return;
      }
      if (listed()?.some((entry) => entry.id === id) === true) {
        store.setState({ selected: id });
      }
    },
    restoreSelected: async () => {
      if (store.getState().deleting !== null) {
        return;
      }
      const entry = selectedEntry();
      if (entry === null) {
        return;
      }
      // The dialog closes before the restore starts, so React draws it closed before the open
      // step tests for another dialog of the window, which it does after a wait of its own.
      close();
      try {
        await dependencies.restore({
          id: entry.id,
          file: entry.file,
          proposedPath: entry.proposedPath,
        });
      } catch {
        // The guard and the open step do not reject. A rejection changes nothing here.
      }
    },
    requestDelete: () => {
      const state = store.getState();
      if (state.deleting !== null) {
        return;
      }
      const entry = selectedEntry();
      if (entry !== null) {
        store.setState({ deleting: entry });
      }
    },
    confirmDelete: () => {
      const { deleting, selected } = store.getState();
      if (deleting === null) {
        return;
      }
      const content = store.getState().content;
      if (content?.kind !== "list") {
        store.setState({ deleting: null });
        return;
      }
      const index = content.entries.findIndex((entry) => entry.id === deleting.id);
      dependencies.autosave.addEntriesToRemove([deleting.id]);
      dependencies.removeMatchEntry(deleting.id);
      if (index < 0) {
        store.setState({ deleting: null });
        return;
      }
      const rest = content.entries.filter((entry) => entry.id !== deleting.id);
      store.setState({
        content: { ...content, entries: rest },
        selected:
          selected === deleting.id ? selectionAfterRemoval(rest, index) : selected,
        deleting: null,
      });
    },
    cancelDelete: () => {
      if (store.getState().deleting !== null) {
        store.setState({ deleting: null });
      }
    },
    close,
    cancel: (shown) => {
      const content = store.getState().content;
      if (content === null || (shown !== undefined && shown !== content)) {
        return;
      }
      close();
    },
  };
}
