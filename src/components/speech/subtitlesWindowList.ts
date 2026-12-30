/**
 * The list of the subtitle window (ADR 091, "The list"): the clips of the timeline that have a
 * result with a cue, in the order of the timeline, and the rows of each clip. The list also names
 * each video of the timeline, also a video with no subtitle, for the import, the export and the
 * recognition of the window (ADR 094, ADR 111).
 *
 * - `subtitleListFactsOf` reads the facts that decide the list. `sameSubtitleListFacts` compares
 *   two of them, so the main window sends a list only after a change that the list shows, or after
 *   the last list failed.
 * - `subtitleGroupsOf` makes the rows. The videos go into the list as the facts have them.
 * - `subtitleRowAt` finds the cue of a row, and `subtitleRowOf` the row of a cue.
 *
 * The label of a row is the start of the cue on the timeline, in the timecode format of the ruler.
 * Its rounding is the rounding of the jump: with an exact frame grid, the label names the nominal
 * start of the frame to which the jump goes (`cueStartOf`), and not the start of the cue. That
 * frame starts at or after the start of the cue when such a frame fits, and else it can start
 * before it. With no exact grid, the label is the time of the start of the cue. The format rounds
 * as it does for each position of the preview (`formatElapsedTimecode`): the frame that holds the
 * time, or the nearest millisecond.
 *
 * The timecode of the preview can differ from the label after the jump:
 *
 * - With a calibration, the preview shows the PTS of the frame on screen, which can differ from its
 *   nominal start by some milliseconds (ADR 022).
 * - With no calibration, the jump goes to the start of the cue on the approximate clock, and the
 *   preview shows that clock.
 *
 * The module has no React, DOM or store dependency.
 */

import {
  effectiveAudioStreamOf,
  type AudioStreamOverride,
} from "@/features/media/audioStream";
import type { ImportMediaResult } from "@/features/media/types";
import { numberOfSubtitles } from "@/features/speech/result/number";
import { resultOfSource } from "@/features/speech/result/result";
import type { SpeechRecognitionResult } from "@/features/speech/result/types";
import {
  MAX_SUBTITLE_ROWS,
  MAX_SUBTITLE_TEXT_CHARACTERS,
  type SubtitleGroup,
  type SubtitleRow,
  type SubtitleVideo,
} from "@/features/speech/subtitlesWindow";
import { videoLabelsOf, videoLabelText } from "@/features/speech/videoLabel";
import {
  clipStartSeconds,
  type VirtualTimeline,
} from "@/features/timeline/virtualTime";
import {
  formatElapsedTimecode,
  timecodePlaceholder,
  type TimecodeDisplay,
} from "@/lib/timecode";
import type { Clip } from "@/types/project";
import type { CurrentCue } from "@/components/preview/subtitleTextStep";
import { cueStartOf, type CueStartProbe } from "./subtitleCueStart";

/** The state of the stores that decides the list. */
export interface SubtitleListState {
  /** The clips of the timeline, in their order. */
  readonly clips: readonly Clip[];
  /** The clips on one axis, or null when the timeline has none. */
  readonly virtual: VirtualTimeline | null;
  /** The imported media of the sources, by source ID. */
  readonly sources: Readonly<Record<string, ImportMediaResult>>;
  readonly audioOverrides: Readonly<Record<string, AudioStreamOverride>>;
  readonly results: ReadonlyMap<string, SpeechRecognitionResult>;
  /** The timecode format of the ruler. */
  readonly display: TimecodeDisplay;
}

/** The facts of one clip of the list. */
export interface SubtitleClipFacts {
  readonly clipId: string;
  /** The name of the video above the rows, or null with one clip on the timeline. */
  readonly videoName: string | null;
  /** The start of the clip on the timeline in seconds, or null when it is not known. */
  readonly startSeconds: number | null;
  /** The probe of the source. */
  readonly probe: CueStartProbe;
  /** The result of the source. It has a cue. */
  readonly result: SpeechRecognitionResult;
}

/** The facts that decide the list. */
export interface SubtitleListFacts {
  readonly clips: readonly SubtitleClipFacts[];
  /**
   * Each video of the timeline once, in the order of the first clips. `hasSubtitles` comes from the
   * results and not from the rows, because a list that is too long leaves rows out.
   */
  readonly videos: readonly SubtitleVideo[];
  readonly display: TimecodeDisplay;
}

/** The function that gives a text of the catalog, for the names of the videos. */
export type TranslateVideoLabel = Parameters<typeof videoLabelText>[1];

