/**
 * The wire types of the recognition of speech (ADR 085, "The commands").
 *
 * The main window asks Rust for the subtitles of one whole video (ADR 091). The request has the
 * form of an export with one piece. `start_speech_recognition` answers with the id of the job,
 * and the job sends its progress and its end through a Tauri channel. Rust writes them in
 * `src-tauri/src/speech/recognition/job.rs` and
 * `src-tauri/src/commands/speech_recognition.rs`.
 */

import type {
  BackendExportErrorCode,
  ExportPiece,
  ExportSource,
} from "@/features/export/types";
import type { LoudnessScope } from "@/features/loudness/types";
import type { Preset } from "@/features/settings/types";
import type { SpeechEngine, SpeechLanguage } from "../types";

/**
 * The streams of a recognition (`recognitionStreamsOf`): `videoAndAudio`, also for a video with no
 * audio, or `audioOnly` for audio sources (ADR 109).
 */
export type RecognitionStreams = "videoAndAudio" | "audioOnly";

/**
 * The fields of an export request that decide its audio: the scope of the measurement of loudness
 * (ADR 061), with the streams of a recognition. A recognition has the scope of one whole video
 * (`videoRecognitionScope`), and the edited video of Save Subtitles has the scope of the whole
 * export (`editedVideoScopeOf`). The page does not send `effectiveAudio`.
 */
export type RecognitionScope = Omit<LoudnessScope, "streams"> & {
  readonly streams: RecognitionStreams;
};

/**
 * What a start of a recognition reads: the scope, and `localOnly` for a recognition that must
 * download nothing, as one that an MCP client starts (ADR 121).
 */
export type RecognitionStartScope = RecognitionScope & {
  readonly localOnly?: boolean;
};

/** The request of `start_speech_recognition`, as Rust decodes it. Rust refuses another key. */
export interface RecognitionRequest {
  readonly sources: readonly ExportSource[];
  readonly pieces: readonly ExportPiece[];
  readonly segmentCount: number;
  readonly preset: Preset;
  /** Rust refuses other streams than those that it finds for the sources. */
  readonly streams: RecognitionStreams;
  readonly engine: SpeechEngine;
  readonly language: SpeechLanguage;
  /** Microseconds since the Unix epoch, rising with each request of the page (ADR 056). */
  readonly sequence: number;
  /**
   * True when the job must download nothing. It then fails with `engineUnavailable` when macOS must
   * install the assets of the language. Absent in each other request.
   */
  readonly localOnly?: true;
}

/** The answer of `start_speech_recognition`. */
export interface RecognitionStarted {
  readonly jobId: number;
}

/**
 * The names of the refusals of `start_speech_recognition` and `cancel_speech_recognition`: the
 * Rust `RecognitionErrorCode`, in its order. `types.test.ts` reads the Rust enum.
 */
export const RECOGNITION_START_ERROR_CODES = [
  "unsupportedTarget",
  "invalidRequest",
  "busy",
  "superseded",
  "closed",
  "engineUnavailable",
] as const;

export type RecognitionStartErrorCode = (typeof RECOGNITION_START_ERROR_CODES)[number];

/**
 * The names of the failures of the run of a recognition: the Rust `RunCode`, in its order.
 * `types.test.ts` reads the Rust enum.
 */
export const RECOGNITION_RUN_ERROR_CODES = [
  "noAudio",
  "engineUnavailable",
  "workerStartFailed",
  "workerFailed",
  "modelLoadFailed",
  "audioFailed",
] as const;

export type RecognitionRunErrorCode = (typeof RECOGNITION_RUN_ERROR_CODES)[number];

/**
 * The codes of the export preparation that the end of a recognition can carry: the Rust
 * `PREPARATION_END_CODES` of `speech/recognition/job.rs`, in its order. `types.test.ts` reads the
 * Rust list. Each has the meaning that it has for an export. A plan that the starts of the pieces
 * cannot represent gives `invalidSegment`.
 */
