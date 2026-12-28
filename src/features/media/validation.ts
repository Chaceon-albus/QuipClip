/**
 * Validation and normalization utilities for media import payloads and error responses.
 */

import {
  isPtsString,
  isFrameCountString,
  isTickCountString,
  isValidApproximateDuration,
  validateApproximateDuration,
} from "@/lib/time";
import { createAudioTimeline } from "@/features/playback/audio/audioTimeline";
import { isSourceFingerprint, type Rational } from "@/types/project";
import { audioStepRate } from "./audioSource";
import type { MediaSourceRevisionDescriptor } from "./sourceIdentity";
import {
  BACKEND_IMPORT_MEDIA_ERROR_CODES,
  IMPORT_MEDIA_ERROR_CODES,
  ImportMediaError,
  VIDEO_ROTATIONS,
  type AudioProbe,
  type BackendImportMediaErrorCode,
  type ImportMediaErrorCode,
  type ImportMediaResult,
  type ListedAudioStream,
  type MediaProbe,
  type VideoRotation,
} from "./types";

/**
 * Numeric boundaries matching Rust wire types and JavaScript safe integer limits.
 */
export const U32_MAX = 4_294_967_295;
export const I32_MIN = -2_147_483_648;
export const I32_MAX = 2_147_483_647;

/**
 * Checks whether an unknown value is a valid BackendImportMediaErrorCode.
 */
export function isBackendImportMediaErrorCode(
  value: unknown,
): value is BackendImportMediaErrorCode {
  return (
    typeof value === "string" &&
    (BACKEND_IMPORT_MEDIA_ERROR_CODES as readonly string[]).includes(value)
  );
}

/**
 * Checks whether an unknown value is a valid ImportMediaErrorCode.
 */
export function isImportMediaErrorCode(value: unknown): value is ImportMediaErrorCode {
  return (
    typeof value === "string" &&
    (IMPORT_MEDIA_ERROR_CODES as readonly string[]).includes(value)
  );
}

/**
 * Validates whether a value is a positive integer fitting within a Rust u32 (1..=4_294_967_295).
 */
export function isPositiveU32(value: unknown): value is number {
  return (
    typeof value === "number" &&
    Number.isSafeInteger(value) &&
    value > 0 &&
    value <= U32_MAX
  );
}

/**
 * Validates whether a value is a non-negative integer fitting within a Rust u32 (0..=4_294_967_295).
 */
export function isNonNegativeU32(value: unknown): value is number {
  return (
    typeof value === "number" &&
    Number.isSafeInteger(value) &&
    value >= 0 &&
    value <= U32_MAX
  );
}

/**
 * Validates whether a value is a signed 32-bit integer fitting within a Rust i32 (-2_147_483_648..=2_147_483_647).
 */
export function isI32(value: unknown): value is number {
  return (
    typeof value === "number" &&
    Number.isSafeInteger(value) &&
    value >= I32_MIN &&
    value <= I32_MAX
  );
}

/**
 * Validates whether a value is a valid signed Rational fraction with a positive denominator.
 */
export function isSignedRational(value: unknown): value is Rational {
  if (typeof value !== "object" || value === null) {
    return false;
  }
  const { n, d } = value as Record<string, unknown>;
  return (
    typeof n === "number" &&
    typeof d === "number" &&
    Number.isSafeInteger(n) &&
    Number.isSafeInteger(d) &&
    d > 0
  );
}

/**
 * Validates whether a value is a strictly positive Rational fraction (n > 0 and d > 0).
 * Required for timebases and frame rates (avgFrameRate, rFrameRate) per ADR-002.
 */
export function isPositiveRational(value: unknown): value is Rational {
  return isSignedRational(value) && value.n > 0;
}

/**
 * Validates whether a value is a non-negative Rational fraction (n >= 0 and d > 0).
 */
export function isNonNegativeRational(value: unknown): value is Rational {
  return isSignedRational(value) && value.n >= 0;
}

