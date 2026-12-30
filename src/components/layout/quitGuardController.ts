/**
 * The quit guard of ADR 027: one path for every way to close, and the confirmation before Clear
 * Timeline (ADR 052). The save prompt of ADR 072 is one form of both dialogs.
 *
 * Every close request and every exit request that Rust held back reach `requestQuit`. When
 * nothing would be lost, it calls `confirm_quit` at once. Otherwise it opens the quit prompt.
 * When the project has work to lose (ADR 089), that prompt is the save prompt, with Save, Don't
 * Save and Cancel. The Open action and a drop reach `requestOpen` with all the files of one
 * request (ADR 072, "One Open action"). Videos and audio files join the sequence as clips, and an
 * import asks nothing, because it replaces nothing (ADR 052). One project file goes to the open
 * step of the page, which asks with the save prompt of the open when the project has work to lose,
 * and with a plain prompt when only subtitles have changes that no file has (ADR 095). A project
 * file with a video, an audio file or another project file opens nothing, and a message says why.
 * Clear Timeline reaches `requestClear`, which asks first when the project has a file and is
 * modified, or when the sequence has segments.
 *
 * The prompt is in a store, so the one dialog in `QuitGuardDialog` shows it, and any caller
 * can raise it. The decisions themselves are the pure rules in `quitGuard.ts`.
 *
 * # The flows
 *
 * A quit and a Clear Timeline each run as one flow. A flow waits for a save step that runs
 * (ADR 072, "Save"), shows its prompt, waits for the answer, and can run a save step of its own.
 * With no save step running, the first decision is made in the same call. The open of a project
 * is a flow too, from the moment `requestOpen` gives the project file to the open step until the
 * open ends. Its save prompt is a part of that flow, and the open step runs the save of its Save
 * button itself (`confirmWorkToLose`). One flow runs at a time:
 *
 * - A quit request while a quit flow runs does nothing, so a second close request never stacks a
 *   second dialog. A quit request drops a Clear Timeline flow: that flow then never clears, also
 *   when a save that it started ends later.
 * - A quit request first stops an open of a project that is before its step 8, as Cancel of the
 *   project dialog does, and it drops the save prompt of an open, which then answers Cancel
 *   (ADR 072, "The open of a project"). Then it tests the project. So the quit dialog and the
 *   open never hold two different projects.
 * - Clear Timeline, an import and the open of a project do nothing while a flow runs, and after
 *   the quit started. The save prompt of an open answers Cancel at once outside its own open.
 *   The Open action reads `canOpen` before it shows its file dialog.
 *
 * When the user confirms a quit dialog, the quit reads the losses again. It quits when the
 * dialog listed each loss (`isLossListed`), and it shows the dialog again otherwise. A loss can
 * appear while the dialog shows or while Save writes: an import that ended, a change of the
 * content after "Don't Save" (ADR 089), a Redo of an edit of a subtitle (ADR 095), or a preset
 * draft of the Settings window.
 *
 * # The autosave (ADR 089)
 *
 * Each read of the losses of a quit first brings the main window forward. It then waits, for
 * 2 seconds at most, until a trim that the user released has its result: a trim gets its frame
 * only while the window shows. A trim that still waits then makes the project a loss. Else the
 * read runs the autosave test, and it reads the losses in the same step as the end of the test.
 * When a save step runs at the end of either wait, the flow waits for it, and reads again; a save
 * that failed during either wait ends the flow with its error. The read that would quit tests
 * again that no trim waits, and calls `confirm_quit` in the same step, with the token of the
 * session and the entries that `discardAutosaves` names. From that call the autosave puts no
 * command in its line. When `confirm_quit` resolves, the autosave closes. When it fails, the quit
 * did not happen: the guard and the autosave work again.
 *
 * The open of a project file with an expected entry (`requestOpenProject`) and the restore of an
 * entry (`requestRestore`) are opens: each runs as an open flow, with the save prompt of an open,
 * and a quit stops it before its step 8 (`cancel("quit")` of the open step). The match prompt
 * starts them. The guard tells the match prompt the report of each import of a request that can
 * match (`subscribeMatchingImports`).
 *
 * The guard runs in the main window. An unsaved preset draft lives in the Settings window,
 * which reports its name to this window (`settingsWindowDraft.ts`). A quit can start while
 * the Settings window has the focus, for example from `Cmd+Q`, so the read of the losses brings
 * the main window forward first.
 *
 * Every way to close reaches the same decision: the close button of the window, `Cmd+W`, and
 * an exit request all call `requestQuit`, which reads the input at each decision. The input
 * holds the queued exports, so each of them asks while exports wait (ADR 049).
 */

