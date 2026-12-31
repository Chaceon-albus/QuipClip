/** The test of a request at the boundary: an unknown value becomes a typed request, or null. */

import { RESOLVE_MEDIA, type ResolveMediaRequest } from "./mediaSource";
import {
  MCP_DEFAULT_WAVEFORM_BUCKETS,
  MCP_MAX_PAGE_ITEMS,
  MCP_MAX_QUERY_TEXT,
  MCP_MAX_WAVEFORM_BUCKETS,
  MCP_READ_TOOLS,
  type McpReadRequest,
  type McpReadTool,
} from "./types";

const MAX_ID_TEXT = 200;

const FIELDS: Readonly<Record<McpReadTool, readonly string[]>> = {
  get_project: ["offset", "limit", "projectId", "revision"],
  read_transcript: ["projectId", "revision", "clipId", "offset", "limit", "query"],
  get_waveform: ["projectId", "revision", "clipId", "startMs", "durationMs", "buckets"],
};

/** True for a field that the caller left out. A Rust `None` arrives as null. */
function isAbsent(value: unknown): value is null | undefined {
  return value === undefined || value === null;
}

function isWholeNumber(value: unknown, min: number): value is number {
  return typeof value === "number" && Number.isSafeInteger(value) && value >= min;
}

function isId(value: unknown): value is string {
  return typeof value === "string" && value.length > 0 && value.length <= MAX_ID_TEXT;
}

/** True when `text` has no more than `max` Unicode code points. */
function hasAtMostCodePoints(text: string, max: number): boolean {
  // A code point has one or two UTF-16 units, so the length alone decides for a short text and for a
  // very long one. The iteration of a string goes by code points.
  return text.length <= max || (text.length <= max * 2 && [...text].length <= max);
}

/** The page of a request, with a `limit` that is not above the maximum, or null. */
function pageOfRequest(
  record: Readonly<Record<string, unknown>>,
): { offset: number; limit: number } | null {
  const offset = isAbsent(record.offset) ? 0 : record.offset;
  const limit = isAbsent(record.limit) ? MCP_MAX_PAGE_ITEMS : record.limit;
  return isWholeNumber(offset, 0) && isWholeNumber(limit, 1)
    ? { offset, limit: Math.min(limit, MCP_MAX_PAGE_ITEMS) }
    : null;
}

/**
 * Reads the private request `resolve_media`. It has no optional field. Null for a missing field, an
 * unknown field and a value of the wrong type.
 */
export function parseResolveMediaRequest(value: unknown): ResolveMediaRequest | null {
  if (typeof value !== "object" || value === null || Object.keys(value).length !== 4) {
    return null;
  }
  const { tool, projectId, revision, clipId } = value as Readonly<
    Record<string, unknown>
  >;
  return tool === RESOLVE_MEDIA &&
    isId(projectId) &&
    isWholeNumber(revision, 0) &&
    isId(clipId)
    ? { tool, projectId, revision, clipId }
    : null;
}

/**
 * Reads a flat request. An optional field can be absent or null. Null for an unknown tool, an unknown
 * field, and a value of the wrong type or outside its range. A `limit` and a `buckets` above the maximum
 * count as the maximum. A blank query is no query.
 */
export function parseMcpReadRequest(value: unknown): McpReadRequest | null {
  if (typeof value !== "object" || value === null || Array.isArray(value)) {
    return null;
  }
  const record = value as Readonly<Record<string, unknown>>;
  const tool = MCP_READ_TOOLS.find((name) => name === record.tool);
  if (
    tool === undefined ||
    Object.keys(record).some((key) => key !== "tool" && !FIELDS[tool].includes(key))
  ) {
    return null;
  }

  if (tool === "get_project") {
    const page = pageOfRequest(record);
    const projectId = record.projectId ?? null;
    const revision = record.revision ?? null;
    return page !== null &&
      (projectId === null || isId(projectId)) &&
      (revision === null || isWholeNumber(revision, 0))
      ? { tool, ...page, projectId, revision }
      : null;
  }

  const { projectId, revision, clipId } = record;
  if (!isId(projectId) || !isWholeNumber(revision, 0) || !isId(clipId)) {
    return null;
  }

  if (tool === "read_transcript") {
    const page = pageOfRequest(record);
    const query = record.query ?? "";
    return page !== null &&
      typeof query === "string" &&
      hasAtMostCodePoints(query, MCP_MAX_QUERY_TEXT)
      ? { tool, projectId, revision, clipId, ...page, query: query.trim() || null }
      : null;
  }

  const { startMs, durationMs } = record;
  const buckets = isAbsent(record.buckets)
    ? MCP_DEFAULT_WAVEFORM_BUCKETS
    : record.buckets;
  return isWholeNumber(startMs, 0) &&
    isWholeNumber(durationMs, 1) &&
    Number.isSafeInteger(startMs + durationMs) &&
    isWholeNumber(buckets, 1)
    ? {
        tool,
        projectId,
        revision,
        clipId,
        startMs,
        durationMs,
        buckets: Math.min(buckets, MCP_MAX_WAVEFORM_BUCKETS),
      }
    : null;
}
