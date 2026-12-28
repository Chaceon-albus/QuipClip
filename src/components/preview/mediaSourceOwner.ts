/**
 * The MediaSource controller and the PCM cue of the video element of a MediaSource source
 * (ADR 046), owned by the ref callback of the element.
 *
 * The owner creates both after the playback store attached the element, and destroys both when
 * the element leaves the tree. It connects their reports to the playback store and to the pane,
 * and installs the cue in the router of the store, so the bursts of the store play through Web
 * Audio while the source is open.
 */

import type { PlaybackStore } from "@/features/playback";
import type { ScrubCue } from "@/features/playback/cue";
import { fileNameOf, type CueTrace } from "@/features/playback/cueTrace";
import type { FrameTable } from "@/features/playback/frameTable";
import type {
  MseController,
  MseControllerEvents,
  MseFailure,
  MseSource,
  MseVideoElement,
} from "@/features/playback/mse/controller";
import type { PcmCue } from "@/features/playback/mse/pcmCue";
import type { HeldAudioStream } from "./audioStreamChange";
import { whenStoreReady } from "./mediaSourceRules";

/** What the owner needs to know of the open source. */
export interface MediaSourceTarget {
  readonly sourceRevisionKey: string;
  readonly source: MseSource;
  readonly hasAudio: boolean;
}

/** The store actions that the reports reach. */
export interface MediaSourceStoreActions {
  readonly syncExpectedFirstFrame: (
    sourceRevisionKey: string,
    element: HTMLVideoElement,
    mediaTime: number,
  ) => void;
  readonly syncPresentationUnavailable: (
    sourceRevisionKey: string,
    element: HTMLVideoElement,
  ) => void;
  readonly denySourcePrecision: (
    sourceRevisionKey: string,
    element: HTMLVideoElement,
  ) => void;
  /** The real frames of the element for the frame step, or null when the element goes. */
  readonly syncFrameTable: (
    sourceRevisionKey: string,
    element: HTMLVideoElement,
    table: FrameTable | null,
  ) => void;
  /**
   * The seek over a gap: before the first frame, or over a stretch that the windows skip. It
   * keeps a running playback and the stop point of a segment playback.
   */
  readonly seekOverGap: (mediaTime: number) => void;
  /** The same seek again, after its data arrived (`PlaybackState.repairSeek`). */
  readonly repairSeek: (
    sourceRevisionKey: string,
    element: HTMLVideoElement,
    mediaTime: number,
    videoAfter: boolean,
  ) => void;
  /**
   * Ends a seek into buffered data that WebKit did not end (`PlaybackState.repairStalledSeek`).
   */
  readonly repairStalledSeek: (
    sourceRevisionKey: string,
    element: HTMLVideoElement,
    mediaTime: number,
    videoAfter: boolean,
  ) => void;
  /** Holds the new seeks of the store after a `seeked` (`PlaybackState.holdSeeks`). */
  readonly holdSeeks: (sourceRevisionKey: string, element: HTMLVideoElement) => void;
  /** Ends that hold and starts the seek that waited (`PlaybackState.releaseSeekHold`). */
  readonly releaseSeekHold: (
    sourceRevisionKey: string,
    element: HTMLVideoElement,
  ) => void;
  /**
   * Runs `run` once the store is ready for seeks, at once when it is ready now. Returns a
   * function that cancels a run that waits.
   */
  readonly whenReady: (run: () => void) => () => void;
}

/** The store actions of the owner on the playback store `store`. */
export function createMediaSourceStoreActions(
  store: PlaybackStore,
): MediaSourceStoreActions {
  return {
    syncExpectedFirstFrame: (key, element, mediaTime) =>
      store.getState().syncExpectedFirstFrame(key, element, mediaTime),
    syncPresentationUnavailable: (key, element) =>
      store.getState().syncPresentationUnavailable(key, element),
    denySourcePrecision: (key, element) =>
      store.getState().denySourcePrecision(key, element),
    syncFrameTable: (key, element, table) =>
      store.getState().syncFrameTable(key, element, table),
    // The anchor and the origin of the timeline are media time 0, so the media time of a frame
    // is its position on the timeline.
    seekOverGap: (mediaTime) =>
      store.getState().seekApproximate(mediaTime, { keepPlaying: true, overGap: true }),
    repairSeek: (key, element, mediaTime, videoAfter) =>
      store.getState().repairSeek(key, element, mediaTime, videoAfter),
    repairStalledSeek: (key, element, mediaTime, videoAfter) =>
      store.getState().repairStalledSeek(key, element, mediaTime, videoAfter),
    holdSeeks: (key, element) => store.getState().holdSeeks(key, element),
    releaseSeekHold: (key, element) => store.getState().releaseSeekHold(key, element),
    whenReady: (run) => whenStoreReady(store, run),
  };
}

