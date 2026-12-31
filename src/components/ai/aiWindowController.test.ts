import { describe, expect, it, vi } from "vitest";
import type { McpEnabledAnswer } from "@/features/mcp/client";
import type { McpFolderPick } from "@/features/mcp/folderDialog";
import {
  createMcpPairingMonitor,
  MCP_ANSWER_WAIT_MS,
} from "@/features/mcp/pairingMonitor";
import { createMcpStatusMonitor } from "@/features/mcp/statusMonitor";
import {
  MCP_GRANTS,
  mcpGrantsOf,
  NO_MCP_FOLDERS,
  NO_MCP_GRANTS,
  type McpFolders,
  type McpGrant,
  type McpGrants,
  type McpPairing,
  type McpStatus,
} from "@/features/mcp/types";
import {
  COPIED_FEEDBACK_MS,
  copyTextWhenReady,
  type CopyOutcome,
} from "@/lib/clipboard";
import { accessModeOf, AI_ACCESS_PRESETS } from "./aiAccessMode";
import { createAiWindowController } from "./aiWindowController";

const SERVER_URL = "http://127.0.0.1:49152/mcp";
/** The address after another start. */
const NEXT_URL = "http://127.0.0.1:50001/mcp";

const OFF: McpStatus = {
  revision: 0,
  running: false,
  url: null,
  busy: false,
  error: null,
};
const on = (revision: number, url = SERVER_URL): McpStatus => ({
  revision,
  running: true,
  url,
  busy: false,
  error: null,
});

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

/** The fields of a status that gives `grants`, as `parseMcpStatus` makes them. */
function grantFields(grants: McpGrants): Partial<Record<McpGrant, true>> {
  const fields: Partial<Record<McpGrant, true>> = {};
  for (const grant of MCP_GRANTS) {
    if (grants[grant]) {
      fields[grant] = true;
    }
  }
  return fields;
}

/**
 * A controller on a fake server. `server.token` is null while no token can be read, and
 * `server.isReadable` is false while no status can be read.
 */
function createHarness(initial: McpStatus) {
  const server = {
    status: initial,
    token: "token-1" as string | null,
    isReadable: true,
    pairing: {
      code: "QC-K7MX-0000-0000",
      remainingMs: 120_000,
      connections: [{ id: "a1", client: "Codex", connectedAtMs: 1_000 }],
    } as McpPairing | null,
  };
  let codes = 0;
  const refreshCode = vi.fn((): Promise<McpPairing | null> => {
    codes += 1;
    server.pairing = {
      code: `QC-K7MX-0000-000${codes}`,
      remainingMs: 120_000,
      connections: server.pairing?.connections ?? [],
    };
    return Promise.resolve(server.pairing);
  });
  const revoke = vi.fn((id: string): Promise<boolean | null> => {
    if (server.pairing !== null) {
      const connections = server.pairing.connections.filter((one) => one.id !== id);
      server.pairing = { ...server.pairing, connections };
    }
    return Promise.resolve(true);
  });
  const readBridgeCommand = vi.fn((): Promise<string | null> =>
    Promise.resolve("/Applications/QuipClip"),
  );
  const pairing = createMcpPairingMonitor({
    read: () => Promise.resolve(server.pairing),
    refresh: refreshCode,
    revoke,
    startTimer: () => () => {},
    now: () => 0,
  });
  const clipboard = { text: null as string | null, outcome: "copied" as CopyOutcome };
  const timers: { callback: () => void; delayMs: number }[] = [];
  const setEnabled = vi.fn(
    (enabled: boolean, grants: McpGrants): Promise<McpEnabledAnswer> => {
      const revision = server.status.revision + 1;
      server.status = enabled
        ? { ...on(revision), ...grantFields(grants) }
        : { ...OFF, revision };
      return Promise.resolve(server.status);
    },
  );
  /** The folders of each call of `setEnabled`, in order. */
  const sentFolders: McpFolders[] = [];
  const pickFolder = vi.fn((_title: string): Promise<McpFolderPick> =>
    Promise.resolve({ kind: "cancelled" }),
  );
  const rotateToken = vi.fn((): Promise<McpStatus | null> => {
    server.token = "token-2";
    server.status = { ...server.status, revision: server.status.revision + 1 };
    return Promise.resolve(server.status);
  });
  const readToken = vi.fn(() => Promise.resolve(server.token));
  const copy = vi.fn((text: string) => {
    if (clipboard.outcome === "copied") {
      clipboard.text = text;
    }
    return Promise.resolve(clipboard.outcome);
  });
  const copyWhenReady = vi.fn(
    async (text: Promise<string>, _isCurrent: () => boolean): Promise<CopyOutcome> => {
      try {
        return await copy(await text);
      } catch {
        return "failed";
      }
    },
  );
  const monitor = createMcpStatusMonitor({
    read: () => Promise.resolve(server.isReadable ? server.status : null),
    subscribe: () => Promise.resolve(() => {}),
    startTimer: () => () => {},
  });
  monitor.adopt(initial);
  const controller = createAiWindowController({
    monitor,
    pairing,
    setEnabled: (enabled, grants, folders) => {
      sentFolders.push(folders);
      return setEnabled(enabled, grants);
    },
    pickFolder,
    rotateToken,
    readToken,
    readBridgeCommand,
    copy,
    copyWhenReady,
    startTimer: (callback, delayMs) => {
      const timer = { callback, delayMs };
      timers.push(timer);
      return () => {
        timers.splice(timers.indexOf(timer), 1);
      };
    },
  });
  return {
    controller,
    monitor,
    server,
    clipboard,
    timers,
    setEnabled,
    sentFolders,
    pickFolder,
    rotateToken,
    readToken,
    refreshCode,
    revoke,
    readBridgeCommand,
    copyWhenReady,
    state: () => controller.store.getState(),
    pairingState: () => pairing.store.getState(),
  };
}

/** Makes the next write of a secret wait. The returned function ends it. */
function delayWrite({ copyWhenReady }: ReturnType<typeof createHarness>) {
  let end: (outcome: CopyOutcome) => void = () => {};
  const ended = new Promise<CopyOutcome>((resolve) => {
    end = resolve;
  });
  copyWhenReady.mockImplementationOnce(async (text) => {
    await text.catch(() => "");
    return await ended;
  });
  return (outcome: CopyOutcome) => {
    end(outcome);
  };
}

/**
 * Runs the next copy with the real `copyTextWhenReady`, whose item waits. The returned function makes the
 * web view refuse that item, so only the second way of the copy can write.
 */
function delayRefusal({ clipboard, copyWhenReady }: ReturnType<typeof createHarness>) {
  let refuse: () => void = () => {};
  const write = () =>
    new Promise<void>((_resolve, reject) => {
      refuse = () => {
        reject(new DOMException("No", "NotAllowedError"));
      };
    });
  const writeText = (text: string) => {
    clipboard.text = text;
    return Promise.resolve();
  };
  copyWhenReady.mockImplementationOnce((text, isCurrent) =>
    copyTextWhenReady(
      text,
      { write, writeText },
      (content) => content as unknown as ClipboardItem,
      isCurrent,
    ),
  );
  return () => {
    refuse();
  };
}

/** Makes the next read of the path of QuipClip wait. The returned function ends it. */
function delayCommand({ readBridgeCommand }: ReturnType<typeof createHarness>) {
  let answer: (command: string) => void = () => {};
  readBridgeCommand.mockImplementationOnce(
    () =>
      new Promise<string | null>((resolve) => {
        answer = resolve;
      }),
  );
  return (command: string) => {
    answer(command);
  };
}

/** Lets each promise that can settle do so. */
const settle = () =>
  new Promise<void>((resolve) => {
    setTimeout(resolve, 0);
  });

