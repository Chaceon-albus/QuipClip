/**
 * The autosave controller of the page (ADR 089): "The entry of the project", "The autosave state
 * and the sync", "A stale entry", "The entries to remove", "The autosave test" and "The number
 * to keep", with the parts of ADR 073 that ADR 089 keeps: the session and its token, the line and
 * the sync, and rules 1, 2 and 4.
 *
 * - `start` calls `start_recovery` one time and keeps the token. With no token, the controller
 *   sends no command. It sends no other command at the start: no prompt shows at the start.
 * - The **entry of the project** is an `<id>` of 16 lowercase hexadecimal digits. It is a new
 *   `<id>` when the controller is made, and it changes only at the end of step 8 of an open or a
 *   restore. `beginStep8` opens step 8 directly before its first change: until its `finish` or
 *   its `abort`, the controller does not compare and puts no sync in the line, so no command
 *   carries a state from the middle of step 8. `finish` adds the entries to remove of step 8,
 *   makes the chosen entry the entry of the project, and puts one sync in the line after those
 *   removals, with no wait.
 * - The **line** sends one command at a time, and the next after the answer: the sync, the
 *   removals of the entries to remove, `read_autosave` and `list_autosaves`. A client call that
 *   rejects is an answer too. `find_project_autosave` and `match_source_autosaves` do not change
 *   the entry of the project, so they do not wait in the line.
 * - The **autosave state** is "nothing to keep", or "work to keep": the content of the project,
 *   its file and the revision of that file or null, its proposed path or null, and `saved`. The
 *   **written state** is what the entry of the project holds as far as the page knows: a state,
 *   "nothing" or "not known". It is "not known" while a command for the entry of the project
 *   runs, and it is the answer of that command afterward.
 * - The **sync** holds no state. When the line reaches it, the controller compares at that moment
 *   and sends `remove_autosave`, `write_autosave` with the document made then and the number to
 *   keep, or nothing.
 * - Rules 1, 2 and 4 of ADR 073, and rule 3 of ADR 089: a refused state counts as nothing to keep,
 *   so the sync removes the entry, except while no write to the entry succeeded since step 8
 *   chose it and the project did not close since then.
 * - The **entries to remove** go in the line, and a removal that fails goes in the line again
 *   with the waits of rule 4. Each `<id>` that the page adds to them is a **discarded entry** for
 *   the life of the controller. A second addition of a discarded entry does nothing.
 * - A sync that the autosave test or step 8 put in the line stays there when the command before
 *   it fails: it takes the place of the wait of rule 4, and the series still counts the failure.
 * - For the quit and the open: the autosave test (`runAutosaveTest`), whether the entry of the
 *   project is stale (`isProjectEntryStale`), the entries that `confirm_quit` names
 *   (`quitDiscardList`), `token`, `suspend` and `close`.
 * - An answer that says that the token is not the token of the session (`staleSession`) stops the
 *   controller: it sends no more command.
 *
 * The module has no React, DOM or Tauri dependency of its own: the clients, the stores, the clock,
 * the number to keep and the source of new identifiers are injected, so the tests need no
 * document. It keeps the structure of the recovery controller of ADR 073, which it replaces.
 */

import {
  audioOverrideStore,
  type AudioOverrideStore,
} from "@/features/media/audioOverrideStore";
import { mediaStore, type MediaStore } from "@/features/media/store";
import {
  buildProjectDocument,
  checkProjectDocument,
  projectContentOf,
  type ProjectAudioOverrides,
  type ProjectContent,
  type ProjectTimeline,
} from "@/features/project/document";
import {
  isProjectModified,
  projectStore,
  type ProjectState,
  type ProjectStore,
} from "@/features/project/store";
import {
  autosaveCountPreferenceStore,
  autosaveKeepCount,
  DEFAULT_AUTOSAVE_COUNT,
} from "@/features/settings/autosaveCountPreference";
import {
  liveSegments,
  timelineStore,
  type TimelineStore,
} from "@/features/timeline/store";
import {
  findProjectAutosave as findProjectAutosaveCommand,
  listAutosaves as listAutosavesCommand,
  matchSourceAutosaves as matchSourceAutosavesCommand,
  readAutosave as readAutosaveCommand,
  removeAutosave as removeAutosaveCommand,
  writeAutosave as writeAutosaveCommand,
} from "./autosaveClient";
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
  isAutosaveEntryId,
  isProjectFileRevision,
  normalizeAutosaveCommandError,
} from "./autosaveValidation";
import { startRecovery as startRecoveryCommand } from "./client";
import type { RecoveryStartResult } from "./types";

/** The wait of rule 2 before a sync for work to keep, in milliseconds. */
export const AUTOSAVE_WORK_WAIT_MS = 1000;

/** The waits of the series of rule 4, in milliseconds. The last one repeats. */
export const AUTOSAVE_RETRY_WAITS_MS: readonly number[] = [
  2000, 4000, 8000, 16000, 30000,
];

/** The longest wait of the autosave test for an empty line, in milliseconds. */
export const AUTOSAVE_TEST_MAX_MS = 2000;

/** The autosave state of the session (ADR 089, "The autosave state and the sync"). */
export type AutosaveState =
  /** Nothing to keep. */
  | { readonly kind: "nothing" }
  /**
   * Work to keep: the sequence has one or more segments, or the project has a file and is
   * modified.
   */
  | {
      readonly kind: "work";
      readonly content: ProjectContent;
      /** The canonical path of the file of the project, or null. */
      readonly file: string | null;
      /** The revision of that file, or null with no file. */
      readonly fileRevision: string | null;
      /** The proposed path of a project with no file, or null. */
      readonly proposedPath: string | null;
      /** True when the project has a file and is not modified. */
      readonly saved: boolean;
    };

/** The written state: what the entry of the project holds, as far as the page knows. */
export type AutosaveWrittenState = AutosaveState | { readonly kind: "notKnown" };

/**
 * The answer of `listEntries`: the answer of `list_autosaves` with no discarded entry.
 * `answeredCount` is the number of entries that the backend answered, the discarded entries
 * included, so a reader can tell a list that gave no entry from a list whose entries are all
 * discarded (ADR 089, "The Autosaves dialog").
 */
export type AutosaveListAnswer = AutosaveListResult & {
  readonly answeredCount: number;
};

