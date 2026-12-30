/**
 * The listeners of the subtitle window (ADR 091, "The messages"): the page of the subtitle window
 * follows the stored list and the stored current row, and the main window hears the jumps, the
 * actions and the requests (ADR 094) of that page.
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
import { startTimeout, withDeadline, type StartTimer } from "@/lib/timers";
import {
  readCurrentSubtitle,
  readSubtitleList,
  type ReadCurrentSubtitleResult,
  type ReadSubtitleListResult,
  type SubtitlesWindowFailed,
} from "./client";
import { parseSubtitleJump, parseSubtitlesShortcut } from "./protocol";
import { parseSubtitlesRequestNumber } from "./requestProtocol";
import type {
  CurrentSubtitle,
  SubtitleJump,
  SubtitleList,
  SubtitlesShortcut,
} from "./types";

function subscribeTo(event: BackendEvent): EventSubscribe {
  return (handler) => listenWindowEvent<unknown>(event, handler);
}

/**
 * The time between two looks at the stored values, in milliseconds. An event can get lost: Tauri reports no
 * failure of the script that carries it, and the subscription can fail.
 */
export const LOOK_AGAIN_MS = 5_000;

/** The longest wait for an answer to a read, in milliseconds. */
export const READ_WAIT_MS = 15_000;

/** What `startReader` reads and calls. */
interface ReaderOptions<R extends { readonly kind: string }> {
  /** The name of the value, for the console. */
  readonly name: string;
  /** Subscribes to the event of a new value. */
  readonly subscribe: EventSubscribe;
  readonly read: () => Promise<R | SubtitlesWindowFailed>;
  /** Receives each answer that is not a failure. */
  readonly take: (answer: R) => void;
  /** Hears of each read that failed. */
  readonly onFailure?: () => void;
  /** True when a look at the stored value is due with no event. The reader asks every `LOOK_AGAIN_MS`. */
  readonly looksAgain: () => boolean;
  readonly startTimer?: StartTimer;
}

/**
 * Reads a value that Rust stores when the listener is in place, and again after each event, and
 * returns the function that stops it. The first read gets the value that Rust stored before the
 * page listened.
 *
 * One read runs at a time. The events that come during a read ask for one more read after it, so a
 * quick row of new values does not read each of them. `take` gets nothing after the stop. A read
 * that fails, or that has no answer in `READ_WAIT_MS`, goes to the console. The next event reads again, and
 * so does the next look (`looksAgain`).
 */
function startReader<R extends { readonly kind: string }>({
  name,
  subscribe,
  read,
  take,
  onFailure,
  looksAgain,
  startTimer = startTimeout,
}: ReaderOptions<R>): () => void {
  let active = true;
  let reading = false;
  let readAgain = false;

  const readOnce = async (): Promise<void> => {
    const answer = await withDeadline<R | SubtitlesWindowFailed>(
      read(),
      READ_WAIT_MS,
      () => ({
        kind: "failed",
        failure: { code: "unknown", detail: "The command gave no answer." },
      }),
      startTimer,
    );
    if (!active) {
      return;
    }
    if (isFailed(answer)) {
      console.error(`Failed to read ${name}:`, answer.failure);
      onFailure?.();
    } else {
      take(answer);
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
        console.error(`Failed to show ${name}:`, error);
      }
    } while (active && readAgain);
    reading = false;
  };

  let stopLook: () => void = () => undefined;
  const lookLater = (): void => {
    stopLook = startTimer(() => {
      lookLater();
      if (!reading && looksAgain()) {
        void pull();
      }
    }, LOOK_AGAIN_MS);
  };
  lookLater();
  const release = startEventListener(
    subscribe,
    () => void pull(),
    () => void pull(),
  );
  return () => {
    active = false;
    stopLook();
    release();
  };
}

function isFailed(answer: { readonly kind: string }): answer is SubtitlesWindowFailed {
  return answer.kind === "failed";
}

