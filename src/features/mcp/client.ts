/**
 * The commands of the AI window and of the local MCP server.
 *
 * The main window calls `openAiWindow` and `readMcpStatus`. The page of the AI window calls
 * `readMcpStatus` and the others. No client throws. A command of the server that failed answers
 * null, and the caller reads the status for the cause. These clients write nothing to the console,
 * because an answer can hold the token or a pairing code.
 */

import { BACKEND_COMMANDS, invokeCommand, type InvokeFn } from "@/lib/ipc";
import {
  isMcpToken,
  MCP_GRANTS,
  mcpFoldersFor,
  parseMcpPairing,
  parseMcpStatus,
  type McpFolder,
  type McpFolders,
  type McpGrants,
  type McpPairing,
  type McpStatus,
} from "./types";

/** The argument of `set_mcp_enabled` that has the path of each folder. */
const FOLDER_ARGUMENTS = {
  input: "inputFolder",
  output: "outputFolder",
} as const satisfies Record<McpFolder, string>;

/**
 * Opens the AI window, or brings the open one forward. Resolves false when the window did not open.
 * The opening has no message of its own to show, so the failure goes to the console.
 */
export async function openAiWindow(invoke?: InvokeFn): Promise<boolean> {
  try {
    await invokeCommand<unknown>(BACKEND_COMMANDS.OPEN_AI_WINDOW, undefined, invoke);
    return true;
  } catch (error) {
    console.error("Failed to open the AI window:", error);
    return false;
  }
}

/**
 * Gives the AI window that calls it the height of its content, in logical pixels (ADR 120). Rust keeps
 * the window in the work area, so the window can stay lower. Resolves false when the window kept its
 * height, for example while it is minimized.
 */
export async function fitAiWindow(height: number, invoke?: InvokeFn): Promise<boolean> {
  try {
    const fitted = await invokeCommand<unknown>(
      BACKEND_COMMANDS.FIT_AI_WINDOW,
      { height },
      invoke,
    );
    return fitted === true;
  } catch (error) {
    console.error("Failed to fit the AI window:", error);
    return false;
  }
}

/** Closes the AI window that calls it. The server continues to run. */
export async function closeAiWindow(invoke?: InvokeFn): Promise<boolean> {
  try {
    await invokeCommand<unknown>(BACKEND_COMMANDS.CLOSE_AI_WINDOW, undefined, invoke);
    return true;
  } catch (error) {
    console.error("Failed to close the AI window:", error);
    return false;
  }
}

/** Reads the status of the server, or null when the command failed. */
export async function readMcpStatus(invoke?: InvokeFn): Promise<McpStatus | null> {
  try {
    return parseMcpStatus(
      await invokeCommand<unknown>(BACKEND_COMMANDS.READ_MCP_STATUS, undefined, invoke),
    );
  } catch {
    return null;
  }
}

/**
 * The answer of a start or a stop: the new status, or null when the command failed. With
 * `folderUnavailable`, Rust could not use a folder and started nothing. The status never has that cause.
 */
export type McpEnabledAnswer = McpStatus | "folderUnavailable" | null;

/** True for the rejection of a start whose folder Rust could not use. */
function isFolderRejection(error: unknown): boolean {
  return (
    typeof error === "object" &&
    error !== null &&
    "code" in error &&
    error.code === "folderUnavailable"
  );
}

/**
 * Starts or stops the server. The server that starts gives `grants`, and a stop sends none. Only the
 * folders that `grants` needs go to Rust.
 */
export async function setMcpEnabled(
  enabled: boolean,
  grants: McpGrants,
  folders: McpFolders,
  invoke?: InvokeFn,
): Promise<McpEnabledAnswer> {
  // Rust reads an absent grant as false.
  const args: Record<string, boolean | string> = { enabled };
  if (enabled) {
    for (const grant of MCP_GRANTS) {
      if (grants[grant]) {
        args[grant] = true;
      }
    }
    for (const folder of mcpFoldersFor(grants)) {
      const path = folders[folder];
      if (path !== null) {
        args[FOLDER_ARGUMENTS[folder]] = path;
      }
    }
  }
  try {
    return parseMcpStatus(
      await invokeCommand<unknown>(BACKEND_COMMANDS.SET_MCP_ENABLED, args, invoke),
    );
  } catch (error) {
    return isFolderRejection(error) ? "folderUnavailable" : null;
  }
}

/**
 * Makes a new token for the server that runs. The old token stops working. Answers the new status,
 * which does not hold the token, or null when the command failed.
 */
export async function rotateMcpToken(invoke?: InvokeFn): Promise<McpStatus | null> {
  try {
    return parseMcpStatus(
      await invokeCommand<unknown>(
        BACKEND_COMMANDS.ROTATE_MCP_TOKEN,
        undefined,
        invoke,
      ),
    );
  } catch {
    return null;
  }
}

/**
 * Reads the token of the server that runs, or null when no server runs or the command failed. The
 * caller must not store the token or show it.
 */
export async function readMcpToken(invoke?: InvokeFn): Promise<string | null> {
  try {
    const token = await invokeCommand<unknown>(
      BACKEND_COMMANDS.READ_MCP_TOKEN,
      undefined,
      invoke,
    );
    return isMcpToken(token) ? token : null;
  } catch {
    return null;
  }
}

/**
 * Reads the pairing code and the paired clients. Answers null when no server runs, when no client
 * can pair with it, and when the command failed.
 */
export async function readMcpPairing(invoke?: InvokeFn): Promise<McpPairing | null> {
  try {
    return parseMcpPairing(
      await invokeCommand<unknown>(
        BACKEND_COMMANDS.READ_MCP_PAIRING,
        undefined,
        invoke,
      ),
    );
  } catch {
    return null;
  }
}

/**
 * Replaces the pairing code by a new one with its whole time. The old code stops working, and the
 * paired clients stay. Answers null in the cases of `readMcpPairing`.
 */
export async function refreshMcpCode(invoke?: InvokeFn): Promise<McpPairing | null> {
  try {
    return parseMcpPairing(
      await invokeCommand<unknown>(
        BACKEND_COMMANDS.REFRESH_MCP_CODE,
        undefined,
        invoke,
      ),
    );
  } catch {
    return null;
  }
}

/**
 * Ends the access of the paired client `id`. Answers false when no such client is paired any more, and
 * null when the command failed, so the client can still have its access.
 */
export async function revokeMcpConnection(
  id: string,
  invoke?: InvokeFn,
): Promise<boolean | null> {
  try {
    const revoked = await invokeCommand<unknown>(
      BACKEND_COMMANDS.REVOKE_MCP_CONNECTION,
      { id },
      invoke,
    );
    return typeof revoked === "boolean" ? revoked : null;
  } catch {
    return null;
  }
}

/**
 * Reads the absolute path of QuipClip, which an AI tool starts as its bridge. It needs no server that
 * runs. Answers null when the system gives no path or the command failed.
 */
export async function readMcpBridgeCommand(invoke?: InvokeFn): Promise<string | null> {
  try {
    const command = await invokeCommand<unknown>(
      BACKEND_COMMANDS.MCP_BRIDGE_COMMAND,
      undefined,
      invoke,
    );
    return typeof command === "string" && command !== "" ? command : null;
  } catch {
    return null;
  }
}
