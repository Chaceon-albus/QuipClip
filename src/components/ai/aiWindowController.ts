/**
 * The actions of the AI window: the start and the stop of the local MCP server, a new token, the
 * pairing code with the clients that used one, and the copies for an AI tool.
 *
 * The page reads the token only for a click on a copy button. It never stores the token in a state,
 * shows it or writes it to the console. The pairing code shows, because the user can type it.
 */

import { createStore, type StoreApi } from "zustand/vanilla";
import {
  readMcpBridgeCommand,
  readMcpToken,
  rotateMcpToken,
  setMcpEnabled,
  type McpEnabledAnswer,
} from "@/features/mcp/client";
import {
  DEFAULT_MCP_CLIENT,
  mcpBridgeConfig,
  mcpClientConfig,
  type McpClientId,
} from "@/features/mcp/clientConfig";
import { pickMcpFolder, type McpFolderPick } from "@/features/mcp/folderDialog";
import {
  createMcpPairingMonitor,
  MCP_ANSWER_WAIT_MS,
  type McpPairingMonitor,
} from "@/features/mcp/pairingMonitor";
import {
  mcpStatusMonitor,
  type McpStatusMonitor,
  type McpStatusView,
} from "@/features/mcp/statusMonitor";
import {
  mcpGrantsOf,
  missingMcpFolders,
  NO_MCP_FOLDERS,
  NO_MCP_GRANTS,
  type McpFolder,
  type McpFolders,
  type McpGrant,
  type McpGrants,
  type McpStatus,
} from "@/features/mcp/types";
import {
  COPIED_FEEDBACK_MS,
  copyText,
  copyTextWhenReady,
  type CopyOutcome,
} from "@/lib/clipboard";
import { startTimeout, withDeadline, type StartTimer } from "@/lib/timers";
import { choiceForMode, type AiAccessMode } from "./aiAccessMode";

/** The change of the server that runs. */
export type AiAction = "enabling" | "disabling" | "rotating";

/** What a direct client needs: the parts of the configuration, and the configuration itself. */
export type AiDirectTarget = "address" | "token" | "config";

/** What a copy button copies. `setup` is the configuration that starts the bridge. */
export type AiCopyTarget = AiDirectTarget | "prompt" | "setup";

/**
 * Why a copy failed.
 *
 * - `clipboard`: the web view refused the write.
 * - `tokenUnavailable`: Rust gave no token. Nothing was copied.
 * - `serverChanged`: the server is not the one of the click any more. Nothing was copied.
 * - `tokenChanged`: the clipboard has a token that stopped working during the copy.
 * - `codeUnavailable`: Rust gave no new pairing code. A press on New Code can also end so.
 * - `codeChanged`: the clipboard has a pairing code that stopped working during the copy.
 * - `setupUnavailable`: Rust gave no path of QuipClip, or the prompt cannot hold the path. Nothing was
 *   copied.
 */
export type AiCopyFailure =
  | "clipboard"
  | "tokenUnavailable"
  | "serverChanged"
  | "tokenChanged"
  | "codeUnavailable"
  | "codeChanged"
  | "setupUnavailable";

