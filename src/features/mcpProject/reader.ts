/**
 * The reader of the project for the MCP tools. It answers each request from the stores of the main
 * window, at once and with no change of them.
 */

import { resolveMedia, type McpResolvedMedia } from "./mediaSource";
import { parseMcpReadRequest, parseResolveMediaRequest } from "./request";
import { createProjectRevision } from "./revision";
import { readProject } from "./snapshot";
import { PAGE_STORES, type McpProjectStores } from "./stores";
import { readTranscript } from "./transcript";
import type { McpProjectVersion, McpReadResult } from "./types";
import { readWaveform } from "./waveform";

export interface McpProjectReader {
  /** Answers a request of any shape (`parseMcpReadRequest`). */
  readonly read: (request: unknown) => McpReadResult;
  /**
   * Answers the private request `resolve_media` (`parseResolveMediaRequest`). The value has the path of
   * a file, so it must only go to Rust. `read` refuses this request.
   */
  readonly resolveMedia: (request: unknown) => McpReadResult<McpResolvedMedia>;
  /** The project and its revision now. */
  readonly current: () => McpProjectVersion;
  /** True while the project and its revision are those of `version`. */
  readonly isCurrent: (version: McpProjectVersion) => boolean;
  /**
   * Runs `commit`, the step that opens a project for a client, and keeps the identifier of the project
   * through it (ADR 121). False, with no run of `commit`, when `version` is not current. `commit` must
   * make all its changes before it returns.
   */
  readonly keepProject: (version: McpProjectVersion, commit: () => void) => boolean;
  /** Stops to follow the stores. Each later read gives `readerDisposed`. */
  readonly dispose: () => void;
}

export interface McpProjectReaderDependencies {
  /** The stores to read. Defaults to those of the page. */
  readonly stores?: McpProjectStores;
  /** Makes the identifier of a project. Defaults to a random UUID. */
  readonly generateId?: () => string;
}

/**
 * Creates a reader. It follows the stores from this call, so one reader must live as long as the
 * revisions that it gives.
 */
export function createMcpProjectReader({
  stores = PAGE_STORES,
  generateId = () => crypto.randomUUID(),
}: McpProjectReaderDependencies = {}): McpProjectReader {
  const revision = createProjectRevision(stores, generateId);
  const mediaIds = new Map<string, string>();
  let disposed = false;

  const mediaIdOf = (sourceId: string): string => {
    const id = mediaIds.get(sourceId) ?? `media-${mediaIds.size + 1}`;
    mediaIds.set(sourceId, id);
    return id;
  };

  const isCurrent = ({ projectId, revision: expected }: McpProjectVersion): boolean => {
    const now = revision.current();
    return !disposed && now.projectId === projectId && now.revision === expected;
  };

  return {
    read: (value) => {
      if (disposed) {
        return { ok: false, error: "readerDisposed" };
      }
      const request = parseMcpReadRequest(value);
      if (request === null) {
        return { ok: false, error: "invalidRequest" };
      }
      const version = revision.current();
      if (
        (request.projectId !== null && request.projectId !== version.projectId) ||
        (request.revision !== null && request.revision !== version.revision)
      ) {
        return { ok: false, error: "staleProject" };
      }
      switch (request.tool) {
        case "get_project":
          return { ok: true, value: readProject(stores, version, request, mediaIdOf) };
        case "read_transcript":
          return readTranscript(stores, version, request);
        case "get_waveform":
          return readWaveform(stores, version, request);
      }
    },
    resolveMedia: (value) => {
      if (disposed) {
        return { ok: false, error: "readerDisposed" };
      }
      const request = parseResolveMediaRequest(value);
      if (request === null) {
        return { ok: false, error: "invalidRequest" };
      }
      const version = revision.current();
      return request.projectId === version.projectId &&
        request.revision === version.revision
        ? resolveMedia(stores, version, request)
        : { ok: false, error: "staleProject" };
    },
    current: revision.current,
    isCurrent,
    keepProject: (version, commit) => {
      if (!isCurrent(version)) {
        return false;
      }
      revision.keepProject(commit);
      return true;
    },
    dispose: () => {
      disposed = true;
      revision.dispose();
    },
  };
}