/**
 * Validates and normalizes any rejected value or error payload into a safe ImportMediaError instance.
 *
 * Guarantees:
 * - Error code is always a recognized ImportMediaErrorCode (falling back to "unknown").
 * - `detail` is preserved ONLY when it is a string from backend rejections/payloads.
 * - `exitCode` is preserved ONLY when it is a safe integer within i32 bounds.
 * - Does not invent user-facing English sentences or freeze local Error messages into detail.
 */
export function normalizeImportMediaError(error: unknown): ImportMediaError {
  if (error instanceof ImportMediaError) {
    return error;
  }

  if (typeof error === "object" && error !== null) {
    const candidate = error as Record<string, unknown>;

    const code: ImportMediaErrorCode = isImportMediaErrorCode(candidate.code)
      ? candidate.code
      : "unknown";

    const detail = typeof candidate.detail === "string" ? candidate.detail : undefined;

    const exitCode = isI32(candidate.exitCode) ? candidate.exitCode : undefined;

    return new ImportMediaError({
      code,
      detail,
      exitCode,
    });
  }

  if (typeof error === "string" && error.length > 0) {
    return new ImportMediaError({
      code: "unknown",
      detail: error,
    });
  }

  return new ImportMediaError({ code: "unknown" });
}

/**
 * Validates an AudioProbe object boundary representation.
 */
export function isAudioProbe(value: unknown): value is AudioProbe {
  if (typeof value !== "object" || value === null) {
    return false;
  }
  const { index, codec, sampleRate, channels } = value as Record<string, unknown>;

  const isIndexValid = isNonNegativeU32(index);
  const isCodecValid = codec === null || typeof codec === "string";
  const isSampleRateValid = sampleRate === null || isPositiveU32(sampleRate);
  const isChannelsValid = channels === null || isPositiveU32(channels);

  return isIndexValid && isCodecValid && isSampleRateValid && isChannelsValid;
}

/**
 * Validates one entry of the list of audio streams of a probe (ADR 070).
 */
export function isListedAudioStream(value: unknown): value is ListedAudioStream {
  if (typeof value !== "object" || value === null) {
    return false;
  }
  const {
    index,
    codec,
    sampleRate,
    channels,
    default: isDefault,
    language,
    title,
  } = value as Record<string, unknown>;
  return (
    isNonNegativeU32(index) &&
    (codec === null || typeof codec === "string") &&
    (sampleRate === null || isPositiveU32(sampleRate)) &&
    (channels === null || isPositiveU32(channels)) &&
    typeof isDefault === "boolean" &&
    (language === null || typeof language === "string") &&
    (title === null || typeof title === "string")
  );
}

/**
 * Validates the list of audio streams of a probe against its preferred stream `audio`: each
 * entry is valid, no index occurs twice, and the list holds the preferred stream, or is empty
 * when there is none.
 */
function isAudioStreamList(value: unknown, audio: AudioProbe | null): boolean {
  if (!Array.isArray(value) || !value.every(isListedAudioStream)) {
    return false;
  }
  const indexes = new Set(value.map((stream) => stream.index));
  if (indexes.size !== value.length) {
    return false;
  }
  return audio === null ? value.length === 0 : indexes.has(audio.index);
}

/**
 * Validates whether a value is one of the clockwise quarter turns 0, 90, 180 and 270.
 */
export function isVideoRotation(value: unknown): value is VideoRotation {
  return (
    typeof value === "number" && (VIDEO_ROTATIONS as readonly number[]).includes(value)
  );
}

/**
 * Validates a MediaProbe object boundary representation against source PTS contracts.
 */
