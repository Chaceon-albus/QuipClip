/**
 * The recognition of the speech of one clip for an MCP client.
 *
 * It is the recognition of the Recognize Speech dialog, which starts behind the editor (`startBehind`).
 * So the status bar shows it, the user can cancel it there, and the result store takes its result with the
 * rules of ADR 095 and ADR 110. It reads the whole file of the clip with the effective audio stream (ADR
 * 091), the engine of Settings and the last language of the user.
 *
 * - The dialog reads the state of the engines at its open. This start reads it first, and needs an answer.
 *   An old state could call speech assets installed that macOS would then download.
 * - The project must be the one of the request until the start. After it, the recognition has its own
 *   guards: an edit of the segments does not stop it, and a removal of the results does.
 */

import { recognizeSpeechDialog } from "@/components/speech/recognizeSpeechDialogPage";
import type {
  RecognizeSpeechDialog,
  RecognizeSpeechPhase,
  RecognizeSpeechRefusal,
  RecognizeSpeechRest,
  RecognizeSpeechTarget,
} from "@/components/speech/recognizeSpeechDialogController";
import { measureRecognitionProgress } from "@/components/speech/recognizeSpeechPresenter";
import type { WorkflowTask } from "@/features/mcpProject/workflow";
import { audioOverrideStore } from "@/features/media/audioOverrideStore";
import { effectiveAudioStreamOf } from "@/features/media/audioStream";
import { mediaStore } from "@/features/media/store";
import { speechEngineStore } from "@/features/speech/store";
import { timelineStore } from "@/features/timeline/store";
import { isSpeechPlatform } from "@/lib/platform";
import { isMcpActionBlocked } from "./mcpActionsPage";

/** The file of a clip, and whether it has an audio stream to recognize. */
export interface McpTranscriptionClip {
  readonly target: RecognizeSpeechTarget;
  readonly hasAudio: boolean;
}

export interface McpTranscriptionDependencies {
  readonly isSupported: () => boolean;
  /** True while the user or another task of the page holds the editor. */
  readonly isBusy: () => boolean;
  /** The file of the clip `clipId` now, or null with no such clip. */
  readonly readClip: (clipId: string) => McpTranscriptionClip | null;
  /** Reads the state of the engines with refresh. Resolves with false when the read failed. */
  readonly refreshEngines: () => Promise<boolean>;
  readonly dialog: Pick<RecognizeSpeechDialog, "store" | "startBehind">;
}

/** Recognizes the file of a clip. Resolves with null after a success, or with the code of the failure. */
export type McpTranscription = (
  clipId: string,
  task: WorkflowTask,
) => Promise<string | null>;

/** The code of each refusal of the start. */
const REFUSAL_CODES: Readonly<Record<RecognizeSpeechRefusal, string>> = {
  unsupportedTarget: "unsupportedTarget",
  busy: "busy",
  notOnTimeline: "clipNotFound",
  noLength: "unknownLength",
  checkingEngines: "speechEngineCheckFailed",
  engineStateFailed: "speechEngineCheckFailed",
  noEngine: "speechModelMissing",
  needsDownload: "speechAssetsMissing",
  unexportedChanges: "unsavedSubtitleChanges",
};

/** The part of the progress that each of the two steps of the preparation has. */
const PREPARING_SHARE = 0.05;

/** Only the end completes a recognition. */
const LAST_RUNNING_FRACTION = 0.99;

/** The progress of the job in `phase`, or null while it reports none. */
function fractionOf(
  phase: Extract<RecognizeSpeechPhase, { kind: "running" }>,
): number | null {
  const measure = measureRecognitionProgress(phase);
  switch (measure.step) {
    case "starting":
      return null;
    case "readingAudio":
      return (PREPARING_SHARE * measure.percent) / 100;
    case "checkingAudio":
      return PREPARING_SHARE * (1 + measure.percent / 100);
    case "recognizing":
      return Math.min(
        2 * PREPARING_SHARE + ((1 - 2 * PREPARING_SHARE) * measure.percent) / 100,
        LAST_RUNNING_FRACTION,
      );
  }
}