/** What the pane shows for the reports. */
export interface MediaSourcePaneReports {
  readonly onNonMonotonic: (sourceRevisionKey: string) => void;
  readonly onAudioOmitted: (sourceRevisionKey: string) => void;
  readonly onFailure: (
    sourceRevisionKey: string,
    element: HTMLVideoElement,
    failure: MseFailure,
  ) => void;
}

export interface MediaSourceOwnerDependencies {
  readonly createController: (
    element: MseVideoElement,
    source: MseSource,
    events: MseControllerEvents,
  ) => MseController;
  /**
   * Creates the cue of a source at the gain of its bursts (`PcmCue.setGain`). On MPEG-TS and
   * Matroska it reads its own PCM windows of the audio lane.
   */
  readonly createCue: (source: MseSource, gain: number) => PcmCue;
  readonly setScrubCue: (cue: ScrubCue | null) => void;
  /**
   * Calls `callback` at each pointer and key gesture of the window, and returns a function that
   * stops it. The cue starts its AudioContext there, because WebKit lets a context start only in
   * a gesture, and a drag requests its bursts from pointer moves, which are none.
   */
  readonly listenForGestures: (callback: () => void) => () => void;
  /** Receives the start and the stop of each cue for the trace of ADR 077. */
  readonly trace?: CueTrace;
  readonly store: MediaSourceStoreActions;
  readonly pane: MediaSourcePaneReports;
  /**
   * True in WKWebView, where a seek whose data arrived after it began lands wrongly and the
   * store seeks again (ADR 046, measurement 26), and where a seek into buffered data can never
   * end (measurement 30).
   */
  readonly repairsLateSeeks: boolean;
  /**
   * True in WKWebView, where a seek that starts 5 to 13 ms after the `seeked` of the seek before
   * it sometimes never ends, so the store holds its seeks for `SEEK_HOLD_MS` after each `seeked`
   * (ADR 046, measurement 31).
   */
  readonly holdsSeeksAfterSeeked: boolean;
  /** Reports a check of the first frame that failed, with both values. */
  readonly warn: (message: string) => void;
}

export interface MediaSourceOwner {
  /** Starts the MediaSource of `element`. A previous element stops first. */
  readonly attach: (
    element: HTMLVideoElement,
    target: MediaSourceTarget,
    gain: number,
  ) => void;
  /** Stops the MediaSource of `element`, if the owner holds it. */
  readonly detach: (element: HTMLVideoElement) => void;
  /** Sets the gain of the cue of the element that the owner holds. */
  readonly setGain: (gain: number) => void;
  /** The element that the owner holds, or null. */
  readonly element: () => HTMLVideoElement | null;
  /**
   * The source and the audio stream that the windows of the held element map, or null when the
   * owner holds no element. The controller reads the stream when it starts, and it keeps it for
   * the life of the element, so a change of the effective stream replaces the element (ADR 070).
   */
  readonly held: () => HeldAudioStream | null;
}

/**
 * The distance from the position where the controller saw the element wait at a gap, within
 * which the element still waits there. A seek in the meantime moves it farther.
 */
const GAP_POSITION_SLACK_SECONDS = 0.1;

/** The precision of the test that the element still stands before the end of a gap. */
const GAP_EPSILON_SECONDS = 1e-3;

/**
 * How long the repair of a late seek waits for the `seeked` of a seek that WebKit still runs.
 * WebKit ends some such seeks never (ADR 046, measurement 26). A repair during a seek that WebKit
 * still runs left the element seeking, so the repair waits for the end, or for this time.
 */
const LATE_SEEK_REPAIR_WAIT_MS = 1000;

