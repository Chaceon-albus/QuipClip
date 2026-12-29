/**
 * Pure rules that decide whether a quit, or Clear Timeline, loses work (ADR 027, ADR 052,
 * ADR 072, ADR 089), and the text of the prompt of the open of a project (ADR 072, ADR 095).
 *
 * A quit loses the work to lose of the project (ADR 089), the changes of subtitles that no file has
 * (ADR 095), a live export, the exports that wait in the queue, a speech recognition that runs
 * (ADR 110), and an unsaved preset draft. The
 * pending In point is not a loss of the quit (ADR 089). When the project has work to lose, the quit
 * dialog is the save prompt of ADR 072: it names the file of the project, or it says that the
 * project has no file, and it has Save, Don't Save and Cancel. Otherwise the quit dialog is the
 * plain dialog of ADR 027.
 *
 * An import adds clips to the sequence and replaces nothing, so it asks nothing (ADR 052).
 * Clear Timeline removes every clip and every segment, and so it closes the project (ADR 072).
 * It is one edit: Undo brings the clips and the segments back, but not the file of the project.
 * It shows the save prompt when the project has a file and is modified. Otherwise it asks as
 * ADR 052 requires when segments exist. It still names the pending In point, and it runs no
 * autosave test (ADR 089). It does not name the changes of subtitles, because Undo brings the
 * subtitles back (ADR 095).
 *
 * The rules have no DOM, no React, no store and no Tauri runtime, so a test can run them in
 * node. They return catalog keys and values, and they do not call the i18n runtime. Each line
 * of a prompt is one complete catalog message, so no sentence is assembled from fragments
 * (ADR 011).
 */

import type { ExportQueueState, ExportStatus } from "@/features/export";
import { isExportRunLive } from "@/features/export/runState";
import type { ProjectContent } from "@/features/project/document";
import {
  areSubtitlesListed,
  type UnexportedSubtitles,
} from "@/features/speech/result/unexported";
import { liveSegments, type TimelineTruth } from "@/features/timeline";

/**
 * The work of the timeline that the rules read: the stored marks, not their projection on the
 * sequence (`timelineWorkOf`).
 */
export interface TimelineWorkInput {
  /** The number of the live segments of the sequence (`liveSegments`). */
  readonly segmentCount: number;
  /** True when the timeline stores a pending In mark (`pendingIn`). */
  readonly hasPendingIn: boolean;
}

/** The facts of the project that the rules read (ADR 072). */
export interface ProjectWorkInput {
  /** True when the project has changes to save (`hasChangesToSaveNow`). */
  readonly hasChangesToSave: boolean;
  /** True when the project has a file and is modified (`isProjectModified`). */
  readonly isModifiedFile: boolean;
  /** The name of the file of the project, or null for a project with no file. */
  readonly fileName: string | null;
  /**
   * The identity of the project (`ProjectState.identity`). It changes when the project closes and
   * when an open or a restore changes the session, so a dialog that listed one project does not
   * cover another one.
   */
  readonly identity: number;
  /**
   * The content of the session (`projectContentOf`). The answer to the save prompt of a quit holds
   * only while the project has the identity and the content that the prompt showed (ADR 089).
   */
  readonly content: ProjectContent;
}

/** Everything that the quit decision and the clear decision read. */
export interface QuitGuardInput {
  readonly timeline: TimelineWorkInput;
  readonly project: ProjectWorkInput;
  /** The subtitles with changes that no file has (`readUnexportedSubtitles`). */
  readonly subtitles: UnexportedSubtitles;
  readonly exportStatus: ExportStatus;
  /** The `tracking` field of the export store. With the status, it decides `exportActive`. */
  readonly exportTracking: boolean;
  /**
   * The name of the preset draft with unsaved edits, or null when no draft holds one. The
   * name can be empty, for a new preset with no name yet.
   */
  readonly unsavedPresetName: string | null;
  /** The exports that a quit drops before they start (`countQueuedExports`). */
  readonly queuedExports: number;
  /** The number of the speech recognition that runs, or null (`runningRecognitionJob`). */
  readonly recognitionJob: number | null;
}

