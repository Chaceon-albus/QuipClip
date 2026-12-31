/**
 * The open of a project (ADR 072, "The open of a project", "The check of a source", "The files
 * that the user locates" and "What the open changes").
 *
 * The step shows nothing itself. Its store (`OpenProjectState`) holds what the project dialog
 * shows: the progress, the files to locate, and the error. The dialog calls `locate`, `confirm`
 * and `cancel` of the step.
 *
 * Until step 8 the step changes nothing of the sequence, of the project, of the media store and of
 * the audio overrides. Step 8 changes them as one synchronous block. A cancel stops the step at
 * each moment before step 8, and an answer of a command that arrives after it changes nothing.
 * The permission of the web view and the kept fingerprint of a checked file stay after a cancel,
 * as after each import.
 *
 * Only one open step runs at a time: each request takes a turn in the line of the imports (step
 * 1), so a second request waits for the end of the first one, and each import waits too.
 *
 * ADR 089 changes steps 2, 4 and 8, with the autosave controller of the page:
 *
 * - Step 2 asks when the project has work to lose. It reads the work to lose only at the end of
 *   an autosave test that ended while no save step ran, and it tests for another dialog in that
 *   same step (`confirmWorkToLose`). It also asks when the subtitles have changes that no file has
 *   (ADR 095), because step 8 drops them.
 * - Step 4 sends `find_project_autosave` with the canonical path that `load_project` answered,
 *   and decides with `chooseOpenEntry`. For rule 1 the project dialog asks: Continue Autosave
 *   reads the entry and opens its document with the file bound and the project modified, and
 *   Open Saved File drops the entry and decides again. An open that the match prompt started has
 *   an expected entry, and it goes on as the restore of that entry when the file does not hold it
 *   (`restoresExpectedEntry`).
 * - Step 8 runs inside `beginStep8` and its `finish`, which make the chosen entry the entry of
 *   the project and add the entries to remove. A step 8 that throws calls `abort`.
 *
 * The restore of an entry (ADR 089, "Continue an entry") is the same step with two differences.
 * Step 4 reads the document from the entry with `read_autosave`, not with `load_project`, and each
 * source then has one candidate path. Step 8 leaves the project with no file, with the `file` of
 * the entry, or else its `proposedPath`, as its proposed path, and chooses the entry. A restore
 * that stops before step 8 leaves the entry. The store says that the step is a restore (`mode`).
 *
 * A request can carry the test of a match (`holds`, ADR 089, "The match at an import"). The step
 * runs it when its turn in the line of the imports starts, and in step 2 with the read of work to
 * lose. When it fails, the step stops and changes nothing.
 *
 * An open for an MCP client (`OpenProjectOptions.client`, ADR 121) has no user to answer. Where the open
 * of a user asks, waits or shows an error, this one stops, changes nothing and gives the reason. The
 * project dialog shows only its progress, with Cancel.
 */

import { useStore } from "zustand";
import { createStore, type StoreApi } from "zustand/vanilla";
import {
  audioOverrideStore,
  type AudioOverrideStore,
} from "@/features/media/audioOverrideStore";
import {
  choosableAudioStreamOf,
  overrideOfStream,
  type AudioStreamOverride,
} from "@/features/media/audioStream";
import {
  importMedia as importMediaCommand,
  readSourceRevision as readSourceRevisionCommand,
} from "@/features/media/client";
import { getGeneratedSourceId } from "@/features/media/sourceIdentity";
import type { MediaSourceRevisionDescriptor } from "@/features/media/sourceIdentity";
import { mediaStore, type MediaStore } from "@/features/media/store";
import type {
  ExpectedRevision,
  ImportMediaError,
  ImportMediaResult,
} from "@/features/media/types";
import { normalizeImportMediaError } from "@/features/media/validation";
import type { AutosaveController } from "@/features/recovery/autosaveController";
import {
  chooseOpenEntry,
  restoresExpectedEntry,
} from "@/features/recovery/autosaveDecisions";
import type {
  AutosaveCommandError,
  AutosaveEntrySummary,
  AutosaveFindResult,
  AutosaveReadResult,
} from "@/features/recovery/autosaveTypes";
import { normalizeAutosaveCommandError } from "@/features/recovery/autosaveValidation";
import { generateClipId, runInImportLine } from "@/features/sequence/importClips";
import { sequencePlayback } from "@/features/sequence/playback";
import {
  areSubtitlesListed,
  NO_UNEXPORTED_SUBTITLES,
  type UnexportedSubtitles,
} from "@/features/speech/result/unexported";
import { readUnexportedSubtitles } from "@/features/speech/result/unexportedNow";
import type { SequenceSource } from "@/features/timeline/sequence";
import {
  checkSequenceLoad,
  type SequenceLoadProblem,
} from "@/features/timeline/sequenceLoad";
import {
  generateSegmentId,
  timelineStore,
  type TimelineStore,
} from "@/features/timeline/store";
import type { Clip, PersistedSource, Project, SequenceSegment } from "@/types/project";
import { loadProject as loadProjectCommand } from "./client";
import { checkProjectDocument, projectContentOf } from "./document";
import {
  confirmWorkToLose,
  hasWorkToLoseNow,
  type DropContentAnswer,
  type DropContentLoss,
  type WorkToLoseRead,
  type WorkToLoseResult,
} from "./dropContent";
import { directoryOfPath, fileNameOfPath, siblingPath } from "./paths";
import type { ProjectSaveError, ProjectSaveStep } from "./saveStep";
import { projectStore, type ProjectStore } from "./store";
import type { LoadProjectResult, ProjectCommandError } from "./types";
import { normalizeProjectCommandError } from "./validation";

/** A fact of a file that does not read as its entry says (ADR 072, "The check of a source"). */
export type SourceFact =
  | "videoStreamIndex"
  | "videoTimeBase"
  | "videoStartPts"
  | "videoEndPts"
  | "audioStream";

/** Why a candidate file is not the file of its source. */
export type SourceCheckFailure =
  /** The path names no file: `pathNotFound`, `pathNotFile` or `invalidPath`. */
  | { readonly kind: "absent" }
  /** The file is another revision: `revisionMismatch`. The dialog says that the file changed. */
  | { readonly kind: "changed" }
  /** The import failed with another error. The file cannot be used. */
  | { readonly kind: "importFailed"; readonly error: ImportMediaError }
  /** The file does not read as the entry says. The file cannot be used. */
  | { readonly kind: "readsOtherwise"; readonly fact: SourceFact };

/** One row of the list of the project dialog: a source that was not found at its first check. */
export interface OpenSourceRow {
  /** The `id` of the entry in the document, which `locate` takes. */
  readonly entryId: string;
  /** The name of the file of the entry: the last part of its `path`. */
  readonly fileName: string;
  /** The `path` of the entry in the document. */
  readonly documentPath: string;
  /** The path of the file that holds, or null while the row is not found. */
  readonly foundPath: string | null;
  /** The reason while the row is not found, or null when it is found. */
  readonly failure: SourceCheckFailure | null;
}

/** Why an open step does not change the session. */
export type OpenProjectError =
  /** `load_project` failed. */
  | { readonly kind: "loadFailed"; readonly error: ProjectCommandError }
  /**
   * The read of an entry with `read_autosave` did not give a document (ADR 089, step 4 of a
   * restore, and Continue Autosave). `error` is the error of the answer, or null for `notOwner`
   * and `staleSession`.
   */
  | {
      readonly kind: "autosaveReadFailed";
      readonly status: "notOwner" | "staleSession" | "failed";
      readonly error: AutosaveCommandError | null;
    }
  /** The document fails the rules of the sequence (step 4, `checkProjectDocument`). */
  | { readonly kind: "documentRefused"; readonly problem: SequenceLoadProblem }
  /**
   * Two entries give the same revision, and they differ in a field other than `id`, `path` and
   * `relPath` ("The check of a source").
   */
  | { readonly kind: "entriesDiffer"; readonly entryIds: readonly [string, string] }
  /** The sequence with the facts of the sources of this session fails its test (step 7). */
  | { readonly kind: "sequenceRefused"; readonly problem: SequenceLoadProblem };

