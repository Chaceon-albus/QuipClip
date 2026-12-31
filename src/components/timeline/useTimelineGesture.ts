/**
 * The life of the one pointer gesture of the timeline (ADR 022, ADR 030), and of the edge
 * auto-scroll of its drag.
 *
 * The two objects are in one module because each one drives the other: a step of the auto-scroll
 * takes a sample of the gesture, and the end of the gesture stops the auto-scroll. Both are created
 * at their first use and live as long as the panel, so they reach the panel only through refs and
 * stable functions.
 */

import { useCallback, useEffect, useRef, useState, type RefObject } from "react";
import {
  pointerSeekHold,
  TIMELINE_GESTURE_KEY,
} from "@/components/layout/pointerSeekHold";
import {
  createEdgeAutoScroll,
  type EdgeAutoScroll,
  type EdgeAutoScrollGeometry,
} from "./edgeAutoScroll";
import { segmentTrimSession } from "./segmentTrimSession";
import {
  createPressPlaybackRecord,
  type PressPlaybackRecord,
  type TrimPress,
} from "./timelinePointerRelease";
import { createTimelineScrubGesture, type TimelineScrubGesture } from "./timelineScrub";
import type { GestureSamples } from "./useGestureSamples";
import { readVisibleLane } from "./useTimelineViewport";

export interface TimelineGestureInput {
  /** The pointer gesture. This hook creates it. The panel shares the ref with its other parts. */
  readonly gestureRef: RefObject<TimelineScrubGesture | null>;
  /** The scroll container of the panel. */
  readonly scrollRef: RefObject<HTMLDivElement | null>;
  /** The mirror of `scrollLeft` (`useTimelineViewport`). */
  readonly scrollLeftRef: RefObject<number>;
  readonly samples: Pick<
    GestureSamples,
    "takeSample" | "forgetSamples" | "gestureModeRef"
  >;
}

export interface TimelineGestureControls {
  /** Returns the gesture, and creates it at the first call. The identity is stable. */
  readonly getGesture: () => TimelineScrubGesture;
  /** Returns the auto-scroll, and creates it at the first call. The identity is stable. */
  readonly getAutoScroll: () => EdgeAutoScroll;
  /** The edge of the trim-mode press of the active gesture, or null. */
  readonly trimPressRef: RefObject<TrimPress | null>;
  /** The playback state at the press of the active gesture. */
  readonly pressPlayback: PressPlaybackRecord;
}

export function useTimelineGesture({
  gestureRef,
  scrollRef,
  scrollLeftRef,
  samples: { takeSample, forgetSamples, gestureModeRef },
}: TimelineGestureInput): TimelineGestureControls {
  const autoScrollRef = useRef<EdgeAutoScroll | null>(null);
  // The edge of a press in the trim mode, until the gesture ends.
  const trimPressRef = useRef<TrimPress | null>(null);
  // The playback state at the scrub-mode press of the active gesture. The release of a drag
  // resumes the playback when the store played then (`shouldResumeAfterGesture`).
  const [pressPlayback] = useState(createPressPlaybackRecord);

  const getGesture = useCallback(() => {
    gestureRef.current ??= createTimelineScrubGesture({
      onSample: takeSample,
      // From the press to each end of the gesture, Play Program and Play Joins do nothing
      // (`pointerSeekHold`, ADR 074): a later sample of the gesture would end their run.
      onStart: () => {
        pointerSeekHold.hold(TIMELINE_GESTURE_KEY);
      },
      // The end of a gesture, by any path, ends its aids: the release, a cancel, a lost
      // capture, a blur of the window, the cancel of PlayheadFollow when seeking stops being
      // possible, and unmount. It also releases the fact that the pointer seeks.
      // It also ends the trim mode. A trim that still drags here ended with no final sample,
      // as at unmount, and it makes no change.
      onFinish: () => {
        autoScrollRef.current?.stop();
        forgetSamples();
        if (segmentTrimSession.isDragging()) {
          segmentTrimSession.drop();
        }
        gestureModeRef.current = "scrub";
        trimPressRef.current = null;
        segmentTrimSession.armPress(null);
        pressPlayback.finish();
        pointerSeekHold.release(TIMELINE_GESTURE_KEY);
      },
    });
    return gestureRef.current;
  }, [gestureRef, takeSample, forgetSamples, gestureModeRef, pressPlayback]);

  /**
   * The edge auto-scroll of a drag. Each step writes scrollLeft and reads the kept value back
   * into the mirror, as the zoom anchor does, so `recordScroll` does not take the step for a
   * pan by the user. The step then samples the drag at once, so the playhead stays at the edge in
   * the same frame as the scroll.
   */
  const getAutoScroll = useCallback(() => {
    autoScrollRef.current ??= createEdgeAutoScroll({
      readGeometry: (): EdgeAutoScrollGeometry | null => {
        const scrollEl = scrollRef.current;
        if (!scrollEl) {
          return null;
        }
        const visibleLane = readVisibleLane(scrollEl);
        return {
          visibleLeftPx: visibleLane.left,
          visibleRightPx: visibleLane.right,
          scrollLeftPx: scrollLeftRef.current,
          maxScrollLeftPx: Math.max(0, scrollEl.scrollWidth - scrollEl.clientWidth),
        };
      },
      writeScrollLeft: (nextScrollLeft) => {
        const scrollEl = scrollRef.current;
        if (!scrollEl) {
          return nextScrollLeft;
        }
        scrollEl.scrollLeft = nextScrollLeft;
        scrollLeftRef.current = scrollEl.scrollLeft;
        return scrollLeftRef.current;
      },
      onScrolled: () => {
        gestureRef.current?.sampleNow();
      },
      isDragging: () => gestureRef.current?.isDragging() === true,
    });
    return autoScrollRef.current;
  }, [gestureRef, scrollRef, scrollLeftRef]);

  // The gesture ends before the auto-scroll stops. The hover line ends after both of them, in the
  // cleanup of `useTimelineHoverLine`.
  useEffect(() => {
    return () => {
      gestureRef.current?.dispose();
      autoScrollRef.current?.stop();
    };
  }, [gestureRef]);

  return { getGesture, getAutoScroll, trimPressRef, pressPlayback };
}
