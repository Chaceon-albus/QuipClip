/**
 * The actions of the AI window: the start and the stop of the local MCP server, a new token, and the
 * copies for an AI tool.
 *
 * The page reads the token only for a click on a copy button. It never stores the token in a state,
 * shows it or writes it to the console.
 */

import { createStore, type StoreApi } from "zustand/vanilla";
import { readMcpToken, rotateMcpToken, setMcpEnabled } from "@/features/mcp/client";
import {
  DEFAULT_MCP_CLIENT,
  mcpClientConfig,
  type McpClientId,
} from "@/features/mcp/clientConfig";
import {
  mcpStatusMonitor,
  type McpStatusMonitor,
  type McpStatusView,
} from "@/features/mcp/statusMonitor";
import type { McpStatus } from "@/features/mcp/types";
import {
  COPIED_FEEDBACK_MS,
  copyText,
  copyTextWhenReady,
  type CopyOutcome,
} from "@/lib/clipboard";
import { startTimeout, type StartTimer } from "@/lib/timers";

/** The change of the server that runs. */
export type AiAction = "enabling" | "disabling" | "rotating";

/** What a copy button copies. */
export type AiCopyTarget = "address" | "token" | "config";

/**
 * Why a copy failed.
 *
 * - `clipboard`: the web view refused the write.
 * - `tokenUnavailable`: Rust gave no token. Nothing was copied.
 * - `serverChanged`: the server is not the one of the click any more. Nothing was copied.
 * - `tokenChanged`: the clipboard has a token that stopped working during the copy.
 */
export type AiCopyFailure =
  "clipboard" | "tokenUnavailable" | "serverChanged" | "tokenChanged";

export interface AiWindowState {
  readonly action: AiAction | null;
  /** The last action when it failed, until the next action. */
  readonly failedAction: AiAction | null;
  /** True after Regenerate worked, until the next copy, the next action or the stop of the server. */
  readonly hasNewToken: boolean;
  /** True from the click on a copy button until its write ends or the server stops. */
  readonly isCopying: boolean;
  /** The button that shows its confirmation. */
  readonly copied: AiCopyTarget | null;
  readonly copyFailure: AiCopyFailure | null;
  /** The AI tool whose configuration the window copies. */
  readonly client: McpClientId;
}

export const INITIAL_AI_WINDOW_STATE: AiWindowState = {
  action: null,
  failedAction: null,
  hasNewToken: false,
  isCopying: false,
  copied: null,
  copyFailure: null,
  client: DEFAULT_MCP_CLIENT,
};

/**
 * True while no copy can start and the AI tool cannot change: during a copy, whose confirmation must
 * belong to the tool that shows, and while the server changes. The switch and Regenerate do not
 * follow it, so a slow copy never delays the end of the access.
 */
export function isAiCopyLocked(
  { status }: McpStatusView,
  { action, isCopying }: Pick<AiWindowState, "action" | "isCopying">,
): boolean {
  return isCopying || action !== null || status?.busy === true;
}

/** What the controller reads and calls. A test passes fakes. */
export interface AiWindowControllerOptions {
  readonly monitor?: McpStatusMonitor;
  readonly setEnabled?: (enabled: boolean) => Promise<McpStatus | null>;
  readonly rotateToken?: () => Promise<McpStatus | null>;
  readonly readToken?: () => Promise<string | null>;
  readonly copy?: (text: string) => Promise<CopyOutcome>;
  readonly copyWhenReady?: (text: Promise<string>) => Promise<CopyOutcome>;
  readonly startTimer?: StartTimer;
}

export interface AiWindowController {
  readonly store: StoreApi<AiWindowState>;
  readonly monitor: McpStatusMonitor;
  /** Keeps the status current, and returns the function that stops it. */
  readonly start: () => () => void;
  readonly setEnabled: (enabled: boolean) => Promise<void>;
  readonly rotateToken: () => Promise<void>;
  /** Call it in the click handler, before any `await` (`copyTextWhenReady`). */
  readonly copy: (target: AiCopyTarget) => Promise<void>;
  /** Selects the AI tool. It does nothing while `isAiCopyLocked`. */
  readonly setClient: (client: McpClientId) => void;
}

