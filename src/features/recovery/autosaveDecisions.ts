/**
 * Pure decisions of the autosave (ADR 089):
 *
 * - the choice of step 4 of the open of a project file ("The open of a project file", rules 1 to
 *   4), with `chooseOpenEntry`;
 * - the test of the expected entry of an open that Continue of the match prompt started, with
 *   `restoresExpectedEntry`;
 * - the filter of the match at an import ("The match at an import"), with `filterMatchEntries`;
 * - what Continue of the match prompt starts, with `matchContinueAction`.
 *
 * The functions read no store and send no command, so the open step and the prompts call them with
 * the facts that they hold at that moment.
 */

import type {
  AutosaveEntrySummary,
  AutosaveFindResult,
  AutosaveMatchedEntry,
} from "./autosaveTypes";

/**
 * True when the entry is on the version of the project file whose revision is `revision`: its
 * `fileRevision` is that revision, so the session that wrote it had the bytes that step 4 read.
 */
export function isOnThisVersion(
  entry: Pick<AutosaveEntrySummary, "fileRevision">,
  revision: string,
): boolean {
  return entry.fileRevision !== null && entry.fileRevision === revision;
}

/**
 * The entries, the newest first by `writtenAtMs`. Entries with the same time keep their order, so
 * the order of the backend decides between them.
 */
export function newestFirst<T extends { readonly writtenAtMs: number }>(
  entries: readonly T[],
): T[] {
  return entries
    .map((entry, index) => ({ entry, index }))
    .sort((a, b) => b.entry.writtenAtMs - a.entry.writtenAtMs || a.index - b.index)
    .map((item) => item.entry);
}

/** The facts of step 4 that the choice reads. */
export interface OpenEntryInput {
  /** The answer of `find_project_autosave` for the canonical path that `load_project` answered. */
  readonly find: AutosaveFindResult;
  /** The revision that `load_project` answered. */
  readonly revision: string;
  /** The entry of the project now. */
  readonly projectEntry: string;
  /** True for a discarded entry of this page. */
  readonly isDiscarded: (id: string) => boolean;
  /**
   * True when the user chose "Don't Save" in step 2. The step then leaves out the entry of the
   * project, and step 8 removes it.
   */
  readonly dontSave: boolean;
  /**
   * The entry that the user dropped with "Open Saved File", or null before that answer. The step
   * then leaves that entry out, and it decides again with rules 2 to 4 only.
   */
  readonly declined: string | null;
}

/** The choice of step 4. */
export type OpenEntryChoice =
  /**
   * Rule 1: the project dialog asks about `entry`, the newest entry that is not saved, that is on
   * this version, and that is not the entry of the project. Continue Autosave reads and chooses
   * it; Open Saved File decides again with `declined` set to its `id`.
   */
  | { readonly kind: "ask"; readonly entry: AutosaveEntrySummary }
  /**
   * Rules 2 and 3: the step goes on with the document of the file and chooses the existing entry
   * `id`. `rule` is 2 for the entry of the project, and 3 for the newest saved entry.
   */
  | { readonly kind: "choose"; readonly id: string; readonly rule: 2 | 3 }
  /**
   * Rule 4: the step goes on with the document of the file and chooses a new `<id>`. This is also
   * the choice when the command failed, and in a process that is not the owner.
   */
  | { readonly kind: "new" };

/**
 * The choice of step 4 of the open of a project file (ADR 089, "The open of a project file"):
 *
 * 1. The newest entry that is not `saved`, that is on this version, and that is not the entry of
 *    the project: ask about it. Not after "Open Saved File".
 * 2. Else the entry of the project, when it is in the answer and on this version.
 * 3. Else the newest `saved` entry on this version.
 * 4. Else a new `<id>`; also when the command did not end with `done`.
 *
 * Before the rules, the step leaves out each discarded entry, the entry that "Open Saved File"
 * declined, and, after "Don't Save", the entry of the project.
 */
export function chooseOpenEntry(input: OpenEntryInput): OpenEntryChoice {
  if (input.find.status !== "done") {
    return { kind: "new" };
  }
  const entries = newestFirst(
    input.find.entries.filter(
      (entry) =>
        !input.isDiscarded(entry.id) &&
        entry.id !== input.declined &&
        !(input.dontSave && entry.id === input.projectEntry),
    ),
  ).filter((entry) => isOnThisVersion(entry, input.revision));
  if (input.declined === null) {
    const unsaved = entries.find(
      (entry) => !entry.saved && entry.id !== input.projectEntry,
    );
    if (unsaved !== undefined) {
      return { kind: "ask", entry: unsaved };
    }
  }
  if (entries.some((entry) => entry.id === input.projectEntry)) {
    return { kind: "choose", id: input.projectEntry, rule: 2 };
  }
  const saved = entries.find((entry) => entry.saved);
  if (saved !== undefined) {
    return { kind: "choose", id: saved.id, rule: 3 };
  }
  return { kind: "new" };
}

/** What `load_project` gave in step 4: the canonical path and the revision of the bytes read. */
export interface LoadedProjectFile {
  readonly path: string;
  readonly revision: string;
}

/**
 * True when an open with the expected entry `expected` goes on as the restore of that entry (ADR
 * 089, "The open of a project file", the expected entry): the read of the file failed (`loaded`
 * is null), the path that `load_project` answered is not the `file` of the entry, or the entry is
 * not on the version that the load read.
 */
export function restoresExpectedEntry(
  expected: Pick<AutosaveEntrySummary, "file" | "fileRevision">,
  loaded: LoadedProjectFile | null,
): boolean {
  return (
    loaded === null ||
    expected.file !== loaded.path ||
    !isOnThisVersion(expected, loaded.revision)
  );
}

/** The facts of the page that the filter of the match reads. */
export interface MatchFilterInput {
  /** The entry of the project now. */
  readonly projectEntry: string;
  /** True for a discarded entry of this page. */
  readonly isDiscarded: (id: string) => boolean;
}

/**
 * The entries of `match_source_autosaves` that the match prompt shows (ADR 089, "The match at an
 * import"): each entry but the entry of the project, the discarded entries, and the entries with
 * no segment. The order of the answer stays. The caller passes the entries of a `failed` answer
 * too: the page uses the entries that it got.
 */
export function filterMatchEntries(
  entries: readonly AutosaveMatchedEntry[],
  input: MatchFilterInput,
): AutosaveMatchedEntry[] {
  return entries.filter(
    (entry) =>
      entry.summary.id !== input.projectEntry &&
      !input.isDiscarded(entry.summary.id) &&
      entry.summary.segmentCount > 0,
  );
}

/** What Continue of the match prompt starts. */
export type MatchContinueAction =
  /** The open of the project file `file`, with `expected` as its expected entry. */
  | {
      readonly kind: "openFile";
      readonly file: string;
      readonly expected: AutosaveEntrySummary;
    }
  /** The restore of the entry (ADR 089, "Continue an entry"). */
  | { readonly kind: "restore"; readonly entry: AutosaveEntrySummary };

/**
 * What Continue of the match prompt starts for `entry` (ADR 089, "The match at an import"): the
 * open of its project file for an entry that is `saved` and that its project file holds, and the
 * restore of the entry for each other entry.
 */
export function matchContinueAction(entry: AutosaveMatchedEntry): MatchContinueAction {
  const file = entry.summary.file;
  if (entry.summary.saved && entry.fileHolds && file !== null) {
    return { kind: "openFile", file, expected: entry.summary };
  }
  return { kind: "restore", entry: entry.summary };
}
