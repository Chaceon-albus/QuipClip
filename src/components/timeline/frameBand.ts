/**
 * Pure model of the frame bands of the timeline at a high zoom: the band of the frame on screen
 * at the playhead, and the band of the Out frame of the current segment.
 *
 * Premiere Pro and DaVinci Resolve show the width of one frame at the playhead when one frame is
 * wide enough on screen. QuipClip does the same, only on the exact frame grid of ADR 022: a ready
 * calibration, a constant rate, and a grid that is exact for the time base (`hasExactFrameGrid`).
 * There each nominal frame names one real frame. Off the grid a nominal frame does not name a
 * real frame, so no band shows.
 *
 * - The playhead band runs from the nominal start of the frame that the timecode names to the
 *   nominal start of the next frame. The frame index is the one of the frame timecode (ADR 028),
 *   with the rule of the preview timecode for the displayed position (ADR 022): the seek target
 *   first, then the tick delta of the presented frame.
 * - The Out band runs from the Out of the current segment to the nominal start of the frame
 *   after the Out frame. The Out is the first frame after the segment (ADR 002), so the band
 *   shows the one frame that the Out names and that the export leaves out.
 *
 * A band is display only. No seek, snap, trim or edit reads it, and it takes no pointer event.
 * Its edges are frame starts, and never a width from seconds alone.
 *
 * On a sequence of several clips, each band uses the frame grid of the clip under it (ADR 052),
 * which `FrameBandClipGrid` places on the axis of the lane. With one source, a band uses the grid
 * of that source, which starts at the start of the lane and spans the whole extent. Two rules
 * above then change:
 *
 * - The band shows a frame of the grid of its clip. The timecode of the sequence can show
 *   milliseconds, or a frame count that differs from the frames of a clip by up to one tick.
 * - The ready calibration is the calibration of the attached clip. The playhead band lies in that
 *   clip. The Out band of another clip reads only the probe of its source and the stored Out,
 *   which is all the Out band of one source reads too.
 */

import { nominalFrameAt, type AudioExtentSource } from "@/features/media/audioSource";
import type { PlaybackState } from "@/features/playback";
import type { SequencePlaybackState } from "@/features/sequence/playback";
import { FRAME_BAND_MIN_WIDTH_PX } from "@/features/timeline";
import { isPtsString, isValidSegmentRange, ptsElapsedSeconds } from "@/lib/time";
import { frameIndexOfTicks } from "@/lib/timecode";
import type { Pts, Rational, Segment } from "@/types/project";

/**
 * The part of a pixel that the width test forgives. At its ceiling the zoom makes one frame
 * exactly `FRAME_BAND_MIN_WIDTH_PX` wide at 25 fps and above (`calculateMaxPixelsPerSecond`),
 * and the product of the lane width and the frame interval can round to a value just below it.
 */
const FRAME_BAND_WIDTH_TOLERANCE_PX = 1e-6;

/** The left and the width of a band, as percentages of the lane and as CSS values. */
export interface FrameBandLayout {
  readonly leftPercent: number;
  readonly widthPercent: number;
  readonly left: string;
  readonly width: string;
}

/** The playback facts of the displayed position that the playhead band reads. */
export type FrameBandPlayback = Pick<
  PlaybackState,
  "seekTargetSeconds" | "presentedFrame" | "calibrationStatus"
> &
  Partial<Pick<SequencePlaybackState, "displayedStepPts">>;

/**
 * The frame grid of one clip of a sequence, on the axis of the lane (ADR 052). Frame 0 of the
 * grid is the first frame of the source of the clip, which can lie before the start of the clip.
 */
export interface FrameBandClipGrid {
  /** The ticks of the lane time base from the start of the lane to frame 0 of the grid. */
  readonly originTicks: bigint;
  /** The video time base of the source of the clip. It sets the frame boundary margin. */
  readonly videoTimeBase: Rational;
  /** The start of the clip, in seconds from the start of the lane. */
  readonly startSeconds: number;
  /** The end of the clip, in seconds from the start of the lane, or null when it is not known. */
  readonly endSeconds: number | null;
}

