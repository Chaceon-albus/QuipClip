import { useEffect, type RefObject } from "react";
import { getSourceRevisionKey } from "@/features/media";
import { playbackStore } from "@/features/playback";
import { attachedMediaStore } from "@/features/sequence/attachedMedia";
import { nativeMediaTimeOrigin, type NativeCueOwner } from "./nativeCueOwner";
import { attachNativeCue, createPreviewNativeCueOwner } from "./previewOwners";
import { previewStreamOf } from "./previewSource";

export interface NativePcmCueOptions {
  /** True while the Web Audio cue is the cue of the native element. */
  readonly usesNativePcmCue: boolean;
  readonly sourceRevisionKey: string;
  readonly elementKey: string;
  /** The absolute index of the effective audio stream, or null for no audio. */
  readonly previewStreamIndex: number | null;
  readonly videoRef: RefObject<HTMLVideoElement | null>;
  /** The owner of the cue, which the first cue builds. */
  readonly nativeCueOwnerRef: RefObject<NativeCueOwner | null>;
}

/**
 * The Web Audio cue of a native source on macOS (ADR 062). It needs the source time of media
 * time 0. A native source has that time only after the calibration of ADR 003, so the cue
 * starts when the calibration is ready. A new element (`elementKey`), a new source or a lost
 * calibration stops the cue. A recalibration stops it too, and it starts again when the new
 * element calibrates (ADR 063).
 *
 * A change of the effective audio stream replaces the cue, with its PCM and its windows, and the
 * element and its calibration stay (ADR 070): the effect depends on `previewStreamIndex`, and
 * the owner takes a cue of another stream for a new attachment.
 */
export function useNativePcmCue({
  usesNativePcmCue,
  sourceRevisionKey,
  elementKey,
  previewStreamIndex,
  videoRef,
  nativeCueOwnerRef,
}: NativePcmCueOptions): void {
  useEffect(() => {
    if (!usesNativePcmCue) {
      return;
    }
    // The media and the anchor are read here, so a re-import of the open file, which keeps the
    // key, keeps the cue that runs. The stream is read from the override store now, as the
    // windows of a MediaSource element read it at their start.
    const current = attachedMediaStore.getState().media;
    const element = videoRef.current;
    const stream = current === null ? null : previewStreamOf(current);
    if (
      current === null ||
      element === null ||
      stream === null ||
      getSourceRevisionKey(current) !== sourceRevisionKey
    ) {
      return;
    }
    // The anchor, and not the frame on screen: a navigation that waited for the anchor clears
    // the frame in the same update that makes the calibration ready.
    const originSeconds = nativeMediaTimeOrigin(
      playbackStore.getState().calibrationAnchorMediaTime(),
      current.probe.videoStartPts,
      current.probe.videoTimeBase,
    );
    if (originSeconds === null) {
      return;
    }
    const owner = (nativeCueOwnerRef.current ??= createPreviewNativeCueOwner());
    attachNativeCue(owner, element, current, stream, originSeconds);
    return () => {
      owner.detach(element);
    };
  }, [
    usesNativePcmCue,
    sourceRevisionKey,
    elementKey,
    previewStreamIndex,
    videoRef,
    nativeCueOwnerRef,
  ]);
}
