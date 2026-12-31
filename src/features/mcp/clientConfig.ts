/**
 * The configuration text that connects an AI tool to the local MCP server.
 *
 * Each tool has its own file, and the tools do not agree on the names of the fields. A tool connects in
 * one of two ways. `mcpBridgeConfig` starts QuipClip as a bridge, which needs a pairing code later.
 * `mcpClientConfig` connects directly, with the token in the `Authorization` header of each request.
 */

import { mcpServerPort } from "./types";

/** The tools with a configuration of their own, and `generic` for the others. */
export const MCP_CLIENT_IDS = [
  "codex",
  "claudeCode",
  "geminiCli",
  "cursor",
  "vsCode",
  "generic",
] as const;

export type McpClientId = (typeof MCP_CLIENT_IDS)[number];

export const DEFAULT_MCP_CLIENT: McpClientId = "codex";

export function isMcpClientId(value: unknown): value is McpClientId {
  return (MCP_CLIENT_IDS as readonly unknown[]).includes(value);
}

/**
 * The file of each tool that takes the configuration, or null when no path names it on every
 * platform. Each path is in the home directory of the user and not in a project, because a project
 * file can go into a repository, and the token with it.
 */
export const MCP_CLIENT_FILES: Readonly<Record<McpClientId, string | null>> = {
  codex: "~/.codex/config.toml",
  claudeCode: "~/.claude.json",
  geminiCli: "~/.gemini/settings.json",
  cursor: "~/.cursor/mcp.json",
  vsCode: null,
  generic: null,
};

export interface McpEndpoint {
  /** The address of the server that gave `token`. */
  readonly url: string;
  /** The bearer token. `isMcpToken` accepted it. */
  readonly token: string;
}

function toJson(value: unknown): string {
  return `${JSON.stringify(value, null, 2)}\n`;
}

/**
 * The configuration of `client` for the server at `endpoint`. It holds the token.
 *
 * The name of the server has its port, so one tool can hold the servers of two running copies of
 * QuipClip. The function throws for an address that is not the address of a server, because the tool
 * would send the token there.
 */
export function mcpClientConfig(
  client: McpClientId,
  { url, token }: McpEndpoint,
): string {
  const port = mcpServerPort(url);
  if (port === null) {
    throw new Error("The address of the MCP server is not valid.");
  }
  const name = `quipclip-${port}`;
  const headers = { Authorization: `Bearer ${token}` };
  switch (client) {
    case "codex":
      // The address and the token have no character that a basic string of TOML escapes in another
      // way than JSON does.
      return [
        `[mcp_servers.${name}]`,
        `url = ${JSON.stringify(url)}`,
        `http_headers = { "Authorization" = ${JSON.stringify(headers.Authorization)} }`,
        "",
      ].join("\n");
    case "geminiCli":
      // `url` names an SSE server there, and `httpUrl` a server with streamable HTTP.
      return toJson({ mcpServers: { [name]: { httpUrl: url, headers } } });
    case "cursor":
      return toJson({ mcpServers: { [name]: { url, headers } } });
    case "vsCode":
      return toJson({ servers: { [name]: { type: "http", url, headers } } });
    case "claudeCode":
    case "generic":
      return toJson({ mcpServers: { [name]: { type: "http", url, headers } } });
  }
}

/** The name of the bridge in the configuration of a tool. One bridge reaches each running editor. */
export const BRIDGE_NAME = "quipclip";

/** The arguments that start QuipClip as the bridge. */
export const BRIDGE_ARGS = ["--mcp-stdio"] as const;

/**
 * `value` as a basic string of TOML. JSON has the same escapes, but it keeps DEL as it is, and TOML
 * does not allow that.
 */
function toTomlString(value: string): string {
  return JSON.stringify(value).replaceAll("\u007f", "\\u007f");
}

/**
 * The configuration with which `client` starts the bridge at `command`, the absolute path of
 * QuipClip (ADR 117). It holds no port and no secret, so it stays valid after a restart and for each
 * project. The tool starts the program with no shell, so the path needs only the escapes of the
 * file format.
 */
export function mcpBridgeConfig(client: McpClientId, command: string): string {
  const program = { command, args: BRIDGE_ARGS };
  switch (client) {
    case "codex":
      return [
        `[mcp_servers.${BRIDGE_NAME}]`,
        `command = ${toTomlString(command)}`,
        `args = [${BRIDGE_ARGS.map(toTomlString).join(", ")}]`,
        "",
      ].join("\n");
    case "geminiCli":
      return toJson({ mcpServers: { [BRIDGE_NAME]: program } });
    case "vsCode":
      return toJson({ servers: { [BRIDGE_NAME]: { type: "stdio", ...program } } });
    case "claudeCode":
    case "cursor":
    case "generic":
      return toJson({ mcpServers: { [BRIDGE_NAME]: { type: "stdio", ...program } } });
  }
}
