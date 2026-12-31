/**
 * The pointer handlers of the timeline: the press, the move and the release of the one pointer
 * gesture, for a scrub of the playhead (ADR 022, ADR 035) and for the trim of a segment edge
 * (ADR 030).
 *
 * A press on a scrub surface starts the gesture in the scrub mode, and a press on an edge hit area
 * starts it in the trim mode. The ruler lane or the scrub surface captures the pointer, so the same
 * move and release handlers serve both modes.
 */

import {
  useEffect,
  useLayoutEffect,
  useRef,
  useState,
  type PointerEvent as ReactPointerEvent,
  type RefObject,
} from "react";
import {
  isModalLayerOpen,
  nativeContextMenuState,
} from "@/components/layout/nativeContextMenuState";
import { getShortcutPlatform } from "@/components/layout/shortcutBindings";
import { sequencePlayback } from "@/features/sequence";
import type { ScrubSurfaceHandlers } from "./PlayheadLayer";
import { segmentContextMenu } from "./segmentContextMenu";
import { clickSegmentEdge } from "./segmentEdgeClick";
import type { SegmentEdge } from "./segmentEdges";
import type {
  SegmentContextMenuHandler,
  SegmentEdgePointerHandlers,
} from "./SegmentLayer";
import { isContextMenuPress } from "./segmentMenuModel";
import { isSelectionTogglePress } from "./segmentSelectionPress";
import { segmentTrimSession, type SegmentTrimBeginInput } from "./segmentTrimSession";
import type { TimelineHoverLine } from "./timelineHover";
import {
  createSegmentClickGuard,
  planPointerRelease,
  shouldResumeAfterGesture,
  takePlaybackAtPress,
} from "./timelinePointerRelease";
import type { TimelineScrubGesture } from "./timelineScrub";
import type { GestureSamples } from "./useGestureSamples";
import type { TimelineGestureControls } from "./useTimelineGesture";

/** The facts of the source and the sequence that decide whether a press can start a trim. */
export type TrimStartFacts = Pick<
  SegmentTrimBeginInput,
  "hasActiveSource" | "probe" | "totalDurationSeconds" | "sequence"
>;

export interface TimelinePointerHandlersInput {
  /** The ruler lane, which captures the pointer of an edge press. */
  readonly laneRef: RefObject<HTMLDivElement | null>;
  /** The pointer gesture, or null until the first `getGesture` call, from a move or a press. */
  readonly gestureRef: RefObject<TimelineScrubGesture | null>;
  readonly canSeek: boolean;
  /** True when a drag on at least one edge can trim it (`resolveTrimEdgeSpan`). */
  readonly canTrimEdges: boolean;
  /** Reads the facts of a trim start, at the press and again at the drag threshold. */
  readonly readTrimStart: () => TrimStartFacts;
  readonly getHover: () => TimelineHoverLine;
  readonly samples: Pick<
    GestureSamples,
    "gestureModeRef" | "isSnapSuppressedRef" | "isPointerReleaseRef"
  >;
  readonly gesture: TimelineGestureControls;
}

export interface TimelinePointerHandlers {
  /**
   * The pointer handlers of the three scrub surfaces: the ruler lane, the seek slider and the hit
   * area of the track playhead.
   */
  readonly scrubHandlers: ScrubSurfaceHandlers;
  /** The move handler of `scrubHandlers`, for the ruler lane, which is also a hover surface. */
  readonly handlePointerMove: (event: ReactPointerEvent<HTMLDivElement>) => void;
  /** The handlers of the segment edges. The identity is stable. */
  readonly segmentEdgeHandlers: SegmentEdgePointerHandlers;
  /** Opens the context menu of a segment. The identity is stable. */
  readonly segmentContextMenuHandler: SegmentContextMenuHandler;
}

