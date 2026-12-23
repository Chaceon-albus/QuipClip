import { useEffect, useId, useRef, useState, type RefObject } from "react";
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
import { radioRowTabStop } from "@/components/common/radioRowTabStop";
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
import { videoLabelText, type VideoLabel } from "@/features/speech/videoLabel";
import { cn } from "@/lib/utils";
import { recognizeSpeechDialogStore } from "./recognizeSpeechDialogController";
import type { SaveSubtitlesPhase } from "./saveSubtitlesDialogController";
import { saveSubtitlesDialog, useSaveSubtitlesOffer } from "./saveSubtitlesDialogPage";
import {
  isFormEnabled,
  selectedFormOf,
  selectedVideoOf,
  SUBTITLE_FORMS,
  type EditedVideoChoice,
  type SubtitledVideo,
} from "./saveSubtitlesModel";
import { saveSubtitlesFailureKey, SUBTITLE_FORM_KEYS } from "./saveSubtitlesPresenter";
import {
  EDITED_VIDEO_BLOCK_KEYS,
  SUBTITLE_SAVE_ERROR_TITLE_KEY,
  VIDEOS_WITHOUT_SUBTITLES_KEY,
} from "./subtitleFailureKeys";

type OpenPhase = Extract<SaveSubtitlesPhase, { kind: "open" }>;

