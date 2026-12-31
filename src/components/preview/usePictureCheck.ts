import { useCallback, useLayoutEffect, useRef, type RefObject } from "react";
import {
  PICTURE_CHECK_INTERVAL_MS,
  resolvePictureCheck,
  type PictureCheckEvent,
  type PictureCheckState,
} from "./decodeFailure";

/** The picture check of one mounted video element (see `resolvePictureCheck`). */
export interface PictureCheck {
  readonly element: HTMLVideoElement;
  readonly state: PictureCheckState;
  /** The current wait for a picture, while the check is pending. */
  readonly timer: number | null;
  /** `performance.now()` when the check started to wait, or null before the first wait. */
  readonly waitStartedAt: number | null;
}

/** Stops the wait of a picture check, so that its timer can no longer act. */
export function stopPictureCheckTimer(check: PictureCheck | null): void {
  if (check !== null && check.timer !== null) {
    window.clearTimeout(check.timer);
  }
}

export interface PictureCheckOptions {
  /** The check of the mounted element. A decode failure and a removal of the element end it. */
  readonly pictureCheckRef: RefObject<PictureCheck | null>;
  /** True when an event of the element may act. */
  readonly acceptsEventsOf: (element: HTMLVideoElement) => boolean;
  /** Takes the ready path of an element with a picture. */
  readonly onReady: (element: HTMLVideoElement) => void;
  /** Reports an element that plays no picture. */
  readonly onFailure: (element: HTMLVideoElement) => void;
}

/** The picture check of the video element, with its waits (see `resolvePictureCheck`). */
export function usePictureCheck({
  pictureCheckRef,
  acceptsEventsOf,
  onReady,
  onFailure,
}: PictureCheckOptions): {
  /** Feeds an event to the check. It belongs to the render that made it. */
  readonly runPictureCheck: (
    element: HTMLVideoElement,
    event: PictureCheckEvent,
  ) => void;
  /** Feeds a presented frame to a check that is pending. It never changes. */
  readonly provePicture: (element: HTMLVideoElement) => void;
} {
  // The picture check runner of the latest render. The frame callback loop and the wait
  // timer outlive the render that started them, so they call the runner through this ref.
  const runPictureCheckRef = useRef<
    ((element: HTMLVideoElement, event: PictureCheckEvent) => void) | null
  >(null);

  // Feeds an element event, or the end of a wait, to the picture check, and performs the
  // action that `resolvePictureCheck` returns.
  const runPictureCheck = (element: HTMLVideoElement, event: PictureCheckEvent) => {
    if (!acceptsEventsOf(element)) {
      return;
    }
    let check = pictureCheckRef.current;
    if (check === null || check.element !== element) {
      // Only `loadedmetadata` starts the check of an element. A later event of an element
      // without a check, such as a late event of a replaced element, does nothing.
      if (event.type !== "loadedMetadata") {
        return;
      }
      stopPictureCheckTimer(check);
      check = { element, state: "idle", timer: null, waitStartedAt: null };
    }

    const result = resolvePictureCheck(check.state, event);
    if (result.action === "none") {
      if (result.state !== check.state || pictureCheckRef.current !== check) {
        pictureCheckRef.current = { ...check, state: result.state };
      }
      return;
    }
    stopPictureCheckTimer(check);

    if (result.action === "wait") {
      // A new `loadedmetadata` starts the total wait again. A repeated wait keeps its start.
      const waitStartedAt =
        event.type === "loadedMetadata" || check.waitStartedAt === null
          ? performance.now()
          : check.waitStartedAt;
      const timer = window.setTimeout(() => {
        const current = pictureCheckRef.current;
        // A replaced or removed element, or a newer wait, owns the record now.
        if (
          current === null ||
          current.element !== element ||
          current.timer !== timer
        ) {
          return;
        }
        pictureCheckRef.current = { ...current, timer: null };
        runPictureCheckRef.current?.(element, {
          type: "timeout",
          videoWidth: element.videoWidth,
          readyState: element.readyState,
          elapsedMs: performance.now() - waitStartedAt,
        });
      }, PICTURE_CHECK_INTERVAL_MS);
      pictureCheckRef.current = { element, state: result.state, timer, waitStartedAt };
      return;
    }

    pictureCheckRef.current = {
      element,
      state: result.state,
      timer: null,
      waitStartedAt: check.waitStartedAt,
    };
    if (result.action === "ready") {
      onReady(element);
    } else {
      onFailure(element);
    }
  };

  // Publish the runner of this render for the frame callback loop and the wait timer.
  useLayoutEffect(() => {
    runPictureCheckRef.current = runPictureCheck;
  });

  const provePicture = useCallback(
    (element: HTMLVideoElement) => {
      if (pictureCheckRef.current?.state === "pending") {
        runPictureCheckRef.current?.(element, { type: "frame" });
      }
    },
    [pictureCheckRef],
  );

  return { runPictureCheck, provePicture };
}
