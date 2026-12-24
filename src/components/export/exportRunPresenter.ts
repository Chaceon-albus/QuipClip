/**
 * Pure rules for the run panel of the export dialog: the time the run took, the progress
 * readout, and the bar that stays from the run into its result.
 *
 * The rules take every time as an argument and read no clock, so the tests need no timers.
 * The caller passes a monotonic time in milliseconds, such as `performance.now()`.
 */

import type { ExportRunTiming, ExportState } from "@/features/export";
import {
  presentExportProgress,
  type ExportProgressInput,
  type ExportProgressPhase,
  type ExportProgressView,
} from "./exportProgressPresenter";

/**
 * The fields of the store that change on each progress event, of the preparation and of the encode.
 * Only the run panel subscribes to them, so a progress event renders the panel and not the whole
 * dialog. `encodeStarted` changes with the first event of the encode.
 */
export type ExportProgressFields = Pick<
  ExportState,
  "audioCheck" | "frame" | "expectedFrames" | "fps" | "speed" | "encodeStarted"
>;

/**
 * Picks the progress fields from the store state. The panel subscribes with it, and the
 * dialog takes the fields with it when it holds its frame for a close.
 */
export function selectExportProgressFields(
  state: ExportProgressFields,
): ExportProgressFields {
  return {
    audioCheck: state.audioCheck,
    frame: state.frame,
    expectedFrames: state.expectedFrames,
    fps: state.fps,
    speed: state.speed,
    encodeStarted: state.encodeStarted,
  };
}

/**
 * The time the run took, in milliseconds: from the start to `now` while the run continues,
 * and from the start to the end after it ended. Never negative.
 *
 * Null when no run was seen, and when the run continues and `now` is null. A caller that has
 * no clock, such as the finished panel, passes null for `now`.
 */
export function exportElapsedMs(
  timing: ExportRunTiming,
  now: number | null,
): number | null {
  if (timing.startedAt === null) {
    return null;
  }
  const end = timing.endedAt ?? now;
  if (end === null) {
    return null;
  }
  return Math.max(0, end - timing.startedAt);
}

/**
 * A timer set to the exact second can fire a little before the clock that the display reads
 * shows that second, because the browser can round both. The tick waits this much longer, so
 * each tick shows the new second.
 */
export const ELAPSED_TICK_SLACK_MS = 20;

/**
 * Milliseconds from `now` to the next whole second of the elapsed time, plus
 * `ELAPSED_TICK_SLACK_MS`. A display that ticks after this delay changes on each whole
 * second of the run, and not up to one second after it.
 *
 * A `now` before the start counts as the start. A time that is not finite gives one second,
 * so a bad value can never make a timer loop with no delay.
 */
export function msUntilNextElapsedSecond(startedAt: number, now: number): number {
  const elapsed = Math.max(0, now - startedAt);
  if (!Number.isFinite(elapsed)) {
    return 1000;
  }
  return 1000 - (elapsed % 1000) + ELAPSED_TICK_SLACK_MS;
}

export type ExportPhaseLabelKey =
  | "export.status.preparing"
  | "export.status.checkingAudio"
  | "export.status.running"
  | "export.status.publishing"
  | "export.status.canceling";

/** The catalog key of the word for a phase, such as "Finishing…". */
export function phaseLabelKey(phase: ExportProgressPhase): ExportPhaseLabelKey {
  switch (phase) {
    case "preparing":
      return "export.status.preparing";
    case "checkingAudio":
      return "export.status.checkingAudio";
    case "running":
      return "export.status.running";
    case "publishing":
      return "export.status.publishing";
    case "canceling":
      return "export.status.canceling";
  }
}

/** The value text of the bar of a live run: one catalog key, and the percent of its placeholder. */
export type ExportBarText =
  | {
      readonly key:
        "export.status.checkingAudioPercent" | "export.status.runningPercent";
      readonly percentFraction: number;
    }
  | { readonly key: ExportPhaseLabelKey; readonly percentFraction: null };

/**
 * Presents the value text of the bar: the phase, and the percent of the check of the audio or of
 * the encode when it is known. A Stop on its way and the publication give the phase alone.
 */
export function presentExportBarText(view: ExportProgressView): ExportBarText {
  if (view.percentFraction !== null) {
    if (view.phase === "checkingAudio") {
      return {
        key: "export.status.checkingAudioPercent",
        percentFraction: view.percentFraction,
      };
    }
    if (view.phase === "running") {
      return {
        key: "export.status.runningPercent",
        percentFraction: view.percentFraction,
      };
    }
  }
  return { key: phaseLabelKey(view.phase), percentFraction: null };
}

/**
 * The item at the left end of the first line of the readout.
 *
 * - `phase`: the word of a phase, such as "Finishing…". It shows for every phase but a running
 *   encode with a known percent.
 * - `remaining`: the remaining time. The run clock of the panel samples its value on each whole
 *   second, together with the elapsed time below it, so the presenter gives only the slot.
 */
export type ExportReadoutStatus =
  { kind: "phase"; key: ExportPhaseLabelKey } | { kind: "remaining" };

/** The frame count of the second line, or null when no frame was reported. */
export type ExportReadoutFrames =
  | { kind: "ofTotal"; frame: number; expectedFrames: number }
  | { kind: "count"; frame: number }
  | null;

/**
 * The readout in two columns. The left column holds `status`, and the elapsed time below it.
 * The right column holds the large percent, and the frame count and the speed below it.
 */
