/**
 * Strict validation of the answers of the autosave commands, and normalization of their
 * rejections (ADR 089).
 *
 * An answer of the wrong shape throws a `TypeError`. Each function builds new objects that list
 * every field, so an unknown field of the payload never reaches the page. Each answer must also
 * be consistent, with the rules of the recovery commands of ADR 073 (`validation.ts`): an error
 * comes exactly with `refused` and `failed`, with a code that the command can answer, a process
 * that is not the owner says `notKnown` and lists no entry, and the fields of an entry agree with
 * each other and with what the backend checks of its document.
 *
 * The helpers are copies of the helpers of `validation.ts`, which goes when the autosave
 * replaces the recovery of ADR 073.
 */

import { ProjectCommandError } from "@/features/project/types";
import {
  isBackendProjectCommandErrorCode,
  isSourcePathText,
  validateProjectDocument,
} from "@/features/project/validation";
import {
  AUTOSAVE_ERROR_CODES,
  AutosaveCommandError,
  BACKEND_AUTOSAVE_ERROR_CODES,
  type AutosaveChangeResult,
  type AutosaveEntrySummary,
  type AutosaveErrorCode,
  type AutosaveFindResult,
  type AutosaveListResult,
  type AutosaveMatchedEntry,
  type AutosaveMatchResult,
  type AutosaveReadEntry,
  type AutosaveReadResult,
  type BackendAutosaveErrorCode,
} from "./autosaveTypes";
import {
  RECOVERY_FILE_STATES,
  RECOVERY_STATUSES,
  type RecoveryFileState,
  type RecoveryStatus,
  type RecoveryStatusWithoutDocument,
} from "./types";

/** Checks whether an unknown value is an error code of the Rust autosave commands. */
export function isBackendAutosaveErrorCode(
  value: unknown,
): value is BackendAutosaveErrorCode {
  return (
    typeof value === "string" &&
    (BACKEND_AUTOSAVE_ERROR_CODES as readonly string[]).includes(value)
  );
}

/** Checks whether an unknown value is an error code of an autosave command. */
export function isAutosaveErrorCode(value: unknown): value is AutosaveErrorCode {
  return (
    typeof value === "string" &&
    (AUTOSAVE_ERROR_CODES as readonly string[]).includes(value)
  );
}

/** True when `value` has the form of the identifier of an entry: 16 lowercase hexadecimal digits. */
export function isAutosaveEntryId(value: unknown): value is string {
  return typeof value === "string" && /^[0-9a-f]{16}$/.test(value);
}

/** True when `value` has the form of the revision of a project file: 64 lowercase hexadecimal digits. */
export function isProjectFileRevision(value: unknown): value is string {
  return typeof value === "string" && /^[0-9a-f]{64}$/.test(value);
}

/**
 * Normalizes a rejection of an autosave command, or a local error, into an
 * `AutosaveCommandError`. The autosave commands answer each failure in their answer, so a
 * rejection comes from the IPC layer, such as an argument that the backend could not read. The
 * code is then `unknown`. A local `Error`, such as the `TypeError` of a malformed answer, has no
 * detail, so no English sentence of the page reaches the interface.
 */
export function normalizeAutosaveCommandError(error: unknown): AutosaveCommandError {
  if (error instanceof AutosaveCommandError) {
    return error;
  }
  if (typeof error === "object" && error !== null && !(error instanceof Error)) {
    const candidate = error as Record<string, unknown>;
    return new AutosaveCommandError({
      code: isAutosaveErrorCode(candidate.code) ? candidate.code : "unknown",
      detail: typeof candidate.detail === "string" ? candidate.detail : undefined,
    });
  }
  if (typeof error === "string" && error.length > 0) {
    return new AutosaveCommandError({ code: "unknown", detail: error });
  }
  return new AutosaveCommandError({ code: "unknown" });
}

function fail(message: string): never {
  throw new TypeError(`Invalid autosave command result: ${message}`);
}

/** The record of a plain object, or null for another value. */
function asRecord(value: unknown): Record<string, unknown> | null {
  return typeof value === "object" && value !== null && !Array.isArray(value)
    ? (value as Record<string, unknown>)
    : null;
}

