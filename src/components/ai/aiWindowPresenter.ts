/** What the AI window says about the local MCP server and about its actions. */

import { MCP_CLIENT_FILES, type McpClientId } from "@/features/mcp/clientConfig";
import type { McpPairingState } from "@/features/mcp/pairingMonitor";
import type { McpStatusView } from "@/features/mcp/statusMonitor";
import {
  MCP_GRANTS,
  type McpErrorCode,
  type McpGrant,
  type McpGrants,
} from "@/features/mcp/types";
import type { AiAction, AiCopyFailure, AiWindowState } from "./aiWindowController";

/** The colour of the dot beside the status. */
export type AiStatusTone = "off" | "on" | "busy" | "error";

export interface AiStatusLine {
  readonly key:
    | "aiWindow.status.loading"
    | "aiWindow.status.off"
    | "aiWindow.status.starting"
    | "aiWindow.status.on"
    | "aiWindow.status.regenerated"
    | "aiWindow.status.busy"
    | "aiWindow.status.stopping"
    | "aiWindow.status.unreadable";
  readonly tone: AiStatusTone;
}

/**
 * The line below the switch. `busy` is a change of the server that this page did not start, such as
 * one that was in progress when the window opened. The status does not say which change it is. The
 * confirmation of Regenerate takes the place of the line of a server that runs.
 */
export function presentAiStatus(
  { phase, status }: McpStatusView,
  action: AiAction | null,
  hasNewToken = false,
): AiStatusLine {
  if (action === "enabling") {
    return { key: "aiWindow.status.starting", tone: "busy" };
  }
  if (action === "disabling") {
    return { key: "aiWindow.status.stopping", tone: "busy" };
  }
  switch (phase) {
    case "loading":
      return { key: "aiWindow.status.loading", tone: "off" };
    case "unreadable":
      return { key: "aiWindow.status.unreadable", tone: "error" };
    case "ready":
      if (status.busy) {
        return { key: "aiWindow.status.busy", tone: "busy" };
      }
      if (status.running) {
        return {
          key: hasNewToken ? "aiWindow.status.regenerated" : "aiWindow.status.on",
          tone: "on",
        };
      }
      return {
        key: "aiWindow.status.off",
        tone: status.error === null ? "off" : "error",
      };
  }
}

/** A message of the catalog with its values. */
export interface AiMessage {
  readonly key: string;
  readonly values?: Record<string, string>;
}

const ERROR_MESSAGES: Readonly<Record<McpErrorCode, AiMessage>> = {
  startFailed: { key: "aiWindow.error.startFailed" },
  projectUnavailable: { key: "aiWindow.error.projectUnavailable" },
  stopped: { key: "aiWindow.error.stopped" },
};

const COPY_FAILURE_MESSAGES: Readonly<Record<AiCopyFailure, AiMessage>> = {
  clipboard: { key: "aiWindow.copyFailure.clipboard" },
  tokenUnavailable: { key: "aiWindow.copyFailure.tokenUnavailable" },
  serverChanged: { key: "aiWindow.copyFailure.serverChanged" },
  tokenChanged: { key: "aiWindow.copyFailure.tokenChanged" },
  codeUnavailable: { key: "aiWindow.copyFailure.codeUnavailable" },
  codeChanged: { key: "aiWindow.copyFailure.codeChanged" },
  setupUnavailable: { key: "aiWindow.copyFailure.setupUnavailable" },
};

/**
 * The one problem that the window shows at its top, or null. The cause that Rust gives comes before
 * the message of an action. A message goes away when the state of the server no longer agrees with it,
 * and while the server changes: Rust keeps the error of the last start until the next one ends. The
 * section of the pairing says itself that no client can pair, so a missing code is no problem then.
 */
export function presentAiProblem(
  { status }: McpStatusView,
  { action, failedAction, copyFailure }: AiWindowState,
  pairingPhase: McpPairingState["phase"] = "ready",
): AiMessage | null {
  if (action !== null || status === null || status.busy) {
    return null;
  }
  if (!status.running) {
    if (status.error !== null) {
      return ERROR_MESSAGES[status.error];
    }
    return failedAction === "enabling" ? { key: "aiWindow.failure.enable" } : null;
  }
  switch (failedAction) {
    case "disabling":
      return { key: "aiWindow.failure.disable" };
    case "rotating":
      return { key: "aiWindow.failure.rotate" };
    default:
      return copyFailure === null ||
        (copyFailure === "codeUnavailable" && pairingPhase === "unavailable")
        ? null
        : COPY_FAILURE_MESSAGES[copyFailure];
  }
}