export const RECOGNITION_PREPARATION_ERROR_CODES = [
  "appDataUnavailable",
  "ffmpegPairMissing",
  "ffprobeSpawnFailed",
  "ffprobeProcessFailed",
  "ffprobeParseFailed",
  "ffprobeTimedOut",
  "preparationTimedOut",
  "noSegments",
  "tooManySegments",
  "invalidSources",
  "invalidSegmentCount",
  "invalidSegment",
  "sourcePathInvalid",
  "sourceNotFound",
  "sourceNotFile",
  "sourceRevisionMismatch",
  "audioStreamChanged",
  "sourceKindChanged",
  "sourceFrameRateUnknown",
  "sourceAudioRateUnknown",
  "audioGapTooLong",
  "ffmpegSpawnFailed",
  "ffmpegProcessFailed",
  "commandExecutionFailed",
  "workDirectoryUnavailable",
  "graphFileUnsupported",
  "audioFormatChangeUnsupported",
  "piecesOutOfOrder",
  "tooManySources",
] as const satisfies readonly BackendExportErrorCode[];

/**
 * The codes of a failed recognition, the one list of the parser of the end and of
 * `RecognitionEndErrorCode`: the codes of the preparation, and the codes of the run.
 */
export const RECOGNITION_END_ERROR_CODES = [
  ...RECOGNITION_PREPARATION_ERROR_CODES,
  ...RECOGNITION_RUN_ERROR_CODES,
] as const;

/** The code of a failed recognition. */
export type RecognitionEndErrorCode = (typeof RECOGNITION_END_ERROR_CODES)[number];

/**
 * Every error name that the page can show for a recognition: the names of Rust, and
 * `invalidResponse` for a reply or a message of the wrong shape, and `commandExecutionFailed`
 * for a command that did not reach Rust.
 */
export type RecognitionErrorCode =
  | RecognitionStartErrorCode
  | RecognitionEndErrorCode
  | "invalidResponse"
  | "commandExecutionFailed";

/** A refused command, or a recognition that failed. */
export class RecognitionError extends Error {
  readonly code: RecognitionErrorCode;
  /** Untranslated diagnostic text, such as the end of the error output of the worker. */
  readonly detail: string | null;

  constructor(code: RecognitionErrorCode, detail: string | null = null) {
    super(detail === null ? code : `${code}: ${detail}`);
    this.name = "RecognitionError";
    this.code = code;
    this.detail = detail;
    Object.setPrototypeOf(this, new.target.prototype);
  }
}

/**
 * The steps that a preparation reports, in their order: the Rust `PreparingStep`. `readingAudio` is the
 * one read of the source, which copies its audio (ADR 112). `checkingAudio` finds the gaps of the audio
 * (ADR 097). Each one can be missing.
 */
export const RECOGNITION_PREPARING_STEPS = ["readingAudio", "checkingAudio"] as const;

export type RecognitionPreparingStep = (typeof RECOGNITION_PREPARING_STEPS)[number];

/**
 * A message of the preparation: how much of the audio its step read (ADR 097, ADR 112). Rust sends it
 * only when the steps take long, before the first progress message, and at most 4 each second and a last
 * one.
 */
export interface RecognitionPreparing {
  readonly step: RecognitionPreparingStep;
  /** The seconds of the audio that the step read, from 0 to `totalSeconds`. */
  readonly doneSeconds: number;
  /** The seconds of the audio that the step reads, above 0. */
  readonly totalSeconds: number;
}

/** A progress message. Rust sends at most 4 each second. */
export interface RecognitionProgress {
  /** The seconds of the audio that the worker finished, from 0 to `totalSeconds`. */
  readonly doneSeconds: number;
  /** The seconds of the audio of the request: its expected length. */
  readonly totalSeconds: number;
}

/** One cue, with its times from the first sample of the audio of the request. */
export interface RecognitionCue {
  /** The start, in whole milliseconds. */
  readonly startMs: number;
  /** The end, in whole milliseconds, after the start. */
  readonly endMs: number;
  /** The text, not empty. */
  readonly text: string;
}

/** What a finished recognition gives. */
export interface RecognitionResult {
  /** The cues, in the order of their starts. */
  readonly cues: readonly RecognitionCue[];
  /**
   * The start of each piece of the request in the audio of the request, in seconds, in the order
   * of the pieces of the request.
   */
  readonly starts: readonly number[];
  /** The length of the audio that the job read, in seconds. */
  readonly lengthSeconds: number;
}

/** The last message of a recognition. */
export type RecognitionEnd =
  | ({ readonly status: "finished" } & RecognitionResult)
  | { readonly status: "canceled" }
  | {
      readonly status: "failed";
      readonly code: RecognitionEndErrorCode | "invalidResponse";
      readonly detail: string | null;
    };
