import { describe, expect, it } from "vitest";
import { MCP_CLIENT_IDS } from "@/features/mcp/clientConfig";
import { MCP_PAIRING_OFF, type McpPairingState } from "@/features/mcp/pairingMonitor";
import type { McpStatusView } from "@/features/mcp/statusMonitor";
import { MCP_ERROR_CODES, type McpErrorCode } from "@/features/mcp/types";
import { createI18nInstance } from "@/i18n";
import {
  INITIAL_AI_WINDOW_STATE,
  type AiAction,
  type AiCopyFailure,
} from "./aiWindowController";
import {
  formatCodeTime,
  isCloseKey,
  presentAiProblem,
  presentAiStatus,
  presentClientLocation,
  presentCodeLine,
  presentDisconnectProblem,
  presentSetupProblem,
  type AiMessage,
  type CloseKeyEvent,
} from "./aiWindowPresenter";

const LOADING: McpStatusView = { phase: "loading", status: null };
const UNREADABLE: McpStatusView = { phase: "unreadable", status: null };
const off = (error: McpErrorCode | null = null, busy = false): McpStatusView => ({
  phase: "ready",
  status: { revision: 1, running: false, url: null, busy, error },
});
const on = (busy = false): McpStatusView => ({
  phase: "ready",
  status: {
    revision: 1,
    running: true,
    url: "http://127.0.0.1:49152/mcp",
    busy,
    error: null,
  },
});
const failed = (failedAction: AiAction) => ({
  ...INITIAL_AI_WINDOW_STATE,
  failedAction,
});
const copyFailed = (copyFailure: AiCopyFailure) => ({
  ...INITIAL_AI_WINDOW_STATE,
  copyFailure,
});

describe("presentAiStatus", () => {
  it("names each state of the server", () => {
    expect(presentAiStatus(LOADING, null)).toEqual({
      key: "aiWindow.status.loading",
      tone: "off",
    });
    expect(presentAiStatus(UNREADABLE, null).tone).toBe("error");
    expect(presentAiStatus(off(), null)).toEqual({
      key: "aiWindow.status.off",
      tone: "off",
    });
    expect(presentAiStatus(off("stopped"), null)).toEqual({
      key: "aiWindow.status.off",
      tone: "error",
    });
    expect(presentAiStatus(on(), null)).toEqual({
      key: "aiWindow.status.on",
      tone: "on",
    });
  });

  it("names a change that another page started, with a server that is on or off", () => {
    for (const view of [on(true), off(null, true), off("startFailed", true)]) {
      expect(presentAiStatus(view, null)).toEqual({
        key: "aiWindow.status.busy",
        tone: "busy",
      });
    }
  });

  it("names the start and the stop while they run, and not a new token", () => {
    expect(presentAiStatus(off("startFailed"), "enabling").key).toBe(
      "aiWindow.status.starting",
    );
    expect(presentAiStatus(on(), "disabling").key).toBe("aiWindow.status.stopping");
    expect(presentAiStatus(on(), "rotating").key).toBe("aiWindow.status.on");
  });

  it("confirms a new token only for a server that runs and does not change", () => {
    expect(presentAiStatus(on(), null, true)).toEqual({
      key: "aiWindow.status.regenerated",
      tone: "on",
    });
    expect(presentAiStatus(on(true), null, true).key).toBe("aiWindow.status.busy");
    expect(presentAiStatus(on(), "disabling", true).key).toBe(
      "aiWindow.status.stopping",
    );
    expect(presentAiStatus(off("stopped"), null, true).key).toBe("aiWindow.status.off");
  });
});

describe("presentAiProblem", () => {
  it("shows nothing without a problem, during an action, and without a status", () => {
    expect(presentAiProblem(off(), INITIAL_AI_WINDOW_STATE)).toBeNull();
    expect(presentAiProblem(on(), INITIAL_AI_WINDOW_STATE)).toBeNull();
    expect(
      presentAiProblem(off("startFailed"), {
        ...INITIAL_AI_WINDOW_STATE,
        action: "enabling",
      }),
    ).toBeNull();
    // Another page started the server again, and Rust still has the error of the last start.
    expect(
      presentAiProblem(off("startFailed", true), INITIAL_AI_WINDOW_STATE),
    ).toBeNull();
    expect(presentAiProblem(UNREADABLE, failed("enabling"))).toBeNull();
  });

  it("shows the cause of Rust before the action that failed", () => {
    expect(presentAiProblem(off("startFailed"), failed("enabling"))).toEqual({
      key: "aiWindow.error.startFailed",
    });
    expect(presentAiProblem(off("projectUnavailable"), failed("enabling"))).toEqual({
      key: "aiWindow.error.projectUnavailable",
    });
    expect(presentAiProblem(off(), failed("enabling"))?.key).toBe(
      "aiWindow.failure.enable",
    );
  });

  it("drops a message that the state of the server contradicts", () => {
    expect(presentAiProblem(on(), failed("enabling"))).toBeNull();
    expect(presentAiProblem(off(), failed("disabling"))).toBeNull();
    expect(presentAiProblem(off(), failed("rotating"))).toBeNull();
    expect(presentAiProblem(off(), copyFailed("clipboard"))).toBeNull();
  });

  it("does not ask for another try when no client can pair", () => {
    const state = copyFailed("codeUnavailable");
    expect(presentAiProblem(on(), state)?.key).toBe(
      "aiWindow.copyFailure.codeUnavailable",
    );
    expect(presentAiProblem(on(), state, "unavailable")).toBeNull();
    const other = copyFailed("clipboard");
    expect(presentAiProblem(on(), other, "unavailable")).not.toBeNull();
  });
});

