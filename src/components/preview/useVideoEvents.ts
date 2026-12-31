import {
  useCallback,
  useLayoutEffect,
  useRef,
  type ComponentProps,
  type Dispatch,
  type RefObject,
  type SetStateAction,
  type SyntheticEvent,
} from "react";
import { getGeneratedSourceId, type ImportMediaResult } from "@/features/media";
import { playbackStore } from "@/features/playback";
import type { MseFailure } from "@/features/playback/mse/controller";
import { sequencePlayback } from "@/features/sequence/playback";
import { previewMutePreferenceStore } from "@/features/settings/previewMutePreference";
import { timelineStore } from "@/features/timeline";
import type { DecodeFailureTrigger } from "./decodeFailure";
import type { DecodeRecord } from "./decodeRecord";
import { classifyDecodeFailure, describeMediaError } from "./decodeRecovery";
import type { FirstPictureWait } from "./firstPictureWait";
import type { MediaSourcePaneReports } from "./mediaSourceOwner";
import { mediaSourcePanelTrigger, resolveMediaSourceFailure } from "./mediaSourceRules";
import { dispatchEndedEvent, dispatchPauseEvent } from "./pauseEndedEvents";
import {
  stepPreviewFrameRatio,
  type PreviewFrameRatioState,
} from "./previewAspectRatio";
import type { SourceLifecycleGuard } from "./previewFrame";
import type { PreviewPath } from "./previewPath";
import { PRIMES_FIRST_FRAME } from "./useFrameCallbacks";
import {
  stopPictureCheckTimer,
  usePictureCheck,
  type PictureCheck,
} from "./usePictureCheck";

// The playback store actions never change, so they are read once.
const {
  syncReady,
  primeFirstFrame,
  syncUnready,
  syncBrowserDuration,
  syncBrowserTime,
  holdSeeks,
  syncSeeking,
  syncSeeked,
  syncPlay,
  syncPause,
  syncEnded,
  syncDecodeStall,
} = playbackStore.getState();

/** The event props that the pane gives to the `<video>`. */
export type VideoEventProps = Pick<
  ComponentProps<"video">,
  | "onPlay"
  | "onPause"
  | "onEnded"
  | "onTimeUpdate"
  | "onSeeking"
  | "onSeeked"
  | "onDurationChange"
  | "onLoadedMetadata"
  | "onResize"
  | "onError"
>;

export interface VideoEventsOptions {
  readonly sourceRevisionKey: string;
  readonly media: ImportMediaResult | null;
  readonly previewPath: PreviewPath | null;
  readonly sourceGuard: SourceLifecycleGuard;
  readonly decodeRecord: DecodeRecord;
  /** Gets the element whose decode failure the pane is about to show. */
  readonly failedElementRef: RefObject<HTMLVideoElement | null>;
  /** The wait of `useFrameCallbacks`, which can hold a `seeked` back (ADR 107). */
  readonly firstPictureWaitRef: RefObject<FirstPictureWait | null>;
  readonly setFrameRatio: Dispatch<SetStateAction<PreviewFrameRatioState>>;
  readonly setFailureTrigger: (trigger: DecodeFailureTrigger | null) => void;
}

/**
 * The events of the video element: what reaches the sequence playback and the store, the ready
 * path of a loaded element, and the failures of the element and of its MediaSource controller.
 *
 * `videoEvents` belongs to the render that made it. The three functions never change, and each one
 * acts on the latest render, so code that outlives a render can hold them.
 */
