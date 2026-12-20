/**
 * The number of autosave entries to keep (ADR 089, "The number to keep").
 *
 * The preference belongs to the application, not to a project, and it is not part of the
 * settings file. It lives in web view storage, as the timecode format does (ADR 028), so a damaged
 * settings file does not change it. Storage and the relay of the preferences hold it as one of the
 * decimal strings `"5"`, `"10"`, `"20"`, `"50"` and `"100"`. Every read and write is guarded:
 * storage can be missing or can throw, and a stored value that is not one of the five reads as
 * the default. The main window sends the value as a number with each `write_autosave`
 * (`autosaveKeepCount`).
 */

import { useStore } from "zustand";
import { createStore, type StoreApi } from "zustand/vanilla";
import type { PreferenceStorage } from "@/i18n/types";

/** The values of the preference, as storage and the relay hold them. */
export const AUTOSAVE_COUNTS = ["5", "10", "20", "50", "100"] as const;

export type AutosaveCount = (typeof AUTOSAVE_COUNTS)[number];

/** The web view storage key of the preference. */
export const AUTOSAVE_COUNT_STORAGE_KEY = "quipclip.autosave_count";

/** The value on a fresh install. */
export const DEFAULT_AUTOSAVE_COUNT: AutosaveCount = "20";

/** Type guard for a value that arrives as a plain string, such as a Select value. */
export function isAutosaveCount(value: unknown): value is AutosaveCount {
  return (
    typeof value === "string" && (AUTOSAVE_COUNTS as readonly string[]).includes(value)
  );
}

/** The number to keep that `write_autosave` takes, for a value of the preference. */
export function autosaveKeepCount(count: AutosaveCount): number {
  return Number.parseInt(count, 10);
}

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
export function readStoredAutosaveCount(
  storage?: PreferenceStorage | null,
): AutosaveCount {
  const target = storage !== undefined ? storage : getDefaultStorage();
  if (!target) {
    return DEFAULT_AUTOSAVE_COUNT;
  }
  try {
    const raw = target.getItem(AUTOSAVE_COUNT_STORAGE_KEY);
    if (isAutosaveCount(raw)) {
      return raw;
    }
  } catch {
    // A read error keeps the default.
  }
  return DEFAULT_AUTOSAVE_COUNT;
}

/**
 * Writes the value. A write error is ignored: the preference then lasts for the session only.
 *
 * @param count The value to store.
 * @param storage The storage to write. Undefined writes `window.localStorage`; null writes
 *   nothing.
 */
export function writeStoredAutosaveCount(
  count: AutosaveCount,
  storage?: PreferenceStorage | null,
): void {
  const target = storage !== undefined ? storage : getDefaultStorage();
  if (!target) {
    return;
  }
  try {
    target.setItem(AUTOSAVE_COUNT_STORAGE_KEY, count);
  } catch {
    // A write error keeps the in-memory value only.
  }
}

export interface AutosaveCountPreferenceState {
  /** The number to keep that the user selected, as a decimal string. */
  readonly count: AutosaveCount;
  /** Stores the value and applies it at once. A value that is not one of the five is ignored. */
  readonly setCount: (count: AutosaveCount) => void;
  /**
   * Applies a value that another window stored (`preferenceSync.ts`). It does not write storage:
   * the other window wrote it, and a read of storage here can still return the old value. A value
   * that is not one of the five is ignored.
   */
  readonly adoptCount: (count: AutosaveCount) => void;
}

export interface AutosaveCountPreferenceStoreOptions {
  /** The storage to read and write. Undefined uses `window.localStorage`. */
  storage?: PreferenceStorage | null;
}

/** Creates a preference store. It reads the stored value once, when it is created. */
export function createAutosaveCountPreferenceStore(
  options?: AutosaveCountPreferenceStoreOptions,
): StoreApi<AutosaveCountPreferenceState> {
  const storage = options?.storage;
  return createStore<AutosaveCountPreferenceState>()((set, get) => ({
    count: readStoredAutosaveCount(storage),
    setCount: (count: AutosaveCount) => {
      if (!isAutosaveCount(count)) {
        return;
      }
      writeStoredAutosaveCount(count, storage);
      if (get().count !== count) {
        set({ count });
      }
    },
    adoptCount: (count: AutosaveCount) => {
      if (isAutosaveCount(count) && get().count !== count) {
        set({ count });
      }
    },
  }));
}

/** The application's preference store. */
export const autosaveCountPreferenceStore = createAutosaveCountPreferenceStore();

/** Subscribes a component to the application's preference store. */
export function useAutosaveCountPreference<T>(
  selector: (state: AutosaveCountPreferenceState) => T,
): T {
  return useStore(autosaveCountPreferenceStore, selector);
}
