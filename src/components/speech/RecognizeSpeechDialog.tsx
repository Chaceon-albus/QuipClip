import { useEffect, useId, useMemo, useRef, useState, type RefObject } from "react";
import { useTranslation } from "react-i18next";
import { useStore } from "zustand";
import { CircleCheck, Info, XIcon } from "lucide-react";
import { createConfirmFocusReturn } from "@/components/common/confirmDialogModel";
import { DiagnosticDetails } from "@/components/common/DiagnosticDetails";
import { DialogActions } from "@/components/common/DialogActions";
import {
  toDeferredFocusCandidate,
  toFocusCandidate,
} from "@/components/common/focusCandidate";
import { Notice } from "@/components/common/Notice";
import { ProgressBar } from "@/components/common/ProgressBar";
import {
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
import { useSpeechEnginePreference } from "@/features/speech/enginePreference";
import { useSpeechLanguagePreference } from "@/features/speech/languagePreference";
import {
  resultNumberOf,
  useRecognitionResultStore,
} from "@/features/speech/result/store";
import { useSpeechEngineStore } from "@/features/speech/store";
import { isSpeechLanguage } from "@/features/speech/validation";
import { getResolvedLanguage } from "@/i18n";
import {
  useRecognitionDurationNow,
  useRecognitionRequestNow,
} from "./recognitionRequestNow";
import type { RecognizeSpeechPhase } from "./recognizeSpeechDialogController";
import { admissionOfRequest, recognizeSpeechDialog } from "./recognizeSpeechDialogPage";
import {
  blockOffersSpeechSettings,
  failedOutcomeMessage,
  presentRecognitionProgress,
  presentRecognizeSpeechOutcome,
  RECOGNIZE_SPEECH_BLOCK_KEYS,
  SPEECH_DOWNLOAD_NOTE_KEY,
  SPEECH_ENGINE_NAME_KEYS,
  SPEECH_LANGUAGE_NAME_KEYS,
} from "./recognizeSpeechPresenter";
import { subtitleSaveStore } from "./subtitleSaveController";
import { subtitleSave } from "./subtitleSavePage";
import {
  presentSaveSubtitlesButton,
  savedSubtitleFileName,
} from "./subtitleSavePresenter";

const handleRecognize = () => {
  recognizeSpeechDialog.recognize();
};

const handleCancel = () => {
  recognizeSpeechDialog.cancel();
};

const handleClose = () => {
  recognizeSpeechDialog.close();
};

const handleOpenSettings = () => {
  recognizeSpeechDialog.openSpeechSettings();
};

const handleSaveSubtitles = () => {
  // The save tests again that the result is current, and does nothing while a save runs.
  void subtitleSave.start();
};

const handleLanguageChange = (value: string) => {
  if (isSpeechLanguage(value)) {
    recognizeSpeechDialog.chooseLanguage(value);
  }
};

/** Prevents the close of the dialog by a press outside it. */
const keepOpen = (event: Event) => {
  event.preventDefault();
};

/**
 * The Recognize Speech dialog (ADR 085, "Recognize Speech…"). Mount it once, in the application
 * shell. The item Recognize Speech… of the File menus opens it, on macOS only.
 *
 * With no job, the dialog reads what it can do from the stores at each render
 * (`admitRecognition`): the reason that offers no Recognize, or the engine, the shown total of
 * the marked segments of the export and the list of the languages. So it follows each change of the settings,
 * of the state of the engines and of the engine preference. While a job runs, it shows the
 * engine, the language and the duration that Recognize fixed, the progress, and Cancel as the
 * one button of the footer. After Cancel, it shows that it cancels until the job ends, with
 * Recognize not enabled. After the job, it shows the outcome as it was at the end: the count of
 * the cues, that the page did not keep the result, or the error. It offers Recognize again when
 * the admission allows it, as before the job: after a timeline was replaced or cleared, for
 * example, it can show why it offers no Recognize.
 *
 * A press outside the dialog does not close it, so a click cannot cancel a job by mistake.
 * Escape and the close button of the dialog close it in each phase. Close in the footer closes it
 * too, and shows in each phase but `running`, in which Cancel takes its place. Each close cancels
 * the job that runs.
 *
 * With the outcome `finished`, the footer offers Save Subtitles… (ADR 085), enabled while the
 * result of the page is current. It follows the stores, as Recognize does. After a save of that
 * result that succeeded, the outcome also names the file. A failure of the save shows in the
 * dialog of `SubtitleSaveErrorDialog`, above this dialog.
 *
 * It is a modal dialog of the main window: the title bar knows it (`titleBarModal.ts`), and the
 * gate of the match prompt reads its store. The controller `recognizeSpeechDialog` holds its
 * state, and the presenter gives its text. The dialog has no Radix trigger, so it owns the focus
 * return, as the Autosaves dialog does.
 *
 * Radix mounts the content only while the dialog is open or plays its close animation, so the
 * body, which reads the request of a recognition from the stores, costs nothing while the dialog
 * is closed.
 */
export function RecognizeSpeechDialog() {
  const phase = useStore(recognizeSpeechDialog.store, (state) => state.phase);
  const open = phase.kind !== "closed";
  const contentRef = useRef<HTMLDivElement>(null);
  const closeRef = useRef<HTMLButtonElement>(null);
  const recognizeRef = useRef<HTMLButtonElement>(null);
  const cancelRef = useRef<HTMLButtonElement>(null);
  const [focusReturn] = useState(createConfirmFocusReturn);

  // Keep the last open phase while the dialog plays its close animation, so its text does not
  // disappear before the dialog does.
  const [shownPhase, setShownPhase] = useState<RecognizeSpeechPhase>(phase);
  if (open && phase !== shownPhase) {
    setShownPhase(phase);
  }

  const handleOpenChange = (next: boolean) => {
    if (!next) {
      // Escape, or another dismissal that the dialog allows.
      handleClose();
    }
  };

  return (
    <Dialog open={open} onOpenChange={handleOpenChange}>
      <DialogContent
        ref={contentRef}
        showCloseButton={false}
        className="sm:max-w-md"
        onPointerDownOutside={keepOpen}
        onInteractOutside={keepOpen}
        onOpenAutoFocus={(event) => {
          // Radix dispatches this before it moves the focus, so the active element is still the
          // element that held the focus at the open. Recognize takes the focus when it is
          // enabled, else Close.
          const opener = document.activeElement;
          focusReturn.noteOpened(
            toFocusCandidate(opener),
            toDeferredFocusCandidate(openEnclosingDialog(opener)),
            toDeferredFocusCandidate(fileMenuTrigger),
          );
          event.preventDefault();
          const recognize = recognizeRef.current;
          (recognize !== null && !recognize.disabled
            ? recognize
            : closeRef.current
          )?.focus();
        }}
        onCloseAutoFocus={(event) => {
          event.preventDefault();
          focusReturn.takeCloseTarget()?.focus();
        }}
      >
        <RecognizeSpeechBody
          phase={shownPhase}
          open={open}
          contentRef={contentRef}
          closeRef={closeRef}
          recognizeRef={recognizeRef}
          cancelRef={cancelRef}
        />
      </DialogContent>
    </Dialog>
  );
}

interface RecognizeSpeechBodyProps {
  /** The phase to show: the phase of the store, or the last open phase while the dialog closes. */
  readonly phase: RecognizeSpeechPhase;
  /** True while the phase of the store is not `closed`. */
  readonly open: boolean;
  /** The elements that the focus rules of the dialog read. */
  readonly contentRef: RefObject<HTMLDivElement | null>;
  readonly closeRef: RefObject<HTMLButtonElement | null>;
  readonly recognizeRef: RefObject<HTMLButtonElement | null>;
  readonly cancelRef: RefObject<HTMLButtonElement | null>;
}

/** The content of the dialog, inside `DialogContent`. */
function RecognizeSpeechBody({
  phase: shownPhase,
  open,
  contentRef,
  closeRef,
  recognizeRef,
  cancelRef,
}: RecognizeSpeechBodyProps) {
  const { t, i18n } = useTranslation();
  const translate = t as (
    key: string,
    options?: Readonly<Record<string, string | number>>,
  ) => string;
  const languageId = useId();

  // What the dialog can do now, from the stores, as `recognize` reads it at the click.
  const request = useRecognitionRequestNow();
  const engineStatus = useSpeechEngineStore((state) => state.status);
  const enginePhase = useSpeechEngineStore((state) => state.phase);
  const engineChoice = useSpeechEnginePreference((state) => state.engine);
  const storedLanguage = useSpeechLanguagePreference((state) => state.language);
  const interfaceLanguage = getResolvedLanguage(i18n);
  const admission = useMemo(
    () =>
      admissionOfRequest(request, {
        engines: { status: engineStatus, phase: enginePhase },
        engineChoice,
        storedLanguage,
        interfaceLanguage,
      }),
    [
      request,
      engineStatus,
      enginePhase,
      engineChoice,
      storedLanguage,
      interfaceLanguage,
    ],
  );
  const durationNow = useRecognitionDurationNow();
  // Save Subtitles (ADR 085): the button and the name of the file of the last save.
  const result = useRecognitionResultStore((state) => state.result);
  const resultNumber = useRecognitionResultStore(resultNumberOf);
  const saved = useStore(subtitleSaveStore, (state) => state.saved);
  const saveSubtitlesButton = presentSaveSubtitlesButton(
    shownPhase,
    result,
    request.scope,
  );
  const savedName = savedSubtitleFileName(shownPhase, saved, resultNumber);

  // The job of the phase, while it runs or while the dialog waits for its end after Cancel. The
  // engine, the language and the duration are then those that Recognize fixed.
  const job =
    shownPhase.kind === "running" || shownPhase.kind === "canceling"
      ? shownPhase
      : null;
  const running = shownPhase.kind === "running";
  const outcome =
    shownPhase.kind === "ended"
      ? presentRecognizeSpeechOutcome(shownPhase.outcome)
      : null;
  const progress =
    shownPhase.kind === "running"
      ? presentRecognitionProgress(shownPhase.progress)
      : null;
  const canRecognize = job === null && admission.kind === "ready";
  const blockReason = admission.kind === "blocked" ? admission.reason : null;
  const offersSettings =
    job === null &&
    ((blockReason !== null && blockOffersSpeechSettings(blockReason)) ||
      (outcome?.kind === "failed" && outcome.modelHint));
  const engine =
    job !== null ? job.engine : admission.kind === "ready" ? admission.engine : null;
  const duration = job !== null ? job.duration : durationNow;
  const showsDownloadNote =
    job === null && admission.kind === "ready" && admission.downloadNote;

  // The footer changes its buttons when a job starts and when it ends or is canceled, and the
  // button that held the focus can go. The focus then goes to Cancel while the job runs, and
  // after it to Recognize when it is enabled, else to Close. A focus that is still in the dialog
  // stays. The open of the dialog is not such a change: `onOpenAutoFocus` places the focus then.
  // `runningBefore` is null while the dialog is closed.
  const runningBefore = useRef<boolean | null>(null);
  useEffect(() => {
    if (!open) {
      runningBefore.current = null;
      return;
    }
    const before = runningBefore.current;
    runningBefore.current = running;
    if (before === null || before === running) {
      return;
    }
    const content = contentRef.current;
    const active = document.activeElement;
    if (content === null || (active !== null && content.contains(active))) {
      return;
    }
    const recognize = recognizeRef.current;
    const target = running
      ? cancelRef.current
      : recognize !== null && !recognize.disabled
        ? recognize
        : closeRef.current;
    target?.focus();
  }, [open, running, contentRef, closeRef, recognizeRef, cancelRef]);

  return (
    <>
      <DialogHeader className="pr-6">
        <DialogTitle>{t("speechRecognition.title")}</DialogTitle>
        <DialogDescription>{t("speechRecognition.description")}</DialogDescription>
      </DialogHeader>

      {blockReason !== null && job === null ? (
        // The reason that the dialog offers no Recognize. It is not an error of an action: the
        // user can change it, or it ends by itself (the read of the settings or of the engines),
        // so the notice is neutral.
        <Notice role="status" icon={Info}>
          {translate(RECOGNIZE_SPEECH_BLOCK_KEYS[blockReason])}
        </Notice>
      ) : (
        <dl className="grid grid-cols-[auto_1fr] items-center gap-x-4 gap-y-2 text-sm">
          <dt className="text-xs font-medium text-muted-foreground">
            {t("speechRecognition.engine")}
          </dt>
          <dd>{engine === null ? null : translate(SPEECH_ENGINE_NAME_KEYS[engine])}</dd>
          <dt className="text-xs font-medium text-muted-foreground">
            {t("speechRecognition.duration")}
          </dt>
          <dd className="tabular-nums">{duration}</dd>
          <dt id={languageId} className="text-xs font-medium text-muted-foreground">
            {t("speechRecognition.language")}
          </dt>
          <dd>
            {job !== null ? (
              translate(SPEECH_LANGUAGE_NAME_KEYS[job.language])
            ) : admission.kind === "ready" ? (
              <Select value={admission.language} onValueChange={handleLanguageChange}>
                <SelectTrigger aria-labelledby={languageId} className="w-48 max-w-full">
                  <SelectValue />
                </SelectTrigger>
                <SelectContent>
                  {admission.languages.map((option) => (
                    <SelectItem key={option.language} value={option.language}>
                      {translate(SPEECH_LANGUAGE_NAME_KEYS[option.language])}
                    </SelectItem>
                  ))}
                </SelectContent>
              </Select>
            ) : null}
          </dd>
        </dl>
      )}

      {showsDownloadNote && (
        // The last reported state of the engines marks the speech assets of this language as
        // not installed.
        <p className="text-xs text-muted-foreground">
          {translate(SPEECH_DOWNLOAD_NOTE_KEY)}
        </p>
      )}

      {job !== null && (
        <div className="space-y-1.5">
          {progress !== null && (
            <ProgressBar
              value={progress.percent}
              size="sm"
              aria-label={t("speechRecognition.progressLabel")}
            />
          )}
          {/* One live region for the progress and for the wait after Cancel. */}
          <p className="text-xs text-muted-foreground tabular-nums" aria-live="polite">
            {progress !== null
              ? translate(progress.key, progress.values)
              : t("speechRecognition.canceling")}
          </p>
        </div>
      )}

      {outcome?.kind === "finished" && (
        // The name of the saved file joins the live region of the outcome.
        <Notice tone="success" role="status" icon={CircleCheck}>
          <div className="space-y-1">
            <p>{translate(outcome.key, outcome.values)}</p>
            {/* The name keeps each of its spaces, and it can break at any place, so a long
                name with no space stays inside the dialog. */}
            {savedName !== null && (
              <p className="wrap-anywhere whitespace-pre-wrap">
                {t("speechRecognition.saved", { name: savedName })}
              </p>
            )}
          </div>
        </Notice>
      )}
      {outcome?.kind === "discarded" && (
        <Notice tone="warning" role="alert">
          {translate(outcome.key)}
        </Notice>
      )}
      {outcome?.kind === "failed" && (
        <div className="space-y-2">
          <Notice tone="destructive" role="alert">
            <div className="space-y-1">
              <p className="font-medium">{translate(outcome.titleKey)}</p>
              <p>{failedOutcomeMessage(outcome, translate)}</p>
              {outcome.modelHint && <p>{t("speechRecognition.modelLoadFailedHint")}</p>}
            </div>
          </Notice>
          {outcome.detail !== null && outcome.detail !== "" && (
            // The diagnostic stays outside the tinted notice, at full contrast (ADR 011).
            <DiagnosticDetails
              summary={t("speechRecognition.details.show")}
              openSummary={t("speechRecognition.details.hide")}
              text={outcome.detail}
            />
          )}
        </div>
      )}

      <DialogFooter>
        {/* Up to four buttons: they wrap onto more lines in place of a wider dialog. */}
        <DialogActions
          wrap
          cancel={
            running ? (
              <Button ref={cancelRef} variant="outline" onClick={handleCancel}>
                {t("common.cancel")}
              </Button>
            ) : (
              <Button ref={closeRef} variant="outline" onClick={handleClose}>
                {t("common.close")}
              </Button>
            )
          }
          primary={
            running ? null : (
              <Button
                ref={recognizeRef}
                disabled={!canRecognize}
                onClick={handleRecognize}
              >
                {t("speechRecognition.recognize")}
              </Button>
            )
          }
          extras={[
            {
              key: "settings",
              role: "alternative",
              node: offersSettings ? (
                <Button variant="outline" onClick={handleOpenSettings}>
                  {t("speechRecognition.openSettings")}
                </Button>
              ) : null,
            },
            {
              key: "saveSubtitles",
              role: "alternative",
              node: saveSubtitlesButton.shown ? (
                <Button
                  variant="outline"
                  disabled={!saveSubtitlesButton.enabled}
                  onClick={handleSaveSubtitles}
                >
                  {t("speechRecognition.saveSubtitles")}
                </Button>
              ) : null,
            },
          ]}
        />
      </DialogFooter>

      {/* The close button of the dialog. It closes the dialog in each phase, and so cancels a
          job that runs, while Cancel in the footer keeps the dialog open. */}
      <Button
        variant="ghost"
        size="icon-sm"
        className="absolute top-2 right-2"
        aria-label={t("common.close")}
        onClick={handleClose}
      >
        <XIcon />
      </Button>
    </>
  );
}