export function useVideoEvents({
  sourceRevisionKey,
  media,
  previewPath,
  sourceGuard,
  decodeRecord,
  failedElementRef,
  firstPictureWaitRef,
  setFrameRatio,
  setFailureTrigger,
}: VideoEventsOptions): {
  readonly videoEvents: VideoEventProps;
  /** Takes a presented frame as the proof of a picture (`usePictureCheck`). */
  readonly provePicture: (element: HTMLVideoElement) => void;
  /** Ends the picture check of an element that leaves the tree. */
  readonly stopPictureCheck: () => void;
  /** Takes the failure of a MediaSource controller. */
  readonly reportMediaSourceFailure: MediaSourcePaneReports["onFailure"];
} {
  const isMediaSource = previewPath?.kind === "mediaSource";
  // The picture check of the mounted video element. The ref callback clears it when the
  // element leaves the tree: on a source change, on the decode-failure panel, and on unmount.
  const pictureCheckRef = useRef<PictureCheck | null>(null);
  // The failure handler of the latest render. The MediaSource controller outlives the render that
  // started it, so it reports through this ref.
  const mediaSourceFailureRef = useRef<MediaSourcePaneReports["onFailure"] | null>(
    null,
  );

  // True when an event of `element` may reach the sequence playback and the store: its source
  // is the active one, and no recalibration retired the element (ADR 063). A retired element
  // stays in the tree until React replaces it, and its late events, frames and errors belong to
  // nobody. The store refuses them too, but the sequence playback acts on `pause` and `ended`
  // before the store sees them.
  const acceptsEventsOf = (element: HTMLVideoElement, key = sourceRevisionKey) =>
    sourceGuard.isActive(key) &&
    !playbackStore.getState().isRetiredElement(key, element);

  const handleTimeUpdate = (e: SyntheticEvent<HTMLVideoElement>) => {
    if (!acceptsEventsOf(e.currentTarget) || !media) {
      return;
    }
    syncBrowserTime(sourceRevisionKey, e.currentTarget);
  };

  // Takes the picture ratio from the size the element reports, at `loadedmetadata` and at each
  // `resize`. A zero size, such as that of a web view that decodes no picture, gives the
  // default ratio. React renders again only when the ratio changes.
  const syncPictureRatio = (element: HTMLVideoElement) => {
    if (!acceptsEventsOf(element)) {
      return;
    }
    // The size is read now, because React can run the updater later.
    const { videoWidth: width, videoHeight: height } = element;
    setFrameRatio((current) =>
      stepPreviewFrameRatio(current, { type: "pictureSize", width, height }),
    );
  };

  // An `error` event and a failed picture check take the same path. The element leaves the
  // tree on the next render, and its ref callback detaches it from the playback store.
  const handleDecodeFailure = (
    element: HTMLVideoElement,
    trigger: DecodeFailureTrigger,
  ) => {
    // An element that a recalibration retired is already being replaced (ADR 063). Its error is
    // not a failure of the source, so it shows no panel and leaves the store ready for the new
    // element.
    if (!acceptsEventsOf(element)) {
      return;
    }
    const check = pictureCheckRef.current;
    if (check !== null) {
      stopPictureCheckTimer(check);
      pictureCheckRef.current = { ...check, state: "failed", timer: null };
    }
    // The failed element is marked before the failure renders, so a queued `addtrack` cannot
    // switch its audio track or record a result for it (ADR 070).
    failedElementRef.current = element;
    syncUnready(sourceRevisionKey, element);
    sequencePlayback.notePreviewFailure(sourceRevisionKey);
    setFailureTrigger(trigger);
  };

  // A decode error of a source that decodes in part stops the preview in the middle of the file:
  // the store keeps the timeline and the element, the notice says where the preview stopped, and
  // the next seek replaces the element (`decodeStall`). Every other error, and a stall that the
  // store refuses, takes the path of a failure.
  const handleMediaError = (element: HTMLVideoElement) => {
    if (!acceptsEventsOf(element)) {
      return;
    }
    const code = element.error?.code ?? null;
    console.warn(describeMediaError(code, element.error?.message));
    const decodesInPart = decodeRecord.decodesInPart(element, sourceRevisionKey);
    const trigger: DecodeFailureTrigger = { kind: "mediaError", code };
    if (
      classifyDecodeFailure(trigger, decodesInPart) === "stall" &&
      syncDecodeStall(sourceRevisionKey, element)
    ) {
      // A window of an FLV that fails to decode can lack a decoder configuration that its
      // head does not hold. The element of the reload scans for one first (ADR 046).
      if (previewPath?.kind === "mediaSource" && previewPath.container === "flv") {
        decodeRecord.rescanGenerations.set(
          sourceRevisionKey,
          playbackStore.getState().reloadGeneration + 1,
        );
      }
      return;
    }
    handleDecodeFailure(
      element,
      isMediaSource ? mediaSourcePanelTrigger(code) : trigger,
    );
  };

  // A MediaSource controller that stopped (ADR 046): see `resolveMediaSourceFailure`. A stall
  // that the store refuses takes the panel.
  const handleMediaSourceFailure = (
    key: string,
    element: HTMLVideoElement,
    failure: MseFailure,
  ) => {
    if (key !== sourceRevisionKey || !acceptsEventsOf(element, key)) {
      return;
    }
    if (failure.kind === "windowFailed") {
      console.warn(
        `preview: a remux window failed (${failure.code})`,
        failure.detail ?? "",
      );
    }
    const decodesInPart = decodeRecord.decodesInPart(element, key);
    const outcome = resolveMediaSourceFailure(failure, decodesInPart);
    if (outcome.stall !== null && syncDecodeStall(key, element, outcome.stall.cause)) {
      return;
    }
    handleDecodeFailure(element, outcome.trigger);
  };

  // The duration of the element of each source of the session, the last extent fallback of a
  // clip on the sequence (ADR 007, ADR 052). The timeline keeps it after the attach changes.
  const recordBrowserDuration = (element: HTMLVideoElement) => {
    const sourceId = media === null ? null : getGeneratedSourceId(media);
    if (sourceId !== null) {
      timelineStore.getState().setBrowserDuration(sourceId, element.duration);
    }
  };

  // The ready path of a loaded element. `loadedmetadata` takes it at once when the element
  // reports a picture size. Otherwise the picture check takes it when a size arrives.
  const takeReadyPath = (element: HTMLVideoElement) => {
    if (!acceptsEventsOf(element)) {
      return;
    }
    syncReady(sourceRevisionKey, element);
    syncBrowserDuration(sourceRevisionKey, element);
    recordBrowserDuration(element);
    syncBrowserTime(sourceRevisionKey, element);
    // The store leaves a MediaSource source, which shows its first frame alone, and a source that
    // cannot calibrate as they are.
    if (PRIMES_FIRST_FRAME) {
      primeFirstFrame(
        sourceRevisionKey,
        element,
        () => previewMutePreferenceStore.getState().muted,
      );
    }
  };

  const { runPictureCheck, provePicture } = usePictureCheck({
    pictureCheckRef,
    acceptsEventsOf,
    onReady: takeReadyPath,
    onFailure: (element) => {
      handleDecodeFailure(element, { kind: "pictureMissing" });
    },
  });

  // Publish the failure handler of this render for the MediaSource controller.
  useLayoutEffect(() => {
    mediaSourceFailureRef.current = handleMediaSourceFailure;
  });

  const reportMediaSourceFailure = useCallback(
    (key: string, element: HTMLVideoElement, failure: MseFailure) => {
      mediaSourceFailureRef.current?.(key, element, failure);
    },
    [],
  );

  const stopPictureCheck = useCallback(() => {
    stopPictureCheckTimer(pictureCheckRef.current);
    pictureCheckRef.current = null;
  }, []);

  const videoEvents: VideoEventProps = {
    onPlay: (e) => {
      if (acceptsEventsOf(e.currentTarget)) {
        syncPlay(sourceRevisionKey, e.currentTarget);
      }
    },
    onPause: (e) => {
      if (acceptsEventsOf(e.currentTarget)) {
        const element = e.currentTarget;
        // The element pauses before it ends, and the sequence needs to know that it was playing
        // then (ADR 052). A pause during a seek is no pause at the end (ADR 074).
        dispatchPauseEvent(element, {
          notePause: sequencePlayback.notePause,
          syncPause: () => syncPause(sourceRevisionKey, element),
        });
      }
    },
    onEnded: (e) => {
      if (acceptsEventsOf(e.currentTarget)) {
        const element = e.currentTarget;
        // At the end of a clip that another clip follows, playback goes on at the first frame of
        // that clip (ADR 052), and the end of this element is no end of the playback. An event
        // that finds the element away from its end is late, and neither consumer reads it
        // (ADR 074).
        dispatchEndedEvent(element, {
          handleEnded: sequencePlayback.handleEnded,
          syncEnded: () => syncEnded(sourceRevisionKey, element),
          dropEnded: sequencePlayback.forgetPauseAtEnd,
        });
      }
    },
    onTimeUpdate: handleTimeUpdate,
    onSeeking: (e) => {
      if (acceptsEventsOf(e.currentTarget)) {
        // A seek after the first frame moves the element away from a part that decoded.
        decodeRecord.note(e.currentTarget, sourceRevisionKey, "seeking");
        syncSeeking(sourceRevisionKey, e.currentTarget);
      }
    },
    onSeeked: (e) => {
      handleTimeUpdate(e);
      if (acceptsEventsOf(e.currentTarget)) {
        if (firstPictureWaitRef.current?.holdsSeeked()) {
          holdSeeks(sourceRevisionKey, e.currentTarget);
        } else {
          syncSeeked(sourceRevisionKey, e.currentTarget);
        }
      }
    },
    onDurationChange: (e) => {
      if (acceptsEventsOf(e.currentTarget)) {
        syncBrowserDuration(sourceRevisionKey, e.currentTarget);
        recordBrowserDuration(e.currentTarget);
      }
    },
    onLoadedMetadata: (e) => {
      syncPictureRatio(e.currentTarget);
      // The pane renders the element only for a source.
      if (media === null) {
        return;
      }
      // A zero picture width here is only a suspicion. The picture check holds the ready path
      // until a size arrives, or it reports a failure.
      runPictureCheck(e.currentTarget, {
        type: "loadedMetadata",
        videoWidth: e.currentTarget.videoWidth,
        probeWidth: media.probe.width,
      });
    },
    onResize: (e) => {
      syncPictureRatio(e.currentTarget);
      runPictureCheck(e.currentTarget, {
        type: "resize",
        videoWidth: e.currentTarget.videoWidth,
      });
    },
    onError: (e) => {
      handleMediaError(e.currentTarget);
    },
  };

  return { videoEvents, provePicture, stopPictureCheck, reportMediaSourceFailure };
}