/** The clients of the commands. Each one defaults to the client of `autosaveClient.ts`. */
export interface AutosaveClients {
  readonly startRecovery: () => Promise<RecoveryStartResult>;
  readonly listAutosaves: (token: string) => Promise<AutosaveListResult>;
  readonly writeAutosave: (
    token: string,
    id: string,
    keep: number,
    work: AutosaveWork,
  ) => Promise<AutosaveChangeResult>;
  readonly removeAutosave: (token: string, id: string) => Promise<AutosaveChangeResult>;
  readonly readAutosave: (token: string, id: string) => Promise<AutosaveReadResult>;
  readonly matchSourceAutosaves: (
    token: string,
    sources: readonly AutosaveMatchSource[],
  ) => Promise<AutosaveMatchResult>;
  readonly findProjectAutosave: (
    token: string,
    file: string,
  ) => Promise<AutosaveFindResult>;
}

/** The timers of the controller. Defaults to the timers of the page. */
export interface AutosaveClock {
  readonly setTimeout: (callback: () => void, ms: number) => unknown;
  readonly clearTimeout: (handle: unknown) => void;
}

/** The dependencies of the autosave controller. */
export interface AutosaveControllerDependencies {
  readonly clients?: Partial<AutosaveClients>;
  readonly timeline?: TimelineStore;
  readonly media?: MediaStore;
  readonly audioOverrides?: AudioOverrideStore;
  readonly project?: ProjectStore;
  readonly clock?: AutosaveClock;
  /**
   * The number to keep that each `write_autosave` sends. Defaults to the value of the preference
   * (`autosaveCountPreferenceStore`). A value that is not an integer from 1 to 100 sends the
   * default, 20.
   */
  readonly keepCount?: () => number;
  /** Makes a new `<id>`. Defaults to `generateAutosaveEntryId`. */
  readonly newEntryId?: () => string;
}

/** What step 8 of an open or of a restore gives to the autosave at its end (ADR 089, "Step 8"). */
export interface Step8Choice {
  /**
   * The entry that step 4 chose, or null for a new `<id>`. A discarded entry, and the entry of
   * `dropped`, are never chosen: the controller takes a new `<id>` for them.
   */
  readonly chosen: string | null;
  /**
   * True when the user chose "Don't Save" for the project in step 2. The entry that step 8
   * replaces then goes to the entries to remove, unless step 4 chose it.
   */
  readonly dontSave: boolean;
  /** The entry that the user dropped with "Open Saved File" in step 4, or null. */
  readonly dropped: string | null;
}

/** Step 8 of an open or of a restore, from `beginStep8` to its `finish` or its `abort`. */
export interface Step8Change {
  /**
   * True when the entry of the project was stale at the call of `beginStep8`: directly before
   * the first change of step 8. The entry that step 8 replaces then goes to the entries to
   * remove, unless step 4 chose it.
   */
  readonly staleAtStart: boolean;
  /**
   * The end of step 8. The controller takes a sync that waits in the line out of it, and adds
   * the replaced entry (after "Don't Save" or when `staleAtStart` is true) and the dropped entry to
   * the entries to remove. It then makes the chosen entry the entry of the project: the written
   * state is "not known" for an entry that exists, and "nothing" for a new `<id>`. It stops a wait
   * of rule 2 or rule 4 and keeps the count of the series, and it puts one sync in the line after
   * the removals. Call it after the last change of step 8, in the same synchronous block as
   * `beginStep8`. Answers the new entry of the project. After the end of this step 8 it changes
   * nothing and answers the entry of the project.
   */
  readonly finish: (choice: Step8Choice) => string;
  /**
   * Ends step 8 with no change of the entry of the project, for a step 8 that stopped with an
   * error. The controller compares again. After the end of this step 8 it does nothing.
   */
  readonly abort: () => void;
}

