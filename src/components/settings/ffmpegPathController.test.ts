import { afterEach, describe, expect, it, vi } from "vitest";

import {
  createFfmpegPathController,
  FfmpegPathController,
  type FfmpegPathView,
} from "./ffmpegPathController";
import { settingsStore } from "@/features/settings/store";
import type { Preset, Settings } from "@/features/settings/types";
import type { OpenFfmpegPathDialogOptions } from "@/features/settings/dialog";

/**
 * Builds a preset for tests. Every field carries a deterministic default so a test overrides
 * only the field it cares about. Matches the helper in `presetLibraryController.test.ts`.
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
 * the two cases, and a `revision` the controller dropped or rebuilt as 0 would pass a
 * comparison it should fail. Matches the helper in `presetDocument.test.ts`.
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
 * Creates a deferred promise helper to control async execution in tests, matching the helper
 * used by `languageMenuController.test.ts` and `presetLibraryController.test.ts`.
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

describe("FfmpegPathController", () => {
  describe("construction", () => {
    it("constructs with no options and reports a safe empty view", () => {
      const controller = new FfmpegPathController();
      const view = controller.getView();

      expect(view.path).toBeNull();
      expect(view.pending).toBe(false);
    });

    it("createFfmpegPathController builds a working controller", async () => {
      // The settings getter returns what the save stored, as the real store does: the
      // controller reads the path from the settings again when the choose ends.
      let settings = createSettings();
      const saveSettings = vi.fn().mockImplementation((next: Settings) => {
        settings = next;
        return Promise.resolve(next);
      });
      const startProbe = vi.fn().mockResolvedValue(undefined);
      const controller = createFfmpegPathController({
        getSettings: () => settings,
        saveSettings,
        startProbe,
        openDialog: vi.fn().mockResolvedValue("/opt/ffmpeg/bin"),
      });

      const result = await controller.choose("directory");

      expect(result).toBe(true);
      expect(controller.getView().path).toBe("/opt/ffmpeg/bin");
    });
  });

  // RULE 1 -- the capability report is cached. Without force, the application keeps reporting
  // the OLD ffmpeg's encoders, so pointing at a new binary would look ignored.
  describe("RULE 1: force re-probe after a successful save", () => {
    it("calls startProbe with force === true after choose() saves successfully", async () => {
      const settings = createSettings();
      const saved = createSettings({ ffmpegPath: "/opt/ffmpeg/bin/ffmpeg" });
      const saveSettings = vi.fn().mockResolvedValue(saved);
      const startProbe = vi.fn().mockResolvedValue(undefined);
      const controller = createFfmpegPathController({
        getSettings: () => settings,
        saveSettings,
        startProbe,
        openDialog: vi.fn().mockResolvedValue("/opt/ffmpeg/bin/ffmpeg"),
      });

      const result = await controller.choose("file");

      expect(result).toBe(true);
      expect(startProbe).toHaveBeenCalledTimes(1);
      // Assert the ARGUMENT, not merely that startProbe was called: calling it with no
      // argument (or with false) would silently keep serving the cached, stale report.
      expect(startProbe).toHaveBeenCalledWith(true);
    });

    it("calls startProbe with force === true after clear() saves successfully", async () => {
      const settings = createSettings({ ffmpegPath: "/usr/bin/ffmpeg" });
      const saved = createSettings();
      const saveSettings = vi.fn().mockResolvedValue(saved);
      const startProbe = vi.fn().mockResolvedValue(undefined);
      const controller = createFfmpegPathController({
        getSettings: () => settings,
        saveSettings,
        startProbe,
      });

      const result = await controller.clear();

      expect(result).toBe(true);
      expect(startProbe).toHaveBeenCalledWith(true);
    });
  });

  // RULE 2 -- the whole document is written every time. Only ffmpegPath changes; schemaVersion,
  // presets, and activePresetId must survive a path change untouched.
  describe("RULE 2: writes the whole document, preserving everything else", () => {
    it("preserves presets and activePresetId across a choose() path change", async () => {
      const presets = [createPreset("p1")];
      const settings = createSettings({ presets, activePresetId: "p1" });
      const saveSettings = vi
        .fn()
        .mockImplementation((next: Settings) => Promise.resolve(next));
      const controller = createFfmpegPathController({
        getSettings: () => settings,
        saveSettings,
        startProbe: vi.fn().mockResolvedValue(undefined),
        openDialog: vi.fn().mockResolvedValue("/opt/ffmpeg/bin/ffmpeg"),
      });

      const result = await controller.choose("directory");

      expect(result).toBe(true);
      const sent = saveSettings.mock.calls[0]?.[0] as Settings;
      expect(sent.schemaVersion).toBe(5);
      expect(sent.presets).toBe(presets);
      expect(sent.activePresetId).toBe("p1");
      expect(sent.ffmpegPath).toBe("/opt/ffmpeg/bin/ffmpeg");
    });
  });

  // FIX 1 -- choose() must not write a settings snapshot taken before the dialog opened. The
  // dialog await can last as long as the user browses the filesystem; any preset add, edit,
  // delete, restore, or activePresetId change that lands during that window must survive.
  describe("FIX 1: choose() re-reads settings after the dialog resolves", () => {
    it("includes a preset added while the dialog was open in the saved document", async () => {
      const p1 = createPreset("p1");
      const p2 = createPreset("p2");
      let currentSettings = createSettings({ presets: [p1], activePresetId: "p1" });
      const dialog = createDeferred<string | null>();
      const saveSettings = vi
        .fn()
        .mockImplementation((next: Settings) => Promise.resolve(next));
      const controller = createFfmpegPathController({
        getSettings: () => currentSettings,
        saveSettings,
        startProbe: vi.fn().mockResolvedValue(undefined),
        openDialog: vi.fn().mockReturnValue(dialog.promise),
      });

      const pending = controller.choose("file");

      // While the native picker is still open, a preset add lands elsewhere in the app.
      currentSettings = createSettings({
        presets: [p1, p2],
        activePresetId: "p1",
      });

      dialog.resolve("/opt/ffmpeg/bin/ffmpeg");
      const result = await pending;

      expect(result).toBe(true);
      const sent = saveSettings.mock.calls[0]?.[0] as Settings;
      expect(sent.presets).toEqual([p1, p2]);
      expect(sent.ffmpegPath).toBe("/opt/ffmpeg/bin/ffmpeg");
    });

    it("returns false without saving when the document becomes null while the dialog was open", async () => {
      let currentSettings: Settings | null = createSettings();
      const dialog = createDeferred<string | null>();
      const saveSettings = vi.fn();
      const controller = createFfmpegPathController({
        getSettings: () => currentSettings,
        saveSettings,
        startProbe: vi.fn(),
        openDialog: vi.fn().mockReturnValue(dialog.promise),
      });

      const pending = controller.choose("file");
      currentSettings = null;
      dialog.resolve("/opt/ffmpeg/bin/ffmpeg");

      expect(await pending).toBe(false);
      expect(saveSettings).not.toHaveBeenCalled();
    });
  });

  // FIX 2 -- the write already succeeded, so the new path is authoritative. Showing the OLD
  // path for the whole probe duration would contradict the write that just landed.
  describe("FIX 2: the displayed path updates before the probe, not after", () => {
    it("reports the new path in getView() while the probe is still pending", async () => {
      const settings = createSettings();
      const saved = createSettings({ ffmpegPath: "/opt/ffmpeg/bin/ffmpeg" });
      const probe = createDeferred<unknown>();
      const startProbe = vi.fn().mockReturnValue(probe.promise);
      const controller = createFfmpegPathController({
        getSettings: () => settings,
        saveSettings: vi.fn().mockResolvedValue(saved),
        startProbe,
        openDialog: vi.fn().mockResolvedValue("/opt/ffmpeg/bin/ffmpeg"),
      });

      const pending = controller.choose("file");

      // Flush microtasks until startProbe has actually been invoked. The path assignment
      // happens synchronously right before that call, so this is a deterministic checkpoint
      // regardless of exactly how many microtask turns openDialog/saveSettings consume.
      for (let i = 0; i < 20 && startProbe.mock.calls.length === 0; i++) {
        await Promise.resolve();
      }
      expect(startProbe).toHaveBeenCalledTimes(1);

      const view = controller.getView();
      expect(view.path).toBe("/opt/ffmpeg/bin/ffmpeg");
      expect(view.pending).toBe(true);

      probe.resolve(undefined);
      await pending;
    });
  });

  // The settings store publishes a document BEFORE its disk write, and the section forwards
  // every published document to syncFromSettings. Without a guard, the view showed the new
  // path next to the check result for the old one for the whole write.
  describe("the shown path stays fixed until the probe of the new path starts", () => {
    /**
     * A fake settings store that publishes like the real one: the save publishes the new
     * document through `syncFromSettings` at once, then the write resolves. A failed write
     * publishes the last confirmed document again, as the store's rollback does.
     */
    function createPublishingStore(initial: Settings, outcome: "saved" | "failed") {
      let current = initial;
      const write = createDeferred<void>();
      let controller: FfmpegPathController | null = null;
      const saveSettings = vi.fn(async (next: Settings): Promise<Settings | null> => {
        current = next;
        controller?.syncFromSettings(next);
        await write.promise;
        if (outcome === "failed") {
          current = initial;
          controller?.syncFromSettings(initial);
          return null;
        }
        return next;
      });
      return {
        getSettings: () => current,
        saveSettings,
        finishWrite: () => {
          write.resolve();
        },
        attach: (target: FfmpegPathController) => {
          controller = target;
        },
      };
    }

    /** Records each emitted path and each probe start, in order. */
    function createRecorder() {
      const events: string[] = [];
      return {
        events,
        onChange: (view: FfmpegPathView) => {
          events.push(`path:${view.path ?? "none"}`);
        },
        startProbe: vi.fn(() => {
          events.push("probe");
          return Promise.resolve(null);
        }),
      };
    }

    async function flushUntil(condition: () => boolean): Promise<void> {
      for (let i = 0; i < 50 && !condition(); i++) {
        await Promise.resolve();
      }
    }

    it("never emits the chosen path before the probe starts", async () => {
      const store = createPublishingStore(
        createSettings({ ffmpegPath: "/a" }),
        "saved",
      );
      const recorder = createRecorder();
      const controller = createFfmpegPathController({
        getSettings: store.getSettings,
        saveSettings: store.saveSettings,
        startProbe: recorder.startProbe,
        openDialog: vi.fn().mockResolvedValue("/b"),
        onChange: recorder.onChange,
      });
      store.attach(controller);
      controller.syncFromSettings(store.getSettings());

      const choosing = controller.choose("directory");
      await flushUntil(() => store.saveSettings.mock.calls.length > 0);

      // The store already holds /b, and the disk write is still running.
      expect(store.getSettings().ffmpegPath).toBe("/b");
      expect(controller.getView().path).toBe("/a");
      expect(recorder.events).not.toContain("path:/b");

      store.finishWrite();
      await choosing;

      const firstNewPath = recorder.events.indexOf("path:/b");
      expect(firstNewPath).toBeGreaterThan(recorder.events.indexOf("probe"));
      expect(recorder.events.indexOf("probe")).toBeGreaterThanOrEqual(0);
      expect(controller.getView().path).toBe("/b");
    });

    it("never emits the chosen path when the save fails, and ends on the rolled-back path", async () => {
      const store = createPublishingStore(
        createSettings({ ffmpegPath: "/a" }),
        "failed",
      );
      const recorder = createRecorder();
      const controller = createFfmpegPathController({
        getSettings: store.getSettings,
        saveSettings: store.saveSettings,
        startProbe: recorder.startProbe,
        openDialog: vi.fn().mockResolvedValue("/b"),
        onChange: recorder.onChange,
      });
      store.attach(controller);
      controller.syncFromSettings(store.getSettings());

      const choosing = controller.choose("file");
      await flushUntil(() => store.saveSettings.mock.calls.length > 0);
      store.finishWrite();

      expect(await choosing).toBe(false);
      expect(recorder.events).not.toContain("path:/b");
      expect(recorder.startProbe).not.toHaveBeenCalled();
      expect(controller.getView().path).toBe("/a");
    });

    it("never emits the cleared path before the probe starts", async () => {
      const store = createPublishingStore(
        createSettings({ ffmpegPath: "/a" }),
        "saved",
      );
      const recorder = createRecorder();
      const controller = createFfmpegPathController({
        getSettings: store.getSettings,
        saveSettings: store.saveSettings,
        startProbe: recorder.startProbe,
        onChange: recorder.onChange,
      });
      store.attach(controller);
      controller.syncFromSettings(store.getSettings());
      recorder.events.length = 0;

      const clearing = controller.clear();
      await flushUntil(() => store.saveSettings.mock.calls.length > 0);
      expect(recorder.events).not.toContain("path:none");

      store.finishWrite();
      await clearing;

      expect(recorder.events.indexOf("path:none")).toBeGreaterThan(
        recorder.events.indexOf("probe"),
      );
      expect(controller.getView().path).toBeNull();
    });

    it("never emits the cleared path when the save fails", async () => {
      const store = createPublishingStore(
        createSettings({ ffmpegPath: "/a" }),
        "failed",
      );
      const recorder = createRecorder();
      const controller = createFfmpegPathController({
        getSettings: store.getSettings,
        saveSettings: store.saveSettings,
        startProbe: recorder.startProbe,
        onChange: recorder.onChange,
      });
      store.attach(controller);
      controller.syncFromSettings(store.getSettings());

      const clearing = controller.clear();
      await flushUntil(() => store.saveSettings.mock.calls.length > 0);
      store.finishWrite();

      expect(await clearing).toBe(false);
      expect(recorder.events).not.toContain("path:none");
      expect(controller.getView().path).toBe("/a");
    });

    it("reads the settings again when a check ends, so a document published meanwhile is not lost", async () => {
      let settings = createSettings({ ffmpegPath: "/a" });
      const probe = createDeferred<unknown>();
      const onChange = vi.fn();
      const controller = createFfmpegPathController({
        getSettings: () => settings,
        startProbe: vi.fn().mockReturnValue(probe.promise),
        onChange,
      });
      controller.syncFromSettings(settings);

      const checking = controller.reprobe();
      // Another save published a new document while the check runs.
      settings = createSettings({ ffmpegPath: "/other" });
      controller.syncFromSettings(settings);
      expect(controller.getView().path).toBe("/a");

      probe.resolve(null);
      await checking;

      expect(controller.getView().path).toBe("/other");
      expect(onChange).toHaveBeenLastCalledWith({
        path: "/other",
        pending: false,
        ready: true,
      });
    });

    it("reads the settings again when the file picker rejects after a save published a new document", async () => {
      let settings = createSettings({ ffmpegPath: "/a" });
      const dialog = createDeferred<string | null>();
      const onChange = vi.fn();
      const controller = createFfmpegPathController({
        getSettings: () => settings,
        saveSettings: vi.fn(),
        startProbe: vi.fn(),
        openDialog: vi.fn().mockReturnValue(dialog.promise),
        onChange,
      });
      controller.syncFromSettings(settings);

      const choosing = controller.choose("file");
      // Another save published a new document while the file picker is open.
      settings = createSettings({ ffmpegPath: "/published" });
      controller.syncFromSettings(settings);
      expect(controller.getView().path).toBe("/a");

      dialog.reject(new Error("dialog failed"));
      await expect(choosing).rejects.toThrow("dialog failed");

      expect(controller.getView()).toEqual({
        path: "/published",
        pending: false,
        ready: true,
      });
      expect(onChange).toHaveBeenLastCalledWith({
        path: "/published",
        pending: false,
        ready: true,
      });
    });

    it("still follows the settings while no operation runs", () => {
      const onChange = vi.fn();
      const controller = createFfmpegPathController({
        getSettings: () => createSettings(),
        onChange,
      });

      controller.syncFromSettings(createSettings({ ffmpegPath: "/x" }));

      expect(onChange).toHaveBeenLastCalledWith({
        path: "/x",
        pending: false,
        ready: true,
      });
    });
  });

  // FIX 3 -- pendingCount reported the in-flight state but did not gate it. Two choose() (or
  // choose()/clear()) calls in flight would open two native dialogs and issue two whole-document
  // writes, each racing from its own snapshot.
  describe("FIX 3: refuses a second concurrent choose or clear", () => {
    it("choose() returns false immediately, opening no second dialog, while a choose() is in flight", async () => {
      const settings = createSettings();
      const dialog = createDeferred<string | null>();
      const openDialog = vi.fn().mockReturnValue(dialog.promise);
      const saveSettings = vi.fn();
      const controller = createFfmpegPathController({
        getSettings: () => settings,
        saveSettings,
        startProbe: vi.fn(),
        openDialog,
      });

      const first = controller.choose("file");
      const second = await controller.choose("file");

      expect(second).toBe(false);
      expect(openDialog).toHaveBeenCalledTimes(1);

      dialog.resolve(null);
      await first;
      expect(saveSettings).not.toHaveBeenCalled();
    });

    it("clear() returns false immediately, performing no save, while a choose() is in flight", async () => {
      const settings = createSettings({ ffmpegPath: "/usr/bin/ffmpeg" });
      const dialog = createDeferred<string | null>();
      const saveSettings = vi.fn();
      const controller = createFfmpegPathController({
        getSettings: () => settings,
        saveSettings,
        startProbe: vi.fn(),
        openDialog: vi.fn().mockReturnValue(dialog.promise),
      });

      const choosing = controller.choose("file");
      const clearResult = await controller.clear();

      expect(clearResult).toBe(false);
      expect(saveSettings).not.toHaveBeenCalled();

      dialog.resolve(null);
      await choosing;
    });

    it("choose() returns false immediately, opening no dialog, while a clear() is in flight", async () => {
      const settings = createSettings({ ffmpegPath: "/usr/bin/ffmpeg" });
      const saveDeferred = createDeferred<Settings | null>();
      const openDialog = vi.fn();
      const controller = createFfmpegPathController({
        getSettings: () => settings,
        saveSettings: vi.fn().mockReturnValue(saveDeferred.promise),
        startProbe: vi.fn(),
        openDialog,
      });

      const clearing = controller.clear();
      const chooseResult = await controller.choose("file");

      expect(chooseResult).toBe(false);
      expect(openDialog).not.toHaveBeenCalled();

      saveDeferred.resolve(createSettings());
      await clearing;
    });
  });

  // reprobe() re-runs the capability probe for the SAME configuration, so it must always force
  // past the cache: the cache key cannot see a machine that changed under an unchanged binary.
  describe("reprobe()", () => {
    it("calls startProbe with force === true and writes nothing", async () => {
      const settings = createSettings({ ffmpegPath: "/usr/bin/ffmpeg" });
      const startProbe = vi.fn().mockResolvedValue(undefined);
      const saveSettings = vi.fn();
      const openDialog = vi.fn();
      const controller = createFfmpegPathController({
        getSettings: () => settings,
        saveSettings,
        startProbe,
        openDialog,
      });

      const result = await controller.reprobe();

      expect(result).toBe(true);
      expect(startProbe).toHaveBeenCalledTimes(1);
      expect(startProbe).toHaveBeenCalledWith(true);
      expect(saveSettings).not.toHaveBeenCalled();
      expect(openDialog).not.toHaveBeenCalled();
    });

    it("returns false, starting no probe, when there is no settings document yet", async () => {
      const startProbe = vi.fn();
      const controller = createFfmpegPathController({
        getSettings: () => null,
        saveSettings: vi.fn(),
        startProbe,
        openDialog: vi.fn(),
      });

      expect(await controller.reprobe()).toBe(false);
      expect(startProbe).not.toHaveBeenCalled();
    });

    it("returns false, starting no second probe, while a clear() is in flight", async () => {
      const settings = createSettings({ ffmpegPath: "/usr/bin/ffmpeg" });
      const saveDeferred = createDeferred<Settings | null>();
      const startProbe = vi.fn().mockResolvedValue(undefined);
      const controller = createFfmpegPathController({
        getSettings: () => settings,
        saveSettings: vi.fn().mockReturnValue(saveDeferred.promise),
        startProbe,
        openDialog: vi.fn(),
      });

      const clearing = controller.clear();
      const result = await controller.reprobe();

      expect(result).toBe(false);
      expect(startProbe).not.toHaveBeenCalled();

      saveDeferred.resolve(createSettings());
      await clearing;
    });

    it("refuses a second reprobe while the first is still running", async () => {
      const settings = createSettings({ ffmpegPath: "/usr/bin/ffmpeg" });
      const probe = createDeferred<undefined>();
      const startProbe = vi.fn().mockReturnValue(probe.promise);
      const controller = createFfmpegPathController({
        getSettings: () => settings,
        saveSettings: vi.fn(),
        startProbe,
        openDialog: vi.fn(),
      });

      const first = controller.reprobe();
      const second = await controller.reprobe();

      expect(second).toBe(false);
      expect(startProbe).toHaveBeenCalledTimes(1);

      probe.resolve(undefined);
      expect(await first).toBe(true);
    });

    it("reports pending for the duration of the probe and clears it afterwards", async () => {
      const settings = createSettings({ ffmpegPath: "/usr/bin/ffmpeg" });
      const probe = createDeferred<undefined>();
      const views: boolean[] = [];
      const controller = createFfmpegPathController({
        getSettings: () => settings,
        saveSettings: vi.fn(),
        startProbe: vi.fn().mockReturnValue(probe.promise),
        openDialog: vi.fn(),
        onChange: (view) => views.push(view.pending),
      });

      const running = controller.reprobe();

      expect(controller.getView().pending).toBe(true);

      probe.resolve(undefined);
      await running;

      expect(controller.getView().pending).toBe(false);
      expect(views).toStrictEqual([true, false]);
    });

    // `startProbe` is the only collaborator reprobe() awaits, and the production one catches
    // everything and resolves, so this drives the `finally` the same way the choose() case above
    // does: a stuck `pending` would disable all four buttons for the rest of the session.
    it("releases pending back to false when startProbe rejects", async () => {
      const settings = createSettings({ ffmpegPath: "/usr/bin/ffmpeg" });
      const probe = createDeferred<undefined>();
      const controller = createFfmpegPathController({
        getSettings: () => settings,
        saveSettings: vi.fn(),
        startProbe: vi.fn().mockReturnValue(probe.promise),
        openDialog: vi.fn(),
      });

      const promise = controller.reprobe();
      expect(controller.getView().pending).toBe(true);

      probe.reject(new Error("boom"));

      await expect(promise).rejects.toThrow("boom");
      expect(controller.getView().pending).toBe(false);
    });
  });

  // RULE 3 -- clearing means the key is ABSENT: not an empty string, not null. Rust rejects a
  // blank path with InvalidFfmpegPath, so writing "" would make the setting impossible to clear.
  describe("RULE 3: clear() produces a document with no ffmpegPath key", () => {
    it("writes a document with the ffmpegPath key entirely absent", async () => {
      const settings = createSettings({
        ffmpegPath: "/usr/bin/ffmpeg",
        presets: [],
        activePresetId: "p1",
      });
      const saveSettings = vi
        .fn()
        .mockImplementation((next: Settings) => Promise.resolve(next));
      const controller = createFfmpegPathController({
        getSettings: () => settings,
        saveSettings,
        startProbe: vi.fn().mockResolvedValue(undefined),
      });

      const result = await controller.clear();

      expect(result).toBe(true);
      const sent = saveSettings.mock.calls[0]?.[0] as Settings;
      expect("ffmpegPath" in sent).toBe(false);
      expect(sent).toStrictEqual({
        schemaVersion: 5,
        revision: TEST_REVISION,
        presets: [],
        activePresetId: "p1",
      });
    });

    it("succeeds when the document already has no configured path", async () => {
      const settings = createSettings();
      const saveSettings = vi
        .fn()
        .mockImplementation((next: Settings) => Promise.resolve(next));
      const controller = createFfmpegPathController({
        getSettings: () => settings,
        saveSettings,
        startProbe: vi.fn().mockResolvedValue(undefined),
      });

      const result = await controller.clear();

      expect(result).toBe(true);
      expect(saveSettings).toHaveBeenCalledTimes(1);
      const sent = saveSettings.mock.calls[0]?.[0] as Settings;
      expect("ffmpegPath" in sent).toBe(false);
      expect(sent).toStrictEqual({
        schemaVersion: 5,
        revision: TEST_REVISION,
        presets: [],
      });
    });
  });

  // `revision` is the ADR 013 compare-and-swap token. `buildNextSettings` used to rebuild the
  // document field by field, which DROPPED it: `isSettings` in the store would then refuse the
  // document before the IPC ever ran, so setting or clearing an ffmpeg path would silently
  // stop working. These pin the token onto the document the controller actually sends.
  describe("revision", () => {
    it("carries revision through a choose() path change", async () => {
      const settings = createSettings({ revision: 41 });
      const saveSettings = vi
        .fn()
        .mockImplementation((next: Settings) => Promise.resolve(next));
      const controller = createFfmpegPathController({
        getSettings: () => settings,
        saveSettings,
        startProbe: vi.fn().mockResolvedValue(undefined),
        openDialog: vi.fn().mockResolvedValue("/opt/ffmpeg/bin/ffmpeg"),
      });

      expect(await controller.choose("file")).toBe(true);
      const sent = saveSettings.mock.calls[0]?.[0] as Settings;
      expect(sent.revision).toBe(41);
    });

    it("carries revision through a clear()", async () => {
      const settings = createSettings({ ffmpegPath: "/usr/bin/ffmpeg", revision: 41 });
      const saveSettings = vi
        .fn()
        .mockImplementation((next: Settings) => Promise.resolve(next));
      const controller = createFfmpegPathController({
        getSettings: () => settings,
        saveSettings,
        startProbe: vi.fn().mockResolvedValue(undefined),
      });

      expect(await controller.clear()).toBe(true);
      const sent = saveSettings.mock.calls[0]?.[0] as Settings;
      expect(sent.revision).toBe(41);
    });

    it("keeps revision 0, the value a pre-revision document loads as", async () => {
      // 0 must ride along as 0, not be treated as missing and replaced by a fresh counter:
      // Rust compares the value it was sent, so inventing one would fail the save.
      const settings = createSettings({ revision: 0 });
      const saveSettings = vi
        .fn()
        .mockImplementation((next: Settings) => Promise.resolve(next));
      const controller = createFfmpegPathController({
        getSettings: () => settings,
        saveSettings,
        startProbe: vi.fn().mockResolvedValue(undefined),
        openDialog: vi.fn().mockResolvedValue("/opt/ffmpeg/bin/ffmpeg"),
      });

      expect(await controller.choose("file")).toBe(true);
      const sent = saveSettings.mock.calls[0]?.[0] as Settings;
      expect(sent.revision).toBe(0);
      expect("revision" in sent).toBe(true);
    });
  });

  // RULE 4 -- cancel changes nothing: no save, no probe, and choose() returns false.
  describe("RULE 4: cancel performs no save and no probe", () => {
    it("returns false and performs no IPC when the dialog resolves null", async () => {
      const settings = createSettings();
      const saveSettings = vi.fn();
      const startProbe = vi.fn();
      const controller = createFfmpegPathController({
        getSettings: () => settings,
        saveSettings,
        startProbe,
        openDialog: vi.fn().mockResolvedValue(null),
      });

      const result = await controller.choose("file");

      expect(result).toBe(false);
      expect(saveSettings).not.toHaveBeenCalled();
      expect(startProbe).not.toHaveBeenCalled();
    });
  });

  describe("choose() ordering and mode passthrough", () => {
    it("saves then probes, in that order", async () => {
      const settings = createSettings();
      const saved = createSettings({ ffmpegPath: "/opt/ffmpeg/bin/ffmpeg" });
      const callOrder: string[] = [];
      const saveSettings = vi.fn().mockImplementation(() => {
        callOrder.push("save");
        return Promise.resolve(saved);
      });
      const startProbe = vi.fn().mockImplementation(() => {
        callOrder.push("probe");
        return Promise.resolve(undefined);
      });
      const controller = createFfmpegPathController({
        getSettings: () => settings,
        saveSettings,
        startProbe,
        openDialog: vi.fn().mockResolvedValue("/opt/ffmpeg/bin/ffmpeg"),
      });

      const result = await controller.choose("directory");

      expect(result).toBe(true);
      // Probing before the write would race the file: the save must be recorded first.
      expect(callOrder).toEqual(["save", "probe"]);
    });

    it("passes mode: 'file' through to the dialog with no filters option", async () => {
      const settings = createSettings();
      const openDialog = vi
        .fn<(options: OpenFfmpegPathDialogOptions) => Promise<string | null>>()
        .mockResolvedValue("/usr/bin/ffmpeg");
      const controller = createFfmpegPathController({
        getSettings: () => settings,
        saveSettings: vi
          .fn()
          .mockResolvedValue(createSettings({ ffmpegPath: "/usr/bin/ffmpeg" })),
        startProbe: vi.fn().mockResolvedValue(undefined),
        openDialog,
      });

      await controller.choose("file");

      expect(openDialog).toHaveBeenCalledTimes(1);
      const passed = openDialog.mock.calls[0]?.[0];
      expect(passed).toEqual({ mode: "file" });
      expect(passed).not.toHaveProperty("filters");
    });

    it("passes mode: 'directory' through to the dialog", async () => {
      const settings = createSettings();
      const openDialog = vi.fn().mockResolvedValue(null);
      const controller = createFfmpegPathController({
        getSettings: () => settings,
        saveSettings: vi.fn(),
        startProbe: vi.fn(),
        openDialog,
      });

      await controller.choose("directory");

      expect(openDialog).toHaveBeenCalledWith({ mode: "directory" });
    });
  });

  describe("failed save", () => {
    it("returns false and starts no probe when saveSettings resolves null", async () => {
      const settings = createSettings();
      const saveSettings = vi.fn().mockResolvedValue(null);
      const startProbe = vi.fn();
      const controller = createFfmpegPathController({
        getSettings: () => settings,
        saveSettings,
        startProbe,
        openDialog: vi.fn().mockResolvedValue("/opt/ffmpeg/bin/ffmpeg"),
      });

      const result = await controller.choose("directory");

      expect(result).toBe(false);
      expect(saveSettings).toHaveBeenCalledTimes(1);
      expect(startProbe).not.toHaveBeenCalled();
    });

    it("leaves the displayed path untouched on a failed clear()", async () => {
      const settings = createSettings({ ffmpegPath: "/usr/bin/ffmpeg" });
      const saveSettings = vi.fn().mockResolvedValue(null);
      const startProbe = vi.fn();
      const onChange = vi.fn();
      const controller = createFfmpegPathController({
        getSettings: () => settings,
        saveSettings,
        startProbe,
        onChange,
      });

      controller.syncFromSettings(settings);
      const result = await controller.clear();

      expect(result).toBe(false);
      expect(startProbe).not.toHaveBeenCalled();
      expect(controller.getView().path).toBe("/usr/bin/ffmpeg");
    });
  });

  describe("getSettings returning null", () => {
    it("makes choose() and clear() safe no-ops returning false", async () => {
      const saveSettings = vi.fn();
      const startProbe = vi.fn();
      const openDialog = vi.fn();
      const controller = createFfmpegPathController({
        getSettings: () => null,
        saveSettings,
        startProbe,
        openDialog,
      });

      await expect(controller.choose("file")).resolves.toBe(false);
      await expect(controller.clear()).resolves.toBe(false);

      expect(saveSettings).not.toHaveBeenCalled();
      expect(startProbe).not.toHaveBeenCalled();
      expect(openDialog).not.toHaveBeenCalled();
    });
  });

  // `ready` reports whether the controller currently has a settings document to work from.
  // It must track `getSettingsFn()`, not merely `path`: a failed load leaves `path === null`
  // AND `ready === false`, while a loaded document with no configured ffmpeg path leaves
  // `path === null` but `ready === true`. A view uses `ready` to decide whether to disable the
  // choose/clear buttons instead of letting every click become a silent no-op.
  describe("ready", () => {
    it("is false before any document is synced, and true after syncFromSettings delivers one", () => {
      let currentSettings: Settings | null = null;
      const onChange = vi.fn();
      const controller = createFfmpegPathController({
        getSettings: () => currentSettings,
        onChange,
      });

      expect(controller.getView().ready).toBe(false);

      currentSettings = createSettings();
      controller.syncFromSettings(currentSettings);

      expect(controller.getView().ready).toBe(true);
      expect(onChange).toHaveBeenCalledWith(expect.objectContaining({ ready: true }));
    });

    it("syncFromSettings(null) sets ready back to false and emits", () => {
      let currentSettings: Settings | null = createSettings();
      const onChange = vi.fn();
      const controller = createFfmpegPathController({
        getSettings: () => currentSettings,
        onChange,
      });

      controller.syncFromSettings(currentSettings);
      expect(controller.getView().ready).toBe(true);
      onChange.mockClear();

      currentSettings = null;
      controller.syncFromSettings(null);

      expect(controller.getView().ready).toBe(false);
      expect(onChange).toHaveBeenCalledWith(expect.objectContaining({ ready: false }));
    });

    it("with no document, choose() and clear() still return false and perform no IPC, and ready is false", async () => {
      const saveSettings = vi.fn();
      const startProbe = vi.fn();
      const openDialog = vi.fn();
      const controller = createFfmpegPathController({
        getSettings: () => null,
        saveSettings,
        startProbe,
        openDialog,
      });

      expect(controller.getView().ready).toBe(false);

      await expect(controller.choose("file")).resolves.toBe(false);
      await expect(controller.clear()).resolves.toBe(false);

      expect(saveSettings).not.toHaveBeenCalled();
      expect(startProbe).not.toHaveBeenCalled();
      expect(openDialog).not.toHaveBeenCalled();
      // A view could have used `ready` to disable the control before either call was made.
      expect(controller.getView().ready).toBe(false);
    });
  });

  describe("syncFromSettings", () => {
    it("updates the view path from the given document", () => {
      const onChange = vi.fn();
      const controller = createFfmpegPathController({ onChange });

      controller.syncFromSettings(createSettings({ ffmpegPath: "/usr/bin/ffmpeg" }));

      expect(controller.getView().path).toBe("/usr/bin/ffmpeg");
      expect(onChange).toHaveBeenCalledWith(
        expect.objectContaining({ path: "/usr/bin/ffmpeg" }),
      );
    });

    it("yields path: null for a null document", () => {
      const controller = createFfmpegPathController();

      controller.syncFromSettings(createSettings({ ffmpegPath: "/usr/bin/ffmpeg" }));
      expect(controller.getView().path).toBe("/usr/bin/ffmpeg");

      controller.syncFromSettings(null);
      expect(controller.getView().path).toBeNull();
    });
  });

  describe("pending flag", () => {
    it("is true synchronously once choose() starts and false once it settles", async () => {
      const settings = createSettings();
      const deferred = createDeferred<Settings | null>();
      const controller = createFfmpegPathController({
        getSettings: () => settings,
        saveSettings: vi.fn().mockReturnValue(deferred.promise),
        startProbe: vi.fn().mockResolvedValue(undefined),
        openDialog: vi.fn().mockResolvedValue("/usr/bin/ffmpeg"),
      });

      expect(controller.getView().pending).toBe(false);
      const promise = controller.choose("file");

      // pendingCount is incremented synchronously, before the first await.
      expect(controller.getView().pending).toBe(true);

      deferred.resolve(createSettings({ ffmpegPath: "/usr/bin/ffmpeg" }));
      await promise;

      expect(controller.getView().pending).toBe(false);
    });

    // FIX 5 (property 2) -- pendingCount-- is correctly in a `finally`, but nothing previously
    // drove a rejecting injected function through it. `createDeferred`'s `reject` handle exists
    // for exactly this and was unused.
    it("releases pending back to false when saveSettings rejects", async () => {
      const settings = createSettings();
      const deferred = createDeferred<Settings | null>();
      const controller = createFfmpegPathController({
        getSettings: () => settings,
        saveSettings: vi.fn().mockReturnValue(deferred.promise),
        startProbe: vi.fn().mockResolvedValue(undefined),
        openDialog: vi.fn().mockResolvedValue("/usr/bin/ffmpeg"),
      });

      const promise = controller.choose("file");
      expect(controller.getView().pending).toBe(true);

      deferred.reject(new Error("boom"));

      await expect(promise).rejects.toThrow("boom");
      expect(controller.getView().pending).toBe(false);
    });
  });

  describe("lifecycle", () => {
    it("emits no onChange while deactivated; the divergence is emitted on activate()", () => {
      const onChange = vi.fn();
      const controller = createFfmpegPathController({ onChange });

      controller.deactivate();
      controller.syncFromSettings(createSettings({ ffmpegPath: "/usr/bin/ffmpeg" }));
      expect(onChange).not.toHaveBeenCalled();

      controller.activate();
      expect(onChange).toHaveBeenCalledTimes(1);
      expect(onChange).toHaveBeenCalledWith(
        expect.objectContaining({ path: "/usr/bin/ffmpeg" }),
      );
    });

    it("activate() twice in a row is safe (React StrictMode double-mount)", () => {
      const onChange = vi.fn();
      const controller = createFfmpegPathController({ onChange });

      expect(() => {
        controller.activate();
        controller.activate();
      }).not.toThrow();
      expect(onChange).not.toHaveBeenCalled();
    });

    it("dispose() suppresses onChange like deactivate()", () => {
      const onChange = vi.fn();
      const controller = createFfmpegPathController({ onChange });

      controller.dispose();
      controller.syncFromSettings(createSettings({ ffmpegPath: "/usr/bin/ffmpeg" }));
      expect(onChange).not.toHaveBeenCalled();

      controller.activate();
      expect(onChange).toHaveBeenCalledTimes(1);
    });

    // FIX 4 -- needsNotify used to be set by ANY notify() while deactivated, including a
    // syncFromSettings that produced an identical path, so activate() fired a spurious
    // onChange. It must fire only on real divergence, following LanguageMenuController's
    // lastNotifiedPreference idiom.
    it("FIX 4: does not emit onChange on activate() when the path did not actually change while deactivated", () => {
      const onChange = vi.fn();
      const controller = createFfmpegPathController({ onChange });

      // Establish a confirmed, already-notified path while active.
      controller.syncFromSettings(createSettings({ ffmpegPath: "/usr/bin/ffmpeg" }));
      expect(onChange).toHaveBeenCalledTimes(1);
      onChange.mockClear();

      controller.deactivate();
      // Same path as before: nothing actually diverged.
      controller.syncFromSettings(createSettings({ ffmpegPath: "/usr/bin/ffmpeg" }));
      controller.activate();

      expect(onChange).not.toHaveBeenCalled();
    });

    it("FIX 4: still emits onChange on activate() when the path genuinely changed while deactivated", () => {
      const onChange = vi.fn();
      const controller = createFfmpegPathController({ onChange });

      controller.syncFromSettings(createSettings({ ffmpegPath: "/usr/bin/ffmpeg" }));
      onChange.mockClear();

      controller.deactivate();
      controller.syncFromSettings(
        createSettings({ ffmpegPath: "/opt/ffmpeg/bin/ffmpeg" }),
      );
      controller.activate();

      expect(onChange).toHaveBeenCalledTimes(1);
      expect(onChange).toHaveBeenCalledWith(
        expect.objectContaining({ path: "/opt/ffmpeg/bin/ffmpeg" }),
      );
    });
  });

  // FIX 5 (property 1) -- rewriting the production defaults to capture
  // `settingsStore.getState().settings` once at construction leaves every OTHER test in this
  // file green, because every other test injects its own `getSettings`. Only exercising the
  // real, uninjected default catches that regression.
  describe("FIX 5: call-time default resolution of getSettings", () => {
    afterEach(() => {
      settingsStore.getState().reset();
    });

    it("reads settingsStore.getState().settings fresh on each call, not a value captured at construction", async () => {
      settingsStore.getState().reset();

      // No `getSettings` override here: the controller must fall through to the PRODUCTION
      // default. The other collaborators are still injected so no real IPC runs.
      const controller = createFfmpegPathController({
        saveSettings: vi
          .fn()
          .mockImplementation((next: Settings) => Promise.resolve(next)),
        startProbe: vi.fn().mockResolvedValue(undefined),
        openDialog: vi.fn().mockResolvedValue("/usr/bin/ffmpeg"),
      });

      // At construction time the store has no settings document yet.
      expect(await controller.choose("file")).toBe(false);

      // The document loads into the store AFTER construction. A default captured once at
      // construction time (`const settings = settingsStore.getState().settings`) would never
      // observe this; only a closure re-reading the store on each call does.
      settingsStore.setState({ settings: createSettings() });

      expect(await controller.choose("file")).toBe(true);
    });
  });
});
