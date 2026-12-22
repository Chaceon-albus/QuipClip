import { useId, useRef, useState, type RefObject } from "react";
import { useTranslation } from "react-i18next";
import { useStore } from "zustand";
import { XIcon } from "lucide-react";
import { createConfirmFocusReturn } from "@/components/common/confirmDialogModel";
import { DiagnosticDetails } from "@/components/common/DiagnosticDetails";
import { DialogActions } from "@/components/common/DialogActions";
import {
  toDeferredFocusCandidate,
  toFocusCandidate,
} from "@/components/common/focusCandidate";
import { isInOpenDialog } from "@/components/common/focusTarget";
import { Notice } from "@/components/common/Notice";
import {
  clipMenuTrigger,
  fileMenuTrigger,
  openEnclosingDialog,
} from "@/components/layout/dialogFocusReturn";
import { Button } from "@/components/ui/button";
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from "@/components/ui/dialog";
import {
  Select,
  SelectContent,
  SelectItem,
  SelectTrigger,
  SelectValue,
} from "@/components/ui/select";
import { cn } from "@/lib/utils";
import { recognizeSpeechDialogStore } from "./recognizeSpeechDialogController";
import type { SaveSubtitlesPhase } from "./saveSubtitlesDialogController";
import { saveSubtitlesDialog, useSubtitledVideos } from "./saveSubtitlesDialogPage";
import { selectedVideoOf } from "./saveSubtitlesModel";
import {
  SUBTITLE_FORM_KEYS,
  SUBTITLE_SAVE_ERROR_KEYS,
  SUBTITLE_SAVE_ERROR_TITLE_KEY,
} from "./saveSubtitlesPresenter";

type OpenPhase = Extract<SaveSubtitlesPhase, { kind: "open" }>;

const handleOpenChange = (open: boolean) => {
  if (!open) {
    saveSubtitlesDialog.close();
  }
};

const handleClose = () => {
  saveSubtitlesDialog.close();
};

const handleSave = () => {
  void saveSubtitlesDialog.save();
};

const handleVideoChange = (sourceId: string) => {
  saveSubtitlesDialog.chooseVideo(sourceId);
};

/**
 * The Save Subtitles dialog (ADR 091, "Save Subtitles"). Mount it once, in the application shell.
 * The item Save Subtitles… of the File menus opens it, and the button Save Subtitles… at the end of
 * a recognition opens it with the recognized video selected.
 *
 * It shows the form Original video: its name, what the file holds, and the name of the video. With
 * more than one video on the timeline that has a result with a cue, a list of them takes the place
 * of the name. Save opens the save dialog of the system, and this dialog closes after the save. A
 * failure shows in this dialog, with its diagnostic. While a save runs, the dialog stays open and
 * its controls are not enabled.
 *
 * It is a modal dialog of the main window: the title bar knows it (`titleBarModal.ts`), and the
 * gate of the match prompt reads its store. The controller `saveSubtitlesDialog` holds its state.
 * The dialog has no Radix trigger, so it owns the focus return, as the Recognize Speech dialog does.
 */
export function SaveSubtitlesDialog() {
  const phase = useStore(saveSubtitlesDialog.store, (state) => state.phase);
  const saveRef = useRef<HTMLButtonElement>(null);
  const [focusReturn] = useState(createConfirmFocusReturn);

  // Keep the last open phase while the dialog plays its close animation, so its text does not
  // change before the dialog disappears.
  const [shownPhase, setShownPhase] = useState<OpenPhase | null>(null);
  if (phase.kind === "open" && phase !== shownPhase) {
    setShownPhase(phase);
  }

  return (
    <Dialog open={phase.kind === "open"} onOpenChange={handleOpenChange}>
      <DialogContent
        showCloseButton={false}
        className="sm:max-w-md"
        onOpenAutoFocus={(event) => {
          // Radix dispatches this before it moves the focus, so the active element is still the
          // element that held the focus at the open. The item of the File menu and the button of
          // the Recognize Speech dialog are gone at the close, so the fallbacks apply.
          const opener = document.activeElement;
          // Only the end of a recognition opens the dialog with a source, and the target of that
          // recognition names the clip whose menu started it.
          const recognized =
            phase.kind === "open" && phase.sourceId !== null
              ? recognizeSpeechDialogStore.getState().target
              : null;
          focusReturn.noteOpened(
            toFocusCandidate(opener),
            toDeferredFocusCandidate(openEnclosingDialog(opener)),
            recognized === null
              ? null
              : toDeferredFocusCandidate(() => clipMenuTrigger(recognized.clipId)),
            toDeferredFocusCandidate(fileMenuTrigger),
          );
          event.preventDefault();
          saveRef.current?.focus();
        }}
        onCloseAutoFocus={(event) => {
          // A dialog that opened meanwhile keeps the focus.
          event.preventDefault();
          const target = focusReturn.takeCloseTarget();
          if (!isInOpenDialog(document.activeElement)) {
            target?.focus();
          }
        }}
      >
        {shownPhase !== null && (
          <SaveSubtitlesBody phase={shownPhase} saveRef={saveRef} />
        )}
      </DialogContent>
    </Dialog>
  );
}

