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
import { isInOpenDialog } from "@/components/common/focusTarget";
import {
  fileMenuTrigger,
  menuTriggerOf,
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
import { useAudioOverrides, useMediaStore } from "@/features/media";
import { useTimecodePreference } from "@/features/settings/timecodePreference";
import { useSpeechEnginePreference } from "@/features/speech/enginePreference";
import { useSpeechLanguagePreference } from "@/features/speech/languagePreference";
import { useResultOfSource } from "@/features/speech/result/ofSource";
import { useHasUnexportedChanges } from "@/features/speech/result/unexportedNow";
import { useSpeechEngineStore } from "@/features/speech/store";
import { isSpeechLanguage } from "@/features/speech/validation";
import { getResolvedLanguage } from "@/i18n";
import { countOptions, type MessageValues } from "@/i18n/countOptions";
import { isMacOS } from "@/lib/platform";
import { admitRecognition } from "./recognizeSpeechAdmission";
import type {
  RecognizeSpeechPhase,
  RecognizeSpeechTarget,
} from "./recognizeSpeechDialogController";
import { recognizeSpeechDialog } from "./recognizeSpeechDialogPage";
import {
  blockOffersSpeechSettings,
  failedOutcomeMessage,
  presentRecognitionProgress,
  presentRecognizeSpeechOutcome,
  recognizeSpeechBlockKey,
  RECOGNITION_REPLACE_CHANGES_NOTE_KEY,
  RECOGNITION_REPLACE_NOTE_KEY,
  SPEECH_DOWNLOAD_NOTE_KEY,
  SPEECH_ENGINE_NAME_KEYS,
  SPEECH_LANGUAGE_NAME_KEYS,
} from "./recognizeSpeechPresenter";
import { recognizeSpeechVideoOf } from "./recognizeSpeechVideo";
import { useSubtitledVideos } from "./saveSubtitlesDialogPage";
import { presentSaveSubtitlesButton } from "./saveSubtitlesPresenter";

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
  recognizeSpeechDialog.saveSubtitles();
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
 * The Recognize Speech dialog (ADR 085, "Recognize Speech…", and ADR 091, "The recognition of one
 * video"). Mount it once, in the application shell. The item Recognize Speech… of the menu of a
 * clip opens it for the source of that clip, on macOS and Windows only (ADR 092).
 *
 * It shows the name of the video in each phase. With no job, the dialog reads what it can do from
 * the stores at each render (`admitRecognition`): the reason that offers no Recognize, or the
 * engine, the duration of the video and the list of the languages. So it follows each change of
 * the state of the engines and of the engine preference. When the video has a result, it says that
 * a new recognition replaces it. While a job runs, it shows the engine, the language and the
 * duration that Recognize fixed, the progress, and Cancel as the one button of the footer. After
 * Cancel, it shows that it cancels until the job ends, with Recognize not enabled. After the job,
 * it shows the outcome as it was at the end: the count of the cues, that the page did not keep the
 * result, or the error. It offers Recognize again when the admission allows it, as before the job.
 *
 * A press outside the dialog does not close it, so a click cannot cancel a job by mistake.
 * Escape and the close button of the dialog close it in each phase. Close in the footer closes it
 * too, and shows in each phase but `running`, in which Cancel takes its place. Each close cancels
 * the job that runs.
 *
 * With the outcome `finished`, the footer offers Save Subtitles… (ADR 091), enabled while the
 * video has a result with a cue. It closes this dialog, and opens the Save Subtitles dialog with
 * the video selected.
 *
 * It is a modal dialog of the main window: the title bar knows it (`titleBarModal.ts`), and the
 * gate of the match prompt reads its store. The controller `recognizeSpeechDialog` holds its
 * state, and the presenter gives its text. The dialog has no Radix trigger, so it owns the focus
 * return, as the Autosaves dialog does.
 *
 * Radix mounts the content only while the dialog is open or plays its close animation, so the
 * body, which reads the video from the stores, costs nothing while the dialog is closed.
 */
export function RecognizeSpeechDialog() {
  const phase = useStore(recognizeSpeechDialog.store, (state) => state.phase);
  // It stays after the close, so the dialog keeps its text during its close animation.
  const target = useStore(recognizeSpeechDialog.store, (state) => state.target);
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
            // The opener is the item of the menu of a clip, which goes with its menu.
            toDeferredFocusCandidate(menuTriggerOf(opener)),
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
          // A dialog that opened meanwhile keeps the focus, as Save Subtitles does.
          event.preventDefault();
          const returnTarget = focusReturn.takeCloseTarget();
          if (!isInOpenDialog(document.activeElement)) {
            returnTarget?.focus();
          }
        }}
      >
        {target !== null && (
          <RecognizeSpeechBody
            target={target}
            phase={shownPhase}
            open={open}
            contentRef={contentRef}
            closeRef={closeRef}
            recognizeRef={recognizeRef}
            cancelRef={cancelRef}
          />
        )}
      </DialogContent>
    </Dialog>
  );
}

