import { useEffect, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import { useStore } from "zustand";
import { ConfirmDialog } from "@/components/common/ConfirmDialog";
import { createConfirmFocusReturn } from "@/components/common/confirmDialogModel";
import { DialogActions } from "@/components/common/DialogActions";
import {
  toDeferredFocusCandidate,
  toFocusCandidate,
} from "@/components/common/focusCandidate";
import { isInOpenDialog } from "@/components/common/focusTarget";
import { ProgressBar } from "@/components/common/ProgressBar";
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
import type { AutosaveEntrySummary } from "@/features/recovery/autosaveTypes";
import { getResolvedLanguage } from "@/i18n";
import { formatAutosaveTime } from "./autosaveTime";
import type { AutosavesDialogContent } from "./autosavesDialogController";
import { autosavesDialog } from "./autosavesDialogPage";
import {
  createAutosavesListFormat,
  presentAutosaveDelete,
  presentAutosavesDialog,
  type AutosavesMessage,
} from "./autosavesDialogPresenter";
import { fileMenuTrigger, openEnclosingDialog } from "./dialogFocusReturn";

const handleRestore = () => {
  void autosavesDialog.restoreSelected();
};

const handleDelete = () => {
  autosavesDialog.requestDelete();
};

const handleClose = () => {
  autosavesDialog.close();
};

const handleConfirmDelete = () => {
  autosavesDialog.confirmDelete();
};

const handleDeleteOpenChange = (open: boolean) => {
  if (!open) {
    autosavesDialog.cancelDelete();
  }
};

/** Prevents the close of the dialog by a press outside it. */
const keepOpen = (event: Event) => {
  event.preventDefault();
};

/** The checked radio button in `list`, or null. */
function checkedRadioIn(list: HTMLElement | null): HTMLElement | null {
  return list?.querySelector<HTMLElement>("input[type='radio']:checked") ?? null;
}

/**
 * The Autosaves dialog (ADR 089, "The Autosaves dialog"): the autosaves of QuipClip, the newest
 * first, without the autosave of the project and without the discarded ones. Each row shows the
 * name of the project file or the text for a project with no file, the time, the number of the
 * segments, and the names of the files of the videos. Restore is the primary button, Delete the
 * discard button, and Close the cancel button (ADR 031). Delete asks first, in a confirm dialog
 * whose Cancel has the default focus. Mount it once, in the application shell.
 *
 * The dialog opens at once and shows a progress bar while it reads the autosaves. The Close button
 * takes the focus at the open. When the list shows, the selected row takes the focus, so the
 * arrow keys select a row. A list with no row leaves the focus on Close.
 *
 * It is a modal dialog of the main window: the title bar knows it (`titleBarModal.ts`), the gate
 * of the match prompt reads its store, and the test "a dialog of the window is open" sees its
 * `role="dialog"` (`MODAL_LAYER_SELECTOR`). The list is a group of radio buttons, not a `listbox`,
 * as in the match prompt. The controller `autosavesDialog` holds its state, and the presenter
 * `presentAutosavesDialog` gives its text.
 *
 * The dialog has no Radix trigger, so it owns the focus return, as the match prompt does. When
 * Restore starts a restore, the project dialog keeps the focus.
 */
export function AutosavesDialog() {
  const { t, i18n } = useTranslation();
  const translate = t as (
    key: string,
    options?: Readonly<Record<string, string | number>>,
  ) => string;
  const text = (message: AutosavesMessage) => translate(message.key, message.values);
  const content = useStore(autosavesDialog.store, (state) => state.content);
  const selected = useStore(autosavesDialog.store, (state) => state.selected);
  const deleting = useStore(autosavesDialog.store, (state) => state.deleting);
  const closeRef = useRef<HTMLButtonElement>(null);
  const listRef = useRef<HTMLDivElement>(null);
  const [focusReturn] = useState(createConfirmFocusReturn);

  // Keep the last content and the last entry of the confirm while each dialog plays its close
  // animation, so its text does not disappear before the dialog does.
  const [shownContent, setShownContent] = useState<AutosavesDialogContent | null>(
    content,
  );
  if (content !== null && content !== shownContent) {
    setShownContent(content);
  }
  const [shownDeleting, setShownDeleting] = useState<AutosaveEntrySummary | null>(
    deleting,
  );
  if (deleting !== null && deleting !== shownDeleting) {
    setShownDeleting(deleting);
  }

  const language = getResolvedLanguage(i18n);
  const formatTime = (writtenAtMs: number) => formatAutosaveTime(writtenAtMs, language);
  // A new list format for each render: the dialog renders seldom, and the format is cheap to make.
  const listFormat = createAutosavesListFormat(language);
  const view =
    shownContent === null
      ? null
      : presentAutosavesDialog(shownContent, selected, { formatTime, listFormat });
  const deleteView =
    shownDeleting === null
      ? null
      : presentAutosaveDelete(shownDeleting, { formatTime });
  // Only the radio button of the selected row is in the Tab order, so the loop of the focus trap
  // comes back to it and not to the first row (`radioRowTabStop`).
  const tabStop = view?.body.kind === "list" ? radioRowTabStop(view.body.rows) : null;

  /** The radio button of the selected row, or null when the dialog shows no row. */
  const selectedRadio = (): HTMLElement | null => checkedRadioIn(listRef.current);

  // When the list replaces the progress bar, the selected row takes the focus from Close, the
  // focus of the open. A focus that the user moved stays where it is.
  const listShown = content?.kind === "list";
  useEffect(() => {
    if (listShown && document.activeElement === closeRef.current) {
      checkedRadioIn(listRef.current)?.focus();
    }
  }, [listShown]);

  const handleOpenChange = (open: boolean) => {
    if (!open && content !== null) {
      // This acts only for Escape or another dismissal of the content that this render shows.
      autosavesDialog.cancel(content);
    }
  };

  return (
    <>
      <Dialog open={content !== null} onOpenChange={handleOpenChange}>
        <DialogContent
          showCloseButton={false}
          className="sm:max-w-lg"
          onPointerDownOutside={keepOpen}
          onInteractOutside={keepOpen}
          onOpenAutoFocus={(event) => {
            // Radix dispatches this before it moves the focus, so the active element is still
            // the element that held the focus at the open. Close takes the focus while the
            // dialog reads the autosaves.
            const opener = document.activeElement;
            focusReturn.noteOpened(
              toFocusCandidate(opener),
              toDeferredFocusCandidate(openEnclosingDialog(opener)),
              toDeferredFocusCandidate(fileMenuTrigger),
            );
            event.preventDefault();
            const radio = selectedRadio();
            (radio ?? closeRef.current)?.focus();
          }}
          onCloseAutoFocus={(event) => {
            event.preventDefault();
            const target = focusReturn.takeCloseTarget();
            // The project dialog of a restore that Restore started keeps the focus.
            if (!isInOpenDialog(document.activeElement)) {
              target?.focus();
            }
          }}
        >
          <DialogHeader>
            <DialogTitle>{view === null ? null : text(view.title)}</DialogTitle>
            <DialogDescription>
              {view === null ? null : text(view.message)}
            </DialogDescription>
          </DialogHeader>
          {view?.body.kind === "loading" && (
            <ProgressBar value={null} size="sm" aria-label={text(view.message)} />
          )}
          {view?.body.kind === "list" && view.body.rows.length > 0 && (
            <div
              ref={listRef}
              role="radiogroup"
              className="flex max-h-80 flex-col gap-2 overflow-y-auto"
              aria-label={text(view.list)}
            >
              {view.body.rows.map((row) => (
                <label
                  key={row.id}
                  className="flex cursor-pointer items-start gap-2 rounded-md border border-border p-2 has-checked:border-primary"
                >
                  <input
                    type="radio"
                    name="autosaves-entry"
                    className="mt-1"
                    value={row.id}
                    tabIndex={row.id === tabStop ? 0 : -1}
                    checked={row.selected}
                    onChange={() => {
                      autosavesDialog.select(row.id);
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
                    {row.sources !== null && (
                      <span className="text-xs wrap-break-word text-muted-foreground">
                        {text(row.sources)}
                      </span>
                    )}
                  </span>
                </label>
              ))}
            </div>
          )}
          {view?.body.kind === "list" && view.body.incomplete !== null && (
            <p className="text-xs text-muted-foreground">
              {text(view.body.incomplete)}
            </p>
          )}
          <DialogFooter>
            <DialogActions
              cancel={
                <Button ref={closeRef} variant="outline" onClick={handleClose}>
                  {view === null ? null : text(view.close)}
                </Button>
              }
              primary={
                <Button
                  disabled={view?.actionsDisabled ?? true}
                  onClick={handleRestore}
                >
                  {view === null ? null : text(view.restore)}
                </Button>
              }
              extras={[
                {
                  key: "delete",
                  role: "discard",
                  // The entry goes to the entries to remove, so the button throws work away
                  // (ADR 031). It asks first.
                  node: (
                    <Button
                      variant="destructive"
                      disabled={view?.actionsDisabled ?? true}
                      onClick={handleDelete}
                    >
                      {view === null ? null : text(view.delete)}
                    </Button>
                  ),
                },
              ]}
            />
          </DialogFooter>
        </DialogContent>
      </Dialog>
      <ConfirmDialog
        open={deleting !== null}
        onOpenChange={handleDeleteOpenChange}
        title={deleteView === null ? null : text(deleteView.title)}
        // The message holds the name of the project file, which can be one long word. It breaks
        // at any character, so a long name does not push the buttons out of the dialog.
        description={
          deleteView === null ? null : (
            <p className="wrap-anywhere">{text(deleteView.message)}</p>
          )
        }
        confirmLabel={deleteView === null ? null : text(deleteView.confirm)}
        cancelLabel={t("common.cancel")}
        destructive
        onConfirm={handleConfirmDelete}
        // After a confirm, the row that takes the selection takes the focus, or Close when no
        // row is left. A cancel gives the focus back to Delete.
        confirmFocus={() => selectedRadio() ?? closeRef.current}
        fallbackFocus={() => closeRef.current}
      />
    </>
  );
}
