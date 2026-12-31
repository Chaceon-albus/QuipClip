/**
 * The viewport of the timeline panel: the width of the scroll container, its scroll position and
 * the zoom (ADR 007).
 *
 * The zoom factor lives in the viewport store, so the zoom buttons and the window keyboard layer
 * can change it. This hook reports the ceiling of the zoom to that store, and it owns the scroll
 * position: it applies the anchor of each zoom after React commits the new width.
 */

import { useEffect, useLayoutEffect, useRef, useState, type RefObject } from "react";
import {
  calculateAnchorRatio,
  calculateAnchoredScrollLeft,
  calculateMaxZoom,
  calculateWheelZoomFactor,
  clampScrollLeftToFollowWindow,
  resolvePlayheadOrCentreAnchor,
  timelineViewportStore,
  type TimelineZoomAnchorPoint,
} from "@/features/timeline";
import type { Rational } from "@/types/project";
import { calculateVisibleLane, type ClientRange } from "./edgeAutoScroll";

/**
 * The visible part of the lane, in client pixels (`calculateVisibleLane`). The right edge is
 * the fractional right of the rectangle and not `clientWidth`, which is rounded. The scroll
 * container of the panel has no border, no padding and no vertical scrollbar, so its rectangle is
 * its visible area.
 */
export function readVisibleLane(scrollEl: HTMLElement): ClientRange {
  return calculateVisibleLane(scrollEl.getBoundingClientRect());
}

export interface TimelineViewportInput {
  /** The zoom factor that this render draws. */
  readonly zoom: number;
  /** The source of the sequence. A change of it returns the zoom to 1. */
  readonly sourceId: string | null;
  readonly totalDurationSeconds: number | null;
  /** The frame rate that the ceiling of the zoom depends on (`resolveZoomCeilingRate`). */
  readonly ceilingRate: Rational | null;
  /** Reads the drawn playhead in percent of the extent, or null when none is drawn. */
  readonly readPlayheadPercent: () => number | null;
}

export interface TimelineViewport {
  /** The scroll container. */
  readonly scrollRef: RefObject<HTMLDivElement | null>;
  /** The ruler lane. The track lane has the same left edge and the same width. */
  readonly laneRef: RefObject<HTMLDivElement | null>;
  /** The mirror of `scrollLeft`. Each write of `scrollLeft` also writes it. */
  readonly scrollLeftRef: RefObject<number>;
  /** True while a pan by the user suspends the playback follow (PlayheadFollow). */
  readonly userScrolledRef: RefObject<boolean>;
  /** The width of the scroll container, rounded to a whole pixel. 0 before the first measure. */
  readonly viewportWidthPx: number;
  /** Records the `scrollLeft` of a scroll event of the container. */
  readonly recordScroll: (nextScrollLeft: number) => void;
}