import { getCurrentWindow, type Window } from "@tauri-apps/api/window";
import { createStore, type StoreApi } from "zustand/vanilla";
import {
  exportQueueStore,
  exportStore,
  type ExportQueueState,
} from "@/features/export";
import { audioOverrideStore } from "@/features/media/audioOverrideStore";
import { mediaStore } from "@/features/media/store";
import { ImportMediaError } from "@/features/media/types";
import {
  recognizeSpeechDialogStore,
  runningRecognitionJob,
} from "@/components/speech/recognizeSpeechDialogController";
import { segmentTrimSession } from "@/components/timeline/segmentTrimSession";
import { projectContentOf } from "@/features/project/document";
import {
  hasChangesToSaveNow,
  type DropContentAnswer,
  type DropContentLoss,
} from "@/features/project/dropContent";
import { classifyOpenPaths } from "@/features/project/openPaths";
import { hasProjectExtension } from "@/features/project/paths";
import type {
  OpenProjectOptions,
  OpenProjectResult,
  ProjectOpenStep,
  RestoreEntry,
  RestoreProjectOptions,
  RestoreProjectResult,
} from "@/features/project/openStep";
import { projectSaveStep } from "@/features/project/saveAction";
import { projectSaveErrorStore } from "@/features/project/saveErrorStore";
import type { ProjectSaveError, ProjectSaveStep } from "@/features/project/saveStep";
import { isProjectModified, projectStore } from "@/features/project/store";
import type { AutosaveController } from "@/features/recovery/autosaveController";
import { autosaveController } from "@/features/recovery/pageController";
import {
  importClips,
  runInImportLine,
  type ImportClipsReport,
} from "@/features/sequence/importClips";
import { settingsWindowDraftStore } from "@/features/settings/settingsWindowDraft";
import { readUnexportedSubtitles } from "@/features/speech/result/unexportedNow";
import { timelineStore } from "@/features/timeline";
import { BACKEND_COMMANDS, invokeCommand } from "@/lib/ipc";
import { createPageOpenStep, whenTrimSettled } from "./projectOpenStep";
import {
  countQueuedExports,
  decideClear,
  decideQuit,
  isLossListed,
  isProjectLossListed,
  timelineWorkOf,
  type ClearPrompt,
  type OpenLoss,
  type QuitGuardInput,
  type QuitLoss,
  type QuitProjectLoss,
  type QuitReadFacts,
} from "./quitGuard";

/** The confirmation that the dialog shows, or null when it is closed. */
export type QuitGuardPrompt =
  | { readonly kind: "quit"; readonly loss: QuitLoss }
  | { readonly kind: "clear"; readonly change: ClearPrompt }
  /**
   * The prompt of the open of a project: the save prompt when `project` is there (ADR 072), and the
   * plain prompt otherwise (ADR 095). `restore` is true for the prompt of a restore (ADR 089,
   * "Continue an entry"), and absent for an open.
   */
  | ({ readonly kind: "open"; readonly restore?: true } & OpenLoss);

/**
 * The longest wait of a read of the losses of a quit for a released trim that waits for its
 * result, in milliseconds (ADR 089).
 */
export const QUIT_TRIM_WAIT_MS = 2000;

/** The parts of the autosave controller that the guard uses (ADR 089). */
export type QuitGuardAutosave = Pick<
  AutosaveController,
  "token" | "suspend" | "close" | "runAutosaveTest" | "quitDiscardList"
>;

export interface QuitGuardState {
  readonly prompt: QuitGuardPrompt | null;
}

/** The fields of the export queue store that the quit guard reads. */
export type QuitGuardQueueState = Pick<
  ExportQueueState,
  "waiting" | "removing" | "enqueuing"
>;

/** Dependencies that a test can inject. Each one defaults to the production value. */
export interface QuitGuardDependencies {
  /**
   * Reads the timeline, the project, the subtitles, the export status, the queued exports and the
   * preset draft now. Defaults to `readQuitGuardInput` over `queueStore`.
   */
  readInput?: () => QuitGuardInput;
  /** The export queue store that the default `readInput` reads. Defaults to `exportQueueStore`. */
  queueStore?: StoreApi<QuitGuardQueueState>;
  /**
   * Asks Rust to end the application, with the token of the recovery session of the page, or
   * null when the page has none (ADR 073), and the entries that the backend removes (ADR 089,
   * `discardAutosaves`). The promise can resolve before the application ends, because Rust only
   * queues the exit, and it can also never settle.
   */
  confirmQuit?: (
    token: string | null,
    discardAutosaves: readonly string[],
  ) => Promise<unknown>;
  /**
   * The autosave controller of the page (ADR 089): the quit runs its autosave test, gives its
   * token and its entries to discard to `confirm_quit`, and suspends it. Defaults to
   * `autosaveController`.
   */
  autosave?: QuitGuardAutosave;
  /**
   * Imports files as clips from a junction of the sequence, or at the end for null. `match` is true
   * for a request that can match (ADR 089): the import then gives its report to the listeners of
   * `subscribeMatchingImports` through `report`. Defaults to `importClips` (ADR 052).
   */
  importPaths?: (
    paths: readonly string[],
    index: number | null,
    report: ((report: ImportClipsReport) => void) | null,
  ) => Promise<unknown>;
  /**
   * Makes the open step of the page (ADR 072). The guard calls it one time, and passes the
   * function that shows the prompt of the open. Defaults to `createPageOpenStep`.
   */
  createOpenStep?: (
    ask: (loss: DropContentLoss) => Promise<DropContentAnswer>,
  ) => ProjectOpenStep;
  /**
   * Waits until no released trim of a segment edge waits for its commit (ADR 030). The open of a
   * project waits for it, as a part of its flow, before it starts the open step, so the trim is
   * not taken for another dialog and the open is not dropped. Null means that no trim waits, and
   * the open starts in the same call. Defaults to `whenTrimSettled`.
   */
  waitForTrimCommit?: () => Promise<void> | null;
  /**
   * True while a released trim of a segment edge waits for its result. The read that would quit
   * tests it again, in the same step as `confirm_quit` (ADR 089). Defaults to the view of the trim
   * session of the page.
   */
  isTrimWaiting?: () => boolean;
  /**
   * Reads the number of the trims of a segment edge that the user released, which only
   * increases. The decision of each read of the quit reads it, so an answer to a prompt that
   * listed a trim that waits does not cover a trim released after the prompt showed (ADR 089).
   * Defaults to `getReleaseCount` of the trim session of the page.
   */
  readTrimReleases?: () => number;
  /**
   * Shows the error of an Open action that opened nothing: a project file with other files.
   * Defaults to the error of the media store, the place of the error of an import. The guard
   * calls it in a turn of its own in the line of the imports, after each import that runs or
   * waits, because the report of the media store drops an import in progress.
   */
  reportOpenError?: (error: ImportMediaError) => void;
  /**
   * Removes every clip and every segment, as one edit. Defaults to the timeline store. The rule
   * of the project store then closes the project (`installProjectSequenceRule`).
   */
  clearTimeline?: () => void;
  /**
   * Brings the main window forward at each read of the losses of a quit (ADR 089), and when the
   * quit prompt opens. Defaults to `bringWindowForward` of the current Tauri window, best effort.
   */
  focusWindow?: () => void;
  /**
   * The save step of the page (ADR 072). The flows wait for the step that runs, and Save of the
   * save prompt runs it. Defaults to `projectSaveStep`.
   */
  saveStep?: Pick<ProjectSaveStep, "save" | "isRunning" | "whenIdle">;
  /** Shows the error of a save that failed. Defaults to the save error store. */
  reportSaveError?: (error: ProjectSaveError) => void;
  /**
   * Reads the number of the save errors that were reported since the start of the page, which
   * only increases. The quit flow compares it before and after each wait, so a save that failed
   * during the wait ends the quit, also when the user closed its error dialog before the wait
   * ended (ADR 072, ADR 089). Defaults to `failures` of the save error store.
   */
  readSaveFailures?: () => number;
}