/** What the project dialog shows. */
export type OpenProjectPhase =
  /** No dialog. */
  | { readonly kind: "idle" }
  /**
   * `load_project`, `find_project_autosave`, or the read of an entry, runs. `autosave` is true
   * while Continue Autosave reads the entry of a project file that the step already read (ADR
   * 089): the mode stays `open`, and the dialog says that it reads the autosave, not the file.
   */
  | { readonly kind: "loading"; readonly autosave?: true }
  /**
   * Rule 1 of step 4 (ADR 089): the project file has `entry`, an autosave that is not saved and
   * that is on the version that the step read. The dialog names the time of the entry, and asks
   * with Continue Autosave (`continueAutosave`), Open Saved File (`openSavedFile`) and Cancel.
   */
  | { readonly kind: "autosave"; readonly entry: AutosaveEntrySummary }
  /**
   * The step checks a source: `sources` in step 5, `revisions` in step 7. `current` counts from 1
   * to `total`, and `fileName` names the file of that source.
   */
  | {
      readonly kind: "checking";
      readonly stage: "sources" | "revisions";
      readonly current: number;
      readonly total: number;
      readonly fileName: string;
    }
  /**
   * The list of the files to locate (step 6). `busy` is true while the step checks a located file,
   * and Locate and Open do nothing then. `canOpen` is true when each row is found and nothing is
   * busy: the Open button.
   */
  | {
      readonly kind: "locating";
      readonly rows: readonly OpenSourceRow[];
      readonly busy: boolean;
      readonly canOpen: boolean;
    }
  /** The step stopped with an error. Close of the dialog is `cancel`. */
  | { readonly kind: "failed"; readonly error: OpenProjectError };

/** The phase while Continue Autosave reads the entry of rule 1 (ADR 089). */
const CONTINUE_LOADING: OpenProjectPhase = { kind: "loading", autosave: true };

/**
 * `open` for the open of a project file, `restore` for the restore of an entry (ADR 089). An open
 * that goes on as the restore of its expected entry becomes `restore` at that moment.
 */
export type OpenProjectMode = "open" | "restore";

/** Public state of the open step store. */
export interface OpenProjectState {
  readonly phase: OpenProjectPhase;
  /**
   * While the dialog shows: the path that the open step received, or for a restore the `file` of
   * the entry, or else its `proposedPath`. Null otherwise, and for an entry with neither.
   */
  readonly projectPath: string | null;
  /** Whether the step that the dialog shows is an open or a restore. `open` while idle. */
  readonly mode: OpenProjectMode;
}

/** The store of what the project dialog shows. */
export type OpenProjectStore = StoreApi<OpenProjectState>;

const IDLE: OpenProjectState = {
  phase: { kind: "idle" },
  projectPath: null,
  mode: "open",
};

/** Creates a store of what the project dialog shows, in its idle state. */
export function createOpenProjectStore(): OpenProjectStore {
  return createStore<OpenProjectState>()(() => IDLE);
}

/** Why an open for a client stopped, where the open of a user asks or lets the user locate a file. */
export type ClientOpenRefusal =
  /**
   * The project has changes to save, clips with no project file, or a pending In. An autosave that
   * holds them does not count.
   */
  | "unsavedChanges"
  /** Subtitles have changes that no file has (ADR 095). */
  | "unsavedSubtitleChanges"
  /** The project file has an autosave with changes that are not saved (ADR 089, rule 1 of step 4). */
  | "autosaveConflict"
  /** The load named no file for a source, or the file is gone. */
  | "sourceMissing"
  /** The file of a source is not the one that the project saved. */
  | "sourceChanged"
  /** The file of a source did not import. */
  | "sourceUnreadable";

/** The result of an open step. */
export type OpenProjectResult =
  /** Step 8 changed the session. */
  | { readonly status: "opened"; readonly path: string }
  /**
   * Step 8 changed the session as the restore of the expected entry of the open (ADR 089): the
   * file did not hold the entry, or the read of the file failed.
   */
  | { readonly status: "restored" }
  /** The user or the quit canceled the step before step 8. */
  | { readonly status: "canceled" }
  /**
   * The match of the request did not hold at the start of its turn or in step 2 (ADR 089), so the
   * step changed nothing.
   */
  | { readonly status: "stale" }
  /**
   * Another dialog of the window was open at step 2, before the prompt or after a save that the
   * prompt ran, so the step changed nothing.
   */
  | { readonly status: "blocked" }
  /**
   * The prompt of step 2 stopped the step. `saveError` is the error of the save that the prompt
   * ran, for the caller to show, or null.
   */
  | { readonly status: "stopped"; readonly saveError: ProjectSaveError | null }
  /** Only for a client: the step would need an answer of the user, so it changed nothing. */
  | { readonly status: "refused"; readonly reason: ClientOpenRefusal }
  /** The step failed, and the user closed the dialog that showed the error. A client gets no dialog. */
  | { readonly status: "failed"; readonly error: OpenProjectError };

/** Who canceled an open step or a restore: Cancel of the user, or a request to quit. */
export type OpenCancelReason = "user" | "quit";

/** The result of a restore (ADR 089, "Continue an entry"). */
export type RestoreProjectResult =
  /** Step 8 changed the session, and chose the entry. */
  | { readonly status: "restored" }
  /**
   * A cancel stopped the restore before step 8, or a quit closed its error view. `by` says who
   * canceled it.
   */
  | { readonly status: "canceled"; readonly by: OpenCancelReason }
  /** Another dialog of the window was open at step 2, as for an open. */
  | { readonly status: "blocked" }
  /** The match of the request did not hold, as for an open. */
  | { readonly status: "stale" }
  /** The prompt of step 2 stopped the restore, as for an open. */
  | { readonly status: "stopped"; readonly saveError: ProjectSaveError | null }
  /** The restore failed, and the user closed the dialog that showed the error. */
  | { readonly status: "failed"; readonly error: OpenProjectError };

/** The entry that a restore reads: its `<id>`, and its `file` and `proposedPath` for the dialog. */
export type RestoreEntry = Pick<AutosaveEntrySummary, "id" | "file" | "proposedPath">;

/** The parts of an open for an MCP client (ADR 121). */
export interface ClientOpen {
  /** The folder that must hold each source. The import of a source tests it again. */
  readonly inputRoot: string;
  /**
   * Reads the project file, in place of `loadProject` of the step. The step checks only the
   * candidates of this answer, and never the `path` that the document has. Each candidate must be a
   * canonical path, because the import of the file must answer the same path.
   */
  readonly loadProject: (path: string) => Promise<LoadProjectResult>;
  /** True while other work of the page would be lost or canceled by the open. Read in step 2. */
  readonly isBusy: () => boolean;
  /**
   * Runs `change`, the whole step 8, in the same call, and answers true. Answers false and runs
   * nothing when the project is not the one of the request any more.
   */
  readonly commit: (change: () => void) => boolean;
}

/** The options of the open of a project file. */
export interface OpenProjectOptions {
  /** Set for an open for an MCP client. `expected` has no effect then. */
  readonly client?: ClientOpen;
  /**
   * The expected entry of an open that Continue of the match prompt started (ADR 089). Step 4
   * goes on as the restore of this entry when the read of the file failed, when `load_project`
   * answered another path than its `file`, or when it is not on the version that the step read.
   */
  readonly expected?: AutosaveEntrySummary;
  /**
   * The test of the match of the request (ADR 089): true while the content of the project and the
   * identifiers of the clips are the ones that the match kept. The step runs it when its turn
   * starts and in step 2, and it stops with `stale` when the test fails.
   */
  readonly holds?: () => boolean;
}

/** The options of the restore of an entry. */
export interface RestoreProjectOptions {
  /** The test of the match of the request, as for an open (`OpenProjectOptions.holds`). */
  readonly holds?: () => boolean;
}

/** The parts of the autosave controller that the open step uses (ADR 089). */
export type OpenStepAutosave = Pick<
  AutosaveController,
  | "runAutosaveTest"
  | "projectEntry"
  | "isDiscarded"
  | "findProjectAutosave"
  | "readEntry"
  | "beginStep8"
