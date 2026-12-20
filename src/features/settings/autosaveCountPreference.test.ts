import { describe, expect, it, vi } from "vitest";
import type { PreferenceStorage } from "@/i18n/types";
import {
  AUTOSAVE_COUNT_STORAGE_KEY,
  AUTOSAVE_COUNTS,
  DEFAULT_AUTOSAVE_COUNT,
  autosaveKeepCount,
  createAutosaveCountPreferenceStore,
  isAutosaveCount,
  readStoredAutosaveCount,
  writeStoredAutosaveCount,
} from "./autosaveCountPreference";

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

describe("the number of autosaves to keep (ADR 089)", () => {
  it("has the five values of the General tab, and 20 by default", () => {
    expect([...AUTOSAVE_COUNTS]).toEqual(["5", "10", "20", "50", "100"]);
    expect(DEFAULT_AUTOSAVE_COUNT).toBe("20");
    expect(AUTOSAVE_COUNT_STORAGE_KEY).toBe("quipclip.autosave_count");
  });

  it("is sent as a number", () => {
    expect(AUTOSAVE_COUNTS.map(autosaveKeepCount)).toEqual([5, 10, 20, 50, 100]);
  });

  it("takes only the five decimal strings", () => {
    for (const value of AUTOSAVE_COUNTS) {
      expect(isAutosaveCount(value)).toBe(true);
    }
    for (const value of ["", "0", "1", "7", "020", "20.0", " 20", "200", 20, null]) {
      expect(isAutosaveCount(value)).toBe(false);
    }
  });

  it("reads a stored value, and reads each other value as 20", () => {
    expect(
      readStoredAutosaveCount(memoryStorage({ [AUTOSAVE_COUNT_STORAGE_KEY]: "50" })),
    ).toBe("50");
    for (const raw of ["", "30", "1e2", "100 ", "twenty"]) {
      expect(
        readStoredAutosaveCount(memoryStorage({ [AUTOSAVE_COUNT_STORAGE_KEY]: raw })),
      ).toBe("20");
    }
    expect(readStoredAutosaveCount(memoryStorage())).toBe("20");
    expect(readStoredAutosaveCount(null)).toBe("20");
    expect(readStoredAutosaveCount(throwingStorage())).toBe("20");
  });

  it("writes the decimal string, and survives a storage that throws", () => {
    const storage = memoryStorage();
    writeStoredAutosaveCount("100", storage);
    expect(storage.data.get(AUTOSAVE_COUNT_STORAGE_KEY)).toBe("100");
    expect(() => writeStoredAutosaveCount("5", throwingStorage())).not.toThrow();
    expect(() => writeStoredAutosaveCount("5", null)).not.toThrow();
  });
});

describe("the store of the number of autosaves to keep", () => {
  it("reads the stored value once, when it is made", () => {
    const storage = memoryStorage({ [AUTOSAVE_COUNT_STORAGE_KEY]: "10" });
    const store = createAutosaveCountPreferenceStore({ storage });
    expect(store.getState().count).toBe("10");
    storage.data.set(AUTOSAVE_COUNT_STORAGE_KEY, "50");
    expect(store.getState().count).toBe("10");
  });

  it("stores a value that it sets, and ignores a value that is not one of the five", () => {
    const storage = memoryStorage();
    const store = createAutosaveCountPreferenceStore({ storage });
    store.getState().setCount("5");
    expect(store.getState().count).toBe("5");
    expect(storage.data.get(AUTOSAVE_COUNT_STORAGE_KEY)).toBe("5");
    store.getState().setCount("3" as never);
    expect(store.getState().count).toBe("5");
    expect(storage.data.get(AUTOSAVE_COUNT_STORAGE_KEY)).toBe("5");
  });

  it("adopts the value of another window with no write", () => {
    const storage = { getItem: vi.fn(() => null), setItem: vi.fn() };
    const store = createAutosaveCountPreferenceStore({ storage });
    store.getState().adoptCount("100");
    expect(store.getState().count).toBe("100");
    store.getState().adoptCount("0" as never);
    expect(store.getState().count).toBe("100");
    expect(storage.setItem).not.toHaveBeenCalled();
  });
});
