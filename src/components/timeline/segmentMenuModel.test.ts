import { describe, expect, it, vi } from "vitest";
import {
  describeContextMenuTarget,
  shouldSuppressContextMenu,
  type ContextMenuElement,
} from "@/components/layout/contextMenuPolicy";
import {
  SHORTCUT_ACTIONS,
  type ShortcutPlatform,
} from "@/components/layout/shortcutBindings";
import {
  planShortcutCommand,
  type ShortcutProbe,
  type ShortcutSnapshot,
} from "@/components/layout/shortcutCommands";
import {
  resolveShortcutKeyNames,
  type ShortcutKeyNames,
} from "@/components/layout/shortcutLabels";
import { createI18nInstance } from "@/i18n";
import { en } from "@/i18n/locales/en";
import { zhCN } from "@/i18n/locales/zh-CN";
import type { Pts, Segment, TickCount } from "@/types/project";
import {
  SEGMENT_MENU_ACTIONS,
  SEGMENT_MENU_DIALOG_ACTIONS,
  SEGMENT_MENU_DELETE_SELECTION_LABEL_KEY,
  SEGMENT_MENU_EXPORT_SELECTION_LABEL_KEY,
  SEGMENT_MENU_LABEL_KEYS,
  SEGMENT_MENU_LAYOUT,
  SEGMENT_MENU_PAUSE_LABEL_KEY,
  SEGMENT_MENU_SELECTION_ACTIONS,
  buildSegmentMenuEntries,
  canOpenSegmentMenu,
  createSegmentMenuSourceTracker,
  isContextMenuPress,
  listenForSegmentMenuSourceReset,
  planSegmentMenuCommand,
  resolveSegmentMenuPosition,
  resolveSegmentMenuTarget,
  takeSegmentContextMenuEvent,
  type SegmentMenuEntry,
  type SegmentMenuItem,
  type SegmentMenuOpenInput,
  type SegmentMenuTarget,
} from "./segmentMenuModel";

const pts = (value: string): Pts => value as Pts;
const ticks = (value: string): TickCount => value as TickCount;

const SOURCE_ID = "source-1";

/** Walks a dotted key through a catalog, the way i18next resolves it. */
function lookup(catalog: unknown, key: string): string {
  const value = key.split(".").reduce<unknown>((node, part) => {
    if (node !== null && typeof node === "object" && part in node) {
      return (node as Record<string, unknown>)[part];
    }
    return undefined;
  }, catalog);
  if (typeof value !== "string") {
    throw new Error(`missing catalog key ${key}`);
  }
  return value;
}

/**
 * Reads a label, and a plural label with its count, the way i18next reads these catalogs:
 * English has a `_one` form, and Chinese has the `_other` form only.
 */
function translateFrom(catalog: unknown, hasOneForm: boolean) {
  return (key: string, values?: { readonly count: number }): string => {
    if (values === undefined) {
      return lookup(catalog, key);
    }
    const form = hasOneForm && values.count === 1 ? "_one" : "_other";
    return lookup(catalog, `${key}${form}`).replaceAll(
      "{{count}}",
      String(values.count),
    );
  };
}

const enTranslate = translateFrom(en, true);
const zhTranslate = translateFrom(zhCN, false);
const EN_NAMES: ShortcutKeyNames = resolveShortcutKeyNames(enTranslate);
const ZH_NAMES: ShortcutKeyNames = resolveShortcutKeyNames(zhTranslate);

function segment(id: string, inPts: string, outPts: string): Segment {
  return { id, sourceId: SOURCE_ID, inPts: pts(inPts), outPts: pts(outPts) };
}

const SEGMENT_A = segment("a", "90000", "180000");
const SEGMENT_B = segment("b", "270000", "360000");

/** The menu of segment `b` alone. */
const SEGMENT_B_TARGET: SegmentMenuTarget = { kind: "segment", segmentId: "b" };

/** The menu of the selection of `a` and `b` (ADR 045). */
const SELECTION_TARGET: SegmentMenuTarget = {
  kind: "selection",
  segmentIds: ["a", "b"],
};

/** A snapshot with `a` and `b` selected, so nothing is current. */
function selectionSnapshot(): ShortcutSnapshot {
  return snapshot({
    timeline: { currentSegmentId: null, selectedSegmentIds: ["a", "b"] },
  });
}

function probe(): ShortcutProbe {
  return {
    videoStartPts: pts("0"),
    videoTimeBase: { n: 1, d: 90_000 },
    videoDurationTicks: ticks("900000"),
    approximateDurationSeconds: 10.01,
    avgFrameRate: { n: 30, d: 1 },
    rFrameRate: { n: 30, d: 1 },
  };
}

interface SnapshotOverrides {
  readonly probe?: ShortcutProbe | null;
  readonly playback?: Partial<ShortcutSnapshot["playback"]>;
  readonly timeline?: Partial<ShortcutSnapshot["timeline"]>;
  readonly isTrimDragging?: boolean;
}

/**
 * Gives a timeline with no selection the selection that the store keeps: the current segment
 * alone (ADR 045).
 */
function withSelection(
  timeline: Omit<ShortcutSnapshot["timeline"], "selectedSegmentIds"> &
    Partial<Pick<ShortcutSnapshot["timeline"], "selectedSegmentIds">>,
): ShortcutSnapshot["timeline"] {
  return {
    ...timeline,
    selectedSegmentIds:
      timeline.selectedSegmentIds ??
      (timeline.currentSegmentId === null ? [] : [timeline.currentSegmentId]),
  };
}