interface SaveSubtitlesBodyProps {
  /** The phase to show: the phase of the store, or the last open phase while the dialog closes. */
  readonly phase: OpenPhase;
  readonly saveRef: RefObject<HTMLButtonElement | null>;
}

/** The content of the dialog, inside `DialogContent`. */
function SaveSubtitlesBody({ phase, saveRef }: SaveSubtitlesBodyProps) {
  const { t } = useTranslation();
  const translate = t as (key: string) => string;
  const videoId = useId();
  const videos = useSubtitledVideos();
  const video = selectedVideoOf(videos, phase.sourceId);
  const form = SUBTITLE_FORM_KEYS[phase.form];
  const { failure, saving } = phase;

  return (
    <>
      <DialogHeader className="pr-6">
        <DialogTitle>{t("saveSubtitles.title")}</DialogTitle>
        <DialogDescription>{t("saveSubtitles.description")}</DialogDescription>
      </DialogHeader>

      <div className="space-y-3">
        <div className="space-y-1">
          <p className="text-sm font-medium">{translate(form.name)}</p>
          <p className="text-xs text-muted-foreground">{translate(form.description)}</p>
        </div>
        {video !== null && (
          <dl className="grid grid-cols-[auto_minmax(0,1fr)] items-center gap-x-4 text-sm">
            <dt
              id={videoId}
              className={cn(
                "text-xs/5 font-medium text-muted-foreground",
                videos.length > 1 ? "self-center" : "self-start",
              )}
            >
              {t("saveSubtitles.video")}
            </dt>
            {videos.length > 1 ? (
              <dd>
                <Select
                  value={video.sourceId}
                  disabled={saving}
                  onValueChange={handleVideoChange}
                >
                  <SelectTrigger aria-labelledby={videoId} className="w-full">
                    <SelectValue />
                  </SelectTrigger>
                  <SelectContent>
                    {videos.map((option) => (
                      <SelectItem key={option.sourceId} value={option.sourceId}>
                        {/* A block, so a long name shortens in the trigger, where it is a flex
                            item of the value span. The title shows the whole name. */}
                        <span className="block truncate" title={option.name}>
                          {option.name}
                        </span>
                      </SelectItem>
                    ))}
                  </SelectContent>
                </Select>
              </dd>
            ) : (
              // The name keeps each of its spaces, and it can break at any place, so a long name
              // with no space stays inside the dialog.
              <dd className="wrap-anywhere whitespace-pre-wrap">{video.name}</dd>
            )}
          </dl>
        )}
      </div>

      {failure !== null && (
        <div className="space-y-2">
          <Notice tone="destructive" role="alert">
            <div className="space-y-1">
              <p className="font-medium">{t(SUBTITLE_SAVE_ERROR_TITLE_KEY)}</p>
              <p>{translate(SUBTITLE_SAVE_ERROR_KEYS[failure.code])}</p>
            </div>
          </Notice>
          {failure.detail !== null && (
            // The diagnostic stays outside the tinted notice, at full contrast (ADR 011).
            <DiagnosticDetails
              summary={t("subtitleSaveError.details.show")}
              openSummary={t("subtitleSaveError.details.hide")}
              text={failure.detail}
            />
          )}
        </div>
      )}

      <DialogFooter>
        <DialogActions
          cancel={
            <Button variant="outline" disabled={saving} onClick={handleClose}>
              {t("common.cancel")}
            </Button>
          }
          primary={
            <Button
              ref={saveRef}
              disabled={saving || video === null}
              onClick={handleSave}
            >
              {t("common.save")}
            </Button>
          }
        />
      </DialogFooter>

      <Button
        variant="ghost"
        size="icon-sm"
        className="absolute top-2 right-2"
        aria-label={t("common.close")}
        disabled={saving}
        onClick={handleClose}
      >
        <XIcon />
      </Button>
    </>
  );
}
