/**
 * The requests and the results of the MCP tools that act on the editor, and the test of such a request
 * at the boundary.
 *
 * Rust makes the request after it checked the permission of the tool. It adds the two fields that no
 * client can send: `owner`, the opaque name of the access, and `expiresAtMs`, the time after which the
 * client does not wait any more. The bridge tests the project, the revision and the time, and then calls
 * the `McpActionRunner` of the main window one time.
 */

import { SEGMENT_NAME_MAX_LENGTH } from "@/features/timeline/segmentName";
import type { SegmentEdit } from "@/features/timeline/types";
import { isPtsString } from "@/lib/time";
import type { EditPoint } from "@/types/project";
import type { McpProjectVersion } from "./types";

/** The most segments of one reorder. */
export const MCP_MAX_REORDER_SEGMENTS = 250;

/** The limit of an identifier, as in the requests of the reads. */
const MAX_ID_TEXT = 200;

/**
 * The most UTF-16 units of a name in a request. A character has two at most. The timeline applies the
 * rule of a name (ADR 065).
 */
const MAX_NAME_TEXT = 2 * SEGMENT_NAME_MAX_LENGTH;

/** The form of an owner of Rust: 16 random bytes. */
const OWNER = /^[0-9a-f]{32}$/;

/** The fields of each tool, beside those that each request has. */
const TOOL_FIELDS = {
  control_playback: ["action", "clipId", "atMs"],
  select_segment: ["segmentId"],
  edit_segment: ["action", "segmentId", "start", "end", "name", "segmentIds"],
  open_export: ["scope"],
} as const;

const COMMON_FIELDS: readonly string[] = [
  "tool",
  "projectId",
  "revision",
  "owner",
  "expiresAtMs",
];

export type McpActionTool = keyof typeof TOOL_FIELDS;

export type McpPlaybackAction =
  | { readonly action: "play" | "pause" | "stepForward" | "stepBackward" }
  | {
      readonly action: "seek";
      readonly clipId: string;
      /** Milliseconds from the start PTS of the file, as the times of a cue. */
      readonly atMs: number;
    }
  | { readonly action: "selectClip"; readonly clipId: string };

export type McpAction =
  | { readonly tool: "control_playback"; readonly control: McpPlaybackAction }
  | { readonly tool: "select_segment"; readonly segmentId: string }
  | { readonly tool: "edit_segment"; readonly edit: SegmentEdit }
  | { readonly tool: "open_export"; readonly scope: "all" | "selected" };

export interface McpActionRequest extends McpProjectVersion {
  readonly owner: string;
  /** Unix time in milliseconds. */
  readonly expiresAtMs: number;
  readonly action: McpAction;
}

/**
 * The stable names of the refusals of an action.
 *
 * - `busy`: the user or another task holds the editor now, so the same request can succeed later.
 * - `actionUnavailable`: the editor cannot do the action in its present state.
 * - `timeout`: the time of the request was over before the action, so nothing ran.
 */
export type McpActionErrorCode =
  | "invalidRequest"
  | "staleProject"
  | "clipNotFound"
  | "readerDisposed"
  | "busy"
  | "invalidEdit"
  | "segmentNotFound"
  | "historyUnavailable"
  | "actionUnavailable"
  | "timeout"
  | "rangeOutOfBounds";

/** What the main window did. `changed` is only for an edit. */
export type McpActionOutcome =
  | { readonly ok: true; readonly changed?: boolean; readonly segmentId?: string }
  | { readonly ok: false; readonly error: McpActionErrorCode };

/**
 * Does one action at once, with no wait. An accepted action is a request to the editor: a seek has not
 * shown its frame yet, and an export has not started.
 */
export type McpActionRunner = (action: McpAction, owner: string) => McpActionOutcome;

/** The project and the revision after the action, and what it did. */
export interface McpActionValue extends McpProjectVersion {
  readonly accepted: true;
  readonly changed?: boolean;
  readonly segmentId?: string;
}

export type McpActionResult =
  | { readonly ok: true; readonly value: McpActionValue }
  | { readonly ok: false; readonly error: McpActionErrorCode };

type Fields = Readonly<Record<string, unknown>>;

function isRecord(value: unknown): value is Fields {
  return typeof value === "object" && value !== null && !Array.isArray(value);
}

function isId(value: unknown): value is string {
  return typeof value === "string" && value.length > 0 && value.length <= MAX_ID_TEXT;
}

function isWholeNumber(value: unknown): value is number {
  return typeof value === "number" && Number.isSafeInteger(value) && value >= 0;
}

/** True when `fields` has each field of `required`, and no other one that is not in `optional`. */
function hasOnly(
  fields: Fields,
  required: readonly string[],
  optional: readonly string[] = [],
): boolean {
  const names = Object.keys(fields);
  return (
    required.every((name) => names.includes(name)) &&
    names.every((name) => required.includes(name) || optional.includes(name))
  );
}

/** An edit point with an exact PTS in the time base of the source of its clip, or null. */
function parseEditPoint(value: unknown): EditPoint | null {
  if (!isRecord(value) || !hasOnly(value, ["clipId", "pts"])) {
    return null;
  }
  const { clipId, pts } = value;
  return isId(clipId) && isPtsString(pts) ? { clipId, pts } : null;
}

