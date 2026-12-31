/** The value of `get_project`: a page of the project as it is now. */

import { getSourceRevisionKey } from "@/features/media/sourceIdentity";
import type { MediaProbe } from "@/features/media/types";
import { hasVariableFrameRate } from "@/features/playback/frameGrid";
import { attachedClipOf } from "@/features/sequence/virtualMedia";
import { resultOfSource } from "@/features/speech/result/result";
import { selectExportSegmentIds } from "@/features/timeline/exportSegments";
import {
  exportSegmentGridLength,
  totalExportSegments,
  type ExportSegmentLengthFacts,
} from "@/features/timeline/segmentTotal";
import { clipRange, type SequenceSource } from "@/features/timeline/sequence";
import type { TimelineState } from "@/features/timeline/types";
import type { VirtualClip, VirtualTimeline } from "@/features/timeline/virtualTime";
import { WAVEFORM_BUCKET_RATE } from "@/features/waveform/types";
import { elapsedGridIndex, MILLISECONDS_TIMECODE_DISPLAY } from "@/lib/timecode";
import type { EditPoint, Rational } from "@/types/project";
import { boundedText, nextOffsetOf, pageOf, safeNumber } from "./bounds";
import { envelopeOf, sourceAudioOf, type McpProjectStores } from "./stores";
import {
  MCP_MAX_PAGE_ITEMS,
  MCP_MAX_TAG_TEXT,
  type McpClip,
  type McpMedia,
  type McpMediaKind,
  type McpPageRequest,
  type McpPlayback,
  type McpProjectSnapshot,
  type McpProjectVersion,
  type McpSegment,
  type McpVideoStream,
} from "./types";

const copyRational = ({ n, d }: Rational): Rational => ({ n, d });

const copyRate = (rate: Rational | null): Rational | null =>
  rate === null ? null : copyRational(rate);

const boundedTag = (tag: string | null): string | null =>
  tag === null ? null : boundedText(tag, MCP_MAX_TAG_TEXT);

const kindOf = (source: SequenceSource | undefined): McpMediaKind =>
  source?.audioOnly === true ? "audio" : "video";

/** A place on the axis of the sequence in whole milliseconds, with the rounding of the timecode. */
function axisMilliseconds(axis: VirtualTimeline, ticks: bigint | null): bigint | null {
  return ticks === null
    ? null
    : elapsedGridIndex(ticks, axis.timeBase, MILLISECONDS_TIMECODE_DISPLAY);
}

/**
 * The place and the length of a clip on the sequence. The length is the difference of the two rounded
 * ends (`elapsedGridIndex`), as that of a segment is, so the clips add up to the sequence.
 */
function clipTimesOf(
  axis: VirtualTimeline | null,
  place: VirtualClip | undefined,
): Pick<McpClip, "sequenceStartMs" | "durationMs"> {
  if (axis === null || place === undefined) {
    return { sequenceStartMs: null, durationMs: null };
  }
  const { startTicks, durationTicks } = place;
  const start = axisMilliseconds(axis, startTicks);
  const end = axisMilliseconds(
    axis,
    durationTicks === null ? null : startTicks + durationTicks,
  );
  return {
    sequenceStartMs: safeNumber(start),
    durationMs: start === null || end === null ? null : safeNumber(end - start),
  };
}

function videoOf(probe: MediaProbe): McpVideoStream | null {
  // An audio source has no pictures, and its two rates are the steps of the page (ADR 109).
  if (probe.audioOnly === true) {
    return null;
  }
  return {
    index: probe.videoStreamIndex,
    codec: boundedText(probe.videoCodec, MCP_MAX_TAG_TEXT),
    width: probe.width,
    height: probe.height,
    rotation: probe.rotation,
    averageFrameRate: copyRate(probe.avgFrameRate),
    realFrameRate: copyRate(probe.rFrameRate),
    variableFrameRate: hasVariableFrameRate(probe),
  };
}

function waveformOf(stores: McpProjectStores, sourceId: string): McpMedia["waveform"] {
  const { phase, flags, buffer } = envelopeOf(stores, sourceId);
  return phase === "ready" && buffer !== undefined
    ? {
        status: phase,
        lengthMs: (buffer.length * 1000) / WAVEFORM_BUCKET_RATE,
        flags: { ...flags },
      }
    : { status: phase, lengthMs: null, flags: null };
}

function mediaOf(
  stores: McpProjectStores,
  source: SequenceSource,
  mediaId: string,
): McpMedia {
  const audio = sourceAudioOf(stores, source.id);
  const probe = audio?.media.probe;
  const stream = audio?.stream ?? null;
  const result = resultOfSource(
    stores.results.getState().results,
    audio?.media,
    audio?.override,
  );
  return {
    id: mediaId,
    kind: kindOf(source),
    // The timeline keeps these facts for the edits, so they come from it and not from the probe.
    timeBase: copyRational(source.videoTimeBase),
    startPts: source.videoStartPts,
    endPts: source.videoEndPts,
    durationTicks: source.videoDurationTicks,
    video: probe === undefined ? null : videoOf(probe),
    audioStreams: pageOf(
      probe?.audioStreams ?? [],
      { offset: 0, limit: MCP_MAX_PAGE_ITEMS },
      (listed) => ({
        index: listed.index,
        codec: boundedTag(listed.codec),
        sampleRate: listed.sampleRate,
        channels: listed.channels,
        default: listed.default,
        language: boundedTag(listed.language),
        title: boundedTag(listed.title),
      }),
    ),
    effectiveAudio:
      stream === null
        ? null
        : {
            index: stream.index,
            codec: boundedTag(stream.codec),
            sampleRate: stream.sampleRate,
            channels: stream.channels,
          },
    subtitles: { available: result !== null, cueCount: result?.cues.length ?? null },
    waveform: waveformOf(stores, source.id),
  };
}

