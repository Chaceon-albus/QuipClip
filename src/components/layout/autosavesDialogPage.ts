/**
 * The Autosaves dialog of the page (ADR 089, "The Autosaves dialog"), over the autosave
 * controller of the page, the quit guard and the match prompt. `AutosavesDialog` shows it, and
 * the command `openAutosaves` of the File menus opens it (`runShortcutCommand`).
 *
 * The dialog writes the store of the page (`autosavesDialogStore`), which the title bar and the
 * gate of the match prompt read.
 */

import { autosaveController } from "@/features/recovery/pageController";
import {
  autosavesDialogStore,
  createAutosavesDialog,
  type AutosavesDialog,
} from "./autosavesDialogController";
import { matchPrompt } from "./matchPromptController";
import { quitGuard } from "./quitGuardController";

/** The Autosaves dialog of the page. */
export const autosavesDialog: AutosavesDialog = createAutosavesDialog({
  autosave: autosaveController,
  canOpen: () => quitGuard.canOpen(),
  restore: (entry) => quitGuard.requestRestore(entry),
  removeMatchEntry: (id) => {
    matchPrompt.removeEntry(id);
  },
  store: autosavesDialogStore,
});
