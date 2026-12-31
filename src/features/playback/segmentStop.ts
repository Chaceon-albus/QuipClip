/**
 * The stop of a segment playback (Play Segment, ADR 026, ADR 074): the frame test, the backstop on
 * the clock and the end of the media, with the confirmation of a playback after a seek.
 *
 * `segmentStopTarget.ts` holds the pure rules of the stop point. This module applies them to the
 * store. It owns the confirmation, and the store keeps every other piece of the playback state.
 */

import { isPtsString, ptsToMediaTime } from "@/lib/time";
import type { Pts, Rational } from "@/types/project";
import { isAtMediaEnd } from "./mediaEnd";
import { NOMINAL_STEP_EDGE_TOLERANCE_SECONDS } from "./seekGeometry";
import {
  endsWithVideo,
  isInStopWindow,
  isPastStopWindow,
  isRestFrame,
  keepsStop,
  playbackStopTarget,
  type PlaybackStopTarget,
  reachesStop,
  stopWindowEndSeconds,
} from "./segmentStopTarget";
import type {
  FrameStepOutcome,
  PlaybackMediaElement,
  PlaybackSource,
  PlaybackState,
  PlaybackStop,
  PlaybackStoreState,
} from "./types";

/**
 * The distance in seconds after the position of the element past which a presented frame leads
 * the position, while a segment playback is not yet confirmed after a seek (ADR 074). A frame
 * leads the position when the position is a finite number and the media time of the frame lies
 * more than this distance after it. A position that is not a finite number never makes a frame
 * lead.
 *
 * WKWebView can run the frame callback of an earlier seek after the `seeked` of a later one (ADR
 * 022). After the seek to the In, a frame from before that seek can then meet the stop of a
 * segment that never played. The element of a segment playback plays forward from the In, so its
 * own frames do not lie far after the position. But a web view can also report a position that
 * trails the picture by more than this distance: a cached position, the first frames after a
 * seek, a gap of the media (ADR 046). So the position decides only for the first frame after a
 * seek, and only a frame callback tells which frame is on screen:
 *
 * - After each seek and for each new stop point, the playback is not confirmed.
 * - A settled frame that does not lead the position confirms it.
 * - A frame that leads the position, while no frame is in doubt or the frame in doubt has the
 *   same media time, is in doubt: it does nothing, also when it meets the stop.
 * - A frame that leads the position, while a frame with another media time is in doubt, confirms
 *   the playback. At most one callback of a frame from before the seek comes after the seek
 *   ended, so a second, different frame is a frame of the playback, whatever the clock says.
 * - Once the playback is confirmed, each frame is tested with no test of the position, so the
 *   stop on the last frame does not wait for a clock that trails.
 *
 * The clock does nothing with the frame in doubt.
 *
 * The distance covers how the web view samples and rounds the position that it reports. With the
 * media in another process, WKWebView reports that position as an estimate (see
 * stopWindowEndSeconds), so a tolerance at the microsecond, as SEEKED_FRAME_TOLERANCE_SECONDS, is
 * too tight. The value is that of PLAYBACK_STOP_BACKSTOP_SECONDS, the distance that the stop
 * already accepts between the picture and the clock.
 *
 * The limits:
 *
 * - A frame from before the seek that does not lead the position counts, and it confirms the
 *   playback. When it lies at most this distance after the position, it meets the stop only when
 *   the last frame of the segment lies at most this distance after the position too: with the
 *   position at the In, a segment shorter than this distance. When it lies before the position, as
 *   a frame of a seek toward an earlier time, it meets the stop only when the last frame of the
 *   segment lies before the position too: the playback has then passed the last frame, and the
 *   stop is due.
 * - After a frame that confirmed the playback, or after one frame in doubt, a second frame from
 *   before the seek counts, with no test of the position. When it meets the stop, the playback
 *   stops early.
 * - When the first frame after a seek leads the position and meets the stop, it does nothing. A
 *   second frame, the backstop of the clock, or the end of the media then stops the playback: one
 *   frame later, or up to the stop window later.
 */
const PLAYBACK_STOP_FRAME_LEAD_SECONDS = 0.1;

/**
 * True when the element is paused away from the end of the media while a segment playback is
 * in the "playing" phase: something other than the stop paused it (ADR 074). The stop of the
 * store moves the phase to "stopped", or drops the stop point, in the same call that pauses,
 * and each other pause of the store drops the stop point or comes with an error. This is the
 * fact that syncPause reads for a pause from the system. The frame test and the clock test
 * then do nothing, and the `pause` event drops the stop point (syncPause). At the end of the
 * media the browser pauses the element itself, and the element is at its end (isAtMediaEnd):
 * the tests act there as before, and that end is a stop reached. An element that reports
 * `ended` during a seek is not at its end: a scrub from the system pauses it so.
 */