/**
 * How long after a `seeked` the repair of a late seek starts. A seek that starts during the
 * `seeked` of WebKit, or right after it, can stay seeking (measurement 26).
 */
const LATE_SEEK_REPAIR_DELAY_MS = 100;

/**
 * How long the seeks of the store wait after a `seeked` that leaves the element idle (ADR 046,
 * measurement 31). In WKWebView a seek that started about 5, 9 or 13 ms after a `seeked` hung in
 * 3, 17 and 1 of about 1200 cases, and none hung at 20, 35 or 50 ms, or inside the `seeked`.
 */
export const SEEK_HOLD_MS = 20;

/**
 * The shortest time that a seek into buffered data runs before the store ends it (ADR 046,
 * measurement 30). WebKit ended such seeks on a 1080p file in about 0.2 s, and one that it did
 * not end stayed seeking until a play.
 */
const STALLED_SEEK_WAIT_MS = 1000;

/**
 * The added wait for each second of video that the decoder reads from the keyframe up to the
 * target. A long decode must not count as a seek that WebKit did not end: the store would then
 * start the next queued step before each decode ends, and a held step key would show no frame.
 * The value allows a decoder that reads two seconds of video in each second. WebKit sought on a
 * 1080p file with a GOP of 10 s in a median of 0.24 s (measurement 26).
 */
const STALLED_SEEK_WAIT_PER_DECODE_SECOND_MS = 500;

/** The longest wait, so the preview moves again after a seek that WebKit did not end. */
const MAX_STALLED_SEEK_WAIT_MS = 10_000;

/**
 * How long a seek into buffered data runs before the store ends it, and how often the store is
 * asked again while that seek still runs, given the distance from its keyframe. Without a known
 * keyframe the shortest wait applies.
 */
export function stalledSeekWaitMs(decodeSeconds: number | null): number {
  if (decodeSeconds === null || !Number.isFinite(decodeSeconds) || decodeSeconds <= 0) {
    return STALLED_SEEK_WAIT_MS;
  }
  return Math.min(
    MAX_STALLED_SEEK_WAIT_MS,
    Math.max(
      STALLED_SEEK_WAIT_MS,
      Math.round(decodeSeconds * STALLED_SEEK_WAIT_PER_DECODE_SECOND_MS),
    ),
  );
}

interface Owned {
  readonly sourceRevisionKey: string;
  /** The container of the source, which the trace of ADR 077 names. */
  readonly kind: string;
  /** The audio stream that the windows of the controller map (`MseSource.audioStreamIndex`). */
  readonly audioStreamIndex: number | null;
  readonly element: HTMLVideoElement;
  readonly controller: MseController;
  readonly cue: PcmCue | null;
  readonly onSeeking: (() => void) | null;
  /** Cancels a seek over a gap that waits for the store. */
  cancelGapSeek: (() => void) | null;
  /** Cancels a repair of a late seek that waits for the end of the seek. */
  cancelRepair: (() => void) | null;
  /** Stops the watch of a seek into buffered data (`onBufferedSeek`). */
  cancelStallWatch: (() => void) | null;
  /** Stops the hold of the seeks after a `seeked`, and its listener. */
  readonly stopSeekHold: (() => void) | null;
  /** Stops the gestures that start the AudioContext of the cue. */
  readonly stopGestures: (() => void) | null;
}

