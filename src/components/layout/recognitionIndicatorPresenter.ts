/**
 * Pure presenter for the speech recognition in the status bar (ADR 110).
 *
 * The indicator shows the recognition while its dialog is closed: the progress of a recognition that
 * runs or ends, and then its outcome. It has no time estimate.
 */

import type {
  RecognizeSpeechDialogState,
  RecognizeSpeechOutcome,
} from "@/components/speech/recognizeSpeechDialogController";
import {
  failedOutcomeMessage,
  measureRecognitionProgress,
  presentRecognizeSpeechOutcome,
  type TranslateText,
} from "@/components/speech/recognizeSpeechPresenter";
import {
  INDICATOR_SLOT_MARKERS,
  splitAtSlots,
  type IndicatorMessagePart,
} from "./exportIndicatorPresenter";

/** The highest percent of a recognition that runs. Only its end completes it, as for an export. */
const LAST_RUNNING_PERCENT = 99;

/** The text of a recognition that runs or ends: one catalog key, and the value of its percent. */
export type RecognitionIndicatorLine =
  | {
      readonly key:
        "statusBar.recognition.starting" | "statusBar.recognition.canceling";
      readonly percentFraction: null;
    }
  | {
      readonly key:
        "statusBar.recognition.checkingAudio" | "statusBar.recognition.running";
      readonly percentFraction: number;
    };

export type RecognitionIndicatorView =
  | {
      readonly kind: "active";
      /** 0 to 100, or null for a bar with no value. */
      readonly barValue: number | null;
      /** False after a cancel: the gradient of the bar does not flow then (`ProgressBar`). */
      readonly flowing: boolean;
      readonly line: RecognitionIndicatorLine;
      /** The name of the file, or null. */
      readonly fileName: string | null;
    }
  | {
      readonly kind: RecognizeSpeechOutcome["kind"];
      readonly outcome: RecognizeSpeechOutcome;
      readonly fileName: string | null;
    };

/** The view of the indicator, or null while the dialog is open and in the phase `idle`. */
export function presentRecognitionIndicator({
  open,
  phase,
  target,
}: Pick<
  RecognizeSpeechDialogState,
  "open" | "phase" | "target"
>): RecognitionIndicatorView | null {
  if (open || phase.kind === "idle") {
    return null;
  }
  const fileName = target?.name ?? null;
  if (phase.kind === "ended") {
    return { kind: phase.outcome.kind, outcome: phase.outcome, fileName };
  }
  if (phase.kind === "canceling") {
    return {
      kind: "active",
      barValue: null,
      flowing: false,
      line: { key: "statusBar.recognition.canceling", percentFraction: null },
      fileName,
    };
  }
  const measure = measureRecognitionProgress(phase);
  if (measure.step === "starting") {
    return {
      kind: "active",
      barValue: null,
      flowing: true,
      line: { key: "statusBar.recognition.starting", percentFraction: null },
      fileName,
    };
  }
  const percent = Math.min(Math.floor(measure.percent), LAST_RUNNING_PERCENT);
  return {
    kind: "active",
    barValue: percent,
    flowing: true,
    line: {
      key:
        measure.step === "checkingAudio"
          ? "statusBar.recognition.checkingAudio"
          : "statusBar.recognition.running",
      percentFraction: percent / 100,
    },
    fileName,
  };
}

export interface FormattedRecognitionLine {
  /** The whole sentence with its value, for the accessible name. */
  readonly label: string;
  /** The sentence split at the slot of the percent, for the fixed-width layout. */
  readonly parts: readonly IndicatorMessagePart[];
  readonly slotText: { readonly percent: string };
}

/** Formats the line, as `formatIndicatorLine` does for an export. */
export function formatRecognitionLine(
  line: RecognitionIndicatorLine,
  translate: TranslateText,
  formatPercent: (fraction: number) => string,
): FormattedRecognitionLine {
  if (line.percentFraction === null) {
    const label = translate(line.key);
    return { label, parts: splitAtSlots(label), slotText: { percent: "" } };
  }
  const percent = formatPercent(line.percentFraction);
  return {
    label: translate(line.key, { percent }),
    parts: splitAtSlots(
      translate(line.key, { percent: INDICATOR_SLOT_MARKERS.percent }),
    ),
    slotText: { percent },
  };
}

/**
 * The text of an outcome: the label of the item, which the live region also announces, and the
 * reason for the tooltip, or null for a recognition that finished.
 */
export function formatRecognitionOutcome(
  outcome: RecognizeSpeechOutcome,
  translate: TranslateText,
): { readonly label: string; readonly reason: string | null } {
  const view = presentRecognizeSpeechOutcome(outcome);
  switch (view.kind) {
    case "finished":
      return {
        label: translate("statusBar.recognition.finished", view.values),
        reason: null,
      };
    case "discarded":
      return {
        label: translate("statusBar.recognition.discarded"),
        reason: translate(view.key),
      };
    case "failed":
      return {
        label: translate("statusBar.recognition.failed"),
        reason: failedOutcomeMessage(view, translate),
      };
  }
}
