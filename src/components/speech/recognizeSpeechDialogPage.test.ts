/**
 * The read of the settings at the open of the Recognize Speech dialog (ADR 085, "Recognize
 * Speech…"): the dialog reads the settings when the page has no settings document, and shows the
 * read and its failure apart from a missing preset. The dialog and the open step of Export use
 * one rule of the settings store (`loadSettingsIfMissing`): while a read runs, neither starts a
 * second read, and Export waits for the read that runs.
 */

import { invoke } from "@tauri-apps/api/core";
import { describe, expect, it, vi } from "vitest";
import { runExportFlow } from "@/components/layout/exportFlowController";
import { createSettingsStore, settingsStore } from "@/features/settings/store";
import { SettingsError, type LoadSettingsResult } from "@/features/settings/types";
import { createRecognitionResultStore } from "@/features/speech/result";
import { recognitionPresetOf, recognitionPresetStateOf } from "./recognitionRequestNow";
import {
  createRecognizeSpeechDialog,
  createRecognizeSpeechDialogStore,
} from "./recognizeSpeechDialogController";
import { loadSettingsWhenMissing } from "./recognizeSpeechDialogPage";
import { testSettings } from "./speechTestSupport";

// The settings store of the page reads the settings file through this command.
vi.mock("@tauri-apps/api/core", () => ({
  invoke: vi.fn(),
}));

/** A promise and the functions that settle it. */
function deferred<T>() {
  let resolve!: (value: T) => void;
  let reject!: (error: unknown) => void;
  const promise = new Promise<T>((onResolve, onReject) => {
    resolve = onResolve;
    reject = onReject;
  });
  return { promise, resolve, reject };
}

/** A dialog whose open reads the settings of `settings` as the dialog of the page does. */
function dialogOver(settings: ReturnType<typeof createSettingsStore>) {
  return createRecognizeSpeechDialog({
    store: createRecognizeSpeechDialogStore(),
    isSupported: () => true,
    readNow: () => {
      throw new Error("the test clicks no Recognize");
    },
    loadMissingSettings: () => {
      loadSettingsWhenMissing(settings);
    },
    refreshEngines: () => undefined,
    results: createRecognitionResultStore(),
    start: () => {
      throw new Error("the test starts no job");
    },
    storeLanguage: () => undefined,
    openSpeechSettings: () => undefined,
  });
}

/** The state of the preset that the dialog shows for the settings store `store`. */
function presetStateOf(store: ReturnType<typeof createSettingsStore>) {
  const { settings, status } = store.getState();
  return recognitionPresetStateOf(settings, status, recognitionPresetOf(settings));
}

