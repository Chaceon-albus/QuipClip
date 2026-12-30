/**
 * The types of the messages of the subtitle window (ADR 091, "The messages").
 *
 * The main window makes the list and sends it to Rust, with the row of the current subtitle, and
 * the page of the subtitle window reads the two from there. Rust writes the commands in
 * `src-tauri/src/commands/subtitles_window.rs`, and its module `list` describes the JSON of a list.
 * `protocol.ts` converts between that JSON and the types here.
 *
 * `requests.ts` has the types of the requests of the subtitle window and of their answers.
 */

/**
 * The most rows of one list. Rust refuses a longer list, so the main window cuts the list and sets
 * `truncated`. `types.test.ts` reads the number of Rust.
 */
export const MAX_SUBTITLE_ROWS = 100_000;

/**
 * The most characters of the text of one row. A character is a code point, as Rust counts it, not a
 * UTF-16 code unit. Rust refuses a longer text, so the main window cuts the text. The cut must not
 * divide a surrogate pair, because Rust cannot read half of one. `types.test.ts` reads the number
 * of Rust.
 */
export const MAX_SUBTITLE_TEXT_CHARACTERS = 1_000;

/** One subtitle of the list. */
export interface SubtitleRow {
  /** The start of the cue, in whole milliseconds from the start PTS of the video. */
  readonly startMs: number;
  /** The end of the cue, in whole milliseconds from the start PTS of the video. */
  readonly endMs: number;
  /** The start of the cue on the timeline, as text in the timecode format of the ruler. */
  readonly label: string;
  /** The text of the cue. A line feed starts a new line. */
  readonly text: string;
}

/**
 * The rows of one clip, at least one. The `clipId` and the `subtitles` of the group with the
 * `startMs` and the `endMs` of a row identify a cue, also in a later list (`SubtitleCueName`).
 */
export interface SubtitleGroup {
  readonly clipId: string;
  /**
   * The number of the subtitles that the clip has now, from 1 (ADR 095, "The same cue"). Each
   * recognition and each import gives another number, and an edit keeps it. So a cue of another audio
   * track that has the same times is another cue.
   */
  readonly subtitles: number;
  /** The name of the video above the rows, or null when the window shows no name. */
  readonly videoName: string | null;
  readonly rows: readonly SubtitleRow[];
}

/**
 * What names one cue in each list that has it: the clip, the number of its subtitles, the start and
 * the end (ADR 095, "The same cue"). The text is no part of it, because an edit changes the text. The
 * label is none either: it changes with the place of the clip and with the timecode format.
 */
export interface SubtitleCueName {
  readonly clipId: string;
  readonly subtitles: number;
  readonly startMs: number;
  readonly endMs: number;
}

/** One video of the timeline, for the bar and the guide of the subtitle window (ADR 094, ADR 111). */
export interface SubtitleVideo {
  readonly sourceId: string;
  /** The name that the Save Subtitles dialog shows. It tells the videos of the timeline apart. */
  readonly name: string;
  /** True when the video has a result with a cue, also when `truncated` left its rows out. */
  readonly hasSubtitles: boolean;
  /** True when the video has an audio track that a recognition can read (ADR 111). */
  readonly canRecognize: boolean;
}

/** The list of the subtitle window. */
export interface SubtitleList {
  /**
   * A number of microseconds since the Unix epoch. Each list of the main window has a higher one
   * than the list before it.
   */
  readonly revision: number;
  /** True when the main window left out rows because of `MAX_SUBTITLE_ROWS`. */
  readonly truncated: boolean;
  /** The clips that have a result with a cue, in the order of the timeline. */
  readonly groups: readonly SubtitleGroup[];
  /**
   * Each video of the timeline once, in the order of the first clips, also a video with no subtitle
   * (ADR 094).
   */
  readonly videos: readonly SubtitleVideo[];
}

/**
 * The steps of a recognition that runs (ADR 111): the Rust `SubtitlesRecognitionStep`, in its order.
 * `types.test.ts` reads the Rust enum.
 */
