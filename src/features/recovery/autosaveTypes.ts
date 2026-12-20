/**
 * Wire types of the autosave commands (ADR 089): `list_autosaves`, `write_autosave`,
 * `remove_autosave`, `read_autosave`, `match_source_autosaves` and `find_project_autosave`. The
 * Rust side is `src-tauri/src/recovery/autosave/mod.rs` and `src-tauri/src/commands/recovery.rs`.
 *
 * The commands keep the session, the token, the statuses and the file states of the recovery
 * commands of ADR 073 (`./types`). Their error codes are the codes of ADR 073 and three more, so
 * they have an error class of their own, and the page of ADR 073 keeps its codes unchanged.
 */

import type { ProjectCommandError } from "@/features/project/types";
import type { Project, SourceFingerprint } from "@/types/project";
import {
  BACKEND_RECOVERY_ERROR_CODES,
  type RecoveryFileState,
  type RecoveryStatus,
  type RecoveryStatusWithoutDocument,
} from "./types";

/**
 * Error codes of the Rust autosave commands. The Rust enum `RecoveryErrorCode` is shared with the
 * commands of ADR 073, so each of its codes is here, with the three codes of ADR 089.
 */
export const BACKEND_AUTOSAVE_ERROR_CODES = [
  ...BACKEND_RECOVERY_ERROR_CODES,
  // The identifier of an entry does not have the form of 16 lowercase hexadecimal digits.
  "invalidEntryId",
  // The entry does not exist.
  "entryNotFound",
  // The number to keep of `write_autosave` is not an integer from 1 to 100.
  "invalidKeepCount",
] as const;

export type BackendAutosaveErrorCode = (typeof BACKEND_AUTOSAVE_ERROR_CODES)[number];

/**
 * Every error code of an autosave command, with the fallback `unknown` for a rejection of the
 * command and for an answer of the wrong shape.
 */
export const AUTOSAVE_ERROR_CODES = [
  ...BACKEND_AUTOSAVE_ERROR_CODES,
  "unknown",
] as const;

export type AutosaveErrorCode = (typeof AUTOSAVE_ERROR_CODES)[number];

/** A failure of an autosave command, with a stable code and the untranslated facts. */
export class AutosaveCommandError extends Error {
  /** Stable semantic error code for localization and error classification. */
  readonly code: AutosaveErrorCode;
  /** Optional raw diagnostic text from the operating system. */
  readonly detail?: string;
  /**
   * The error of the document, with the codes of the project commands: for `documentRefused`,
   * and for an `invalidRecoveryFile` whose document is the cause.
   */
  readonly project?: ProjectCommandError;

  constructor(options: {
    code: AutosaveErrorCode;
    detail?: string;
    project?: ProjectCommandError;
  }) {
    super(options.detail ? `${options.code}: ${options.detail}` : options.code);
    this.name = "AutosaveCommandError";
    this.code = options.code;
    if (options.detail !== undefined) {
      this.detail = options.detail;
    }
    if (options.project !== undefined) {
      this.project = options.project;
    }
    Object.setPrototypeOf(this, new.target.prototype);
  }
}

/**
 * The answer of `write_autosave` and `remove_autosave` (`ChangeAnswer` in Rust). It has the two
 * facts of ADR 073 also when the command failed: whether the process is the owner, and what the
 * entry holds after the command.
 *
 * - `write_autosave`: `done` with `written`. A refused document leaves the entry as it was, and
 *   answers `refused` with `notKnown`.
 * - `remove_autosave`: `done` with `nothing`, also for an entry that is already gone.
 */
export type AutosaveChangeResult = {
  /** Whether the process is the owner of the recovery directory. */
  owner: boolean;
  status: RecoveryStatus;
  /** What the entry holds after the command. */
  current: RecoveryFileState;
  /** Present for `refused` and `failed`. */
  error?: AutosaveCommandError;
};