interface RecognizeSpeechBodyProps {
  /** The source whose video the dialog recognizes. */
  readonly target: RecognizeSpeechTarget;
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
  target,
  phase: shownPhase,
  open,
  contentRef,
  closeRef,
  recognizeRef,
  cancelRef,
}: RecognizeSpeechBodyProps) {
  const { t, i18n } = useTranslation();
  // TypeScript does not know the keys that a presenter gives.
  const translate = (key: string, values: MessageValues = {}): string =>
    (t as (key: string, options: object) => string)(
      key,
      countOptions(values, i18n.resolvedLanguage),
    );
  const languageId = useId();

  // What the dialog can do now, from the stores, as `recognize` reads it at the click.
  const { sourceId } = target;
  const media = useMediaStore((state) => state.sources[sourceId]);
  const override = useAudioOverrides()[sourceId];
  const timecodeFormat = useTimecodePreference((state) => state.format);
  const video = useMemo(
    () => recognizeSpeechVideoOf(sourceId, media, override, timecodeFormat),
    [sourceId, media, override, timecodeFormat],
  );
  const hasLength = video !== null;
  const engineStatus = useSpeechEngineStore((state) => state.status);
  const enginePhase = useSpeechEngineStore((state) => state.phase);
  const engineChoice = useSpeechEnginePreference((state) => state.engine);
  const storedLanguage = useSpeechLanguagePreference((state) => state.language);
  const interfaceLanguage = getResolvedLanguage(i18n);
  const admission = useMemo(
    () =>
      admitRecognition({
        hasLength,
        engines: { status: engineStatus, phase: enginePhase },
        engineChoice,
        storedLanguage,
        interfaceLanguage,
      }),
    [
      hasLength,
      engineStatus,
      enginePhase,
      engineChoice,
      storedLanguage,
      interfaceLanguage,
    ],
  );
  // The result that a new recognition replaces, and the videos of Save Subtitles (ADR 091).
  const result = useResultOfSource(sourceId);
  const hasUnexportedChanges = useHasUnexportedChanges(result);
  const subtitledVideos = useSubtitledVideos();
  const saveSubtitlesButton = presentSaveSubtitlesButton(
    shownPhase,
    sourceId,
    subtitledVideos,
  );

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
      ? presentRecognitionProgress(shownPhase, interfaceLanguage)
      : null;
  const canRecognize = job === null && admission.kind === "ready";
  const blockReason = admission.kind === "blocked" ? admission.reason : null;
  const offersSettings =
    job === null &&
    ((blockReason !== null && blockOffersSpeechSettings(blockReason)) ||
      (outcome?.kind === "failed" && outcome.modelHint));
  const engine =
    job !== null ? job.engine : admission.kind === "ready" ? admission.engine : null;
  const duration = job !== null ? job.duration : (video?.duration ?? null);
  const blocked = blockReason !== null && job === null;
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

      <dl className="grid grid-cols-[auto_minmax(0,1fr)] items-center gap-x-4 gap-y-2 text-sm">
        <dt className="self-start text-xs/5 font-medium text-muted-foreground">
          {t("speechRecognition.video")}
        </dt>
        {/* The name keeps each of its spaces, and it can break at any place, so a long name with
            no space stays inside the dialog. */}
        <dd className="wrap-anywhere whitespace-pre-wrap">{target.name}</dd>
        {!blocked && (
          <>
            <dt className="text-xs font-medium text-muted-foreground">
              {t("speechRecognition.engine")}
            </dt>
            <dd>
              {engine === null ? null : translate(SPEECH_ENGINE_NAME_KEYS[engine])}
            </dd>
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
                  <SelectTrigger
                    aria-labelledby={languageId}
                    className="w-48 max-w-full"
                  >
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
          </>
        )}
      </dl>

      {blocked && (
        // The reason that the dialog offers no Recognize. It is not an error of an action, so the
        // notice is neutral.
        <Notice role="status" icon={Info}>
          {translate(recognizeSpeechBlockKey(blockReason, isMacOS()))}
        </Notice>
      )}

      {canRecognize && result !== null && (
        <div className="space-y-1 text-xs text-muted-foreground">
          <p>
            {translate(RECOGNITION_REPLACE_NOTE_KEY, { count: result.cues.length })}
          </p>
          {hasUnexportedChanges && (
            <p>{translate(RECOGNITION_REPLACE_CHANGES_NOTE_KEY)}</p>
          )}
        </div>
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
        <Notice tone="success" role="status" icon={CircleCheck}>
          {translate(outcome.key, outcome.values)}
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
