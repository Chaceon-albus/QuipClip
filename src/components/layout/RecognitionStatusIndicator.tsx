import { useMemo } from "react";
import { useTranslation } from "react-i18next";
import { useStore } from "zustand";
import { useShallow } from "zustand/react/shallow";
import { ProgressBar } from "@/components/common/ProgressBar";
import { recognizeSpeechDialog } from "@/components/speech/recognizeSpeechDialogPage";
import type { TranslateText } from "@/components/speech/recognizeSpeechPresenter";
import { Tooltip, TooltipContent, TooltipTrigger } from "@/components/ui/tooltip";
import { getResolvedLanguage } from "@/i18n";
import { cn } from "@/lib/utils";
import {
  formatRecognitionLine,
  formatRecognitionOutcome,
  presentRecognitionIndicator,
  type RecognitionIndicatorView,
} from "./recognitionIndicatorPresenter";
import { statusBarItem } from "./statusBarItem";
import {
  StatusDismissButton,
  StatusIndicatorFrame,
  StatusIndicatorLine,
  StatusResultIcon,
} from "./StatusIndicatorFrame";

/**
 * The speech recognition that runs behind the editor, and its outcome (ADR 110). It has the place and
 * the form of the export indicator (`ExportStatusIndicator`), at the right of it when both show.
 *
 * It subscribes to the store of the Recognize Speech dialog as a leaf component, so a progress message
 * does not render the status bar again. A click opens the dialog on the recognition.
 *
 * The polite live region is always mounted, because a screen reader announces a change of its content
 * and not a region that appears with its content. It receives the outcome only, no progress. An outcome
 * that the open dialog showed goes away with the dialog, so the region does not announce it again.
 */
export function RecognitionStatusIndicator() {
  const { t } = useTranslation();
  const translate = t as unknown as TranslateText;
  const state = useStore(
    recognizeSpeechDialog.store,
    useShallow(({ open, phase, target }) => ({ open, phase, target })),
  );
  const view = useMemo(() => presentRecognitionIndicator(state), [state]);

  return (
    <>
      <span className="sr-only" aria-live="polite" aria-atomic="true">
        {view !== null && view.kind !== "active"
          ? formatRecognitionOutcome(view.outcome, translate).label
          : ""}
      </span>
      <StatusIndicatorFrame viewKind={view?.kind ?? null}>
        {view !== null &&
          (view.kind === "active" ? (
            <ActiveRecognitionItem view={view} />
          ) : (
            <RecognitionOutcomeItem view={view} />
          ))}
      </StatusIndicatorFrame>
    </>
  );
}

type ActiveView = Extract<RecognitionIndicatorView, { kind: "active" }>;
type OutcomeView = Exclude<RecognitionIndicatorView, { kind: "active" }>;

/** The progress bar and the percent of a recognition that runs or ends. */
function ActiveRecognitionItem({ view }: { view: ActiveView }) {
  const { t, i18n } = useTranslation();
  const resolvedLanguage = getResolvedLanguage(i18n);
  const percentFormatter = useMemo(
    () =>
      new Intl.NumberFormat(resolvedLanguage, {
        style: "percent",
        maximumFractionDigits: 0,
      }),
    [resolvedLanguage],
  );
  const line = formatRecognitionLine(
    view.line,
    t as unknown as TranslateText,
    (fraction) => percentFormatter.format(fraction),
  );

  return (
    <Tooltip>
      <TooltipTrigger asChild>
        <button
          type="button"
          onClick={recognizeSpeechDialog.show}
          aria-label={line.label}
          className={cn(statusBarItem({ interactive: true }), "gap-2")}
        >
          <ProgressBar
            size="xs"
            className="w-24 shrink-0"
            value={view.barValue}
            flowing={view.flowing}
            aria-hidden
          />
          <StatusIndicatorLine parts={line.parts} slotText={line.slotText} />
        </button>
      </TooltipTrigger>
      <TooltipContent className="max-w-md flex-col items-start gap-1 text-xs">
        {view.fileName !== null && (
          <p className="break-all">
            {t("statusBar.recognition.file", { name: view.fileName })}
          </p>
        )}
        <p>{t("statusBar.recognition.showHint")}</p>
      </TooltipContent>
    </Tooltip>
  );
}

/** The outcome of a recognition that ended behind the editor, with Dismiss. */
function RecognitionOutcomeItem({ view }: { view: OutcomeView }) {
  const { t } = useTranslation();
  const { label, reason } = formatRecognitionOutcome(
    view.outcome,
    t as unknown as TranslateText,
  );
  const finished = view.kind === "finished";

  return (
    <div
      className={cn(
        "flex items-center gap-1 rounded-md",
        finished && "animate-success-flash motion-reduce:animate-none",
      )}
    >
      <Tooltip>
        <TooltipTrigger asChild>
          {/* The label holds the active colour during the success flash, as the label of a finished
              export does (`ExportResultItem`). */}
          <button
            type="button"
            onClick={recognizeSpeechDialog.show}
            className={cn(
              statusBarItem({ interactive: true }),
              finished && "animate-success-flash-text motion-reduce:animate-none",
            )}
          >
            <StatusResultIcon
              tone={view.kind === "discarded" ? "stopped" : view.kind}
            />
            <span className="whitespace-nowrap">{label}</span>
          </button>
        </TooltipTrigger>
        <TooltipContent className="max-w-md flex-col items-start gap-1 text-xs">
          {view.fileName !== null && (
            <p className="break-all">
              {t("statusBar.recognition.file", { name: view.fileName })}
            </p>
          )}
          {reason !== null && <p>{reason}</p>}
          <p>{t("statusBar.recognition.showHint")}</p>
        </TooltipContent>
      </Tooltip>
      <StatusDismissButton
        label={t("statusBar.recognition.dismiss")}
        onDismiss={recognizeSpeechDialog.dismiss}
      />
    </div>
  );
}
