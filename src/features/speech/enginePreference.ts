/**
 * The engine preference of speech recognition (ADR 085, "The engines").
 *
 * The preference belongs to the application, not to a project, and it is not part of the
 * settings file. It lives in web view storage, as the timecode format does (ADR 028), with one of
 * the values `automatic`, `appleSpeech` and `funAsrNano`. `automatic` is the default, and it
 * means `funAsrNano` (`effectiveSpeechEngine`). The Speech tab of the Settings window changes it
 * through `changeSpeechEngine` (`src/features/settings/preferenceSync.ts`), which sends it to the
 * main window as the key `speechEngine` of `broadcast_preference`.
 *
 * Every read and write is guarded: storage can be missing or can throw. The first read, when the
 * store is created as the module loads, gives the default when storage is missing or throws, or
 * holds no value or a value that is not one of the three. The read-back of the main window
 * (`reloadEngine`) keeps the current value in those cases.
 */

import { useStore } from "zustand";
import { createStore, type StoreApi } from "zustand/vanilla";
import type { PreferenceStorage } from "@/i18n/types";
import type { SpeechEngineChoice } from "./types";
import { isSpeechEngineChoice } from "./validation";

/** The web view storage key of the preference. */
export const SPEECH_ENGINE_STORAGE_KEY = "quipclip.speech_engine";

/** The value on a fresh install. */
export const DEFAULT_SPEECH_ENGINE: SpeechEngineChoice = "automatic";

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
 * Reads the stored value. A missing or unknown value, missing storage, or a storage error reads
 * as the default.
 *
 * @param storage The storage to read. Undefined reads `window.localStorage`; null reads
 *   nothing.
 */
export function readStoredSpeechEngine(
  storage?: PreferenceStorage | null,
): SpeechEngineChoice {
  return readValidStoredSpeechEngine(storage) ?? DEFAULT_SPEECH_ENGINE;
}

/**
 * Reads the stored value, or null when no valid value could be read: missing storage, a storage
 * error, or a missing or unknown value.
 */
function readValidStoredSpeechEngine(
  storage?: PreferenceStorage | null,
): SpeechEngineChoice | null {
  const target = storage !== undefined ? storage : getDefaultStorage();
  if (!target) {
    return null;
  }
  try {
    const raw = target.getItem(SPEECH_ENGINE_STORAGE_KEY);
    if (isSpeechEngineChoice(raw)) {
      return raw;
    }
  } catch {
    // A read error gives no value.
  }
  return null;
}

/**
 * Writes the value. A write error is ignored: the preference then lasts for the session only.
 *
 * @param engine The value to store.
 * @param storage The storage to write. Undefined writes `window.localStorage`; null writes
 *   nothing.
 */
export function writeStoredSpeechEngine(
  engine: SpeechEngineChoice,
  storage?: PreferenceStorage | null,
): void {
  const target = storage !== undefined ? storage : getDefaultStorage();
  if (!target) {
    return;
  }
  try {
    target.setItem(SPEECH_ENGINE_STORAGE_KEY, engine);
  } catch {
    // A write error keeps the in-memory value only.
  }
}

export interface SpeechEnginePreferenceState {
  /** The engine that the user chose, or `automatic`. */
  readonly engine: SpeechEngineChoice;
  /** Stores the value and applies it at once. A value that is not one of the three is ignored. */
  readonly setEngine: (engine: SpeechEngineChoice) => void;
  /**
   * Applies a value that another window stored (`preferenceSync.ts`). It does not write storage:
   * the other window wrote it, and a read of storage here can still return the old value. A value
   * that is not one of the three is ignored.
   */
  readonly adoptEngine: (engine: SpeechEngineChoice) => void;
  /**
   * Reads storage again and applies its value, with no write. When no valid value can be read,
   * it keeps the current value. `startPreferenceSync` calls it in the main window once its
   * subscription is in place, for a change that another window stored and sent while this window
   * loaded (`preferenceSync.ts`).
   */
  readonly reloadEngine: () => void;
}

export interface SpeechEnginePreferenceStoreOptions {
  /** The storage to read and write. Undefined uses `window.localStorage`. */
  storage?: PreferenceStorage | null;
}

/**
 * Creates a preference store. It reads the stored value when it is created, with the default
 * when no valid value can be read. It reads again on `reloadEngine`, which keeps the current
 * value when no valid value can be read.
 */
export function createSpeechEnginePreferenceStore(
  options?: SpeechEnginePreferenceStoreOptions,
): StoreApi<SpeechEnginePreferenceState> {
  const storage = options?.storage;
  return createStore<SpeechEnginePreferenceState>()((set, get) => ({
    engine: readStoredSpeechEngine(storage),
    setEngine: (engine: SpeechEngineChoice) => {
      if (!isSpeechEngineChoice(engine)) {
        return;
      }
      writeStoredSpeechEngine(engine, storage);
      if (get().engine !== engine) {
        set({ engine });
      }
    },
    adoptEngine: (engine: SpeechEngineChoice) => {
      if (isSpeechEngineChoice(engine) && get().engine !== engine) {
        set({ engine });
      }
    },
    reloadEngine: () => {
      const stored = readValidStoredSpeechEngine(storage);
      if (stored !== null) {
        get().adoptEngine(stored);
      }
    },
  }));
}

/** The application's preference store. */
export const speechEnginePreferenceStore = createSpeechEnginePreferenceStore();

/** Subscribes a component to the application's preference store. */
export function useSpeechEnginePreference<T>(
  selector: (state: SpeechEnginePreferenceState) => T,
): T {
  return useStore(speechEnginePreferenceStore, selector);
}
