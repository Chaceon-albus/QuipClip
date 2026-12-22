/**
 * One run of an action of the key table: the state that the run reads, the takeover of a program
 * play (ADR 074), and the plan of the command.
 *
 * The window keyboard layer (`useKeyboardShortcuts`) begins one run for each key press. The
 * subtitle window sends its key presses to the main window, which begins one run for each of them
 * (`runShortcutAction`, ADR 091). So an action does the same thing from the two windows.
 *
 * The module has no React, DOM or store dependency.
 */

import { takeOverProgramPlay } from "./programTakeover";
import type { ShortcutAction } from "./shortcutBindings";
import {
  planShortcutCommand,
  type ShortcutCommand,
  type ShortcutPress,
  type ShortcutSnapshot,
} from "./shortcutCommands";

/** What a run reads and calls. */
export interface ShortcutActionDependencies {
  /** One read of the stores. */
  readonly readSnapshot: () => ShortcutSnapshot;
  /** Ends the program play that runs, and returns true when one ended. */
  readonly endProgramPlay: () => boolean;
}

export interface ShortcutActionRun {
  /**
   * Ends a program play when `action` takes the playback from it (`takeOverProgramPlay`). Returns
   * true when the action does nothing more.
   */
  readonly takeOver: (action: ShortcutAction) => boolean;
  /** The command of `action` in the state of the run, or null when it is not available. */
  readonly plan: (
    action: ShortcutAction,
    press?: ShortcutPress,
  ) => ShortcutCommand | null;
}

/**
 * Begins a run with one read of the stores, so the condition that a plan tests and the command
 * that runs after it come from the same state.
 */
export function beginShortcutAction({
  readSnapshot,
  endProgramPlay,
}: ShortcutActionDependencies): ShortcutActionRun {
  let snapshot = readSnapshot();
  return {
    takeOver: (action) => {
      // Play Program and Play Joins do nothing while a pointer holds a gesture that seeks: they
      // then end no run, as an action that a trim locks.
      const takeover = takeOverProgramPlay(
        action,
        endProgramPlay,
        snapshot.isPointerSeekHeld === true,
      );
      // The end of the run pauses, so the action plans on a new read of the stores, the state
      // that results.
      if (takeover === "ended" || takeover === "done") {
        snapshot = readSnapshot();
      }
      return takeover === "done" || takeover === "locked";
    },
    plan: (action, press) => planShortcutCommand(action, snapshot, press),
  };
}

/**
 * The command of `action` after the takeover of a program play, for a key press that another
 * window matched against the key table. Null when the action does nothing more.
 */
export function planShortcutAction(
  action: ShortcutAction,
  press: ShortcutPress,
  dependencies: ShortcutActionDependencies,
): ShortcutCommand | null {
  const run = beginShortcutAction(dependencies);
  return run.takeOver(action) ? null : run.plan(action, press);
}
