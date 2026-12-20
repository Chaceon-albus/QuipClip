import { describe, expect, it, vi } from "vitest";
import type { RestoreEntry } from "@/features/project/openStep";
import { flush, held } from "@/features/project/projectTestSupport";
import { createAudioOverrideStore } from "@/features/media/audioOverrideStore";
import { createMediaStore } from "@/features/media/store";
import { createProjectStore } from "@/features/project/store";
import {
  createAutosaveController,
  type AutosaveListAnswer,
} from "@/features/recovery/autosaveController";
import type {
  AutosaveChangeResult,
  AutosaveEntrySummary,
  AutosaveListResult,
} from "@/features/recovery/autosaveTypes";
import { createTimelineStore } from "@/features/timeline/store";
import {
  autosavesDialogContentOf,
  createAutosavesDialog,
  isAutosavesDialogOpen,
  type AutosavesDialogContent,
} from "./autosavesDialogController";

/** The entry of the project of the fake autosave. */
const PROJECT_ENTRY = "00000000000000e0";

/** A summary of `list_autosaves`. */
function summary(
  id: string,
  overrides: Partial<AutosaveEntrySummary> = {},
): AutosaveEntrySummary {
  return {
    id,
    writtenAtMs: 1_700_000_000_000,
    file: null,
    fileRevision: null,
    proposedPath: null,
    saved: false,
    segmentCount: 2,
    sourcePaths: ["/v/a.mp4"],
    ...overrides,
  };
}

const NEWEST = summary("00000000000000a1", { writtenAtMs: 1_700_000_003_000 });
const MIDDLE = summary("00000000000000a2", {
  writtenAtMs: 1_700_000_002_000,
  file: "/p/cut.qcproj",
  fileRevision: "r1",
  saved: true,
});
const OLDEST = summary("00000000000000a3", {
  writtenAtMs: 1_700_000_001_000,
  proposedPath: "/p/draft.qcproj",
});
const OWN = summary(PROJECT_ENTRY);

/** The answer `done` with `entries`, all of which the backend answered. */
function done(entries: AutosaveEntrySummary[]): AutosaveListAnswer {
  return {
    owner: true,
    status: "done",
    complete: true,
    entries,
    answeredCount: entries.length,
  };
}

/** The answer `failed` with `entries`, all of which the backend answered. */
function failed(entries: AutosaveEntrySummary[]): AutosaveListAnswer {
  return {
    owner: true,
    status: "failed",
    complete: false,
    entries,
    answeredCount: entries.length,
  };
}

interface HarnessOptions {
  /** The answer of each `list_autosaves`, or a held answer. */
  readonly list?: AutosaveListAnswer | Promise<AutosaveListAnswer>;
  /** True when the Open action would act at first. */
  readonly canOpen?: boolean;
  /** The discarded entries at first. */
  readonly discarded?: readonly string[];
}

/** The dialog over a fake autosave, a fake quit guard and a fake match prompt. */
function harness(options: HarnessOptions = {}) {
  const discarded = new Set(options.discarded ?? []);
  let list: AutosaveListAnswer | Promise<AutosaveListAnswer> =
    options.list ?? done([NEWEST, MIDDLE, OLDEST]);
  const autosave = {
    listEntries: vi.fn(() => Promise.resolve(list)),
    projectEntry: vi.fn(() => PROJECT_ENTRY),
    isDiscarded: vi.fn((id: string) => discarded.has(id)),
    addEntriesToRemove: vi.fn((ids: readonly string[]) => {
      for (const id of ids) {
        discarded.add(id);
      }
    }),
  };
  const free = options.canOpen ?? true;
  const restore = vi.fn((_entry: RestoreEntry): Promise<unknown> =>
    Promise.resolve({ status: "restored" }),
  );
  const removeMatchEntry = vi.fn((_id: string) => undefined);
  const dialog = createAutosavesDialog({
    autosave,
    canOpen: () => free,
    restore,
    removeMatchEntry,
  });
  return {
    dialog,
    autosave,
    restore,
    removeMatchEntry,
    state: () => dialog.store.getState(),
    /** The ids of the listed entries, or null while the dialog lists none. */
    ids: () => {
      const content = dialog.store.getState().content;
      return content?.kind === "list" ? content.entries.map((entry) => entry.id) : null;
    },
    setList: (value: AutosaveListAnswer | Promise<AutosaveListAnswer>) => {
      list = value;
    },
  };
}

