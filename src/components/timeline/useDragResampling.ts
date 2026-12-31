import { useEffect, type RefObject } from "react";
import { timelineStore } from "@/features/timeline";
import type { VirtualTimeline } from "@/features/timeline/virtualTime";
import { segmentTrimSession } from "./segmentTrimSession";
import { selectSequenceAxis } from "./sequenceAxis";
import type { TimelineScrubGesture } from "./timelineScrub";

export interface DragResamplingInput {
  readonly gestureRef: RefObject<TimelineScrubGesture | null>;
  /** True while Alt is held (`useGestureSamples`). */
  readonly isSnapSuppressedRef: RefObject<boolean>;
  readonly canUsePreciseSeek: boolean;
  /** The axis of a sequence of several clips, or null (`selectSequenceAxis`). */
  readonly virtual: VirtualTimeline | null;
}

/**
 * Takes a sample of a drag whose pointer rests, when something else changes the result of that
 * sample: the snap modifier, the snap boundaries, the calibration gate or the axis (ADR 022). It
 * also cancels the drag at a blur of the window, after which no pointer event arrives.
 *
 * Call it after `useGestureSamples` in the same component. The layout effects of that hook then
 * give the samples here the seek path of the same render.
 */
export function useDragResampling({
  gestureRef,
  isSnapSuppressedRef,
  canUsePreciseSeek,
  virtual,
}: DragResamplingInput): void {
  // The snap modifier can change while the pointer rests. A key event of Alt (Option on
  // macOS) records the new state and samples the drag again, so the snap turns off or on at
  // once. The listener only reads the event: the window keyboard layer does not own a
  // modifier, and nothing here cancels or stops it.
  useEffect(() => {
    const onModifierKey = (event: KeyboardEvent) => {
      if (event.key !== "Alt") {
        return;
      }
      const isHeld = event.type === "keydown";
      if (isSnapSuppressedRef.current === isHeld) {
        return;
      }
      isSnapSuppressedRef.current = isHeld;
      gestureRef.current?.sampleNow();
    };
    // A window blur ends the drag, as it ends the hold of a step button: the release then goes
    // to another application, and the drag would stay active with its auto-scroll running. The
    // cancel sends one exact seek at the last position (ADR 022), and onFinish stops the aids.
    // The cancel comes first, so that seek uses the snap state of the last sample that the
    // user saw. A key release in another application never arrives, so the modifier state is
    // cleared after the cancel and starts again from the next pointer event.
    const onBlur = () => {
      gestureRef.current?.cancel();
      isSnapSuppressedRef.current = false;
    };
    window.addEventListener("keydown", onModifierKey, true);
    window.addEventListener("keyup", onModifierKey, true);
    window.addEventListener("blur", onBlur);
    return () => {
      window.removeEventListener("keydown", onModifierKey, true);
      window.removeEventListener("keyup", onModifierKey, true);
      window.removeEventListener("blur", onBlur);
    };
  }, [gestureRef, isSnapSuppressedRef]);

  // The snap of a sample depends on the boundaries and on the calibration gate. Either can
  // change while the pointer rests: an edit from a key, an undo, or a calibration that stops
  // holding. The drag then samples again at once, so the seek and the indicator do not stay on
  // a boundary that no longer applies. A sample that repeats the last sample sends no seek.
  //
  // With several clips, an edit of a segment or of a clip gives a new axis. The last effect below
  // then takes the sample of a playhead drag, or of a trim that cannot go on, after the render of that
  // axis. Here, the junctions, the origin and the extent are still those of the axis before it.
  useEffect(() => {
    return timelineStore.subscribe((state, previous) => {
      if (
        (state.segments !== previous.segments ||
          state.pendingInPts !== previous.pendingInPts) &&
        selectSequenceAxis(state) === selectSequenceAxis(previous)
      ) {
        gestureRef.current?.sampleNow();
      }
    });
  }, [gestureRef]);
  // A layout effect of the component runs before its passive effects, so the sample uses the
  // seek path of this render, with the new gate.
  useEffect(() => {
    gestureRef.current?.sampleNow();
  }, [canUsePreciseSeek, gestureRef]);
  // Each new axis takes a sample of a drag of the playhead, because an edit of the clips can move a
  // junction and no segment. It takes a sample of a trim only when the trim cannot go on, for example
  // after a move of a clip, and that sample ends the trim.
  useEffect(() => {
    if (!segmentTrimSession.isCurrent()) {
      gestureRef.current?.sampleNow();
    }
  }, [virtual, gestureRef]);
}
