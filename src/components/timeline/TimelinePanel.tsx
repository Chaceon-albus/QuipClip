import { useEffect, useMemo, useRef } from "react";
import { useTranslation } from "react-i18next";
import { isSourceActive } from "@/components/layout/actionConditions";
import { useMediaStore, type MediaStoreState } from "@/features/media";
import {
  sequencePlayback,
  useSequenceMediaStore,
  useSequencePlaybackStore,
  type SequencePlaybackState,
} from "@/features/sequence";
import {
  getDisplayedElapsedSeconds,
  resolveTimecodeDisplay,
  type PlaybackStoreState,
  type SeekOptions,
} from "@/features/playback";
import {
  useTimecodePreference,
  type TimecodePreferenceState,
} from "@/features/settings/timecodePreference";
import {
  calculateContentWidthPx,
  calculatePlayheadLayout,
  getTimelineDurationSeconds,
  timelineStore,
  useTimelineStore,
  useTimelineViewportStore,
  TIMELINE_GUTTER_WIDTH_PX,
  type TimelineStoreState,
  type TimelineViewportStoreState,
} from "@/features/timeline";
import { formatElapsedTimecode } from "@/lib/timecode";
import { resolveFrameBandGrids, resolveZoomCeilingRate } from "./clipFrameGrids";
import { PendingInTrackMarks } from "./PendingInLayer";
import { PlayheadFollow } from "./PlayheadFollow";
import {
  RulerPlayhead,
  TimelineSeekSlider,
  TrackFrameBand,
  TrackPlayhead,
} from "./PlayheadLayer";
import { SegmentLayer } from "./SegmentLayer";
import { SegmentSummary } from "./SegmentSummary";
import { resolveTrimEdgeSpan, resolveTrimGridRate } from "./segmentTrim";
import { SegmentTrimPreview } from "./SegmentTrimPreview";
import { selectSequenceAxis } from "./sequenceAxis";
import {
  RulerHoverLine,
  RulerSnapIndicator,
  TrackHoverLine,
  TrackSnapIndicator,
} from "./TimelineDragAids";
import { TimelineRuler } from "./TimelineRuler";
import { TimelineZoomControls } from "./TimelineZoomControls";
import type { TimelineScrubGesture } from "./timelineScrub";
import { TrimNotice } from "./TrimNotice";
import { ClipBars, ClipLabels } from "./ClipLayer";
import { calculateClipBarLayouts } from "./clipBarLayout";
import { DropJunctionLine } from "./DropJunctionLine";
import { WaveformLayer } from "./WaveformLayer";
import { registerTrackLane } from "@/components/layout/fileDropTarget";
import { useDragResampling } from "./useDragResampling";
import { useGestureSamples } from "./useGestureSamples";
import { useRulerTicks } from "./useRulerTicks";
import { useTimelineGesture } from "./useTimelineGesture";
import { useTimelineHoverLine } from "./useTimelineHoverLine";
import {
  useTimelinePointerHandlers,
  type TrimStartFacts,
} from "./useTimelinePointerHandlers";
import { useTimelineViewport } from "./useTimelineViewport";

export interface TimelinePanelProps {
  /** Finite HTMLMediaElement.duration supplied by preview runtime state. */
  runtimeBrowserDurationSeconds?: number | null;
  /** Browser-time seek request used when calibrated PTS seeking is unavailable (ADR 022). */
  onApproximateSeek?: (seconds: number, options?: SeekOptions) => void;
}

const selectMedia = (state: MediaStoreState) => state.media;
const selectMediaStatus = (state: MediaStoreState) => state.status;
const selectCalibrationStatus = (state: PlaybackStoreState) => state.calibrationStatus;
const selectIsAttached = (state: PlaybackStoreState) => state.isAttached;
const selectIsReady = (state: PlaybackStoreState) => state.isReady;
const selectIsDecodeStalled = (state: PlaybackStoreState) => state.decodeStall !== null;
const selectSeekToPts = (state: PlaybackStoreState) => state.seekToPts;
const selectSwitching = (state: SequencePlaybackState) => state.switching;

const selectSequenceSourceId = (state: TimelineStoreState) => state.sourceId;
const selectAttachedClipId = (state: TimelineStoreState) => state.attachedClipId;
const selectSources = (state: MediaStoreState) => state.sources;