function isPausedFromOutside(element: PlaybackMediaElement): boolean {
  return element.paused === true && !isAtMediaEnd(element);
}

/**
 * True when a frame at `frameMediaTime` leads the position of the element: the position is a
 * finite number, and the frame lies more than PLAYBACK_STOP_FRAME_LEAD_SECONDS after it (ADR
 * 074). Both times are on the timeline of the element.
 */
function leadsPosition(frameMediaTime: number, element: PlaybackMediaElement): boolean {
  const position = element.currentTime;
  return (
    typeof position === "number" &&
    Number.isFinite(position) &&
    frameMediaTime > position + PLAYBACK_STOP_FRAME_LEAD_SECONDS
  );
}

/** What the store has attached: the source, its element, and the calibration anchor. */
export interface SegmentStopAttachment {
  readonly source: PlaybackSource | null;
  readonly element: PlaybackMediaElement | null;
  /** The media time of videoStartPts (ADR 003), or null without a calibration. */
  readonly calibratedMediaTime: number | null;
}

/**
 * The parts of the store that the stop of a segment playback uses.
 *
 * A listener of a write can seek, start another segment playback or replace the element before
 * that write returns. So `get` and `attachment` give the values of the moment of the call, and the
 * stop calls them again after each write whose result it reads (ADR 074).
 */
export interface SegmentStopStore {
  readonly get: () => PlaybackStoreState;
  readonly set: (partial: Partial<PlaybackState>) => void;
  readonly attachment: () => SegmentStopAttachment;
  /** Pauses the attached element and stops the cue. It keeps the stop point. */
  readonly pauseElement: () => void;
  /**
   * The frame step to frame `frameIndex` of the grid, which pauses (seekToFrameIndex). It counts
   * from the presented frame of `state`, or from the position of the element when that is null.
   */
  readonly stepToFrameIndex: (
    frameIndex: number,
    state: PlaybackState,
    source: PlaybackSource,
    element: PlaybackMediaElement,
    fps: Rational,
  ) => FrameStepOutcome;
}

/** The steps of the store that belong to the stop of a segment playback. */
export interface SegmentStop {
  /** Tests a settled frame of a ready calibration against the stop point. */
  readonly applyPlaybackStop: (framePts: Pts, frameMediaTime: number) => void;
  /** Tests the position of the element against the stop point, for each `timeupdate`. */
  readonly applyPlaybackStopBackstop: (
    element: PlaybackMediaElement,
    seekQueued: boolean,
  ) => void;
  /** Ends the segment playback of an element at its end. Returns true when it made the stop. */
  readonly endPlaybackStopAtEnd: (element: PlaybackMediaElement) => boolean;
  /** Runs the steps of a stop, and then writes that the playback reached its stop. */
  readonly stopAtStopPoint: (stop: () => boolean) => void;
  /** Opens the doubt again, at each seek, a detach and a reset. */
  readonly forgetStopConfirmation: () => void;
}

