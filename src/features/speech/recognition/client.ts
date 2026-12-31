/**
 * The page side of the recognition of speech (ADR 085): `start_speech_recognition` and its
 * channel, and `cancel_speech_recognition`.
 *
 * The client follows the client of the measurement of loudness (ADR 061). The progress and the
 * end of a recognition can arrive before the start command returns the id of the job, so the job
 * holds a cancel until it knows the id.
 */

import { Channel } from "@tauri-apps/api/core";
import { BACKEND_COMMANDS, invokeCommand, type InvokeFn } from "@/lib/ipc";
import type { SpeechEngine, SpeechLanguage } from "../types";
import {
  parseRecognitionMessage,
  parseRecognitionStarted,
  toRecognitionError,
} from "./protocol";
import { buildRecognitionRequest } from "./request";
import {
  RecognitionError,
  type RecognitionEnd,
  type RecognitionPreparing,
  type RecognitionProgress,
  type RecognitionStarted,
  type RecognitionStartScope,
} from "./types";

/**
 * Receives the output of one recognition. The client calls the handlers only from the channel,
 * from the reply of the start command, or from a timer, never during `startSpeechRecognition` or
 * `cancel`, so a caller can attach the job before its first call.
 */
export interface RecognitionHandlers {
  /** The progress of the check of the audio, before the first `onProgress` (ADR 097). */
  readonly onPreparing: (preparing: RecognitionPreparing) => void;
  readonly onProgress: (progress: RecognitionProgress) => void;
  /**
   * The last call. A message of the wrong shape ends the job as failed with `invalidResponse`,
   * when Rust ends the job or after `INVALID_END_WAIT_MS`.
   */
  readonly onEnd: (end: RecognitionEnd) => void;
}

/** One recognition, from its request to its end. */
export interface RecognitionJob {
  /** Resolves when Rust accepted the request, and rejects with a RecognitionError. */
  readonly started: Promise<RecognitionStarted>;
  /**
   * Asks Rust to cancel the job. The handlers still get one end message, unless the start failed
   * (see `startSpeechRecognition`). When each message and the start reply have the right shape,
   * that end is `canceled` when the cancel came before the last read of the cancel flag in Rust,
   * and it can be `finished` or `failed` when the cancel came after that read. After a message or
   * a start reply of the wrong shape, the end is `failed` with `invalidResponse`, also when the
   * cancel came first. The cancel goes to Rust only while the job knows its id and no end message
   * of Rust came. The caller ignores the end of a job that it canceled.
   */
  readonly cancel: () => void;
}

/** The narrow surface of a Tauri channel that the client needs. */
export interface RecognitionChannel {
  onmessage: (message: unknown) => void;
}

export interface RecognitionClientOptions {
  readonly invoke?: InvokeFn;
  readonly createChannel?: () => RecognitionChannel;
  /** The clock of the request numbers, in milliseconds since the Unix epoch. */
  readonly now?: () => number;
  /** Reports a cancel that failed. */
  readonly onBackgroundError?: (error: unknown) => void;
  /**
   * How long the job waits for the end message of Rust after a message of the wrong shape, in
   * milliseconds. Defaults to `INVALID_END_WAIT_MS`.
   */
  readonly invalidEndWaitMs?: number;
}

/**
 * How long a job waits for the end message of Rust after a message or a start reply of the wrong
 * shape. Rust frees the slot before it sends its end, so a job that reports its end when that
 * message comes lets the next start find the slot free. When the end message does not come in
 * this time, or has the wrong shape too, the job ends after the wait. Rust can then still hold
 * the slot, and a start in that time gets `busy`. When the id of the job comes after the wait,
 * the job sends the cancel then, unless an end message of Rust came first.
 */
export const INVALID_END_WAIT_MS = 3000;

let lastSequence = 0;

/**
 * The next request number: microseconds since the Unix epoch, or one more than the last number
 * when that is higher, so it always rises (ADR 085, as ADR 056).
 */
export function nextRecognitionSequence(now: () => number = Date.now): number {
  const next = Math.max(Math.floor(now() * 1000), lastSequence + 1);
  lastSequence = next;
  return next;
}

function defaultChannel(): RecognitionChannel {
  return new Channel<unknown>();
}

const INVALID_END: RecognitionEnd = {
  status: "failed",
  code: "invalidResponse",
  detail: null,
};

/**
 * Requests the recognition of `scope` with `engine` in `language`, and returns the job at once.
 * The handlers get the progress in order, and then the end exactly once, unless the start command
 * fails. The end of a finished recognition has one start for each piece of `scope`.
 *
 * An end message that comes before the reply of the start command waits for that reply, so the
 * handlers never get an end that the reply then contradicts. After the first end message of
 * Rust, the job ignores each later message of the channel, a progress message included.
 *
 * A start command that fails rejects `started`, and the handlers get no call after that: Rust
 * refused the start and holds no job, so no end message comes, or the page cannot know the job.
 * An end message that waits for the reply is dropped. A start reply of the wrong shape rejects
 * `started` with `invalidResponse`, and the job then ends as a job with a message of the wrong
 * shape ends: it sends the cancel when it knows the id, gives no more progress, and ends as
 * failed with `invalidResponse` when Rust ends it or after `INVALID_END_WAIT_MS`. An end message
 * that came before such a reply ends the job at once, with `invalidResponse` and not with its own
 * status.
 */
