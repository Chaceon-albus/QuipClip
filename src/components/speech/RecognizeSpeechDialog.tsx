import {
  useEffect,
  useId,
  useMemo,
  useRef,
  useState,
  type MouseEvent,
  type RefObject,
} from "react";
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
  clipMenuTrigger,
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
import { useTimelineStore } from "@/features/timeline";
import { getResolvedLanguage } from "@/i18n";
import { countOptions, type MessageValues } from "@/i18n/countOptions";
import { isMacOS } from "@/lib/platform";
import { admitRecognition } from "./recognizeSpeechAdmission";
import type {
  RecognizeSpeechPhase,
  RecognizeSpeechTarget,
} from "./recognizeSpeechDialogController";
import { hasClipOfSource, recognizeSpeechDialog } from "./recognizeSpeechDialogPage";
import {
  blockOffersSpeechSettings,
  failedOutcomeMessage,
  footerOfPhase,
  presentRecognitionProgress,
  presentRecognizeSpeechOutcome,
  recognizeSpeechBlockKey,
  RECOGNITION_REPLACE_CHANGES_NOTE_KEY,
  RECOGNITION_REPLACE_NOTE_KEY,
  SPEECH_DOWNLOAD_NOTE_KEY,
  SPEECH_ENGINE_NAME_KEYS,
  SPEECH_LANGUAGE_NAME_KEYS,
  type RecognizeSpeechFooter,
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

/**
 * Run in Background takes the place of Recognize when the job starts. So the second click of a
 * double-click on Recognize falls on it, and it must not hide the dialog. A press of a key has the
 * count 0.
 */
const handleRunInBackground = (event: MouseEvent) => {
  if (event.detail <= 1) {
    handleClose();
  }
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
 * duration that Recognize fixed, and the progress. After Cancel, it shows that it cancels until the job
 * ends, with Recognize not enabled. After the job, it shows the outcome as it was at the end: the count
 * of the cues, that the page did not keep the result, or the error.
 *
 * The footer depends on the phase (`footerOfPhase`):
 *
 * - While a job runs: Cancel, and Run in Background, which closes the dialog. The job continues, and
 *   the status bar shows it (ADR 110).
 * - After the outcome `finished`: Save Subtitles… (ADR 091), enabled while the video has a result with
 *   a cue, and Done. Save Subtitles… closes this dialog, and opens the Save Subtitles dialog with the
 *   video selected. The dialog shows the engine, the language and the duration of the job, and nothing
 *   about a new recognition: the menu of the clip starts one.
 * - Otherwise: Close, and Recognize, when the admission allows it.
 *
 * A press outside the dialog does not close it. Escape and the close button of the dialog close it in
 * each phase. No close cancels a job.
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
  const open = useStore(recognizeSpeechDialog.store, (state) => state.open);
  const phase = useStore(recognizeSpeechDialog.store, (state) => state.phase);
  // It stays after the close, so the dialog keeps its text during its close animation.
  const target = useStore(recognizeSpeechDialog.store, (state) => state.target);
  const contentRef = useRef<HTMLDivElement>(null);
  const closeRef = useRef<HTMLButtonElement>(null);
  const recognizeRef = useRef<HTMLButtonElement>(null);
  const backgroundRef = useRef<HTMLButtonElement>(null);
  const [focusReturn] = useState(createConfirmFocusReturn);

  // Keep the last phase of the open dialog while it plays its close animation, so its text does not
  // change before the dialog disappears.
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
          // element that held the focus at the open.
          const opener = document.activeElement;
          focusReturn.noteOpened(
            toFocusCandidate(opener),
            toDeferredFocusCandidate(openEnclosingDialog(opener)),
            // The opener is the item of the menu of a clip, which goes with its menu, or the item
            // of the status bar, which goes while the dialog is open.
            toDeferredFocusCandidate(menuTriggerOf(opener)),
            target === null
              ? null
              : toDeferredFocusCandidate(() => clipMenuTrigger(target.clipId)),
            toDeferredFocusCandidate(fileMenuTrigger),
          );
          event.preventDefault();
          focusFooter(recognizeRef, backgroundRef, closeRef);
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
            backgroundRef={backgroundRef}
          />
        )}
      </DialogContent>
    </Dialog>
  );
}

/**
 * Gives the focus to the main button of the footer: Recognize while it is enabled, Run in Background
 * while a job runs, else Close or Done. The footer has no button for the other refs.
 */
function focusFooter(
  recognizeRef: RefObject<HTMLButtonElement | null>,
  backgroundRef: RefObject<HTMLButtonElement | null>,
  closeRef: RefObject<HTMLButtonElement | null>,
): void {
  const recognize = recognizeRef.current;
  const main =
    recognize !== null && !recognize.disabled
      ? recognize
      : (backgroundRef.current ?? closeRef.current);
  main?.focus();
}

interface RecognizeSpeechBodyProps {
  /** The source whose video the dialog recognizes. */
  readonly target: RecognizeSpeechTarget;
  /** The phase to show: the phase of the store, or the last one before the close while it closes. */
  readonly phase: RecognizeSpeechPhase;
  /** True while the dialog is open. */
  readonly open: boolean;
  /** The elements that the focus rules of the dialog read. */
  readonly contentRef: RefObject<HTMLDivElement | null>;
  readonly closeRef: RefObject<HTMLButtonElement | null>;
  readonly recognizeRef: RefObject<HTMLButtonElement | null>;
  readonly backgroundRef: RefObject<HTMLButtonElement | null>;
}

