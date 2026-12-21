/**
 * The page side of the commands of the speech model (ADR 085, "The model download"):
 * `speech_model_offer`, `start_speech_model_install` and its channel,
 * `cancel_speech_model_install`, and `remove_speech_model`. Only the Settings window may call
 * them.
 *
 * The client follows the client of the download of FFmpeg (ADR 059). The progress and the end of
 * an install can arrive before the start command returns the id of the job, so the job holds a
 * cancel until it knows the id.
 */

import { Channel } from "@tauri-apps/api/core";
import { BACKEND_COMMANDS, invokeCommand, type InvokeFn } from "@/lib/ipc";
import {
  parseSpeechModelInstallMessage,
  parseSpeechModelInstallStarted,
  parseSpeechModelOffer,
  toSpeechModelInstallError,
  toSpeechModelRemoveError,
} from "./protocol";
import {
  SpeechModelInstallError,
  SpeechModelRemoveError,
  type SpeechModelInstallEnd,
  type SpeechModelInstallProgress,
  type SpeechModelInstallStarted,
  type SpeechModelOffer,
} from "./types";

/** Receives the output of one install. */
export interface SpeechModelInstallHandlers {
  readonly onProgress: (progress: SpeechModelInstallProgress) => void;
  /**
   * The last call. A message of the wrong shape ends the install as failed with
   * `invalidResponse`. A start that Rust refuses sends no end, and the handlers get no call.
   */
  readonly onEnd: (end: SpeechModelInstallEnd) => void;
}

/** One install, from its request to its end. */
export interface SpeechModelInstallJob {
  /** Resolves when Rust accepted the request, and rejects with a SpeechModelInstallError. */
  readonly started: Promise<SpeechModelInstallStarted>;
  /**
   * Asks Rust to cancel the install. The handlers still get the end message: `canceled`, or the
   * end that the last steps of the install decide when the cancel comes during them.
   */
  readonly cancel: () => void;
}

/** The narrow surface of a Tauri channel that the client needs. */
export interface SpeechModelInstallChannel {
  onmessage: (message: unknown) => void;
}

export interface SpeechModelClientOptions {
  readonly invoke?: InvokeFn;
}

export interface SpeechModelInstallClientOptions extends SpeechModelClientOptions {
  readonly createChannel?: () => SpeechModelInstallChannel;
  /** The clock of the request numbers, in milliseconds since the Unix epoch. */
  readonly now?: () => number;
  /** Reports a cancel that failed. */
  readonly onBackgroundError?: (error: unknown) => void;
}

let lastSequence = 0;

/**
 * The next request number: microseconds since the Unix epoch, or one more than the last number
 * when that is higher, so it always rises. A page load of the Settings window sets a floor at its
 * own time, so Rust refuses each late request of the page before (ADR 085, as ADR 059).
 */
export function nextSpeechModelInstallSequence(now: () => number = Date.now): number {
  const next = Math.max(Math.floor(now() * 1000), lastSequence + 1);
  lastSequence = next;
  return next;
}

function defaultChannel(): SpeechModelInstallChannel {
  return new Channel<unknown>();
}

const INVALID_END: SpeechModelInstallEnd = {
  outcome: "failed",
  code: "invalidResponse",
  detail: null,
};

/**
 * The offer of the download for the consent dialog. Rejects with a SpeechModelInstallError: a
 * code of Rust, or `invalidResponse` for a reply of the wrong shape.
 */
export async function speechModelOffer(
  options: SpeechModelClientOptions = {},
): Promise<SpeechModelOffer> {
  let reply: unknown;
  try {
    reply = await invokeCommand<unknown>(
      BACKEND_COMMANDS.SPEECH_MODEL_OFFER,
      undefined,
      options.invoke,
    );
  } catch (error) {
    throw toSpeechModelInstallError(error);
  }
  const offer = parseSpeechModelOffer(reply);
  if (offer === null) {
    throw new SpeechModelInstallError("invalidResponse");
  }
  return offer;
}

/**
 * Starts the install and returns the job at once. The handlers get the progress in order until
 * the end message, which comes once. Rust can take some seconds before it accepts the request,
 * for the sweeps of the model.
 */
export function startSpeechModelInstall(
  handlers: SpeechModelInstallHandlers,
  options: SpeechModelInstallClientOptions = {},
): SpeechModelInstallJob {
  const invoke = options.invoke;
  const createChannel = options.createChannel ?? defaultChannel;
  const reportBackground =
    options.onBackgroundError ??
    ((error: unknown) => {
      console.warn("speech model install: a cancel failed", error);
    });
  // The handlers got their last call.
  let ended = false;
  // Rust sent the end message, so the install holds no slot to cancel.
  let rustEnded = false;
  let cancelRequested = false;
  let cancelSent = false;
  let jobId: number | null = null;

  const sendCancel = (): void => {
    if (cancelSent || rustEnded || jobId === null) {
      return;
    }
    cancelSent = true;
    cancelSpeechModelInstall(jobId, { invoke }).catch(reportBackground);
  };

  const channel = createChannel();
  channel.onmessage = (raw) => {
    if (ended) {
      return;
    }
    const message = parseSpeechModelInstallMessage(raw);
    switch (message.kind) {
      case "progress":
        handlers.onProgress(message.progress);
        return;
      case "end":
        ended = true;
        rustEnded = true;
        handlers.onEnd(message.end);
        return;
      case "invalid":
        // The page can no longer trust the install, so it stops it, also when the id comes
        // later.
        cancelRequested = true;
        sendCancel();
        ended = true;
        handlers.onEnd(INVALID_END);
        return;
    }
  };

  const started = invokeCommand<unknown>(
    BACKEND_COMMANDS.START_SPEECH_MODEL_INSTALL,
    { sequence: nextSpeechModelInstallSequence(options.now), channel },
    invoke,
  ).then(
    (reply) => {
      const parsed = parseSpeechModelInstallStarted(reply);
      if (parsed === null) {
        // The reply holds no id that the page can read, so nothing can be canceled.
        throw new SpeechModelInstallError("invalidResponse");
      }
      jobId = parsed.jobId;
      if (cancelRequested) {
        sendCancel();
      }
      return parsed;
    },
    (error: unknown) => {
      throw toSpeechModelInstallError(error);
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
 * Cancels install `jobId`. Rust ignores an id that it does not know. Rust answers `null`, and
 * another answer rejects with `invalidResponse`.
 */
export async function cancelSpeechModelInstall(
  jobId: number,
  options: SpeechModelClientOptions = {},
): Promise<void> {
  let reply: unknown;
  try {
    reply = await invokeCommand<unknown>(
      BACKEND_COMMANDS.CANCEL_SPEECH_MODEL_INSTALL,
      { jobId },
      options.invoke,
    );
  } catch (error) {
    throw toSpeechModelInstallError(error);
  }
  if (reply !== null) {
    throw new SpeechModelInstallError("invalidResponse");
  }
}

/**
 * Deletes the model directory (Remove Model). Rust answers `null` when the removal ended with
 * success, and another answer rejects with `invalidResponse`. A removal that failed rejects with
 * a SpeechModelRemoveError.
 */
export async function removeSpeechModel(
  options: SpeechModelClientOptions = {},
): Promise<void> {
  let reply: unknown;
  try {
    reply = await invokeCommand<unknown>(
      BACKEND_COMMANDS.REMOVE_SPEECH_MODEL,
      undefined,
      options.invoke,
    );
  } catch (error) {
    throw toSpeechModelRemoveError(error);
  }
  if (reply !== null) {
    throw new SpeechModelRemoveError("invalidResponse");
  }
}
