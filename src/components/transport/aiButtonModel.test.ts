import { expect, it } from "vitest";
import type { McpStatusView } from "@/features/mcp/statusMonitor";
import type { McpErrorCode } from "@/features/mcp/types";
import { en, zhCN } from "@/i18n";
import { AI_STATE_KEYS, aiIndicatorOf } from "./aiButtonModel";

const ready = (
  running: boolean,
  busy: boolean,
  error: McpErrorCode | null = null,
): McpStatusView => ({
  phase: "ready",
  status: {
    revision: 1,
    running,
    url: running ? "http://127.0.0.1:49152/mcp" : null,
    busy,
    error,
  },
});

it("shows a dot for a server that runs, that changes, and that failed", () => {
  expect(aiIndicatorOf(ready(false, false))).toBe("off");
  expect(aiIndicatorOf(ready(true, false))).toBe("running");
  expect(aiIndicatorOf(ready(false, false, "stopped"))).toBe("error");
  // A change of the token, a start, and a start after one that failed.
  expect(aiIndicatorOf(ready(true, true))).toBe("busy");
  expect(aiIndicatorOf(ready(false, true))).toBe("busy");
  expect(aiIndicatorOf(ready(false, true, "startFailed"))).toBe("busy");
});

it("shows no dot without a status", () => {
  expect(aiIndicatorOf({ phase: "loading", status: null })).toBe("off");
  expect(aiIndicatorOf({ phase: "unreadable", status: null })).toBe("off");
});

it("has a different text for each state in both languages", () => {
  for (const catalog of [en, zhCN]) {
    const states = catalog.transport.state;
    const texts = [states.aiOff, states.aiRunning, states.aiBusy, states.aiError];
    expect(new Set(texts).size).toBe(Object.keys(AI_STATE_KEYS).length);
    // The button and the title of its window have the same name.
    expect(catalog.transport.action.ai).toBe(catalog.aiWindow.title);
  }
});