export const SUBTITLES_RECOGNITION_STEPS = [
  "starting",
  "readingAudio",
  "checkingAudio",
  "recognizing",
  "canceling",
] as const;

export type SubtitlesRecognitionStep = (typeof SUBTITLES_RECOGNITION_STEPS)[number];

/** The recognition that runs, as the subtitle window shows it (ADR 111). */
export interface SubtitlesRecognition {
  /** The name of the file. */
  readonly name: string;
  readonly step: SubtitlesRecognitionStep;
  /** The whole percent of the step, or null for a step with no percent. */
  readonly percent: number | null;
}

/**
 * The row of the current subtitle (ADR 091, "The current subtitle"), and the recognition that runs (ADR
 * 111, "The progress goes with the current row").
 */
export interface CurrentSubtitle {
  /** The revision of the list that has the row. */
  readonly revision: number;
  /** The number of the row, as in `SubtitleJump`, or null with no current subtitle. */
  readonly row: number | null;
  /** The recognition that runs, or null with none. It belongs to this revision or to a newer one. */
  readonly recognition: SubtitlesRecognition | null;
}

/** The message of the main window with a current row. */
export interface CurrentSubtitleMessage extends CurrentSubtitle {
  /**
   * The number of the message, which rises with each one. Rust keeps the message with the highest number,
   * because the IPC can send an old message again after a newer one.
   */
  readonly sequence: number;
}

/** A jump to the subtitle of a row. */
export interface SubtitleJump {
  /** The revision of the list that shows the row. */
  readonly revision: number;
  /** The number of the row: it counts the rows of all groups in their order, from 0. */
  readonly row: number;
}

/**
 * The actions of the key table that the subtitle window sends to the main window: the Rust
 * `SubtitlesShortcutAction`, in its order. `types.test.ts` reads the Rust enum, and compares the
 * names with the key table.
 */
export const SUBTITLES_SHORTCUT_ACTIONS = [
  "togglePlayback",
  "markIn",
  "markOut",
  "undo",
  "redo",
  "stepOrJumpBack",
  "stepOrJumpForward",
  "stepBackOneFrame",
  "stepForwardOneFrame",
  "stepBackTenFrames",
  "stepForwardTenFrames",
  "jumpBackOneSecond",
  "jumpForwardOneSecond",
  "jumpBackThirtySeconds",
  "jumpForwardThirtySeconds",
] as const;

export type SubtitlesShortcutAction = (typeof SUBTITLES_SHORTCUT_ACTIONS)[number];

/** One key press of the subtitle window, for the main window. */
export interface SubtitlesShortcut {
  readonly action: SubtitlesShortcutAction;
  /** True when the key press repeats a held key. */
  readonly repeat: boolean;
}

/**
 * The codes of a refused command, as Rust sends them: the Rust `SubtitlesWindowErrorCode`, in its
 * order. `types.test.ts` reads the Rust enum. `noAnswer` is for a request that the main window did
 * not take in time (ADR 094, "The requests to the main window").
 */
export const BACKEND_SUBTITLES_WINDOW_ERROR_CODES = [
  "unsupportedTarget",
  "invalidRequest",
  "superseded",
  "closed",
  "windowUnavailable",
  "noAnswer",
] as const;

/**
 * The codes of a failure of a command: the codes of Rust, and two codes that the page itself gives.
 * `invalidResponse` is for an answer of Rust of the wrong shape. `unknown` is for a rejection that
 * names no code of the commands, as a refusal of the Tauri layer does.
 */
export const SUBTITLES_WINDOW_FAILURE_CODES = [
  ...BACKEND_SUBTITLES_WINDOW_ERROR_CODES,
  "invalidResponse",
  "unknown",
] as const;

export type SubtitlesWindowFailureCode =
  (typeof SUBTITLES_WINDOW_FAILURE_CODES)[number];

/** A failed command: its code, and the untranslated diagnostic (ADR 011), or null. */
export interface SubtitlesWindowFailure {
  readonly code: SubtitlesWindowFailureCode;
  readonly detail: string | null;
}
