/**
 * Answers the reads of the MCP server in the main window.
 *
 * Rust sends `mcp:read` with the ID of a read and nothing more, because a listener of any window can
 * hear it (ADR 038). The main window takes the request with `take_mcp_read`, and answers it with
 * `answer_mcp_read` and the same ID. Rust gives a request one time, and gives null when the read does
 * not wait any more.
 *
 * The first request is `current_project`: a start of the server asks for the project that it gives
 * access to. `resolve_media` asks for the source file of a clip, for the media decoder of Rust, and only
 * its answer has a path. No client can send these two. The other requests are the reads and the actions of
 * the clients.
 *
 * An action has a route of its own (`action.ts`), and the shell gives the function that does it. After the
 * take, the tests of the project, of the revision and of the time and the call of that function run with no
 * wait between them. So nothing can change the project after the tests, and a request acts one time at
 * most. The action stays done when the client does not wait for its answer any more.
 *
 * One reader answers all requests until the release, because a new reader gives the open project a new
 * identifier. A new token therefore keeps the access to the project. Nothing follows the stores before
 * the first start of the server.
 */

import {
  BACKEND_COMMANDS,
  BACKEND_EVENTS,
  invokeCommand,
  listenWindowEvent,
  startEventListener,
  type EventSubscribe,
  type InvokeFn,
} from "@/lib/ipc";
import {
  isMcpActionTool,
  parseMcpActionRequest,
  type McpActionOutcome,
  type McpActionResult,
  type McpActionRunner,
} from "./action";
import { RESOLVE_MEDIA, type McpResolvedMedia } from "./mediaSource";
import { createMcpProjectReader, type McpProjectReader } from "./reader";
import { parseMcpReadRequest, parseResolveMediaRequest } from "./request";
import type { McpProjectVersion, McpReadResult, McpReadValue } from "./types";

type BridgeResult =
  McpReadResult<McpReadValue | McpProjectVersion | McpResolvedMedia> | McpActionResult;

/** The form of an ID of Rust: 16 random bytes. */
const READ_ID = /^[0-9a-f]{32}$/;

/** The ID of a payload, or null when the payload is not an ID alone. */
function readIdOf(payload: unknown): string | null {
  if (
    typeof payload !== "object" ||
    payload === null ||
    Object.keys(payload).length !== 1
  ) {
    return null;
  }
  const { id } = payload as Readonly<Record<string, unknown>>;
  return typeof id === "string" && READ_ID.test(id) ? id : null;
}

function toolOf(request: unknown): unknown {
  return typeof request === "object" && request !== null
    ? (request as Readonly<Record<string, unknown>>).tool
    : undefined;
}

function isCurrentProjectRequest(request: unknown): boolean {
  return (
    toolOf(request) === "current_project" && Object.keys(request as object).length === 1
  );
}

/** What the bridge calls. A test passes fakes. */
export interface McpReadBridgeOptions {
  /** Subscribes to `mcp:read`. */
  readonly subscribe?: EventSubscribe;
  readonly createReader?: () => McpProjectReader;
  readonly invoke?: InvokeFn;
  /** Does the actions of the clients. Without it, no action is available. */
  readonly act?: McpActionRunner;
  /** The Unix time in milliseconds, the clock of `expiresAtMs`. Defaults to `Date.now`. */
  readonly now?: () => number;
}

/**
 * Starts to answer the reads, and returns the function that stops it. After the release, no request
 * gets an answer. A failure writes nothing to the console and gives no text of its own to Rust.
 */
export function startMcpReadBridge({
  subscribe = (handler) => listenWindowEvent<unknown>(BACKEND_EVENTS.MCP_READ, handler),
  createReader = () => createMcpProjectReader(),
  invoke,
  act = () => ({ ok: false, error: "actionUnavailable" }),
  now = () => Date.now(),
}: McpReadBridgeOptions = {}): () => void {
  let reader: McpProjectReader | null = null;
  let released = false;

  /** The request of the read `id`, or null when Rust has none for it or could not give it. */
  const take = async (id: string): Promise<unknown> => {
    try {
      return await invokeCommand<unknown>(
        BACKEND_COMMANDS.TAKE_MCP_READ,
        { id },
        invoke,
      );
    } catch {
      return null;
    }
  };

  /** Tests the request of an action and does the action, in one synchronous step. */
  const actionResultOf = (request: unknown): McpActionResult => {
    const parsed = parseMcpActionRequest(request);
    if (parsed === null) {
      return { ok: false, error: "invalidRequest" };
    }
    const { projectId, revision, owner, expiresAtMs, action } = parsed;
    // With no reader, the access is from before a reload of the page, as for a read.
    if (reader === null || !reader.isCurrent({ projectId, revision })) {
      return { ok: false, error: "staleProject" };
    }
    if (now() >= expiresAtMs) {
      return { ok: false, error: "timeout" };
    }
    let outcome: McpActionOutcome;
    try {
      outcome = act(action, owner);
    } catch {
      return { ok: false, error: "actionUnavailable" };
    }
    if (!outcome.ok) {
      return { ok: false, error: outcome.error };
    }
    const { changed, segmentId } = outcome;
    // Only an edit makes a new revision, which the client needs for its next request.
    const isEdit = action.tool === "edit_segment";
    return {
      ok: true,
      value: {
        ...(isEdit ? reader.current() : { projectId, revision }),
        accepted: true,
        ...(isEdit && changed !== undefined ? { changed } : {}),
        ...(segmentId === undefined ? {} : { segmentId }),
      },
    };
  };

  const resultOf = (request: unknown): BridgeResult => {
    if (isCurrentProjectRequest(request)) {
      reader ??= createReader();
      return { ok: true, value: reader.current() };
    }
    if (isMcpActionTool(toolOf(request))) {
      return actionResultOf(request);
    }
    const isMedia = toolOf(request) === RESOLVE_MEDIA;
    if (reader !== null) {
      return isMedia ? reader.resolveMedia(request) : reader.read(request);
    }
    // The server got its access from this page before a reload, so that project is gone.
    const parsed = isMedia
      ? parseResolveMediaRequest(request)
      : parseMcpReadRequest(request);
    return { ok: false, error: parsed === null ? "invalidRequest" : "staleProject" };
  };

  const answer = async (id: string): Promise<void> => {
    const request = await take(id);
    // A release during the take must not start a reader that nothing ends.
    if (released || request === null) {
      return;
    }
    let result: BridgeResult;
    try {
      result = resultOf(request);
    } catch {
      // The client hears that QuipClip cannot read the project now.
      result = { ok: false, error: "readerDisposed" };
    }
    try {
      await invokeCommand<unknown>(
        BACKEND_COMMANDS.ANSWER_MCP_READ,
        { id, result },
        invoke,
      );
    } catch {
      // Rust ends a request with no answer after a time limit.
    }
  };

  const release = startEventListener(subscribe, (payload) => {
    const id = readIdOf(payload);
    if (id !== null) {
      void answer(id);
    }
  });

  return () => {
    released = true;
    release();
    reader?.dispose();
    reader = null;
  };
}