/** True when `record` has each key of `required`, and no key outside `required` and `optional`. */
function hasExactKeys(
  record: Record<string, unknown>,
  required: readonly string[],
  optional: readonly string[] = [],
): boolean {
  const keys = Object.keys(record);
  return (
    required.every((key) => key in record) &&
    keys.every((key) => required.includes(key) || optional.includes(key))
  );
}

function isSafeNonNegativeInteger(value: unknown): value is number {
  return typeof value === "number" && Number.isSafeInteger(value) && value >= 0;
}

function isOptionalString(record: Record<string, unknown>, key: string): boolean {
  return !(key in record) || typeof record[key] === "string";
}

function isStringOrNull(value: unknown): value is string | null {
  return value === null || typeof value === "string";
}

/** Validates the error of a document, which has the shape of a project command error. */
function validateProjectError(value: unknown): ProjectCommandError {
  const e = asRecord(value);
  if (
    e === null ||
    !hasExactKeys(
      e,
      ["code"],
      ["detail", "field", "value", "foundSchemaVersion", "supportedSchemaVersion"],
    ) ||
    !isBackendProjectCommandErrorCode(e.code) ||
    !isOptionalString(e, "detail") ||
    !isOptionalString(e, "field") ||
    !isOptionalString(e, "value") ||
    ("foundSchemaVersion" in e && !isSafeNonNegativeInteger(e.foundSchemaVersion)) ||
    ("supportedSchemaVersion" in e &&
      !isSafeNonNegativeInteger(e.supportedSchemaVersion))
  ) {
    fail("error.project must be a project command error");
  }
  return new ProjectCommandError({
    code: e.code,
    detail: typeof e.detail === "string" ? e.detail : undefined,
    field: typeof e.field === "string" ? e.field : undefined,
    value: typeof e.value === "string" ? e.value : undefined,
    foundSchemaVersion: isSafeNonNegativeInteger(e.foundSchemaVersion)
      ? e.foundSchemaVersion
      : undefined,
    supportedSchemaVersion: isSafeNonNegativeInteger(e.supportedSchemaVersion)
      ? e.supportedSchemaVersion
      : undefined,
  });
}

function validateError(value: unknown): AutosaveCommandError {
  const e = asRecord(value);
  if (
    e === null ||
    !hasExactKeys(e, ["code"], ["detail", "project"]) ||
    !isBackendAutosaveErrorCode(e.code) ||
    !isOptionalString(e, "detail")
  ) {
    fail(
      "error must have a known code, an optional detail and an optional project error",
    );
  }
  const project = "project" in e ? validateProjectError(e.project) : undefined;
  if (
    project !== undefined &&
    e.code !== "documentRefused" &&
    e.code !== "invalidRecoveryFile"
  ) {
    fail("only a refused document or an invalid entry has a project error");
  }
  if (e.code === "documentRefused" && project === undefined) {
    fail("a refused document has a project error");
  }
  return new AutosaveCommandError({
    code: e.code,
    detail: typeof e.detail === "string" ? e.detail : undefined,
    project,
  });
}

function isStatus(value: unknown): value is RecoveryStatus {
  return (
    typeof value === "string" &&
    (RECOVERY_STATUSES as readonly string[]).includes(value)
  );
}

function isStatusWithoutDocument(
  value: unknown,
): value is RecoveryStatusWithoutDocument {
  return isStatus(value) && value !== "refused";
}

function isFileState(value: unknown): value is RecoveryFileState {
  return (
    typeof value === "string" &&
    (RECOVERY_FILE_STATES as readonly string[]).includes(value)
  );
}

/** The change command whose answer a validation reads. */
export type AutosaveChangeCommand = "write" | "remove";

/** The autosave command whose answer a validation reads. */
type AutosaveCommand = AutosaveChangeCommand | "list" | "read" | "find" | "match";

/**
 * The codes that a `failed` answer of each command can carry, as the Rust commands answer them
 * (`recovery/autosave/mod.rs` and `commands/recovery.rs`). Each command first gives the files of
 * ADR 073 the names of entries (`renameFailed`), and each can fail to run to its end
 * (`commandExecutionFailed`). `documentRefused` comes only with `refused`.
 */
const FAILED_CODES: Readonly<
  Record<AutosaveCommand, readonly BackendAutosaveErrorCode[]>
