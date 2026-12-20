import { describe, expect, it, vi } from "vitest";

import {
  DEFAULT_CUSTOM_FRAME_RATE,
  DEFAULT_CUSTOM_RESOLUTION,
} from "@/features/settings/presetDocument";
import { DEFAULT_AUDIO_BITRATE_KBPS } from "@/features/settings/audioCodecs";
import {
  defaultQualityValue,
  isValidEncoderName,
  MAX_PRESET_NAME_CHARS,
  MAX_PRESETS,
} from "@/features/settings/limits";
import {
  PRESET_NAME_SLOT,
  type CopyNameForms,
  type PresetNameForms,
} from "@/features/settings/presetNaming";
import { createSettingsStore } from "@/features/settings/store";
import type { Preset, Settings } from "@/features/settings/types";
import {
  OUTPUT_CUSTOM_VALUE,
  OUTPUT_SOURCE_VALUE,
  PIXEL_FORMAT_CUSTOM_VALUE,
} from "@/features/settings/videoOutputChoices";
import {
  CUSTOM_ENCODER_VALUE,
  createPresetLibraryController,
  PresetLibraryController,
  subscribeControllerToStore,
} from "./presetLibraryController";

/**
 * Builds a preset for tests. Every field carries a deterministic default so a test overrides
 * only the field it cares about.
 */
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
 * Builds a settings document for tests. `ffmpegPath` and `activePresetId` are omitted
 * entirely unless an override supplies them, matching ADR 013's "absent when unset" rule.
 *
 * `revision` defaults to a distinctive non-zero value on purpose. Zero is specifically what a
 * document written before the field existed reads as, so a fixture that used it would conflate
 * the two cases. Matches the helper in `presetDocument.test.ts`.
 */
const TEST_REVISION = 7;

function createSettings(overrides: Partial<Settings> = {}): Settings {
  return {
    schemaVersion: 5,
    revision: TEST_REVISION,
    presets: [],
    ...overrides,
  };
}

/**
 * Returns a deterministic id generator producing "id-1", "id-2", ... in call order. Tests
 * never rely on `crypto.randomUUID`.
 */
function makeIdGenerator(): () => string {
  let counter = 0;
  return () => `id-${++counter}`;
}

/**
 * The English name forms, as the component formats them from the catalog. The controller
 * never imports i18next, so the tests pass plain functions.
 */
const NEW_NAME_FORMS: PresetNameForms = {
  base: "New Preset",
  numbered: (n) => `New Preset ${n}`,
};

const COPY_NAME_FORMS: CopyNameForms = {
  base: `${PRESET_NAME_SLOT} Copy`,
  numbered: (n) => `${PRESET_NAME_SLOT} Copy ${n}`,
};

/**
 * Returns a `saveSettings` mock that accepts every document and makes it the current one, as
 * the store's optimistic write does, together with a reader of the current document.
 */
function createAcceptingStore(initial: Settings) {
  let settings = initial;
  const saveSettings = vi.fn().mockImplementation((next: Settings) => {
    settings = next;
    return Promise.resolve(next);
  });
  return { getSettings: () => settings, saveSettings };
}

/**
 * Returns a reader of the current document and a `restoreDefaultPresets` mock that makes
 * `restored` the current document, as the store publishes a restore before it resolves.
 */
function createRestoringStore(initial: Settings, restored: Settings) {
  let settings = initial;
  const restoreDefaultPresets = vi.fn().mockImplementation(() => {
    settings = restored;
    return Promise.resolve(restored);
  });
  return { getSettings: () => settings, restoreDefaultPresets };
}

/**
 * Creates a deferred promise helper to control async execution in tests, matching the helper
 * used by `languageMenuController.test.ts`.
 */
function createDeferred<T>() {
  let resolve!: (value: T | PromiseLike<T>) => void;
  let reject!: (reason?: unknown) => void;
  const promise = new Promise<T>((res, rej) => {
    resolve = res;
    reject = rej;
  });
  return { promise, resolve, reject };
}

