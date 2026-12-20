import { describe, expect, it } from "vitest";
import { MAX_PRESETS } from "@/features/settings/limits";
import type { Preset, Settings } from "@/features/settings/types";
import {
  createPresetLibraryController,
  type PresetLibraryView,
} from "./presetLibraryController";
import {
  canStartPresetDelete,
  findListFocusRow,
  findPresetRow,
  findTabStopRow,
  pickDefaultPresetId,
  pickListTabStopId,
  pickRequestedSelection,
  pickSelectionAfterDelete,
  pickSessionSelection,
  PRESET_ROW_ID_ATTRIBUTE,
  presentAddPresetAction,
  presentDeletePresetAction,
  presentDuplicateSelectedAction,
  presentRestoreBuiltInAction,
} from "./presetListPresenter";

function createPreset(id: string, overrides: Partial<Preset> = {}): Preset {
  return {
    id,
    name: `Preset ${id}`,
    container: "mp4",
    defaultStreams: "videoAndAudio",
    videoEncoder: "libx264",
    audioEncoder: "aac",
    audioBitrate: 320,
    audioSampleRate: "source",
    audioChannels: "source",
    audioGainTenthsDb: 0,
    adjustAudioGainByDefault: false,
    quality: { kind: "crf", value: 20 },
    resolution: "source",
    frameRate: "source",
    pixelFormat: "yuv420p",
    videoOptions: [],
    audioOptions: [],
    ...overrides,
  };
}

/**
 * Drives a real controller to the view under test, so each action is presented from the view
 * the controller really produces and not from a hand-built copy of it.
 */
function viewAfter(
  presets: Preset[],
  act: (controller: ReturnType<typeof createPresetLibraryController>) => void = () =>
    undefined,
): PresetLibraryView {
  const settings: Settings = { schemaVersion: 5, revision: 7, presets };
  const controller = createPresetLibraryController({ getSettings: () => settings });
  act(controller);
  return controller.getView();
}

describe("pickDefaultPresetId", () => {
  const presets = [createPreset("a"), createPreset("b"), createPreset("c")];

  it("selects the active preset", () => {
    expect(pickDefaultPresetId(presets, "b")).toBe("b");
  });

  it("selects the first preset when no preset has the active id", () => {
    expect(pickDefaultPresetId(presets, "gone")).toBe("a");
  });

  it("selects the first preset when there is no active id", () => {
    expect(pickDefaultPresetId(presets, null)).toBe("a");
  });

  it("returns null for an empty library", () => {
    expect(pickDefaultPresetId([], "a")).toBeNull();
    expect(pickDefaultPresetId([], null)).toBeNull();
  });
});

describe("pickSessionSelection", () => {
  const presets = [createPreset("a"), createPreset("b"), createPreset("c")];
  const clean = {
    presets,
    activePresetId: "a",
    selectedPresetId: null,
    dirty: false,
    pending: false,
  };

  it("selects the default preset when the tab mounts", () => {
    expect(pickSessionSelection(clean)).toBe("a");
    expect(pickSessionSelection({ ...clean, activePresetId: null })).toBe("a");
    expect(pickSessionSelection({ ...clean, activePresetId: "gone" })).toBe("a");
    expect(pickSessionSelection({ ...clean, activePresetId: "b" })).toBe("b");
  });

  // A session that begins while a preset is already selected.
  it("moves the selection of the last session to the default preset", () => {
    expect(pickSessionSelection({ ...clean, selectedPresetId: "b" })).toBe("a");
  });

  it("keeps a selection that is already the default preset", () => {
    expect(pickSessionSelection({ ...clean, selectedPresetId: "a" })).toBeNull();
  });

  it("never discards an unsaved edit, and never selects under a write in flight", () => {
    expect(
      pickSessionSelection({ ...clean, selectedPresetId: "b", dirty: true }),
    ).toBeNull();
    expect(
      pickSessionSelection({ ...clean, selectedPresetId: "b", pending: true }),
    ).toBeNull();
  });

  it("selects nothing in an empty library", () => {
    expect(
      pickSessionSelection({ ...clean, presets: [], activePresetId: null }),
    ).toBeNull();
  });
});

