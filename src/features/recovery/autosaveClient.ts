/**
 * Typed IPC clients of the autosave commands (ADR 089).
 *
 * Each command answers each failure in its answer, with the facts that the page needs. So these
 * clients do not throw: a rejection of the command, or an answer of the wrong shape, gives a
 * `failed` answer with no owner, no entry, `notKnown` for a change, and the error code
 * `unknown`. The token comes from `start_recovery` (`client.ts`), which the autosave keeps from
 * ADR 073.
 */

import { BACKEND_COMMANDS, invokeCommand, type InvokeFn } from "@/lib/ipc";
import type { PersistedSource, Project } from "@/types/project";
import type {
  AutosaveChangeResult,
  AutosaveFindResult,
  AutosaveListResult,
  AutosaveMatchResult,
  AutosaveMatchSource,
  AutosaveReadResult,
  AutosaveWork,
} from "./autosaveTypes";
import {
  normalizeAutosaveCommandError,
  validateAutosaveChangeResult,
  validateAutosaveFindResult,
  validateAutosaveListResult,
  validateAutosaveMatchResult,
  validateAutosaveReadResult,
} from "./autosaveValidation";

/** Options of the autosave clients. */
export interface AutosaveClientOptions {
  /** Optional custom invoke function, for dependency injection in tests. */
  invoke?: InvokeFn;
}

/** A copy of `project` whose sources have no `relPath`: an entry has none (ADR 089). */
function withoutRelPaths(project: Project): Project {
  return {
    ...project,
    sources: project.sources.map((source): PersistedSource => {
      const { relPath: _relPath, ...rest } = source;
      return rest;
    }),
  };
}

/** The answer of a change command that did not come back in its shape. */
function failedChange(error: unknown): AutosaveChangeResult {
  return {
    owner: false,
    status: "failed",
    current: "notKnown",
    error: normalizeAutosaveCommandError(error),
  };
}

/** The answer of a command with entries that did not come back in its shape. */
function failedEntries(error: unknown) {
  return {
    owner: false,
    status: "failed" as const,
    entries: [],
    error: normalizeAutosaveCommandError(error),
  };
}

/**
 * Invokes `list_autosaves` with arguments `{ token }`. The backend removes the temporary files of
 * a write and the entries that are not valid, and lists the valid entries, the newest first.
 */
export async function listAutosaves(
  token: string,
  options: AutosaveClientOptions = {},
): Promise<AutosaveListResult> {
  const invoke = options.invoke ?? invokeCommand;
  try {
    const rawResult = await invoke<unknown>(BACKEND_COMMANDS.LIST_AUTOSAVES, { token });
    return validateAutosaveListResult(rawResult);
  } catch (error) {
    return { ...failedEntries(error), complete: false };
  }
}

/**
 * Invokes `write_autosave` with arguments `{ token, id, keep, work }`. `work` is `{ file,
 * fileRevision, proposedPath, saved, project }`, with exactly those keys, and its document has no
 * `relPath`. `keep` is the number to keep, an integer from 1 to 100.
 */
export async function writeAutosave(
  token: string,
  id: string,
  keep: number,
  work: AutosaveWork,
  options: AutosaveClientOptions = {},
): Promise<AutosaveChangeResult> {
  const invoke = options.invoke ?? invokeCommand;
  try {
    const rawResult = await invoke<unknown>(BACKEND_COMMANDS.WRITE_AUTOSAVE, {
      token,
      id,
      keep,
      work: {
        file: work.file,
        fileRevision: work.fileRevision,
        proposedPath: work.proposedPath,
        saved: work.saved,
        project: withoutRelPaths(work.project),
      },
    });
    return validateAutosaveChangeResult(rawResult, "write");
  } catch (error) {
    return failedChange(error);
  }
}

/**
 * Invokes `remove_autosave` with arguments `{ token, id }`. An entry that is already gone is a
 * success.
 */
export async function removeAutosave(
  token: string,
  id: string,
  options: AutosaveClientOptions = {},
): Promise<AutosaveChangeResult> {
  const invoke = options.invoke ?? invokeCommand;
  try {
    const rawResult = await invoke<unknown>(BACKEND_COMMANDS.REMOVE_AUTOSAVE, {
      token,
      id,
    });
    return validateAutosaveChangeResult(rawResult, "remove");
  } catch (error) {
    return failedChange(error);
  }
}

/**
 * Invokes `read_autosave` with arguments `{ token, id }`. The answer has the summary of the entry,
 * its document, and one candidate path for each source.
 */
export async function readAutosave(
  token: string,
  id: string,
  options: AutosaveClientOptions = {},
): Promise<AutosaveReadResult> {
  const invoke = options.invoke ?? invokeCommand;
  try {
    const rawResult = await invoke<unknown>(BACKEND_COMMANDS.READ_AUTOSAVE, {
      token,
      id,
    });
    return validateAutosaveReadResult(rawResult, id);
  } catch (error) {
    return {
      owner: false,
      status: "failed",
      error: normalizeAutosaveCommandError(error),
    };
  }
}

/**
 * Invokes `match_source_autosaves` with arguments `{ token, sources }`. Each source is `{ path,
 * size, mtime }`, with `fingerprint` only when the import kept one.
 */
export async function matchSourceAutosaves(
  token: string,
  sources: readonly AutosaveMatchSource[],
  options: AutosaveClientOptions = {},
): Promise<AutosaveMatchResult> {
  const invoke = options.invoke ?? invokeCommand;
  try {
    const rawResult = await invoke<unknown>(BACKEND_COMMANDS.MATCH_SOURCE_AUTOSAVES, {
      token,
      sources: sources.map((source) => {
        const copy: AutosaveMatchSource = {
          path: source.path,
          size: source.size,
          mtime: source.mtime,
        };
        if (source.fingerprint !== undefined) {
          copy.fingerprint = {
            start: source.fingerprint.start,
            fnv1a64: source.fingerprint.fnv1a64,
          };
        }
        return copy;
      }),
    });
    return validateAutosaveMatchResult(
      rawResult,
      sources.map((source) => source.path),
    );
  } catch (error) {
    return failedEntries(error);
  }
}

/**
 * Invokes `find_project_autosave` with arguments `{ token, file }`. `file` is the canonical path
 * that `load_project` answered.
 */
export async function findProjectAutosave(
  token: string,
  file: string,
  options: AutosaveClientOptions = {},
): Promise<AutosaveFindResult> {
  const invoke = options.invoke ?? invokeCommand;
  try {
    const rawResult = await invoke<unknown>(BACKEND_COMMANDS.FIND_PROJECT_AUTOSAVE, {
      token,
      file,
    });
    return validateAutosaveFindResult(rawResult, file);
  } catch (error) {
    return failedEntries(error);
  }
}
