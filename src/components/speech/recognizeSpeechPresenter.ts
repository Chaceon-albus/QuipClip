/**
 * The texts of the Recognize Speech dialog (ADR 085, "Recognize Speech…", and ADR 091, "The
 * recognition of one video"): the catalog key of each reason that offers no Recognize, of each
 * language and engine, of each error code (ADR 011), and the view of the progress and of the
 * outcome. It also gives the item Recognize Speech… of the menu of a clip.
 *
 * An error code shares the message of the export or of the measurement of its audio when the code
 * means the same thing there. Each other code has a message under `speechRecognitionError`. A
 * recognition reads one whole video, so no message names the marked segments or an export preset.
 *
 * The module has no React, DOM or store dependency.
 */

import {
  formatRemaining,
  presentAudioCheck,
} from "@/components/export/exportProgressPresenter";
import {
  effectiveAudioStreamOf,
  type AudioStreamOverride,
} from "@/features/media/audioStream";
import type { MediaProbe } from "@/features/media/types";
import type {
  RecognitionErrorCode,
  RecognitionPreparing,
  RecognitionPreparingStep,
  RecognitionProgress,
} from "@/features/speech/recognition/types";
import type { SpeechEngine, SpeechLanguage } from "@/features/speech/types";
import type { RecognizeSpeechBlock } from "./recognizeSpeechAdmission";
import type {
  RecognizeSpeechOutcome,
  RecognizeSpeechPhase,
} from "./recognizeSpeechDialogController";

/** The item Recognize Speech… of the menu of a clip. */
export interface RecognizeSpeechMenuItemView {
  /** True when the platform recognizes speech (`isSpeechPlatform`). Else there is no item. */
  readonly shown: boolean;
  /** True while the item shows and the source has an effective audio stream (ADR 070). */
  readonly enabled: boolean;
}

/**
 * The item for a clip whose source has the import `media` and the audio stream override `override`.
 * `media` is undefined while the page does not hold the source. `recognizesSpeech` says whether the
 * platform recognizes speech (`isSpeechPlatform`).
 */
export function presentRecognizeSpeechMenuItem(
  recognizesSpeech: boolean,
  media: { readonly probe: Pick<MediaProbe, "audio" | "formatNames"> } | undefined,
  override: AudioStreamOverride | undefined,
): RecognizeSpeechMenuItemView {
  return {
    shown: recognizesSpeech,
    enabled:
      recognizesSpeech &&
      media !== undefined &&
      effectiveAudioStreamOf(media.probe, override) !== null,
  };
}

/**
 * The message of `reason`, which offers no Recognize. `macOS` is true on macOS (`isMacOS`), the one
 * platform with two engines.
 *
 * On Windows, Fun-ASR-Nano is the only engine, so `noEngine` means that its model is not available
 * (ADR 092). The message then names the model and the tab that downloads it. On macOS, the message
 * is the note of the Speech tab, and that tab says why each engine is not available.
 */
export function recognizeSpeechBlockKey(
  reason: RecognizeSpeechBlock,
  macOS: boolean,
): string {
  switch (reason) {
    case "notOnTimeline":
      return "speechRecognition.block.notOnTimeline";
    case "noLength":
      return "speechRecognition.block.noLength";
    // The texts of the Speech tab of Settings for the same states of the engine store.
    case "checkingEngines":
      return "settings.speech.loading";
    case "engineStateFailed":
      return "settings.speech.loadFailed";
    case "noEngine":
      return macOS ? "settings.speech.noEngine" : "speechRecognition.block.noModel";
  }
}

/**
 * The note of the download of the speech assets (`downloadNote` of the admission). The last
 * reported state of the engines can be old, so the note says what macOS does if the assets are
 * still missing.
 */
export const SPEECH_DOWNLOAD_NOTE_KEY = "speechRecognition.downloadNote";

/**
 * True for a reason that the Speech tab of Settings can explain or change, so the dialog offers a
 * button that opens it.
 */
export function blockOffersSpeechSettings(reason: RecognizeSpeechBlock): boolean {
  return reason === "noEngine" || reason === "engineStateFailed";
}

/** The name of each engine, as the Speech tab of Settings names it. */
export const SPEECH_ENGINE_NAME_KEYS: Readonly<Record<SpeechEngine, string>> = {
  appleSpeech: "settings.speech.engine.appleSpeech",
  funAsrNano: "settings.speech.engine.funAsrNano",
};

/** The name of each language of a recognition. */
export const SPEECH_LANGUAGE_NAME_KEYS: Readonly<Record<SpeechLanguage, string>> = {
  zh: "speechRecognition.languages.zh",
  en: "speechRecognition.languages.en",
  ja: "speechRecognition.languages.ja",
};

