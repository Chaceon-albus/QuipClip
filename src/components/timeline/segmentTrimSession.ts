/**
 * The runtime of the drag trim of a segment edge (ADR 030): the one trim that runs, its commit
 * after the release, and a small external store that the trim preview, the trim notice, the
 * segment layer and the window keyboard layer read.
 *
 * Every decision is a pure function of `segmentTrim.ts`. This module runs those functions
 * against the playback store and the timeline store, which it takes as dependencies, so the
 * tests drive it with real stores and a fake media element. It has no DOM and no React
 * dependency. The timeline panel owns the pointer gesture and feeds its samples here.
 *
 * A trim has two phases:
 *
 * - `dragging`: from the drag threshold to the release. Each sample sends a scrub seek. The
 *   stored segment does not change, and no history entry is made.
 * - `committing`: after the release, while the trim waits for the frame that commits it. The
 *   preview still shows the target. The wait ends after at most `TRIM_FRAME_WAIT_MS` of
 *   visible time from the release.
 *
 * The commit is one call of `trimSegmentEdge`, so one trim is one undo step. A trim that ends
 * after its release with no commit is a failed trim: the session counts it (`getNoticeCount`),
 * and the timeline tells the user that the trim was not applied.
 */

import type { StoreApi } from "zustand/vanilla";
import {
  stepAnchorWait,
  type AnchorWaitEvent,
  type AnchorWaitPhase,
} from "@/components/preview/anchorWait";
import type { PlaybackStoreState } from "@/features/playback";
import { sequencePlayback } from "@/features/sequence";
import { timelineStore, type TimelineStoreState } from "@/features/timeline";
import type { Pts } from "@/types/project";
import type { SegmentEdge } from "./segmentEdges";
import {
  areClipsInPlace,
  beginTrimAwait,
  canCommitTrim,
  isTrimCurrent,
  planSegmentTrimStart,
  planTrimCancel,
  planTrimRelease,
  rebaseTrimAwait,
  resolveTrimAwait,
  trimScrubPts,
  TRIM_FRAME_WAIT_MS,
  type SegmentTrim,
  type SegmentTrimProbe,
  type TrimSequence,
  type TrimAwait,
  type TrimAwaitDecision,
  type TrimPreviewEdges,
  type TrimSeek,
  type TrimTarget,
} from "./segmentTrim";

/** What the interface shows of the trim that runs. */
export interface SegmentTrimView extends TrimPreviewEdges {
  readonly segmentId: string;
  readonly phase: "dragging" | "committing";
}

/** The timers of a session, so a test can drive the bound of the wait. */
export interface SegmentTrimClock {
  readonly setTimeout: (callback: () => void, delayMs: number) => unknown;
  readonly clearTimeout: (handle: unknown) => void;
}

/**
 * The playback state that a session reads: the state of the playback store, and on a sequence
 * the cold switch of the sequence playback (`SequencePlaybackState.switching`). Absent means no
 * switch.
 */
export type SegmentTrimSessionPlaybackState = PlaybackStoreState & {
  readonly switching?: boolean;
};

/** The stores that a session reads and writes. The production stores satisfy it. */
export interface SegmentTrimSessionStores {
  readonly playback: Pick<
    StoreApi<SegmentTrimSessionPlaybackState>,
    "getState" | "subscribe"
  >;
  readonly timeline: Pick<StoreApi<TimelineStoreState>, "getState">;
  /** The timers of the bound of the wait. The global timers by default. */
  readonly clock?: SegmentTrimClock;
  /**
   * True while the document is visible. The bound of the wait counts only visible time. The
   * visibility of the document by default, and true where no document exists.
   */
  readonly isVisible?: () => boolean;
  /**
   * Seeks to a frame of the grid of a clip (`SequencePlayback.seekToClipFrame`). A trim on the
   * grid of a clip sends its frame seeks here (ADR 052). Without it, no such trim starts, and a
   * press on its edge is the click.
   */
  readonly seekToClipFrame?: (clipId: string, frameIndex: number) => void;
  /**
   * Drops a navigation of the sequence that waits for an attach
   * (`SequencePlayback.dropNavigation`). A trim that ends with no seek, because its frame is on
   * screen, calls it: a scrub into another clip can still wait for that clip, and it would move
   * the playhead after the trim (ADR 030). Without it, nothing is dropped.
   */
  readonly dropNavigation?: () => void;
  /**
   * Ends the program play that runs (`SequencePlayback.endProgramPlay`), and returns true when
   * a run ended. The start of a trim takes the playback (ADR 074). Without it, no run ends here.
   */
  readonly endProgramPlay?: () => boolean;
}

