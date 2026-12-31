import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { InvokeFn } from "@/lib/ipc";
import {
  closeAiWindow,
  fitAiWindow,
  openAiWindow,
  readMcpBridgeCommand,
  readMcpPairing,
  readMcpStatus,
  readMcpToken,
  refreshMcpCode,
  revokeMcpConnection,
  rotateMcpToken,
  setMcpEnabled,
} from "./client";
import {
  NO_MCP_FOLDERS,
  NO_MCP_GRANTS,
  type McpFolders,
  type McpGrant,
  type McpGrants,
} from "./types";

const ALL_GRANTS: McpGrants = {
  media: true,
  control: true,
  edit: true,
  export: true,
  files: true,
  save: true,
  recognize: true,
  render: true,
};
const FOLDERS: McpFolders = { input: "/Users/a/In", output: "/Users/a/Out" };

const STATUS = {
  revision: 3,
  running: true,
  url: "http://127.0.0.1:49152/mcp",
  busy: false,
  error: null,
};

function invokeWith(answer: unknown) {
  return vi.fn((_command: string, _args?: Record<string, unknown>) =>
    Promise.resolve(answer),
  );
}

function rejectWith(cause: unknown) {
  const error: Error = Object.assign(new Error("refused"), { cause });
  return vi.fn((_command: string, _args?: Record<string, unknown>) =>
    Promise.reject<unknown>(error),
  );
}

const asInvoke = (invoke: unknown) => invoke as InvokeFn;

const consoleError = vi.spyOn(console, "error");

beforeEach(() => {
  consoleError.mockReset();
  consoleError.mockImplementation(() => {});
});

afterEach(() => {
  consoleError.mockReset();
});

describe("the commands of the AI window", () => {
  it("open and close with no argument", async () => {
    const open = invokeWith(null);
    await expect(openAiWindow(asInvoke(open))).resolves.toBe(true);
    expect(open.mock.calls).toEqual([["open_ai_window", undefined]]);

    const close = invokeWith(null);
    await expect(closeAiWindow(asInvoke(close))).resolves.toBe(true);
    expect(close.mock.calls).toEqual([["close_ai_window", undefined]]);
  });

  it("answer false when Rust refuses", async () => {
    await expect(openAiWindow(asInvoke(rejectWith("no")))).resolves.toBe(false);
    await expect(closeAiWindow(asInvoke(rejectWith("no")))).resolves.toBe(false);
    expect(consoleError).toHaveBeenCalledTimes(2);
  });

  it("fit the window with the height alone, and tell whether it has the height", async () => {
    const fit = invokeWith(true);
    await expect(fitAiWindow(410, asInvoke(fit))).resolves.toBe(true);
    expect(fit.mock.calls).toEqual([["fit_ai_window", { height: 410 }]]);

    // A minimized window keeps its height. That is no error.
    await expect(fitAiWindow(410, asInvoke(invokeWith(false)))).resolves.toBe(false);
    await expect(fitAiWindow(410, asInvoke(invokeWith(null)))).resolves.toBe(false);
    expect(consoleError).not.toHaveBeenCalled();

    await expect(fitAiWindow(410, asInvoke(rejectWith("no")))).resolves.toBe(false);
    expect(consoleError).toHaveBeenCalledTimes(1);
  });
});

