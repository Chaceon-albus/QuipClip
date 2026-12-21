import { readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
import { afterEach, describe, expect, it, vi } from "vitest";
import {
  createSpeechEnginePreferenceStore,
  speechEnginePreferenceStore,
} from "@/features/speech/enginePreference";
import { SPEECH_ENGINE_CHOICES } from "@/features/speech/types";
import { LANGUAGE_PREFERENCES } from "@/i18n";
import { BACKEND_COMMANDS, type EventSubscribe, type InvokeFn } from "@/lib/ipc";
import { THEME_PREFERENCES } from "@/lib/theme";
import { TIMECODE_FORMATS } from "@/lib/timecode";
import {
  AUTOSAVE_COUNTS,
  autosaveCountPreferenceStore,
  createAutosaveCountPreferenceStore,
} from "./autosaveCountPreference";
import {
  applyPreferenceChange,
  broadcastLanguagePreference,
  broadcastPreferenceChange,
  changeAutosaveCount,
  changeSpeechEngine,
  changeThemePreference,
  changeTimecodeFormat,
  startPreferenceSync,
  validatePreferenceChangedPayload,
  type PreferenceTargets,
} from "./preferenceSync";
import { createThemePreferenceStore, themePreferenceStore } from "./themePreference";
import {
  createTimecodePreferenceStore,
  timecodePreferenceStore,
} from "./timecodePreference";

/** Reads a `const <name>: &[&str] = &[...]` list of `src-tauri/src/commands/preferences.rs`. */
function readRustValues(name: string): string[] {
  const source = readFileSync(
    fileURLToPath(
      new URL("../../../src-tauri/src/commands/preferences.rs", import.meta.url),
    ),
    "utf8",
  );
  const match = new RegExp(`const ${name}: &\\[&str\\] = &\\[([^\\]]*)\\];`).exec(
    source,
  );
  expect(match, name).not.toBeNull();
  return Array.from(match![1].matchAll(/"([^"]+)"/g), (value) => value[1]);
}

/** The values that `broadcast_preference` takes for each key, read from the Rust source. */
const RUST_VALUES: Readonly<Record<string, readonly string[]>> = {
  theme: readRustValues("THEME_VALUES"),
  language: readRustValues("LANGUAGE_VALUES"),
  timecodeFormat: readRustValues("TIMECODE_FORMAT_VALUES"),
  autosaveCount: readRustValues("AUTOSAVE_COUNT_VALUES"),
  speechEngine: readRustValues("SPEECH_ENGINE_VALUES"),
};

/**
 * A fake of Tauri for windows that hold the capability of the Settings window: a page can
 * listen and invoke, and it has no emit at all. The invoke of each window stands for Rust:
 * `broadcast_preference` checks the key and the value as the command does, and sends the event
 * to every listener, the listener of the calling window included, with the label of the
 * calling window. Every other command is refused, as a command that the capability does not
 * grant is.
 */
function createTauri() {
  const listeners = new Set<(payload: unknown) => void>();
  const sent: unknown[] = [];
  const deliver = (payload: unknown) => {
    sent.push(payload);
    for (const listener of listeners) {
      listener(payload);
    }
  };
  const subscribe: EventSubscribe = (handler) => {
    listeners.add(handler);
    return Promise.resolve(() => {
      listeners.delete(handler);
    });
  };
  const calls: { label: string; cmd: string; args?: Record<string, unknown> }[] = [];
  const invokeAs =
    (label: string): InvokeFn =>
    <T>(cmd: string, args?: Record<string, unknown>): Promise<T> => {
      calls.push({ label, cmd, args });
      if (cmd !== BACKEND_COMMANDS.BROADCAST_PREFERENCE) {
        return Promise.reject(new Error(`${cmd} not allowed`));
      }
      const key = String(args?.key);
      const value = String(args?.value);
      if (!(RUST_VALUES[key] ?? []).includes(value)) {
        return Promise.reject(new Error("invalidPreference"));
      }
      deliver({ key, value, origin: label });
      return Promise.resolve(null as T);
    };
  return { subscribe, deliver, sent, calls, invokeAs };
}

function createTargets() {
  return {
    applyTheme: vi.fn<PreferenceTargets["applyTheme"]>(),
    applyLanguage: vi.fn<PreferenceTargets["applyLanguage"]>(),
    applyTimecodeFormat: vi.fn<PreferenceTargets["applyTimecodeFormat"]>(),
    applyAutosaveCount: vi.fn<PreferenceTargets["applyAutosaveCount"]>(),
    applySpeechEngine: vi.fn<PreferenceTargets["applySpeechEngine"]>(),
    reloadSpeechEngine: vi.fn<PreferenceTargets["reloadSpeechEngine"]>(),
  } satisfies PreferenceTargets;
}

async function flushPromises(): Promise<void> {
  await Promise.resolve();
  await Promise.resolve();
}

/** A storage that both windows of a test share. */
function memoryStorage(initial: Record<string, string>) {
  const data = new Map(Object.entries(initial));
  return {
    getItem: (key: string) => data.get(key) ?? null,
    setItem: (key: string, value: string) => {
      data.set(key, value);
    },
  };
}

/** The targets of a window whose engine store is `engine`. */
function engineTargets(
  engine: ReturnType<typeof createSpeechEnginePreferenceStore>,
): PreferenceTargets {
  return {
    ...createTargets(),
    applySpeechEngine: (value) => {
      engine.getState().adoptEngine(value);
    },
    reloadSpeechEngine: () => {
      engine.getState().reloadEngine();
    },
  };
}

afterEach(() => {
  themePreferenceStore.getState().setPreference("system");
  timecodePreferenceStore.getState().setFormat("frames");
  autosaveCountPreferenceStore.getState().setCount("20");
  speechEnginePreferenceStore.getState().setEngine("automatic");
});

describe("validatePreferenceChangedPayload", () => {
  it("reads each preference with a value that it takes", () => {
    expect(
      validatePreferenceChangedPayload({
        key: "theme",
        value: "dark",
        origin: "settings",
      }),
    ).toEqual({ key: "theme", value: "dark", origin: "settings" });
    expect(
      validatePreferenceChangedPayload({
        key: "language",
        value: "zh-CN",
        origin: "settings",
      }),
    ).toEqual({ key: "language", value: "zh-CN", origin: "settings" });
    expect(
      validatePreferenceChangedPayload({
        key: "timecodeFormat",
        value: "milliseconds",
        origin: "settings",
      }),
    ).toEqual({ key: "timecodeFormat", value: "milliseconds", origin: "settings" });
    expect(
      validatePreferenceChangedPayload({
        key: "autosaveCount",
        value: "50",
        origin: "settings",
      }),
    ).toEqual({ key: "autosaveCount", value: "50", origin: "settings" });
    for (const value of SPEECH_ENGINE_CHOICES) {
      expect(
        validatePreferenceChangedPayload({
          key: "speechEngine",
          value,
          origin: "settings",
        }),
      ).toEqual({ key: "speechEngine", value, origin: "settings" });
    }
  });

  it("refuses an unknown preference, a value it does not take, and a missing window", () => {
    expect(validatePreferenceChangedPayload(null)).toBeNull();
    expect(
      validatePreferenceChangedPayload({
        key: "muted",
        value: true,
        origin: "settings",
      }),
    ).toBeNull();
    expect(
      validatePreferenceChangedPayload({
        key: "theme",
        value: "blue",
        origin: "settings",
      }),
    ).toBeNull();
    expect(
      validatePreferenceChangedPayload({
        key: "language",
        value: "fr",
        origin: "settings",
      }),
    ).toBeNull();
    expect(
      validatePreferenceChangedPayload({
        key: "timecodeFormat",
        value: "seconds",
        origin: "settings",
      }),
    ).toBeNull();
    for (const value of ["1", "200", "020", "20.0", " 20", "", 20]) {
      expect(
        validatePreferenceChangedPayload({
          key: "autosaveCount",
          value,
          origin: "settings",
        }),
      ).toBeNull();
    }
    for (const value of ["apple", "AppleSpeech", "fun_asr_nano", "", "system", null]) {
      expect(
        validatePreferenceChangedPayload({
          key: "speechEngine",
          value,
          origin: "settings",
        }),
      ).toBeNull();
    }
    expect(
      validatePreferenceChangedPayload({ key: "theme", value: "dark" }),
    ).toBeNull();
    expect(
      validatePreferenceChangedPayload({ key: "theme", value: "dark", origin: "" }),
    ).toBeNull();
  });
});

describe("the values of each preference", () => {
  it("are the values that Rust takes in broadcast_preference", () => {
    // A value that only the page knows would be refused, and the other window would keep
    // its old value with no error to show.
    expect(RUST_VALUES.theme).toEqual([...THEME_PREFERENCES]);
    expect(RUST_VALUES.language).toEqual([...LANGUAGE_PREFERENCES]);
    expect(RUST_VALUES.timecodeFormat).toEqual([...TIMECODE_FORMATS]);
    expect(RUST_VALUES.autosaveCount).toEqual([...AUTOSAVE_COUNTS]);
    expect(RUST_VALUES.speechEngine).toEqual([...SPEECH_ENGINE_CHOICES]);
  });
});

describe("broadcastPreferenceChange", () => {
  it("asks Rust to send the change, and Rust names the calling window", () => {
    const tauri = createTauri();
    broadcastPreferenceChange(
      { key: "theme", value: "light" },
      { invoke: tauri.invokeAs("settings") },
    );
    expect(tauri.calls).toEqual([
      {
        label: "settings",
        cmd: BACKEND_COMMANDS.BROADCAST_PREFERENCE,
        args: { key: "theme", value: "light" },
      },
    ]);
    expect(tauri.sent).toEqual([{ key: "theme", value: "light", origin: "settings" }]);
  });

  it("survives an invoke that rejects or throws", async () => {
    expect(() => {
      broadcastPreferenceChange(
        { key: "language", value: "en" },
        { invoke: () => Promise.reject(new Error("refused")) },
      );
      broadcastPreferenceChange(
        { key: "language", value: "en" },
        {
          invoke: () => {
            throw new Error("no runtime");
          },
        },
      );
    }).not.toThrow();
    await flushPromises();
  });

  it("sends a language that the language control applied", () => {
    const tauri = createTauri();
    broadcastLanguagePreference("zh-CN", { invoke: tauri.invokeAs("settings") });
    expect(tauri.sent).toEqual([
      { key: "language", value: "zh-CN", origin: "settings" },
    ]);
  });
});

describe("changeThemePreference and changeTimecodeFormat", () => {
  it("apply the value in this window and send it", () => {
    const tauri = createTauri();
    const options = { invoke: tauri.invokeAs("settings") };
    changeThemePreference("dark", options);
    changeTimecodeFormat("milliseconds", options);

    expect(themePreferenceStore.getState().preference).toBe("dark");
    expect(timecodePreferenceStore.getState().format).toBe("milliseconds");
    expect(tauri.sent).toEqual([
      { key: "theme", value: "dark", origin: "settings" },
      { key: "timecodeFormat", value: "milliseconds", origin: "settings" },
    ]);
  });

  it("ignore a value that the preference does not take", () => {
    const tauri = createTauri();
    const options = { invoke: tauri.invokeAs("settings") };
    changeThemePreference("blue" as never, options);
    changeTimecodeFormat("seconds" as never, options);
    changeAutosaveCount("30" as never, options);
    changeSpeechEngine("apple" as never, options);
    expect(tauri.calls).toEqual([]);
    expect(speechEnginePreferenceStore.getState().engine).toBe("automatic");
    expect(themePreferenceStore.getState().preference).toBe("system");
    expect(autosaveCountPreferenceStore.getState().count).toBe("20");
  });
});

describe("changeAutosaveCount", () => {
  it("applies the number to keep in this window and sends it (ADR 089)", () => {
    const tauri = createTauri();
    changeAutosaveCount("100", { invoke: tauri.invokeAs("settings") });
    expect(autosaveCountPreferenceStore.getState().count).toBe("100");
    expect(tauri.calls).toEqual([
      {
        label: "settings",
        cmd: BACKEND_COMMANDS.BROADCAST_PREFERENCE,
        args: { key: "autosaveCount", value: "100" },
      },
    ]);
    expect(tauri.sent).toEqual([
      { key: "autosaveCount", value: "100", origin: "settings" },
    ]);
  });

  it("carries the number from the Settings window to the main window", async () => {
    const tauri = createTauri();
    const mainCount = createAutosaveCountPreferenceStore({ storage: null });
    const stopMain = startPreferenceSync({
      subscribe: tauri.subscribe,
      ownLabel: "main",
      targets: {
        ...createTargets(),
        applyAutosaveCount: (value) => {
          mainCount.getState().adoptCount(value);
        },
      },
    });
    await flushPromises();
    changeAutosaveCount("5", { invoke: tauri.invokeAs("settings") });
    expect(mainCount.getState().count).toBe("5");
    stopMain();
  });
});

describe("changeSpeechEngine", () => {
  it("applies the engine in this window and sends it (ADR 085)", () => {
    const tauri = createTauri();
    changeSpeechEngine("appleSpeech", { invoke: tauri.invokeAs("settings") });
    expect(speechEnginePreferenceStore.getState().engine).toBe("appleSpeech");
    expect(tauri.calls).toEqual([
      {
        label: "settings",
        cmd: BACKEND_COMMANDS.BROADCAST_PREFERENCE,
        args: { key: "speechEngine", value: "appleSpeech" },
      },
    ]);
    expect(tauri.sent).toEqual([
      { key: "speechEngine", value: "appleSpeech", origin: "settings" },
    ]);
  });

  it("carries the engine from the Settings window to the main window", async () => {
    const tauri = createTauri();
    const mainEngine = createSpeechEnginePreferenceStore({ storage: null });
    const stopMain = startPreferenceSync({
      subscribe: tauri.subscribe,
      ownLabel: "main",
      targets: {
        ...createTargets(),
        applySpeechEngine: (value) => {
          mainEngine.getState().adoptEngine(value);
        },
      },
    });
    await flushPromises();
    changeSpeechEngine("funAsrNano", { invoke: tauri.invokeAs("settings") });
    expect(mainEngine.getState().engine).toBe("funAsrNano");
    stopMain();
  });

  it("is not lost when it comes while the main window loads", async () => {
    // The main window reads storage when its module loads. The Settings window then stores and
    // sends a new engine before the main window listens, so the event reaches no listener.
    const storage = memoryStorage({ "quipclip.speech_engine": "automatic" });
    const settingsEngine = createSpeechEnginePreferenceStore({ storage });
    const mainEngine = createSpeechEnginePreferenceStore({ storage });
    const tauri = createTauri();
    settingsEngine.getState().setEngine("appleSpeech");
    broadcastPreferenceChange(
      { key: "speechEngine", value: "appleSpeech" },
      { invoke: tauri.invokeAs("settings") },
    );
    expect(tauri.sent).toHaveLength(1);
    expect(mainEngine.getState().engine).toBe("automatic");

    const stopMain = startPreferenceSync({
      subscribe: tauri.subscribe,
      ownLabel: "main",
      targets: engineTargets(mainEngine),
    });
    await flushPromises();
    expect(mainEngine.getState().engine).toBe("appleSpeech");
    stopMain();
  });

  it("does not undo an event that came before the subscription was in place", async () => {
    // The event of a change reaches the handler before the subscription resolves, and the
    // storage of this window still has the older value.
    const storage = memoryStorage({ "quipclip.speech_engine": "appleSpeech" });
    const mainEngine = createSpeechEnginePreferenceStore({ storage });
    let deliver: (payload: unknown) => void = () => {};
    let resolve: (unlisten: () => void) => void = () => {};
    const subscribe: EventSubscribe = (handler) => {
      deliver = handler;
      return new Promise((done) => {
        resolve = done;
      });
    };
    const stopMain = startPreferenceSync({
      subscribe,
      ownLabel: "main",
      targets: engineTargets(mainEngine),
    });
    deliver({ key: "speechEngine", value: "funAsrNano", origin: "settings" });
    expect(mainEngine.getState().engine).toBe("funAsrNano");
    resolve(() => {});
    await flushPromises();
    expect(mainEngine.getState().engine).toBe("funAsrNano");
    stopMain();
  });

  it("reads storage again once the subscription is in place, also when it failed", async () => {
    const targets = createTargets();
    const stop = startPreferenceSync({
      subscribe: () => Promise.reject(new Error("listen refused")),
      ownLabel: "main",
      targets,
    });
    await flushPromises();
    expect(targets.reloadSpeechEngine).toHaveBeenCalledTimes(1);
    stop();
  });

  it("does not read storage again outside the main window", async () => {
    for (const ownLabel of ["settings", null]) {
      const targets = createTargets();
      const stop = startPreferenceSync({
        subscribe: () => Promise.resolve(() => {}),
        ownLabel,
        targets,
      });
      await flushPromises();
      expect(targets.reloadSpeechEngine).not.toHaveBeenCalled();
      stop();
    }
  });

  it("keeps a change of the Settings window whose write to storage failed", async () => {
    // The Settings window changes the engine before its subscription is in place. Storage
    // refuses the write and still holds the older value. The broadcast goes out, and the event
    // comes back to this window, which ignores it.
    const storage = {
      getItem: () => "automatic",
      setItem: () => {
        throw new Error("storage refused");
      },
    };
    const settingsEngine = createSpeechEnginePreferenceStore({ storage });
    let deliver: (payload: unknown) => void = () => {};
    let resolve: (unlisten: () => void) => void = () => {};
    const subscribe: EventSubscribe = (handler) => {
      deliver = handler;
      return new Promise((done) => {
        resolve = done;
      });
    };
    const stop = startPreferenceSync({
      subscribe,
      ownLabel: "settings",
      targets: engineTargets(settingsEngine),
    });
    settingsEngine.getState().setEngine("appleSpeech");
    deliver({ key: "speechEngine", value: "appleSpeech", origin: "settings" });
    resolve(() => {});
    await flushPromises();
    expect(settingsEngine.getState().engine).toBe("appleSpeech");
    stop();
  });
});

describe("applyPreferenceChange", () => {
  it("routes each preference to its target", () => {
    const targets = createTargets();
    applyPreferenceChange({ key: "theme", value: "light" }, targets);
    applyPreferenceChange({ key: "language", value: "en" }, targets);
    applyPreferenceChange({ key: "timecodeFormat", value: "frames" }, targets);
    applyPreferenceChange({ key: "autosaveCount", value: "10" }, targets);
    applyPreferenceChange({ key: "speechEngine", value: "appleSpeech" }, targets);
    expect(targets.applyTheme).toHaveBeenCalledWith("light");
    expect(targets.applyLanguage).toHaveBeenCalledWith("en");
    expect(targets.applyTimecodeFormat).toHaveBeenCalledWith("frames");
    expect(targets.applyAutosaveCount).toHaveBeenCalledWith("10");
    expect(targets.applySpeechEngine).toHaveBeenCalledWith("appleSpeech");
  });
});

describe("startPreferenceSync", () => {
  it("applies a change of another window and ignores its own and a malformed one", async () => {
    const tauri = createTauri();
    const targets = createTargets();
    const stop = startPreferenceSync({
      subscribe: tauri.subscribe,
      ownLabel: "main",
      targets,
    });
    await flushPromises();

    tauri.deliver({ key: "theme", value: "dark", origin: "main" });
    tauri.deliver({ key: "theme", value: 7 });
    expect(targets.applyTheme).not.toHaveBeenCalled();

    tauri.deliver({ key: "theme", value: "dark", origin: "settings" });
    expect(targets.applyTheme).toHaveBeenCalledWith("dark");

    stop();
    tauri.deliver({ key: "theme", value: "light", origin: "settings" });
    expect(targets.applyTheme).toHaveBeenCalledTimes(1);
  });

  it("carries a change from the Settings window to the main window, once, with no emit", async () => {
    // The Settings window is the module stores; the main window has stores of its own. The
    // page of the Settings window only invokes and listens, as its capability allows.
    const tauri = createTauri();
    const mainTheme = createThemePreferenceStore({ storage: null });
    const mainTimecode = createTimecodePreferenceStore({ storage: null });
    const mainLanguage = vi.fn();
    const settingsTargets = createTargets();
    const stopMain = startPreferenceSync({
      subscribe: tauri.subscribe,
      ownLabel: "main",
      targets: {
        applyTheme: (value) => {
          mainTheme.getState().adoptPreference(value);
        },
        applyLanguage: mainLanguage,
        applyTimecodeFormat: (value) => {
          mainTimecode.getState().adoptFormat(value);
        },
        applyAutosaveCount: vi.fn(),
        applySpeechEngine: vi.fn(),
        reloadSpeechEngine: vi.fn(),
      },
    });
    const stopSettings = startPreferenceSync({
      subscribe: tauri.subscribe,
      ownLabel: "settings",
      targets: settingsTargets,
    });
    await flushPromises();

    const options = { invoke: tauri.invokeAs("settings") };
    changeThemePreference("dark", options);
    changeTimecodeFormat("milliseconds", options);
    broadcastLanguagePreference("zh-CN", options);

    expect(mainTheme.getState().preference).toBe("dark");
    expect(mainTimecode.getState().format).toBe("milliseconds");
    expect(mainLanguage).toHaveBeenCalledWith("zh-CN");
    // One event for each change: the receiver applies the value and sends nothing back, and
    // the Settings window ignores its own event.
    expect(tauri.calls).toHaveLength(3);
    expect(tauri.sent).toHaveLength(3);
    expect(settingsTargets.applyTheme).not.toHaveBeenCalled();
    expect(settingsTargets.applyTimecodeFormat).not.toHaveBeenCalled();
    expect(settingsTargets.applyLanguage).not.toHaveBeenCalled();

    stopMain();
    stopSettings();
  });

  it("sends nothing for a value that Rust refuses", async () => {
    const tauri = createTauri();
    const targets = createTargets();
    const stop = startPreferenceSync({
      subscribe: tauri.subscribe,
      ownLabel: "main",
      targets,
    });
    await flushPromises();

    broadcastPreferenceChange({ key: "theme", value: "blue" } as never, {
      invoke: tauri.invokeAs("settings"),
    });
    await flushPromises();
    expect(tauri.sent).toEqual([]);
    expect(targets.applyTheme).not.toHaveBeenCalled();
    stop();
  });
});

describe("adopting a preference", () => {
  it("changes the value and writes no storage", () => {
    const storage = { getItem: vi.fn(() => null), setItem: vi.fn() };
    const theme = createThemePreferenceStore({ storage });
    const timecode = createTimecodePreferenceStore({ storage });

    theme.getState().adoptPreference("light");
    timecode.getState().adoptFormat("milliseconds");

    expect(theme.getState().preference).toBe("light");
    expect(timecode.getState().format).toBe("milliseconds");
    expect(storage.setItem).not.toHaveBeenCalled();
  });

  it("ignores a value that the preference does not take", () => {
    const theme = createThemePreferenceStore({ storage: null });
    const timecode = createTimecodePreferenceStore({ storage: null });
    const count = createAutosaveCountPreferenceStore({ storage: null });
    theme.getState().adoptPreference("blue" as never);
    timecode.getState().adoptFormat("seconds" as never);
    count.getState().adoptCount("7" as never);
    expect(theme.getState().preference).toBe("system");
    expect(timecode.getState().format).toBe("frames");
    expect(count.getState().count).toBe("20");
  });
});
