import { useEffect, type Dispatch, type RefObject, type SetStateAction } from "react";
import { audioOverrideStore, getSourceRevisionKey } from "@/features/media";
import { attachedMediaStore } from "@/features/sequence/attachedMedia";
import { sequencePlayback } from "@/features/sequence/playback";
import { timelineStore } from "@/features/timeline";
import { audioStreamChangeEffect, type HeldAudioStream } from "./audioStreamChange";
import type { DecodeFailureTrigger } from "./decodeFailure";
import type { MediaSourceOwner } from "./mediaSourceOwner";
import { clearMediaSourceNotice, type MediaSourceNotices } from "./mediaSourceRules";
import type { NativeCueOwner } from "./nativeCueOwner";
import { previewSequenceGeneration } from "./previewElementKey";
import { previewPathOf, previewStreamOf } from "./previewSource";

export interface AudioStreamChangeOptions {
  /** The generation of the sequence that the pane committed last (ADR 072). */
  readonly committedSequenceGenerationRef: RefObject<number>;
  /** Whether the committed render shows the decode-failure panel. */
  readonly decodeFailedRef: RefObject<boolean>;
  /** The readers that can hold the old stream: the audio player and the two owners. */
  readonly audioPlayerStreamRef: RefObject<HeldAudioStream | null>;
  readonly mediaSourceOwnerRef: RefObject<MediaSourceOwner | null>;
  readonly nativeCueOwnerRef: RefObject<NativeCueOwner | null>;
  readonly setMediaSourceNotices: Dispatch<SetStateAction<MediaSourceNotices>>;
  readonly setFailureTrigger: (trigger: DecodeFailureTrigger | null) => void;
}

/**
 * A change of the effective audio stream (ADR 070). The windows of a MediaSource element and of the
 * audio player map the stream that they read when the element started, so a change replaces the
 * element through the reload of ADR 039, with no stall, as a recalibration does (ADR 063). The new
 * element reads the stream again in its ref callback (`useVideoRefCallback`), and the new player
 * reads it in its layout effect (`useAudioSourcePlayer`).
 *
 * The listener outlives the render that started it. It reads the media and the owners when the
 * override changes, so the replacement starts in the task of the choice of the user, and the mark of
 * the submenu and the stream of the new windows come from one state.
 */
export function useAudioStreamChange({
  committedSequenceGenerationRef,
  decodeFailedRef,
  audioPlayerStreamRef,
  mediaSourceOwnerRef,
  nativeCueOwnerRef,
  setMediaSourceNotices,
  setFailureTrigger,
}: AudioStreamChangeOptions): void {
  useEffect(
    () =>
      audioOverrideStore.subscribe((state, previous) => {
        if (state.overrides === previous.overrides) {
          return;
        }
        const current = attachedMediaStore.getState().media;
        if (current === null) {
          return;
        }
        const key = getSourceRevisionKey(current);
        const stream = previewStreamOf(current, state.overrides);
        const path = previewPathOf(current, stream);
        const effect = audioStreamChangeEffect({
          path: path.kind,
          sourceRevisionKey: key,
          previousStreamIndex:
            previewStreamOf(current, previous.overrides)?.index ?? null,
          effectiveStreamIndex: stream?.index ?? null,
          // The failure of the render that the user sees: the render-phase reset clears it for
          // a new media object, so it belongs to the attached source.
          showsFailure: decodeFailedRef.current,
          held:
            path.kind === "audio"
              ? audioPlayerStreamRef.current
              : path.kind === "mediaSource"
                ? (mediaSourceOwnerRef.current?.held() ?? null)
                : (nativeCueOwnerRef.current?.held() ?? null),
          // Step 8 of an open changes the overrides after the new sequence (ADR 072).
          isNewSequence:
            previewSequenceGeneration(timelineStore.getState()) !==
            committedSequenceGenerationRef.current,
        });
        // A cue to replace needs nothing here: the effect of the cue depends on the stream
        // index, so the render that this change starts replaces the cue.
        if (effect !== "reloadElement" && effect !== "retryFailed") {
          return;
        }
        // The notice that the preview plays no sound was about the stream of the old windows.
        setMediaSourceNotices((notices) =>
          clearMediaSourceNotice(notices, key, "preview.mediaSource.noSound"),
        );
        if (effect === "retryFailed") {
          // The element mounts again, as for a new import of the open file. Its ref callback
          // attaches it to the store, which detached the failed element, and starts a new
          // controller that reads the new stream. The picture check of the failed element ended
          // when that element left the tree, and the new element starts its own. A navigation
          // that waits for the attach, as a playback that crossed into this clip, keeps its seek
          // and loses its play first, so the playback does not start again on the new element.
          sequencePlayback.dropPlayIntent();
          setFailureTrigger(null);
          return;
        }
        sequencePlayback.store.getState().replacePreviewElement(key);
      }),
    [
      committedSequenceGenerationRef,
      decodeFailedRef,
      audioPlayerStreamRef,
      mediaSourceOwnerRef,
      nativeCueOwnerRef,
      setMediaSourceNotices,
      setFailureTrigger,
    ],
  );
}