export function createMediaSourceOwner(
  dependencies: MediaSourceOwnerDependencies,
): MediaSourceOwner {
  let owned: Owned | null = null;

  const release = (): void => {
    const current = owned;
    owned = null;
    if (current === null) {
      return;
    }
    current.cancelGapSeek?.();
    current.cancelRepair?.();
    current.cancelStallWatch?.();
    current.stopSeekHold?.();
    current.stopGestures?.();
    if (current.onSeeking !== null) {
      current.element.removeEventListener("seeking", current.onSeeking);
    }
    dependencies.store.syncFrameTable(current.sourceRevisionKey, current.element, null);
    current.controller.destroy();
    if (current.cue !== null) {
      dependencies.setScrubCue(null);
      current.cue.destroy();
      dependencies.trace?.("cueStop", { kind: current.kind });
    }
  };

  return {
    attach: (element, target, gain) => {
      // One element keeps one controller. A new audio stream does not restart it on the same
      // element: the preview replaces the element (ADR 070), and the new element comes here.
      if (owned?.element === element) {
        return;
      }
      release();
      const { sourceRevisionKey: key, source } = target;
      // The cue needs PCM, which a source without audio, or with its audio left out, lacks.
      const cue =
        target.hasAudio && source.audio !== "omit"
          ? dependencies.createCue(source, gain)
          : null;
      let current: Owned | null = null;
      const isCurrent = (): boolean => current !== null && owned === current;
      const controller = dependencies.createController(element, source, {
        onExpectedFirstFrame: (mediaTime) => {
          if (isCurrent()) {
            dependencies.store.syncExpectedFirstFrame(key, element, mediaTime);
          }
        },
        onFirstFrameMismatch: (detail) => {
          if (isCurrent()) {
            dependencies.warn(`preview: ${detail}; the calibration is unavailable`);
            dependencies.store.syncPresentationUnavailable(key, element);
          }
        },
        onGap: (mediaTime, position) => {
          if (current === null || !isCurrent()) {
            return;
          }
          // A gap before the first frame can show before the metadata made the store ready for
          // seeks.
          current.cancelGapSeek?.();
          current.cancelGapSeek = dependencies.store.whenReady(() => {
            // A seek that ran in the meantime, such as the seek of a reload after a stall
            // (ADR 039), took the element away from the gap or over it, and it keeps its
            // target.
            const time = element.currentTime;
            const beforeEnd =
              mediaTime > position
                ? time < mediaTime - GAP_EPSILON_SECONDS
                : time > mediaTime + GAP_EPSILON_SECONDS;
            if (
              isCurrent() &&
              beforeEnd &&
              Math.abs(time - position) <= GAP_POSITION_SLACK_SECONDS
            ) {
              dependencies.store.seekOverGap(mediaTime);
            }
          });
        },
        onSeekDataArrived: (mediaTime, videoAfter) => {
          if (current === null || !isCurrent() || !dependencies.repairsLateSeeks) {
            return;
          }
          const owner = current;
          owner.cancelRepair?.();
          const repair = (): void => {
            owner.cancelRepair?.();
            if (isCurrent()) {
              dependencies.store.repairSeek(key, element, mediaTime, videoAfter);
            }
          };
          // The store ends the seek at its `seeked`, and the repair seeks a little after it, or
          // after the wait when WebKit never ends the seek.
          let timer = setTimeout(
            repair,
            element.seeking ? LATE_SEEK_REPAIR_WAIT_MS : LATE_SEEK_REPAIR_DELAY_MS,
          );
          const onSeeked = (): void => {
            element.removeEventListener("seeked", onSeeked);
            clearTimeout(timer);
            timer = setTimeout(repair, LATE_SEEK_REPAIR_DELAY_MS);
          };
          if (element.seeking) {
            element.addEventListener("seeked", onSeeked);
          }
          owner.cancelRepair = () => {
            owner.cancelRepair = null;
            clearTimeout(timer);
            element.removeEventListener("seeked", onSeeked);
          };
        },
        onBufferedSeek: (mediaTime, videoAfter, decodeSeconds) => {
          if (current === null || !isCurrent() || !dependencies.repairsLateSeeks) {
            return;
          }
          const owner = current;
          // A newer seek ends the watch of the one before it.
          owner.cancelStallWatch?.();
          // While this seek runs, the store is asked once each wait. It ends the seek only while
          // the element still seeks at this target. The first ask starts a seek that waits in the
          // queue, or repairs this seek once. A later ask starts a seek that the user made in the
          // meantime. The next `seeking` or `seeked` of the element ends the watch: this seek
          // then ended, or another seek replaced it, which the controller reports on its own.
          const wait = stalledSeekWaitMs(decodeSeconds);
          let timer: ReturnType<typeof setTimeout> | undefined;
          const end = (): void => {
            owner.cancelStallWatch = null;
            clearTimeout(timer);
            element.removeEventListener("seeking", end);
            element.removeEventListener("seeked", onSeeked);
          };
          // A late `seeked` of an older seek can arrive while this seek runs (ADR 022), so it
          // ends the watch only when the element no longer seeks.
          const onSeeked = (): void => {
            if (element.seeking !== true) {
              end();
            }
          };
          const watch = (): void => {
            if (!isCurrent() || element.seeking !== true) {
              end();
              return;
            }
            dependencies.store.repairStalledSeek(key, element, mediaTime, videoAfter);
            timer = setTimeout(watch, wait);
          };
          timer = setTimeout(watch, wait);
          element.addEventListener("seeking", end);
          element.addEventListener("seeked", onSeeked);
          owner.cancelStallWatch = end;
        },
        onNonMonotonic: () => {
          if (isCurrent()) {
            dependencies.store.denySourcePrecision(key, element);
            dependencies.pane.onNonMonotonic(key);
          }
        },
        onAudioOmitted: () => {
          if (isCurrent()) {
            dependencies.pane.onAudioOmitted(key);
          }
        },
        onFailure: (failure) => {
          if (isCurrent()) {
            dependencies.pane.onFailure(key, element, failure);
          }
        },
        onPcm: (windowKey, startSeconds, bytes) => {
          if (isCurrent()) {
            cue?.addPcm(windowKey, startSeconds, bytes);
          }
        },
        onPcmEnd: (end, windowKey) => {
          if (isCurrent()) {
            cue?.endPcm(end, windowKey);
          }
        },
      });
      // On MPEG-TS and Matroska the cue reads its own PCM windows, so each seek asks for the PCM
      // at its target before a frame step needs it.
      const onSeeking =
        cue !== null && source.container !== "flv"
          ? () => {
              cue.ensure(element.currentTime);
            }
          : null;
      if (onSeeking !== null) {
        element.addEventListener("seeking", onSeeking);
      }
      // After each `seeked` that leaves the element idle, the seeks of the store wait for
      // SEEK_HOLD_MS (ADR 046, measurement 31). A queued seek that the store starts inside the
      // `seeked` leaves the element seeking, and needs no hold: a seek that starts at once ended in
      // each measured case. The order of this listener and the one of the store does not matter:
      // the store starts a queued seek past the hold.
      let releaseTimer: ReturnType<typeof setTimeout> | undefined;
      const onSeekedHold = (): void => {
        if (!isCurrent() || element.seeking === true) {
          return;
        }
        clearTimeout(releaseTimer);
        dependencies.store.holdSeeks(key, element);
        releaseTimer = setTimeout(() => {
          if (isCurrent()) {
            dependencies.store.releaseSeekHold(key, element);
          }
        }, SEEK_HOLD_MS);
      };
      const stopSeekHold = dependencies.holdsSeeksAfterSeeked
        ? () => {
            clearTimeout(releaseTimer);
            element.removeEventListener("seeked", onSeekedHold);
          }
        : null;
      if (stopSeekHold !== null) {
        element.addEventListener("seeked", onSeekedHold);
      }
      const stopGestures =
        cue === null ? null : dependencies.listenForGestures(() => cue.prime());
      current = {
        sourceRevisionKey: key,
        kind: source.container,
        audioStreamIndex: source.audioStreamIndex,
        element,
        controller,
        cue,
        onSeeking,
        cancelGapSeek: null,
        cancelRepair: null,
        cancelStallWatch: null,
        stopSeekHold,
        stopGestures,
      };
      owned = current;
      // The frame step of the store moves by the frames that the controller appended (ADR 022).
      dependencies.store.syncFrameTable(key, element, {
        frameStarts: controller.frameStarts,
        lastFrameStart: controller.lastFrameStart,
      });
      if (cue !== null) {
        dependencies.setScrubCue(cue);
        dependencies.trace?.("cueStart", {
          kind: source.container,
          file: fileNameOf(source.path),
          stream: source.audioStreamIndex,
        });
      }
    },
    detach: (element) => {
      if (owned?.element === element) {
        release();
      }
    },
    setGain: (gain) => {
      owned?.cue?.setGain(gain);
    },
    element: () => owned?.element ?? null,
    held: () =>
      owned === null
        ? null
        : {
            sourceRevisionKey: owned.sourceRevisionKey,
            audioStreamIndex: owned.audioStreamIndex,
          },
  };
}
