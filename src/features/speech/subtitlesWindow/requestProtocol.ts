/**
 * The checked readers of the requests of the subtitle window and of their answers (ADR 094, "The
 * requests to the main window"; ADR 095; ADR 111).
 *
 * Rust passes a request and an answer on as it gets them, and it checks only that each one is a JSON
 * object. So the main window checks the shape of a request, and the subtitle window the shape of an
 * answer. A reader takes the named fields only, and it ignores another field.
 */

import { EDITED_VIDEO_BLOCKS } from "../editedVideo/types";
import {
  PIECE_STARTS_FAILURE_CODES,
  type PieceStartsFailure,
} from "../pieceStarts/failure";
import { parseSubtitleCues } from "../subtitles/cues";
import {
  SUBTITLE_FORMATS,
  type SubtitleFileFacts,
  type SubtitlesToSave,
} from "../subtitles/types";
import { SPEECH_ENGINES, SPEECH_LANGUAGES } from "../types";
import {
  ORIGINAL_VIDEO_BLOCKS,
  SUBTITLE_EDIT_BLOCKS,
  SUBTITLE_IMPORT_BLOCKS,
  SUBTITLE_RECOGNIZE_BLOCKS,
  type SubtitleEditAnswer,
  type SubtitleEditRequest,
  type SubtitleExportAnswer,
  type SubtitleExportRequest,
  type SubtitleImportAnswer,
  type SubtitleImportRequest,
  type SubtitleRecognizeAnswer,
  type SubtitleRecognizeRequest,
  type SubtitlesAnswers,
  type SubtitlesAnswerTo,
  type SubtitlesExportedAnswer,
  type SubtitlesExportedRequest,
  type SubtitlesRequest,
  type SubtitlesRequestFailed,
  type SubtitlesToReplace,
} from "./requests";

type Kind = keyof SubtitlesAnswers;

function isRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === "object" && value !== null && !Array.isArray(value);
}

/** True for a whole number from 0 that the page reads exactly. */
function isCount(value: unknown): value is number {
  return Number.isSafeInteger(value) && (value as number) >= 0;
}

function isTextOrNull(value: unknown): value is string | null {
  return value === null || typeof value === "string";
}

/** True for one of `names`. */
function isOneOf<Name extends string>(
  names: readonly Name[],
  value: unknown,
): value is Name {
  return (names as readonly unknown[]).includes(value);
}

/** `value` when it is null or one of `names`, else undefined. */
function nameOrNull<Name extends string>(
  names: readonly Name[],
  value: unknown,
): Name | null | undefined {
  return value === null || isOneOf(names, value) ? value : undefined;
}

/** The payload of `subtitles-window:request`, or null when it has no number of a request. */
export function parseSubtitlesRequestNumber(value: unknown): number | null {
  return isRecord(value) && isCount(value.number) ? value.number : null;
}

function parseExportRequest(
  value: Record<string, unknown>,
): SubtitleExportRequest | null {
  if (value.form === "editedVideo") {
    return { kind: "export", form: "editedVideo" };
  }
  const { form, sourceId, format } = value;
  return form === "originalVideo" &&
    typeof sourceId === "string" &&
    isOneOf(SUBTITLE_FORMATS, format)
    ? { kind: "export", form, sourceId, format }
    : null;
}

function parseExportedRequest({
  number,
}: Record<string, unknown>): SubtitlesExportedRequest | null {
  return isCount(number) ? { kind: "exported", number } : null;
}

/** The subtitles that an import replaces, or null when `value` does not have their shape. */
function parseSubtitlesToReplace(value: unknown): SubtitlesToReplace | null {
  if (!isRecord(value)) {
    return null;
  }
  const { result, hasChanges } = value;
  return isCount(result) && typeof hasChanges === "boolean"
    ? { result, hasChanges }
    : null;
}

function parseImportRequest(
  value: Record<string, unknown>,
): SubtitleImportRequest | null {
  const { sourceId } = value;
  const replaces = parseSubtitlesToReplace(value.replaces);
  if (typeof sourceId !== "string" || (replaces === null && value.replaces !== null)) {
    return null;
  }
  const cues = parseSubtitleCues(value.cues);
  return cues === null ? null : { kind: "import", sourceId, cues, replaces };
}

function parseEditRequest(value: Record<string, unknown>): SubtitleEditRequest | null {
  const { clipId, subtitles, startMs, endMs, text } = value;
  return typeof clipId === "string" &&
    isCount(subtitles) &&
    isCount(startMs) &&
    isCount(endMs) &&
    isTextOrNull(text)
    ? { kind: "edit", clipId, subtitles, startMs, endMs, text }
    : null;
}

function parseRecognizeRequest({
  sourceId,
}: Record<string, unknown>): SubtitleRecognizeRequest | null {
  return isTextOrNull(sourceId) ? { kind: "recognize", sourceId } : null;
}

const REQUEST_READERS: {
  readonly [K in Kind]: (
    value: Record<string, unknown>,
  ) => Extract<SubtitlesRequest, { readonly kind: K }> | null;
} = {
  export: parseExportRequest,
  exported: parseExportedRequest,
  import: parseImportRequest,
  edit: parseEditRequest,
  recognize: parseRecognizeRequest,
};

const KINDS: ReadonlySet<unknown> = new Set(Object.keys(REQUEST_READERS));

function isKind(value: unknown): value is Kind {
  return KINDS.has(value);
}

/** The request of the JSON `value`, or null when it does not have the shape of a request. */
export function parseSubtitlesRequest(value: unknown): SubtitlesRequest | null {
  return isRecord(value) && isKind(value.kind)
    ? REQUEST_READERS[value.kind](value)
    : null;
}