/** The facts of a press that the timeline panel passes to start a trim. */
export interface SegmentTrimBeginInput {
  readonly segmentId: string;
  readonly edge: SegmentEdge;
  /** True while media is open and its element is attached and ready (`isSourceActive`). */
  readonly hasActiveSource: boolean;
  /** The probe of the open media, or null while no media is open. */
  readonly probe: SegmentTrimProbe | null;
  /** The source extent of the ruler (ADR 007), or null when it is not known. */
  readonly totalDurationSeconds: number | null;
  /**
   * The sequence, while it has several clips (`SegmentTrimStartInput.sequence`). Absent or null
   * otherwise.
   */
  readonly sequence?: TrimSequence | null;
  /**
   * True while a modal dialog of the page is open, such as the rename dialog (ADR 065). A press
   * that the panel armed before the dialog opened then cannot become a trim behind it. Absent
   * means false.
   */
  readonly isModalOpen?: boolean;
}

/** The edge of a press that can still become a trim at the drag threshold. */
export interface SegmentTrimPress {
  readonly segmentId: string;
  readonly edge: SegmentEdge;
}

/**
 * The session. Its members are function properties and not methods, so a caller can pass
 * `getView`, `getNoticeCount` and `subscribe` to `useSyncExternalStore` without a bound `this`.
 */