const promptOf = (code: string) => `connect ${code}`;
const promptWithPath = (code: string, _grants: McpGrants, command: string) =>
  `connect ${code} at ${command}`;

describe("the pairing code", () => {
  it("follows the server, and hides during each change of it", async () => {
    const harness = createHarness(OFF);
    const stop = harness.controller.start();
    expect(harness.pairingState().phase).toBe("off");
    await harness.controller.setEnabled(true);
    await settle();
    expect(harness.pairingState()).toMatchObject({
      phase: "ready",
      code: "QC-K7MX-0000-0000",
    });

    const rotation = harness.controller.rotateToken();
    expect(harness.pairingState()).toMatchObject({ code: null, connections: [] });
    await rotation;
    await settle();
    expect(harness.pairingState().phase).toBe("ready");

    const end = harness.controller.setEnabled(false);
    expect(harness.pairingState()).toMatchObject({ phase: "off", code: null });
    await end;
    expect(harness.pairingState().phase).toBe("off");
    expect(harness.refreshCode).not.toHaveBeenCalled();
    stop();
  });

  it("goes away when the server stops by itself and when the window closes", async () => {
    for (const end of ["stopped", "closed"] as const) {
      const harness = createHarness(on(1));
      const stop = harness.controller.start();
      await settle();
      expect(harness.pairingState().phase).toBe("ready");
      if (end === "stopped") {
        harness.monitor.adopt({ ...OFF, revision: 9, error: "stopped" });
        expect(harness.pairingState()).toMatchObject({ phase: "off", code: null });
      }
      stop();
      expect(harness.pairingState()).toMatchObject({ phase: "off", code: null });
    }
  });

  it("changes on request, and drops the confirmation of the old prompt", async () => {
    const harness = createHarness(on(1));
    const stop = harness.controller.start();
    await harness.controller.copyPrompt(promptOf);
    expect(harness.state().copied).toBe("prompt");
    const change = harness.controller.refreshCode();
    expect(harness.state().copied).toBeNull();
    await change;
    expect(harness.pairingState().code).toBe("QC-K7MX-0000-0002");
    expect(harness.state().pairingDone).toBe("newCode");

    harness.refreshCode.mockImplementationOnce(() => Promise.resolve(null));
    await harness.controller.refreshCode();
    expect(harness.state()).toMatchObject({
      pairingDone: null,
      copyFailure: "codeUnavailable",
    });
    stop();
  });
});

