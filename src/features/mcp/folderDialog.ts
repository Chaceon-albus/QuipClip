/**
 * The native dialog that chooses a folder for the AI tools. It is the only source of such a path: the
 * page has no field for one, and no client can give one.
 *
 * Rust opens the dialog (`choose_mcp_folder`). `open` of the dialog plugin would add the whole folder to
 * the scope of the asset protocol, and ADR 003 opens that scope to single files only.
 */

import { BACKEND_COMMANDS, invokeCommand, type InvokeFn } from "@/lib/ipc";

/** The end of the dialog. `failed` means that the dialog did not open or gave no usable path. */
export type McpFolderPick =
  | { readonly kind: "picked"; readonly path: string }
  | { readonly kind: "cancelled" }
  | { readonly kind: "failed" };

/**
 * Asks the user for one folder. Call it only for a click of the user. It does not reject, and it writes
 * nothing to the console, because an error can name a path. A test passes a fake `invoke`.
 */
export async function pickMcpFolder(
  title: string,
  invoke?: InvokeFn,
): Promise<McpFolderPick> {
  try {
    const path = await invokeCommand<unknown>(
      BACKEND_COMMANDS.CHOOSE_MCP_FOLDER,
      { title },
      invoke,
    );
    return typeof path === "string" && path.trim() !== ""
      ? { kind: "picked", path }
      : { kind: "cancelled" };
  } catch {
    return { kind: "failed" };
  }
}