> = {
  write: [
    "invalidEntryId",
    "invalidKeepCount",
    "renameFailed",
    "writeFailed",
    "commandExecutionFailed",
  ],
  remove: ["invalidEntryId", "renameFailed", "removeFailed", "commandExecutionFailed"],
  list: ["renameFailed", "readFailed", "removeFailed", "commandExecutionFailed"],
  read: [
    "invalidEntryId",
    "renameFailed",
    "entryNotFound",
    "readFailed",
    "invalidRecoveryFile",
    "unsupportedRecoveryVersion",
    "commandExecutionFailed",
  ],
  find: ["renameFailed", "readFailed", "commandExecutionFailed"],
  match: ["renameFailed", "readFailed", "commandExecutionFailed"],
};

/**
 * The status, the owner bit and the error of an answer of `command`, with the rules that each
 * answer has:
 * - `notOwner` comes with no owner, and `done` and `refused` with the owner.
 * - An error comes exactly with `refused` and `failed`.
 * - Only a write is `refused`, and always with `documentRefused`.
 * - A `failed` answer carries a code that `command` can answer. `commandExecutionFailed` comes
 *   with no owner, because the command did not reach the owner lock, and each other code with
 *   the owner.
 */
function checkCommon(
  owner: boolean,
  status: RecoveryStatus,
  error: AutosaveCommandError | undefined,
  command: AutosaveCommand,
): void {
  if (status === "notOwner" && owner) {
    fail("notOwner must come with owner false");
  }
  if ((status === "done" || status === "refused") && !owner) {
    fail(`${status} must come with owner true`);
  }
  const hasError = status === "refused" || status === "failed";
  if (hasError !== (error !== undefined)) {
    fail("error must be present exactly for refused and failed");
  }
  if (status === "refused" && command !== "write") {
    fail(`a ${command} is never refused`);
  }
  if (status === "refused" && error?.code !== "documentRefused") {
    fail("refused must come with documentRefused");
  }
  if (status === "failed" && error !== undefined) {
    if (!(FAILED_CODES[command] as readonly string[]).includes(error.code)) {
      fail(`a failed ${command} does not answer ${error.code}`);
    }
    if (owner !== (error.code !== "commandExecutionFailed")) {
      fail("a failed answer comes with no owner exactly for commandExecutionFailed");
    }
  }
}

/**
 * Validates an answer of `write_autosave` or `remove_autosave`. Beside the rules of the recovery
 * commands, a write that is `done` holds the work (`written`), a refused write leaves the entry
 * as it was (`notKnown`), and a removal that is `done` leaves no entry (`nothing`). A removal is
 * never `refused`.
 */
export function validateAutosaveChangeResult(
  value: unknown,
  command: AutosaveChangeCommand,
): AutosaveChangeResult {
  const r = asRecord(value);
  if (
    r === null ||
    !hasExactKeys(r, ["owner", "status", "current"], ["error"]) ||
    typeof r.owner !== "boolean" ||
    !isStatus(r.status) ||
    !isFileState(r.current)
  ) {
    fail(
      "change answer must have a boolean owner, a status, a file state and an optional error",
    );
  }
  const error = "error" in r ? validateError(r.error) : undefined;
  checkCommon(r.owner, r.status, error, command);
  // A command that did not end with `done` cannot say what the entry holds.
  const expected =
    r.status !== "done" ? "notKnown" : command === "write" ? "written" : "nothing";
  if (r.current !== expected) {
    fail(`a ${command} that is ${r.status} answers ${expected}`);
  }
  const result: AutosaveChangeResult = {
    owner: r.owner,
    status: r.status,
    current: r.current,
  };
  if (error !== undefined) {
    result.error = error;
  }
  return result;
}

