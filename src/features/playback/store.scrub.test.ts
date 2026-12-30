import {
  afterEach,
  beforeEach,
  describe,
  expect,
  it,
  vi,
  type MockInstance,
} from "vitest";
import { getSourceRevisionKey } from "@/features/media";
import { canMarkIn } from "@/features/timeline";
import * as timeLib from "@/lib/time";
import type { Pts } from "@/types/project";
import { scrubAudioController } from "./scrubAudio";
import { createPlaybackStore, type PlaybackStore } from "./store";
import { aimed } from "./seekTestSupport";
import {
  createFakeVideo,
  fireSeeked,
  identityA,
  identityB,
  sourceA,
} from "./storeTestSupport";
import type { PlaybackSource } from "./types";

describe("Playback Store & PTS Presentation Engine", () => {
  describe("Scrub Audio Controller Integration (ADR 019)", () => {
    let requestSpy: MockInstance<typeof scrubAudioController.request>;
    let stopSpy: MockInstance<typeof scrubAudioController.stop>;

    beforeEach(() => {
      requestSpy = vi.spyOn(scrubAudioController, "request");
      stopSpy = vi.spyOn(scrubAudioController, "stop");
    });

    afterEach(() => {
      requestSpy.mockRestore();
      stopSpy.mockRestore();
    });

    it("calls request with the same target seconds assigned to the element and direction 1 on forward seekNominal", () => {
      const store = createPlaybackStore();
      const video = createFakeVideo({ initialCurrentTime: 2.0 });

      store.getState().attach(sourceA, video);
      store.getState().syncReady(identityA, video);
      // A source that never calibrates steps on the approximate clock (ADR 021).
      store.getState().syncPresentationUnavailable(identityA, video);

      // sourceA has fps25 ({ n: 25, d: 1 }), so 1 frame = 1/25 = 0.04s.
      // Target time = 2.0 + 0.04 = 2.04s.
      store.getState().seekNominal(1);

      expect(video.currentTime).toBe(2.04);
      expect(requestSpy).toHaveBeenCalledTimes(1);
      expect(requestSpy).toHaveBeenCalledWith(2.04, 1);
    });

    it("calls request with the same target seconds assigned to the element and direction -1 on backward seekNominal", () => {
      const store = createPlaybackStore();
      const video = createFakeVideo();

      store.getState().attach(sourceA, video);
      store.getState().syncReady(identityA, video);
      // A source that never calibrates steps on the approximate clock (ADR 021).
      store.getState().syncPresentationUnavailable(identityA, video);
      // The element moves on after metadata loaded, so the timeline origin stays 0.
      video.currentTime = 2.0;
      video.seeking = false;

      // sourceA has fps25 ({ n: 25, d: 1 }), so -1 frame = -0.04s.
      // Target time = 2.0 - 0.04 = 1.96s.
      store.getState().seekNominal(-1);

      expect(video.currentTime).toBe(1.96);
      expect(requestSpy).toHaveBeenCalledTimes(1);
      expect(requestSpy).toHaveBeenCalledWith(1.96, -1);
    });

    it("calls request with 0 and direction -1 when stepping backward clamps to 0", () => {
      const store = createPlaybackStore();
      const video = createFakeVideo();

      store.getState().attach(sourceA, video);
      store.getState().syncReady(identityA, video);
      // A source that never calibrates steps on the approximate clock (ADR 021).
      store.getState().syncPresentationUnavailable(identityA, video);
      // The element moves on after metadata loaded, so the timeline origin stays 0.
      video.currentTime = 0.01;
      video.seeking = false;

      // sourceA has fps25 (0.04s per frame). Stepping backward from 0.01 clamps to 0.
      store.getState().seekNominal(-1);

      expect(video.currentTime).toBe(0);
      expect(requestSpy).toHaveBeenCalledTimes(1);
      expect(requestSpy).toHaveBeenCalledWith(0, -1);
    });

    it("calls request with approximateDurationSeconds and direction 1 when stepping forward clamps to upper bound", () => {
      const store = createPlaybackStore();
      const video = createFakeVideo();

      store.getState().attach(sourceA, video);
      store.getState().syncReady(identityA, video);
      // A source that never calibrates steps on the approximate clock (ADR 021).
      store.getState().syncPresentationUnavailable(identityA, video);
      // The element moves on after metadata loaded, so the timeline origin stays 0.
      video.currentTime = 9.99;
      video.seeking = false;

      // sourceA has approximateDurationSeconds 10.0 and fps25 (0.04s per frame).
      // Stepping forward from 9.99 clamps to 10.0.
      store.getState().seekNominal(1);

      expect(video.currentTime).toBe(sourceA.approximateDurationSeconds);
      expect(requestSpy).toHaveBeenCalledTimes(1);
      expect(requestSpy).toHaveBeenCalledWith(sourceA.approximateDurationSeconds, 1);
    });

    it("does not call request when the currentTime assignment throws", () => {
      const store = createPlaybackStore();
      const video = createFakeVideo({
        initialCurrentTime: 2.0,
        throwOnCurrentTimeSet: true,
      });

      store.getState().attach(sourceA, video);
      store.getState().syncReady(identityA, video);
      // A source that never calibrates steps on the approximate clock (ADR 021).
      store.getState().syncPresentationUnavailable(identityA, video);

      store.getState().seekNominal(1);

      expect(requestSpy).not.toHaveBeenCalled();
      expect(store.getState().error).toBe("seekFailed");
    });

    it("does not call request when seekNominal returns early with no usable frame rate or unready state", () => {
      const store = createPlaybackStore();
      const video = createFakeVideo({ initialCurrentTime: 2.0 });

      // 1. Source without usable frame rates
      const noFpsSource: PlaybackSource = {
        ...sourceA,
        avgFrameRate: null,
        rFrameRate: null,
      };
      const noFpsIdentity = getSourceRevisionKey(noFpsSource);
      store.getState().attach(noFpsSource, video);
      store.getState().syncReady(noFpsIdentity, video);

      store.getState().seekNominal(1);
      expect(requestSpy).not.toHaveBeenCalled();

      // 2. Not ready
      const storeUnready = createPlaybackStore();
      const videoUnready = createFakeVideo({ initialCurrentTime: 2.0 });
      storeUnready.getState().attach(sourceA, videoUnready);
      storeUnready.getState().seekNominal(1);
      expect(requestSpy).not.toHaveBeenCalled();

      // 3. No media attached
      const storeEmpty = createPlaybackStore();
      storeEmpty.getState().seekNominal(1);
      expect(requestSpy).not.toHaveBeenCalled();

      // 4. Invalid delta frames
      store.getState().attach(sourceA, video);
      store.getState().syncReady(identityA, video);
      store.getState().seekNominal(0);
      store.getState().seekNominal(1.5);
      store.getState().seekNominal(Number.NaN);
      expect(requestSpy).not.toHaveBeenCalled();
    });

    it("calls stop on play, pause, seekToPts, seekApproximate, detach and reset", () => {
      const store = createPlaybackStore();
      const video = createFakeVideo();

      store.getState().attach(sourceA, video);
      store.getState().syncReady(identityA, video);
      store.getState().syncPresentedFrame(identityA, 0.0, 1, video);
      expect(store.getState().calibrationStatus).toBe("ready");

      // 1. play calls stop before targetElement.play
      stopSpy.mockClear();
      video.play.mockClear();
      store.getState().play();
      expect(stopSpy).toHaveBeenCalledTimes(1);
      expect(stopSpy.mock.invocationCallOrder[0]).toBeLessThan(
        video.play.mock.invocationCallOrder[0],
      );

      // 2. pause calls stop
      stopSpy.mockClear();
      store.getState().pause();
      expect(stopSpy).toHaveBeenCalledTimes(1);

      // 3. seekToPts calls stop
      stopSpy.mockClear();
      store.getState().seekToPts("25" as Pts);
      expect(stopSpy).toHaveBeenCalledTimes(1);

      // 4. seekApproximate calls stop
      stopSpy.mockClear();
      store.getState().seekApproximate(3.5);
      expect(stopSpy).toHaveBeenCalledTimes(1);

      // Guarded detach: non-matching revision key or different element leaves stopSpy uncalled
      const otherVideo = createFakeVideo();
      stopSpy.mockClear();
      store.getState().detach(identityB, video);
      expect(stopSpy).not.toHaveBeenCalled();

      stopSpy.mockClear();
      store.getState().detach(identityA, otherVideo);
      expect(stopSpy).not.toHaveBeenCalled();

      // 5. detach calls stop
      stopSpy.mockClear();
      store.getState().detach(identityA, video);
      expect(stopSpy).toHaveBeenCalledTimes(1);

      // 6. reset calls stop
      store.getState().attach(sourceA, video);
      stopSpy.mockClear();
      store.getState().reset();
      expect(stopSpy).toHaveBeenCalledTimes(1);
    });

    it("calls stop on seekToPts and seekApproximate even on early-return failure paths", () => {
      const store = createPlaybackStore();

      // Uncalibrated / unattached store: seekToPts returns early with seekFailed
      stopSpy.mockClear();
      store.getState().seekToPts("0" as Pts);
      expect(stopSpy).toHaveBeenCalledTimes(1);

      // seekApproximate with invalid seconds returns early
      stopSpy.mockClear();
      store.getState().seekApproximate(-1);
      expect(stopSpy).toHaveBeenCalledTimes(1);
    });

    it("does not call stop during seekNominal", () => {
      const store = createPlaybackStore();
      const video = createFakeVideo({ initialCurrentTime: 2.0 });

      store.getState().attach(sourceA, video);
      store.getState().syncReady(identityA, video);

      stopSpy.mockClear();
      store.getState().seekNominal(1);
      expect(stopSpy).not.toHaveBeenCalled();

      store.getState().seekNominal(-1);
      expect(stopSpy).not.toHaveBeenCalled();
    });

    // A held backward step plays no cue: audio does not play backwards, so each request would
    // replay a forward snippet over the frame just left (ADR 019).
    describe("held steps", () => {
      /** Attaches sourceA on the approximate clock at `position`, with no seek running. */
      function attachAt(
        store: PlaybackStore,
        video: ReturnType<typeof createFakeVideo>,
        position: number,
      ): void {
        store.getState().attach(sourceA, video);
        store.getState().syncReady(identityA, video);
        // A source that never calibrates steps on the approximate clock (ADR 021).
        store.getState().syncPresentationUnavailable(identityA, video);
        // The element moves on after metadata loaded, so the timeline origin stays 0.
        video.currentTime = position;
        video.seeking = false;
        requestSpy.mockClear();
        stopSpy.mockClear();
      }

      it("a held backward step stops the cue and requests none, after a first step that requests -1", () => {
        const store = createPlaybackStore();
        const video = createFakeVideo();
        attachAt(store, video, 2.0);

        // The first step of a hold is a single step, and it keeps its cue.
        store.getState().seekNominal(-1);
        expect(video.currentTime).toBe(1.96);
        expect(requestSpy).toHaveBeenCalledExactlyOnceWith(1.96, -1);
        expect(stopSpy).not.toHaveBeenCalled();

        // Each repeat still steps, and it stops the cue instead of a request.
        fireSeeked(store, identityA, video);
        store.getState().seekNominal(-1, { held: true });
        expect(video.currentTime).toBeCloseTo(1.92, 9);
        expect(requestSpy).toHaveBeenCalledTimes(1);
        expect(stopSpy).toHaveBeenCalledTimes(1);

        // A held ten-frame step follows the same rule (ADR 026).
        fireSeeked(store, identityA, video);
        store.getState().seekNominal(-10, { held: true });
        expect(video.currentTime).toBeCloseTo(1.52, 9);
        expect(requestSpy).toHaveBeenCalledTimes(1);
        expect(stopSpy).toHaveBeenCalledTimes(2);

        // `held: false` is a single step.
        fireSeeked(store, identityA, video);
        store.getState().seekNominal(-1, { held: false });
        expect(requestSpy).toHaveBeenCalledTimes(2);
        expect(requestSpy).toHaveBeenLastCalledWith(video.currentTime, -1);
        expect(stopSpy).toHaveBeenCalledTimes(2);
      });

      it("a held forward step requests the cue with direction 1, as a single step does", () => {
        const store = createPlaybackStore();
        const video = createFakeVideo();
        attachAt(store, video, 2.0);

        store.getState().seekNominal(1);
        fireSeeked(store, identityA, video);
        store.getState().seekNominal(1, { held: true });
        fireSeeked(store, identityA, video);
        store.getState().seekNominal(10, { held: true });

        expect(requestSpy.mock.calls).toHaveLength(3);
        expect(requestSpy.mock.calls[0]).toEqual([2.04, 1]);
        expect(requestSpy.mock.calls[1][0]).toBeCloseTo(2.08, 9);
        expect(requestSpy.mock.calls[1][1]).toBe(1);
        expect(requestSpy.mock.calls[2][0]).toBeCloseTo(2.48, 9);
        expect(requestSpy.mock.calls[2][1]).toBe(1);
        expect(stopSpy).not.toHaveBeenCalled();
      });

      it("a held backward step at the first frame stops the cue and seeks nothing; a single one there leaves the cue", () => {
        const store = createPlaybackStore();
        const video = createFakeVideo();
        store.getState().attach(sourceA, video);
        video.readyState = 1;
        store.getState().syncReady(identityA, video);
        store.getState().syncPresentedFrame(identityA, 0.0, 1, video);
        expect(store.getState().calibrationStatus).toBe("ready");
        const presented = store.getState().presentedFrame;
        stopSpy.mockClear();

        // A single step at the edge does nothing, as before.
        store.getState().seekNominal(-1);
        expect(stopSpy).not.toHaveBeenCalled();

        // A held step at the edge stops the cue of the step that reached the first frame.
        store.getState().seekNominal(-1, { held: true });
        expect(stopSpy).toHaveBeenCalledTimes(1);
        expect(requestSpy).not.toHaveBeenCalled();
        expect(video.currentTimeSets).toBe(0);
        expect(store.getState().presentedFrame).toBe(presented);
        expect(store.getState().seekTargetSeconds).toBeNull();

        // A held forward step at the last frame changes nothing for the cue.
        store.getState().seekToPts("250" as Pts);
        fireSeeked(store, identityA, video);
        store.getState().syncPresentedFrame(identityA, 9.96, 2, video);
        expect(store.getState().presentedFrame?.inferredSourcePts).toBe("249");
        const sets = video.currentTimeSets;
        stopSpy.mockClear();
        store.getState().seekNominal(1, { held: true });
        expect(video.currentTimeSets).toBe(sets);
        expect(stopSpy).not.toHaveBeenCalled();
        expect(requestSpy).not.toHaveBeenCalled();
      });

      it("a held backward step at the first frame during playback pauses once, and the pause stops the cue", () => {
        const store = createPlaybackStore();
        const video = createFakeVideo();
        store.getState().attach(sourceA, video);
        video.readyState = 1;
        store.getState().syncReady(identityA, video);
        store.getState().syncPresentedFrame(identityA, 0.0, 1, video);
        store.getState().play();
        expect(store.getState().isPlaying).toBe(true);
        stopSpy.mockClear();

        store.getState().seekNominal(-1, { held: true });
        expect(store.getState().isPlaying).toBe(false);
        expect(stopSpy).toHaveBeenCalledTimes(1);
        expect(requestSpy).not.toHaveBeenCalled();
        expect(video.currentTimeSets).toBe(0);
      });
    });
  });

  describe("ADR 022: Playhead Scrub Display Target and Coalesced Seeks", () => {
    it("assigns currentTime and sets seekTargetSeconds on a non-seeking element (precise path)", () => {
      const store = createPlaybackStore();
      const video = createFakeVideo();
      store.getState().attach(sourceA, video);
      video.readyState = 1;
      store.getState().syncReady(identityA, video);
      store.getState().syncPresentedFrame(identityA, 0.0, 1, video);
      expect(store.getState().calibrationStatus).toBe("ready");

      store.getState().seekToPts("50" as Pts); // 50 / 25 = 2.0s
      expect(video.currentTime).toBe(aimed(2.0));
      expect(store.getState().seekTargetSeconds).toBe(2.0);
      expect(video.seeking).toBe(true);
    });

    it("assigns currentTime and sets seekTargetSeconds on a non-seeking element on ruler axis with origin (approximate path)", () => {
      const store = createPlaybackStore();
      const video = createFakeVideo({ duration: 65 });
      store.getState().attach(sourceA, video);
      video.readyState = 1;
      video.currentTime = 5;
      video.seeking = false;
      store.getState().syncReady(identityA, video);
      store.getState().syncBrowserDuration(identityA, video);
      store.getState().syncPresentationUnavailable(identityA, video);

      // Seek 10s on ruler axis
      store.getState().seekApproximate(10);
      // Browser element moves by 10 + 5 = 15
      expect(video.currentTime).toBe(15);
      // seekTargetSeconds is on the ruler axis: 15 - 5 = 10
      expect(store.getState().seekTargetSeconds).toBe(10);
    });

    it("does not assign currentTime while element.seeking is true but sets the target, and replaces queue on subsequent seek", () => {
      const store = createPlaybackStore();
      const video = createFakeVideo({ initialCurrentTime: 1.0 });
      store.getState().attach(sourceA, video);
      video.readyState = 1;
      store.getState().syncReady(identityA, video);
      store.getState().syncPresentedFrame(identityA, 1.0, 1, video);

      // Seek is already in flight on the element
      video.seeking = true;

      // First seek request: target 75 (3.0s)
      store.getState().seekToPts("75" as Pts);
      expect(video.currentTime).toBe(1.0); // Not assigned!
      expect(store.getState().seekTargetSeconds).toBe(3.0);

      // Second seek request: target 100 (4.0s) - replaces queue (latest wins)
      store.getState().seekToPts("100" as Pts);
      expect(video.currentTime).toBe(1.0); // Still not assigned!
      expect(store.getState().seekTargetSeconds).toBe(4.0);
    });

    it("syncSeeked applies the queued seek and keeps the target", () => {
      const store = createPlaybackStore();
      const video = createFakeVideo();
      store.getState().attach(sourceA, video);
      video.readyState = 1;
      store.getState().syncReady(identityA, video);
      store.getState().syncPresentedFrame(identityA, 0.0, 1, video);

      video.seeking = true;
      store.getState().seekToPts("75" as Pts);
      store.getState().seekToPts("100" as Pts); // target 4.0s
      expect(video.currentTime).toBe(0.0);

      // Video finishes the previous seek
      fireSeeked(store, identityA, video);

      // Queued seek (4.0s) is now applied to currentTime, and target is preserved
      expect(video.currentTime).toBe(aimed(4.0));
      expect(store.getState().seekTargetSeconds).toBe(4.0);
      expect(video.seeking).toBe(true);
    });

    it("in the ready state, an RVFC callback while seeking or while a seek is queued keeps the target; one after the seek settled clears it", () => {
      const store = createPlaybackStore();
      const video = createFakeVideo({ initialCurrentTime: 0.0 });
      store.getState().attach(sourceA, video);
      video.readyState = 1;
      store.getState().syncReady(identityA, video);
      store.getState().syncPresentedFrame(identityA, 0.0, 1, video);
      expect(store.getState().calibrationStatus).toBe("ready");

      // Seek while element is seeking
      video.seeking = true;
      store.getState().seekToPts("50" as Pts); // 2.0s
      expect(store.getState().seekTargetSeconds).toBe(2.0);

      // RVFC arrives while seeking = true -> target is kept
      store.getState().syncPresentedFrame(identityA, 0.5, 2, video);
      expect(store.getState().seekTargetSeconds).toBe(2.0);

      // Next seek arrives, still seeking
      store.getState().seekToPts("75" as Pts); // 3.0s
      expect(store.getState().seekTargetSeconds).toBe(3.0);

      // Seeked event fires and dispatches queued seek
      fireSeeked(store, identityA, video);
      expect(video.currentTime).toBe(aimed(3.0));
      expect(video.seeking).toBe(true);

      // RVFC arrives while new seek is in flight -> target kept
      store.getState().syncPresentedFrame(identityA, 2.0, 3, video);
      expect(store.getState().seekTargetSeconds).toBe(3.0);

      // Seek settles
      fireSeeked(store, identityA, video);
      expect(store.getState().seekTargetSeconds).toBe(3.0);

      // RVFC callback after seek settled clears seekTargetSeconds
      store.getState().syncPresentedFrame(identityA, 3.0, 4, video);
      expect(store.getState().seekTargetSeconds).toBeNull();
    });

    it("when not ready, syncSeeked with no queue clears the target", () => {
      const store = createPlaybackStore();
      const video = createFakeVideo({ duration: 60 });
      store.getState().attach(sourceA, video);
      video.readyState = 1;
      store.getState().syncReady(identityA, video);
      // Mark calibration unavailable
      store.getState().syncPresentationUnavailable(identityA, video);
      expect(store.getState().calibrationStatus).toBe("unavailable");

      store.getState().seekApproximate(5.0);
      expect(store.getState().seekTargetSeconds).toBe(5.0);

      // syncSeeked with no queued seek clears target when not ready
      fireSeeked(store, identityA, video);
      expect(store.getState().seekTargetSeconds).toBeNull();
    });

    it("play() applies a queued seek before play", () => {
      const store = createPlaybackStore();
      const video = createFakeVideo();
      store.getState().attach(sourceA, video);
      video.readyState = 1;
      store.getState().syncReady(identityA, video);
      store.getState().syncPresentationUnavailable(identityA, video);

      video.seeking = true;
      store.getState().seekApproximate(4.0);
      expect(video.currentTime).toBe(0.0);
      expect(store.getState().seekTargetSeconds).toBe(4.0);

      // play() should apply the queued seek before calling play()
      store.getState().play();
      expect(video.currentTime).toBe(4.0);
      expect(video.playCalls).toBe(1);
      // Target remains set for display until presentation settles
      expect(store.getState().seekTargetSeconds).toBe(4.0);
    });

    it("detach, reset and a failed seek clear the target and the queue", () => {
      const store = createPlaybackStore();
      const video = createFakeVideo({ initialCurrentTime: 1.0 });
      store.getState().attach(sourceA, video);
      video.readyState = 1;
      store.getState().syncReady(identityA, video);
      store.getState().syncPresentedFrame(identityA, 1.0, 1, video);

      // 1. detach clears target and queue
      video.seeking = true;
      store.getState().seekToPts("50" as Pts);
      expect(store.getState().seekTargetSeconds).toBe(2.0);
      store.getState().detach(identityA, video);
      expect(store.getState().seekTargetSeconds).toBeNull();

      // 2. reset clears target and queue
      store.getState().attach(sourceA, video);
      store.getState().syncReady(identityA, video);
      store.getState().syncPresentationUnavailable(identityA, video);
      video.seeking = true;
      store.getState().seekApproximate(5.0);
      expect(store.getState().seekTargetSeconds).toBe(5.0);
      store.getState().reset();
      expect(store.getState().seekTargetSeconds).toBeNull();

      // 3. failed seek clears target and queue
      const throwingVideo = createFakeVideo({ throwOnCurrentTimeSet: true });
      store.getState().attach(sourceA, throwingVideo);
      throwingVideo.readyState = 1;
      store.getState().syncReady(identityA, throwingVideo);
      store.getState().syncPresentationUnavailable(identityA, throwingVideo);
      store.getState().seekApproximate(3.0);
      expect(store.getState().error).toBe("seekFailed");
      expect(store.getState().seekTargetSeconds).toBeNull();
    });

    it("seekNominal builds on the queued target, not on currentTime", () => {
      const store = createPlaybackStore();
      const video = createFakeVideo();
      store.getState().attach(sourceA, video); // 25 fps, 1 frame = 0.04s
      video.readyState = 1;
      store.getState().syncReady(identityA, video);
      store.getState().syncPresentationUnavailable(identityA, video);
      video.currentTime = 1.0;
      video.seeking = false;

      video.seeking = true;
      // First step: 1 frame forward from currentTime 1.0 -> target 1.04s
      store.getState().seekNominal(1);
      expect(video.currentTime).toBe(1.0); // Not assigned because seeking === true
      expect(store.getState().seekTargetSeconds).toBeCloseTo(1.04, 5);

      // Second step: 1 frame forward from queued target 1.04 -> target 1.08s
      store.getState().seekNominal(1);
      expect(video.currentTime).toBe(1.0);
      expect(store.getState().seekTargetSeconds).toBeCloseTo(1.08, 5);

      // Seeked event applies the latest target
      fireSeeked(store, identityA, video);
      expect(video.currentTime).toBeCloseTo(1.08, 5);
      expect(store.getState().seekTargetSeconds).toBeCloseTo(1.08, 5);
    });

    it("presentedFrame stays null after a seek (ADR 003) and the edit predicates are unaffected", () => {
      const store = createPlaybackStore();
      const video = createFakeVideo({ initialCurrentTime: 0.0 });
      store.getState().attach(sourceA, video);
      video.readyState = 1;
      store.getState().syncReady(identityA, video);
      store.getState().syncPresentedFrame(identityA, 0.0, 1, video);

      expect(store.getState().calibrationStatus).toBe("ready");
      expect(store.getState().presentedFrame).not.toBeNull();
      // With presentedFrame present, canMarkIn is true
      expect(canMarkIn("ready", store.getState().presentedFrame, true)).toBe(true);

      // Seek to PTS 50 (2.0s)
      store.getState().seekToPts("50" as Pts);
      expect(store.getState().seekTargetSeconds).toBe(2.0);

      // presentedFrame stays null after a seek until RVFC fires (ADR 003)
      expect(store.getState().presentedFrame).toBeNull();

      // Edit predicates read presentedFrame only and remain disabled during pending seek
      expect(canMarkIn("ready", store.getState().presentedFrame, true)).toBe(false);

      // Seek settles
      fireSeeked(store, identityA, video);

      // Once RVFC presents the new frame, presentedFrame is restored and edit predicates become active
      store.getState().syncPresentedFrame(identityA, 2.0, 2, video);
      expect(store.getState().seekTargetSeconds).toBeNull();
      expect(store.getState().presentedFrame?.inferredSourcePts).toBe("50");
      expect(canMarkIn("ready", store.getState().presentedFrame, true)).toBe(true);
    });

    it("a stale seeked that arrives while a newer seek is running does not assign currentTime and keeps the queue and the target", () => {
      const store = createPlaybackStore();
      const video = createFakeVideo();
      store.getState().attach(sourceA, video);
      video.readyState = 1;
      store.getState().syncReady(identityA, video);
      store.getState().syncPresentedFrame(identityA, 0.0, 1, video);

      // First seek is dispatched
      store.getState().seekToPts("25" as Pts); // 1.0s
      expect(video.currentTime).toBe(aimed(1.0));
      expect(video.seeking).toBe(true);

      // Newer seek is requested while element is seeking -> queued
      store.getState().seekToPts("75" as Pts); // 3.0s
      expect(video.currentTime).toBe(aimed(1.0));
      expect(store.getState().seekTargetSeconds).toBe(3.0);

      // A stale seeked task arrives while the element is still actively seeking (seeking === true)
      store.getState().syncSeeked(identityA, video);
      expect(video.currentTime).toBe(aimed(1.0));
      expect(store.getState().seekTargetSeconds).toBe(3.0);

      // When the running seek actually completes, fireSeeked dispatches the queued seek
      fireSeeked(store, identityA, video);
      expect(video.currentTime).toBe(aimed(3.0));
      expect(store.getState().seekTargetSeconds).toBe(3.0);
    });

    it("syncUnready clears the target and the queue", () => {
      const store = createPlaybackStore();
      const video = createFakeVideo();
      store.getState().attach(sourceA, video);
      video.readyState = 1;
      store.getState().syncReady(identityA, video);

      video.seeking = true;
      store.getState().seekApproximate(5.0);
      expect(store.getState().seekTargetSeconds).toBe(5.0);

      store.getState().syncUnready(identityA, video);
      expect(store.getState().isReady).toBe(false);
      expect(store.getState().seekTargetSeconds).toBeNull();

      // Later seeked event finds the queue empty
      fireSeeked(store, identityA, video);
      expect(video.currentTime).toBe(0.0);
    });

    it("attach of a new element clears the target and the queue", () => {
      const store = createPlaybackStore();
      const video1 = createFakeVideo();
      store.getState().attach(sourceA, video1);
      video1.readyState = 1;
      store.getState().syncReady(identityA, video1);

      video1.seeking = true;
      store.getState().seekApproximate(6.0);
      expect(store.getState().seekTargetSeconds).toBe(6.0);

      const video2 = createFakeVideo();
      store.getState().attach(sourceA, video2);
      expect(store.getState().seekTargetSeconds).toBeNull();

      video2.readyState = 1;
      store.getState().syncReady(identityA, video2);
      fireSeeked(store, identityA, video2);
      expect(video2.currentTime).toBe(0.0);
    });

    it("syncSeeked ignores a foreign element and a stale sourceRevisionKey", () => {
      const store = createPlaybackStore();
      const video = createFakeVideo();
      store.getState().attach(sourceA, video);
      video.readyState = 1;
      store.getState().syncReady(identityA, video);
      store.getState().syncPresentationUnavailable(identityA, video);

      video.seeking = true;
      store.getState().seekApproximate(8.0);
      expect(store.getState().seekTargetSeconds).toBe(8.0);

      // Ignored for stale sourceRevisionKey
      store.getState().syncSeeked("stale-revision-key", video);
      expect(video.currentTime).toBe(0.0);
      expect(store.getState().seekTargetSeconds).toBe(8.0);

      // Ignored for foreign element
      const foreignVideo = createFakeVideo();
      store.getState().syncSeeked(identityA, foreignVideo);
      expect(video.currentTime).toBe(0.0);
      expect(store.getState().seekTargetSeconds).toBe(8.0);

      // Applies for matching element and key
      fireSeeked(store, identityA, video);
      expect(video.currentTime).toBe(8.0);
      expect(store.getState().seekTargetSeconds).toBe(8.0);
    });

    it("play() with a queued seek whose assignment throws sets seekFailed and does not play", () => {
      const store = createPlaybackStore();
      const video = createFakeVideo();
      store.getState().attach(sourceA, video);
      video.readyState = 1;
      store.getState().syncReady(identityA, video);
      store.getState().syncPresentedFrame(identityA, 0.0, 1, video);

      video.seeking = true;
      store.getState().seekApproximate(4.0);
      expect(store.getState().seekTargetSeconds).toBe(4.0);

      video.throwOnCurrentTimeSet = true;
      store.getState().play();

      expect(store.getState().isPlaying).toBe(false);
      expect(store.getState().error).toBe("seekFailed");
      expect(store.getState().seekTargetSeconds).toBeNull();
      expect(store.getState().presentedFrame).toBeNull();
      expect(video.playCalls).toBe(0);

      // Queue is cleared; subsequent seeked should not try to re-apply
      video.throwOnCurrentTimeSet = false;
      fireSeeked(store, identityA, video);
      expect(video.currentTime).toBe(0.0);
    });

    it("presentedFrame stays null when a seek is queued (not assigned)", () => {
      const store = createPlaybackStore();
      const video = createFakeVideo();
      store.getState().attach(sourceA, video);
      video.readyState = 1;
      store.getState().syncReady(identityA, video);
      store.getState().syncPresentedFrame(identityA, 0.0, 1, video);
      expect(store.getState().presentedFrame).not.toBeNull();

      video.seeking = true;
      store.getState().seekToPts("50" as Pts);

      expect(video.currentTime).toBe(0.0);
      expect(store.getState().presentedFrame).toBeNull();
      expect(store.getState().seekTargetSeconds).toBe(2.0);
    });

    it("seekToPts with an unconvertible elapsed value does not move the element", () => {
      const store = createPlaybackStore();
      const video = createFakeVideo();
      store.getState().attach(sourceA, video);
      video.readyState = 1;
      store.getState().syncReady(identityA, video);
      store.getState().syncPresentedFrame(identityA, 0.0, 1, video);

      const elapsedSpy = vi
        .spyOn(timeLib, "ptsElapsedSeconds")
        .mockReturnValueOnce(null);

      store.getState().seekToPts("50" as Pts);

      expect(video.currentTime).toBe(0.0);
      expect(store.getState().error).toBe("seekFailed");
      expect(store.getState().seekTargetSeconds).toBeNull();

      elapsedSpy.mockRestore();
    });
  });

  describe("Scrub Mode: Keyframe Preview & Audio (ADR 022)", () => {
    let requestSpy: MockInstance<typeof scrubAudioController.request>;
    let stopSpy: MockInstance<typeof scrubAudioController.stop>;

    beforeEach(() => {
      requestSpy = vi.spyOn(scrubAudioController, "request");
      stopSpy = vi.spyOn(scrubAudioController, "stop");
    });

    afterEach(() => {
      requestSpy.mockRestore();
      stopSpy.mockRestore();
    });

    it("scrub seek with fastSeek available calls fastSeek and does not assign currentTime; without fastSeek it assigns currentTime", () => {
      // 1. With fastSeek: calls fastSeek and does NOT assign currentTime
      const storeWithFast = createPlaybackStore();
      const videoWithFast = createFakeVideo({ fastSeek: true });
      storeWithFast.getState().attach(sourceA, videoWithFast);
      videoWithFast.readyState = 1;
      storeWithFast.getState().syncReady(identityA, videoWithFast);
      storeWithFast.getState().syncPresentedFrame(identityA, 0.0, 1, videoWithFast);

      storeWithFast.getState().seekApproximate(3.0, { scrub: true });
      expect(videoWithFast.fastSeek).toHaveBeenCalledTimes(1);
      expect(videoWithFast.fastSeek).toHaveBeenCalledWith(3.0);
      expect(videoWithFast.currentTimeSets).toBe(0);
      expect(videoWithFast.currentTime).toBe(0.0);
      expect(videoWithFast.seeking).toBe(true);

      // 2. Without fastSeek: falls back to assigning currentTime
      const storeWithoutFast = createPlaybackStore();
      const videoWithoutFast = createFakeVideo();
      storeWithoutFast.getState().attach(sourceA, videoWithoutFast);
      videoWithoutFast.readyState = 1;
      storeWithoutFast.getState().syncReady(identityA, videoWithoutFast);
      storeWithoutFast
        .getState()
        .syncPresentedFrame(identityA, 0.0, 1, videoWithoutFast);

      storeWithoutFast.getState().seekApproximate(3.0, { scrub: true });
      expect(videoWithoutFast.fastSeek).toBeUndefined();
      expect(videoWithoutFast.currentTimeSets).toBe(1);
      expect(videoWithoutFast.currentTime).toBe(3.0);
      expect(videoWithoutFast.seeking).toBe(true);
    });

    it("exact seek never calls fastSeek", () => {
      const store = createPlaybackStore();
      const video = createFakeVideo({ fastSeek: true });
      store.getState().attach(sourceA, video);
      video.readyState = 1;
      store.getState().syncReady(identityA, video);
      store.getState().syncPresentedFrame(identityA, 0.0, 1, video);

      // exact seekApproximate (options omitted)
      store.getState().seekApproximate(2.0);
      expect(video.fastSeek).not.toHaveBeenCalled();
      expect(video.currentTimeSets).toBe(1);
      expect(video.currentTime).toBe(2.0);

      // exact seekApproximate (scrub: false)
      fireSeeked(store, identityA, video);
      store.getState().seekApproximate(3.0, { scrub: false });
      expect(video.fastSeek).not.toHaveBeenCalled();
      expect(video.currentTimeSets).toBe(2);
      expect(video.currentTime).toBe(3.0);

      // exact seekToPts
      fireSeeked(store, identityA, video);
      store.getState().seekToPts("25" as Pts); // 1.0s
      expect(video.fastSeek).not.toHaveBeenCalled();
      expect(video.currentTimeSets).toBe(3);
      expect(video.currentTime).toBe(aimed(1.0));

      // exact seekNominal
      fireSeeked(store, identityA, video);
      store.getState().seekNominal(1);
      expect(video.fastSeek).not.toHaveBeenCalled();
      expect(video.currentTimeSets).toBe(4);
      expect(video.currentTime).toBeCloseTo(1.06, 5);
    });

    it("a scrub seek queued while seeking, then flushed by seeked, uses fastSeek at flush time", () => {
      const store = createPlaybackStore();
      const video = createFakeVideo({ fastSeek: true });
      store.getState().attach(sourceA, video);
      video.readyState = 1;
      store.getState().syncReady(identityA, video);
      store.getState().syncPresentedFrame(identityA, 0.0, 1, video);

      video.seeking = true;

      // Scrub seek while seeking -> queued
      store.getState().seekApproximate(4.0, { scrub: true });
      expect(video.fastSeek).not.toHaveBeenCalled();
      expect(video.currentTimeSets).toBe(0);

      // Flushed by seeked
      fireSeeked(store, identityA, video);
      expect(video.fastSeek).toHaveBeenCalledTimes(1);
      expect(video.fastSeek).toHaveBeenCalledWith(4.0);
      expect(video.currentTimeSets).toBe(0);
    });

    it("an exact seek to the same time as the previous scrub seek is not dropped (it assigns currentTime)", () => {
      const store = createPlaybackStore();
      const video = createFakeVideo({ fastSeek: true });
      store.getState().attach(sourceA, video);
      video.readyState = 1;
      store.getState().syncReady(identityA, video);
      store.getState().syncPresentedFrame(identityA, 0.0, 1, video);

      // Scrub seek to 2.5 uses fastSeek
      store.getState().seekApproximate(2.5, { scrub: true });
      expect(video.fastSeek).toHaveBeenCalledWith(2.5);
      expect(video.currentTimeSets).toBe(0);

      fireSeeked(store, identityA, video);

      // Exact seek to same time 2.5 (e.g. pointer release of drag gesture)
      store.getState().seekApproximate(2.5, { scrub: false });
      // Must not be dropped: assigns currentTime!
      expect(video.currentTimeSets).toBe(1);
      expect(video.currentTime).toBe(2.5);
    });

    it("drops a scrub request at the time of the last exact seek in a video, so its exact frame stays", () => {
      const store = createPlaybackStore();
      const video = createFakeVideo({ fastSeek: true });
      store.getState().attach(sourceA, video);
      video.readyState = 1;
      store.getState().syncReady(identityA, video);
      store.getState().syncPresentedFrame(identityA, 0.0, 1, video);

      store.getState().seekToPts("50" as Pts);
      fireSeeked(store, identityA, video);
      store.getState().syncPresentedFrame(identityA, 2.0, 2, video);
      // The scrub seek could go to a keyframe. An audio source takes the request (ADR 109).
      store.getState().seekToPts("50" as Pts, { scrub: true });
      expect(video.fastSeek).not.toHaveBeenCalled();
      expect(store.getState().presentedFrame?.inferredSourcePts).toBe("50");
    });

    it("drag release: scrub seek issued (fastSeek), then an exact seekToPts while seeking (queued), then fireSeeked flushes it: currentTime assigned once more and fastSeek not called again", () => {
      const store = createPlaybackStore();
      const video = createFakeVideo({ fastSeek: true });
      store.getState().attach(sourceA, video);
      video.readyState = 1;
      store.getState().syncReady(identityA, video);
      store.getState().syncPresentedFrame(identityA, 0.0, 1, video);

      // Scrub seek issued (uses fastSeek)
      store.getState().seekToPts("25" as Pts, { scrub: true });
      expect(video.fastSeek).toHaveBeenCalledTimes(1);
      expect(video.fastSeek).toHaveBeenCalledWith(aimed(1.0));
      expect(video.currentTimeSets).toBe(0);
      expect(video.seeking).toBe(true);

      // Exact seekToPts while seeking -> queued
      store.getState().seekToPts("50" as Pts);
      expect(video.fastSeek).toHaveBeenCalledTimes(1);
      expect(video.currentTimeSets).toBe(0);

      // Flushed by seeked: currentTime is assigned once more and fastSeek is not called again
      fireSeeked(store, identityA, video);
      expect(video.currentTimeSets).toBe(1);
      expect(video.currentTime).toBe(aimed(2.0));
      expect(video.fastSeek).toHaveBeenCalledTimes(1);
    });

    it("drag release flushed by play() instead: currentTime assigned, fastSeek not called again", () => {
      const store = createPlaybackStore();
      const video = createFakeVideo({ fastSeek: true });
      store.getState().attach(sourceA, video);
      video.readyState = 1;
      store.getState().syncReady(identityA, video);
      store.getState().syncPresentedFrame(identityA, 0.0, 1, video);

      // Scrub seek issued (uses fastSeek)
      store.getState().seekToPts("25" as Pts, { scrub: true });
      expect(video.fastSeek).toHaveBeenCalledTimes(1);
      expect(video.fastSeek).toHaveBeenCalledWith(aimed(1.0));
      expect(video.currentTimeSets).toBe(0);
      expect(video.seeking).toBe(true);

      // Exact seekToPts while seeking -> queued
      store.getState().seekToPts("50" as Pts);
      expect(video.fastSeek).toHaveBeenCalledTimes(1);
      expect(video.currentTimeSets).toBe(0);

      // Flushed by play() instead: currentTime assigned, fastSeek not called
      store.getState().play();
      expect(video.currentTimeSets).toBe(1);
      expect(video.currentTime).toBe(aimed(2.0));
      expect(video.fastSeek).toHaveBeenCalledTimes(1);
      expect(video.playCalls).toBe(1);
    });

    it("a queued scrub replaced by an exact seek is flushed as exact", () => {
      const store = createPlaybackStore();
      const video = createFakeVideo({ fastSeek: true });
      store.getState().attach(sourceA, video);
      video.readyState = 1;
      store.getState().syncReady(identityA, video);
      store.getState().syncPresentedFrame(identityA, 0.0, 1, video);

      video.seeking = true;

      // First request: scrub seek queued
      store.getState().seekApproximate(3.0, { scrub: true });
      expect(video.fastSeek).not.toHaveBeenCalled();
      expect(video.currentTimeSets).toBe(0);

      // Replaced by exact seek while still seeking
      store.getState().seekApproximate(4.0, { scrub: false });
      expect(video.fastSeek).not.toHaveBeenCalled();
      expect(video.currentTimeSets).toBe(0);

      // Flushed by seeked: flushed as exact
      fireSeeked(store, identityA, video);
      expect(video.currentTimeSets).toBe(1);
      expect(video.currentTime).toBe(4.0);
      expect(video.fastSeek).not.toHaveBeenCalled();
    });

    it("a settled scrub seek (RVFC after seeked, and for a non-ready source, seeked) does NOT clear seekTargetSeconds; the settled exact seek after it DOES clear it", () => {
      // 1. Ready source: RVFC after seeked does not clear seekTargetSeconds for scrub, but clears for exact
      const storeReady = createPlaybackStore();
      const videoReady = createFakeVideo({ fastSeek: true });
      storeReady.getState().attach(sourceA, videoReady);
      videoReady.readyState = 1;
      storeReady.getState().syncReady(identityA, videoReady);
      storeReady.getState().syncPresentedFrame(identityA, 0.0, 1, videoReady);

      // Scrub seek to 2.0
      storeReady.getState().seekApproximate(2.0, { scrub: true });
      expect(storeReady.getState().seekTargetSeconds).toBe(2.0);

      // Seeked fires
      fireSeeked(storeReady, identityA, videoReady);
      expect(storeReady.getState().seekTargetSeconds).toBe(2.0);

      // RVFC fires for presented frame: settled scrub seek does NOT clear seekTargetSeconds
      storeReady.getState().syncPresentedFrame(identityA, 2.0, 2, videoReady);
      expect(storeReady.getState().seekTargetSeconds).toBe(2.0);

      // Exact seek to 2.5
      storeReady.getState().seekApproximate(2.5, { scrub: false });
      expect(storeReady.getState().seekTargetSeconds).toBe(2.5);

      // Seeked fires
      fireSeeked(storeReady, identityA, videoReady);
      expect(storeReady.getState().seekTargetSeconds).toBe(2.5);

      // RVFC fires: settled exact seek DOES clear seekTargetSeconds
      storeReady.getState().syncPresentedFrame(identityA, 2.5, 3, videoReady);
      expect(storeReady.getState().seekTargetSeconds).toBeNull();

      // 2. Non-ready source: seeked does not clear seekTargetSeconds for scrub, but clears for exact
      const storeUnready = createPlaybackStore();
      const videoUnready = createFakeVideo({ fastSeek: true });
      const unreadySource: PlaybackSource = {
        ...sourceA,
        videoStartPts: null, // calibration unavailable
      };
      const unreadyIdentity = getSourceRevisionKey(unreadySource);
      storeUnready.getState().attach(unreadySource, videoUnready);
      videoUnready.readyState = 1;
      storeUnready.getState().syncReady(unreadyIdentity, videoUnready);
      expect(storeUnready.getState().calibrationStatus).toBe("unavailable");

      // Scrub seek to 3.0
      storeUnready.getState().seekApproximate(3.0, { scrub: true });
      expect(storeUnready.getState().seekTargetSeconds).toBe(3.0);

      // Seeked fires: non-ready settled scrub seek does NOT clear seekTargetSeconds
      fireSeeked(storeUnready, unreadyIdentity, videoUnready);
      expect(storeUnready.getState().seekTargetSeconds).toBe(3.0);

      // Exact seek to 3.0
      storeUnready.getState().seekApproximate(3.0, { scrub: false });
      expect(storeUnready.getState().seekTargetSeconds).toBe(3.0);

      // Seeked fires: settled exact seek DOES clear seekTargetSeconds
      fireSeeked(storeUnready, unreadyIdentity, videoUnready);
      expect(storeUnready.getState().seekTargetSeconds).toBeNull();
    });

    it("a repeated scrub request with the same time as the previous accepted scrub is dropped, proving drop in queued state", () => {
      const store = createPlaybackStore();
      const video = createFakeVideo({ fastSeek: true });
      store.getState().attach(sourceA, video);
      video.readyState = 1;
      store.getState().syncReady(identityA, video);
      store.getState().syncPresentedFrame(identityA, 0.0, 1, video);

      // 1. Not seeking: scrub to 2.0 is accepted
      store.getState().seekApproximate(2.0, { scrub: true });
      expect(video.fastSeek).toHaveBeenCalledTimes(1);
      expect(video.fastSeek).toHaveBeenCalledWith(2.0);

      // Repeated scrub with same time is dropped (no dispatch, no state change)
      video.seeking = false;
      const stateWriteSpy = vi.fn();
      const unsubscribe = store.subscribe(stateWriteSpy);

      store.getState().seekApproximate(2.0, { scrub: true });
      expect(video.fastSeek).toHaveBeenCalledTimes(1);
      expect(video.currentTimeSets).toBe(0);
      expect(stateWriteSpy).not.toHaveBeenCalled();

      // 2. While seeking: issue scrub to 1.0 (T), queue scrub to 3.0 (U)
      video.seeking = true;
      store.getState().seekApproximate(3.0, { scrub: true });
      expect(stateWriteSpy).toHaveBeenCalledTimes(1);
      expect(store.getState().seekTargetSeconds).toBe(3.0);
      stateWriteSpy.mockClear();

      // Repeated scrub to 3.0 (U) while seeking is dropped: no state write occurs
      store.getState().seekApproximate(3.0, { scrub: true });
      expect(stateWriteSpy).not.toHaveBeenCalled();

      // Flushing flushes U exactly once
      fireSeeked(store, identityA, video);
      expect(video.fastSeek).toHaveBeenCalledTimes(2);
      expect(video.fastSeek).toHaveBeenLastCalledWith(3.0);

      unsubscribe();
    });

    it("the audio request happens when a scrub seek is issued, not when it is queued; a forward move requests direction 1, a backward move stops the cue; no request for a zero move", () => {
      const store = createPlaybackStore();
      const video = createFakeVideo({ fastSeek: true });
      store.getState().attach(sourceA, video);
      video.readyState = 1;
      store.getState().syncReady(identityA, video);
      store.getState().syncPresentedFrame(identityA, 0.0, 1, video);

      // 1. Audio request does NOT happen when queued
      video.seeking = true;
      store.getState().seekApproximate(2.0, { scrub: true });
      expect(requestSpy).not.toHaveBeenCalled();

      // 2. Audio request happens when flushed (issued) on seeked. Initial move has direction 1.
      fireSeeked(store, identityA, video);
      expect(requestSpy).toHaveBeenCalledTimes(1);
      expect(requestSpy).toHaveBeenCalledWith(2.0, 1, "drag");

      // 3. Forward move to 3.0 (issued directly since not seeking) -> direction 1
      video.seeking = false;
      store.getState().seekApproximate(3.0, { scrub: true });
      expect(requestSpy).toHaveBeenCalledTimes(2);
      expect(requestSpy).toHaveBeenLastCalledWith(3.0, 1, "drag");

      // 4. Backward move to 1.5 -> direction -1: no burst, and the burst that sounds stops,
      // because audio does not play backwards (ADR 019)
      stopSpy.mockClear();
      video.seeking = false;
      store.getState().seekApproximate(1.5, { scrub: true });
      expect(requestSpy).toHaveBeenCalledTimes(2);
      expect(stopSpy).toHaveBeenCalledTimes(1);

      // 5. Zero move: duplicate scrub request with same time is dropped, so no audio request
      stopSpy.mockClear();
      video.seeking = false;
      store.getState().seekApproximate(1.5, { scrub: true });
      expect(requestSpy).toHaveBeenCalledTimes(2);
      expect(stopSpy).not.toHaveBeenCalled();
    });

    it("makes the zero-move audio branch reachable: issue scrub T, queue scrub U, queue scrub T, flush: no audio request", () => {
      const store = createPlaybackStore();
      const video = createFakeVideo({ fastSeek: true });
      store.getState().attach(sourceA, video);
      video.readyState = 1;
      store.getState().syncReady(identityA, video);
      store.getState().syncPresentedFrame(identityA, 0.0, 1, video);

      // 1. Issue scrub T (2.0) directly: requests audio burst at 2.0 with direction 1
      video.seeking = false;
      store.getState().seekApproximate(2.0, { scrub: true });
      expect(requestSpy).toHaveBeenCalledTimes(1);
      expect(requestSpy).toHaveBeenCalledWith(2.0, 1, "drag");
      expect(video.seeking).toBe(true);

      // 2. Queue scrub U (3.0): queued while seeking, no audio request yet
      store.getState().seekApproximate(3.0, { scrub: true });
      expect(requestSpy).toHaveBeenCalledTimes(1);

      // 3. Queue scrub T (2.0): replaces U with T, not dropped because last was U (3.0)
      store.getState().seekApproximate(2.0, { scrub: true });
      expect(requestSpy).toHaveBeenCalledTimes(1);

      // 4. Flush queued seek (which is 2.0, equal to lastScrubAudioTarget 2.0)
      // Hits mediaTime === lastScrubAudioTarget branch in requestScrubBurst: zero-move skips audio!
      fireSeeked(store, identityA, video);
      expect(requestSpy).toHaveBeenCalledTimes(1);
    });

    it("exact accepted seek sets lastScrubAudioTarget so first scrub measures direction from pointer down and zero move makes no sound", () => {
      const store = createPlaybackStore();
      const video = createFakeVideo({ fastSeek: true });
      store.getState().attach(sourceA, video);
      video.readyState = 1;
      store.getState().syncReady(identityA, video);
      store.getState().syncPresentedFrame(identityA, 0.0, 1, video);

      // Pointer down: exact seek to 2.0
      store.getState().seekApproximate(2.0, { scrub: false });
      expect(requestSpy).not.toHaveBeenCalled();

      // First scrub after pointer down moves backward to 1.5 -> direction -1 from 2.0, so it
      // plays no burst and stops the cue (ADR 019)
      stopSpy.mockClear();
      video.seeking = false;
      store.getState().seekApproximate(1.5, { scrub: true });
      expect(requestSpy).not.toHaveBeenCalled();
      expect(stopSpy).toHaveBeenCalledTimes(1);

      // Pointer down exact seek to 3.0
      video.seeking = false;
      store.getState().seekApproximate(3.0, { scrub: false });

      // First scrub moves forward to 3.5 -> direction 1 from 3.0
      video.seeking = false;
      store.getState().seekApproximate(3.5, { scrub: true });
      expect(requestSpy).toHaveBeenCalledTimes(1);
      expect(requestSpy).toHaveBeenLastCalledWith(3.5, 1, "drag");

      // Pointer down exact seek to 1.0, then a scrub to 2.0: forward from the pointer down,
      // although it is behind the last burst target 3.5 -> direction 1
      video.seeking = false;
      store.getState().seekApproximate(1.0, { scrub: false });
      stopSpy.mockClear();
      video.seeking = false;
      store.getState().seekApproximate(2.0, { scrub: true });
      expect(requestSpy).toHaveBeenCalledTimes(2);
      expect(requestSpy).toHaveBeenLastCalledWith(2.0, 1, "drag");
      expect(stopSpy).not.toHaveBeenCalled();

      // Pointer down exact seek to 4.0
      video.seeking = false;
      store.getState().seekApproximate(4.0, { scrub: false });

      // Scrub to exactly 4.0 (zero move from pointer down): dropped as duplicate of last accepted, no audio
      video.seeking = false;
      store.getState().seekApproximate(4.0, { scrub: true });
      expect(requestSpy).toHaveBeenCalledTimes(2);
    });

    it("a backward scrub sample stops the cue and requests none, also at the flush of a queued one; the next forward sample requests direction 1 from it", () => {
      const store = createPlaybackStore();
      const video = createFakeVideo({ fastSeek: true });
      store.getState().attach(sourceA, video);
      video.readyState = 1;
      store.getState().syncReady(identityA, video);
      store.getState().syncPresentedFrame(identityA, 0.0, 1, video);

      // Pointer down: exact seek to 3.0
      store.getState().seekApproximate(3.0);
      fireSeeked(store, identityA, video);
      requestSpy.mockClear();
      stopSpy.mockClear();

      // A drag back to 2.5 stops the cue at once
      store.getState().seekApproximate(2.5, { scrub: true });
      expect(video.fastSeek).toHaveBeenLastCalledWith(2.5);
      expect(requestSpy).not.toHaveBeenCalled();
      expect(stopSpy).toHaveBeenCalledTimes(1);

      // A drag back to 2.0 while the seek to 2.5 runs: queued, and it stops the cue when the
      // seek is issued, as a forward sample requests its burst then
      store.getState().seekApproximate(2.0, { scrub: true });
      expect(stopSpy).toHaveBeenCalledTimes(1);
      fireSeeked(store, identityA, video);
      expect(video.fastSeek).toHaveBeenLastCalledWith(2.0);
      expect(requestSpy).not.toHaveBeenCalled();
      expect(stopSpy).toHaveBeenCalledTimes(2);

      // A drag forward to 2.2: forward from the last backward sample 2.0, although it is
      // behind the pointer down at 3.0
      fireSeeked(store, identityA, video);
      store.getState().seekApproximate(2.2, { scrub: true });
      expect(requestSpy).toHaveBeenCalledExactlyOnceWith(2.2, 1, "drag");
      expect(stopSpy).toHaveBeenCalledTimes(2);

      // A drag forward again continues with direction 1
      fireSeeked(store, identityA, video);
      store.getState().seekApproximate(2.4, { scrub: true });
      expect(requestSpy).toHaveBeenCalledTimes(2);
      expect(requestSpy).toHaveBeenLastCalledWith(2.4, 1, "drag");
      expect(stopSpy).toHaveBeenCalledTimes(2);
    });

    it("an exact seekToPts / seekApproximate stops the cue (scrubAudioController.stop is called), a scrub one does not", () => {
      const store = createPlaybackStore();
      const video = createFakeVideo({ fastSeek: true });
      store.getState().attach(sourceA, video);
      video.readyState = 1;
      store.getState().syncReady(identityA, video);
      store.getState().syncPresentedFrame(identityA, 0.0, 1, video);

      // Scrub seekApproximate does not call stop()
      stopSpy.mockClear();
      video.seeking = false;
      store.getState().seekApproximate(2.0, { scrub: true });
      expect(stopSpy).not.toHaveBeenCalled();

      // Scrub seekToPts does not call stop(). It moves forward, because a backward scrub stops
      // the cue (ADR 019).
      stopSpy.mockClear();
      video.seeking = false;
      store.getState().seekToPts("75" as Pts, { scrub: true });
      expect(stopSpy).not.toHaveBeenCalled();

      // Exact seekApproximate calls stop()
      stopSpy.mockClear();
      video.seeking = false;
      store.getState().seekApproximate(3.0);
      expect(stopSpy).toHaveBeenCalled();

      // Exact seekToPts calls stop()
      stopSpy.mockClear();
      video.seeking = false;
      store.getState().seekToPts("50" as Pts);
      expect(stopSpy).toHaveBeenCalled();
    });

    it("play() flushing a queued scrub seek flushes as exact, does not request audio, and resets lastAcceptedSeek", () => {
      const store = createPlaybackStore();
      const video = createFakeVideo({ fastSeek: true });
      store.getState().attach(sourceA, video);
      video.readyState = 1;
      store.getState().syncReady(identityA, video);
      store.getState().syncPresentedFrame(identityA, 0.0, 1, video);

      // Queue a scrub seek while seeking
      video.seeking = true;
      store.getState().seekApproximate(4.0, { scrub: true });
      expect(requestSpy).not.toHaveBeenCalled();
      expect(video.currentTimeSets).toBe(0);

      // play() flushes the queued seek as EXACT (currentTime, not fastSeek)
      stopSpy.mockClear();
      store.getState().play();

      // Flushed by play() must NOT request audio
      expect(requestSpy).not.toHaveBeenCalled();
      expect(stopSpy).toHaveBeenCalled();
      expect(video.currentTimeSets).toBe(1);
      expect(video.currentTime).toBe(4.0);
      expect(video.fastSeek).not.toHaveBeenCalled();
      expect(video.playCalls).toBe(1);

      // play() resets lastAcceptedSeek to null, so a subsequent scrub seek at 4.0 is not dropped
      video.seeking = false;
      store.getState().seekApproximate(4.0, { scrub: true });
      expect(video.fastSeek).toHaveBeenCalledTimes(1);
      expect(video.fastSeek).toHaveBeenCalledWith(4.0);
    });

    it("play() after an issued (not queued) fastSeek scrub assigns currentTime to the scrub target", () => {
      const store = createPlaybackStore();
      const video = createFakeVideo({ fastSeek: true });
      store.getState().attach(sourceA, video);
      video.readyState = 1;
      store.getState().syncReady(identityA, video);
      store.getState().syncPresentedFrame(identityA, 0.0, 1, video);

      // Element is at 1.0s, not seeking
      video.currentTime = 1.0;
      video.seeking = false;
      const initialSets = video.currentTimeSets;

      // Issue a scrub seek while not seeking
      store.getState().seekApproximate(4.0, { scrub: true });
      expect(video.fastSeek).toHaveBeenCalledTimes(1);
      expect(video.fastSeek).toHaveBeenCalledWith(4.0);
      expect(video.currentTimeSets).toBe(initialSets);
      expect(video.currentTime).toBe(1.0);

      // play() assigns currentTime to the pending scrub target (4.0) as an exact seek
      stopSpy.mockClear();
      requestSpy.mockClear();
      store.getState().play();

      expect(requestSpy).not.toHaveBeenCalled();
      expect(stopSpy).toHaveBeenCalled();
      expect(video.currentTimeSets).toBe(initialSets + 1);
      expect(video.currentTime).toBe(4.0);
      expect(video.playCalls).toBe(1);

      // lastAcceptedSeek is cleared by play(), so a subsequent scrub seek at 4.0 is not dropped
      video.seeking = false;
      store.getState().seekApproximate(4.0, { scrub: true });
      expect(video.fastSeek).toHaveBeenCalledTimes(2);
      expect(video.fastSeek).toHaveBeenLastCalledWith(4.0);
    });

    it("seekNominal after an issued scrub steps from the scrub target, not from currentTime", () => {
      const store = createPlaybackStore();
      const video = createFakeVideo({ fastSeek: true });
      store.getState().attach(sourceA, video);
      video.readyState = 1;
      store.getState().syncReady(identityA, video);
      store.getState().syncPresentedFrame(identityA, 0.0, 1, video);

      // Element is at 1.0s
      video.currentTime = 1.0;
      video.seeking = false;

      // Issue a scrub seek to 4.0: fastSeek is called, currentTime remains 1.0
      store.getState().seekApproximate(4.0, { scrub: true });
      expect(video.fastSeek).toHaveBeenCalledTimes(1);
      expect(video.fastSeek).toHaveBeenCalledWith(4.0);
      expect(video.currentTime).toBe(1.0);

      // seekNominal(1 frame) should step from the pending scrub target (4.0), not currentTime (1.0).
      // sourceA has 25fps (1 frame = 0.04s), and 4.0 s is frame 100, so the element seeks to the
      // middle of frame 101, 4.06 s, not 1.06 s. The display target is the nominal start of
      // frame 101.
      video.seeking = false;
      store.getState().seekNominal(1);
      expect(video.currentTime).toBeCloseTo(4.06, 5);
      expect(store.getState().seekTargetSeconds).toBeCloseTo(4.04, 5);

      // Stepping backward 2 frames after an issued scrub to 4.0 (frame 100) seeks to the middle
      // of frame 98, 3.94 s, and displays its nominal start
      video.currentTime = 1.0;
      video.seeking = false;
      store.getState().seekApproximate(4.0, { scrub: true });
      video.seeking = false;
      store.getState().seekNominal(-2);
      expect(video.currentTime).toBeCloseTo(3.94, 5);
      expect(store.getState().seekTargetSeconds).toBeCloseTo(3.92, 5);
    });

    it("a throwing fastSeek results in seekFailed and clears seekTargetSeconds and presentedFrame", () => {
      // 1. Issued immediately when not seeking
      const store1 = createPlaybackStore();
      const video1 = createFakeVideo({ fastSeek: true, throwOnFastSeek: true });
      store1.getState().attach(sourceA, video1);
      video1.readyState = 1;
      store1.getState().syncReady(identityA, video1);
      store1.getState().syncPresentedFrame(identityA, 0.0, 1, video1);

      store1.getState().seekApproximate(2.0, { scrub: true });
      expect(store1.getState().error).toBe("seekFailed");
      expect(store1.getState().seekTargetSeconds).toBeNull();
      expect(store1.getState().presentedFrame).toBeNull();
      expect(store1.getState().isPlaying).toBe(false);

      // 2. Flushed from queuedSeek
      const store2 = createPlaybackStore();
      const video2 = createFakeVideo({ fastSeek: true, throwOnFastSeek: true });
      store2.getState().attach(sourceA, video2);
      video2.readyState = 1;
      store2.getState().syncReady(identityA, video2);
      store2.getState().syncPresentedFrame(identityA, 0.0, 1, video2);

      video2.seeking = true;
      store2.getState().seekApproximate(3.0, { scrub: true });
      expect(store2.getState().seekTargetSeconds).toBe(3.0);
      expect(store2.getState().error).toBeNull();

      fireSeeked(store2, identityA, video2);
      expect(store2.getState().error).toBe("seekFailed");
      expect(store2.getState().seekTargetSeconds).toBeNull();
      expect(store2.getState().presentedFrame).toBeNull();
      expect(store2.getState().isPlaying).toBe(false);
    });

    it("scrub seekToPts calls fastSeek and sets seekTargetSeconds with presentedFrame null", () => {
      const store = createPlaybackStore();
      const video = createFakeVideo({ fastSeek: true });
      store.getState().attach(sourceA, video);
      video.readyState = 1;
      store.getState().syncReady(identityA, video);
      store.getState().syncPresentedFrame(identityA, 0.0, 1, video);
      expect(store.getState().presentedFrame).not.toBeNull();

      store.getState().seekToPts("50" as Pts, { scrub: true }); // 2.0s
      expect(video.fastSeek).toHaveBeenCalledTimes(1);
      expect(video.fastSeek).toHaveBeenCalledWith(aimed(2.0));
      expect(video.currentTimeSets).toBe(0);
      expect(store.getState().seekTargetSeconds).toBe(2.0);
      expect(store.getState().presentedFrame).toBeNull();
    });

    it("attach (including after reset or detach) and syncUnready reset closure state so a scrub at previous time is not dropped", () => {
      // 1. Re-attaching after reset() resets closure state
      const store1 = createPlaybackStore();
      const video1 = createFakeVideo({ fastSeek: true });
      store1.getState().attach(sourceA, video1);
      video1.readyState = 1;
      store1.getState().syncReady(identityA, video1);
      store1.getState().syncPresentedFrame(identityA, 0.0, 1, video1);

      store1.getState().seekApproximate(2.0, { scrub: true });
      expect(video1.fastSeek).toHaveBeenCalledTimes(1);
      expect(video1.fastSeek).toHaveBeenCalledWith(2.0);

      // Element finishes seek, then reset() is called
      video1.seeking = false;
      store1.getState().reset();
      expect(store1.getState().seekTargetSeconds).toBeNull();

      // Re-attach same source and element
      store1.getState().attach(sourceA, video1);
      video1.readyState = 1;
      store1.getState().syncReady(identityA, video1);
      store1.getState().syncPresentedFrame(identityA, 0.0, 1, video1);

      // Scrub at the same time 2.0 is NOT dropped as duplicate
      store1.getState().seekApproximate(2.0, { scrub: true });
      expect(video1.fastSeek).toHaveBeenCalledTimes(2);
      expect(video1.fastSeek).toHaveBeenLastCalledWith(2.0);

      // 2. Re-attaching after detach() resets closure state
      const store2 = createPlaybackStore();
      const video2 = createFakeVideo({ fastSeek: true });
      store2.getState().attach(sourceA, video2);
      video2.readyState = 1;
      store2.getState().syncReady(identityA, video2);
      store2.getState().syncPresentedFrame(identityA, 0.0, 1, video2);

      store2.getState().seekApproximate(3.0, { scrub: true });
      expect(video2.fastSeek).toHaveBeenCalledTimes(1);

      // Element finishes seek, then detach() is called
      video2.seeking = false;
      store2.getState().detach(identityA, video2);

      // Re-attach
      store2.getState().attach(sourceA, video2);
      video2.readyState = 1;
      store2.getState().syncReady(identityA, video2);
      store2.getState().syncPresentedFrame(identityA, 0.0, 1, video2);

      // Scrub at 3.0 is NOT dropped
      store2.getState().seekApproximate(3.0, { scrub: true });
      expect(video2.fastSeek).toHaveBeenCalledTimes(2);
      expect(video2.fastSeek).toHaveBeenLastCalledWith(3.0);

      // 3. syncUnready()
      const store3 = createPlaybackStore();
      const video3 = createFakeVideo({ fastSeek: true });
      store3.getState().attach(sourceA, video3);
      video3.readyState = 1;
      store3.getState().syncReady(identityA, video3);
      store3.getState().syncPresentedFrame(identityA, 0.0, 1, video3);

      store3.getState().seekApproximate(4.0, { scrub: true });
      expect(video3.fastSeek).toHaveBeenCalledTimes(1);

      // Element finishes seek, then syncUnready() is called
      video3.seeking = false;
      store3.getState().syncUnready(identityA, video3);
      expect(store3.getState().seekTargetSeconds).toBeNull();
      store3.getState().syncReady(identityA, video3);

      // Scrub at 4.0 is NOT dropped
      store3.getState().seekApproximate(4.0, { scrub: true });
      expect(video3.fastSeek).toHaveBeenCalledTimes(2);
      expect(video3.fastSeek).toHaveBeenLastCalledWith(4.0);

      // 4. attach() with a new element resets closure state
      const store4 = createPlaybackStore();
      const video4a = createFakeVideo({ fastSeek: true });
      const video4b = createFakeVideo({ fastSeek: true });
      store4.getState().attach(sourceA, video4a);
      video4a.readyState = 1;
      store4.getState().syncReady(identityA, video4a);
      store4.getState().syncPresentedFrame(identityA, 0.0, 1, video4a);

      store4.getState().seekApproximate(5.0, { scrub: true });
      expect(video4a.fastSeek).toHaveBeenCalledTimes(1);

      store4.getState().attach(sourceA, video4b);
      video4b.readyState = 1;
      store4.getState().syncReady(identityA, video4b);
      store4.getState().syncPresentedFrame(identityA, 0.0, 1, video4b);

      // Scrub at 5.0 is NOT dropped on video4b
      store4.getState().seekApproximate(5.0, { scrub: true });
      expect(video4b.fastSeek).toHaveBeenCalledTimes(1);
      expect(video4b.fastSeek).toHaveBeenCalledWith(5.0);
    });
  });
});