/**
 * The grid of the frame bands over a part of the lane: the rate, and the clip of a sequence of
 * several clips. `clip` is absent for the one source.
 */
export interface FrameBandGrid {
  /** The nominal frame rate of the exact frame grid. */
  readonly rate: Rational;
  /** The clip of the grid on a sequence of several clips, or absent for the one source. */
  readonly clip?: FrameBandClipGrid;
  /**
   * The one audio source, whose steps are the frames (ADR 109). Absent for a video. Absent on a sequence of
   * several clips too, because the playback names the step there (`displayedStepPts`).
   */
  readonly audio?: AudioExtentSource;
}

/** The seconds from the start of the lane to frame 0 of the grid. */
function gridOriginSeconds(
  clip: FrameBandClipGrid | undefined,
  videoTimeBase: Rational,
): number {
  return clip === undefined
    ? 0
    : (Number(clip.originTicks) * videoTimeBase.n) / videoTimeBase.d;
}

function isValidRate(rate: Rational | null | undefined): rate is Rational {
  return (
    rate !== null &&
    rate !== undefined &&
    Number.isSafeInteger(rate.n) &&
    Number.isSafeInteger(rate.d) &&
    rate.n > 0 &&
    rate.d > 0
  );
}

function isPositiveFinite(value: unknown): value is number {
  return typeof value === "number" && Number.isFinite(value) && value > 0;
}

/**
 * The width of one nominal frame on screen, in CSS pixels: the lane width times the frame
 * interval, divided by the source extent. Returns null when the rate, the extent or the lane
 * width is not usable.
 *
 * @param rate The nominal frame rate.
 * @param totalDurationSeconds The source extent of the ruler (ADR 007).
 * @param laneWidthPx The width of the lane in CSS pixels.
 */
export function calculateFrameWidthPx(
  rate: Rational | null | undefined,
  totalDurationSeconds: number | null | undefined,
  laneWidthPx: number,
): number | null {
  if (
    !isValidRate(rate) ||
    !isPositiveFinite(totalDurationSeconds) ||
    !isPositiveFinite(laneWidthPx)
  ) {
    return null;
  }
  // The multiplications come first, as in `calculateSegmentWidthPx`.
  return (laneWidthPx * rate.d) / (rate.n * totalDurationSeconds);
}

/**
 * The rate of the frame bands, or null when no band shows. A band shows only on the exact frame
 * grid and only while one frame is at least `FRAME_BAND_MIN_WIDTH_PX` wide.
 *
 * @param gridRate The nominal frame rate of the exact frame grid while a precise seek is
 *   possible, or null off the grid or without a ready calibration.
 * @param totalDurationSeconds The source extent of the ruler (ADR 007).
 * @param laneWidthPx The width of the lane in CSS pixels.
 */
export function resolveFrameBandRate(
  gridRate: Rational | null,
  totalDurationSeconds: number | null,
  laneWidthPx: number,
): Rational | null {
  const widthPx = calculateFrameWidthPx(gridRate, totalDurationSeconds, laneWidthPx);
  return widthPx !== null &&
    widthPx >= FRAME_BAND_MIN_WIDTH_PX - FRAME_BAND_WIDTH_TOLERANCE_PX
    ? gridRate
    : null;
}

/** The nominal start of frame `frameIndex`, in seconds from the first frame. */
function nominalFrameStartSeconds(frameIndex: bigint, rate: Rational): number {
  return (Number(frameIndex) * rate.d) / rate.n;
}

/**
 * The layout of the span `[startSeconds, endSeconds)` on the lane, clamped to the source extent
 * and to the extent of the clip of the grid, with the percent rule of `calculatePlayheadLayout`.
 * Returns null when no part of the span lies inside them.
 */