export interface SegmentTrimSession {
  /** The trim that runs, as the interface shows it, or null. */
  readonly getView: () => SegmentTrimView | null;
  /**
   * The number of trims that ended after their release with no commit. The trim notice shows
   * its message each time the count goes up.
   */
  readonly getNoticeCount: () => number;
  /**
   * The number of trims that the user released. The count goes up at each release, before the
   * trim writes, waits for its frame, or fails. The quit reads it to know whether a trim was
   * released after its prompt showed (ADR 089).
   */
  readonly getReleaseCount: () => number;
  /**
   * Subscribes to changes of the view, of the notice count, and of the armed edge press. The
   * button of Export Frame reads the armed press to show itself disabled (ADR 069).
   */
  readonly subscribe: (listener: () => void) => () => void;
  /** The trim that the pointer drags, or null when no trim is in its `dragging` phase. */
  readonly getDraggingTrim: () => SegmentTrim | null;
  /** True while a trim is in its `dragging` phase. */
  readonly isDragging: () => boolean;
  /**
   * True while a trim drags and can still write: its source is usable (`isTrimCurrent`), and each clip of its
   * start has its place (`areClipsInPlace`). The panel fails a trim that drags while this is false.
   */
  readonly isCurrent: () => boolean;
  /**
   * Records the edge press that the panel armed, which becomes a trim at the drag threshold, or
   * null when the press ended or became a trim.
   */
  readonly armPress: (press: SegmentTrimPress | null) => void;
  /** True while an edge press is armed and has not become a trim yet. */
  readonly isPressArmed: () => boolean;
  /**
   * True while an edge press is armed or a trim drags. An edit that must not run under a trim,
   * such as Rename Segment, reads it (ADR 030, ADR 065).
   */
  readonly isLocked: () => boolean;
  /** True when a press with these facts can start a trim (`planSegmentTrimStart`). */
  readonly canBegin: (input: SegmentTrimBeginInput) => boolean;
  /**
   * Starts a trim at the drag threshold, and selects its segment (ADR 030). A trim that still
   * waits for its frame fails first. Returns false, and changes nothing, when the press cannot
   * start a trim. The start of a trim first ends a program play (ADR 074), and the trim then
   * records the playhead of the paused playback.
   */
  readonly begin: (input: SegmentTrimBeginInput) => boolean;
  /** Sends the scrub seek of one sample of the drag (ADR 022). */
  readonly scrub: (target: TrimTarget | null) => void;
  /**
   * Ends the drag at the release, with the target of the release (`planTrimRelease`): it
   * writes at once, waits for the frame that commits it, or fails.
   */
  readonly release: (target: TrimTarget | null) => void;
  /**
   * Ends the drag because the browser cancelled it or the window lost focus. The trim makes no
   * change. The playhead gets the one exact seek of a cancelled drag (ADR 022), so the drag
   * never ends on a keyframe.
   */
  readonly abandon: (target: TrimTarget | null) => void;
  /**
   * `Escape` during the drag: the trim makes no change, the pointer gesture ends, and the
   * playhead returns to its position at the start (ADR 030). Does nothing when no trim drags.
   */
  readonly cancel: () => void;
  /** Ends any trim, in either phase, with no change, no seek and no notice. */
  readonly drop: () => void;
  /**
   * Ends any trim, in either phase, with no change and no seek, and counts it for the notice.
   * The panel calls it when the calibration or the source stops holding during the drag, or when a
   * clip gets another place.
   */
  readonly fail: () => void;
  /**
   * Registers the function that ends the pointer gesture of the panel, for `cancel`. The
   * gesture then sends no final seek of its own.
   */
  readonly setDragCanceller: (canceller: (() => void) | null) => void;
  /**
   * The visibility of the document changed. The bound of a waiting trim stops while the
   * document is hidden, and starts again when it is visible.
   */
  readonly visibilityChanged: (visible: boolean) => void;
}

const DEFAULT_CLOCK: SegmentTrimClock = {
  setTimeout: (callback, delayMs) => globalThis.setTimeout(callback, delayMs),
  clearTimeout: (handle) => {
    globalThis.clearTimeout(handle as ReturnType<typeof globalThis.setTimeout>);
  },
};

function isDocumentVisible(): boolean {
  return typeof document === "undefined" || document.visibilityState !== "hidden";
}

