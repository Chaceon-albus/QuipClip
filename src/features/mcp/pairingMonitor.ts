/**
 * Keeps the pairing code and the paired clients of the local MCP server current in the AI window
 * (ADR 117).
 *
 * No event tells of a code that a client used or of a client that left, so the monitor reads both each
 * second while the server runs. A read never makes a new code: only `refreshCode` does.
 *
 * An answer can arrive after a later call or after a change of the server. Such an answer changes
 * nothing, so an old code never comes back.
 */

import { createStore, type StoreApi } from "zustand/vanilla";
import { startTimeout, withDeadline, type StartTimer } from "@/lib/timers";
import { readMcpPairing, refreshMcpCode, revokeMcpConnection } from "./client";
import { MCP_STATUS_RETRY_MS, subscribeToAttention } from "./statusMonitor";
import type { McpConnection, McpPairing } from "./types";

/** The time between two reads, in milliseconds. The rest of the time of the code follows it. */
export const MCP_PAIRING_INTERVAL_MS = 1_000;

/** The time after which a `disconnect` with no answer failed, in milliseconds. */
export const MCP_DISCONNECT_WAIT_MS = 5_000;

/**
 * The time after which the monitor gives up a read or a new code with no answer, in milliseconds. A
 * read is then free to start again.
 */
export const MCP_ANSWER_WAIT_MS = 5_000;

/** The longest time that `checkCode` waits for a read, in milliseconds. */
export const MCP_CODE_CHECK_MS = 2_000;

export interface McpPairingState {
  /**
   * - `off`: the monitor follows no server.
   * - `loading`: no read of this server ended yet.
   * - `unavailable`: no client can pair with this server. Direct HTTP can still work.
   */
  readonly phase: "off" | "loading" | "ready" | "unavailable";
  /** The code that a client can use now, or null. */
  readonly code: string | null;
  /** The rest of the time of `code` at the last read, in milliseconds. */
  readonly remainingMs: number;
  /** True while Rust makes a new code. The old one does not show then. */
  readonly isRefreshing: boolean;
  /** The clients that Rust lists. A client stays here until Rust confirms its end. */
  readonly connections: readonly McpConnection[];
  /** The ids of the clients with a `disconnect` in progress. */
  readonly disconnecting: readonly string[];
  /**
   * The ids of the clients whose last `disconnect` failed. An id stays until the next `disconnect` of
   * the client, or until Rust confirms that the client is gone.
   */
  readonly failedDisconnects: readonly string[];
}

const EMPTY = {
  code: null,
  remainingMs: 0,
  isRefreshing: false,
  connections: [],
  disconnecting: [],
  failedDisconnects: [],
};
export const MCP_PAIRING_OFF: McpPairingState = { phase: "off", ...EMPTY };
const LOADING: McpPairingState = { phase: "loading", ...EMPTY };
const UNAVAILABLE: McpPairingState = { phase: "unavailable", ...EMPTY };

/** The end of a `refreshCode`. */
export type McpCodeResult =
  | { readonly kind: "code"; readonly code: string }
  /** Rust gave no code or did not answer in time, or the time of the code ended before it arrived. */
  | { readonly kind: "failed" }
  /** The server changed, or a later `refreshCode` replaced this code. */
  | { readonly kind: "replaced" };

/**
 * The end of a `disconnect`.
 *
 * - `disconnected`: Rust confirmed that the client is gone.
 * - `failed`: the command failed or did not answer in time. The client can still have its access.
 * - `superseded`: the server changed, or a `disconnect` of the same client was already in progress.
 */
export type McpDisconnectResult = "disconnected" | "failed" | "superseded";

/** What the monitor reads and calls. A test passes fakes. No command rejects. */
export interface McpPairingMonitorOptions {
  readonly read?: () => Promise<McpPairing | null>;
  readonly refresh?: () => Promise<McpPairing | null>;
  readonly revoke?: (id: string) => Promise<boolean | null>;
  readonly startTimer?: StartTimer;
  /** A clock that never goes back, in milliseconds. */
  readonly now?: () => number;
  readonly isPageHidden?: () => boolean;
  readonly onAttention?: (handler: () => void) => () => void;
}