/**
 * A calibrated, attached, ready and paused source with the frame at 5 s (PTS 450000) on screen,
 * two segments, and segment "b" current, as the menu leaves it when it opens on "b".
 */
function snapshot(overrides: SnapshotOverrides = {}): ShortcutSnapshot {
  return {
    probe: overrides.probe === undefined ? probe() : overrides.probe,
    playback: {
      isAttached: true,
      isReady: true,
      isPlaying: false,
      calibrationStatus: "ready",
      presentedFrame: { mediaTime: 5, inferredSourcePts: pts("450000") },
      seekTargetSeconds: null,
      runtimeBrowserDurationSeconds: 10.02,
      approximateBrowserTimeSeconds: 5,
      displayedStepPts: null,
      ...overrides.playback,
    },
    timeline: withSelection({
      // No clip list: the snapshot reads the derived segments of one clip (ADR 066).
      clips: [],
      sequenceSegments: [],
      sequenceSources: {},
      sourceId: SOURCE_ID,
      segments: [SEGMENT_A, SEGMENT_B],
      currentSegmentId: "b",
      pendingInPts: null,
      nextUndo: null,
      nextRedo: null,
      ...overrides.timeline,
    }),
    viewport: { zoom: 1, maxZoom: 8 },
    isTrimDragging: overrides.isTrimDragging ?? false,
  };
}

function items(entries: readonly SegmentMenuEntry[]): SegmentMenuItem[] {
  return entries.filter((entry): entry is SegmentMenuItem => entry.kind === "item");
}

function build(
  platform: ShortcutPlatform,
  state: ShortcutSnapshot = snapshot(),
  options: { readonly zh?: boolean; readonly segmentId?: string } = {},
) {
  return buildSegmentMenuEntries({
    target: { kind: "segment", segmentId: options.segmentId ?? "b" },
    snapshot: state,
    platform,
    keyNames: options.zh === true ? ZH_NAMES : EN_NAMES,
    translate: options.zh === true ? zhTranslate : enTranslate,
  });
}

/** The enabled state of each item, by action. */
function enabledOf(entries: readonly SegmentMenuEntry[]): Record<string, boolean> {
  return Object.fromEntries(items(entries).map((item) => [item.action, item.enabled]));
}

describe("the layout of the segment menu", () => {
  // ADR 067 puts Export Segment… directly after Rename….
  it("holds Go to In, Go to Out, Play Segment, Rename… and Export Segment… between two separators, and Delete Segment", () => {
    expect(SEGMENT_MENU_LAYOUT).toStrictEqual([
      { kind: "item", action: "goToSegmentIn" },
      { kind: "item", action: "goToSegmentOut" },
      { kind: "item", action: "playSegment" },
      { kind: "separator" },
      { kind: "item", action: "renameSegment" },
      { kind: "item", action: "exportSelectedSegments" },
      { kind: "separator" },
      { kind: "item", action: "deleteSegment" },
    ]);
  });

  it("runs Rename… and Export Segment… after the menu closes, because they open a dialog (ADR 065, ADR 067)", () => {
    expect([...SEGMENT_MENU_DIALOG_ACTIONS]).toStrictEqual([
      "renameSegment",
      "exportSelectedSegments",
    ]);
  });

  it("lets Delete and Export Selected Segments act on a selection (ADR 045, ADR 067)", () => {
    expect([...SEGMENT_MENU_SELECTION_ACTIONS]).toStrictEqual([
      "exportSelectedSegments",
      "deleteSegment",
    ]);
  });

  it("names each action of the menu once, and each is an action of the key table", () => {
    const actions = SEGMENT_MENU_LAYOUT.flatMap((slot) =>
      slot.kind === "item" ? [slot.action] : [],
    );
    expect(actions).toStrictEqual([...SEGMENT_MENU_ACTIONS]);
    for (const action of actions) {
      expect(SHORTCUT_ACTIONS).toContain(action);
    }
  });

  it("leaves out the actions that act at the playhead or that end the selection", () => {
    const actions: readonly string[] = SEGMENT_MENU_ACTIONS;
    for (const action of ["markIn", "markOut", "finishSegment"]) {
      expect(actions).not.toContain(action);
    }
  });

  it("has a label in both catalogs, with the names of the interface in English", () => {
    for (const key of Object.values(SEGMENT_MENU_LABEL_KEYS)) {
      expect(lookup(zhCN, key)).not.toBe("");
    }
    expect(lookup(en, SEGMENT_MENU_LABEL_KEYS.goToSegmentIn)).toBe("Go to In");
    expect(lookup(en, SEGMENT_MENU_LABEL_KEYS.goToSegmentOut)).toBe("Go to Out");
    expect(lookup(en, SEGMENT_MENU_LABEL_KEYS.playSegment)).toBe("Play Segment");
    // The pause label is the one of the Play button while it plays.
    expect(lookup(en, SEGMENT_MENU_PAUSE_LABEL_KEY)).toBe("Pause");
    expect(lookup(zhCN, SEGMENT_MENU_PAUSE_LABEL_KEY)).not.toBe("");
    expect(lookup(en, SEGMENT_MENU_LABEL_KEYS.deleteSegment)).toBe("Delete Segment");
    expect(lookup(en, SEGMENT_MENU_LABEL_KEYS.renameSegment)).toBe("Rename…");
    expect(lookup(zhCN, SEGMENT_MENU_LABEL_KEYS.renameSegment)).toBe("重命名…");
    expect(lookup(en, SEGMENT_MENU_LABEL_KEYS.exportSelectedSegments)).toBe(
      "Export Segment…",
    );
    expect(lookup(zhCN, SEGMENT_MENU_LABEL_KEYS.exportSelectedSegments)).toBe(
      "导出片段…",
    );
    expect(enTranslate(SEGMENT_MENU_EXPORT_SELECTION_LABEL_KEY, { count: 3 })).toBe(
      "Export 3 Segments…",
    );
    expect(zhTranslate(SEGMENT_MENU_EXPORT_SELECTION_LABEL_KEY, { count: 3 })).toBe(
      "导出 3 个片段…",
    );
  });
});