/** The message of each error code of a refused start and of a failed recognition (ADR 011). */
export const RECOGNITION_ERROR_KEYS: Readonly<Record<RecognitionErrorCode, string>> = {
  // The refusals of the start.
  unsupportedTarget: "speechRecognitionError.unsupportedTarget",
  invalidRequest: "speechRecognitionError.invalidRequest",
  busy: "speechRecognitionError.busy",
  superseded: "speechRecognitionError.superseded",
  closed: "speechRecognitionError.closed",
  // Also a failure of the run, when the worker reports that the engine cannot run or does not
  // support the language.
  engineUnavailable: "speechRecognitionError.engineUnavailable",
  // The failures of the preparation, which is the preparation of the export. The request of a
  // recognition has one source and one piece (ADR 091), so some of these codes tell of a fault of
  // the request. Their messages name the request, not the segments of the user.
  appDataUnavailable: "exportError.appDataUnavailable",
  ffmpegPairMissing: "exportError.ffmpegPairMissing",
  ffprobeSpawnFailed: "exportError.ffprobeSpawnFailed",
  ffprobeProcessFailed: "exportError.ffprobeProcessFailed",
  ffprobeParseFailed: "exportError.ffprobeParseFailed",
  ffprobeTimedOut: "exportError.ffprobeTimedOut",
  preparationTimedOut: "speechRecognitionError.preparationTimedOut",
  noSegments: "speechRecognitionError.noSegments",
  tooManySegments: "speechRecognitionError.tooManySegments",
  invalidSources: "speechRecognitionError.invalidSources",
  invalidSegmentCount: "speechRecognitionError.invalidSegmentCount",
  // The export text names the In and Out points. Rust also gives the code when it cannot compute
  // the times of the piece, or when the video size of the source rounds to 0 (a sample aspect
  // ratio of 1:1000, for example). So the message of the recognition names no single cause.
  invalidSegment: "speechRecognitionError.invalidSegment",
  sourcePathInvalid: "exportError.sourcePathInvalid",
  sourceNotFound: "exportError.sourceNotFound",
  sourceNotFile: "exportError.sourceNotFile",
  // The texts of the export name the marked segments.
  sourceRevisionMismatch: "speechRecognitionError.sourceRevisionMismatch",
  audioStreamChanged: "loudnessError.audioStreamChanged",
  sourceKindChanged: "loudnessError.sourceKindChanged",
  sourceFrameRateUnknown: "exportError.sourceFrameRateUnknown",
  sourceAudioRateUnknown: "exportError.sourceAudioRateUnknown",
  audioGapTooLong: "speechRecognitionError.audioGapTooLong",
  ffmpegSpawnFailed: "exportError.ffmpegSpawnFailed",
  ffmpegProcessFailed: "speechRecognitionError.ffmpegProcessFailed",
  commandExecutionFailed: "speechRecognitionError.commandExecutionFailed",
  workDirectoryUnavailable: "speechRecognitionError.workDirectoryUnavailable",
  graphFileUnsupported: "exportError.graphFileUnsupported",
  // The export text names the marked segments and offers an export of the video only.
  audioFormatChangeUnsupported: "speechRecognitionError.audioFormatChangeUnsupported",
  // The export text names the order of the segments. The limit is a count of inputs.
  piecesOutOfOrder: "speechRecognitionError.piecesOutOfOrder",
  tooManySources: "speechRecognitionError.tooManySources",
  // The failures of the run.
  noAudio: "speechRecognitionError.noAudio",
  workerStartFailed: "speechRecognitionError.workerStartFailed",
  workerFailed: "speechRecognitionError.workerFailed",
  modelLoadFailed: "speechRecognitionError.modelLoadFailed",
  audioFailed: "speechRecognitionError.audioFailed",
  // A message or a reply of the wrong shape.
  invalidResponse: "speechRecognitionError.invalidResponse",
};

/**
 * The note that a new recognition replaces the result of the video (ADR 091). Its count is the
 * number of the subtitles of that result, and it can be 0.
 */
export const RECOGNITION_REPLACE_NOTE_KEY = "speechRecognition.replaceNote";

/**
 * The line after `RECOGNITION_REPLACE_NOTE_KEY` when that result has changes that no file has (ADR
 * 095).
 */
export const RECOGNITION_REPLACE_CHANGES_NOTE_KEY =
  "speechRecognition.replaceChangesNote";

/** How far a job that runs is, from its last messages. */
export type RecognitionProgressMeasure =
  /** The job reports no progress, or its last step before it ended, or the total is not known. */
  | { readonly step: "starting"; readonly percent: null }
  /**
   * The job reads the source and copies its audio (ADR 112), or it reads the audio to find its gaps (ADR
   * 097). `percent` is a whole number.
   */
  | { readonly step: RecognitionPreparingStep; readonly percent: number }
  /** The job recognizes. `done` and `total` are seconds of the audio, with `done` in the total. */
  | {
      readonly step: "recognizing";
      readonly percent: number;
      readonly done: number;
      readonly total: number;
    };