/** Validates the summary of an entry. `where` names it in the message of a failure. */
function validateSummary(value: unknown, where: string): AutosaveEntrySummary {
  const s = asRecord(value);
  if (
    s === null ||
    !hasExactKeys(s, [
      "id",
      "writtenAtMs",
      "file",
      "fileRevision",
      "proposedPath",
      "saved",
      "segmentCount",
      "sourcePaths",
    ]) ||
    !isAutosaveEntryId(s.id) ||
    !isSafeNonNegativeInteger(s.writtenAtMs) ||
    !isStringOrNull(s.file) ||
    !isStringOrNull(s.fileRevision) ||
    !isStringOrNull(s.proposedPath) ||
    typeof s.saved !== "boolean" ||
    !isSafeNonNegativeInteger(s.segmentCount) ||
    !Array.isArray(s.sourcePaths) ||
    !s.sourcePaths.every((path: unknown) => isSourcePathText(path))
  ) {
    fail(`${where} must be the summary of an entry`);
  }
  // The backend validates the document of each entry: a segment names a clip, and a clip names a
  // source. So a document with a segment has a source.
  if (s.segmentCount > 0 && s.sourcePaths.length === 0) {
    fail(`${where} has a source when it has a segment`);
  }
  if ((s.file === null) !== (s.fileRevision === null)) {
    fail(`${where} has a fileRevision exactly when it has a file`);
  }
  if (s.fileRevision !== null && !isProjectFileRevision(s.fileRevision)) {
    fail(`${where}.fileRevision must be 64 lowercase hexadecimal digits`);
  }
  if (s.saved && s.file === null) {
    fail(`${where} is saved only with a file`);
  }
  return {
    id: s.id,
    writtenAtMs: s.writtenAtMs,
    file: s.file,
    fileRevision: s.fileRevision,
    proposedPath: s.proposedPath,
    saved: s.saved,
    segmentCount: s.segmentCount,
    sourcePaths: [...s.sourcePaths],
  };
}

/**
 * Fails for entries after `renameFailed`. The backend gives the files of ADR 073 the names of
 * entries before it reads the directory, and it answers a failure of that step before the read.
 * A failure of the read itself (`readFailed`, `removeFailed`) can come with the entries that the
 * read got.
 */
function checkNoEntryAfterRename(
  error: AutosaveCommandError | undefined,
  entryCount: number,
): void {
  if (error?.code === "renameFailed" && entryCount > 0) {
    fail("a failure of the renames gives no entry");
  }
}

/** Fails when two items of `ids` are equal. */
function checkUnique(ids: readonly string[]): void {
  if (new Set(ids).size !== ids.length) {
    fail("each entry appears once");
  }
}

/** Validates an answer of `list_autosaves`. */
export function validateAutosaveListResult(value: unknown): AutosaveListResult {
  const r = asRecord(value);
  if (
    r === null ||
    !hasExactKeys(r, ["owner", "status", "complete", "entries"], ["error"]) ||
    typeof r.owner !== "boolean" ||
    !isStatusWithoutDocument(r.status) ||
    typeof r.complete !== "boolean" ||
    !Array.isArray(r.entries)
  ) {
    fail(
      "list answer must have a boolean owner, a status, a boolean complete and entries",
    );
  }
  const error = "error" in r ? validateError(r.error) : undefined;
  checkCommon(r.owner, r.status, error, "list");
  if (r.complete !== (r.status === "done")) {
    fail("the list is complete exactly for done");
  }
  const entries = r.entries.map((entry, index) =>
    validateSummary(entry, `entries[${index}]`),
  );
  if ((!r.owner || r.status === "staleSession") && entries.length > 0) {
    fail("a process that is not the owner, or a stale session, lists no entry");
  }
  checkNoEntryAfterRename(error, entries.length);
  checkUnique(entries.map((entry) => entry.id));
  const result: AutosaveListResult = {
    owner: r.owner,
    status: r.status,
    complete: r.complete,
    entries,
  };
  if (error !== undefined) {
    result.error = error;
  }
  return result;
}

function validateReadEntry(value: unknown, id: string | undefined): AutosaveReadEntry {
  const o = asRecord(value);
  if (o === null || !hasExactKeys(o, ["summary", "project", "candidates"])) {
    fail("entry must have exactly summary, project and candidates");
  }
  const summary = validateSummary(o.summary, "entry.summary");
  if (id !== undefined && summary.id !== id) {
    fail("entry.summary.id must be the identifier of the request");
  }
  const project = validateProjectDocument(o.project);
  if (project.sources.some((source) => source.relPath !== undefined)) {
    fail("the document of an entry has no relPath");
  }
  if (summary.segmentCount !== project.segments.length) {
    fail("entry.summary.segmentCount must count the segments of the document");
  }
  if (
    summary.sourcePaths.length !== project.sources.length ||
    summary.sourcePaths.some((path, index) => path !== project.sources[index].path)
  ) {
    fail("entry.summary.sourcePaths must be the paths of the sources of the document");
  }
  const candidates = o.candidates;
  if (!Array.isArray(candidates) || candidates.length !== project.sources.length) {
    fail("entry must have one list of candidates for each source");
  }
  const lists = candidates.map((list: unknown, index) => {
    if (
      !Array.isArray(list) ||
      list.length !== 1 ||
      list[0] !== project.sources[index].path
    ) {
      fail(`candidates[${index}] must be the one path of its source`);
    }
    return [project.sources[index].path];
  });
  return { summary, project, candidates: lists };
}

