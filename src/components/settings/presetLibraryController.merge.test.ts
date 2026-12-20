/**
 * ADR 088: the preset editor merges a document that another window or another copy of QuipClip
 * saved into an unsaved draft, by field.
 *
 * The first part drives the controller against a fake store whose status the test sets. The
 * second part runs real settings stores and real controllers on one settings file in memory,
 * with the revision check of ADR 013, as two copies of QuipClip share one file.
 */

import { describe, expect, it, vi } from "vitest";

import { setActivePreset, updatePreset } from "@/features/settings/presetDocument";
import { createSettingsStore } from "@/features/settings/store";
import {
  SettingsError,
  type Preset,
  type Settings,
  type SettingsStatus,
} from "@/features/settings/types";
import {
  OUTPUT_CUSTOM_VALUE,
  PIXEL_FORMAT_CUSTOM_VALUE,
} from "@/features/settings/videoOutputChoices";
import {
  CUSTOM_ENCODER_VALUE,
  createPresetLibraryController,
  subscribeControllerToStore,
  type PresetLibraryController,
  type PresetLibraryView,
} from "./presetLibraryController";

/**
 * Builds a preset for tests. Every field carries a deterministic default so a test overrides
 * only the field it cares about.
 */
function createPreset(id: string, overrides: Partial<Preset> = {}): Preset {
  return {
    id,
    name: `Preset ${id}`,
    container: "mkv",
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

function createSettings(overrides: Partial<Settings> = {}): Settings {
  return {
    schemaVersion: 5,
    revision: 1,
    presets: [],
    ...overrides,
  };
}

/** A document of `settings` in which the preset `id` has the fields of `patch`. */
function withPreset(settings: Settings, id: string, patch: Partial<Preset>): Settings {
  const preset = settings.presets.find((candidate) => candidate.id === id);
  if (preset === undefined) {
    throw new Error(`no preset ${id}`);
  }
  return {
    ...updatePreset(settings, { ...preset, ...patch }),
    revision: settings.revision + 1,
  };
}

/** A deferred promise that the test settles. */
function createDeferred<T>() {
  let resolve!: (value: T) => void;
  const promise = new Promise<T>((settle) => {
    resolve = settle;
  });
  return { promise, resolve };
}

/** Lets every queued promise of the stores and the controllers settle. */
function flush(): Promise<void> {
  return new Promise((resolve) => setTimeout(resolve, 0));
}

/**
 * A controller on a fake store. `publish` stands for the store publishing a document with a
 * status, and the view passing it on to `syncFromSettings`. Every save succeeds and makes its
 * document the current one, unless the test replaces `saveSettings`. `views` holds the snapshot
 * after each notification of the controller.
 */
function createHarness(initial: Settings) {
  let settings: Settings = initial;
  let status: SettingsStatus = "ready";
  const views: PresetLibraryView[] = [];
  const saveSettings = vi.fn((next: Settings): Promise<Settings | null> => {
    settings = next;
    return Promise.resolve(next);
  });
  const controller = createPresetLibraryController({
    getSettings: () => settings,
    getSettingsStatus: () => status,
    saveSettings: (next) => saveSettings(next),
  });
  controller.subscribe(() => {
    views.push(controller.getSnapshot());
  });
  return {
    controller,
    saveSettings,
    views,
    current: () => settings,
    setStatus: (next: SettingsStatus) => {
      status = next;
    },
    /** Sets the document of the store without telling the controller. */
    setSettings: (next: Settings) => {
      settings = next;
    },
    publish: (next: Settings, nextStatus: SettingsStatus = "ready") => {
      settings = next;
      status = nextStatus;
      controller.syncFromSettings(next, nextStatus);
    },
  };
}

function view(controller: PresetLibraryController): PresetLibraryView {
  return controller.getView();
}

/** The document that Rust returns for a save of `next`: each frame rate is reduced. */
function reduceFrameRates(next: Settings): Settings {
  const divisor = (a: number, b: number): number => (b === 0 ? a : divisor(b, a % b));
  return {
    ...next,
    revision: next.revision + 1,
    presets: next.presets.map((preset) => {
      if (preset.frameRate === "source") {
        return preset;
      }
      const { n, d } = preset.frameRate;
      const g = divisor(n, d);
      return { ...preset, frameRate: { n: n / g, d: d / g } };
    }),
  };
}

describe("ADR 088: the rule for a document that reaches the preset editor", () => {
  it("merges a dirty draft: the units the user changed stay, the others take the stored values", () => {
    const initial = createSettings({ presets: [createPreset("p")] });
    const harness = createHarness(initial);
    harness.controller.select("p");
    harness.controller.setName("Renamed here");

    harness.publish(
      withPreset(initial, "p", {
        name: "Renamed there",
        defaultStreams: "audioOnly",
        quality: { kind: "cq", value: 25 },
      }),
    );

    const merged = view(harness.controller);
    expect(merged.draft).toEqual(
      createPreset("p", {
        name: "Renamed here",
        defaultStreams: "audioOnly",
        quality: { kind: "cq", value: 25 },
      }),
    );
    expect(merged.dirty).toBe(true);
    expect(merged.canSave).toBe(true);
  });

  it("checks the merged draft again, and shows the issue of a merged pair", () => {
    const initial = createSettings({ presets: [createPreset("p")] });
    const harness = createHarness(initial);
    harness.controller.select("p");
    harness.controller.setContainer("mov");
    expect(view(harness.controller).issues).toEqual([]);

    const flac = withPreset(initial, "p", { audioEncoder: "flac" });
    delete flac.presets[0].audioBitrate;
    harness.publish(flac);

    const merged = view(harness.controller);
    expect(merged.draft?.container).toBe("mov");
    expect(merged.draft?.audioEncoder).toBe("flac");
    expect(merged.issues).toContainEqual({
      field: "audioEncoder",
      code: "containerMismatch",
      values: { container: "mov", encoder: "flac" },
    });
    expect(merged.canSave).toBe(false);
  });

  it("leaves a dirty draft whose stored preset equals the base", () => {
    const initial = createSettings({
      presets: [createPreset("p"), createPreset("q")],
      activePresetId: "p",
    });
    const harness = createHarness(initial);
    harness.controller.select("p");
    harness.controller.setName("Renamed");
    const draft = view(harness.controller).draft;

    harness.publish({
      ...withPreset(initial, "q", { name: "Other preset" }),
      activePresetId: "q",
    });

    expect(view(harness.controller).draft).toBe(draft);
    expect(view(harness.controller).dirty).toBe(true);
  });

  it("merges against the new base after a merge, so a unit taken from the disk follows the disk", () => {
    const initial = createSettings({ presets: [createPreset("p")] });
    const harness = createHarness(initial);
    harness.controller.select("p");
    harness.controller.setName("Renamed");

    const first = withPreset(initial, "p", { container: "mp4" });
    harness.publish(first);
    harness.publish(withPreset(first, "p", { container: "mov" }));

    expect(view(harness.controller).draft?.container).toBe("mov");
    expect(view(harness.controller).draft?.name).toBe("Renamed");
  });

  it("loads a clean draft from the document, as before", () => {
    const initial = createSettings({ presets: [createPreset("p")] });
    const harness = createHarness(initial);
    harness.controller.select("p");

    harness.publish(withPreset(initial, "p", { name: "From the disk" }));

    expect(view(harness.controller).draft?.name).toBe("From the disk");
    expect(view(harness.controller).dirty).toBe(false);
  });

  it("ignores a document that the store publishes while it is saving, and merges the confirmed one", () => {
    const initial = createSettings({ presets: [createPreset("p")] });
    const harness = createHarness(initial);
    harness.controller.select("p");
    harness.controller.setName("Renamed");
    const draft = view(harness.controller).draft;
    const optimistic = withPreset(initial, "p", { name: "Renamed", container: "mp4" });

    harness.publish(optimistic, "saving");
    expect(view(harness.controller).draft).toBe(draft);

    // The store leaves `saving` with the same document object.
    harness.publish(optimistic, "ready");
    expect(view(harness.controller).draft?.container).toBe("mp4");
    // Both copies wrote the same name, so the draft equals the stored preset.
    expect(view(harness.controller).dirty).toBe(false);
  });

  describe("a write of the controller that settles", () => {
    it("merges a confirmed document that arrived while the write was in flight", async () => {
      const initial = createSettings({ presets: [createPreset("p")] });
      const harness = createHarness(initial);
      const write = createDeferred<Settings | null>();
      harness.saveSettings.mockImplementation(() => write.promise);
      harness.controller.select("p");
      harness.controller.setName("Renamed");

      const saving = harness.controller.saveDraft();
      // A document of the main window, which the controller ignores while its write runs.
      const fromMain = withPreset(initial, "p", { defaultStreams: "audioOnly" });
      harness.publish(fromMain, "error");
      expect(view(harness.controller).draft?.defaultStreams).toBe("videoAndAudio");

      write.resolve(null);
      expect(await saving).toBe(false);

      expect(view(harness.controller).draft?.name).toBe("Renamed");
      expect(view(harness.controller).draft?.defaultStreams).toBe("audioOnly");
      expect(view(harness.controller).dirty).toBe(true);
    });

    it("waits while the store is saving, and lets the confirmed document apply the rule", async () => {
      const initial = createSettings({ presets: [createPreset("p")] });
      const harness = createHarness(initial);
      const write = createDeferred<Settings | null>();
      harness.saveSettings.mockImplementation(() => write.promise);
      harness.controller.select("p");
      harness.controller.setName("Renamed");

      const saving = harness.controller.saveDraft();
      // Another write of the store (the FFmpeg path, say) is in flight on a document that
      // holds the rename, so that document is not on the disk yet.
      harness.setSettings(withPreset(initial, "p", { name: "Renamed" }));
      harness.setStatus("saving");
      write.resolve(null);
      expect(await saving).toBe(false);
      expect(view(harness.controller).draft?.defaultStreams).toBe("videoAndAudio");
      expect(view(harness.controller).dirty).toBe(true);

      // The store rolls back to the file, which holds the change of the other copy.
      harness.publish(
        withPreset(initial, "p", { defaultStreams: "audioOnly" }),
        "error",
      );
      expect(view(harness.controller).draft?.name).toBe("Renamed");
      expect(view(harness.controller).draft?.defaultStreams).toBe("audioOnly");
      expect(view(harness.controller).dirty).toBe(true);
    });

    it("waits for the last of two writes of the controller", async () => {
      const initial = createSettings({
        presets: [createPreset("p"), createPreset("q")],
        activePresetId: "p",
      });
      const harness = createHarness(initial);
      const first = createDeferred<Settings | null>();
      const second = createDeferred<Settings | null>();
      harness.saveSettings
        .mockImplementationOnce(() => first.promise)
        .mockImplementationOnce(() => second.promise);
      harness.controller.select("p");
      harness.controller.setName("Renamed");

      const saving = harness.controller.saveDraft();
      const settingDefault = harness.controller.setActive("q");
      harness.setSettings(withPreset(initial, "p", { defaultStreams: "audioOnly" }));

      first.resolve(null);
      await saving;
      expect(view(harness.controller).draft?.defaultStreams).toBe("videoAndAudio");

      second.resolve(null);
      await settingDefault;
      expect(view(harness.controller).draft?.defaultStreams).toBe("audioOnly");
      expect(view(harness.controller).draft?.name).toBe("Renamed");
    });
  });

  // In these tests the store is still `saving` when the write of the controller settles, so the
  // controller applies no rule then, and the base that the save left is the one that counts.
  describe("the base of the draft", () => {
    it("follows a save that succeeds, also when an edit made during the write keeps the draft dirty", async () => {
      const initial = createSettings({ presets: [createPreset("p")] });
      const harness = createHarness(initial);
      const write = createDeferred<Settings | null>();
      harness.saveSettings.mockImplementation((next) => {
        harness.setSettings(next);
        return write.promise;
      });
      harness.controller.select("p");
      harness.controller.setName("Saved name");

      const saving = harness.controller.saveDraft();
      harness.controller.setContainer("mp4");
      harness.setStatus("saving");
      write.resolve(harness.current());
      expect(await saving).toBe(true);
      expect(view(harness.controller).dirty).toBe(true);

      // The other copy renames the preset that this copy saved. The name of the draft equals
      // the base, so it takes the new name. A base that stayed on the name before the save
      // would keep "Saved name" over the change of the other copy.
      harness.publish(withPreset(harness.current(), "p", { name: "Renamed there" }));

      expect(view(harness.controller).draft?.name).toBe("Renamed there");
      expect(view(harness.controller).draft?.container).toBe("mp4");
      expect(view(harness.controller).dirty).toBe(true);
    });

    // Rust reduces the frame rate of the document that it saves, so the base holds 30/1 while
    // the draft holds the 60/2 that the user typed. The merge compares them as Rust stores them.
    // Compared by their fields, 60/2 would look like an edit of the user, and the next save
    // would replace the frame rate of the other copy with it.
    it("is the preset of the document that the save returned, and a frame rate that Rust reduced is no edit", async () => {
      const initial = createSettings({ presets: [createPreset("p")] });
      const harness = createHarness(initial);
      const write = createDeferred<Settings | null>();
      harness.saveSettings.mockImplementation((next) => {
        harness.setSettings(reduceFrameRates(next));
        return write.promise;
      });
      harness.controller.select("p");
      harness.controller.chooseFrameRate(OUTPUT_CUSTOM_VALUE);
      harness.controller.updateFrameRateField("n", "60");
      harness.controller.updateFrameRateField("d", "2");

      const saving = harness.controller.saveDraft();
      harness.controller.setName("Typed during the save");
      harness.setStatus("saving");
      write.resolve(harness.current());
      expect(await saving).toBe(true);

      // The store confirms the document of the save. The frame rate of the draft (60/2) differs
      // from the stored one (30/1), but the user did not change it after the save, so no unit
      // of the draft may take a stored value now.
      harness.publish(harness.current());

      const after = view(harness.controller);
      expect(after.draft?.frameRate).toEqual({ n: 60, d: 2 });
      expect(after.frameRateChoice).toBe(OUTPUT_CUSTOM_VALUE);
      expect(after.draft?.name).toBe("Typed during the save");
      expect(after.dirty).toBe(true);

      // The other copy saves 24/1. The draft did not change the frame rate, so it takes 24/1,
      // and the next save keeps it.
      harness.publish(
        withPreset(harness.current(), "p", { frameRate: { n: 24, d: 1 } }),
      );
      const merged = view(harness.controller);
      expect(merged.draft?.frameRate).toEqual({ n: 24, d: 1 });
      expect(merged.draft?.name).toBe("Typed during the save");
      expect(merged.dirty).toBe(true);

      harness.saveSettings.mockImplementation((next) => {
        harness.setSettings(next);
        return Promise.resolve(next);
      });
      harness.setStatus("ready");
      expect(await harness.controller.saveDraft()).toBe(true);
      expect(harness.current().presets[0]).toMatchObject({
        name: "Typed during the save",
        frameRate: { n: 24, d: 1 },
      });
    });

    it("stays when the document of the save does not hold the preset", async () => {
      const initial = createSettings({
        presets: [createPreset("p"), createPreset("q")],
      });
      const harness = createHarness(initial);
      const write = createDeferred<Settings | null>();
      harness.saveSettings.mockImplementation((next) => {
        const without: Settings = {
          ...next,
          presets: next.presets.filter((preset) => preset.id !== "p"),
        };
        harness.setSettings(without);
        return write.promise;
      });
      harness.controller.select("p");
      harness.controller.setName("Renamed");

      const saving = harness.controller.saveDraft();
      harness.controller.setDefaultStreams("videoOnly");
      harness.setStatus("saving");
      write.resolve(harness.current());
      expect(await saving).toBe(true);
      expect(view(harness.controller).dirty).toBe(true);

      // The base stayed on the loaded preset, so the merge takes the container of the other
      // copy and keeps the name that the user changed. A base made of the draft that the save
      // sent would give the name of the document.
      harness.publish({
        ...initial,
        revision: 5,
        presets: [createPreset("p", { container: "mp4" }), createPreset("q")],
      });
      expect(view(harness.controller).draft?.name).toBe("Renamed");
      expect(view(harness.controller).draft?.container).toBe("mp4");
      expect(view(harness.controller).draft?.defaultStreams).toBe("videoOnly");
    });

    it("stays on the preset of the draft when the user selects another preset during the save", async () => {
      const initial = createSettings({
        presets: [
          createPreset("p"),
          createPreset("q", { defaultStreams: "videoOnly" }),
        ],
      });
      const harness = createHarness(initial);
      const write = createDeferred<Settings | null>();
      harness.saveSettings.mockImplementation((next) => {
        harness.setSettings(next);
        return write.promise;
      });
      harness.controller.select("p");
      harness.controller.setName("P saved");

      const saving = harness.controller.saveDraft();
      harness.controller.select("q");
      harness.controller.setName("Q typing");
      harness.setStatus("saving");
      write.resolve(harness.current());
      await saving;

      // Against the saved P as the base, the default streams of Q would look changed by the
      // user, and the change of the other copy would be lost.
      harness.publish(
        withPreset(harness.current(), "q", { defaultStreams: "audioOnly" }),
      );

      const merged = view(harness.controller);
      expect(merged.draft?.id).toBe("q");
      expect(merged.draft?.name).toBe("Q typing");
      expect(merged.draft?.defaultStreams).toBe("audioOnly");
    });

    it("stays when the preset is missing, and the merge compares against it when the preset comes back", async () => {
      const initial = createSettings({
        presets: [createPreset("p"), createPreset("q")],
      });
      const harness = createHarness(initial);
      harness.controller.select("p");
      harness.controller.setName("Renamed");
      const draft = view(harness.controller).draft;

      const deleted = { ...initial, revision: 2, presets: [createPreset("q")] };
      harness.publish(deleted);
      expect(view(harness.controller).draft).toBe(draft);
      expect(view(harness.controller).dirty).toBe(true);

      harness.publish({
        ...initial,
        revision: 3,
        presets: [createPreset("q"), createPreset("p", { container: "mp4" })],
      });
      expect(view(harness.controller).draft?.name).toBe("Renamed");
      expect(view(harness.controller).draft?.container).toBe("mp4");

      // A save while the preset is missing adds it again.
      harness.publish({ ...deleted, revision: 4 });
      expect(await harness.controller.saveDraft()).toBe(true);
      const saved = harness.current().presets.find((preset) => preset.id === "p");
      expect(saved?.name).toBe("Renamed");
      expect(saved?.container).toBe("mp4");
    });
  });

  describe("a merge that makes the draft equal to the stored preset", () => {
    it("makes the draft clean, and notifies once with the clean view", () => {
      const initial = createSettings({ presets: [createPreset("p")] });
      const harness = createHarness(initial);
      harness.controller.select("p");
      harness.controller.setName("Same name");
      expect(view(harness.controller).dirty).toBe(true);
      const before = harness.views.length;

      harness.publish(
        withPreset(initial, "p", { name: "Same name", defaultStreams: "audioOnly" }),
      );

      expect(harness.views.length - before).toBe(1);
      const last = harness.views[harness.views.length - 1];
      expect(last.dirty).toBe(false);
      expect(last.canSave).toBe(false);
      expect(last.draft?.defaultStreams).toBe("audioOnly");
    });

    it("keeps the draft dirty while a text of the extra parameters field is pending", () => {
      const initial = createSettings({ presets: [createPreset("p")] });
      const harness = createHarness(initial);
      harness.controller.select("p");
      harness.controller.setName("Same name");
      harness.controller.setOptionsText("-g 60");

      harness.publish(withPreset(initial, "p", { name: "Same name" }));

      expect(view(harness.controller).dirty).toBe(true);
      expect(view(harness.controller).optionsTextPending).toBe(true);
    });

    // The other copy saved the frame rate that the user typed, and Rust stored it reduced. The
    // draft keeps the 60/2 that the user typed, which is the same stored value as 30/1.
    it.each([{ pending: false }, { pending: true }])(
      "compares a frame rate in another form by its stored value (text pending: $pending)",
      ({ pending }) => {
        const initial = createSettings({ presets: [createPreset("p")] });
        const harness = createHarness(initial);
        harness.controller.select("p");
        harness.controller.chooseFrameRate(OUTPUT_CUSTOM_VALUE);
        harness.controller.updateFrameRateField("n", "60");
        harness.controller.updateFrameRateField("d", "2");
        if (pending) {
          harness.controller.setOptionsText("-g 60");
        }

        harness.publish(withPreset(initial, "p", { frameRate: { n: 30, d: 1 } }));

        const after = view(harness.controller);
        expect(after.draft?.frameRate).toEqual({ n: 60, d: 2 });
        expect(after.dirty).toBe(pending);
        expect(after.optionsTextPending).toBe(pending);
      },
    );
  });

  describe("a clean draft", () => {
    // The document of the save holds 30/1, the reduced form of the 60/2 of the draft. The two
    // are the same stored value, so the draft does not load again, and the custom frame rate
    // that the user typed stays on screen.
    it("does not load again when the stored preset differs only in the reduced form of its frame rate", async () => {
      const harness = createHarness(createSettings({ presets: [createPreset("p")] }));
      harness.saveSettings.mockImplementation((next) => {
        const reduced = reduceFrameRates(next);
        harness.setSettings(reduced);
        return Promise.resolve(reduced);
      });
      harness.controller.select("p");
      harness.controller.chooseFrameRate(OUTPUT_CUSTOM_VALUE);
      harness.controller.updateFrameRateField("n", "60");
      harness.controller.updateFrameRateField("d", "2");
      const draft = view(harness.controller).draft;

      expect(await harness.controller.saveDraft()).toBe(true);
      expect(harness.current().presets[0].frameRate).toEqual({ n: 30, d: 1 });
      harness.publish(harness.current());

      const after = view(harness.controller);
      expect(after.dirty).toBe(false);
      expect(after.draft).toBe(draft);
      expect(after.draft?.frameRate).toEqual({ n: 60, d: 2 });
      expect(after.frameRateChoice).toBe(OUTPUT_CUSTOM_VALUE);
    });

    /** A saved draft with an open custom encoder, the notes of an import, and a typed gain. */
    async function savedWithEditorState() {
      const initial = createSettings({ presets: [createPreset("p")] });
      const harness = createHarness(initial);
      harness.controller.select("p");
      harness.controller.chooseEncoder("video", CUSTOM_ENCODER_VALUE);
      harness.controller.setEncoderName("video", "libmyencoder");
      harness.controller.updateAudioGain("-1.50");
      harness.controller.setOptionsText("-crf 18 -preset slow");
      expect(await harness.controller.saveDraft()).toBe(true);
      return harness;
    }

    it("keeps an open custom choice, the import notes, and the typed gain after a save", async () => {
      const harness = await savedWithEditorState();

      const saved = view(harness.controller);
      expect(saved.dirty).toBe(false);
      expect(saved.videoEncoderIsCustom).toBe(true);
      expect(saved.optionsNotes).toEqual([{ code: "movedToFields", flags: ["-crf"] }]);
      expect(saved.audioGainText).toBe("-1.50");

      // A later document that holds the same preset changes nothing either.
      harness.publish({
        ...harness.current(),
        revision: harness.current().revision + 1,
      });
      const after = view(harness.controller);
      expect(after.draft).toBe(saved.draft);
      expect(after.videoEncoderIsCustom).toBe(true);
      expect(after.optionsNotes).toEqual(saved.optionsNotes);
      expect(after.audioGainText).toBe("-1.50");
    });

    it("reloads when another copy changed its preset", async () => {
      const harness = await savedWithEditorState();

      harness.publish(withPreset(harness.current(), "p", { name: "Renamed there" }));

      const reloaded = view(harness.controller);
      expect(reloaded.draft?.name).toBe("Renamed there");
      expect(reloaded.draft?.videoEncoder).toBe("libmyencoder");
      expect(reloaded.dirty).toBe(false);
      expect(reloaded.videoEncoderIsCustom).toBe(false);
      expect(reloaded.optionsNotes).toEqual([]);
      expect(reloaded.audioGainText).toBe("-1.5");
    });

    it("clears when the document no longer holds its preset", async () => {
      const harness = await savedWithEditorState();

      harness.publish({
        ...harness.current(),
        revision: harness.current().revision + 1,
        presets: [],
      });

      expect(view(harness.controller).draft).toBeNull();
      expect(view(harness.controller).dirty).toBe(false);
    });
  });

  describe("the choices of the editor", () => {
    const customChoices: {
      unit: string;
      initial: Partial<Preset>;
      choose: (controller: PresetLibraryController) => void;
      stored: Partial<Preset>;
      isCustom: (view: PresetLibraryView) => boolean;
    }[] = [
      {
        unit: "videoEncoder",
        initial: {},
        choose: (controller) => {
          controller.chooseEncoder("video", CUSTOM_ENCODER_VALUE);
        },
        stored: { videoEncoder: "libx265" },
        isCustom: (current) => current.videoEncoderIsCustom,
      },
      {
        unit: "audioEncoder",
        initial: {},
        choose: (controller) => {
          controller.chooseEncoder("audio", CUSTOM_ENCODER_VALUE);
        },
        stored: { audioEncoder: "libopus", audioBitrate: 160 },
        isCustom: (current) => current.audioEncoderIsCustom,
      },
      {
        unit: "resolution",
        initial: { resolution: { w: 1920, h: 1080 } },
        choose: (controller) => {
          controller.chooseResolution(OUTPUT_CUSTOM_VALUE);
        },
        stored: { resolution: { w: 1280, h: 720 } },
        isCustom: (current) => current.resolutionChoice === OUTPUT_CUSTOM_VALUE,
      },
      {
        unit: "frameRate",
        initial: { frameRate: { n: 30, d: 1 } },
        choose: (controller) => {
          controller.chooseFrameRate(OUTPUT_CUSTOM_VALUE);
        },
        stored: { frameRate: { n: 25, d: 1 } },
        isCustom: (current) => current.frameRateChoice === OUTPUT_CUSTOM_VALUE,
      },
      {
        unit: "pixelFormat",
        initial: {},
        choose: (controller) => {
          controller.choosePixelFormat(PIXEL_FORMAT_CUSTOM_VALUE);
        },
        stored: { pixelFormat: "nv12" },
        isCustom: (current) => current.pixelFormatIsCustom,
      },
    ];

    it.each(customChoices)(
      "close the custom $unit when the unit takes the stored value",
      ({ initial, choose, stored, isCustom }) => {
        const settings = createSettings({ presets: [createPreset("p", initial)] });
        const harness = createHarness(settings);
        harness.controller.select("p");
        choose(harness.controller);
        harness.controller.setName("Renamed");
        expect(isCustom(view(harness.controller))).toBe(true);

        harness.publish(withPreset(settings, "p", stored));

        const merged = view(harness.controller);
        expect(isCustom(merged)).toBe(false);
        expect(merged.draft).toMatchObject(stored);
        expect(merged.draft?.name).toBe("Renamed");
      },
    );

    it("keep a custom choice whose value the user changed", () => {
      const settings = createSettings({ presets: [createPreset("p")] });
      const harness = createHarness(settings);
      harness.controller.select("p");
      harness.controller.chooseEncoder("video", CUSTOM_ENCODER_VALUE);
      harness.controller.setEncoderName("video", "libmyencoder");
      harness.controller.chooseResolution(OUTPUT_CUSTOM_VALUE);
      harness.controller.updateResolutionField("w", "1000");

      harness.publish(
        withPreset(settings, "p", {
          videoEncoder: "libx265",
          resolution: { w: 1280, h: 720 },
        }),
      );

      const merged = view(harness.controller);
      expect(merged.videoEncoderIsCustom).toBe(true);
      expect(merged.draft?.videoEncoder).toBe("libmyencoder");
      expect(merged.resolutionChoice).toBe(OUTPUT_CUSTOM_VALUE);
      expect(merged.draft?.resolution).toEqual({ w: 1000, h: 1080 });
    });
  });

  describe("the text of the gain field", () => {
    it("keeps the typed text when the gain of the draft stays", () => {
      const settings = createSettings({ presets: [createPreset("p")] });
      const harness = createHarness(settings);
      harness.controller.select("p");
      harness.controller.updateAudioGain("-1.50");

      harness.publish(
        withPreset(settings, "p", { audioGainTenthsDb: 30, name: "Other" }),
      );

      expect(view(harness.controller).draft?.audioGainTenthsDb).toBe(-15);
      expect(view(harness.controller).audioGainText).toBe("-1.50");
      expect(view(harness.controller).draft?.name).toBe("Other");
    });

    it("shows the stored gain when the gain takes the stored value", () => {
      const settings = createSettings({ presets: [createPreset("p")] });
      const harness = createHarness(settings);
      harness.controller.select("p");
      // The typed text gives the gain of the base, so the user did not change the gain.
      harness.controller.updateAudioGain("0.0");
      harness.controller.setName("Renamed");

      harness.publish(withPreset(settings, "p", { audioGainTenthsDb: -30 }));

      expect(view(harness.controller).draft?.audioGainTenthsDb).toBe(-30);
      expect(view(harness.controller).audioGainText).toBe("-3");
    });
  });

  describe("the extra parameters field", () => {
    it("shows the text of the merged draft, and clears the notes, when no text is pending", () => {
      const settings = createSettings({ presets: [createPreset("p")] });
      const harness = createHarness(settings);
      harness.controller.select("p");
      harness.controller.setOptionsText("-crf 18 -preset slow");
      expect(harness.controller.applyOptionsText()).toBe(true);
      expect(view(harness.controller).optionsNotes).not.toEqual([]);

      harness.publish(
        withPreset(settings, "p", {
          audioOptions: [{ name: "profile", value: "aac_low" }],
        }),
      );

      const merged = view(harness.controller);
      expect(merged.draft?.quality).toEqual({ kind: "crf", value: 18 });
      expect(merged.draft?.videoOptions).toEqual([{ name: "preset", value: "slow" }]);
      expect(merged.draft?.audioOptions).toEqual([
        { name: "profile", value: "aac_low" },
      ]);
      expect(merged.optionsText).toBe("-preset:v slow\n-profile:a aac_low");
      expect(merged.optionsTextPending).toBe(false);
      expect(merged.optionsNotes).toEqual([]);
      expect(merged.optionsErrors).toEqual([]);
    });

    // The user types `-crf 18` after `-g:v 60`, and a document arrives after the `1`. An import
    // at the merge would move CRF 1 into the quality field and rewrite the text, and the next
    // keystroke would then give `-g:v 608`.
    it("does not import a text that the user is still typing", () => {
      const settings = createSettings({
        presets: [createPreset("p", { videoOptions: [{ name: "g", value: "60" }] })],
      });
      const harness = createHarness(settings);
      harness.controller.select("p");
      expect(view(harness.controller).optionsText).toBe("-g:v 60");
      harness.controller.setOptionsText("-g:v 60\n-crf 1");

      harness.publish(
        withPreset(settings, "p", {
          audioOptions: [{ name: "profile", value: "aac_low" }],
        }),
      );

      let current = view(harness.controller);
      expect(current.optionsText).toBe("-g:v 60\n-crf 1");
      expect(current.optionsTextPending).toBe(true);
      expect(current.draft?.quality).toEqual({ kind: "crf", value: 20 });
      expect(current.draft?.audioOptions).toEqual([
        { name: "profile", value: "aac_low" },
      ]);
      expect(current.dirty).toBe(true);

      harness.controller.setOptionsText("-g:v 60\n-crf 18");
      expect(harness.controller.applyOptionsText()).toBe(true);

      current = view(harness.controller);
      expect(current.draft?.quality).toEqual({ kind: "crf", value: 18 });
      expect(current.draft?.videoOptions).toEqual([{ name: "g", value: "60" }]);
      // The text did not change the audio list, so the merged list stays.
      expect(current.draft?.audioOptions).toEqual([
        { name: "profile", value: "aac_low" },
      ]);
      expect(current.optionsText).toBe("-g:v 60\n-profile:a aac_low");
      expect(current.optionsNotes).toEqual([
        { code: "movedToFields", flags: ["-crf"] },
      ]);
    });

    // A pending text that does not import keeps its errors through the merge. When the user
    // completes it, the text holds an empty video list, as the text base does, so the draft
    // keeps the video list that the merge took from the other copy.
    it("keeps a text that does not import, and its import later keeps the option list the text did not change", () => {
      const settings = createSettings({ presets: [createPreset("p")] });
      const harness = createHarness(settings);
      harness.controller.select("p");
      harness.controller.setOptionsText("-b:a 192k -crf");
      expect(harness.controller.applyOptionsText()).toBe(false);
      const errors = view(harness.controller).optionsErrors;
      expect(errors).not.toEqual([]);

      const flac = withPreset(settings, "p", {
        audioEncoder: "flac",
        videoOptions: [{ name: "g", value: "60" }],
      });
      delete flac.presets[0].audioBitrate;
      harness.publish(flac);

      let current = view(harness.controller);
      expect(current.optionsText).toBe("-b:a 192k -crf");
      expect(current.optionsTextPending).toBe(true);
      expect(current.optionsErrors).toEqual(errors);
      expect(current.draft?.audioEncoder).toBe("flac");
      expect(current.draft?.videoOptions).toEqual([{ name: "g", value: "60" }]);

      harness.controller.setOptionsText("-b:a 192k -crf 18");
      expect(harness.controller.applyOptionsText()).toBe(true);

      current = view(harness.controller);
      expect(current.draft?.videoOptions).toEqual([{ name: "g", value: "60" }]);
      expect(current.draft?.quality).toEqual({ kind: "crf", value: 18 });
      // The import goes into the merged draft: the encoder of the other copy stays, and the
      // bitrate that the text names takes the value of the text.
      expect(current.draft?.audioEncoder).toBe("flac");
      expect(current.draft?.audioBitrate).toBe(192);
      expect(current.optionsText).toBe("-g:v 60");
    });

    it("imports a pending text when the save starts, and keeps the option list of the other copy", async () => {
      const settings = createSettings({ presets: [createPreset("p")] });
      const harness = createHarness(settings);
      harness.controller.select("p");
      harness.controller.setOptionsText("-crf 18");

      const other = withPreset(settings, "p", {
        audioOptions: [{ name: "profile", value: "aac_low" }],
      });
      harness.publish(other);
      expect(await harness.controller.saveDraft()).toBe(true);

      const saved = harness.saveSettings.mock.calls[0]?.[0].presets[0];
      expect(saved?.quality).toEqual({ kind: "crf", value: 18 });
      expect(saved?.audioOptions).toEqual([{ name: "profile", value: "aac_low" }]);
    });

    // The checks of the import read the draft, so a field that the user changed while the text
    // was pending counts. Against a copy of the draft from the moment the text became pending,
    // the second Apply would fail again.
    it("checks the text against the quality kind that the user chose after typing it", () => {
      const settings = createSettings({
        presets: [createPreset("p", { quality: { kind: "bitrate", value: 8000 } })],
      });
      const harness = createHarness(settings);
      harness.controller.select("p");
      harness.controller.setOptionsText("-b:v 0");

      expect(harness.controller.applyOptionsText()).toBe(false);
      expect(view(harness.controller).optionsErrors.map((error) => error.code)).toEqual(
        ["zeroBitrate"],
      );

      harness.controller.setQualityKind("cq");
      expect(harness.controller.applyOptionsText()).toBe(true);

      const applied = view(harness.controller);
      expect(applied.draft?.quality.kind).toBe("cq");
      expect(applied.optionsNotes).toEqual([{ code: "zeroBitrateCq" }]);
      expect(applied.optionsTextPending).toBe(false);
    });

    // The text names the bitrate only. Against a copy of the draft from the moment the text
    // became pending, the import would see the encoder and the bitrate change together, and
    // would put AAC back over the encoder that the user chose.
    it("keeps the encoder that the user chose after typing a bitrate, when the save imports the text", async () => {
      const settings = createSettings({ presets: [createPreset("p")] });
      const harness = createHarness(settings);
      harness.controller.select("p");
      harness.controller.setOptionsText("-b:a 192k");
      harness.controller.chooseEncoder("audio", "libopus");

      expect(await harness.controller.saveDraft()).toBe(true);

      const saved = harness.saveSettings.mock.calls[0]?.[0].presets[0];
      expect(saved?.audioEncoder).toBe("libopus");
      expect(saved?.audioBitrate).toBe(192);
      expect(view(harness.controller).draft?.audioEncoder).toBe("libopus");
    });

    it("takes the option list of the text when the text changed it, also over a merged list", () => {
      const settings = createSettings({ presets: [createPreset("p")] });
      const harness = createHarness(settings);
      harness.controller.select("p");
      harness.controller.setOptionsText("-profile:a aac_he");
      harness.publish(
        withPreset(settings, "p", {
          audioOptions: [{ name: "profile", value: "aac_low" }],
          videoOptions: [{ name: "g", value: "60" }],
        }),
      );

      expect(harness.controller.applyOptionsText()).toBe(true);

      const applied = view(harness.controller);
      expect(applied.draft?.audioOptions).toEqual([
        { name: "profile", value: "aac_he" },
      ]);
      expect(applied.draft?.videoOptions).toEqual([{ name: "g", value: "60" }]);
    });

    it("takes a new text base at the first change after a merge rendered the field", () => {
      const settings = createSettings({ presets: [createPreset("p")] });
      const harness = createHarness(settings);
      harness.controller.select("p");
      harness.controller.setName("Renamed");
      harness.publish(
        withPreset(settings, "p", {
          audioOptions: [{ name: "profile", value: "aac_low" }],
        }),
      );
      expect(view(harness.controller).optionsText).toBe("-profile:a aac_low");

      // The user removes the option of the other copy. Against a text base from before the
      // merge, the audio list would look unchanged by the text, and the option would stay.
      harness.controller.setOptionsText("");
      expect(harness.controller.applyOptionsText()).toBe(true);

      expect(view(harness.controller).draft?.audioOptions).toEqual([]);
      expect(view(harness.controller).optionsText).toBe("");
    });
  });
});

/**
 * One settings file in memory, with the compare-and-swap of ADR 013: a save is refused with
 * `settingsConflict` unless it carries the revision on disk, and the file then holds the
 * document at the next revision. Each read and each write copies the document, as the IPC
 * boundary does.
 */
function createSettingsFile(initial: Settings) {
  let onDisk: Settings = structuredClone(initial);
  return {
    read: (): Settings => structuredClone(onDisk),
    /**
     * The commands of one window. A save waits for `gate` when the test passes one, and Rust
     * checks the revision only when the save arrives.
     */
    commands(gate?: () => Promise<void>) {
      return {
        loadSettings: () =>
          Promise.resolve({ settings: structuredClone(onDisk), seeded: false }),
        saveSettings: async (next: Settings): Promise<Settings> => {
          await gate?.();
          if (next.revision !== onDisk.revision) {
            throw new SettingsError({ code: "settingsConflict" });
          }
          onDisk = structuredClone({ ...next, revision: next.revision + 1 });
          return structuredClone(onDisk);
        },
        // No preset of these tests is a seed, so a restore keeps the library as it is on disk.
        restoreDefaultPresets: (): Promise<Settings> => {
          onDisk = { ...onDisk, revision: onDisk.revision + 1 };
          return Promise.resolve(structuredClone(onDisk));
        },
      };
    },
  };
}

type SettingsFile = ReturnType<typeof createSettingsFile>;

/** A gate that holds the saves of one window until the test opens it. */
function createGate() {
  const opened = createDeferred<void>();
  return { wait: () => opened.promise, open: () => opened.resolve() };
}

/**
 * The Settings window of one copy: a real settings store on `file`, and a real preset library
 * controller on that store, wired with the subscription of `PresetLibrarySection`.
 */
async function openSettingsWindow(file: SettingsFile, gate?: () => Promise<void>) {
  const store = createSettingsStore(file.commands(gate));
  const controller = createPresetLibraryController({
    getSettings: () => store.getState().settings,
    getSettingsStatus: () => store.getState().status,
    saveSettings: (next) => store.getState().saveSettings(next),
    restoreDefaultPresets: () => store.getState().restoreDefaultPresets(),
  });
  subscribeControllerToStore(controller, store);
  await store.getState().loadSettings();
  return { store, controller };
}

/** Another window or another copy: a store that reads the file, and writes `change` to it. */
async function writeFromElsewhere(
  file: SettingsFile,
  change: (settings: Settings) => Settings,
): Promise<Settings> {
  const other = createSettingsStore(file.commands());
  await other.getState().loadSettings();
  const settings = other.getState().settings;
  if (settings === null) {
    throw new Error("the other window has no settings");
  }
  const saved = await other.getState().saveSettings(change(settings));
  if (saved === null) {
    throw new Error("the save of the other window failed");
  }
  return saved;
}

/** Copy B changes fields of the stored preset `id` and saves the document. */
function saveFromOtherCopy(file: SettingsFile, id: string, patch: Partial<Preset>) {
  return writeFromElsewhere(file, (settings) => {
    const preset = settings.presets.find((candidate) => candidate.id === id);
    if (preset === undefined) {
      throw new Error(`no preset ${id}`);
    }
    return updatePreset(settings, { ...preset, ...patch });
  });
}

// The subscription of `PresetLibrarySection`, on a real store. The controller is a spy, so the
// test sees each document that reaches `syncFromSettings`, with its status.
describe("subscribeControllerToStore", () => {
  it("passes each new document, and the document that the store holds when it leaves saving", async () => {
    const file = createSettingsFile(createSettings({ presets: [createPreset("p")] }));
    const gate = createGate();
    const store = createSettingsStore(file.commands(gate.wait));
    await store.getState().loadSettings();
    const loaded = store.getState().settings;
    if (loaded === null) {
      throw new Error("no settings");
    }
    const controller = { syncFromSettings: vi.fn() };
    const unsubscribe = subscribeControllerToStore(controller, store);
    expect(controller.syncFromSettings.mock.calls).toEqual([[loaded, "ready"]]);

    // The store publishes the document of a save with the status `saving`.
    const next: Settings = { ...loaded, ffmpegPath: "/opt/ffmpeg" };
    const saving = store.getState().saveSettings(next);
    expect(controller.syncFromSettings).toHaveBeenLastCalledWith(next, "saving");
    expect(controller.syncFromSettings).toHaveBeenCalledTimes(2);

    // `reportError` during the save keeps the document, so the store leaves `saving` with the
    // same object. The controller ignored it while the store was saving, so it gets it now.
    store.getState().reportError(new Error("the dialog failed"));
    expect(store.getState().settings).toBe(next);
    expect(controller.syncFromSettings).toHaveBeenLastCalledWith(next, "error");
    expect(controller.syncFromSettings).toHaveBeenCalledTimes(3);

    gate.open();
    expect(await saving).not.toBeNull();
    expect(controller.syncFromSettings).toHaveBeenLastCalledWith(
      store.getState().settings,
      "ready",
    );
    expect(controller.syncFromSettings).toHaveBeenCalledTimes(4);

    // A change of the status alone does not pass the document again.
    const restoring = store.getState().restoreDefaultPresets();
    expect(store.getState().status).toBe("saving");
    expect(controller.syncFromSettings).toHaveBeenCalledTimes(4);
    await restoring;
    expect(controller.syncFromSettings).toHaveBeenCalledTimes(5);

    unsubscribe();
    store
      .getState()
      .adoptExternal({ ...file.read(), revision: file.read().revision + 1 });
    expect(controller.syncFromSettings).toHaveBeenCalledTimes(5);
  });
});

describe("ADR 088: two copies of QuipClip on one settings file", () => {
  // The order of events in the context of ADR 088: both copies open the preset, each edits it
  // through its own editor, and B saves first.
  it("merges the change of the other copy after a conflict, and the next save keeps both", async () => {
    const file = createSettingsFile(
      createSettings({ presets: [createPreset("p")], activePresetId: "p" }),
    );
    const a = await openSettingsWindow(file);
    const b = await openSettingsWindow(file);
    a.controller.select("p");
    b.controller.select("p");

    a.controller.setName("Renamed in A");
    b.controller.setDefaultStreams("audioOnly");
    expect(await b.controller.saveDraft()).toBe(true);
    await flush();
    expect(b.controller.getView().dirty).toBe(false);

    expect(await a.controller.saveDraft()).toBe(false);
    await flush();
    expect(a.store.getState().error?.code).toBe("settingsConflict");

    const merged = a.controller.getView();
    expect(merged.draft?.name).toBe("Renamed in A");
    expect(merged.draft?.defaultStreams).toBe("audioOnly");
    expect(merged.dirty).toBe(true);

    expect(await a.controller.saveDraft()).toBe(true);
    await flush();
    const onDisk = file.read().presets[0];
    expect(onDisk.name).toBe("Renamed in A");
    expect(onDisk.defaultStreams).toBe("audioOnly");
    expect(a.controller.getView().dirty).toBe(false);
  });

  // ADR 088: the refused save ends with a clean draft, because no unsaved change remains. The
  // switch or the close that the prompt for unsaved changes held back does not run by itself.
  it("makes the draft clean when both copies made the same edit, and the refused save does not let the user leave", async () => {
    const file = createSettingsFile(createSettings({ presets: [createPreset("p")] }));
    const a = await openSettingsWindow(file);
    const b = await openSettingsWindow(file);
    a.controller.select("p");
    b.controller.select("p");

    a.controller.setName("Same name");
    b.controller.setName("Same name");
    expect(await b.controller.saveDraft()).toBe(true);
    await flush();

    expect(await a.controller.saveDraftBeforeLeaving()).toBe(false);
    await flush();

    const after = a.controller.getView();
    expect(a.store.getState().error?.code).toBe("settingsConflict");
    expect(after.draft?.name).toBe("Same name");
    expect(after.dirty).toBe(false);
    expect(file.read().presets[0].name).toBe("Same name");
  });

  it("keeps an edit made while the refused save was in flight", async () => {
    const file = createSettingsFile(createSettings({ presets: [createPreset("p")] }));
    const gate = createGate();
    const a = await openSettingsWindow(file, gate.wait);

    a.controller.select("p");
    a.controller.setName("Renamed in A");
    await saveFromOtherCopy(file, "p", { defaultStreams: "audioOnly" });

    const saving = a.controller.saveDraft();
    a.controller.setContainer("mp4");
    gate.open();
    expect(await saving).toBe(false);
    await flush();

    const merged = a.controller.getView().draft;
    expect(merged?.name).toBe("Renamed in A");
    expect(merged?.container).toBe("mp4");
    expect(merged?.defaultStreams).toBe("audioOnly");

    expect(await a.controller.saveDraft()).toBe(true);
    await flush();
    expect(file.read().presets[0]).toMatchObject({
      name: "Renamed in A",
      container: "mp4",
      defaultStreams: "audioOnly",
    });
  });

  describe("a document of the main window that holds the change of the other copy", () => {
    const library = () =>
      createSettings({
        presets: [createPreset("p"), createPreset("q")],
        activePresetId: "p",
      });

    it("merges when it arrives while the Settings window is idle", async () => {
      const file = createSettingsFile(library());
      const a = await openSettingsWindow(file);
      a.controller.select("p");
      a.controller.setName("Renamed in A");

      await saveFromOtherCopy(file, "p", { defaultStreams: "audioOnly" });
      // The main window of copy A reads the file, and writes only the default preset.
      const fromMain = await writeFromElsewhere(file, (settings) =>
        setActivePreset(settings, "q"),
      );
      a.store.getState().adoptExternal(fromMain);

      const merged = a.controller.getView();
      expect(merged.draft?.name).toBe("Renamed in A");
      expect(merged.draft?.defaultStreams).toBe("audioOnly");
      expect(merged.dirty).toBe(true);

      expect(await a.controller.saveDraft()).toBe(true);
      await flush();
      const onDisk = file.read();
      expect(onDisk.activePresetId).toBe("q");
      expect(onDisk.presets[0]).toMatchObject({
        name: "Renamed in A",
        defaultStreams: "audioOnly",
      });
    });

    it("merges when it arrives while a save is in flight, and the rollback publishes it", async () => {
      const file = createSettingsFile(library());
      const gate = createGate();
      const a = await openSettingsWindow(file, gate.wait);
      a.controller.select("p");
      a.controller.setName("Renamed in A");
      await saveFromOtherCopy(file, "p", { defaultStreams: "audioOnly" });

      const saving = a.controller.saveDraft();
      const fromMain = await writeFromElsewhere(file, (settings) =>
        setActivePreset(settings, "q"),
      );
      a.store.getState().adoptExternal(fromMain);
      gate.open();
      expect(await saving).toBe(false);
      await flush();

      const merged = a.controller.getView();
      expect(merged.draft?.name).toBe("Renamed in A");
      expect(merged.draft?.defaultStreams).toBe("audioOnly");
      expect(merged.dirty).toBe(true);

      expect(await a.controller.saveDraft()).toBe(true);
      await flush();
      const onDisk = file.read();
      expect(onDisk.activePresetId).toBe("q");
      expect(onDisk.presets[0]).toMatchObject({
        name: "Renamed in A",
        defaultStreams: "audioOnly",
      });
    });
  });

  // The user saves a rename, and clears the FFmpeg path in another tab before the save settles.
  // The path write is built on the optimistic document, which holds the rename. The preset
  // save is refused, and the store skips its rollback, because the path write is newer. A merge
  // against the optimistic document would make the draft clean, and the rollback of the path
  // write would then load the draft without the rename.
  it("merges no document that the store published while saving", async () => {
    const file = createSettingsFile(
      createSettings({ presets: [createPreset("p")], ffmpegPath: "/opt/ffmpeg" }),
    );
    const gate = createGate();
    const a = await openSettingsWindow(file, gate.wait);
    a.controller.select("p");
    a.controller.setName("Renamed in A");
    await saveFromOtherCopy(file, "p", { defaultStreams: "audioOnly" });

    const saving = a.controller.saveDraft();
    const optimistic = a.store.getState().settings;
    if (optimistic === null) {
      throw new Error("no settings");
    }
    const withoutPath: Settings = { ...optimistic };
    delete withoutPath.ffmpegPath;
    const clearingPath = a.store.getState().saveSettings(withoutPath);
    gate.open();
    expect(await saving).toBe(false);
    expect(await clearingPath).toBeNull();
    await flush();

    const merged = a.controller.getView();
    expect(merged.draft?.name).toBe("Renamed in A");
    expect(merged.draft?.defaultStreams).toBe("audioOnly");
    expect(merged.dirty).toBe(true);
  });

  describe("Restore Built-in Presets over a dirty draft", () => {
    it("merges the change of the other copy that the restore read", async () => {
      const file = createSettingsFile(createSettings({ presets: [createPreset("p")] }));
      const a = await openSettingsWindow(file);
      a.controller.select("p");
      a.controller.setName("Renamed in A");
      await saveFromOtherCopy(file, "p", { defaultStreams: "audioOnly" });

      expect(await a.controller.restoreDefaults()).toBe(true);

      const merged = a.controller.getView();
      expect(merged.draft?.name).toBe("Renamed in A");
      expect(merged.draft?.defaultStreams).toBe("audioOnly");
      expect(merged.dirty).toBe(true);
    });

    it("keeps the draft when the other copy deleted its preset, and a save adds it again", async () => {
      const file = createSettingsFile(
        createSettings({ presets: [createPreset("p"), createPreset("q")] }),
      );
      const a = await openSettingsWindow(file);
      a.controller.select("p");
      a.controller.setName("Renamed in A");
      await writeFromElsewhere(file, (settings) => ({
        ...settings,
        presets: settings.presets.filter((preset) => preset.id !== "p"),
      }));

      expect(await a.controller.restoreDefaults()).toBe(true);

      const kept = a.controller.getView();
      expect(kept.selectedPresetId).toBe("p");
      expect(kept.draft?.name).toBe("Renamed in A");
      expect(kept.dirty).toBe(true);

      expect(await a.controller.saveDraft()).toBe(true);
      await flush();
      expect(file.read().presets.map((preset) => preset.id)).toEqual(["q", "p"]);
    });
  });
});