export function useTimelineViewport({
  zoom,
  sourceId,
  totalDurationSeconds,
  ceilingRate,
  readPlayheadPercent,
}: TimelineViewportInput): TimelineViewport {
  // The zoom factor of the last commit. The layout effect that applies an anchor reads it as
  // the factor of the view before the zoom, because the DOM already has the new width then.
  const committedZoomRef = useRef<number>(zoom);

  const [viewportWidthPx, setViewportWidthPx] = useState<number>(0);
  const lastWidthRef = useRef<number>(0);
  const scrollRef = useRef<HTMLDivElement | null>(null);
  const laneRef = useRef<HTMLDivElement | null>(null);

  // scrollLeft is mirrored in a ref because reading scrollRef.current.scrollLeft
  // on the per-frame effect path (PlayheadFollow) would force a synchronous layout on every
  // frame. The per-frame path must cause zero forced layouts.
  const scrollLeftRef = useRef<number>(0);
  const userScrolledRef = useRef<boolean>(false);

  const recordScroll = (nextScrollLeft: number) => {
    // A scroll this component caused has already written the mirror, so a value that
    // differs from the mirror is the user's. A flag cannot do this: `scrollLeft =` fires
    // its event asynchronously, so a flag is cleared by whichever event arrives first
    // rather than by the one that matches it, and a write that changes nothing fires no
    // event at all and would leave the flag set forever.
    if (nextScrollLeft !== scrollLeftRef.current) {
      userScrolledRef.current = true;
    }
    scrollLeftRef.current = nextScrollLeft;
  };

  useLayoutEffect(() => {
    const container = scrollRef.current;
    if (!container) {
      return;
    }

    const initialWidth = Math.round(container.clientWidth);
    if (initialWidth > 0 && lastWidthRef.current !== initialWidth) {
      lastWidthRef.current = initialWidth;
      setViewportWidthPx(initialWidth);
    }

    if (typeof ResizeObserver === "undefined") {
      return;
    }

    const observer = new ResizeObserver((entries) => {
      const entry = entries[0];
      if (!entry) return;
      const roundedWidth = Math.round(entry.contentRect.width);
      if (lastWidthRef.current !== roundedWidth) {
        lastWidthRef.current = roundedWidth;
        setViewportWidthPx(roundedWidth);
      }
    });

    observer.observe(container);

    return () => {
      observer.disconnect();
    };
  }, []);

  // The ceiling depends on the nominal frame rate, so one frame can reach the width of the
  // frame bands at every common rate (`calculateMaxPixelsPerSecond`). The rate is the one of
  // the timecode and the frame step: the average frame rate, else the real frame rate. On a
  // sequence of several clips it is the highest rate of the clips (ADR 052). The ceiling counts
  // at most 240 fps (`MAX_ZOOM_CEILING_FRAME_RATE_FPS`), so a real frame rate that a probe
  // reports far above the frames of the file cannot give a huge ceiling.
  const maxZoom = calculateMaxZoom(totalDurationSeconds, viewportWidthPx, ceilingRate);

  // Reports the ceiling to the viewport store, which clamps the zoom to it, as a resize, a new
  // extent or a new source rate requires. Every zoom path reads the ceiling from the store: the
  // wheel (`zoomBy`), the zoom keys and buttons (`zoomIn`, `zoomOut`) and Fit. A layout effect,
  // so a clamped zoom renders before the paint.
  useLayoutEffect(() => {
    timelineViewportStore.getState().setMaxZoom(maxZoom);
  }, [maxZoom]);

  // Non-passive wheel listener allows preventDefault() on zoom gestures
  useEffect(() => {
    const el = scrollRef.current;
    if (!el) return;
    const onWheel = (event: WheelEvent) => {
      const viewport = timelineViewportStore.getState();
      if (viewport.maxZoom <= 1) return;
      if (event.shiftKey) return;
      // event.ctrlKey is deliberately NOT excluded because trackpad pinch gestures
      // arrive as wheel events with event.ctrlKey = true. Handling them here and
      // calling preventDefault() also suppresses the web view's own zoom over this panel.
      // A gesture that is meaningfully horizontal belongs to the pan, and only a
      // clearly vertical one is a zoom. Requiring clear vertical dominance prevents
      // horizontal trackpad pans from being stolen by brief vertical jitter.
      if (Math.abs(event.deltaX) > Math.abs(event.deltaY) * 0.5) return;
      event.preventDefault();

      const laneEl = laneRef.current;
      if (!laneEl) return;

      const rect = laneEl.getBoundingClientRect();
      const ratio = calculateAnchorRatio(event.clientX, rect.left, rect.width);
      const factor = calculateWheelZoomFactor(event.deltaY, event.deltaMode);

      // The store changes synchronously, so a second wheel event before the next render reads
      // the advanced zoom, and its anchor replaces the first one. The lane rectangle is then
      // still the one of the last commit, and the time under the pointer is the same in both.
      viewport.zoomBy(factor, {
        kind: "point",
        point: {
          ratio,
          viewportOffsetPx: event.clientX - el.getBoundingClientRect().left,
        },
      });
    };

    el.addEventListener("wheel", onWheel, { passive: false });
    return () => el.removeEventListener("wheel", onWheel);
  }, []);

  // The ref holds the reader of the latest render. It is updated in a layout effect that comes
  // before the zoom effect below, so both run in that order in one commit.
  const readPlayheadPercentRef = useRef(readPlayheadPercent);
  useLayoutEffect(() => {
    readPlayheadPercentRef.current = readPlayheadPercent;
  });

  // Writes scrollLeft after React commits the new width, so the browser does not clamp it
  // against the old scrollWidth. The anchor of the zoom decides the value:
  //
  // - `point` (the wheel) holds the time under the pointer.
  // - `playheadOrCentre` (the keys and the buttons) resolves the playhead, or the centre of
  //   the visible lane, from the view before the zoom: the zoom of the last commit, the
  //   mirror of scrollLeft and the width of the container. The mirror still holds the value
  //   from before the zoom, because a scroll that the new width causes has not reached
  //   recordScroll yet. A held playhead then stays in the window of the follow.
  // - `start` (Fit) goes to scrollLeft 0.
  //
  // A zoom with no anchor, such as the clamp from a resize, keeps the scroll position.
  useLayoutEffect(() => {
    const previousZoom = committedZoomRef.current;
    committedZoomRef.current = zoom;
    const anchor = timelineViewportStore.getState().takeAnchor();
    if (!anchor) return;

    const scrollEl = scrollRef.current;
    const laneEl = laneRef.current;
    if (!scrollEl || !laneEl) return;

    let nextScrollLeft = 0;
    if (anchor.kind !== "start") {
      const scrollRect = scrollEl.getBoundingClientRect();
      // The point to hold comes from the fractional width of the container, which is the
      // `100%` of the lane width rule. The rounded width would place it off by up to half a
      // pixel times the zoom. The visibility test takes the rounded width that PlayheadFollow
      // reads (`lastWidthRef` holds the value of `viewportWidthPx`), so the two agree.
      let point: TimelineZoomAnchorPoint;
      let heldPlayheadPercent: number | null = null;
      if (anchor.kind === "point") {
        point = anchor.point;
      } else {
        const resolved = resolvePlayheadOrCentreAnchor({
          zoom: previousZoom,
          viewportWidthPx: scrollRect.width,
          followViewportWidthPx: lastWidthRef.current,
          scrollLeftPx: scrollLeftRef.current,
          playheadPercent: readPlayheadPercentRef.current(),
        });
        point = resolved;
        heldPlayheadPercent = resolved.heldPlayheadPercent;
      }

      const laneRect = laneEl.getBoundingClientRect();
      const maxScrollLeftPx = Math.max(0, scrollEl.scrollWidth - scrollEl.clientWidth);
      nextScrollLeft = calculateAnchoredScrollLeft(
        scrollEl.scrollLeft,
        point.ratio,
        scrollRect.left + point.viewportOffsetPx,
        laneRect.left,
        laneRect.width,
        maxScrollLeftPx,
      );

      // A held playhead stays where the follow sees it, so the playback follow does not page
      // after the zoom. The clamp can leave the scroll range, and the range wins.
      if (heldPlayheadPercent !== null) {
        const inFollowWindow = clampScrollLeftToFollowWindow({
          scrollLeftPx: nextScrollLeft,
          playheadPercent: heldPlayheadPercent,
          zoom,
          followViewportWidthPx: lastWidthRef.current,
        });
        nextScrollLeft = Math.max(0, Math.min(maxScrollLeftPx, inFollowWindow));
      }
    }

    scrollEl.scrollLeft = nextScrollLeft;
    // The browser clamps the value and snaps it to the device pixel grid. The mirror takes
    // the value it kept, so the scroll event of this write matches the mirror, and recordScroll
    // does not take the write for a pan by the user.
    scrollLeftRef.current = scrollEl.scrollLeft;
  }, [zoom]);

  // Reset zoom when the active source changes. PlayheadFollow resets scrollLeft for the same
  // change, because that write must come before its follow effects in the commit.
  useEffect(() => {
    timelineViewportStore.getState().reset();
  }, [sourceId]);

  return {
    scrollRef,
    laneRef,
    scrollLeftRef,
    userScrolledRef,
    viewportWidthPx,
    recordScroll,
  };
}