describe("PresetLibraryController", () => {
  describe("construction", () => {
    it("constructs with no options and reports a safe empty view", () => {
      const controller = new PresetLibraryController();
      const view = controller.getView();

      expect(view.presets).toEqual([]);
      expect(view.selectedPresetId).toBeNull();
      expect(view.draft).toBeNull();
      expect(view.dirty).toBe(false);
      expect(view.pending).toBe(false);
    });

    it("createPresetLibraryController builds a working controller", () => {
      const settings = createSettings({ presets: [createPreset("p1")] });
      const controller = createPresetLibraryController({ getSettings: () => settings });

      controller.select("p1");

      expect(controller.getView().draft?.id).toBe("p1");
    });
  });

  // RULE 1 -- write this test first. restoreDefaults must never rebuild a settings document
  // and must never call saveSettings: Rust already preserves ffmpegPath and merges seeds by
  // id, so the only way to lose a user's ffmpeg path is for this controller to do that itself.
  describe("restoreDefaults", () => {
    it("RULE 1: calls only restoreDefaultPresets and never builds or saves a document", async () => {
      const restored = createSettings({
        presets: [createPreset("seed-1")],
        ffmpegPath: "/usr/bin/ffmpeg",
      });
      const restoreDefaultPresets = vi.fn().mockResolvedValue(restored);
      const saveSettings = vi.fn();
      const getSettings = vi.fn().mockReturnValue(
        createSettings({
          presets: [createPreset("custom-1")],
          ffmpegPath: "/usr/bin/ffmpeg",
        }),
      );

      const controller = createPresetLibraryController({
        getSettings,
        saveSettings,
        restoreDefaultPresets,
      });

      const result = await controller.restoreDefaults();

      expect(result).toBe(true);
      expect(restoreDefaultPresets).toHaveBeenCalledTimes(1);
      expect(saveSettings).not.toHaveBeenCalled();
    });

    it("returns false without saving when restoreDefaultPresets resolves null", async () => {
      const restoreDefaultPresets = vi.fn().mockResolvedValue(null);
      const saveSettings = vi.fn();
      const controller = createPresetLibraryController({
        getSettings: () => createSettings(),
        saveSettings,
        restoreDefaultPresets,
      });

      const result = await controller.restoreDefaults();

      expect(result).toBe(false);
      expect(saveSettings).not.toHaveBeenCalled();
    });

    // FIX 5: a seed merge can change the selected preset's own fields. The draft must reflect
    // the restored document afterwards, not the pre-restore values it was loaded from.
    it("reloads the draft for the selected preset from the restored document", async () => {
      const settings = createSettings({
        presets: [createPreset("p1", { name: "Custom name" })],
      });
      const restored = createSettings({
        presets: [createPreset("p1", { name: "Seed name" })],
      });
      const controller = createPresetLibraryController({
        ...createRestoringStore(settings, restored),
        saveSettings: vi.fn(),
      });

      controller.select("p1");
      expect(controller.getView().draft?.name).toBe("Custom name");

      const result = await controller.restoreDefaults();

      expect(result).toBe(true);
      expect(controller.getView().draft?.name).toBe("Seed name");
    });

    // FIX 5: when the merge removes the selected preset entirely, the draft must clear rather
    // than keep showing the stale, now-nonexistent preset.
    it("clears the draft when the restored document no longer contains the selected preset", async () => {
      const settings = createSettings({
        presets: [createPreset("p1"), createPreset("p2")],
      });
      const restored = createSettings({
        presets: [createPreset("p2")],
      });
      const controller = createPresetLibraryController({
        ...createRestoringStore(settings, restored),
        saveSettings: vi.fn(),
      });

      controller.select("p1");
      expect(controller.getView().draft?.id).toBe("p1");

      const result = await controller.restoreDefaults();

      expect(result).toBe(true);
      expect(controller.getView().draft).toBeNull();
    });

    // BLOCKING 09-F2: a restore merges the seeds by id and keeps every other preset, so it
    // says nothing about the preset the user is editing. Reloading over a dirty draft would
    // discard that edit with no prompt and no undo.
    it("keeps a dirty draft when the selected preset survives the restore", async () => {
      const settings = createSettings({
        presets: [createPreset("p1", { name: "Stored name" })],
      });
      const restored = createSettings({
        presets: [createPreset("p1", { name: "Stored name" })],
      });
      const controller = createPresetLibraryController({
        ...createRestoringStore(settings, restored),
        saveSettings: vi.fn(),
      });

      controller.select("p1");
      controller.setName("Half-typed name");
      expect(controller.getView().dirty).toBe(true);

      const result = await controller.restoreDefaults();

      expect(result).toBe(true);
      expect(controller.getView().draft?.name).toBe("Half-typed name");
      expect(controller.getView().dirty).toBe(true);
    });

    // ADR 088: a dirty draft whose preset the restored document does not hold stays, and a
    // save adds the preset again. The restore no longer discards the edit.
    it("keeps a dirty draft when the restore drops the selected preset", async () => {
      const settings = createSettings({
        presets: [createPreset("p1"), createPreset("p2")],
      });
      const restored = createSettings({
        presets: [createPreset("p2")],
      });
      const controller = createPresetLibraryController({
        ...createRestoringStore(settings, restored),
        saveSettings: vi.fn(),
      });

      controller.select("p1");
      controller.setName("Half-typed name");
      expect(controller.getView().dirty).toBe(true);

      const result = await controller.restoreDefaults();

      expect(result).toBe(true);
      expect(controller.getView().selectedPresetId).toBe("p1");
      expect(controller.getView().draft?.name).toBe("Half-typed name");
      expect(controller.getView().dirty).toBe(true);
    });
  });

  // RULE 2 -- deleting the active preset must never leave a dangling activePresetId. This
  // controller delegates to `deletePreset` from presetDocument.ts, which repairs it, rather
  // than reimplementing removal here.
  describe("deletePreset", () => {
    it("RULE 2: hands saveSettings a document whose activePresetId names a surviving preset (or is absent)", async () => {
      const settings = createSettings({
        presets: [createPreset("p1"), createPreset("p2")],
        activePresetId: "p1",
      });
      const saveSettings = vi.fn().mockResolvedValue(settings);
      const controller = createPresetLibraryController({
        getSettings: () => settings,
        saveSettings,
      });

      const result = await controller.deletePreset("p1");

      expect(result).toBe(true);
      expect(saveSettings).toHaveBeenCalledTimes(1);
      const written = saveSettings.mock.calls[0]?.[0] as Settings;
      const activeIsSafe =
        written.activePresetId === undefined ||
        written.presets.some((preset) => preset.id === written.activePresetId);
      expect(activeIsSafe).toBe(true);
      expect(written.activePresetId).toBe("p2");
    });

    it("leaves the selection alone when deleting a preset that is not selected", async () => {
      const settings = createSettings({
        presets: [createPreset("p1"), createPreset("p2")],
      });
      const saveSettings = vi.fn().mockResolvedValue(settings);
      const controller = createPresetLibraryController({
        getSettings: () => settings,
        saveSettings,
      });

      controller.select("p2");
      const result = await controller.deletePreset("p1");

      expect(result).toBe(true);
      const view = controller.getView();
      expect(view.selectedPresetId).toBe("p2");
      expect(view.draft?.id).toBe("p2");
    });

    it("clears the selection and draft when the deleted preset was selected", async () => {
      const settings = createSettings({
        presets: [createPreset("p1"), createPreset("p2")],
      });
      const saveSettings = vi.fn().mockResolvedValue(settings);
      const controller = createPresetLibraryController({
        getSettings: () => settings,
        saveSettings,
      });

      controller.select("p1");
      const result = await controller.deletePreset("p1");

      expect(result).toBe(true);
      const view = controller.getView();
      expect(view.selectedPresetId).toBeNull();
      expect(view.draft).toBeNull();
    });

    it("returns false and performs no IPC when there is no settings document", async () => {
      const saveSettings = vi.fn();
      const controller = createPresetLibraryController({
        getSettings: () => null,
        saveSettings,
      });

      const result = await controller.deletePreset("p1");

      expect(result).toBe(false);
      expect(saveSettings).not.toHaveBeenCalled();
    });

    // ADR 088: a dirty draft whose preset another copy deleted stays. A delete of that id would
    // remove nothing and discard the draft.
    it("refuses with no IPC an id that the document does not hold, and keeps the draft", async () => {
      let settings = createSettings({
        presets: [createPreset("p1"), createPreset("p2")],
      });
      const saveSettings = vi.fn();
      const controller = createPresetLibraryController({
        getSettings: () => settings,
        saveSettings,
      });
      controller.select("p1");
      controller.setName("Unsaved edit");
      settings = createSettings({ presets: [createPreset("p2")] });
      controller.syncFromSettings(settings);

      expect(await controller.deletePreset("p1")).toBe(false);

      expect(saveSettings).not.toHaveBeenCalled();
      expect(controller.getView().draft?.name).toBe("Unsaved edit");
      expect(controller.getView().dirty).toBe(true);
    });
  });

  // RULE 3 -- a save landing mid-edit must not wipe the user's typing. syncFromSettings must
  // return early, changing nothing, while a write is in flight. A dirty draft keeps each field
  // that the user changed, and takes the other fields from the document (ADR 088).
  describe("syncFromSettings", () => {
    it("RULE 3: keeps the typing of a dirty draft, and takes the other fields of a new document", () => {
      const initial = createSettings({
        presets: [createPreset("p1", { name: "Original" })],
      });
      const controller = createPresetLibraryController({
        getSettings: () => initial,
        saveSettings: vi.fn(),
      });

      controller.select("p1");
      controller.updateDraft({ name: "User typing..." });

      const incoming = createSettings({
        presets: [
          createPreset("p1", { name: "From disk", container: "mkv" }),
          createPreset("p2"),
        ],
      });
      controller.syncFromSettings(incoming);

      const view = controller.getView();
      expect(view.dirty).toBe(true);
      expect(view.draft?.name).toBe("User typing...");
      expect(view.draft?.container).toBe("mkv");
    });

    // This covers the `pendingCount > 0` half of RULE 3 specifically: the write below
    // (`setActive`) never touches `dirty` or `draft`, so the dirty guard alone cannot be why
    // the draft survives. Only the in-flight guard can. If `|| this.pendingCount > 0` is
    // removed from `syncFromSettings`, this test fails because the draft reloads to
    // "From disk" while the write is still pending.
    it("RULE 3: leaves the draft untouched while a write that does not dirty it is in flight", async () => {
      const initial = createSettings({
        presets: [createPreset("p1", { name: "Original" }), createPreset("p2")],
      });
      const deferred = createDeferred<Settings | null>();
      const saveSettings = vi.fn().mockReturnValue(deferred.promise);
      const controller = createPresetLibraryController({
        getSettings: () => initial,
        saveSettings,
      });

      controller.select("p1");
      const setActivePromise = controller.setActive("p2");
      expect(controller.getView().dirty).toBe(false);
      expect(controller.getView().pending).toBe(true);

      controller.syncFromSettings(
        createSettings({
          presets: [createPreset("p1", { name: "From disk" }), createPreset("p2")],
        }),
      );
      expect(controller.getView().draft?.name).toBe("Original");

      deferred.resolve(initial);
      await setActivePromise;
    });

    it("reloads the draft from the incoming document when idle and not dirty", () => {
      const initial = createSettings({
        presets: [createPreset("p1", { name: "Original" })],
      });
      const controller = createPresetLibraryController({
        getSettings: () => initial,
        saveSettings: vi.fn(),
      });

      controller.select("p1");
      const incoming = createSettings({
        presets: [createPreset("p1", { name: "Updated elsewhere" })],
      });
      controller.syncFromSettings(incoming);

      const view = controller.getView();
      expect(view.draft?.name).toBe("Updated elsewhere");
      expect(view.dirty).toBe(false);
    });
  });

  describe("saveDraft", () => {
    it("performs no IPC and returns false when there is no draft", async () => {
      const settings = createSettings({ presets: [createPreset("p1")] });
      const saveSettings = vi.fn();
      const controller = createPresetLibraryController({
        getSettings: () => settings,
        saveSettings,
      });

      const result = await controller.saveDraft();

      expect(result).toBe(false);
      expect(saveSettings).not.toHaveBeenCalled();
    });

    it("performs no IPC and returns false when the draft has a validation issue", async () => {
      const settings = createSettings({ presets: [createPreset("p1")] });
      const saveSettings = vi.fn();
      const controller = createPresetLibraryController({
        getSettings: () => settings,
        saveSettings,
      });

      controller.select("p1");
      controller.updateDraft({ quality: { kind: "crf", value: 999 } });
      expect(controller.getView().issues.length).toBeGreaterThan(0);

      const result = await controller.saveDraft();

      expect(result).toBe(false);
      expect(saveSettings).not.toHaveBeenCalled();
      expect(controller.getView().dirty).toBe(true);
    });

    it.each([
      { container: "mov" as const, audioEncoder: "flac" },
      { container: "mov" as const, audioEncoder: "libopus" },
    ])(
      "gives view.canSave === false and saveDraft makes no save call for $container + $audioEncoder draft",
      async ({ container, audioEncoder }) => {
        const settings = createSettings({ presets: [createPreset("p1")] });
        const saveSettings = vi.fn();
        const controller = createPresetLibraryController({
          getSettings: () => settings,
          saveSettings,
        });

        controller.select("p1");
        controller.updateDraft({ container, audioEncoder });

        const view = controller.getView();
        expect(view.canSave).toBe(false);
        expect(view.issues).toContainEqual({
          field: "audioEncoder",
          code: "containerMismatch",
          values: { container, encoder: audioEncoder },
        });

        const result = await controller.saveDraft();
        expect(result).toBe(false);
        expect(saveSettings).not.toHaveBeenCalled();
      },
    );

    it("returns false and performs no IPC when the draft is not dirty", async () => {
      const settings = createSettings({ presets: [createPreset("p1")] });
      const saveSettings = vi.fn();
      const controller = createPresetLibraryController({
        getSettings: () => settings,
        saveSettings,
      });

      controller.select("p1");
      expect(controller.getView().dirty).toBe(false);

      const result = await controller.saveDraft();

      expect(result).toBe(false);
      expect(saveSettings).not.toHaveBeenCalled();
    });

    // FIX 1: a stale completion must not clear `dirty` for a draft it never saved. Select p1,
    // start saving it, then -- while that write is still in flight -- select p2 and type into
    // it. When the p1 write resolves, `dirty` must stay true and the p2 draft must keep its
    // unsaved text; otherwise the next syncFromSettings would silently discard it.
    it("does not clear dirty for a draft superseded by select() while its save is in flight", async () => {
      const p1 = createPreset("p1", { name: "P1 original" });
      const p2 = createPreset("p2", { name: "P2 original" });
      const settings = createSettings({ presets: [p1, p2] });
      const deferred = createDeferred<Settings | null>();
      const saveSettings = vi.fn().mockReturnValue(deferred.promise);
      const controller = createPresetLibraryController({
        getSettings: () => settings,
        saveSettings,
      });

      controller.select("p1");
      controller.updateDraft({ name: "P1 typing" });
      const savePromise = controller.saveDraft();

      controller.select("p2");
      controller.updateDraft({ name: "P2 typing" });

      deferred.resolve(settings);
      await savePromise;

      const view = controller.getView();
      expect(view.selectedPresetId).toBe("p2");
      expect(view.draft?.name).toBe("P2 typing");
      expect(view.dirty).toBe(true);
    });

    // FIX 6: the injected `saveSettings` type permits rejection even though the production
    // default never rejects. A rejection must still release `pendingCount` (via `finally`)
    // rather than wedging the controller in `pending: true` forever, and must escape the
    // public method uncaught rather than being swallowed.
    it("releases pending when saveSettings rejects, and the rejection escapes", async () => {
      const settings = createSettings({ presets: [createPreset("p1")] });
      const saveSettings = vi.fn().mockRejectedValue(new Error("boom"));
      const controller = createPresetLibraryController({
        getSettings: () => settings,
        saveSettings,
      });

      controller.select("p1");
      controller.updateDraft({ name: "Renamed" });

      const pendingSeen: boolean[] = [];
      controller.subscribe(() => {
        pendingSeen.push(controller.getSnapshot().pending);
      });

      await expect(controller.saveDraft()).rejects.toThrow("boom");
      expect(controller.getView().pending).toBe(false);
      // The view hears that the write ended, so the screen does not keep `pending`.
      expect(pendingSeen).toEqual([true, false]);
      expect(controller.getSnapshot().pending).toBe(false);
    });

    it.each([
      [
        "addPreset",
        (controller: PresetLibraryController) => controller.addPreset(NEW_NAME_FORMS),
      ],
      [
        "deletePreset",
        (controller: PresetLibraryController) => controller.deletePreset("p1"),
      ],
      [
        "setActive",
        (controller: PresetLibraryController) => controller.setActive("p1"),
      ],
      [
        "restoreDefaults",
        (controller: PresetLibraryController) => controller.restoreDefaults(),
      ],
    ])("notifies the end of %s when its write rejects", async (_name, run) => {
      const settings = createSettings({
        presets: [createPreset("p1"), createPreset("p2")],
      });
      const controller = createPresetLibraryController({
        getSettings: () => settings,
        saveSettings: vi.fn().mockRejectedValue(new Error("boom")),
        restoreDefaultPresets: vi.fn().mockRejectedValue(new Error("boom")),
      });
      const pendingSeen: boolean[] = [];
      controller.subscribe(() => {
        pendingSeen.push(controller.getSnapshot().pending);
      });

      await expect(run(controller)).rejects.toThrow("boom");

      expect(pendingSeen).toEqual([true, false]);
      expect(controller.getSnapshot().pending).toBe(false);
    });

    it("returns false and leaves dirty true when saveSettings resolves null", async () => {
      const settings = createSettings({ presets: [createPreset("p1")] });
      const saveSettings = vi.fn().mockResolvedValue(null);
      const controller = createPresetLibraryController({
        getSettings: () => settings,
        saveSettings,
      });

      controller.select("p1");
      controller.updateDraft({ name: "Renamed" });

      const result = await controller.saveDraft();

      expect(result).toBe(false);
      expect(saveSettings).toHaveBeenCalledTimes(1);
      expect(controller.getView().dirty).toBe(true);
    });

    it("adds a draft whose id is absent from the document", async () => {
      const settings = createSettings({ presets: [createPreset("p1")] });
      const saveSettings = vi
        .fn()
        .mockImplementation((next: Settings) => Promise.resolve(next));
      const controller = createPresetLibraryController({
        getSettings: () => settings,
        saveSettings,
      });

      controller.select("p1");
      controller.updateDraft({ id: "new-id", name: "Cloned" });
      const result = await controller.saveDraft();

      expect(result).toBe(true);
      const saved = saveSettings.mock.calls[0]?.[0] as Settings;
      expect(saved.presets.map((preset) => preset.id)).toEqual(["p1", "new-id"]);
    });

    it("updates a draft whose id is present in the document, preserving array order", async () => {
      const settings = createSettings({
        presets: [createPreset("p1"), createPreset("p2"), createPreset("p3")],
      });
      const saveSettings = vi
        .fn()
        .mockImplementation((next: Settings) => Promise.resolve(next));
      const controller = createPresetLibraryController({
        getSettings: () => settings,
        saveSettings,
      });

      controller.select("p2");
      controller.updateDraft({ name: "Renamed p2" });
      const result = await controller.saveDraft();

      expect(result).toBe(true);
      const saved = saveSettings.mock.calls[0]?.[0] as Settings;
      expect(saved.presets.map((preset) => preset.id)).toEqual(["p1", "p2", "p3"]);
      expect(saved.presets[1].name).toBe("Renamed p2");
    });
  });

  // The Settings window closes, and the preset library switches presets, only when this
  // resolves true. A true result must therefore mean that no edit is left unsaved.
  describe("saveDraftBeforeLeaving", () => {
    it("resolves true and clears dirty when the save succeeds", async () => {
      const settings = createSettings({ presets: [createPreset("p1")] });
      const saveSettings = vi
        .fn()
        .mockImplementation((next: Settings) => Promise.resolve(next));
      const controller = createPresetLibraryController({
        getSettings: () => settings,
        saveSettings,
      });

      controller.select("p1");
      controller.setName("Renamed");

      await expect(controller.saveDraftBeforeLeaving()).resolves.toBe(true);
      expect(saveSettings).toHaveBeenCalledTimes(1);
      expect(controller.getView().dirty).toBe(false);
    });

    it("resolves false and keeps the edit when the save fails", async () => {
      const settings = createSettings({ presets: [createPreset("p1")] });
      const saveSettings = vi.fn().mockResolvedValue(null);
      const controller = createPresetLibraryController({
        getSettings: () => settings,
        saveSettings,
      });

      controller.select("p1");
      controller.setName("Renamed");

      await expect(controller.saveDraftBeforeLeaving()).resolves.toBe(false);
      expect(controller.getView().dirty).toBe(true);
      expect(controller.getView().draft?.name).toBe("Renamed");
    });

    it("resolves false with no IPC when the draft cannot be saved", async () => {
      const settings = createSettings({ presets: [createPreset("p1")] });
      const saveSettings = vi.fn();
      const controller = createPresetLibraryController({
        getSettings: () => settings,
        saveSettings,
      });

      controller.select("p1");
      controller.updateQualityValue("");
      expect(controller.getView().canSave).toBe(false);

      await expect(controller.saveDraftBeforeLeaving()).resolves.toBe(false);
      expect(saveSettings).not.toHaveBeenCalled();
      expect(controller.getView().dirty).toBe(true);
    });

    // The write carries the draft as it was when the save started. A keystroke that lands
    // while the write is in flight is not in it, so leaving would lose that keystroke.
    it("resolves false when an edit lands while the write is in flight", async () => {
      const settings = createSettings({ presets: [createPreset("p1")] });
      const deferred = createDeferred<Settings | null>();
      const saveSettings = vi.fn().mockReturnValue(deferred.promise);
      const controller = createPresetLibraryController({
        getSettings: () => settings,
        saveSettings,
      });

      controller.select("p1");
      controller.setName("Renamed");
      const leaving = controller.saveDraftBeforeLeaving();
      controller.setName("Renamed again");

      deferred.resolve(settings);

      await expect(leaving).resolves.toBe(false);
      expect(controller.getView().dirty).toBe(true);
      expect(controller.getView().draft?.name).toBe("Renamed again");
    });

    it("resolves false when text lands in the extra parameters field while the write is in flight", async () => {
      const settings = createSettings({ presets: [createPreset("p1")] });
      const deferred = createDeferred<Settings | null>();
      const saveSettings = vi.fn().mockReturnValue(deferred.promise);
      const controller = createPresetLibraryController({
        getSettings: () => settings,
        saveSettings,
      });

      controller.select("p1");
      controller.setName("Renamed");
      const leaving = controller.saveDraftBeforeLeaving();
      // The text does not replace the draft object, so only the pending flag records it.
      controller.setOptionsText("-preset:v slow");

      deferred.resolve(settings);

      await expect(leaving).resolves.toBe(false);
      expect(controller.getView().dirty).toBe(true);
      expect(controller.getView().optionsTextPending).toBe(true);
      expect(controller.getView().optionsText).toBe("-preset:v slow");
    });
  });

  // ADR 090: a save of a dirty draft whose preset another copy deleted adds the preset again
  // (ADR 088). When the library already holds MAX_PRESETS presets, Rust would refuse the
  // document, so Save is off and `saveDraft` makes no write.
  describe("a dirty draft whose preset is gone from a full library (ADR 090)", () => {
    const others = (count: number): Preset[] =>
      Array.from({ length: count }, (_, index) => createPreset(`other-${index}`));

    /**
     * A controller on a fake store, with "p" selected and renamed. `publish` stands for the
     * store publishing a document and the view passing it on to `syncFromSettings`.
     */
    function openRenamedDraft() {
      let settings = createSettings({ presets: [createPreset("p"), ...others(98)] });
      const saveSettings = vi.fn((next: Settings): Promise<Settings | null> => {
        settings = next;
        return Promise.resolve(next);
      });
      const controller = createPresetLibraryController({
        getSettings: () => settings,
        getSettingsStatus: () => "ready",
        saveSettings,
      });
      controller.select("p");
      controller.setName("Renamed");
      return {
        controller,
        saveSettings,
        current: () => settings,
        publish: (next: Settings) => {
          settings = next;
          controller.syncFromSettings(next, "ready");
        },
      };
    }

    it("turns Save off, and saveDraft makes no save call, when the library holds MAX_PRESETS", async () => {
      const harness = openRenamedDraft();
      expect(harness.controller.getView().canSave).toBe(true);
      expect(harness.controller.getView().saveNeedsRoom).toBe(false);

      // Another copy deletes "p" and fills the library.
      harness.publish(createSettings({ revision: 8, presets: others(MAX_PRESETS) }));

      const view = harness.controller.getView();
      expect(view.draft?.name).toBe("Renamed");
      expect(view.dirty).toBe(true);
      expect(view.issues).toEqual([]);
      expect(view.saveNeedsRoom).toBe(true);
      expect(view.canSave).toBe(false);
      expect(harness.controller.getSnapshot().canSave).toBe(false);

      expect(await harness.controller.saveDraft()).toBe(false);
      expect(await harness.controller.saveDraftBeforeLeaving()).toBe(false);
      expect(harness.saveSettings).not.toHaveBeenCalled();
      expect(harness.controller.getView().dirty).toBe(true);
    });

    it("adds the preset again when the library has room for it", async () => {
      const harness = openRenamedDraft();
      harness.publish(
        createSettings({ revision: 8, presets: others(MAX_PRESETS - 1) }),
      );

      const view = harness.controller.getView();
      expect(view.saveNeedsRoom).toBe(false);
      expect(view.canSave).toBe(true);

      expect(await harness.controller.saveDraft()).toBe(true);
      expect(harness.saveSettings).toHaveBeenCalledTimes(1);
      const saved = harness.current().presets;
      expect(saved).toHaveLength(MAX_PRESETS);
      expect(saved[MAX_PRESETS - 1]?.id).toBe("p");
      expect(saved[MAX_PRESETS - 1]?.name).toBe("Renamed");
    });

    it("checks the document that the store holds when saveDraft is called", async () => {
      let settings = createSettings({ presets: [createPreset("p"), ...others(98)] });
      const saveSettings = vi.fn();
      const controller = createPresetLibraryController({
        getSettings: () => settings,
        saveSettings,
      });
      controller.select("p");
      controller.setName("Renamed");
      expect(controller.getSnapshot().canSave).toBe(true);

      // The store holds the full library, and no notification passed it on yet.
      settings = createSettings({ revision: 8, presets: others(MAX_PRESETS) });

      expect(await controller.saveDraft()).toBe(false);
      expect(saveSettings).not.toHaveBeenCalled();
    });

    it("turns Save on again when a new document gives the library room, or holds the preset again", async () => {
      const harness = openRenamedDraft();
      const snapshots: boolean[] = [];
      harness.controller.subscribe(() => {
        snapshots.push(harness.controller.getSnapshot().canSave);
      });

      harness.publish(createSettings({ revision: 8, presets: others(MAX_PRESETS) }));
      expect(harness.controller.getSnapshot().saveNeedsRoom).toBe(true);

      // Another copy deletes a preset: the library has room again.
      harness.publish(
        createSettings({ revision: 9, presets: others(MAX_PRESETS - 1) }),
      );
      expect(harness.controller.getSnapshot().saveNeedsRoom).toBe(false);
      expect(harness.controller.getSnapshot().canSave).toBe(true);

      harness.publish(createSettings({ revision: 10, presets: others(MAX_PRESETS) }));
      expect(harness.controller.getSnapshot().canSave).toBe(false);

      // The preset comes back in a full library: a save updates it in place.
      const returned = others(MAX_PRESETS - 1);
      returned.splice(40, 0, createPreset("p"));
      harness.publish(createSettings({ revision: 11, presets: returned }));
      expect(harness.controller.getSnapshot().saveNeedsRoom).toBe(false);
      expect(harness.controller.getSnapshot().canSave).toBe(true);
      expect(harness.controller.getSnapshot().draft?.name).toBe("Renamed");

      expect(snapshots).toEqual([false, true, false, true]);

      expect(await harness.controller.saveDraft()).toBe(true);
      expect(harness.saveSettings).toHaveBeenCalledTimes(1);
      const saved = harness.current().presets;
      expect(saved).toHaveLength(MAX_PRESETS);
      expect(saved.map((preset) => preset.id)).toEqual(
        returned.map((preset) => preset.id),
      );
      expect(saved[40]?.id).toBe("p");
      expect(saved[40]?.name).toBe("Renamed");
    });

    it("hears each new document through the store subscription of ADR 088", () => {
      const initial = createSettings({ presets: [createPreset("p"), ...others(98)] });
      const store = createSettingsStore({}, { status: "ready", settings: initial });
      const controller = createPresetLibraryController({
        getSettings: () => store.getState().settings,
        getSettingsStatus: () => store.getState().status,
        saveSettings: vi.fn(),
      });
      const unsubscribe = subscribeControllerToStore(controller, store);
      controller.select("p");
      controller.setName("Renamed");
      const listener = vi.fn();
      controller.subscribe(listener);

      store
        .getState()
        .adoptExternal(createSettings({ revision: 8, presets: others(MAX_PRESETS) }));
      expect(listener).toHaveBeenCalledTimes(1);
      expect(controller.getSnapshot().saveNeedsRoom).toBe(true);
      expect(controller.getSnapshot().canSave).toBe(false);

      store
        .getState()
        .adoptExternal(
          createSettings({ revision: 9, presets: others(MAX_PRESETS - 1) }),
        );
      expect(listener).toHaveBeenCalledTimes(2);
      expect(controller.getSnapshot().saveNeedsRoom).toBe(false);
      expect(controller.getSnapshot().canSave).toBe(true);

      unsubscribe();
    });
  });

  describe("addPreset", () => {
    it("refuses to add and performs no IPC once the library holds MAX_PRESETS", async () => {
      const presets = Array.from({ length: 100 }, (_, index) =>
        createPreset(`p${index}`),
      );
      const settings = createSettings({ presets });
      const saveSettings = vi.fn();
      const controller = createPresetLibraryController({
        getSettings: () => settings,
        saveSettings,
      });

      const result = await controller.addPreset(NEW_NAME_FORMS);

      expect(result).toBeNull();
      expect(saveSettings).not.toHaveBeenCalled();
    });

    it("uses the injected id and the base name, selects the new preset, and resolves its id", async () => {
      const store = createAcceptingStore(
        createSettings({ presets: [createPreset("existing")] }),
      );
      const controller = createPresetLibraryController({
        ...store,
        generateId: makeIdGenerator(),
      });

      const result = await controller.addPreset(NEW_NAME_FORMS);

      expect(result).toBe("id-1");
      expect(store.saveSettings).toHaveBeenCalledTimes(1);
      const view = controller.getView();
      expect(view.selectedPresetId).toBe("id-1");
      expect(view.draft?.id).toBe("id-1");
      expect(view.draft?.name).toBe("New Preset");
      // A new preset exports both streams by default (ADR 087).
      expect(view.draft?.defaultStreams).toBe("videoAndAudio");
      expect(view.dirty).toBe(false);
      expect(view.pending).toBe(false);
    });

    it("numbers the name when the base name is taken, and fills a gap", async () => {
      const store = createAcceptingStore(
        createSettings({
          presets: [
            createPreset("a", { name: "New Preset" }),
            createPreset("b", { name: "New Preset 3" }),
          ],
        }),
      );
      const controller = createPresetLibraryController({
        ...store,
        generateId: makeIdGenerator(),
      });

      await controller.addPreset(NEW_NAME_FORMS);
      await controller.addPreset(NEW_NAME_FORMS);

      expect(store.getSettings().presets.map((preset) => preset.name)).toEqual([
        "New Preset",
        "New Preset 3",
        "New Preset 2",
        "New Preset 4",
      ]);
      expect(controller.getView().draft?.name).toBe("New Preset 4");
    });

    it("compares names case-sensitively and ignores their surrounding white space", async () => {
      const store = createAcceptingStore(
        createSettings({
          presets: [
            createPreset("a", { name: "new preset" }),
            createPreset("b", { name: " New Preset " }),
          ],
        }),
      );
      const controller = createPresetLibraryController({
        ...store,
        generateId: makeIdGenerator(),
      });

      await controller.addPreset(NEW_NAME_FORMS);

      expect(controller.getView().draft?.name).toBe("New Preset 2");
    });

    it("returns null and performs no IPC when there is no settings document", async () => {
      const saveSettings = vi.fn();
      const controller = createPresetLibraryController({
        getSettings: () => null,
        saveSettings,
      });

      const result = await controller.addPreset(NEW_NAME_FORMS);

      expect(result).toBeNull();
      expect(saveSettings).not.toHaveBeenCalled();
    });

    // The selection of the new preset would discard the edit. The view settles the draft
    // through the unsaved-changes prompt first, so a call over a dirty draft is a fault.
    it("refuses with no IPC while the draft holds an unsaved edit, and keeps the edit", async () => {
      const settings = createSettings({ presets: [createPreset("p1")] });
      const saveSettings = vi.fn();
      const controller = createPresetLibraryController({
        getSettings: () => settings,
        saveSettings,
        generateId: makeIdGenerator(),
      });

      controller.select("p1");
      controller.setName("Unsaved edit");

      const result = await controller.addPreset(NEW_NAME_FORMS);

      expect(result).toBeNull();
      expect(saveSettings).not.toHaveBeenCalled();
      const view = controller.getView();
      expect(view.selectedPresetId).toBe("p1");
      expect(view.dirty).toBe(true);
      expect(view.draft?.name).toBe("Unsaved edit");
    });

    // The two orders the unsaved-changes prompt uses before it adds: Discard cancels the
    // draft, and Save and Switch saves it.
    it("adds after the draft is cancelled or saved", async () => {
      const store = createAcceptingStore(
        createSettings({ presets: [createPreset("p1", { name: "Main" })] }),
      );
      const controller = createPresetLibraryController({
        ...store,
        generateId: makeIdGenerator(),
      });

      controller.select("p1");
      controller.setName("Discarded");
      controller.cancelDraft();
      await expect(controller.addPreset(NEW_NAME_FORMS)).resolves.toBe("id-1");

      controller.select("p1");
      controller.setName("Main saved");
      await expect(controller.saveDraftBeforeLeaving()).resolves.toBe(true);
      await expect(controller.addPreset(NEW_NAME_FORMS)).resolves.toBe("id-2");

      expect(store.getSettings().presets.map((preset) => preset.name)).toEqual([
        "Main saved",
        "New Preset",
        "New Preset 2",
      ]);
    });

    it("returns null and keeps the selection when the write fails", async () => {
      const settings = createSettings({ presets: [createPreset("p1")] });
      const saveSettings = vi.fn().mockResolvedValue(null);
      const controller = createPresetLibraryController({
        getSettings: () => settings,
        saveSettings,
        generateId: makeIdGenerator(),
      });

      controller.select("p1");

      const result = await controller.addPreset(NEW_NAME_FORMS);

      expect(result).toBeNull();
      const view = controller.getView();
      expect(view.selectedPresetId).toBe("p1");
      expect(view.draft?.id).toBe("p1");
      expect(view.pending).toBe(false);
    });

    // RULE 3: the fields of the current preset stay editable while the write is in flight.
    // The selection of the new preset would then discard that edit with no prompt.
    it("keeps the selection and an edit that lands while the write is in flight", async () => {
      let settings = createSettings({ presets: [createPreset("p1")] });
      const deferred = createDeferred<Settings | null>();
      const saveSettings = vi.fn().mockImplementation((next: Settings) => {
        settings = next;
        return deferred.promise;
      });
      const controller = createPresetLibraryController({
        getSettings: () => settings,
        saveSettings,
        generateId: makeIdGenerator(),
      });

      controller.select("p1");
      const adding = controller.addPreset(NEW_NAME_FORMS);
      expect(controller.getView().pending).toBe(true);
      controller.setName("Typed during the write");
      deferred.resolve(settings);

      await expect(adding).resolves.toBeNull();
      const view = controller.getView();
      expect(view.selectedPresetId).toBe("p1");
      expect(view.dirty).toBe(true);
      expect(view.draft?.name).toBe("Typed during the write");
      // The new preset is in the library all the same.
      expect(settings.presets.map((preset) => preset.id)).toEqual(["p1", "id-1"]);
    });
  });

  describe("duplicatePreset", () => {
    it("appends a deep copy with a new id and the copy name, selects it, and resolves its id", async () => {
      const source = createPreset("p1", {
        name: "Main",
        container: "mkv",
        defaultStreams: "audioOnly",
        videoEncoder: "libx265",
        audioEncoder: "flac",
        audioSampleRate: 48000,
        audioChannels: "stereo",
        audioGainTenthsDb: 0,
        quality: { kind: "bitrate", value: 8000 },
        resolution: { w: 1280, h: 720 },
        frameRate: { n: 30000, d: 1001 },
      });
      delete source.audioBitrate;
      const store = createAcceptingStore(
        createSettings({ presets: [source, createPreset("p2")] }),
      );
      const controller = createPresetLibraryController({
        ...store,
        generateId: makeIdGenerator(),
      });

      controller.select("p1");
      const result = await controller.duplicatePreset("p1", COPY_NAME_FORMS);

      expect(result).toBe("id-1");
      expect(store.saveSettings).toHaveBeenCalledTimes(1);
      const presets = store.getSettings().presets;
      expect(presets.map((preset) => preset.id)).toEqual(["p1", "p2", "id-1"]);
      const copy = presets[2];
      expect(copy).toStrictEqual({ ...source, id: "id-1", name: "Main Copy" });
      expect("audioBitrate" in copy).toBe(false);
      // The copy keeps the default streams of the source (ADR 087).
      expect(copy.defaultStreams).toBe("audioOnly");

      // A deep copy: no nested object is shared with the source.
      expect(copy.quality).not.toBe(source.quality);
      expect(copy.resolution).not.toBe(source.resolution);
      expect(copy.frameRate).not.toBe(source.frameRate);
      expect(presets[0]).toBe(source);
      expect(source.id).toBe("p1");
      expect(source.name).toBe("Main");

      const view = controller.getView();
      expect(view.selectedPresetId).toBe("id-1");
      expect(view.draft?.id).toBe("id-1");
      expect(view.draft?.name).toBe("Main Copy");
      expect(view.dirty).toBe(false);
    });

    it("gives every copy an id that no other preset has", async () => {
      const store = createAcceptingStore(
        createSettings({ presets: [createPreset("p1", { name: "Main" })] }),
      );
      const controller = createPresetLibraryController({
        ...store,
        generateId: makeIdGenerator(),
      });

      await controller.duplicatePreset("p1", COPY_NAME_FORMS);
      await controller.duplicatePreset("p1", COPY_NAME_FORMS);

      const ids = store.getSettings().presets.map((preset) => preset.id);
      expect(ids).toEqual(["p1", "id-1", "id-2"]);
      expect(new Set(ids).size).toBe(ids.length);
    });

    it("numbers the copy name when it is taken", async () => {
      const store = createAcceptingStore(
        createSettings({
          presets: [
            createPreset("p1", { name: "Main" }),
            createPreset("p2", { name: "Main Copy" }),
          ],
        }),
      );
      const controller = createPresetLibraryController({
        ...store,
        generateId: makeIdGenerator(),
      });

      await controller.duplicatePreset("p1", COPY_NAME_FORMS);
      await controller.duplicatePreset("p1", COPY_NAME_FORMS);

      expect(store.getSettings().presets.map((preset) => preset.name)).toEqual([
        "Main",
        "Main Copy",
        "Main Copy 2",
        "Main Copy 3",
      ]);
    });

    it("fits the copy of a preset with the longest name into MAX_PRESET_NAME_CHARS", async () => {
      const longName = "L".repeat(MAX_PRESET_NAME_CHARS);
      const store = createAcceptingStore(
        createSettings({ presets: [createPreset("p1", { name: longName })] }),
      );
      const controller = createPresetLibraryController({
        ...store,
        generateId: makeIdGenerator(),
      });

      await controller.duplicatePreset("p1", COPY_NAME_FORMS);

      const copyName = store.getSettings().presets[1].name;
      expect([...copyName].length).toBe(MAX_PRESET_NAME_CHARS);
      expect(copyName.endsWith(" Copy")).toBe(true);
      expect(controller.getView().issues).toEqual([]);
    });

    it("keeps the active preset and every other key of the document", async () => {
      const store = createAcceptingStore(
        createSettings({
          presets: [createPreset("p1", { name: "Main" })],
          activePresetId: "p1",
          ffmpegPath: "/opt/homebrew/bin",
        }),
      );
      const controller = createPresetLibraryController({
        ...store,
        generateId: makeIdGenerator(),
      });

      await controller.duplicatePreset("p1", COPY_NAME_FORMS);

      const saved = store.getSettings();
      expect(saved.activePresetId).toBe("p1");
      expect(saved.ffmpegPath).toBe("/opt/homebrew/bin");
      expect(saved.revision).toBe(TEST_REVISION);
    });

    it("copies a preset that is not the selected one", async () => {
      const store = createAcceptingStore(
        createSettings({
          presets: [createPreset("p1"), createPreset("p2", { name: "Other" })],
        }),
      );
      const controller = createPresetLibraryController({
        ...store,
        generateId: makeIdGenerator(),
      });

      controller.select("p1");
      const result = await controller.duplicatePreset("p2", COPY_NAME_FORMS);

      expect(result).toBe("id-1");
      expect(store.getSettings().presets[2].name).toBe("Other Copy");
      expect(controller.getView().selectedPresetId).toBe("id-1");
    });

    // The copy is made from the stored preset, so it would not contain the edit on screen,
    // and the selection of the copy would discard that edit.
    it("refuses with no IPC while the draft holds an unsaved edit, and keeps the edit", async () => {
      const settings = createSettings({
        presets: [createPreset("p1", { name: "Main" })],
      });
      const saveSettings = vi.fn();
      const controller = createPresetLibraryController({
        getSettings: () => settings,
        saveSettings,
        generateId: makeIdGenerator(),
      });

      controller.select("p1");
      controller.setName("Main edited");

      const result = await controller.duplicatePreset("p1", COPY_NAME_FORMS);

      expect(result).toBeNull();
      expect(saveSettings).not.toHaveBeenCalled();
      const view = controller.getView();
      expect(view.selectedPresetId).toBe("p1");
      expect(view.dirty).toBe(true);
      expect(view.draft?.name).toBe("Main edited");
    });

    it("copies the saved edit once the draft is saved", async () => {
      const store = createAcceptingStore(
        createSettings({ presets: [createPreset("p1", { name: "Main" })] }),
      );
      const controller = createPresetLibraryController({
        ...store,
        generateId: makeIdGenerator(),
      });

      controller.select("p1");
      controller.setName("Main edited");
      controller.updateQualityValue("28");
      await controller.saveDraft();

      await expect(controller.duplicatePreset("p1", COPY_NAME_FORMS)).resolves.toBe(
        "id-1",
      );
      const copy = store.getSettings().presets[1];
      expect(copy.name).toBe("Main edited Copy");
      expect(copy.quality).toEqual({ kind: "crf", value: 28 });
    });

    it("refuses with no IPC once the library holds MAX_PRESETS", async () => {
      const presets = Array.from({ length: 100 }, (_, index) =>
        createPreset(`p${index}`),
      );
      const settings = createSettings({ presets });
      const saveSettings = vi.fn();
      const controller = createPresetLibraryController({
        getSettings: () => settings,
        saveSettings,
      });

      await expect(
        controller.duplicatePreset("p0", COPY_NAME_FORMS),
      ).resolves.toBeNull();
      expect(saveSettings).not.toHaveBeenCalled();
    });

    it("refuses with no IPC when no preset has the id", async () => {
      const settings = createSettings({ presets: [createPreset("p1")] });
      const saveSettings = vi.fn();
      const controller = createPresetLibraryController({
        getSettings: () => settings,
        saveSettings,
      });

      await expect(
        controller.duplicatePreset("missing", COPY_NAME_FORMS),
      ).resolves.toBeNull();
      expect(saveSettings).not.toHaveBeenCalled();
    });

    it("returns null and keeps the selection when the write fails", async () => {
      const settings = createSettings({ presets: [createPreset("p1")] });
      const saveSettings = vi.fn().mockResolvedValue(null);
      const controller = createPresetLibraryController({
        getSettings: () => settings,
        saveSettings,
        generateId: makeIdGenerator(),
      });

      controller.select("p1");

      const result = await controller.duplicatePreset("p1", COPY_NAME_FORMS);

      expect(result).toBeNull();
      const view = controller.getView();
      expect(view.selectedPresetId).toBe("p1");
      expect(view.dirty).toBe(false);
      expect(view.pending).toBe(false);
    });

    it("reports pending while the write is in flight", async () => {
      const settings = createSettings({ presets: [createPreset("p1")] });
      const deferred = createDeferred<Settings | null>();
      const saveSettings = vi.fn().mockReturnValue(deferred.promise);
      const controller = createPresetLibraryController({
        getSettings: () => settings,
        saveSettings,
        generateId: makeIdGenerator(),
      });

      const duplicating = controller.duplicatePreset("p1", COPY_NAME_FORMS);
      expect(controller.getView().pending).toBe(true);

      deferred.resolve(settings);
      await duplicating;
      expect(controller.getView().pending).toBe(false);
    });

    // RULE 3, as for `addPreset`.
    it("keeps the selection and an edit that lands while the write is in flight", async () => {
      let settings = createSettings({
        presets: [createPreset("p1", { name: "Main" })],
      });
      const deferred = createDeferred<Settings | null>();
      const saveSettings = vi.fn().mockImplementation((next: Settings) => {
        settings = next;
        return deferred.promise;
      });
      const controller = createPresetLibraryController({
        getSettings: () => settings,
        saveSettings,
        generateId: makeIdGenerator(),
      });

      controller.select("p1");
      const duplicating = controller.duplicatePreset("p1", COPY_NAME_FORMS);
      controller.setName("Typed during the write");
      deferred.resolve(settings);

      await expect(duplicating).resolves.toBeNull();
      const view = controller.getView();
      expect(view.selectedPresetId).toBe("p1");
      expect(view.dirty).toBe(true);
      expect(view.draft?.name).toBe("Typed during the write");
      expect(settings.presets.map((preset) => preset.name)).toEqual([
        "Main",
        "Main Copy",
      ]);
    });
  });

  describe("select", () => {
    it("loads a copy of the preset: mutating the draft, including nested fields, does not alter the stored preset", () => {
      const original = createPreset("p1", {
        name: "Original",
        quality: { kind: "crf", value: 20 },
        resolution: { w: 1920, h: 1080 },
        frameRate: { n: 30, d: 1 },
      });
      const settings = createSettings({ presets: [original] });
      const controller = createPresetLibraryController({
        getSettings: () => settings,
        saveSettings: vi.fn(),
      });

      controller.select("p1");
      const view = controller.getView();
      if (view.draft) {
        view.draft.name = "Mutated";
        view.draft.quality.value = 63;
        if (view.draft.resolution !== "source") {
          view.draft.resolution.w = 100;
        }
        if (view.draft.frameRate !== "source") {
          view.draft.frameRate.n = 24;
        }
      }

      expect(original.name).toBe("Original");
      expect(original.quality.value).toBe(20);
      expect(original.resolution).toEqual({ w: 1920, h: 1080 });
      expect(original.frameRate).toEqual({ n: 30, d: 1 });
      expect(settings.presets[0]).toBe(original);
    });

    it("copies the option lists and each entry, so an edit of the draft leaves the stored lists", () => {
      const original = createPreset("p1", {
        videoOptions: [{ name: "preset", value: "slow" }],
        audioOptions: [{ name: "profile", value: "aac_low" }],
      });
      const settings = createSettings({ presets: [original] });
      const controller = createPresetLibraryController({
        getSettings: () => settings,
        saveSettings: vi.fn(),
      });

      controller.select("p1");
      const draft = controller.getView().draft;
      expect(draft?.videoOptions).toEqual(original.videoOptions);
      expect(draft?.videoOptions).not.toBe(original.videoOptions);
      expect(draft?.videoOptions[0]).not.toBe(original.videoOptions[0]);
      expect(draft?.audioOptions[0]).not.toBe(original.audioOptions[0]);
      if (draft) {
        draft.videoOptions[0].value = "fast";
        draft.audioOptions.push({ name: "cutoff", value: "20000" });
      }

      expect(original.videoOptions).toEqual([{ name: "preset", value: "slow" }]);
      expect(original.audioOptions).toEqual([{ name: "profile", value: "aac_low" }]);
    });

    it("discards an unsaved draft without warning, leaving dirty for the caller to check first", () => {
      const settings = createSettings({
        presets: [
          createPreset("p1", { name: "One" }),
          createPreset("p2", { name: "Two" }),
        ],
      });
      const controller = createPresetLibraryController({
        getSettings: () => settings,
        saveSettings: vi.fn(),
      });

      controller.select("p1");
      controller.updateDraft({ name: "Unsaved edit" });
      expect(controller.getView().dirty).toBe(true);

      controller.select("p2");

      const view = controller.getView();
      expect(view.dirty).toBe(false);
      expect(view.draft?.name).toBe("Two");
    });
  });

  describe("updateDraft", () => {
    it("recomputes issues: a bad crf makes canSave false, and correcting it makes canSave true again", () => {
      const settings = createSettings({ presets: [createPreset("p1")] });
      const controller = createPresetLibraryController({
        getSettings: () => settings,
        saveSettings: vi.fn(),
      });

      controller.select("p1");
      controller.updateDraft({ quality: { kind: "crf", value: 999 } });
      expect(controller.getView().canSave).toBe(false);
      expect(
        controller.getView().issues.some((issue) => issue.field === "quality"),
      ).toBe(true);

      controller.updateDraft({ quality: { kind: "crf", value: 20 } });
      expect(controller.getView().issues).toEqual([]);
      expect(controller.getView().canSave).toBe(true);
    });

    it("is a no-op when there is no draft", () => {
      const controller = createPresetLibraryController({
        getSettings: () => null,
        saveSettings: vi.fn(),
      });

      controller.updateDraft({ name: "x" });

      expect(controller.getView().draft).toBeNull();
      expect(controller.getView().dirty).toBe(false);
    });
  });

  describe("cancelDraft", () => {
    it("restores the stored values and clears dirty", () => {
      const settings = createSettings({
        presets: [createPreset("p1", { name: "Original" })],
      });
      const controller = createPresetLibraryController({
        getSettings: () => settings,
        saveSettings: vi.fn(),
      });

      controller.select("p1");
      controller.updateDraft({ name: "Scratch" });
      expect(controller.getView().dirty).toBe(true);

      controller.cancelDraft();

      const view = controller.getView();
      expect(view.dirty).toBe(false);
      expect(view.draft?.name).toBe("Original");
    });
  });

  describe("setActive", () => {
    it("writes the document with the new active preset id", async () => {
      const settings = createSettings({
        presets: [createPreset("p1"), createPreset("p2")],
        activePresetId: "p1",
      });
      const saveSettings = vi.fn().mockResolvedValue(settings);
      const controller = createPresetLibraryController({
        getSettings: () => settings,
        saveSettings,
      });

      const result = await controller.setActive("p2");

      expect(result).toBe(true);
      expect(saveSettings).toHaveBeenCalledWith(
        expect.objectContaining({ activePresetId: "p2" }),
      );
    });

    // ADR 088: the preset of a dirty draft that another copy deleted is not stored, so it cannot
    // be the default until a save adds it again. `setActivePreset` would write an unchanged
    // document and report a success.
    it("refuses with no IPC an id that the document does not hold", async () => {
      let settings = createSettings({
        presets: [createPreset("p1"), createPreset("p2")],
        activePresetId: "p2",
      });
      const saveSettings = vi.fn();
      const controller = createPresetLibraryController({
        getSettings: () => settings,
        saveSettings,
      });
      controller.select("p1");
      controller.setName("Unsaved edit");
      settings = createSettings({
        presets: [createPreset("p2")],
        activePresetId: "p2",
      });
      controller.syncFromSettings(settings);

      expect(await controller.setActive("p1")).toBe(false);

      expect(saveSettings).not.toHaveBeenCalled();
      expect(controller.getView().dirty).toBe(true);
    });

    it("returns false and performs no IPC when there is no settings document", async () => {
      const saveSettings = vi.fn();
      const controller = createPresetLibraryController({
        getSettings: () => null,
        saveSettings,
      });

      const result = await controller.setActive("p1");

      expect(result).toBe(false);
      expect(saveSettings).not.toHaveBeenCalled();
    });
  });

  // `PresetLibrarySection` reads the controller through `useSyncExternalStore`: it renders
  // `getSnapshot`, which returns the same object until the next notification. Its event
  // handlers read `getView`, which builds the view from the document that the store holds now.
  describe("subscribe, getSnapshot, and getView", () => {
    it("returns the same snapshot between notifications, and a new snapshot after one", () => {
      const settings = createSettings({ presets: [createPreset("p1")] });
      const controller = createPresetLibraryController({
        getSettings: () => settings,
        saveSettings: vi.fn(),
      });
      controller.select("p1");

      const first = controller.getSnapshot();
      expect(controller.getSnapshot()).toBe(first);

      controller.setName("Edited");
      const second = controller.getSnapshot();
      expect(second).not.toBe(first);
      expect(second.draft?.name).toBe("Edited");
      expect(controller.getSnapshot()).toBe(second);
      expect(first.draft?.name).toBe("Preset p1");
    });

    it("builds the first snapshot when the view first reads it", () => {
      const settings = createSettings({ presets: [createPreset("p1")] });
      const controller = createPresetLibraryController({
        getSettings: () => settings,
        saveSettings: vi.fn(),
      });

      const first = controller.getSnapshot();
      expect(first.presets.map((preset) => preset.id)).toEqual(["p1"]);
      expect(controller.getSnapshot()).toBe(first);
    });

    it("keeps the snapshot when the store holds a new document, and getView reads that document", () => {
      let settings = createSettings({ presets: [createPreset("p1")] });
      const controller = createPresetLibraryController({
        getSettings: () => settings,
        saveSettings: vi.fn(),
      });
      const snapshot = controller.getSnapshot();

      settings = createSettings({ presets: [createPreset("p1"), createPreset("p2")] });

      expect(controller.getSnapshot()).toBe(snapshot);
      expect(controller.getView().presets.map((preset) => preset.id)).toEqual([
        "p1",
        "p2",
      ]);
      expect(controller.getView()).not.toBe(controller.getView());
    });

    it("runs each listener once per notification, with the new snapshot ready, until it unsubscribes", () => {
      const settings = createSettings({ presets: [createPreset("p1")] });
      const controller = createPresetLibraryController({
        getSettings: () => settings,
        saveSettings: vi.fn(),
      });
      const seen: (string | null)[] = [];
      const unsubscribe = controller.subscribe(() => {
        seen.push(controller.getSnapshot().selectedPresetId);
      });

      controller.select("p1");
      controller.select(null);
      unsubscribe();
      controller.select("p1");

      expect(seen).toEqual(["p1", null]);
      expect(controller.getSnapshot().selectedPresetId).toBe("p1");
    });

    // The store publishes the document of a save at once, before the write reaches the disk,
    // and rolls it back when the write fails. The snapshot holds the library of the last
    // notification, which the save sent before the store published its document. With no edit
    // during the write, the screen keeps the confirmed library until the write settles: a test
    // result does not move to a preset that is not saved yet.
    it("keeps the presets of the last notification in the snapshot while a save is in flight", async () => {
      let settings = createSettings({
        presets: [createPreset("p1", { videoEncoder: "libx264" })],
      });
      const write = createDeferred<Settings | null>();
      const controller = createPresetLibraryController({
        getSettings: () => settings,
        saveSettings: (next) => {
          settings = next;
          return write.promise;
        },
      });
      controller.select("p1");
      controller.chooseEncoder("video", "libx265");

      const saving = controller.saveDraft();
      expect(settings.presets[0].videoEncoder).toBe("libx265");
      const during = controller.getSnapshot();
      expect(during.pending).toBe(true);
      expect(during.presets[0].videoEncoder).toBe("libx264");
      expect(controller.getView().presets[0].videoEncoder).toBe("libx265");

      write.resolve({ ...settings, revision: settings.revision + 1 });
      expect(await saving).toBe(true);
      const after = controller.getSnapshot();
      expect(after.pending).toBe(false);
      expect(after.presets[0].videoEncoder).toBe("libx265");
    });

    // The snapshot holds the library of the last notification, not the confirmed library. An
    // edit during the write notifies, and the snapshot then holds the document that the store
    // published for the write.
    it("shows the document of the write in flight after an edit during the write", async () => {
      let settings = createSettings({
        presets: [createPreset("p1", { videoEncoder: "libx264" })],
      });
      const write = createDeferred<Settings | null>();
      const controller = createPresetLibraryController({
        getSettings: () => settings,
        saveSettings: (next) => {
          settings = next;
          return write.promise;
        },
      });
      controller.select("p1");
      controller.chooseEncoder("video", "libx265");

      const saving = controller.saveDraft();
      expect(controller.getSnapshot().presets[0].videoEncoder).toBe("libx264");

      controller.setName("Typed during the save");
      const during = controller.getSnapshot();
      expect(during.pending).toBe(true);
      expect(during.presets[0].videoEncoder).toBe("libx265");
      expect(during.draft?.name).toBe("Typed during the save");

      write.resolve({ ...settings, revision: settings.revision + 1 });
      expect(await saving).toBe(true);
      expect(controller.getSnapshot().pending).toBe(false);
    });

    // A delete of the last preset: the row stays on screen while the write is in flight, so
    // the confirmation can give the focus back to it.
    it("keeps the deleted preset in the snapshot while the delete is in flight", async () => {
      let settings = createSettings({
        presets: [createPreset("p1")],
        activePresetId: "p1",
      });
      const write = createDeferred<Settings | null>();
      const controller = createPresetLibraryController({
        getSettings: () => settings,
        saveSettings: (next) => {
          settings = next;
          return write.promise;
        },
      });
      controller.select("p1");

      const deleting = controller.deletePreset("p1");
      expect(settings.presets).toEqual([]);
      expect(controller.getSnapshot().presets.map((preset) => preset.id)).toEqual([
        "p1",
      ]);
      expect(controller.getView().presets).toEqual([]);

      write.resolve({ ...settings, revision: settings.revision + 1 });
      expect(await deleting).toBe(true);
      expect(controller.getSnapshot().presets).toEqual([]);
    });
  });

  describe("getSettings returning null", () => {
    it("makes every mutation a safe no-op rather than throwing", async () => {
      const saveSettings = vi.fn();
      const controller = createPresetLibraryController({
        getSettings: () => null,
        saveSettings,
      });

      expect(() => controller.select("anything")).not.toThrow();
      expect(controller.getView().draft).toBeNull();

      expect(() => controller.updateDraft({ name: "x" })).not.toThrow();

      await expect(controller.saveDraft()).resolves.toBe(false);
      await expect(controller.addPreset(NEW_NAME_FORMS)).resolves.toBeNull();
      await expect(
        controller.duplicatePreset("id", COPY_NAME_FORMS),
      ).resolves.toBeNull();
      await expect(controller.deletePreset("id")).resolves.toBe(false);
      await expect(controller.setActive("id")).resolves.toBe(false);

      expect(() => controller.cancelDraft()).not.toThrow();
      expect(() => controller.syncFromSettings(null)).not.toThrow();

      expect(saveSettings).not.toHaveBeenCalled();
    });
  });

  describe("CUSTOM_ENCODER_VALUE", () => {
    it("is never accepted as a valid encoder name, so it can never collide with a real one", () => {
      expect(isValidEncoderName(CUSTOM_ENCODER_VALUE)).toBe(false);
    });
  });

  describe("ready", () => {
    it("is false when no settings document is available", () => {
      const controller = createPresetLibraryController({
        getSettings: () => null,
        saveSettings: vi.fn(),
      });

      expect(controller.getView().ready).toBe(false);
    });

    it("is true once a settings document is available", () => {
      const controller = createPresetLibraryController({
        getSettings: () => createSettings(),
        saveSettings: vi.fn(),
      });

      expect(controller.getView().ready).toBe(true);
    });
  });

  describe("resolutionChoice and frameRateChoice", () => {
    it("report 'source' when the draft holds the literal string 'source'", () => {
      const settings = createSettings({
        presets: [createPreset("p1", { resolution: "source", frameRate: "source" })],
      });
      const controller = createPresetLibraryController({
        getSettings: () => settings,
        saveSettings: vi.fn(),
      });

      controller.select("p1");

      const view = controller.getView();
      expect(view.resolutionChoice).toBe(OUTPUT_SOURCE_VALUE);
      expect(view.frameRateChoice).toBe(OUTPUT_SOURCE_VALUE);
    });

    it("select the matching choice when the stored values match one", () => {
      const settings = createSettings({
        presets: [
          createPreset("p1", {
            resolution: { w: 1280, h: 720 },
            frameRate: { n: 30000, d: 1001 },
          }),
        ],
      });
      const controller = createPresetLibraryController({
        getSettings: () => settings,
        saveSettings: vi.fn(),
      });

      controller.select("p1");

      const view = controller.getView();
      expect(view.resolutionChoice).toBe("1280x720");
      expect(view.frameRateChoice).toBe("30000/1001");
    });

    it("select the choice that equals a stored rate as a fraction", () => {
      const settings = createSettings({
        presets: [createPreset("p1", { frameRate: { n: 48, d: 2 } })],
      });
      const controller = createPresetLibraryController({
        getSettings: () => settings,
        saveSettings: vi.fn(),
      });

      controller.select("p1");

      expect(controller.getView().frameRateChoice).toBe("24/1");
      // The match changes only the display. The stored terms stay as they were.
      expect(controller.getView().draft?.frameRate).toEqual({ n: 48, d: 2 });
      expect(controller.getView().dirty).toBe(false);
    });

    it("report 'custom' when the stored values match no choice", () => {
      const settings = createSettings({
        presets: [
          createPreset("p1", {
            resolution: { w: 1080, h: 1920 },
            frameRate: { n: 15, d: 1 },
          }),
        ],
      });
      const controller = createPresetLibraryController({
        getSettings: () => settings,
        saveSettings: vi.fn(),
      });

      controller.select("p1");

      const view = controller.getView();
      expect(view.resolutionChoice).toBe(OUTPUT_CUSTOM_VALUE);
      expect(view.frameRateChoice).toBe(OUTPUT_CUSTOM_VALUE);
    });

    it("default to 'source' when there is no draft", () => {
      const controller = createPresetLibraryController({
        getSettings: () => null,
        saveSettings: vi.fn(),
      });

      const view = controller.getView();
      expect(view.resolutionChoice).toBe(OUTPUT_SOURCE_VALUE);
      expect(view.frameRateChoice).toBe(OUTPUT_SOURCE_VALUE);
    });

    it("stay on 'custom' while the user types a value that matches a choice", () => {
      const settings = createSettings({
        presets: [
          createPreset("p1", {
            resolution: { w: 1280, h: 721 },
            frameRate: { n: 31, d: 1 },
          }),
        ],
      });
      const controller = createPresetLibraryController({
        getSettings: () => settings,
        saveSettings: vi.fn(),
      });

      controller.select("p1");
      controller.updateResolutionField("h", "720");
      controller.updateFrameRateField("n", "30");

      const view = controller.getView();
      expect(view.draft?.resolution).toEqual({ w: 1280, h: 720 });
      expect(view.draft?.frameRate).toEqual({ n: 30, d: 1 });
      expect(view.resolutionChoice).toBe(OUTPUT_CUSTOM_VALUE);
      expect(view.frameRateChoice).toBe(OUTPUT_CUSTOM_VALUE);
    });

    it("select the matching choice again when a draft loads", () => {
      const settings = createSettings({
        presets: [
          createPreset("p1", {
            resolution: { w: 1280, h: 720 },
            frameRate: { n: 24, d: 1 },
          }),
          createPreset("p2"),
        ],
      });
      const controller = createPresetLibraryController({
        getSettings: () => settings,
        saveSettings: vi.fn(),
      });

      controller.select("p1");
      controller.chooseResolution(OUTPUT_CUSTOM_VALUE);
      controller.chooseFrameRate(OUTPUT_CUSTOM_VALUE);
      expect(controller.getView().resolutionChoice).toBe(OUTPUT_CUSTOM_VALUE);
      expect(controller.getView().frameRateChoice).toBe(OUTPUT_CUSTOM_VALUE);

      controller.cancelDraft();
      expect(controller.getView().resolutionChoice).toBe("1280x720");
      expect(controller.getView().frameRateChoice).toBe("24/1");

      controller.chooseResolution(OUTPUT_CUSTOM_VALUE);
      controller.chooseFrameRate(OUTPUT_CUSTOM_VALUE);
      controller.select("p2");
      controller.select("p1");
      expect(controller.getView().resolutionChoice).toBe("1280x720");
      expect(controller.getView().frameRateChoice).toBe("24/1");
    });
  });

  describe("setName", () => {
    it("sets the draft's name verbatim, recomputes issues, and marks dirty", () => {
      const settings = createSettings({ presets: [createPreset("p1")] });
      const controller = createPresetLibraryController({
        getSettings: () => settings,
        saveSettings: vi.fn(),
      });

      controller.select("p1");
      controller.setName("Renamed");

      const view = controller.getView();
      expect(view.draft?.name).toBe("Renamed");
      expect(view.dirty).toBe(true);
      expect(view.issues).toEqual([]);
    });

    it("is a no-op when there is no draft", () => {
      const controller = createPresetLibraryController({
        getSettings: () => null,
        saveSettings: vi.fn(),
      });

      controller.setName("x");

      expect(controller.getView().draft).toBeNull();
      expect(controller.getView().dirty).toBe(false);
    });
  });

  describe("setDefaultStreams", () => {
    it("sets the default streams of the draft and marks dirty (ADR 087)", () => {
      const settings = createSettings({ presets: [createPreset("p1")] });
      const controller = createPresetLibraryController({
        getSettings: () => settings,
        saveSettings: vi.fn(),
      });

      controller.select("p1");
      expect(controller.getView().draft?.defaultStreams).toBe("videoAndAudio");
      controller.setDefaultStreams("audioOnly");

      let view = controller.getView();
      expect(view.draft?.defaultStreams).toBe("audioOnly");
      expect(view.dirty).toBe(true);
      expect(view.issues).toEqual([]);

      controller.setDefaultStreams("videoOnly");
      view = controller.getView();
      expect(view.draft?.defaultStreams).toBe("videoOnly");
    });

    it("keeps every setting of both streams", () => {
      // The export dialog can turn on a stream that the default leaves off, and the export then
      // encodes it with these settings, so no default clears them.
      const source = createPreset("p1", {
        container: "mkv",
        videoEncoder: "libx265",
        audioEncoder: "libopus",
        audioBitrate: 160,
        audioSampleRate: 48000,
        audioChannels: "stereo",
        audioGainTenthsDb: -15,
        adjustAudioGainByDefault: true,
        quality: { kind: "crf", value: 22 },
        resolution: { w: 1280, h: 720 },
        frameRate: { n: 24, d: 1 },
        pixelFormat: "yuv420p10le",
        videoOptions: [{ name: "preset", value: "slow" }],
        audioOptions: [{ name: "application", value: "audio" }],
      });
      const settings = createSettings({ presets: [source] });
      const controller = createPresetLibraryController({
        getSettings: () => settings,
        saveSettings: vi.fn(),
      });

      controller.select("p1");
      for (const defaultStreams of [
        "audioOnly",
        "videoOnly",
        "videoAndAudio",
      ] as const) {
        controller.setDefaultStreams(defaultStreams);
        expect(controller.getView().draft).toStrictEqual({ ...source, defaultStreams });
      }
    });

    it("still refuses MOV with Opus for a preset that exports the audio only", () => {
      // ADR 087: the export dialog can turn the video on, so the rule of ADR 023 stays.
      const settings = createSettings({
        presets: [createPreset("p1", { container: "mkv", audioEncoder: "libopus" })],
      });
      const controller = createPresetLibraryController({
        getSettings: () => settings,
        saveSettings: vi.fn(),
      });

      controller.select("p1");
      controller.setDefaultStreams("audioOnly");
      controller.setContainer("mov");
      expect(controller.getView().issues).toContainEqual({
        field: "audioEncoder",
        code: "containerMismatch",
        values: { container: "mov", encoder: "libopus" },
      });
    });

    it("is a no-op when there is no draft", () => {
      const controller = createPresetLibraryController({
        getSettings: () => null,
        saveSettings: vi.fn(),
      });

      controller.setDefaultStreams("audioOnly");
      expect(controller.getView().draft).toBeNull();
    });
  });

  describe("setContainer", () => {
    it("sets the draft's container, recomputes issues, and marks dirty", () => {
      const settings = createSettings({
        presets: [createPreset("p1", { container: "mp4" })],
      });
      const controller = createPresetLibraryController({
        getSettings: () => settings,
        saveSettings: vi.fn(),
      });

      controller.select("p1");
      controller.setContainer("mkv");

      const view = controller.getView();
      expect(view.draft?.container).toBe("mkv");
      expect(view.dirty).toBe(true);
    });

    it("raises a containerMismatch issue when setContainer('mov') is called on a libopus draft", () => {
      const settings = createSettings({
        presets: [createPreset("p1", { container: "mkv", audioEncoder: "libopus" })],
      });
      const controller = createPresetLibraryController({
        getSettings: () => settings,
        saveSettings: vi.fn(),
      });

      controller.select("p1");
      expect(controller.getView().issues).toEqual([]);

      controller.setContainer("mov");

      const view = controller.getView();
      expect(view.draft?.container).toBe("mov");
      expect(view.issues).toEqual([
        {
          field: "audioEncoder",
          code: "containerMismatch",
          values: { container: "mov", encoder: "libopus" },
        },
      ]);
      expect(view.canSave).toBe(false);
    });

    it("clears the containerMismatch issue when setContainer('mkv') is called on a mov + libopus draft", () => {
      const settings = createSettings({
        presets: [createPreset("p1", { container: "mov", audioEncoder: "libopus" })],
      });
      const controller = createPresetLibraryController({
        getSettings: () => settings,
        saveSettings: vi.fn(),
      });

      controller.select("p1");
      expect(controller.getView().issues).toContainEqual({
        field: "audioEncoder",
        code: "containerMismatch",
        values: { container: "mov", encoder: "libopus" },
      });

      controller.setContainer("mkv");

      const view = controller.getView();
      expect(view.draft?.container).toBe("mkv");
      expect(view.issues).toEqual([]);
      expect(view.dirty).toBe(true);
      expect(view.canSave).toBe(true);
    });

    it("is a no-op when there is no draft", () => {
      const controller = createPresetLibraryController({
        getSettings: () => null,
        saveSettings: vi.fn(),
      });

      controller.setContainer("mkv");

      expect(controller.getView().draft).toBeNull();
      expect(controller.getView().dirty).toBe(false);
    });
  });

  describe("chooseEncoder", () => {
    it("sets the video custom flag and leaves the stored name unchanged for CUSTOM_ENCODER_VALUE", () => {
      const settings = createSettings({
        presets: [createPreset("p1", { videoEncoder: "libx264" })],
      });
      const controller = createPresetLibraryController({
        getSettings: () => settings,
        saveSettings: vi.fn(),
      });

      controller.select("p1");
      controller.chooseEncoder("video", CUSTOM_ENCODER_VALUE);

      const view = controller.getView();
      expect(view.videoEncoderIsCustom).toBe(true);
      expect(view.draft?.videoEncoder).toBe("libx264");
      expect(view.dirty).toBe(true);
    });

    it("clears the video custom flag and stores the value for a real encoder name", () => {
      const settings = createSettings({
        presets: [createPreset("p1", { videoEncoder: "libx264" })],
      });
      const controller = createPresetLibraryController({
        getSettings: () => settings,
        saveSettings: vi.fn(),
      });

      controller.select("p1");
      controller.chooseEncoder("video", CUSTOM_ENCODER_VALUE);
      expect(controller.getView().videoEncoderIsCustom).toBe(true);

      controller.chooseEncoder("video", "libx265");

      const view = controller.getView();
      expect(view.videoEncoderIsCustom).toBe(false);
      expect(view.draft?.videoEncoder).toBe("libx265");
    });

    it("tracks the audio side independently of the video side", () => {
      const settings = createSettings({
        presets: [createPreset("p1", { audioEncoder: "aac" })],
      });
      const controller = createPresetLibraryController({
        getSettings: () => settings,
        saveSettings: vi.fn(),
      });

      controller.select("p1");
      controller.chooseEncoder("audio", CUSTOM_ENCODER_VALUE);

      let view = controller.getView();
      expect(view.audioEncoderIsCustom).toBe(true);
      expect(view.videoEncoderIsCustom).toBe(false);
      expect(view.draft?.audioEncoder).toBe("aac");

      controller.chooseEncoder("audio", "opus");

      view = controller.getView();
      expect(view.audioEncoderIsCustom).toBe(false);
      expect(view.draft?.audioEncoder).toBe("opus");
    });

    it("resets both custom flags to false when a different preset is selected", () => {
      const settings = createSettings({
        presets: [createPreset("p1"), createPreset("p2")],
      });
      const controller = createPresetLibraryController({
        getSettings: () => settings,
        saveSettings: vi.fn(),
      });

      controller.select("p1");
      controller.chooseEncoder("video", CUSTOM_ENCODER_VALUE);
      controller.chooseEncoder("audio", CUSTOM_ENCODER_VALUE);
      expect(controller.getView().videoEncoderIsCustom).toBe(true);
      expect(controller.getView().audioEncoderIsCustom).toBe(true);

      controller.select("p2");

      const view = controller.getView();
      expect(view.videoEncoderIsCustom).toBe(false);
      expect(view.audioEncoderIsCustom).toBe(false);
    });

    it("removes audioBitrate when choosing a lossless audio encoder", () => {
      const settings = createSettings({
        presets: [createPreset("p1", { audioEncoder: "aac", audioBitrate: 256 })],
      });
      const controller = createPresetLibraryController({
        getSettings: () => settings,
        saveSettings: vi.fn(),
      });

      controller.select("p1");
      expect(controller.getView().draft?.audioBitrate).toBe(256);

      controller.chooseEncoder("audio", "flac");

      const view = controller.getView();
      expect(view.draft?.audioEncoder).toBe("flac");
      expect("audioBitrate" in (view.draft ?? {})).toBe(false);
      expect(view.draft?.audioBitrate).toBeUndefined();
      expect(view.dirty).toBe(true);
    });

    it("sets DEFAULT_AUDIO_BITRATE_KBPS when switching from a lossless encoder to a non-lossless encoder with no bitrate stored", () => {
      const presetWithoutBitrate = createPreset("p1", { audioEncoder: "flac" });
      delete presetWithoutBitrate.audioBitrate;
      const settings = createSettings({ presets: [presetWithoutBitrate] });
      const controller = createPresetLibraryController({
        getSettings: () => settings,
        saveSettings: vi.fn(),
      });

      controller.select("p1");
      expect(controller.getView().draft?.audioBitrate).toBeUndefined();

      controller.chooseEncoder("audio", "aac");

      const view = controller.getView();
      expect(view.draft?.audioEncoder).toBe("aac");
      expect(view.draft?.audioBitrate).toBe(DEFAULT_AUDIO_BITRATE_KBPS);
      expect(view.dirty).toBe(true);
    });

    it("preserves existing audioBitrate when switching between non-lossless encoders", () => {
      const settings = createSettings({
        presets: [createPreset("p1", { audioEncoder: "aac", audioBitrate: 192 })],
      });
      const controller = createPresetLibraryController({
        getSettings: () => settings,
        saveSettings: vi.fn(),
      });

      controller.select("p1");
      controller.chooseEncoder("audio", "libopus");

      const view = controller.getView();
      expect(view.draft?.audioEncoder).toBe("libopus");
      expect(view.draft?.audioBitrate).toBe(192);
      expect(view.dirty).toBe(true);
    });

    it("is a no-op when there is no draft", () => {
      const controller = createPresetLibraryController({
        getSettings: () => null,
        saveSettings: vi.fn(),
      });

      controller.chooseEncoder("video", CUSTOM_ENCODER_VALUE);

      const view = controller.getView();
      expect(view.videoEncoderIsCustom).toBe(false);
      expect(view.draft).toBeNull();
    });
  });

  describe("setEncoderName", () => {
    it("stores the video encoder name verbatim, without trimming, yielding a charset issue for a padded name", () => {
      const settings = createSettings({ presets: [createPreset("p1")] });
      const controller = createPresetLibraryController({
        getSettings: () => settings,
        saveSettings: vi.fn(),
      });

      controller.select("p1");
      controller.setEncoderName("video", " libx264 ");

      const view = controller.getView();
      expect(view.draft?.videoEncoder).toBe(" libx264 ");
      expect(view.issues).toContainEqual({ field: "videoEncoder", code: "charset" });
      expect(view.dirty).toBe(true);
    });

    it("stores the audio encoder name verbatim the same way", () => {
      const settings = createSettings({ presets: [createPreset("p1")] });
      const controller = createPresetLibraryController({
        getSettings: () => settings,
        saveSettings: vi.fn(),
      });

      controller.select("p1");
      controller.setEncoderName("audio", " aac ");

      const view = controller.getView();
      expect(view.draft?.audioEncoder).toBe(" aac ");
      expect(view.issues).toContainEqual({ field: "audioEncoder", code: "charset" });
    });

    it("does not clear audioBitrate when typing a lossless encoder name in the free-text field", () => {
      const settings = createSettings({
        presets: [createPreset("p1", { audioEncoder: "aac", audioBitrate: 320 })],
      });
      const controller = createPresetLibraryController({
        getSettings: () => settings,
        saveSettings: vi.fn(),
      });

      controller.select("p1");
      controller.setEncoderName("audio", "alac");

      const view = controller.getView();
      expect(view.draft?.audioEncoder).toBe("alac");
      expect(view.draft?.audioBitrate).toBe(320);
      expect(view.dirty).toBe(true);
    });

    it("does not reset audioBitrate when typing a non-lossless encoder name in the free-text field", () => {
      const presetWithoutBitrate = createPreset("p1", { audioEncoder: "alac" });
      delete presetWithoutBitrate.audioBitrate;
      const settings = createSettings({ presets: [presetWithoutBitrate] });
      const controller = createPresetLibraryController({
        getSettings: () => settings,
        saveSettings: vi.fn(),
      });

      controller.select("p1");
      controller.setEncoderName("audio", "libmp3lame");

      const view = controller.getView();
      expect(view.draft?.audioEncoder).toBe("libmp3lame");
      expect("audioBitrate" in (view.draft ?? {})).toBe(false);
      expect(view.dirty).toBe(true);
    });

    it("is a no-op when there is no draft", () => {
      const controller = createPresetLibraryController({
        getSettings: () => null,
        saveSettings: vi.fn(),
      });

      controller.setEncoderName("video", "libx264");

      expect(controller.getView().draft).toBeNull();
      expect(controller.getView().dirty).toBe(false);
    });
  });

  describe("setAudioBitrate", () => {
    it("sets the draft audio bitrate, recomputes issues, and marks dirty", () => {
      const settings = createSettings({ presets: [createPreset("p1")] });
      const controller = createPresetLibraryController({
        getSettings: () => settings,
        saveSettings: vi.fn(),
      });

      controller.select("p1");
      controller.setAudioBitrate(192);

      const view = controller.getView();
      expect(view.draft?.audioBitrate).toBe(192);
      expect(view.dirty).toBe(true);
      expect(view.issues).toEqual([]);
    });

    it("removes the audioBitrate key completely when null is passed", () => {
      const settings = createSettings({
        presets: [createPreset("p1", { audioBitrate: 320 })],
      });
      const controller = createPresetLibraryController({
        getSettings: () => settings,
        saveSettings: vi.fn(),
      });

      controller.select("p1");
      controller.setAudioBitrate(null);

      const view = controller.getView();
      expect("audioBitrate" in (view.draft ?? {})).toBe(false);
      expect(view.draft?.audioBitrate).toBeUndefined();
      expect(view.dirty).toBe(true);
    });

    it("is a no-op when there is no draft", () => {
      const controller = createPresetLibraryController({
        getSettings: () => null,
        saveSettings: vi.fn(),
      });

      controller.setAudioBitrate(192);
      expect(controller.getView().draft).toBeNull();
    });
  });

  describe("setAudioSampleRate", () => {
    it("sets the draft audio sample rate, recomputes issues, and marks dirty", () => {
      const settings = createSettings({ presets: [createPreset("p1")] });
      const controller = createPresetLibraryController({
        getSettings: () => settings,
        saveSettings: vi.fn(),
      });

      controller.select("p1");
      controller.setAudioSampleRate(44100);

      let view = controller.getView();
      expect(view.draft?.audioSampleRate).toBe(44100);
      expect(view.dirty).toBe(true);

      controller.setAudioSampleRate("source");
      view = controller.getView();
      expect(view.draft?.audioSampleRate).toBe("source");
      expect(view.dirty).toBe(true);
    });

    it("is a no-op when there is no draft", () => {
      const controller = createPresetLibraryController({
        getSettings: () => null,
        saveSettings: vi.fn(),
      });

      controller.setAudioSampleRate(48000);
      expect(controller.getView().draft).toBeNull();
    });
  });

  describe("updateAudioGain", () => {
    function controllerWithDraft() {
      const settings = createSettings({ presets: [createPreset("p1")] });
      const controller = createPresetLibraryController({
        getSettings: () => settings,
        saveSettings: vi.fn(),
      });
      controller.select("p1");
      return controller;
    }

    it("stores decibels with at most one decimal place as integer tenths", () => {
      const controller = controllerWithDraft();
      for (const [raw, tenths] of [
        ["-1", -10],
        ["-1.5", -15],
        ["-1.1", -11],
        ["0.3", 3],
        ["20", 200],
        ["-20.0", -200],
        ["0", 0],
      ] as const) {
        controller.updateAudioGain(raw);
        const view = controller.getView();
        expect(view.draft?.audioGainTenthsDb, raw).toBe(tenths);
        expect(view.issues, raw).toEqual([]);
      }
      expect(controller.getView().dirty).toBe(true);
    });

    it("stores NaN for blank or non-numeric text, and the draft cannot be saved", () => {
      const controller = controllerWithDraft();
      for (const raw of ["", "  ", "abc"]) {
        controller.updateAudioGain(raw);
        const view = controller.getView();
        expect(Number.isNaN(view.draft?.audioGainTenthsDb), raw).toBe(true);
        expect(view.issues, raw).toEqual([
          { field: "audioGainTenthsDb", code: "oneDecimal" },
        ]);
        expect(view.canSave, raw).toBe(false);
      }
    });

    it("reports oneDecimal for more decimal places, and keeps the typed text in the input", () => {
      const controller = controllerWithDraft();
      // The text decides, so a value very close to a tenth is not rounded to it, also when the
      // number itself loses the extra digits and reads as 1. "-15.97" times 10 is not exact in
      // floating point, and a number in the input would show -15.970000000000002.
      for (const raw of ["-1.25", "-15.97", "1.000000000001", "1.0000000000000001"]) {
        controller.updateAudioGain(raw);
        const view = controller.getView();
        expect(Number.isNaN(view.draft?.audioGainTenthsDb), raw).toBe(true);
        expect(view.issues, raw).toEqual([
          { field: "audioGainTenthsDb", code: "oneDecimal" },
        ]);
        expect(view.canSave, raw).toBe(false);
        expect(view.audioGainText, raw).toBe(raw);
      }
    });

    it("shows the gain of a loaded draft until the user types, and again after a new load", () => {
      const settings = createSettings({
        presets: [
          createPreset("p1", { audioGainTenthsDb: -15 }),
          createPreset("p2", { audioGainTenthsDb: 0 }),
        ],
      });
      const controller = createPresetLibraryController({
        getSettings: () => settings,
        saveSettings: vi.fn(),
      });
      expect(controller.getView().audioGainText).toBe("");
      controller.select("p1");
      expect(controller.getView().audioGainText).toBe("-1.5");

      // The value keeps the form the user typed, here a trailing zero.
      controller.updateAudioGain("-1.0");
      expect(controller.getView().audioGainText).toBe("-1.0");
      // A number input reports "" for text that is not a number yet, such as "1.".
      controller.updateAudioGain("");
      expect(controller.getView().audioGainText).toBe("");

      controller.select("p2");
      expect(controller.getView().audioGainText).toBe("0");
      controller.updateAudioGain("-3");
      controller.cancelDraft();
      expect(controller.getView().audioGainText).toBe("0");
    });

    // ADR 088: a clean draft that equals the stored preset stays as it is, so neither the
    // save nor a document that holds the same preset rewrites the typed text. A document whose
    // preset differs loads the draft, and the input shows the stored gain.
    it("keeps the typed text after a save, until a document changes the preset", async () => {
      let current = createSettings({ presets: [createPreset("p1")] });
      const controller = createPresetLibraryController({
        getSettings: () => current,
        saveSettings: vi.fn((next: Settings) => {
          current = next;
          return Promise.resolve(next);
        }),
      });
      controller.select("p1");
      controller.updateAudioGain("-1.50");

      expect(await controller.saveDraft()).toBe(true);
      expect(controller.getView().audioGainText).toBe("-1.50");
      controller.syncFromSettings(current);
      expect(controller.getView().audioGainText).toBe("-1.50");
      expect(controller.getView().draft?.audioGainTenthsDb).toBe(-15);

      const preset = current.presets[0];
      controller.syncFromSettings({
        ...current,
        presets: [{ ...preset, audioGainTenthsDb: -30 }],
      });
      expect(controller.getView().audioGainText).toBe("-3");
      expect(controller.getView().draft?.audioGainTenthsDb).toBe(-30);
    });

    it("forgets the typed text when the selected preset is deleted", async () => {
      const settings = createSettings({
        presets: [createPreset("p1"), createPreset("p2")],
      });
      const controller = createPresetLibraryController({
        getSettings: () => settings,
        saveSettings: vi.fn().mockResolvedValue(settings),
      });
      controller.select("p1");
      controller.updateAudioGain("-7");

      expect(await controller.deletePreset("p1")).toBe(true);
      expect(controller.getView().draft).toBeNull();
      expect(controller.getView().audioGainText).toBe("");
    });

    it("accepts trailing zeros after the one decimal place", () => {
      const controller = controllerWithDraft();
      for (const [raw, tenths] of [
        ["1.50", 15],
        ["-2.000", -20],
        [".5", 5],
        ["+3", 30],
      ] as const) {
        controller.updateAudioGain(raw);
        const view = controller.getView();
        expect(view.draft?.audioGainTenthsDb, raw).toBe(tenths);
        expect(view.issues, raw).toEqual([]);
      }
    });

    it("reports a value outside the range in decibels", () => {
      const controller = controllerWithDraft();
      // The last two are whole numbers too large for a number. They are out of range, not a
      // decimal problem.
      for (const raw of ["20.1", "-1e3", "1e308", "-1e400"]) {
        controller.updateAudioGain(raw);
        expect(controller.getView().issues, raw).toEqual([
          {
            field: "audioGainTenthsDb",
            code: "outOfRange",
            values: { min: -20, max: 20 },
          },
        ]);
        expect(controller.getView().audioGainText, raw).toBe(raw);
      }
    });

    it("is a no-op when there is no draft", () => {
      const controller = createPresetLibraryController({
        getSettings: () => null,
        saveSettings: vi.fn(),
      });
      controller.updateAudioGain("-1");
      expect(controller.getView().draft).toBeNull();
      expect(controller.getView().audioGainText).toBe("");
    });
  });

  describe("setAudioChannels", () => {
    it("sets the draft audio channels, recomputes issues, and marks dirty", () => {
      const settings = createSettings({ presets: [createPreset("p1")] });
      const controller = createPresetLibraryController({
        getSettings: () => settings,
        saveSettings: vi.fn(),
      });

      controller.select("p1");
      controller.setAudioChannels("stereo");

      let view = controller.getView();
      expect(view.draft?.audioChannels).toBe("stereo");
      expect(view.dirty).toBe(true);

      controller.setAudioChannels("mono");
      view = controller.getView();
      expect(view.draft?.audioChannels).toBe("mono");

      controller.setAudioChannels("source");
      view = controller.getView();
      expect(view.draft?.audioChannels).toBe("source");
    });

    it("is a no-op when there is no draft", () => {
      const controller = createPresetLibraryController({
        getSettings: () => null,
        saveSettings: vi.fn(),
      });

      controller.setAudioChannels("stereo");
      expect(controller.getView().draft).toBeNull();
    });
  });

  describe("setAdjustAudioGainByDefault", () => {
    it("sets the default of the Adjust switch in the draft and marks dirty (ADR 080)", () => {
      const settings = createSettings({ presets: [createPreset("p1")] });
      const controller = createPresetLibraryController({
        getSettings: () => settings,
        saveSettings: vi.fn(),
      });

      controller.select("p1");
      expect(controller.getView().draft?.adjustAudioGainByDefault).toBe(false);
      controller.setAdjustAudioGainByDefault(true);

      let view = controller.getView();
      expect(view.draft?.adjustAudioGainByDefault).toBe(true);
      expect(view.dirty).toBe(true);
      expect(view.issues).toEqual([]);

      controller.setAdjustAudioGainByDefault(false);
      view = controller.getView();
      expect(view.draft?.adjustAudioGainByDefault).toBe(false);
    });

    it("is a no-op when there is no draft", () => {
      const controller = createPresetLibraryController({
        getSettings: () => null,
        saveSettings: vi.fn(),
      });

      controller.setAdjustAudioGainByDefault(true);
      expect(controller.getView().draft).toBeNull();
    });
  });

  describe("setQualityKind", () => {
    it("replaces the value with the new kind's default rather than carrying the old value across", () => {
      const settings = createSettings({
        presets: [createPreset("p1", { quality: { kind: "crf", value: 20 } })],
      });
      const controller = createPresetLibraryController({
        getSettings: () => settings,
        saveSettings: vi.fn(),
      });

      controller.select("p1");
      controller.setQualityKind("bitrate");

      const view = controller.getView();
      expect(view.draft?.quality).toEqual({
        kind: "bitrate",
        value: defaultQualityValue("bitrate"),
      });
      expect(view.dirty).toBe(true);
    });

    it("is a no-op when there is no draft", () => {
      const controller = createPresetLibraryController({
        getSettings: () => null,
        saveSettings: vi.fn(),
      });

      controller.setQualityKind("bitrate");

      expect(controller.getView().draft).toBeNull();
      expect(controller.getView().dirty).toBe(false);
    });
  });

  describe("the constant quality kind", () => {
    it("writes the cq default, which lies inside the cq range", () => {
      const settings = createSettings({
        presets: [createPreset("p1", { quality: { kind: "crf", value: 20 } })],
      });
      const controller = createPresetLibraryController({
        getSettings: () => settings,
        saveSettings: vi.fn(),
      });

      controller.select("p1");
      controller.setQualityKind("cq");

      const view = controller.getView();
      expect(view.draft?.quality).toEqual({ kind: "cq", value: 25 });
      expect(defaultQualityValue("cq")).toBe(25);
      expect(view.canSave).toBe(true);

      controller.updateQualityValue("0");
      expect(controller.getView().issues).toContainEqual({
        field: "quality",
        code: "outOfRange",
        values: { kind: "cq", min: 1, max: 63 },
      });
    });
  });

  describe("pixel format", () => {
    it("shows the stored format in the select, and stores a chosen one", () => {
      const settings = createSettings({ presets: [createPreset("p1")] });
      const controller = createPresetLibraryController({
        getSettings: () => settings,
        saveSettings: vi.fn(),
      });

      controller.select("p1");
      expect(controller.getView().pixelFormatChoice).toBe("yuv420p");
      expect(controller.getView().pixelFormatIsCustom).toBe(false);

      controller.choosePixelFormat("p010le");
      const view = controller.getView();
      expect(view.draft?.pixelFormat).toBe("p010le");
      expect(view.pixelFormatChoice).toBe("p010le");
      expect(view.dirty).toBe(true);
      expect(view.canSave).toBe(true);
    });

    it("opens the custom field on the stored format, and stores the typed text verbatim", () => {
      const settings = createSettings({
        presets: [createPreset("p1", { pixelFormat: "nv12" })],
      });
      const controller = createPresetLibraryController({
        getSettings: () => settings,
        saveSettings: vi.fn(),
      });

      controller.select("p1");
      controller.choosePixelFormat(PIXEL_FORMAT_CUSTOM_VALUE);
      let view = controller.getView();
      expect(view.pixelFormatIsCustom).toBe(true);
      expect(view.pixelFormatChoice).toBe(PIXEL_FORMAT_CUSTOM_VALUE);
      expect(view.draft?.pixelFormat).toBe("nv12");

      controller.setPixelFormatName("YUV422P10LE ");
      view = controller.getView();
      expect(view.draft?.pixelFormat).toBe("YUV422P10LE ");
      expect(view.issues).toEqual([
        { field: "pixelFormat", code: "pixelFormat", values: { max: 32 } },
      ]);
      expect(view.canSave).toBe(false);

      controller.setPixelFormatName("yuv422p10le");
      expect(controller.getView().canSave).toBe(true);
    });

    it("closes the custom field when a choice is made or another preset loads", () => {
      const settings = createSettings({
        presets: [createPreset("p1"), createPreset("p2", { pixelFormat: "gray" })],
      });
      const controller = createPresetLibraryController({
        getSettings: () => settings,
        saveSettings: vi.fn(),
      });

      controller.select("p1");
      controller.choosePixelFormat(PIXEL_FORMAT_CUSTOM_VALUE);
      controller.choosePixelFormat("yuv420p10le");
      expect(controller.getView().pixelFormatIsCustom).toBe(false);

      controller.choosePixelFormat(PIXEL_FORMAT_CUSTOM_VALUE);
      controller.select("p2");
      const view = controller.getView();
      expect(view.pixelFormatIsCustom).toBe(false);
      expect(view.pixelFormatChoice).toBe("gray");
    });

    it("is a no-op when there is no draft", () => {
      const controller = createPresetLibraryController({
        getSettings: () => null,
        saveSettings: vi.fn(),
      });

      controller.choosePixelFormat("p010le");
      controller.setPixelFormatName("nv12");

      expect(controller.getView().draft).toBeNull();
      expect(controller.getView().pixelFormatChoice).toBe("");
      expect(controller.getView().dirty).toBe(false);
    });
  });

  describe("the extra parameters field", () => {
    function setUp(preset: Preset = createPreset("p1")) {
      const store = createAcceptingStore(createSettings({ presets: [preset] }));
      const controller = createPresetLibraryController(store);
      controller.select(preset.id);
      return { controller, store };
    }

    it("shows the canonical text of the stored lists, with nothing pending", () => {
      const { controller } = setUp(
        createPreset("p1", {
          videoOptions: [{ name: "preset", value: "slow" }],
          audioOptions: [{ name: "profile", value: "aac_low" }],
        }),
      );
      const view = controller.getView();
      expect(view.optionsText).toBe("-preset:v slow\n-profile:a aac_low");
      expect(view.optionsTextPending).toBe(false);
      expect(view.optionsErrors).toEqual([]);
      expect(view.optionsNotes).toEqual([]);
      expect(view.dirty).toBe(false);
    });

    it("marks the draft dirty while an edit of the text is pending, and changes no field", () => {
      const { controller } = setUp();
      controller.setOptionsText("-c:v libx265 -g 60");
      const view = controller.getView();
      expect(view.optionsText).toBe("-c:v libx265 -g 60");
      expect(view.optionsTextPending).toBe(true);
      expect(view.dirty).toBe(true);
      expect(view.draft?.videoEncoder).toBe("libx264");
      expect(view.draft?.videoOptions).toEqual([]);
    });

    it("imports the text on apply, moves the managed flags into fields, and shows the notes", () => {
      const { controller } = setUp();
      controller.setOptionsText("-c:v h264_nvenc -cq 25 -b:v 0 -preset p7");
      expect(controller.applyOptionsText()).toBe(true);
      const view = controller.getView();
      expect(view.draft?.videoEncoder).toBe("h264_nvenc");
      expect(view.draft?.quality).toEqual({ kind: "cq", value: 25 });
      expect(view.draft?.videoOptions).toEqual([{ name: "preset", value: "p7" }]);
      expect(view.optionsText).toBe("-preset:v p7");
      expect(view.optionsTextPending).toBe(false);
      expect(view.optionsNotes).toEqual([
        { code: "movedToFields", flags: ["-c:v", "-cq"] },
        { code: "zeroBitrateCq" },
      ]);
      expect(view.dirty).toBe(true);
      expect(view.canSave).toBe(true);
    });

    it("keeps the draft and shows the errors when the import fails, until the text changes", () => {
      const { controller } = setUp();
      controller.setOptionsText("-g 60 -y");
      expect(controller.applyOptionsText()).toBe(false);
      let view = controller.getView();
      expect(view.draft?.videoOptions).toEqual([]);
      expect(view.optionsErrors).toEqual([
        { code: "optionDenied", line: 1, column: 7, values: { flag: "-y" } },
      ]);
      expect(view.optionsTextPending).toBe(true);
      expect(view.canSave).toBe(false);

      controller.setOptionsText("-g 60");
      view = controller.getView();
      expect(view.optionsErrors).toEqual([]);
      expect(view.canSave).toBe(true);
    });

    it("imports a pending text before it saves, so the save holds what the field shows", async () => {
      const { controller, store } = setUp();
      controller.setOptionsText("-tune film");
      expect(await controller.saveDraft()).toBe(true);
      const saved = store.saveSettings.mock.calls[0]?.[0] as Settings;
      expect(saved.presets[0].videoOptions).toEqual([{ name: "tune", value: "film" }]);
      const view = controller.getView();
      expect(view.dirty).toBe(false);
      expect(view.optionsTextPending).toBe(false);
      expect(view.optionsText).toBe("-tune:v film");
    });

    it("saves nothing when the pending text does not import", async () => {
      const { controller, store } = setUp();
      controller.setOptionsText('-x264-params "aq-mode=3');
      expect(await controller.saveDraft()).toBe(false);
      expect(await controller.saveDraftBeforeLeaving()).toBe(false);
      expect(store.saveSettings).not.toHaveBeenCalled();
      expect(controller.getView().optionsErrors).toEqual([
        { code: "unterminatedQuote", line: 1, column: 14 },
      ]);
    });

    it("discards a pending text on cancel and when another preset loads", () => {
      const settings = createSettings({
        presets: [
          createPreset("p1", { videoOptions: [{ name: "g", value: "1" }] }),
          createPreset("p2"),
        ],
      });
      const controller = createPresetLibraryController({
        getSettings: () => settings,
        saveSettings: vi.fn(),
      });
      controller.select("p1");
      controller.setOptionsText("-g 2 -y");
      controller.applyOptionsText();
      controller.cancelDraft();
      let view = controller.getView();
      expect(view.optionsText).toBe("-g:v 1");
      expect(view.optionsTextPending).toBe(false);
      expect(view.optionsErrors).toEqual([]);

      controller.setOptionsText("-g 3");
      controller.select("p2");
      view = controller.getView();
      expect(view.optionsText).toBe("");
      expect(view.optionsTextPending).toBe(false);
    });

    it("is a no-op when there is no draft", () => {
      const controller = createPresetLibraryController({
        getSettings: () => null,
        saveSettings: vi.fn(),
      });
      controller.setOptionsText("-g 1");
      expect(controller.applyOptionsText()).toBe(false);
      expect(controller.getView().optionsText).toBe("");
      expect(controller.getView().dirty).toBe(false);
    });
  });

  describe("updateQualityValue", () => {
    it("stores a valid parsed integer and leaves canSave true", () => {
      const settings = createSettings({
        presets: [createPreset("p1", { quality: { kind: "crf", value: 20 } })],
      });
      const controller = createPresetLibraryController({
        getSettings: () => settings,
        saveSettings: vi.fn(),
      });

      controller.select("p1");
      controller.updateQualityValue("30");

      const view = controller.getView();
      expect(view.draft?.quality.value).toBe(30);
      expect(view.dirty).toBe(true);
      expect(view.canSave).toBe(true);
    });

    // PINNED: clearing the field must store NaN, never 0 -- Number("") === 0 in JavaScript,
    // and QUALITY_RANGES.crf.min === 0, so coercing a blank field to a number would silently
    // write a valid CRF 0 and leave Save enabled.
    it("stores NaN, not 0, for a blank value, producing a notInteger issue and disabling Save", () => {
      const settings = createSettings({
        presets: [createPreset("p1", { quality: { kind: "crf", value: 20 } })],
      });
      const controller = createPresetLibraryController({
        getSettings: () => settings,
        saveSettings: vi.fn(),
      });

      controller.select("p1");
      controller.updateQualityValue("");

      const view = controller.getView();
      expect(Number.isNaN(view.draft?.quality.value)).toBe(true);
      expect(view.draft?.quality.value).not.toBe(0);
      expect(view.issues).toContainEqual({ field: "quality", code: "notInteger" });
      expect(view.canSave).toBe(false);
    });

    it.each(["abc", "1.5", "  "])(
      "behaves the same way as a blank value for %j: stores NaN, notInteger, canSave false",
      (raw) => {
        const settings = createSettings({
          presets: [createPreset("p1", { quality: { kind: "crf", value: 20 } })],
        });
        const controller = createPresetLibraryController({
          getSettings: () => settings,
          saveSettings: vi.fn(),
        });

        controller.select("p1");
        controller.updateQualityValue(raw);

        const view = controller.getView();
        expect(Number.isNaN(view.draft?.quality.value)).toBe(true);
        expect(view.issues).toContainEqual({ field: "quality", code: "notInteger" });
        expect(view.canSave).toBe(false);
      },
    );

    it("is a no-op when there is no draft", () => {
      const controller = createPresetLibraryController({
        getSettings: () => null,
        saveSettings: vi.fn(),
      });

      controller.updateQualityValue("30");

      expect(controller.getView().draft).toBeNull();
      expect(controller.getView().dirty).toBe(false);
    });
  });

  describe("chooseResolution", () => {
    it("writes DEFAULT_CUSTOM_RESOLUTION for 'custom' over 'source'", () => {
      const settings = createSettings({
        presets: [createPreset("p1", { resolution: "source" })],
      });
      const controller = createPresetLibraryController({
        getSettings: () => settings,
        saveSettings: vi.fn(),
      });

      controller.select("p1");
      controller.chooseResolution(OUTPUT_CUSTOM_VALUE);

      const view = controller.getView();
      expect(view.draft?.resolution).toEqual(DEFAULT_CUSTOM_RESOLUTION);
      expect(view.draft?.resolution).not.toBe(DEFAULT_CUSTOM_RESOLUTION);
      // DEFAULT_CUSTOM_RESOLUTION is also a choice, but the inputs stay open.
      expect(view.resolutionChoice).toBe(OUTPUT_CUSTOM_VALUE);
      expect(view.dirty).toBe(true);
    });

    it("keeps the stored size for 'custom' over a choice, so the inputs start from it", () => {
      const settings = createSettings({
        presets: [createPreset("p1", { resolution: { w: 2560, h: 1440 } })],
      });
      const controller = createPresetLibraryController({
        getSettings: () => settings,
        saveSettings: vi.fn(),
      });

      controller.select("p1");
      controller.chooseResolution(OUTPUT_CUSTOM_VALUE);

      const view = controller.getView();
      expect(view.draft?.resolution).toEqual({ w: 2560, h: 1440 });
      expect(view.resolutionChoice).toBe(OUTPUT_CUSTOM_VALUE);
      expect(view.dirty).toBe(true);
    });

    it.each([
      ["3840x2160", { w: 3840, h: 2160 }],
      ["2560x1440", { w: 2560, h: 1440 }],
      ["1920x1080", { w: 1920, h: 1080 }],
      ["1280x720", { w: 1280, h: 720 }],
    ])("writes the exact size of the choice %s and selects it", (value, size) => {
      const settings = createSettings({
        presets: [createPreset("p1", { resolution: { w: 640, h: 360 } })],
      });
      const controller = createPresetLibraryController({
        getSettings: () => settings,
        saveSettings: vi.fn(),
      });

      controller.select("p1");
      controller.chooseResolution(OUTPUT_CUSTOM_VALUE);
      controller.chooseResolution(value);

      const view = controller.getView();
      expect(view.draft?.resolution).toEqual(size);
      expect(view.resolutionChoice).toBe(value);
      expect(view.issues).toEqual([]);
      expect(view.dirty).toBe(true);
    });

    it("switches back to the literal string 'source'", () => {
      const settings = createSettings({
        presets: [createPreset("p1", { resolution: { w: 1280, h: 720 } })],
      });
      const controller = createPresetLibraryController({
        getSettings: () => settings,
        saveSettings: vi.fn(),
      });

      controller.select("p1");
      controller.chooseResolution(OUTPUT_CUSTOM_VALUE);
      controller.chooseResolution(OUTPUT_SOURCE_VALUE);

      const view = controller.getView();
      expect(view.draft?.resolution).toBe("source");
      expect(view.resolutionChoice).toBe(OUTPUT_SOURCE_VALUE);
    });

    it("changes nothing for an unknown value", () => {
      const settings = createSettings({
        presets: [createPreset("p1", { resolution: { w: 1280, h: 720 } })],
      });
      const controller = createPresetLibraryController({
        getSettings: () => settings,
        saveSettings: vi.fn(),
      });

      controller.select("p1");
      controller.chooseResolution("1024x768");

      const view = controller.getView();
      expect(view.draft?.resolution).toEqual({ w: 1280, h: 720 });
      expect(view.resolutionChoice).toBe("1280x720");
      expect(view.dirty).toBe(false);
    });

    it("is a no-op when there is no draft", () => {
      const controller = createPresetLibraryController({
        getSettings: () => null,
        saveSettings: vi.fn(),
      });

      controller.chooseResolution(OUTPUT_CUSTOM_VALUE);
      controller.chooseResolution("1920x1080");

      expect(controller.getView().draft).toBeNull();
      expect(controller.getView().dirty).toBe(false);
      expect(controller.getView().resolutionChoice).toBe(OUTPUT_SOURCE_VALUE);
    });
  });

  describe("updateResolutionField", () => {
    it("parses a valid width, carrying the height through unchanged", () => {
      const settings = createSettings({
        presets: [createPreset("p1", { resolution: { w: 1920, h: 1080 } })],
      });
      const controller = createPresetLibraryController({
        getSettings: () => settings,
        saveSettings: vi.fn(),
      });

      controller.select("p1");
      controller.updateResolutionField("w", "1280");

      const view = controller.getView();
      expect(view.draft?.resolution).toEqual({ w: 1280, h: 1080 });
      expect(view.dirty).toBe(true);
    });

    it.each(["", "abc", "1.5", "  "])(
      "stores NaN, not 0, for %j on either field, producing a notInteger issue",
      (raw) => {
        const settings = createSettings({
          presets: [createPreset("p1", { resolution: { w: 1920, h: 1080 } })],
        });
        const controller = createPresetLibraryController({
          getSettings: () => settings,
          saveSettings: vi.fn(),
        });

        controller.select("p1");
        controller.updateResolutionField("w", raw);

        const view = controller.getView();
        expect(
          view.draft?.resolution !== "source" && Number.isNaN(view.draft?.resolution.w),
        ).toBe(true);
        expect(
          view.draft?.resolution !== "source" && view.draft?.resolution.w,
        ).not.toBe(0);
        expect(view.issues).toContainEqual({ field: "resolution", code: "notInteger" });
        expect(view.canSave).toBe(false);
      },
    );

    it("falls back to DEFAULT_CUSTOM_RESOLUTION for the carried-through dimension when resolution is still 'source'", () => {
      const settings = createSettings({
        presets: [createPreset("p1", { resolution: "source" })],
      });
      const controller = createPresetLibraryController({
        getSettings: () => settings,
        saveSettings: vi.fn(),
      });

      controller.select("p1");
      controller.updateResolutionField("w", "640");

      const view = controller.getView();
      expect(view.draft?.resolution).toEqual({
        w: 640,
        h: DEFAULT_CUSTOM_RESOLUTION.h,
      });
    });

    it("is a no-op when there is no draft", () => {
      const controller = createPresetLibraryController({
        getSettings: () => null,
        saveSettings: vi.fn(),
      });

      controller.updateResolutionField("w", "640");

      expect(controller.getView().draft).toBeNull();
      expect(controller.getView().dirty).toBe(false);
    });
  });

  describe("chooseFrameRate", () => {
    it("writes DEFAULT_CUSTOM_FRAME_RATE for 'custom' over 'source'", () => {
      const settings = createSettings({
        presets: [createPreset("p1", { frameRate: "source" })],
      });
      const controller = createPresetLibraryController({
        getSettings: () => settings,
        saveSettings: vi.fn(),
      });

      controller.select("p1");
      controller.chooseFrameRate(OUTPUT_CUSTOM_VALUE);

      const view = controller.getView();
      expect(view.draft?.frameRate).toEqual(DEFAULT_CUSTOM_FRAME_RATE);
      expect(view.draft?.frameRate).not.toBe(DEFAULT_CUSTOM_FRAME_RATE);
      // DEFAULT_CUSTOM_FRAME_RATE is also a choice, but the inputs stay open.
      expect(view.frameRateChoice).toBe(OUTPUT_CUSTOM_VALUE);
      expect(view.dirty).toBe(true);
    });

    it("keeps the exact stored rate for 'custom' over a choice, so the inputs show it", () => {
      const settings = createSettings({
        presets: [createPreset("p1", { frameRate: { n: 30000, d: 1001 } })],
      });
      const controller = createPresetLibraryController({
        getSettings: () => settings,
        saveSettings: vi.fn(),
      });

      controller.select("p1");
      controller.chooseFrameRate(OUTPUT_CUSTOM_VALUE);

      const view = controller.getView();
      expect(view.draft?.frameRate).toEqual({ n: 30000, d: 1001 });
      expect(view.frameRateChoice).toBe(OUTPUT_CUSTOM_VALUE);
      expect(view.dirty).toBe(true);
    });

    it.each([
      ["24000/1001", { n: 24000, d: 1001 }],
      ["24/1", { n: 24, d: 1 }],
      ["25/1", { n: 25, d: 1 }],
      ["30000/1001", { n: 30000, d: 1001 }],
      ["30/1", { n: 30, d: 1 }],
      ["50/1", { n: 50, d: 1 }],
      ["60000/1001", { n: 60000, d: 1001 }],
      ["60/1", { n: 60, d: 1 }],
    ])("writes the exact rational of the choice %s and selects it", (value, rate) => {
      const settings = createSettings({
        presets: [createPreset("p1", { frameRate: { n: 15, d: 1 } })],
      });
      const controller = createPresetLibraryController({
        getSettings: () => settings,
        saveSettings: vi.fn(),
      });

      controller.select("p1");
      controller.chooseFrameRate(OUTPUT_CUSTOM_VALUE);
      controller.chooseFrameRate(value);

      const view = controller.getView();
      expect(view.draft?.frameRate).toEqual(rate);
      expect(view.frameRateChoice).toBe(value);
      expect(view.issues).toEqual([]);
      expect(view.dirty).toBe(true);
    });

    it("switches back to the literal string 'source'", () => {
      const settings = createSettings({
        presets: [createPreset("p1", { frameRate: { n: 24, d: 1 } })],
      });
      const controller = createPresetLibraryController({
        getSettings: () => settings,
        saveSettings: vi.fn(),
      });

      controller.select("p1");
      controller.chooseFrameRate(OUTPUT_CUSTOM_VALUE);
      controller.chooseFrameRate(OUTPUT_SOURCE_VALUE);

      const view = controller.getView();
      expect(view.draft?.frameRate).toBe("source");
      expect(view.frameRateChoice).toBe(OUTPUT_SOURCE_VALUE);
    });

    it("changes nothing for an unknown value", () => {
      const settings = createSettings({
        presets: [createPreset("p1", { frameRate: { n: 24, d: 1 } })],
      });
      const controller = createPresetLibraryController({
        getSettings: () => settings,
        saveSettings: vi.fn(),
      });

      controller.select("p1");
      controller.chooseFrameRate("48/2");

      const view = controller.getView();
      expect(view.draft?.frameRate).toEqual({ n: 24, d: 1 });
      expect(view.frameRateChoice).toBe("24/1");
      expect(view.dirty).toBe(false);
    });

    it("is a no-op when there is no draft", () => {
      const controller = createPresetLibraryController({
        getSettings: () => null,
        saveSettings: vi.fn(),
      });

      controller.chooseFrameRate(OUTPUT_CUSTOM_VALUE);
      controller.chooseFrameRate("24/1");

      expect(controller.getView().draft).toBeNull();
      expect(controller.getView().dirty).toBe(false);
      expect(controller.getView().frameRateChoice).toBe(OUTPUT_SOURCE_VALUE);
    });
  });

  describe("updateFrameRateField", () => {
    it("parses a valid numerator, carrying the denominator through unchanged", () => {
      const settings = createSettings({
        presets: [createPreset("p1", { frameRate: { n: 30, d: 1 } })],
      });
      const controller = createPresetLibraryController({
        getSettings: () => settings,
        saveSettings: vi.fn(),
      });

      controller.select("p1");
      controller.updateFrameRateField("n", "24");

      const view = controller.getView();
      expect(view.draft?.frameRate).toEqual({ n: 24, d: 1 });
      expect(view.dirty).toBe(true);
    });

    it.each(["", "abc", "1.5", "  "])(
      "stores NaN, not 0, for %j on either field, producing a notInteger issue",
      (raw) => {
        const settings = createSettings({
          presets: [createPreset("p1", { frameRate: { n: 30, d: 1 } })],
        });
        const controller = createPresetLibraryController({
          getSettings: () => settings,
          saveSettings: vi.fn(),
        });

        controller.select("p1");
        controller.updateFrameRateField("n", raw);

        const view = controller.getView();
        expect(
          view.draft?.frameRate !== "source" && Number.isNaN(view.draft?.frameRate.n),
        ).toBe(true);
        expect(view.draft?.frameRate !== "source" && view.draft?.frameRate.n).not.toBe(
          0,
        );
        expect(view.issues).toContainEqual({ field: "frameRate", code: "notInteger" });
        expect(view.canSave).toBe(false);
      },
    );

    it("falls back to DEFAULT_CUSTOM_FRAME_RATE for the carried-through component when frame rate is still 'source'", () => {
      const settings = createSettings({
        presets: [createPreset("p1", { frameRate: "source" })],
      });
      const controller = createPresetLibraryController({
        getSettings: () => settings,
        saveSettings: vi.fn(),
      });

      controller.select("p1");
      controller.updateFrameRateField("n", "60");

      const view = controller.getView();
      expect(view.draft?.frameRate).toEqual({
        n: 60,
        d: DEFAULT_CUSTOM_FRAME_RATE.d,
      });
    });

    it("is a no-op when there is no draft", () => {
      const controller = createPresetLibraryController({
        getSettings: () => null,
        saveSettings: vi.fn(),
      });

      controller.updateFrameRateField("n", "60");

      expect(controller.getView().draft).toBeNull();
      expect(controller.getView().dirty).toBe(false);
    });
  });
});