/** The autosave controller of a page. */
export interface AutosaveController {
  /**
   * Calls `start_recovery` one time and keeps the token. Then it compares. A second call does
   * nothing and answers the promise of the first. It never rejects: a failure leaves the
   * controller with no token.
   */
  readonly start: () => Promise<void>;
  /** The token of the session, for `confirm_quit`, or null with no token. */
  readonly token: () => string | null;
  /** The entry of the project now. */
  readonly projectEntry: () => string;
  /** The autosave state of the session now. */
  readonly autosaveState: () => AutosaveState;
  /** The written state now. */
  readonly writtenState: () => AutosaveWrittenState;
  /**
   * Opens step 8 of an open or of a restore (ADR 089, "Step 8"). Call it directly before the first
   * change of step 8. It notes whether the entry of the project is stale now. Until the `finish`
   * or the `abort` of the answer, the controller does not compare and puts no sync in the line.
   * A second call ends the step 8 that is open, with no change, and opens a new one.
   */
  readonly beginStep8: () => Step8Change;
  /**
   * Adds entries to the entries to remove, such as the entry of a Delete of the Autosaves dialog.
   * Each one is a discarded entry from now on, and `remove_autosave` goes in the line for it. The
   * entry of the project, a value that is not an `<id>`, and an entry that is already discarded
   * are left out: a removal that waits for its next try keeps its wait.
   */
  readonly addEntriesToRemove: (ids: readonly string[]) => void;
  /** The entries to remove whose removal did not succeed yet, in the order of their addition. */
  readonly entriesToRemove: () => readonly string[];
  /** True for a discarded entry: an entry that the page added to the entries to remove. */
  readonly isDiscarded: (id: string) => boolean;
  /** A copy of the set of the discarded entries. */
  readonly discardedEntries: () => ReadonlySet<string>;
  /**
   * True when the entry of the project is stale (ADR 089, "A stale entry"): the autosave does not
   * hold the state of the session, and the session keeps its work in another place.
   */
  readonly isProjectEntryStale: () => boolean;
  /**
   * True when the autosave holds the work now (ADR 089, "The autosave test"): the line is empty,
   * the autosave state is work to keep and not the last refused state, and the written state is
   * that state.
   */
  readonly holdsWork: () => boolean;
  /**
   * The autosave test (ADR 089): stops the wait of rule 2 or rule 4 that runs for the sync, puts
   * a sync in the line at once, and waits until the line is empty, for `maxMs` at most (2 seconds
   * by default). At the end, it calls `read` with `holdsWork()`, in the same step as the event
   * that ended the wait, and answers what `read` answers. So a read of work to lose comes in the
   * same step as the end of its test. With an empty line and no token, `read` runs before the
   * call returns.
   */
  readonly runAutosaveTest: <T>(
    read: (holds: boolean) => T,
    maxMs?: number,
  ) => Promise<T>;
  /**
   * The entries that `confirm_quit` names in `discardAutosaves` (ADR 089, "A quit"): each entry to
   * remove, and the entry of the project when it is stale now or when `dontSaveHolds` is true (the
   * user chose "Don't Save" for the project in this flow and the answer still holds).
   */
  readonly quitDiscardList: (dontSaveHolds: boolean) => string[];
  /**
   * Puts `read_autosave` of entry `id` in the line, and answers its answer. With no token, during
   * a hold, or after `close` or a stale token, it sends nothing and answers `staleSession`.
   */
  readonly readEntry: (id: string) => Promise<AutosaveReadResult>;
  /**
   * Puts `list_autosaves` in the line, and answers its answer with no discarded entry.
   * `answeredCount` gives the number of entries that the backend answered, the discarded entries
   * included. With no token, during a hold, or after `close` or a stale token, it sends nothing
   * and answers `staleSession`.
   */
  readonly listEntries: () => Promise<AutosaveListAnswer>;
  /**
   * Sends `find_project_autosave` for the canonical path `file`, outside the line, and answers its
   * answer with no discarded entry. With no token, during a hold, or after `close` or a stale
   * token, it sends nothing and answers `staleSession`.
   */
  readonly findProjectAutosave: (file: string) => Promise<AutosaveFindResult>;
  /**
   * Sends `match_source_autosaves` for the sources of an import, outside the line, and answers its
   * answer with no discarded entry. With no token, during a hold, or after `close` or a stale
   * token, it sends nothing and answers `staleSession`.
   */
  readonly matchSourceAutosaves: (
    sources: readonly AutosaveMatchSource[],
  ) => Promise<AutosaveMatchResult>;
  /**
   * Resolves with true when no command runs and none waits in the line, or with false after
   * `maxMs`. A wait of the controller between two commands is not in the line.
   */
  readonly whenLineEmpty: (maxMs: number) => Promise<boolean>;
  /** True when no command runs and none waits in the line, now. */
  readonly isLineEmpty: () => boolean;
  /**
   * Holds the controller from the call of `confirm_quit`: it stops each timer, sends no command,
   * and starts no entry of the line. A command that runs ends as it is. The function that
   * `suspend` answers ends the hold, for a `confirm_quit` that failed: the controller then sends
   * the entries that waited, puts each entry to remove in the line again, and compares. A second
   * hold while one runs, and a hold after `close` or a stale token, does nothing and answers a
   * function that does nothing.
   */
  readonly suspend: () => () => void;
  /**
   * Stops each timer and each subscription. The controller then puts no more command in the line,
   * and the entries that wait there are dropped. A command that runs ends as it is.
   */
  readonly close: () => void;
}

const NOTHING: AutosaveState = { kind: "nothing" };
const NOT_KNOWN: AutosaveWrittenState = { kind: "notKnown" };

/** The answer of a read that the controller did not send: no token, or no more session. */
function staleRead(): AutosaveReadResult {
  return { owner: false, status: "staleSession" };
}

/** The answer of a lookup that the controller did not send. */
function staleEntries(): AutosaveFindResult & AutosaveMatchResult {
  return { owner: false, status: "staleSession", entries: [] };
}

/** The answer of a list that the controller did not send. */
function staleList(): AutosaveListAnswer {
  return {
    owner: false,
    status: "staleSession",
    complete: false,
    entries: [],
    answeredCount: 0,
  };
}

/**
 * Makes a new `<id>` from 8 random bytes of `crypto.getRandomValues`, as 16 lowercase
 * hexadecimal digits (ADR 089, "The entry of the project").
 *
 * @param fill Fills the bytes. A test passes its own.
 */
export function generateAutosaveEntryId(
  fill: (bytes: Uint8Array<ArrayBuffer>) => void = (bytes) => {
    globalThis.crypto.getRandomValues(bytes);
  },
): string {
  const bytes = new Uint8Array(new ArrayBuffer(8));
  fill(bytes);
  return Array.from(bytes, (byte) => byte.toString(16).padStart(2, "0")).join("");
}

/** True when two states are equal by value. */
export function sameAutosaveState(
  a: AutosaveWrittenState,
  b: AutosaveWrittenState,
): boolean {
  if (a.kind === "work" && b.kind === "work") {
    return (
      a.content === b.content &&
      a.file === b.file &&
      a.fileRevision === b.fileRevision &&
      a.proposedPath === b.proposedPath &&
      a.saved === b.saved
    );
  }
  return a.kind === b.kind;
}

/** The facts of the project that the autosave state reads. */
type AutosaveProject = Pick<
  ProjectState,
  "file" | "fileRevision" | "savedContent" | "located" | "proposedPath"
>;

/** Reads the autosave state from the facts of the project and the inputs of the content. */
export type AutosaveStateReader = (
  project: AutosaveProject,
  timeline: ProjectTimeline,
  overrides: ProjectAudioOverrides,
) => AutosaveState;

/**
 * Creates a reader of the autosave state that keeps its last result. While each input compares
 * equal by reference to the last call, it returns its last result with no new content string. A
 * project with no file and no segment builds no content. A result equal by value to the last
 * result is the last result.
 *
 * The state is work to keep when the sequence has one or more segments, or when the project has
 * a file and is modified (ADR 089). `saved` is true when the project has a file and is not
 * modified.
 *
 * @param contentOf The builder of the content. A test passes a counter.
 */