export interface QuitGuard {
  readonly store: StoreApi<QuitGuardState>;
  /**
   * Starts the quit flow. A request while a quit flow runs does nothing, so a second close
   * request or a second exit request never stacks a second dialog. A request after the quit
   * started does nothing either, also after `confirm_quit` resolved.
   *
   * A quit request drops a Clear Timeline flow: its prompt closes, and it never clears.
   */
  requestQuit: () => void;
  /**
   * The open step of the page (ADR 072). The project dialog shows its store, and its buttons
   * call `locate`, `confirm` and `cancel` of the step.
   */
  readonly openStep: ProjectOpenStep;
  /**
   * True when `requestOpen` would take a request now: no prompt shows, no flow runs, and the
   * quit did not start. It changes nothing. The Open action reads it before it shows its file
   * dialog, and `requestOpen` tests the same again after the dialog.
   */
  canOpen: () => boolean;
  /**
   * Calls `listener` after a change of `canOpen`: a prompt that opens or closes, a flow that
   * starts or ends, and the quit that starts or fails. The guard tells it after the call that
   * changed it, in a microtask, so a listener never sees a step in the middle of a change, such as
   * the moment between the end of a flow and the start of the quit flow that takes its place.
   * The match prompt waits for it (ADR 089). Answers the function that removes the listener.
   */
  subscribe: (listener: () => void) => () => void;
  /**
   * Calls `listener` with the report of each import of a request that can match (ADR 089): the
   * files of `requestOpen`, not those of `requestMedia`. The report comes at the end of the turn
   * of the import, in the same step as its last change. Answers the function that removes the
   * listener.
   */
  subscribeMatchingImports: (
    listener: (report: ImportClipsReport) => void,
  ) => () => void;
  /**
   * Restores `entry` (ADR 089, "Continue an entry") with the open step, as an open flow until the
   * step ends: the restore first waits for a released trim that waits for its commit, the save
   * prompt of an open shows when the session has work to lose, Clear Timeline and each Open
   * request do nothing while it runs, and a quit stops it before step 8 (`canceled` by `quit`).
   * The save step of the page reports a save of the save prompt that failed. Answers `blocked`, and
   * starts nothing, while a prompt is open, while a flow runs, or after the quit started.
   */
  requestRestore: (
    entry: RestoreEntry,
    options?: RestoreProjectOptions,
  ) => Promise<RestoreProjectResult>;
  /**
   * Opens the project file at `path` with the open step and `options`, as an open flow until the
   * step ends, as `requestOpen` does for one project file: Continue of the match prompt for an
   * entry that its project file holds (ADR 089), with the entry as its expected entry. Answers
   * `blocked`, and starts nothing, in the same cases as `requestRestore`.
   */
  requestOpenProject: (
    path: string,
    options?: OpenProjectOptions,
  ) => Promise<OpenProjectResult>;
  /**
   * The files of one Open action or one drop, as one request (ADR 072, "One Open action"):
   *
   * - No project file: it imports the files as clips of the sequence (ADR 052), from junction
   *   `index`, or at the end for null or no index. An import replaces nothing, so it asks
   *   nothing.
   * - One project file, and no other file with a supported extension: it opens that project with
   *   the open step, and the step asks first when the project has work to lose, or when subtitles
   *   have changes that no file has (ADR 095). The index has no effect. The error of a save that the
   *   save prompt ran shows in the save error dialog. The project dialog shows the other errors.
   * - Each other set with a project file: it opens nothing, and it reports `projectNotAlone`.
   *
   * Does nothing while a prompt is open, while a flow runs, or after the quit started. The open
   * of a project is a flow until it ends.
   */
  requestOpen: (
    paths: string | readonly string[],
    index?: number | null,
  ) => Promise<unknown>;
  /**
   * The files of the dialog that adds a file from the export dialog (ADR 024): videos and audio
   * files only. A request with a project file opens nothing and imports nothing, and it reports
   * `projectNotAlone`. Otherwise it imports the files at the end of the sequence, as
   * `requestOpen` does. It does nothing in the same cases as `requestOpen`.
   */
  requestMedia: (paths: readonly string[]) => Promise<unknown>;
  /**
   * Starts the Clear Timeline flow: it clears the timeline, or first asks when the project has a
   * file and is modified, or when the sequence has segments (ADR 052, ADR 072). Does nothing
   * while a prompt is open, while a flow runs, or after the quit started.
   */
  requestClear: () => void;
  /**
   * The primary button of the prompt: Quit, Clear, Open or Continue, or Save of the save prompt.
   * Save runs the save step with no test of the conditions of the Save action.
   */
  confirm: () => void;
  /** "Don't Save" of the save prompt: the quit or the clear continues. */
  discard: () => void;
  /**
   * The Cancel button, Escape, or any other dismissal of the prompt. It ends the flow and
   * changes nothing else. With `shown`, it acts only while that prompt is still the prompt of
   * the store: the dialog passes the prompt that it rendered, so the dismissal that Radix sends
   * after a button does not cancel a prompt that the button showed in its place.
   */
  cancel: (shown?: QuitGuardPrompt) => void;
}