describe("pickRequestedSelection", () => {
  const presets = [createPreset("a"), createPreset("b"), createPreset("c")];
  const clean = {
    presets,
    selectedPresetId: "a",
    dirty: false,
    pending: false,
  };

  it("selects the preset that an opening of the window names", () => {
    expect(pickRequestedSelection(clean, "c")).toBe("c");
    expect(pickRequestedSelection({ ...clean, selectedPresetId: null }, "b")).toBe("b");
  });

  it("keeps the selection for the preset that already shows and for an unknown preset", () => {
    expect(pickRequestedSelection(clean, "a")).toBeNull();
    expect(pickRequestedSelection(clean, "gone")).toBeNull();
  });

  // The window was open with an edit in progress when the export setup step opened it.
  it("never discards an unsaved edit, and never selects under a write in flight", () => {
    expect(pickRequestedSelection({ ...clean, dirty: true }, "c")).toBeNull();
    expect(pickRequestedSelection({ ...clean, pending: true }, "c")).toBeNull();
  });
});

describe("pickSelectionAfterDelete", () => {
  const ids = ["a", "b", "c"];

  it("selects the row after the deleted row", () => {
    expect(pickSelectionAfterDelete(ids, "a")).toBe("b");
    expect(pickSelectionAfterDelete(ids, "b")).toBe("c");
  });

  it("selects the row before the deleted row when it was the last row", () => {
    expect(pickSelectionAfterDelete(ids, "c")).toBe("b");
  });

  it("returns null when the deleted row was the only row", () => {
    expect(pickSelectionAfterDelete(["a"], "a")).toBeNull();
  });

  it("returns null when no row has the id", () => {
    expect(pickSelectionAfterDelete(ids, "gone")).toBeNull();
    expect(pickSelectionAfterDelete([], "a")).toBeNull();
  });
});

describe("pickListTabStopId", () => {
  const ids = ["a", "b", "c"];

  it("puts the Tab stop on the selected row", () => {
    expect(pickListTabStopId(ids, "b")).toBe("b");
  });

  it("puts the Tab stop on the first row when no row is selected", () => {
    expect(pickListTabStopId(ids, null)).toBe("a");
  });

  it("puts the Tab stop on the first row when the selection names no row", () => {
    expect(pickListTabStopId(ids, "gone")).toBe("a");
  });

  it("returns null for an empty list", () => {
    expect(pickListTabStopId([], null)).toBeNull();
  });
});

describe("presentAddPresetAction", () => {
  const ready = { ready: true, canAdd: true, pending: false };

  it("enables Add with no reason", () => {
    expect(presentAddPresetAction(ready)).toStrictEqual({
      disabled: false,
      reason: null,
    });
  });

  it("disables Add with no reason before the document loads", () => {
    expect(presentAddPresetAction({ ...ready, ready: false })).toStrictEqual({
      disabled: true,
      reason: null,
    });
  });

  it("disables Add in a full library and gives the limit message", () => {
    expect(presentAddPresetAction({ ...ready, canAdd: false })).toStrictEqual({
      disabled: true,
      reason: { key: "settings.preset.limitReached", values: { max: MAX_PRESETS } },
    });
  });

  it("disables Add with no reason while a write is in flight", () => {
    expect(presentAddPresetAction({ ...ready, pending: true })).toStrictEqual({
      disabled: true,
      reason: null,
    });
  });

  // The section asks about the draft first, so an unsaved edit leaves Add on.
  it("keeps Add on over an unsaved draft", () => {
    const view = viewAfter([createPreset("a")], (controller) => {
      controller.select("a");
      controller.setName("Edited");
    });
    expect(view.dirty).toBe(true);
    expect(presentAddPresetAction(view).disabled).toBe(false);
  });
});

describe("canStartPresetDelete", () => {
  it("is true when the document is loaded and no write is in flight", () => {
    expect(canStartPresetDelete({ ready: true, pending: false })).toBe(true);
  });

  it("is false before the document loads or while a write is in flight", () => {
    expect(canStartPresetDelete({ ready: false, pending: false })).toBe(false);
    expect(canStartPresetDelete({ ready: true, pending: true })).toBe(false);
  });
});