describe("the commands of the server", () => {
  it("send the shapes of the contract and answer the status", async () => {
    const read = invokeWith(STATUS);
    await expect(readMcpStatus(asInvoke(read))).resolves.toEqual(STATUS);
    expect(read.mock.calls).toEqual([["read_mcp_status", undefined]]);

    const inputFolder = FOLDERS.input;
    const outputFolder = FOLDERS.output;
    for (const [enabled, grants, args] of [
      [true, NO_MCP_GRANTS, { enabled: true }],
      [true, ALL_GRANTS, { enabled: true, ...ALL_GRANTS, inputFolder, outputFolder }],
      [false, NO_MCP_GRANTS, { enabled: false }],
      // A stop gives no access.
      [false, ALL_GRANTS, { enabled: false }],
    ] as const) {
      const set = invokeWith(STATUS);
      await expect(
        setMcpEnabled(enabled, grants, FOLDERS, asInvoke(set)),
      ).resolves.toEqual(STATUS);
      expect(set.mock.calls).toStrictEqual([["set_mcp_enabled", args]]);
    }

    const rotate = invokeWith(STATUS);
    await expect(rotateMcpToken(asInvoke(rotate))).resolves.toEqual(STATUS);
    expect(rotate.mock.calls).toEqual([["rotate_mcp_token", undefined]]);
  });

  it("send each grant alone, with the path of its folder and no other path", async () => {
    const { input: inputFolder, output: outputFolder } = FOLDERS;
    const paths: Record<McpGrant, Record<string, unknown>> = {
      media: {},
      control: {},
      edit: {},
      export: {},
      files: { inputFolder },
      save: { outputFolder },
      recognize: {},
      render: { outputFolder },
    };
    for (const [grant, path] of Object.entries(paths)) {
      const set = invokeWith(STATUS);
      const grants = { ...NO_MCP_GRANTS, [grant]: true };
      await setMcpEnabled(true, grants, FOLDERS, asInvoke(set));
      expect(set.mock.calls).toStrictEqual([
        ["set_mcp_enabled", { enabled: true, [grant]: true, ...path }],
      ]);
    }
  });

  it("tell a folder that Rust cannot use from each other failure of a start", async () => {
    for (const [code, answer] of [
      ["folderUnavailable", "folderUnavailable"],
      ["projectUnavailable", null],
    ] as const) {
      // Tauri rejects with the object that Rust sent.
      const reject = vi.fn(() => {
        const error: Error = Object.assign(new Error(code), { code });
        return Promise.reject(error);
      });
      await expect(
        setMcpEnabled(true, ALL_GRANTS, FOLDERS, asInvoke(reject)),
      ).resolves.toBe(answer);
    }
    expect(consoleError).not.toHaveBeenCalled();
  });

  it("read the token", async () => {
    const read = invokeWith("abc123");
    await expect(readMcpToken(asInvoke(read))).resolves.toBe("abc123");
    expect(read.mock.calls).toEqual([["read_mcp_token", undefined]]);
  });

  it("answer null for a refusal and for another shape, and write nothing to the console", async () => {
    for (const invoke of [
      rejectWith({ code: "startFailed" }),
      invokeWith("bad token"),
    ]) {
      const fake = asInvoke(invoke);
      await expect(readMcpStatus(fake)).resolves.toBeNull();
      await expect(
        setMcpEnabled(true, NO_MCP_GRANTS, NO_MCP_FOLDERS, fake),
      ).resolves.toBeNull();
      await expect(rotateMcpToken(fake)).resolves.toBeNull();
      await expect(readMcpToken(fake)).resolves.toBeNull();
    }
    expect(consoleError).not.toHaveBeenCalled();
  });
});

describe("the commands of the pairing", () => {
  const PAIRING = { code: "QC-K7MX-8256-3941", remainingMs: 120_000, connections: [] };

  it("send the shapes of the contract", async () => {
    const read = invokeWith(PAIRING);
    await expect(readMcpPairing(asInvoke(read))).resolves.toEqual(PAIRING);
    expect(read.mock.calls).toEqual([["read_mcp_pairing", undefined]]);

    const refresh = invokeWith(PAIRING);
    await expect(refreshMcpCode(asInvoke(refresh))).resolves.toEqual(PAIRING);
    expect(refresh.mock.calls).toEqual([["refresh_mcp_code", undefined]]);

    for (const answer of [true, false]) {
      const revoke = invokeWith(answer);
      await expect(revokeMcpConnection("0a1b", asInvoke(revoke))).resolves.toBe(answer);
      expect(revoke.mock.calls).toEqual([["revoke_mcp_connection", { id: "0a1b" }]]);
    }

    const command = invokeWith("/Applications/QuipClip.app/Contents/MacOS/quipclip");
    await expect(readMcpBridgeCommand(asInvoke(command))).resolves.toBe(
      "/Applications/QuipClip.app/Contents/MacOS/quipclip",
    );
    expect(command.mock.calls).toEqual([["mcp_bridge_command", undefined]]);
  });

  it("answer null for a refusal, for null and for another shape, with no text in the console", async () => {
    for (const invoke of [rejectWith("no"), invokeWith(null), invokeWith("")]) {
      const fake = asInvoke(invoke);
      await expect(readMcpPairing(fake)).resolves.toBeNull();
      await expect(refreshMcpCode(fake)).resolves.toBeNull();
      await expect(revokeMcpConnection("0a1b", fake)).resolves.toBeNull();
      await expect(readMcpBridgeCommand(fake)).resolves.toBeNull();
    }
    expect(consoleError).not.toHaveBeenCalled();
  });
});