describe("buildSegmentMenuEntries", () => {
  it("gives the entries in the order of the layout", () => {
    expect(
      build("macos").map((entry) => (entry.kind === "item" ? entry.action : "|")),
    ).toEqual([
      "goToSegmentIn",
      "goToSegmentOut",
      "playSegment",
      "|",
      "renameSegment",
      "exportSelectedSegments",
      "|",
      "deleteSegment",
    ]);
  });

  it("carries the accelerator of the binding table on macOS, which AppKit draws as ⇧I and ⌫", () => {
    expect(
      items(build("macos")).map(({ label, text, shortcut, accelerator }) => ({
        label,
        text,
        shortcut,
        accelerator,
      })),
    ).toStrictEqual([
      {
        label: "Go to In",
        text: "Go to In",
        shortcut: "⇧I",
        accelerator: "Shift+KeyI",
      },
      {
        label: "Go to Out",
        text: "Go to Out",
        shortcut: "⇧O",
        accelerator: "Shift+KeyO",
      },
      {
        label: "Play Segment",
        text: "Play Segment",
        shortcut: "/",
        accelerator: "Slash",
      },
      // AppKit draws the accelerator F2 as F2 (ADR 065).
      {
        label: "Rename…",
        text: "Rename…",
        shortcut: "F2",
        accelerator: "F2",
      },
      // Export Selected Segments has no binding, so no key and no accelerator (ADR 067).
      {
        label: "Export Segment…",
        text: "Export Segment…",
        shortcut: null,
        accelerator: null,
      },
      // The Mac key labelled delete sends Backspace, so the menu shows ⌫ (`shortcutFor`).
      {
        label: "Delete Segment",
        text: "Delete Segment",
        shortcut: "⌫",
        accelerator: "Backspace",
      },
    ]);
  });

  it("puts the key of formatShortcut after a tab on Windows, and no accelerator", () => {
    expect(
      items(build("windows")).map(({ text, shortcut, accelerator }) => ({
        text,
        shortcut,
        accelerator,
      })),
    ).toStrictEqual([
      { text: "Go to In\tShift+I", shortcut: "Shift+I", accelerator: null },
      { text: "Go to Out\tShift+O", shortcut: "Shift+O", accelerator: null },
      { text: "Play Segment\t/", shortcut: "/", accelerator: null },
      { text: "Rename…\tF2", shortcut: "F2", accelerator: null },
      // No key after a tab for an action with no binding (ADR 067).
      { text: "Export Segment…", shortcut: null, accelerator: null },
      { text: "Delete Segment\tDelete", shortcut: "Delete", accelerator: null },
    ]);
  });

  it("reads the labels and the key names from the catalog of the interface", () => {
    expect(
      items(build("windows", snapshot(), { zh: true })).map((item) => item.text),
    ).toEqual([
      "跳转到入点\tShift+I",
      "跳转到出点\tShift+O",
      "播放片段\t/",
      "重命名…\tF2",
      "导出片段…",
      "删除片段\tDelete",
    ]);
    expect(
      items(build("macos", snapshot(), { zh: true })).map((item) => item.text),
    ).toEqual([
      "跳转到入点",
      "跳转到出点",
      "播放片段",
      "重命名…",
      "导出片段…",
      "删除片段",
    ]);
  });

  it("doubles an ampersand, so the native menu does not read it as a mnemonic", () => {
    for (const platform of ["macos", "windows"] as const) {
      const [first] = items(
        buildSegmentMenuEntries({
          target: SEGMENT_B_TARGET,
          snapshot: snapshot(),
          platform,
          keyNames: EN_NAMES,
          translate: () => "In & Out",
        }),
      );
      expect(first?.label).toBe("In & Out");
      expect(first?.text.startsWith("In && Out")).toBe(true);
    }
  });

  it("doubles an ampersand in the key after the tab on Windows too", () => {
    const [first] = items(
      buildSegmentMenuEntries({
        target: SEGMENT_B_TARGET,
        snapshot: snapshot(),
        platform: "windows",
        keyNames: { ...EN_NAMES, shift: "Sh&ift" },
        translate: enTranslate,
      }),
    );
    expect(first?.shortcut).toBe("Sh&ift+I");
    expect(first?.text).toBe("Go to In\tSh&&ift+I");
  });

  it("enables every item for a current segment away from the playhead", () => {
    expect(enabledOf(build("macos"))).toStrictEqual({
      goToSegmentIn: true,
      goToSegmentOut: true,
      playSegment: true,
      renameSegment: true,
      exportSelectedSegments: true,
      deleteSegment: true,
    });
  });

  // The one predicate of ADR 026: each item is enabled exactly when its key would act.
  it.each<[string, ShortcutSnapshot]>([
    ["a calibrated source", snapshot()],
    ["no media", snapshot({ probe: null })],
    ["no attached element", snapshot({ playback: { isAttached: false } })],
    ["no metadata yet", snapshot({ playback: { isReady: false } })],
    [
      "an open calibration",
      snapshot({ playback: { calibrationStatus: "calibrating" } }),
    ],
    ["no calibration", snapshot({ playback: { calibrationStatus: "unavailable" } })],
    [
      "the In frame on screen",
      snapshot({
        playback: {
          presentedFrame: { mediaTime: 3, inferredSourcePts: pts("270000") },
        },
      }),
    ],
    [
      "the Out frame on screen",
      snapshot({
        playback: {
          presentedFrame: { mediaTime: 4, inferredSourcePts: pts("360000") },
        },
      }),
    ],
    [
      "a pending seek",
      snapshot({ playback: { presentedFrame: null, seekTargetSeconds: 3 } }),
    ],
    ["a drag trim", snapshot({ isTrimDragging: true })],
    ["no current segment", snapshot({ timeline: { currentSegmentId: null } })],
    ["another current segment", snapshot({ timeline: { currentSegmentId: "a" } })],
  ])("enables an item exactly when its key acts, with %s", (_name, state) => {
    const isCurrent = state.timeline.currentSegmentId === "b";
    for (const item of items(build("windows", state))) {
      expect(item.enabled, item.action).toBe(
        isCurrent && planShortcutCommand(item.action, state) !== null,
      );
    }
  });

  it("disables and keeps the items whose condition is false", () => {
    // The In frame of "b" is on screen, so Go to In would seek onto the frame on screen.
    const atIn = build(
      "macos",
      snapshot({
        playback: {
          presentedFrame: { mediaTime: 3, inferredSourcePts: pts("270000") },
        },
      }),
    );
    expect(atIn).toHaveLength(SEGMENT_MENU_LAYOUT.length);
    expect(enabledOf(atIn)).toStrictEqual({
      goToSegmentIn: false,
      goToSegmentOut: true,
      playSegment: true,
      renameSegment: true,
      exportSelectedSegments: true,
      deleteSegment: true,
    });

    // A source that cannot calibrate has no exact boundary seek, and Delete still acts.
    expect(
      enabledOf(
        build("macos", snapshot({ playback: { calibrationStatus: "unavailable" } })),
      ),
    ).toStrictEqual({
      goToSegmentIn: false,
      goToSegmentOut: false,
      // Play Segment needs a ready calibration (ADR 026).
      playSegment: false,
      // Rename reads no time (ADR 065).
      renameSegment: true,
      // Export Selected Segments needs what Export needs: open media (ADR 067).
      exportSelectedSegments: true,
      deleteSegment: true,
    });

    // A drag trim locks the edit keys (ADR 030).
    expect(enabledOf(build("macos", snapshot({ isTrimDragging: true })))).toMatchObject(
      {
        renameSegment: false,
        deleteSegment: false,
      },
    );

    // With no active source, nothing that reads the preview can act. Rename reads only the
    // current segment (ADR 065), so it stays available while the preview loads a clip.
    expect(enabledOf(build("macos", snapshot({ probe: null })))).toStrictEqual({
      goToSegmentIn: false,
      goToSegmentOut: false,
      playSegment: false,
      renameSegment: true,
      exportSelectedSegments: false,
      deleteSegment: false,
    });
    expect(
      enabledOf(build("macos", snapshot({ playback: { isReady: false } }))),
    ).toMatchObject({ renameSegment: true, deleteSegment: false });
    // An armed edge press locks Rename, before it becomes a trim (ADR 065).
    expect(
      enabledOf(build("macos", { ...snapshot(), isTrimArmed: true })),
    ).toMatchObject({ renameSegment: false, deleteSegment: true });
  });

  it("names the command that each item plans", () => {
    expect(items(build("macos")).map((item) => item.commandKind)).toStrictEqual([
      "seekToPts",
      "seekToPts",
      "playSegment",
      "renameSegment",
      "exportSelectedSegments",
      "deleteSegment",
    ]);
    expect(
      items(build("macos", snapshot({ probe: null }))).map((item) => item.commandKind),
    ).toStrictEqual([null, null, null, "renameSegment", null, null]);
  });

  describe("Play Segment while a segment plays", () => {
    const playing = (overrides: SnapshotOverrides = {}) =>
      snapshot({
        ...overrides,
        playback: {
          isPlaying: true,
          playbackStop: {
            phase: "playing",
            inPts: SEGMENT_B.inPts,
            outPts: SEGMENT_B.outPts,
          },
          ...overrides.playback,
        },
      });
    const playItem = (entries: readonly SegmentMenuEntry[]) =>
      items(entries).find((item) => item.action === "playSegment");

    it("shows Pause with the key of Play Segment, because the key then pauses", () => {
      expect(planShortcutCommand("playSegment", playing())).toStrictEqual({
        kind: "pause",
      });
      expect(playItem(build("macos", playing()))).toMatchObject({
        label: "Pause",
        text: "Pause",
        accelerator: "Slash",
        enabled: true,
        commandKind: "pause",
      });
      expect(playItem(build("windows", playing()))?.text).toBe("Pause\t/");
      expect(playItem(build("windows", playing(), { zh: true }))?.text).toBe(
        `${lookup(zhCN, SEGMENT_MENU_PAUSE_LABEL_KEY)}\t/`,
      );
    });

    it("shows Play Segment again once the segment has stopped", () => {
      const stopped = snapshot({
        playback: {
          playbackStop: {
            phase: "stopped",
            inPts: SEGMENT_B.inPts,
            outPts: SEGMENT_B.outPts,
            restPts: pts("357000"),
            windowEndSeconds: 4.1,
          },
        },
      });
      expect(playItem(build("macos", stopped))).toMatchObject({
        label: "Play Segment",
        commandKind: "playSegment",
      });
    });

    it("keeps the other items and their conditions", () => {
      expect(
        items(build("macos", playing())).map((item) => [item.label, item.enabled]),
      ).toStrictEqual([
        ["Go to In", true],
        ["Go to Out", true],
        ["Pause", true],
        ["Rename…", true],
        ["Export Segment…", true],
        ["Delete Segment", true],
      ]);
    });
  });
});

