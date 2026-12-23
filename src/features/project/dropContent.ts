/**
 * The question before an action drops the content of the project (ADR 072, "Before the content is
 * dropped"), with the work to lose of ADR 089. The open of a project uses it in its step 2.
 *
 * The action also drops the subtitles, which no project file holds. So the question comes too when the
 * subtitles have changes that no file has (ADR 095). With work to lose, it is the save prompt. With such
 * subtitles alone, it is a plain dialog that continues or cancels.
 *
 * The caller shows the prompt through `ask`, and it runs the autosave test through `test`.
 * This module decides when to ask and what each answer does. It shows nothing itself, and it gives
 * the error of a failed save to the caller.
 */

import { audioOverrideStore } from "@/features/media/audioOverrideStore";
import {
  areSubtitlesListed,
  NO_UNEXPORTED_SUBTITLES,
  type UnexportedSubtitles,
} from "@/features/speech/result/unexported";
import { liveSegments, timelineStore } from "@/features/timeline/store";
import { projectContentOf } from "./document";
import type { ProjectSaveError, ProjectSaveStep } from "./saveStep";
import { hasChangesToSave, hasWorkToLose, projectStore } from "./store";

/**
 * The answer of the prompt: the Save, Don't Save and Cancel buttons of the save prompt (ADR 031), or the
 * primary button (`continue`) and Cancel of the plain dialog (ADR 095). `continue` says nothing about the
 * project, so it is not "Don't Save".
 */
export type DropContentAnswer = "save" | "dontSave" | "continue" | "cancel";

/** What the action would drop, for the prompt to name. */
export interface DropContentLoss {
  /** True when the project has work to lose (ADR 089). The prompt is the save prompt then. */
  readonly workToLose: boolean;
  /** The subtitles with changes that no file has (ADR 095). */
  readonly subtitles: UnexportedSubtitles;
}

/**
 * What the read at the end of one autosave test found (ADR 089, "The open of a project file",
 * step 2). The read comes in the same step as the end of its test.
 */
export type WorkToLoseRead =
  /** A save step runs at the end of the test: the step waits for it, and tests again. */
  | { readonly kind: "saveRuns" }
  /** Another dialog of the window is open: the action stops with no change. */
  | { readonly kind: "blocked" }
  /** The match of the action does not hold any more (ADR 089): it stops with no change. */
  | { readonly kind: "stale" }
  /** The work to lose of the project and the changes of the subtitles at the end of the test. */
  | ({ readonly kind: "read" } & DropContentLoss);

/** What the action that drops the content does next. */
export type WorkToLoseResult =
  /**
   * The action continues. `dontSave` is true when the user answered "Don't Save" to the save
   * prompt (ADR 089, "Work to lose").
   */
  | { readonly kind: "continue"; readonly dontSave: boolean }
  /**
   * The action stops. `saveError` is the error of the save that the prompt ran, for the caller to
   * show, or null after Cancel and after a save dialog that the user canceled.
   */
  | { readonly kind: "stop"; readonly saveError: ProjectSaveError | null }
  /** Another dialog of the window was open at the end of a test. */
  | { readonly kind: "blocked" }
  /** The match of the action did not hold at the end of a test. */
  | { readonly kind: "stale" };

/** The dependencies of `confirmWorkToLose`. */
export interface WorkToLoseDependencies {
  /** Shows the prompt that names `loss`, and answers the button of the user. */
  readonly ask: (loss: DropContentLoss) => Promise<DropContentAnswer>;
  /** The save step of the page. */
  readonly saveStep: Pick<ProjectSaveStep, "save" | "whenIdle">;
  /**
   * Runs the autosave test, and reads in the same step as its end: whether a save step runs,
   * whether another dialog is open, whether the match holds, and the work to lose.
   */
  readonly test: () => Promise<WorkToLoseRead>;
  /** Called directly before the prompt shows, such as to make an export open step stale. */
  readonly beforeAsk?: () => void;
  /**
   * True when the action that asks was canceled meanwhile, as an open that the quit canceled. A
   * canceled action takes each answer of the prompt as a stop, and it starts no save. A save that
   * started before the cancel finishes as it is. Absent means never canceled.
   */
  readonly isCanceled?: () => boolean;
}

