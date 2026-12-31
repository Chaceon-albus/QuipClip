/**
 * The commands of the AI window and of the local MCP server.
 *
 * The main window calls `openAiWindow` and `readMcpStatus`. The page of the AI window calls
 * `readMcpStatus` and the other four. No client throws. A command of the server that failed answers
 * null, and the caller reads the status for the cause. These clients write nothing to the console,
 * because an answer can hold the token.
 */

import { BACKEND_COMMANDS, invokeCommand, type InvokeFn } from "@/lib/ipc";
import { isMcpToken, parseMcpStatus, type McpStatus } from "./types";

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

/** Starts or stops the server. Answers the new status, or null when the command failed. */
export async function setMcpEnabled(
  enabled: boolean,
  invoke?: InvokeFn,
): Promise<McpStatus | null> {
  try {
    return parseMcpStatus(
      await invokeCommand<unknown>(
        BACKEND_COMMANDS.SET_MCP_ENABLED,
        { enabled },
        invoke,
      ),
    );
  } catch {
    return null;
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