export function createAiWindowController({
  monitor = mcpStatusMonitor,
  setEnabled: sendEnabled = (enabled) => setMcpEnabled(enabled),
  rotateToken: sendRotation = () => rotateMcpToken(),
  readToken = () => readMcpToken(),
  copy: writeText = (text) => copyText(text),
  copyWhenReady = (text) => copyTextWhenReady(text),
  startTimer = startTimeout,
}: AiWindowControllerOptions = {}): AiWindowController {
  const store = createStore<AiWindowState>()(() => INITIAL_AI_WINDOW_STATE);
  /** The number of the newest copy. A copy with a lower number reports nothing. */
  let copyId = 0;
  let stopFeedback: (() => void) | null = null;

  const statusOf = () => monitor.store.getState().status;
  const isLocked = () => isAiCopyLocked(monitor.store.getState(), store.getState());

  /** Gives up the copy in progress, so a write that never ends cannot lock the window. */
  const abandonCopy = () => {
    copyId += 1;
    if (store.getState().isCopying) {
      store.setState({ isCopying: false });
    }
  };

  const clearCopyResult = () => {
    stopFeedback?.();
    stopFeedback = null;
    const { copied, copyFailure } = store.getState();
    if (copied !== null || copyFailure !== null) {
      store.setState({ copied: null, copyFailure: null });
    }
  };

  /**
   * Runs one action, and then has the status after it. A command that failed gives no status, so the
   * monitor reads the cause.
   */
  const run = async (
    action: AiAction,
    send: () => Promise<McpStatus | null>,
    hasWorked: (answered: boolean) => boolean,
  ) => {
    clearCopyResult();
    store.setState({ action, failedAction: null, hasNewToken: false });
    const answer = await send();
    if (answer === null) {
      await monitor.refresh();
    } else {
      monitor.adopt(answer);
    }
    const worked = hasWorked(answer !== null);
    store.setState({
      action: null,
      failedAction: worked ? null : action,
      hasNewToken: worked && action === "rotating",
    });
  };

  const setEnabled = async (enabled: boolean) => {
    const status = statusOf();
    if (
      store.getState().action !== null ||
      status === null ||
      status.running === enabled
    ) {
      return;
    }
    await run(
      enabled ? "enabling" : "disabling",
      () => sendEnabled(enabled),
      () => statusOf()?.running === enabled,
    );
  };

  const rotateToken = async () => {
    if (store.getState().action !== null || statusOf()?.running !== true) {
      return;
    }
    await run("rotating", sendRotation, (answered) => answered);
  };

  /**
   * Copies the token of the server that the window showed at the click, with `url` and `revision`.
   *
   * That server can stop during the copy, and a new one can start at another address. Another program
   * can then have the old port, so the new token must never go beside the old address. The revision
   * grows with each change of the server. A status that Rust reads after the token and that has the
   * same revision therefore proves that the token belongs to the address. The check is a part of the
   * text that the clipboard waits for, because the write must start in the click.
   */
  const copySecret = async (
    target: "token" | "config",
    url: string,
    revision: number,
  ): Promise<AiCopyFailure | null> => {
    const { client } = store.getState();
    const read: { token: string | null; failure: AiCopyFailure } = {
      token: null,
      failure: "tokenUnavailable",
    };
    const text = readToken().then(async (token) => {
      if (token === null) {
        throw new Error("The server gave no token.");
      }
      await monitor.refresh();
      const current = statusOf();
      if (current?.url !== url || current.revision !== revision) {
        read.failure = "serverChanged";
        throw new Error("The server changed during the copy.");
      }
      const content =
        target === "token" ? token : mcpClientConfig(client, { url, token });
      read.token = token;
      return content;
    });
    const outcome = await copyWhenReady(text);
    if (read.token === null) {
      return read.failure;
    }
    if (outcome === "failed") {
      return "clipboard";
    }
    // The server can stop, or its token can change, between the read and the write. While Regenerate
    // runs, Rust can still give the token that stops working a moment later. That answer can also
    // arrive after Regenerate ended, and then only the revision tells of the new token.
    const lastToken = await readToken();
    const now = statusOf();
    const isCurrent =
      lastToken === read.token &&
      store.getState().action !== "rotating" &&
      now?.url === url &&
      now.revision === revision;
    return isCurrent ? null : "tokenChanged";
  };

  const copy = async (target: AiCopyTarget) => {
    const status = statusOf();
    if (isLocked() || status === null || !status.running || status.url === null) {
      return;
    }
    copyId += 1;
    const id = copyId;
    clearCopyResult();
    store.setState({ isCopying: true, hasNewToken: false });
    let failure: AiCopyFailure | null;
    try {
      failure =
        target === "address"
          ? (await writeText(status.url)) === "copied"
            ? null
            : "clipboard"
          : await copySecret(target, status.url, status.revision);
    } finally {
      if (id === copyId) {
        store.setState({ isCopying: false });
      }
    }
    // The rows with the copy buttons are gone when the server is off. After another start they are
    // back, and a copy from before the stop has no place there.
    if (id !== copyId || statusOf()?.running !== true) {
      return;
    }
    if (failure !== null) {
      store.setState({ copied: null, copyFailure: failure });
      return;
    }
    store.setState({ copied: target, copyFailure: null });
    stopFeedback = startTimer(clearCopyResult, COPIED_FEEDBACK_MS);
  };

  return {
    store,
    monitor,
    setEnabled,
    rotateToken,
    copy,
    setClient: (client) => {
      if (isLocked()) {
        return;
      }
      clearCopyResult();
      store.setState({ client });
    },
    start: () => {
      const unsubscribe = monitor.store.subscribe(({ status }) => {
        if (status?.running !== true) {
          clearCopyResult();
        }
        // A read that failed says nothing about the server, so it does not unlock.
        if (status?.running === false) {
          abandonCopy();
          store.setState({ hasNewToken: false });
        }
      });
      const stopMonitor = monitor.start();
      return () => {
        stopMonitor();
        unsubscribe();
        abandonCopy();
        clearCopyResult();
      };
    },
  };
}