export interface McpPairingMonitor {
  readonly store: StoreApi<McpPairingState>;
  /**
   * Follows the server with the revision `server`, or none for null. Another revision is another
   * server or another token, so all that belongs to the old one goes away at once.
   */
  readonly follow: (server: number | null) => void;
  /** Replaces the code. It starts the command before it returns. */
  readonly refreshCode: () => Promise<McpCodeResult>;
  /**
   * Reads the pairing again, also during another read, and tells whether a client can still use `code`.
   * When Rust is slow, the clock and the last answer decide.
   */
  readonly checkCode: (code: string) => Promise<boolean>;
  /** Ends the access of a client, which stays in the list until Rust confirms the end. */
  readonly disconnect: (id: string) => Promise<McpDisconnectResult>;
}

/** A read or a new code that Rust still has to answer. */
interface PairingRequest {
  /** The start on the clock of `now`. */
  readonly startedMs: number;
  /** The place in the order of all requests. The first one has 1. */
  readonly order: number;
}

/** A `disconnect` in progress. */
interface DisconnectAttempt {
  readonly startedMs: number;
  /** Does nothing after the first call. */
  readonly end: (result: McpDisconnectResult) => void;
}

export function createMcpPairingMonitor({
  read: sendRead = () => readMcpPairing(),
  refresh: sendRefresh = () => refreshMcpCode(),
  revoke: sendRevoke = (id) => revokeMcpConnection(id),
  startTimer = startTimeout,
  now = () => performance.now(),
  isPageHidden = () =>
    typeof document !== "undefined" && document.visibilityState === "hidden",
  onAttention = subscribeToAttention,
}: McpPairingMonitorOptions = {}): McpPairingMonitor {
  const store = createStore<McpPairingState>()(() => MCP_PAIRING_OFF);
  let server: number | null = null;
  /** Grows with each change of the server and each new code. A new code from before it is too old. */
  let epoch = 0;
  /**
   * The read whose answer counts. A change of the server, a new code and a later read each take its
   * place, and its answer then changes nothing.
   */
  let reading: (PairingRequest & { readonly done: Promise<void> }) | null = null;
  /** The number of requests so far. */
  let requests = 0;
  /** The last code of Rust, also after its end, and that end on the clock of `now`. */
  let lastCode: string | null = null;
  let endsAtMs = 0;
  const attempts = new Map<string, DisconnectAttempt>();
  const failed = new Set<string>();
  /**
   * The clients that are gone, each with the number of requests at that time. The answer to one of
   * those requests can still have the client.
   */
  const gone = new Map<string, number>();
  let stopTimer: (() => void) | null = null;
  let releaseAttention: (() => void) | null = null;

  const begin = (): PairingRequest => {
    requests += 1;
    return { startedMs: now(), order: requests };
  };

  const progress = () => ({
    disconnecting: [...attempts.keys()],
    failedDisconnects: [...failed],
  });

  /** Ends each `disconnect` whose client is gone, and forgets its failure. */
  const settleGone = (listed: readonly McpConnection[]) => {
    const ids = new Set(listed.map(({ id }) => id));
    for (const [id, { end }] of attempts) {
      if (!ids.has(id)) {
        end("disconnected");
      }
    }
    for (const id of failed) {
      if (!ids.has(id)) {
        failed.delete(id);
      }
    }
  };

  const take = (
    { code, remainingMs, connections }: McpPairing,
    { startedMs, order }: PairingRequest,
  ) => {
    if (code === null) {
      // A code that ended never works again, so no answer can bring it back.
      endsAtMs = Number.NEGATIVE_INFINITY;
    } else {
      // Rust measured the rest after the start of the request, so this end is never too late. A slow
      // answer about the same code must not extend its time.
      const end = startedMs + remainingMs;
      endsAtMs = code === lastCode ? Math.min(endsAtMs, end) : end;
      lastCode = code;
    }
    const restMs = Math.max(0, endsAtMs - now());
    const listed = connections.filter(({ id }) => order > (gone.get(id) ?? 0));
    settleGone(listed);
    store.setState({
      phase: "ready",
      code: restMs === 0 ? null : code,
      remainingMs: restMs,
      isRefreshing: false,
      connections: listed,
      ...progress(),
    });
  };

  /** Counts the time of the code without Rust, so a slow answer never shows a code after its end. */
  const age = () => {
    if (store.getState().code !== null) {
      const remainingMs = Math.max(0, endsAtMs - now());
      store.setState(remainingMs === 0 ? { code: null, remainingMs } : { remainingMs });
    }
  };

  /** The read in progress, or null. A read that Rust does not answer in time blocks no later one. */
  const pendingRead = () =>
    reading !== null && now() - reading.startedMs < MCP_ANSWER_WAIT_MS ? reading : null;

  /** Resolves after the read that is in progress, or after a new one. */
  const read = (): Promise<void> => {
    const pending = pendingRead();
    if (pending !== null) {
      return pending.done;
    }
    const request = begin();
    const done = sendRead().then((answer) => {
      if (reading?.order !== request.order) {
        return;
      }
      reading = null;
      if (answer === null) {
        store.setState({ ...UNAVAILABLE, ...progress() });
      } else {
        take(answer, request);
      }
    });
    reading = { ...request, done };
    return done;
  };

  /** Gives up each `disconnect` that Rust does not answer, so the user can try again. */
  const endStalled = () => {
    for (const { startedMs, end } of attempts.values()) {
      if (now() - startedMs >= MCP_DISCONNECT_WAIT_MS) {
        end("failed");
      }
    }
  };

  const update = () => {
    endStalled();
    // This comes before each read, because Rust can leave that one without an answer too.
    age();
    if (!isPageHidden() && !store.getState().isRefreshing && pendingRead() === null) {
      void read();
    }
  };

  const disarm = () => {
    stopTimer?.();
    stopTimer = null;
  };

  const arm = () => {
    disarm();
    stopTimer = startTimer(
      () => {
        update();
        arm();
      },
      store.getState().phase === "unavailable"
        ? MCP_STATUS_RETRY_MS
        : MCP_PAIRING_INTERVAL_MS,
    );
  };

  return {
    store,
    follow: (next) => {
      if (next === server) {
        return;
      }
      server = next;
      epoch += 1;
      reading = null;
      for (const { end } of attempts.values()) {
        end("superseded");
      }
      failed.clear();
      gone.clear();
      lastCode = null;
      disarm();
      releaseAttention?.();
      releaseAttention = null;
      store.setState(next === null ? MCP_PAIRING_OFF : LOADING);
      if (next !== null) {
        // A page that was hidden can still show an old time.
        releaseAttention = onAttention(update);
        void read();
        arm();
      }
    },
    refreshCode: async () => {
      if (server === null) {
        return { kind: "replaced" };
      }
      epoch += 1;
      reading = null;
      const own = epoch;
      const request = begin();
      store.setState({ code: null, remainingMs: 0, isRefreshing: true });
      const answer = await withDeadline(
        sendRefresh(),
        MCP_ANSWER_WAIT_MS,
        () => null,
        startTimer,
      );
      if (own !== epoch) {
        return { kind: "replaced" };
      }
      if (answer === null) {
        // The next read tells whether a client can still pair.
        store.setState({ isRefreshing: false });
        void read();
        return { kind: "failed" };
      }
      take(answer, request);
      const { code } = store.getState();
      return code === null ? { kind: "failed" } : { kind: "code", code };
    },
    checkCode: async (code) => {
      if (server === null) {
        return false;
      }
      // Rust can have answered the read in progress before a client used the code. A new read takes its
      // place, and the answer of the old one then changes nothing.
      reading = null;
      await withDeadline(read(), MCP_CODE_CHECK_MS, () => {}, startTimer);
      age();
      return store.getState().code === code;
    },
    disconnect: (id) =>
      new Promise((resolve) => {
        if (server === null || attempts.has(id)) {
          resolve("superseded");
          return;
        }
        const attempt: DisconnectAttempt = {
          startedMs: now(),
          end: (result) => {
            // A late answer says nothing about a later attempt. The reads tell when the client is gone.
            if (attempts.get(id) !== attempt) {
              return;
            }
            attempts.delete(id);
            if (result === "failed") {
              failed.add(id);
            } else if (result === "disconnected") {
              gone.set(id, requests);
            }
            store.setState(({ connections }) => ({
              connections: connections.filter(
                (connection) => result !== "disconnected" || connection.id !== id,
              ),
              ...progress(),
            }));
            resolve(result);
          },
        };
        attempts.set(id, attempt);
        failed.delete(id);
        store.setState(progress());
        void sendRevoke(id).then((answer) => {
          // False means that the client had left already.
          attempt.end(answer === null ? "failed" : "disconnected");
        });
      }),
  };
}
