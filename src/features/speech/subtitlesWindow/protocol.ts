/**
 * The JSON of the messages of the subtitle window: the writer of a list, and the checked readers of
 * a list, of the current row and of the jump and the action that the main window hears.
 * `requestProtocol.ts` has the readers of the requests and of their answers.
 *
 * A row is the array `[startMs, endMs, label, text]` in the JSON, because a list can have 100,000
 * rows. `src-tauri/src/commands/subtitles_window/list.rs` describes the form. Rust checks the
 * limits of a list before it stores it, so the reader here checks only the shape.
 */

import {
  MAX_SUBTITLE_ROWS,
  SUBTITLES_RECOGNITION_STEPS,
  SUBTITLES_SHORTCUT_ACTIONS,
  type CurrentSubtitle,
  type CurrentSubtitleMessage,
  type SubtitleGroup,
  type SubtitleJump,
  type SubtitleList,
  type SubtitleRow,
  type SubtitlesRecognition,
  type SubtitlesRecognitionStep,
  type SubtitlesShortcut,
  type SubtitlesShortcutAction,
  type SubtitleVideo,
} from "./types";

/** A row in the JSON of a list: the start, the end, the label and the text. */
export type WireSubtitleRow = readonly [
  startMs: number,
  endMs: number,
  label: string,
  text: string,
];

/** A list in the JSON that Rust reads and writes. */
export interface WireSubtitleList {
  readonly revision: number;
  readonly truncated: boolean;
  readonly groups: readonly {
    readonly clipId: string;
    readonly subtitles: number;
    readonly videoName: string | null;
    readonly rows: readonly WireSubtitleRow[];
  }[];
  readonly videos: readonly SubtitleVideo[];
}

const ACTIONS: ReadonlySet<unknown> = new Set(SUBTITLES_SHORTCUT_ACTIONS);
const RECOGNITION_STEPS: ReadonlySet<unknown> = new Set(SUBTITLES_RECOGNITION_STEPS);

function isRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === "object" && value !== null && !Array.isArray(value);
}

/** True for a whole number from 0 that the page reads exactly. */
function isCount(value: unknown): value is number {
  return Number.isSafeInteger(value) && (value as number) >= 0;
}

/** True for the number of a row that a list can have. */
function isRowNumber(value: unknown): value is number {
  return isCount(value) && value < MAX_SUBTITLE_ROWS;
}

function isAction(value: unknown): value is SubtitlesShortcutAction {
  return ACTIONS.has(value);
}

function isRecognitionStep(value: unknown): value is SubtitlesRecognitionStep {
  return RECOGNITION_STEPS.has(value);
}

/** The JSON of `list`. It takes only the named fields, because Rust refuses another key. */
export function encodeSubtitleList(list: SubtitleList): WireSubtitleList {
  return {
    revision: list.revision,
    truncated: list.truncated,
    groups: list.groups.map(({ clipId, subtitles, videoName, rows }) => ({
      clipId,
      subtitles,
      videoName,
      rows: rows.map(({ startMs, endMs, label, text }) => [
        startMs,
        endMs,
        label,
        text,
      ]),
    })),
    videos: list.videos.map(({ sourceId, name, hasSubtitles, canRecognize }) => ({
      sourceId,
      name,
      hasSubtitles,
      canRecognize,
    })),
  };
}

/** The JSON of `current`. It takes only the named fields, as `encodeSubtitleList` does. */
export function encodeCurrentSubtitle({
  revision,
  row,
  recognition,
  sequence,
}: CurrentSubtitleMessage): CurrentSubtitleMessage {
  return {
    revision,
    row,
    recognition:
      recognition === null
        ? null
        : {
            name: recognition.name,
            step: recognition.step,
            percent: recognition.percent,
          },
    sequence,
  };
}