export interface AiWindowState {
  readonly action: AiAction | null;
  /** The last action when it failed, until the next action. */
  readonly failedAction: AiAction | null;
  /** True after Regenerate worked, until the next copy, the next action or the stop of the server. */
  readonly hasNewToken: boolean;
  /**
   * True from the click on a copy button until its write ends. The stop of the server also ends it,
   * but not for the copy of the setup, which needs no server.
   */
  readonly isCopying: boolean;
  /** The button that shows its confirmation. */
  readonly copied: AiCopyTarget | null;
  /** The failure of a copy that needs the server. */
  readonly copyFailure: AiCopyFailure | null;
  /** The failure of the copy of the setup, which also works while the server is off. */
  readonly setupFailure: AiCopyFailure | null;
  /**
   * The change of the pairing that just worked, for a screen reader. A client that stayed connected is
   * in the state of the pairing (`failedDisconnects`), so no result of a copy hides it.
   */
  readonly pairingDone: "newCode" | "disconnected" | null;
  /** The AI tool whose setup and configuration the window copies. */
  readonly client: McpClientId;
  /**
   * What the next start gives besides the read of the project. Each start ends the choices, except one
   * that Rust refused (`isStartRefused`) or that a folder stopped (`isStartBlocked`). The status tells
   * what a server gives (`mcpGrantsOf`).
   */
  readonly choices: McpGrants;
  /**
   * True while the user chooses the grants one by one. It ends together with `choices`. `accessModeOf`
   * makes the access mode from both.
   */
  readonly isCustom: boolean;
  /**
   * The folders for the next start. They end together with `choices`. A folder that no choice needs
   * stays here until then, so the user can turn the choice on again.
   */
  readonly folders: McpFolders;
  /** The folder whose dialog is open. */
  readonly choosingFolder: McpFolder | null;
  /** The folder whose dialog did not open, until the next try or start. */
  readonly folderFailure: McpFolder | null;
  /**
   * True after a folder stopped the start: a choice has none, or Rust could not use it. It ends with a
   * change that leaves no folder missing, and with a start that has another end.
   */
  readonly isStartBlocked: boolean;
}

/** The state after the end of the choices. The next start must not repeat them without the user. */
const NO_CHOICES = {
  choices: NO_MCP_GRANTS,
  isCustom: false,
  folders: NO_MCP_FOLDERS,
  folderFailure: null,
  isStartBlocked: false,
} as const satisfies Partial<AiWindowState>;

export const INITIAL_AI_WINDOW_STATE: AiWindowState = {
  action: null,
  failedAction: null,
  hasNewToken: false,
  isCopying: false,
  copied: null,
  copyFailure: null,
  setupFailure: null,
  pairingDone: null,
  client: DEFAULT_MCP_CLIENT,
  choosingFolder: null,
  ...NO_CHOICES,
};

/** True while the grants and their folders cannot change: from a start until the end of the stop. */
export function isGrantChoiceLocked(
  { status }: McpStatusView,
  { action }: Pick<AiWindowState, "action">,
): boolean {
  return action !== null || status === null || status.running || status.busy;
}

/**
 * True when `status`, read after a start, proves that no server ran. After each other end, a server can
 * have used the choices of the user and stopped before the window saw it run.
 */
function isStartRefused(status: McpStatus | null): boolean {
  return (
    status !== null &&
    !status.running &&
    !status.busy &&
    (status.error === "startFailed" || status.error === "projectUnavailable")
  );
}

/**
 * True while no copy that needs the server can start, and while the code and the AI tool cannot
 * change: during a copy, whose confirmation must belong to the code and the tool that show, and while
 * the server changes. The switch, Regenerate and Disconnect do not follow it, so a slow copy never
 * delays the end of an access. The copy of the setup waits only for another copy.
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
  readonly pairing?: McpPairingMonitor;
  readonly setEnabled?: (
    enabled: boolean,
    grants: McpGrants,
    folders: McpFolders,
  ) => Promise<McpEnabledAnswer>;
  readonly pickFolder?: (title: string) => Promise<McpFolderPick>;
  readonly rotateToken?: () => Promise<McpStatus | null>;
  readonly readToken?: () => Promise<string | null>;
  readonly readBridgeCommand?: () => Promise<string | null>;
  readonly copy?: (text: string) => Promise<CopyOutcome>;
  /** `isCurrent` tells whether a late write can still replace what the clipboard has. */
  readonly copyWhenReady?: (
    text: Promise<string>,
    isCurrent: () => boolean,
  ) => Promise<CopyOutcome>;
  readonly startTimer?: StartTimer;
}

/**
 * Makes the connection prompt from a new pairing code, the grants of its server and the path of
 * QuipClip. Null means that the prompt cannot hold the path.
 */
export type FormatPrompt = (
  code: string,
  grants: McpGrants,
  command: string,
) => string | null;