describe("planSegmentMenuCommand", () => {
  it("plans the command of the key while the segment of the menu is current", () => {
    const state = snapshot();
    expect(
      planSegmentMenuCommand("goToSegmentIn", SEGMENT_B_TARGET, state),
    ).toStrictEqual({
      kind: "seekToPts",
      pts: SEGMENT_B.inPts,
    });
    expect(
      planSegmentMenuCommand("goToSegmentOut", SEGMENT_B_TARGET, state),
    ).toStrictEqual({
      kind: "seekToPts",
      pts: SEGMENT_B.outPts,
    });
    expect(
      planSegmentMenuCommand("deleteSegment", SEGMENT_B_TARGET, state),
    ).toStrictEqual({
      kind: "deleteSegment",
    });
    expect(
      planSegmentMenuCommand("renameSegment", SEGMENT_B_TARGET, state),
    ).toStrictEqual({ kind: "renameSegment", segmentId: "b" });
    for (const action of SEGMENT_MENU_ACTIONS) {
      expect(planSegmentMenuCommand(action, SEGMENT_B_TARGET, state)).toStrictEqual(
        planShortcutCommand(action, state),
      );
    }
  });

  it("plans only the kind of command that the item showed", () => {
    const state = snapshot();
    expect(
      planSegmentMenuCommand("playSegment", SEGMENT_B_TARGET, state, "playSegment"),
    ).toStrictEqual({
      kind: "playSegment",
      inPts: SEGMENT_B.inPts,
      outPts: SEGMENT_B.outPts,
    });
    // The item said Pause, but the segment reached its stop while the menu was open, so the
    // key would now start a new playback.
    expect(
      planSegmentMenuCommand("playSegment", SEGMENT_B_TARGET, state, "pause"),
    ).toBeNull();
    // A disabled item runs nothing, whatever the state became.
    expect(
      planSegmentMenuCommand("deleteSegment", SEGMENT_B_TARGET, state, null),
    ).toBeNull();
    expect(
      planSegmentMenuCommand("deleteSegment", SEGMENT_B_TARGET, state, "deleteSegment"),
    ).toStrictEqual({ kind: "deleteSegment" });
  });

  it("plans nothing once another segment, or no segment, is current", () => {
    for (const currentSegmentId of ["a", null]) {
      const state = snapshot({ timeline: { currentSegmentId } });
      for (const action of SEGMENT_MENU_ACTIONS) {
        expect(planSegmentMenuCommand(action, SEGMENT_B_TARGET, state)).toBeNull();
      }
    }
  });

  // ADR 067 adds Export Selected Segments as the second action on a selection.
  it("plans only Delete and Export Selected Segments for a selection, while the selection is the one of the menu", () => {
    const state = selectionSnapshot();
    expect(
      planSegmentMenuCommand("deleteSegment", SELECTION_TARGET, state, "deleteSegment"),
    ).toStrictEqual({ kind: "deleteSegment" });
    expect(
      planSegmentMenuCommand(
        "exportSelectedSegments",
        SELECTION_TARGET,
        state,
        "exportSelectedSegments",
      ),
    ).toStrictEqual({ kind: "exportSelectedSegments", segmentIds: ["a", "b"] });
    // Go to In, Go to Out and Rename need one current segment, and Play Segment would act on
    // the segment at the playhead, which the menu did not name (ADR 045, ADR 065).
    for (const action of SEGMENT_MENU_ACTIONS) {
      if (action !== "deleteSegment" && action !== "exportSelectedSegments") {
        expect(planSegmentMenuCommand(action, SELECTION_TARGET, state)).toBeNull();
      }
    }
    // A selection that changed while the menu was open: the item runs nothing. The last case
    // is a selection that grew, with a third segment.
    const SEGMENT_C = segment("c", "450000", "540000");
    for (const selectedSegmentIds of [["a"], ["b"], [], ["a", "b", "c"]]) {
      const changed = snapshot({
        timeline: {
          segments: [SEGMENT_A, SEGMENT_B, SEGMENT_C],
          currentSegmentId:
            selectedSegmentIds.length === 1 ? selectedSegmentIds[0] : null,
          selectedSegmentIds,
        },
      });
      expect(
        planSegmentMenuCommand("deleteSegment", SELECTION_TARGET, changed),
      ).toBeNull();
      expect(
        planSegmentMenuCommand("exportSelectedSegments", SELECTION_TARGET, changed),
      ).toBeNull();
    }
  });

  it("plans Export Segment… for the segment of the menu only while it is selected alone (ADR 067)", () => {
    expect(
      planSegmentMenuCommand(
        "exportSelectedSegments",
        SEGMENT_B_TARGET,
        snapshot(),
        "exportSelectedSegments",
      ),
    ).toStrictEqual({ kind: "exportSelectedSegments", segmentIds: ["b"] });
    // Another current segment, or a selection that holds more than the segment of the menu.
    expect(
      planSegmentMenuCommand(
        "exportSelectedSegments",
        SEGMENT_B_TARGET,
        snapshot({ timeline: { currentSegmentId: "a" } }),
      ),
    ).toBeNull();
    expect(
      planSegmentMenuCommand(
        "exportSelectedSegments",
        SEGMENT_B_TARGET,
        snapshot({
          timeline: { currentSegmentId: "b", selectedSegmentIds: ["a", "b"] },
        }),
      ),
    ).toBeNull();
    // A plan of another kind than the item showed runs nothing.
    expect(
      planSegmentMenuCommand(
        "exportSelectedSegments",
        SEGMENT_B_TARGET,
        snapshot(),
        "deleteSegment",
      ),
    ).toBeNull();
  });

  it("runs Export Selected Segments for no menu while an import runs, or during a trim (ADR 067)", () => {
    for (const [target, state] of [
      [SEGMENT_B_TARGET, snapshot()],
      [SELECTION_TARGET, selectionSnapshot()],
    ] as const) {
      expect(
        planSegmentMenuCommand("exportSelectedSegments", target, {
          ...state,
          isImporting: true,
        }),
      ).toBeNull();
      expect(
        planSegmentMenuCommand("exportSelectedSegments", target, {
          ...state,
          isTrimDragging: true,
        }),
      ).toBeNull();
      expect(
        planSegmentMenuCommand("exportSelectedSegments", target, {
          ...state,
          isTrimArmed: true,
        }),
      ).toBeNull();
    }
  });
});