describe("presentDeletePresetAction", () => {
  const presets = [createPreset("a"), createPreset("b")];

  it("enables Delete for a selected preset", () => {
    const view = viewAfter(presets, (controller) => controller.select("b"));
    expect(presentDeletePresetAction(view)).toStrictEqual({
      disabled: false,
      reason: null,
    });
  });

  it("disables Delete when no preset is selected", () => {
    expect(presentDeletePresetAction(viewAfter(presets)).disabled).toBe(true);
  });

  it("disables Delete when the selection names no preset", () => {
    const view = viewAfter(presets, (controller) => controller.select("gone"));
    expect(presentDeletePresetAction(view).disabled).toBe(true);
  });

  it("disables Delete while a write is in flight or before the document loads", () => {
    const view = viewAfter(presets, (controller) => controller.select("a"));
    expect(presentDeletePresetAction({ ...view, pending: true }).disabled).toBe(true);
    expect(presentDeletePresetAction({ ...view, ready: false }).disabled).toBe(true);
  });

  // The delete confirmation covers an unsaved edit of the preset it deletes.
  it("keeps Delete on over an unsaved draft", () => {
    const view = viewAfter(presets, (controller) => {
      controller.select("a");
      controller.setName("Edited");
    });
    expect(presentDeletePresetAction(view).disabled).toBe(false);
  });

  // ADR 088: a dirty draft whose preset another copy deleted stays, and Delete and Duplicate
  // act on the stored preset.
  it("disables Delete and Duplicate while the document does not hold the preset of a dirty draft", () => {
    let settings: Settings = { schemaVersion: 5, revision: 7, presets };
    const controller = createPresetLibraryController({ getSettings: () => settings });
    controller.select("a");
    controller.setName("Edited");
    settings = { schemaVersion: 5, revision: 8, presets: [createPreset("b")] };
    controller.syncFromSettings(settings, "ready");

    const view = controller.getView();
    expect(view.draft?.name).toBe("Edited");
    expect(presentDeletePresetAction(view).disabled).toBe(true);
    expect(presentDuplicateSelectedAction(view).disabled).toBe(true);
  });
});

describe("presentDuplicateSelectedAction", () => {
  const presets = [createPreset("a"), createPreset("b")];

  it("enables Duplicate for a clean, selected preset", () => {
    const view = viewAfter(presets, (controller) => controller.select("a"));
    expect(presentDuplicateSelectedAction(view)).toStrictEqual({
      disabled: false,
      reason: null,
    });
  });

  it("disables Duplicate with no reason when no preset is selected", () => {
    expect(presentDuplicateSelectedAction(viewAfter(presets))).toStrictEqual({
      disabled: true,
      reason: null,
    });
  });

  it("disables Duplicate with no reason before the document loads", () => {
    const view = viewAfter(presets, (controller) => controller.select("a"));
    expect(presentDuplicateSelectedAction({ ...view, ready: false })).toStrictEqual({
      disabled: true,
      reason: null,
    });
  });

  it("keeps the rules of presentDuplicatePresetAction for a selected preset", () => {
    const dirty = viewAfter(presets, (controller) => {
      controller.select("a");
      controller.setName("Edited");
    });
    expect(presentDuplicateSelectedAction(dirty)).toStrictEqual({
      disabled: true,
      reason: { key: "settings.preset.duplicateBlockedUnsaved" },
    });

    const clean = viewAfter(presets, (controller) => controller.select("a"));
    expect(presentDuplicateSelectedAction({ ...clean, canAdd: false })).toStrictEqual({
      disabled: true,
      reason: { key: "settings.preset.limitReached", values: { max: MAX_PRESETS } },
    });
    expect(presentDuplicateSelectedAction({ ...clean, pending: true })).toStrictEqual({
      disabled: true,
      reason: null,
    });
  });
});

describe("presentRestoreBuiltInAction", () => {
  it("enables Restore Built-in Presets when the document is loaded and no write is in flight", () => {
    expect(presentRestoreBuiltInAction({ ready: true, pending: false })).toStrictEqual({
      disabled: false,
      reason: null,
    });
  });

  it("disables Restore Built-in Presets before the document loads or while a write is in flight", () => {
    expect(presentRestoreBuiltInAction({ ready: false, pending: false }).disabled).toBe(
      true,
    );
    expect(presentRestoreBuiltInAction({ ready: true, pending: true }).disabled).toBe(
      true,
    );
  });
});