describe("autosavesDialogContentOf (ADR 089)", () => {
  const filter = {
    projectEntry: PROJECT_ENTRY,
    isDiscarded: (id: string) => id === OLDEST.id,
  };

  it("lists the entries in the order of the answer, without the entry of the project and the discarded ones", () => {
    expect(
      autosavesDialogContentOf(done([NEWEST, OWN, MIDDLE, OLDEST]), filter),
    ).toEqual({ kind: "list", entries: [NEWEST, MIDDLE], incomplete: false });
  });

  it("lists the valid entries of a list that failed, and says that it is not complete", () => {
    expect(autosavesDialogContentOf(failed([NEWEST]), filter)).toEqual({
      kind: "list",
      entries: [NEWEST],
      incomplete: true,
    });
    // The list gave entries, so it is not unavailable, also when none of them is left.
    expect(autosavesDialogContentOf(failed([OWN, OLDEST]), filter)).toEqual({
      kind: "list",
      entries: [],
      incomplete: true,
    });
    // The controller left out the discarded entries that the backend answered: the count of the
    // backend decides, not the entries that are left.
    expect(
      autosavesDialogContentOf({ ...failed([]), answeredCount: 1 }, filter),
    ).toEqual({ kind: "list", entries: [], incomplete: true });
  });

  it("is unavailable for a list that failed with no entry, and in a process that is not the owner", () => {
    expect(autosavesDialogContentOf(failed([]), filter)).toEqual({
      kind: "unavailable",
    });
    expect(
      autosavesDialogContentOf(
        {
          owner: false,
          status: "notOwner",
          complete: false,
          entries: [],
          answeredCount: 0,
        },
        filter,
      ),
    ).toEqual({ kind: "unavailable" });
    // No token: the controller sent nothing.
    expect(
      autosavesDialogContentOf(
        {
          owner: false,
          status: "staleSession",
          complete: false,
          entries: [],
          answeredCount: 0,
        },
        filter,
      ),
    ).toEqual({ kind: "unavailable" });
    // An answer that is not of the owner shows no entry, whatever it holds.
    expect(
      autosavesDialogContentOf(
        {
          owner: false,
          status: "failed",
          complete: false,
          entries: [NEWEST],
          answeredCount: 1,
        },
        filter,
      ),
    ).toEqual({ kind: "unavailable" });
  });

  it("lists nothing for a complete list with no other entry", () => {
    expect(autosavesDialogContentOf(done([OWN]), filter)).toEqual({
      kind: "list",
      entries: [],
      incomplete: false,
    });
  });
});