/** Reads the production stores. A test can pass another export queue store. */
export function readQuitGuardInput(
  queueStore: StoreApi<QuitGuardQueueState> = exportQueueStore,
): QuitGuardInput {
  const timeline = timelineStore.getState();
  const exportState = exportStore.getState();
  const project = projectStore.getState();
  const content = projectContentOf(timeline, audioOverrideStore.getState().overrides);
  return {
    // The stored marks, so a mark that the sequence cannot project still counts.
    timeline: timelineWorkOf(timeline),
    project: {
      hasChangesToSave: hasChangesToSaveNow(),
      isModifiedFile: project.file !== null && isProjectModified(project, content),
      fileName: project.file?.name ?? null,
      identity: project.identity,
      content,
    },
    subtitles: readUnexportedSubtitles(),
    exportStatus: exportState.status,
    exportTracking: exportState.tracking,
    unsavedPresetName: settingsWindowDraftStore.getState().unsavedPresetName,
    queuedExports: countQueuedExports(queueStore.getState()),
    recognitionJob: runningRecognitionJob(recognizeSpeechDialogStore.getState()),
  };
}

/**
 * Invokes `confirm_quit` with arguments `{ token, discardAutosaves }` (ADR 089). A null token
 * removes no entry.
 */
async function invokeConfirmQuit(
  token: string | null,
  discardAutosaves: readonly string[],
): Promise<unknown> {
  return await invokeCommand<unknown>(BACKEND_COMMANDS.CONFIRM_QUIT, {
    token,
    discardAutosaves,
  });
}

/** True while a released trim of the trim session of the page waits for its result. */
function isPageTrimWaiting(): boolean {
  return segmentTrimSession.getView()?.phase === "committing";
}

/**
 * Brings `target` forward: it restores a minimized window, and then gives it the focus, as the
 * menu actions do in the backend. A focus alone does not restore a minimized window. Each call
 * is best effort: a window that does not come forward still shows the prompt, so a failure
 * changes nothing, and the focus runs also after a failed restore.
 */
export async function bringWindowForward(
  target: Pick<Window, "unminimize" | "setFocus">,
): Promise<void> {
  try {
    await target.unminimize();
  } catch {
    // Best effort.
  }
  try {
    await target.setFocus();
  } catch {
    // Best effort.
  }
}

/**
 * Brings the current window forward (`bringWindowForward`). The missing Tauri shell of a test
 * changes nothing.
 */
export function focusCurrentWindow(): void {
  let current: Window;
  try {
    current = getCurrentWindow();
  } catch {
    // No Tauri window exists.
    return;
  }
  void bringWindowForward(current);
}

/** The quit flow. */
interface QuitFlow {
  readonly kind: "quit";
  /** The loss list of the last dialog that the user confirmed, or null. */
  confirmed: QuitLoss | null;
  /**
   * The project, as the save prompt showed it, for which the user chose "Don't Save" in this
   * flow, or null (ADR 089). A later answer to a dialog that does not list the project keeps it,
   * so a plain Quit for another loss does not end the answer. Save of the save prompt clears it:
   * that is the newer answer for the project.
   */
  dontSave: QuitProjectLoss | null;
}

/**
 * The Clear Timeline flow. `saved` is true after Save of its save prompt ended with `saved` or
 * `busy`.
 */
interface ClearFlow {
  readonly kind: "clear";
  saved: boolean;
}

/**
 * The open of a project, or the restore of an entry (ADR 089), from the request until the open
 * step ends. `answer` settles the question of its prompt while it shows
 * (`confirmWorkToLose` acts on the answer itself), and it is null otherwise. `restore` is true
 * for a restore.
 */