/** The summary of one entry (`EntrySummary` in Rust). */
export type AutosaveEntrySummary = {
  /** The identifier of the entry: 16 lowercase hexadecimal digits. */
  id: string;
  /** The time of the entry: the last write of its file, in milliseconds since the Unix epoch. */
  writtenAtMs: number;
  /** The canonical path of the project file of the work, or null when it had none. */
  file: string | null;
  /**
   * The revision of the project file `file` that the session last opened or saved: 64 lowercase
   * hexadecimal digits. Null exactly when `file` is null.
   */
  fileRevision: string | null;
  /** The proposed path of a project with no file (ADR 073), or null. */
  proposedPath: string | null;
  /** True when the project had the file `file` and was not modified (ADR 072). */
  saved: boolean;
  /** The number of segments of the document. */
  segmentCount: number;
  /** The `path` of each source of the document, in the order of the document. */
  sourcePaths: string[];
};

/** The answer of `list_autosaves`. */
export type AutosaveListResult = {
  owner: boolean;
  status: RecoveryStatusWithoutDocument;
  /**
   * False when the process is not the owner, or when a step failed. True exactly for `done`.
   */
  complete: boolean;
  /** The valid entries, the newest first. */
  entries: AutosaveEntrySummary[];
  /** Present for `failed`. */
  error?: AutosaveCommandError;
};

/**
 * The entry that `read_autosave` read. `candidates` has the type of the candidates of
 * `load_project`: one list for each source, here with one path, the `path` of the source.
 */
export type AutosaveReadEntry = {
  summary: AutosaveEntrySummary;
  /** The validated document. It has no `relPath`. */
  project: Project;
  candidates: string[][];
};

/** The answer of `read_autosave`. */
export type AutosaveReadResult = {
  owner: boolean;
  status: RecoveryStatusWithoutDocument;
  /** Present exactly for `done`. */
  entry?: AutosaveReadEntry;
  /** Present for `failed`. */
  error?: AutosaveCommandError;
};

/** One entry of the answer of `match_source_autosaves` (`CheckedEntry` in Rust). */
export type AutosaveMatchedEntry = {
  summary: AutosaveEntrySummary;
  /**
   * True when the project file of the entry holds it: the revision of the file now is the
   * `fileRevision` of the entry. Always false for an entry with no `file`.
   */
  fileHolds: boolean;
};

/**
 * The answer of `match_source_autosaves`. A step that failed answers `failed` with the entries
 * that the command could read.
 */
export type AutosaveMatchResult = {
  owner: boolean;
  status: RecoveryStatusWithoutDocument;
  /** The entries, the newest first. */
  entries: AutosaveMatchedEntry[];
  /** Present for `failed`. */
  error?: AutosaveCommandError;
};

/**
 * The answer of `find_project_autosave`. A step that failed answers `failed` with the entries
 * that the command could read.
 */
export type AutosaveFindResult = {
  owner: boolean;
  status: RecoveryStatusWithoutDocument;
  /** The entries whose `file` is the path of the request, the newest first. */
  entries: AutosaveEntrySummary[];
  /** Present for `failed`. */
  error?: AutosaveCommandError;
};

/**
 * The work that `write_autosave` sends (ADR 089, "The autosave state and the sync"): the document
 * as a save makes it, the canonical path of the project file or null, the revision of that file
 * or null, the proposed path or null, and `saved`.
 */
export type AutosaveWork = {
  file: string | null;
  /** Null exactly when `file` is null. */
  fileRevision: string | null;
  proposedPath: string | null;
  /** True only with a `file`: the project has the file and is not modified. */
  saved: boolean;
  project: Project;
};

/**
 * One source of `match_source_autosaves`: the path of a clip of the import, with the size, the
 * time and the fingerprint that `import_media` answered at this import (ADR 089, "The match at an
 * import").
 */
export type AutosaveMatchSource = {
  path: string;
  /** File size in bytes. */
  size: number;
  /** Modification timestamp in integer seconds since the Unix epoch. */
  mtime: number;
  /** The fingerprint that the import kept, or absent when it kept none. */
  fingerprint?: SourceFingerprint;
};