describe("the open of the Autosaves dialog (ADR 089)", () => {
  it("opens at once, reads the list in the line, and selects the newest entry", async () => {
    const answer = held<AutosaveListAnswer>();
    const h = harness({ list: answer.promise });

    h.dialog.open();

    expect(h.state().content).toEqual({ kind: "loading" });
    expect(isAutosavesDialogOpen(h.state())).toBe(true);
    expect(h.autosave.listEntries).toHaveBeenCalledTimes(1);

    answer.resolve(done([NEWEST, OWN, MIDDLE]));
    await flush();

    expect(h.ids()).toEqual([NEWEST.id, MIDDLE.id]);
    expect(h.state().selected).toBe(NEWEST.id);
    expect(h.state().deleting).toBeNull();
  });

  it("does nothing in the cases in which the Open action does nothing", () => {
    const h = harness({ canOpen: false });

    h.dialog.open();

    expect(h.state().content).toBeNull();
    expect(isAutosavesDialogOpen(h.state())).toBe(false);
    expect(h.autosave.listEntries).not.toHaveBeenCalled();
  });

  it("does not open a second time while it is open", async () => {
    const h = harness();
    h.dialog.open();
    await flush();
    h.dialog.select(MIDDLE.id);
    // The Open action would act: only the open dialog stops the second open.
    h.setList(done([OLDEST]));

    h.dialog.open();
    await flush();

    expect(h.autosave.listEntries).toHaveBeenCalledTimes(1);
    expect(h.ids()).toEqual([NEWEST.id, MIDDLE.id, OLDEST.id]);
    expect(h.state().selected).toBe(MIDDLE.id);
  });

  it("drops the answer of a list after a close, also when the dialog opened again", async () => {
    const first = held<AutosaveListAnswer>();
    const h = harness({ list: first.promise });
    h.dialog.open();
    h.dialog.close();
    expect(h.state().content).toBeNull();

    const second = held<AutosaveListAnswer>();
    h.setList(second.promise);
    h.dialog.open();
    first.resolve(done([OLDEST]));
    await flush();

    expect(h.state().content).toEqual({ kind: "loading" });

    second.resolve(done([MIDDLE]));
    await flush();

    expect(h.ids()).toEqual([MIDDLE.id]);
  });

  it("drops the answer of a list after a close that left the dialog closed", async () => {
    const answer = held<AutosaveListAnswer>();
    const h = harness({ list: answer.promise });
    h.dialog.open();
    h.dialog.close();

    answer.resolve(done([NEWEST]));
    await flush();

    expect(h.state().content).toBeNull();
  });

  it("says that the autosaves are not available when the list rejects", async () => {
    const h = harness({ list: Promise.reject(new Error("no")) });

    h.dialog.open();
    await flush();

    expect(h.state().content).toEqual({ kind: "unavailable" });
    expect(h.state().selected).toBeNull();
  });

  it("leaves out an entry that the page discarded while the list ran", async () => {
    const answer = held<AutosaveListAnswer>();
    const h = harness({ list: answer.promise });
    h.dialog.open();
    h.autosave.addEntriesToRemove([NEWEST.id]);

    answer.resolve(done([NEWEST, MIDDLE]));
    await flush();

    expect(h.ids()).toEqual([MIDDLE.id]);
    expect(h.state().selected).toBe(MIDDLE.id);
  });

  it("selects only a listed entry", async () => {
    const h = harness();
    h.dialog.open();
    await flush();

    h.dialog.select(OLDEST.id);
    expect(h.state().selected).toBe(OLDEST.id);

    h.dialog.select(PROJECT_ENTRY);
    h.dialog.select("0000000000000000");
    expect(h.state().selected).toBe(OLDEST.id);
  });
});

describe("Restore of the Autosaves dialog (ADR 089)", () => {
  it("closes the dialog first, then restores the selected entry through the guard", async () => {
    const h = harness();
    h.dialog.open();
    await flush();
    h.dialog.select(MIDDLE.id);
    let openAtRestore: boolean | null = null;
    h.restore.mockImplementation(() => {
      openAtRestore = isAutosavesDialogOpen(h.state());
      return Promise.resolve({ status: "restored" });
    });

    await h.dialog.restoreSelected();

    // A saved entry restores too, with no file: the restore takes the entry, not the file.
    expect(h.restore).toHaveBeenCalledWith({
      id: MIDDLE.id,
      file: MIDDLE.file,
      proposedPath: MIDDLE.proposedPath,
    });
    expect(openAtRestore).toBe(false);
    expect(h.state().content).toBeNull();
    expect(h.autosave.addEntriesToRemove).not.toHaveBeenCalled();
  });

  it("does nothing while no entry is selected", async () => {
    const answer = held<AutosaveListAnswer>();
    const h = harness({ list: answer.promise });
    h.dialog.open();

    // The list still runs.
    await h.dialog.restoreSelected();
    expect(h.restore).not.toHaveBeenCalled();
    expect(h.state().content).toEqual({ kind: "loading" });

    answer.resolve(done([OWN]));
    await flush();
    await h.dialog.restoreSelected();

    expect(h.restore).not.toHaveBeenCalled();
    expect(h.state().content).toEqual({ kind: "list", entries: [], incomplete: false });
  });

  it("ends without an error when the restore rejects", async () => {
    const h = harness();
    h.restore.mockImplementation(() => Promise.reject(new Error("no")));
    h.dialog.open();
    await flush();

    await expect(h.dialog.restoreSelected()).resolves.toBeUndefined();
    expect(h.state().content).toBeNull();
  });
});