export function createAutosaveStateReader(
  contentOf: typeof projectContentOf = projectContentOf,
): AutosaveStateReader {
  let last: {
    readonly project: AutosaveProject;
    readonly clips: ProjectTimeline["clips"];
    readonly segments: ProjectTimeline["sequenceSegments"];
    readonly sources: ProjectTimeline["sequenceSources"];
    readonly overrides: ProjectAudioOverrides;
    readonly result: AutosaveState;
  } | null = null;

  return (project, timeline, overrides) => {
    if (
      last !== null &&
      last.project.file === project.file &&
      last.project.fileRevision === project.fileRevision &&
      last.project.savedContent === project.savedContent &&
      last.project.located === project.located &&
      last.project.proposedPath === project.proposedPath &&
      last.clips === timeline.clips &&
      last.segments === timeline.sequenceSegments &&
      last.sources === timeline.sequenceSources &&
      last.overrides === overrides
    ) {
      return last.result;
    }
    let next: AutosaveState = NOTHING;
    const segmentCount = liveSegments(timeline).length;
    // A project with no file and no segment has nothing to keep, so it needs no content.
    if (project.file !== null || segmentCount > 0) {
      const content = contentOf(timeline, overrides);
      const modified = isProjectModified(project, content);
      if (segmentCount > 0 || (project.file !== null && modified)) {
        next = {
          kind: "work",
          content,
          file: project.file?.path ?? null,
          fileRevision: project.file === null ? null : project.fileRevision,
          proposedPath: project.proposedPath,
          saved: project.file !== null && !modified,
        };
      }
    }
    const result =
      last !== null && sameAutosaveState(last.result, next) ? last.result : next;
    last = {
      project: {
        file: project.file,
        fileRevision: project.fileRevision,
        savedContent: project.savedContent,
        located: project.located,
        proposedPath: project.proposedPath,
      },
      clips: timeline.clips,
      segments: timeline.sequenceSegments,
      sources: timeline.sequenceSources,
      overrides,
      result,
    };
    return result;
  };
}

/** An entry of the line. */
type LineEntry =
  | { readonly kind: "sync" }
  | { readonly kind: "remove"; readonly id: string }
  | {
      readonly kind: "read";
      readonly id: string;
      readonly done: (result: AutosaveReadResult) => void;
    }
  | {
      readonly kind: "list";
      readonly done: (result: AutosaveListAnswer) => void;
    };

/** The answer of a change command that rejected. */
function rejectedChange(error: unknown): AutosaveChangeResult {
  return {
    owner: false,
    status: "failed",
    current: "notKnown",
    error: normalizeAutosaveCommandError(error),
  };
}

/** The answer of a command with entries that rejected. */
function rejectedEntries(error: unknown) {
  return {
    owner: false,
    status: "failed" as const,
    entries: [],
    error: normalizeAutosaveCommandError(error),
  };
}

/** The wait of rule 4 after `count` answers of the series. */
function retryWait(count: number): number {
  return AUTOSAVE_RETRY_WAITS_MS[Math.min(count, AUTOSAVE_RETRY_WAITS_MS.length - 1)];
}

const defaultClock: AutosaveClock = {
  setTimeout: (callback, ms) => globalThis.setTimeout(callback, ms),
  clearTimeout: (handle) =>
    globalThis.clearTimeout(handle as ReturnType<typeof globalThis.setTimeout>),
};

/** The number to keep of the preference of the application. */
function preferenceKeepCount(): number {
  return autosaveKeepCount(autosaveCountPreferenceStore.getState().count);
}

