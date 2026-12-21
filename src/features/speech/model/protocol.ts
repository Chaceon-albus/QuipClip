/**
 * Pure parsers of the replies, the rejections and the channel messages of the commands of the
 * speech model (ADR 085, "The model download").
 *
 * Each parser refuses a value of the wrong shape and an error name that it does not know. The
 * parser of a channel message (`parseSpeechModelInstallMessage`) then returns
 * `{ kind: "invalid" }`, and each other parser returns null. No parser throws.
 */

import {
  SPEECH_MODEL_INSTALL_ERROR_CODES,
  SPEECH_MODEL_INSTALL_PHASES,
  SPEECH_MODEL_REMOVE_ERROR_CODES,
  SpeechModelInstallError,
  SpeechModelRemoveError,
  type SpeechModelInstallEnd,
  type SpeechModelInstallProgress,
  type SpeechModelInstallRustErrorCode,
  type SpeechModelInstallStarted,
  type SpeechModelOffer,
  type SpeechModelRemoveRustErrorCode,
} from "./types";

const INSTALL_ERROR_CODES: ReadonlySet<string> = new Set(
  SPEECH_MODEL_INSTALL_ERROR_CODES,
);
const REMOVE_ERROR_CODES: ReadonlySet<string> = new Set(
  SPEECH_MODEL_REMOVE_ERROR_CODES,
);
const PHASES: ReadonlySet<string> = new Set(SPEECH_MODEL_INSTALL_PHASES);

/** One channel message of an install, sorted by its kind. */
export type SpeechModelInstallMessage =
  | { readonly kind: "progress"; readonly progress: SpeechModelInstallProgress }
  | { readonly kind: "end"; readonly end: SpeechModelInstallEnd }
  | { readonly kind: "invalid" };

function isRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === "object" && value !== null && !Array.isArray(value);
}

function isCount(value: unknown): value is number {
  return typeof value === "number" && Number.isSafeInteger(value) && value >= 0;
}

function isText(value: unknown): value is string {
  return typeof value === "string" && value.trim() !== "";
}

/** The code and the detail of an error object of Rust whose code is in `codes`, or null. */
function parseErrorObject<Code extends string>(
  error: unknown,
  codes: ReadonlySet<string>,
): { readonly code: Code; readonly detail: string | null } | null {
  if (!isRecord(error) || typeof error.code !== "string" || !codes.has(error.code)) {
    return null;
  }
  const { detail } = error;
  if (detail !== undefined && detail !== null && typeof detail !== "string") {
    return null;
  }
  return { code: error.code as Code, detail: detail ?? null };
}

/** The error object of the install or of the offer, or null when it has no known name. */
export function parseSpeechModelInstallErrorObject(error: unknown): {
  readonly code: SpeechModelInstallRustErrorCode;
  readonly detail: string | null;
} | null {
  return parseErrorObject<SpeechModelInstallRustErrorCode>(error, INSTALL_ERROR_CODES);
}

/** The error object of the removal, or null when it has no known name. */
export function parseSpeechModelRemoveErrorObject(error: unknown): {
  readonly code: SpeechModelRemoveRustErrorCode;
  readonly detail: string | null;
} | null {
  return parseErrorObject<SpeechModelRemoveRustErrorCode>(error, REMOVE_ERROR_CODES);
}

/**
 * True when `url` is an absolute URL with the scheme `https` and a host, so `https://` alone is
 * refused. The URL parser already refuses an `https` URL with no host; the check of the host
 * states the rule.
 */
function isHttpsUrl(url: string): boolean {
  let parsed: URL;
  try {
    parsed = new URL(url);
  } catch {
    return false;
  }
  return parsed.protocol === "https:" && parsed.hostname !== "";
}

/**
 * The offer of `speech_model_offer`, or null when the reply does not have its shape: text in each
 * name, an HTTPS URL of the licence with a host, a download size above 0, at least one host with
 * no host twice, and a directory.
 */
