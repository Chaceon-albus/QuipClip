/**
 * The last language of the Recognize Speech dialog (ADR 085, "Recognize Speech…").
 *
 * The preference belongs to the application, not to a project, and it is not part of the
 * settings file. It lives in web view storage, as the engine preference does
 * (`enginePreference.ts`), with one of the values `zh`, `en` and `ja`. Each window that loads
 * this module makes the store, and the store reads the value once, at that time. Only the
 * Recognize Speech dialog of the main window writes the value, and no window listens for a write
 * of another window.
 *
 * The store holds the stored value, or null when storage holds no valid value. With no value, the
 * dialog takes a default: Chinese when the interface language is Chinese, and English
 * otherwise (`preferredSpeechLanguage` in `preferredLanguage.ts`). The dialog then shows the
 * preferred language when the engine supports it, and the first language of the list of the
 * engine otherwise. A choice of the user in the list writes the value, and so does each click on
 * Recognize, with the language that the recognition uses. So the value is the language of the
 * last recognition or of the last choice, whichever came last.
 *
 * Every read and write is guarded: storage can be missing or can throw. A missing value, a value
 * that is not one of the three, missing storage and a storage error read as no value.
 */

import { useStore } from "zustand";
import { createStore, type StoreApi } from "zustand/vanilla";
import type { PreferenceStorage } from "@/i18n/types";
import type { SpeechLanguage } from "./types";
import { isSpeechLanguage } from "./validation";

/** The web view storage key of the preference. */
export const SPEECH_LANGUAGE_STORAGE_KEY = "quipclip.speech_language";

/** Returns `window.localStorage`, or null when the web view does not give access to it. */
function getDefaultStorage(): PreferenceStorage | null {
  try {
    if (typeof window !== "undefined" && window.localStorage) {
      return window.localStorage;
    }
  } catch {
    // Storage access can throw in a sandboxed context.
  }
  return null;
}

/**
 * Reads the stored value, or null when no valid value can be read: missing storage, a storage
 * error, or a missing or unknown value.
 *
 * @param storage The storage to read. Undefined reads `window.localStorage`; null reads
 *   nothing.
 */
export function readStoredSpeechLanguage(
  storage?: PreferenceStorage | null,
): SpeechLanguage | null {
  const target = storage !== undefined ? storage : getDefaultStorage();
  if (!target) {
    return null;
  }
  try {
    const raw = target.getItem(SPEECH_LANGUAGE_STORAGE_KEY);
    if (isSpeechLanguage(raw)) {
      return raw;
    }
  } catch {
    // A read error gives no value.
  }
  return null;
}

/**
 * Writes the value. A write error is ignored: the value then lasts for the session only.
 *
 * @param language The value to store.
 * @param storage The storage to write. Undefined writes `window.localStorage`; null writes
 *   nothing.
 */
export function writeStoredSpeechLanguage(
  language: SpeechLanguage,
  storage?: PreferenceStorage | null,
): void {
  const target = storage !== undefined ? storage : getDefaultStorage();
  if (!target) {
    return;
  }
  try {
    target.setItem(SPEECH_LANGUAGE_STORAGE_KEY, language);
  } catch {
    // A write error keeps the in-memory value only.
  }
}

export interface SpeechLanguagePreferenceState {
  /** The stored language, or null when storage held no valid value and no choice came since. */
  readonly language: SpeechLanguage | null;
  /** Stores the value and applies it at once. A value that is not one of the three is ignored. */
  readonly setLanguage: (language: SpeechLanguage) => void;
}

export interface SpeechLanguagePreferenceStoreOptions {
  /** The storage to read and write. Undefined uses `window.localStorage`. */
  storage?: PreferenceStorage | null;
}

/** Creates a preference store. It reads the stored value once, when it is created. */
export function createSpeechLanguagePreferenceStore(
  options?: SpeechLanguagePreferenceStoreOptions,
): StoreApi<SpeechLanguagePreferenceState> {
  const storage = options?.storage;
  return createStore<SpeechLanguagePreferenceState>()((set, get) => ({
    language: readStoredSpeechLanguage(storage),
    setLanguage: (language: SpeechLanguage) => {
      if (!isSpeechLanguage(language)) {
        return;
      }
      writeStoredSpeechLanguage(language, storage);
      if (get().language !== language) {
        set({ language });
      }
    },
  }));
}

/** The application's preference store. */
export const speechLanguagePreferenceStore = createSpeechLanguagePreferenceStore();

/** Subscribes a component to the application's preference store. */
export function useSpeechLanguagePreference<T>(
  selector: (state: SpeechLanguagePreferenceState) => T,
): T {
  return useStore(speechLanguagePreferenceStore, selector);
}