export interface AiWindowController {
  readonly store: StoreApi<AiWindowState>;
  readonly monitor: McpStatusMonitor;
  readonly pairing: McpPairingMonitor;
  /** Keeps the status and the pairing current, and returns the function that stops it. */
  readonly start: () => () => void;
  /** Starts or stops the server. While a choice has no folder, a start only sets `isStartBlocked`. */
  readonly setEnabled: (enabled: boolean) => Promise<void>;
  /**
   * Selects the access mode of the next start. A preset replaces all choices in one change, and `custom`
   * keeps them. It does nothing while `isGrantChoiceLocked`.
   */
  readonly setAccessMode: (mode: AiAccessMode) => void;
  /**
   * Chooses whether the next start gives `grant`, which makes the access a free choice. It does nothing
   * while `isGrantChoiceLocked`.
   */
  readonly setGrant: (grant: McpGrant, allowed: boolean) => void;
  /**
   * Opens the native dialog for `folder`, with a translated `title`. Call it only for a click. A cancel
   * keeps the folder of before. It does nothing while `isGrantChoiceLocked` and while a dialog is open.
   */
  readonly chooseFolder: (folder: McpFolder, title: string) => Promise<void>;
  readonly rotateToken: () => Promise<void>;
  // Call each copy in the click handler, before any `await` (`copyTextWhenReady`).
  readonly copy: (target: AiDirectTarget) => Promise<void>;
  /** Copies the prompt that `format` makes with a new pairing code. The old code stops working. */
  readonly copyPrompt: (format: FormatPrompt) => Promise<void>;
  /** Copies the configuration that starts the bridge. The server can be off. */
  readonly copySetup: () => Promise<void>;
  /** Replaces the pairing code. */
  readonly refreshCode: () => Promise<void>;
  /** Ends the access of one client. It also works during a copy, and again after a failure. */
  readonly disconnect: (id: string) => Promise<void>;
  /** Selects the AI tool. It does nothing while `isAiCopyLocked`. */
  readonly setClient: (client: McpClientId) => void;
}

