/**
 * Pure presenter for formatting export progress and time estimates.
 *
 * Implements presentation logic for the export dialog, status bar indicator,
 * and taskbar/dock progress displays according to ADR 002, ADR 014, and ADR 025.
 */

import type { ExportState } from "@/features/export";
import { isExportRunLive } from "@/features/export/runState";
import { rationalToNumber } from "@/lib/time";
import { isCancelOutstanding } from "./exportCancelState";

export type ExportProgressInput = Pick<
  ExportState,
  | "status"
  | "audioCheck"
  | "frame"
  | "expectedFrames"
  | "fps"
  | "speed"
  | "cancelRequested"
  | "tracking"
  | "encodeStarted"
>;

/**
 * The phase that the display names. `checkingAudio` is the part of the preparation in which the
 * check of the audio reports its progress (ADR 097). `canceling` is a Stop on its way.
 */
export type ExportProgressPhase =
  "preparing" | "checkingAudio" | "running" | "publishing" | "canceling";

export interface ExportProgressView {
  phase: ExportProgressPhase;
  /**
   * The phase of the run: preparing, running, or publishing. It is `preparing` during the check of
   * the audio, and a cancel does not change it.
   */
  basePhase: "preparing" | "running" | "publishing";
  /** 0 to 100 for ProgressBar, or null for the indeterminate bar. */
  barValue: number | null;
  /**
   * 0 to 1 for the percent label, or null when unknown. It is the percent of the check of the audio
   * during the preparation, and the percent of the encode after it.
   */
  percentFraction: number | null;
  /** Whole seconds, or null when no estimate is possible. */
  remainingSeconds: number | null;
  /** Speed factor, or null when unknown. */
  speed: number | null;
  frame: number | null;
  expectedFrames: number | null;
}

/**
 * The progress of the check of the audio, for a display (ADR 097): one whole percent, rounded down,
 * for the bar and for the label.
 */
export interface AudioCheckView {
  /** The percent, for the bar. */
  readonly barValue: number;
  /** The percent divided by 100, for the label. */
  readonly percentFraction: number;
}

/**
 * Presents a check of the audio that read `doneUs` of `totalUs`, in whole microseconds. Null when
 * nothing is left to read: the job then does its next steps, and the display shows what it shows
 * without a check.
 *
 * A caller with seconds converts them to whole microseconds first. In seconds, the product can fall
 * just below a whole percent: `9.28 * 100 / 32` is 28.999999999999996.
 */
export function presentAudioCheck(
  doneUs: number,
  totalUs: number,
): AudioCheckView | null {
  if (doneUs >= totalUs) {
    return null;
  }
  const percent = Math.floor((doneUs * 100) / totalUs);
  return { barValue: percent, percentFraction: percent / 100 };
}

/**
 * The progress of a live run (`isExportRunLive`), or null when the run is not live.
 *
 * A run that prepares has a percent and a determinate bar while its check of the audio reads
 * (`presentAudioCheck`), also after a Stop, until the run ends.
 *
 * A `failed` status that the store still tracks is live: a Stop request failed, and the
 * backend still prepares or encodes. It shows the progress of that phase: `running` once the
 * store saw the encode start (`encodeStarted`), and `preparing` before. It is never the
 * publication. The `publishing` event changes the status to `publishing`, and a Stop request
 * that fails after that event keeps `publishing` (`reportStopFailure` in the store).
 */
export function presentExportProgress(
  input: ExportProgressInput,
): ExportProgressView | null {
  if (!isExportRunLive(input)) {
    return null;
  }

  let basePhase: "preparing" | "running" | "publishing";
  if (
    input.status === "preparing" ||
    input.status === "running" ||
    input.status === "publishing"
  ) {
    basePhase = input.status;
  } else {
    basePhase = input.encodeStarted ? "running" : "preparing";
  }
  const canceling = isCancelOutstanding(input);
  const check =
    basePhase === "preparing" && input.audioCheck !== null
      ? presentAudioCheck(input.audioCheck.readUs, input.audioCheck.totalUs)
      : null;
  let phase: ExportProgressPhase = basePhase;
  if (canceling) {
    phase = "canceling";
  } else if (check !== null) {
    phase = "checkingAudio";
  }

  let barValue: number | null = null;
  let percentFraction: number | null = null;

  if (check !== null) {
    barValue = check.barValue;
    percentFraction = check.percentFraction;
  } else if (basePhase === "publishing") {
    barValue = 100;
    percentFraction = 1;
  } else if (basePhase === "running") {
    if (typeof input.expectedFrames === "number" && input.expectedFrames > 0) {
      const ratio = (input.frame ?? 0) / input.expectedFrames;
      barValue = ratio * 100;
      const wholePercent = Math.floor(
        ((input.frame ?? 0) * 100) / input.expectedFrames,
      );
      percentFraction = Math.max(0, Math.min(wholePercent, 99)) / 100;
    }
  }

  let remainingSeconds: number | null = null;
  if (
    phase === "running" &&
    typeof input.expectedFrames === "number" &&
    input.expectedFrames > 0 &&
    input.frame !== null &&
    input.fps !== null &&
    input.fps !== undefined
  ) {
    const fpsNum = rationalToNumber(input.fps);
    if (fpsNum !== null && fpsNum > 0) {
      remainingSeconds = Math.ceil(
        Math.max(0, input.expectedFrames - input.frame) / fpsNum,
      );
    }
  }

  let speed: number | null = null;
  if (input.speed !== null && input.speed !== undefined) {
    const speedNum = rationalToNumber(input.speed);
    if (speedNum !== null && speedNum > 0) {
      speed = speedNum;
    }
  }

  return {
    phase,
    basePhase,
    barValue,
    percentFraction,
    remainingSeconds,
    speed,
    frame: input.frame,
    expectedFrames: input.expectedFrames,
  };
}

/** "m:ss" below one hour, "h:mm:ss" from one hour. Non-finite or negative input gives "0:00". */
export function formatRemaining(seconds: number): string {
  if (!Number.isFinite(seconds) || seconds <= 0) {
    return "0:00";
  }

  const totalSeconds = Math.floor(seconds);
  const hours = Math.floor(totalSeconds / 3600);
  const minutes = Math.floor((totalSeconds % 3600) / 60);
  const secs = totalSeconds % 60;

  const paddedSecs = String(secs).padStart(2, "0");

  if (hours > 0) {
    const paddedMins = String(minutes).padStart(2, "0");
    return `${hours}:${paddedMins}:${paddedSecs}`;
  }

  return `${minutes}:${paddedSecs}`;
}