describe("the prompt", () => {
  it("gets a new code for each copy, and starts the write in the click", async () => {
    const harness = createHarness(on(1));
    const stop = harness.controller.start();
    const first = harness.controller.copyPrompt(promptOf);
    expect(harness.copyWhenReady).toHaveBeenCalledTimes(1);
    await first;
    expect(harness.clipboard.text).toBe("connect QC-K7MX-0000-0001");
    await harness.controller.copyPrompt(promptOf);
    expect(harness.clipboard.text).toBe("connect QC-K7MX-0000-0002");
    expect(harness.pairingState().code).toBe("QC-K7MX-0000-0002");
    expect(harness.state().copied).toBe("prompt");
    expect(harness.readToken).not.toHaveBeenCalled();
    stop();
  });

  it("gets the grants of the server that runs, and not the choices of an older start", async () => {
    const harness = createHarness(OFF);
    const stop = harness.controller.start();
    const format = vi.fn((code: string, _grants: McpGrants) => promptOf(code));
    harness.controller.setGrant("edit", true);
    await harness.controller.setEnabled(true);
    await harness.controller.copyPrompt(format);
    await harness.controller.setEnabled(false);
    await harness.controller.setEnabled(true);
    await harness.controller.copyPrompt(format);
    expect(format.mock.calls.map(([, grants]) => grants)).toEqual([
      { ...NO_MCP_GRANTS, edit: true },
      NO_MCP_GRANTS,
    ]);
    stop();
  });

  it("copies nothing without a code, and says why", async () => {
    const harness = createHarness(on(1));
    const stop = harness.controller.start();
    harness.refreshCode.mockImplementationOnce(() => Promise.resolve(null));
    await harness.controller.copyPrompt(promptOf);
    expect(harness.clipboard.text).toBeNull();
    expect(harness.state()).toMatchObject({
      isCopying: false,
      copied: null,
      copyFailure: "codeUnavailable",
    });

    harness.clipboard.outcome = "failed";
    await harness.controller.copyPrompt(promptOf);
    expect(harness.state().copyFailure).toBe("clipboard");
    stop();
  });

  it("copies nothing when the server stops before the code arrives", async () => {
    const harness = createHarness(on(1));
    const stop = harness.controller.start();
    let answer: (pairing: McpPairing | null) => void = () => {};
    harness.refreshCode.mockImplementationOnce(
      () =>
        new Promise<McpPairing | null>((resolve) => {
          answer = resolve;
        }),
    );
    const pending = harness.controller.copyPrompt(promptOf);
    await harness.controller.setEnabled(false);
    expect(harness.state().isCopying).toBe(false);
    answer(harness.server.pairing);
    await pending;
    expect(harness.clipboard.text).toBeNull();
    expect(harness.state()).toMatchObject({ copied: null, copyFailure: null });
    stop();
  });

  it("does not confirm a code that Regenerate ends during a slow write", async () => {
    const harness = createHarness(on(1));
    const stop = harness.controller.start();
    const endWrite = delayWrite(harness);
    const pending = harness.controller.copyPrompt(promptOf);
    await settle();
    await harness.controller.rotateToken();
    endWrite("copied");
    await pending;
    expect(harness.state()).toMatchObject({ copied: null, copyFailure: "codeChanged" });
    stop();
  });

  it("does not confirm a code that was used or that ended during a slow write", async () => {
    const harness = createHarness(on(1));
    const stop = harness.controller.start();
    const endWrite = delayWrite(harness);
    const pending = harness.controller.copyPrompt(promptOf);
    await settle();
    // The revision of the server stays the same, and the window did not read the change yet.
    harness.server.pairing = { code: null, remainingMs: 0, connections: [] };
    expect(harness.pairingState().code).toBe("QC-K7MX-0000-0001");
    endWrite("copied");
    await pending;
    expect(harness.state()).toMatchObject({
      isCopying: false,
      copied: null,
      copyFailure: "codeChanged",
    });
    expect(harness.pairingState().code).toBeNull();
    stop();
  });

  it("does nothing while the server is off or changes", async () => {
    for (const status of [OFF, { ...on(1), busy: true }]) {
      const harness = createHarness(status);
      const stop = harness.controller.start();
      await harness.controller.copyPrompt(promptOf);
      await harness.controller.refreshCode();
      expect(harness.refreshCode).not.toHaveBeenCalled();
      expect(harness.readBridgeCommand).not.toHaveBeenCalled();
      expect(harness.copyWhenReady).not.toHaveBeenCalled();
      stop();
    }
  });

  it("gets the path of QuipClip in the click, and only for a copy", async () => {
    const harness = createHarness(on(1));
    const stop = harness.controller.start();
    await settle();
    await harness.controller.refreshCode();
    expect(harness.readBridgeCommand).not.toHaveBeenCalled();

    const pending = harness.controller.copyPrompt(promptWithPath);
    expect(harness.readBridgeCommand).toHaveBeenCalledTimes(1);
    expect(harness.refreshCode).toHaveBeenCalledTimes(2);
    expect(harness.copyWhenReady).toHaveBeenCalledTimes(1);
    await pending;
    expect(harness.clipboard.text).toBe(
      "connect QC-K7MX-0000-0002 at /Applications/QuipClip",
    );
    // Neither the prompt nor the path stays in the state.
    expect(JSON.stringify(harness.state())).not.toMatch(/QC-|Applications/);
    stop();
  });

  it("copies nothing without a path that the prompt can hold, and says why", async () => {
    const harness = createHarness(on(1));
    const stop = harness.controller.start();
    const failure = {
      isCopying: false,
      copied: null,
      copyFailure: "setupUnavailable",
      setupFailure: null,
    };
    const format = vi.fn(promptWithPath);
    harness.readBridgeCommand.mockImplementationOnce(() => Promise.resolve(null));
    await harness.controller.copyPrompt(format);
    expect(format).not.toHaveBeenCalled();
    expect(harness.clipboard.text).toBeNull();
    expect(harness.state()).toMatchObject(failure);

    await harness.controller.copyPrompt(() => null);
    expect(harness.clipboard.text).toBeNull();
    expect(harness.state()).toMatchObject(failure);

    await harness.controller.copyPrompt(format);
    expect(harness.state()).toMatchObject({ copied: "prompt", copyFailure: null });
    stop();
  });

  it("gives up a path that does not arrive, before the time of the code ends", async () => {
    const harness = createHarness(on(1));
    const stop = harness.controller.start();
    const answer = delayCommand(harness);
    const pending = harness.controller.copyPrompt(promptWithPath);
    await settle();
    expect(harness.timers.map(({ delayMs }) => delayMs)).toEqual([MCP_ANSWER_WAIT_MS]);
    harness.timers[0]?.callback();
    await pending;
    expect(harness.state()).toMatchObject({
      isCopying: false,
      copyFailure: "setupUnavailable",
    });
    answer("/Applications/QuipClip");
    await settle();
    expect(harness.clipboard.text).toBeNull();
    expect(harness.state().copyFailure).toBe("setupUnavailable");
    stop();
  });

  it("copies no code that was used or that ended during a slow read of the path", async () => {
    const harness = createHarness(on(1));
    const stop = harness.controller.start();
    const answer = delayCommand(harness);
    const pending = harness.controller.copyPrompt(promptWithPath);
    await settle();
    const { code } = harness.pairingState();
    expect(code).toBe("QC-K7MX-0000-0001");
    harness.server.pairing = { code: null, remainingMs: 0, connections: [] };
    // A read of the window finds the end of the code.
    await harness.controller.pairing.checkCode(code ?? "");
    answer("/Applications/QuipClip");
    await pending;
    expect(harness.clipboard.text).toBeNull();
    expect(harness.state()).toMatchObject({
      copied: null,
      copyFailure: "codeUnavailable",
    });
    stop();
  });

  it("copies no code that Regenerate ends during a slow read of the path", async () => {
    const harness = createHarness(on(1));
    const stop = harness.controller.start();
    const answer = delayCommand(harness);
    const pending = harness.controller.copyPrompt(promptWithPath);
    await settle();
    await harness.controller.rotateToken();
    await settle();
    answer("/Applications/QuipClip");
    await pending;
    expect(harness.clipboard.text).toBeNull();
    expect(harness.state()).toMatchObject({
      copied: null,
      copyFailure: "serverChanged",
    });
    // The new server gave no code to the old click.
    expect(harness.refreshCode).toHaveBeenCalledTimes(1);
    stop();
  });

  it("writes nothing over a newer copy when an old path arrives after another start", async () => {
    const harness = createHarness(on(1));
    const stop = harness.controller.start();
    const answer = delayCommand(harness);
    const older = harness.controller.copyPrompt(promptWithPath);
    await settle();
    await harness.controller.setEnabled(false);
    expect(harness.state().isCopying).toBe(false);
    harness.controller.setGrant("edit", true);
    await harness.controller.setEnabled(true);
    const format = vi.fn(promptWithPath);
    await harness.controller.copyPrompt(format);
    expect(format.mock.calls).toEqual([
      ["QC-K7MX-0000-0002", { ...NO_MCP_GRANTS, edit: true }, "/Applications/QuipClip"],
    ]);
    const { text } = harness.clipboard;

    answer("/Old/QuipClip");
    await older;
    expect(harness.clipboard.text).toBe(text);
    expect(harness.state()).toMatchObject({ copied: "prompt", copyFailure: null });
    stop();
  });

  it("goes the second way when the web view refuses the write and the code still works", async () => {
    const harness = createHarness(on(1));
    const stop = harness.controller.start();
    const refuse = delayRefusal(harness);
    const pending = harness.controller.copyPrompt(promptOf);
    await settle();
    expect(harness.clipboard.text).toBeNull();
    refuse();
    await pending;
    expect(harness.clipboard.text).toBe("connect QC-K7MX-0000-0001");
    expect(harness.state()).toMatchObject({ copied: "prompt", copyFailure: null });
    stop();
  });

  it("writes nothing over a newer copy when the web view refuses an old write", async () => {
    const harness = createHarness(on(1));
    const stop = harness.controller.start();
    const refuse = delayRefusal(harness);
    const older = harness.controller.copyPrompt(promptOf);
    await settle();
    await harness.controller.setEnabled(false);
    await harness.controller.setEnabled(true);
    await harness.controller.copyPrompt(promptOf);
    expect(harness.clipboard.text).toBe("connect QC-K7MX-0000-0002");

    refuse();
    await older;
    expect(harness.clipboard.text).toBe("connect QC-K7MX-0000-0002");
    expect(harness.state()).toMatchObject({ copied: "prompt", copyFailure: null });
    stop();
  });

  it("writes no code that ended before the web view refused the write", async () => {
    for (const [end, copyFailure] of [
      ["regenerated", "serverChanged"],
      ["used", "codeUnavailable"],
    ] as const) {
      const harness = createHarness(on(1));
      const stop = harness.controller.start();
      const refuse = delayRefusal(harness);
      const pending = harness.controller.copyPrompt(promptOf);
      await settle();
      if (end === "regenerated") {
        await harness.controller.rotateToken();
      } else {
        harness.server.pairing = { code: null, remainingMs: 0, connections: [] };
        // A read of the window finds the end of the code.
        await harness.controller.pairing.checkCode("QC-K7MX-0000-0001");
      }
      refuse();
      await pending;
      expect(harness.clipboard.text).toBeNull();
      expect(harness.state()).toMatchObject({
        isCopying: false,
        copied: null,
        copyFailure,
      });
      stop();
    }
  });

  it("leaves the new code of another server alone when an old write ends", async () => {
    const harness = createHarness(on(1));
    const stop = harness.controller.start();
    const endWrite = delayWrite(harness);
    const older = harness.controller.copyPrompt(promptOf);
    await settle();
    await harness.controller.setEnabled(false);
    await harness.controller.setEnabled(true);
    await settle();
    let answer: (pairing: McpPairing | null) => void = () => {};
    harness.refreshCode.mockImplementationOnce(
      () =>
        new Promise<McpPairing | null>((resolve) => {
          answer = resolve;
        }),
    );
    const newer = harness.controller.copyPrompt(promptOf);
    endWrite("copied");
    await older;
    // Rust still lists the old code, and a read would show it again.
    expect(harness.pairingState()).toMatchObject({ code: null, isRefreshing: true });

    harness.server.pairing = {
      code: "QC-K7MX-0000-0009",
      remainingMs: 120_000,
      connections: [],
    };
    answer(harness.server.pairing);
    await newer;
    expect(harness.clipboard.text).toBe("connect QC-K7MX-0000-0009");
    expect(harness.state()).toMatchObject({ copied: "prompt", copyFailure: null });
    stop();
  });
});