function isNameText(value: unknown): value is string {
  return typeof value === "string" && value.length <= MAX_NAME_TEXT;
}

function parseControl(fields: Fields): McpPlaybackAction | null {
  const { action, clipId, atMs } = fields;
  switch (action) {
    case "play":
    case "pause":
    case "stepForward":
    case "stepBackward":
      return hasOnly(fields, ["action"]) ? { action } : null;
    case "seek":
      return hasOnly(fields, ["action", "clipId", "atMs"]) &&
        isId(clipId) &&
        isWholeNumber(atMs)
        ? { action, clipId, atMs }
        : null;
    case "selectClip":
      return hasOnly(fields, ["action", "clipId"]) && isId(clipId)
        ? { action, clipId }
        : null;
    default:
      return null;
  }
}

function parseCreate(fields: Fields): SegmentEdit | null {
  const start = parseEditPoint(fields.start);
  const end = parseEditPoint(fields.end);
  const { name } = fields;
  if (
    !hasOnly(fields, ["action", "start", "end"], ["name"]) ||
    start === null ||
    end === null
  ) {
    return null;
  }
  if (name === undefined) {
    return { action: "create", start, end };
  }
  return isNameText(name) ? { action: "create", start, end, name } : null;
}

/** An empty name removes the name. An update with nothing to change is not valid. */
function parseUpdate(fields: Fields): SegmentEdit | null {
  const { segmentId, name } = fields;
  const start = fields.start === undefined ? undefined : parseEditPoint(fields.start);
  const end = fields.end === undefined ? undefined : parseEditPoint(fields.end);
  if (
    !hasOnly(fields, ["action", "segmentId"], ["start", "end", "name"]) ||
    !isId(segmentId) ||
    start === null ||
    end === null ||
    (name !== undefined && !isNameText(name)) ||
    (start === undefined && end === undefined && name === undefined)
  ) {
    return null;
  }
  return {
    action: "update",
    segmentId,
    ...(start === undefined ? {} : { start }),
    ...(end === undefined ? {} : { end }),
    ...(name === undefined ? {} : { name: name === "" ? null : name }),
  };
}

function parseReorder(fields: Fields): SegmentEdit | null {
  const segmentIds: readonly unknown[] = Array.isArray(fields.segmentIds)
    ? fields.segmentIds
    : [];
  return hasOnly(fields, ["action", "segmentIds"]) &&
    segmentIds.length >= 1 &&
    segmentIds.length <= MCP_MAX_REORDER_SEGMENTS &&
    segmentIds.every(isId) &&
    new Set(segmentIds).size === segmentIds.length
    ? { action: "reorder", segmentIds }
    : null;
}

function parseEdit(fields: Fields): SegmentEdit | null {
  const { action, segmentId } = fields;
  switch (action) {
    case "create":
      return parseCreate(fields);
    case "update":
      return parseUpdate(fields);
    case "delete":
      return hasOnly(fields, ["action", "segmentId"]) && isId(segmentId)
        ? { action, segmentId }
        : null;
    case "reorder":
      return parseReorder(fields);
    case "undo":
    case "redo":
      return hasOnly(fields, ["action"]) ? { action } : null;
    default:
      return null;
  }
}

function parseAction(tool: McpActionTool, fields: Fields): McpAction | null {
  switch (tool) {
    case "control_playback": {
      const control = parseControl(fields);
      return control === null ? null : { tool, control };
    }
    case "select_segment": {
      const { segmentId } = fields;
      return isId(segmentId) ? { tool, segmentId } : null;
    }
    case "edit_segment": {
      const edit = parseEdit(fields);
      return edit === null ? null : { tool, edit };
    }
    case "open_export": {
      const { scope } = fields;
      return scope === "all" || scope === "selected" ? { tool, scope } : null;
    }
  }
}

/** True for the name of a tool that acts on the editor. */
export function isMcpActionTool(value: unknown): value is McpActionTool {
  return typeof value === "string" && Object.keys(TOOL_FIELDS).includes(value);
}

/**
 * Reads the flat request of an action. A Rust `None` arrives as null, so a field that is null counts as
 * absent. Null for an unknown tool or action, a missing field, a field that the action does not have,
 * and a value of the wrong type or outside its limits.
 */
export function parseMcpActionRequest(value: unknown): McpActionRequest | null {
  if (!isRecord(value)) {
    return null;
  }
  const { tool, projectId, revision, owner, expiresAtMs } = value;
  if (!isMcpActionTool(tool)) {
    return null;
  }
  const known: readonly string[] = TOOL_FIELDS[tool];
  const own = Object.entries(value).filter(([name]) => !COMMON_FIELDS.includes(name));
  if (
    !isId(projectId) ||
    !isWholeNumber(revision) ||
    typeof owner !== "string" ||
    !OWNER.test(owner) ||
    !isWholeNumber(expiresAtMs) ||
    own.some(([name]) => !known.includes(name))
  ) {
    return null;
  }
  const action = parseAction(
    tool,
    Object.fromEntries(
      own.filter(([, field]) => field !== null && field !== undefined),
    ),
  );
  return action === null ? null : { projectId, revision, owner, expiresAtMs, action };
}