/** The frame that the preview confirmed on the attached clip, or null (`McpPlayback.position`). */
function confirmedPosition(
  stores: McpProjectStores,
  timeline: TimelineState,
): EditPoint | null {
  const playback = stores.playback.getState();
  const clip = attachedClipOf(timeline);
  const media =
    clip === undefined ? undefined : stores.media.getState().sources[clip.sourceId];
  // During a change to a clip of another file, the element still shows the file before it. An element
  // that is no longer ready leaves its last frame and its calibration in the store.
  if (
    clip === undefined ||
    media === undefined ||
    !playback.isAttached ||
    !playback.isReady ||
    playback.attachedSourceRevisionKey !== getSourceRevisionKey(media) ||
    playback.calibrationStatus !== "ready" ||
    playback.seekTargetSeconds !== null ||
    playback.presentedFrame === null
  ) {
    return null;
  }
  return { clipId: clip.id, pts: playback.presentedFrame.inferredSourcePts };
}

function playbackOf(stores: McpProjectStores, timeline: TimelineState): McpPlayback {
  return {
    isPlaying: stores.playback.getState().isPlaying,
    position: confirmedPosition(stores, timeline),
  };
}

/** Reads the page `page` of the project. `mediaIdOf` gives the public name of a source. */
export function readProject(
  stores: McpProjectStores,
  version: McpProjectVersion,
  page: McpPageRequest,
  mediaIdOf: (sourceId: string) => string,
): McpProjectSnapshot {
  const timeline = stores.timeline.getState();
  const { clips, sequenceSources, virtual, pendingIn } = timeline;
  const sources = new Map(Object.entries(sequenceSources));
  // Only the sources of the clips. The timeline also keeps those whose last clip left, for an Undo.
  const usedSources = [...new Set(clips.map((clip) => clip.sourceId))]
    .map((id) => sources.get(id))
    .filter((source) => source !== undefined);

  const segmentIds = selectExportSegmentIds(timeline);
  const anchored = new Map(timeline.sequenceSegments.map((entry) => [entry.id, entry]));
  const placed = new Map(timeline.segments.map((entry) => [entry.id, entry]));
  const selected = new Set(timeline.selectedSegmentIds);
  const segments = segmentIds
    .map((id) => anchored.get(id))
    .filter((segment) => segment !== undefined);
  const facts: ExportSegmentLengthFacts = {
    clips,
    sources,
    axis:
      virtual === null
        ? null
        : { videoTimeBase: virtual.timeBase, videoStartPts: virtual.originPts },
    display: MILLISECONDS_TIMECODE_DISPLAY,
  };

  return {
    ...version,
    kind: clips[0] === undefined ? null : kindOf(sources.get(clips[0].sourceId)),
    offset: page.offset,
    nextOffset: nextOffsetOf(Math.max(clips.length, segments.length), page),
    clips: pageOf(clips, page, (clip, index): McpClip => {
      const range = clipRange(clip, sources);
      const place = virtual?.clips[index];
      return {
        id: clip.id,
        index,
        mediaId: mediaIdOf(clip.sourceId),
        startPts: range?.startPts ?? null,
        endPts: range?.endPts ?? null,
        ...clipTimesOf(virtual, place),
        exactDuration: place?.exactDuration ?? false,
      };
    }),
    media: pageOf(usedSources, page, (source) =>
      mediaOf(stores, source, mediaIdOf(source.id)),
    ),
    segments: pageOf(segments, page, (segment, index): McpSegment => ({
      id: segment.id,
      index,
      name: segment.name ?? null,
      start: { clipId: segment.inClipId, pts: segment.inPts },
      end: { clipId: segment.outClipId, pts: segment.outPts },
      durationMs: safeNumber(
        exportSegmentGridLength(placed.get(segment.id), segment, facts),
      ),
      selected: selected.has(segment.id),
    })),
    sequenceDurationMs:
      virtual === null
        ? null
        : safeNumber(axisMilliseconds(virtual, virtual.totalTicks)),
    programDurationMs: safeNumber(
      totalExportSegments(timeline, facts.axis, facts.display),
    ),
    selection: {
      selectedCount: segments.filter(({ id }) => selected.has(id)).length,
      currentSegmentId:
        segments.find(({ id }) => id === timeline.currentSegmentId)?.id ?? null,
    },
    pendingIn:
      pendingIn === null ? null : { clipId: pendingIn.clipId, pts: pendingIn.pts },
    playback: playbackOf(stores, timeline),
  };
}