describe("Delete of the Autosaves dialog (ADR 089)", () => {
  it("asks first, and a cancel changes nothing", async () => {
    const h = harness();
    h.dialog.open();
    await flush();
    h.dialog.select(MIDDLE.id);

    h.dialog.requestDelete();
    expect(h.state().deleting).toEqual(MIDDLE);
    // The confirm is open: the selection and Restore do not change.
    h.dialog.select(NEWEST.id);
    await h.dialog.restoreSelected();
    expect(h.state().selected).toBe(MIDDLE.id);
    expect(h.restore).not.toHaveBeenCalled();

    h.dialog.cancelDelete();

    expect(h.state().deleting).toBeNull();
    expect(h.ids()).toEqual([NEWEST.id, MIDDLE.id, OLDEST.id]);
    expect(h.autosave.addEntriesToRemove).not.toHaveBeenCalled();
    expect(h.removeMatchEntry).not.toHaveBeenCalled();
  });

  it("adds the entry to the entries to remove, takes its row out at once, and tells the match prompt", async () => {
    const h = harness();
    h.dialog.open();
    await flush();
    h.dialog.select(MIDDLE.id);
    h.dialog.requestDelete();

    h.dialog.confirmDelete();

    expect(h.autosave.addEntriesToRemove).toHaveBeenCalledWith([MIDDLE.id]);
    expect(h.removeMatchEntry).toHaveBeenCalledWith(MIDDLE.id);
    expect(h.ids()).toEqual([NEWEST.id, OLDEST.id]);
    // The row that takes the place of the deleted row takes the selection.
    expect(h.state().selected).toBe(OLDEST.id);
    expect(h.state().deleting).toBeNull();
    expect(isAutosavesDialogOpen(h.state())).toBe(true);
    // A second confirm does nothing.
    h.dialog.confirmDelete();
    expect(h.autosave.addEntriesToRemove).toHaveBeenCalledTimes(1);
  });

  it("selects the row before the last row, and no row when none is left", async () => {
    const h = harness({ list: done([NEWEST, OLDEST]) });
    h.dialog.open();
    await flush();
    h.dialog.select(OLDEST.id);

    h.dialog.requestDelete();
    h.dialog.confirmDelete();
    expect(h.ids()).toEqual([NEWEST.id]);
    expect(h.state().selected).toBe(NEWEST.id);

    h.dialog.requestDelete();
    h.dialog.confirmDelete();
    expect(h.ids()).toEqual([]);
    expect(h.state().selected).toBeNull();

    // No entry is selected: Delete asks nothing.
    h.dialog.requestDelete();
    expect(h.state().deleting).toBeNull();
    expect(h.autosave.addEntriesToRemove).toHaveBeenCalledTimes(2);
  });

  it("keeps the incomplete line after a Delete", async () => {
    const h = harness({ list: failed([NEWEST, MIDDLE]) });
    h.dialog.open();
    await flush();

    h.dialog.requestDelete();
    h.dialog.confirmDelete();

    expect(h.state().content).toEqual({
      kind: "list",
      entries: [MIDDLE],
      incomplete: true,
    });
  });

  it("asks nothing while the dialog lists no entry", async () => {
    const h = harness({ list: failed([]) });
    h.dialog.open();
    await flush();

    h.dialog.requestDelete();
    h.dialog.confirmDelete();

    expect(h.state().deleting).toBeNull();
    expect(h.autosave.addEntriesToRemove).not.toHaveBeenCalled();
  });
});