describe("Disconnect", () => {
  it("works during a slow copy, and shows the client until Rust confirms", async () => {
    const harness = createHarness(on(1));
    const stop = harness.controller.start();
    await settle();
    const endWrite = delayWrite(harness);
    const pending = harness.controller.copy("token");
    await settle();
    const end = harness.controller.disconnect("a1");
    const again = harness.controller.disconnect("a1");
    expect(harness.pairingState().connections).toHaveLength(1);
    expect(harness.pairingState().disconnecting).toEqual(["a1"]);
    expect(harness.state().pairingDone).toBeNull();
    await Promise.all([end, again]);
    expect(harness.pairingState()).toMatchObject({
      connections: [],
      disconnecting: [],
    });
    expect(harness.revoke.mock.calls).toEqual([["a1"]]);
    expect(harness.state()).toMatchObject({
      isCopying: true,
      pairingDone: "disconnected",
    });
    endWrite("copied");
    await pending;
    stop();
  });

  it("says when the client still has its access", async () => {
    const harness = createHarness(on(1));
    const stop = harness.controller.start();
    await settle();
    harness.revoke.mockImplementationOnce(() => Promise.resolve(null));
    await harness.controller.disconnect("a1");
    expect(harness.state().pairingDone).toBeNull();
    expect(harness.pairingState().failedDisconnects).toEqual(["a1"]);
    expect(harness.pairingState().connections).toHaveLength(1);
    await harness.controller.disconnect("a1");
    expect(harness.state().pairingDone).toBe("disconnected");
    expect(harness.pairingState()).toMatchObject({
      connections: [],
      failedDisconnects: [],
    });
    stop();
  });

  it("keeps its failure when an older copy works", async () => {
    const harness = createHarness(on(1));
    const stop = harness.controller.start();
    await settle();
    const endWrite = delayWrite(harness);
    const pending = harness.controller.copyPrompt(promptOf);
    await settle();
    harness.revoke.mockImplementationOnce(() => Promise.resolve(null));
    await harness.controller.disconnect("a1");
    endWrite("copied");
    await pending;
    expect(harness.state().copied).toBe("prompt");
    expect(harness.pairingState().failedDisconnects).toEqual(["a1"]);
    // The end of the confirmation does not end it either.
    harness.timers[0]?.callback();
    expect(harness.state().copied).toBeNull();
    expect(harness.pairingState().failedDisconnects).toEqual(["a1"]);
    stop();
  });

  it("does not clear the failure of a newer copy when it works", async () => {
    const harness = createHarness(on(1));
    const stop = harness.controller.start();
    await settle();
    let answer: (isRevoked: boolean) => void = () => {};
    harness.revoke.mockImplementationOnce(
      () =>
        new Promise<boolean | null>((resolve) => {
          answer = resolve;
        }),
    );
    const end = harness.controller.disconnect("a1");
    harness.clipboard.outcome = "failed";
    await harness.controller.copy("address");
    answer(true);
    await end;
    expect(harness.state()).toMatchObject({
      pairingDone: "disconnected",
      copyFailure: "clipboard",
    });
    harness.timers[0]?.callback();
    expect(harness.state()).toMatchObject({
      pairingDone: null,
      copyFailure: "clipboard",
    });
    stop();
  });
});

describe("the setup", () => {
  it("copies the bridge of the selected tool while the server is off", async () => {
    const harness = createHarness(OFF);
    const stop = harness.controller.start();
    harness.controller.setClient("geminiCli");
    const pending = harness.controller.copySetup();
    expect(harness.copyWhenReady).toHaveBeenCalledTimes(1);
    await pending;
    expect(JSON.parse(harness.clipboard.text ?? "")).toEqual({
      mcpServers: {
        quipclip: { command: "/Applications/QuipClip", args: ["--mcp-stdio"] },
      },
    });
    expect(harness.state()).toMatchObject({ copied: "setup", setupFailure: null });
    expect(harness.readToken).not.toHaveBeenCalled();
    stop();
  });

  it("has a failure of its own", async () => {
    const harness = createHarness(OFF);
    harness.readBridgeCommand.mockImplementationOnce(() => Promise.resolve(null));
    await harness.controller.copySetup();
    expect(harness.clipboard.text).toBeNull();
    expect(harness.state()).toMatchObject({
      copied: null,
      copyFailure: null,
      setupFailure: "setupUnavailable",
    });
    harness.clipboard.outcome = "failed";
    await harness.controller.copySetup();
    expect(harness.state().setupFailure).toBe("clipboard");
  });

  it("keeps its lock when the server stops, so no second copy can start", async () => {
    const harness = createHarness(on(1));
    const stop = harness.controller.start();
    const answer = delayCommand(harness);
    const pending = harness.controller.copySetup();
    await harness.controller.setEnabled(false);
    harness.monitor.adopt({ ...OFF, revision: 9, error: "stopped" });
    expect(harness.state().isCopying).toBe(true);
    harness.controller.setClient("vsCode");
    await harness.controller.copySetup();
    expect(harness.readBridgeCommand).toHaveBeenCalledTimes(1);

    answer("/Applications/QuipClip");
    await pending;
    expect(harness.clipboard.text).toContain("/Applications/QuipClip");
    expect(harness.state()).toMatchObject({ isCopying: false, copied: "setup" });
    stop();
  });

  it("writes nothing after the window gave the copy up", async () => {
    const harness = createHarness(OFF);
    const stop = harness.controller.start();
    const answer = delayCommand(harness);
    const pending = harness.controller.copySetup();
    stop();
    expect(harness.state().isCopying).toBe(false);
    await harness.controller.copySetup();
    const { text } = harness.clipboard;
    expect(text).toContain("/Applications/QuipClip");

    answer("/Old/QuipClip");
    await pending;
    expect(harness.clipboard.text).toBe(text);
    expect(harness.state()).toMatchObject({ copied: "setup", setupFailure: null });
  });

  it("writes nothing the second way after the window gave the copy up", async () => {
    const harness = createHarness(OFF);
    const stop = harness.controller.start();
    harness.readBridgeCommand.mockImplementationOnce(() =>
      Promise.resolve("/Old/QuipClip"),
    );
    const refuse = delayRefusal(harness);
    const older = harness.controller.copySetup();
    await settle();
    stop();
    await harness.controller.copySetup();
    refuse();
    await older;
    expect(harness.clipboard.text).toContain("/Applications/QuipClip");
    expect(harness.state()).toMatchObject({ copied: "setup", setupFailure: null });
  });
});

describe("the switch", () => {
  it("starts and stops the server, and takes the status of the answer", async () => {
    const harness = createHarness(OFF);
    const started = harness.controller.setEnabled(true);
    expect(harness.state().action).toBe("enabling");
    await started;
    expect(harness.state()).toMatchObject({ action: null, failedAction: null });
    expect(harness.monitor.store.getState().status?.running).toBe(true);

    await harness.controller.setEnabled(false);
    expect(harness.setEnabled.mock.calls).toEqual([
      [true, NO_MCP_GRANTS],
      [false, NO_MCP_GRANTS],
    ]);
    expect(harness.monitor.store.getState().status?.running).toBe(false);
  });

  it("ignores a second press and a press that changes nothing", async () => {
    const harness = createHarness(OFF);
    await harness.controller.setEnabled(false);
    expect(harness.setEnabled).not.toHaveBeenCalled();
    const first = harness.controller.setEnabled(true);
    await Promise.all([first, harness.controller.setEnabled(true)]);
    expect(harness.setEnabled).toHaveBeenCalledTimes(1);
  });

  it("reads the status for the cause when the command failed", async () => {
    const harness = createHarness(OFF);
    harness.setEnabled.mockImplementation(() => {
      harness.server.status = { ...OFF, revision: 1, error: "startFailed" };
      return Promise.resolve(null);
    });
    await harness.controller.setEnabled(true);
    expect(harness.monitor.store.getState().status?.error).toBe("startFailed");
    expect(harness.state()).toMatchObject({ action: null, failedAction: "enabling" });

    harness.setEnabled.mockImplementation(() => Promise.resolve(on(2)));
    await harness.controller.setEnabled(true);
    expect(harness.state().failedAction).toBeNull();
  });
});