function layoutSpan(
  startSeconds: number,
  endSeconds: number,
  totalDurationSeconds: number,
  clip?: FrameBandClipGrid,
): FrameBandLayout | null {
  const low = clip === undefined ? 0 : Math.max(0, clip.startSeconds);
  const high =
    clip?.endSeconds == null
      ? totalDurationSeconds
      : Math.min(totalDurationSeconds, clip.endSeconds);
  const start = Math.max(low, Math.min(high, startSeconds));
  const end = Math.max(low, Math.min(high, endSeconds));
  if (!Number.isFinite(start) || !Number.isFinite(end) || end <= start) {
    return null;
  }
  const leftPercent = (start / totalDurationSeconds) * 100;
  const widthPercent = (end / totalDurationSeconds) * 100 - leftPercent;
  if (!(widthPercent > 0)) {
    return null;
  }
  return {
    leftPercent,
    widthPercent,
    left: `${leftPercent}%`,
    width: `${widthPercent}%`,
  };
}

/**
 * The frame index `J` of the frame timecode (ADR 028) for a tick delta from the first frame of the
 * grid, or null for a negative delta or invalid timing. A clip grid counts from its frame 0, with
 * the frame boundary margin of the time base of its source.
 */
function frameIndexOfPts(
  pts: Pts,
  videoStartPts: Pts,
  videoTimeBase: Rational,
  rate: Rational,
  clip?: FrameBandClipGrid,
): bigint | null {
  if (!isPtsString(pts) || !isPtsString(videoStartPts)) {
    return null;
  }
  return frameIndexOfTicks(
    BigInt(pts) - BigInt(videoStartPts) - (clip?.originTicks ?? 0n),
    videoTimeBase,
    rate,
    clip?.videoTimeBase ?? videoTimeBase,
  );
}

/** The displayed position: the seconds of a pending seek target, or the PTS of a frame. */
type DisplayedPosition =
  | { readonly kind: "seconds"; readonly seconds: number }
  | { readonly kind: "frame"; readonly pts: Pts };

/**
 * The displayed position that the playhead band reads, or null when there is none, such as behind a
 * failure of the player. A sequence of audio clips names the step there, also for a pending seek target
 * (ADR 109). Otherwise, it has the order of `formatPreviewCurrentTime`: the seek target first, then the
 * presented frame.
 */
function displayedPositionOf(playback: FrameBandPlayback): DisplayedPosition | null {
  const { displayedStepPts, presentedFrame, seekTargetSeconds: target } = playback;
  if (displayedStepPts != null && (target !== null || presentedFrame !== null)) {
    return { kind: "frame", pts: displayedStepPts };
  }
  if (typeof target === "number" && Number.isFinite(target) && target >= 0) {
    return { kind: "seconds", seconds: target };
  }
  return presentedFrame === null
    ? null
    : { kind: "frame", pts: presentedFrame.inferredSourcePts };
}

/**
 * Returns the frame index `J` that the preview timecode names for the displayed position
 * (`displayedPositionOf`), as `formatPreviewCurrentTime` does (ADR 022, ADR 028):
 *
 * 1. A pending seek target: `floor((target + margin) * rate)`, the rule of `formatFrameTimecode`
 *    for seconds. In the one audio source, it is the step that the player reports for that target
 *    (`nominalFrameAt`).
 * 2. A frame: `frameIndexOfTicks` of its tick delta from the first frame, the rule of
 *    `formatSourceRelativeTime`.
 *
 * With a clip grid, both count from frame 0 of that grid: the target loses the seconds of the
 * grid origin, and the tick delta loses its ticks. The margin is the one of the time base of the
 * source of the clip.
 *
 * Returns null without a ready calibration, because the grid needs the calibrated first frame,
 * and for a position before the first frame or with invalid timing.
 *
 * @param playback The playback facts of the displayed position.
 * @param videoStartPts The start PTS of the source video stream: the start of the lane.
 * @param videoTimeBase The video time base of the source: the time base of the lane.
 * @param rate The nominal frame rate of the exact frame grid.
 * @param clip The grid of the clip under the position, on a sequence of several clips.
 * @param audio The audio source under the position, or absent for a video.
 */