describe("the close of the Autosaves dialog (ADR 089)", () => {
  it("closes with Close and with a dismissal of the content that shows", async () => {
    const h = harness();
    h.dialog.open();
    await flush();
    const shown = h.state().content;

    h.dialog.close();
    expect(h.state()).toEqual({ content: null, selected: null, deleting: null });

    h.dialog.open();
    await flush();
    h.dialog.cancel(shown ?? undefined);
    // The content of the second open is not the content of the first.
    expect(isAutosavesDialogOpen(h.state())).toBe(true);

    h.dialog.cancel(h.state().content as AutosavesDialogContent);
    expect(isAutosavesDialogOpen(h.state())).toBe(false);
  });

  it("closes with a dismissal that names no content, and changes no entry", async () => {
    const h = harness();
    h.dialog.open();
    await flush();
    h.dialog.requestDelete();

    h.dialog.cancel();

    expect(h.state()).toEqual({ content: null, selected: null, deleting: null });
    expect(h.autosave.addEntriesToRemove).not.toHaveBeenCalled();
    expect(h.restore).not.toHaveBeenCalled();
  });
});

describe("the Autosaves dialog over the autosave controller (ADR 089)", () => {
  /**
   * The dialog over a real autosave controller whose backend answers `list` to each
   * `list_autosaves`, and fails each `remove_autosave`. The clock never fires, so a removal waits
   * for its next try.
   */
  async function overController(list: AutosaveListResult) {
    const timeline = createTimelineStore();
    const removeFailed: AutosaveChangeResult = {
      owner: true,
      status: "failed",
      current: "written",
    };
    const listAutosaves = vi.fn((_token: string) => Promise.resolve(list));
    const removeAutosave = vi.fn((_token: string, _id: string) =>
      Promise.resolve(removeFailed),
    );
    const autosave = createAutosaveController({
      clients: {
        startRecovery: () => Promise.resolve({ token: "7" }),
        listAutosaves,
        removeAutosave,
      },
      timeline,
      media: createMediaStore(),
      audioOverrides: createAudioOverrideStore(),
      project: createProjectStore({
        sequenceHasClips: () => timeline.getState().clips.length > 0,
      }),
      clock: { setTimeout: () => 0, clearTimeout: () => undefined },
      newEntryId: () => PROJECT_ENTRY,
    });
    await autosave.start();
    await flush();
    const dialog = createAutosavesDialog({
      autosave,
      canOpen: () => true,
      restore: () => Promise.resolve(),
      removeMatchEntry: () => undefined,
    });
    return { autosave, dialog, listAutosaves, removeAutosave };
  }

  it("keeps an incomplete list whose only entry is discarded, also after the dialog opens again", async () => {
    // The backend reads A, and cannot read another entry.
    const a = summary("00000000000000a1");
    const h = await overController({
      owner: true,
      status: "failed",
      complete: false,
      entries: [a],
    });
    h.dialog.open();
    await flush();
    expect(h.dialog.store.getState().content).toEqual({
      kind: "list",
      entries: [a],
      incomplete: true,
    });

    // Delete A. Its removal fails, so the backend still lists it.
    h.dialog.requestDelete();
    h.dialog.confirmDelete();
    await flush();
    expect(h.removeAutosave).toHaveBeenCalledWith("7", a.id);
    expect(h.autosave.isDiscarded(a.id)).toBe(true);
    expect(h.dialog.store.getState().content).toEqual({
      kind: "list",
      entries: [],
      incomplete: true,
    });

    // The same answer again: the controller leaves A out, and the dialog still lists, with no
    // row. It does not say that the autosaves are not available.
    h.dialog.close();
    h.dialog.open();
    await flush();

    expect(h.listAutosaves).toHaveBeenCalledTimes(2);
    expect(h.dialog.store.getState().content).toEqual({
      kind: "list",
      entries: [],
      incomplete: true,
    });
  });

  it("says that the autosaves are not available for a list that failed with no entry", async () => {
    const h = await overController({
      owner: true,
      status: "failed",
      complete: false,
      entries: [],
    });

    h.dialog.open();
    await flush();

    expect(h.dialog.store.getState().content).toEqual({ kind: "unavailable" });
  });
});
