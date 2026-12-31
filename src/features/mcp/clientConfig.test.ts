import { describe, expect, it } from "vitest";
import {
  DEFAULT_MCP_CLIENT,
  isMcpClientId,
  MCP_CLIENT_FILES,
  MCP_CLIENT_IDS,
  mcpClientConfig,
} from "./clientConfig";

const TOKEN = "aB-_.~+/9==";
const HEADERS = { Authorization: `Bearer ${TOKEN}` };

/** The servers of two running copies of QuipClip. */
const SERVERS = [
  { url: "http://127.0.0.1:49152/mcp", name: "quipclip-49152" },
  { url: "http://127.0.0.1:65535/mcp", name: "quipclip-65535" },
] as const;

describe("mcpClientConfig", () => {
  it("gives Codex a TOML table with the static header, and a name for each server", () => {
    for (const { url, name } of SERVERS) {
      expect(mcpClientConfig("codex", { url, token: TOKEN })).toBe(
        [
          `[mcp_servers.${name}]`,
          `url = "${url}"`,
          'http_headers = { "Authorization" = "Bearer aB-_.~+/9==" }',
          "",
        ].join("\n"),
      );
    }
  });

  it("gives each other tool valid JSON with the fields that it reads, and a name for each server", () => {
    for (const { url, name } of SERVERS) {
      const typed = { type: "http", url, headers: HEADERS };
      const expected = {
        claudeCode: { mcpServers: { [name]: typed } },
        geminiCli: { mcpServers: { [name]: { httpUrl: url, headers: HEADERS } } },
        cursor: { mcpServers: { [name]: { url, headers: HEADERS } } },
        vsCode: { servers: { [name]: typed } },
        generic: { mcpServers: { [name]: typed } },
      };
      for (const client of MCP_CLIENT_IDS) {
        if (client !== "codex") {
          expect(
            JSON.parse(mcpClientConfig(client, { url, token: TOKEN })),
            client,
          ).toEqual(expected[client]);
        }
      }
    }
  });

  it("gives no token to an address that is not the address of a server", () => {
    for (const url of [
      "",
      "http://127.0.0.1/mcp",
      "http://127.0.0.1:0/mcp",
      "http://127.0.0.1:65536/mcp",
      "http://127.0.0.1:49152/mcp\n",
      "http://127.0.0.1:49152@example.com/mcp",
      "http://192.168.1.2:49152/mcp",
      "https://example.com/mcp",
    ]) {
      for (const client of MCP_CLIENT_IDS) {
        // The whole message, so the error does not hold the token.
        expect(() => mcpClientConfig(client, { url, token: TOKEN }), url).toThrow(
          /^The address of the MCP server is not valid\.$/,
        );
      }
    }
  });
});

describe("the AI tools", () => {
  it("have a default and are known by their names only", () => {
    expect(MCP_CLIENT_IDS).toContain(DEFAULT_MCP_CLIENT);
    expect(isMcpClientId("vsCode")).toBe(true);
    expect(isMcpClientId("VS Code")).toBe(false);
    expect(isMcpClientId(null)).toBe(false);
  });

  it("keep the token out of project files", () => {
    // A file of a project can go into a repository, and the token with it.
    for (const file of Object.values(MCP_CLIENT_FILES)) {
      if (file !== null) {
        expect(file).toMatch(/^~\//);
      }
    }
  });
});
