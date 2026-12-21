import { describe, expect, it, vi } from "vitest";
import type { PreferenceStorage } from "@/i18n/types";
import {
  DEFAULT_SPEECH_ENGINE,
  SPEECH_ENGINE_STORAGE_KEY,
  createSpeechEnginePreferenceStore,
  readStoredSpeechEngine,
  writeStoredSpeechEngine,
} from "./enginePreference";
import { SPEECH_ENGINE_CHOICES } from "./types";
import { isSpeechEngineChoice } from "./validation";

function memoryStorage(initial: Record<string, string> = {}): PreferenceStorage & {
  data: Map<string, string>;
} {
  const data = new Map(Object.entries(initial));
  return {
    data,
    getItem: (key) => data.get(key) ?? null,
    setItem: (key, value) => {
      data.set(key, value);
    },
    removeItem: (key) => {
      data.delete(key);
    },
  };
}

function throwingStorage(): PreferenceStorage {
  return {
    getItem: () => {
      throw new Error("denied");
    },
    setItem: () => {
      throw new Error("denied");
    },
  };
}

describe("the engine preference (ADR 085)", () => {
  it("has the three values, and automatic by default", () => {
    expect([...SPEECH_ENGINE_CHOICES]).toEqual([
      "automatic",
      "appleSpeech",
      "funAsrNano",
    ]);
    expect(DEFAULT_SPEECH_ENGINE).toBe("automatic");
    expect(SPEECH_ENGINE_STORAGE_KEY).toBe("quipclip.speech_engine");
  });

  it("takes only the three values", () => {
    for (const value of SPEECH_ENGINE_CHOICES) {
      expect(isSpeechEngineChoice(value)).toBe(true);
    }
    for (const value of ["", "apple", "AppleSpeech", "fun_asr_nano", "none", 1, null]) {
      expect(isSpeechEngineChoice(value)).toBe(false);
    }
  });

  it("reads a stored value, and reads each other value as automatic", () => {
    expect(
      readStoredSpeechEngine(
        memoryStorage({ [SPEECH_ENGINE_STORAGE_KEY]: "appleSpeech" }),
      ),
    ).toBe("appleSpeech");
    expect(
      readStoredSpeechEngine(
        memoryStorage({ [SPEECH_ENGINE_STORAGE_KEY]: "funAsrNano" }),
      ),
    ).toBe("funAsrNano");
    for (const raw of ["", "apple", "funasrnano", " automatic"]) {
      expect(
        readStoredSpeechEngine(memoryStorage({ [SPEECH_ENGINE_STORAGE_KEY]: raw })),
      ).toBe("automatic");
    }
    expect(readStoredSpeechEngine(memoryStorage())).toBe("automatic");
    expect(readStoredSpeechEngine(null)).toBe("automatic");
    expect(readStoredSpeechEngine(throwingStorage())).toBe("automatic");
  });

  it("writes the value, and survives a storage that throws", () => {
    const storage = memoryStorage();
    writeStoredSpeechEngine("appleSpeech", storage);
    expect(storage.data.get(SPEECH_ENGINE_STORAGE_KEY)).toBe("appleSpeech");
    expect(() =>
      writeStoredSpeechEngine("funAsrNano", throwingStorage()),
    ).not.toThrow();
    expect(() => writeStoredSpeechEngine("funAsrNano", null)).not.toThrow();
  });
});

describe("the store of the engine preference", () => {
  it("reads the stored value once, when it is made", () => {
    const storage = memoryStorage({ [SPEECH_ENGINE_STORAGE_KEY]: "funAsrNano" });
    const store = createSpeechEnginePreferenceStore({ storage });
    expect(store.getState().engine).toBe("funAsrNano");
    storage.data.set(SPEECH_ENGINE_STORAGE_KEY, "appleSpeech");
    expect(store.getState().engine).toBe("funAsrNano");
  });

  it("stores a value that it sets, and ignores a value that is not one of the three", () => {
    const storage = memoryStorage();
    const store = createSpeechEnginePreferenceStore({ storage });
    expect(store.getState().engine).toBe("automatic");
    store.getState().setEngine("appleSpeech");
    expect(store.getState().engine).toBe("appleSpeech");
    expect(storage.data.get(SPEECH_ENGINE_STORAGE_KEY)).toBe("appleSpeech");
    store.getState().setEngine("apple" as never);
    expect(store.getState().engine).toBe("appleSpeech");
    expect(storage.data.get(SPEECH_ENGINE_STORAGE_KEY)).toBe("appleSpeech");
    // Automatic is a value of its own, stored as it is.
    store.getState().setEngine("automatic");
    expect(storage.data.get(SPEECH_ENGINE_STORAGE_KEY)).toBe("automatic");
  });

  it("adopts the value of another window with no write", () => {
    const storage = { getItem: vi.fn(() => null), setItem: vi.fn() };
    const store = createSpeechEnginePreferenceStore({ storage });
    store.getState().adoptEngine("funAsrNano");
    expect(store.getState().engine).toBe("funAsrNano");
    store.getState().adoptEngine("none" as never);
    expect(store.getState().engine).toBe("funAsrNano");
    expect(storage.setItem).not.toHaveBeenCalled();
  });

  it("reads storage again on reload, with no write", () => {
    const storage = memoryStorage({ [SPEECH_ENGINE_STORAGE_KEY]: "automatic" });
    const setItem = vi.spyOn(storage, "setItem");
    const store = createSpeechEnginePreferenceStore({ storage });
    storage.data.set(SPEECH_ENGINE_STORAGE_KEY, "appleSpeech");
    store.getState().reloadEngine();
    expect(store.getState().engine).toBe("appleSpeech");
    storage.data.set(SPEECH_ENGINE_STORAGE_KEY, "funAsrNano");
    store.getState().reloadEngine();
    expect(store.getState().engine).toBe("funAsrNano");
    expect(setItem).not.toHaveBeenCalled();
  });

  it("keeps the current value on reload when storage gives no valid value", () => {
    const storage = memoryStorage({ [SPEECH_ENGINE_STORAGE_KEY]: "appleSpeech" });
    const store = createSpeechEnginePreferenceStore({ storage });
    // A value that is not one of the three, and a missing value.
    storage.data.set(SPEECH_ENGINE_STORAGE_KEY, "apple");
    store.getState().reloadEngine();
    expect(store.getState().engine).toBe("appleSpeech");
    storage.data.delete(SPEECH_ENGINE_STORAGE_KEY);
    store.getState().reloadEngine();
    expect(store.getState().engine).toBe("appleSpeech");
    // A read that throws.
    vi.spyOn(storage, "getItem").mockImplementation(() => {
      throw new Error("storage refused");
    });
    store.getState().reloadEngine();
    expect(store.getState().engine).toBe("appleSpeech");
    // No storage.
    const noStorage = createSpeechEnginePreferenceStore({ storage: null });
    noStorage.getState().adoptEngine("funAsrNano");
    noStorage.getState().reloadEngine();
    expect(noStorage.getState().engine).toBe("funAsrNano");
  });
});
