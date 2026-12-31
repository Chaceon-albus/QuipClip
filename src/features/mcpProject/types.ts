/**
 * The requests and the results of the MCP tools that read the project of the main window.
 *
 * The rules of every result:
 *
 * - A PTS is a decimal string in the time base of the source of its clip, and a range is half open
 *   (ADR 002, ADR 052). A field in milliseconds is for display and for search, never an edit point.
 * - No result has a path, a file name, or the text of a diagnostic. A file is named by `mediaId`, which
 *   this module makes up. The clip and segment identifiers are the random ones of the session, because
 *   the open of a project replaces those of the file (ADR 072).
 * - Each list and each text has a limit.
 */

import { MAX_CUE_TEXT_CHARACTERS } from "@/features/speech/subtitles/text";
import type { WaveformPhase } from "@/features/waveform/store";
import type { WaveformFlags } from "@/features/waveform/types";
import type { EditPoint, Pts, Rational, TickCount } from "@/types/project";

/** The most items of one list in one result. A larger `limit` counts as this one. */
export const MCP_MAX_PAGE_ITEMS = 50;

/** The buckets of `get_waveform` with no `buckets`, and the most that it gives. */
export const MCP_DEFAULT_WAVEFORM_BUCKETS = 100;
export const MCP_MAX_WAVEFORM_BUCKETS = 200;

/**
 * The most UTF-16 units of the text of a cue. A character has two units at most, so each text that
 * `save_subtitles` takes is whole, and a match of a search is always in the text that it gives.
 */
export const MCP_MAX_CUE_TEXT = 2 * MAX_CUE_TEXT_CHARACTERS;
/** The most UTF-16 units of a tag of a stream. */
export const MCP_MAX_TAG_TEXT = 200;

/** The most Unicode code points of a query, as the `maxLength` of the tool schema counts them. */
export const MCP_MAX_QUERY_TEXT = 200;

export const MCP_READ_TOOLS = [
  "get_project",
  "read_transcript",
  "get_waveform",
] as const;

export type McpReadTool = (typeof MCP_READ_TOOLS)[number];

/**
 * The stable names of the refusals of a read.
 *
 * - `staleProject`: the project or its revision is not the one that the request names.
 * - `transcriptUnavailable`: the effective audio of the clip has no subtitles.
 * - `waveformUnavailable`: the effective audio has no envelope, and no job makes one, also while the job
 *   of another stream of the file ends. `waveformNotReady`: its job runs. `waveformFailed`: its job failed.
 * - `rangeOutOfBounds`: the range starts at or after the end of the envelope.
 */
export const MCP_READ_ERROR_CODES = [
  "invalidRequest",
  "staleProject",
  "clipNotFound",
  "transcriptUnavailable",
  "noAudio",
  "waveformUnavailable",
  "waveformNotReady",
  "waveformFailed",
  "rangeOutOfBounds",
  "readerDisposed",
] as const;

export type McpReadErrorCode = (typeof MCP_READ_ERROR_CODES)[number];

/** A part of a list: `limit` items from `offset`. */
export interface McpPageRequest {
  readonly offset: number;
  readonly limit: number;
}

export interface GetProjectRequest extends McpPageRequest {
  readonly tool: "get_project";
  /** The project and the revision that the caller expects, or null for any. */
  readonly projectId: string | null;
  readonly revision: number | null;
}

/** The fields of a request about one clip of a known revision. */
interface ClipRequest {
  readonly projectId: string;
  readonly revision: number;
  readonly clipId: string;
}

export interface ReadTranscriptRequest extends ClipRequest, McpPageRequest {
  readonly tool: "read_transcript";
  /** The text to find, with no regard to case, or null for all cues. */
  readonly query: string | null;
}

export interface GetWaveformRequest extends ClipRequest {
  readonly tool: "get_waveform";
  readonly startMs: number;
  readonly durationMs: number;
  readonly buckets: number;
}

export type McpReadRequest =
  GetProjectRequest | ReadTranscriptRequest | GetWaveformRequest;

/** The project and the revision that a result describes. */
export interface McpProjectVersion {
  /** Changes when the project closes and when another one opens. */
  readonly projectId: string;
  /** Only goes up, also with an Undo and with a change of the project. */
  readonly revision: number;
}

export interface McpList<T> {
  /** The count of the whole list. */
  readonly total: number;
  readonly items: readonly T[];
}

export type McpMediaKind = "video" | "audio";

export interface McpClip {
  readonly id: string;
  /** The place in the sequence, from 0. */
  readonly index: number;
  readonly mediaId: string;
  /** The range of the clip in its source. Null where the file does not state it. */
  readonly startPts: Pts | null;
  readonly endPts: Pts | null;
  /**
   * The place on the sequence. Null when it is not known. The duration is the difference of the two
   * rounded ends, so equal clips can differ by 1 ms, and the clips add up to `sequenceDurationMs`.
   */
  readonly sequenceStartMs: number | null;
  readonly durationMs: number | null;
  /** False when the duration is an estimate. */
  readonly exactDuration: boolean;
}

export interface McpAudioStream {
  /** The absolute index in the file. */
  readonly index: number;
  readonly codec: string | null;
  readonly sampleRate: number | null;
  readonly channels: number | null;
}