>;

/** The dependencies of the open step. */
export interface ProjectOpenDependencies {
  /**
   * The save step of the page, for step 2 and its save prompt. Step 2 reads the work to lose only
   * at the end of an autosave test that ended while no save step ran (`isRunning`).
   */
  readonly saveStep: Pick<ProjectSaveStep, "save" | "whenIdle" | "isRunning">;
  /** Shows the prompt that names `loss` (ADR 072, "Before the content is dropped"; ADR 095). */
  readonly ask: (loss: DropContentLoss) => Promise<DropContentAnswer>;
  /**
   * True while another dialog of the window is open (step 2). The step tests it at the end of
   * each autosave test, in the same step as the read of the work to lose.
   */
  readonly isOtherDialogOpen: () => boolean;
  /**
   * The autosave controller of the page (ADR 089): the autosave test of step 2, the entries of a
   * project file and the read of an entry in step 4, and the bracket of step 8.
   */
  readonly autosave: OpenStepAutosave;
  /** The file dialog of the system for "Locate…": one file, or null when the user cancels. */
  readonly pickFile: (defaultDirectory: string | null) => Promise<string | null>;
  /**
   * Makes a waiting open step of the export stale (`staleExportOpenStep`, step 2). The step calls
   * it before the prompt, and again directly before the project dialog shows.
   */
  readonly staleExportOpenStep: () => void;
  readonly loadProject?: (path: string) => Promise<LoadProjectResult>;
  /** Imports one source. It gets `inputRoot` only in an open for a client. */
  readonly importMedia?: (
    path: string,
    expected: ExpectedRevision,
    inputRoot?: string,
  ) => Promise<ImportMediaResult>;
  /** Reads the revision of one source. It gets `inputRoot` only in an open for a client. */
  readonly readSourceRevision?: (
    path: string,
    expected: ExpectedRevision,
    inputRoot?: string,
  ) => Promise<MediaSourceRevisionDescriptor>;
  readonly timeline?: TimelineStore;
  readonly media?: MediaStore;
  readonly audioOverrides?: AudioOverrideStore;
  readonly project?: ProjectStore;
  /**
   * True when the project has work to lose now, with `holds`, the result of the autosave test
   * that ended in the same step (ADR 089). Defaults to `hasWorkToLoseNow`.
   */
  readonly workToLose?: (holds: boolean) => boolean;
  /**
   * The subtitles that have changes that no file has now (ADR 095). Defaults to
   * `readUnexportedSubtitles`.
   */
  readonly unexportedSubtitles?: () => UnexportedSubtitles;
  /** Stops the playback. Defaults to the pause of the sequence playback. */
  readonly pausePlayback?: () => void;
  /** Drops each seek that waits. Defaults to `sequencePlayback.dropNavigation`. */
  readonly dropNavigation?: () => void;
  /**
   * Resets the playback store: a seek that waits, the destination of a pending seek, the target
   * of a replacement of the element and a play intent go, and the element detaches. Defaults to
   * the reset of the sequence playback.
   */
  readonly resetPlayback?: () => void;
  /** Runs a task as one turn in the line of the imports. Defaults to `runInImportLine`. */
  readonly runInImportLine?: <T>(task: () => Promise<T>) => Promise<T>;
  readonly generateClipId?: () => string;
  readonly generateSegmentId?: () => string;
  /** The store of the dialog. Defaults to a new store. */
  readonly store?: OpenProjectStore;
}

/** The open step of a page. */
export interface ProjectOpenStep {
  /** The store of what the project dialog shows. */
  readonly store: OpenProjectStore;
  /**
   * Opens the project file at `path` (steps 1 to 8), with the expected entry and the test of a
   * match of `options` (ADR 089).
   */
  readonly open: (
    path: string,
    options?: OpenProjectOptions,
  ) => Promise<OpenProjectResult>;
  /**
   * Restores `entry` (ADR 089, "Continue an entry"): the steps of an open, with the read of the
   * entry with `read_autosave` in step 4. Step 8 leaves the project with no file, with the `file`
   * of the entry that the read gave, or else its `proposedPath`, as its proposed path, and makes
   * the entry the entry of the project.
   */
  readonly restore: (
    entry: RestoreEntry,
    options?: RestoreProjectOptions,
  ) => Promise<RestoreProjectResult>;
  /**
   * Continue Autosave of the question of rule 1 (ADR 089): the step reads the entry, and opens its
   * document with the file of the project. Answers false, and does nothing, while the dialog does
   * not ask.
   */
  readonly continueAutosave: () => boolean;
  /**
   * Open Saved File of the question of rule 1 (ADR 089): the step drops the entry, which step 8
   * removes, and decides again with rules 2 to 4. Answers false, and does nothing, while the
   * dialog does not ask.
   */
  readonly openSavedFile: () => boolean;
  /**
   * "Locate…" of a row: shows the file dialog, and checks the chosen file (`locateFile`). It holds
   * the locate operation from before the dialog until the end of the checks, so another `locate`,
   * `locateFile` or `confirm` does nothing and answers false meanwhile. A dialog that the user
   * cancels, or that fails, releases the hold, and the row stays. Answers true when the row is
   * found afterward, and false when it did nothing or the row is not found.
   */
  readonly locate: (entryId: string) => Promise<boolean>;
  /**
   * Checks `path` as a candidate of the row of `entryId` (step 6). When the file holds, the row is
   * found, and the step tries, for each other row that is not found, the file with the name of
   * that row in the directory of the file. When it does not hold, the row shows the result of that
   * file. Answers true when the row is found afterward, and false when another locate operation
   * holds the step, outside the locating phase, or when the row is not found.
   */
  readonly locateFile: (entryId: string, path: string) => Promise<boolean>;
  /**
   * The Open button: continues with step 7 while `canOpen` is true. Answers false, and does
   * nothing, otherwise, as while a locate operation holds the step.
   */
  readonly confirm: () => boolean;
  /**
   * Cancel of the dialog, and close of the error view. It stops the open step that runs and each
   * request that waits for its turn, before step 8. The quit calls it before it tests the project.
   * `reason` is `user` when absent. A restore that a cancel stopped answers it in its result; an
   * open does not. In the error view of a restore, `quit` gives `canceled` by a quit, and `user`
   * gives `failed`.
   */
  readonly cancel: (reason?: OpenCancelReason) => void;
  /** True while an open step runs before step 8, or a request waits for its turn. */
  readonly isOpening: () => boolean;
}

/** The import errors that say that the path names no file. */
const ABSENT_CODES: ReadonlySet<string> = new Set([
  "pathNotFound",
  "pathNotFile",
  "invalidPath",
]);

/** The result of a failed import or revision read as the failure of a candidate. */
function failureOfError(error: unknown): SourceCheckFailure {
  const normalized = normalizeImportMediaError(error);
  if (ABSENT_CODES.has(normalized.code)) {
    return { kind: "absent" };
  }
  if (normalized.code === "revisionMismatch") {
    return { kind: "changed" };
  }
  return { kind: "importFailed", error: normalized };
}

/** What a client gets for a source that was not found with `failure`. */
function sourceRefusalOf(failure: SourceCheckFailure | null): ClientOpenRefusal {
  switch (failure?.kind) {
    case "changed":
    case "readsOtherwise":
      return "sourceChanged";
    case "importFailed":
      return "sourceUnreadable";
    default:
      return "sourceMissing";
  }
}

/** The revision that the entry expects: its size, its time and its fingerprint. */
function expectedOf(entry: PersistedSource): ExpectedRevision {
  const expected: ExpectedRevision = { size: entry.size, mtime: entry.mtime };
  if (entry.fingerprint !== undefined) {
    expected.fingerprint = {
      start: entry.fingerprint.start,
      fnv1a64: entry.fingerprint.fnv1a64,
    };
  }
  return expected;
}

/** A file that holds for its entry: the media of the session and the override of the entry. */
interface HeldSource {
  readonly media: ImportMediaResult;
  readonly override: AudioStreamOverride | undefined;
}