export function useTimelinePointerHandlers({
  laneRef,
  gestureRef,
  canSeek,
  canTrimEdges,
  readTrimStart,
  getHover,
  samples: { gestureModeRef, isSnapSuppressedRef, isPointerReleaseRef },
  gesture: { getGesture, getAutoScroll, trimPressRef, pressPlayback },
}: TimelinePointerHandlersInput): TimelinePointerHandlers {
  // The pointer of the last press in the trim mode, until its release. The click that the
  // browser sends after that release does nothing (`segmentClickGuard`): the release already
  // did the click of the edge, or it ended a drag.
  const trimPointerIdRef = useRef<number | null>(null);
  const [segmentClickGuard] = useState(createSegmentClickGuard);

  // A press does not start a gesture while a native context menu is open or on its way
  // (`nativeContextMenuState`). The page builds the menu of a segment before it shows it, and a
  // press in that interval would hold the pointer. The menu then takes the release, and the
  // gesture would stay active after the menu closes.
  const handlePointerDown = (event: ReactPointerEvent<HTMLDivElement>) => {
    if (
      !canSeek ||
      event.button !== 0 ||
      !event.isPrimary ||
      nativeContextMenuState.isOpen()
    ) {
      return;
    }
    try {
      event.currentTarget.setPointerCapture(event.pointerId);
    } catch {
      // setPointerCapture can throw for an inactive pointer.
    }
    isSnapSuppressedRef.current = event.altKey;
    getHover().hide();
    const gesture = getGesture();
    // A press during an active gesture does not start another one, so it keeps the arming.
    if (!gesture.isActive()) {
      getAutoScroll().begin(event.clientX);
      // A trim-mode press whose release never arrived, such as one that went to another
      // application, no longer names this pointer.
      trimPointerIdRef.current = null;
      // Read before the seek at pointer down. That seek keeps a playback running, and the
      // first scrub sample of a drag pauses it, so the release reads this value. The press
      // first ends a program play (ADR 074), so it seeks as from a paused playback.
      pressPlayback.pressScrub(
        takePlaybackAtPress({
          endProgramPlay: sequencePlayback.endProgramPlay,
          isPlaying: () => sequencePlayback.store.getState().isPlaying,
        }),
      );
    }
    gesture.begin(event.pointerId, event.clientX);
  };

  /**
   * A press on the edge hit area of a segment (ADR 030). With the condition of a trim, the
   * press starts the gesture in the trim mode, and the ruler lane captures the pointer, so every
   * later event of that pointer reaches the scrub handlers of the lane. The lane is always
   * mounted, while a zoom or an edit can remove the edge under the pointer. The seek at pointer
   * down of the gesture sends nothing in the trim mode (`trimFromClientX`), because a release
   * before the drag threshold is the click of the edge, and that click seeks to the stored
   * boundary.
   *
   * Without the condition (`canTrimEdges`: a precise seek and an exact frame grid), or when the
   * capture fails, the press is left to the segment button, and its click is the click of the
   * edge (ADR 007). A source that is not on the exact grid therefore never starts a trim.
   *
   * A press that opens the context menu of the segment (`isContextMenuPress`) never starts a
   * trim: the secondary button, and on macOS the primary button with Control held. A press with
   * the primary modifier (`isSelectionTogglePress`) never starts a trim either, because its
   * click adds the segment to the selection or removes it (ADR 045). No press starts a trim
   * while a native context menu is open or on its way, as for `handlePointerDown`.
   *
   * The trim runs on the gesture of the scrub, so it gets the scrub cursor of that gesture
   * (`scrubCursor.ts`): past the drag threshold the resize cursor shows everywhere in the window
   * until the gesture ends, by every path. A release before the threshold keeps the cursor of
   * the element under the pointer, as a click does.
   */
  const handleEdgePointerDown = (
    segmentId: string,
    edge: SegmentEdge,
    event: ReactPointerEvent<HTMLElement>,
  ) => {
    const laneEl = laneRef.current;
    const gesture = getGesture();
    const platform = getShortcutPlatform();
    if (
      event.button !== 0 ||
      !event.isPrimary ||
      isContextMenuPress(event, platform) ||
      isSelectionTogglePress(event, platform) ||
      nativeContextMenuState.isOpen() ||
      !laneEl ||
      !canTrimEdges ||
      gesture.isActive()
    ) {
      return;
    }
    if (!segmentTrimSession.canBegin({ segmentId, edge, ...readTrimStart() })) {
      return;
    }
    try {
      laneEl.setPointerCapture(event.pointerId);
    } catch {
      return;
    }
    gestureModeRef.current = "trim";
    trimPressRef.current = { segmentId, edge };
    // The armed press locks Rename Segment until it ends or becomes a trim (ADR 065).
    segmentTrimSession.armPress({ segmentId, edge });
    trimPointerIdRef.current = event.pointerId;
    // A trim never resumes the playback, also when it stops and the rest of the drag scrubs.
    pressPlayback.pressTrim();
    isSnapSuppressedRef.current = event.altKey;
    getHover().hide();
    getAutoScroll().begin(event.clientX);
    gesture.begin(event.pointerId, event.clientX);
  };

  /**
   * Starts the trim when the gesture of an edge press passes the drag threshold. The session
   * records the boundaries and the playhead before the first scrub seek, and selects the
   * segment. The first sample then runs at once and not in the next frame, so the preview never
   * draws the new edge at the playhead of the time before the trim. When the condition stopped
   * holding after the press, the gesture ends with no seek, and the press did nothing (ADR 007).
   */
  const startTrimDrag = () => {
    const press = trimPressRef.current;
    const gesture = getGesture();
    if (
      press !== null &&
      canTrimEdges &&
      segmentTrimSession.begin({
        ...press,
        ...readTrimStart(),
        // A press held while a dialog opened does not become a trim behind it (ADR 065).
        isModalOpen: isModalLayerOpen(),
      })
    ) {
      segmentTrimSession.armPress(null);
      gesture.sampleNow();
      return;
    }
    trimPressRef.current = null;
    segmentTrimSession.armPress(null);
    gesture.cancel();
  };

  const handlePointerMove = (event: ReactPointerEvent<HTMLDivElement>) => {
    const gesture = getGesture();
    if (gesture.isActive()) {
      isSnapSuppressedRef.current = event.altKey;
    }
    const wasDragging = gesture.isDragging();
    gesture.move(event.pointerId, event.clientX);
    if (!wasDragging && gesture.isDragging() && gestureModeRef.current === "trim") {
      startTrimDrag();
    }
    if (gesture.isDragging()) {
      getAutoScroll().update(event.clientX);
    }
  };

  const handlePointerUp = (event: ReactPointerEvent<HTMLDivElement>) => {
    try {
      if (event.currentTarget.hasPointerCapture?.(event.pointerId)) {
        event.currentTarget.releasePointerCapture(event.pointerId);
      }
    } catch {
      // Ignore release pointer capture failures.
    }
    const gesture = getGesture();
    if (gesture.isActive()) {
      isSnapSuppressedRef.current = event.altKey;
    }
    // The plan reads the gesture before its end, because the end clears the trim-mode press
    // and the playback state of the press.
    const wasGestureActive = gesture.isActive();
    const isDragging = gesture.isDragging();
    const wasPlayingAtPress = pressPlayback.wasPlayingAtPress();
    const release = planPointerRelease({
      pointerId: event.pointerId,
      mode: gestureModeRef.current,
      isGestureActive: wasGestureActive,
      isDragging,
      trimPress: trimPressRef.current,
      trimPointerId: trimPointerIdRef.current,
    });
    isPointerReleaseRef.current = true;
    try {
      gesture.end(event.pointerId, event.clientX);
    } finally {
      isPointerReleaseRef.current = false;
    }
    if (release.endsTrimPointer) {
      trimPointerIdRef.current = null;
      segmentClickGuard.arm();
    }
    if (release.edgeClick !== null) {
      clickSegmentEdge(release.edgeClick.segmentId, release.edgeClick.edge);
    }
    // A drag during playback resumes it after the exact seek of the release (ADR 035). The play
    // runs in the handler of the release, as the play button and the keys run it in theirs. The
    // gesture ends only for its own pointer, so the pointer up of another pointer resumes nothing.
    // The store refuses a resume at the end of the media (`resumeAfterSeek`).
    const playback = sequencePlayback.store.getState();
    if (
      shouldResumeAfterGesture({
        release: release.kind,
        endsGesture: wasGestureActive && !gesture.isActive(),
        isDragging,
        wasPlayingAtPress,
        isSeekDeferred: playback.hasDeferredNavigation,
        hasSeekFailed: playback.error === "seekFailed",
      })
    ) {
      playback.resumeAfterSeek();
    }
  };

  const handlePointerCancel = (event: ReactPointerEvent<HTMLDivElement>) => {
    getGesture().cancel(event.pointerId);
  };

  // The handlers of the segment edges. The segment layer is memoized, so the object is created
  // once, and it calls the handler of the latest render through a ref.
  const edgePointerDownRef = useRef(handleEdgePointerDown);
  useLayoutEffect(() => {
    edgePointerDownRef.current = handleEdgePointerDown;
  });
  const [segmentEdgeHandlers] = useState<SegmentEdgePointerHandlers>(() => ({
    onEdgePointerDown: (segmentId, edge, event) => {
      edgePointerDownRef.current(segmentId, edge, event);
    },
    shouldIgnoreClick: (detail) => segmentClickGuard.consume(detail),
  }));

  // The context menu of a segment does not open while the pointer gesture runs: a press, a
  // scrub or a trim holds the pointer, and the menu would take the release that ends the
  // gesture. The segment layer is memoized, so the handler is created once and reads the
  // gesture when it runs.
  const [segmentContextMenuHandler] = useState(() => {
    const handler: SegmentContextMenuHandler = (segmentId, position) => {
      void segmentContextMenu.open({
        segmentId,
        position,
        isPointerGestureActive: gestureRef.current?.isActive() === true,
      });
    };
    return handler;
  });

  // Every pointer down in the window ends a click guard that no click consumed, so the guard
  // never takes the click of a later press anywhere. The listener is in the capture phase, so
  // it runs before any handler of the press, and it only reads the event: it never cancels or
  // stops it.
  useEffect(() => {
    const onPointerDown = () => {
      segmentClickGuard.clear();
    };
    window.addEventListener("pointerdown", onPointerDown, true);
    return () => {
      window.removeEventListener("pointerdown", onPointerDown, true);
    };
  }, [segmentClickGuard]);

  // `Escape` during a trim reaches the session from the window keyboard layer (ADR 026,
  // ADR 030). The session ends the trim first, and then this canceller ends the gesture, so the
  // final sample of the gesture finds no trim and sends no seek of its own.
  //
  // The bound of a released trim counts only visible time (ADR 030), as the wait for the
  // calibration anchor does (ADR 003), so the panel reports each change of the visibility.
  useEffect(() => {
    segmentTrimSession.setDragCanceller(() => {
      if (gestureModeRef.current === "trim") {
        gestureRef.current?.cancel();
      }
    });
    const onVisibilityChange = () => {
      segmentTrimSession.visibilityChanged(document.visibilityState !== "hidden");
    };
    document.addEventListener("visibilitychange", onVisibilityChange);
    return () => {
      document.removeEventListener("visibilitychange", onVisibilityChange);
      segmentTrimSession.setDragCanceller(null);
      segmentTrimSession.drop();
    };
  }, [gestureModeRef, gestureRef]);

  const scrubHandlers: ScrubSurfaceHandlers = {
    onPointerDown: canSeek ? handlePointerDown : undefined,
    onPointerMove: handlePointerMove,
    onPointerUp: handlePointerUp,
    onPointerCancel: handlePointerCancel,
    onLostPointerCapture: handlePointerCancel,
  };

  return {
    scrubHandlers,
    handlePointerMove,
    segmentEdgeHandlers,
    segmentContextMenuHandler,
  };
}
