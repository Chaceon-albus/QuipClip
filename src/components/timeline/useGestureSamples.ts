/**
 * The samples of the pointer gesture of the timeline: what one pointer position does to the
 * playhead (ADR 022), or to the segment edge that a trim moves (ADR 030).
 *
 * The two kinds of samples are in one module because they share their state: the direction of
 * the drag, the snap indicator and the recorded seek target. A trim that cannot go on also ends
 * as a scrub, in the sample that finds it.
 *
 * The gesture outlives the render that created it, so it calls `takeSample`, which reaches the
 * sample functions of the latest render through refs. A layout effect updates these refs, so each
 * passive effect of the panel takes its samples with the seek path of its own render.
 */

import {
  useCallback,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
  type RefObject,
} from "react";
import type { MediaProbe } from "@/features/media";
import {
  getDisplayedElapsedSeconds,
  type PlaybackStoreState,
  type SeekOptions,
} from "@/features/playback";
import { sequencePlayback } from "@/features/sequence";
import { timelineStore } from "@/features/timeline";
import { junctionPtsOf, type VirtualTimeline } from "@/features/timeline/virtualTime";
import type { Pts } from "@/types/project";
import { planScrubSeek, resolveSnapIndicatorRatio } from "./scrubSeekPlan";
import { createSnapBoundaryCache, type SnapBoundary } from "./scrubSnap";
import {
  createTrimSnapBoundaryCache,
  keepOutAtEnd,
  resolveTrimTarget,
  shownTrimTarget,
  trimScrubLeadSeconds,
  type TrimSample,
  type TrimSamplePlace,
} from "./segmentTrim";
import { segmentTrimSession } from "./segmentTrimSession";
import {
  hideSnapIndicator,
  showSnapIndicator,
  type SnapIndicatorElements,
} from "./timelineHover";
import type { TimelineScrubGesture, TimelineScrubPhase } from "./timelineScrub";

const NO_JUNCTIONS: readonly Pts[] = [];

/** The empty boundary list of a sample that cannot snap. */
const NO_SNAP_BOUNDARIES: readonly SnapBoundary[] = [];

export interface GestureSamplesInput {
  /** The ruler lane, whose rectangle gives the time of a pointer position. */
  readonly laneRef: RefObject<HTMLDivElement | null>;
  /** The scroll container of the panel. */
  readonly scrollRef: RefObject<HTMLDivElement | null>;
  /** The pointer gesture that takes the samples, or null until the first `getGesture` call. */
  readonly gestureRef: RefObject<TimelineScrubGesture | null>;
  readonly canSeek: boolean;
  /** The calibration gate: true while a seek to a PTS is possible (ADR 003). */
  readonly canUsePreciseSeek: boolean;
  readonly seekToPts: PlaybackStoreState["seekToPts"];
  readonly onApproximateSeek?: (seconds: number, options?: SeekOptions) => void;
  readonly totalDurationSeconds: number | null;
  /** The probe of the sequence, or undefined while no media is open. */
  readonly probe: MediaProbe | undefined;
  readonly sourceId: string | null;
  /** The axis of a sequence of several clips, or null (`selectSequenceAxis`). */
  readonly virtual: VirtualTimeline | null;
}

export interface GestureSamples {
  /** Takes one sample in the mode of the gesture. The identity is stable. */
  readonly takeSample: (clientX: number, phase: TimelineScrubPhase) => void;
  /** Forgets the drag at the end of a gesture and hides the snap indicator. Stable too. */
  readonly forgetSamples: () => void;
  /** The mode of the pointer gesture. The pointer handlers set it at a press. */
  readonly gestureModeRef: RefObject<"scrub" | "trim">;
  /** True while Alt is held. The pointer events and the key events of Alt write it. */
  readonly isSnapSuppressedRef: RefObject<boolean>;
  /** True during the final sample that a pointer release sends. */
  readonly isPointerReleaseRef: RefObject<boolean>;
  /** The seek target that the last sample left in the store, for PlayheadFollow. */
  readonly gestureSeekTargetRef: RefObject<number | null>;
  /** The snap indicator in the ruler lane. */
  readonly snapRulerRef: RefObject<HTMLDivElement | null>;
  /** The snap indicator in the track lane. */
  readonly snapTrackRef: RefObject<HTMLDivElement | null>;
}