describe("resolveSegmentMenuTarget", () => {
  const segments = [SEGMENT_A, SEGMENT_B, segment("c", "450000", "540000")];

  it("keeps a selection of several segments that holds the segment of the request", () => {
    expect(
      resolveSegmentMenuTarget("b", {
        segments,
        selectedSegmentIds: ["a", "b"],
        sourceId: SOURCE_ID,
      }),
    ).toStrictEqual(SELECTION_TARGET);
  });

  it("names the segment alone in every other case", () => {
    for (const selectedSegmentIds of [[], ["b"], ["a"], ["a", "c"]]) {
      expect(
        resolveSegmentMenuTarget("b", {
          segments,
          selectedSegmentIds,
          sourceId: SOURCE_ID,
        }),
      ).toStrictEqual(SEGMENT_B_TARGET);
    }
  });

  it("counts only the selected segments of the active source", () => {
    const foreign = { ...segment("x", "0", "90000"), sourceId: "other" };
    expect(
      resolveSegmentMenuTarget("b", {
        segments: [...segments, foreign],
        selectedSegmentIds: ["b", "x"],
        sourceId: SOURCE_ID,
      }),
    ).toStrictEqual(SEGMENT_B_TARGET);
  });
});

describe("the menu of a selection of several segments", () => {
  // ADR 067: Export Selected Segments also acts on the selection, and names its count.
  it("keeps the shape of the menu, names the count on Delete and Export, and disables the rest", () => {
    for (const platform of ["macos", "windows"] as const) {
      const entries = buildSegmentMenuEntries({
        target: SELECTION_TARGET,
        snapshot: selectionSnapshot(),
        platform,
        keyNames: EN_NAMES,
        translate: enTranslate,
      });
      expect(entries.map((entry) => entry.kind)).toStrictEqual(
        SEGMENT_MENU_LAYOUT.map((slot) => slot.kind),
      );
      const list = items(entries);
      const remove = list.find((item) => item.action === "deleteSegment");
      expect(remove?.label).toBe("Delete 2 Segments");
      expect(remove?.enabled).toBe(true);
      expect(remove?.commandKind).toBe("deleteSegment");
      const exportItem = list.find((item) => item.action === "exportSelectedSegments");
      expect(exportItem?.label).toBe("Export 2 Segments…");
      expect(exportItem?.text).toBe("Export 2 Segments…");
      expect(exportItem?.shortcut).toBeNull();
      expect(exportItem?.accelerator).toBeNull();
      expect(exportItem?.enabled).toBe(true);
      expect(exportItem?.commandKind).toBe("exportSelectedSegments");
      for (const item of list) {
        if (
          item.action !== "deleteSegment" &&
          item.action !== "exportSelectedSegments"
        ) {
          expect(item.enabled).toBe(false);
          expect(item.label).toBe(enTranslate(SEGMENT_MENU_LABEL_KEYS[item.action]));
        }
      }
    }
  });

  it("reads the count label as i18next reads it, in both languages", async () => {
    for (const [language, fake] of [
      ["en", enTranslate],
      ["zh-CN", zhTranslate],
    ] as const) {
      const instance = await createI18nInstance({
        initialPreference: language,
        systemLanguages: [],
      });
      for (const count of [2, 5]) {
        expect(fake(SEGMENT_MENU_DELETE_SELECTION_LABEL_KEY, { count })).toBe(
          instance.t(SEGMENT_MENU_DELETE_SELECTION_LABEL_KEY, { count }),
        );
        expect(fake(SEGMENT_MENU_EXPORT_SELECTION_LABEL_KEY, { count })).toBe(
          instance.t(SEGMENT_MENU_EXPORT_SELECTION_LABEL_KEY, { count }),
        );
      }
    }
  });

  it("names the count in Chinese", () => {
    const remove = items(
      buildSegmentMenuEntries({
        target: SELECTION_TARGET,
        snapshot: selectionSnapshot(),
        platform: "windows",
        keyNames: ZH_NAMES,
        translate: zhTranslate,
      }),
    ).find((item) => item.action === "deleteSegment");
    expect(remove?.label).toBe("删除 2 个片段");
    expect(zhTranslate(SEGMENT_MENU_DELETE_SELECTION_LABEL_KEY, { count: 3 })).toBe(
      "删除 3 个片段",
    );
  });
});