/** Creates a session on the given stores. */
export function createSegmentTrimSession(
  stores: SegmentTrimSessionStores,
): SegmentTrimSession {
  const { playback, timeline } = stores;
  const clock = stores.clock ?? DEFAULT_CLOCK;
  const isVisible = stores.isVisible ?? isDocumentVisible;
  const listeners = new Set<() => void>();
  let trim: SegmentTrim | null = null;
  let armedPress: SegmentTrimPress | null = null;
  let view: SegmentTrimView | null = null;
  let noticeCount = 0;
  let releaseCount = 0;
  // The subscription, the timer and the phase of the bound of a trim that waits for its frame.
  // The bound follows the rule of the wait for the calibration anchor (`stepAnchorWait`): it
  // runs only while the document is visible, and each return to visible starts it again.
  let stopAwait: (() => void) | null = null;
  let boundTimer: unknown = null;
  let boundPhase: AnchorWaitPhase = "idle";
  let dragCanceller: (() => void) | null = null;

  const notify = (): void => {
    for (const listener of listeners) {
      listener();
    }
  };

  const setView = (next: SegmentTrimView | null): void => {
    if (next === view) {
      return;
    }
    view = next;
    notify();
  };

  /**
   * The boundary that the preview shows for the last sample, or null when the preview follows the
   * playhead (`TrimPreviewEdges.targetPts`).
   */
  const previewPtsOf = (
    current: SegmentTrim,
    target: TrimTarget | null,
  ): Pts | null => {
    if (target?.keepsOut === true) {
      return current.originalPts;
    }
    return current.steps === undefined ? null : (target?.pts ?? current.originalPts);
  };

  /** The view of a trim with the target of its last sample. The edge stays without one. */
  const viewOf = (
    current: SegmentTrim,
    phase: SegmentTrimView["phase"],
    target: TrimTarget | null,
  ): SegmentTrimView => ({
    segmentId: current.segmentId,
    edge: current.edge,
    fixedPts: current.fixedPts,
    targetPts: previewPtsOf(current, target),
    phase,
  });

  const stopBoundTimer = (): void => {
    if (boundTimer !== null) {
      clock.clearTimeout(boundTimer);
      boundTimer = null;
    }
  };

  /**
   * One step of the bound of the wait (`stepAnchorWait`). When the bound runs out, the trim
   * fails with the notice.
   */
  const stepBound = (event: AnchorWaitEvent): void => {
    const step = stepAnchorWait(boundPhase, event);
    boundPhase = step.phase;
    if (step.timer !== "none") {
      stopBoundTimer();
    }
    if (step.timer === "start") {
      const handle = clock.setTimeout(() => {
        if (boundTimer !== handle) {
          return;
        }
        boundTimer = null;
        stepBound({ type: "timeout" });
      }, TRIM_FRAME_WAIT_MS);
      boundTimer = handle;
    }
    if (step.giveUp) {
      fail();
    }
  };

  const stopWaiting = (): void => {
    stopAwait?.();
    stopAwait = null;
    stopBoundTimer();
    boundPhase = "idle";
  };

  const drop = (): void => {
    stopWaiting();
    trim = null;
    setView(null);
  };

  /** Ends a released trim with no commit, and counts it for the notice. */
  const fail = (): void => {
    drop();
    noticeCount += 1;
    notify();
  };

  /** True while a trim can still seek and write (`SegmentTrimSession.isCurrent`). */
  const canGoOn = (of: SegmentTrim): boolean =>
    isTrimCurrent(of, playback.getState()) &&
    areClipsInPlace(of, timeline.getState().virtual);

  /**
   * Writes the boundary of a released trim, when each clip still has its place and the stored segment
   * still holds the boundaries of the start (`canCommitTrim`). Otherwise the trim fails. It also fails
   * when the store refuses the boundary.
   */
  const commit = (committed: SegmentTrim, pts: Pts): void => {
    const state = timeline.getState();
    if (
      !areClipsInPlace(committed, state.virtual) ||
      !canCommitTrim(committed, state.segments, state.sourceId, pts)
    ) {
      fail();
      return;
    }
    // The wait ends before the write: the write notifies the stores, and a listener that still
    // waited would take that notification for the frame it waits for.
    stopWaiting();
    state.trimSegmentEdge(committed.segmentId, committed.edge, pts);
    const written = timeline
      .getState()
      .segments.find((segment) => segment.id === committed.segmentId);
    if ((committed.edge === "in" ? written?.inPts : written?.outPts) !== pts) {
      fail();
      return;
    }
    drop();
  };

  /**
   * Sends a seek of the trim: `seekToPts` to a PTS, or `seekToFrameIndex` to a nominal frame of
   * the grid, which aims at the middle of the frame and shows its nominal start (ADR 022). A
   * frame of the grid of a clip goes to that frame of the clip (`seekToClipFrame`, ADR 052).
   */
  const runSeek = (seek: TrimSeek, of: SegmentTrim): void => {
    const state = playback.getState();
    if (seek.kind === "pts") {
      state.seekToPts(seek.pts);
    } else if (of.clip === undefined) {
      state.seekToFrameIndex(Number(seek.frameIndex));
    } else {
      // `plan` starts a trim on the grid of a clip only with `seekToClipFrame`.
      stores.seekToClipFrame?.(of.clip.clipId, Number(seek.frameIndex));
    }
  };

  /** The trim in its `dragging` phase, or null when none drags. */
  const draggingTrim = (): SegmentTrim | null => {
    if (trim === null || view?.phase !== "dragging") {
      return null;
    }
    return trim;
  };

  const plan = (input: SegmentTrimBeginInput): SegmentTrim | null => {
    // A press does not become a trim behind a modal dialog (ADR 065).
    if (input.isModalOpen === true) {
      return null;
    }
    const { segments, sourceId } = timeline.getState();
    const planned = planSegmentTrimStart({
      segmentId: input.segmentId,
      edge: input.edge,
      segments,
      sourceId,
      hasActiveSource: input.hasActiveSource,
      playback: playback.getState(),
      probe: input.probe,
      totalDurationSeconds: input.totalDurationSeconds,
      sequence: input.sequence,
    });
    // A trim on the grid of a clip seeks to the frames of that clip, so it needs the seek of the
    // sequence playback.
    return planned?.clip !== undefined && stores.seekToClipFrame === undefined
      ? null
      : planned;
  };

  /**
   * Waits for the frame that commits a released trim (`resolveTrimAwait`). The first decision
   * reads the state just after the seek of the release, and each later playback state decides
   * again, so every frame callback checks the frame on screen once more. The bound starts at the
   * release (`TRIM_FRAME_WAIT_MS` of visible time), so a seek that never completes, or a frame
   * that never arrives, ends in the notice and not in a trim that waits for ever. The bound also
   * counts the attach and the calibration of a cold switch that the release waits for.
   *
   * A wait that began during a cold switch takes the display target of the release seek as its
   * own once the switch ends (`rebaseTrimAwait`). A later request then drops it as usual.
   */
  const awaitFrame = (awaiting: TrimAwait): void => {
    let current = awaiting;
    const decide = (state: SegmentTrimSessionPlaybackState): void => {
      const decision: TrimAwaitDecision = resolveTrimAwait(current, state);
      if (decision.kind === "write") {
        commit(current.trim, decision.pts);
      } else if (decision.kind === "drop") {
        fail();
      } else {
        current = rebaseTrimAwait(current, state);
      }
    };
    stopAwait = playback.subscribe((state) => {
      decide(state);
    });
    stepBound({ type: "arm", visible: isVisible() });
    if (stopAwait !== null) {
      decide(playback.getState());
    }
  };

  return {
    getView: () => view,

    getNoticeCount: () => noticeCount,

    getReleaseCount: () => releaseCount,

    subscribe: (listener) => {
      listeners.add(listener);
      return () => {
        listeners.delete(listener);
      };
    },

    getDraggingTrim: draggingTrim,

    isDragging: () => draggingTrim() !== null,

    isCurrent: () => {
      const dragging = draggingTrim();
      return dragging !== null && canGoOn(dragging);
    },

    armPress: (press) => {
      const changed = (armedPress === null) !== (press === null);
      armedPress = press;
      // Only a change between armed and not armed is news to a listener.
      if (changed) {
        notify();
      }
    },

    isPressArmed: () => armedPress !== null,

    isLocked: () => armedPress !== null || draggingTrim() !== null,

    canBegin: (input) => plan(input) !== null,

    begin: (input) => {
      let next = plan(input);
      if (next === null) {
        return false;
      }
      // The user takes the playback from a program play (ADR 074). The end of the run pauses,
      // so the trim plans again, on the state that results.
      if (stores.endProgramPlay?.() === true) {
        next = plan(input);
        if (next === null) {
          return false;
        }
      }
      if (view?.phase === "committing") {
        fail();
      } else {
        drop();
      }
      trim = next;
      setView(viewOf(next, "dragging", null));
      // The press selects the segment (ADR 030). Selection is not an edit, so it adds no
      // history entry, and it clears a pending In mark (ADR 007).
      timeline.getState().selectSegment(next.segmentId);
      return true;
    },

    scrub: (target) => {
      const dragging = draggingTrim();
      if (dragging === null || target === null) {
        return;
      }
      const next = viewOf(dragging, "dragging", target);
      // The view of a video has a target only while the drag keeps the Out, so most samples change
      // nothing in it.
      if (next.targetPts !== view?.targetPts) {
        setView(next);
      }
      // The scrub of a clip grid stays inside its clip (`trimScrubPts`).
      playback.getState().seekToPts(trimScrubPts(dragging, target), { scrub: true });
    },

    release: (target) => {
      const released = draggingTrim();
      if (released === null) {
        return;
      }
      releaseCount += 1;
      // The phase changes before any seek or write, so a sample that one of them causes finds
      // no dragging trim and sends no scrub seek after the release.
      setView(viewOf(released, "committing", target));
      const before = playback.getState();
      const releasePlan = planTrimRelease(released, target, before);
      if (releasePlan.kind === "drop" || !canGoOn(released)) {
        fail();
        return;
      }
      if (releasePlan.kind === "write") {
        if (releasePlan.seek !== null) {
          runSeek(releasePlan.seek, released);
        } else {
          // The release needs no seek (`planTrimRelease`). A scrub of the drag that still waits for
          // another clip must not move the playhead away from the picture on screen. The drop comes
          // before the write, so `pointOnScreen` reads the PTS on the clip on screen. The store then
          // applies the boundary rules of ADR 052.
          stores.dropNavigation?.();
        }
        commit(released, releasePlan.pts);
        return;
      }
      runSeek({ kind: "frame", frameIndex: releasePlan.frameIndex }, released);
      const awaiting = beginTrimAwait(released, releasePlan, playback.getState());
      if (awaiting === null) {
        fail();
        return;
      }
      awaitFrame(awaiting);
    },

    abandon: (target) => {
      const abandoned = draggingTrim();
      if (abandoned === null) {
        return;
      }
      drop();
      if (target !== null && canGoOn(abandoned)) {
        // The exact seek of the cancelled drag goes where the drag showed the playhead.
        playback.getState().seekToPts(trimScrubPts(abandoned, target));
      }
    },

    cancel: () => {
      const cancelled = draggingTrim();
      if (cancelled === null) {
        return;
      }
      // The trim ends first, so the final sample of the gesture finds no trim and seeks nowhere.
      drop();
      dragCanceller?.();
      // A trim that can no longer seek cannot return to its start, so a waiting navigation runs.
      if (!canGoOn(cancelled)) {
        return;
      }
      const seek = planTrimCancel(cancelled, playback.getState());
      if (seek !== null) {
        runSeek(seek, cancelled);
      } else if (cancelled.startPlayheadPts !== null) {
        // The frame of the start is on screen. A scrub of the drag that still waits for another
        // clip must not move the playhead away from it. With no start, nothing on screen is the
        // start, so a waiting navigation runs.
        stores.dropNavigation?.();
      }
    },

    drop,

    fail,

    setDragCanceller: (canceller) => {
      dragCanceller = canceller;
    },

    visibilityChanged: (visible) => {
      if (stopAwait !== null) {
        stepBound({ type: "visibility", visible });
      }
    },
  };
}

/**
 * The session of the application, on the production stores. It reads the playback of the
 * sequence, so a trim keeps its virtual PTS when the edge crosses into another clip (ADR 052).
 */
export const segmentTrimSession: SegmentTrimSession = createSegmentTrimSession({
  playback: sequencePlayback.store,
  timeline: timelineStore,
  seekToClipFrame: sequencePlayback.seekToClipFrame,
  dropNavigation: sequencePlayback.dropNavigation,
  endProgramPlay: sequencePlayback.endProgramPlay,
});