/** The work of the project that a quit or an open would lose (ADR 072, ADR 089). */
export interface ProjectLoss {
  /** The name of the file of the project, or null for a project with no file. */
  readonly fileName: string | null;
}

/**
 * Why the project is a loss of a quit (ADR 089):
 *
 * - `modified`: the project has a file, and it is modified.
 * - `notAutosaved`: the project has no file and one or more segments, and the autosave test did
 *   not confirm that the autosave holds the work: the autosave failed, or it did not end in time.
 * - `trimWaits`: a trim that the user released still waits for its result after the wait of the
 *   quit.
 */
export type QuitProjectLossCause = "modified" | "notAutosaved" | "trimWaits";

/** The work of the project that a quit would lose, with the identity and the content of it. */
export interface QuitProjectLoss extends ProjectLoss {
  /** The identity of the project whose work this is (`ProjectWorkInput.identity`). */
  readonly identity: number;
  /** The content of the session at the read (`ProjectWorkInput.content`). */
  readonly content: ProjectContent;
  /** Why the project is a loss. */
  readonly cause: QuitProjectLossCause;
  /**
   * True when the project has a file and the file is modified (`ProjectWorkInput.isModifiedFile`).
   * A file that is not modified is a loss only while a trim waits, and the prompt then does not
   * say that the file has changes that are not saved.
   */
  readonly modified: boolean;
  /**
   * The number of trims that the user released, at the read (`QuitReadFacts.trimReleases`). An
   * answer covers a trim that waits only when its prompt listed a trim that waits with the same
   * number (`isLossListed`).
   */
  readonly trimReleases: number;
}

/**
 * The facts of the read of the losses of a quit that come from its waits (ADR 089), not from the
 * stores.
 */
export interface QuitReadFacts {
  /** True when the autosave holds the work at the end of the autosave test of this read. */
  readonly holds: boolean;
  /** True when a released trim still waits for its result after the wait of this read. */
  readonly trimWaits: boolean;
  /**
   * The number of trims that the user released, read in the same step as the decision of this
   * read (`SegmentTrimSession.getReleaseCount`). A trim released after a prompt showed makes
   * the number larger than the number of that prompt.
   */
  readonly trimReleases: number;
}

/** What a quit would lose now. */
export interface QuitLoss {
  /** The work to lose of the project, or null when it has no work to lose (ADR 089). */
  readonly project: QuitProjectLoss | null;
  /**
   * The subtitles with changes that no file has (ADR 095). Neither the project file nor the autosave
   * holds subtitles, so Save of the save prompt does not keep them.
   */
  readonly subtitles: UnexportedSubtitles;
  /**
   * True while the export run is live (`isExportRunLive`): preparing, running, or publishing,
   * or failed while the store still tracks the run. A Stop request that failed gives that
   * `failed`, and the backend still encodes. A quit stops the run (ADR 017).
   */
  readonly exportActive: boolean;
  /**
   * The number of exports that wait in the queue or have no answer to their submission for
   * the queue. The exit closes the queue, and the backend drops them with no message
   * (ADR 049). A submission for the queue can also start at once when the slot is free. The
   * exit then cancels that run, which is still lost work.
   */
  readonly queuedExports: number;
  /**
   * The number of the speech recognition that runs, or null (ADR 110). The exit cancels it. A
   * recognition that the page already canceled is no loss.
   */
  readonly recognitionJob: number | null;
  /** The name of the preset draft with unsaved edits, or null. */
  readonly unsavedPreset: string | null;
}

export interface QuitDecision {
  /** True when the quit must ask the user first. False lets the quit continue at once. */
  readonly ask: boolean;
  readonly loss: QuitLoss;
}

/** The plain form of the clear prompt (ADR 052): the sequence has segments. */
export interface PlainClearPrompt {
  readonly form: "plain";
  /** The number of segments on the sequence. The clear removes them. */
  readonly segments: number;
  /** True when the sequence has a pending In point. The clear removes it. */
  readonly pendingIn: boolean;
}