/** The highest percent of a recognition that runs. Only its end completes it, as for an export. */
const LAST_RUNNING_PERCENT = 99;

/** The step of a recognition that runs or ends, for a display outside the dialog. */
export interface RecognitionStep {
  readonly step: RecognitionProgressMeasure["step"] | "canceling";
  /** A whole percent from 0 to 99, which rounds down, or null for a step with no percent. */
  readonly percent: number | null;
}

/** The step of the recognition in the phase `phase`, or null when none runs (ADR 110). */
export function recognitionStepOf(phase: RecognizeSpeechPhase): RecognitionStep | null {
  switch (phase.kind) {
    case "idle":
    case "ended":
      return null;
    case "canceling":
      return { step: "canceling", percent: null };
    case "running": {
      const { step, percent } = measureRecognitionProgress(phase);
      return {
        step,
        percent:
          percent === null ? null : Math.min(Math.floor(percent), LAST_RUNNING_PERCENT),
      };
    }
  }
}

/** The line under the bar for each step of the preparation. */
const PREPARING_STEP_KEYS: Readonly<Record<RecognitionPreparingStep, string>> = {
  readingAudio: "speechRecognition.readingAudio",
  checkingAudio: "speechRecognition.checkingAudio",
};

/** What the dialog shows for the progress of a job that runs. */
export interface RecognitionProgressView {
  /** 0 to 100, or null while the job reports no progress and while the total is not known. */
  readonly percent: number | null;
  /** The catalog key of the line under the bar, and its values. */
  readonly key: string;
  readonly values: Readonly<Record<string, string>>;
}

/**
 * `done` in percent of `total`, both in seconds. The length of the audio is a fraction, such as
 * 1563200/48000 s, so the seconds of a message are rounded. A percent that differs from a whole one
 * only by that rounding is the whole one, because each display rounds down.
 */
function percentOf(done: number, total: number): number {
  const percent = (done * 100) / total;
  const whole = Math.round(percent);
  return Math.abs(percent - whole) < 1e-12 ? whole : percent;
}

/** `seconds` of a message of the preparation, which are whole microseconds in Rust, in microseconds. */
function microsecondsOf(seconds: number): number {
  return Math.round(seconds * 1_000_000);
}

/**
 * The measure of a job that runs, from the last progress of its preparation and of its recognition. The
 * seconds done are clamped to 0 and to the total, so no display passes the end. Before the first progress
 * of the recognition, the measure is the step of the preparation while it reads.
 */
export function measureRecognitionProgress({
  preparing,
  progress,
}: {
  readonly preparing: RecognitionPreparing | null;
  readonly progress: RecognitionProgress | null;
}): RecognitionProgressMeasure {
  const read =
    progress === null && preparing !== null
      ? presentAudioCheck(
          microsecondsOf(preparing.doneSeconds),
          microsecondsOf(preparing.totalSeconds),
        )
      : null;
  if (preparing !== null && read !== null) {
    return { step: preparing.step, percent: read.barValue };
  }
  if (
    progress === null ||
    !Number.isFinite(progress.totalSeconds) ||
    progress.totalSeconds <= 0
  ) {
    return { step: "starting", percent: null };
  }
  const total = progress.totalSeconds;
  const done = Number.isFinite(progress.doneSeconds)
    ? Math.min(Math.max(progress.doneSeconds, 0), total)
    : 0;
  return { step: "recognizing", percent: percentOf(done, total), done, total };
}

/**
 * The view of a job that runs (`measureRecognitionProgress`). While the job reads or checks the audio, the
 * bar has the whole percent of the line, which the number format of `locale` writes. Without such a step,
 * and when it ended, the bar has no value until the first progress of the recognition.
 */
export function presentRecognitionProgress(
  job: Parameters<typeof measureRecognitionProgress>[0],
  locale: string,
): RecognitionProgressView {
  const measure = measureRecognitionProgress(job);
  switch (measure.step) {
    case "starting":
      return { percent: null, key: "speechRecognition.starting", values: {} };
    case "readingAudio":
    case "checkingAudio": {
      const percent = new Intl.NumberFormat(locale, {
        style: "percent",
        maximumFractionDigits: 0,
      }).format(measure.percent / 100);
      return {
        percent: measure.percent,
        key: PREPARING_STEP_KEYS[measure.step],
        values: { percent },
      };
    }
    case "recognizing":
      return {
        percent: measure.percent,
        key: "speechRecognition.progress",
        values: {
          done: formatRemaining(measure.done),
          total: formatRemaining(measure.total),
        },
      };
  }
}

