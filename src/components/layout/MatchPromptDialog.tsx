import { useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import { useStore } from "zustand";
import { createConfirmFocusReturn } from "@/components/common/confirmDialogModel";
import { DialogActions } from "@/components/common/DialogActions";
import {
  toDeferredFocusCandidate,
  toFocusCandidate,
} from "@/components/common/focusCandidate";
import { isInOpenDialog } from "@/components/common/focusTarget";
import { radioRowTabStop } from "@/components/common/radioRowTabStop";
import { Button } from "@/components/ui/button";
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from "@/components/ui/dialog";
import type { AutosaveMatchedEntry } from "@/features/recovery/autosaveTypes";
import { getResolvedLanguage } from "@/i18n";
import { formatAutosaveTime } from "./autosaveTime";
import { fileMenuTrigger, openEnclosingDialog } from "./dialogFocusReturn";
import { matchPrompt } from "./matchPromptController";
import { presentMatchPrompt, type MatchPromptMessage } from "./matchPromptPresenter";

const handleContinue = () => {
  void matchPrompt.continueSelected();
};

const handleNotNow = () => {
  matchPrompt.notNow();
};

/** Prevents the close of the dialog by a press outside it. */
const keepOpen = (event: Event) => {
  event.preventDefault();
};

/**
 * The match prompt (ADR 089, "The match at an import"): the autosaves that use the videos of an
 * import into an empty timeline, the newest first, with the newest selected. Continue is the
 * primary button, and it has the default focus: the timeline has only the clips of the import, and
 * no segment, so Continue drops no work. Not Now is the cancel button, and Escape is Not Now.
 * Mount it once, in the application shell.
 *
 * It is a modal dialog of the main window: the title bar knows it (`titleBarModal.ts`), and the
 * test "a dialog of the window is open" sees its `role="dialog"` (`MODAL_LAYER_SELECTOR`). The
 * list is a group of radio buttons, not a `listbox`, which would count as a modal layer of its own
 * for that test. The arrow keys select a row. Only the radio button of the selected row is in the
 * Tab order (`radioRowTabStop`), so the loop of the focus trap comes back to it. The controller
 * `matchPrompt` decides when it shows, and the presenter `presentMatchPrompt` gives its text.
 *
 * The dialog has no Radix trigger, so it owns the focus return, as the project dialog does. When
 * Continue starts an open, the project dialog keeps the focus.
 */
export function MatchPromptDialog() {
  const { t, i18n } = useTranslation();
  const translate = t as (
    key: string,
    options?: Readonly<Record<string, string | number>>,
  ) => string;
  const text = (message: MatchPromptMessage) => translate(message.key, message.values);
  const entries = useStore(matchPrompt.store, (state) => state.entries);
  const selected = useStore(matchPrompt.store, (state) => state.selected);
  const continueRef = useRef<HTMLButtonElement>(null);
  const [focusReturn] = useState(createConfirmFocusReturn);

  // Keep the last entries while the dialog plays its close animation, so its text does not
  // disappear before the dialog does.
  const [shownEntries, setShownEntries] = useState<
    readonly AutosaveMatchedEntry[] | null
  >(entries);
  if (entries !== null && entries !== shownEntries) {
    setShownEntries(entries);
  }
  const language = getResolvedLanguage(i18n);
  const view =
    shownEntries === null
      ? null
      : presentMatchPrompt(shownEntries, selected, (writtenAtMs) =>
          formatAutosaveTime(writtenAtMs, language),
        );
  const tabStop = view === null ? null : radioRowTabStop(view.rows);

  const handleOpenChange = (open: boolean) => {
    if (!open && entries !== null) {
      // Radix closes the dialog after a button runs its handler. The entries of this render are
      // gone then, so this acts only for Escape or another dismissal of the entries that this
      // render shows.
      matchPrompt.cancel(entries);
    }
  };

  return (
    <Dialog open={entries !== null} onOpenChange={handleOpenChange}>
      <DialogContent
        showCloseButton={false}
        className="sm:max-w-lg"
        onPointerDownOutside={keepOpen}
        onInteractOutside={keepOpen}
        onOpenAutoFocus={(event) => {
          // Radix dispatches this before it moves the focus, so the active element is still the
          // element that held the focus at the open. Continue takes the default focus.
          const opener = document.activeElement;
          focusReturn.noteOpened(
            toFocusCandidate(opener),
            toDeferredFocusCandidate(openEnclosingDialog(opener)),
            toDeferredFocusCandidate(fileMenuTrigger),
          );
          event.preventDefault();
          continueRef.current?.focus();
        }}
        onCloseAutoFocus={(event) => {
          event.preventDefault();
          const target = focusReturn.takeCloseTarget();
          // The project dialog of an open that Continue started keeps the focus.
          if (!isInOpenDialog(document.activeElement)) {
            target?.focus();
          }
        }}
      >
        <DialogHeader>
          <DialogTitle>{view === null ? null : text(view.title)}</DialogTitle>
          <DialogDescription>
            {view === null ? null : text(view.intro)}
          </DialogDescription>
        </DialogHeader>
        {view !== null && (
          <div
            role="radiogroup"
            className="flex max-h-80 flex-col gap-2 overflow-y-auto"
            aria-label={text(view.list)}
          >
            {view.rows.map((row) => (
              <label
                key={row.id}
                className="flex cursor-pointer items-start gap-2 rounded-md border border-border p-2 has-checked:border-primary"
              >
                <input
                  type="radio"
                  name="match-prompt-entry"
                  className="mt-1"
                  value={row.id}
                  tabIndex={row.id === tabStop ? 0 : -1}
                  checked={row.selected}
                  onChange={() => {
                    matchPrompt.select(row.id);
                  }}
                />
                <span className="flex min-w-0 flex-1 flex-col gap-0.5">
                  <span className="font-medium wrap-break-word text-foreground">
                    {"text" in row.name ? row.name.text : text(row.name.message)}
                  </span>
                  <span className="text-xs text-muted-foreground">
                    {text(row.savedAt)}
                  </span>
                  <span className="text-xs text-muted-foreground">
                    {text(row.segments)}
                  </span>
                </span>
              </label>
            ))}
          </div>
        )}
        <DialogFooter>
          <DialogActions
            cancel={
              <Button variant="outline" onClick={handleNotNow}>
                {view === null ? null : text(view.notNow)}
              </Button>
            }
            primary={
              <Button ref={continueRef} onClick={handleContinue}>
                {view === null ? null : text(view.continue)}
              </Button>
            }
          />
        </DialogFooter>
      </DialogContent>
    </Dialog>
  );
}