describe("the grants", () => {
  const grantsOf = ({ monitor }: ReturnType<typeof createHarness>) =>
    mcpGrantsOf(monitor.store.getState().status);

  /** Checks each grant one by one. The user chose both folders before. */
  const allowAll = ({ controller }: ReturnType<typeof createHarness>) => {
    controller.store.setState({ folders: FOLDERS });
    for (const grant of MCP_GRANTS) {
      controller.setGrant(grant, true);
    }
  };

  it("are chosen one by one, and each one changes no other", async () => {
    for (const grant of MCP_GRANTS) {
      const only = { ...NO_MCP_GRANTS, [grant]: true };
      const harness = createHarness(OFF);
      const stop = harness.controller.start();
      expect(harness.state().choices).toEqual(NO_MCP_GRANTS);
      harness.controller.store.setState({ folders: FOLDERS });
      harness.controller.setGrant(grant, true);
      expect(harness.state().choices).toEqual(only);
      await harness.controller.setEnabled(true);
      expect(harness.setEnabled.mock.calls).toEqual([[true, only]]);
      expect(grantsOf(harness)).toEqual(only);
      stop();

      const other = createHarness(OFF);
      allowAll(other);
      other.controller.setGrant(grant, false);
      expect(other.state().choices).toEqual({ ...ALL_GRANTS, [grant]: false });
    }
  });

  it("go with one start, stay with a new token, and need new choices after the stop", async () => {
    const harness = createHarness(OFF);
    const stop = harness.controller.start();
    allowAll(harness);
    await harness.controller.setEnabled(true);
    expect(grantsOf(harness)).toEqual(ALL_GRANTS);
    // The status tells of the access now.
    expect(harness.state()).toMatchObject({
      choices: NO_MCP_GRANTS,
      folders: NO_MCP_FOLDERS,
    });

    await harness.controller.rotateToken();
    expect(grantsOf(harness)).toEqual(ALL_GRANTS);
    await harness.controller.setEnabled(false);
    await harness.controller.setEnabled(true);
    expect(grantsOf(harness)).toEqual(NO_MCP_GRANTS);
    expect(harness.setEnabled.mock.calls).toEqual([
      [true, ALL_GRANTS],
      [false, NO_MCP_GRANTS],
      [true, NO_MCP_GRANTS],
    ]);
    expect(harness.sentFolders).toEqual([FOLDERS, NO_MCP_FOLDERS, NO_MCP_FOLDERS]);
    stop();
  });

  it("do not come back after a server that stopped by itself", async () => {
    const harness = createHarness(OFF);
    const stop = harness.controller.start();
    allowAll(harness);
    await harness.controller.setEnabled(true);
    harness.monitor.adopt({ ...OFF, revision: 9, error: "stopped" });
    expect(harness.state().choices).toEqual(NO_MCP_GRANTS);
    stop();
  });

  it("are not used again when the server stopped before the window saw it run", async () => {
    const harness = createHarness(OFF);
    const stop = harness.controller.start();
    let answer: (status: McpStatus) => void = () => {};
    harness.setEnabled.mockImplementationOnce(
      () =>
        new Promise<McpStatus | null>((resolve) => {
          answer = resolve;
        }),
    );
    allowAll(harness);
    const start = harness.controller.setEnabled(true);
    harness.server.status = { ...OFF, revision: 4, error: "stopped" };
    await harness.monitor.refresh();
    // The answer of the start is older than the stop.
    answer({ ...on(3), ...grantFields(ALL_GRANTS) });
    await start;
    expect(harness.monitor.store.getState().status?.error).toBe("stopped");
    expect(harness.state()).toMatchObject({
      action: null,
      failedAction: "enabling",
      choices: NO_MCP_GRANTS,
    });
    await harness.controller.setEnabled(true);
    expect(harness.setEnabled).toHaveBeenLastCalledWith(true, NO_MCP_GRANTS);
    stop();
  });

  it("can be chosen again after a server that stopped by itself", async () => {
    const harness = createHarness({ ...OFF, revision: 4, error: "stopped" });
    const stop = harness.controller.start();
    allowAll(harness);
    // Later reads tell of the same old stop, also after one that failed.
    for (const isReadable of [true, false, true]) {
      harness.server.isReadable = isReadable;
      await harness.monitor.refresh();
      expect(harness.state().choices).toEqual(ALL_GRANTS);
    }
    await harness.controller.setEnabled(true);
    expect(harness.setEnabled).toHaveBeenLastCalledWith(true, ALL_GRANTS);
    expect(grantsOf(harness)).toEqual(ALL_GRANTS);
    stop();
  });

  it("end with each start that has no known refusal", async () => {
    for (const [end, staysChosen] of [
      [{ error: "projectUnavailable" }, true],
      [{ error: "startFailed" }, true],
      [{ error: "startFailed", busy: true }, false],
      [{ error: "stopped" }, false],
      [{ error: null }, false],
      // No status can be read after the start.
      [null, false],
    ] as const) {
      const harness = createHarness(OFF);
      const stop = harness.controller.start();
      harness.setEnabled.mockImplementationOnce(() => {
        harness.server.isReadable = end !== null;
        harness.server.status = { ...OFF, revision: 1, ...end };
        return Promise.resolve(null);
      });
      allowAll(harness);
      await harness.controller.setEnabled(true);
      expect(harness.state()).toMatchObject({
        failedAction: "enabling",
        choices: staysChosen ? ALL_GRANTS : NO_MCP_GRANTS,
        folders: staysChosen ? FOLDERS : NO_MCP_FOLDERS,
      });
      stop();
    }
  });

  it("can be taken back before the start, and stay in view after a start that failed", async () => {
    const harness = createHarness(OFF);
    const stop = harness.controller.start();
    harness.setEnabled.mockImplementationOnce(() => {
      harness.server.status = { ...OFF, revision: 1, error: "projectUnavailable" };
      return Promise.resolve(harness.server.status);
    });
    allowAll(harness);
    await harness.controller.setEnabled(true);
    expect(harness.state()).toMatchObject({
      failedAction: "enabling",
      choices: ALL_GRANTS,
    });
    harness.controller.setGrant("edit", false);
    await harness.controller.setEnabled(true);
    expect(harness.setEnabled).toHaveBeenLastCalledWith(true, {
      ...ALL_GRANTS,
      edit: false,
    });
    stop();
  });

  it("cannot change while the server runs or changes", async () => {
    for (const status of [on(1), { ...OFF, busy: true }]) {
      const harness = createHarness(status);
      allowAll(harness);
      expect(harness.state().choices).toEqual(NO_MCP_GRANTS);
    }
    const harness = createHarness(OFF);
    const start = harness.controller.setEnabled(true);
    allowAll(harness);
    expect(harness.state().choices).toEqual(NO_MCP_GRANTS);
    await start;
    expect(harness.setEnabled.mock.calls).toEqual([[true, NO_MCP_GRANTS]]);
  });

  it("cannot change while the status is unknown", async () => {
    const harness = createHarness(OFF);
    const stop = harness.controller.start();
    harness.server.isReadable = false;
    await harness.monitor.refresh();
    allowAll(harness);
    await harness.controller.setEnabled(true);
    expect(harness.state().choices).toEqual(NO_MCP_GRANTS);
    expect(harness.setEnabled).not.toHaveBeenCalled();
    stop();
  });
});

