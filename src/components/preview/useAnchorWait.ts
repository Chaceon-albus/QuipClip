import { useEffect, useState, type RefObject } from "react";
import { playbackStore } from "@/features/playback";
import {
  createAnchorWaitController,
  followDeferredNavigation,
  reportAnchorWaitExpired,
  type AnchorWaitController,
} from "./anchorWait";
import type { SourceLifecycleGuard } from "./previewFrame";

/** Runs the wait for the calibration anchor of the element that `videoRef` holds, and returns it. */
export function useAnchorWait(
  videoRef: RefObject<HTMLVideoElement | null>,
  sourceGuard: SourceLifecycleGuard,
): AnchorWaitController<HTMLVideoElement> {
  // The bounded wait for the calibration anchor while a navigation waits for it (see
  // `anchorWait.ts`). It runs only while the store reports a deferred navigation. When a visible
  // element presents no frame for the whole wait, the pane reports it. The first time for a
  // source the store loads a new element (ADR 063), and the wait arms again for it. The next
  // time the calibration leaves `calibrating` and the navigation runs on the approximate path.
  // With nothing deferred, the calibration stays open until a frame comes.
  const [anchorWait] = useState(() =>
    createAnchorWaitController<HTMLVideoElement>(
      {
        setTimer: (callback, milliseconds) => window.setTimeout(callback, milliseconds),
        clearTimer: (handle) => window.clearTimeout(handle),
      },
      (element) => {
        reportAnchorWaitExpired(playbackStore, element, (key) =>
          sourceGuard.isActive(key),
        );
      },
    ),
  );

  // The wait follows the deferred navigation of the store, and it counts only while the
  // document is visible, because a hidden window presents no frames.
  useEffect(() => {
    const isVisible = () => document.visibilityState !== "hidden";
    const stopFollowing = followDeferredNavigation(
      playbackStore,
      anchorWait,
      () => videoRef.current,
      isVisible,
    );
    const onVisibilityChange = () => {
      anchorWait.visibility(isVisible());
    };
    document.addEventListener("visibilitychange", onVisibilityChange);
    return () => {
      stopFollowing();
      document.removeEventListener("visibilitychange", onVisibilityChange);
      anchorWait.disarm();
    };
  }, [anchorWait, videoRef]);

  return anchorWait;
}