describe("canOpenSegmentMenu", () => {
  const open: SegmentMenuOpenInput = {
    isSegmentOfActiveSource: true,
    isPointerGestureActive: false,
    isTrimDragging: false,
    isOverlayOpen: false,
    isMenuOpen: false,
  };

  it("opens for a segment of the active source with nothing else open or held", () => {
    expect(canOpenSegmentMenu(open)).toBe(true);
  });

  it.each<keyof SegmentMenuOpenInput>([
    "isPointerGestureActive",
    "isTrimDragging",
    "isOverlayOpen",
    "isMenuOpen",
  ])("does not open while %s", (key) => {
    expect(canOpenSegmentMenu({ ...open, [key]: true })).toBe(false);
  });

  it("does not open for a segment of another source", () => {
    expect(canOpenSegmentMenu({ ...open, isSegmentOfActiveSource: false })).toBe(false);
  });
});

describe("isContextMenuPress", () => {
  it("is true for the secondary button on both platforms", () => {
    for (const platform of ["macos", "windows"] as const) {
      expect(isContextMenuPress({ button: 2, ctrlKey: false }, platform)).toBe(true);
      expect(isContextMenuPress({ button: 2, ctrlKey: true }, platform)).toBe(true);
    }
  });

  it("is true for a Control press with the primary button on macOS only", () => {
    expect(isContextMenuPress({ button: 0, ctrlKey: true }, "macos")).toBe(true);
    // On Windows Ctrl with a click is a plain click, so it still selects, seeks and trims.
    expect(isContextMenuPress({ button: 0, ctrlKey: true }, "windows")).toBe(false);
  });

  it("is false for a plain primary press and for the middle button", () => {
    for (const platform of ["macos", "windows"] as const) {
      expect(isContextMenuPress({ button: 0, ctrlKey: false }, platform)).toBe(false);
      expect(isContextMenuPress({ button: 1, ctrlKey: false }, platform)).toBe(false);
    }
  });
});