/** The function `t` for the keys of the presenters, which TypeScript does not know. */
type Translate = (
  key: string,
  values?: Readonly<Record<string, string | number>>,
) => string;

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
 * It has one radio button for each form of the file: Edited video and Original video. Each one
 * says what its file holds. When the dialog cannot offer Edited video, that radio button is
 * disabled and the dialog says why. The dialog also says how many videos of the marked segments
 * have no subtitles. Original video shows the name of its video. With more than one video on the
 * timeline that has a result with a cue, a list of them takes the place of the name.
 *
 * Save opens the save dialog of the system, and this dialog closes after the save. For Edited
 * video, Save first asks Rust for the times of the segments, and the user can close the dialog
 * during that step. A failure of each step shows in this dialog, with its diagnostic. While a save
 * runs, the choices are not enabled. While the save dialog of the system is open, this dialog
 * stays open.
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
  const translate = t as Translate;
  const rowId = useId();
  const offer = useSaveSubtitlesOffer();
  const form = selectedFormOf(phase.form, offer);
  const video = selectedVideoOf(offer.videos, phase.sourceId);
  const { failure, saving } = phase;
  const rows = SUBTITLE_FORMS.map((id) => ({ id, selected: id === form }));
  const tabStop = radioRowTabStop(rows);

  // A control that is disabled during a save can lose the focus. When the save ends and this
  // dialog stays open, Save takes the focus back, so Enter saves again.
  const savingBefore = useRef(saving);
  useEffect(() => {
    const ended = savingBefore.current !== null && saving === null;
    savingBefore.current = saving;
    const active = document.activeElement;
    if (ended && (active === null || active === document.body)) {
      saveRef.current?.focus();
    }
  }, [saving, saveRef]);

  return (
    <>
      <DialogHeader className="pr-6">
        <DialogTitle>{t("saveSubtitles.title")}</DialogTitle>
        <DialogDescription>{t("saveSubtitles.description")}</DialogDescription>
      </DialogHeader>

      <div
        role="radiogroup"
        aria-label={t("saveSubtitles.forms")}
        className="flex flex-col gap-2"
      >
        {rows.map(({ id, selected }) => {
          const nameId = `${rowId}-${id}-name`;
          const textId = `${rowId}-${id}-text`;
          const keys = SUBTITLE_FORM_KEYS[id];
          const enabled = isFormEnabled(id, offer);
          return (
            <div
              key={id}
              // Only the radio button counts: a list can hold a selected `option`.
              className="space-y-2 rounded-md border border-border p-2 text-sm has-[input:checked]:border-primary"
            >
              <label className="flex cursor-pointer items-start gap-2 has-disabled:cursor-default">
                <input
                  type="radio"
                  name="subtitle-form"
                  className="mt-1"
                  value={id}
                  tabIndex={id === tabStop ? 0 : -1}
                  checked={selected}
                  disabled={saving !== null || !enabled}
                  aria-labelledby={nameId}
                  aria-describedby={textId}
                  onChange={() => {
                    saveSubtitlesDialog.chooseForm(id);
                  }}
                  // A click on the selected radio button changes nothing in the browser. It is
                  // still a choice of the user: the end of the read of the settings then does not
                  // change the selection.
                  onClick={() => {
                    saveSubtitlesDialog.chooseForm(id);
                  }}
                  onKeyDown={(event) => {
                    // Enter does nothing on a radio button of its own. Here it saves, as it does
                    // on Save.
                    if (event.key === "Enter" && !event.repeat) {
                      event.preventDefault();
                      handleSave();
                    }
                  }}
                />
                <span className="flex min-w-0 flex-1 flex-col gap-0.5">
                  <span
                    id={nameId}
                    className={cn(
                      "font-medium",
                      enabled ? "text-foreground" : "text-muted-foreground",
                    )}
                  >
                    {translate(keys.name)}
                  </span>
                  <span
                    id={textId}
                    className="flex flex-col gap-0.5 text-xs text-muted-foreground"
                  >
                    <span>{translate(keys.description)}</span>
                    {id === "editedVideo" && (
                      <EditedVideoNotes choice={offer.editedVideo} />
                    )}
                  </span>
                </span>
              </label>
              {id === "originalVideo" && offer.videos.length > 0 && (
                <OriginalVideoChoice
                  videos={offer.videos}
                  video={video}
                  disabled={saving !== null || !selected}
                />
              )}
            </div>
          );
        })}
      </div>

      {saving === "starts" && (
        <p role="status" className="text-xs text-muted-foreground">
          {t("saveSubtitles.preparing")}
        </p>
      )}

      {failure !== null && (
        <div className="space-y-2">
          <Notice tone="destructive" role="alert">
            <div className="space-y-1">
              <p className="font-medium">{t(SUBTITLE_SAVE_ERROR_TITLE_KEY)}</p>
              <p>{translate(saveSubtitlesFailureKey(failure))}</p>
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
            <Button
              variant="outline"
              disabled={saving === "file"}
              onClick={handleClose}
            >
              {t("common.cancel")}
            </Button>
          }
          primary={
            <Button
              ref={saveRef}
              // The dialog selects Edited video only when it is enabled.
              disabled={saving !== null || (form === "originalVideo" && video === null)}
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
        disabled={saving === "file"}
        onClick={handleClose}
      >
        <XIcon />
      </Button>
    </>
  );
}

/**
 * The lines under the description of Edited video: why the dialog cannot offer it, and how many
 * videos of the marked segments have no subtitles.
 */
function EditedVideoNotes({ choice }: { readonly choice: EditedVideoChoice }) {
  const { t } = useTranslation();
  const translate = t as Translate;
  return (
    <>
      {choice.kind === "blocked" && (
        <span className="text-foreground">
          {translate(EDITED_VIDEO_BLOCK_KEYS[choice.reason])}
        </span>
      )}
      {choice.videosWithoutSubtitles > 0 && (
        <span className="text-foreground">
          {translate(VIDEOS_WITHOUT_SUBTITLES_KEY, {
            count: choice.videosWithoutSubtitles,
          })}
        </span>
      )}
    </>
  );
}

interface OriginalVideoChoiceProps {
  /** The videos that the form can save. Not empty. */
  readonly videos: readonly SubtitledVideo[];
  /** The selected video, or null when the chosen one is not in `videos` now. */
  readonly video: SubtitledVideo | null;
  readonly disabled: boolean;
}

/**
 * The video of Original video: its name, or the list of the videos when there is a choice. There is
 * also a choice when the video that the user chose left the list.
 */
function OriginalVideoChoice({ videos, video, disabled }: OriginalVideoChoiceProps) {
  const { t } = useTranslation();
  const translate = t as Translate;
  const videoId = useId();
  const hasList = videos.length > 1 || video === null;
  const text = video === null ? undefined : videoLabelText(video.label, translate);
  return (
    <dl className="grid grid-cols-[auto_minmax(0,1fr)] items-center gap-x-3 pl-5 text-sm">
      <dt
        id={videoId}
        className={cn(
          "text-xs/5 font-medium text-muted-foreground",
          hasList ? "self-center" : "self-start",
        )}
      >
        {t("saveSubtitles.video")}
      </dt>
      {hasList ? (
        <dd>
          <Select
            value={video?.sourceId ?? ""}
            disabled={disabled}
            onValueChange={handleVideoChange}
          >
            {/* The title is on the trigger, because Radix takes the pointer events from the value. */}
            <SelectTrigger aria-labelledby={videoId} title={text} className="w-full">
              {/* With a child of its own, the value is not a copy of the selected item. */}
              <SelectValue>
                {video !== null && <VideoTriggerLabel label={video.label} />}
              </SelectValue>
            </SelectTrigger>
            <SelectContent>
              {videos.map((option) => (
                // An item with no width of its own does not make the list wider, so the list is as
                // wide as the trigger and the label breaks into lines. The whole label shows here:
                // two labels can differ only at their ends.
                <SelectItem
                  key={option.sourceId}
                  value={option.sourceId}
                  className="w-0 min-w-full"
                >
                  <span className="min-w-0 wrap-anywhere whitespace-pre-wrap">
                    {videoLabelText(option.label, translate)}
                  </span>
                </SelectItem>
              ))}
            </SelectContent>
          </Select>
        </dd>
      ) : (
        // The name keeps each of its spaces, and it can break at any place, so a long name with
        // no space stays inside the dialog.
        <dd className="wrap-anywhere whitespace-pre-wrap">{text}</dd>
      )}
    </dl>
  );
}

/**
 * The label of the selected video in the trigger of the list, on one line. The name shortens before
 * the text after it, which tells the video apart from another one with the same name. A long text
 * after the name also shortens. The title of the trigger and the open list show the whole label.
 */
function VideoTriggerLabel({ label }: { readonly label: VideoLabel }) {
  const { t } = useTranslation();
  const text = videoLabelText(label, t as Translate);
  // The text starts with the name (`videoLabelText`).
  const rest = text.slice(label.name.length);
  return (
    <span className="flex min-w-0 whitespace-pre">
      <span className="min-w-0 overflow-hidden text-ellipsis">{label.name}</span>
      {rest !== "" && (
        <span className="max-w-3/5 shrink-0 overflow-hidden text-ellipsis">{rest}</span>
      )}
    </span>
  );
}