const selectTimecodeFormat = (state: TimecodePreferenceState) => state.format;

const selectZoom = (state: TimelineViewportStoreState) => state.zoom;

/**
 * The timeline panel shell: the layout, the scroll container, the gates of the seek and the
 * trim, and the empty and loading states.
 *
 * The panel reads the stores and decides what the pointer can do. Hooks in this folder hold the
 * behavior, and the panel connects them:
 *
 * - `useTimelineViewport`: the width, the scroll position and the zoom.
 * - `useRulerTicks`: the ticks and the labels of the ruler.
 * - `useGestureSamples`: what one sample of the pointer gesture does, in a scrub and in a trim.
 * - `useTimelineGesture`: the life of the gesture and of its edge auto-scroll.
 * - `useTimelineHoverLine`: the hover line.
 * - `useDragResampling`: the samples that a drag takes while its pointer rests.
 * - `useTimelinePointerHandlers`: the press, the move and the release.
 *
 * The effects of these hooks run in the order of the calls, and that order is part of the
 * behavior. Keep it.
 *
 * The shell subscribes to no value that changes per presented frame. The layers that draw
 * the displayed position subscribe to it themselves: RulerPlayhead, TrackPlayhead, the
 * `aria-valuenow` of TimelineSeekSlider, the pending In trail, the frame band at a high zoom
 * (TrackFrameBand), and PlayheadFollow, which holds the follow effects. SegmentLayer, the
 * segment summary in the gutter, the pending In mark, and the ruler ticks do not
 * subscribe to it. So a presented frame renders only those small layers again.
 * A layer that renders per frame takes its label as a prop, and a layer that does not
 * reads the catalog itself.
 *
 * The panel also runs three aids of the playhead drag. None of them renders the panel: they
 * write to the DOM, or they seek through the store.
 *
 * - The snap (`scrubSnap.ts`): a drag sample within 6px of a segment boundary, the pending In or
 *   a junction of two clips seeks to the exact PTS of that boundary, and the snap indicator shows it
 *   by the rule of `resolveSnapIndicatorRatio`.
 * - The edge auto-scroll (`edgeAutoScroll.ts`): a drag near an edge of the visible lane, or
 *   past it, scrolls the view, and the playhead stays at that edge.
 * - The hover line (`timelineHover.ts`): with no drag running, a line and an approximate
 *   timecode show the time under the pointer.
 *
 * The same pointer gesture also trims a segment edge (ADR 030). A press on an edge hit area
 * starts the gesture in the trim mode, and the ruler lane captures the pointer, as it does for
 * a scrub. Past the drag threshold the trim starts (`segmentTrimSession`), each sample seeks
 * with the snap and the auto-scroll above, and the release commits the frame that the browser
 * presents, or the step of an audio source (ADR 109). A release before the threshold is the click of
 * the edge (ADR 007).
 */
