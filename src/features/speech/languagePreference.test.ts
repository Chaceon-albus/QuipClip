import { describe, expect, it } from "vitest";
import type { PreferenceStorage } from "@/i18n/types";
import {
  SPEECH_LANGUAGE_STORAGE_KEY,
  createSpeechLanguagePreferenceStore,
  readStoredSpeechLanguage,
  writeStoredSpeechLanguage,
} from "./languagePreference";
import { preferredSpeechLanguage } from "./preferredLanguage";
import { SPEECH_LANGUAGES, type SpeechLanguage } from "./types";
import { isSpeechLanguage } from "./validation";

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

describe("the language of the Recognize Speech dialog (ADR 085)", () => {
  it("has its own key, and takes only the three languages", () => {
    expect(SPEECH_LANGUAGE_STORAGE_KEY).toBe("quipclip.speech_language");
    for (const language of SPEECH_LANGUAGES) {
      expect(isSpeechLanguage(language)).toBe(true);
    }
    for (const value of ["", "zh-CN", "ZH", "english", "fr", 1, null, undefined]) {
      expect(isSpeechLanguage(value)).toBe(false);
    }
  });

  it("reads a stored language, and reads each other value as no value", () => {
    for (const language of SPEECH_LANGUAGES) {
      expect(
        readStoredSpeechLanguage(
          memoryStorage({ [SPEECH_LANGUAGE_STORAGE_KEY]: language }),
        ),
      ).toBe(language);
    }
    expect(readStoredSpeechLanguage(memoryStorage())).toBeNull();
    expect(
      readStoredSpeechLanguage(memoryStorage({ [SPEECH_LANGUAGE_STORAGE_KEY]: "fr" })),
    ).toBeNull();
    expect(readStoredSpeechLanguage(throwingStorage())).toBeNull();
    expect(readStoredSpeechLanguage(null)).toBeNull();
  });

  it("writes a language, and ignores a storage that fails or is missing", () => {
    const storage = memoryStorage();
    writeStoredSpeechLanguage("ja", storage);
    expect(storage.data.get(SPEECH_LANGUAGE_STORAGE_KEY)).toBe("ja");
    expect(() => writeStoredSpeechLanguage("en", throwingStorage())).not.toThrow();
    expect(() => writeStoredSpeechLanguage("en", null)).not.toThrow();
  });

  it("prefers the stored language, and with none Chinese for a Chinese interface and English otherwise", () => {
    expect(preferredSpeechLanguage("ja", "en")).toBe("ja");
    expect(preferredSpeechLanguage("en", "zh-CN")).toBe("en");
    expect(preferredSpeechLanguage(null, "zh-CN")).toBe("zh");
    expect(preferredSpeechLanguage(null, "en")).toBe("en");
  });

  it("stores the choice of the user, and keeps it for the session when storage fails", () => {
    const storage = memoryStorage({ [SPEECH_LANGUAGE_STORAGE_KEY]: "en" });
    const store = createSpeechLanguagePreferenceStore({ storage });
    expect(store.getState().language).toBe("en");
    store.getState().setLanguage("zh");
    expect(store.getState().language).toBe("zh");
    expect(storage.data.get(SPEECH_LANGUAGE_STORAGE_KEY)).toBe("zh");

    const failing = createSpeechLanguagePreferenceStore({ storage: throwingStorage() });
    expect(failing.getState().language).toBeNull();
    failing.getState().setLanguage("ja");
    expect(failing.getState().language).toBe("ja");
  });

  it("ignores a value that is not a language", () => {
    const storage = memoryStorage();
    const store = createSpeechLanguagePreferenceStore({ storage });
    store.getState().setLanguage("fr" as SpeechLanguage);
    expect(store.getState().language).toBeNull();
    expect(storage.data.has(SPEECH_LANGUAGE_STORAGE_KEY)).toBe(false);
  });
});