/** The content of the dialog, inside `DialogContent`. */
function RecognizeSpeechBody({
  target,
  phase: shownPhase,
  open,
  contentRef,
  closeRef,
  recognizeRef,
  backgroundRef,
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
  const onTimeline = useTimelineStore((state) =>
    hasClipOfSource(state.clips, sourceId),
  );
  const engineStatus = useSpeechEngineStore((state) => state.status);
  const enginePhase = useSpeechEngineStore((state) => state.phase);
  const engineChoice = useSpeechEnginePreference((state) => state.engine);
  const storedLanguage = useSpeechLanguagePreference((state) => state.language);
  const interfaceLanguage = getResolvedLanguage(i18n);
  const admission = useMemo(
    () =>
      admitRecognition({
        onTimeline,
        hasLength,
        engines: { status: engineStatus, phase: enginePhase },
        engineChoice,
        storedLanguage,
        interfaceLanguage,
      }),
    [
      onTimeline,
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
  const footer = footerOfPhase(shownPhase);
  const outcome =
    shownPhase.kind === "ended"
      ? presentRecognizeSpeechOutcome(shownPhase.outcome)
      : null;
  const progress =
    shownPhase.kind === "running"
      ? presentRecognitionProgress(shownPhase, interfaceLanguage)
      : null;
  // The engine, the language and the duration that Recognize fixed, for a job and for the recognition
  // that finished. The dialog offers no new recognition then.
  const fixed =
    job ??
    (shownPhase.kind === "ended" && shownPhase.outcome.kind === "finished"
      ? shownPhase.outcome
      : null);
  const canRecognize = fixed === null && admission.kind === "ready";
  const blockReason =
    fixed === null && admission.kind === "blocked" ? admission.reason : null;
  const offersSettings =
    (blockReason !== null && blockOffersSpeechSettings(blockReason)) ||
    (outcome?.kind === "failed" && outcome.modelHint);
  const engine =
    fixed !== null
      ? fixed.engine
      : admission.kind === "ready"
        ? admission.engine
        : null;
  const duration = fixed !== null ? fixed.duration : (video?.duration ?? null);
  const showsDownloadNote =
    fixed === null && admission.kind === "ready" && admission.downloadNote;

  // Another footer has other buttons, so the button that held the focus goes. The main button of the
  // new footer then takes the focus. A focus that is still in the dialog stays. The open of the dialog is
  // not such a change: `onOpenAutoFocus` places the focus then. `footerBefore` is null while the
  // dialog is closed.
  const footerBefore = useRef<RecognizeSpeechFooter | null>(null);
  useEffect(() => {
    if (!open) {
      footerBefore.current = null;
      return;
    }
    const before = footerBefore.current;
    footerBefore.current = footer;
    if (before === null || before === footer) {
      return;
    }
    const content = contentRef.current;
    const active = document.activeElement;
    if (content === null || (active !== null && content.contains(active))) {
      return;
    }
    focusFooter(recognizeRef, backgroundRef, closeRef);
  }, [open, footer, contentRef, closeRef, recognizeRef, backgroundRef]);

  return (
    <>
      <DialogHeader className="pr-6">
        <DialogTitle>{t("speechRecognition.title")}</DialogTitle>
        {/* A job reads the audio track of its start, and the user can choose another one behind the
            editor. So only the text of a new recognition names the current track. */}
        <DialogDescription>
          {fixed !== null
            ? t("speechRecognition.jobDescription")
            : t("speechRecognition.description")}
        </DialogDescription>
      </DialogHeader>

      <dl className="grid grid-cols-[auto_minmax(0,1fr)] items-center gap-x-4 gap-y-2 text-sm">
        <dt className="self-start text-xs/5 font-medium text-muted-foreground">
          {t("speechRecognition.video")}
        </dt>
        {/* The name keeps each of its spaces, and it can break at any place, so a long name with
            no space stays inside the dialog. */}
        <dd className="wrap-anywhere whitespace-pre-wrap">{target.name}</dd>
        {blockReason === null && (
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
              {fixed !== null ? (
                translate(SPEECH_LANGUAGE_NAME_KEYS[fixed.language])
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

      {blockReason !== null && (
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
        {/* Each footer is keyed, so a change of the footer mounts new buttons. A button of the old
            footer never stays under the focus with the action of a button of the new one. */}
        {footer === "run" ? (
          <DialogActions
            key="run"
            cancel={
              <Button variant="outline" onClick={handleCancel}>
                {t("common.cancel")}
              </Button>
            }
            primary={
              <Button ref={backgroundRef} onClick={handleRunInBackground}>
                {t("speechRecognition.runInBackground")}
              </Button>
            }
          />
        ) : footer === "finished" ? (
          <DialogActions
            key="finished"
            extras={[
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
            // Done closes the dialog and changes nothing, so it takes the place of Cancel, as in the
            // export dialog. It is still the default button.
            cancel={
              <Button ref={closeRef} onClick={handleClose}>
                {t("speechRecognition.done")}
              </Button>
            }
          />
        ) : (
          /* Up to three buttons: they wrap onto more lines in place of a wider dialog. */
          <DialogActions
            key="setup"
            wrap
            cancel={
              <Button ref={closeRef} variant="outline" onClick={handleClose}>
                {t("common.close")}
              </Button>
            }
            primary={
              <Button
                ref={recognizeRef}
                disabled={!canRecognize}
                onClick={handleRecognize}
              >
                {t("speechRecognition.recognize")}
              </Button>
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
            ]}
          />
        )}
      </DialogFooter>

      {/* The close button of the dialog. While a job runs, its name says that the job continues. */}
      <Button
        variant="ghost"
        size="icon-sm"
        className="absolute top-2 right-2"
        aria-label={footer === "run" ? t("speechRecognition.hide") : t("common.close")}
        onClick={handleClose}
      >
        <XIcon />
      </Button>
    </>
  );
}