/** Creates the stop of the segment playbacks of one store, with no playback confirmed. */
export function createSegmentStop({
  get,
  set,
  attachment,
  pauseElement,
  stepToFrameIndex,
}: SegmentStopStore): SegmentStop {
  // The stop point of the segment playback whose own frame the store saw since the last seek
  // (PLAYBACK_STOP_FRAME_LEAD_SECONDS, ADR 074). It is keyed by the identity of the stop point
  // object, so a new segment playback starts not confirmed. Each seek clears it.
  let confirmedStop: PlaybackStop | null = null;
  // The one frame in doubt of the stop point that is not confirmed: a frame that led the position
  // (applyPlaybackStop, PLAYBACK_STOP_FRAME_LEAD_SECONDS). It is keyed by the identity of the stop
  // point object, as the confirmation is, so a new segment playback starts with none.
  let frameInDoubt: { readonly stop: PlaybackStop; readonly mediaTime: number } | null =
    null;

  /**
   * Opens the doubt of PLAYBACK_STOP_FRAME_LEAD_SECONDS again: no stop point is confirmed, and
   * no frame is in doubt. Each seek, a detach and a reset call it (ADR 074).
   */
  const forgetStopConfirmation = (): void => {
    confirmedStop = null;
    frameInDoubt = null;
  };

  /**
   * Clears the stop point and seeks to the last frame of the segment: on the frame grid with
   * the frame step to its index, which aims at the middle of the frame and shows its nominal
   * start (seekToFrameIndex, ADR 022), and off the grid with seekToPts of the last tick, which
   * the browser shows as the frame that holds it. Neither requests a cue (ADR 019).
   *
   * On the grid the step counts from the frame on screen, `framePts`, which always lies after
   * the last frame. With no frame named, it counts from the position of the element: with no
   * frame on screen, the frame step starts from the position (stepToFrame).
   *
   * Returns true when the seek back started or waits in the queue, as during the hold after a
   * `seeked` (holdSeeks), or when the frame step found the last frame where it starts and needed
   * no seek. Returns false when no seek back started (ADR 074): the store could not start it, or
   * a listener of the write of the stop point set a new stop point.
   */
  const seekToStopFrame = (
    target: PlaybackStopTarget,
    framePts: Pts | null,
  ): boolean => {
    set({ playbackStop: null });
    // A listener of that write can have started a new segment playback. Its stop point stays,
    // and this seek back does not run (ADR 074).
    if (get().playbackStop !== null) {
      return false;
    }
    const { source, element } = attachment();
    if (!source || !element) {
      return false;
    }
    if (target.kind === "tick") {
      // seekToPts reports a failed seek in the error, and a seek that started clears it.
      get().seekToPts(target.lastTick);
      return get().error !== "seekFailed";
    }
    const state = get();
    return (
      stepToFrameIndex(
        target.lastFrame,
        framePts === null ? { ...state, presentedFrame: null } : state,
        source,
        element,
        target.fps,
      ) !== "none"
    );
  };

  /**
   * Runs `stop`, the steps of a handler that ends a segment playback because of its stop point,
   * and then writes that the playback reached its stop (ADR 074). Each handler that makes such a
   * stop puts all of its steps after its decision in `stop`: the frame test
   * (applyPlaybackStop, the last step of syncPresentedFrame), the clock test
   * (applyPlaybackStopBackstop, the last step of syncBrowserTime), and the end of the media
   * (endPlaybackStopAtEnd, with the rest of syncPause or of syncEnded). A step that returns early
   * from `stop` still comes back here, so no branch of a handler can miss the write, and the
   * write comes after the pause and after the start of the seek back.
   *
   * `stop` returns true when it made the stop: it needed no seek back, or its seek back started.
   * It returns false when its seek back did not start, or when a listener of one of its writes
   * set a new stop point, and nothing is written then. The stop point is gone, and `reached`
   * stays false.
   *
   * The number is read before `stop` runs, while the stop point of that playback is still set.
   * The write happens only while the field still holds that number, not reached: a listener of
   * a write in `stop` can have started a new segment playback, which keeps its own number.
   */
  const stopAtStopPoint = (stop: () => boolean): void => {
    const accepted = get().segmentPlayback;
    const made = stop();
    const current = get().segmentPlayback;
    if (
      !made ||
      accepted === null ||
      current === null ||
      current.id !== accepted.id ||
      current.reached
    ) {
      return;
    }
    set({ segmentPlayback: { id: current.id, reached: true } });
  };

  /**
   * Tests a presented frame against the stop point of a segment playback (ADR 026).
   * syncPresentedFrame calls it for a settled frame of a ready calibration: no seek runs or
   * waits, so the frame comes from the playback and not from a seek that is still running.
   *
   * While the playback runs, the stop is reached at the first frame that is the last frame of
   * the segment, or is predicted to be, or lies past it:
   *
   * - On the frame grid, the ADR 028 index of the frame is the index of the last frame or a
   *   later one. The index is exact, so the rule finds the last frame itself.
   * - Off the grid, the frame starts at or after the last tick before the Out, or the Out lies
   *   less than one and a half nominal intervals after it (isPredictedLastFrame). Without a
   *   nominal rate, only the first test applies.
   *
   * The store then pauses. When the frame is the last frame, or off the grid any frame before
   * the Out (isRestFrame), the pause is the whole stop, and the phase becomes "stopped", with the
   * frame and the end of the seek-back window (stopWindowEndSeconds). No seek lands on the frame
   * on screen. When the frame lies past the last frame, because a callback came late or was
   * skipped, the store seeks back from it (seekToStopFrame).
   *
   * In the "stopped" phase the element is paused. A frame of the stop keeps it (keepsStop). A
   * frame in the seek-back window (isInStopWindow) gets one seek back. Any other frame comes from
   * a seek that the store did not make, and the stop point goes with no seek.
   *
   * In the "playing" phase, while the playback is not confirmed after a seek, the first frame
   * that leads the position at `frameMediaTime` is in doubt and does nothing, also when it meets
   * the stop (ADR 074). A frame that does not lead the position, or a second frame with another
   * media time, confirms the playback. A confirmed playback tests each frame with no test of the
   * position (PLAYBACK_STOP_FRAME_LEAD_SECONDS).
   */
  const applyPlaybackStop = (framePts: Pts, frameMediaTime: number): void => {
    const stop = get().playbackStop;
    const { source, element } = attachment();
    if (stop === null || !source || !element) {
      return;
    }
    const target = playbackStopTarget(source, stop.inPts, stop.outPts);
    if (target === null || !isPtsString(framePts)) {
      set({ playbackStop: null });
      return;
    }

    if (stop.phase === "stopped") {
      // An element that plays again was started from outside the store, and its `play` event
      // can run after this frame callback. The stop is over, as syncPlay would decide, and a
      // seek back would pause the playback that the user started.
      if (get().isPlaying || element.paused === false) {
        set({ playbackStop: null });
        return;
      }
      if (keepsStop(source, target, stop, framePts)) {
        return;
      }
      if (isInStopWindow(source, target, stop, framePts)) {
        seekToStopFrame(target, framePts);
      } else {
        set({ playbackStop: null });
      }
      return;
    }

    // The rest of the last step must still sound in an audio source, so its player tells when the
    // position is at the Out (syncStopReached, ADR 109).
    if (source.audioOnly === true) {
      return;
    }

    // Something else paused the element away from the end of the media. That is no stop, and
    // its `pause` event drops the stop point (syncPause, ADR 074).
    if (isPausedFromOutside(element)) {
      return;
    }

    const reached = reachesStop(source, target, framePts);
    if (confirmedStop !== stop) {
      // The playback is not confirmed after a seek (ADR 074). The first frame that leads the
      // position can come from before the seek to the In: it is in doubt, and it does nothing.
      // The same frame reported again stays in doubt. A frame that does not lead the position
      // confirms the playback, and so does a second frame with another media time: at most one
      // callback of a frame from before the seek comes after the seek ended.
      const doubt =
        frameInDoubt !== null && frameInDoubt.stop === stop ? frameInDoubt : null;
      if (
        leadsPosition(frameMediaTime, element) &&
        (doubt === null || doubt.mediaTime === frameMediaTime)
      ) {
        frameInDoubt = { stop, mediaTime: frameMediaTime };
        return;
      }
      confirmedStop = stop;
      frameInDoubt = null;
    }
    if (!reached) {
      return;
    }
    // The playback reached its stop: stopAtStopPoint writes that after these steps (ADR 074).
    stopAtStopPoint(() => {
      pauseElement();
      // A listener of the write of the pause can have replaced the stop point, as with a new
      // segment playback. That stop point is not the one of this handler, which stops here.
      if (get().playbackStop !== stop) {
        return false;
      }
      if (!isRestFrame(source, target, framePts)) {
        return seekToStopFrame(target, framePts);
      }
      // The phase changes in the call that pauses, before the `pause` event of this pause runs,
      // so that event does not read as a pause from the system (syncPause). The position is
      // read after the pause, where the element stopped.
      set({
        playbackStop: {
          phase: "stopped",
          inPts: stop.inPts,
          outPts: stop.outPts,
          restPts: framePts,
          windowEndSeconds: stopWindowEndSeconds(
            source,
            target,
            stop.outPts,
            element.currentTime,
            attachment().calibratedMediaTime,
          ),
        },
      });
      return true;
    });
  };

  /**
   * The backstop of a segment playback on the approximate clock (ADR 026). syncBrowserTime
   * calls it for each `timeupdate`.
   *
   * The stop reads frame callbacks, and a window that is hidden or minimized presents no
   * frames, so the playback would run past the Out. While the phase is "playing" and no seek
   * runs or waits, a position that lies playbackStopWindowSeconds or more past the Out
   * (isPastStopWindow) pauses the element and seeks to the last frame, counted from the
   * position (seekToStopFrame). When the last frame of the segment is the last frame of the
   * video (endsWithVideo), the picture keeps that frame, and the pause is the whole stop.
   *
   * On a visible window the frame callbacks stop the playback first: the distance keeps two or
   * more of them between the Out and the backstop. While the decoder keeps up, the picture
   * follows the element clock, so a backstop that still fires there seeks to another frame than
   * the one on screen. A decoder that lags can leave the last frame on screen, and the seek of
   * the backstop can then land on it.
   *
   * `seekQueued` is true while a seek waits in the queue of the store (ADR 022).
   */
  const applyPlaybackStopBackstop = (
    element: PlaybackMediaElement,
    seekQueued: boolean,
  ): void => {
    const stop = get().playbackStop;
    const { source, calibratedMediaTime } = attachment();
    // An element that something else paused away from the end of the media is no stop, and its
    // `pause` event drops the stop point (isPausedFromOutside, ADR 074). The `timeupdate` of an
    // element at its end comes before its `pause` and `ended`, and it acts as before.
    if (
      stop === null ||
      stop.phase !== "playing" ||
      !source ||
      element.seeking === true ||
      seekQueued ||
      isPausedFromOutside(element)
    ) {
      return;
    }
    const target = playbackStopTarget(source, stop.inPts, stop.outPts);
    if (
      target === null ||
      !isPastStopWindow(source, target, stop, element.currentTime, calibratedMediaTime)
    ) {
      return;
    }
    // The playback reached its stop: stopAtStopPoint writes that after these steps (ADR 074).
    stopAtStopPoint(() => {
      pauseElement();
      // A listener of the write of the pause can have replaced the stop point, as with a new
      // segment playback. That stop point is not the one of this handler, which stops here.
      if (get().playbackStop !== stop) {
        return false;
      }
      if (endsWithVideo(source, target)) {
        set({ playbackStop: null });
        return true;
      }
      return seekToStopFrame(target, null);
    });
  };

  /**
   * Ends a segment playback when the element reaches the end of the media before the stop
   * (ADR 026). The element sends `pause` and then `ended`, and the first of the two calls this.
   * Both callers call it only while the element is at its end (isAtMediaEnd), so a late `ended`
   * event of an earlier end does not end a segment playback that started after it, and neither
   * does a pause during a seek whose target is the end.
   *
   * The stop point goes. The store seeks back to the last frame only when the playback passed
   * the Out with no frame callback. It does not seek in two cases:
   *
   * - The last frame of the segment is the last frame of the video (endsWithVideo). The element
   *   ends with the audio, which can last longer than the video, and the picture keeps the last
   *   frame of the video. This is the case of an Out at the end of the extent (ADR 026), and of
   *   an extent that ends after the last frame, where the last frame of the grid does not exist.
   * - The Out lies at or after the position where the element ended. This test applies whenever
   *   the first one does not, also when the probe gives no extent in ticks.
   *
   * Each end of it is a stop reached (ADR 074). Each caller runs it, with the rest of its
   * handler, in stopAtStopPoint, so the write of "reached" is the last step of that handler.
   * It returns true when it made the stop: it needed no seek back, or its seek back started. It
   * returns false when it found no stop point in the "playing" phase, when a listener of its
   * write set a new stop point, or when its seek back did not start.
   */
  const endPlaybackStopAtEnd = (element: PlaybackMediaElement): boolean => {
    const stop = get().playbackStop;
    if (stop === null || stop.phase !== "playing") {
      return false;
    }
    set({ playbackStop: null });
    // A listener of that write can have started a new segment playback. Its stop point stays,
    // and this handler stops here (ADR 074).
    if (get().playbackStop !== null) {
      return false;
    }
    const { source, calibratedMediaTime } = attachment();
    if (!source || calibratedMediaTime === null) {
      return true;
    }
    const target = playbackStopTarget(source, stop.inPts, stop.outPts);
    const startPts = source.videoStartPts;
    const position = element.currentTime;
    if (
      target === null ||
      startPts === null ||
      endsWithVideo(source, target) ||
      typeof position !== "number" ||
      !Number.isFinite(position)
    ) {
      return true;
    }
    const outTime = ptsToMediaTime(
      stop.outPts,
      startPts,
      calibratedMediaTime,
      source.videoTimeBase,
    );
    if (outTime === null || outTime >= position - NOMINAL_STEP_EDGE_TOLERANCE_SECONDS) {
      return true;
    }
    return seekToStopFrame(target, null);
  };

  return {
    applyPlaybackStop,
    applyPlaybackStopBackstop,
    endPlaybackStopAtEnd,
    stopAtStopPoint,
    forgetStopConfirmation,
  };
}