/** The save form of the clear prompt (ADR 072): the project has a file and is modified. */
export interface SaveClearPrompt {
  readonly form: "save";
  /** The name of the file of the project. */
  readonly fileName: string;
  /** True when the sequence has a pending In point. The clear removes it. */
  readonly pendingIn: boolean;
}

/** The form of the dialog that asks before Clear Timeline. */
export type ClearPrompt = PlainClearPrompt | SaveClearPrompt;

/** What Clear Timeline does now: clear at once, or ask with one form of the prompt. */
export type ClearDecision = { readonly form: "none" } | ClearPrompt;

/** One catalog message, with its named values. */
export interface QuitGuardMessage {
  readonly key: string;
  readonly values?: Readonly<Record<string, string | number>>;
}

/** The text of a confirmation dialog, as catalog messages. */
export interface QuitGuardPromptView {
  readonly title: QuitGuardMessage;
  /** One complete sentence per line. The dialog shows them as a list, in this order. */
  readonly lines: readonly QuitGuardMessage[];
  readonly confirm: QuitGuardMessage;
  /** True when the confirm button discards work, so it takes the destructive style. */
  readonly destructive: boolean;
  /**
   * The discard button of the save prompt, "Don't Save" (ADR 031, ADR 072), or null for a
   * dialog with no such button.
   */
  readonly discard: QuitGuardMessage | null;
}

/**
 * The number of exports that a quit drops before they start: the runs that wait in the queue,
 * less the runs that the user removes, and the submissions for the queue that have no answer
 * yet (`enqueuing`). A run in `removing` is on its way out of the queue, because the user
 * asked for that. A submission that starts a new batch is not counted: the export store
 * shows it as the live run, and `exportActive` names it.
 */
export function countQueuedExports(
  queue: Pick<ExportQueueState, "waiting" | "removing" | "enqueuing">,
): number {
  const waiting = queue.waiting.filter((runId) => !queue.removing.includes(runId));
  return waiting.length + queue.enqueuing;
}

/**
 * The work of the timeline from its stored truth: the number of the live segments, as
 * `hasChangesToSaveNow` counts them, and the stored pending In mark.
 *
 * It does not read the projected values (`segments`, `pendingInPts`, `sourceId`). A segment or a
 * pending In whose position the sequence cannot project, such as on a sequence with no virtual
 * axis, is still work that a quit or Clear Timeline loses.
 */
export function timelineWorkOf(
  timeline: Pick<
    TimelineTruth,
    "clips" | "sequenceSegments" | "sequenceSources" | "pendingIn"
  >,
): TimelineWorkInput {
  return {
    segmentCount: liveSegments(timeline).length,
    hasPendingIn: timeline.pendingIn !== null,
  };
}

/**
 * The cause of the work to lose of the project at a read of the losses of a quit (ADR 089), or
 * null when the project has no work to lose:
 *
 * - A trim that still waits makes the project a loss, as when the autosave test fails.
 * - A project with a file has work to lose when it is modified.
 * - A project with no file has work to lose when it has one or more segments and the autosave
 *   does not hold the work.
 */
function quitProjectLossCause(
  project: ProjectWorkInput,
  facts: QuitReadFacts,
): QuitProjectLossCause | null {
  if (facts.trimWaits) {
    return "trimWaits";
  }
  if (project.fileName !== null) {
    return project.isModifiedFile ? "modified" : null;
  }
  // With no file, `hasChangesToSave` is true when the sequence has one or more segments.
  return project.hasChangesToSave && !facts.holds ? "notAutosaved" : null;
}

/**
 * Decides whether a quit asks first, and what it would lose.
 *
 * The quit asks when the project has work to lose (ADR 089), or for subtitles with changes that no
 * file has (ADR 095), a live export, one or more queued exports, a speech recognition that runs
 * (ADR 110), or an unsaved preset draft.
 * Otherwise it continues at once. A pending In point is not a loss of the quit (ADR 089).
 *
 * @param facts The result of the autosave test and of the wait for a trim of this read.
 */