describe("the access mode", () => {
  const modeOf = (harness: ReturnType<typeof createHarness>) =>
    accessModeOf(harness.state());

  it("starts as read only, and a preset replaces each older choice", () => {
    const harness = createHarness(OFF);
    const { controller } = harness;
    expect(modeOf(harness)).toBe("readOnly");
    for (const mode of ["full", "assist", "readOnly", "assist"] as const) {
      controller.setAccessMode(mode);
      expect(modeOf(harness)).toBe(mode);
      expect(harness.state().choices).toEqual(AI_ACCESS_PRESETS[mode]);
    }
    controller.setGrant("render", true);
    controller.setAccessMode("assist");
    expect(harness.state()).toMatchObject({
      choices: AI_ACCESS_PRESETS.assist,
      isCustom: false,
    });
  });

  it("keeps the choices in the free choice, also when they are those of a preset", () => {
    const harness = createHarness(OFF);
    const { controller } = harness;
    controller.setAccessMode("assist");
    controller.setAccessMode("custom");
    expect(harness.state().choices).toEqual(AI_ACCESS_PRESETS.assist);
    for (const grant of ["media", "control", "edit", "export", "recognize"] as const) {
      controller.setGrant(grant, false);
      expect(modeOf(harness)).toBe("custom");
    }
    expect(harness.state().choices).toEqual(NO_MCP_GRANTS);
  });

  it("asks for both folders before a full start, and for none after another preset", async () => {
    const harness = createHarness(OFF);
    const { controller } = harness;
    controller.setAccessMode("full");
    await controller.setEnabled(true);
    expect(harness.setEnabled).not.toHaveBeenCalled();
    expect(harness.state().isStartBlocked).toBe(true);
    expect(modeOf(harness)).toBe("full");

    controller.setAccessMode("assist");
    expect(harness.state().isStartBlocked).toBe(false);
    await controller.setEnabled(true);
    expect(harness.setEnabled.mock.calls).toEqual([[true, AI_ACCESS_PRESETS.assist]]);
  });

  it("is read only again after a start, and stays after a start that Rust refused", async () => {
    for (const mode of ["assist", "full", "custom"] as const) {
      const harness = createHarness(OFF);
      const stop = harness.controller.start();
      harness.controller.store.setState({ folders: FOLDERS });
      harness.controller.setAccessMode(mode);
      const { choices } = harness.state();
      harness.setEnabled.mockImplementationOnce(() => {
        harness.server.status = { ...OFF, revision: 1, error: "startFailed" };
        return Promise.resolve(harness.server.status);
      });
      await harness.controller.setEnabled(true);
      expect(modeOf(harness)).toBe(mode);
      expect(harness.state()).toMatchObject({ choices, folders: FOLDERS });

      await harness.controller.setEnabled(true);
      expect(harness.setEnabled).toHaveBeenLastCalledWith(true, choices);
      await harness.controller.setEnabled(false);
      expect(modeOf(harness)).toBe("readOnly");
      expect(harness.state()).toMatchObject({
        choices: NO_MCP_GRANTS,
        isCustom: false,
        folders: NO_MCP_FOLDERS,
      });
      stop();
    }
  });

  it("ends a free choice with no grant when another page starts the server", () => {
    const harness = createHarness(OFF);
    const stop = harness.controller.start();
    harness.controller.setAccessMode("custom");
    harness.monitor.adopt(on(1));
    expect(harness.state().isCustom).toBe(false);
    stop();
  });

  it("cannot change while the server runs or changes", async () => {
    for (const status of [on(1), { ...OFF, busy: true }]) {
      const harness = createHarness(status);
      for (const mode of ["full", "custom"] as const) {
        harness.controller.setAccessMode(mode);
        expect(modeOf(harness)).toBe("readOnly");
      }
    }
    const harness = createHarness(OFF);
    const start = harness.controller.setEnabled(true);
    harness.controller.setAccessMode("assist");
    expect(modeOf(harness)).toBe("readOnly");
    await start;
    expect(harness.setEnabled.mock.calls).toEqual([[true, NO_MCP_GRANTS]]);
  });
});

describe("the folders", () => {
  const picked = (path: string) => () =>
    Promise.resolve<McpFolderPick>({ kind: "picked", path });

  /** Opens the next dialog. The returned function ends it. */
  function delayPick({ pickFolder }: ReturnType<typeof createHarness>) {
    let end: (pick: McpFolderPick) => void = () => {};
    pickFolder.mockImplementationOnce(
      () =>
        new Promise<McpFolderPick>((resolve) => {
          end = resolve;
        }),
    );
    return (pick: McpFolderPick) => {
      end(pick);
    };
  }

  it("stop a start until the user chose each one that a choice needs", async () => {
    const harness = createHarness(OFF);
    const stop = harness.controller.start();
    harness.controller.setGrant("files", true);
    harness.controller.setGrant("render", true);
    await harness.controller.setEnabled(true);
    await harness.controller.setEnabled(true);
    expect(harness.state()).toMatchObject({ action: null, isStartBlocked: true });

    harness.pickFolder.mockImplementationOnce(picked("/Users/a/In"));
    await harness.controller.chooseFolder("input", "Input");
    // The output folder is still missing.
    expect(harness.state().isStartBlocked).toBe(true);
    await harness.controller.setEnabled(true);
    expect(harness.setEnabled).not.toHaveBeenCalled();

    harness.pickFolder.mockImplementationOnce(picked("/Users/a/Out"));
    await harness.controller.chooseFolder("output", "Output");
    expect(harness.pickFolder.mock.calls).toEqual([["Input"], ["Output"]]);
    expect(harness.state()).toMatchObject({ isStartBlocked: false, folders: FOLDERS });
    await harness.controller.setEnabled(true);
    expect(harness.sentFolders).toEqual([FOLDERS]);
    expect(harness.state().folders).toEqual(NO_MCP_FOLDERS);
    stop();
  });

  it("stop no start of the other choices, and no longer when their choice is off", async () => {
    const harness = createHarness(OFF);
    harness.controller.setGrant("recognize", true);
    harness.controller.setGrant("save", true);
    await harness.controller.setEnabled(true);
    expect(harness.state().isStartBlocked).toBe(true);
    harness.controller.setGrant("save", false);
    expect(harness.state().isStartBlocked).toBe(false);
    await harness.controller.setEnabled(true);
    expect(harness.setEnabled.mock.calls).toEqual([
      [true, { ...NO_MCP_GRANTS, recognize: true }],
    ]);
  });

  it("stay with the choices when Rust could not use one, until the user changes it", async () => {
    const harness = createHarness(OFF);
    const stop = harness.controller.start();
    harness.controller.store.setState({ folders: FOLDERS });
    harness.controller.setGrant("files", true);
    const choices = { ...NO_MCP_GRANTS, files: true };
    const refuse = () => {
      harness.setEnabled.mockImplementationOnce(() =>
        Promise.resolve("folderUnavailable"),
      );
    };
    refuse();
    await harness.controller.setEnabled(true);
    expect(harness.state()).toMatchObject({
      action: null,
      failedAction: null,
      isStartBlocked: true,
      choices,
      isCustom: true,
      folders: FOLDERS,
    });
    harness.pickFolder.mockImplementationOnce(picked("/Users/a/New"));
    await harness.controller.chooseFolder("input", "Input");
    expect(harness.state().isStartBlocked).toBe(false);

    // Another failure of a start has its own message.
    refuse();
    await harness.controller.setEnabled(true);
    harness.setEnabled.mockImplementationOnce(() => {
      harness.server.status = { ...OFF, revision: 1, error: "projectUnavailable" };
      return Promise.resolve(null);
    });
    await harness.controller.setEnabled(true);
    expect(harness.state()).toMatchObject({
      failedAction: "enabling",
      isStartBlocked: false,
      choices,
    });
    stop();
  });

  it("change with a new pick, and stay after a cancel and a failure", async () => {
    const harness = createHarness(OFF);
    harness.controller.setGrant("files", true);
    const choose = () => harness.controller.chooseFolder("input", "Input");
    await choose();
    expect(harness.state().folders).toEqual(NO_MCP_FOLDERS);
    for (const path of ["/Users/a/Old", "/Users/a/In"]) {
      harness.pickFolder.mockImplementationOnce(picked(path));
      await choose();
      expect(harness.state().folders).toEqual({ input: path, output: null });
    }

    harness.pickFolder.mockImplementationOnce(() =>
      Promise.resolve({ kind: "failed" }),
    );
    await choose();
    expect(harness.state().folderFailure).toBe("input");
    await choose();
    expect(harness.state()).toMatchObject({
      choosingFolder: null,
      folderFailure: null,
      folders: { input: "/Users/a/In", output: null },
    });
    // The choice can go off and on again.
    harness.controller.setGrant("files", false);
    harness.controller.setGrant("files", true);
    expect(harness.state().folders.input).toBe("/Users/a/In");
  });

  it("have one dialog at a time", async () => {
    const harness = createHarness(OFF);
    const end = delayPick(harness);
    const first = harness.controller.chooseFolder("input", "Input");
    await harness.controller.chooseFolder("output", "Output");
    expect(harness.pickFolder.mock.calls).toEqual([["Input"]]);
    expect(harness.state().choosingFolder).toBe("input");
    end({ kind: "picked", path: "/Users/a/In" });
    await first;
    expect(harness.state()).toMatchObject({
      choosingFolder: null,
      folders: { input: "/Users/a/In", output: null },
    });
  });

  it("cannot change while the server runs or changes, or after a start during the dialog", async () => {
    for (const status of [on(1), { ...OFF, busy: true }]) {
      const harness = createHarness(status);
      await harness.controller.chooseFolder("input", "Input");
      expect(harness.pickFolder).not.toHaveBeenCalled();
    }

    const harness = createHarness(OFF);
    const stop = harness.controller.start();
    const end = delayPick(harness);
    const pending = harness.controller.chooseFolder("input", "Input");
    await harness.controller.setEnabled(true);
    end({ kind: "picked", path: "/Users/a/In" });
    await pending;
    expect(harness.state()).toMatchObject({
      choosingFolder: null,
      folders: NO_MCP_FOLDERS,
    });
    stop();
  });
});