describe("createSegmentMenuSourceTracker", () => {
  it("reads a request after a context-menu press as a pointer request, once", () => {
    const tracker = createSegmentMenuSourceTracker();
    tracker.press(true);
    expect(tracker.take()).toBe("pointer");
    // The next request, with no press, came from the keyboard.
    expect(tracker.take()).toBe("keyboard");
  });

  it("reads a request with no press before it as a keyboard request", () => {
    expect(createSegmentMenuSourceTracker().take()).toBe("keyboard");
  });

  it("forgets a context-menu press at a reset or at a plain press", () => {
    const tracker = createSegmentMenuSourceTracker();
    tracker.press(true);
    // Shift+F10 or the Menu key goes down on the focused segment before its request.
    tracker.reset();
    expect(tracker.take()).toBe("keyboard");

    tracker.press(true);
    tracker.press(false);
    expect(tracker.take()).toBe("keyboard");
  });
});

describe("listenForSegmentMenuSourceReset", () => {
  /** A window stand-in that records the phase of each listener. */
  function createWindow() {
    const target = new EventTarget();
    const phases = new Map<string, boolean>();
    const add = target.addEventListener.bind(target);
    const remove = target.removeEventListener.bind(target);
    const fake = {
      addEventListener: (
        type: string,
        listener: EventListenerOrEventListenerObject | null,
        options?: AddEventListenerOptions | boolean,
      ) => {
        phases.set(type, typeof options === "object" && options.capture === true);
        add(type, listener, options);
      },
      removeEventListener: (
        type: string,
        listener: EventListenerOrEventListenerObject | null,
        options?: EventListenerOptions | boolean,
      ) => {
        phases.delete(type);
        remove(type, listener, options);
      },
      dispatch: (type: string) => target.dispatchEvent(new Event(type)),
    };
    return { fake, phases };
  }

  it.each(["pointerdown", "contextmenu", "blur"])(
    "forgets a context-menu press at a %s event of the window",
    (type) => {
      const { fake } = createWindow();
      const tracker = createSegmentMenuSourceTracker();
      const stop = listenForSegmentMenuSourceReset(fake, tracker);
      // A right-press on a segment, released off every segment. On Windows the request goes to
      // the element under the release, so no segment takes the press.
      tracker.press(true);
      fake.dispatch(type);
      // A later request from assistive technology, with no key press, is not a pointer one.
      expect(tracker.take()).toBe("keyboard");
      stop();
    },
  );

  it("listens for a press in the capture phase, before the handler of a segment", () => {
    const { fake, phases } = createWindow();
    const stop = listenForSegmentMenuSourceReset(
      fake,
      createSegmentMenuSourceTracker(),
    );
    expect(Object.fromEntries(phases)).toStrictEqual({
      pointerdown: true,
      contextmenu: false,
      blur: false,
    });
    stop();
    expect(phases.size).toBe(0);
  });

  it("keeps a press after its listeners are removed", () => {
    const { fake } = createWindow();
    const tracker = createSegmentMenuSourceTracker();
    listenForSegmentMenuSourceReset(fake, tracker)();
    tracker.press(true);
    fake.dispatch("pointerdown");
    expect(tracker.take()).toBe("pointer");
  });
});