export function decideQuit(input: QuitGuardInput, facts: QuitReadFacts): QuitDecision {
  const cause = quitProjectLossCause(input.project, facts);
  const loss: QuitLoss = {
    project:
      cause === null
        ? null
        : {
            fileName: input.project.fileName,
            identity: input.project.identity,
            content: input.project.content,
            cause,
            modified: input.project.fileName !== null && input.project.isModifiedFile,
            trimReleases: facts.trimReleases,
          },
    subtitles: input.subtitles,
    exportActive: isExportRunLive({
      status: input.exportStatus,
      tracking: input.exportTracking,
    }),
    queuedExports: input.queuedExports,
    recognitionJob: input.recognitionJob,
    unsavedPreset: input.unsavedPresetName,
  };
  const ask =
    loss.project !== null ||
    loss.subtitles.videos > 0 ||
    loss.exportActive ||
    loss.queuedExports > 0 ||
    loss.recognitionJob !== null ||
    loss.unsavedPreset !== null;
  return { ask, loss };
}

/**
 * True when a dialog that listed `listed` also covers each loss of `next`: a loss that the user
 * already accepted in that dialog (ADR 072). The quit reads the losses again after the user
 * confirms, and it asks again for a loss that the dialog did not list.
 *
 * - The project is covered when the dialog listed the project with the same identity (ADR 073)
 *   and the same content (ADR 089). A project that closed and came back, as after the removal of
 *   the last clip and an Undo, or that an open or a restore gave, is another project, and the
 *   dialog did not show it. A change of the content after the dialog makes the answer to the
 *   save prompt not hold, so the quit reads again and asks again for work to lose.
 * - A project that is a loss because a trim waits (ADR 089) is covered only when the dialog also
 *   listed a trim that waits, and no trim was released after the dialog showed (the same
 *   `trimReleases`). The trim result is work that the dialog did not show otherwise, and a trim
 *   released later does not change the identity or the content before its result.
 * - The changes of subtitles are covered when the dialog listed each of them: the same subtitle, with
 *   the same text or deleted (`areSubtitlesListed`).
 * - The live export is covered when the dialog listed it.
 * - The queued exports are covered when their number is not larger than the listed number.
 * - The speech recognition is covered when the dialog listed the same one. The user can start another
 *   one while the save of a save prompt runs.
 * - The preset draft is covered when no draft holds edits, or the draft has the listed name.
 */
export function isLossListed(next: QuitLoss, listed: QuitLoss): boolean {
  return (
    (next.project === null || isProjectLossCovered(next.project, listed.project)) &&
    areSubtitlesListed(next.subtitles, listed.subtitles) &&
    (!next.exportActive || listed.exportActive) &&
    next.queuedExports <= listed.queuedExports &&
    (next.recognitionJob === null || next.recognitionJob === listed.recognitionJob) &&
    (next.unsavedPreset === null || next.unsavedPreset === listed.unsavedPreset)
  );
}

/**
 * True when a dialog that listed the project loss `listed` covers the project loss `next`
 * (`isLossListed`): the same identity and the same content, and for a trim that waits, a listed
 * trim that waits with the same number of released trims.
 */
function isProjectLossCovered(
  next: QuitProjectLoss,
  listed: QuitProjectLoss | null,
): boolean {
  if (listed === null || !isProjectLossListed(next, listed)) {
    return false;
  }
  return (
    next.cause !== "trimWaits" ||
    (listed.cause === "trimWaits" && listed.trimReleases === next.trimReleases)
  );
}

/**
 * True when a save prompt that listed `listed` covers the project loss `next`: the same identity
 * and the same content (ADR 089). The answer "Don't Save" holds only then.
 */
export function isProjectLossListed(
  next: Pick<QuitProjectLoss, "identity" | "content">,
  listed: Pick<QuitProjectLoss, "identity" | "content"> | null,
): boolean {
  return (
    listed !== null &&
    listed.identity === next.identity &&
    listed.content === next.content
  );
}

/**
 * Decides whether Clear Timeline asks first, and with which form.
 *
 * - The project has a file and is modified: the save form (ADR 072). The clear closes the
 *   project, and Undo does not give the file back.
 * - Otherwise, the sequence has one or more segments: the plain form (ADR 052).
 * - Otherwise the clear asks nothing. A pending In point alone does not ask: it is one mark,
 *   and the user sets it again with one key. When the dialog asks, it also names the pending
 *   In point.
 */