/** The code of the end `rest`, or null when the page stored the result. */
function failureOf(rest: RecognizeSpeechRest): string | null {
  if (rest.kind === "idle") {
    return "canceled";
  }
  const { outcome } = rest;
  switch (outcome.kind) {
    case "finished":
      return null;
    case "discarded":
      return outcome.cause === "removal" ? "projectChanged" : "subtitlesChanged";
    case "failed":
      // The detail can name a path, so it stays in the editor.
      return outcome.code;
  }
}

/** Waits for `work`, or resolves with null when `signal` aborts first. */
function untilAborted<T>(work: Promise<T>, signal: AbortSignal): Promise<T | null> {
  return new Promise((resolve, reject) => {
    const abort = () => {
      resolve(null);
    };
    signal.addEventListener("abort", abort, { once: true });
    void work.then(resolve, reject).finally(() => {
      signal.removeEventListener("abort", abort);
    });
  });
}

/** Creates the recognition over `dependencies`. */
export function createMcpTranscription({
  isSupported,
  isBusy,
  readClip,
  refreshEngines,
  dialog,
}: McpTranscriptionDependencies): McpTranscription {
  /** Why the task cannot start now, or null. */
  const obstacleOf = (task: WorkflowTask): string | null => {
    if (task.signal.aborted) {
      return "canceled";
    }
    if (!task.current()) {
      return "staleProject";
    }
    return isBusy() ? "busy" : null;
  };

  return async (clipId, task) => {
    const early = obstacleOf(task);
    if (early !== null) {
      return early;
    }
    const clip = readClip(clipId);
    if (clip === null) {
      return "clipNotFound";
    }
    if (!clip.hasAudio) {
      return "noAudio";
    }
    if (!isSupported()) {
      return "unsupportedTarget";
    }
    const isFresh = await untilAborted(refreshEngines(), task.signal);
    // The read can take seconds, and the user can work during it.
    const late = obstacleOf(task);
    if (late !== null) {
      return late;
    }
    if (isFresh !== true) {
      return "speechEngineCheckFailed";
    }

    const run = dialog.startBehind(clip.target);
    if (run.kind === "refused") {
      return REFUSAL_CODES[run.reason];
    }
    let last = 0;
    const unsubscribe = dialog.store.subscribe(({ phase }) => {
      if (phase.kind !== "running" || phase.job !== run.job) {
        return;
      }
      const fraction = fractionOf(phase);
      if (fraction !== null && fraction > last) {
        last = fraction;
        task.progress(fraction);
      }
    });
    // Both can ask for the cancel. The second one does nothing.
    task.signal.addEventListener("abort", run.cancel, { once: true });
    task.onCancel(run.cancel);
    try {
      return failureOf(await run.ended);
    } finally {
      unsubscribe();
      task.signal.removeEventListener("abort", run.cancel);
    }
  };
}

/** The file of the clip `clipId` in the stores of the page now, or null. */
function readTranscriptionClip(clipId: string): McpTranscriptionClip | null {
  const clip = timelineStore.getState().clips.find(({ id }) => id === clipId);
  const media =
    clip === undefined ? undefined : mediaStore.getState().sources[clip.sourceId];
  if (clip === undefined || media === undefined) {
    return null;
  }
  const { sourceId } = clip;
  const override = audioOverrideStore.getState().overrides[sourceId];
  return {
    target: { sourceId, clipId, name: media.fileName },
    hasAudio: effectiveAudioStreamOf(media.probe, override) !== null,
  };
}

/** Recognizes the speech of the clip `clipId` of the page (`createMcpTranscription`). */
export const runMcpTranscription: McpTranscription = createMcpTranscription({
  isSupported: isSpeechPlatform,
  isBusy: isMcpActionBlocked,
  readClip: readTranscriptionClip,
  refreshEngines: () =>
    speechEngineStore
      .getState()
      .refresh()
      .then(
        (status) => status !== null,
        () => false,
      ),
  dialog: recognizeSpeechDialog,
});