describe("resolveSegmentMenuPosition", () => {
  const lane = { left: 96, right: 1000 };

  it("opens a pointer request at the pointer", () => {
    expect(
      resolveSegmentMenuPosition(
        "pointer",
        { left: 200, right: 300, bottom: 50 },
        lane,
      ),
    ).toBeNull();
  });

  it("opens a keyboard request at the bottom left of the segment", () => {
    expect(
      resolveSegmentMenuPosition(
        "keyboard",
        { left: 200, right: 300, bottom: 50 },
        lane,
      ),
    ).toStrictEqual({ x: 200, y: 50 });
  });

  it("moves the position into the visible lane, out from under the gutter", () => {
    // The segment starts under the sticky gutter.
    expect(
      resolveSegmentMenuPosition(
        "keyboard",
        { left: 40, right: 300, bottom: 50 },
        lane,
      ),
    ).toStrictEqual({ x: 96, y: 50 });
    // The segment starts past the right edge of the view.
    expect(
      resolveSegmentMenuPosition(
        "keyboard",
        { left: 1200, right: 1300, bottom: 50 },
        lane,
      ),
    ).toStrictEqual({ x: 1000, y: 50 });
  });

  it("falls back to the pointer when a value is not finite", () => {
    expect(
      resolveSegmentMenuPosition(
        "keyboard",
        { left: Number.NaN, right: 0, bottom: 50 },
        lane,
      ),
    ).toBeNull();
    expect(
      resolveSegmentMenuPosition(
        "keyboard",
        { left: 200, right: 300, bottom: 50 },
        { left: 96, right: Number.POSITIVE_INFINITY },
      ),
    ).toBeNull();
  });
});

describe("takeSegmentContextMenuEvent and the context menu policy", () => {
  /** A `contextmenu` event on a segment button, as the policy and the segment read it. */
  function segmentEvent() {
    const button: ContextMenuElement & {
      getBoundingClientRect(): { left: number; right: number; bottom: number };
    } = {
      tagName: "BUTTON",
      matches: () => false,
      closest: () => null,
      getBoundingClientRect: () => ({ left: 200, right: 300, bottom: 50 }),
    };
    const event = {
      defaultPrevented: false,
      target: button,
      currentTarget: button,
      preventDefault: vi.fn(() => {
        event.defaultPrevented = true;
      }),
    };
    return event;
  }

  it("cancels the event for a pointer request and for a keyboard request", () => {
    for (const source of ["pointer", "keyboard"] as const) {
      const event = segmentEvent();
      takeSegmentContextMenuEvent(event, source, { left: 96, right: 1000 });
      expect(event.preventDefault).toHaveBeenCalledOnce();
    }
  });

  it("returns the position of the menu, with the segment when no lane is known", () => {
    expect(
      takeSegmentContextMenuEvent(segmentEvent(), "keyboard", {
        left: 96,
        right: 1000,
      }),
    ).toStrictEqual({ x: 200, y: 50 });
    expect(takeSegmentContextMenuEvent(segmentEvent(), "keyboard", null)).toStrictEqual(
      {
        x: 200,
        y: 50,
      },
    );
    expect(takeSegmentContextMenuEvent(segmentEvent(), "pointer", null)).toBeNull();
  });

  it("leaves no web view menu on a segment in either build", () => {
    for (const isDevBuild of [false, true]) {
      const event = segmentEvent();
      // The React handler of the segment runs first.
      takeSegmentContextMenuEvent(event, "pointer", null);
      // The policy runs after it, on the window in the bubble phase (`useContextMenuPolicy`).
      if (
        shouldSuppressContextMenu(describeContextMenuTarget(event.target), isDevBuild)
      ) {
        event.preventDefault();
      }
      expect(event.defaultPrevented).toBe(true);
    }
  });

  it("keeps the rule of the policy for every other element of the timeline", () => {
    // The ruler and the track are plain elements. A release build still opens no web view
    // menu there, and a development build keeps it for inspection.
    const ruler = describeContextMenuTarget({
      tagName: "DIV",
      matches: () => false,
      closest: () => null,
    });
    expect(shouldSuppressContextMenu(ruler, false)).toBe(true);
    expect(shouldSuppressContextMenu(ruler, true)).toBe(false);
  });
});