export interface ExportReadoutView {
  /** The left end of the first line: the phase word or the remaining time. Null for neither. */
  status: ExportReadoutStatus | null;
  /** The right end of the first line: the large percent, 0 to 1. Null when it is unknown. */
  percent: number | null;
  /** The frame count at the right end of the second line. */
  frames: ExportReadoutFrames;
  /** The speed factor after the frame count, or null when unknown or before the encode. */
  speed: number | null;
}

/**
 * Presents the progress readout. Each item shows only when it is known.
 *
 * A running encode with a percent shows no phase word, because the percent says that it runs.
 * Its left slot holds the remaining time when there is an estimate, and else stays empty. Every
 * other phase puts its word in that slot: "Preparing export…", "Checking the audio…",
 * "Finishing…", "Stopping…", and "Exporting…" when the total is unknown. The phase word and the
 * remaining time therefore never show together.
 */
export function presentExportReadout(view: ExportProgressView): ExportReadoutView {
  let status: ExportReadoutStatus | null = null;
  if (view.phase !== "running" || view.percentFraction === null) {
    status = { kind: "phase", key: phaseLabelKey(view.phase) };
  } else if (view.remainingSeconds !== null) {
    status = { kind: "remaining" };
  }

  // Preparation reports no frame. From the encode on, the last count stays through the
  // publication, so the line does not disappear for the last step.
  const encoding = view.basePhase !== "preparing";
  let frames: ExportReadoutFrames = null;
  if (encoding && view.frame !== null) {
    frames =
      view.expectedFrames !== null && view.expectedFrames > 0
        ? { kind: "ofTotal", frame: view.frame, expectedFrames: view.expectedFrames }
        : { kind: "count", frame: view.frame };
  }

  return {
    status,
    percent: view.percentFraction,
    frames,
    speed: encoding ? view.speed : null,
  };
}

/**
 * The remaining time, in whole seconds, when the encode is at `position`. Null when the input
 * gives no estimate (`presentExportProgress`).
 *
 * The run clock passes the smoothed position at its tick (`exportProgressSmoothing`). That
 * position moves on between two ffmpeg reports, so the estimate falls about one second at each
 * tick, in step with the elapsed time. The rule stays the rule of ADR 025:
 * `(expectedFrames - frame) / fps`, rounded up, with `fps` the mean of ffmpeg. A null position
 * keeps the reported frame of the input.
 */
export function remainingSecondsAt(
  input: ExportProgressInput,
  position: number | null,
): number | null {
  const frame = position ?? input.frame;
  return presentExportProgress({ ...input, frame })?.remainingSeconds ?? null;
}

export type ExportReadoutDetailKey =
  | "export.progress.framesAndSpeed"
  | "export.progress.frames"
  | "export.progress.frameCountAndSpeed"
  | "export.progress.frameCount"
  | "export.status.speed";

/**
 * The catalog key of the second line of the readout. Each combination of the frame count and
 * the speed has one sentence of its own, so no display joins two translated pieces
 * (ADR 011). Null when neither is known.
 */
export function readoutDetailKey({
  frames,
  speed,
}: Pick<ExportReadoutView, "frames" | "speed">): ExportReadoutDetailKey | null {
  const hasSpeed = speed !== null;
  switch (frames?.kind) {
    case "ofTotal":
      return hasSpeed ? "export.progress.framesAndSpeed" : "export.progress.frames";
    case "count":
      return hasSpeed
        ? "export.progress.frameCountAndSpeed"
        : "export.progress.frameCount";
    default:
      return hasSpeed ? "export.status.speed" : null;
  }
}

export type ExportRunBarTone = "default" | "success" | "destructive" | "neutral";

export interface ExportRunBarView {
  /** 0 to 100, or null for the indeterminate bar. */
  value: number | null;
  tone: ExportRunBarTone;
  /** Whether the gradient moves along the fill. */
  flowing: boolean;
  /**
   * True in a result. The notice of the result is the accessible report there, so the bar is
   * hidden from assistive technology.
   */
  decorative: boolean;
}

export type ExportRunBarInput = ExportProgressInput;

/** The fill of a run that reached `frame` of `expectedFrames`, or null when either is unknown. */
function reachedFill({ frame, expectedFrames }: ExportProgressInput): number | null {
  if (frame === null || expectedFrames === null || expectedFrames <= 0) {
    return null;
  }
  return (frame / expectedFrames) * 100;
}

/**
 * Presents the bar at the top of the run panel. It stays from the run into its result, and
 * its tone gives the result: success when finished, destructive when failed, and neutral when
 * the user stopped the run.
 *
 * A live run (`isExportRunLive`) shows the bar of `presentExportProgress`. A finished run
 * shows a full bar. A failed or stopped run keeps the fill that it reached. Null when no fill
 * is known: in `idle`, and after a run that ended with no frame goal or no frame, because a
 * moving indeterminate bar does not suit a result.
 *
 * A `failed` that the store still tracks is not a result: a Stop failed, and the backend
 * still encodes. Its bar stays the bar of a run, in the default tone, and it keeps its fill
 * as the frames arrive. A red bar that keeps filling would report a failure that has not
 * happened.
 */
export function presentExportRunBar(input: ExportRunBarInput): ExportRunBarView | null {
  const progress = presentExportProgress(input);
  if (progress !== null) {
    return {
      value: progress.barValue,
      tone: "default",
      flowing: progress.phase !== "canceling",
      decorative: false,
    };
  }

  switch (input.status) {
    case "finished":
      return { value: 100, tone: "success", flowing: false, decorative: true };
    case "failed":
    case "canceled": {
      const value = reachedFill(input);
      if (value === null) {
        return null;
      }
      return {
        value,
        tone: input.status === "failed" ? "destructive" : "neutral",
        flowing: false,
        decorative: true,
      };
    }
    default:
      return null;
  }
}
