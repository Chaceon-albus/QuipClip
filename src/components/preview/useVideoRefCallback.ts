import {
  useCallback,
  useRef,
  type Dispatch,
  type RefObject,
  type SetStateAction,
} from "react";
import { getSourceRevisionKey } from "@/features/media";
import { createVideoRefCallback, playbackStore } from "@/features/playback";
import { attachedMediaStore } from "@/features/sequence/attachedMedia";
import {
  previewCueGain,
  previewElementVolume,
  previewMutePreferenceStore,
} from "@/features/settings/previewMutePreference";
import type { AnchorWaitController } from "./anchorWait";
import type { MediaSourceOwner, MediaSourcePaneReports } from "./mediaSourceOwner";
import {
  addMediaSourceNotice,
  rescansAtAttach,
  type MediaSourceNotices,
} from "./mediaSourceRules";
import { createPreviewMediaSourceOwner } from "./previewOwners";
import {
  previewPathOf,
  previewStreamOf,
  toMseSource,
  toPlaybackSource,
} from "./previewSource";

/** Each member must keep its identity for the life of the component, as the callback does. */
export interface VideoRefCallbackOptions {
  /** Holds the element while it is in the tree. */
  readonly videoRef: RefObject<HTMLVideoElement | null>;
  /** The element whose decode failure the pane is about to show. A new element clears it. */
  readonly failedElementRef: RefObject<HTMLVideoElement | null>;
  /** The owner of the MediaSource controller, which the first MediaSource source builds. */
  readonly mediaSourceOwnerRef: RefObject<MediaSourceOwner | null>;
  readonly anchorWait: AnchorWaitController<HTMLVideoElement>;
  /** The reloads that scan for decoder configurations (`DecodeRecord.rescanGenerations`). */
  readonly rescanGenerations: ReadonlyMap<string, number>;
  readonly stopPictureCheck: () => void;
  readonly reportMediaSourceFailure: MediaSourcePaneReports["onFailure"];
  readonly setMediaSourceNotices: Dispatch<SetStateAction<MediaSourceNotices>>;
}

/**
 * Returns the ref callback of the video element. It attaches the element to the playback store and
 * starts the MediaSource of a MediaSource source, and it ends all of that when the element leaves
 * the tree.
 */
export function useVideoRefCallback({
  videoRef,
  failedElementRef,
  mediaSourceOwnerRef,
  anchorWait,
  rescanGenerations,
  stopPictureCheck,
  reportMediaSourceFailure,
  setMediaSourceNotices,
}: VideoRefCallbackOptions): (element: HTMLVideoElement | null) => void {
  // Registers and unregisters the video element in the playback store with exact ownership.
  //
  // The callback identity must stay stable for the whole life of the component. It must not
  // follow the media object: a re-import of the file that is already open builds a new media
  // object with the same revision key, so React would detach and re-attach the same element
  // against the same node, and the store would re-anchor calibration at the position that
  // element had already reached (ADR 003). Mark In would then write a wrong PTS while the
  // store still reports `ready`. The source and the store actions are therefore read when the
  // callback runs, not captured when it is built.
  const ownerRef = useRef<((element: HTMLVideoElement | null) => void) | null>(null);

  // The owner is built on the first invocation, which React makes while it attaches the node.
  // Do not move this factory into useMemo: a useMemo body is inlined into render, so the
  // accessors below would count as a ref reaching a function during render and
  // `react-hooks/refs` would reject it. A useCallback body runs only when React invokes the
  // callback, which is also the only time the accessors read or write videoRef.current.
  return useCallback(
    (element: HTMLVideoElement | null) => {
      ownerRef.current ??= createVideoRefCallback<HTMLVideoElement>({
        getElement: () => videoRef.current,
        setElement: (node) => {
          videoRef.current = node;
        },
        getSource: () => toPlaybackSource(attachedMediaStore.getState().media),
        attach: (source, node) => playbackStore.getState().attach(source, node),
        detach: (sourceRevisionKey, node) =>
          playbackStore.getState().detach(sourceRevisionKey, node),
      });
      ownerRef.current(element);
      if (element === null) {
        // A removed element ends its picture check and its wait for the anchor, so a pending
        // wait cannot act on it. Its MediaSource stops with it.
        stopPictureCheck();
        anchorWait.disarm();
        const owner = mediaSourceOwnerRef.current;
        const held = owner?.element() ?? null;
        if (owner && held !== null) {
          owner.detach(held);
        }
        return;
      }
      failedElementRef.current = null;
      const audioLevel = previewMutePreferenceStore.getState();
      element.volume = previewElementVolume(audioLevel.volumePercent);
      // A MediaSource source starts its controller after the store attached the element, so
      // the first reports find the attachment (ADR 046). The windows map the effective audio
      // stream at this moment, and a later change replaces the element (ADR 070).
      const current = attachedMediaStore.getState().media;
      const stream = current === null ? null : previewStreamOf(current);
      const path = current === null ? null : previewPathOf(current, stream);
      if (current !== null && path?.kind === "mediaSource") {
        const key = getSourceRevisionKey(current);
        mediaSourceOwnerRef.current ??= createPreviewMediaSourceOwner({
          onNonMonotonic: (sourceKey) =>
            setMediaSourceNotices((notices) =>
              addMediaSourceNotice(
                notices,
                sourceKey,
                "preview.mediaSource.timestampsDecrease",
              ),
            ),
          onAudioOmitted: (sourceKey) =>
            setMediaSourceNotices((notices) =>
              addMediaSourceNotice(notices, sourceKey, "preview.mediaSource.noSound"),
            ),
          onFailure: reportMediaSourceFailure,
        });
        mediaSourceOwnerRef.current.attach(
          element,
          {
            sourceRevisionKey: key,
            source: toMseSource(
              current,
              path,
              stream,
              rescansAtAttach(
                rescanGenerations,
                key,
                playbackStore.getState().reloadGeneration,
              ),
            ),
            hasAudio: stream !== null,
          },
          previewCueGain(audioLevel),
        );
      }
    },
    [
      videoRef,
      failedElementRef,
      mediaSourceOwnerRef,
      anchorWait,
      rescanGenerations,
      stopPictureCheck,
      reportMediaSourceFailure,
      setMediaSourceNotices,
    ],
  );
}
