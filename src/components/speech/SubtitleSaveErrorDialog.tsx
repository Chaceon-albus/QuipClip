import { useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import { useStore } from "zustand";
import { createConfirmFocusReturn } from "@/components/common/confirmDialogModel";
import { DiagnosticDetails } from "@/components/common/DiagnosticDetails";
import { DialogActions } from "@/components/common/DialogActions";
import {
  toDeferredFocusCandidate,
  toFocusCandidate,
} from "@/components/common/focusCandidate";
import { isInOpenDialog } from "@/components/common/focusTarget";
import {
  fileMenuTrigger,
  openEnclosingDialog,
} from "@/components/layout/dialogFocusReturn";
import { Button } from "@/components/ui/button";
import {
  Dialog,
  DialogClose,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from "@/components/ui/dialog";
import type { SubtitleSaveFailure } from "@/features/speech/subtitles/types";
import { subtitleSaveStore } from "./subtitleSaveController";
import { subtitleSave } from "./subtitleSavePage";
import {
  SUBTITLE_SAVE_ERROR_KEYS,
  SUBTITLE_SAVE_ERROR_TITLE_KEY,
} from "./subtitleSavePresenter";

const handleOpenChange = (open: boolean) => {
  if (!open) {
    subtitleSave.dismissFailure();
  }
};

/**
 * The dialog of a Save Subtitles that failed (ADR 085, "Save Subtitles…"). The item of the File
 * menus and the button of the Recognize Speech dialog start a save, and this dialog shows its
 * failure: the message of its code and, in its details, the untranslated diagnostic (ADR 011). The
 * one action of its footer is Close. Mount it once, in the application shell.
 *
 * It is a modal dialog of the main window: the title bar knows it (`titleBarModal.ts`), and the
 * gate of the match prompt reads its store. It can open above the Recognize Speech dialog, when
 * the button of that dialog started the save.
 */
export function SubtitleSaveErrorDialog() {
  const { t } = useTranslation();
  const translate = t as (key: string) => string;
  const failure = useStore(subtitleSaveStore, (state) => state.failure);
  const closeRef = useRef<HTMLButtonElement>(null);
  const [focusReturn] = useState(createConfirmFocusReturn);

  // Keep the last failure while the dialog plays its close animation, so its text does not
  // disappear before the dialog does.
  const [shownFailure, setShownFailure] = useState<SubtitleSaveFailure | null>(failure);
  if (failure !== null && failure !== shownFailure) {
    setShownFailure(failure);
  }

  return (
    <Dialog open={failure !== null} onOpenChange={handleOpenChange}>
      <DialogContent
        showCloseButton={false}
        onOpenAutoFocus={(event) => {
          // Radix dispatches this before it moves the focus, so the active element is still the
          // element that held the focus at the open. At the close the focus goes to that element
          // when it can take the focus, else to the dialog that held it while that dialog is
          // still open, else to the File menu trigger while no dialog of the page is open, as in
          // `ConfirmDialog` (`createConfirmFocusReturn`).
          const opener = document.activeElement;
          focusReturn.noteOpened(
            toFocusCandidate(opener),
            toDeferredFocusCandidate(openEnclosingDialog(opener)),
            toDeferredFocusCandidate(fileMenuTrigger),
          );
          // The Close button takes the focus, and not the disclosure of the details.
          event.preventDefault();
          closeRef.current?.focus();
        }}
        onCloseAutoFocus={(event) => {
          // The dialog has no Radix trigger. A dialog that opened meanwhile keeps the focus.
          event.preventDefault();
          const target = focusReturn.takeCloseTarget();
          if (!isInOpenDialog(document.activeElement)) {
            target?.focus();
          }
        }}
      >
        <DialogHeader>
          <DialogTitle>{t(SUBTITLE_SAVE_ERROR_TITLE_KEY)}</DialogTitle>
          <DialogDescription>
            {shownFailure === null
              ? null
              : translate(SUBTITLE_SAVE_ERROR_KEYS[shownFailure.code])}
          </DialogDescription>
        </DialogHeader>
        {shownFailure?.detail != null ? (
          <DiagnosticDetails
            summary={t("subtitleSaveError.details.show")}
            openSummary={t("subtitleSaveError.details.hide")}
            text={shownFailure.detail}
          />
        ) : null}
        <DialogFooter>
          <DialogActions
            cancel={
              <DialogClose asChild>
                <Button ref={closeRef} variant="outline">
                  {t("common.close")}
                </Button>
              </DialogClose>
            }
          />
        </DialogFooter>
      </DialogContent>
    </Dialog>
  );
}