/** The facts of the list in `state`, with the names in the language of `translate`. */
export function subtitleListFactsOf(
  state: SubtitleListState,
  translate: TranslateVideoLabel,
): SubtitleListFacts {
  const { clips, virtual, sources, audioOverrides, results, display } = state;
  // The result of each video that has a cue, by source ID.
  const subtitles = new Map<string, SpeechRecognitionResult>();
  const names = new Map<string, string>();
  // The videos that have an audio track, as the item Recognize Speech… of a clip needs one.
  const withAudio = new Set<string>();
  for (const [sourceId, label] of videoLabelsOf({ clips, sources })) {
    names.set(sourceId, videoLabelText(label, translate));
    const media = sources[sourceId];
    const override = audioOverrides[sourceId];
    if (effectiveAudioStreamOf(media.probe, override) !== null) {
      withAudio.add(sourceId);
    }
    const result = resultOfSource(results, media, override);
    if (result !== null && result.cues.length > 0) {
      subtitles.set(sourceId, result);
    }
  }
  return {
    display,
    videos: Array.from(names, ([sourceId, name]) => ({
      sourceId,
      name,
      hasSubtitles: subtitles.has(sourceId),
      canRecognize: withAudio.has(sourceId),
    })),
    clips: clips.flatMap(({ id, sourceId }): SubtitleClipFacts[] => {
      const media = sources[sourceId];
      const result = subtitles.get(sourceId);
      if (media === undefined || result === undefined) {
        return [];
      }
      return [
        {
          clipId: id,
          videoName: clips.length > 1 ? (names.get(sourceId) ?? null) : null,
          // The one clip of a timeline starts at 0, also when its length is not known.
          startSeconds:
            clips.length === 1
              ? 0
              : virtual === null
                ? null
                : clipStartSeconds(virtual, id),
          probe: media.probe,
          result,
        },
      ];
    }),
  };
}

function sameRational(
  a: { readonly n: number; readonly d: number } | null,
  b: { readonly n: number; readonly d: number } | null,
): boolean {
  return a === b || (a !== null && b !== null && a.n === b.n && a.d === b.d);
}

function sameDisplay(a: TimecodeDisplay, b: TimecodeDisplay): boolean {
  return a.format === "frames" && b.format === "frames"
    ? sameRational(a.rate, b.rate) && sameRational(a.videoTimeBase, b.videoTimeBase)
    : a.format === b.format;
}

/** True when the two facts give the same list. */
export function sameSubtitleListFacts(
  a: SubtitleListFacts,
  b: SubtitleListFacts,
): boolean {
  return (
    sameDisplay(a.display, b.display) &&
    a.clips.length === b.clips.length &&
    a.clips.every((clip, index) => {
      const other = b.clips[index];
      return (
        other !== undefined &&
        clip.clipId === other.clipId &&
        clip.videoName === other.videoName &&
        clip.startSeconds === other.startSeconds &&
        clip.probe === other.probe &&
        clip.result === other.result
      );
    }) &&
    a.videos.length === b.videos.length &&
    a.videos.every((video, index) => {
      const other = b.videos[index];
      return (
        other !== undefined &&
        video.sourceId === other.sourceId &&
        video.name === other.name &&
        video.hasSubtitles === other.hasSubtitles &&
        video.canRecognize === other.canRecognize
      );
    })
  );
}

/** The first `MAX_SUBTITLE_TEXT_CHARACTERS` code points of `text`. */
function cutText(text: string): string {
  // A text has no more code points than code units.
  if (text.length <= MAX_SUBTITLE_TEXT_CHARACTERS) {
    return text;
  }
  let end = 0;
  let characters = 0;
  // The iteration of a string goes by code points, so the cut divides no surrogate pair.
  for (const character of text) {
    if (characters === MAX_SUBTITLE_TEXT_CHARACTERS) {
      break;
    }
    characters += 1;
    end += character.length;
  }
  return text.slice(0, end);
}

/** The groups of a list, and whether rows are left out (`SubtitleList`). */
export interface SubtitleGroups {
  readonly groups: readonly SubtitleGroup[];
  readonly truncated: boolean;
}

/** The first `MAX_SUBTITLE_ROWS` rows of the list of `facts`, in their groups. */
export function subtitleGroupsOf({
  clips,
  display,
}: SubtitleListFacts): SubtitleGroups {
  const groups: SubtitleGroup[] = [];
  let room = MAX_SUBTITLE_ROWS;
  for (const { clipId, videoName, startSeconds, probe, result } of clips) {
    if (room === 0) {
      return { groups, truncated: true };
    }
    const cues = result.cues.slice(0, room);
    room -= cues.length;
    groups.push({
      clipId,
      subtitles: numberOfSubtitles(result),
      videoName,
      rows: cues.map((cue): SubtitleRow => ({
        startMs: cue.startMs,
        endMs: cue.endMs,
        label:
          startSeconds === null
            ? timecodePlaceholder(display)
            : formatElapsedTimecode(
                startSeconds + cueStartOf(cue, probe).labelSeconds,
                display,
              ),
        text: cutText(cue.text),
      })),
    });
    if (cues.length < result.cues.length) {
      return { groups, truncated: true };
    }
  }
  return { groups, truncated: false };
}

/** The row with the number `row` and its clip, or null when the list has no such row. */
export function subtitleRowAt(
  groups: readonly SubtitleGroup[],
  row: number,
): { readonly clipId: string; readonly row: SubtitleRow } | null {
  let index = row;
  for (const { clipId, rows } of groups) {
    const found = rows[index];
    if (found !== undefined) {
      return { clipId, row: found };
    }
    index -= rows.length;
  }
  return null;
}

/**
 * The number of the row of `current` in the list of `facts`, or null when the list has no such row:
 * the clip is not in it, it shows another result of the clip, or the list was cut before the row.
 */
export function subtitleRowOf(
  facts: SubtitleListFacts,
  groups: readonly SubtitleGroup[],
  { clipId, result, cue }: CurrentCue,
): number | null {
  let first = 0;
  for (const [index, group] of groups.entries()) {
    // The groups are in the order of the clips of the facts.
    if (group.clipId === clipId) {
      return facts.clips[index]?.result === result && cue < group.rows.length
        ? first + cue
        : null;
    }
    first += group.rows.length;
  }
  return null;
}
