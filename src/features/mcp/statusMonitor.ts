/**
 * Keeps the status of the local MCP server current in one window.
 *
 * Rust sends `mcp:changed` with no payload when the server started, stopped or failed, and when its
 * token changed. The monitor then reads the status. An event can fail to reach the window, also the
 * event of a start, so the monitor reads the status at an interval too. The interval is long while
 * the server is off. A hidden page reads nothing at the interval, and it reads once when it shows
 * again or its window gets the focus.
 */

import { useStore } from "zustand";
import { createStore, type StoreApi } from "zustand/vanilla";
import {
  BACKEND_EVENTS,
  listenWindowEvent,
  startEventListener,
  type EventSubscribe,
} from "@/lib/ipc";
import { startTimeout, type StartTimer } from "@/lib/timers";
import { readMcpStatus } from "./client";
import type { McpStatus } from "./types";

/** The time between two reads while the server runs or changes, in milliseconds. */
export const MCP_STATUS_INTERVAL_MS = 2_000;

/** The time between two reads while the server is off, in milliseconds. */
export const MCP_STATUS_IDLE_MS = 15_000;

/** The time from a read that failed to the next one, in milliseconds. */
export const MCP_STATUS_RETRY_MS = 5_000;

/** What a window knows about the server. */
export type McpStatusView =
  /** No read ended yet. */
  | { readonly phase: "loading"; readonly status: null }
  | { readonly phase: "ready"; readonly status: McpStatus }
  /** The last read failed. */
  | { readonly phase: "unreadable"; readonly status: null };

const LOADING: McpStatusView = { phase: "loading", status: null };
const UNREADABLE: McpStatusView = { phase: "unreadable", status: null };

function delayAfter({ phase, status }: McpStatusView): number {
  if (phase === "unreadable") {
    return MCP_STATUS_RETRY_MS;
  }
  return phase === "ready" && !status.running && !status.busy
    ? MCP_STATUS_IDLE_MS
    : MCP_STATUS_INTERVAL_MS;
}

/**
 * Calls `onAttention` when the window gets the focus and at each change of the visibility of the
 * page, until the returned function runs.
 */
export function subscribeToAttention(onAttention: () => void): () => void {
  if (typeof window === "undefined") {
    return () => {};
  }
  window.addEventListener("focus", onAttention);
  document.addEventListener("visibilitychange", onAttention);
  return () => {
    window.removeEventListener("focus", onAttention);
    document.removeEventListener("visibilitychange", onAttention);
  };
}

/** What the monitor reads and calls. A test passes fakes. */
export interface McpStatusMonitorOptions {
  /** Reads the status, or null when the read failed. It does not reject. */
  readonly read?: () => Promise<McpStatus | null>;
  readonly subscribe?: EventSubscribe;
  readonly startTimer?: StartTimer;
  readonly isPageHidden?: () => boolean;
  /** Reports the focus of the window and a change of the visibility, until the release runs. */
  readonly onAttention?: (handler: () => void) => () => void;
}

export interface McpStatusMonitor {
  readonly store: StoreApi<McpStatusView>;
  /** Starts the reads, and returns the function that stops them. */
  readonly start: () => () => void;
  /** Reads the status. The promise resolves after a read that began after this call. */
  readonly refresh: () => Promise<void>;
  /** Takes the status that a command answered. */
  readonly adopt: (status: McpStatus) => void;
}

export function createMcpStatusMonitor({
  read = () => readMcpStatus(),
  subscribe = (handler) =>
    listenWindowEvent<unknown>(BACKEND_EVENTS.MCP_CHANGED, handler),
  startTimer = startTimeout,
  isPageHidden = () =>
    typeof document !== "undefined" && document.visibilityState === "hidden",
  onAttention = subscribeToAttention,
}: McpStatusMonitorOptions = {}): McpStatusMonitor {
  const store = createStore<McpStatusView>()(() => LOADING);
  let active = false;
  let stopTimer: (() => void) | null = null;
  /** The highest revision so far. It also counts while the last read failed. */
  let newestRevision = -1;
  let reading: Promise<void> | null = null;
  /** The read that starts after `reading` ends. */
  let next: Promise<void> | null = null;

  const disarm = () => {
    stopTimer?.();
    stopTimer = null;
  };

  /** Sets the time of the next read. A hidden page only sets the time again. */
  const arm = () => {
    disarm();
    if (!active) {
      return;
    }
    const delayMs = delayAfter(store.getState());
    stopTimer = startTimer(() => {
      stopTimer = null;
      if (isPageHidden()) {
        arm();
      } else {
        void refresh();
      }
    }, delayMs);
  };

  const adopt = (status: McpStatus) => {
    // An answer can arrive after the answer of a later call.
    if (status.revision >= newestRevision) {
      const isNew =
        status.revision > newestRevision || store.getState().phase !== "ready";
      newestRevision = status.revision;
      if (isNew) {
        store.setState({ phase: "ready", status }, true);
      }
    }
    arm();
  };

  const begin = (): Promise<void> => {
    const current = read().then((status) => {
      reading = null;
      if (status === null) {
        store.setState(UNREADABLE, true);
        arm();
      } else {
        adopt(status);
      }
    });
    reading = current;
    return current;
  };

  const refresh = (): Promise<void> => {
    if (reading === null) {
      return begin();
    }
    // Rust can have answered the read in progress before the change that caused this call.
    next ??= reading.then(() => {
      next = null;
      return begin();
    });
    return next;
  };

  return {
    store,
    adopt,
    refresh,
    start: () => {
      active = true;
      const readAgain = () => {
        void refresh();
      };
      const release = startEventListener(subscribe, readAgain, readAgain);
      const releaseAttention = onAttention(() => {
        // The focus and the visibility can come together, and one read is enough for both.
        if (!isPageHidden() && reading === null) {
          readAgain();
        }
      });
      // The first read waits for the subscription, which can also never answer.
      arm();
      return () => {
        active = false;
        release();
        releaseAttention();
        disarm();
      };
    },
  };
}

/** The monitor of this window. The toolbar button starts it in the main window, and the AI window in its own. */
export const mcpStatusMonitor = createMcpStatusMonitor();

/** A part of the status of `mcpStatusMonitor`. */
export function useMcpStatus<T>(selector: (view: McpStatusView) => T): T {
  return useStore(mcpStatusMonitor.store, selector);
}