export function startSpeechRecognition(
  scope: RecognitionStartScope,
  engine: SpeechEngine,
  language: SpeechLanguage,
  handlers: RecognitionHandlers,
  options: RecognitionClientOptions = {},
): RecognitionJob {
  const invoke = options.invoke;
  const createChannel = options.createChannel ?? defaultChannel;
  const reportBackground =
    options.onBackgroundError ??
    ((error: unknown) => {
      console.warn("speech: a cancel of a recognition failed", error);
    });
  const pieces = scope.pieces.length;
  // The handlers got their last call.
  let ended = false;
  // Rust sent the end message, so the job holds no slot to cancel.
  let rustEnded = false;
  let cancelRequested = false;
  let cancelSent = false;
  let jobId: number | null = null;

  // An end message of Rust stops the cancel: Rust freed the slot of the job before it sent that
  // end, so no job is left to cancel.
  const sendCancel = (): void => {
    if (cancelSent || rustEnded || jobId === null) {
      return;
    }
    cancelSent = true;
    cancelSpeechRecognition(jobId, { invoke }).catch(reportBackground);
  };

  // A message had the wrong shape: the job ends as `invalidResponse` when Rust ends it.
  let invalid = false;
  let invalidTimer: ReturnType<typeof setTimeout> | null = null;
  const end = (message: RecognitionEnd): void => {
    if (ended) {
      return;
    }
    ended = true;
    if (invalidTimer !== null) {
      clearTimeout(invalidTimer);
    }
    handlers.onEnd(message);
  };
  // The page can no longer trust the job, so it stops it, also when the id comes later, and ends
  // it when Rust ends it or after the wait.
  const markInvalid = (): void => {
    if (invalid || ended) {
      return;
    }
    invalid = true;
    cancelRequested = true;
    sendCancel();
    invalidTimer = setTimeout(() => {
      end(INVALID_END);
    }, options.invalidEndWaitMs ?? INVALID_END_WAIT_MS);
  };

  // The reply of the start command was checked: a valid reply or one of the wrong shape.
  let replied = false;
  // The end message of Rust that came before the reply of the start command.
  let heldEnd: RecognitionEnd | null = null;

  const channel = createChannel();
  channel.onmessage = (raw) => {
    // The first end message of Rust holds, also while it waits for the start reply: no later
    // message replaces it or comes before it.
    if (ended || rustEnded) {
      return;
    }
    const message = parseRecognitionMessage(raw, pieces);
    switch (message.kind) {
      case "preparing":
        if (!invalid) {
          handlers.onPreparing(message.preparing);
        }
        return;
      case "progress":
        if (!invalid) {
          handlers.onProgress(message.progress);
        }
        return;
      case "end":
        rustEnded = true;
        if (!replied) {
          heldEnd = message.end;
          return;
        }
        // After a message of the wrong shape, the end is `invalidResponse`, also after a
        // cancel.
        end(invalid ? INVALID_END : message.end);
        return;
      case "invalid":
        markInvalid();
        return;
    }
  };

  const request = buildRecognitionRequest(
    scope,
    engine,
    language,
    nextRecognitionSequence(options.now),
  );
  const started = invokeCommand<unknown>(
    BACKEND_COMMANDS.START_SPEECH_RECOGNITION,
    { request, channel },
    invoke,
  ).then(
    (reply) => {
      replied = true;
      const parsed = parseRecognitionStarted(reply);
      if (parsed === null) {
        // Rust can still hold the slot of a job that it started, so the job gets the cancel when
        // the reply holds a usable id. When an end message of Rust came first, Rust freed the
        // slot, and no cancel goes.
        const id = (reply as { jobId?: unknown } | null)?.jobId;
        if (typeof id === "number" && Number.isSafeInteger(id) && id > 0) {
          jobId = id;
        }
        markInvalid();
      } else {
        jobId = parsed.jobId;
      }
      // A cancel that the caller or a message of the wrong shape asked for before the id came,
      // also when the job already ended after its wait.
      if (cancelRequested) {
        sendCancel();
      }
      // The end that waited for the reply: as `invalidResponse` when a reply or a message had
      // the wrong shape. No cancel goes for it: the job had no id before the reply, and Rust
      // freed the slot before it sent that end.
      if (heldEnd !== null) {
        const held = heldEnd;
        heldEnd = null;
        end(invalid ? INVALID_END : held);
      }
      if (parsed === null) {
        throw new RecognitionError("invalidResponse");
      }
      return parsed;
    },
    (error: unknown) => {
      // The job is over for the page: no handler call comes after the rejection.
      replied = true;
      heldEnd = null;
      ended = true;
      if (invalidTimer !== null) {
        clearTimeout(invalidTimer);
      }
      throw toRecognitionError(error);
    },
  );

  return {
    started,
    cancel: () => {
      if (cancelRequested) {
        return;
      }
      cancelRequested = true;
      sendCancel();
    },
  };
}

/**
 * Cancels the recognition `jobId`. Rust ignores an id that it does not know, and refuses each
 * request on a target that is not macOS and not Windows with `unsupportedTarget`. Rust answers
 * `null`, and another answer rejects with `invalidResponse`.
 */
export async function cancelSpeechRecognition(
  jobId: number,
  options: { readonly invoke?: InvokeFn } = {},
): Promise<void> {
  let reply: unknown;
  try {
    reply = await invokeCommand<unknown>(
      BACKEND_COMMANDS.CANCEL_SPEECH_RECOGNITION,
      { jobId },
      options.invoke,
    );
  } catch (error) {
    throw toRecognitionError(error);
  }
  if (reply !== null) {
    throw new RecognitionError("invalidResponse");
  }
}
