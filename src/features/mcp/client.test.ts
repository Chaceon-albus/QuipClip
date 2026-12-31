import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { InvokeFn } from "@/lib/ipc";
import {
  closeAiWindow,
  openAiWindow,
  readMcpStatus,
  readMcpToken,
  rotateMcpToken,
  setMcpEnabled,
} from "./client";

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
});

describe("the commands of the server", () => {
  it("send the shapes of the contract and answer the status", async () => {
    const read = invokeWith(STATUS);
    await expect(readMcpStatus(asInvoke(read))).resolves.toEqual(STATUS);
    expect(read.mock.calls).toEqual([["read_mcp_status", undefined]]);

    for (const enabled of [true, false]) {
      const set = invokeWith(STATUS);
      await expect(setMcpEnabled(enabled, asInvoke(set))).resolves.toEqual(STATUS);
      expect(set.mock.calls).toEqual([["set_mcp_enabled", { enabled }]]);
    }

    const rotate = invokeWith(STATUS);
    await expect(rotateMcpToken(asInvoke(rotate))).resolves.toEqual(STATUS);
    expect(rotate.mock.calls).toEqual([["rotate_mcp_token", undefined]]);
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
      await expect(setMcpEnabled(true, fake)).resolves.toBeNull();
      await expect(rotateMcpToken(fake)).resolves.toBeNull();
      await expect(readMcpToken(fake)).resolves.toBeNull();
    }
    expect(consoleError).not.toHaveBeenCalled();
  });
});
