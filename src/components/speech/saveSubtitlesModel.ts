/**
 * What Save Subtitles can save, the form that its dialog selects, and the request of each form of
 * the file (ADR 091, "Save Subtitles"). An export of the subtitle window makes its cues with the same
 * functions (ADR 094).
 *
 * The form `editedVideo` saves the cues inside the marked segments, with the times of the export.
 * `editedVideoChoiceOf` says whether the dialog can offer it now, or why not. Its cues need the
 * starts of the pieces, which Rust gives after the click on Save (`editedVideoRequest`).
 *
 * The form `originalVideo` saves all cues of one video, with the times of that video. Its videos
 * are the sources of the clips on the timeline that have a result with a cue, each one once, in
 * the order of their first clips. The item of the File menu of the title bar and the button of the
 * Recognize Speech dialog are enabled by the same list.
 *
 * A player counts from the start of the container, and a cue counts from the first video frame. So
 * the form `originalVideo` adds one offset to the two times of each cue (`originalVideoOffsetMs`).
 * An import of a file subtracts the same offset (`importSubtitlesModel.ts`).
 *
 * Each form also gives the facts of the subtitles that its file has (`ExportedSubtitles`), from the same
 * moment as its cues. After the write of the file, they tell which changes of the user a file has now
 * (ADR 095, "The changes that no file has").
 *
 * The module has no React, DOM or store dependency.
 */

import type { AudioStreamOverride } from "@/features/media/audioStream";
import type { ImportMediaResult } from "@/features/media/types";
import {
  cuesInEditedVideo,
  editedVideoCues,
  editedVideoParts,
  type EditedVideoBlock,
  type EditedVideoPart,
  type EditedVideoPiece,
} from "@/features/speech/editedVideo";
import type { PieceStartsRequest } from "@/features/speech/pieceStarts/types";
import { firstResultOf } from "@/features/speech/result/number";
import { resultOfSource } from "@/features/speech/result/result";
import type { SpeechRecognitionResult } from "@/features/speech/result/types";
import type { ExportedSubtitles } from "@/features/speech/result/unexported";
import { subtitleFileNameFor } from "@/features/speech/subtitles/fileName";
import {
  saveRequestOfVideo,
  type SaveSubtitlesRequest,
  type SubtitleFileFacts,
  type SubtitleFormat,
  type SubtitlesToSave,
} from "@/features/speech/subtitles/types";
import { videoLabelsOf, type VideoLabel } from "@/features/speech/videoLabel";
import { ptsToBigInt } from "@/lib/time";
import type { Clip, Rational } from "@/types/project";
import type { EditedVideoNow } from "./editedVideoRequest";

/** The forms of the file, in the order in which the dialog shows them. */
export const SUBTITLE_FORMS = ["editedVideo", "originalVideo"] as const;

export type SubtitleForm = (typeof SUBTITLE_FORMS)[number];