export function TimelinePanel({
  runtimeBrowserDurationSeconds = null,
  onApproximateSeek,
}: TimelinePanelProps = {}) {
  const { t } = useTranslation();
  // The media of the sequence: the virtual source of ADR 052, or the media of the one clip.
  const media = useSequenceMediaStore(selectMedia);
  const mediaStatus = useSequenceMediaStore(selectMediaStatus);
  const calibrationStatus = useSequencePlaybackStore(selectCalibrationStatus);
  const isAttached = useSequencePlaybackStore(selectIsAttached);
  const isReady = useSequencePlaybackStore(selectIsReady);
  const isDecodeStalled = useSequencePlaybackStore(selectIsDecodeStalled);
  const seekToPts = useSequencePlaybackStore(selectSeekToPts);
  const switching = useSequencePlaybackStore(selectSwitching);

  // The virtual source of the sequence (ADR 052). Its ID changes with each new generation of the
  // sequence, so the view state below resets as it did for a new source. The imports add the
  // clips (`importClips`), so the panel only reads the sequence.
  const sourceId = useTimelineStore(selectSequenceSourceId);
  // The axis of the clips and the probe of each source. The zoom ceiling and the frame bands
  // read the rate and the grid of each clip (ADR 052), which the probe of a sequence does not
  // hold while the clips do not share one frame grid.
  const virtual = useTimelineStore(selectSequenceAxis);
  const sources = useMediaStore(selectSources);

  const totalDurationSeconds = useMemo(() => {
    if (!media) return null;
    return getTimelineDurationSeconds({
      videoDurationTicks: media.probe.videoDurationTicks,
      videoTimeBase: media.probe.videoTimeBase,
      approximateDurationSeconds: media.probe.approximateDurationSeconds,
      runtimeBrowserDuration: runtimeBrowserDurationSeconds,
    });
  }, [media, runtimeBrowserDurationSeconds]);

  const isIndeterminate = totalDurationSeconds === null || totalDurationSeconds <= 0;
  // During a cold switch of clip the new element loads and calibrates, and the sequence stays
  // seekable for the gestures of the timeline, so a scrub or a trim across a junction goes on
  // (ADR 052, ADR 030 note of 2026-10-28).
  const canUsePreciseSeek =
    media !== null &&
    ((isAttached && isReady && calibrationStatus === "ready") || switching) &&
    !isIndeterminate &&
    media.probe.videoStartPts !== null;
  const canUseApproximateSeek =
    media !== null &&
    ((isAttached && isReady) || switching) &&
    !isIndeterminate &&
    onApproximateSeek !== undefined;
  const canSeek = canUsePreciseSeek || canUseApproximateSeek;
  // The nominal frame rate of the exact frame grid while a precise seek is possible, or null
  // (ADR 022). The drag trim and the frame bands read it.
  const exactGridRate =
    canUsePreciseSeek && media !== null ? resolveTrimGridRate(media.probe) : null;
  // A drag on a segment edge trims it only on the exact frame grid (ADR 030), where the frame of
  // the release target can be recognized when it arrives. On any other source the edge press is
  // the click of ADR 007. During a decode stall the edge press is the click too: the first sample
  // of a trim would reload the preview, and the trim could then not commit, while the click
  // seeks to the boundary and reloads the preview there.
  //
  // On a sequence of several clips whose probe has no shared grid, a trim uses the grid of the
  // clip of the edge (ADR 052). It starts only on an edge of the clip on screen while that clip
  // has an exact grid, and not during a cold switch. A press on any other edge is the click
  // (`planSegmentTrimStart`). The trim start reads the clip on screen and the cold switch from
  // the stores (`readTrimStart`), because a navigation can change them after the last render.
  const readTrimStart = (): TrimStartFacts => ({
    hasActiveSource: isSourceActive(media !== null, isAttached, isReady),
    probe: media?.probe ?? null,
    totalDurationSeconds,
    sequence:
      virtual === null
        ? null
        : {
            virtual,
            sources,
            attachedClipId: sequencePlayback.isSwitching()
              ? null
              : timelineStore.getState().attachedClipId,
          },
  });
  // Where a drag on an edge can trim (`resolveTrimEdgeSpan`), from the facts of this render: every
  // edge on the grid of the lane, else the edges of the clip on screen. The resize cursor of each
  // edge reads it (`canTrimEdgeOf`), and so does the press gate. The trim start then checks the
  // press again.
  const attachedClipId = useTimelineStore(selectAttachedClipId);
  const trimEdges = useMemo(
    () =>
      resolveTrimEdgeSpan({
        hasLaneGrid: exactGridRate !== null,
        canUsePreciseSeek,
        isDecodeStalled,
        sequence:
          virtual === null
            ? null
            : { virtual, sources, attachedClipId: switching ? null : attachedClipId },
      }),
    [
      exactGridRate,
      canUsePreciseSeek,
      isDecodeStalled,
      virtual,
      sources,
      switching,
      attachedClipId,
    ],
  );
  const canTrimEdges = trimEdges.kind !== "none";

  const zoom = useTimelineViewportStore(selectZoom);

  // The geometry box of the track row, where a file drop inserts at a junction (ADR 052). It
  // spans the same width as the ruler lane.
  const trackBoxRef = useRef<HTMLDivElement | null>(null);

  // The lane and the place of each clip, for a file drop that inserts at a junction (ADR 052).
  // The registration follows the extent, so a drop reads the layout that the lane shows.
  useEffect(
    () =>
      registerTrackLane({
        rect: () => trackBoxRef.current?.getBoundingClientRect() ?? null,
        layouts: () =>
          calculateClipBarLayouts(
            timelineStore.getState().virtual,
            totalDurationSeconds,
          ),
      }),
    [totalDurationSeconds],
  );

  // The drawn playhead in percent of the extent, as PlayheadFollow computes it, or null when
  // none is drawn. The panel does not subscribe to the position, which changes on every
  // presented frame, so a zoom that anchors on the playhead reads it from the store.
  const readPlayheadPercent = (): number | null => {
    if (!media || isIndeterminate) {
      return null;
    }
    const elapsedSeconds = getDisplayedElapsedSeconds(
      sequencePlayback.store.getState(),
      media.probe.videoStartPts,
      media.probe.videoTimeBase,
    );
    return calculatePlayheadLayout(elapsedSeconds, totalDurationSeconds).percent;
  };
  const {
    scrollRef,
    laneRef,
    scrollLeftRef,
    userScrolledRef,
    viewportWidthPx,
    recordScroll,
  } = useTimelineViewport({
    zoom,
    sourceId,
    totalDurationSeconds,
    ceilingRate: resolveZoomCeilingRate(virtual, sources, media?.probe ?? null),
    readPlayheadPercent,
  });

  const laneWidthPx = Math.max(
    0,
    calculateContentWidthPx(zoom, viewportWidthPx) - TIMELINE_GUTTER_WIDTH_PX,
  );

  // The grids of the frame bands (`frameBand.ts`): the band of the frame at the playhead and the
  // band of the Out frame of the current segment. They show only on the exact frame grid, while
  // one frame is at least FRAME_BAND_MIN_WIDTH_PX wide, and an empty list hides both. On a
  // sequence of several clips each clip has its own grid (ADR 052). The list changes with the
  // zoom and the sequence, and not per presented frame. It is memoized for the segment layer.
  const probe = media?.probe;
  const frameBandGrids = useMemo(
    () =>
      resolveFrameBandGrids({
        virtual,
        sources,
        probe: probe ?? null,
        gridRate: exactGridRate,
        canUsePreciseSeek,
        totalDurationSeconds,
        laneWidthPx,
      }),
    [
      virtual,
      sources,
      probe,
      exactGridRate,
      canUsePreciseSeek,
      totalDurationSeconds,
      laneWidthPx,
    ],
  );

  // The ruler labels follow the timecode format of the source, as the preview does
  // (ADR 028).
  const timecodePreference = useTimecodePreference(selectTimecodeFormat);
  const timecodeDisplay = useMemo(
    () => resolveTimecodeDisplay(timecodePreference, probe),
    [timecodePreference, probe],
  );

  const { rulerTicks, minorSeconds, rulerEdgeAnchors } = useRulerTicks({
    totalDurationSeconds,
    laneWidthPx,
    timecodeDisplay,
  });

  const videoStartPts = media?.probe.videoStartPts;
  const videoTimeBase = media?.probe.videoTimeBase;

  // The one pointer gesture of the panel, or null until the first `getGesture` call, which can
  // come from a pointer move or a press. It is a scrub of the playhead or the trim of a segment
  // edge. `useTimelineGesture` creates it.
  const gestureRef = useRef<TimelineScrubGesture | null>(null);
  const samples = useGestureSamples({
    laneRef,
    scrollRef,
    gestureRef,
    canSeek,
    canUsePreciseSeek,
    seekToPts,
    onApproximateSeek,
    totalDurationSeconds,
    probe,
    sourceId,
    virtual,
  });
  const { gestureSeekTargetRef, snapRulerRef, snapTrackRef } = samples;
  const gesture = useTimelineGesture({
    gestureRef,
    scrollRef,
    scrollLeftRef,
    samples,
  });

  // The time under the pointer is a pixel position, so the label marks it as approximate.
  const hoverLabelOf = (seconds: number) =>
    t("timeline.hoverTime", { time: formatElapsedTimecode(seconds, timecodeDisplay) });
  const { hoverRef, getHover, hoverRulerRef, hoverLabelRef, hoverTrackRef } =
    useTimelineHoverLine({
      laneRef,
      scrollRef,
      gestureRef,
      hasTimeAxis: media !== null && !isIndeterminate,
      totalDurationSeconds,
      labelOf: hoverLabelOf,
    });

  const handleScroll = (event: React.UIEvent<HTMLDivElement>) => {
    recordScroll(event.currentTarget.scrollLeft);
    // The lane moved under a pointer that did not move, so the time under it changed.
    hoverRef.current?.refresh();
  };

  useDragResampling({
    gestureRef,
    isSnapSuppressedRef: samples.isSnapSuppressedRef,
    canUsePreciseSeek,
    virtual,
  });

  const {
    scrubHandlers,
    handlePointerMove,
    segmentEdgeHandlers,
    segmentContextMenuHandler,
  } = useTimelinePointerHandlers({
    laneRef,
    gestureRef,
    canSeek,
    canTrimEdges,
    readTrimStart,
    getHover,
    samples,
    gesture,
  });

  // The hover handlers of the two lanes. A pointer event from a scrub surface or a segment
  // in the track lane bubbles to the lane, and the controller hides the line while a drag
  // runs or a button is held.
  const handleHoverMove = (event: React.PointerEvent<HTMLDivElement>) => {
    getHover().move(event);
  };
  const handleHoverLeave = () => {
    getHover().leave();
  };

  // The ruler lane is a scrub surface and a hover surface, so its move handler does both.
  const handleRulerPointerMove = (event: React.PointerEvent<HTMLDivElement>) => {
    handlePointerMove(event);
    handleHoverMove(event);
  };

  return (
    // The section fills the timeline area of the shell, which holds the height that the user
    // sets with the splitter (`TimelineArea`). The ruler row keeps its height, and the track
    // row takes the rest, so a taller timeline gives the segments more height.
    <section className="relative flex min-h-0 flex-1 flex-col border-t border-timeline-divider bg-timeline-background text-foreground select-none">
      {/*
       * overflow-x: scroll shows the horizontal scrollbar at every zoom factor, also when
       * nothing overflows. With `auto`, a scrollbar that takes layout height appeared at the
       * first zoom and the track row became shorter by its height. With `scroll`, the panel
       * always gives that height to the scrollbar, so the rows keep one height at every zoom
       * factor.
       *
       * The scrollbar is the styled scrollbar of globals.css on every platform. Windows
       * styles every scrollbar. On macOS, `data-timeline-scroller` gives the style to this
       * element only (ADR 086). The web view draws a styled scrollbar as a classic scrollbar
       * of 8px, so the track row has one height on Windows and on macOS, with every system
       * setting. While the content overflows, the thumb shows at all times. When nothing
       * overflows, it has no thumb. Its track is transparent, so the strip shows the
       * timeline background of the section. This element does not use the system scrollbar
       * of macOS: with the default system setting and a trackpad, that is an overlay
       * scrollbar that fades out after a zoom and comes back only when the view scrolls, so
       * the user could not find it to move the view.
       *
       * scrollbar-gutter cannot reserve that height: it reserves space only at the
       * inline-start and inline-end edges, which hold the vertical scrollbar in a horizontal
       * writing mode.
       *
       * overscroll-behavior-x: contain stops a horizontal flick at the content edge from
       * engaging the web view's rubber-band or back gesture.
       *
       * The left scroll padding is the gutter width. The gutter is sticky and covers the left
       * edge of the viewport, so a scroll that brings a focused segment into view stops to
       * the right of the gutter and not under it.
       */}
      <div
        ref={scrollRef}
        data-timeline-scroller=""
        onScroll={handleScroll}
        className="flex min-h-0 flex-1 flex-col overflow-x-scroll overflow-y-hidden overscroll-x-contain"
        style={{ scrollPaddingLeft: TIMELINE_GUTTER_WIDTH_PX }}
      >
        {/*
         * Shared width ancestor for both the ruler row and track row.
         * Putting the zoomed width on this shared ancestor ensures the ruler lane and
         * the track lane span one rectangle by construction, which `seekFromClientX`
         * (`useGestureSamples`) depends on.
         *
         * overflow-x: clip cuts off content that goes past the end of the lane, such as the
         * playhead at the end of the source. A tick label near the end is anchored inside
         * the lane (see TimelineRuler), so the clip does not cut it. Without the clip,
         * that content adds to the scroll range, and the panel scrolls at zoom 1. `clip`
         * does not make a scroll container, but `hidden` does. So the sticky gutters keep
         * the outer scroll container as their scrollport.
         *
         * At 100%, the clip cuts off the right half of the playhead head. The tip and the
         * visible half of the line stay on the end of the lane. This is the mirror of 0%,
         * where the sticky gutter covers the left half.
         *
         * `group/timeline` lets the hover line read the state of the segment tooltip in the
         * track row from the ruler row (see TimelineDragAids).
         */}
        <div
          className="group/timeline flex min-w-[900px] flex-1 flex-col overflow-x-clip"
          style={{
            width: `calc(${TIMELINE_GUTTER_WIDTH_PX}px + (100% - ${TIMELINE_GUTTER_WIDTH_PX}px) * ${zoom})`,
          }}
        >
          {/*
           * Ruler Row (~28px tall). The divider under the ruler is drawn by the gutter and the
           * lane, not by the row. The track playhead extends 1px up over that divider, and
           * the gutter's own border keeps that pixel under the sticky gutter when the
           * playhead scrolls behind it.
           */}
          <div className="flex h-7 shrink-0">
            {/*
             * Gutter header pinned sticky on the left. It holds the zoom controls, so they
             * stay in view at every scroll position. It is outside the lane, so a press on a
             * button there is not a scrub.
             */}
            <div className="sticky left-0 z-40 flex w-[96px] shrink-0 items-center justify-center border-r border-b border-timeline-divider bg-chrome">
              <TimelineZoomControls />
            </div>

            {/*
             * Ruler track with time markers and tick marks, and the pointer scrub
             * surface of the panel. A primary pointerdown starts a scrub gesture,
             * capturing the pointer so dragging past the ruler keeps scrubbing.
             * Segment buttons take the click over their own span to select the segment;
             * a press-and-drag that starts on a segment neither selects a seek nor scrubs,
             * so the track lane below is not a seek surface where segments cover the
             * source, except in the strips of track above and below them (see
             * TimelineSeekSlider). This rectangle has the same left edge and the same
             * width as the track lane rectangle, so `seekFromClientX` maps a coordinate
             * identically.
             *
             * Pointer only, by intent: the keyboard path is the window-level layer, which
             * answers wherever focus is. Two handlers for one behaviour would move the
             * playhead twice for one key press, and the capture phase gives the slider no
             * way to yield — the global layer has already decided by the time a React
             * handler runs.
             *
             * The seek surface below keeps `role="slider"`. The window layer serves the
             * arrow keys, Home and End wherever the focus is, so `aria-valuenow` changes
             * for each of them: Left and Right jump in time, Up and Down go to the previous
             * and the next edit point, and Home and End go to the first and the last
             * frame. The element has no key handler of its own, and Page Up and Page Down
             * are not bound, so it does not implement the ARIA slider key set exactly.
             *
             * The lane is also a hover surface for the hover line.
             */}
            <div
              ref={laneRef}
              {...scrubHandlers}
              onPointerMove={handleRulerPointerMove}
              onPointerLeave={handleHoverLeave}
              className="relative flex-1 touch-none border-b border-timeline-divider bg-timeline-ruler"
            >
              {/* Timecode labels, major ticks and minor ticks (see TimelineRuler) */}
              <div className="relative h-full w-full font-mono text-[10px]">
                <TimelineRuler
                  ticks={rulerTicks}
                  minorSeconds={minorSeconds}
                  startAnchoredCount={rulerEdgeAnchors.start}
                  endAnchoredCount={rulerEdgeAnchors.end}
                />
              </div>

              {/*
               * An open source with no extent (ADR 007, step 4) has no ticks, no playhead
               * and no click-to-seek. The note says why, in the place the ticks would be.
               * It uses the same condition that hides the playhead.
               */}
              {media && isIndeterminate && (
                <div className="pointer-events-none absolute inset-0 flex items-center px-2 text-2xs text-muted-foreground">
                  {t("timeline.durationUnknown")}
                </div>
              )}

              {/* Playhead in the ruler (see RulerPlayhead) */}
              {media && !isIndeterminate && (
                <RulerPlayhead
                  videoStartPts={videoStartPts}
                  videoTimeBase={videoTimeBase}
                  totalDurationSeconds={totalDurationSeconds}
                  ariaLabel={t("timeline.playhead")}
                />
              )}

              {/* The hover line and the snap indicator in the ruler (see TimelineDragAids) */}
              {media && !isIndeterminate && (
                <>
                  <RulerHoverLine lineRef={hoverRulerRef} labelRef={hoverLabelRef} />
                  <RulerSnapIndicator indicatorRef={snapRulerRef} />
                </>
              )}
            </div>
          </div>

          {/* Single-Source Overview Track Row */}
          <div className="flex min-h-0 flex-1">
            {/*
             * Left gutter (~96px wide): the lane label, and under it the number of segments
             * and their total duration (see SegmentSummary). The right padding is 8px and not
             * 12px, so that a millisecond timecode fits (see SegmentSummary). The column
             * clips, so a short track row cuts the summary and does not spill into the ruler.
             */}
            <div className="sticky left-0 z-40 flex w-[96px] shrink-0 flex-col justify-center gap-0.5 overflow-hidden border-r border-timeline-divider bg-chrome pr-2 pl-3">
              <span className="truncate text-xs font-semibold text-chrome-foreground">
                {t("timeline.sourceLane")}
              </span>
              <SegmentSummary probe={probe ?? null} timecodeDisplay={timecodeDisplay} />
            </div>

            {/*
             * Track lane container. It has no vertical padding, so the geometry box, the seek
             * slider and the track playhead span the full track height. The content of the
             * seek slider and the segment layer carry the 8px vertical inset instead.
             *
             * It is the hover surface of the track. The pointer events of the scrub surfaces
             * and the segments in it bubble here. `data-timeline-track` names it for the rule
             * that hides the hover line while the segment tooltip is open.
             */}
            <div
              data-timeline-track=""
              onPointerMove={handleHoverMove}
              onPointerLeave={handleHoverLeave}
              className="relative flex flex-1 items-center bg-timeline-track"
            >
              {media ? (
                /*
                 * Shared geometry box. The seek slider and the segment layer are siblings
                 * inside it. The slider fills the box, so the whole lane height seeks, and
                 * its content wrapper spans the rectangle of the segment layer
                 * (`inset-x-0 inset-y-2`), so `inset-y-1` and the left/width percentages
                 * resolve exactly as they did when the overlays were children of the slider.
                 * Segments are interactive, and interactive content cannot be nested inside a
                 * `role="slider"` element.
                 */
                <div ref={trackBoxRef} className="relative h-full w-full">
                  {/*
                   * Canonical accessible seek surface (see TimelineSeekSlider). The panel
                   * creates its content here, so a render of the slider for a new position
                   * does not render the source bar or the pending In marks again.
                   */}
                  <TimelineSeekSlider
                    videoStartPts={videoStartPts}
                    videoTimeBase={videoTimeBase}
                    totalDurationSeconds={totalDurationSeconds}
                    ariaLabel={t("timeline.seekSlider")}
                    canSeek={canSeek}
                    scrubHandlers={scrubHandlers}
                    timecodeDisplay={timecodeDisplay}
                  >
                    {/*
                     * Full-source background layer. The export cuts away each part of the
                     * source that no segment covers, so this bar is drawn as excluded: a
                     * quiet diagonal hatch on the track colour, inside a thin outline. The
                     * segments above it are solid, so the kept parts read as footage and
                     * the cut parts do not. The file name is in the title bar.
                     *
                     * At a high zoom the bar can be more than a million pixels wide, and
                     * the playhead above it moves on every frame, so the engine repaints
                     * parts of the bar often. Two rules keep that repaint cheap:
                     *
                     * - The hatch is an 8px tile that repeats, and not one gradient across
                     *   the bar. 8px is a whole number of device pixels at 125%, 150% and
                     *   175% scaling. The tile gives 1px lines at a 5.66px period, and its
                     *   two stripes meet the stripes of the next tiles, so the hatch has no
                     *   seam.
                     * - The outline is solid. A dashed border on a bar of that length costs
                     *   more to paint, and the hatch already marks the bar as cut.
                     */}
                    {/* One bar for each clip of the sequence (see ClipBars, ADR 052). */}
                    <ClipBars totalDurationSeconds={totalDurationSeconds} />

                    {/* Pending In trail and mark (see PendingInTrackMarks) */}
                    <PendingInTrackMarks
                      videoStartPts={videoStartPts}
                      videoTimeBase={videoTimeBase}
                      totalDurationSeconds={totalDurationSeconds}
                    />
                  </TimelineSeekSlider>

                  {/* Completed segment overlays (see SegmentLayer) */}
                  <SegmentLayer
                    sourceId={sourceId}
                    videoStartPts={videoStartPts}
                    videoTimeBase={videoTimeBase}
                    totalDurationSeconds={totalDurationSeconds}
                    laneWidthPx={laneWidthPx}
                    timecodeDisplay={timecodeDisplay}
                    viewportRef={scrollRef}
                    edgePointerHandlers={segmentEdgeHandlers}
                    onSegmentContextMenu={segmentContextMenuHandler}
                    trimEdges={trimEdges}
                    outFrameGrids={frameBandGrids}
                  />

                  {/*
                   * The audio envelope of each clip whose source shows it, over the segments
                   * and under the clip labels (see WaveformLayer, ADR 056)
                   */}
                  <WaveformLayer
                    totalDurationSeconds={totalDurationSeconds}
                    laneWidthPx={laneWidthPx}
                    viewportWidthPx={viewportWidthPx}
                    scrollRef={scrollRef}
                  />

                  {/* The file name and the menu of each clip (see ClipLabels, ADR 052) */}
                  <ClipLabels totalDurationSeconds={totalDurationSeconds} />

                  {/* The junction where dropped videos go (see DropJunctionLine, ADR 052) */}
                  <DropJunctionLine />

                  {/* The new extent of a segment that a trim moves (see SegmentTrimPreview) */}
                  <SegmentTrimPreview
                    videoStartPts={videoStartPts}
                    videoTimeBase={videoTimeBase}
                    totalDurationSeconds={totalDurationSeconds}
                  />

                  {/*
                   * The band of the frame at the playhead, under the track playhead (see
                   * TrackFrameBand). It mounts only at a high zoom on the exact frame grid, so
                   * at other times it adds no render per presented frame.
                   */}
                  {frameBandGrids.length > 0 && (
                    <TrackFrameBand
                      videoStartPts={videoStartPts}
                      videoTimeBase={videoTimeBase}
                      totalDurationSeconds={totalDurationSeconds}
                      grids={frameBandGrids}
                    />
                  )}

                  {/* Track playhead, after the segment group (see TrackPlayhead) */}
                  {!isIndeterminate && (
                    <TrackPlayhead
                      videoStartPts={videoStartPts}
                      videoTimeBase={videoTimeBase}
                      totalDurationSeconds={totalDurationSeconds}
                      canSeek={canSeek}
                      scrubHandlers={scrubHandlers}
                    />
                  )}

                  {/* The hover line and the snap indicator in the track (see TimelineDragAids) */}
                  {!isIndeterminate && (
                    <>
                      <TrackHoverLine lineRef={hoverTrackRef} />
                      <TrackSnapIndicator indicatorRef={snapTrackRef} />
                    </>
                  )}
                </div>
              ) : mediaStatus === "loading" ? (
                /*
                 * The first import is in progress. A pulsing bar takes the rectangle of the
                 * source bar that replaces it. The preview announces the load, so the bar
                 * is hidden from assistive technology. The track hover colour stands apart
                 * from the track in both themes. The ruler colour does not: in the dark
                 * theme it is only a little darker than the track, and the bar almost
                 * disappears.
                 */
                <div
                  aria-hidden="true"
                  className="absolute inset-x-0 inset-y-2 animate-pulse rounded-lg bg-timeline-track-hover motion-reduce:animate-none"
                />
              ) : (
                /*
                 * Empty track. The dashed outline takes the rectangle of the source bar.
                 * The message is smaller than the preview's empty state, which carries the
                 * call to action, so the two do not compete.
                 */
                <div className="absolute inset-x-0 inset-y-2 flex items-center justify-center rounded-lg border border-dashed border-timeline-divider text-xs text-muted-foreground">
                  {t("timeline.emptyHint")}
                </div>
              )}
            </div>
          </div>
        </div>
      </div>

      {/* The follow of the playhead. It renders nothing (see PlayheadFollow). */}
      <PlayheadFollow
        media={media}
        sourceId={sourceId}
        totalDurationSeconds={totalDurationSeconds}
        isIndeterminate={isIndeterminate}
        canSeek={canSeek}
        laneWidthPx={laneWidthPx}
        viewportWidthPx={viewportWidthPx}
        scrollRef={scrollRef}
        scrollLeftRef={scrollLeftRef}
        userScrolledRef={userScrolledRef}
        gestureRef={gestureRef}
        gestureSeekTargetRef={gestureSeekTargetRef}
      />

      {/* The notice of a trim that was not applied (see TrimNotice) */}
      <TrimNotice />
    </section>
  );
}
