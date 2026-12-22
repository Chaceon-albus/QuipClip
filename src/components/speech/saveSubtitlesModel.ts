/**
 * What Save Subtitles can save, and the request of each form of the file (ADR 091, "Save
 * Subtitles").
 *
 * The form `originalVideo` saves all cues of one video, with the times of that video. Its videos
 * are the sources of the clips on the timeline that have a result with a cue, each one once, in
 * the order of their first clips. The item of the File menu of the title bar and the button of the
 * Recognize Speech dialog are enabled by the same list.
 *
 * A player counts from the start of the container, and a cue counts from the first video frame. So
 * the form adds one offset to the two times of each cue (`originalVideoOffsetMs`).
 *
 * The module has no React, DOM or store dependency.
 */

import type { AudioStreamOverride } from "@/features/media/audioStream";
import type { ImportMediaResult } from "@/features/media/types";
import { resultOfSource } from "@/features/speech/result/result";
import type { SpeechRecognitionResult } from "@/features/speech/result/types";
import { subtitleFileNameFor } from "@/features/speech/subtitles/fileName";
import type { SaveSubtitlesRequest } from "@/features/speech/subtitles/types";
import { ptsToBigInt } from "@/lib/time";
import type { Clip, Rational } from "@/types/project";

/** The forms of the file. */
export type SubtitleForm = "originalVideo";

/** The form that the dialog selects at its open. */
export const DEFAULT_SUBTITLE_FORM: SubtitleForm = "originalVideo";

/** A video on the timeline that has a result with a cue. */
export interface SubtitledVideo {
  readonly sourceId: string;
  /** The name of the file of the video. */
  readonly name: string;
  /** The result that the source has now. It has a cue. */
  readonly result: SpeechRecognitionResult;
  /** The start time of the container (`formatStartTime` of the probe), or null. */
  readonly formatStartTime: Rational | null;
}

/** The facts of the stores that decide the videos. */
export interface SubtitledVideoFacts {
  /** The clips of the timeline, in their order. */
  readonly clips: readonly Pick<Clip, "sourceId">[];
  /** The imported media of the sources, by source ID. */
  readonly sources: Readonly<Record<string, ImportMediaResult>>;
  readonly audioOverrides: Readonly<Record<string, AudioStreamOverride>>;
  readonly results: ReadonlyMap<string, SpeechRecognitionResult>;
}

/** The videos on the timeline that have a result with a cue. See the module comment. */
export function subtitledVideosOf(facts: SubtitledVideoFacts): SubtitledVideo[] {
  const videos: SubtitledVideo[] = [];
  const seen = new Set<string>();
  for (const { sourceId } of facts.clips) {
    if (seen.has(sourceId)) {
      continue;
    }
    seen.add(sourceId);
    const media = facts.sources[sourceId];
    const result = resultOfSource(facts.results, media, facts.audioOverrides[sourceId]);
    if (media === undefined || result === null || result.cues.length === 0) {
      continue;
    }
    videos.push({
      sourceId,
      name: media.fileName,
      result,
      formatStartTime: media.probe.formatStartTime ?? null,
    });
  }
  return videos;
}

/**
 * The video that the form Original video saves: the video of `sourceId`, or the first one when
 * `sourceId` is null. Null when the list does not have that video, so a save never takes another
 * video than the one that the user chose.
 */
export function selectedVideoOf(
  videos: readonly SubtitledVideo[],
  sourceId: string | null,
): SubtitledVideo | null {
  return (
    (sourceId === null
      ? videos[0]
      : videos.find((video) => video.sourceId === sourceId)) ?? null
  );
}

/**
 * The offset of the form Original video, in whole milliseconds: the start of the video less the
 * start of the container, when the probe gives the start of the container and the difference is
 * more than 0, else 0.
 *
 * The difference is an exact rational, and the function rounds it once (ADR 002). A half rounds
 * up.
 */
export function originalVideoOffsetMs(
  video: Pick<SubtitledVideo, "formatStartTime"> & {
    readonly result: Pick<SpeechRecognitionResult, "videoStartPts" | "videoTimeBase">;
  },
): number {
  const { formatStartTime } = video;
  if (formatStartTime === null || formatStartTime.d <= 0) {
    return 0;
  }
  const { videoStartPts, videoTimeBase } = video.result;
  const containerDenominator = BigInt(formatStartTime.d);
  const videoDenominator = BigInt(videoTimeBase.d);
  const numerator =
    ptsToBigInt(videoStartPts) * BigInt(videoTimeBase.n) * containerDenominator -
    BigInt(formatStartTime.n) * videoDenominator;
  if (numerator <= 0n) {
    return 0;
  }
  const denominator = videoDenominator * containerDenominator;
  return Number((numerator * 2000n + denominator) / (denominator * 2n));
}

/** The request of the form Original video for `video`. */
function originalVideoRequest(video: SubtitledVideo): SaveSubtitlesRequest {
  const offsetMs = originalVideoOffsetMs(video);
  return {
    // The request keeps only the three keys of a cue that Rust takes.
    cues: video.result.cues.map(({ startMs, endMs, text }) => ({
      startMs: startMs + offsetMs,
      endMs: endMs + offsetMs,
      text,
    })),
    suggestedName: subtitleFileNameFor(video.name),
  };
}

/**
 * The request of `save_subtitles` for the form `form`, or null when the form has nothing to save.
 * `video` is the selected video (`selectedVideoOf`).
 */
export function saveSubtitlesRequestOf(
  form: SubtitleForm,
  video: SubtitledVideo | null,
): SaveSubtitlesRequest | null {
  switch (form) {
    case "originalVideo":
      return video === null ? null : originalVideoRequest(video);
  }
}