/** A video on the timeline that has a result with a cue. */
export interface SubtitledVideo {
  readonly sourceId: string;
  /** The name of the file of the video. */
  readonly name: string;
  /** The label that tells the video apart from the other videos on the timeline. */
  readonly label: VideoLabel;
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

/** The result that each source on the timeline has now, by source ID, also a result with no cue. */
export function sourceResultsOf(
  facts: SubtitledVideoFacts,
): ReadonlyMap<string, SpeechRecognitionResult> {
  const results = new Map<string, SpeechRecognitionResult>();
  for (const { sourceId } of facts.clips) {
    const result = resultOfSource(
      facts.results,
      facts.sources[sourceId],
      facts.audioOverrides[sourceId],
    );
    if (result !== null) {
      results.set(sourceId, result);
    }
  }
  return results;
}

/** The videos on the timeline that have a result with a cue. See the module comment. */
export function subtitledVideosOf(facts: SubtitledVideoFacts): SubtitledVideo[] {
  const videos: SubtitledVideo[] = [];
  const seen = new Set<string>();
  const labels = videoLabelsOf(facts);
  const results = sourceResultsOf(facts);
  for (const { sourceId } of facts.clips) {
    if (seen.has(sourceId)) {
      continue;
    }
    seen.add(sourceId);
    const media = facts.sources[sourceId];
    const label = labels.get(sourceId);
    const result = results.get(sourceId);
    if (label === undefined || result === undefined || result.cues.length === 0) {
      continue;
    }
    videos.push({
      sourceId,
      name: media.fileName,
      label,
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

/**
 * The subtitles of the form Original video for `video`: the cues with the times of the file, the name
 * that the save dialog of the system suggests for `format`, and the facts that a JSON file names.
 */
export function originalVideoSubtitles(
  video: SubtitledVideo,
  format: SubtitleFormat,
): SubtitlesToSave & SubtitleFileFacts {
  const offsetMs = originalVideoOffsetMs(video);
  return {
    // The request keeps only the three keys of a cue that Rust takes.
    cues: video.result.cues.map(({ startMs, endMs, text }) => ({
      startMs: startMs + offsetMs,
      endMs: endMs + offsetMs,
      text,
    })),
    suggestedName: subtitleFileNameFor(video.name, format),
    // The name of the file, not the label of the video (ADR 094).
    video: video.name,
    engine: video.result.engine,
    language: video.result.language,
  };
}

/** The request of the form Original video for `video`, as a file of `format`. */
export function originalVideoRequest(
  video: SubtitledVideo,
  format: SubtitleFormat,
): SaveSubtitlesRequest {
  return saveRequestOfVideo(format, originalVideoSubtitles(video, format));
}

/** The subtitles that a file of the form Original video for `video` has: all of its result. */
export function exportedOriginalVideo({
  result,
}: Pick<SubtitledVideo, "result">): readonly ExportedSubtitles[] {
  return [{ result, covered: null }];
}

/** What the dialog can do with the form Edited video now. */
export type EditedVideoChoice = {
  /**
   * The number of the videos of the marked segments that have no result with a cue. It is known for
   * each reason of a blocked choice, because it needs no preset.
   */
  readonly videosWithoutSubtitles: number;
} & (
  | { readonly kind: "blocked"; readonly reason: EditedVideoBlock }
  | {
      readonly kind: "ready";
      /** The request of `export_piece_starts`. */
      readonly scope: PieceStartsRequest;
      /** The parts of the cues in the pieces of `scope` (`editedVideoParts`). Never empty. */
      readonly parts: readonly EditedVideoPart[];
      /** The subtitles that the file has (`exportedEditedVideo`). */
      readonly exported: readonly ExportedSubtitles[];
    }
);

/**
 * The subtitles that a file of the form Edited video for `pieces` has. `results` holds the result of
 * each source that has one, by source ID.
 *
 * The steps of the edited video run over the first results here. So a subtitle that the user deleted
 * counts when the file would have it without the deletion.
 */
function exportedEditedVideo(
  pieces: readonly EditedVideoPiece[],
  results: ReadonlyMap<string, SpeechRecognitionResult>,
): readonly ExportedSubtitles[] {
  const covered = cuesInEditedVideo(
    pieces,
    new Map([...results].map(([id, result]) => [id, firstResultOf(result)])),
  );
  // Two sources of one file have one result.
  const inPieces = new Set(pieces.map(({ sourceId }) => results.get(sourceId)));
  return [...inPieces]
    .filter((result) => result !== undefined)
    .map((result) => ({ result, covered }));
}

/**
 * What the dialog can do with the edited video `edited`. `results` holds the result of each source on
 * the timeline that has one (`sourceResultsOf`), from the same moment.
 */
export function editedVideoChoiceOf(
  { segmentCount, sourceIds, presetState, scope, pieces }: EditedVideoNow,
  results: ReadonlyMap<string, SpeechRecognitionResult>,
): EditedVideoChoice {
  const videosWithoutSubtitles = sourceIds.filter(
    (id) => (results.get(id)?.cues.length ?? 0) === 0,
  ).length;
  const blocked = (reason: EditedVideoBlock): EditedVideoChoice => ({
    kind: "blocked",
    reason,
    videosWithoutSubtitles,
  });
  if (segmentCount === 0) {
    return blocked("noSegments");
  }
  switch (presetState) {
    case "loading":
      return blocked("loadingSettings");
    case "failed":
      return blocked("settingsFailed");
    case "none":
      return blocked("noPreset");
    case "ready":
      break;
  }
  if (scope === null || pieces === null) {
    return blocked("noScope");
  }
  const parts = editedVideoParts(pieces, results);
  return parts.length === 0
    ? blocked("noSubtitles")
    : {
        kind: "ready",
        scope,
        parts,
        exported: exportedEditedVideo(pieces, results),
        videosWithoutSubtitles,
      };
}

/**
 * The request of the form Edited video for `parts`. `starts` holds the start of each piece, as
 * `export_piece_starts` gives them for the scope of the same choice. This form is always SubRip
 * (ADR 094).
 */
export function editedVideoRequest(
  parts: readonly EditedVideoPart[],
  starts: readonly number[],
  suggestedName: string | null,
): SaveSubtitlesRequest {
  return { format: "srt", cues: editedVideoCues(parts, starts), suggestedName };
}

/** What Save Subtitles can save now: the facts of each form, from one read of the stores. */
export interface SaveSubtitlesOffer {
  readonly editedVideo: EditedVideoChoice;
  /** The videos of the form Original video (`subtitledVideosOf`). */
  readonly videos: readonly SubtitledVideo[];
}

/** True when the dialog can offer `form`. The other forms are disabled. */
export function isFormEnabled(form: SubtitleForm, offer: SaveSubtitlesOffer): boolean {
  switch (form) {
    case "editedVideo":
      return offer.editedVideo.kind === "ready";
    case "originalVideo":
      return offer.videos.length > 0;
  }
}

/**
 * The form that the dialog selects: the choice of the user (`chosen`) while the dialog can offer
 * it. With no choice, or when the choice is disabled, it is Edited video when it is enabled, and
 * Original video otherwise.
 */
export function selectedFormOf(
  chosen: SubtitleForm | null,
  offer: SaveSubtitlesOffer,
): SubtitleForm {
  if (chosen !== null && isFormEnabled(chosen, offer)) {
    return chosen;
  }
  return isFormEnabled("editedVideo", offer) ? "editedVideo" : "originalVideo";
}