describe("the line of the pairing code", () => {
  const READY: McpPairingState = {
    ...MCP_PAIRING_OFF,
    phase: "ready",
    code: "QC-K7MX-8256-3941",
    remainingMs: 64_200,
  };

  it("counts a started second", () => {
    for (const [remainingMs, text] of [
      [120_000, "2:00"],
      [119_999, "2:00"],
      [64_200, "1:05"],
      [9_000, "0:09"],
      [1, "0:01"],
    ] as const) {
      expect(formatCodeTime(remainingMs)).toBe(text);
    }
  });

  it("tells a code, its end and the wait for one apart", () => {
    expect(presentCodeLine(READY)).toEqual({
      key: "aiWindow.pairing.expires",
      values: { time: "1:05" },
    });
    const ended = { ...READY, code: null, remainingMs: 0 };
    expect(presentCodeLine(ended).key).toBe("aiWindow.pairing.ended");
    for (const waiting of [
      { ...ended, isRefreshing: true },
      { ...ended, phase: "loading" },
      MCP_PAIRING_OFF,
    ] as const) {
      expect(presentCodeLine(waiting).key).toBe("aiWindow.pairing.loading");
    }
  });
});

describe("the messages of the AI window", () => {
  it("exist in both languages and fill their values", async () => {
    const messages: (AiMessage | null)[] = [
      ...MCP_ERROR_CODES.map((error) =>
        presentAiProblem(off(error), INITIAL_AI_WINDOW_STATE),
      ),
      presentAiProblem(off(), failed("enabling")),
      presentAiProblem(on(), failed("disabling")),
      presentAiProblem(on(), failed("rotating")),
      presentAiProblem(on(), copyFailed("clipboard")),
      presentAiProblem(on(), copyFailed("tokenUnavailable")),
      presentAiProblem(on(), copyFailed("serverChanged")),
      presentAiProblem(on(), copyFailed("tokenChanged")),
      presentAiProblem(on(), copyFailed("codeUnavailable")),
      presentAiProblem(on(), copyFailed("codeChanged")),
      presentDisconnectProblem("00112233445566778899aabbccddeeff"),
      presentSetupProblem({ setupFailure: "setupUnavailable" }),
      ...MCP_CLIENT_IDS.map(presentClientLocation),
      ...[LOADING, UNREADABLE, off(), on(), on(true)].map((view) =>
        presentAiStatus(view, null),
      ),
      presentAiStatus(on(), null, true),
    ];
    for (const language of ["en", "zh-CN"] as const) {
      const instance = await createI18nInstance({
        initialPreference: language,
        systemLanguages: [],
      });
      const translate = instance.t as (
        key: string,
        options?: Record<string, string>,
      ) => string;
      for (const message of messages) {
        expect(message).not.toBeNull();
        const text = translate(message!.key, message!.values);
        expect(text).not.toBe(message!.key);
        expect(text).not.toContain("{{");
      }
      expect(translate("aiWindow.location.file", { file: "~/.claude.json" })).toContain(
        "~/.claude.json",
      );
    }
  });
});

describe("isCloseKey", () => {
  const press = (change: Partial<CloseKeyEvent> = {}): CloseKeyEvent => ({
    key: "Escape",
    defaultPrevented: false,
    repeat: false,
    isComposing: false,
    ctrlKey: false,
    altKey: false,
    metaKey: false,
    shiftKey: false,
    ...change,
  });

  it("is a plain Escape that no menu took", () => {
    expect(isCloseKey(press())).toBe(true);
    for (const change of [
      { key: "Enter" },
      { defaultPrevented: true },
      { repeat: true },
      { isComposing: true },
      { ctrlKey: true },
      { altKey: true },
      { metaKey: true },
      { shiftKey: true },
    ]) {
      expect(isCloseKey(press(change))).toBe(false);
    }
  });
});
