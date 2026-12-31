/**
 * The hover line of the timeline panel (`timelineHover.ts`): with no drag running, a line and an
 * approximate timecode show the time under the pointer.
 *
 * The line is drawn by DOM writes, so a pointer move renders nothing.
 */

import { useCallback, useEffect, useLayoutEffect, useRef, type RefObject } from "react";
import { calculateTimelineSecondsFromClientX } from "@/features/timeline";
import {
  calculateHoverLineOffset,
  createTimelineHoverLine,
  hideHoverLine,
  resolveHoverLabelSide,
  writeHoverLine,
  type HoverLineElements,
  type TimelineHoverLine,
} from "./timelineHover";
import type { TimelineScrubGesture } from "./timelineScrub";
import { readVisibleLane } from "./useTimelineViewport";

export interface TimelineHoverLineInput {
  /** The ruler lane, whose rectangle gives the time of a pointer position. */
  readonly laneRef: RefObject<HTMLDivElement | null>;
  /** The scroll container of the panel. */
  readonly scrollRef: RefObject<HTMLDivElement | null>;
  /** The pointer gesture. The line stays hidden while it is active. */
  readonly gestureRef: RefObject<TimelineScrubGesture | null>;
  /** True while media is open and its extent is known. */
  readonly hasTimeAxis: boolean;
  readonly totalDurationSeconds: number | null;
  /** The text of the label for a time in seconds. */
  readonly labelOf: (seconds: number) => string;
}

export interface TimelineHoverLineControls {
  /** The hover controller, or null before its first use. */
  readonly hoverRef: RefObject<TimelineHoverLine | null>;
  /** Returns the hover controller, and creates it at the first call. The identity is stable. */
  readonly getHover: () => TimelineHoverLine;
  /** The line in the ruler lane. */
  readonly hoverRulerRef: RefObject<HTMLDivElement | null>;
  /** The label of the line, in the ruler lane. */
  readonly hoverLabelRef: RefObject<HTMLSpanElement | null>;
  /** The line in the track lane. */
  readonly hoverTrackRef: RefObject<HTMLDivElement | null>;
}

export function useTimelineHoverLine({
  laneRef,
  scrollRef,
  gestureRef,
  hasTimeAxis,
  totalDurationSeconds,
  labelOf,
}: TimelineHoverLineInput): TimelineHoverLineControls {
  // The elements of the hover line (TimelineDragAids). The hook writes to them directly.
  const hoverRulerRef = useRef<HTMLDivElement | null>(null);
  const hoverLabelRef = useRef<HTMLSpanElement | null>(null);
  const hoverTrackRef = useRef<HTMLDivElement | null>(null);
  const hoverRef = useRef<TimelineHoverLine | null>(null);

  // The refs are read at the time of the write, so an element that mounts again is found.
  const hoverElements = (): HoverLineElements => ({
    ruler: hoverRulerRef.current,
    label: hoverLabelRef.current,
    track: hoverTrackRef.current,
  });

  /**
   * Draws the hover line at a client X coordinate, in the frame that the hover controller
   * schedules. Returns false when it cannot, and the controller hides the line.
   *
   * The time is a pixel position, so the label marks it as approximate and the conversion is
   * the approximate one. It is never a seek target or an edit position.
   */
  const drawHoverLine = (clientX: number): boolean => {
    const laneEl = laneRef.current;
    const scrollEl = scrollRef.current;
    if (!hasTimeAxis || totalDurationSeconds === null || !laneEl || !scrollEl) {
      return false;
    }
    const laneRect = laneEl.getBoundingClientRect();
    const visibleLane = readVisibleLane(scrollEl);
    if (clientX < visibleLane.left || clientX > visibleLane.right) {
      return false;
    }
    const seconds = calculateTimelineSecondsFromClientX(
      clientX,
      laneRect.left,
      laneRect.width,
      totalDurationSeconds,
    );
    if (seconds === null) {
      return false;
    }
    // The position in the window is rounded to the device pixel grid, and not the offset from a
    // lane edge that can lie between two device pixels.
    const offsetPx = calculateHoverLineOffset(
      clientX,
      laneRect.left,
      window.devicePixelRatio,
    );
    const lineX = laneRect.left + offsetPx;
    writeHoverLine(hoverElements(), {
      offsetPx,
      text: labelOf(seconds),
      resolveSide: (labelWidthPx) =>
        resolveHoverLabelSide(lineX, labelWidthPx, visibleLane.left, visibleLane.right),
    });
    return true;
  };

  const drawHoverLineRef = useRef(drawHoverLine);
  useLayoutEffect(() => {
    drawHoverLineRef.current = drawHoverLine;
  });

  const getHover = useCallback(() => {
    hoverRef.current ??= createTimelineHoverLine({
      isSuppressed: () => gestureRef.current?.isActive() === true,
      draw: (clientX) => drawHoverLineRef.current(clientX),
      hide: () =>
        hideHoverLine({
          ruler: hoverRulerRef.current,
          label: hoverLabelRef.current,
          track: hoverTrackRef.current,
        }),
    });
    return hoverRef.current;
  }, [gestureRef]);

  // A render of the panel can change the time under a pointer that did not move: a zoom, a
  // resize, a new extent or a new timecode format. The controller draws again only while the
  // line shows.
  useEffect(() => {
    hoverRef.current?.refresh();
  });

  // `useTimelineGesture` ends the gesture and the auto-scroll first, because the panel calls it
  // before this hook.
  useEffect(() => {
    return () => {
      hoverRef.current?.dispose();
    };
  }, []);

  return { hoverRef, getHover, hoverRulerRef, hoverLabelRef, hoverTrackRef };
}