describe("Regenerate", () => {
  it("makes a new token only while the server runs", async () => {
    const off = createHarness(OFF);
    await off.controller.rotateToken();
    expect(off.rotateToken).not.toHaveBeenCalled();

    const harness = createHarness(on(1));
    await harness.controller.rotateToken();
    expect(harness.rotateToken).toHaveBeenCalledTimes(1);
    expect(harness.state()).toMatchObject({ action: null, failedAction: null });
  });

  it("reports a failure, and drops the confirmation of the old token", async () => {
    const harness = createHarness(on(1));
    await harness.controller.copy("token");
    expect(harness.state().copied).toBe("token");
    harness.rotateToken.mockImplementation(() => Promise.resolve(null));
    await harness.controller.rotateToken();
    expect(harness.state()).toMatchObject({
      copied: null,
      failedAction: "rotating",
      hasNewToken: false,
    });
  });

  it("confirms the new token until the next copy, the next action or the stop", async () => {
    const harness = createHarness(on(1));
    const stop = harness.controller.start();
    await harness.controller.rotateToken();
    expect(harness.state().hasNewToken).toBe(true);
    // The user selects the tool before the copy, so the hint to copy must stay.
    harness.controller.setClient("vsCode");
    expect(harness.state().hasNewToken).toBe(true);
    await harness.controller.copy("config");
    expect(harness.state()).toMatchObject({ hasNewToken: false, copied: "config" });

    await harness.controller.rotateToken();
    const again = harness.controller.rotateToken();
    expect(harness.state().hasNewToken).toBe(false);
    await again;
    expect(harness.state().hasNewToken).toBe(true);
    harness.monitor.adopt({ ...OFF, revision: 9, error: "stopped" });
    expect(harness.state().hasNewToken).toBe(false);
    stop();
  });
});