/** Creates an autosave controller over the clients, the stores and the clock of `dependencies`. */
export function createAutosaveController(
  dependencies: AutosaveControllerDependencies = {},
): AutosaveController {
  const timeline = dependencies.timeline ?? timelineStore;
  const media = dependencies.media ?? mediaStore;
  const audioOverrides = dependencies.audioOverrides ?? audioOverrideStore;
  const project = dependencies.project ?? projectStore;
  const clock = dependencies.clock ?? defaultClock;
  const keepCountOf = dependencies.keepCount ?? preferenceKeepCount;
  const makeId = dependencies.newEntryId ?? (() => generateAutosaveEntryId());
  const given = dependencies.clients ?? {};
  const clients: AutosaveClients = {
    startRecovery: given.startRecovery ?? (() => startRecoveryCommand()),
    listAutosaves: given.listAutosaves ?? ((token) => listAutosavesCommand(token)),
    writeAutosave:
      given.writeAutosave ??
      ((token, id, keep, work) => writeAutosaveCommand(token, id, keep, work)),
    removeAutosave:
      given.removeAutosave ?? ((token, id) => removeAutosaveCommand(token, id)),
    readAutosave: given.readAutosave ?? ((token, id) => readAutosaveCommand(token, id)),
    matchSourceAutosaves:
      given.matchSourceAutosaves ??
      ((token, sources) => matchSourceAutosavesCommand(token, sources)),
    findProjectAutosave:
      given.findProjectAutosave ??
      ((token, file) => findProjectAutosaveCommand(token, file)),
  };

  const readState = createAutosaveStateReader();

  let started: Promise<void> | null = null;
  let token: string | null = null;
  /** True after `close`. */
  let closed = false;
  /** True after an answer that refused the token. */
  let stopped = false;
  /** True while a hold of `suspend` runs. */
  let suspended = false;

  /** The discarded entries: each `<id>` that the page added to the entries to remove. */
  const discarded = new Set<string>();
  /** The entries to remove whose removal did not succeed yet, in the order of their addition. */
  const pending: string[] = [];
  /** The entries to remove whose removal waits in the line or runs. */
  const removalsInLine = new Set<string>();
  /** The series of rule 4 of each entry to remove: the number of failures and its timer. */
  const removalSeries = new Map<string, { count: number; timer: unknown }>();

  /** A new `<id>` that is not discarded and is not `other`. */
  const freshId = (other: string | null): string => {
    for (;;) {
      const id = makeId();
      if (isAutosaveEntryId(id) && !discarded.has(id) && id !== other) {
        return id;
      }
    }
  };

  /** The entry of the project: a new `<id>` at the start of the page. */
  let entry = freshId(null);
  /**
   * Counts the changes of the entry of the project. A command notes it when it starts, and its
   * answer changes the written state only while it is the same.
   */
  let entryEpoch = 0;
  let written: AutosaveWrittenState = NOTHING;
  /**
   * The last refused state (rule 3) with the identity of the project of that state, or null. A
   * refused state belongs to one project, as in the recovery of ADR 073: after an open or a
   * restore, the same content can have a document that the page can make.
   */
  let refused: { readonly state: AutosaveState; readonly identity: number } | null =
    null;
  /**
   * The exception of rule 3: from step 8 until a write to the entry succeeds or the project
   * closes, the page takes the refused state as equal to the written state. It holds for the
   * entry of `epoch` and for the project of `identity`. Each close of the project changes the
   * identity (`installProjectSequenceRule`), so the exception ends with it.
   */
  let keepsRead: { readonly epoch: number; readonly identity: number } | null = null;
  /**
   * The autosave state and the identity of the project at the last store event, to compare only
   * after a change of one of them.
   */
  let seen: { readonly state: AutosaveState; readonly identity: number } = {
    state: NOTHING,
    identity: 0,
  };

  const queue: LineEntry[] = [];
  let running = false;
  /** True while a sync waits in the line. A sync that runs does not count. */
  let syncQueued = false;
  /**
   * True while the sync that waits in the line is one that the autosave test or step 8 put
   * there. A failure of the command before it does not take it out of the line.
   */
  let forcedSync = false;
  /** The step 8 that is open (`beginStep8`), or null. */
  let step8: object | null = null;

  let workTimer: unknown = null;
  let retryTimer: unknown = null;
  /** The number of the answers of the series of the sync so far (rule 4). */
  let retryCount = 0;

  const emptyWaiters = new Set<() => void>();
  let releases: (() => void)[] = [];

  const active = (): boolean => token !== null && !closed && !stopped && !suspended;

  const snapshot = () => ({
    project: project.getState(),
    timeline: timeline.getState(),
    overrides: audioOverrides.getState().overrides,
  });

  const stateOf = (snap: ReturnType<typeof snapshot>): AutosaveState =>
    readState(snap.project, snap.timeline, snap.overrides);

  /**
   * True when `state` is the last refused state of the project of `identity`. A refused state of
   * another identity goes.
   */
  const isRefused = (state: AutosaveState, identity: number): boolean => {
    if (refused !== null && refused.identity !== identity) {
      refused = null;
    }
    return refused !== null && sameAutosaveState(state, refused.state);
  };

  /**
   * True while the exception of rule 3 holds for the project of `identity`. Once it ended, it
   * never holds again for the same entry.
   */
  const keepsReadWork = (identity: number): boolean => {
    if (
      keepsRead !== null &&
      (keepsRead.epoch !== entryEpoch || keepsRead.identity !== identity)
    ) {
      keepsRead = null;
    }
    return keepsRead !== null;
  };

  /** True when the state and the written state differ: always for "not known". */
  const differs = (state: AutosaveState): boolean =>
    written.kind === "notKnown" || !sameAutosaveState(state, written);

  /**
   * True when the sync has a command to send for `state` (rules 1 to 4 with rule 3 of ADR 089). A
   * refused state counts as nothing to keep, or as equal to the written state while the exception
   * holds.
   */
  const differsForSync = (state: AutosaveState, identity: number): boolean => {
    if (isRefused(state, identity)) {
      return keepsReadWork(identity) ? false : differs(NOTHING);
    }
    return differs(state);
  };

  /** The state that rules 1, 2 and 4 use: nothing to keep for a refused state. */
  const effective = (state: AutosaveState, identity: number): AutosaveState =>
    isRefused(state, identity) ? NOTHING : state;

  /** The number to keep, an integer from 1 to 100. */
  const keepCount = (): number => {
    const value = keepCountOf();
    return Number.isSafeInteger(value) && value >= 1 && value <= 100
      ? value
      : autosaveKeepCount(DEFAULT_AUTOSAVE_COUNT);
  };

  /**
   * The work that `write_autosave` sends for `state`, with the document as a save makes it in its
   * steps 1 and 2, or null when the page cannot make it.
   */
  const workOf = (
    state: Extract<AutosaveState, { kind: "work" }>,
    snap: ReturnType<typeof snapshot>,
  ): AutosaveWork | null => {
    if (
      state.file !== null &&
      (state.fileRevision === null || !isProjectFileRevision(state.fileRevision))
    ) {
      return null;
    }
    const built = buildProjectDocument(
      snap.timeline,
      media.getState().sources,
      snap.overrides,
    );
    if (!built.ok || !checkProjectDocument(built.project).ok) {
      return null;
    }
    return {
      file: state.file,
      fileRevision: state.fileRevision,
      proposedPath: state.proposedPath,
      saved: state.saved,
      project: built.project,
    };
  };

  const clearTimer = (handle: unknown): null => {
    if (handle !== null) {
      clock.clearTimeout(handle);
    }
    return null;
  };

  const isEmpty = (): boolean => !running && queue.length === 0;

  const notifyEmpty = (): void => {
    if (!isEmpty()) {
      return;
    }
    const waiters = [...emptyWaiters];
    emptyWaiters.clear();
    for (const waiter of waiters) {
      waiter();
    }
  };

  /** Stops the series of rule 4 of each entry to remove, and keeps their counts. */
  const clearRemovalTimers = (): void => {
    for (const series of removalSeries.values()) {
      series.timer = clearTimer(series.timer);
    }
  };

  /** Drops each entry that waits in the line, and answers it with no command. */
  const drain = (): void => {
    const entries = queue.splice(0, queue.length);
    syncQueued = false;
    forcedSync = false;
    for (const queued of entries) {
      switch (queued.kind) {
        case "remove":
          removalsInLine.delete(queued.id);
          break;
        case "read":
          queued.done(staleRead());
          break;
        case "list":
          queued.done(staleList());
          break;
        default:
          break;
      }
    }
    notifyEmpty();
  };

  /** Stops each timer and subscription, and drops the line. */
  const shutDown = (): void => {
    workTimer = clearTimer(workTimer);
    retryTimer = clearTimer(retryTimer);
    clearRemovalTimers();
    for (const release of releases) {
      release();
    }
    releases = [];
    drain();
  };

  const stop = (): void => {
    stopped = true;
    shutDown();
  };

  const enqueue = (queued: LineEntry): void => {
    queue.push(queued);
    pump();
  };

  /** Puts a sync in the line, when none waits there. While step 8 is open, it does nothing. */
  const enqueueSync = (): void => {
    if (!active() || syncQueued || step8 !== null) {
      return;
    }
    syncQueued = true;
    enqueue({ kind: "sync" });
  };

  /**
   * Puts a sync in the line for the autosave test or for step 8, or marks the sync that waits
   * there as theirs, so that a failure of the command before it does not take it out.
   */
  const enqueueForcedSync = (): void => {
    enqueueSync();
    // A sync that started at once does not wait in the line.
    forcedSync = syncQueued;
  };

  /** Puts the removal of `id` in the line, when it is an entry to remove and none is there. */
  const enqueueRemoval = (id: string): void => {
    if (!active() || !pending.includes(id) || removalsInLine.has(id)) {
      return;
    }
    removalsInLine.add(id);
    enqueue({ kind: "remove", id });
  };

  /**
   * Compares the autosave state with the written state, and acts by rules 1 to 4: nothing to keep
   * puts a sync in the line with no wait, and work to keep starts the wait of 1 second when none
   * runs. While a wait of the series runs, and while step 8 is open, it does nothing.
   */
  const compare = (): void => {
    if (!active() || retryTimer !== null || step8 !== null) {
      return;
    }
    const snap = snapshot();
    const identity = snap.project.identity;
    const raw = stateOf(snap);
    if (!differsForSync(raw, identity)) {
      return;
    }
    if (effective(raw, identity).kind === "nothing") {
      enqueueSync();
      return;
    }
    // A sync that waits sends the state that the line finds when it reaches it.
    if (workTimer === null && !syncQueued) {
      workTimer = clock.setTimeout(() => {
        workTimer = null;
        enqueueSync();
      }, AUTOSAVE_WORK_WAIT_MS);
    }
  };

  /** Takes a sync that waits out of the line. */
  const removeQueuedSync = (): void => {
    const index = queue.findIndex((queued) => queued.kind === "sync");
    if (index >= 0) {
      queue.splice(index, 1);
    }
    syncQueued = false;
    forcedSync = false;
  };

  /**
   * Starts the next wait of the series of the sync (rule 4), when none runs. While it runs no sync
   * goes in the line, so the wait of 1 second stops, and a sync that waits in the line goes out
   * of it: the sync at the end of the series takes their place. A sync of the autosave test or of
   * step 8 that waits in the line stays, and it takes the place of the wait: the series counts
   * the failure, and starts no wait.
   */
  const startSeries = (): void => {
    if (retryTimer !== null || !active()) {
      return;
    }
    workTimer = clearTimer(workTimer);
    if (syncQueued && forcedSync) {
      retryCount += 1;
      return;
    }
    removeQueuedSync();
    const wait = retryWait(retryCount);
    retryCount += 1;
    retryTimer = clock.setTimeout(() => {
      retryTimer = null;
      enqueueSync();
    }, wait);
  };

  /** Ends the series of the sync: a command succeeded. */
  const endSeries = (): void => {
    retryCount = 0;
    retryTimer = clearTimer(retryTimer);
  };

  /**
   * Sends one command for the entry of the project, and takes its answer: the written state, the
   * refused state, the end of the exception of rule 3, the series, and a stale token. `sent` is
   * the state that the command carries, and `identity` the identity of the project of that
   * state. While the command runs, the written state is "not known". The answer of a command
   * that started before a step 8 changes only the series and a stale token.
   */
  const sendChange = async (
    call: () => Promise<AutosaveChangeResult>,
    sent: AutosaveState,
    identity: number,
  ): Promise<void> => {
    const epoch = entryEpoch;
    written = NOT_KNOWN;
    let result: AutosaveChangeResult;
    try {
      result = await call();
    } catch (error) {
      result = rejectedChange(error);
    }
    if (result.status === "staleSession") {
      stop();
      return;
    }
    // `written` for a command that carried nothing does not say what the entry holds.
    const writtenForNothing = result.current === "written" && sent.kind !== "work";
    // Only an answer for the entry of the project now changes the written state, the refused
    // state and the exception of rule 3. A step 8 between the command and its answer made a new
    // entry of the project, also when it chose the same `<id>` again.
    if (epoch === entryEpoch) {
      if (result.current === "written") {
        written = sent.kind === "work" ? sent : NOT_KNOWN;
      } else if (result.current === "nothing") {
        written = NOTHING;
      } else {
        written = NOT_KNOWN;
      }
      if (result.status === "refused" && sent.kind === "work") {
        refused = { state: sent, identity };
      }
      if (result.status === "done" && sent.kind === "work") {
        // A write to the entry succeeded: the exception of rule 3 ends.
        keepsRead = null;
      }
    }
    // The series of rule 4 is the series of the sync: each answer counts in it, also the late
    // answer of a command for the entry before step 8.
    const failure =
      result.status === "failed" || result.status === "notOwner" || writtenForNothing;
    if (failure) {
      startSeries();
    } else if (result.status === "done") {
      endSeries();
    } else {
      // A refused document is neither a failure nor a success: the series keeps its count, and
      // the next sync removes the entry with no wait.
      retryTimer = clearTimer(retryTimer);
    }
  };

  /**
   * The sync: compares now, and sends the command for the state now, or nothing. While step 8 is
   * open it sends nothing: the end of step 8 puts a sync in the line.
   */
  const runSync = async (current: string): Promise<void> => {
    if (step8 !== null) {
      return;
    }
    const snap = snapshot();
    const identity = snap.project.identity;
    const raw = stateOf(snap);
    if (!differsForSync(raw, identity)) {
      return;
    }
    const id = entry;
    if (raw.kind === "work" && !isRefused(raw, identity)) {
      const work = workOf(raw, snap);
      if (work !== null) {
        await sendChange(
          () => clients.writeAutosave(current, id, keepCount(), work),
          raw,
          identity,
        );
        return;
      }
      // Rule 3: the page cannot make the document. The state is refused.
      refused = { state: raw, identity };
      if (!differsForSync(raw, identity)) {
        return;
      }
    }
    // Nothing to keep, or a refused state outside the exception: the entry goes.
    await sendChange(() => clients.removeAutosave(current, id), NOTHING, identity);
  };

  /** Starts the next wait of the series of rule 4 of the entry to remove `id`, when none runs. */
  const startRemovalSeries = (id: string): void => {
    const series = removalSeries.get(id) ?? { count: 0, timer: null };
    removalSeries.set(id, series);
    if (series.timer !== null || !active()) {
      return;
    }
    const wait = retryWait(series.count);
    series.count += 1;
    series.timer = clock.setTimeout(() => {
      series.timer = null;
      enqueueRemoval(id);
    }, wait);
  };

  /** The removal of an entry to remove. A success takes it out of the list. */
  const runRemoval = async (current: string, id: string): Promise<void> => {
    if (!pending.includes(id)) {
      removalsInLine.delete(id);
      return;
    }
    let result: AutosaveChangeResult;
    try {
      result = await clients.removeAutosave(current, id);
    } catch (error) {
      result = rejectedChange(error);
    }
    removalsInLine.delete(id);
    if (result.status === "staleSession") {
      stop();
      return;
    }
    if (result.status === "done") {
      // Also for an entry that is already gone. The entry stays discarded.
      const index = pending.indexOf(id);
      if (index >= 0) {
        pending.splice(index, 1);
      }
      const series = removalSeries.get(id);
      if (series !== undefined) {
        clearTimer(series.timer);
        removalSeries.delete(id);
      }
      return;
    }
    startRemovalSeries(id);
  };

  const runRead = async (current: string, id: string): Promise<AutosaveReadResult> => {
    let result: AutosaveReadResult;
    try {
      result = await clients.readAutosave(current, id);
    } catch (error) {
      result = {
        owner: false,
        status: "failed",
        error: normalizeAutosaveCommandError(error),
      };
    }
    if (result.status === "staleSession") {
      stop();
    }
    return result;
  };

  const runList = async (current: string): Promise<AutosaveListAnswer> => {
    let result: AutosaveListResult;
    try {
      result = await clients.listAutosaves(current);
    } catch (error) {
      result = { ...rejectedEntries(error), complete: false };
    }
    if (result.status === "staleSession") {
      stop();
    }
    return {
      ...result,
      entries: result.entries.filter((e) => !discarded.has(e.id)),
      answeredCount: result.entries.length,
    };
  };

  /** Runs one entry of the line. It never rejects. */
  const execute = async (queued: LineEntry): Promise<void> => {
    const current = token;
    if (current === null || !active()) {
      // The line drops its entries when the controller stops, so this is a guard only.
      if (queued.kind === "remove") {
        removalsInLine.delete(queued.id);
      } else if (queued.kind === "read") {
        queued.done(staleRead());
      } else if (queued.kind === "list") {
        queued.done(staleList());
      }
      return;
    }
    switch (queued.kind) {
      case "sync":
        await runSync(current);
        return;
      case "remove":
        await runRemoval(current, queued.id);
        return;
      case "read":
        queued.done(await runRead(current, queued.id));
        return;
      case "list":
        queued.done(await runList(current));
        return;
    }
  };

  /** Starts the next entry of the line when none runs. A hold keeps the entries that wait. */
  function pump(): void {
    if (running || suspended) {
      return;
    }
    const queued = queue.shift();
    if (queued === undefined) {
      notifyEmpty();
      return;
    }
    if (queued.kind === "sync") {
      // A sync that runs is not a sync that waits: a change from now on can put the next one.
      syncQueued = false;
      forcedSync = false;
    }
    running = true;
    void execute(queued)
      .catch(() => undefined)
      .finally(() => {
        running = false;
        // The page compares after each answer of the line.
        compare();
        pump();
      });
  }

  /** The autosave state and the identity of the project now. */
  const observe = (): { readonly state: AutosaveState; readonly identity: number } => {
    const snap = snapshot();
    return { state: stateOf(snap), identity: snap.project.identity };
  };

  /**
   * Compares after each change of the autosave state, and after each change of the identity of
   * the project: an open, a restore or a close can give the same state, whose refused state of
   * the identity before then goes.
   */
  const onStoreChange = (): void => {
    const now = observe();
    if (now.identity === seen.identity && sameAutosaveState(now.state, seen.state)) {
      return;
    }
    seen = now;
    compare();
  };

  /** Adds `ids` to the entries to remove, as discarded entries, and puts their removals in the line. */
  const discard = (ids: readonly string[]): void => {
    for (const id of ids) {
      // A discarded entry is in the list until its removal succeeds, and its removal waits in
      // the line or for its next try. A second addition changes nothing of that.
      if (discarded.has(id)) {
        continue;
      }
      discarded.add(id);
      pending.push(id);
      enqueueRemoval(id);
    }
  };

  const holdsWork = (): boolean => {
    if (!isEmpty()) {
      return false;
    }
    const snap = snapshot();
    const raw = stateOf(snap);
    return (
      raw.kind === "work" &&
      !isRefused(raw, snap.project.identity) &&
      sameAutosaveState(written, raw)
    );
  };

  const isProjectEntryStale = (): boolean => {
    const raw = stateOf(snapshot());
    // While a command for the entry runs, the written state is "not known".
    const holdsState = sameAutosaveState(written, raw);
    const keptElsewhere = raw.kind === "nothing" || raw.saved;
    return !holdsState && keptElsewhere;
  };

  const start = async (): Promise<void> => {
    if (closed) {
      return;
    }
    let answer: RecoveryStartResult;
    try {
      answer = await clients.startRecovery();
    } catch {
      // No token: the controller sends no command.
      return;
    }
    token = answer.token;
    if (closed || stopped) {
      return;
    }
    releases = [
      timeline.subscribe(onStoreChange),
      audioOverrides.subscribe(onStoreChange),
      project.subscribe(onStoreChange),
    ];
    seen = observe();
    // A hold that started before the token came compares at its end.
    if (suspended) {
      return;
    }
    for (const id of pending) {
      enqueueRemoval(id);
    }
    compare();
  };

  /**
   * Ends a hold of `suspend`: sends the entries that waited, in their order, puts each entry to
   * remove in the line again, and compares.
   */
  const resume = (): void => {
    suspended = false;
    pump();
    if (!active()) {
      return;
    }
    for (const id of pending) {
      enqueueRemoval(id);
    }
    seen = observe();
    compare();
  };

  /** Puts an entry with an answer in the line, or answers at once with no token. */
  function request<T>(
    make: (done: (result: T) => void) => LineEntry,
    idle: () => T,
  ): Promise<T> {
    if (!active()) {
      return Promise.resolve(idle());
    }
    return new Promise<T>((resolve) => {
      enqueue(make(resolve));
    });
  }

  /** Sends a lookup outside the line, and leaves the discarded entries out of its answer. */
  async function lookup<T extends { status: string; entries: E[] }, E>(
    send: (current: string) => Promise<T>,
    fail: (error: unknown) => T,
    idOf: (entry: E) => string,
    idle: () => T,
  ): Promise<T> {
    const current = token;
    if (current === null || !active()) {
      return idle();
    }
    let result: T;
    try {
      result = await send(current);
    } catch (error) {
      result = fail(error);
    }
    if (result.status === "staleSession") {
      stop();
    }
    return {
      ...result,
      entries: result.entries.filter((e) => !discarded.has(idOf(e))),
    };
  }

  /**
   * The end of step 8 (`Step8Change.finish`): the entries to remove of step 8, the new entry of
   * the project, and one sync after those removals.
   */
  const finishStep8 = (choice: Step8Choice, staleAtStart: boolean): string => {
    const replaced = entry;
    const dropped =
      choice.dropped !== null && isAutosaveEntryId(choice.dropped)
        ? choice.dropped
        : null;
    const chosen =
      choice.chosen !== null &&
      isAutosaveEntryId(choice.chosen) &&
      !discarded.has(choice.chosen) &&
      choice.chosen !== dropped
        ? choice.chosen
        : null;
    // A sync that waits in the line, such as the sync of the autosave test of step 2, goes out of
    // it: the removals of step 8 go before the sync of the new entry, so no write of the new entry
    // can prune an entry before the entry that step 8 replaces goes.
    removeQueuedSync();
    const toRemove: string[] = [];
    if ((choice.dontSave || staleAtStart) && chosen !== replaced) {
      toRemove.push(replaced);
    }
    if (dropped !== null && !toRemove.includes(dropped)) {
      toRemove.push(dropped);
    }
    discard(toRemove);
    // The written state of the entry: "not known" for an entry that exists, "nothing" for a new
    // `<id>`. The answer of a command that runs for the entry before is not about this entry.
    entryEpoch += 1;
    entry = chosen ?? freshId(replaced);
    written = chosen === null ? NOTHING : NOT_KNOWN;
    const now = observe();
    keepsRead = { epoch: entryEpoch, identity: now.identity };
    seen = now;
    // One sync with no wait of rule 2 or rule 4, so the choice of step 4 is in the entry directly
    // after the open. The series keeps its count.
    workTimer = clearTimer(workTimer);
    retryTimer = clearTimer(retryTimer);
    enqueueForcedSync();
    return entry;
  };

  return {
    start: () => {
      started ??= start();
      return started;
    },
    token: () => token,
    projectEntry: () => entry,
    autosaveState: () => stateOf(snapshot()),
    writtenState: () => written,
    beginStep8: () => {
      // A step 8 that is still open ends with no change: its `finish` and its `abort` do nothing.
      const bracket = {};
      step8 = bracket;
      const staleAtStart = isProjectEntryStale();
      return {
        staleAtStart,
        finish: (choice) => {
          if (step8 !== bracket) {
            return entry;
          }
          step8 = null;
          return finishStep8(choice, staleAtStart);
        },
        abort: () => {
          if (step8 !== bracket) {
            return;
          }
          step8 = null;
          seen = observe();
          compare();
        },
      };
    },
    addEntriesToRemove: (ids) => {
      discard(ids.filter((id) => isAutosaveEntryId(id) && id !== entry));
    },
    entriesToRemove: () => [...pending],
    isDiscarded: (id) => discarded.has(id),
    discardedEntries: () => new Set(discarded),
    isProjectEntryStale,
    holdsWork,
    runAutosaveTest: <T>(
      read: (holds: boolean) => T,
      maxMs: number = AUTOSAVE_TEST_MAX_MS,
    ): Promise<T> => {
      if (active()) {
        // The test stops the wait of rule 2 or of rule 4 of the sync, and puts a sync in the
        // line at once. The count of the series stays: only a command that succeeds ends it. A
        // failure of the command that runs now does not take that sync out of the line.
        workTimer = clearTimer(workTimer);
        retryTimer = clearTimer(retryTimer);
        enqueueForcedSync();
      }
      return new Promise<T>((resolve, reject) => {
        const finish = (): void => {
          try {
            resolve(read(holdsWork()));
          } catch (error) {
            // The error of the read goes to the caller. A thrown value that is not an Error goes
            // in a new Error.
            reject(error instanceof Error ? error : new Error(String(error)));
          }
        };
        if (isEmpty()) {
          finish();
          return;
        }
        let bound: unknown = null;
        const waiter = (): void => {
          bound = clearTimer(bound);
          finish();
        };
        emptyWaiters.add(waiter);
        bound = clock.setTimeout(() => {
          emptyWaiters.delete(waiter);
          finish();
        }, maxMs);
      });
    },
    quitDiscardList: (dontSaveHolds) => {
      const ids = [...pending];
      if ((dontSaveHolds || isProjectEntryStale()) && !ids.includes(entry)) {
        ids.push(entry);
      }
      return ids;
    },
    readEntry: (id) => request((done) => ({ kind: "read", id, done }), staleRead),
    listEntries: () => request((done) => ({ kind: "list", done }), staleList),
    findProjectAutosave: (file) =>
      lookup<AutosaveFindResult, AutosaveFindResult["entries"][number]>(
        (current) => clients.findProjectAutosave(current, file),
        rejectedEntries,
        (found) => found.id,
        staleEntries,
      ),
    matchSourceAutosaves: (sources) =>
      lookup<AutosaveMatchResult, AutosaveMatchResult["entries"][number]>(
        (current) => clients.matchSourceAutosaves(current, sources),
        rejectedEntries,
        (matched) => matched.summary.id,
        staleEntries,
      ),
    whenLineEmpty: (maxMs) => {
      if (isEmpty()) {
        return Promise.resolve(true);
      }
      return new Promise<boolean>((resolve) => {
        let bound: unknown = null;
        const waiter = (): void => {
          bound = clearTimer(bound);
          resolve(true);
        };
        emptyWaiters.add(waiter);
        bound = clock.setTimeout(() => {
          emptyWaiters.delete(waiter);
          resolve(false);
        }, maxMs);
      });
    },
    isLineEmpty: isEmpty,
    suspend: () => {
      if (closed || stopped || suspended) {
        return () => undefined;
      }
      suspended = true;
      // The subscriptions stay, so the end of the hold needs no new one. While the hold runs,
      // `compare` and each timer do nothing, because the controller is not active, and the line
      // starts no entry. The entries that wait stay in the line: `close` drops them, and the end
      // of the hold sends them in their order.
      workTimer = clearTimer(workTimer);
      retryTimer = clearTimer(retryTimer);
      clearRemovalTimers();
      let ended = false;
      return () => {
        if (ended || closed || stopped) {
          return;
        }
        ended = true;
        resume();
      };
    },
    close: () => {
      if (closed) {
        return;
      }
      closed = true;
      shutDown();
    },
  };
}