export function decideClear(input: QuitGuardInput): ClearDecision {
  const pendingIn = input.timeline.hasPendingIn;
  if (input.project.isModifiedFile && input.project.fileName !== null) {
    return { form: "save", fileName: input.project.fileName, pendingIn };
  }
  const segments = input.timeline.segmentCount;
  return segments > 0 ? { form: "plain", segments, pendingIn } : { form: "none" };
}

/**
 * The line of the subtitles with changes that no file has (ADR 095), or none. In a save prompt it also
 * says that the project file does not hold subtitles, because the prompt offers Save.
 */
function subtitleLines(
  { videos }: UnexportedSubtitles,
  isSavePrompt: boolean,
): QuitGuardMessage[] {
  return videos === 0
    ? []
    : [
        {
          key: isSavePrompt
            ? "quitGuard.loss.subtitlesNotInProject"
            : "quitGuard.loss.subtitles",
          values: { count: videos },
        },
      ];
}

/** The lines of the losses other than the project, in a fixed order. */
function otherLossLines(loss: QuitLoss): QuitGuardMessage[] {
  const lines = subtitleLines(loss.subtitles, loss.project !== null);
  if (loss.exportActive) {
    lines.push({ key: "quitGuard.loss.export" });
  }
  if (loss.queuedExports > 0) {
    lines.push({ key: "quitGuard.loss.queued", values: { count: loss.queuedExports } });
  }
  if (loss.recognitionJob !== null) {
    lines.push({ key: "quitGuard.loss.recognition" });
  }
  if (loss.unsavedPreset !== null) {
    // A new preset can have no name yet. Empty quotation marks would read as a fault.
    lines.push(
      loss.unsavedPreset.trim() === ""
        ? { key: "quitGuard.loss.presetUnnamed" }
        : { key: "quitGuard.loss.preset", values: { name: loss.unsavedPreset } },
    );
  }
  return lines;
}

/** The line that names the file of the project, or says that the project has no file. */
function projectLine(fileName: string | null): QuitGuardMessage {
  return fileName === null
    ? { key: "quitGuard.project.noFile" }
    : { key: "quitGuard.project.file", values: { name: fileName } };
}

/**
 * The line that says why the project is a loss (ADR 089), or none: a project with no file whose
 * autosave QuipClip could not confirm, or a trim whose result QuipClip did not get in time.
 */
function causeLines(cause: QuitProjectLossCause): QuitGuardMessage[] {
  switch (cause) {
    case "trimWaits":
      return [{ key: "quitGuard.project.trimWaits" }];
    case "notAutosaved":
      return [{ key: "quitGuard.project.notAutosaved" }];
    default:
      return [];
  }
}

/**
 * The lines of the project in the save prompt of a quit (ADR 072, ADR 089):
 *
 * - No file: the line of no file, then the line of the cause (`notAutosaved` or `trimWaits`).
 * - A file that is modified: the line that names the file, then the line of a trim whose result
 *   QuipClip did not get in time, when that is also true.
 * - A file that is not modified, which is a loss only because of the trim: one line that names
 *   the file and says that QuipClip did not get the result of the trim in time
 *   (`fileTrimWaits`). The file has no changes that are not saved, so the line of the file
 *   would be false.
 */
function projectLossLines(project: QuitProjectLoss): QuitGuardMessage[] {
  if (project.fileName === null) {
    return [projectLine(null), ...causeLines(project.cause)];
  }
  if (!project.modified) {
    return project.cause === "trimWaits"
      ? [{ key: "quitGuard.project.fileTrimWaits", values: { name: project.fileName } }]
      : [];
  }
  return [projectLine(project.fileName), ...causeLines(project.cause)];
}

/**
 * Presents the quit dialog. It lists only the lines that apply, in a fixed order.
 *
 * With work of the project to lose, it is the save prompt (ADR 072): the lines of the project
 * come first (`projectLossLines`), Save is the primary button, and "Don't Save" is the discard
 * button. Save keeps the work, so it has no destructive style. Otherwise it is the plain dialog
 * of ADR 027, with a destructive Quit.
 */