describe("the copies", () => {
  it("read the token only for a click, and never keep it in the state", async () => {
    const harness = createHarness(on(1));
    const stop = harness.controller.start();
    expect(harness.readToken).not.toHaveBeenCalled();

    await harness.controller.copy("address");
    expect(harness.clipboard.text).toBe(SERVER_URL);
    expect(harness.readToken).not.toHaveBeenCalled();

    await harness.controller.copy("token");
    expect(harness.clipboard.text).toBe("token-1");
    expect(harness.state().copied).toBe("token");
    expect(JSON.stringify(harness.state())).not.toContain("token-1");
    stop();
  });

  it("start the write in the click itself", () => {
    // WebKit refuses a write after the click ended.
    const harness = createHarness(on(1));
    void harness.controller.copy("config");
    expect(harness.copyWhenReady).toHaveBeenCalledTimes(1);
  });

  it("copy the configuration of the selected tool", async () => {
    const harness = createHarness(on(1));
    await harness.controller.copy("config");
    expect(harness.clipboard.text).toContain("[mcp_servers.quipclip-49152]");
    harness.controller.setClient("vsCode");
    expect(harness.state().copied).toBeNull();
    await harness.controller.copy("config");
    expect(JSON.parse(harness.clipboard.text ?? "")).toEqual({
      servers: {
        "quipclip-49152": {
          type: "http",
          url: SERVER_URL,
          headers: { Authorization: "Bearer token-1" },
        },
      },
    });
  });

  it("never put the token of a new server beside the address of the old one", async () => {
    for (const target of ["config", "token"] as const) {
      const harness = createHarness(on(1));
      // The server started again after the click, and the window did not hear of it yet.
      harness.readToken.mockImplementationOnce(() => {
        harness.server.status = on(7, NEXT_URL);
        harness.server.token = "token-2";
        return Promise.resolve(harness.server.token);
      });
      await harness.controller.copy(target);
      expect(harness.clipboard.text).toBeNull();
      expect(harness.state()).toMatchObject({
        copied: null,
        copyFailure: "serverChanged",
      });

      // The window has the new address now, so the next click copies a pair that works.
      expect(harness.monitor.store.getState().status?.url).toBe(NEXT_URL);
      await harness.controller.copy(target);
      expect(harness.state()).toMatchObject({ copied: target, copyFailure: null });
      expect(harness.clipboard.text).toContain("token-2");
      expect(harness.clipboard.text).not.toContain(SERVER_URL);
      if (target === "config") {
        expect(harness.clipboard.text).toContain("[mcp_servers.quipclip-50001]");
        expect(harness.clipboard.text).toContain(NEXT_URL);
      }
    }
  });

  it("copy nothing when the revision changed at the same address", async () => {
    // The address alone does not prove that the token belongs to the server of the click.
    const harness = createHarness(on(1));
    harness.readToken.mockImplementationOnce(() => {
      harness.server.status = on(4);
      return Promise.resolve("token-1");
    });
    await harness.controller.copy("config");
    expect(harness.clipboard.text).toBeNull();
    expect(harness.state().copyFailure).toBe("serverChanged");
  });

  it("copy nothing when the server stopped, or when its status cannot be read", async () => {
    for (const change of [
      { status: { ...OFF, revision: 4 } },
      { isReadable: false },
    ] as const) {
      const harness = createHarness(on(1));
      harness.readToken.mockImplementationOnce(() => {
        Object.assign(harness.server, change);
        return Promise.resolve("token-1");
      });
      await harness.controller.copy("config");
      expect(harness.clipboard.text).toBeNull();
      // The status line of the window says what happened, and the rows of the copies are gone.
      expect(harness.state()).toMatchObject({ copied: null, copyFailure: null });
    }
  });

  it("show the confirmation for a short time", async () => {
    const harness = createHarness(on(1));
    await harness.controller.copy("config");
    expect(harness.timers.map(({ delayMs }) => delayMs)).toEqual([COPIED_FEEDBACK_MS]);
    harness.timers[0]?.callback();
    expect(harness.state().copied).toBeNull();
  });

  it("say why nothing was copied", async () => {
    const harness = createHarness(on(1));
    harness.clipboard.outcome = "failed";
    await harness.controller.copy("address");
    expect(harness.state()).toMatchObject({ copied: null, copyFailure: "clipboard" });
    await harness.controller.copy("token");
    expect(harness.state().copyFailure).toBe("clipboard");

    harness.clipboard.outcome = "copied";
    harness.server.token = null;
    await harness.controller.copy("token");
    expect(harness.state().copyFailure).toBe("tokenUnavailable");
    expect(harness.clipboard.text).toBeNull();
  });

  it("report a token that changed during the copy", async () => {
    const harness = createHarness(on(1));
    harness.copyWhenReady.mockImplementation(async (text) => {
      await text;
      harness.server.token = "token-2";
      return "copied";
    });
    await harness.controller.copy("config");
    expect(harness.state()).toMatchObject({
      copied: null,
      copyFailure: "tokenChanged",
    });
  });

  it("do nothing while the server is off or an action runs", async () => {
    const off = createHarness(OFF);
    await off.controller.copy("token");
    expect(off.readToken).not.toHaveBeenCalled();

    const harness = createHarness(on(1));
    const rotation = harness.controller.rotateToken();
    await harness.controller.copy("token");
    expect(harness.readToken).not.toHaveBeenCalled();
    await rotation;
  });

  it("lock the other copies and the AI tool until a slow write ends", async () => {
    for (const outcome of ["copied", "failed"] as const) {
      const harness = createHarness(on(1));
      const { client } = harness.state();
      const endWrite = delayWrite(harness);
      const pending = harness.controller.copy("config");
      await settle();
      harness.controller.setClient("vsCode");
      await harness.controller.copy("address");
      expect(harness.state()).toMatchObject({ isCopying: true, copied: null, client });
      expect(harness.clipboard.text).toBeNull();

      endWrite(outcome);
      await pending;
      // The confirmation belongs to the tool that the window still shows.
      expect(harness.state()).toMatchObject({
        isCopying: false,
        client,
        copied: outcome === "copied" ? "config" : null,
        copyFailure: outcome === "copied" ? null : "clipboard",
      });
      harness.controller.setClient("vsCode");
      expect(harness.state()).toMatchObject({
        client: "vsCode",
        copied: null,
        copyFailure: null,
      });
    }
  });

  it("let the server stop during a write that does not end, and unlock at the stop", async () => {
    const harness = createHarness(on(1));
    const stop = harness.controller.start();
    const endWrite = delayWrite(harness);
    const pending = harness.controller.copy("config");
    await settle();
    await harness.controller.setEnabled(false);
    expect(harness.monitor.store.getState().status?.running).toBe(false);
    expect(harness.state().isCopying).toBe(false);

    await harness.controller.setEnabled(true);
    await harness.controller.copy("token");
    expect(harness.state().copied).toBe("token");
    // The old copy says nothing beside the new server, and it does not unlock a newer copy.
    const endNewWrite = delayWrite(harness);
    const newer = harness.controller.copy("config");
    endWrite("copied");
    await pending;
    expect(harness.state()).toMatchObject({
      isCopying: true,
      copied: null,
      copyFailure: null,
    });
    endNewWrite("copied");
    await newer;
    expect(harness.state()).toMatchObject({ isCopying: false, copied: "config" });
    stop();
  });

  it("do not confirm a token that Regenerate replaces during a slow write", async () => {
    const harness = createHarness(on(1));
    const endWrite = delayWrite(harness);
    const pending = harness.controller.copy("token");
    await settle();
    let answer: (status: McpStatus) => void = () => {};
    harness.rotateToken.mockImplementationOnce(
      () =>
        new Promise<McpStatus | null>((resolve) => {
          answer = resolve;
        }),
    );
    const rotation = harness.controller.rotateToken();
    expect(harness.rotateToken).toHaveBeenCalledTimes(1);
    // Rust still gives the old token at the end of the write.
    endWrite("copied");
    await pending;
    answer(on(2));
    await rotation;
    expect(harness.state()).toMatchObject({
      action: null,
      isCopying: false,
      copied: null,
      copyFailure: "tokenChanged",
    });
  });

  it("do not confirm an old token whose last read ends after Regenerate", async () => {
    const harness = createHarness(on(1));
    let answer: (token: string) => void = () => {};
    harness.readToken
      .mockImplementationOnce(() => Promise.resolve("token-1"))
      .mockImplementationOnce(
        () =>
          new Promise<string | null>((resolve) => {
            answer = resolve;
          }),
      );
    const pending = harness.controller.copy("config");
    await settle();
    expect(harness.readToken).toHaveBeenCalledTimes(2);
    expect(harness.clipboard.text).toContain("token-1");

    await harness.controller.rotateToken();
    expect(harness.state().action).toBeNull();
    // Rust read this token before the change.
    answer("token-1");
    await pending;
    expect(harness.state()).toMatchObject({
      isCopying: false,
      copied: null,
      copyFailure: "tokenChanged",
    });
  });

  it("write no old token when the web view refuses the write after a change", async () => {
    const harness = createHarness(on(1));
    const stop = harness.controller.start();
    const refuseConfig = delayRefusal(harness);
    const config = harness.controller.copy("config");
    await settle();
    await harness.controller.rotateToken();
    refuseConfig();
    await config;
    expect(harness.clipboard.text).toBeNull();
    expect(harness.state()).toMatchObject({
      copied: null,
      copyFailure: "serverChanged",
    });

    const refuseToken = delayRefusal(harness);
    const older = harness.controller.copy("token");
    await settle();
    await harness.controller.setEnabled(false);
    harness.server.token = "token-3";
    await harness.controller.setEnabled(true);
    await harness.controller.copy("token");
    refuseToken();
    await older;
    expect(harness.clipboard.text).toBe("token-3");
    expect(harness.state()).toMatchObject({ copied: "token", copyFailure: null });
    stop();
  });

  it("wait while the server changes without an action of this window", async () => {
    const harness = createHarness({ ...on(1), busy: true });
    const { client } = harness.state();
    await harness.controller.copy("token");
    harness.controller.setClient("vsCode");
    expect(harness.readToken).not.toHaveBeenCalled();
    expect(harness.state()).toMatchObject({ isCopying: false, client });

    harness.monitor.adopt(on(2));
    harness.controller.setClient("vsCode");
    expect(harness.state().client).toBe("vsCode");
  });

  it("leave no result when the server stops", async () => {
    const harness = createHarness(on(1));
    const stop = harness.controller.start();
    await harness.controller.copy("token");
    expect(harness.state().copied).toBe("token");
    harness.monitor.adopt({ ...OFF, revision: 9, error: "stopped" });
    expect(harness.state().copied).toBeNull();
    stop();
  });
});
