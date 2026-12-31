import type { McpStatusView } from "@/features/mcp/statusMonitor";

/**
 * What the AI button shows about the local MCP server. `off` has no dot. `busy` is a start, a stop or
 * a change of the token in progress. It does not say that an AI tool uses the server.
 */
export type AiIndicator = "off" | "running" | "busy" | "error";

/**
 * The state of the button. A status that the window has not read, or could not read, shows as `off`:
 * the AI window says more when it opens.
 */
export function aiIndicatorOf({ status }: McpStatusView): AiIndicator {
  if (status === null) {
    return "off";
  }
  if (status.busy) {
    return "busy";
  }
  if (status.running) {
    return "running";
  }
  return status.error === null ? "off" : "error";
}

/** The second line of the tooltip for each state. */
export const AI_STATE_KEYS = {
  off: "transport.state.aiOff",
  running: "transport.state.aiRunning",
  busy: "transport.state.aiBusy",
  error: "transport.state.aiError",
} as const satisfies Record<AiIndicator, string>;