export function parseSpeechModelOffer(reply: unknown): SpeechModelOffer | null {
  if (
    !isRecord(reply) ||
    !isText(reply.name) ||
    !isText(reply.authors) ||
    !isRecord(reply.license) ||
    !isText(reply.license.name) ||
    typeof reply.license.url !== "string" ||
    !isHttpsUrl(reply.license.url) ||
    !isCount(reply.downloadSize) ||
    reply.downloadSize === 0 ||
    !Array.isArray(reply.hosts) ||
    reply.hosts.length === 0 ||
    !reply.hosts.every(isText) ||
    new Set(reply.hosts).size !== reply.hosts.length ||
    !isText(reply.directory)
  ) {
    return null;
  }
  return {
    name: reply.name,
    authors: reply.authors,
    license: { name: reply.license.name, url: reply.license.url },
    downloadSize: reply.downloadSize,
    hosts: [...reply.hosts],
    directory: reply.directory,
  };
}

/** The reply of `start_speech_model_install`, or null when it does not have its shape. */
export function parseSpeechModelInstallStarted(
  reply: unknown,
): SpeechModelInstallStarted | null {
  if (!isRecord(reply) || !isCount(reply.jobId) || reply.jobId === 0) {
    return null;
  }
  return { jobId: reply.jobId };
}

/**
 * A progress message, or null when the message does not have its shape. The download carries its
 * byte counts, at most the total, and the install step carries none.
 */
export function parseSpeechModelInstallProgress(
  message: unknown,
): SpeechModelInstallProgress | null {
  if (
    !isRecord(message) ||
    message.type !== "progress" ||
    typeof message.phase !== "string" ||
    !PHASES.has(message.phase)
  ) {
    return null;
  }
  const phase = message.phase as SpeechModelInstallProgress["phase"];
  const { received, total } = message;
  if (phase === "download") {
    if (!isCount(received) || !isCount(total) || received > total) {
      return null;
    }
    return { phase, received, total };
  }
  if (received !== undefined || total !== undefined) {
    return null;
  }
  return { phase, received: null, total: null };
}

/**
 * An end message, or null when the message does not have its shape. A failed end must carry a
 * known error, and an end that did not fail must carry none.
 */
export function parseSpeechModelInstallEnd(
  message: unknown,
): SpeechModelInstallEnd | null {
  if (!isRecord(message) || message.type !== "end") {
    return null;
  }
  switch (message.outcome) {
    case "installed":
    case "canceled":
      return message.error === undefined ? { outcome: message.outcome } : null;
    case "failed": {
      const error = parseSpeechModelInstallErrorObject(message.error);
      return error === null ? null : { outcome: "failed", ...error };
    }
    default:
      return null;
  }
}

/** Sorts one channel message. A message of no known shape is `invalid`. */
export function parseSpeechModelInstallMessage(
  message: unknown,
): SpeechModelInstallMessage {
  const progress = parseSpeechModelInstallProgress(message);
  if (progress !== null) {
    return { kind: "progress", progress };
  }
  const end = parseSpeechModelInstallEnd(message);
  if (end !== null) {
    return { kind: "end", end };
  }
  return { kind: "invalid" };
}

/** The text of a rejection that has no known error name, for the detail. */
function rejectionText(error: unknown): string {
  return error instanceof Error ? error.message : String(error);
}

/**
 * The error of a rejected command of the install or of the offer, as a SpeechModelInstallError. A
 * rejection with no known name becomes `commandExecutionFailed`, with its text as the detail.
 */
export function toSpeechModelInstallError(error: unknown): SpeechModelInstallError {
  if (error instanceof SpeechModelInstallError) {
    return error;
  }
  const parsed = parseSpeechModelInstallErrorObject(error);
  if (parsed !== null) {
    return new SpeechModelInstallError(parsed.code, parsed.detail);
  }
  return new SpeechModelInstallError("commandExecutionFailed", rejectionText(error));
}

/**
 * The error of a rejected removal, as a SpeechModelRemoveError. A rejection with no known name
 * becomes `commandExecutionFailed`, with its text as the detail.
 */
export function toSpeechModelRemoveError(error: unknown): SpeechModelRemoveError {
  if (error instanceof SpeechModelRemoveError) {
    return error;
  }
  const parsed = parseSpeechModelRemoveErrorObject(error);
  if (parsed !== null) {
    return new SpeechModelRemoveError(parsed.code, parsed.detail);
  }
  return new SpeechModelRemoveError("commandExecutionFailed", rejectionText(error));
}
