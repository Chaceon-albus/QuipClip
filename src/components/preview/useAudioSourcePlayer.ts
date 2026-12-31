import { useLayoutEffect, type RefObject } from "react";
import { getSourceRevisionKey } from "@/features/media";
import { playbackStore } from "@/features/playback";
import type { AudioPlayer } from "@/features/playback/audio/audioPlayer";
import { attachedMediaStore } from "@/features/sequence/attachedMedia";
import { sequencePlayback } from "@/features/sequence/playback";
import {
  previewCueGain,
  previewMutePreferenceStore,
} from "@/features/settings/previewMutePreference";
import { browserAudioParts, startAudioPreview } from "./audioPreview";
import type { HeldAudioStream } from "./audioStreamChange";
import type { DecodeFailureTrigger } from "./decodeFailure";
import type { NativeCueOwner } from "./nativeCueOwner";
import { attachNativeCue, createPreviewNativeCueOwner } from "./previewOwners";
import { previewPathOf, previewStreamOf, toPlaybackSource } from "./previewSource";

export interface AudioSourcePlayerOptions {
  /** True while the preview plays an audio source that did not fail. */
  readonly playsAudio: boolean;
  readonly elementKey: string;
  /** The sources that decode in part (`DecodeRecord.decodedSources`). */
  readonly decodedSources: Set<string>;
  /** The owner of the step cue, which the first cue builds. */
  readonly nativeCueOwnerRef: RefObject<NativeCueOwner | null>;
  /** Holds the player while it runs. */
  readonly audioPlayerRef: RefObject<AudioPlayer | null>;
  /** Holds the stream that the player reads while it runs. */
  readonly audioPlayerStreamRef: RefObject<HeldAudioStream | null>;
  readonly setFailureTrigger: (trigger: DecodeFailureTrigger | null) => void;
}

/**
 * The player of an audio source and its step cue (ADR 109). A new element key replaces both, as it
 * replaces a video element. As in the ref callback of that element (`useVideoRefCallback`), the
 * media, the stream and the level are read in the effect, so a new import of the open file keeps
 * the player.
 */
export function useAudioSourcePlayer({
  playsAudio,
  elementKey,
  decodedSources,
  nativeCueOwnerRef,
  audioPlayerRef,
  audioPlayerStreamRef,
  setFailureTrigger,
}: AudioSourcePlayerOptions): void {
  useLayoutEffect(() => {
    const current = attachedMediaStore.getState().media;
    const source = toPlaybackSource(current);
    if (!playsAudio || current === null || source === null) {
      return;
    }
    const stream = previewStreamOf(current);
    const path = previewPathOf(current, stream);
    if (stream === null || path.kind !== "audio") {
      return;
    }
    const { player, stop } = startAudioPreview({
      source,
      timeline: path.timeline,
      parts: browserAudioParts(current, stream, path.timeline),
      level: previewCueGain(previewMutePreferenceStore.getState()),
      store: playbackStore,
      sequence: sequencePlayback,
      decodedSources,
      onFailure: setFailureTrigger,
    });
    audioPlayerRef.current = player;
    audioPlayerStreamRef.current = {
      sourceRevisionKey: getSourceRevisionKey(source),
      audioStreamIndex: stream.index,
    };
    const cueOwner = (nativeCueOwnerRef.current ??= createPreviewNativeCueOwner());
    attachNativeCue(cueOwner, player, current, stream, path.timeline.originSeconds);
    return () => {
      audioPlayerRef.current = null;
      audioPlayerStreamRef.current = null;
      cueOwner.detach(player);
      stop();
    };
  }, [
    playsAudio,
    elementKey,
    decodedSources,
    nativeCueOwnerRef,
    audioPlayerRef,
    audioPlayerStreamRef,
    setFailureTrigger,
  ]);
}
