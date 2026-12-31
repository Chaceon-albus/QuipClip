import { useEffect, type RefObject } from "react";
import type { ImportMediaResult } from "@/features/media";
import { playbackStore } from "@/features/playback";
import { isMacOS } from "@/lib/platform";
import type { DecodeRecord } from "./decodeRecord";
import { createFirstPictureWait, type FirstPictureWait } from "./firstPictureWait";
import type { SourceLifecycleGuard } from "./previewFrame";
import { createSettleWait } from "./settleWait";

// The playback store actions never change, so they are read once.
const {
  syncPresentedFrame,
  syncPresentationUnavailable,
  syncSeeked,
  releaseSeekHold,
  setSeekSettler,
} = playbackStore.getState();

/**
 * True when the preview must play a native source muted to show its first frame (ADR 003).
 * WKWebView, the web view of macOS, presents no frame of a paused element that loaded only its
 * metadata, and no frame at position 0 when the first frame starts after 0. The first frame
 * callback then waits for a play of the user, the status bar says "Preparing the preview…", and
 * a navigation before that play makes the calibration unavailable. WebView2 presents the first
 * frame of a paused element.
 */
export const PRIMES_FIRST_FRAME = isMacOS();

export interface FrameCallbacksOptions {
  readonly sourceRevisionKey: string;
  readonly elementKey: string;
  readonly media: ImportMediaResult | null;
  readonly isMediaSource: boolean;
  readonly decodeFailed: boolean;
  readonly sourceGuard: SourceLifecycleGuard;
  readonly decodeRecord: DecodeRecord;
  /** Takes a presented frame as the proof of a picture (`usePictureCheck`). */
  readonly provePicture: (element: HTMLVideoElement) => void;
  readonly videoRef: RefObject<HTMLVideoElement | null>;
  /** Holds the wait for the first picture while the loop runs (ADR 107). */
  readonly firstPictureWaitRef: RefObject<FirstPictureWait | null>;
}

/**
 * The requestVideoFrameCallback loop of the video element (ADR 003), with the waits of ADR 107 and
 * ADR 108, which request the callback again. The loop starts again for each new video element: a
 * new source, a reload after a decode stall or of a recalibration, and a new sequence from an open,
 * which replace the element with no change of the source. Without `elementKey` the new element of a
 * reload or of an open would get no frame callback and never calibrate.
 */
export function useFrameCallbacks({
  sourceRevisionKey,
  elementKey,
  media,
  isMediaSource,
  decodeFailed,
  sourceGuard,
  decodeRecord,
  provePicture,
  videoRef,
  firstPictureWaitRef,
}: FrameCallbacksOptions): void {
  useEffect(() => {
    const video = videoRef.current;
    if (!video || !media || decodeFailed) {
      return;
    }

    const expectedRevisionKey = sourceRevisionKey;
    let cancelled = false;
    let handle: number | null = null;
    // Requests the frame callback again, which drops the request that waits.
    let requestAgain: (() => void) | null = null;
    // The wait of the first paused seek behind a playback (ADR 108). An element that plays again
    // brings its callbacks, so it needs no new request.
    const settleWait = createSettleWait(() => {
      if (video.paused) {
        requestAgain?.();
      }
      releaseSeekHold(expectedRevisionKey, video);
    });
    // Gives the store the `seeked` that waited for the first picture (ADR 107). A seek that waits
    // for the element to settle keeps its hold up to the end of that wait.
    const endSeekedWait = () => {
      syncSeeked(expectedRevisionKey, video);
      if (!settleWait.runs()) {
        releaseSeekHold(expectedRevisionKey, video);
      }
    };

    const hasRvfc =
      "requestVideoFrameCallback" in video &&
      typeof (
        video as HTMLVideoElement & {
          requestVideoFrameCallback?: (
            callback: (
              now: DOMHighResTimeStamp,
              metadata: { mediaTime: number; presentedFrames?: number },
            ) => void,
          ) => number;
          cancelVideoFrameCallback?: (handle: number) => void;
        }
      ).requestVideoFrameCallback === "function";

    if (hasRvfc) {
      const onFrame = (
        _now: DOMHighResTimeStamp,
        metadata: { mediaTime: number; presentedFrames?: number },
      ) => {
        // Guard against late callbacks from unmounted or replaced sources
        if (cancelled || !sourceGuard.isActive(expectedRevisionKey)) {
          return;
        }
        // A recalibration retired the element (ADR 063): its frames belong to nobody, and the
        // loop stops. The new element runs its own loop.
        if (playbackStore.getState().isRetiredElement(expectedRevisionKey, video)) {
          return;
        }

        // A second frame proves that the source decodes in part.
        decodeRecord.note(video, expectedRevisionKey, "frame");

        // A presented frame proves a picture. A pending picture check takes the ready path
        // before the store sees the frame, so the calibration anchor is checked against the
        // position that `syncReady` reads, not the one saved at attach (ADR 003).
        provePicture(video);

        syncPresentedFrame(
          expectedRevisionKey,
          metadata.mediaTime,
          metadata.presentedFrames,
          video,
        );
        if (firstPictureWaitRef.current?.endsAtFrame()) {
          endSeekedWait();
        }

        // Re-register the one-shot callback while the video remains active
        const videoElement = video as HTMLVideoElement & {
          requestVideoFrameCallback: (
            callback: (
              now: DOMHighResTimeStamp,
              metadata: { mediaTime: number; presentedFrames?: number },
            ) => void,
          ) => number;
        };
        handle = videoElement.requestVideoFrameCallback(onFrame);
      };

      const videoElement = video as HTMLVideoElement & {
        requestVideoFrameCallback: (
          callback: (
            now: DOMHighResTimeStamp,
            metadata: { mediaTime: number; presentedFrames?: number },
          ) => void,
        ) => number;
      };
      handle = videoElement.requestVideoFrameCallback(onFrame);
      requestAgain = () => {
        video.cancelVideoFrameCallback(handle ?? 0);
        handle = videoElement.requestVideoFrameCallback(onFrame);
      };
      // Only the import on macOS gives this time, and only a native element needs the wait.
      if (media.firstPictureTime !== undefined && !isMediaSource) {
        firstPictureWaitRef.current = createFirstPictureWait(() => {
          requestAgain?.();
          endSeekedWait();
        });
      }
      // Only WKWebView loses the callback of a seek behind a playback, and only on a native element.
      if (PRIMES_FIRST_FRAME && !isMediaSource) {
        setSeekSettler(expectedRevisionKey, video, settleWait.start);
      }
    } else {
      syncPresentationUnavailable(expectedRevisionKey, video);
    }

    return () => {
      cancelled = true;
      // The element can stay, as after a new import of the same file. The store refuses one that is
      // gone. The function goes first, so a seek that waited starts now.
      setSeekSettler(expectedRevisionKey, video, null);
      if (settleWait.cancel()) {
        releaseSeekHold(expectedRevisionKey, video);
      }
      if (firstPictureWaitRef.current?.cancel()) {
        endSeekedWait();
      }
      firstPictureWaitRef.current = null;
      if (handle !== null) {
        const videoElement = video as HTMLVideoElement & {
          cancelVideoFrameCallback?: (handle: number) => void;
        };
        if (typeof videoElement.cancelVideoFrameCallback === "function") {
          videoElement.cancelVideoFrameCallback(handle);
        }
      }
    };
  }, [
    sourceRevisionKey,
    elementKey,
    media,
    isMediaSource,
    decodeFailed,
    sourceGuard,
    decodeRecord,
    provePicture,
    videoRef,
    firstPictureWaitRef,
  ]);
}