export function isMediaProbe(value: unknown): value is MediaProbe {
  if (typeof value !== "object" || value === null) {
    return false;
  }
  const p = value as Record<string, unknown>;

  if (
    !Array.isArray(p.formatNames) ||
    !p.formatNames.every((name) => typeof name === "string")
  ) {
    return false;
  }
  if (p.formatLongName !== null && typeof p.formatLongName !== "string") {
    return false;
  }
  if (p.formatStartTime !== null && !isSignedRational(p.formatStartTime)) {
    return false;
  }
  if (typeof p.videoCodec !== "string") {
    return false;
  }
  if (p.videoProfile !== null && typeof p.videoProfile !== "string") {
    return false;
  }
  if (p.pixelFormat !== null && typeof p.pixelFormat !== "string") {
    return false;
  }
  if (p.bitDepth !== null && !isPositiveU32(p.bitDepth)) {
    return false;
  }
  if (p.audioOnly !== undefined && typeof p.audioOnly !== "boolean") {
    return false;
  }
  const isAudioOnly = p.audioOnly === true;
  if (
    isAudioOnly
      ? p.width !== 0 || p.height !== 0
      : !isPositiveU32(p.width) || !isPositiveU32(p.height)
  ) {
    return false;
  }
  if (isAudioOnly && p.audio === null) {
    return false;
  }
  if (!isNonNegativeU32(p.videoStreamIndex)) {
    return false;
  }
  if (!isPositiveRational(p.videoTimeBase)) {
    return false;
  }
  if (p.videoStartPts !== null && !isPtsString(p.videoStartPts)) {
    return false;
  }
  if (p.videoDurationTicks !== null && !isTickCountString(p.videoDurationTicks)) {
    return false;
  }
  if (
    p.approximateDurationSeconds !== null &&
    !isValidApproximateDuration(p.approximateDurationSeconds)
  ) {
    return false;
  }
  if (p.avgFrameRate !== null && !isPositiveRational(p.avgFrameRate)) {
    return false;
  }
  if (p.rFrameRate !== null && !isPositiveRational(p.rFrameRate)) {
    return false;
  }
  if (p.reportedFrameCount !== null && !isFrameCountString(p.reportedFrameCount)) {
    return false;
  }
  if (p.sampleAspectRatio !== null && !isPositiveRational(p.sampleAspectRatio)) {
    return false;
  }
  if (!isVideoRotation(p.rotation)) {
    return false;
  }
  if (p.videoEndPts !== null && !isPtsString(p.videoEndPts)) {
    return false;
  }
  // The end is exclusive and follows the first frame (ADR 052). The probe never sends an end at
  // or before the start, and a project with one does not save, so the import refuses it too. The
  // values are i64, so they compare as BigInt and never through a Number.
  if (
    p.videoStartPts !== null &&
    p.videoEndPts !== null &&
    BigInt(p.videoEndPts) <= BigInt(p.videoStartPts)
  ) {
    return false;
  }
  // The import refuses an audio file without these times. The player counts from the start PTS over the
  // duration, and the page names the end (ADR 109). No other player can take a source whose times are too
  // large for it.
  if (
    isAudioOnly &&
    (p.videoStartPts === null ||
      p.videoEndPts === null ||
      p.videoDurationTicks === null ||
      BigInt(p.videoEndPts) - BigInt(p.videoStartPts) !==
        BigInt(p.videoDurationTicks) ||
      createAudioTimeline({
        videoStartPts: p.videoStartPts,
        videoTimeBase: p.videoTimeBase,
        videoDurationTicks: p.videoDurationTicks,
      }) === null)
  ) {
    return false;
  }
  if (p.audio !== null && !isAudioProbe(p.audio)) {
    return false;
  }
  if (!isAudioStreamList(p.audioStreams, p.audio)) {
    return false;
  }
  return true;
}

/**
 * Validates an unknown payload against the `read_source_revision` response schema.
 *
 * The bounds are the ones `validateImportMediaResult` applies to the same three facts, because
 * the two payloads carry the same fields from the same Rust validation.
 * Throws a TypeError if the payload does not conform to the expected shape.
 */
