/**
 * The listeners of the subtitle window (ADR 091, "The messages"): the page of the subtitle window
 * follows the stored list, and the main window hears the jumps and the actions of that page.
 *
 * Rust sends each event to one window, so each listener here listens in the current window.
 */

import {
  BACKEND_EVENTS,
  listenWindowEvent,
  startEventListener,
  type BackendEvent,
  type EventSubscribe,
} from "@/lib/ipc";
import { readSubtitleList, type ReadSubtitleListResult } from "./client";
import { parseSubtitleJump, parseSubtitlesShortcut } from "./protocol";
import type { SubtitleJump, SubtitleList, SubtitlesShortcut } from "./types";

function subscribeTo(event: BackendEvent): EventSubscribe {
  return (handler) => listenWindowEvent<unknown>(event, handler);
}

/** What `startSubtitleListListener` reads and calls. A test passes fakes. */
export interface SubtitleListListenerOptions {
  /** Receives each list that is newer than the list before it. */
  readonly onList: (list: SubtitleList) => void;
  /** Subscribes to `subtitles-window:list-changed`. */
  readonly subscribe?: EventSubscribe;
  /** Reads the stored list. Defaults to `readSubtitleList`. */
  readonly read?: () => Promise<ReadSubtitleListResult>;
}

/**
 * Reads the list when the listener is in place, and again after each event, and returns the
 * function that stops it. The first read gets the list that Rust stored before the page listened.
 *
 * One read runs at a time. The events that come during a read ask for one more read after it, so a
 * quick row of new lists does not read each of them. `onList` gets no list that is not newer than
 * the last one, and nothing after the stop. A read that fails goes to the console, and the next
 * event reads again.
 */
export function startSubtitleListListener({
  onList,
  subscribe = subscribeTo(BACKEND_EVENTS.SUBTITLES_WINDOW_LIST_CHANGED),
  read = () => readSubtitleList(),
}: SubtitleListListenerOptions): () => void {
  let active = true;
  let reading = false;
  let readAgain = false;
  let shown: number | null = null;

  const readOnce = async (): Promise<void> => {
    const result = await read();
    if (!active) {
      return;
    }
    if (result.kind === "failed") {
      console.error("Failed to read the subtitle list:", result.failure);
      return;
    }
    const { list } = result;
    if (list !== null && (shown === null || list.revision > shown)) {
      onList(list);
      // Only after `onList`: when it throws, the next event gives this list again.
      shown = list.revision;
    }
  };

  const pull = async (): Promise<void> => {
    if (reading) {
      readAgain = true;
      return;
    }
    reading = true;
    do {
      readAgain = false;
      try {
        await readOnce();
      } catch (error) {
        console.error("Failed to show the subtitle list:", error);
      }
    } while (active && readAgain);
    reading = false;
  };

  const release = startEventListener(
    subscribe,
    () => void pull(),
    () => void pull(),
  );
  return () => {
    active = false;
    release();
  };
}

/** What `startSubtitleJumpListener` calls. A test passes a fake `subscribe`. */
export interface SubtitleJumpListenerOptions {
  /** Receives each jump, in the order of the clicks. */
  readonly onJump: (jump: SubtitleJump) => void;
  /** Subscribes to `subtitles-window:jump`. */
  readonly subscribe?: EventSubscribe;
}

/**
 * Hears the jumps of the subtitle window in the main window, and returns the function that stops
 * it. A payload of another shape is ignored.
 */
export function startSubtitleJumpListener({
  onJump,
  subscribe = subscribeTo(BACKEND_EVENTS.SUBTITLES_WINDOW_JUMP),
}: SubtitleJumpListenerOptions): () => void {
  return startEventListener(subscribe, (payload) => {
    const jump = parseSubtitleJump(payload);
    if (jump !== null) {
      onJump(jump);
    }
  });
}

/** What `startSubtitlesShortcutListener` calls. A test passes a fake `subscribe`. */
export interface SubtitlesShortcutListenerOptions {
  /** Receives each action, in the order of the key presses. */
  readonly onShortcut: (shortcut: SubtitlesShortcut) => void;
  /** Subscribes to `subtitles-window:shortcut`. */
  readonly subscribe?: EventSubscribe;
}

/**
 * Hears the actions of the subtitle window in the main window, and returns the function that stops
 * it. A payload of another shape, or with an action that the window does not send, is ignored.
 */
export function startSubtitlesShortcutListener({
  onShortcut,
  subscribe = subscribeTo(BACKEND_EVENTS.SUBTITLES_WINDOW_SHORTCUT),
}: SubtitlesShortcutListenerOptions): () => void {
  return startEventListener(subscribe, (payload) => {
    const shortcut = parseSubtitlesShortcut(payload);
    if (shortcut !== null) {
      onShortcut(shortcut);
    }
  });
}
