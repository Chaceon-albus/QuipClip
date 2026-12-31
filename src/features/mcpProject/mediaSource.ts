/**
 * The source file of a clip, for the media decoder of Rust.
 *
 * `resolve_media` is no tool. QuipClip itself makes the request after it checked the access to the
 * media, and no client can send it. Its answer has the path of the file, so it goes only to Rust, as the
 * answer of its request. These types stay out of `types.ts`, whose results have no path.
 */

import type { Pts, Rational } from "@/types/project";
import { copyRational } from "./bounds";
import { clipAudioOf, type McpProjectStores } from "./stores";
import type { McpProjectVersion, McpReadResult } from "./types";

export const RESOLVE_MEDIA = "resolve_media";

export interface ResolveMediaRequest {
  readonly tool: typeof RESOLVE_MEDIA;
  readonly projectId: string;
  readonly revision: number;
  readonly clipId: string;
}

/** The facts of the import, which Rust compares with the file before it decodes. */
export interface McpMediaSource {
  readonly path: string;
  readonly size: number;
  readonly mtime: number;
  /** The time base of the two PTS. In an audio file, it is that of the preferred audio stream. */
  readonly timeBase: Rational;
  /** The start of the file, from which the times of a request count, as those of a cue do. */
  readonly startPts: Pts | null;
  readonly endPts: Pts | null;
  readonly formatStartTime: Rational | null;
  /** The absolute index of the pictures, or null for an audio file. */
  readonly videoStreamIndex: number | null;
  /** The absolute index of the effective audio (ADR 070), or null for a file with no audio. */
  readonly audioStreamIndex: number | null;
  /** True for an MPEG-TS, where FFmpeg calculates the times of most audio frames (ADR 098). */
  readonly mpegTs: boolean;
}

export interface McpResolvedMedia extends McpProjectVersion {
  readonly source: McpMediaSource;
}

/** Finds the source of one clip. It reads no file and changes nothing. */
export function resolveMedia(
  stores: McpProjectStores,
  version: McpProjectVersion,
  { clipId }: ResolveMediaRequest,
): McpReadResult<McpResolvedMedia> {
  const audio = clipAudioOf(stores, clipId);
  const source =
    audio === null
      ? undefined
      : stores.timeline.getState().sequenceSources[audio.sourceId];
  if (audio === null || source === undefined) {
    return { ok: false, error: "clipNotFound" };
  }
  const { path, size, mtime, probe } = audio.media;
  const formatStartTime = probe.formatStartTime ?? null;
  return {
    ok: true,
    value: {
      ...version,
      source: {
        path,
        size,
        mtime,
        // The timeline keeps these three facts for the edits, as in `get_project`.
        timeBase: copyRational(source.videoTimeBase),
        startPts: source.videoStartPts,
        endPts: source.videoEndPts,
        formatStartTime:
          formatStartTime === null ? null : copyRational(formatStartTime),
        // In an audio file, the probe has the index of the preferred audio stream here (ADR 109).
        videoStreamIndex: probe.audioOnly === true ? null : probe.videoStreamIndex,
        audioStreamIndex: audio.stream?.index ?? null,
        mpegTs: probe.formatNames.includes("mpegts"),
      },
    },
  };
}