export function validateSourceRevision(value: unknown): MediaSourceRevisionDescriptor {
  if (typeof value !== "object" || value === null) {
    throw new TypeError("Invalid source revision: payload must be a non-null object");
  }

  const r = value as Record<string, unknown>;
  if (typeof r.path !== "string") {
    throw new TypeError("Invalid source revision: path must be a string");
  }
  if (
    typeof r.size !== "number" ||
    !Number.isSafeInteger(r.size) ||
    r.size < 0 ||
    typeof r.mtime !== "number" ||
    !Number.isSafeInteger(r.mtime)
  ) {
    throw new TypeError(
      "Invalid source revision: size and mtime must be safe integers",
    );
  }

  return { path: r.path, size: r.size, mtime: r.mtime };
}

/** The probe of an audio source with its steps, a rule of the page that the backend does not send (ADR 109). */
function withSteps(probe: MediaProbe): MediaProbe {
  const rate = audioStepRate(probe.videoTimeBase);
  return { ...probe, avgFrameRate: rate, rFrameRate: rate };
}

/**
 * Validates an unknown payload against the ImportMediaResult schema.
 * Throws a TypeError if the payload does not conform to the expected shape.
 */
export function validateImportMediaResult(value: unknown): ImportMediaResult {
  if (typeof value !== "object" || value === null) {
    throw new TypeError(
      "Invalid media import result: payload must be a non-null object",
    );
  }

  const r = value as Record<string, unknown>;
  if (typeof r.path !== "string" || typeof r.fileName !== "string") {
    throw new TypeError(
      "Invalid media import result: path and fileName must be strings",
    );
  }

  if (
    typeof r.size !== "number" ||
    !Number.isSafeInteger(r.size) ||
    r.size < 0 ||
    typeof r.mtime !== "number" ||
    !Number.isSafeInteger(r.mtime)
  ) {
    throw new TypeError(
      "Invalid media import result: size and mtime must be safe integers",
    );
  }

  if (typeof r.probe !== "object" || r.probe === null) {
    throw new TypeError(
      "Invalid media import result: probe payload is invalid or malformed",
    );
  }

  const rawProbe = r.probe as Record<string, unknown>;
  const normalizedProbe = {
    ...rawProbe,
    approximateDurationSeconds: validateApproximateDuration(
      rawProbe.approximateDurationSeconds,
    ),
  };

  if (!isMediaProbe(normalizedProbe)) {
    throw new TypeError(
      "Invalid media import result: probe payload is invalid or malformed",
    );
  }

  // The backend writes the field only for an import that kept a fingerprint (ADR 072), so a
  // present `null` is refused, as is a fingerprint that does not fit the size of the revision.
  // Only an FLV keeps a fingerprint (ADR 058), so the probe must name `flv`.
  if (
    "fingerprint" in r &&
    (!isSourceFingerprint(r.fingerprint, r.size) ||
      !normalizedProbe.formatNames.includes("flv"))
  ) {
    throw new TypeError(
      "Invalid media import result: fingerprint is invalid or malformed",
    );
  }

  if (r.changesPicture !== undefined && typeof r.changesPicture !== "boolean") {
    throw new TypeError(
      "Invalid media import result: changesPicture must be a boolean",
    );
  }

  if (r.firstPictureTime !== undefined && !isNonNegativeRational(r.firstPictureTime)) {
    throw new TypeError(
      "Invalid media import result: firstPictureTime must be a non-negative rational",
    );
  }

  const result: ImportMediaResult = {
    ...(value as ImportMediaResult),
    probe:
      normalizedProbe.audioOnly === true ? withSteps(normalizedProbe) : normalizedProbe,
  };
  // A copy, so the result holds no object of the payload.
  if (isSourceFingerprint(r.fingerprint, r.size)) {
    result.fingerprint = { start: r.fingerprint.start, fnv1a64: r.fingerprint.fnv1a64 };
  }
  return result;
}