/** The buttons of the footer of the dialog (ADR 110). */
export type RecognizeSpeechFooter =
  /** Cancel and Run in Background, while a job runs. */
  | "run"
  /** Save Subtitles… and Done, after a recognition that finished. */
  | "finished"
  /** Close and Recognize, which is enabled when the dialog can start a recognition. */
  | "setup";

/** The footer of the dialog in the phase `phase`. */
export function footerOfPhase(phase: RecognizeSpeechPhase): RecognizeSpeechFooter {
  if (phase.kind === "running") {
    return "run";
  }
  return phase.kind === "ended" && phase.outcome.kind === "finished"
    ? "finished"
    : "setup";
}

/** What the dialog shows for the outcome of the last recognition. */
export type RecognizeSpeechOutcomeView =
  | {
      readonly kind: "finished";
      readonly key: string;
      readonly values: Readonly<Record<string, number>>;
    }
  | { readonly kind: "discarded"; readonly key: string }
  | {
      readonly kind: "failed";
      /** The lead line, and the message of the code under it (`failedOutcomeMessage`). */
      readonly titleKey: string;
      readonly messageKey: string;
      /** The names of the engine and of the language of the job, which Recognize fixed. */
      readonly nameKeys: { readonly engine: string; readonly language: string };
      /** The diagnostic text, shown unchanged (ADR 011), or null. */
      readonly detail: string | null;
      /**
       * True after `modelLoadFailed`: the dialog says that the user can remove the model in
       * Settings and download it again, and it offers the button that opens the Speech tab.
       */
      readonly modelHint: boolean;
    };

/** The view of `outcome`. */
export function presentRecognizeSpeechOutcome(
  outcome: RecognizeSpeechOutcome,
): RecognizeSpeechOutcomeView {
  switch (outcome.kind) {
    case "finished":
      // Also for zero cues: the count then takes the plural form.
      return {
        kind: "finished",
        key: "speechRecognition.finished",
        values: { count: outcome.cueCount },
      };
    case "discarded":
      return {
        kind: "discarded",
        key:
          outcome.cause === "removal"
            ? "speechRecognition.discarded"
            : "speechRecognition.discardedForChanges",
      };
    case "failed":
      return {
        kind: "failed",
        titleKey: "speechRecognition.failed",
        messageKey: RECOGNITION_ERROR_KEYS[outcome.code],
        nameKeys: {
          engine: SPEECH_ENGINE_NAME_KEYS[outcome.engine],
          language: SPEECH_LANGUAGE_NAME_KEYS[outcome.language],
        },
        detail: outcome.detail,
        modelHint: outcome.code === "modelLoadFailed",
      };
  }
}

/** A function that gives the text of a catalog key, with its values. */
export type TranslateText = (
  key: string,
  values?: Readonly<Record<string, string | number>>,
) => string;

// The marks that stand for the names in the message until the names go in.
const NAME_MARK = "\uE000";
const NAME_MARKS = /\uE000(engine|language)\uE000/g;
const HAN = /\p{Script=Han}/u;
const LATIN_OR_DIGIT = /[A-Za-z0-9]/;

/** True when a space goes between the character `left` and the character `right`. */
function spaceBetween(left: string, right: string): boolean {
  return (
    (HAN.test(left) && LATIN_OR_DIGIT.test(right)) ||
    (LATIN_OR_DIGIT.test(left) && HAN.test(right))
  );
}

/**
 * The message of the failed outcome `view` in the language of `translate`. A message that names
 * the engine or the language of the job (`{{engine}}`, `{{language}}`) gets their names in that
 * language (`nameKeys`).
 *
 * A name gets a space at each side where a Han character meets a Latin letter or a digit, as the
 * Chinese catalog writes them elsewhere. So one Chinese text fits each name: "macOS 语音识别"
 * starts with a Latin letter and ends with a Han character, and "Fun-ASR-Nano" starts and ends
 * with Latin letters. The Chinese texts therefore have no space around a name.
 */
export function failedOutcomeMessage(
  view: Pick<
    Extract<RecognizeSpeechOutcomeView, { kind: "failed" }>,
    "messageKey" | "nameKeys"
  >,
  translate: TranslateText,
): string {
  const names = {
    engine: translate(view.nameKeys.engine),
    language: translate(view.nameKeys.language),
  };
  const text = translate(view.messageKey, {
    engine: `${NAME_MARK}engine${NAME_MARK}`,
    language: `${NAME_MARK}language${NAME_MARK}`,
  });
  return text.replace(
    NAME_MARKS,
    (mark: string, which: "engine" | "language", offset: number) => {
      const name = names[which];
      const before = spaceBetween(text.charAt(offset - 1), name.charAt(0)) ? " " : "";
      const after = spaceBetween(
        name.charAt(name.length - 1),
        text.charAt(offset + mark.length),
      )
        ? " "
        : "";
      return `${before}${name}${after}`;
    },
  );
}