/**
 * Validates an answer of `read_autosave`.
 *
 * @param id The identifier of the request. When given, the summary of the entry must name it.
 */
export function validateAutosaveReadResult(
  value: unknown,
  id?: string,
): AutosaveReadResult {
  const r = asRecord(value);
  if (
    r === null ||
    !hasExactKeys(r, ["owner", "status"], ["entry", "error"]) ||
    typeof r.owner !== "boolean" ||
    !isStatusWithoutDocument(r.status)
  ) {
    fail(
      "read answer must have a boolean owner, a status, an optional entry and error",
    );
  }
  const error = "error" in r ? validateError(r.error) : undefined;
  checkCommon(r.owner, r.status, error, "read");
  if ((r.status === "done") !== "entry" in r) {
    fail("the entry must be present exactly for done");
  }
  const result: AutosaveReadResult = { owner: r.owner, status: r.status };
  if ("entry" in r) {
    result.entry = validateReadEntry(r.entry, id);
  }
  if (error !== undefined) {
    result.error = error;
  }
  return result;
}

/**
 * The owner, the status and the error of an answer with entries (`EntriesAnswer` in Rust), with
 * its rule: a process that is not the owner, and a stale session, give no entry.
 */
function validateEntriesAnswer(
  value: unknown,
  name: "find" | "match",
): {
  owner: boolean;
  status: RecoveryStatusWithoutDocument;
  entries: unknown[];
  error: AutosaveCommandError | undefined;
} {
  const r = asRecord(value);
  if (
    r === null ||
    !hasExactKeys(r, ["owner", "status", "entries"], ["error"]) ||
    typeof r.owner !== "boolean" ||
    !isStatusWithoutDocument(r.status) ||
    !Array.isArray(r.entries)
  ) {
    fail(
      `${name} answer must have a boolean owner, a status, entries and an optional error`,
    );
  }
  const error = "error" in r ? validateError(r.error) : undefined;
  checkCommon(r.owner, r.status, error, name);
  if ((!r.owner || r.status === "staleSession") && r.entries.length > 0) {
    fail("a process that is not the owner, or a stale session, gives no entry");
  }
  checkNoEntryAfterRename(error, r.entries.length);
  return { owner: r.owner, status: r.status, entries: r.entries, error };
}

/**
 * Validates an answer of `find_project_autosave`.
 *
 * @param file The path of the request. When given, each entry must have it as its `file`.
 */
export function validateAutosaveFindResult(
  value: unknown,
  file?: string,
): AutosaveFindResult {
  const answer = validateEntriesAnswer(value, "find");
  const entries = answer.entries.map((entry, index) =>
    validateSummary(entry, `entries[${index}]`),
  );
  if (file !== undefined && entries.some((entry) => entry.file !== file)) {
    fail("each entry of a find has the file of the request");
  }
  checkUnique(entries.map((entry) => entry.id));
  const result: AutosaveFindResult = {
    owner: answer.owner,
    status: answer.status,
    entries,
  };
  if (answer.error !== undefined) {
    result.error = answer.error;
  }
  return result;
}

function validateMatchedEntry(value: unknown, index: number): AutosaveMatchedEntry {
  const o = asRecord(value);
  if (
    o === null ||
    !hasExactKeys(o, ["summary", "fileHolds"]) ||
    typeof o.fileHolds !== "boolean"
  ) {
    fail(`entries[${index}] must have exactly a summary and a boolean fileHolds`);
  }
  const summary = validateSummary(o.summary, `entries[${index}].summary`);
  if (o.fileHolds && (summary.file === null || !isAbsolutePathText(summary.file))) {
    fail(`entries[${index}] has no absolute file, so no file holds it`);
  }
  return { summary, fileHolds: o.fileHolds };
}

