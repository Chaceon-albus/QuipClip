/** What the AI window says about the local MCP server and about its actions. */

import {
  BRIDGE_ARGS,
  BRIDGE_NAME,
  MCP_CLIENT_FILES,
  type McpClientId,
} from "@/features/mcp/clientConfig";
import type { McpPairingState } from "@/features/mcp/pairingMonitor";
import type { McpStatusView } from "@/features/mcp/statusMonitor";
import {
  MCP_AUTOMATION_GRANTS,
  MCP_GRANTS,
  mcpFoldersFor,
  missingMcpFolders,
  type McpErrorCode,
  type McpFolder,
  type McpGrant,
  type McpGrants,
} from "@/features/mcp/types";
import { accessModeOf, type AiAccessChoice, type AiAccessMode } from "./aiAccessMode";
import type { AiAction, AiCopyFailure, AiWindowState } from "./aiWindowController";

/** The colour of the dot beside the switch of the server. */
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
 * The status of the server: a short text beside the switch, or a notice on the line below it
 * (`regenerated` and `unreadable`). `busy` is a change of the server that this page did not start, such
 * as one that was in progress when the window opened. The status does not say which change it is. The
 * confirmation of Regenerate takes the place of the text of a server that runs.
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
 *
 * A start that a folder stopped is newer than the error of the status, so its message comes first. It
 * names one missing folder at a time. When none is missing, Rust could not use one, and Rust does not
 * tell which one.
 */
export function presentAiProblem(
  { status }: McpStatusView,
  {
    action,
    failedAction,
    copyFailure,
    choices,
    folders,
    isStartBlocked,
  }: AiWindowState,
  pairingPhase: McpPairingState["phase"] = "ready",
): AiMessage | null {
  if (action !== null || status === null || status.busy) {
    return null;
  }
  if (!status.running) {
    if (isStartBlocked) {
      const missing = missingMcpFolders(choices, folders);
      return {
        key:
          missing.length === 0
            ? "aiWindow.folders.unavailable"
            : `aiWindow.folders.${missing[0]}.missing`,
      };
    }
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

/** The id of the name of `folder` in the same section, and the id of its path. */
export function folderLabelId(scopeId: string, folder: McpFolder): string {
  return `${scopeId}-${folder}-folder-label`;
}

export function folderPathId(scopeId: string, folder: McpFolder): string {
  return `${scopeId}-${folder}-folder`;
}

/** The id of the name of `mode` in the same section, and the id of the text about the selected mode. */
export function accessModeLabelId(scopeId: string, mode: AiAccessMode): string {
  return `${scopeId}-${mode}-mode`;
}

export function accessModeDetailId(scopeId: string): string {
  return `${scopeId}-mode-detail`;
}

/** The id of the text that is true for each of `MCP_AUTOMATION_GRANTS`. */
export function automationNoteId(scopeId: string): string {
  return `${scopeId}-automation-note`;
}

/** True when the section shows that text, because one of these grants is on. */
export function hasAutomationNote(choices: McpGrants): boolean {
  return MCP_AUTOMATION_GRANTS.some((grant) => choices[grant]);
}

/**
 * The ids of the texts of the section that tell what the next start gives: the mode, the scope, each
 * choice of its own, the folders and the limits. Each text is in the page while the section shows. Only
 * the mode `custom` has a text for each grant.
 */
export function accessTextIds(scopeId: string, choice: AiAccessChoice): string[] {
  const { choices } = choice;
  const mode = accessModeOf(choice);
  const own = mode === "custom" ? MCP_GRANTS.filter((grant) => choices[grant]) : [];
  return [
    // A detail does not name its access, so the label comes first.
    accessModeLabelId(scopeId, mode),
    accessModeDetailId(scopeId),
    scopeId,
    ...own.flatMap((grant) => [
      grantLabelId(scopeId, grant),
      grantDetailId(scopeId, grant),
    ]),
    ...mcpFoldersFor(choices).flatMap((folder) => [
      folderLabelId(scopeId, folder),
      folderPathId(scopeId, folder),
    ]),
    ...(hasAutomationNote(choices) ? [automationNoteId(scopeId)] : []),
  ];
}

/**
 * Stands for the path in the translated prompt. i18next can replace a placeholder inside a value that it
 * put in before, so a path with the text "{{code}}" must not go through it. No message contains this
 * character of the Unicode private use area.
 */
const COMMAND_SLOT = "\uE000";

/** A control character, such as a line break, or another character that ends a line. */
const UNSAFE_IN_CODE = /[\p{Cc}\u2028\u2029]/u;

/**
 * `text` as a code span of Markdown, which keeps each character as it is. The span needs more backticks
 * around it than `text` has in a row. A reader takes one space away at each end when both have one, so
 * the added spaces keep a backtick or a space at an end of `text`.
 */
function toCodeSpan(text: string): string {
  const runs = text.match(/`+/g) ?? [];
  const fence = "`".repeat(Math.max(0, ...runs.map((run) => run.length)) + 1);
  const pad = /^[` ]|[` ]$/.test(text) ? " " : "";
  return `${fence}${pad}${text}${pad}${fence}`;
}

/**
 * The text that adds the bridge at `command` to an AI tool, if necessary, and connects the tool with
 * `code`. It names the access of the server that made the code, so the tool neither tries an action that
 * the user did not allow nor takes an allowed one for a request. When the access has a folder, the text
 * says that a limit exists, and it never has the path of that folder.
 *
 * `command` is the absolute path of QuipClip. It is data for the settings of the tool, so it has no
 * quotes and no escapes of a shell. The answer is null for a path that does not fit in one line, because
 * the rest of such a path would be a text of its own in the prompt.
 */
export function formatConnectionPrompt(
  translate: (key: string, values?: Record<string, string>) => string,
  language: string | undefined,
  code: string,
  grants: McpGrants,
  command: string,
): string | null {
  if (UNSAFE_IN_CODE.test(command)) {
    return null;
  }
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
  const prompt = translate("aiWindow.pairing.prompt", {
    server: BRIDGE_NAME,
    command: COMMAND_SLOT,
    args: JSON.stringify(BRIDGE_ARGS),
    code,
    access:
      mcpFoldersFor(grants).length === 0
        ? access
        : `${access}\n\n${translate("aiWindow.pairing.promptFolders")}`,
  });
  // `split` and `join` read no pattern, so a "$&" in the path stays as it is.
  return prompt.split(COMMAND_SLOT).join(toCodeSpan(command));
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