export function createAiWindowController({
  monitor = mcpStatusMonitor,
  pairing = createMcpPairingMonitor(),
  setEnabled: sendEnabled = (enabled, grants, folders) =>
    setMcpEnabled(enabled, grants, folders),
  pickFolder = (title) => pickMcpFolder(title),
  rotateToken: sendRotation = () => rotateMcpToken(),
  readToken = () => readMcpToken(),
  readBridgeCommand = () => readMcpBridgeCommand(),
  copy: writeText = (text) => copyText(text),
  copyWhenReady = (text, isCurrent) =>
    copyTextWhenReady(text, undefined, undefined, isCurrent),
  startTimer = startTimeout,
}: AiWindowControllerOptions = {}): AiWindowController {
  const store = createStore<AiWindowState>()(() => INITIAL_AI_WINDOW_STATE);
  /** The number of the newest copy. A copy with a lower number reports nothing. */
  let copyId = 0;
  /** What the copy in progress copies. */
  let copying: AiCopyTarget | null = null;
  let stopFeedback: (() => void) | null = null;

  const statusOf = () => monitor.store.getState().status;
  const isLocked = () => isAiCopyLocked(monitor.store.getState(), store.getState());

  /** Gives up the copy in progress, so a write that never ends cannot lock the window. */
  const abandonCopy = () => {
    copyId += 1;
    copying = null;
    if (store.getState().isCopying) {
      store.setState({ isCopying: false });
    }
  };

  const clearConfirmation = () => {
    stopFeedback?.();
    stopFeedback = null;
    const { copied, pairingDone } = store.getState();
    if ((copied ?? pairingDone) !== null) {
      store.setState({ copied: null, pairingDone: null });
    }
  };

  /** Clears the results of the last action, for the next one. */
  const clearResult = () => {
    clearConfirmation();
    const { copyFailure, setupFailure } = store.getState();
    if ((copyFailure ?? setupFailure) !== null) {
      store.setState({ copyFailure: null, setupFailure: null });
    }
  };

  /**
   * Shows the end of an action that worked, for a short time. Each action clears the older failures at
   * its start, so a failure that is there now is newer and stays.
   */
  const confirm = (result: Pick<Partial<AiWindowState>, "copied" | "pairingDone">) => {
    clearConfirmation();
    store.setState(result);
    stopFeedback = startTimer(clearConfirmation, COPIED_FEEDBACK_MS);
  };

  /** Shows a failure until the next action. */
  const fail = (
    result: Pick<Partial<AiWindowState>, "copyFailure" | "setupFailure">,
  ) => {
    clearResult();
    store.setState(result);
  };

  /**
   * Follows the pairing of the server that runs and does not change. The code and the clients of
   * another moment do not show: a stop or a new token ends them, and that must not wait for Rust.
   */
  const followPairing = () => {
    const status = statusOf();
    const isSteady =
      store.getState().action === null && status?.running === true && !status.busy;
    pairing.follow(isSteady ? status.revision : null);
  };

  /**
   * Runs one action, and then has the status after it. A command that failed gives no status, so the
   * monitor reads the cause.
   */
  const run = async (
    action: AiAction,
    send: () => Promise<McpEnabledAnswer>,
    hasWorked: (answered: boolean) => boolean,
  ) => {
    clearResult();
    store.setState({
      action,
      failedAction: null,
      hasNewToken: false,
      folderFailure: null,
    });
    const answer = await send();
    const hasStatus = answer !== null && answer !== "folderUnavailable";
    if (hasStatus) {
      monitor.adopt(answer);
    } else {
      await monitor.refresh();
    }
    const worked = hasWorked(hasStatus);
    // The rejection itself proves that this start used no choice, so the user can change the folder.
    const isBlocked = answer === "folderUnavailable" && statusOf()?.running !== true;
    const endsChoices =
      action === "enabling" && !isBlocked && !isStartRefused(statusOf());
    store.setState({
      action: null,
      failedAction: worked || isBlocked ? null : action,
      hasNewToken: worked && action === "rotating",
      isStartBlocked: isBlocked,
      // In the same change as the end of the action, so no other start can use the choices again.
      ...(endsChoices ? NO_CHOICES : {}),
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
    const { choices, folders } = store.getState();
    if (enabled && missingMcpFolders(choices, folders).length > 0) {
      clearResult();
      store.setState({ failedAction: null, isStartBlocked: true });
      return;
    }
    await run(
      enabled ? "enabling" : "disabling",
      () =>
        enabled
          ? sendEnabled(true, choices, folders)
          : sendEnabled(false, NO_MCP_GRANTS, NO_MCP_FOLDERS),
      () => statusOf()?.running === enabled,
    );
  };

  /** Changes what the next start gives. The message of a blocked start ends with its reason. */
  const changeChoices = (
    change: Pick<Partial<AiWindowState>, "choices" | "isCustom" | "folders">,
  ) => {
    const { choices, folders } = { ...store.getState(), ...change };
    const isComplete = missingMcpFolders(choices, folders).length === 0;
    store.setState({ ...change, ...(isComplete ? { isStartBlocked: false } : {}) });
  };

  const setAccessMode = (mode: AiAccessMode) => {
    const state = store.getState();
    if (!isGrantChoiceLocked(monitor.store.getState(), state)) {
      changeChoices(choiceForMode(mode, state.choices));
    }
  };

  const setGrant = (grant: McpGrant, allowed: boolean) => {
    const state = store.getState();
    if (!isGrantChoiceLocked(monitor.store.getState(), state)) {
      changeChoices({
        choices: { ...state.choices, [grant]: allowed },
        isCustom: true,
      });
    }
  };

  const chooseFolder = async (folder: McpFolder, title: string) => {
    const before = store.getState();
    if (
      before.choosingFolder !== null ||
      isGrantChoiceLocked(monitor.store.getState(), before)
    ) {
      return;
    }
    store.setState({ choosingFolder: folder, folderFailure: null });
    const pick = await pickFolder(title);
    store.setState({ choosingFolder: null });
    const { action, folders } = store.getState();
    // A server that started during the dialog has the older folders.
    if (action !== null || statusOf()?.running === true) {
      return;
    }
    if (pick.kind === "picked") {
      changeChoices({ folders: { ...folders, [folder]: pick.path } });
    } else if (pick.kind === "failed") {
      store.setState({ folderFailure: folder });
    }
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
    isCurrent: () => boolean,
  ): Promise<AiCopyFailure | null> => {
    const { client } = store.getState();
    /** True while the server of the click runs with the same token, and no action changes it. */
    const isSameServer = () => {
      const status = statusOf();
      return (
        store.getState().action === null &&
        status?.url === url &&
        status.revision === revision
      );
    };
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
    const outcome = await copyWhenReady(text, () => isCurrent() && isSameServer());
    if (read.token === null) {
      return read.failure;
    }
    if (outcome === "failed") {
      return isSameServer() ? "clipboard" : "serverChanged";
    }
    // The server can stop, or its token can change, between the read and the write. While Regenerate
    // runs, Rust can still give the token that stops working a moment later. That answer can also
    // arrive after Regenerate ended, and then only the revision tells of the new token.
    const lastToken = await readToken();
    const now = statusOf();
    const isUsable =
      lastToken === read.token &&
      store.getState().action !== "rotating" &&
      now?.url === url &&
      now.revision === revision;
    return isUsable ? null : "tokenChanged";
  };

  /**
   * Runs one copy, and shows its end. `write` starts in the click, and it gets a function that tells
   * whether the copy still counts.
   */
  const runCopy = async (
    target: AiCopyTarget,
    write: (isCurrent: () => boolean) => Promise<AiCopyFailure | null>,
  ) => {
    const isSetup = target === "setup";
    copyId += 1;
    const id = copyId;
    copying = target;
    clearResult();
    // The setup has no token, so it does not end the hint to connect again.
    store.setState(
      isSetup ? { isCopying: true } : { isCopying: true, hasNewToken: false },
    );
    let failure: AiCopyFailure | null;
    try {
      failure = await write(() => id === copyId);
    } finally {
      if (id === copyId) {
        copying = null;
        store.setState({ isCopying: false });
      }
    }
    // The other copy buttons are gone when the server is off. After another start they are back, and a
    // copy from before the stop has no place there.
    if (id !== copyId || (!isSetup && statusOf()?.running !== true)) {
      return;
    }
    if (failure === null) {
      confirm({ copied: target });
    } else {
      fail(isSetup ? { setupFailure: failure } : { copyFailure: failure });
    }
  };

  const copy = async (target: AiDirectTarget) => {
    const status = statusOf();
    const url = status?.url ?? null;
    if (isLocked() || status === null || !status.running || url === null) {
      return;
    }
    const { revision } = status;
    await runCopy(target, async (isCurrent) => {
      if (target !== "address") {
        return await copySecret(target, url, revision, isCurrent);
      }
      return (await writeText(url)) === "copied" ? null : "clipboard";
    });
  };

  const copyPrompt = async (format: FormatPrompt) => {
    const status = statusOf();
    if (isLocked() || status?.running !== true) {
      return;
    }
    // A code of another server is `replaced`, so these grants belong to the server of the code.
    const grants = mcpGrantsOf(status);
    /** True while the server of the click runs with the same token. An action ends its codes. */
    const isSameServer = () =>
      store.getState().action === null && statusOf()?.revision === status.revision;
    await runCopy("prompt", async (isCurrent) => {
      const made: { code: string | null; failure: AiCopyFailure } = {
        code: null,
        failure: "codeUnavailable",
      };
      // Both commands start in the click, so the code comes from the server of the click. A path that
      // takes too long fails, because the time of the code already runs.
      const refreshed = pairing.refreshCode();
      const located = withDeadline(
        readBridgeCommand(),
        MCP_ANSWER_WAIT_MS,
        () => null,
        startTimer,
      );
      const text = Promise.all([refreshed, located]).then(([result, command]) => {
        // The server can change, and a client can use the code that shows, during the wait for the path.
        if (result.kind === "replaced" || !isCurrent() || !isSameServer()) {
          made.failure = "serverChanged";
        } else if (
          result.kind === "code" &&
          pairing.store.getState().code === result.code
        ) {
          const prompt = command === null ? null : format(result.code, grants, command);
          if (prompt !== null) {
            made.code = result.code;
            return prompt;
          }
          made.failure = "setupUnavailable";
        }
        throw new Error("There is no prompt to copy.");
      });
      const hasCode = () => pairing.store.getState().code === made.code;
      const outcome = await copyWhenReady(
        text,
        () => isCurrent() && isSameServer() && hasCode(),
      );
      if (made.code === null) {
        return made.failure;
      }
      if (outcome === "failed") {
        if (!isSameServer()) {
          return "serverChanged";
        }
        return hasCode() ? "clipboard" : "codeUnavailable";
      }
      // An old copy must not read the pairing of a newer server, which can be making its own code.
      if (!isCurrent() || !isSameServer()) {
        return "codeChanged";
      }
      // During a slow write, the time of the code can end and a client can use it. Neither one changes
      // the revision of the server. Regenerate also ends the code, and it can start during the check.
      const isUsable = await pairing.checkCode(made.code);
      return isUsable && isSameServer() ? null : "codeChanged";
    });
  };

  const copySetup = async () => {
    const { client, isCopying } = store.getState();
    if (isCopying) {
      return;
    }
    await runCopy("setup", async (isCurrent) => {
      const made = { hasText: false };
      const text = readBridgeCommand().then((command) => {
        // A copy that was given up must not replace what the clipboard has now.
        if (command === null || !isCurrent()) {
          throw new Error("There is no setup to copy.");
        }
        made.hasText = true;
        return mcpBridgeConfig(client, command);
      });
      const outcome = await copyWhenReady(text, isCurrent);
      if (!made.hasText) {
        return "setupUnavailable";
      }
      return outcome === "copied" ? null : "clipboard";
    });
  };

  const refreshCode = async () => {
    if (
      isLocked() ||
      statusOf()?.running !== true ||
      pairing.store.getState().isRefreshing
    ) {
      return;
    }
    clearResult();
    const { kind } = await pairing.refreshCode();
    // A code that was replaced says nothing: a copy of the prompt or a change of the server has its
    // own result.
    if (kind === "code") {
      confirm({ pairingDone: "newCode" });
    } else if (kind === "failed") {
      fail({ copyFailure: "codeUnavailable" });
    }
  };

  const disconnect = async (id: string) => {
    if (pairing.store.getState().disconnecting.includes(id)) {
      return;
    }
    clearResult();
    // The state of the pairing has the failure. A change of the server has its own result.
    if ((await pairing.disconnect(id)) === "disconnected") {
      confirm({ pairingDone: "disconnected" });
    }
  };

  return {
    store,
    monitor,
    pairing,
    setEnabled,
    setAccessMode,
    setGrant,
    chooseFolder,
    rotateToken,
    copy,
    copyPrompt,
    copySetup,
    refreshCode,
    disconnect,
    setClient: (client) => {
      if (isLocked()) {
        return;
      }
      clearResult();
      store.setState({ client });
    },
    start: () => {
      const unsubscribe = monitor.store.subscribe(({ status }) => {
        const { choices, isCustom, folders } = store.getState();
        if (status?.running !== true) {
          clearResult();
        } else if (
          isCustom ||
          choices !== NO_MCP_GRANTS ||
          folders !== NO_MCP_FOLDERS
        ) {
          // The start used the choices.
          store.setState(NO_CHOICES);
        }
        // A read that failed says nothing about the server, so it does not unlock.
        if (status?.running === false) {
          // The setup needs no server. Its lock stays, so a second copy cannot start before the first
          // one wrote, and then lose the clipboard to it.
          if (copying !== "setup") {
            abandonCopy();
          }
          store.setState({ hasNewToken: false });
        }
        followPairing();
      });
      // An action of this window changes the server before the status tells of it.
      const unsubscribeAction = store.subscribe(followPairing);
      const stopMonitor = monitor.start();
      followPairing();
      return () => {
        stopMonitor();
        unsubscribe();
        unsubscribeAction();
        pairing.follow(null);
        abandonCopy();
        clearResult();
      };
    },
  };
}