/**
 * Tests whether `media` reads as `entry` says ("The check of a source"), and gives the media that
 * the session takes. For an entry with a fingerprint, the session takes the `videoEndPts` of the
 * entry, and the value of the new probe has no effect.
 */
function readAsEntry(
  entry: PersistedSource,
  media: ImportMediaResult,
): HeldSource | SourceFact {
  const probe = media.probe;
  if (probe.videoStreamIndex !== entry.videoStreamIndex) {
    return "videoStreamIndex";
  }
  if (
    probe.videoTimeBase.n !== entry.videoTimeBase.n ||
    probe.videoTimeBase.d !== entry.videoTimeBase.d
  ) {
    return "videoTimeBase";
  }
  if (probe.videoStartPts !== entry.videoStartPts) {
    return "videoStartPts";
  }
  if (entry.fingerprint === undefined && probe.videoEndPts !== entry.videoEndPts) {
    return "videoEndPts";
  }
  let override: AudioStreamOverride | undefined;
  if (entry.audioStreamIndex !== undefined) {
    const stream = choosableAudioStreamOf(probe, entry.audioStreamIndex);
    if (stream === null) {
      return "audioStream";
    }
    override = overrideOfStream(stream);
  }
  return {
    media:
      entry.fingerprint === undefined
        ? media
        : { ...media, probe: { ...probe, videoEndPts: entry.videoEndPts } },
    override,
  };
}

/** True when two fingerprints, or their absence, are equal. */
function sameFingerprint(a: PersistedSource, b: PersistedSource): boolean {
  return a.fingerprint === undefined || b.fingerprint === undefined
    ? a.fingerprint === b.fingerprint
    : a.fingerprint.start === b.fingerprint.start &&
        a.fingerprint.fnv1a64 === b.fingerprint.fnv1a64;
}

function sameRational(
  a: PersistedSource["avgFrameRate"],
  b: PersistedSource["avgFrameRate"],
): boolean {
  return a === null || b === null ? a === b : a.n === b.n && a.d === b.d;
}

/**
 * True when two entries are equal in each field but `id`, `path` and `relPath` ("The check of a
 * source"): two entries that give one revision must say the same of it.
 */
export function entriesAgree(a: PersistedSource, b: PersistedSource): boolean {
  return (
    a.size === b.size &&
    a.mtime === b.mtime &&
    a.videoStreamIndex === b.videoStreamIndex &&
    sameRational(a.videoTimeBase, b.videoTimeBase) &&
    a.videoStartPts === b.videoStartPts &&
    a.videoEndPts === b.videoEndPts &&
    a.videoDurationTicks === b.videoDurationTicks &&
    a.approximateDurationSeconds === b.approximateDurationSeconds &&
    sameRational(a.avgFrameRate, b.avgFrameRate) &&
    sameRational(a.rFrameRate, b.rFrameRate) &&
    a.reportedFrameCount === b.reportedFrameCount &&
    a.audioStreamIndex === b.audioStreamIndex &&
    sameFingerprint(a, b)
  );
}

/** The sequence source of the media of the session, with its session id. */
function sequenceSourceOf(id: string, media: ImportMediaResult): SequenceSource {
  return {
    id,
    videoTimeBase: { n: media.probe.videoTimeBase.n, d: media.probe.videoTimeBase.d },
    videoStartPts: media.probe.videoStartPts,
    videoEndPts: media.probe.videoEndPts,
    videoDurationTicks: media.probe.videoDurationTicks,
    approximateDurationSeconds: media.probe.approximateDurationSeconds,
    ...(media.probe.audioOnly === true ? { audioOnly: true } : {}),
  };
}

/** The state of one source of the document that a clip names. */
interface Row {
  readonly entry: PersistedSource;
  readonly candidates: readonly string[];
  /** The file that holds, with the id of the session for its revision, or null. */
  found: (HeldSource & { readonly sourceId: string; readonly located: boolean }) | null;
  failure: SourceCheckFailure | null;
  /** True from the first time the row was not found: the list of the dialog shows it. */
  listed: boolean;
}

/** True when the row has a file. A call, so a check after an await reads the row again. */
function isFound(row: Row): boolean {
  return row.found !== null;
}

/**
 * What the main flow of a step waits for: in the locating phase, and at the question of rule 1 of
 * step 4 (ADR 089).
 */
type Action =
  | { readonly kind: "confirm" }
  | { readonly kind: "cancel" }
  | { readonly kind: "continueAutosave" }
  | { readonly kind: "openSavedFile" }
  | { readonly kind: "failed"; readonly error: OpenProjectError };

/**
 * What a step opens: a project file, with its expected entry or null, or an entry to restore.
 * `holds` is the test of the match of the request, or null.
 */
type OpenSource =
  | {
      readonly kind: "file";
      readonly path: string;
      readonly expected: AutosaveEntrySummary | null;
      readonly holds: (() => boolean) | null;
      readonly client: ClientOpen | null;
    }
  | {
      readonly kind: "restore";
      readonly entry: RestoreEntry;
      readonly holds: (() => boolean) | null;
    };

/** The document of step 4 and the candidate paths of each of its sources. */
interface ReadDocument {
  readonly project: Project;
  readonly candidates: readonly (readonly string[])[];
}

/** What step 8 gives the project, after a step 4 that gave a document (ADR 089). */
type ReadTarget =
  /** The file of an open. */
  | {
      readonly target: "file";
      /** The canonical path of the project file that `load_project` answered. */
      readonly path: string;
      /** The revision of the bytes that `load_project` read. */
      readonly revision: string;
      /** True after Continue Autosave: the project is modified after step 8. */
      readonly continued: boolean;
    }
  /**
   * No file: the restore of an entry, and an open that goes on as the restore of its expected
   * entry. `path` is the proposed path: the `file` of the entry, or else its `proposedPath`.
   */
  | { readonly target: "restore"; readonly path: string | null };

/** The result of step 4: the document, the error that the dialog shows, or the refusal for a client. */
type ReadOutcome =
  | (ReadTarget & {
      readonly ok: true;
      readonly document: ReadDocument;
      /** The entry that step 4 chose, or null for a new `<id>` (ADR 089). */
      readonly chosen: string | null;
      /** The entry that the user dropped with Open Saved File, or null. */
      readonly dropped: string | null;
    })
  | { readonly ok: false; readonly error: OpenProjectError }
  | { readonly ok: false; readonly refusal: ClientOpenRefusal };

/** How one step ended. `open` and `restore` give the result of their entry from it. */
type StepOutcome =
  /**
   * Step 8 changed the session. `path` is the canonical path of the project file of an open, and
   * null when step 8 gave the project no file.
   */
  | { readonly status: "changed"; readonly path: string | null }
  | { readonly status: "canceled"; readonly by: OpenCancelReason }
  | { readonly status: "blocked" }
  | { readonly status: "stale" }
  | { readonly status: "stopped"; readonly saveError: ProjectSaveError | null }
  /** Only an open for a client. */
  | { readonly status: "refused"; readonly reason: ClientOpenRefusal }
  /** `closedBy` says who closed the error view: a cancel of the user, or of a quit. */
  | {
      readonly status: "failed";
      readonly error: OpenProjectError;
      readonly closedBy: OpenCancelReason;
    };

/** One open step from its turn to its end. */
interface Session {
  /** The client of the open, or null for a step of the user. */
  readonly client: ClientOpen | null;
  canceled: boolean;
  /** Who canceled the step, or null while it was not canceled. */
  cancelReason: OpenCancelReason | null;
  busy: boolean;
  rows: Row[];
  /** Settles the wait of the main flow, or null while it does not wait. */
  settle: ((action: Action) => void) | null;
  /** An action that came while the main flow did not wait. */
  queued: Action | null;
  /** Ends the turn of the session at once, for a cancel. */
  stop: (() => void) | null;
}

/** An open request that waits for its turn in the line. */
interface WaitingRequest {
  readonly cancel: (by: OpenCancelReason) => void;
}

/**
 * The proposed path of the project after the restore of `entry` (ADR 089, "Continue an entry"):
 * the `file` of the entry, or else its `proposedPath`.
 */