describe("the read of the settings at the open of the dialog", () => {
  it("reads the settings when the page has none, and the dialog shows the read and then the preset", async () => {
    const read = deferred<LoadSettingsResult>();
    const load = vi.fn(() => read.promise);
    const store = createSettingsStore({ loadSettings: load });
    expect(presetStateOf(store)).toBe("loading");
    loadSettingsWhenMissing(store);
    // The store sets the status at once, and calls the read from its queue.
    expect(store.getState().status).toBe("loading");
    expect(presetStateOf(store)).toBe("loading");
    await vi.waitFor(() => {
      expect(load).toHaveBeenCalledTimes(1);
    });
    read.resolve({ settings: testSettings(), seeded: false });
    await vi.waitFor(() => {
      expect(store.getState().status).toBe("ready");
    });
    expect(presetStateOf(store)).toBe("ready");
  });

  it("shows a read that failed apart from a missing preset, and reads again at the next open", async () => {
    const load = vi.fn(() => Promise.reject(new SettingsError({ code: "readFailed" })));
    const store = createSettingsStore({ loadSettings: load });
    loadSettingsWhenMissing(store);
    await vi.waitFor(() => {
      expect(store.getState().status).toBe("error");
    });
    expect(store.getState().settings).toBeNull();
    expect(presetStateOf(store)).toBe("failed");
    loadSettingsWhenMissing(store);
    expect(presetStateOf(store)).toBe("loading");
    await vi.waitFor(() => {
      expect(load).toHaveBeenCalledTimes(2);
    });
    await vi.waitFor(() => {
      expect(store.getState().status).toBe("error");
    });
  });

  it("reuses a read that runs: a close and a new open during it start no second read", async () => {
    // Read A succeeds with revision 1. A second read would fail.
    const readA = deferred<LoadSettingsResult>();
    const load = vi
      .fn<() => Promise<LoadSettingsResult>>()
      .mockImplementationOnce(() => readA.promise)
      .mockImplementation(() =>
        Promise.reject(new SettingsError({ code: "readFailed" })),
      );
    const store = createSettingsStore({ loadSettings: load });
    const dialog = dialogOver(store);
    dialog.open();
    // The Settings window writes revision 2 while read A runs, and the main window adopts it.
    store.getState().adoptExternal({ ...testSettings(), revision: 2 });
    dialog.close();
    dialog.open();
    readA.resolve({ settings: testSettings(), seeded: false });
    await vi.waitFor(() => {
      expect(store.getState().status).toBe("ready");
    });
    await new Promise<void>((resolve) => setTimeout(resolve, 0));
    expect(load).toHaveBeenCalledTimes(1);
    expect(store.getState().settings?.revision).toBe(2);
    expect(presetStateOf(store)).toBe("ready");
  });

  it("keeps a document that another window wrote during a read that failed, and uses it", async () => {
    const readA = deferred<LoadSettingsResult>();
    const load = vi.fn(() => readA.promise);
    const store = createSettingsStore({ loadSettings: load });
    const dialog = dialogOver(store);
    dialog.open();
    store.getState().adoptExternal({ ...testSettings(), revision: 2 });
    dialog.close();
    dialog.open();
    readA.reject(new SettingsError({ code: "readFailed" }));
    await vi.waitFor(() => {
      expect(store.getState().status).toBe("error");
    });
    expect(load).toHaveBeenCalledTimes(1);
    expect(store.getState().settings?.revision).toBe(2);
    // The failure shows only with no document.
    expect(presetStateOf(store)).toBe("ready");
  });

  it("shares the read with the open step of Export, which waits for it, and keeps a document that came during it", async () => {
    // The stores of the page, with the defaults of Export. Read A succeeds with revision 1. A
    // second read would fail.
    settingsStore.getState().reset();
    const readA = deferred<unknown>();
    const invokeMock = vi.mocked(invoke);
    invokeMock.mockReset();
    let reads = 0;
    invokeMock.mockImplementation((command) => {
      if (command !== "load_settings") {
        return Promise.reject(new Error(`unexpected command ${command}`));
      }
      reads += 1;
      return reads === 1
        ? readA.promise
        : Promise.reject(new SettingsError({ code: "readFailed" }));
    });
    // Recognize Speech opens, and starts read A.
    const dialog = dialogOver(settingsStore);
    dialog.open();
    // The Settings window writes revision 2, and the main window adopts it while A runs.
    settingsStore.getState().adoptExternal({ ...testSettings(), revision: 2 });
    dialog.close();
    // The store shows the adopted document only when read A settles, so Export finds no
    // document and asks for a read.
    expect(settingsStore.getState().settings).toBeNull();
    // Export opens with no media, so it stops after the read of the settings.
    const reportError = vi.fn();
    const exported = runExportFlow({
      setModalOpen: vi.fn(),
      filterName: "Video Files",
      audioFilterName: "Audio Files",
      getExportState: () => ({ status: "idle", tracking: false }),
      getMedia: () => null,
      reportError,
      publishScope: () => undefined,
    });
    await new Promise<void>((resolve) => setTimeout(resolve, 0));
    // Export waits for read A.
    expect(reportError).not.toHaveBeenCalled();
    readA.resolve({ settings: testSettings(), seeded: false });
    await exported;
    expect(reportError).toHaveBeenCalledWith(
      expect.objectContaining({ code: "sourceNotFound" }),
    );
    expect(reads).toBe(1);
    expect(settingsStore.getState()).toMatchObject({ status: "ready", error: null });
    expect(settingsStore.getState().settings?.revision).toBe(2);
    expect(presetStateOf(settingsStore)).toBe("ready");
    settingsStore.getState().reset();
  });

  it("does not read the settings when the page has a document, also with no preset", async () => {
    const load = vi.fn(() =>
      Promise.resolve({ settings: testSettings(), seeded: false }),
    );
    for (const settings of [testSettings(), testSettings([])]) {
      const store = createSettingsStore(
        { loadSettings: load },
        { settings, status: "ready" },
      );
      loadSettingsWhenMissing(store);
      expect(store.getState().status).toBe("ready");
    }
    await new Promise<void>((resolve) => setTimeout(resolve, 0));
    expect(load).not.toHaveBeenCalled();
    const empty = createSettingsStore(
      { loadSettings: load },
      {
        settings: testSettings([]),
        status: "ready",
      },
    );
    expect(presetStateOf(empty)).toBe("none");
  });
});
