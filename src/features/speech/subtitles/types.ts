/**
 * The wire types of the subtitle files (ADR 085, "Save Subtitles…"; ADR 094, "The files").
 *
 * - `save_subtitles`: a page sends the cues of the result of a source, the format of the file and a
 *   suggested file name. Rust opens the save dialog of the system on the window of that page, and
 *   writes the file at the path that the user chose. It adds the extension of the format when the
 *   chosen name does not end with it in any letter case. It answers with the path that it wrote.
 *   Rust writes the command in `src-tauri/src/commands/subtitles.rs`.
 * - `open_subtitle_file`: Rust opens the open dialog of the system on the window of the page, reads
 *   the file that the user chose, and answers with its name and its cues. Rust writes the command in
 *   `src-tauri/src/commands/subtitles/open.rs`.
 *
 * The page never sends a path.
 */

import type { SpeechEngine, SpeechLanguage } from "../types";

/**
 * The formats of a subtitle file: SubRip, and the JSON of QuipClip. They are the Rust
 * `SubtitleFormat`, in its order. `types.test.ts` reads the Rust enum.
 */
export const SUBTITLE_FORMATS = ["srt", "json"] as const;

export type SubtitleFormat = (typeof SUBTITLE_FORMATS)[number];

/**
 * The codes of a failed `save_subtitles`, as Rust sends them: the Rust `SubtitlesErrorCode`, in
 * its order. `types.test.ts` reads the Rust enum. `busy` is for a call while another save of the
 * application runs, from the open of its dialog to the end of its write (ADR 094).
 */
export const BACKEND_SUBTITLE_SAVE_ERROR_CODES = [
  "unsupportedTarget",
  "invalidRequest",
  "busy",
  "canceled",
  "permissionDenied",
  "writeFailed",
  "commandExecutionFailed",
] as const;

export type BackendSubtitleSaveErrorCode =
  (typeof BACKEND_SUBTITLE_SAVE_ERROR_CODES)[number];

/**
 * The codes of a failure of Save Subtitles. Each one has a message in the catalogs. They are the
 * codes of Rust but `canceled`, which the page does not show as a failure (`client.ts`), and two
 * codes that the page itself gives: `invalidResponse` for an answer of Rust of the wrong shape,
 * and `unknown` for a rejection that names no code of the command, as a refusal of the Tauri
 * layer does. `types.test.ts` compares the two lists.
 */
export const SUBTITLE_SAVE_FAILURE_CODES = [
  "unsupportedTarget",
  "invalidRequest",
  "busy",
  "permissionDenied",
  "writeFailed",
  "commandExecutionFailed",
  "invalidResponse",
  "unknown",
] as const;

export type SubtitleSaveFailureCode = (typeof SUBTITLE_SAVE_FAILURE_CODES)[number];

/** A failure of Save Subtitles: its code, and the untranslated diagnostic (ADR 011), or null. */
export interface SubtitleSaveFailure {
  readonly code: SubtitleSaveFailureCode;
  readonly detail: string | null;
}

/**
 * The codes of a failed `open_subtitle_file`, as Rust sends them: the Rust
 * `OpenSubtitleFileErrorCode`, in its order. `types.test.ts` reads the Rust enum.
 */
export const BACKEND_OPEN_SUBTITLE_FILE_ERROR_CODES = [
  "unsupportedTarget",
  "canceled",
  "readFailed",
  "fileTooLarge",
  "notText",
  "invalidFile",
  "newerVersion",
  "noSubtitles",
  "commandExecutionFailed",
] as const;

/**
 * The codes of a failure of the open of a subtitle file: the codes of Rust but `canceled`, and the
 * two codes of the page, as `SUBTITLE_SAVE_FAILURE_CODES` has them. `types.test.ts` compares the two
 * lists.
 */
export const OPEN_SUBTITLE_FILE_FAILURE_CODES = [
  "unsupportedTarget",
  "readFailed",
  "fileTooLarge",
  "notText",
  "invalidFile",
  "newerVersion",
  "noSubtitles",
  "commandExecutionFailed",
  "invalidResponse",
  "unknown",
] as const;

export type OpenSubtitleFileFailureCode =
  (typeof OPEN_SUBTITLE_FILE_FAILURE_CODES)[number];

/** A failed open: its code, and the untranslated diagnostic (ADR 011), or null. */
export interface OpenSubtitleFileFailure {
  readonly code: OpenSubtitleFileFailureCode;
  readonly detail: string | null;
}

/** One cue on the wire, as Rust reads and writes it. Rust refuses another key. */
export interface SubtitleCueWire {
  /** The start, in whole milliseconds, a safe integer of 0 or more. */
  readonly startMs: number;
  /** The end, in whole milliseconds. It is after the start. */
  readonly endMs: number;
  /** The text. A line feed starts a new line of the cue. */
  readonly text: string;
}

/** The part of a save that each format has. */
export interface SubtitlesToSave {
  /** The cues, in the order of their starts. They do not overlap. */
  readonly cues: readonly SubtitleCueWire[];
  /** The file name that the save dialog offers, or null for none. It is not a path. */
  readonly suggestedName: string | null;
}

/**
 * The facts of a video that a JSON file names, for people and scripts (ADR 094). An import does not
 * use them.
 */
export interface SubtitleFileFacts {
  /** The name of the file of the video. */
  readonly video: string;
  /** The engine of the recognition, or null for subtitles that come from a file. */
  readonly engine: SpeechEngine | null;
  /** The language of the recognition, or null for subtitles that come from a file. */
  readonly language: SpeechLanguage | null;
}

/**
 * The request of `save_subtitles`, as Rust decodes it. Rust refuses another key, and it refuses a
 * fact of the video in a request for SubRip, which has no place for it.
 */
export type SaveSubtitlesRequest =
  | ({ readonly format: "srt" } & SubtitlesToSave)
  | ({ readonly format: "json" } & SubtitlesToSave & SubtitleFileFacts);

/**
 * The request that saves the subtitles of one video in `format`. The request for SubRip leaves out
 * the facts of the video.
 */
export function saveRequestOfVideo(
  format: SubtitleFormat,
  { cues, suggestedName, video, engine, language }: SubtitlesToSave & SubtitleFileFacts,
): SaveSubtitlesRequest {
  switch (format) {
    case "srt":
      return { format, cues, suggestedName };
    case "json":
      return { format, cues, suggestedName, video, engine, language };
  }
}

/** The file that `open_subtitle_file` read. */
export interface OpenedSubtitleFile {
  /** The name of the file, without its folder. */
  readonly fileName: string;
  /**
   * The cues, at least one, in the order of their starts. They do not overlap. Their times are the
   * times of the file, which count from the start of the container.
   */
  readonly cues: readonly SubtitleCueWire[];
}