export interface McpListedAudioStream extends McpAudioStream {
  readonly default: boolean;
  readonly language: string | null;
  readonly title: string | null;
}

export interface McpVideoStream {
  readonly index: number;
  readonly codec: string;
  readonly width: number;
  readonly height: number;
  /** The clockwise turn, in degrees, that shows the picture upright. */
  readonly rotation: number;
  readonly averageFrameRate: Rational | null;
  readonly realFrameRate: Rational | null;
  /** True when the two rates differ, so a PTS does not follow from a frame number. */
  readonly variableFrameRate: boolean;
}

export interface McpMedia {
  readonly id: string;
  readonly kind: McpMediaKind;
  /** The time base of every PTS of the clips of this file, in seconds for one tick. */
  readonly timeBase: Rational;
  readonly startPts: Pts | null;
  readonly endPts: Pts | null;
  readonly durationTicks: TickCount | null;
  /** The pictures, or null for an audio file. */
  readonly video: McpVideoStream | null;
  readonly audioStreams: McpList<McpListedAudioStream>;
  /** The stream that the preview, the export, the subtitles and the envelope read (ADR 070). */
  readonly effectiveAudio: McpAudioStream | null;
  /** The subtitles of the effective audio. The count is null when it has none. */
  readonly subtitles: { readonly available: boolean; readonly cueCount: number | null };
  /** The envelope of the effective audio. The length and the flags are null until it is ready. */
  readonly waveform: {
    readonly status: WaveformPhase;
    readonly lengthMs: number | null;
    readonly flags: WaveformFlags | null;
  };
}

export interface McpSegment {
  readonly id: string;
  /** The place in the export order, from 0 (ADR 066). */
  readonly index: number;
  readonly name: string | null;
  /** The first frame of the segment. */
  readonly start: EditPoint;
  /** The first point after the segment. It can be on a later clip than `start`. */
  readonly end: EditPoint;
  readonly durationMs: number | null;
  readonly selected: boolean;
}

export interface McpPlayback {
  readonly isPlaying: boolean;
  /**
   * The frame that the preview confirmed, or null while the preview is not ready, while a seek runs,
   * while the clip changes, and for a file with no exact position (ADR 003).
   */
  readonly position: EditPoint | null;
}

/**
 * The value of `get_project`. `offset` and `limit` apply to the clips, the media and the segments at
 * the same time. The media are in the order of their first clip, so the file of a clip is on the page of
 * that clip or on an earlier one.
 *
 * The revision covers the clips, the media facts, the segments and the subtitles. The selection, the
 * pending In, the playback and the state of an envelope are those of the moment of the read. They are no
 * edits, so they change with no new revision.
 */
export interface McpProjectSnapshot extends McpProjectVersion {
  /** Null for a project with no clip. */
  readonly kind: McpMediaKind | null;
  readonly offset: number;
  /** The offset of the next page of the longest list, or null on the last page. */
  readonly nextOffset: number | null;
  readonly clips: McpList<McpClip>;
  readonly media: McpList<McpMedia>;
  /** The segments of the export, in the export order. */
  readonly segments: McpList<McpSegment>;
  readonly sequenceDurationMs: number | null;
  /** The sum of the lengths of all segments of the export. */
  readonly programDurationMs: number | null;
  readonly selection: {
    readonly selectedCount: number;
    /** The one selected segment, or null for none and for several. */
    readonly currentSegmentId: string | null;
  };
  readonly pendingIn: EditPoint | null;
  readonly playback: McpPlayback;
}

export interface McpCue {
  /** The place among all cues of the subtitles, from 0. */
  readonly index: number;
  /** Milliseconds from the start PTS of the file (ADR 091), not from the start of the sequence. */
  readonly startMs: number;
  readonly endMs: number;
  readonly text: string;
  /** True when the text is longer than the limit. */
  readonly truncated: boolean;
}

export interface McpTranscript extends McpProjectVersion {
  readonly clipId: string;
  /** The effective audio stream, or null for imported subtitles of a file with no audio. */
  readonly audioStreamIndex: number | null;
  /** The count of all cues, also with a query. */
  readonly cueCount: number;
  readonly offset: number;
  readonly nextOffset: number | null;
  /** The cues that the query finds, or all cues. */
  readonly cues: McpList<McpCue>;
}

export interface McpWaveformBucket {
  /** Milliseconds from the start PTS of the file, as the times of a cue. */
  readonly startMs: number;
  readonly endMs: number;
  /** The highest peak and the highest RMS of 10 ms in the range, in dBFS. Null for silence. */
  readonly peakDbfs: number | null;
  readonly rmsDbfs: number | null;
}

export interface McpWaveform extends McpProjectVersion {
  readonly clipId: string;
  readonly audioStreamIndex: number;
  /** The range that the buckets cover: that of the request, on whole 10 ms, up to the end. */
  readonly startMs: number;
  readonly endMs: number;
  /** The length of the whole envelope. */
  readonly lengthMs: number;
  readonly flags: WaveformFlags;
  readonly buckets: readonly McpWaveformBucket[];
}

export type McpReadValue = McpProjectSnapshot | McpTranscript | McpWaveform;

export type McpReadResult<T extends object = McpReadValue> =
  | { readonly ok: true; readonly value: T }
  | { readonly ok: false; readonly error: McpReadErrorCode };
