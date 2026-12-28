/**
 * The player of an audio source in the preview (ADR 109). This module connects it to the playback store
 * and to the sequence playback, as the preview pane connects the video element.
 */

import {
  getSourceRevisionKey,
  type AudioProbe,
  type ImportMediaResult,
} from "@/features/media";
import type { PlaybackSource, PlaybackStore } from "@/features/playback";
import { createAudioOutput } from "@/features/playback/audio/audioOutput";
import {
  createAudioPlayer,
  type AudioPlayer,
  type AudioPlayerEvent,
  type AudioPlayerParts,
} from "@/features/playback/audio/audioPlayer";
import type { AudioTimeline } from "@/features/playback/audio/audioTimeline";
import { createPcmWindows } from "@/features/playback/audio/pcmWindows";
import { openPreviewWindow } from "@/features/playback/mse/windowClient";
import {
  playerChannels,
  playerWindowRequest,
} from "@/features/playback/mse/windowRequests";
import type { SequencePlayback } from "@/features/sequence/playback";
import type { DecodeFailureTrigger } from "./decodeFailure";
import { resolveMediaSourceFailure } from "./mediaSourceRules";
import { dispatchEndedEvent, dispatchPauseEvent } from "./pauseEndedEvents";

export interface AudioPreviewOptions {
  readonly source: PlaybackSource;
  readonly timeline: AudioTimeline;
  readonly parts: AudioPlayerParts;
  /** The gain at the start, from the mute toggle and the volume slider. */
  readonly level: number;
  readonly store: PlaybackStore;
  readonly sequence: Pick<
    SequencePlayback,
    "notePause" | "handleEnded" | "forgetPauseAtEnd" | "notePreviewFailure"
  >;
  /**
   * The sources that gave sound since their import. This module adds the source with its first PCM. A
   * failure of such a source stops the preview with a notice, and the next seek loads the player again
   * (ADR 039). That holds for each later player of the source too, also for one with no PCM.
   */
  readonly decodedSources: Set<string>;
  /** The preview of the source failed. The pane then shows the panel for a failure. */
  readonly onFailure: (trigger: DecodeFailureTrigger) => void;
}

export interface AudioPreview {
  readonly player: AudioPlayer;
  /** Detaches the player from the store, and ends it. */
  readonly stop: () => void;
}

/** Creates the player of a source, and attaches it to the store. */
export function startAudioPreview(options: AudioPreviewOptions): AudioPreview {
  const { source, sequence, decodedSources } = options;
  const key = getSourceRevisionKey(source);
  const store = () => options.store.getState();
  const noteSound = (): void => {
    if (player.hasPcm()) {
      decodedSources.add(key);
    }
  };
  const player = createAudioPlayer({
    ...options.parts,
    createWindows: (events) =>
      options.parts.createWindows({
        ...events,
        onChange: () => {
          noteSound();
          events.onChange();
        },
      }),
    timeline: options.timeline,
    level: options.level,
    readOut: () => {
      const stop = store().playbackStop;
      return stop?.phase === "playing" ? stop.outPts : null;
    },
    onOut: () => {
      store().syncStopReached(key, player);
    },
    onStep: (mediaTime) => {
      store().syncPresentedFrame(key, mediaTime, undefined, player);
    },
    onFailure: (failure) => {
      if (store().isRetiredElement(key, player)) {
        return;
      }
      if (failure.kind === "windowFailed") {
        console.warn(
          `preview: an audio window failed (${failure.code})`,
          failure.detail ?? "",
        );
      }
      // A new import of the open file keeps the player, and it starts the record of the sources again.
      noteSound();
      const { stall, trigger } = resolveMediaSourceFailure(
        failure,
        decodedSources.has(key),
      );
      if (stall !== null && store().syncDecodeStall(key, player, stall.cause)) {
        return;
      }
      store().syncUnready(key, player);
      sequence.notePreviewFailure(key);
      options.onFailure(trigger);
    },
  });

  const listen = (type: AudioPlayerEvent, listener: () => void): void => {
    player.addEventListener(type, () => {
      // The store replaces this player soon (ADR 063), so its events belong to nobody.
      if (!store().isRetiredElement(key, player)) {
        listener();
      }
    });
  };
  listen("loadedmetadata", () => {
    store().syncReady(key, player);
    store().syncBrowserDuration(key, player);
    store().syncBrowserTime(key, player);
  });
  listen("timeupdate", () => {
    store().syncBrowserTime(key, player);
  });
  listen("seeking", () => {
    store().syncSeeking(key, player);
  });
  listen("seeked", () => {
    store().syncBrowserTime(key, player);
    store().syncSeeked(key, player);
  });
  listen("play", () => {
    store().syncPlay(key, player);
  });
  listen("pause", () => {
    dispatchPauseEvent(player, {
      notePause: sequence.notePause,
      syncPause: () => {
        store().syncPause(key, player);
      },
    });
  });
  listen("ended", () => {
    dispatchEndedEvent(player, {
      handleEnded: sequence.handleEnded,
      syncEnded: () => {
        store().syncEnded(key, player);
      },
      dropEnded: sequence.forgetPauseAtEnd,
    });
  });

  store().attach(source, player);
  return {
    player,
    stop: () => {
      store().detach(key, player);
      player.destroy();
    },
  };
}

/** The parts of the player in the web view: PCM windows of FFmpeg, and Web Audio. */
export function browserAudioParts(
  media: ImportMediaResult,
  stream: AudioProbe,
  timeline: AudioTimeline,
): AudioPlayerParts {
  const source = {
    path: media.path,
    size: media.size,
    mtime: media.mtime,
    formatStartTime: media.probe.formatStartTime ?? null,
    audioStreamIndex: stream.index,
    channels: stream.channels,
    formatNames: media.probe.formatNames,
  };
  return {
    createWindows: (events) =>
      createPcmWindows({
        ...events,
        channels: playerChannels(stream.channels),
        open: (sample, listener) =>
          openPreviewWindow(
            playerWindowRequest(source, timeline.sourceSecondsOf(sample)),
            listener,
          ),
      }),
    createOutput: createAudioOutput,
    requestFrame: (callback) => requestAnimationFrame(callback),
    cancelFrame: (id) => {
      cancelAnimationFrame(id);
    },
  };
}