function parseFailed(value: Record<string, unknown>): SubtitlesRequestFailed | null {
  return value.kind === "failed" && isTextOrNull(value.detail)
    ? { kind: "failed", detail: value.detail }
    : null;
}

function parseSubtitlesToSave(value: Record<string, unknown>): SubtitlesToSave | null {
  const { suggestedName } = value;
  const cues = parseSubtitleCues(value.cues);
  return cues === null || !isTextOrNull(suggestedName) ? null : { cues, suggestedName };
}

function parseFileFacts(value: Record<string, unknown>): SubtitleFileFacts | null {
  const { video } = value;
  const engine = nameOrNull(SPEECH_ENGINES, value.engine);
  const language = nameOrNull(SPEECH_LANGUAGES, value.language);
  return typeof video !== "string" || engine === undefined || language === undefined
    ? null
    : { video, engine, language };
}

function parseStartsFailure(value: unknown): PieceStartsFailure | null {
  return isRecord(value) &&
    isOneOf(PIECE_STARTS_FAILURE_CODES, value.code) &&
    isTextOrNull(value.detail)
    ? { code: value.code, detail: value.detail }
    : null;
}

function parseEditedVideoAnswer(
  value: Record<string, unknown>,
): SubtitleExportAnswer | null {
  const form = "editedVideo";
  switch (value.kind) {
    case "ready": {
      const { number, videosWithoutSubtitles } = value;
      const subtitles = parseSubtitlesToSave(value);
      return subtitles === null || !isCount(number) || !isCount(videosWithoutSubtitles)
        ? null
        : { kind: "ready", form, number, ...subtitles, videosWithoutSubtitles };
    }
    case "refused":
      return isOneOf(EDITED_VIDEO_BLOCKS, value.reason)
        ? { kind: "refused", form, reason: value.reason }
        : null;
    case "startsFailed": {
      const failure = parseStartsFailure(value.failure);
      return failure === null ? null : { kind: "startsFailed", form, failure };
    }
    default:
      return null;
  }
}

function parseOriginalVideoAnswer(
  value: Record<string, unknown>,
): SubtitleExportAnswer | null {
  const form = "originalVideo";
  switch (value.kind) {
    case "ready": {
      const { number } = value;
      const subtitles = parseSubtitlesToSave(value);
      const facts = parseFileFacts(value);
      return subtitles === null || facts === null || !isCount(number)
        ? null
        : { kind: "ready", form, number, ...subtitles, ...facts };
    }
    case "refused":
      return isOneOf(ORIGINAL_VIDEO_BLOCKS, value.reason)
        ? { kind: "refused", form, reason: value.reason }
        : null;
    default:
      return null;
  }
}

function parseExportAnswer(
  { form }: SubtitleExportRequest,
  value: Record<string, unknown>,
): SubtitleExportAnswer | null {
  // An answer for another form does not answer the request.
  if (value.form !== form) {
    return null;
  }
  return form === "editedVideo"
    ? parseEditedVideoAnswer(value)
    : parseOriginalVideoAnswer(value);
}

function parseExportedAnswer(
  _request: SubtitlesExportedRequest,
  { kind }: Record<string, unknown>,
): SubtitlesExportedAnswer | null {
  return kind === "noted" || kind === "unknownExport" ? { kind } : null;
}

function parseImportAnswer(
  _request: SubtitleImportRequest,
  value: Record<string, unknown>,
): SubtitleImportAnswer | null {
  const { count, leftOut, reason } = value;
  switch (value.kind) {
    case "imported":
      return isCount(count) && isCount(leftOut)
        ? { kind: "imported", count, leftOut }
        : null;
    case "hasSubtitles": {
      const subtitles = parseSubtitlesToReplace(value);
      return isCount(count) && subtitles !== null
        ? { kind: "hasSubtitles", count, ...subtitles }
        : null;
    }
    case "refused":
      return isOneOf(SUBTITLE_IMPORT_BLOCKS, reason)
        ? { kind: "refused", reason }
        : null;
    default:
      return null;
  }
}

function parseEditAnswer(
  _request: SubtitleEditRequest,
  { kind, revision }: Record<string, unknown>,
): SubtitleEditAnswer | null {
  if (kind === "edited") {
    return isCount(revision) ? { kind, revision } : null;
  }
  return isOneOf(SUBTITLE_EDIT_BLOCKS, kind) ? { kind } : null;
}

function parseRecognizeAnswer(
  _request: SubtitleRecognizeRequest,
  { kind, reason }: Record<string, unknown>,
): SubtitleRecognizeAnswer | null {
  if (kind === "opened") {
    return { kind };
  }
  return kind === "refused" && isOneOf(SUBTITLE_RECOGNIZE_BLOCKS, reason)
    ? { kind, reason }
    : null;
}

const ANSWER_READERS: {
  readonly [K in Kind]: (
    request: Extract<SubtitlesRequest, { readonly kind: K }>,
    value: Record<string, unknown>,
  ) => SubtitlesAnswers[K] | null;
} = {
  export: parseExportAnswer,
  exported: parseExportedAnswer,
  import: parseImportAnswer,
  edit: parseEditAnswer,
  recognize: parseRecognizeAnswer,
};

/**
 * The answer of the JSON `value` to `request`, or null when it does not have the shape of an answer
 * to that request.
 */
export function parseSubtitlesAnswer<R extends SubtitlesRequest>(
  request: R,
  value: unknown,
): SubtitlesAnswerTo<R> | null {
  if (!isRecord(value)) {
    return null;
  }
  const read = ANSWER_READERS[request.kind] as (
    request: SubtitlesRequest,
    value: Record<string, unknown>,
  ) => SubtitlesAnswerTo<R> | null;
  return parseFailed(value) ?? read(request, value);
}