export function resolveDisplayedFrameIndex(
  playback: FrameBandPlayback,
  videoStartPts: Pts | null | undefined,
  videoTimeBase: Rational | null | undefined,
  rate: Rational,
  clip?: FrameBandClipGrid,
  audio?: AudioExtentSource,
): bigint | null {
  if (
    playback.calibrationStatus !== "ready" ||
    !isValidRate(rate) ||
    !isValidRate(videoTimeBase) ||
    !videoStartPts
  ) {
    return null;
  }
  const position = displayedPositionOf(playback);
  if (position === null) {
    return null;
  }
  if (position.kind === "seconds") {
    const frame = nominalFrameAt(
      audio ?? { videoTimeBase: clip?.videoTimeBase ?? videoTimeBase },
      position.seconds - gridOriginSeconds(clip, videoTimeBase),
      rate,
    );
    return Number.isSafeInteger(frame) && frame >= 0 ? BigInt(frame) : null;
  }
  return frameIndexOfPts(position.pts, videoStartPts, videoTimeBase, rate, clip);
}

/**
 * The band of the frame on screen at the playhead: from the nominal start of the displayed frame
 * (`resolveDisplayedFrameIndex`) to the nominal start of the next frame, clamped to the source
 * extent. Returns null when no frame index is known or the frame lies outside the extent.
 *
 * @param playback The playback facts of the displayed position.
 * @param videoStartPts The start PTS of the source video stream: the start of the lane.
 * @param videoTimeBase The video time base of the source: the time base of the lane.
 * @param rate The nominal frame rate of the exact frame grid (`resolveFrameBandRate`).
 * @param totalDurationSeconds The source extent of the ruler (ADR 007).
 * @param clip The grid of the clip under the position, on a sequence of several clips. The band
 *   then also stays inside that clip.
 * @param audio The audio source under the position, or absent for a video.
 */
export function calculatePlayheadFrameBand(
  playback: FrameBandPlayback,
  videoStartPts: Pts | null | undefined,
  videoTimeBase: Rational | null | undefined,
  rate: Rational,
  totalDurationSeconds: number | null,
  clip?: FrameBandClipGrid,
  audio?: AudioExtentSource,
): FrameBandLayout | null {
  if (!isPositiveFinite(totalDurationSeconds) || !isValidRate(videoTimeBase)) {
    return null;
  }
  const frame = resolveDisplayedFrameIndex(
    playback,
    videoStartPts,
    videoTimeBase,
    rate,
    clip,
    audio,
  );
  if (frame === null) {
    return null;
  }
  const origin = gridOriginSeconds(clip, videoTimeBase);
  return layoutSpan(
    origin + nominalFrameStartSeconds(frame, rate),
    origin + nominalFrameStartSeconds(frame + 1n, rate),
    totalDurationSeconds,
    clip,
  );
}

/**
 * The band of the Out frame of a segment: from the Out, where the box of the segment ends, to
 * the nominal start of the frame after the Out frame, clamped to the source extent. The Out frame
 * is the frame that the Out PTS names by the rule of the frame timecode (ADR 028).
 *
 * The left edge is the elapsed time of the Out PTS, converted as `calculateSegmentLayout`
 * converts it, so the band meets the right edge of the segment with no gap. On the exact grid the
 * Out lies within one tick of the nominal start of its frame.
 *
 * Returns null for a segment that is not a valid pair, invalid timing, or an Out at or after the
 * end of the extent, where no Out frame is on the lane.
 *
 * @param segment The PTS pair of the segment.
 * @param videoStartPts The start PTS of the source video stream: the start of the lane.
 * @param videoTimeBase The video time base of the source: the time base of the lane.
 * @param rate The nominal frame rate of the exact frame grid (`resolveFrameBandRate`).
 * @param totalDurationSeconds The source extent of the ruler (ADR 007).
 * @param clip The grid of the clip under the Out, on a sequence of several clips. The band then
 *   also stays inside that clip.
 */