const STOP: WorkToLoseResult = { kind: "stop", saveError: null };

/**
 * Asks before the content is dropped, when the project has work to lose (ADR 089) or the subtitles have
 * changes that no file has (ADR 095):
 *
 * 1. It waits for a save step that runs.
 * 2. It runs the autosave test, and reads at its end. A save step that runs then goes back to 1. A
 *    dialog that is open, or a match that does not hold, stops the action.
 * 3. With no work to lose and no such subtitles, the action continues.
 * 4. Otherwise it asks. Don't Save and the primary button of the plain dialog continue, and Cancel
 *    stops.
 * 5. Save runs a save step with no test of the conditions of the Save action. A failed save, or a
 *    save dialog that the user canceled, stops. After a save that succeeded, it goes back to 1, so
 *    it tests again and asks again while work to lose is left. The answer Save covers the changes of
 *    subtitles that its prompt named, so they alone do not ask again. Another change does, for example
 *    after a Redo during the write.
 *
 * A canceled action (`isCanceled`) stops after each wait, before it acts on what the wait gave.
 */
export async function confirmWorkToLose(
  dependencies: WorkToLoseDependencies,
): Promise<WorkToLoseResult> {
  const isCanceled = dependencies.isCanceled ?? (() => false);
  /** The subtitles that the last prompt named. */
  let listed = NO_UNEXPORTED_SUBTITLES;
  for (;;) {
    await dependencies.saveStep.whenIdle();
    if (isCanceled()) {
      return STOP;
    }
    const read = await dependencies.test();
    if (isCanceled()) {
      return STOP;
    }
    if (read.kind === "saveRuns") {
      continue;
    }
    if (read.kind === "blocked" || read.kind === "stale") {
      return { kind: read.kind };
    }
    const { workToLose, subtitles } = read;
    if (!workToLose && areSubtitlesListed(subtitles, listed)) {
      return { kind: "continue", dontSave: false };
    }
    dependencies.beforeAsk?.();
    const answer = await dependencies.ask({ workToLose, subtitles });
    // The action can have been canceled while the prompt showed.
    if (isCanceled()) {
      return STOP;
    }
    if (answer === "dontSave" || answer === "continue") {
      return { kind: "continue", dontSave: answer === "dontSave" };
    }
    if (answer === "cancel") {
      return STOP;
    }
    listed = subtitles;
    const saved = await dependencies.saveStep.save("save");
    if (saved.status === "canceled") {
      return STOP;
    }
    if (saved.status === "failed") {
      return { kind: "stop", saveError: saved.error };
    }
    // `saved`, or `busy` when another step started meanwhile: the loop waits for it and tests
    // again.
  }
}

/** The stores that `hasChangesToSaveNow` and `hasWorkToLoseNow` read. */
export interface ChangesToSaveStores {
  readonly timeline?: typeof timelineStore;
  readonly audioOverrides?: typeof audioOverrideStore;
  readonly project?: typeof projectStore;
}

/**
 * True when the project has changes to save now (ADR 072): `hasChangesToSave` with the content of
 * the session and the number of the live segments of the sequence. Clear Timeline reads it.
 */
export function hasChangesToSaveNow(stores: ChangesToSaveStores = {}): boolean {
  const timeline = (stores.timeline ?? timelineStore).getState();
  const overrides = (stores.audioOverrides ?? audioOverrideStore).getState().overrides;
  return hasChangesToSave(
    (stores.project ?? projectStore).getState(),
    projectContentOf(timeline, overrides),
    liveSegments(timeline).length,
  );
}

/**
 * True when the project has work to lose now (ADR 089): `hasWorkToLose` with the content of the
 * session, the number of the live segments of the sequence, and `holds`, the result of the
 * autosave test that ended in the same step.
 */
export function hasWorkToLoseNow(
  holds: boolean,
  stores: ChangesToSaveStores = {},
): boolean {
  const timeline = (stores.timeline ?? timelineStore).getState();
  const overrides = (stores.audioOverrides ?? audioOverrideStore).getState().overrides;
  return hasWorkToLose(
    (stores.project ?? projectStore).getState(),
    projectContentOf(timeline, overrides),
    liveSegments(timeline).length,
    holds,
  );
}
