import { afterEach, describe, expect, it, vi } from "vitest";
import {
  getAiNativeWindow,
  setAiWindowTitle,
  showAiWindow,
  startAiCloseKey,
  type AiNativeWindow,
} from "./aiWindowSetup";

/** A window that records its calls in order. */
function createWindow(change: Partial<AiNativeWindow> = {}) {
  const calls: string[] = [];
  const nativeWindow: AiNativeWindow = {
    setTitle: (title) => {
      calls.push(`title ${title}`);
      return Promise.resolve();
    },
    show: () => {
      calls.push("show");
      return Promise.resolve();
    },
    setFocus: () => {
      calls.push("focus");
      return Promise.resolve();
    },
    ...change,
  };
  return { calls, nativeWindow };
}

afterEach(() => {
  vi.restoreAllMocks();
});

describe("the native window of the AI page", () => {
  it("shows before it takes the focus", async () => {
    const { calls, nativeWindow } = createWindow();
    await showAiWindow(nativeWindow);
    expect(calls).toEqual(["show", "focus"]);
  });

  it("reports a window that does not show, and takes no focus then", async () => {
    const consoleError = vi.spyOn(console, "error").mockImplementation(() => {});
    const { calls, nativeWindow } = createWindow({
      show: () => Promise.reject(new Error("refused")),
    });
    await showAiWindow(nativeWindow);
    expect(calls).toEqual([]);
    expect(consoleError).toHaveBeenCalledTimes(1);
  });

  it("sets the title, and keeps the old one when the system refuses", async () => {
    const { calls, nativeWindow } = createWindow();
    await setAiWindowTitle("AI", nativeWindow);
    expect(calls).toEqual(["title AI"]);
    const refused = createWindow({
      setTitle: () => Promise.reject(new Error("refused")),
    });
    await expect(setAiWindowTitle("AI", refused.nativeWindow)).resolves.toBeUndefined();
  });

  it("does nothing outside the Tauri shell", async () => {
    vi.stubGlobal("window", {});
    try {
      expect(getAiNativeWindow()).toBeNull();
      await expect(showAiWindow()).resolves.toBeUndefined();
      await expect(setAiWindowTitle("AI")).resolves.toBeUndefined();
    } finally {
      vi.unstubAllGlobals();
    }
  });
});

describe("startAiCloseKey", () => {
  const press = (key: string) =>
    Object.assign(new Event("keydown", { cancelable: true }), {
      key,
      repeat: false,
      isComposing: false,
      ctrlKey: false,
      altKey: false,
      metaKey: false,
      shiftKey: false,
    });

  it("closes the window at Escape, until it stops", () => {
    const target = new EventTarget();
    const close = vi.fn();
    const stop = startAiCloseKey(target, close);
    target.dispatchEvent(press("Tab"));
    expect(close).not.toHaveBeenCalled();
    target.dispatchEvent(press("Escape"));
    expect(close).toHaveBeenCalledTimes(1);
    stop();
    target.dispatchEvent(press("Escape"));
    expect(close).toHaveBeenCalledTimes(1);
  });

  it("leaves an Escape that closed a menu", () => {
    const target = new EventTarget();
    const close = vi.fn();
    startAiCloseKey(target, close);
    const event = press("Escape");
    event.preventDefault();
    target.dispatchEvent(event);
    expect(close).not.toHaveBeenCalled();
  });
});