export function calculateOutFrameBand(
  segment: Pick<Segment, "inPts" | "outPts">,
  videoStartPts: Pts | null | undefined,
  videoTimeBase: Rational | null | undefined,
  rate: Rational,
  totalDurationSeconds: number | null,
  clip?: FrameBandClipGrid,
): FrameBandLayout | null {
  if (
    !isPositiveFinite(totalDurationSeconds) ||
    !isValidRate(rate) ||
    !isValidRate(videoTimeBase) ||
    !videoStartPts ||
    !isValidSegmentRange(segment.inPts, segment.outPts)
  ) {
    return null;
  }
  const frame = frameIndexOfPts(
    segment.outPts,
    videoStartPts,
    videoTimeBase,
    rate,
    clip,
  );
  if (frame === null) {
    return null;
  }
  // The conversion of `calculateSegmentLayout`, so the band starts where the segment ends.
  const outSeconds = ptsElapsedSeconds(segment.outPts, videoStartPts, videoTimeBase);
  if (outSeconds === null || outSeconds >= totalDurationSeconds) {
    return null;
  }
  return layoutSpan(
    outSeconds,
    gridOriginSeconds(clip, videoTimeBase) + nominalFrameStartSeconds(frame + 1n, rate),
    totalDurationSeconds,
    clip,
  );
}

/**
 * The band of the frame on screen at the playhead, on the grid that holds the displayed position
 * (`frameBandGridAt`, `displayedPositionOf`). Returns null when no grid holds that position.
 *
 * @param grids The grids of the bands (`resolveFrameBandGrids`).
 */
export function calculatePlayheadFrameBandOnGrids(
  playback: FrameBandPlayback,
  videoStartPts: Pts | null | undefined,
  videoTimeBase: Rational | null | undefined,
  grids: readonly FrameBandGrid[],
  totalDurationSeconds: number | null,
): FrameBandLayout | null {
  if (!isValidRate(videoTimeBase) || !videoStartPts) {
    return null;
  }
  const position = displayedPositionOf(playback);
  const seconds =
    position?.kind === "frame"
      ? ptsElapsedSeconds(position.pts, videoStartPts, videoTimeBase)
      : (position?.seconds ?? null);
  const grid = frameBandGridAt(grids, seconds);
  return grid === null
    ? null
    : calculatePlayheadFrameBand(
        playback,
        videoStartPts,
        videoTimeBase,
        grid.rate,
        totalDurationSeconds,
        grid.clip,
        grid.audio,
      );
}

/**
 * The band of the Out frame of a segment, on the grid that holds the Out (`frameBandGridAt`).
 * Returns null when no grid holds it.
 *
 * @param grids The grids of the bands (`resolveFrameBandGrids`).
 */
export function calculateOutFrameBandOnGrids(
  segment: Pick<Segment, "inPts" | "outPts">,
  videoStartPts: Pts | null | undefined,
  videoTimeBase: Rational | null | undefined,
  grids: readonly FrameBandGrid[],
  totalDurationSeconds: number | null,
): FrameBandLayout | null {
  if (!isValidRate(videoTimeBase) || !videoStartPts) {
    return null;
  }
  const grid = frameBandGridAt(
    grids,
    ptsElapsedSeconds(segment.outPts, videoStartPts, videoTimeBase),
  );
  return grid === null
    ? null
    : calculateOutFrameBand(
        segment,
        videoStartPts,
        videoTimeBase,
        grid.rate,
        totalDurationSeconds,
        grid.clip,
      );
}

/**
 * The grid of the frame bands at `seconds` from the start of the lane, or null when no grid
 * applies there. The grid of the one source applies everywhere. A clip grid applies from the start
 * of its clip, so a junction belongs to the later clip, as `clipAtVirtualPts` places it.
 *
 * @param grids The grids of the bands (`resolveFrameBandGrids`), the clips in sequence order.
 */
export function frameBandGridAt(
  grids: readonly FrameBandGrid[],
  seconds: number | null,
): FrameBandGrid | null {
  if (seconds === null || !Number.isFinite(seconds)) {
    return null;
  }
  let found: FrameBandGrid | null = null;
  for (const grid of grids) {
    if (grid.clip === undefined) {
      return grid;
    }
    if (grid.clip.startSeconds > seconds) {
      break;
    }
    found =
      grid.clip.endSeconds === null || seconds < grid.clip.endSeconds ? grid : null;
  }
  return found;
}
