/**
 * The autosave controller of the page (ADR 089), with the production clients and stores.
 *
 * The application shell starts it one time (`startPageAutosave`). The quit guard reads its token,
 * runs its autosave test and names its entries in `confirm_quit`. The open step runs the autosave
 * test in its step 2, finds the entries of a project file in its step 4, reads an entry for a
 * restore, and opens step 8 through it. The match prompt sends the match of an import through it.
 */

import {
  createAutosaveController,
  type AutosaveController,
} from "./autosaveController";

/** The one autosave controller of the page. Nothing sends a command before its start. */
export const autosaveController: AutosaveController = createAutosaveController();

/**
 * Starts the autosave of the page. A second call starts no second session: the start of the
 * controller runs one time, so the effect that React StrictMode runs two times in development
 * calls `start_recovery` one time. The shell never closes the controller: the page keeps one
 * session for its life, and only a confirmed quit ends it. No prompt shows at the start
 * (ADR 089, "No prompt at the start").
 *
 * @param controller The controller to start. The controller of the page by default.
 */
export function startPageAutosave(
  controller: Pick<AutosaveController, "start"> = autosaveController,
): void {
  void controller.start();
}