interface OpenFlow {
  readonly kind: "open";
  readonly restore: boolean;
  answer: ((answer: DropContentAnswer) => void) | null;
}

type Flow = QuitFlow | ClearFlow | OpenFlow;

export function createQuitGuard(dependencies: QuitGuardDependencies = {}): QuitGuard {
  const queueStore = dependencies.queueStore ?? exportQueueStore;
  const readInput = dependencies.readInput ?? (() => readQuitGuardInput(queueStore));
  const confirmQuit = dependencies.confirmQuit ?? invokeConfirmQuit;
  const importPaths =
    dependencies.importPaths ??
    ((
      paths: readonly string[],
      index: number | null,
      report: ((report: ImportClipsReport) => void) | null,
    ) => importClips(paths, index, report === null ? {} : { onReport: report }));
  const waitForTrimCommit = dependencies.waitForTrimCommit ?? (() => whenTrimSettled());
  const isTrimWaiting = dependencies.isTrimWaiting ?? isPageTrimWaiting;
  const readTrimReleases =
    dependencies.readTrimReleases ?? (() => segmentTrimSession.getReleaseCount());
  const reportOpenError =
    dependencies.reportOpenError ??
    ((error: ImportMediaError) => {
      mediaStore.getState().reportError(error);
    });
  const clearTimeline =
    dependencies.clearTimeline ?? (() => timelineStore.getState().clearTimeline());
  const focusWindow = dependencies.focusWindow ?? focusCurrentWindow;
  const saveStep = dependencies.saveStep ?? projectSaveStep;
  const reportSaveError =
    dependencies.reportSaveError ??
    ((error: ProjectSaveError) => {
      projectSaveErrorStore.getState().report(error);
    });

  const readSaveFailures =
    dependencies.readSaveFailures ?? (() => projectSaveErrorStore.getState().failures);
  const autosave = dependencies.autosave ?? autosaveController;

  const store = createStore<QuitGuardState>()(() => ({ prompt: null }));

  // True from the call of `confirm_quit` until it fails. A call that resolves leaves it true:
  // Rust has confirmed the quit and queued the exit, so the application is ending, and a
  // later request must not show a dialog in a window that is about to close.
  let quitting = false;

  // The flow that runs, or null. A step that waits goes on only while its flow is still this
  // value, so a flow that ended or that a quit dropped does nothing more. Only `setFlow` changes
  // it, so the listeners of `subscribe` hear each change.
  let flow: Flow | null = null;

  /** The listeners of `subscribeMatchingImports`. */
  const importListeners = new Set<(report: ImportClipsReport) => void>();

  /** Gives the report of an import of a request that can match to each listener. */
  function reportMatchingImport(report: ImportClipsReport): void {
    for (const listener of [...importListeners]) {
      listener(report);
    }
  }

  /** The listeners of `subscribe`, the last value of `canOpen` they heard, and the queued check. */
  const freeListeners = new Set<() => void>();
  let heardFree = true;
  let checkQueued = false;

  /**
   * Tells the listeners of `subscribe` when `canOpen` changed, in a microtask after the call that
   * changed it, so they never see a step in the middle of a change.
   */
  function noteChange(): void {
    if (checkQueued) {
      return;
    }
    checkQueued = true;
    queueMicrotask(() => {
      checkQueued = false;
      const free = isFree();
      if (free === heardFree) {
        return;
      }
      heardFree = free;
      for (const listener of [...freeListeners]) {
        listener();
      }
    });
  }

  store.subscribe(noteChange);

  function setFlow(next: Flow | null): void {
    flow = next;
    noteChange();
  }

  function setQuitting(next: boolean): void {
    quitting = next;
    noteChange();
  }

  /** Settles the prompt of an open flow with `answer`, when it shows. */
  function answerOpen(current: OpenFlow, answer: DropContentAnswer): void {
    const settle = current.answer;
    current.answer = null;
    settle?.(answer);
  }

  /**
   * Ends the flow that runs, with no other change. The prompt of an open answers Cancel, so the open
   * step stops.
   */
  function dropFlow(): void {
    const dropped = flow;
    setFlow(null);
    if (dropped?.kind === "open") {
      answerOpen(dropped, "cancel");
    }
  }

  /** True when no prompt shows, no flow runs, and the quit did not start. */
  function isFree(): boolean {
    return !quitting && flow === null && store.getState().prompt === null;
  }

  /**
   * The prompt of the open of a project (ADR 072, "Before the content is dropped"; ADR 095). It
   * shows only inside the open flow that runs, while no prompt shows and the quit did not start.
   * Otherwise it answers Cancel at once. It answers the button of the user. The save prompt names
   * the file of the project, or says that the project has no file, at the moment it shows.
   */
  function askBeforeOpen({
    workToLose,
    subtitles,
  }: DropContentLoss): Promise<DropContentAnswer> {
    const current = flow;
    if (
      quitting ||
      current?.kind !== "open" ||
      current.answer !== null ||
      store.getState().prompt !== null
    ) {
      return Promise.resolve("cancel");
    }
    return new Promise<DropContentAnswer>((resolve) => {
      current.answer = resolve;
      const project = workToLose ? { fileName: readInput().project.fileName } : null;
      store.setState({
        prompt: current.restore
          ? { kind: "open", project, subtitles, restore: true }
          : { kind: "open", project, subtitles },
      });
    });
  }

  const openStep = (dependencies.createOpenStep ?? createPageOpenStep)(askBeforeOpen);

  /**
   * Runs `start` as an open flow until it ends: the open of a project file, or the restore of an
   * entry. The flow first waits for a released trim that waits for its commit
   * (`waitForTrimCommit`). Only a quit drops an open flow, so a drop during that wait answers
   * `dropped` and `start` never runs. The save step of the page reports a save of the save prompt
   * that failed itself (`createPageOpenStep`), so a `stopped` result shows nothing more here. The
   * project dialog shows each other error.
   */
  async function runOpenFlow<T>(
    restore: boolean,
    start: () => Promise<T>,
    dropped: T,
  ): Promise<T> {
    const current: OpenFlow = { kind: "open", restore, answer: null };
    setFlow(current);
    try {
      // A released trim that waits for its frame delays the open, and does not drop it. The
      // wait is a part of the flow, so a quit during it drops the flow, and the open does not
      // start.
      const trim = waitForTrimCommit();
      if (trim !== null) {
        await trim;
        if (flow !== current) {
          return dropped;
        }
      }
      return await start();
    } finally {
      if (flow === current) {
        setFlow(null);
      }
    }
  }

  /** Opens one project file with the open step, as an open flow until the step ends. */
  function openProject(
    path: string,
    options: OpenProjectOptions = {},
  ): Promise<OpenProjectResult> {
    return runOpenFlow(false, () => openStep.open(path, options), {
      status: "canceled",
    });
  }

  /**
   * Restores one entry with the open step, as an open flow until the step ends (ADR 089). The open
   * step reads the entry through the autosave, and its step 8 makes the entry the entry of the
   * project.
   */
  function restoreEntry(
    entry: RestoreEntry,
    options: RestoreProjectOptions,
  ): Promise<RestoreProjectResult> {
    return runOpenFlow<RestoreProjectResult>(
      true,
      () => openStep.restore(entry, options),
      { status: "canceled", by: "quit" },
    );
  }

  /**
   * Reports `projectNotAlone` in a turn of its own in the line of the imports, so the report
   * comes after each import that runs or waits and does not drop it.
   */
  function reportNotAlone(): Promise<unknown[]> {
    return runInImportLine(() => {
      reportOpenError(new ImportMediaError({ code: "projectNotAlone" }));
      return Promise.resolve([]);
    });
  }

  /**
   * Calls `confirm_quit` with the token of the recovery session (ADR 073) and the entries to
   * discard (ADR 089). The caller read the losses in the same step. From this call the autosave
   * puts no command in its line. When the call resolves, the application is ending, and the
   * autosave closes.
   *
   * @param dontSaveHolds True when the user chose "Don't Save" for the project in this flow and
   *   the answer still holds: `discardAutosaves` then names the entry of the project.
   */
  function quit(dontSaveHolds: boolean): void {
    setFlow(null);
    setQuitting(true);
    const token = autosave.token();
    const discardAutosaves = autosave.quitDiscardList(dontSaveHolds);
    const resume = autosave.suspend();
    confirmQuit(token, discardAutosaves).then(
      () => {
        autosave.close();
      },
      () => {
        // The application did not end, for example outside the Tauri shell. A later request
        // runs the decision again, and the autosave works again.
        setQuitting(false);
        resume();
      },
    );
  }

  /**
   * Runs `next` now when no save step runs. Otherwise it runs `next` after the step, while
   * `current` is still the flow (ADR 072: the quit and Clear Timeline wait for the save step
   * that runs, and then they test the project). `next` gets true when a save error was reported
   * during the wait.
   */
  function afterSaveStep(
    current: Flow,
    next: (errorDuringWait: boolean) => void,
  ): void {
    if (!saveStep.isRunning()) {
      next(false);
      return;
    }
    const failuresBefore = readSaveFailures();
    void saveStep.whenIdle().then(() => {
      if (flow === current) {
        next(saveFailedSince(failuresBefore));
      }
    });
  }

  /**
   * Save of the save prompt. It runs the save step itself, with no test of the conditions of the
   * Save action. A save dialog that the user canceled ends the flow. A failed save ends the flow
   * and shows its error. After `saved`, or `busy` when another step started meanwhile, the flow
   * goes on with `next`, which waits for the step that runs.
   *
   * The error of a failed save shows also when a quit dropped the flow meanwhile: the user asked
   * for that save. A dropped flow does nothing else, so it never goes on and never clears.
   */
  function saveFromPrompt(current: Flow, next: () => void): void {
    const ended = () => flow !== current;
    void saveStep.save("save").then(
      (result) => {
        if (result.status === "failed") {
          if (!ended()) {
            setFlow(null);
          }
          reportSaveError(result.error);
          return;
        }
        if (ended()) {
          return;
        }
        if (result.status === "canceled") {
          setFlow(null);
          return;
        }
        next();
      },
      () => {
        // The save step does not reject. A rejection ends the flow with no change.
        if (!ended()) {
          setFlow(null);
        }
      },
    );
  }

  /**
   * True when a save error was reported after `before`, a value of `readSaveFailures`: a save
   * failed during a wait. The count does not go back when the user closes the error dialog.
   */
  function saveFailedSince(before: number): boolean {
    return readSaveFailures() !== before;
  }

  /**
   * Waits for a released trim that waits for its result, for `QUIT_TRIM_WAIT_MS` at most, and
   * calls `next` with true when the trim still waits then (ADR 089). With no trim that waits, it
   * calls `next` in the same call.
   */
  function afterTrimWait(next: (trimWaits: boolean) => void): void {
    const trim = waitForTrimCommit();
    if (trim === null) {
      next(false);
      return;
    }
    let settled = false;
    const timer = setTimeout(() => {
      if (!settled) {
        settled = true;
        next(true);
      }
    }, QUIT_TRIM_WAIT_MS);
    void trim.then(() => {
      if (!settled) {
        settled = true;
        clearTimeout(timer);
        next(false);
      }
    });
  }

  /**
   * One read of the losses of the quit flow (ADR 072, ADR 089): wait for the save step that runs,
   * bring the main window forward, wait for a released trim, run the autosave test, and decide in
   * the same step as the end of the test. A save error that was reported while the flow waited
   * ends the flow. A save step that runs at the end of either wait makes the flow read again after
   * it.
   */
  function readLosses(current: QuitFlow): void {
    afterSaveStep(current, (errorDuringWait) => {
      if (errorDuringWait) {
        // The save that the quit waited for failed, and its error shows. A quit now would hide
        // it, so the flow ends with no quit and no prompt. The user can quit again after it.
        setFlow(null);
        return;
      }
      // A trim gets its frame only while the window shows (ADR 089).
      focusWindow();
      const failuresBefore = readSaveFailures();
      /**
       * The answer to a save at the end of a wait: true when the read goes on. A save that failed
       * during the wait ends the flow, and a save that runs makes the flow read again after it.
       */
      const goesOn = (): boolean => {
        if (flow !== current) {
          return false;
        }
        if (saveFailedSince(failuresBefore)) {
          setFlow(null);
          return false;
        }
        if (saveStep.isRunning()) {
          readLosses(current);
          return false;
        }
        return true;
      };
      afterTrimWait((trimWaits) => {
        if (!goesOn()) {
          return;
        }
        if (trimWaits) {
          // The project is a loss, as when the autosave test fails.
          decide(current, { holds: false, trimWaits: true });
          return;
        }
        void autosave.runAutosaveTest((holds) => {
          if (goesOn()) {
            decide(current, { holds, trimWaits: false });
          }
        });
      });
    });
  }

  /**
   * The decision of a read of the losses, in the same step as the end of its waits. The quit
   * continues when nothing would be lost, or when the dialogs that the user answered cover each
   * loss: the last dialog that the user confirmed, with the project of "Don't Save" in this flow
   * when that dialog did not list a project. A trim that waits is covered only by a dialog that
   * listed a trim that waits, with no trim released after it showed (`isLossListed`). The read
   * that would quit tests again that no trim waits, and calls `confirm_quit` in the same step. A
   * trim that started to wait during the autosave test makes the flow read again. Otherwise the
   * quit prompt shows.
   */
  function decide(current: QuitFlow, waits: Omit<QuitReadFacts, "trimReleases">): void {
    const facts: QuitReadFacts = { ...waits, trimReleases: readTrimReleases() };
    const input = readInput();
    const decision = decideQuit(input, facts);
    const covered =
      current.confirmed === null
        ? null
        : {
            ...current.confirmed,
            project: current.confirmed.project ?? current.dontSave,
          };
    if (!decision.ask || (covered !== null && isLossListed(decision.loss, covered))) {
      if (!facts.trimWaits && isTrimWaiting()) {
        readLosses(current);
        return;
      }
      store.setState({ prompt: null });
      // "Don't Save" holds while the project has the identity and the content that the save
      // prompt showed (ADR 089), also after a later dialog for another loss.
      quit(isProjectLossListed(input.project, current.dontSave));
      return;
    }
    store.setState({ prompt: { kind: "quit", loss: decision.loss } });
    focusWindow();
  }

  /**
   * Steps 1 and 2 of the Clear Timeline flow: wait for the save step, and clear or ask.
   *
   * After Save of its save prompt, a project with no changes to save clears with no second
   * question. Otherwise the flow decides again and shows the form that the decision gives. The
   * project can close during the write, as when the last clip goes and an Undo brings it back,
   * and the sequence then holds segments that the file does not have: the plain form asks for
   * them.
   */
  function runClearFlow(current: ClearFlow): void {
    afterSaveStep(current, () => {
      const input = readInput();
      if (current.saved && !input.project.hasChangesToSave) {
        setFlow(null);
        clearTimeline();
        return;
      }
      const decision = decideClear(input);
      if (decision.form === "none") {
        setFlow(null);
        clearTimeline();
        return;
      }
      store.setState({ prompt: { kind: "clear", change: decision } });
    });
  }

  /** Closes the prompt that shows, and returns it with its flow, or null when none shows. */
  function takeAnswer(): { prompt: QuitGuardPrompt; current: Flow } | null {
    const prompt = store.getState().prompt;
    const current = flow;
    if (prompt === null || current === null) {
      return null;
    }
    store.setState({ prompt: null });
    return { prompt, current };
  }

  return {
    store,
    openStep,
    canOpen: isFree,

    subscribe: (listener) => {
      freeListeners.add(listener);
      return () => {
        freeListeners.delete(listener);
      };
    },

    subscribeMatchingImports: (listener) => {
      importListeners.add(listener);
      return () => {
        importListeners.delete(listener);
      };
    },

    requestRestore: (entry, options = {}) => {
      if (!isFree()) {
        return Promise.resolve({ status: "blocked" });
      }
      return restoreEntry(entry, options);
    },

    requestOpenProject: (path, options = {}) => {
      if (!isFree()) {
        return Promise.resolve({ status: "blocked" });
      }
      return openProject(path, options);
    },

    requestQuit: () => {
      if (quitting) {
        return;
      }
      // ADR 072: a quit stops an open that is before step 8 first, as Cancel does. The project
      // dialog closes, and nothing of the session changes. A restore that the quit stops answers
      // `canceled` by `quit`, and its entry stays (ADR 089).
      if (openStep.isOpening()) {
        openStep.cancel("quit");
      }
      if (flow?.kind === "quit") {
        return;
      }
      if (flow !== null) {
        // The user asked to quit, and the quit prompt takes the place of the clear prompt or of
        // the save prompt of an open. The dropped flow never clears, and the open stops.
        dropFlow();
        store.setState({ prompt: null });
      }
      const current: QuitFlow = { kind: "quit", confirmed: null, dontSave: null };
      setFlow(current);
      readLosses(current);
    },

    requestOpen: (paths, index = null) => {
      // The dialog is modal, so no entry point can reach this while it is open. The test is a
      // guard, so that an import never starts under an unanswered prompt or inside a flow.
      if (!isFree()) {
        return Promise.resolve([]);
      }
      const request = classifyOpenPaths(typeof paths === "string" ? [paths] : paths);
      switch (request.kind) {
        case "media":
          // ADR 089: the files of the Open action and of a drop can match.
          return importPaths(request.paths, index, reportMatchingImport);
        case "project":
          // A project replaces the sequence, so the place of a drop has no effect.
          return openProject(request.path);
        case "projectNotAlone":
          return reportNotAlone();
      }
    },

    requestMedia: (paths) => {
      if (!isFree()) {
        return Promise.resolve([]);
      }
      // The dialog lists no project files. A project file typed into it opens nothing.
      if (paths.some((path) => path.trim().length > 0 && hasProjectExtension(path))) {
        return reportNotAlone();
      }
      // ADR 089: the export dialog does not match its added files.
      return importPaths(paths, null, null);
    },

    requestClear: () => {
      if (!isFree()) {
        return;
      }
      const current: ClearFlow = { kind: "clear", saved: false };
      setFlow(current);
      runClearFlow(current);
    },

    confirm: () => {
      const answer = takeAnswer();
      if (answer === null) {
        return;
      }
      const { prompt, current } = answer;
      if (prompt.kind === "open" && current.kind === "open") {
        // Open or Continue of the plain prompt, or Save of the save prompt. The open step runs the
        // save itself, and the open flow goes on during the write.
        answerOpen(current, prompt.project === null ? "continue" : "save");
        return;
      }
      if (prompt.kind === "quit" && current.kind === "quit") {
        if (prompt.loss.project === null) {
          // Quit of the plain dialog.
          current.confirmed = prompt.loss;
          readLosses(current);
          return;
        }
        // Save of the save prompt. The project is listed no more, so a project that still has
        // work to lose after the write shows the prompt again. Save is the newer answer for the
        // project, so an earlier "Don't Save" ends. The other losses stay listed, also the
        // subtitles, which Save does not write.
        current.dontSave = null;
        saveFromPrompt(current, () => {
          current.confirmed = { ...prompt.loss, project: null };
          readLosses(current);
        });
        return;
      }
      if (prompt.kind === "clear" && current.kind === "clear") {
        if (prompt.change.form === "plain") {
          setFlow(null);
          clearTimeline();
          return;
        }
        saveFromPrompt(current, () => {
          current.saved = true;
          runClearFlow(current);
        });
      }
    },

    discard: () => {
      const prompt = store.getState().prompt;
      // Only the save prompt has a discard button.
      const isSavePrompt =
        prompt !== null &&
        (prompt.kind === "clear"
          ? prompt.change.form === "save"
          : (prompt.kind === "open" ? prompt : prompt.loss).project !== null);
      if (!isSavePrompt) {
        return;
      }
      const answer = takeAnswer();
      if (answer === null) {
        return;
      }
      const { prompt: shown, current } = answer;
      if (shown.kind === "open" && current.kind === "open") {
        answerOpen(current, "dontSave");
        return;
      }
      if (shown.kind === "quit" && current.kind === "quit") {
        current.confirmed = shown.loss;
        current.dontSave = shown.loss.project;
        readLosses(current);
        return;
      }
      if (shown.kind === "clear" && current.kind === "clear") {
        setFlow(null);
        clearTimeline();
      }
    },

    cancel: (shown) => {
      const prompt = store.getState().prompt;
      if (prompt === null || (shown !== undefined && shown !== prompt)) {
        return;
      }
      store.setState({ prompt: null });
      if (flow?.kind === "open") {
        // Cancel of the prompt of an open: the open step stops, and its flow ends with it.
        answerOpen(flow, "cancel");
        return;
      }
      setFlow(null);
    },
  };
}

/** The quit guard of the application. `QuitGuardDialog` shows its prompt. */
export const quitGuard: QuitGuard = createQuitGuard();