/** What `startSubtitleListListener` reads and calls. A test passes fakes. */
export interface SubtitleListListenerOptions {
  /** Receives each list that is newer than the list before it. */
  readonly onList: (list: SubtitleList) => void;
  /** Hears of each read that gave no list: Rust has none, or the read failed. */
  readonly onNoList?: (reason: "empty" | "failed") => void;
  /** Subscribes to `subtitles-window:list-changed`. */
  readonly subscribe?: EventSubscribe;
  /** Reads the stored list. Defaults to `readSubtitleList`. */
  readonly read?: () => Promise<ReadSubtitleListResult>;
  /** True while the page has no list, or knows that a newer one exists. */
  readonly needsList: () => boolean;
  readonly startTimer?: StartTimer;
}

/**
 * Follows the stored list (`startReader`), and returns the function that stops it. `onList` gets no
 * list that is not newer than the last one. With no event, it reads again only while the page needs a
 * list, because a list can be large.
 */
export function startSubtitleListListener({
  onList,
  onNoList,
  subscribe = subscribeTo(BACKEND_EVENTS.SUBTITLES_WINDOW_LIST_CHANGED),
  read = () => readSubtitleList(),
  needsList,
  startTimer,
}: SubtitleListListenerOptions): () => void {
  let shown: number | null = null;
  return startReader<Exclude<ReadSubtitleListResult, SubtitlesWindowFailed>>({
    name: "the subtitle list",
    subscribe,
    read,
    looksAgain: needsList,
    startTimer,
    onFailure: () => onNoList?.("failed"),
    take: ({ list }) => {
      if (list === null) {
        onNoList?.("empty");
      } else if (shown === null || list.revision > shown) {
        onList(list);
        // Only after `onList`: when it throws, the next event gives this list again.
        shown = list.revision;
      }
    },
  });
}

/** What `startCurrentSubtitleListener` reads and calls. A test passes fakes. */
export interface CurrentSubtitleListenerOptions {
  /** Receives each current row, with the revision of its list. */
  readonly onCurrent: (current: CurrentSubtitle) => void;
  /** Subscribes to `subtitles-window:current-changed`. */
  readonly subscribe?: EventSubscribe;
  /** Reads the stored current row. Defaults to `readCurrentSubtitle`. */
  readonly read?: () => Promise<ReadCurrentSubtitleResult>;
  readonly startTimer?: StartTimer;
}

/**
 * Follows the stored current row (`startReader`), and returns the function that stops it. The row
 * can come before or after its list, so the receiver compares the revisions. Each look reads again, so
 * `onCurrent` also gets the same row again. The value is small, and its revision shows a list whose event
 * got lost.
 */
export function startCurrentSubtitleListener({
  onCurrent,
  subscribe = subscribeTo(BACKEND_EVENTS.SUBTITLES_WINDOW_CURRENT_CHANGED),
  read = () => readCurrentSubtitle(),
  startTimer,
}: CurrentSubtitleListenerOptions): () => void {
  return startReader<Exclude<ReadCurrentSubtitleResult, SubtitlesWindowFailed>>({
    name: "the current subtitle",
    subscribe,
    read,
    looksAgain: () => true,
    startTimer,
    take: ({ current }) => {
      if (current !== null) {
        onCurrent(current);
      }
    },
  });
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

/** What `startSubtitlesRequestListener` calls. A test passes a fake `subscribe`. */
export interface SubtitlesRequestListenerOptions {
  /** Receives the number of each request that waits (`takeSubtitlesRequest`). */
  readonly onRequest: (number: number) => void;
  /** Subscribes to `subtitles-window:request`. */
  readonly subscribe?: EventSubscribe;
}

/**
 * Hears the requests of the subtitle window in the main window (ADR 094), and returns the function
 * that stops it. A payload of another shape is ignored.
 */
export function startSubtitlesRequestListener({
  onRequest,
  subscribe = subscribeTo(BACKEND_EVENTS.SUBTITLES_WINDOW_REQUEST),
}: SubtitlesRequestListenerOptions): () => void {
  return startEventListener(subscribe, (payload) => {
    const number = parseSubtitlesRequestNumber(payload);
    if (number !== null) {
      onRequest(number);
    }
  });
}
