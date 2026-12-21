import { describe, expect, it, vi } from "vitest";
import { createSettingsStore, settingsStore, useSettingsStore } from "./store";
import {
  SettingsError,
  type LoadSettingsResult,
  type Preset,
  type Settings,
} from "./types";

function createValidPreset(overrides: Partial<Preset> = {}): Preset {
  return {
    id: "default-h264-mp4",
    name: "H.264 MP4",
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

function createValidSettings(overrides: Partial<Settings> = {}): Settings {
  return {
    schemaVersion: 5,
    revision: 0,
    ffmpegPath: undefined,
    presets: [createValidPreset()],
    activePresetId: "default-h264-mp4",
    ...overrides,
  };
}

function createValidLoadResult(
  overrides: Partial<LoadSettingsResult> = {},
): LoadSettingsResult {
  return {
    settings: createValidSettings(),
    seeded: false,
    ...overrides,
  };
}

describe("Settings Store", () => {
  describe("Initial State", () => {
    it("starts with idle status, null settings, seeded false, and null error", () => {
      const store = createSettingsStore();
      const state = store.getState();

      expect(state.status).toBe("idle");
      expect(state.settings).toBeNull();
      expect(state.seeded).toBe(false);
      expect(state.error).toBeNull();
    });

    it("respects optional initial state parameters", () => {
      const initialSettings = createValidSettings({ activePresetId: "custom-id" });
      const store = createSettingsStore(
        {},
        {
          status: "ready",
          settings: initialSettings,
          seeded: true,
        },
      );
      const state = store.getState();

      expect(state.status).toBe("ready");
      expect(state.settings).toEqual(initialSettings);
      expect(state.seeded).toBe(true);
      expect(state.error).toBeNull();
    });
  });

  describe("Required Behavior Tests", () => {
    it("1. ORDERING: save(A) then save(B) with A resolving last leaves store holding B and receives A before B", async () => {
      const docA = createValidSettings({ activePresetId: "preset-A" });
      const docB = createValidSettings({ activePresetId: "preset-B" });

      let aResolved = false;
      let bReceivedBeforeAResolved = false;
      const calls: Settings[] = [];

      const saveSettingsMock = vi.fn(async (settings: Settings) => {
        calls.push(settings);
        if (settings.activePresetId === "preset-A") {
          await new Promise((resolve) => setTimeout(resolve, 30));
          aResolved = true;
          return settings;
        }
        if (!aResolved) {
          bReceivedBeforeAResolved = true;
        }
        await new Promise((resolve) => setTimeout(resolve, 5));
        return settings;
      });

      const store = createSettingsStore({ saveSettings: saveSettingsMock });

      const p1 = store.getState().saveSettings(docA);
      const p2 = store.getState().saveSettings(docB);

      await Promise.all([p1, p2]);

      expect(calls).toEqual([docA, docB]);
      expect(bReceivedBeforeAResolved).toBe(false);
      expect(saveSettingsMock).toHaveBeenNthCalledWith(1, docA);
      expect(saveSettingsMock).toHaveBeenNthCalledWith(2, docB);
      expect(store.getState().settings).toEqual(docB);
      expect(store.getState().status).toBe("ready");
      expect(store.getState().error).toBeNull();
    });

    it("2. A rejected save restores the previously confirmed document and sets error", async () => {
      const confirmedDoc = createValidSettings({ activePresetId: "confirmed-doc" });
      const badDoc = createValidSettings({ activePresetId: "bad-doc" });

      const store = createSettingsStore(
        {
          saveSettings: vi
            .fn()
            .mockRejectedValue(
              new SettingsError({ code: "writeFailed", detail: "Disk write error" }),
            ),
        },
        {
          status: "ready",
          settings: confirmedDoc,
        },
      );

      const result = await store.getState().saveSettings(badDoc);

      expect(result).toBeNull();
      expect(store.getState().settings).toEqual(confirmedDoc);
      expect(store.getState().status).toBe("error");
      expect(store.getState().error).toBeInstanceOf(SettingsError);
      expect(store.getState().error?.code).toBe("writeFailed");
      expect(store.getState().error?.detail).toBe("Disk write error");
    });

    it("3. A rejected save that has ALREADY been superseded restores nothing and does not overwrite successor state", async () => {
      const initialDoc = createValidSettings({ activePresetId: "initial-doc" });
      const docA = createValidSettings({ activePresetId: "superseded-fail" });
      const docB = createValidSettings({ activePresetId: "successor-success" });

      let rejectA!: (err: unknown) => void;
      const promiseA = new Promise<Settings>((_, rej) => {
        rejectA = rej;
      });

      const saveSettingsMock = vi.fn((settings: Settings) => {
        if (settings.activePresetId === "superseded-fail") {
          return promiseA;
        }
        return Promise.resolve(settings);
      });

      const store = createSettingsStore(
        { saveSettings: saveSettingsMock },
        { status: "ready", settings: initialDoc },
      );

      const pA = store.getState().saveSettings(docA);
      expect(store.getState().settings).toEqual(docA);
      expect(store.getState().status).toBe("saving");

      const pB = store.getState().saveSettings(docB);
      expect(store.getState().settings).toEqual(docB);
      expect(store.getState().status).toBe("saving");

      rejectA(new SettingsError({ code: "writeFailed", detail: "A failed" }));
      await pA;

      expect(store.getState().settings).toEqual(docB);
      expect(store.getState().status).toBe("saving");
      expect(store.getState().error).toBeNull();

      await pB;
      expect(store.getState().settings).toEqual(docB);
      expect(store.getState().status).toBe("ready");
      expect(store.getState().error).toBeNull();
    });

    it("4. The store adopts the document the command RETURNED, not the one it sent", async () => {
      const sentDoc = createValidSettings({
        ffmpegPath: undefined,
        activePresetId: "default-h264-mp4",
      });
      const returnedDoc = createValidSettings({
        ffmpegPath: "/opt/homebrew/bin/ffmpeg",
        activePresetId: "default-h264-mp4",
      });

      const store = createSettingsStore({
        saveSettings: vi.fn().mockResolvedValue(returnedDoc),
      });

      const result = await store.getState().saveSettings(sentDoc);

      expect(result).toEqual(returnedDoc);
      expect(store.getState().settings).toEqual(returnedDoc);
      expect(store.getState().settings?.ffmpegPath).toBe("/opt/homebrew/bin/ffmpeg");
      expect(store.getState().status).toBe("ready");
      expect(store.getState().error).toBeNull();
    });

    it("4a. The bumped revision propagates from each command's return value", async () => {
      // The store needs no revision handling of its own: it already assigns
      // `lastConfirmedSettings` and published state from each command's return value, and
      // Rust bumps `revision` in exactly that value (ADR 013). This pins that, because a
      // store that republished the document it SENT would leave the interface one revision
      // behind the file and every later save would be refused as a `settingsConflict`.
      const sentDoc = createValidSettings({ revision: 4 });

      const store = createSettingsStore({
        saveSettings: vi.fn().mockResolvedValue(createValidSettings({ revision: 5 })),
        restoreDefaultPresets: vi
          .fn()
          .mockResolvedValue(createValidSettings({ revision: 6 })),
        resetSettings: vi.fn().mockResolvedValue(createValidSettings({ revision: 1 })),
      });

      const saved = await store.getState().saveSettings(sentDoc);
      expect(saved?.revision).toBe(5);
      expect(store.getState().settings?.revision).toBe(5);

      const restored = await store.getState().restoreDefaultPresets();
      expect(restored?.revision).toBe(6);
      expect(store.getState().settings?.revision).toBe(6);

      const afterReset = await store.getState().resetSettings();
      expect(afterReset?.revision).toBe(1);
      expect(store.getState().settings?.revision).toBe(1);
    });

    it("4b. A settingsConflict rejection rolls back to the last confirmed document", async () => {
      // A genuine cross-process conflict: this save is refused whatever revision it carries,
      // which is the case the token exists for. The store surfaces the code and puts the
      // confirmed document back. The re-read that follows fails here, so the rollback is what
      // the user is left looking at.
      const confirmed = createValidSettings({ revision: 9 });
      const store = createSettingsStore(
        {
          saveSettings: vi
            .fn()
            .mockRejectedValue(new SettingsError({ code: "settingsConflict" })),
          loadSettings: vi
            .fn()
            .mockRejectedValue(new SettingsError({ code: "readFailed" })),
        },
        { status: "ready", settings: confirmed },
      );

      const result = await store
        .getState()
        .saveSettings(createValidSettings({ revision: 9, activePresetId: undefined }));

      expect(result).toBeNull();
      expect(store.getState().status).toBe("error");
      expect(store.getState().error?.code).toBe("settingsConflict");
      expect(store.getState().settings).toEqual(confirmed);
    });

    it("4c. A settingsConflict re-reads the file, and the next save is not refused again", async () => {
      // Without the re-read, `lastConfirmedSettings` keeps a revision the file has moved
      // past, so every later save in the session rebuilds from it and conflicts again -- the
      // session is wedged until the dialog is closed and reopened, which no message says.
      const confirmed = createValidSettings({ revision: 9 });
      const onDisk = createValidSettings({ revision: 12, activePresetId: undefined });
      const saveSettings = vi
        .fn()
        .mockRejectedValueOnce(new SettingsError({ code: "settingsConflict" }))
        .mockImplementation((next: Settings) =>
          Promise.resolve({ ...next, revision: next.revision + 1 }),
        );
      const loadSettings = vi
        .fn()
        .mockResolvedValue({ settings: onDisk, seeded: false });
      const store = createSettingsStore(
        { saveSettings, loadSettings },
        { status: "ready", settings: confirmed },
      );

      await store
        .getState()
        .saveSettings(createValidSettings({ revision: 9, ffmpegPath: "/opt/ffmpeg" }));

      // The re-read is queued behind the failed write, so it lands one turn later. The error
      // stays published: the edit did not reach disk, and the message is what says so.
      await vi.waitFor(() => {
        expect(store.getState().settings).toEqual(onDisk);
      });
      expect(store.getState().status).toBe("error");
      expect(store.getState().error?.code).toBe("settingsConflict");

      const retried = await store
        .getState()
        .saveSettings(createValidSettings({ revision: 12, ffmpegPath: "/opt/ffmpeg" }));
      expect(retried?.revision).toBe(13);
      expect(store.getState().status).toBe("ready");
    });

    it("4d. A second edit made inside one round trip is re-based, not refused", async () => {
      // `settings` is published optimistically, so between the send and the reply it carries a
      // revision the in-flight write is about to spend. Both settings controllers read the
      // document to edit from exactly there, and their pending gates are per-controller, so
      // one click in each section inside one round trip reaches this. Sending the spent
      // revision would report another copy of QuipClip as the writer, which would be false.
      const confirmed = createValidSettings({ revision: 3 });
      const sent: Settings[] = [];
      const saveSettings = vi.fn((next: Settings) => {
        sent.push(next);
        return Promise.resolve({ ...next, revision: next.revision + 1 });
      });
      const store = createSettingsStore(
        { saveSettings },
        { status: "ready", settings: confirmed },
      );

      const first = store
        .getState()
        .saveSettings({ ...confirmed, ffmpegPath: "/first" });
      const optimistic = store.getState().settings ?? confirmed;
      expect(optimistic.revision).toBe(3);
      const second = store
        .getState()
        .saveSettings({ ...optimistic, activePresetId: undefined });
      await Promise.all([first, second]);

      expect(sent.map((document) => document.revision)).toEqual([3, 4]);
      expect(store.getState().status).toBe("ready");
      expect(store.getState().error).toBeNull();
      expect(store.getState().settings?.revision).toBe(5);
    });

    it("5. loadSettings() rejection leaves settings null and status 'error'", async () => {
      const store = createSettingsStore({
        loadSettings: vi
          .fn()
          .mockRejectedValue(
            new SettingsError({ code: "readFailed", detail: "Read error" }),
          ),
      });

      const result = await store.getState().loadSettings();

      expect(result).toBeNull();
      expect(store.getState().settings).toBeNull();
      expect(store.getState().status).toBe("error");
      expect(store.getState().error).toBeInstanceOf(SettingsError);
      expect(store.getState().error?.code).toBe("readFailed");
      expect(store.getState().error?.detail).toBe("Read error");
    });

    it("5b. loadSettings() rejection on store holding previous settings leaves settings null and status 'error'", async () => {
      const oldDoc = createValidSettings({ activePresetId: "old-doc" });
      const store = createSettingsStore(
        {
          loadSettings: vi
            .fn()
            .mockRejectedValue(new SettingsError({ code: "permissionDenied" })),
        },
        { status: "ready", settings: oldDoc },
      );

      await store.getState().loadSettings();

      expect(store.getState().settings).toBeNull();
      expect(store.getState().status).toBe("error");
      expect(store.getState().error?.code).toBe("permissionDenied");
    });

    it("6. A malformed payload from load becomes a SettingsError with code 'unknown', not a raw TypeError at call site", async () => {
      const malformed = {
        settings: { schemaVersion: 999 },
        seeded: "not-a-bool",
      };

      const store = createSettingsStore({
        loadSettings: vi.fn(() =>
          Promise.resolve(malformed as unknown as LoadSettingsResult),
        ),
      });

      let thrown: unknown = null;
      let result: LoadSettingsResult | null = null;
      try {
        result = await store.getState().loadSettings();
      } catch (err) {
        thrown = err;
      }

      expect(thrown).toBeNull();
      expect(result).toBeNull();
      expect(store.getState().settings).toBeNull();
      expect(store.getState().status).toBe("error");
      expect(store.getState().error).toBeInstanceOf(SettingsError);
      expect(store.getState().error?.code).toBe("unknown");
    });
  });

  describe("Lifecycle and Actions", () => {
    it("loads settings successfully and sets seeded to true", async () => {
      const loadResult = createValidLoadResult({ seeded: true });
      const store = createSettingsStore({
        loadSettings: vi.fn().mockResolvedValue(loadResult),
      });

      const loadPromise = store.getState().loadSettings();
      expect(store.getState().status).toBe("loading");
      expect(store.getState().error).toBeNull();

      const result = await loadPromise;
      expect(result).toEqual(loadResult);
      expect(store.getState().status).toBe("ready");
      expect(store.getState().settings).toEqual(loadResult.settings);
      expect(store.getState().seeded).toBe(true);
      expect(store.getState().error).toBeNull();
    });

    it("restores default presets via write queue", async () => {
      const restoredDoc = createValidSettings({ activePresetId: "restored-preset" });
      const store = createSettingsStore({
        restoreDefaultPresets: vi.fn().mockResolvedValue(restoredDoc),
      });

      const promise = store.getState().restoreDefaultPresets();
      expect(store.getState().status).toBe("saving");

      const result = await promise;
      expect(result).toEqual(restoredDoc);
      expect(store.getState().status).toBe("ready");
      expect(store.getState().settings).toEqual(restoredDoc);
    });

    it("rolls back on restoreDefaultPresets rejection", async () => {
      const initialDoc = createValidSettings({ activePresetId: "initial-preset" });
      const store = createSettingsStore(
        {
          restoreDefaultPresets: vi
            .fn()
            .mockRejectedValue(new SettingsError({ code: "permissionDenied" })),
        },
        { status: "ready", settings: initialDoc },
      );

      const result = await store.getState().restoreDefaultPresets();
      expect(result).toBeNull();
      expect(store.getState().status).toBe("error");
      expect(store.getState().settings).toEqual(initialDoc);
      expect(store.getState().error?.code).toBe("permissionDenied");
    });

    it("resets settings to defaults on backend via resetSettings", async () => {
      const resetDoc = createValidSettings({ activePresetId: "reset-seed" });
      const store = createSettingsStore({
        resetSettings: vi.fn().mockResolvedValue(resetDoc),
      });

      const promise = store.getState().resetSettings();
      expect(store.getState().status).toBe("saving");

      const result = await promise;
      expect(result).toEqual(resetDoc);
      expect(store.getState().status).toBe("ready");
      expect(store.getState().settings).toEqual(resetDoc);
      expect(store.getState().seeded).toBe(false);
    });

    it("clears seeded to false upon successful save", async () => {
      const doc = createValidSettings();
      const store = createSettingsStore(
        { saveSettings: vi.fn().mockResolvedValue(doc) },
        { status: "ready", settings: doc, seeded: true },
      );

      expect(store.getState().seeded).toBe(true);
      await store.getState().saveSettings(doc);
      expect(store.getState().seeded).toBe(false);
    });

    it("resets store in memory back to idle via reset()", () => {
      const store = createSettingsStore(
        {},
        {
          status: "ready",
          settings: createValidSettings(),
          seeded: true,
          error: new SettingsError({ code: "unknown" }),
        },
      );

      store.getState().reset();

      expect(store.getState().status).toBe("idle");
      expect(store.getState().settings).toBeNull();
      expect(store.getState().seeded).toBe(false);
      expect(store.getState().error).toBeNull();
    });

    it("reports an error via reportError()", () => {
      const store = createSettingsStore(
        {},
        {
          status: "ready",
          settings: createValidSettings(),
        },
      );

      store.getState().reportError(new SettingsError({ code: "backupFailed" }));

      expect(store.getState().status).toBe("error");
      expect(store.getState().error?.code).toBe("backupFailed");
    });

    it("keeps resetSettings and reset as different actions", () => {
      const store = createSettingsStore();
      const state = store.getState();

      expect(state.resetSettings).not.toBe(state.reset);
    });

    it("BLOCKING 1: never allows two writes to overlap across a reset()", async () => {
      let currentActive = 0;
      let maxConcurrent = 0;

      const saveSettingsMock = vi.fn(async (settings: Settings) => {
        currentActive++;
        maxConcurrent = Math.max(maxConcurrent, currentActive);
        await new Promise((resolve) => setTimeout(resolve, 30));
        currentActive--;
        return settings;
      });

      const store = createSettingsStore({ saveSettings: saveSettingsMock });
      const docA = createValidSettings({ activePresetId: "doc-A" });
      const docB = createValidSettings({ activePresetId: "doc-B" });

      const pA = store.getState().saveSettings(docA);
      store.getState().reset();
      const pB = store.getState().saveSettings(docB);

      await Promise.all([pA, pB]);

      expect(saveSettingsMock).toHaveBeenCalledTimes(2);
      expect(maxConcurrent).toBe(1);
    });

    it("BLOCKING 4: leaves store holding what save wrote when save is followed immediately by load", async () => {
      let currentDiskDoc = createValidSettings({ activePresetId: "OLD" });

      const saveSettingsMock = vi.fn(async (settings: Settings) => {
        await new Promise((resolve) => setTimeout(resolve, 30));
        currentDiskDoc = settings;
        return settings;
      });

      const loadSettingsMock = vi.fn(() =>
        Promise.resolve({ settings: currentDiskDoc, seeded: false }),
      );

      const store = createSettingsStore(
        {
          saveSettings: saveSettingsMock,
          loadSettings: loadSettingsMock,
        },
        { status: "ready", settings: currentDiskDoc },
      );

      const newDoc = createValidSettings({ activePresetId: "NEW" });

      const savePromise = store.getState().saveSettings(newDoc);
      const loadPromise = store.getState().loadSettings();

      await Promise.all([savePromise, loadPromise]);

      expect(store.getState().status).toBe("ready");
      expect(store.getState().settings?.activePresetId).toBe("NEW");
      expect(store.getState().error).toBeNull();
    });

    it("NON-BLOCKING 5: does not suppress in-flight save state update when reportError is called", async () => {
      const doc = createValidSettings({ activePresetId: "in-flight-save" });

      const saveSettingsMock = vi.fn(async (settings: Settings) => {
        await new Promise((resolve) => setTimeout(resolve, 30));
        return settings;
      });

      const store = createSettingsStore({ saveSettings: saveSettingsMock });

      const savePromise = store.getState().saveSettings(doc);

      // External error reported while save is in flight
      store.getState().reportError(new SettingsError({ code: "dialogFailed" }));
      expect(store.getState().status).toBe("error");
      expect(store.getState().error?.code).toBe("dialogFailed");

      await savePromise;

      // In-flight save completed and transitions state to ready with saved doc
      expect(store.getState().status).toBe("ready");
      expect(store.getState().settings).toEqual(doc);
      expect(store.getState().error).toBeNull();
    });

    it("NON-BLOCKING 6a. ORDERING: restoreDefaultPresets call 1 then call 2 with call 1 resolving last processes sequentially", async () => {
      const docA = createValidSettings({ activePresetId: "restore-A" });
      const docB = createValidSettings({ activePresetId: "restore-B" });

      let aResolved = false;
      let bReceivedBeforeAResolved = false;
      const calls: string[] = [];

      let callCount = 0;
      const restoreMock = vi.fn(async () => {
        callCount++;
        const currentCall = callCount;
        calls.push(`call-${currentCall}`);
        if (currentCall === 1) {
          await new Promise((resolve) => setTimeout(resolve, 30));
          aResolved = true;
          return docA;
        }
        if (!aResolved) {
          bReceivedBeforeAResolved = true;
        }
        await new Promise((resolve) => setTimeout(resolve, 5));
        return docB;
      });

      const store = createSettingsStore({ restoreDefaultPresets: restoreMock });

      const p1 = store.getState().restoreDefaultPresets();
      const p2 = store.getState().restoreDefaultPresets();

      await Promise.all([p1, p2]);

      expect(calls).toEqual(["call-1", "call-2"]);
      expect(bReceivedBeforeAResolved).toBe(false);
      expect(store.getState().settings).toEqual(docB);
      expect(store.getState().status).toBe("ready");
      expect(store.getState().error).toBeNull();
    });

    it("NON-BLOCKING 6b. SUPERSEDED: A rejected restoreDefaultPresets that has ALREADY been superseded restores nothing and does not overwrite successor state", async () => {
      const initialDoc = createValidSettings({ activePresetId: "initial-doc" });
      const docB = createValidSettings({ activePresetId: "successor-success" });

      let rejectA!: (err: unknown) => void;
      const promiseA = new Promise<Settings>((_, rej) => {
        rejectA = rej;
      });

      let callCount = 0;
      const restoreMock = vi.fn(() => {
        callCount++;
        if (callCount === 1) {
          return promiseA;
        }
        return Promise.resolve(docB);
      });

      const store = createSettingsStore(
        { restoreDefaultPresets: restoreMock },
        { status: "ready", settings: initialDoc },
      );

      const pA = store.getState().restoreDefaultPresets();
      expect(store.getState().status).toBe("saving");

      const pB = store.getState().restoreDefaultPresets();
      expect(store.getState().status).toBe("saving");

      rejectA(new SettingsError({ code: "permissionDenied", detail: "A failed" }));
      await pA;

      expect(store.getState().status).toBe("saving");
      expect(store.getState().error).toBeNull();

      await pB;
      expect(store.getState().settings).toEqual(docB);
      expect(store.getState().status).toBe("ready");
      expect(store.getState().error).toBeNull();
    });

    it("NON-BLOCKING 6c. ORDERING: resetSettings call 1 then call 2 with call 1 resolving last processes sequentially", async () => {
      const docA = createValidSettings({ activePresetId: "reset-A" });
      const docB = createValidSettings({ activePresetId: "reset-B" });

      let aResolved = false;
      let bReceivedBeforeAResolved = false;
      const calls: string[] = [];

      let callCount = 0;
      const resetMock = vi.fn(async () => {
        callCount++;
        const currentCall = callCount;
        calls.push(`call-${currentCall}`);
        if (currentCall === 1) {
          await new Promise((resolve) => setTimeout(resolve, 30));
          aResolved = true;
          return docA;
        }
        if (!aResolved) {
          bReceivedBeforeAResolved = true;
        }
        await new Promise((resolve) => setTimeout(resolve, 5));
        return docB;
      });

      const store = createSettingsStore({ resetSettings: resetMock });

      const p1 = store.getState().resetSettings();
      const p2 = store.getState().resetSettings();

      await Promise.all([p1, p2]);

      expect(calls).toEqual(["call-1", "call-2"]);
      expect(bReceivedBeforeAResolved).toBe(false);
      expect(store.getState().settings).toEqual(docB);
      expect(store.getState().status).toBe("ready");
      expect(store.getState().error).toBeNull();
    });

    it("NON-BLOCKING 6d. SUPERSEDED: A rejected resetSettings that has ALREADY been superseded restores nothing and does not overwrite successor state", async () => {
      const initialDoc = createValidSettings({ activePresetId: "initial-doc" });
      const docB = createValidSettings({ activePresetId: "successor-success" });

      let rejectA!: (err: unknown) => void;
      const promiseA = new Promise<Settings>((_, rej) => {
        rejectA = rej;
      });

      let callCount = 0;
      const resetMock = vi.fn(() => {
        callCount++;
        if (callCount === 1) {
          return promiseA;
        }
        return Promise.resolve(docB);
      });

      const store = createSettingsStore(
        { resetSettings: resetMock },
        { status: "ready", settings: initialDoc },
      );

      const pA = store.getState().resetSettings();
      expect(store.getState().status).toBe("saving");

      const pB = store.getState().resetSettings();
      expect(store.getState().status).toBe("saving");

      rejectA(new SettingsError({ code: "writeFailed", detail: "Reset A failed" }));
      await pA;

      expect(store.getState().status).toBe("saving");
      expect(store.getState().error).toBeNull();

      await pB;
      expect(store.getState().settings).toEqual(docB);
      expect(store.getState().status).toBe("ready");
      expect(store.getState().error).toBeNull();
    });

    it("NON-BLOCKING 8: rejects malformed document early with invalidSettings and does not publish it", async () => {
      const initialDoc = createValidSettings({ activePresetId: "initial-doc" });
      const saveSettingsMock = vi.fn();

      const store = createSettingsStore(
        { saveSettings: saveSettingsMock },
        { status: "ready", settings: initialDoc },
      );

      const malformedDoc = {
        schemaVersion: 999,
        presets: "not-an-array",
      } as unknown as Settings;

      const result = await store.getState().saveSettings(malformedDoc);

      expect(result).toBeNull();
      expect(saveSettingsMock).not.toHaveBeenCalled();
      expect(store.getState().status).toBe("error");
      expect(store.getState().settings).toEqual(initialDoc);
      expect(store.getState().error).toBeInstanceOf(SettingsError);
      expect(store.getState().error?.code).toBe("invalidSettings");
    });

    it("NON-BLOCKING 7: an early-rejected save does not invalidate an in-flight load", async () => {
      const loadedDoc = createValidSettings({ activePresetId: "default-h264-mp4" });
      let releaseLoad: () => void = () => {};
      const loadGate = new Promise<void>((resolve) => {
        releaseLoad = resolve;
      });

      const store = createSettingsStore({
        loadSettings: async () => {
          await loadGate;
          return { settings: loadedDoc, seeded: false };
        },
      });

      const loadPromise = store.getState().loadSettings();

      // Rejected before any IPC, so it has no result to win with and must not supersede
      // the load that is already on the wire.
      const saveResult = await store.getState().saveSettings({
        schemaVersion: 999,
        presets: "not-an-array",
      } as unknown as Settings);
      expect(saveResult).toBeNull();

      releaseLoad();
      await loadPromise;

      expect(store.getState().status).toBe("ready");
      expect(store.getState().settings).toEqual(loadedDoc);
      expect(store.getState().error).toBeNull();
    });
  });

  describe("A document that another window wrote", () => {
    /** A deferred promise that the test settles. */
    function deferred<T>() {
      let resolve: (value: T) => void = () => undefined;
      let reject: (error: unknown) => void = () => undefined;
      const promise = new Promise<T>((resolvePromise, rejectPromise) => {
        resolve = resolvePromise;
        reject = rejectPromise;
      });
      return { promise, resolve, reject };
    }

    /**
     * A fake of the settings file with the compare-and-swap of ADR 013: a save is refused
     * with `settingsConflict` unless it carries the revision on disk, and it stores the
     * document at the next revision.
     */
    function createDisk(initial: Settings) {
      let onDisk = initial;
      const saveSettings = vi.fn((next: Settings) => {
        if (next.revision !== onDisk.revision) {
          return Promise.reject(new SettingsError({ code: "settingsConflict" }));
        }
        onDisk = { ...next, revision: next.revision + 1 };
        return Promise.resolve(onDisk);
      });
      const loadSettings = vi.fn(() =>
        Promise.resolve({ settings: onDisk, seeded: false }),
      );
      return {
        saveSettings,
        loadSettings,
        read: () => onDisk,
        // The write of the other window: the same rule, as Rust applies it to both.
        writeFromOtherWindow: (next: Settings): Settings => {
          onDisk = { ...next, revision: onDisk.revision + 1 };
          return onDisk;
        },
        // A Restore or a Reset that succeeds: Rust builds the document from the file it reads,
        // with no revision from the front end, and stores it at the next revision. The fake
        // leaves out the comparison that Rust makes itself, against another read of the file,
        // when it writes the document.
        writeFromFile: (build: (current: Settings) => Settings): Settings => {
          onDisk = { ...build(onDisk), revision: onDisk.revision + 1 };
          return onDisk;
        },
      };
    }

    it("adopts a newer document and shows it at once when nothing is in flight", () => {
      const store = createSettingsStore(
        {},
        { status: "ready", settings: createValidSettings({ revision: 3 }) },
      );
      const foreign = createValidSettings({ revision: 4, ffmpegPath: "/opt/ffmpeg" });

      store.getState().adoptExternal(foreign);

      expect(store.getState().settings).toEqual(foreign);
      expect(store.getState().status).toBe("ready");
      expect(store.getState().seeded).toBe(false);
    });

    it("ignores a document that is not newer than the confirmed one", () => {
      const confirmed = createValidSettings({ revision: 5 });
      const store = createSettingsStore({}, { status: "ready", settings: confirmed });

      store
        .getState()
        .adoptExternal(createValidSettings({ revision: 5, activePresetId: undefined }));
      store
        .getState()
        .adoptExternal(createValidSettings({ revision: 4, activePresetId: undefined }));

      expect(store.getState().settings).toBe(confirmed);
    });

    it("ignores a document that fails validation", () => {
      const confirmed = createValidSettings({ revision: 1 });
      const store = createSettingsStore({}, { status: "ready", settings: confirmed });

      store.getState().adoptExternal({
        ...createValidSettings({ revision: 2 }),
        presets: "none",
      } as unknown as Settings);

      expect(store.getState().settings).toBe(confirmed);
    });

    it("adopts into a store that never loaded, and replaces the error of a failed load", async () => {
      const idle = createSettingsStore();
      const foreign = createValidSettings({ revision: 2 });
      idle.getState().adoptExternal(foreign);
      expect(idle.getState().status).toBe("ready");
      expect(idle.getState().settings).toEqual(foreign);

      const failed = createSettingsStore({
        loadSettings: vi
          .fn()
          .mockRejectedValue(new SettingsError({ code: "invalidJson" })),
      });
      await failed.getState().loadSettings();
      expect(failed.getState().status).toBe("error");
      failed.getState().adoptExternal(foreign);
      expect(failed.getState().status).toBe("ready");
      expect(failed.getState().error).toBeNull();
      expect(failed.getState().settings).toEqual(foreign);
    });

    it("keeps the error of a failed write of this window", async () => {
      const confirmed = createValidSettings({ revision: 1 });
      const store = createSettingsStore(
        {
          saveSettings: vi
            .fn()
            .mockRejectedValue(new SettingsError({ code: "permissionDenied" })),
        },
        { status: "ready", settings: confirmed },
      );
      await store.getState().saveSettings({ ...confirmed, ffmpegPath: "/x" });
      expect(store.getState().error?.code).toBe("permissionDenied");

      const foreign = createValidSettings({ revision: 2 });
      store.getState().adoptExternal(foreign);

      expect(store.getState().settings).toEqual(foreign);
      expect(store.getState().status).toBe("error");
      expect(store.getState().error?.code).toBe("permissionDenied");
    });

    it("does not show an adopted document while a save is in flight, and the save settles it", async () => {
      const confirmed = createValidSettings({ revision: 1 });
      const pendingSave = deferred<Settings>();
      const store = createSettingsStore(
        { saveSettings: vi.fn().mockReturnValue(pendingSave.promise) },
        { status: "ready", settings: confirmed },
      );
      const edit = { ...confirmed, ffmpegPath: "/mine" };
      const saving = store.getState().saveSettings(edit);
      await Promise.resolve();

      const foreign = createValidSettings({ revision: 2, ffmpegPath: "/theirs" });
      store.getState().adoptExternal(foreign);
      // The optimistic edit stays on screen while its write is in flight.
      expect(store.getState().status).toBe("saving");
      expect(store.getState().settings).toEqual(edit);

      // The disk moved, so Rust refuses the write, and the rollback shows the adopted
      // document. The re-read of the conflict follows.
      pendingSave.reject(new SettingsError({ code: "settingsConflict" }));
      await saving;
      expect(store.getState().settings).toEqual(foreign);
      expect(store.getState().error?.code).toBe("settingsConflict");
    });

    it("shows an adopted document after a superseded request settles, when no request showed it", async () => {
      const confirmed = createValidSettings({ revision: 1 });
      const pendingLoad = deferred<LoadSettingsResult>();
      const store = createSettingsStore(
        { loadSettings: vi.fn().mockReturnValue(pendingLoad.promise) },
        { status: "ready", settings: confirmed },
      );
      const loading = store.getState().loadSettings();
      // `reset` supersedes the load, which then publishes nothing.
      store.getState().reset();
      const foreign = createValidSettings({ revision: 2 });
      store.getState().adoptExternal(foreign);
      expect(store.getState().settings).toBeNull();

      pendingLoad.resolve(createValidLoadResult());
      await loading;
      expect(store.getState().settings).toEqual(foreign);
      expect(store.getState().status).toBe("ready");
    });

    it("keeps an adopted document over a read that started before the other window wrote", async () => {
      const confirmed = createValidSettings({ revision: 1 });
      const pendingLoad = deferred<LoadSettingsResult>();
      const store = createSettingsStore(
        { loadSettings: vi.fn().mockReturnValue(pendingLoad.promise) },
        { status: "ready", settings: confirmed },
      );
      const loading = store.getState().loadSettings();
      await Promise.resolve();

      const foreign = createValidSettings({ revision: 2, ffmpegPath: "/theirs" });
      store.getState().adoptExternal(foreign);
      // The read answers with the file as it was before the other window wrote.
      pendingLoad.resolve({ settings: confirmed, seeded: false });
      await loading;

      expect(store.getState().settings).toEqual(foreign);
      expect(store.getState().status).toBe("ready");
    });

    it("keeps an adopted document that is newer than the result of a write in flight", async () => {
      // The other window took this window's write, wrote again, and its event arrived before
      // the result of this window's write.
      const confirmed = createValidSettings({ revision: 1 });
      const pendingRestore = deferred<Settings>();
      const store = createSettingsStore(
        { restoreDefaultPresets: vi.fn().mockReturnValue(pendingRestore.promise) },
        { status: "ready", settings: confirmed },
      );
      const restoring = store.getState().restoreDefaultPresets();
      await Promise.resolve();

      const foreign = createValidSettings({ revision: 3, ffmpegPath: "/theirs" });
      store.getState().adoptExternal(foreign);
      pendingRestore.resolve(createValidSettings({ revision: 2 }));
      await restoring;

      expect(store.getState().settings).toEqual(foreign);
      expect(store.getState().status).toBe("ready");
    });

    it("refuses an edit built before the other window wrote, instead of overwriting that write", async () => {
      const disk = createDisk(createValidSettings({ revision: 5 }));
      const store = createSettingsStore(
        { saveSettings: disk.saveSettings, loadSettings: disk.loadSettings },
        { status: "ready", settings: disk.read() },
      );
      // An edit of this window, built on revision 5.
      const staleEdit = { ...disk.read(), ffmpegPath: "/mine" };

      // The other window writes revision 6, and this window adopts it.
      const theirs = disk.writeFromOtherWindow({
        ...disk.read(),
        activePresetId: undefined,
      });
      store.getState().adoptExternal(theirs);

      const result = await store.getState().saveSettings(staleEdit);

      // The edit went out with its own revision, and Rust refused it. Re-basing it onto
      // revision 6 would have dropped the other window's change with no conflict.
      expect(result).toBeNull();
      expect(disk.saveSettings).toHaveBeenLastCalledWith(
        expect.objectContaining({ revision: 5 }),
      );
      expect(disk.read()).toEqual(theirs);
      expect(store.getState().error?.code).toBe("settingsConflict");
      await vi.waitFor(() => {
        expect(disk.loadSettings).toHaveBeenCalled();
      });
    });

    it("still re-bases an edit built on the adopted document while its own write is in flight", async () => {
      const disk = createDisk(createValidSettings({ revision: 5 }));
      const store = createSettingsStore(
        { saveSettings: disk.saveSettings, loadSettings: disk.loadSettings },
        { status: "ready", settings: disk.read() },
      );
      store
        .getState()
        .adoptExternal(
          disk.writeFromOtherWindow({ ...disk.read(), ffmpegPath: "/theirs" }),
        );
      const adopted = store.getState().settings ?? disk.read();
      expect(adopted.revision).toBe(6);

      // Two edits inside one round trip, both built on revision 6 (ADR 013, test 4d).
      const first = store
        .getState()
        .saveSettings({ ...adopted, activePresetId: undefined });
      const optimistic = store.getState().settings ?? adopted;
      const second = store
        .getState()
        .saveSettings({ ...optimistic, ffmpegPath: "/mine" });
      await Promise.all([first, second]);

      expect(store.getState().error).toBeNull();
      expect(disk.read().revision).toBe(8);
      expect(disk.read().ffmpegPath).toBe("/mine");
      expect(disk.read().activePresetId).toBeUndefined();
    });

    describe("a write that a Restore or a Reset makes stale (ADR 090)", () => {
      const seed = createValidPreset();
      const custom = createValidPreset({ id: "custom-p", name: "P" });

      // The Restore of Rust: it puts the seed back over the edited copy, and it keeps every
      // other preset and the FFmpeg path.
      const restoreSeeds = (current: Settings): Settings => ({
        ...current,
        presets: current.presets.map((preset) =>
          preset.id === seed.id ? seed : preset,
        ),
      });

      // The Reset of Rust: fresh seeds, with the revision count continued.
      const resetToSeeds = (): Settings =>
        createValidSettings({ presets: [seed], activePresetId: seed.id });

      /** A file at revision 5, with an edited seed, a custom preset, and an FFmpeg path. */
      function createLibraryDisk() {
        return createDisk(
          createValidSettings({
            revision: 5,
            ffmpegPath: "/opt/ffmpeg",
            presets: [{ ...seed, name: "Edited seed" }, custom],
          }),
        );
      }

      it("refuses a save built while a Restore was in flight, instead of overwriting the restored document", async () => {
        const disk = createLibraryDisk();
        const pendingRestore = deferred<void>();
        const restoreDefaultPresets = vi.fn(async () => {
          await pendingRestore.promise;
          return disk.writeFromFile(restoreSeeds);
        });
        const store = createSettingsStore({
          saveSettings: disk.saveSettings,
          loadSettings: disk.loadSettings,
          restoreDefaultPresets,
        });
        // The window reads the file at revision 5, so the floor is already 5. The Restore must
        // raise a floor that it finds, not only set a floor that is absent.
        await store.getState().loadSettings();
        expect(store.getState().settings?.revision).toBe(5);

        // 1. Another copy changes preset P and saves. It sends no event to this copy.
        disk.writeFromOtherWindow({
          ...disk.read(),
          presets: [disk.read().presets[0], { ...custom, name: "P of copy B" }],
        });

        // 2. This window restores the built-in presets.
        const restoring = store.getState().restoreDefaultPresets();
        await Promise.resolve();

        // 3. Before the Restore answers, the FFmpeg section clears the path. It builds the
        // document from the one that the store shows, which is from before the Restore.
        const shown = store.getState().settings ?? disk.read();
        expect(shown.revision).toBe(5);
        const saving = store
          .getState()
          .saveSettings({ ...shown, ffmpegPath: undefined });

        // 4. Rust answers the Restore, and then the save goes out.
        pendingRestore.resolve();
        const restored = await restoring;
        const result = await saving;

        expect(restored?.revision).toBe(7);
        expect(restored?.presets).toEqual([seed, { ...custom, name: "P of copy B" }]);
        // The save went out with its own revision, and Rust refused it. A re-base onto
        // revision 7 would have replaced the restored presets and the change of copy B.
        expect(result).toBeNull();
        expect(disk.saveSettings).toHaveBeenLastCalledWith(
          expect.objectContaining({ revision: 5 }),
        );
        expect(disk.read()).toEqual(restored);
        expect(store.getState().error?.code).toBe("settingsConflict");

        // The store reads the file again and shows the restored document, with the error.
        await vi.waitFor(() => {
          expect(disk.loadSettings).toHaveBeenCalledTimes(2);
          expect(store.getState().settings).toEqual(restored);
        });
        expect(store.getState().status).toBe("error");
        expect(store.getState().error?.code).toBe("settingsConflict");
      });

      it("refuses a save built while a Reset was in flight, instead of overwriting the reset document", async () => {
        const disk = createLibraryDisk();
        const pendingReset = deferred<void>();
        const resetSettings = vi.fn(async () => {
          await pendingReset.promise;
          return disk.writeFromFile(resetToSeeds);
        });
        const store = createSettingsStore({
          saveSettings: disk.saveSettings,
          loadSettings: disk.loadSettings,
          resetSettings,
        });
        // The floor is 5 from the read, as in the Restore test above.
        await store.getState().loadSettings();
        expect(store.getState().settings?.revision).toBe(5);

        const resetting = store.getState().resetSettings();
        await Promise.resolve();

        const shown = store.getState().settings ?? disk.read();
        expect(shown.revision).toBe(5);
        const saving = store
          .getState()
          .saveSettings({ ...shown, ffmpegPath: undefined });

        pendingReset.resolve();
        const reset = await resetting;
        const result = await saving;

        expect(reset?.revision).toBe(6);
        expect(result).toBeNull();
        expect(disk.saveSettings).toHaveBeenLastCalledWith(
          expect.objectContaining({ revision: 5 }),
        );
        expect(disk.read()).toEqual(reset);
        expect(store.getState().error?.code).toBe("settingsConflict");

        await vi.waitFor(() => {
          expect(disk.loadSettings).toHaveBeenCalledTimes(2);
          expect(store.getState().settings).toEqual(reset);
        });
        expect(store.getState().status).toBe("error");
        expect(store.getState().error?.code).toBe("settingsConflict");
      });

      it("re-bases a save built on the document that the Restore published", async () => {
        const disk = createLibraryDisk();
        const store = createSettingsStore(
          {
            saveSettings: disk.saveSettings,
            loadSettings: disk.loadSettings,
            restoreDefaultPresets: vi.fn(() =>
              Promise.resolve(disk.writeFromFile(restoreSeeds)),
            ),
          },
          { status: "ready", settings: disk.read() },
        );

        const restored = await store.getState().restoreDefaultPresets();
        expect(restored?.revision).toBe(6);
        const shown = store.getState().settings ?? disk.read();
        expect(shown).toEqual(restored);

        // Two edits inside one round trip, both built on the restored document (ADR 013,
        // test 4d). The second one goes out with the revision of the first one's result.
        const first = store
          .getState()
          .saveSettings({ ...shown, activePresetId: undefined });
        const optimistic = store.getState().settings ?? shown;
        expect(optimistic.revision).toBe(6);
        const second = store
          .getState()
          .saveSettings({ ...optimistic, ffmpegPath: undefined });
        await Promise.all([first, second]);

        expect(disk.saveSettings.mock.calls.map(([sent]) => sent.revision)).toEqual([
          6, 7,
        ]);
        expect(store.getState().status).toBe("ready");
        expect(store.getState().error).toBeNull();
        expect(disk.read().revision).toBe(8);
        expect(disk.read().presets).toEqual(restored?.presets);
        expect(disk.read().ffmpegPath).toBeUndefined();
        expect(disk.read().activePresetId).toBeUndefined();
      });

      it("leaves the floor when a Restore fails, so a save built during it re-bases as before", async () => {
        const disk = createLibraryDisk();
        const pendingRestore = deferred<Settings>();
        const store = createSettingsStore(
          {
            saveSettings: disk.saveSettings,
            loadSettings: disk.loadSettings,
            restoreDefaultPresets: vi.fn(() => pendingRestore.promise),
          },
          { status: "ready", settings: disk.read() },
        );

        // A save of this window is in flight, and the Restore waits behind it.
        const first = store
          .getState()
          .saveSettings({ ...disk.read(), activePresetId: undefined });
        const restoring = store.getState().restoreDefaultPresets();

        // A save built during the Restore, on the optimistic document of the first save.
        const shown = store.getState().settings ?? disk.read();
        expect(shown.revision).toBe(5);
        const second = store
          .getState()
          .saveSettings({ ...shown, ffmpegPath: undefined });

        pendingRestore.reject(new SettingsError({ code: "permissionDenied" }));
        await Promise.all([first, restoring, second]);

        // The failed Restore did not move the floor, so the second save went out with the
        // revision of the first save's result, and Rust took it.
        expect(disk.saveSettings.mock.calls.map(([sent]) => sent.revision)).toEqual([
          5, 6,
        ]);
        expect(disk.read().revision).toBe(7);
        expect(disk.read().ffmpegPath).toBeUndefined();
        expect(disk.read().activePresetId).toBeUndefined();
        expect(store.getState().status).toBe("ready");
        expect(store.getState().error).toBeNull();
        expect(disk.loadSettings).not.toHaveBeenCalled();
      });
    });
  });

  describe("One read for the callers that need a document (loadSettingsIfMissing)", () => {
    /** A deferred promise that the test settles. */
    function deferred<T>() {
      let resolve: (value: T) => void = () => undefined;
      let reject: (error: unknown) => void = () => undefined;
      const promise = new Promise<T>((resolvePromise, rejectPromise) => {
        resolve = resolvePromise;
        reject = rejectPromise;
      });
      return { promise, resolve, reject };
    }

    /** A read of the file for each call: the first ones the test gives, then failed reads. */
    function reads(...first: Promise<LoadSettingsResult>[]) {
      const queue = [...first];
      return vi.fn(
        () =>
          queue.shift() ?? Promise.reject(new SettingsError({ code: "readFailed" })),
      );
    }

    it("reads the settings when the store has no document, and resolves when the read ends", async () => {
      const read = deferred<LoadSettingsResult>();
      const loadSettings = reads(read.promise);
      const store = createSettingsStore({ loadSettings });
      let ended = false;
      const loaded = store
        .getState()
        .loadSettingsIfMissing()
        .then(() => {
          ended = true;
        });
      expect(store.getState().status).toBe("loading");
      await vi.waitFor(() => {
        expect(loadSettings).toHaveBeenCalledTimes(1);
      });
      expect(ended).toBe(false);
      read.resolve(createValidLoadResult());
      await loaded;
      expect(store.getState().status).toBe("ready");
      expect(store.getState().settings).toEqual(createValidSettings());
    });

    it("does nothing with a document", async () => {
      const loadSettings = reads();
      const store = createSettingsStore(
        { loadSettings },
        { settings: createValidSettings(), status: "ready" },
      );
      await store.getState().loadSettingsIfMissing();
      expect(loadSettings).not.toHaveBeenCalled();
      expect(store.getState().status).toBe("ready");
    });

    it("waits for a read that runs, from loadSettings or from itself, and starts no second read", async () => {
      const read = deferred<LoadSettingsResult>();
      const loadSettings = reads(read.promise);
      const store = createSettingsStore({ loadSettings });
      const direct = store.getState().loadSettings();
      const first = store.getState().loadSettingsIfMissing();
      const second = store.getState().loadSettingsIfMissing();
      read.resolve(createValidLoadResult());
      await Promise.all([direct, first, second]);
      expect(loadSettings).toHaveBeenCalledTimes(1);
      expect(store.getState().status).toBe("ready");
    });

    it("keeps a document that the store adopted while the read ran, also when the read fails", async () => {
      for (const outcome of ["succeeds", "fails"] as const) {
        const read = deferred<LoadSettingsResult>();
        const loadSettings = reads(read.promise);
        const store = createSettingsStore({ loadSettings });
        const first = store.getState().loadSettingsIfMissing();
        store.getState().adoptExternal(createValidSettings({ revision: 2 }));
        // A second caller while the read runs, such as the open step of Export.
        const second = store.getState().loadSettingsIfMissing();
        if (outcome === "succeeds") {
          read.resolve(createValidLoadResult());
        } else {
          read.reject(new SettingsError({ code: "readFailed" }));
        }
        await Promise.all([first, second]);
        expect(loadSettings, outcome).toHaveBeenCalledTimes(1);
        expect(store.getState().settings?.revision, outcome).toBe(2);
        expect(store.getState().status, outcome).toBe(
          outcome === "succeeds" ? "ready" : "error",
        );
      }
    });

    it("starts a new read after reset, which makes the read that runs void", async () => {
      const read = deferred<LoadSettingsResult>();
      const loadSettings = reads(
        read.promise,
        Promise.resolve(createValidLoadResult()),
      );
      const store = createSettingsStore({ loadSettings });
      const first = store.getState().loadSettingsIfMissing();
      store.getState().reset();
      const second = store.getState().loadSettingsIfMissing();
      read.resolve(
        createValidLoadResult({ settings: createValidSettings({ revision: 9 }) }),
      );
      await Promise.all([first, second]);
      expect(loadSettings).toHaveBeenCalledTimes(2);
      expect(store.getState().settings).toEqual(createValidSettings());
    });

    it("reads again after a read that failed and left no document", async () => {
      const loadSettings = reads();
      const store = createSettingsStore({ loadSettings });
      await store.getState().loadSettingsIfMissing();
      expect(store.getState()).toMatchObject({ status: "error", settings: null });
      await store.getState().loadSettingsIfMissing();
      expect(loadSettings).toHaveBeenCalledTimes(2);
    });
  });

  describe("useSettingsStore and singleton", () => {
    it("exports useSettingsStore hook function", () => {
      expect(typeof useSettingsStore).toBe("function");
    });

    it("uses singleton settingsStore by default", () => {
      expect(settingsStore).toBeDefined();
      expect(settingsStore.getState().status).toBe("idle");
      expect(typeof settingsStore.getState().loadSettings).toBe("function");
      expect(typeof settingsStore.getState().loadSettingsIfMissing).toBe("function");
      expect(typeof settingsStore.getState().saveSettings).toBe("function");
      expect(typeof settingsStore.getState().restoreDefaultPresets).toBe("function");
      expect(typeof settingsStore.getState().resetSettings).toBe("function");
      expect(typeof settingsStore.getState().reset).toBe("function");
    });
  });
});
