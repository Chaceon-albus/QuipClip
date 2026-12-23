/**
 * The checks of the answer and of the rejection of `speech_engine_status`. Every payload goes
 * through them before it reaches a store, as for the other command results.
 */

import {
  APPLE_SPEECH_LOCALES,
  APPLE_SPEECH_REASONS,
  MAX_APPLE_SPEECH_DETAIL,
  SPEECH_ENGINE_CHOICES,
  SPEECH_LANGUAGES,
  SPEECH_MODEL_STATES,
  SPEECH_STATUS_ERROR_CODES,
  SpeechStatusError,
  type AppleSpeechLocale,
  type AppleSpeechReason,
  type AppleSpeechStatus,
  type FunAsrNanoStatus,
  type SpeechEngineChoice,
  type SpeechEngineStatus,
  type SpeechLanguage,
  type SpeechModelState,
  type SpeechStatusErrorCode,
} from "./types";

function isRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === "object" && value !== null && !Array.isArray(value);
}

/** True when `value` has exactly the keys of `keys`, in any order. */
function hasExactKeys(
  value: Record<string, unknown>,
  keys: readonly string[],
): boolean {
  const own = Object.keys(value);
  return own.length === keys.length && keys.every((key) => own.includes(key));
}

/** Type guard for a value of the engine preference, such as the value of a radio group. */
export function isSpeechEngineChoice(value: unknown): value is SpeechEngineChoice {
  return (
    typeof value === "string" &&
    (SPEECH_ENGINE_CHOICES as readonly string[]).includes(value)
  );
}

/** Type guard for a language of a recognition, such as a stored value or a value of a list. */
export function isSpeechLanguage(value: unknown): value is SpeechLanguage {
  return (
    typeof value === "string" && (SPEECH_LANGUAGES as readonly string[]).includes(value)
  );
}

function isAppleSpeechReason(value: unknown): value is AppleSpeechReason {
  return (
    typeof value === "string" &&
    (APPLE_SPEECH_REASONS as readonly string[]).includes(value)
  );
}

function isSpeechModelState(value: unknown): value is SpeechModelState {
  return (
    typeof value === "string" &&
    (SPEECH_MODEL_STATES as readonly string[]).includes(value)
  );
}

/**
 * Reads the locales of `appleSpeech`: none, or the three languages in their order, each with its
 * locale, and with no locale that is installed and not supported.
 */
function validateLocales(value: unknown): AppleSpeechLocale[] | null {
  if (!Array.isArray(value)) {
    return null;
  }
  if (value.length === 0) {
    return [];
  }
  if (value.length !== SPEECH_LANGUAGES.length) {
    return null;
  }
  const locales: AppleSpeechLocale[] = [];
  for (const [index, language] of SPEECH_LANGUAGES.entries()) {
    const entry: unknown = value[index];
    if (
      !isRecord(entry) ||
      !hasExactKeys(entry, ["language", "locale", "supported", "installed"]) ||
      entry.language !== language ||
      entry.locale !== APPLE_SPEECH_LOCALES[language] ||
      typeof entry.supported !== "boolean" ||
      typeof entry.installed !== "boolean" ||
      (entry.installed && !entry.supported)
    ) {
      return null;
    }
    locales.push({
      language,
      locale: APPLE_SPEECH_LOCALES[language],
      supported: entry.supported,
      installed: entry.installed,
    });
  }
  return locales;
}

/**
 * Reads the state of `appleSpeech`. An available engine has no reason, the three locales, and a
 * supported locale. An engine that is not available has a known reason; it has the three locales
 * exactly when the probe gave a line, for `speechUnavailable` and `noSupportedLocale`, and a
 * `noSupportedLocale` has no supported locale. Only `probeFailed` can have a `detail`. So
 * `unsupportedTarget`, the reason on Windows, has no locale and no `detail` (ADR 092).
 */
function validateAppleSpeech(value: unknown): AppleSpeechStatus | null {
  if (!isRecord(value)) {
    return null;
  }
  const locales = validateLocales(value.locales);
  if (locales === null) {
    return null;
  }
  const supportsALocale = locales.some((locale) => locale.supported);
  if (value.available === true) {
    if (
      !hasExactKeys(value, ["available", "locales"]) ||
      locales.length === 0 ||
      !supportsALocale
    ) {
      return null;
    }
    return { available: true, locales };
  }
  if (value.available !== false) {
    return null;
  }
  const reason = value.reason;
  if (!isAppleSpeechReason(reason)) {
    return null;
  }
  const { detail } = value;
  if (detail === undefined) {
    if (!hasExactKeys(value, ["available", "reason", "locales"])) {
      return null;
    }
  } else if (
    reason !== "probeFailed" ||
    !isDetail(detail) ||
    !hasExactKeys(value, ["available", "reason", "detail", "locales"])
  ) {
    return null;
  }
  const probed = reason === "speechUnavailable" || reason === "noSupportedLocale";
  if (probed !== locales.length > 0) {
    return null;
  }
  if (reason === "noSupportedLocale" && supportsALocale) {
    return null;
  }
  return detail === undefined
    ? { available: false, reason, locales }
    : { available: false, reason, detail, locales };
}

/** True for a cause of `probeFailed`: a string of 1 to `MAX_APPLE_SPEECH_DETAIL` UTF-8 bytes. */
function isDetail(value: unknown): value is string {
  return (
    typeof value === "string" &&
    value.length > 0 &&
    new TextEncoder().encode(value).length <= MAX_APPLE_SPEECH_DETAIL
  );
}

function validateFunAsrNano(value: unknown): FunAsrNanoStatus | null {
  if (
    !isRecord(value) ||
    !hasExactKeys(value, ["model"]) ||
    !isSpeechModelState(value.model)
  ) {
    return null;
  }
  return { model: value.model };
}

/**
 * Reads the answer of `speech_engine_status`, or returns null when it is not one. A key that
 * Rust does not write makes the answer invalid.
 */
export function validateSpeechEngineStatus(value: unknown): SpeechEngineStatus | null {
  if (!isRecord(value) || !hasExactKeys(value, ["appleSpeech", "funAsrNano"])) {
    return null;
  }
  const appleSpeech = validateAppleSpeech(value.appleSpeech);
  const funAsrNano = validateFunAsrNano(value.funAsrNano);
  if (appleSpeech === null || funAsrNano === null) {
    return null;
  }
  return { appleSpeech, funAsrNano };
}

/**
 * Normalizes any rejection into a `SpeechStatusError`. A payload with a known code keeps it and
 * its string detail. Anything else, such as the string Tauri rejects with when the command is
 * missing or refused, is `unknown` with that text as its detail.
 */
export function normalizeSpeechStatusError(error: unknown): SpeechStatusError {
  if (error instanceof SpeechStatusError) {
    return error;
  }
  if (error instanceof Error) {
    return new SpeechStatusError("unknown", error.message || undefined);
  }
  if (isRecord(error)) {
    const { code, detail } = error;
    const known =
      typeof code === "string" &&
      (SPEECH_STATUS_ERROR_CODES as readonly string[]).includes(code);
    return new SpeechStatusError(
      known ? (code as SpeechStatusErrorCode) : "unknown",
      typeof detail === "string" ? detail : undefined,
    );
  }
  if (typeof error === "string" && error.length > 0) {
    return new SpeechStatusError("unknown", error);
  }
  return new SpeechStatusError("unknown");
}
