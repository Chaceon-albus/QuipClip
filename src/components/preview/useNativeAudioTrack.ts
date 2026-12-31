import { useEffect, type RefObject } from "react";
import {
  getGeneratedSourceId,
  getSourceRevisionKey,
  nativeAudioTrackStore,
} from "@/features/media";
import { playbackStore } from "@/features/playback";
import { attachedMediaStore } from "@/features/sequence/attachedMedia";
import { followEffectiveAudioTrack } from "./nativeAudioTrack";
import { previewStreamOf } from "./previewSource";

export interface NativeAudioTrackOptions {
  /** True while the rule applies to the element (`nativeAudioTrackRuleApplies`) and it plays. */
  readonly followsNativeAudioTrack: boolean;
  readonly sourceRevisionKey: string;
  readonly elementKey: string;
  /** The absolute index of the effective audio stream, or null for no audio. */
  readonly previewStreamIndex: number | null;
  readonly videoRef: RefObject<HTMLVideoElement | null>;
  /** The element whose decode failure the pane is about to show. */
  readonly failedElementRef: RefObject<HTMLVideoElement | null>;
}

/**
 * The audio track of a native element on macOS (ADR 070, "The native preview"). The preview
 * turns on the track of the effective stream when the tracks of the element match the streams
 * of the probe, reads the tracks back, and records for the source the stream that it checked
 * and whether the element plays it, which decides the note of the submenu. Each attachment of a
 * new element, a new source and a change of the effective stream apply the rule again.
 */
export function useNativeAudioTrack({
  followsNativeAudioTrack,
  sourceRevisionKey,
  elementKey,
  previewStreamIndex,
  videoRef,
  failedElementRef,
}: NativeAudioTrackOptions): void {
  useEffect(() => {
    if (!followsNativeAudioTrack) {
      return;
    }
    // The media, the element and the stream are read here, as the effect of the cue reads
    // them, so the rule acts on the element of this key with the stream of the override store.
    const current = attachedMediaStore.getState().media;
    const element = videoRef.current;
    const sourceId = current === null ? null : getGeneratedSourceId(current);
    const streamIndex =
      current === null ? null : (previewStreamOf(current)?.index ?? null);
    if (
      current === null ||
      element === null ||
      sourceId === null ||
      streamIndex === null ||
      getSourceRevisionKey(current) !== sourceRevisionKey
    ) {
      return;
    }
    // Read at each call, also in the cleanup, because the failure comes after this setup.
    const hasFailed = () => failedElementRef.current === element;
    // A late `addtrack` can come after the element, the source or the stream changed and before
    // the cleanup ran, so each run checks again that this element still plays this source and
    // stream.
    const isCurrent = () => {
      const playback = playbackStore.getState();
      const now = attachedMediaStore.getState().media;
      return (
        videoRef.current === element &&
        element.isConnected &&
        element.error === null &&
        !hasFailed() &&
        playback.decodeStall === null &&
        !playback.isRecalibrating &&
        playback.attachedSourceRevisionKey === sourceRevisionKey &&
        now !== null &&
        getSourceRevisionKey(now) === sourceRevisionKey &&
        previewStreamOf(now)?.index === streamIndex
      );
    };
    const stop = followEffectiveAudioTrack(
      element,
      current.probe.audioStreams ?? [],
      streamIndex,
      {
        isCurrent,
        onResult: (result) =>
          nativeAudioTrackStore
            .getState()
            .record(sourceId, streamIndex, result === "follows"),
      },
    );
    return () => {
      stop();
      // An element that stalled, failed or was retired by a recalibration no longer plays, so its
      // result says nothing about the next element: the note shows until a live element applies
      // the rule again. A switch to another clip or source keeps the record.
      const playback = playbackStore.getState();
      if (playback.decodeStall !== null || playback.isRecalibrating || hasFailed()) {
        nativeAudioTrackStore.getState().forget(sourceId);
      }
    };
  }, [
    followsNativeAudioTrack,
    sourceRevisionKey,
    elementKey,
    previewStreamIndex,
    videoRef,
    failedElementRef,
  ]);
}