describe("findPresetRow", () => {
  type FakeRow = { id: string; getAttribute: (name: string) => string | null };

  function fakeList(ids: readonly string[]) {
    const rows: FakeRow[] = ids.map((id) => ({
      id,
      getAttribute: (name) => (name === PRESET_ROW_ID_ATTRIBUTE ? id : null),
    }));
    const selectors: string[] = [];
    const list = {
      querySelectorAll: (selector: string) => {
        selectors.push(selector);
        return rows;
      },
    };
    return { list: list as unknown as HTMLElement, rows, selectors };
  }

  it("returns the row whose attribute holds the id", () => {
    const { list, rows } = fakeList(["a", "b", "c"]);
    expect(findPresetRow(list, "b")).toBe(rows[1]);
  });

  // The id is free text, so the query names the attribute only, and the match compares values.
  it("finds an id that would not parse inside a selector", () => {
    const { list, rows, selectors } = fakeList(['a"] b', "c"]);
    expect(findPresetRow(list, 'a"] b')).toBe(rows[0]);
    expect(selectors).toStrictEqual([`[${PRESET_ROW_ID_ATTRIBUTE}]`]);
  });

  it("returns null for no list, no id, or no matching row", () => {
    const { list } = fakeList(["a"]);
    expect(findPresetRow(null, "a")).toBeNull();
    expect(findPresetRow(list, null)).toBeNull();
    expect(findPresetRow(list, "gone")).toBeNull();
  });
});

describe("findTabStopRow", () => {
  it("asks the list for the row that holds the Tab stop", () => {
    const row = { id: "b" };
    const selectors: string[] = [];
    const list = {
      querySelector: (selector: string) => {
        selectors.push(selector);
        return row;
      },
    } as unknown as HTMLElement;

    expect(findTabStopRow(list)).toBe(row);
    expect(selectors).toStrictEqual([`[${PRESET_ROW_ID_ATTRIBUTE}][tabindex="0"]`]);
  });

  it("returns null for no list, or a list with no rows", () => {
    const empty = { querySelector: () => null } as unknown as HTMLElement;
    expect(findTabStopRow(null)).toBeNull();
    expect(findTabStopRow(empty)).toBeNull();
  });
});

describe("findListFocusRow", () => {
  type FakeRow = { id: string; getAttribute: (name: string) => string | null };

  function fakeList(ids: readonly string[], tabStopId: string | null) {
    const rows: FakeRow[] = ids.map((id) => ({
      id,
      getAttribute: (name) => (name === PRESET_ROW_ID_ATTRIBUTE ? id : null),
    }));
    const list = {
      querySelectorAll: () => rows,
      querySelector: () => rows.find((row) => row.id === tabStopId) ?? null,
    };
    return { list: list as unknown as HTMLElement, rows };
  }

  // A slow delete: the deleted row "b" still holds the Tab stop, and the neighbour "c" is on
  // screen. The focus goes to the neighbour, not to the row that is about to leave.
  it("prefers the row of the preferred id while it is on screen", () => {
    const { list, rows } = fakeList(["a", "b", "c"], "b");
    expect(findListFocusRow(list, "c")).toBe(rows[2]);
  });

  // The write ended and the selection is empty for a moment, so the Tab stop is on the first row.
  it("keeps the preferred row when the Tab stop moved to the first row", () => {
    const { list, rows } = fakeList(["a", "c"], "a");
    expect(findListFocusRow(list, "c")).toBe(rows[1]);
  });

  it("falls back to the Tab stop when the preferred row is not on screen, or there is none", () => {
    const { list, rows } = fakeList(["a", "b"], "b");
    expect(findListFocusRow(list, "gone")).toBe(rows[1]);
    expect(findListFocusRow(list, null)).toBe(rows[1]);
  });

  it("returns null for an empty list or no list", () => {
    const { list } = fakeList([], null);
    expect(findListFocusRow(list, "a")).toBeNull();
    expect(findListFocusRow(null, "a")).toBeNull();
  });
});