export function useGestureSamples({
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
}: GestureSamplesInput): GestureSamples {
  const videoStartPts = probe?.videoStartPts;
  const videoTimeBase = probe?.videoTimeBase;
  const videoDurationTicks = probe?.videoDurationTicks;

  // The junctions that a drag can snap to (ADR 052).
  const junctions = useMemo(
    () => (virtual === null ? NO_JUNCTIONS : junctionPtsOf(virtual)),
    [virtual],
  );

  // The seek target that the last request of the pointer gesture left in the store, or null.
  // seekFromClientX records it, and the paused follow in PlayheadFollow compares and clears it
  // through calculatePendingNavigation.
  const gestureSeekTargetRef = useRef<number | null>(null);

  // The elements of the snap indicator (TimelineDragAids). The samples write to them directly.
  const snapRulerRef = useRef<HTMLDivElement | null>(null);
  const snapTrackRef = useRef<HTMLDivElement | null>(null);

  // True while Alt (Option on macOS) is held, which turns the snap off. Pointer events and
  // the key events of the modifier both write it.
  const isSnapSuppressedRef = useRef<boolean>(false);
  // The lane position of the last sample of the gesture, and the direction of the drag on
  // the time axis, for the tie rule of the snap (resolveDragDirection).
  const dragLaneXRef = useRef<number | null>(null);
  const dragDirectionRef = useRef<number>(0);
  // The last sample of a trim, or null (`shownTrimTarget`).
  const trimSampleRef = useRef<TrimSample | null>(null);
  // The snap boundaries, built again when one of their inputs changes (`createSnapBoundaryCache`).
  const [readSnapBoundaries] = useState(createSnapBoundaryCache);
  // The snap boundaries of a trim, built again also when a new trim starts.
  const [readTrimSnapBoundaries] = useState(createTrimSnapBoundaryCache);

  // The mode of the pointer gesture: a scrub of the playhead, or the trim of a segment edge
  // (ADR 030). A press on an edge sets the trim mode, and the end of the gesture sets the scrub
  // mode again.
  const gestureModeRef = useRef<"scrub" | "trim">("scrub");
  // True during the final sample that a pointer release sends. The trim commits at a release,
  // and a cancel of the gesture by another path makes no change.
  const isPointerReleaseRef = useRef<boolean>(false);

  // The element set of the snap indicator. The refs are read at the time of the write, so an
  // element that mounts again is found.
  const snapElements = (): SnapIndicatorElements => ({
    ruler: snapRulerRef.current,
    track: snapTrackRef.current,
  });

  /**
   * Seeks to the timeline position under a client X coordinate (ADR 022).
   *
   * The DOM and the store reads are here, and every rule is in `planScrubSeek`:
   *
   * - The coordinate is clamped to the visible lane, where an end of the lane less than a
   *   pixel outside the view counts as its edge (`calculateScrubClampRange`). A drag past an
   *   edge then seeks to the time at that edge while the edge auto-scroll moves the view, and
   *   at the end of the scroll range it reaches the exact end of the lane. A press lands on a
   *   surface that the user sees, so the clamp moves the seek of a click only by that snap, at
   *   an end of the lane.
   * - A sample of a drag, its release included, snaps to a segment boundary, to the pending In or
   *   to a junction within 6px inside the visible lane, while a precise seek is possible and Alt is
   *   not held. It then seeks to the exact PTS of that boundary, and not to a PTS from the pixel.
   *   The seek at pointer down is the seek of a click, and it never snaps (scrubSnap.ts gives
   *   the reasons).
   * - The calibration gate, `canUsePreciseSeek`, applies here, in the one path that seeks from a
   *   pointer position.
   *
   * Reads the rectangle from `laneRef.current` on every call, because the ruler lane and the
   * track lane share one left edge and one width by construction.
   *
   * Passes `{ scrub: phase === "scrub" }` so playhead drag moves use fastSeek and audio bursts,
   * while pointer down, pointer release, and a cancelled drag perform exact seeks. A snapped
   * sample follows the same rule, and the store drops a scrub sample that repeats the time of
   * the last scrub sample, so a pointer that rests on a snap sends no new seek. For a video, it also
   * drops one that repeats the time of an exact seek (ADR 022, ADR 109).
   *
   * The seek at pointer down also passes `keepPlaying`, so a click during playback plays on from
   * the new position. A scrub sample pauses the playback, and the release of the drag resumes it
   * (`useTimelinePointerHandlers`).
   *
   * The snap indicator shows while the playhead is drawn on the snapped boundary after the
   * seek (`resolveSnapIndicatorRatio`), so a refused seek hides it and a dropped repeat keeps
   * it.
   *
   * Records the seek target that each request leaves in the store, so the paused follow does
   * not treat a position that the gesture requested as a navigation. The render of the exact
   * seek at release runs after the gesture ends, so isActive() cannot filter that seek. The
   * recorded target filters it (calculatePendingNavigation).
   */
  const seekFromClientX = (clientX: number, phase: TimelineScrubPhase) => {
    const laneEl = laneRef.current;
    if (!laneEl) {
      hideSnapIndicator(snapElements());
      return;
    }
    const laneRect = laneEl.getBoundingClientRect();
    const scrollEl = scrollRef.current;
    const isDragSample = gestureRef.current?.isDragging() === true;
    // The boundary list comes from the store and not from a subscription, so an edit does not
    // render the panel. A sample that cannot snap does not build it.
    let boundaries = NO_SNAP_BOUNDARIES;
    if (isDragSample && canUsePreciseSeek) {
      const { segments, pendingInPts } = timelineStore.getState();
      boundaries = readSnapBoundaries({
        segments,
        sourceId,
        pendingInPts,
        junctions,
        videoStartPts,
        videoTimeBase,
        totalDurationSeconds,
      });
    }

    const plan = planScrubSeek({
      pointerX: clientX,
      phase,
      isDragSample,
      canSeek,
      canSeekExactly: canUsePreciseSeek,
      canSeekApproximately: onApproximateSeek !== undefined,
      lane: { left: laneRect.left, width: laneRect.width },
      container: scrollEl ? scrollEl.getBoundingClientRect() : null,
      totalDurationSeconds,
      videoStartPts,
      videoTimeBase,
      videoDurationTicks,
      boundaries,
      isSnapSuppressed: isSnapSuppressedRef.current,
      previousLaneX: dragLaneXRef.current,
      previousDirection: dragDirectionRef.current,
    });
    dragLaneXRef.current = plan.laneX;
    dragDirectionRef.current = plan.direction;

    const request = plan.request;
    if (request === null) {
      hideSnapIndicator(snapElements());
      return;
    }
    const options: SeekOptions = plan.keepPlaying
      ? { scrub: plan.scrub, keepPlaying: true }
      : { scrub: plan.scrub };
    if (request.kind === "pts") {
      seekToPts(request.pts, options);
    } else {
      onApproximateSeek?.(request.seconds, options);
    }

    const state = sequencePlayback.store.getState();
    gestureSeekTargetRef.current = state.seekTargetSeconds;
    const snapRatio = resolveSnapIndicatorRatio(
      plan.snap,
      getDisplayedElapsedSeconds(state, videoStartPts, videoTimeBase),
    );
    if (snapRatio === null) {
      hideSnapIndicator(snapElements());
    } else {
      showSnapIndicator(snapElements(), snapRatio);
    }
  };

  const seekRef = useRef(seekFromClientX);
  useLayoutEffect(() => {
    seekRef.current = seekFromClientX;
  });

  /**
   * One sample of the trim of a segment edge (ADR 030, `segmentTrim.ts`).
   *
   * The trim uses the rules of `seekFromClientX`, with four differences:
   *
   * - It seeks only with a PTS, so it needs the calibration gate. A trim whose calibration or
   *   source stops holding, or whose clips get another place, is dropped with no change and with
   *   the notice of TrimNotice. While a seek is possible, the rest of the drag is a scrub of the
   *   playhead, which ends with the exact seek of ADR 022.
   * - It snaps to the boundaries of `collectTrimSnapBoundaries`. A snap to the playhead of the start can
   *   leave the Out at the end of its clip (`keepOutAtEnd`).
   * - The seek target stops at the limit of the trim (`resolveTrimTarget`): one nominal frame
   *   from the other edge, and in an audio source the step next to it (`audioTrimRange`).
   * - When the lane moved under a pointer that rests, the final sample can keep the target that the
   *   preview still shows (`shownTrimTarget`).
   *
   * A scrub sample sends a scrub seek. The final sample of a release commits
   * (`segmentTrimSession.release`), and the final sample of any other end of the gesture makes
   * no change and sends the exact seek of a cancelled drag (`abandon`).
   *
   * No trim drags at the seek of pointer down, after the release, and after `Escape`. Such a
   * sample sends nothing.
   */
  const trimFromClientX = (clientX: number, phase: TimelineScrubPhase) => {
    const trim = segmentTrimSession.getDraggingTrim();
    const laneEl = laneRef.current;
    if (trim === null || !laneEl) {
      hideSnapIndicator(snapElements());
      return;
    }
    if (!canUsePreciseSeek || !segmentTrimSession.isCurrent()) {
      // The trim cannot commit a frame any more, so the timeline says that it was not applied.
      segmentTrimSession.fail();
      gestureModeRef.current = "scrub";
      seekFromClientX(clientX, phase);
      return;
    }

    const laneRect = laneEl.getBoundingClientRect();
    const scrollEl = scrollRef.current;
    const place: TrimSamplePlace = {
      pointerX: clientX,
      lane: { left: laneRect.left, width: laneRect.width },
      container: scrollEl ? scrollEl.getBoundingClientRect() : null,
      totalDurationSeconds,
    };
    const snaps = readTrimSnapBoundaries({
      trim,
      segments: timelineStore.getState().segments,
      totalDurationSeconds,
    });
    const plan = planScrubSeek({
      ...place,
      phase,
      isDragSample: true,
      canSeek,
      canSeekExactly: true,
      canSeekApproximately: false,
      videoStartPts,
      videoTimeBase,
      videoDurationTicks,
      boundaries: snaps.boundaries,
      isSnapSuppressed: isSnapSuppressedRef.current,
      previousLaneX: dragLaneXRef.current,
      previousDirection: dragDirectionRef.current,
    });
    dragLaneXRef.current = plan.laneX;
    dragDirectionRef.current = plan.direction;

    const shown =
      phase === "final"
        ? shownTrimTarget(
            trim,
            trimSampleRef.current,
            place,
            getDisplayedElapsedSeconds(
              sequencePlayback.store.getState(),
              videoStartPts,
              videoTimeBase,
            ),
            virtual,
          )
        : null;
    const target =
      shown ??
      keepOutAtEnd({
        trim,
        target: resolveTrimTarget(trim, plan.request, plan.snap, snaps),
        snap: plan.snap,
        snaps,
        laneWidthPx: laneRect.width,
        totalDurationSeconds,
      });
    trimSampleRef.current = { ...place, target };
    if (phase === "scrub") {
      segmentTrimSession.scrub(target);
    } else if (isPointerReleaseRef.current) {
      segmentTrimSession.release(target);
    } else {
      segmentTrimSession.abandon(target);
    }

    const state = sequencePlayback.store.getState();
    gestureSeekTargetRef.current = state.seekTargetSeconds;
    const snapRatio = resolveSnapIndicatorRatio(
      target?.snap ?? null,
      getDisplayedElapsedSeconds(state, videoStartPts, videoTimeBase),
      trimScrubLeadSeconds(trim, target),
    );
    if (snapRatio === null) {
      hideSnapIndicator(snapElements());
    } else {
      showSnapIndicator(snapElements(), snapRatio);
    }
  };

  const trimRef = useRef(trimFromClientX);
  useLayoutEffect(() => {
    trimRef.current = trimFromClientX;
  });

  const takeSample = useCallback((clientX: number, phase: TimelineScrubPhase) => {
    if (gestureModeRef.current === "trim") {
      trimRef.current(clientX, phase);
    } else {
      seekRef.current(clientX, phase);
    }
  }, []);

  const forgetSamples = useCallback(() => {
    hideSnapIndicator({ ruler: snapRulerRef.current, track: snapTrackRef.current });
    dragLaneXRef.current = null;
    dragDirectionRef.current = 0;
    trimSampleRef.current = null;
  }, []);

  return {
    takeSample,
    forgetSamples,
    gestureModeRef,
    isSnapSuppressedRef,
    isPointerReleaseRef,
    gestureSeekTargetRef,
    snapRulerRef,
    snapTrackRef,
  };
}