export function presentQuitPrompt(loss: QuitLoss): QuitGuardPromptView {
  if (loss.project === null) {
    return {
      title: { key: "quitGuard.quit.title" },
      lines: otherLossLines(loss),
      confirm: { key: "quitGuard.quit.confirm" },
      destructive: true,
      discard: null,
    };
  }
  return {
    title: { key: "quitGuard.quit.saveTitle" },
    lines: [...projectLossLines(loss.project), ...otherLossLines(loss)],
    confirm: { key: "quitGuard.save" },
    destructive: false,
    discard: { key: "quitGuard.dontSave" },
  };
}

/** What the open of a project would drop, for its prompt. */
export interface OpenLoss {
  /** The work to lose of the project (ADR 089), or null when it has none. */
  readonly project: ProjectLoss | null;
  /** The subtitles with changes that no file has (ADR 095). */
  readonly subtitles: UnexportedSubtitles;
}

/**
 * Presents the prompt of the open of a project (ADR 072, "Before the content is dropped").
 *
 * - The save form, when the project has work to lose (ADR 089): its own title, the line that names
 *   the file of the project or says that the project has no file, Save as the primary button and
 *   "Don't Save" as the discard button. A project with no file has work to lose only when the
 *   autosave test does not confirm that the autosave holds it, so its prompt also says that QuipClip
 *   could not confirm that the work is autosaved. The line of the subtitles comes last.
 * - The plain form, when only subtitles have changes that no file has (ADR 095): their line, and a
 *   destructive Open. The autosave of the project stays, so the form has no "Don't Save".
 *
 * A restore is an open (ADR 089, "Continue an entry"), with the same prompt, its own titles, and
 * Continue in place of Open.
 */
export function presentOpenPrompt(
  { project, subtitles }: OpenLoss,
  restore = false,
): QuitGuardPromptView {
  if (project === null) {
    return {
      title: { key: restore ? "quitGuard.open.restoreTitle" : "quitGuard.open.title" },
      lines: subtitleLines(subtitles, false),
      confirm: {
        key: restore ? "quitGuard.open.restoreConfirm" : "quitGuard.open.confirm",
      },
      destructive: true,
      discard: null,
    };
  }
  return {
    title: {
      key: restore ? "quitGuard.open.restoreSaveTitle" : "quitGuard.open.saveTitle",
    },
    lines: [
      projectLine(project.fileName),
      ...(project.fileName === null ? causeLines("notAutosaved") : []),
      ...subtitleLines(subtitles, true),
    ],
    confirm: { key: "quitGuard.save" },
    destructive: false,
    discard: { key: "quitGuard.dontSave" },
  };
}

/**
 * Presents the dialog that asks before Clear Timeline.
 *
 * - The plain form: the segments line says that Undo brings the segments back.
 * - The save form (ADR 072): a line names the file of the project, a line says that Clear
 *   Timeline closes the project, and a line says that Undo brings the videos and the segments
 *   back but not the file. Save is the primary button and "Don't Save" the discard button.
 *
 * The pending In line appears in both forms, only when a pending In point exists.
 */
export function presentClearPrompt(prompt: ClearPrompt): QuitGuardPromptView {
  const pendingIn: QuitGuardMessage[] = prompt.pendingIn
    ? [{ key: "quitGuard.clear.pendingIn" }]
    : [];
  if (prompt.form === "plain") {
    return {
      title: { key: "quitGuard.clear.title" },
      lines: [
        { key: "quitGuard.clear.segments", values: { count: prompt.segments } },
        ...pendingIn,
      ],
      confirm: { key: "quitGuard.clear.confirm" },
      destructive: true,
      discard: null,
    };
  }
  return {
    title: { key: "quitGuard.clear.saveTitle" },
    lines: [
      projectLine(prompt.fileName),
      { key: "quitGuard.clear.projectCloses" },
      { key: "quitGuard.clear.undoKeepsNoFile" },
      ...pendingIn,
    ],
    confirm: { key: "quitGuard.save" },
    destructive: false,
    discard: { key: "quitGuard.dontSave" },
  };
}