/** The problem of the copy of the setup, beside its button. It can show while the server is off. */
export function presentSetupProblem({
  setupFailure,
}: Pick<AiWindowState, "setupFailure">): AiMessage | null {
  return setupFailure === null ? null : COPY_FAILURE_MESSAGES[setupFailure];
}

/**
 * The last characters of the id of a client. They tell two clients with the same name apart, and an AI
 * tool shows the complete id as `connectionId`. The id is random and gives no access.
 */
export function shortConnectionId(id: string): string {
  return id.slice(-8);
}

/** The problem of a client that can still have its access, beside the list of the clients. */
export function presentDisconnectProblem(id: string): AiMessage {
  return {
    key: "aiWindow.failure.disconnect",
    values: { id: shortConnectionId(id) },
  };
}

/** The rest of the time of a code as minutes and seconds, such as "1:05". A started second counts. */
export function formatCodeTime(remainingMs: number): string {
  const seconds = Math.ceil(remainingMs / 1000);
  return `${Math.floor(seconds / 60)}:${String(seconds % 60).padStart(2, "0")}`;
}

/** The line below the pairing code. */
export function presentCodeLine({
  phase,
  code,
  remainingMs,
  isRefreshing,
}: McpPairingState): AiMessage {
  if (code !== null) {
    return {
      key: "aiWindow.pairing.expires",
      values: { time: formatCodeTime(remainingMs) },
    };
  }
  return {
    key:
      phase === "ready" && !isRefreshing
        ? "aiWindow.pairing.ended"
        : "aiWindow.pairing.loading",
  };
}

/** The id of the text that tells what `grant` gives, in the section whose common text has `scopeId`. */
export function grantDetailId(scopeId: string, grant: McpGrant): string {
  return `${scopeId}-${grant}`;
}

/** The id of the name of `grant` in the same section. The detail alone does not name the access. */
export function grantLabelId(scopeId: string, grant: McpGrant): string {
  return `${grantDetailId(scopeId, grant)}-label`;
}

/**
 * The text that connects an AI tool with `code`. It names the access of the server that made the code, so
 * the tool neither tries an action that the user did not allow nor takes an allowed one for a request.
 */
export function formatConnectionPrompt(
  translate: (key: string, values?: Record<string, string>) => string,
  language: string | undefined,
  code: string,
  grants: McpGrants,
): string {
  const names = MCP_GRANTS.filter((grant) => grants[grant]).map((grant) =>
    translate("aiWindow.pairing.promptGrant", {
      name: translate(`aiWindow.access.grants.${grant}.label`),
    }),
  );
  const access =
    names.length === 0
      ? translate("aiWindow.pairing.promptReadOnly")
      : translate("aiWindow.pairing.promptGrants", {
          grants: new Intl.ListFormat(language, { type: "conjunction" }).format(names),
        });
  return translate("aiWindow.pairing.prompt", { code, access });
}

/** Where the configuration of `client` goes. */
export function presentClientLocation(client: McpClientId): AiMessage {
  const file = MCP_CLIENT_FILES[client];
  if (file !== null) {
    return { key: "aiWindow.location.file", values: { file } };
  }
  return {
    key: client === "vsCode" ? "aiWindow.location.vsCode" : "aiWindow.location.generic",
  };
}

/** The part of a key press that `isCloseKey` reads. */
export type CloseKeyEvent = Pick<
  KeyboardEvent,
  | "key"
  | "defaultPrevented"
  | "repeat"
  | "isComposing"
  | "ctrlKey"
  | "altKey"
  | "metaKey"
  | "shiftKey"
>;

/**
 * True for the Escape that closes the window. An open menu cancels the Escape that closes it, and a
 * repeat of that same press must not close the window after the menu.
 */
export function isCloseKey(event: CloseKeyEvent): boolean {
  return (
    event.key === "Escape" &&
    !event.defaultPrevented &&
    !event.repeat &&
    !event.isComposing &&
    !event.ctrlKey &&
    !event.altKey &&
    !event.metaKey &&
    !event.shiftKey
  );
}