/**
 * True when `path` is an absolute path on macOS or on Windows, with no NUL. The match reads the
 * revision of an absolute `file` only (`revision_now` in Rust), so only such a file can hold an
 * entry. The page does not know the platform of the backend, so it takes the absolute paths of
 * both: a path from the root (`/`) on macOS, or an absolute path of Windows
 * (`isWindowsAbsolutePath`).
 */
function isAbsolutePathText(path: string): boolean {
  return !path.includes("\0") && (path.startsWith("/") || isWindowsAbsolutePath(path));
}

/** True for `\` and `/`, the separators of a path of Windows outside a verbatim prefix. */
function isWindowsSeparator(char: string | undefined): boolean {
  return char === "\\" || char === "/";
}

/**
 * True when `path` is absolute by the rules of `std::path` on Windows (`Path::is_absolute`): its
 * prefix has a root.
 * - A drive with a root: `C:\` or `C:/`. A drive with no root (`C:x`) is relative.
 * - A verbatim prefix, which starts with exactly `\\?\`: `\\?\C:`, `\\?\UNC\server\share`, or
 *   `\\?\name`. A `/` in those 4 characters makes it no verbatim prefix.
 * - A device prefix: `\\.\` with either separator.
 * - A UNC prefix: two separators, a server, a separator and a share. Either separator counts
 *   after the two leading ones. With no server or no share, the path has no prefix, so it is not
 *   absolute.
 */
function isWindowsAbsolutePath(path: string): boolean {
  if (/^[A-Za-z]:[\\/]/.test(path)) {
    return true;
  }
  if (!isWindowsSeparator(path[0]) || !isWindowsSeparator(path[1])) {
    return false;
  }
  if (path.startsWith("\\\\?\\")) {
    return true;
  }
  if (path[2] === "." && isWindowsSeparator(path[3])) {
    return true;
  }
  const [server, share] = path.slice(2).split(/[\\/]/);
  return (server?.length ?? 0) > 0 && (share?.length ?? 0) > 0;
}

/**
 * Fails when two entries of one `file` disagree about whether that file holds them. The backend
 * reads one revision of each `file` for the whole match, and an entry holds when its
 * `fileRevision` is that revision. So entries with the same `file` and `fileRevision` have the
 * same `fileHolds`, and the entries of one `file` that hold have one `fileRevision`.
 */
function checkFileHolds(entries: readonly AutosaveMatchedEntry[]): void {
  const holdsOf = new Map<string, boolean>();
  const holdingRevisionOf = new Map<string, string>();
  for (const { summary, fileHolds } of entries) {
    if (summary.file === null || summary.fileRevision === null) {
      continue;
    }
    const key = `${summary.fileRevision}\0${summary.file}`;
    const known = holdsOf.get(key);
    if (known !== undefined && known !== fileHolds) {
      fail("entries of one file and one revision agree whether the file holds them");
    }
    holdsOf.set(key, fileHolds);
    if (fileHolds) {
      const holding = holdingRevisionOf.get(summary.file);
      if (holding !== undefined && holding !== summary.fileRevision) {
        fail("a file holds the entries of one revision only");
      }
      holdingRevisionOf.set(summary.file, summary.fileRevision);
    }
  }
}

/**
 * Validates an answer of `match_source_autosaves`.
 *
 * @param paths The paths of the sources of the request. When given, each entry must have a
 *   source at one of them.
 */
export function validateAutosaveMatchResult(
  value: unknown,
  paths?: readonly string[],
): AutosaveMatchResult {
  const answer = validateEntriesAnswer(value, "match");
  const entries = answer.entries.map((entry, index) =>
    validateMatchedEntry(entry, index),
  );
  if (
    paths !== undefined &&
    entries.some(
      (entry) => !entry.summary.sourcePaths.some((path) => paths.includes(path)),
    )
  ) {
    fail("each entry of a match has a source at a path of the request");
  }
  checkUnique(entries.map((entry) => entry.summary.id));
  checkFileHolds(entries);
  const result: AutosaveMatchResult = {
    owner: answer.owner,
    status: answer.status,
    entries,
  };
  if (answer.error !== undefined) {
    result.error = answer.error;
  }
  return result;
}