function restorePathOf(
  entry: Pick<AutosaveEntrySummary, "file" | "proposedPath">,
): string | null {
  return entry.file ?? entry.proposedPath;
}

/** The canceled outcome of `current`, with the reason of its cancel. */
function canceledOf(current: Session): StepOutcome {
  return { status: "canceled", by: current.cancelReason ?? "user" };
}

/** Creates an open step over the commands and the stores of `dependencies`. */
export function createProjectOpenStep(
  dependencies: ProjectOpenDependencies,
): ProjectOpenStep {
  const store = dependencies.store ?? createOpenProjectStore();
  const timeline = dependencies.timeline ?? timelineStore;
  const media = dependencies.media ?? mediaStore;
  const audioOverrides = dependencies.audioOverrides ?? audioOverrideStore;
  const project = dependencies.project ?? projectStore;
  const loadProject = dependencies.loadProject ?? ((path) => loadProjectCommand(path));
  const importMedia =
    dependencies.importMedia ??
    ((path: string, expected: ExpectedRevision, inputRoot?: string) =>
      inputRoot === undefined
        ? importMediaCommand(path, expected)
        : importMediaCommand(path, expected, { inputRoot }));
  const readSourceRevision =
    dependencies.readSourceRevision ??
    ((path: string, expected: ExpectedRevision, inputRoot?: string) =>
      inputRoot === undefined
        ? readSourceRevisionCommand(path, expected)
        : readSourceRevisionCommand(path, expected, { inputRoot }));
  const autosave = dependencies.autosave;
  const workToLose =
    dependencies.workToLose ??
    ((holds: boolean) =>
      hasWorkToLoseNow(holds, { timeline, audioOverrides, project }));
  const unexportedSubtitles =
    dependencies.unexportedSubtitles ??
    (() => readUnexportedSubtitles({ timeline, media }));
  const pausePlayback =
    dependencies.pausePlayback ?? (() => sequencePlayback.store.getState().pause());
  const dropNavigation =
    dependencies.dropNavigation ?? (() => sequencePlayback.dropNavigation());
  const resetPlayback =
    dependencies.resetPlayback ?? (() => sequencePlayback.store.getState().reset());
  const runTurn = dependencies.runInImportLine ?? runInImportLine;
  const nextClipId = dependencies.generateClipId ?? generateClipId;
  const nextSegmentId = dependencies.generateSegmentId ?? generateSegmentId;

  /** Counts the cancels, so a request that waits for its turn sees a cancel. */
  let epoch = 0;
  const waiting = new Set<WaitingRequest>();
  let session: Session | null = null;

  const alive = (current: Session): boolean => !current.canceled && session === current;

  const publishRows = (current: Session): void => {
    const rows = current.rows
      .filter((row) => row.listed)
      .map((row): OpenSourceRow => ({
        entryId: row.entry.id,
        fileName: fileNameOfPath(row.entry.path),
        documentPath: row.entry.path,
        foundPath: row.found === null ? null : row.found.media.path,
        failure: row.found === null ? row.failure : null,
      }));
    store.setState({
      phase: {
        kind: "locating",
        rows,
        busy: current.busy,
        canOpen: !current.busy && current.rows.every((row) => row.found !== null),
      },
    });
  };

  const signal = (current: Session, action: Action): void => {
    if (current.settle !== null) {
      const settle = current.settle;
      current.settle = null;
      settle(action);
    } else {
      current.queued = action;
    }
  };

  const waitForAction = (current: Session): Promise<Action> => {
    if (current.queued !== null) {
      const action = current.queued;
      current.queued = null;
      return Promise.resolve(action);
    }
    return new Promise((resolve) => {
      current.settle = resolve;
    });
  };

  /** Checks one candidate path of a row. `client` is the client of the open, or null. */
  const checkCandidate = async (
    entry: PersistedSource,
    path: string,
    client: ClientOpen | null = null,
  ): Promise<HeldSource | SourceCheckFailure> => {
    let imported: ImportMediaResult;
    try {
      imported = await (client === null
        ? importMedia(path, expectedOf(entry))
        : importMedia(path, expectedOf(entry), client.inputRoot));
    } catch (error) {
      return failureOfError(error);
    }
    // The load gave the canonical path of a file that the client can read. A link that took its place
    // after the load can lead to another file.
    if (client !== null && imported.path !== path) {
      return { kind: "changed" };
    }
    const read = readAsEntry(entry, imported);
    return typeof read === "string" ? { kind: "readsOtherwise", fact: read } : read;
  };

  /**
   * Records the file that holds for `row`. Answers the error when another found row gives the same
   * revision and its entry says another thing of it.
   */
  const recordFound = (
    current: Session,
    row: Row,
    held: HeldSource,
    located: boolean,
  ): OpenProjectError | null => {
    const sourceId = getGeneratedSourceId(held.media);
    if (sourceId === null) {
      row.found = null;
      row.failure = {
        kind: "importFailed",
        error: normalizeImportMediaError(new Error("no revision")),
      };
      return null;
    }
    for (const other of current.rows) {
      if (
        other !== row &&
        other.found !== null &&
        other.found.sourceId === sourceId &&
        !entriesAgree(other.entry, row.entry)
      ) {
        return { kind: "entriesDiffer", entryIds: [other.entry.id, row.entry.id] };
      }
    }
    row.found = {
      media: held.media,
      override: held.override,
      sourceId,
      // A file that the user located at another path makes the project modified.
      located: located && held.media.path !== row.entry.path,
    };
    row.failure = null;
    return null;
  };

  /** Shows the error, and waits for the close of the dialog. A client gets the error at once. */
  const fail = async (
    current: Session,
    error: OpenProjectError,
  ): Promise<StepOutcome> => {
    if (!alive(current)) {
      return canceledOf(current);
    }
    if (current.client !== null) {
      return { status: "failed", error, closedBy: "user" };
    }
    store.setState({ phase: { kind: "failed", error } });
    await waitForAction(current);
    // `cancel` notes its reason before it closes the error view.
    return { status: "failed", error, closedBy: current.cancelReason ?? "user" };
  };

  /** Step 7, first part: each file is its revision again. False when one is not. */
  const verifyRevisions = async (current: Session): Promise<boolean> => {
    let ok = true;
    for (const [index, row] of current.rows.entries()) {
      const found = row.found;
      if (found === null) {
        ok = false;
        continue;
      }
      store.setState({
        phase: {
          kind: "checking",
          stage: "revisions",
          current: index + 1,
          total: current.rows.length,
          fileName: fileNameOfPath(row.entry.path),
        },
      });
      let revision: MediaSourceRevisionDescriptor;
      try {
        const expected = expectedOf(row.entry);
        // A link can take the place of the file after its import, so the folder is checked again.
        revision = await (current.client === null
          ? readSourceRevision(found.media.path, expected)
          : readSourceRevision(found.media.path, expected, current.client.inputRoot));
      } catch (error) {
        if (!alive(current)) {
          return false;
        }
        row.found = null;
        row.failure = failureOfError(error);
        row.listed = true;
        ok = false;
        continue;
      }
      if (!alive(current)) {
        return false;
      }
      // The canonical path of another file, as a link that names another file now with the same
      // size and time: the file changed.
      if (revision.path !== found.media.path) {
        row.found = null;
        row.failure = { kind: "changed" };
        row.listed = true;
        ok = false;
      }
    }
    return ok;
  };

  /** The sequence that step 8 makes, with new identifiers. */
  const buildSession = (current: Session, loaded: ReadDocument) => {
    const byEntry = new Map(current.rows.map((row) => [row.entry.id, row]));
    const sourceOf = (entryId: string): string =>
      byEntry.get(entryId)?.found?.sourceId ?? "";
    const clipIds = new Map<string, string>();
    const clips: Clip[] = loaded.project.clips.map((clip) => {
      const id = nextClipId();
      clipIds.set(clip.id, id);
      return { id, sourceId: sourceOf(clip.sourceId) };
    });
    const segments: SequenceSegment[] = loaded.project.segments.map((segment) => {
      const copy: SequenceSegment = {
        id: nextSegmentId(),
        inClipId: clipIds.get(segment.inClipId) ?? "",
        inPts: segment.inPts,
        outClipId: clipIds.get(segment.outClipId) ?? "",
        outPts: segment.outPts,
      };
      if (segment.name !== undefined) {
        copy.name = segment.name;
      }
      return copy;
    });
    const mediaSources: Record<string, ImportMediaResult> = {};
    const overrides: Record<string, AudioStreamOverride> = {};
    const sources: SequenceSource[] = [];
    let located = false;
    for (const row of current.rows) {
      const found = row.found;
      if (found === null) {
        continue;
      }
      located ||= found.located;
      if (mediaSources[found.sourceId] === undefined) {
        mediaSources[found.sourceId] = found.media;
        sources.push(sequenceSourceOf(found.sourceId, found.media));
        if (found.override !== undefined) {
          overrides[found.sourceId] = found.override;
        }
      }
    }
    const first = clips[0];
    return {
      clips,
      segments,
      sources,
      mediaSources,
      overrides,
      firstMedia: first === undefined ? null : (mediaSources[first.sourceId] ?? null),
      located,
    };
  };

  /**
   * Reads the entry `id` with `read_autosave` (ADR 089). The controller does not reject: a
   * rejection counts as a failed read.
   */
  const readEntryDocument = async (
    id: string,
  ): Promise<
    | {
        readonly ok: true;
        readonly document: ReadDocument;
        readonly summary: AutosaveEntrySummary;
      }
    | { readonly ok: false; readonly error: OpenProjectError }
  > => {
    let read: AutosaveReadResult;
    try {
      read = await autosave.readEntry(id);
    } catch (error) {
      read = {
        owner: false,
        status: "failed",
        error: normalizeAutosaveCommandError(error),
      };
    }
    if (read.status === "done" && read.entry !== undefined) {
      return {
        ok: true,
        document: { project: read.entry.project, candidates: read.entry.candidates },
        summary: read.entry.summary,
      };
    }
    // A `done` with no entry does not pass the validation of the client. It counts as a failure.
    const status = read.status === "done" ? "failed" : read.status;
    return {
      ok: false,
      error: {
        kind: "autosaveReadFailed",
        status,
        error:
          status === "failed"
            ? (read.error ?? normalizeAutosaveCommandError(null))
            : null,
      },
    };
  };

  /**
   * Step 4 of the restore of `entry` (ADR 089, "Continue an entry"): the read of the entry. The
   * step chooses the entry, and step 8 gives the project no file and the proposed path of the
   * entry that the read gave.
   */
  const readRestore = async (entry: RestoreEntry): Promise<ReadOutcome> => {
    const read = await readEntryDocument(entry.id);
    if (!read.ok) {
      return read;
    }
    return {
      ok: true,
      target: "restore",
      document: read.document,
      path: restorePathOf(read.summary),
      chosen: entry.id,
      dropped: null,
    };
  };

  /**
   * Step 4 of the open of a project file (ADR 072, ADR 089): `load_project`, the test of the
   * expected entry, `find_project_autosave` outside the line, and the rules of `chooseOpenEntry`.
   * The project dialog asks for rule 1. Answers null when the step was canceled meanwhile.
   *
   * @param dontSave True when the user chose "Don't Save" in step 2: the entry of the project is
   *   then not chosen.
   */
  const readFile = async (
    current: Session,
    source: Extract<OpenSource, { kind: "file" }>,
    dontSave: boolean,
  ): Promise<ReadOutcome | null> => {
    let load:
      | { readonly ok: true; readonly result: LoadProjectResult }
      | { readonly ok: false; readonly error: ProjectCommandError };
    const readProject = source.client?.loadProject ?? loadProject;
    try {
      load = { ok: true, result: await readProject(source.path) };
    } catch (error) {
      load = { ok: false, error: normalizeProjectCommandError(error) };
    }
    if (!alive(current)) {
      return null;
    }
    const expected = source.expected;
    if (
      expected !== null &&
      restoresExpectedEntry(
        expected,
        load.ok ? { path: load.result.path, revision: load.result.revision } : null,
      )
    ) {
      // The file does not hold the expected entry of the match, or it could not be read: the
      // step goes on as the restore of that entry, and step 8 gives the project no file.
      store.setState({
        phase: { kind: "loading" },
        projectPath: restorePathOf(expected),
        mode: "restore",
      });
      return readRestore(expected);
    }
    if (!load.ok) {
      return { ok: false, error: { kind: "loadFailed", error: load.error } };
    }
    const loaded = load.result;
    // The lookup does not change the entry of the project, so it does not wait in the line.
    let find: AutosaveFindResult;
    try {
      find = await autosave.findProjectAutosave(loaded.path);
    } catch (error) {
      find = {
        owner: false,
        status: "failed",
        entries: [],
        error: normalizeAutosaveCommandError(error),
      };
    }
    if (!alive(current)) {
      return null;
    }
    const fileDocument: ReadDocument = {
      project: loaded.project,
      candidates: loaded.candidates,
    };
    const outcome = (
      document: ReadDocument,
      chosen: string | null,
      dropped: string | null,
      continued: boolean,
    ): ReadOutcome => ({
      ok: true,
      target: "file",
      document,
      path: loaded.path,
      revision: loaded.revision,
      continued,
      chosen,
      dropped,
    });
    // The entry that the user dropped with Open Saved File, or null.
    let declined: string | null = null;
    for (;;) {
      const choice = chooseOpenEntry({
        find,
        revision: loaded.revision,
        projectEntry: autosave.projectEntry(),
        isDiscarded: (id) => autosave.isDiscarded(id),
        dontSave,
        declined,
      });
      if (choice.kind === "choose") {
        return outcome(fileDocument, choice.id, declined, false);
      }
      if (choice.kind === "new") {
        return outcome(fileDocument, null, declined, false);
      }
      if (source.client !== null) {
        // The saved file would drop the work of the entry, and the entry names files of its own.
        return { ok: false, refusal: "autosaveConflict" };
      }
      // Rule 1: the project dialog asks about the entry.
      store.setState({ phase: { kind: "autosave", entry: choice.entry } });
      const action = await waitForAction(current);
      if (!alive(current)) {
        return null;
      }
      if (action.kind === "openSavedFile") {
        // Step 8 adds the entry to the entries to remove. The step decides with rules 2 to 4.
        declined = choice.entry.id;
        store.setState({ phase: { kind: "loading" } });
        continue;
      }
      if (action.kind !== "continueAutosave") {
        // Only Cancel comes here otherwise: the question has no other button.
        return null;
      }
      // Continue Autosave: from step 5 on, the step uses the document of the entry, with the
      // `path` of each source as its one candidate. Step 8 binds the file and its revision.
      store.setState({ phase: CONTINUE_LOADING });
      const read = await readEntryDocument(choice.entry.id);
      if (!read.ok) {
        return read;
      }
      return outcome(read.document, choice.entry.id, null, true);
    }
  };

  /**
   * What an open for a client would drop, as the refusal of the step, or null. The client opens the file
   * without a question, so the test is stricter than the one of the user: clips of a project with no file
   * and a pending In count too.
   */
  const clientLossOf = (): StepOutcome | null => {
    const { clips, pendingIn } = timeline.getState();
    // The open leaves the work of a project with no file only in an autosave. The user did not ask
    // for that, so `holds` is false here, and no autosave test runs.
    if (
      (project.getState().file === null && clips.length > 0) ||
      pendingIn !== null ||
      workToLose(false)
    ) {
      return { status: "refused", reason: "unsavedChanges" };
    }
    return areSubtitlesListed(unexportedSubtitles(), NO_UNEXPORTED_SUBTITLES)
      ? null
      : { status: "refused", reason: "unsavedSubtitleChanges" };
  };

  /**
   * Step 2 of an open for a client: why the step stops, or null. It asks nothing and waits for nothing. A
   * save that runs can wait for the save dialog of the system, so it stops the step too.
   */
  const clientObstacleOf = (client: ClientOpen): StepOutcome | null => {
    if (
      dependencies.saveStep.isRunning() ||
      dependencies.isOtherDialogOpen() ||
      client.isBusy()
    ) {
      return { status: "blocked" };
    }
    return clientLossOf();
  };

  /**
   * Step 2 of a step of the user (ADR 089). The step reads work to lose only at the end of an autosave
   * test that ended while no save step ran, and it tests for another dialog, and the match of the
   * request, in that same step. A save of the save prompt waits for the file and can wait for the save
   * dialog of the system, so the step tests again after it.
   */
  const confirmWithUser = (
    current: Session,
    source: OpenSource,
  ): Promise<WorkToLoseResult> =>
    confirmWorkToLose({
      ask: dependencies.ask,
      saveStep: dependencies.saveStep,
      test: () =>
        autosave.runAutosaveTest((holds): WorkToLoseRead => {
          if (dependencies.saveStep.isRunning()) {
            return { kind: "saveRuns" };
          }
          if (source.holds !== null && !source.holds()) {
            return { kind: "stale" };
          }
          if (dependencies.isOtherDialogOpen()) {
            return { kind: "blocked" };
          }
          return {
            kind: "read",
            workToLose: workToLose(holds),
            subtitles: unexportedSubtitles(),
          };
        }),
      // An Export request that started meanwhile would open its dialog over the prompt.
      beforeAsk: () => dependencies.staleExportOpenStep(),
      // A canceled open starts no save, whatever the prompt answers.
      isCanceled: () => !alive(current),
    });

  /** Steps 2 to 8 of one session. */
  const steps = async (current: Session, source: OpenSource): Promise<StepOutcome> => {
    const { client } = current;
    // ADR 089: the test of the match, when the turn of the request starts.
    if (source.holds !== null && !source.holds()) {
      return { status: "stale" };
    }

    // Step 2.
    let dontSave = false;
    if (client !== null) {
      const obstacle = clientObstacleOf(client);
      if (obstacle !== null) {
        return obstacle;
      }
    } else {
      const question = await confirmWithUser(current, source);
      if (!alive(current)) {
        return canceledOf(current);
      }
      if (question.kind === "stop") {
        return { status: "stopped", saveError: question.saveError };
      }
      if (question.kind === "blocked" || question.kind === "stale") {
        return { status: question.kind };
      }
      dontSave = question.dontSave;
    }

    // Steps 3 and 4. An Export request that started during the prompt or its write can
    // still wait for its turn, and it would open its dialog over the project dialog. So the step
    // makes a waiting open step of the export stale again, directly before the project dialog
    // shows, in each path: with no prompt, after Don't Save, after the primary button of the plain
    // prompt, and after a save.
    dependencies.staleExportOpenStep();
    store.setState({
      phase: { kind: "loading" },
      projectPath: source.kind === "file" ? source.path : restorePathOf(source.entry),
      mode: source.kind === "file" ? "open" : "restore",
    });
    const read =
      source.kind === "file"
        ? await readFile(current, source, dontSave)
        : await readRestore(source.entry);
    if (read === null || !alive(current)) {
      return canceledOf(current);
    }
    if (!read.ok) {
      return "refusal" in read
        ? { status: "refused", reason: read.refusal }
        : fail(current, read.error);
    }
    const loaded = read.document;
    const document = checkProjectDocument(loaded.project);
    if (!document.ok) {
      return fail(current, { kind: "documentRefused", problem: document.problem });
    }

    // Step 5: each source that a clip names, in the order of the document.
    const named = new Set(loaded.project.clips.map((clip) => clip.sourceId));
    current.rows = loaded.project.sources.flatMap((entry, index) =>
      named.has(entry.id)
        ? [
            {
              entry,
              candidates:
                loaded.candidates[index] ?? (client === null ? [entry.path] : []),
              found: null,
              failure: null,
              listed: false,
            },
          ]
        : [],
    );
    for (const [index, row] of current.rows.entries()) {
      store.setState({
        phase: {
          kind: "checking",
          stage: "sources",
          current: index + 1,
          total: current.rows.length,
          fileName: fileNameOfPath(row.entry.path),
        },
      });
      let reason: SourceCheckFailure | null = null;
      for (const candidate of row.candidates) {
        const result = await checkCandidate(row.entry, candidate, client);
        if (!alive(current)) {
          return canceledOf(current);
        }
        if ("media" in result) {
          const differ = recordFound(current, row, result, false);
          if (differ !== null) {
            return fail(current, differ);
          }
          break;
        }
        // The reason is the result of the first candidate that is not absent.
        if (reason === null && result.kind !== "absent") {
          reason = result;
        }
      }
      if (row.found === null) {
        row.failure ??= reason ?? { kind: "absent" };
        row.listed = true;
      }
    }

    // Steps 6 and 7.
    let needsConfirm = false;
    for (;;) {
      const missing = current.rows.find((row) => row.found === null);
      if (client !== null && missing !== undefined) {
        return { status: "refused", reason: sourceRefusalOf(missing.failure) };
      }
      if (needsConfirm || missing !== undefined) {
        publishRows(current);
        const action = await waitForAction(current);
        if (action.kind === "failed") {
          return fail(current, action.error);
        }
        if (action.kind === "cancel" || !alive(current)) {
          return canceledOf(current);
        }
      }
      const verified = await verifyRevisions(current);
      if (!alive(current)) {
        return canceledOf(current);
      }
      if (!verified) {
        needsConfirm = true;
        continue;
      }
      const next = buildSession(current, loaded);
      const check = checkSequenceLoad(next.clips, next.sources, next.segments);
      if (!check.ok) {
        return fail(current, { kind: "sequenceRefused", problem: check.problem });
      }

      // Step 8: one synchronous block. The playback stops, and nothing that waited can carry a
      // position or a play intent into the element of the new sequence: no seek, no destination of
      // a seek, no replacement of the element and no play. The overrides change after the load, so
      // the preview takes them as the choice of a new attachment, with no reload that keeps a
      // position (`audioStreamChangeEffect`). ADR 089: the autosave does not compare inside the
      // block, and its `finish` makes the choice of step 4 the entry of the project at its end.
      const runStep8 = (): void => {
        session = null;
        const change = autosave.beginStep8();
        try {
          pausePlayback();
          dropNavigation();
          resetPlayback();
          media.getState().replaceSources(next.mediaSources, next.firstMedia);
          timeline.getState().loadSequence(next.clips, next.sources, next.segments);
          audioOverrides.getState().replaceOverrides(next.overrides);
          if (read.target === "restore") {
            // ADR 089: the restored project has no file, and keeps the `file` of the entry, or else
            // its `proposedPath`, as its proposed path.
            project.getState().completeRestore({ proposedPath: read.path });
          } else {
            project.getState().completeOpen({
              file:
                next.clips.length === 0
                  ? null
                  : { path: read.path, name: fileNameOfPath(read.path) },
              savedContent: projectContentOf(
                timeline.getState(),
                audioOverrides.getState().overrides,
              ),
              // ADR 089: after Continue Autosave the project is modified until the next save, as
              // after an open in which the user located a file.
              located: next.located || read.continued,
              // ADR 089: the project keeps the revision of the bytes that step 4 read with its file.
              revision: read.revision,
            });
          }
          change.finish({ chosen: read.chosen, dontSave, dropped: read.dropped });
        } catch (error) {
          change.abort();
          throw error;
        }
      };
      if (client === null) {
        runStep8();
      } else {
        // The user can edit while the step reads the files, and a pending In does not change the
        // revision that `commit` compares. So the step tests again, in the same call as step 8.
        const loss = clientLossOf();
        if (loss !== null) {
          return loss;
        }
        if (!client.commit(runStep8)) {
          return { status: "stale" };
        }
      }
      store.setState(IDLE);
      return {
        status: "changed",
        path: read.target === "file" ? read.path : null,
      };
    }
  };

  /**
   * Reserves the locate operation for the row of `entryId`, or answers null when the step cannot
   * locate it now: no locating phase, another locate operation holds it, or the row is found.
   */
  const reserveLocate = (entryId: string): { current: Session; row: Row } | null => {
    const current = session;
    if (current === null || !alive(current) || current.busy) {
      return null;
    }
    const row = current.rows.find((entry) => entry.entry.id === entryId);
    if (
      store.getState().phase.kind !== "locating" ||
      row === undefined ||
      row.found !== null
    ) {
      return null;
    }
    current.busy = true;
    publishRows(current);
    return { current, row };
  };

  /** Releases the locate operation, and shows the rows. */
  const releaseLocate = (current: Session): void => {
    current.busy = false;
    if (alive(current)) {
      publishRows(current);
    }
  };

  /**
   * The checks of a located file while the operation is reserved: the file, and then the files
   * with the names of the other rows in its directory. Answers whether the row is found, or
   * `failed` when the step goes to its error view.
   */
  const checkLocated = async (
    current: Session,
    row: Row,
    path: string,
  ): Promise<boolean | "failed"> => {
    const result = await checkCandidate(row.entry, path);
    if (!alive(current)) {
      return false;
    }
    if (!("media" in result)) {
      row.failure = result;
      return false;
    }
    const differ = recordFound(current, row, result, true);
    if (differ !== null) {
      signal(current, { kind: "failed", error: differ });
      return "failed";
    }
    const located = result.media.path;
    for (const other of current.rows) {
      if (other.found !== null) {
        continue;
      }
      const sibling = siblingPath(located, fileNameOfPath(other.entry.path));
      if (sibling === null) {
        continue;
      }
      const tried = await checkCandidate(other.entry, sibling);
      if (!alive(current)) {
        return false;
      }
      if ("media" in tried) {
        const otherDiffer = recordFound(current, other, tried, true);
        if (otherDiffer !== null) {
          signal(current, { kind: "failed", error: otherDiffer });
          return "failed";
        }
      }
    }
    return isFound(row);
  };

  /** Ends a reserved locate operation with the result of its checks. */
  const finishLocate = (current: Session, result: boolean | "failed"): boolean => {
    if (result === "failed") {
      // The error view replaces the list, so the rows do not show again.
      current.busy = false;
      return false;
    }
    releaseLocate(current);
    return result;
  };

  const locateFile = async (entryId: string, path: string): Promise<boolean> => {
    const reserved = reserveLocate(entryId);
    if (reserved === null) {
      return false;
    }
    return finishLocate(
      reserved.current,
      await checkLocated(reserved.current, reserved.row, path),
    );
  };

  /**
   * Gives a button of the question of rule 1 of step 4 (ADR 089) to the main flow. Answers false,
   * and does nothing, while the dialog does not ask.
   */
  const answerAutosave = (kind: "continueAutosave" | "openSavedFile"): boolean => {
    const current = session;
    if (
      current === null ||
      !alive(current) ||
      store.getState().phase.kind !== "autosave"
    ) {
      return false;
    }
    // The main flow leaves the question at once, so a second click finds no question.
    store.setState({
      phase: kind === "continueAutosave" ? CONTINUE_LOADING : { kind: "loading" },
    });
    signal(current, { kind });
    return true;
  };

  /** One request of an open or of a restore, from its turn in the line to its end (step 1). */
  const run = (source: OpenSource): Promise<StepOutcome> => {
    const requested = epoch;
    // A request that waits for its turn ends at once at a cancel, also while the line is held.
    let endWaiting: (result: StepOutcome) => void = () => undefined;
    const canceledWhileWaiting = new Promise<StepOutcome>((resolve) => {
      endWaiting = resolve;
    });
    const request: WaitingRequest = {
      cancel: (by) => endWaiting({ status: "canceled", by }),
    };
    waiting.add(request);
    const turn = runTurn(async (): Promise<StepOutcome> => {
      if (!waiting.delete(request) || epoch !== requested) {
        // A cancel ended the request already: `canceledWhileWaiting` gave its result.
        return { status: "canceled", by: "user" };
      }
      const current: Session = {
        client: source.kind === "file" ? source.client : null,
        canceled: false,
        cancelReason: null,
        busy: false,
        rows: [],
        settle: null,
        queued: null,
        stop: null,
      };
      // A cancel ends the turn at once, also while a command does not answer. The answer that
      // comes later changes nothing, because the session is not alive then.
      const stopped = new Promise<StepOutcome>((resolve) => {
        current.stop = () => resolve(canceledOf(current));
      });
      session = current;
      const running = steps(current, source);
      running.catch(() => undefined);
      try {
        return await Promise.race([running, stopped]);
      } finally {
        if (session === current) {
          session = null;
          store.setState(IDLE);
        }
      }
    });
    return Promise.race([turn, canceledWhileWaiting]);
  };

  return {
    store,
    open: async (path, options = {}) => {
      const outcome = await run({
        kind: "file",
        path,
        // The restore of an entry reads files that the client gave no access to.
        expected: options.client === undefined ? (options.expected ?? null) : null,
        holds: options.holds ?? null,
        client: options.client ?? null,
      });
      switch (outcome.status) {
        case "changed":
          // A null path: the open went on as the restore of its expected entry (ADR 089).
          return outcome.path === null
            ? { status: "restored" }
            : { status: "opened", path: outcome.path };
        case "canceled":
          // An open does not say who canceled it.
          return { status: "canceled" };
        case "failed":
          // An open answers its error, whoever closed the error view.
          return { status: "failed", error: outcome.error };
        default:
          return outcome;
      }
    },
    restore: async (entry, options = {}) => {
      const outcome = await run({
        kind: "restore",
        entry,
        holds: options.holds ?? null,
      });
      switch (outcome.status) {
        case "changed":
          return { status: "restored" };
        case "failed":
          // A quit that closes the error view stops the restore. A close by the user is the end
          // of a restore that failed. In each case the entry stays (ADR 089).
          return outcome.closedBy === "quit"
            ? { status: "canceled", by: "quit" }
            : { status: "failed", error: outcome.error };
        case "refused":
          throw new Error("A restore has no client");
        default:
          return outcome;
      }
    },
    continueAutosave: () => answerAutosave("continueAutosave"),
    openSavedFile: () => answerAutosave("openSavedFile"),
    locate: async (entryId) => {
      // The operation is held from before the file dialog until the end of the checks.
      const reserved = reserveLocate(entryId);
      if (reserved === null) {
        return false;
      }
      const { current, row } = reserved;
      let picked: string | null;
      try {
        picked = await dependencies.pickFile(directoryOfPath(row.entry.path));
      } catch {
        releaseLocate(current);
        return false;
      }
      if (picked === null || !alive(current)) {
        releaseLocate(current);
        return false;
      }
      return finishLocate(current, await checkLocated(current, row, picked));
    },
    locateFile,
    confirm: () => {
      const current = session;
      const phase = store.getState().phase;
      if (current === null || phase.kind !== "locating" || !phase.canOpen) {
        return false;
      }
      signal(current, { kind: "confirm" });
      return true;
    },
    cancel: (reason = "user") => {
      epoch += 1;
      for (const request of waiting) {
        request.cancel(reason);
      }
      waiting.clear();
      const current = session;
      if (current !== null) {
        const showsError = store.getState().phase.kind === "failed";
        current.canceled = true;
        current.cancelReason = reason;
        session = null;
        signal(current, { kind: "cancel" });
        // The close of the error view ends the step with its error; no command waits then.
        if (!showsError) {
          current.stop?.();
        }
      }
      store.setState(IDLE);
    },
    isOpening: () => waiting.size > 0 || session !== null,
  };
}

/** The store of the project dialog of this page. */
export const openProjectStore: OpenProjectStore = createOpenProjectStore();

const defaultSelector = (state: OpenProjectState): OpenProjectState => state;

/** React hook for the store of the project dialog of this page. */
export function useOpenProjectStore(): OpenProjectState;
export function useOpenProjectStore<T>(selector: (state: OpenProjectState) => T): T;
export function useOpenProjectStore<T>(
  selector?: (state: OpenProjectState) => T,
): T | OpenProjectState {
  return useStore(
    openProjectStore,
    (selector ?? defaultSelector) as (state: OpenProjectState) => T,
  );
}
