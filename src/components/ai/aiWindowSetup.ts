/** What the page of the AI window does to its native window. */

import { getCurrentWindow } from "@tauri-apps/api/window";
import { isCloseKey } from "./aiWindowPresenter";

/** The part of the Tauri window that this page uses. A test passes a fake. */
export interface AiNativeWindow {
  readonly setTitle: (title: string) => Promise<void>;
  readonly show: () => Promise<void>;
  readonly setFocus: () => Promise<void>;
}

/** The Tauri window of this page, or null outside the Tauri shell. */
export function getAiNativeWindow(): AiNativeWindow | null {
  try {
    return getCurrentWindow();
  } catch {
    return null;
  }
}

/**
 * Sets the window title. The system draws it in the title bar, and on macOS also in the Window menu.
 */
export async function setAiWindowTitle(
  title: string,
  nativeWindow: AiNativeWindow | null = getAiNativeWindow(),
): Promise<void> {
  try {
    await nativeWindow?.setTitle(title);
  } catch {
    // The title stays as it is. Rust gave the window the English title.
  }
}

/**
 * Shows the window, which starts hidden, and gives it the focus, so Escape and Tab reach the page at
 * once. `startAiWindowSize` calls it after the first fit of the height.
 */
export async function showAiWindow(
  nativeWindow: AiNativeWindow | null = getAiNativeWindow(),
): Promise<void> {
  try {
    await nativeWindow?.show();
    await nativeWindow?.setFocus();
  } catch (error) {
    console.error("Failed to show the AI window:", error);
  }
}

/** The part of `window` that `startAiCloseKey` uses. */
export type KeyEventTarget = Pick<
  EventTarget,
  "addEventListener" | "removeEventListener"
>;

/**
 * Calls `close` for the Escape that closes the window, until the returned function runs.
 *
 * The listener is in the bubble phase. An open menu listens in the capture phase of the document, so
 * it gets the key first and cancels the event.
 */
export function startAiCloseKey(target: KeyEventTarget, close: () => void): () => void {
  const onKeyDown = (event: Event) => {
    if (isCloseKey(event as KeyboardEvent)) {
      event.preventDefault();
      close();
    }
  };
  target.addEventListener("keydown", onKeyDown);
  return () => {
    target.removeEventListener("keydown", onKeyDown);
  };
}