function parseRow(value: unknown): SubtitleRow | null {
  if (!Array.isArray(value) || value.length !== 4) {
    return null;
  }
  const [startMs, endMs, label, text] = value as unknown[];
  if (
    !isCount(startMs) ||
    !isCount(endMs) ||
    typeof label !== "string" ||
    typeof text !== "string"
  ) {
    return null;
  }
  return { startMs, endMs, label, text };
}

function parseGroup(value: unknown): SubtitleGroup | null {
  if (!isRecord(value) || !Array.isArray(value.rows) || value.rows.length === 0) {
    return null;
  }
  const { clipId, subtitles, videoName } = value;
  if (
    typeof clipId !== "string" ||
    !isCount(subtitles) ||
    (videoName !== null && typeof videoName !== "string")
  ) {
    return null;
  }
  const rows: SubtitleRow[] = [];
  for (const item of value.rows as unknown[]) {
    const row = parseRow(item);
    if (row === null) {
      return null;
    }
    rows.push(row);
  }
  return { clipId, subtitles, videoName, rows };
}

function parseVideo(value: unknown): SubtitleVideo | null {
  if (
    !isRecord(value) ||
    typeof value.sourceId !== "string" ||
    typeof value.name !== "string" ||
    typeof value.hasSubtitles !== "boolean" ||
    typeof value.canRecognize !== "boolean"
  ) {
    return null;
  }
  const { sourceId, name, hasSubtitles, canRecognize } = value;
  return { sourceId, name, hasSubtitles, canRecognize };
}

/** The list of the JSON `value`, or null when it does not have the shape of a list. */
export function parseSubtitleList(value: unknown): SubtitleList | null {
  if (
    !isRecord(value) ||
    !isCount(value.revision) ||
    typeof value.truncated !== "boolean" ||
    !Array.isArray(value.groups) ||
    !Array.isArray(value.videos)
  ) {
    return null;
  }
  const groups: SubtitleGroup[] = [];
  for (const item of value.groups as unknown[]) {
    const group = parseGroup(item);
    if (group === null) {
      return null;
    }
    groups.push(group);
  }
  const videos: SubtitleVideo[] = [];
  for (const item of value.videos as unknown[]) {
    const video = parseVideo(item);
    if (video === null) {
      return null;
    }
    videos.push(video);
  }
  return { revision: value.revision, truncated: value.truncated, groups, videos };
}

/** The recognition of the JSON `value`, or null when it does not have the shape of one. */
function parseRecognition(value: unknown): SubtitlesRecognition | null {
  if (!isRecord(value)) {
    return null;
  }
  const { name, step, percent } = value;
  if (
    typeof name !== "string" ||
    !isRecognitionStep(step) ||
    (percent !== null && (!isCount(percent) || percent > 100))
  ) {
    return null;
  }
  return { name, step, percent };
}

/**
 * The answer of `read_current_subtitle`, or null when no list can have that row, or when the recognition
 * has another shape.
 */
export function parseCurrentSubtitle(value: unknown): CurrentSubtitle | null {
  if (
    !isRecord(value) ||
    !isCount(value.revision) ||
    (value.row !== null && !isRowNumber(value.row))
  ) {
    return null;
  }
  const recognition = parseRecognition(value.recognition);
  return recognition === null && value.recognition !== null
    ? null
    : { revision: value.revision, row: value.row, recognition };
}

/** The payload of `subtitles-window:jump`, or null when no list can have that row. */
export function parseSubtitleJump(value: unknown): SubtitleJump | null {
  if (!isRecord(value) || !isCount(value.revision) || !isRowNumber(value.row)) {
    return null;
  }
  return { revision: value.revision, row: value.row };
}

/** The payload of `subtitles-window:shortcut`, or null when it does not have its shape. */
export function parseSubtitlesShortcut(value: unknown): SubtitlesShortcut | null {
  if (
    !isRecord(value) ||
    !isAction(value.action) ||
    typeof value.repeat !== "boolean"
  ) {
    return null;
  }
  return { action: value.action, repeat: value.repeat };
}
