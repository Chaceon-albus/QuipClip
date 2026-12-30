import {
  afterEach,
  beforeEach,
  describe,
  expect,
  it,
  vi,
  type MockInstance,
} from "vitest";
import { EXTENT_END_SEEK_OPTIONS } from "@/components/layout/shortcutCommands";
import { getSourceRevisionKey } from "@/features/media";
import { canMarkIn } from "@/features/timeline";
import type { Pts, TickCount } from "@/types/project";
import { scrubAudioController } from "./scrubAudio";
import {
  createPlaybackStore,
  getNominalFrameRate,
  hasNominalFrameRate,
  type PlaybackStore,
} from "./store";
import { aimed } from "./seekTestSupport";
import {
  createFakeVideo,
  fireSeeked,
  flushAsync,
  fps25,
  fpsNtsc,
  identityA,
  sourceA,
} from "./storeTestSupport";
import type { PlaybackSource } from "./types";

describe("Playback Store & PTS Presentation Engine", () => {
  describe("a seek that shows a frame step (ADR 078)", () => {
    let requestSpy: MockInstance<typeof scrubAudioController.request>;

    beforeEach(() => {
      requestSpy = vi
        .spyOn(scrubAudioController, "request")
        .mockImplementation(() => {});
    });

    afterEach(() => {
      requestSpy.mockRestore();
    });

    function calibrated() {
      const store = createPlaybackStore();
      const video = createFakeVideo();
      store.getState().attach(sourceA, video);
      store.getState().syncReady(identityA, video);
      store.getState().syncPresentedFrame(identityA, 0, 1, video);
      return { store, video };
    }

    it("requests the step cue at the target, with the direction of the step", () => {
      const { store, video } = calibrated();
      // PTS 50 of 1/25 is 2 s from the first frame, which showed at media time 0.
      store.getState().seekToPts("50" as Pts, { stepCue: 1 });
      expect(video.currentTime).toBe(aimed(2));
      expect(requestSpy).toHaveBeenCalledWith(aimed(2), 1);
      fireSeeked(store, identityA, video);
      store.getState().seekToPts("25" as Pts, { stepCue: -1 });
      expect(requestSpy).toHaveBeenLastCalledWith(aimed(1), -1);
    });

    it("requests none for a seek without the option, or for a scrub seek", () => {
      const { store, video } = calibrated();
      store.getState().seekToPts("50" as Pts);
      fireSeeked(store, identityA, video);
      store.getState().seekToPts("75" as Pts, { scrub: true, stepCue: 1 });
      expect(requestSpy).toHaveBeenCalledTimes(1);
      // The scrub seek requests a drag burst, not a step cue.
      expect(requestSpy).toHaveBeenCalledWith(aimed(3), 1, "drag");
    });

    it("keeps the option of a seek that waits for the calibration", () => {
      const store = createPlaybackStore();
      const video = createFakeVideo();
      store.getState().attach(sourceA, video);
      store.getState().syncReady(identityA, video);
      store.getState().seekToPts("50" as Pts, { stepCue: 1 });
      expect(store.getState().hasDeferredNavigation).toBe(true);
      expect(requestSpy).not.toHaveBeenCalled();
      store.getState().syncPresentedFrame(identityA, 0, 1, video);
      expect(requestSpy).toHaveBeenCalledWith(aimed(2), 1);
    });

    it("requests the cue of a waiting step whose frame the anchor already shows", () => {
      const store = createPlaybackStore();
      const video = createFakeVideo();
      store.getState().attach(sourceA, video);
      store.getState().syncReady(identityA, video);
      // The first frame of the next clip: the anchor shows it, so no seek runs.
      store.getState().seekToPts("0" as Pts, { stepCue: 1 });
      store.getState().syncPresentedFrame(identityA, 0, 1, video);
      expect(video.currentTimeSets).toBe(0);
      expect(requestSpy).toHaveBeenCalledWith(0, 1);
      expect(requestSpy).toHaveBeenCalledTimes(1);
    });
  });

  describe("Nominal Seek Hints", () => {
    it("chooses avgFrameRate then rFrameRate and steps currentTime by nominal frame duration", () => {
      const store = createPlaybackStore();
      const video = createFakeVideo({ autoSeeking: false });

      store.getState().attach(sourceA, video);
      store.getState().syncReady(identityA, video);
      // A source that never calibrates steps on the approximate clock (ADR 021).
      store.getState().syncPresentationUnavailable(identityA, video);

      // +1 frame hint at 25 fps -> +0.04s
      store.getState().seekNominal(1);
      expect(video.currentTime).toBeCloseTo(0.04, 9);
      expect(video.pauseCalls).toBe(1);

      // +5 frames hint -> +0.20s -> 0.24s
      store.getState().seekNominal(5);
      expect(video.currentTime).toBeCloseTo(0.24, 9);

      // -2 frames hint -> -0.08s -> 0.16s
      store.getState().seekNominal(-2);
      expect(video.currentTime).toBeCloseTo(0.16, 9);
    });

    it("falls back to rFrameRate when avgFrameRate is unavailable", () => {
      const store = createPlaybackStore();
      const video = createFakeVideo();

      const rFrameOnlySource: PlaybackSource = {
        ...sourceA,
        avgFrameRate: null,
        rFrameRate: fpsNtsc,
      };
      const identity = getSourceRevisionKey(rFrameOnlySource);

      store.getState().attach(rFrameOnlySource, video);
      store.getState().syncReady(identity, video);
      store.getState().syncPresentationUnavailable(identity, video);

      store.getState().seekNominal(1);
      expect(video.currentTime).toBeCloseTo(1001 / 30000, 9);
    });

    it("is disabled (no-op) when neither avgFrameRate nor rFrameRate exists", () => {
      const store = createPlaybackStore();
      const video = createFakeVideo();

      const noFpsSource: PlaybackSource = {
        ...sourceA,
        avgFrameRate: null,
        rFrameRate: null,
      };
      const identity = getSourceRevisionKey(noFpsSource);

      store.getState().attach(noFpsSource, video);
      store.getState().syncReady(identity, video);

      store.getState().seekNominal(1);
      expect(video.currentTime).toBe(0);
      expect(video.pauseCalls).toBe(0);
    });

    it("getNominalFrameRate pure helper correctly chooses valid rate or returns null", () => {
      expect(getNominalFrameRate(sourceA)).toEqual(fps25);
      expect(
        getNominalFrameRate({
          ...sourceA,
          avgFrameRate: null,
          rFrameRate: fpsNtsc,
        }),
      ).toEqual(fpsNtsc);
      expect(
        getNominalFrameRate({
          ...sourceA,
          avgFrameRate: null,
          rFrameRate: null,
        }),
      ).toBeNull();
    });

    it("hasNominalFrameRate pure predicate validates presence of usable frame rate", () => {
      // valid avgFrameRate -> true
      expect(hasNominalFrameRate(sourceA)).toBe(true);
      expect(
        hasNominalFrameRate({
          avgFrameRate: fps25,
          rFrameRate: null,
        }),
      ).toBe(true);

      // only rFrameRate valid -> true
      expect(
        hasNominalFrameRate({
          avgFrameRate: null,
          rFrameRate: fpsNtsc,
        }),
      ).toBe(true);

      // both null -> false
      expect(
        hasNominalFrameRate({
          avgFrameRate: null,
          rFrameRate: null,
        }),
      ).toBe(false);

      // {n:0,d:1} -> false
      expect(
        hasNominalFrameRate({
          avgFrameRate: { n: 0, d: 1 },
          rFrameRate: null,
        }),
      ).toBe(false);

      // {n:1,d:0} -> false
      expect(
        hasNominalFrameRate({
          avgFrameRate: { n: 1, d: 0 },
          rFrameRate: null,
        }),
      ).toBe(false);

      // non-safe-integer numerator -> false
      expect(
        hasNominalFrameRate({
          avgFrameRate: { n: 29.97, d: 1 },
          rFrameRate: null,
        }),
      ).toBe(false);
      expect(
        hasNominalFrameRate({
          avgFrameRate: { n: Number.NaN, d: 1 },
          rFrameRate: null,
        }),
      ).toBe(false);

      // null and undefined input -> false
      expect(hasNominalFrameRate(null)).toBe(false);
      expect(hasNominalFrameRate(undefined)).toBe(false);
    });

    it("clamps nominal seek to lower bound 0 and does not update presentedFrame optimistically", () => {
      const store = createPlaybackStore();
      const video = createFakeVideo();

      store.getState().attach(sourceA, video);
      store.getState().syncReady(identityA, video);
      store.getState().syncPresentedFrame(identityA, 0.0, 1, video);
      // The element moves on after metadata loaded, so the timeline origin stays 0. It stands
      // inside frame 5 and presents that frame.
      video.currentTime = 0.22;
      video.seeking = false;
      store.getState().syncPresentedFrame(identityA, 0.2, 2, video);

      // Seek -10 frames from frame 5 -> clamps to 0
      store.getState().seekNominal(-10);
      expect(video.currentTime).toBe(0);
      expect(store.getState().presentedFrame).toBeNull();
    });

    it("clears a previously presented frame until nominal seek RVFC arrives", () => {
      const store = createPlaybackStore();
      const video = createFakeVideo();
      store.getState().attach(sourceA, video);
      store.getState().syncReady(identityA, video);
      store.getState().syncPresentedFrame(identityA, 0, 1, video);

      store.getState().seekNominal(1);
      expect(store.getState().presentedFrame).toBeNull();
      store.getState().syncPresentedFrame(identityA, 0.04, 2, video);
      expect(store.getState().presentedFrame?.inferredSourcePts).toBe("1");
    });
  });

  describe("Nominal Step at the Source Edges", () => {
    let requestSpy: MockInstance<typeof scrubAudioController.request>;

    beforeEach(() => {
      requestSpy = vi.spyOn(scrubAudioController, "request");
    });

    afterEach(() => {
      requestSpy.mockRestore();
    });

    /** Attaches sourceA (25 fps, 10 s) and calibrates it on the frame at 0 s. */
    function attachCalibrated(
      store: PlaybackStore,
      video: ReturnType<typeof createFakeVideo>,
    ): void {
      store.getState().attach(sourceA, video);
      video.readyState = 1;
      store.getState().syncReady(identityA, video);
      store.getState().syncPresentedFrame(identityA, 0.0, 1, video);
      expect(store.getState().calibrationStatus).toBe("ready");
    }

    /** Completes the running seek and reports the frame the element presented. */
    function settle(
      store: PlaybackStore,
      video: ReturnType<typeof createFakeVideo>,
      mediaTime: number,
      presentedFrames: number,
    ): void {
      fireSeeked(store, identityA, video);
      store.getState().syncPresentedFrame(identityA, mediaTime, presentedFrames, video);
    }

    it("a step back at the first position dispatches no seek, keeps presentedFrame and requests no cue", () => {
      const store = createPlaybackStore();
      const video = createFakeVideo();
      attachCalibrated(store, video);
      const presented = store.getState().presentedFrame;
      expect(presented?.inferredSourcePts).toBe("0");
      const pauseCallsBefore = video.pauseCalls;

      store.getState().seekNominal(-1);
      store.getState().seekNominal(-5);

      expect(video.currentTimeSets).toBe(0);
      expect(video.currentTime).toBe(0);
      expect(video.seeking).toBe(false);
      expect(video.pauseCalls).toBe(pauseCallsBefore);
      expect(store.getState().presentedFrame).toBe(presented);
      expect(store.getState().seekTargetSeconds).toBeNull();
      expect(store.getState().error).toBeNull();
      expect(canMarkIn("ready", store.getState().presentedFrame, true)).toBe(true);
      expect(requestSpy).not.toHaveBeenCalled();
    });

    it("a step forward at the last position dispatches no seek, keeps presentedFrame and requests no cue", () => {
      const store = createPlaybackStore();
      const video = createFakeVideo({ duration: 10, clampToDuration: true });
      attachCalibrated(store, video);

      // Reach the upper bound of the clamp (approximateDurationSeconds 10.0). The element
      // presents the last frame, PTS 249 at 25 fps.
      store.getState().seekToPts("250" as Pts);
      expect(video.currentTime).toBe(10);
      settle(store, video, 9.96, 2);
      const presented = store.getState().presentedFrame;
      expect(presented?.inferredSourcePts).toBe("249");
      expect(store.getState().seekTargetSeconds).toBeNull();
      const setsBefore = video.currentTimeSets;
      const pauseCallsBefore = video.pauseCalls;

      store.getState().seekNominal(1);
      store.getState().seekNominal(3);

      expect(video.currentTimeSets).toBe(setsBefore);
      expect(video.currentTime).toBe(10);
      expect(video.seeking).toBe(false);
      expect(video.pauseCalls).toBe(pauseCallsBefore);
      expect(store.getState().presentedFrame).toBe(presented);
      expect(store.getState().seekTargetSeconds).toBeNull();
      expect(requestSpy).not.toHaveBeenCalled();
    });

    it("treats a position less than the tolerance from the edge as the edge", () => {
      const store = createPlaybackStore();
      const video = createFakeVideo();
      store.getState().attach(sourceA, video);
      store.getState().syncReady(identityA, video);
      // The element moves on after metadata loaded, so the timeline origin stays 0.
      video.currentTime = 1e-7;
      video.seeking = false;
      const setsBefore = video.currentTimeSets;

      store.getState().seekNominal(-1);

      expect(video.currentTimeSets).toBe(setsBefore);
      expect(video.currentTime).toBe(1e-7);
      expect(store.getState().seekTargetSeconds).toBeNull();
      expect(requestSpy).not.toHaveBeenCalled();
    });

    it("treats a position less than the tolerance from the last position as the edge", () => {
      const store = createPlaybackStore();
      const video = createFakeVideo();
      store.getState().attach(sourceA, video);
      store.getState().syncReady(identityA, video);
      // The upper bound is the approximate duration, 10 s, on a timeline that starts at 0.
      video.currentTime = 10 - 1e-7;
      video.seeking = false;
      const setsBefore = video.currentTimeSets;

      store.getState().seekNominal(1);

      expect(video.currentTimeSets).toBe(setsBefore);
      expect(video.currentTime).toBe(10 - 1e-7);
      expect(store.getState().seekTargetSeconds).toBeNull();
      expect(requestSpy).not.toHaveBeenCalled();
    });

    it("a step at an edge before the anchor does not count as a seek before calibration", () => {
      const store = createPlaybackStore();
      const video = createFakeVideo();
      store.getState().attach(sourceA, video);
      video.readyState = 1;
      store.getState().syncReady(identityA, video);
      expect(store.getState().calibrationStatus).toBe("calibrating");

      store.getState().seekNominal(-1);
      expect(video.currentTimeSets).toBe(0);

      // The element never left the start, so the first callback still anchors videoStartPts.
      store.getState().syncPresentedFrame(identityA, 0.0, 1, video);
      expect(store.getState().calibrationStatus).toBe("ready");
      expect(store.getState().presentedFrame?.inferredSourcePts).toBe("0");
    });

    it("a step away from either edge still seeks and requests a cue", () => {
      const store = createPlaybackStore();
      const video = createFakeVideo();
      attachCalibrated(store, video);

      // A press toward the edge first does nothing, and it leaves the next step intact. The step
      // seeks to the middle of frame 1 and displays its nominal start.
      store.getState().seekNominal(-1);
      store.getState().seekNominal(1);
      expect(video.currentTimeSets).toBe(1);
      expect(video.currentTime).toBeCloseTo(0.06, 9);
      expect(store.getState().presentedFrame).toBeNull();
      expect(store.getState().seekTargetSeconds).toBeCloseTo(0.04, 9);
      expect(requestSpy).toHaveBeenCalledTimes(1);
      expect(requestSpy).toHaveBeenLastCalledWith(video.currentTime, 1);

      // Go to the upper bound, press toward it, then step back from it.
      settle(store, video, 0.04, 2);
      store.getState().seekToPts("250" as Pts);
      settle(store, video, 9.96, 3);
      requestSpy.mockClear();
      const setsBefore = video.currentTimeSets;

      // The element stands at the upper bound, 10 s, and presents frame 249. The step back starts
      // from that frame, so it seeks to the middle of frame 248 and displays its nominal start.
      store.getState().seekNominal(1);
      store.getState().seekNominal(-1);
      expect(video.currentTimeSets).toBe(setsBefore + 1);
      expect(video.currentTime).toBeCloseTo(9.94, 9);
      expect(store.getState().presentedFrame).toBeNull();
      expect(store.getState().seekTargetSeconds).toBeCloseTo(9.92, 9);
      expect(requestSpy).toHaveBeenCalledTimes(1);
      expect(requestSpy).toHaveBeenLastCalledWith(video.currentTime, -1);
    });

    it("quick presses toward the first frame during a pending seek end on it without a trailing seek", () => {
      const store = createPlaybackStore();
      const video = createFakeVideo();
      attachCalibrated(store, video);

      // Start two frames from the edge.
      store.getState().seekToPts("2" as Pts);
      settle(store, video, 0.08, 2);
      expect(store.getState().presentedFrame?.inferredSourcePts).toBe("2");
      const setsBefore = video.currentTimeSets;

      // First press: the element is idle, so the seek to the middle of frame 1 (0.06 s) runs at
      // once.
      store.getState().seekNominal(-1);
      expect(video.currentTimeSets).toBe(setsBefore + 1);
      expect(video.currentTime).toBeCloseTo(0.06, 9);
      expect(video.seeking).toBe(true);

      // Second press: the element still seeks, so the seek to the middle of frame 0 (0.02 s) is
      // queued. The display target is the nominal start of frame 0.
      store.getState().seekNominal(-1);
      expect(video.currentTimeSets).toBe(setsBefore + 1);
      expect(store.getState().seekTargetSeconds).toBe(0);

      // Later presses build on the queued target, which lies in the first frame. The clamp pulls
      // their targets to the start of that same frame, so they do nothing.
      store.getState().seekNominal(-1);
      store.getState().seekNominal(-1);
      expect(video.currentTimeSets).toBe(setsBefore + 1);
      expect(store.getState().seekTargetSeconds).toBe(0);
      expect(requestSpy.mock.calls).toHaveLength(2);
      expect(requestSpy.mock.calls[0][0]).toBeCloseTo(0.06, 9);
      expect(requestSpy.mock.calls[0][1]).toBe(-1);
      expect(requestSpy.mock.calls[1][0]).toBeCloseTo(0.02, 9);
      expect(requestSpy.mock.calls[1][1]).toBe(-1);

      // The seeked event of the running seek starts the queued seek to the first frame.
      fireSeeked(store, identityA, video);
      expect(video.currentTimeSets).toBe(setsBefore + 2);
      expect(video.currentTime).toBeCloseTo(0.02, 9);

      // The seek to 0 settles on the first frame.
      settle(store, video, 0.0, 3);
      const presented = store.getState().presentedFrame;
      expect(presented?.inferredSourcePts).toBe("0");
      expect(store.getState().seekTargetSeconds).toBeNull();

      // A further press at the edge dispatches nothing.
      store.getState().seekNominal(-1);
      fireSeeked(store, identityA, video);
      expect(video.currentTimeSets).toBe(setsBefore + 2);
      expect(store.getState().presentedFrame).toBe(presented);
      expect(store.getState().seekTargetSeconds).toBeNull();
      expect(requestSpy.mock.calls).toHaveLength(2);
    });

    it("a step away from the edge during a pending seek to the edge replaces the queued seek", () => {
      const store = createPlaybackStore();
      const video = createFakeVideo();
      attachCalibrated(store, video);
      store.getState().seekToPts("1" as Pts);
      settle(store, video, 0.04, 2);
      const setsBefore = video.currentTimeSets;

      // The seek to the first frame (its middle, 0.02 s) runs, and the next seek toward the
      // edge is absorbed. The display target is the nominal start of frame 0.
      store.getState().seekNominal(-1);
      expect(video.currentTime).toBeCloseTo(0.02, 9);
      expect(video.seeking).toBe(true);
      expect(store.getState().seekTargetSeconds).toBe(0);
      store.getState().seekNominal(-1);
      expect(video.currentTimeSets).toBe(setsBefore + 1);
      expect(store.getState().seekTargetSeconds).toBe(0);

      // While the element still seeks, a step forward queues the middle of frame 1 (0.06 s), and
      // a step back replaces it with a queued seek to the first frame.
      store.getState().seekNominal(1);
      expect(requestSpy.mock.lastCall?.[0]).toBeCloseTo(0.06, 9);
      expect(store.getState().seekTargetSeconds).toBeCloseTo(0.04, 9);
      store.getState().seekNominal(-1);
      expect(requestSpy.mock.lastCall?.[0]).toBeCloseTo(0.02, 9);
      expect(store.getState().seekTargetSeconds).toBe(0);

      // A step away from the queued edge target still replaces the queued seek.
      store.getState().seekNominal(1);
      expect(store.getState().seekTargetSeconds).toBeCloseTo(0.04, 9);
      expect(requestSpy.mock.lastCall?.[0]).toBeCloseTo(0.06, 9);
      expect(requestSpy.mock.lastCall?.[1]).toBe(1);
      expect(video.currentTimeSets).toBe(setsBefore + 1);

      // The seeked event starts the latest queued seek, not the one to the edge.
      fireSeeked(store, identityA, video);
      expect(video.currentTimeSets).toBe(setsBefore + 2);
      expect(video.currentTime).toBeCloseTo(0.06, 9);
    });

    it("a pending scrub target at the edge does not absorb an exact step (ADR 022)", () => {
      const store = createPlaybackStore();
      const video = createFakeVideo({ fastSeek: true });
      attachCalibrated(store, video);
      store.getState().seekToPts("5" as Pts);
      settle(store, video, 0.2, 2);
      const setsBefore = video.currentTimeSets;

      // A scrub seek to 0 is issued through fastSeek, which can land on a keyframe away
      // from 0, so a step toward the edge must still send one exact seek to 0.
      store.getState().seekApproximate(0, { scrub: true });
      expect(video.fastSeek).toHaveBeenCalledWith(0);
      requestSpy.mockClear();

      store.getState().seekNominal(-1);
      expect(requestSpy).toHaveBeenCalledWith(0, -1);
      expect(store.getState().seekTargetSeconds).toBe(0);

      // The exact seek was queued behind the running scrub seek, and it assigns currentTime.
      expect(video.currentTimeSets).toBe(setsBefore);
      fireSeeked(store, identityA, video);
      expect(video.currentTimeSets).toBe(setsBefore + 1);
      expect(video.currentTime).toBe(0);

      // The exact seek is now the last request, so a further press at the edge does nothing.
      requestSpy.mockClear();
      store.getState().seekNominal(-1);
      expect(video.currentTimeSets).toBe(setsBefore + 1);
      expect(requestSpy).not.toHaveBeenCalled();
    });

    it("an edge press during playback pauses, dispatches no seek and keeps presentedFrame", async () => {
      const stopSpy = vi.spyOn(scrubAudioController, "stop");
      try {
        const store = createPlaybackStore();
        const video = createFakeVideo();
        attachCalibrated(store, video);
        const presented = store.getState().presentedFrame;

        store.getState().play();
        expect(store.getState().isPlaying).toBe(true);
        expect(video.playCalls).toBe(1);
        const pauseCallsBefore = video.pauseCalls;
        stopSpy.mockClear();

        store.getState().seekNominal(-1);

        expect(store.getState().isPlaying).toBe(false);
        expect(video.pauseCalls).toBe(pauseCallsBefore + 1);
        expect(stopSpy).toHaveBeenCalledTimes(1);
        expect(video.currentTimeSets).toBe(0);
        expect(store.getState().presentedFrame).toBe(presented);
        expect(store.getState().seekTargetSeconds).toBeNull();
        expect(requestSpy).not.toHaveBeenCalled();

        // The pause invalidated the play session, so the resolved play promise does not
        // report playback again.
        await flushAsync();
        expect(store.getState().isPlaying).toBe(false);

        // A paused edge press does not pause the element again.
        store.getState().seekNominal(-1);
        expect(video.pauseCalls).toBe(pauseCallsBefore + 1);
      } finally {
        stopSpy.mockRestore();
      }
    });

    it("clamps to the duration the element reports when it is shorter than the probe duration", () => {
      const store = createPlaybackStore();
      // The probe reports 10.0 s, and the element reports 9.8 s.
      const video = createFakeVideo({ duration: 9.8 });
      attachCalibrated(store, video);
      store.getState().syncBrowserDuration(identityA, video);
      expect(store.getState().runtimeBrowserDurationSeconds).toBe(9.8);

      store.getState().seekToPts("240" as Pts);
      settle(store, video, 9.6, 2);
      const setsBefore = video.currentTimeSets;

      // Ten frames from 9.6 s pass both durations. The target is the duration of the element,
      // which is the position the element reports back when the seek stops at its end.
      store.getState().seekNominal(10);
      expect(video.currentTimeSets).toBe(setsBefore + 1);
      expect(video.currentTime).toBe(9.8);
      expect(store.getState().seekTargetSeconds).toBe(9.8);
      expect(requestSpy).toHaveBeenLastCalledWith(9.8, 1);

      // The element presents its last frame, and the next press is at the edge.
      settle(store, video, 9.76, 3);
      const presented = store.getState().presentedFrame;
      expect(presented?.inferredSourcePts).toBe("244");
      requestSpy.mockClear();

      store.getState().seekNominal(1);
      expect(video.currentTimeSets).toBe(setsBefore + 1);
      expect(store.getState().presentedFrame).toBe(presented);
      expect(store.getState().seekTargetSeconds).toBeNull();
      expect(requestSpy).not.toHaveBeenCalled();
    });

    it("keeps the probe duration as the bound when the element reports a longer duration", () => {
      const store = createPlaybackStore();
      const video = createFakeVideo({ duration: 10.5 });
      attachCalibrated(store, video);
      store.getState().syncBrowserDuration(identityA, video);

      store.getState().seekToPts("240" as Pts);
      settle(store, video, 9.6, 2);

      store.getState().seekNominal(20);
      expect(video.currentTime).toBe(sourceA.approximateDurationSeconds);
    });

    it("known gap without the extent in ticks: a step forward from the real last frame still seeks once to the upper bound", () => {
      const store = createPlaybackStore();
      const video = createFakeVideo();
      attachCalibrated(store, video);

      // Settle on the real last frame of the 10 s source: PTS 249 at 9.96 s.
      store.getState().seekToPts("249" as Pts);
      settle(store, video, 9.96, 2);
      expect(store.getState().presentedFrame?.inferredSourcePts).toBe("249");
      const setsBefore = video.currentTimeSets;

      // The upper bound is the duration (10.0 s), one frame interval after the start of the
      // last frame, so this step is not at the edge and it seeks. In a real element that seek
      // shows the same frame and can produce no RVFC callback (ADR 022), so presentedFrame
      // stays null and the edit actions stay disabled. sourceA reports no videoDurationTicks,
      // so the store cannot find the last frame: ADR 003 lists final-frame boundary discovery
      // as future work. With the extent in ticks the step is at the edge (see "A Step Forward
      // from the Last Frame of the Extent"). This test pins the behaviour without it.
      store.getState().seekNominal(1);
      expect(video.currentTimeSets).toBe(setsBefore + 1);
      expect(video.currentTime).toBe(sourceA.approximateDurationSeconds);
      expect(store.getState().presentedFrame).toBeNull();
      expect(store.getState().seekTargetSeconds).toBe(
        sourceA.approximateDurationSeconds,
      );
      expect(requestSpy).toHaveBeenLastCalledWith(
        sourceA.approximateDurationSeconds,
        1,
      );

      // The seek settles with no frame callback. The next press is at the edge and does
      // nothing, so presentedFrame stays null.
      fireSeeked(store, identityA, video);
      store.getState().seekNominal(1);
      expect(video.currentTimeSets).toBe(setsBefore + 1);
      expect(store.getState().presentedFrame).toBeNull();
    });

    describe("A Step Forward from the Last Frame of the Extent (ADR 026)", () => {
      /** sourceA with its extent in ticks: 250 frames on 1/25, the last one is frame 249. */
      const gridSource: PlaybackSource = {
        ...sourceA,
        videoDurationTicks: "250" as TickCount,
      };
      /** 10 s on 1/90000 at a variable rate, so off the grid. The last tick is PTS 899999. */
      const vfrSource: PlaybackSource = {
        ...sourceA,
        path: "/media/vfr.mp4",
        videoTimeBase: { n: 1, d: 90000 },
        videoDurationTicks: "900000" as TickCount,
        avgFrameRate: { n: 2997, d: 100 },
        rFrameRate: { n: 30, d: 1 },
      };

      function attach(
        source: PlaybackSource,
        video: ReturnType<typeof createFakeVideo>,
        anchor = 0,
      ): { store: PlaybackStore; key: string } {
        const store = createPlaybackStore();
        const key = getSourceRevisionKey(source);
        store.getState().attach(source, video);
        video.readyState = 1;
        store.getState().syncReady(key, video);
        store.getState().syncPresentedFrame(key, anchor, 1, video);
        expect(store.getState().calibrationStatus).toBe("ready");
        return { store, key };
      }

      function settleOn(
        store: PlaybackStore,
        key: string,
        video: ReturnType<typeof createFakeVideo>,
        mediaTime: number,
        presentedFrames: number,
      ): void {
        fireSeeked(store, key, video);
        store.getState().syncPresentedFrame(key, mediaTime, presentedFrames, video);
      }

      it("the known gap is closed: a step forward from the last frame does nothing", () => {
        const video = createFakeVideo();
        const { store, key } = attach(gridSource, video);
        store.getState().seekToPts("249" as Pts);
        settleOn(store, key, video, 9.96, 2);
        const presented = store.getState().presentedFrame;
        const setsBefore = video.currentTimeSets;

        store.getState().seekNominal(1);
        store.getState().seekNominal(10);
        expect(video.currentTimeSets).toBe(setsBefore);
        expect(store.getState().presentedFrame).toBe(presented);
        expect(store.getState().seekTargetSeconds).toBeNull();
        expect(requestSpy).not.toHaveBeenCalled();

        // A step back still moves.
        store.getState().seekNominal(-1);
        expect(video.currentTimeSets).toBe(setsBefore + 1);
        expect(video.currentTime).toBeCloseTo(248.5 / 25, 9);
      });

      it("End then → on the grid, also with an audio lead: the step does nothing", () => {
        for (const lead of [0, 0.5]) {
          const video = createFakeVideo({ duration: lead + 10 });
          const { store, key } = attach(gridSource, video, lead);
          store.getState().syncBrowserDuration(key, video);

          // End goes to the middle of the last frame.
          store.getState().seekToFrameIndex(249);
          expect(video.currentTime).toBeCloseTo(lead + 249.5 / 25, 9);
          // While that seek is pending, a step forward is absorbed by it.
          store.getState().seekNominal(1);
          expect(video.currentTimeSets).toBe(1);

          settleOn(store, key, video, lead + 249 / 25, 2);
          expect(store.getState().presentedFrame?.inferredSourcePts).toBe("249");
          const presented = store.getState().presentedFrame;

          store.getState().seekNominal(1);
          expect(video.currentTimeSets).toBe(1);
          expect(store.getState().presentedFrame).toBe(presented);
          expect(store.getState().seekTargetSeconds).toBeNull();
        }
      });

      it("a step from before the last frame that the end clamps still seeks to the end", () => {
        const video = createFakeVideo();
        const { store, key } = attach(gridSource, video);
        store.getState().seekToPts("245" as Pts);
        settleOn(store, key, video, 9.8, 2);
        const setsBefore = video.currentTimeSets;

        store.getState().seekNominal(10);
        expect(video.currentTimeSets).toBe(setsBefore + 1);
        expect(video.currentTime).toBe(10);
        // The display names the last frame, 249, the frame that arrives, and not frame 250,
        // which holds the end position by the margin and does not exist.
        expect(store.getState().seekTargetSeconds).toBeCloseTo(249 / 25, 9);
        settleOn(store, key, video, 249 / 25, 3);
        expect(store.getState().presentedFrame?.inferredSourcePts).toBe("249");
      });

      describe("a last frame shorter than an interval", () => {
        // 25 fps on 1/1000, an extent of 376 ticks: frames 0 to 9, and frame 9 covers only
        // 360 to 376, less than half an interval.
        const shortSource: PlaybackSource = {
          ...sourceA,
          path: "/media/short.mp4",
          videoTimeBase: { n: 1, d: 1000 },
          videoDurationTicks: "376" as TickCount,
          approximateDurationSeconds: 0.376,
        };

        function attachShort() {
          const video = createFakeVideo({ duration: 0.376, clampToDuration: true });
          const attached = attach(shortSource, video);
          attached.store.getState().syncBrowserDuration(attached.key, video);
          return { ...attached, video };
        }

        it("End goes to frame 9, and a second step forward does nothing", () => {
          const { store, key, video } = attachShort();
          store.getState().seekToFrameIndex(9);
          expect(video.currentTimeSets).toBe(1);
          // The middle of frame 9 lies past the end, so the seek stops at the end.
          expect(video.currentTime).toBe(0.376);
          expect(store.getState().seekTargetSeconds).toBeCloseTo(0.36, 9);
          settleOn(store, key, video, 0.36, 2);
          expect(store.getState().presentedFrame?.inferredSourcePts).toBe("360");

          store.getState().seekNominal(1);
          expect(video.currentTimeSets).toBe(1);
        });

        it("a step forward from frame 8 reaches frame 9, and a step from frame 9 does nothing", () => {
          const { store, key, video } = attachShort();
          store.getState().seekToPts("320" as Pts);
          settleOn(store, key, video, 0.32, 2);
          expect(store.getState().presentedFrame?.inferredSourcePts).toBe("320");

          store.getState().seekNominal(1);
          expect(video.currentTimeSets).toBe(2);
          expect(video.currentTime).toBe(0.376);
          expect(store.getState().seekTargetSeconds).toBeCloseTo(0.36, 9);
          settleOn(store, key, video, 0.36, 3);
          expect(store.getState().presentedFrame?.inferredSourcePts).toBe("360");

          store.getState().seekNominal(1);
          expect(video.currentTimeSets).toBe(2);
        });

        it("a typed frame 9 from frame 8 goes to frame 9", () => {
          const { store, key, video } = attachShort();
          store.getState().seekToPts("320" as Pts);
          settleOn(store, key, video, 0.32, 2);

          store.getState().seekToFrameIndex(9);
          expect(video.currentTimeSets).toBe(2);
          expect(video.currentTime).toBe(0.376);
        });
      });

      it("End then → off the grid, also with an audio lead: the step does nothing", () => {
        for (const lead of [0, 0.5]) {
          const video = createFakeVideo({ duration: lead + 10 });
          const { store, key } = attach(vfrSource, video, lead);
          store.getState().syncBrowserDuration(key, video);

          store.getState().seekToPts("899999" as Pts, EXTENT_END_SEEK_OPTIONS);
          expect(video.currentTime).toBeCloseTo(aimed(lead + 899999 / 90000), 9);
          // The last frame starts before the last tick.
          settleOn(store, key, video, lead + 897030 / 90000, 2);
          expect(store.getState().presentedFrame?.inferredSourcePts).toBe("897030");
          const presented = store.getState().presentedFrame;

          store.getState().seekNominal(1);
          store.getState().seekNominal(10);
          expect(video.currentTimeSets).toBe(1);
          expect(store.getState().presentedFrame).toBe(presented);
          expect(store.getState().seekTargetSeconds).toBeNull();
        }
      });

      it("off the grid, a step from before the last tick that the end clamps still seeks", () => {
        const video = createFakeVideo();
        const { store, key } = attach(vfrSource, video);
        store.getState().seekToPts("898200" as Pts);
        settleOn(store, key, video, 898200 / 90000, 2);
        const setsBefore = video.currentTimeSets;

        // 9.98 s plus one interval passes the end, 10 s, and 9.98 s is before the last tick.
        store.getState().seekNominal(1);
        expect(video.currentTimeSets).toBe(setsBefore + 1);
        expect(video.currentTime).toBe(10);
      });
    });

    it("an element past the upper bound does not step forward, and a step back seeks inside the bounds", () => {
      const store = createPlaybackStore();
      // The probe reports the 10 s video stream, and the element plays the 10.3 s container.
      const video = createFakeVideo({ duration: 10.3 });
      attachCalibrated(store, video);
      store.getState().syncBrowserDuration(identityA, video);

      // Playback ran to the end of the container and shows the last frame.
      video.currentTime = 10.3;
      video.seeking = false;
      store.getState().syncPresentedFrame(identityA, 9.96, 2, video);
      const presented = store.getState().presentedFrame;
      expect(presented?.inferredSourcePts).toBe("249");
      const setsBefore = video.currentTimeSets;

      store.getState().seekNominal(1);
      expect(video.currentTimeSets).toBe(setsBefore);
      expect(video.currentTime).toBe(10.3);
      expect(store.getState().presentedFrame).toBe(presented);
      expect(store.getState().seekTargetSeconds).toBeNull();
      expect(requestSpy).not.toHaveBeenCalled();

      // The step back starts from the frame on screen, 249, not from 10.3 s or from the upper
      // bound, so it seeks to the middle of frame 248 and the picture changes. It displays the
      // nominal start of frame 248.
      store.getState().seekNominal(-1);
      expect(video.currentTimeSets).toBe(setsBefore + 1);
      expect(video.currentTime).toBeCloseTo(9.94, 9);
      expect(store.getState().seekTargetSeconds).toBeCloseTo(9.92, 9);
      expect(requestSpy).toHaveBeenCalledTimes(1);
      expect(requestSpy).toHaveBeenLastCalledWith(video.currentTime, -1);
    });

    it("a calibrated first frame after the origin bounds a step back, and a step back before it does not move forward", () => {
      const store = createPlaybackStore();
      const video = createFakeVideo();
      store.getState().attach(sourceA, video);
      video.readyState = 1;
      store.getState().syncReady(identityA, video);
      // The first frame lies 0.02 s after the start of the timeline, inside the anchor
      // tolerance, so it calibrates.
      store.getState().syncPresentedFrame(identityA, 0.02, 1, video);
      expect(store.getState().calibrationStatus).toBe("ready");
      const firstPresented = store.getState().presentedFrame;

      // The element still stands at the origin, before the first frame. A step back must not
      // seek forward to that frame.
      store.getState().seekNominal(-1);
      store.getState().seekNominal(-3);
      expect(video.currentTimeSets).toBe(0);
      expect(video.currentTime).toBe(0);
      expect(store.getState().presentedFrame).toBe(firstPresented);
      expect(store.getState().seekTargetSeconds).toBeNull();
      expect(requestSpy).not.toHaveBeenCalled();

      // From a later frame, a long step back stops on the first frame.
      store.getState().seekToPts("5" as Pts);
      settle(store, video, 0.22, 2);
      expect(store.getState().presentedFrame?.inferredSourcePts).toBe("5");
      const setsBefore = video.currentTimeSets;

      // The display target counts from the calibrated first frame, the origin from which the
      // presented frame reports its elapsed seconds, so it is 0 and not 0.02.
      store.getState().seekNominal(-10);
      expect(video.currentTimeSets).toBe(setsBefore + 1);
      expect(video.currentTime).toBe(0.02);
      expect(store.getState().seekTargetSeconds).toBe(0);
      expect(requestSpy).toHaveBeenCalledTimes(1);
      expect(requestSpy).toHaveBeenLastCalledWith(0.02, -1);

      // The seek settles on the first frame, and the next step back is at the edge.
      settle(store, video, 0.02, 3);
      const presented = store.getState().presentedFrame;
      expect(presented?.inferredSourcePts).toBe("0");
      requestSpy.mockClear();

      store.getState().seekNominal(-1);
      expect(video.currentTimeSets).toBe(setsBefore + 1);
      expect(video.currentTime).toBe(0.02);
      expect(store.getState().presentedFrame).toBe(presented);
      expect(store.getState().seekTargetSeconds).toBeNull();
      expect(requestSpy).not.toHaveBeenCalled();
    });

    it("a step forward from a position before the calibrated first frame lands on the frame after it", () => {
      const store = createPlaybackStore();
      const video = createFakeVideo();
      store.getState().attach(sourceA, video);
      video.readyState = 1;
      store.getState().syncReady(identityA, video);
      // The first frame lies 0.08 s after the start of the timeline, and the element still
      // stands at the origin.
      store.getState().syncPresentedFrame(identityA, 0.08, 1, video);
      expect(store.getState().calibrationStatus).toBe("ready");

      // The step starts from the first frame, so it reaches frame 1 and not the frame that is
      // already on screen. The target is the middle of frame 1, 0.08 + 1.5 * 0.04 s.
      store.getState().seekNominal(1);
      expect(video.currentTimeSets).toBe(1);
      expect(video.currentTime).toBeCloseTo(0.14, 9);
      expect(requestSpy).toHaveBeenCalledTimes(1);
      expect(requestSpy).toHaveBeenLastCalledWith(video.currentTime, 1);
      // The display target is the nominal start of frame 1, counted from the calibrated first
      // frame: the frame whose PTS the callback then reports. Counted from the start of the
      // timeline, it would lie in frame 3.
      expect(store.getState().seekTargetSeconds).toBeCloseTo(0.04, 9);

      settle(store, video, 0.12, 2);
      expect(store.getState().presentedFrame?.inferredSourcePts).toBe("1");
    });

    // The probe prefers the duration of the video stream, which counts from its first frame.
    // The element duration, when the element reports one, is the same end position.
    it.each([10.08, undefined])(
      "counts the approximate duration from the calibrated first frame (element duration %s)",
      (duration) => {
        const store = createPlaybackStore();
        const video = createFakeVideo({ duration });
        store.getState().attach(sourceA, video);
        video.readyState = 1;
        store.getState().syncReady(identityA, video);
        store.getState().syncBrowserDuration(identityA, video);
        expect(store.getState().runtimeBrowserDurationSeconds).toBe(duration ?? null);
        // The first frame lies 0.08 s after the start of the timeline.
        store.getState().syncPresentedFrame(identityA, 0.08, 1, video);
        expect(store.getState().calibrationStatus).toBe("ready");

        store.getState().seekToPts("240" as Pts);
        settle(store, video, 9.68, 2);
        requestSpy.mockClear();
        const setsBefore = video.currentTimeSets;

        // Twenty frames from PTS 240 pass the end of the stream, which is 0.08 s + 10 s. The
        // display target counts from the calibrated first frame, so it is the 10 s of the stream.
        store.getState().seekNominal(20);
        expect(video.currentTimeSets).toBe(setsBefore + 1);
        expect(video.currentTime).toBe(10.08);
        expect(store.getState().seekTargetSeconds).toBe(10);
        expect(requestSpy).toHaveBeenLastCalledWith(10.08, 1);

        // The element presents the last frame, PTS 249, and the next press is at the edge.
        settle(store, video, 10.04, 3);
        const presented = store.getState().presentedFrame;
        expect(presented?.inferredSourcePts).toBe("249");
        requestSpy.mockClear();

        store.getState().seekNominal(1);
        expect(video.currentTimeSets).toBe(setsBefore + 1);
        expect(store.getState().presentedFrame).toBe(presented);
        expect(store.getState().seekTargetSeconds).toBeNull();
        expect(requestSpy).not.toHaveBeenCalled();
      },
    );

    // ADR 003 does not require the browser media timeline to start at 0. The bounds of a step
    // are positions on that timeline, which is the axis of currentTime.
    describe("On a Browser Timeline That Starts Away from 0", () => {
      /**
       * Attaches a source to an element whose browser media timeline starts at `origin`.
       *
       * React creates the node, so the element reports 0 at attach time; the browser moves
       * currentTime to the start of the timeline when metadata loads, which is the reading
       * syncReady takes. That move counts in currentTimeSets, so a test reads the count after
       * this helper returns.
       */
      function attachAtOrigin(
        store: PlaybackStore,
        origin: number,
        options?: { duration?: number; fastSeek?: boolean; source?: PlaybackSource },
      ): ReturnType<typeof createFakeVideo> {
        const source = options?.source ?? sourceA;
        const video = createFakeVideo({
          duration: options?.duration,
          fastSeek: options?.fastSeek,
        });
        store.getState().attach(source, video);
        video.readyState = 1;
        video.currentTime = origin;
        video.seeking = false;
        store.getState().syncReady(getSourceRevisionKey(source), video);
        return video;
      }

      it("a step back at the origin before the anchor seeks nowhere, and the first frame still calibrates", () => {
        const store = createPlaybackStore();
        const video = attachAtOrigin(store, 5);
        expect(store.getState().calibrationStatus).toBe("calibrating");
        const setsBefore = video.currentTimeSets;

        store.getState().seekNominal(-1);
        expect(video.currentTimeSets).toBe(setsBefore);
        store.getState().seekNominal(-1);
        store.getState().seekNominal(-5);

        expect(video.currentTimeSets).toBe(setsBefore);
        expect(video.currentTime).toBe(5);
        expect(store.getState().seekTargetSeconds).toBeNull();
        expect(requestSpy).not.toHaveBeenCalled();

        // The element never left the start, so the first callback still anchors videoStartPts.
        store.getState().syncPresentedFrame(identityA, 5, 1, video);
        expect(store.getState().calibrationStatus).toBe("ready");
        expect(store.getState().presentedFrame?.inferredSourcePts).toBe("0");
      });

      it("a long step back clamps to the origin, and the next step back does nothing", () => {
        const store = createPlaybackStore();
        const video = attachAtOrigin(store, 5);
        store.getState().syncPresentedFrame(identityA, 5, 1, video);
        expect(store.getState().calibrationStatus).toBe("ready");

        store.getState().seekNominal(1);
        settle(store, video, 5.04, 2);
        store.getState().seekNominal(1);
        settle(store, video, 5.08, 3);
        expect(store.getState().presentedFrame?.inferredSourcePts).toBe("2");
        requestSpy.mockClear();
        const setsBefore = video.currentTimeSets;

        store.getState().seekNominal(-10);
        expect(video.currentTimeSets).toBe(setsBefore + 1);
        expect(video.currentTime).toBe(5);
        expect(store.getState().seekTargetSeconds).toBe(0);
        expect(requestSpy).toHaveBeenCalledTimes(1);
        expect(requestSpy).toHaveBeenLastCalledWith(5, -1);

        // The seek settles on the first frame, and the next step back is at the edge.
        settle(store, video, 5, 4);
        const presented = store.getState().presentedFrame;
        expect(presented?.inferredSourcePts).toBe("0");
        expect(store.getState().seekTargetSeconds).toBeNull();
        requestSpy.mockClear();

        store.getState().seekNominal(-1);
        expect(video.currentTimeSets).toBe(setsBefore + 1);
        expect(video.currentTime).toBe(5);
        expect(store.getState().presentedFrame).toBe(presented);
        expect(store.getState().seekTargetSeconds).toBeNull();
        expect(requestSpy).not.toHaveBeenCalled();
      });

      it("a long step forward clamps to the origin plus the approximate duration, and the next step forward does nothing", () => {
        const store = createPlaybackStore();
        const video = attachAtOrigin(store, 5);
        store.getState().syncPresentedFrame(identityA, 5, 1, video);
        expect(store.getState().calibrationStatus).toBe("ready");

        store.getState().seekToPts("240" as Pts);
        expect(video.currentTime).toBeCloseTo(aimed(14.6), 9);
        settle(store, video, 14.6, 2);
        requestSpy.mockClear();
        const setsBefore = video.currentTimeSets;

        // Twenty frames from elapsed second 9.6 pass the 10 s duration. The bound is browser
        // position 15, not 10.
        store.getState().seekNominal(20);
        expect(video.currentTimeSets).toBe(setsBefore + 1);
        expect(video.currentTime).toBe(15);
        expect(store.getState().seekTargetSeconds).toBe(10);
        expect(requestSpy).toHaveBeenCalledTimes(1);
        expect(requestSpy).toHaveBeenLastCalledWith(15, 1);

        // The element presents the last frame, PTS 249, and the next press is at the edge.
        settle(store, video, 14.96, 3);
        const presented = store.getState().presentedFrame;
        expect(presented?.inferredSourcePts).toBe("249");
        requestSpy.mockClear();

        store.getState().seekNominal(1);
        expect(video.currentTimeSets).toBe(setsBefore + 1);
        expect(video.currentTime).toBe(15);
        expect(store.getState().presentedFrame).toBe(presented);
        expect(store.getState().seekTargetSeconds).toBeNull();
        expect(requestSpy).not.toHaveBeenCalled();
      });

      it("a step forward after playback ran to the end does not move back", () => {
        const store = createPlaybackStore();
        const video = attachAtOrigin(store, 5);
        store.getState().syncPresentedFrame(identityA, 5, 1, video);
        expect(store.getState().calibrationStatus).toBe("ready");

        // Playback runs to the end of the source and shows the last frame.
        store.getState().play();
        video.currentTime = 15;
        video.seeking = false;
        store.getState().syncPresentedFrame(identityA, 14.96, 2, video);
        store.getState().syncEnded(identityA, video);
        expect(store.getState().isPlaying).toBe(false);
        const presented = store.getState().presentedFrame;
        expect(presented?.inferredSourcePts).toBe("249");
        const setsBefore = video.currentTimeSets;

        store.getState().seekNominal(1);
        store.getState().seekNominal(5);

        expect(video.currentTimeSets).toBe(setsBefore);
        expect(video.currentTime).toBe(15);
        expect(store.getState().presentedFrame).toBe(presented);
        expect(store.getState().seekTargetSeconds).toBeNull();
        expect(requestSpy).not.toHaveBeenCalled();
      });

      it("a step forward clamps to a shorter element duration, and the next step forward does nothing", () => {
        const store = createPlaybackStore();
        // The origin plus the probe duration is 15 s, and the element ends at 14.8 s.
        const video = attachAtOrigin(store, 5, { duration: 14.8 });
        store.getState().syncBrowserDuration(identityA, video);
        expect(store.getState().runtimeBrowserDurationSeconds).toBe(14.8);
        store.getState().syncPresentedFrame(identityA, 5, 1, video);
        expect(store.getState().calibrationStatus).toBe("ready");

        store.getState().seekToPts("240" as Pts);
        settle(store, video, 14.6, 2);
        requestSpy.mockClear();
        const setsBefore = video.currentTimeSets;

        store.getState().seekNominal(10);
        expect(video.currentTimeSets).toBe(setsBefore + 1);
        expect(video.currentTime).toBe(14.8);
        expect(store.getState().seekTargetSeconds).toBeCloseTo(9.8, 9);
        expect(requestSpy).toHaveBeenCalledTimes(1);
        expect(requestSpy).toHaveBeenLastCalledWith(14.8, 1);

        // The element presents its last frame, and the next press is at the edge.
        settle(store, video, 14.76, 3);
        const presented = store.getState().presentedFrame;
        expect(presented?.inferredSourcePts).toBe("244");
        requestSpy.mockClear();

        store.getState().seekNominal(1);
        expect(video.currentTimeSets).toBe(setsBefore + 1);
        expect(video.currentTime).toBe(14.8);
        expect(store.getState().presentedFrame).toBe(presented);
        expect(store.getState().seekTargetSeconds).toBeNull();
        expect(requestSpy).not.toHaveBeenCalled();
      });

      it("without a start PTS the origin is the lower bound", () => {
        const store = createPlaybackStore();
        const noStartSource: PlaybackSource = { ...sourceA, videoStartPts: null };
        const video = attachAtOrigin(store, 5, { source: noStartSource });
        expect(store.getState().calibrationStatus).toBe("unavailable");
        // A first frame after the origin does not bound the step, because nothing calibrated it.
        store.getState().syncPresentedFrame(identityA, 5.02, 1, video);
        expect(store.getState().calibrationStatus).toBe("unavailable");

        store.getState().seekNominal(5);
        expect(video.currentTime).toBeCloseTo(5.2, 9);
        fireSeeked(store, identityA, video);
        requestSpy.mockClear();
        const setsBefore = video.currentTimeSets;

        store.getState().seekNominal(-10);
        expect(video.currentTimeSets).toBe(setsBefore + 1);
        expect(video.currentTime).toBe(5);
        expect(store.getState().seekTargetSeconds).toBe(0);
        expect(requestSpy).toHaveBeenCalledTimes(1);
        expect(requestSpy).toHaveBeenLastCalledWith(5, -1);

        // The seek settles at the origin, and the next step back is at the edge.
        fireSeeked(store, identityA, video);
        expect(store.getState().seekTargetSeconds).toBeNull();
        requestSpy.mockClear();

        store.getState().seekNominal(-1);
        expect(video.currentTimeSets).toBe(setsBefore + 1);
        expect(video.currentTime).toBe(5);
        expect(store.getState().seekTargetSeconds).toBeNull();
        expect(requestSpy).not.toHaveBeenCalled();
      });

      it("a calibration that became unavailable no longer bounds the step with its first frame", () => {
        const store = createPlaybackStore();
        const video = attachAtOrigin(store, 5);
        // The first frame lies 0.02 s after the origin.
        store.getState().syncPresentedFrame(identityA, 5.02, 1, video);
        expect(store.getState().calibrationStatus).toBe("ready");
        // A distinct frame that infers the same PTS makes the calibration unavailable (ADR 003).
        store.getState().syncPresentedFrame(identityA, 5.03, 2, video);
        expect(store.getState().calibrationStatus).toBe("unavailable");

        store.getState().seekNominal(5);
        expect(video.currentTime).toBeCloseTo(5.2, 9);
        fireSeeked(store, identityA, video);
        requestSpy.mockClear();
        const setsBefore = video.currentTimeSets;

        // The bound is the origin, not the first frame of the refused calibration.
        store.getState().seekNominal(-10);
        expect(video.currentTimeSets).toBe(setsBefore + 1);
        expect(video.currentTime).toBe(5);
        expect(store.getState().seekTargetSeconds).toBe(0);
        expect(requestSpy).toHaveBeenLastCalledWith(5, -1);
      });

      it("a pending scrub at the origin before the first frame gets one exact seek to the scrub target (ADR 022)", () => {
        const store = createPlaybackStore();
        const video = attachAtOrigin(store, 5, { fastSeek: true });
        // The first frame lies 0.02 s after the origin.
        store.getState().syncPresentedFrame(identityA, 5.02, 1, video);
        expect(store.getState().calibrationStatus).toBe("ready");
        store.getState().seekToPts("5" as Pts);
        settle(store, video, 5.22, 2);
        const setsBefore = video.currentTimeSets;

        // A scrub to elapsed second 0 is issued through fastSeek at the origin.
        store.getState().seekApproximate(0, { scrub: true });
        expect(video.fastSeek).toHaveBeenCalledWith(5);
        requestSpy.mockClear();

        // The step starts from the scrub target, which lies before the first frame. It does not
        // move forward to that frame, and it still sends one exact seek to the scrub target.
        store.getState().seekNominal(-1);
        expect(requestSpy).toHaveBeenCalledTimes(1);
        expect(requestSpy).toHaveBeenLastCalledWith(5, -1);
        expect(store.getState().seekTargetSeconds).toBe(0);
        expect(video.currentTimeSets).toBe(setsBefore);
        fireSeeked(store, identityA, video);
        expect(video.currentTimeSets).toBe(setsBefore + 1);
        expect(video.currentTime).toBe(5);

        // The exact seek is now the last request, so a further press at the edge does nothing.
        requestSpy.mockClear();
        store.getState().seekNominal(-1);
        expect(video.currentTimeSets).toBe(setsBefore + 1);
        expect(requestSpy).not.toHaveBeenCalled();
      });
    });
  });
});

describe("A frame step when WebKit keeps the frame of the seek before (ADR 022)", () => {
  // A native MP4 at 60 fps on a time base of 1/15360: 256 ticks to the frame, an exact grid.
  const tb = { n: 1, d: 15360 };
  const fps60 = { n: 60, d: 1 };
  const source: PlaybackSource = {
    path: "/media/steps.mp4",
    size: 4096,
    mtime: 1795151829,
    videoTimeBase: tb,
    videoStartPts: "0" as Pts,
    avgFrameRate: fps60,
    rFrameRate: fps60,
    approximateDurationSeconds: 10,
  };
  const key = getSourceRevisionKey(source);
  const frameStart = (index: number) => index / 60;
  const frameMiddle = (index: number) => (index + 0.5) / 60;
  const ptsOf = (index: number) => String(index * 256);

  /** A calibrated element that shows frame `index`, reached by an exact seek. */
  function showing(index: number, shown: PlaybackSource = source) {
    const shownKey = getSourceRevisionKey(shown);
    const store = createPlaybackStore();
    const video = createFakeVideo({ duration: 10 });
    store.getState().attach(shown, video);
    video.readyState = 1;
    store.getState().syncReady(shownKey, video);
    store.getState().syncPresentedFrame(shownKey, 0, 1, video);
    store.getState().seekToPts(ptsOf(index) as Pts);
    fireSeeked(store, shownKey, video);
    store.getState().syncPresentedFrame(shownKey, frameStart(index), 2, video);
    expect(store.getState().presentedFrame?.inferredSourcePts).toBe(ptsOf(index));
    return { store, video };
  }

  /**
   * A step from frame `from` by `delta` whose seek WebKit ends on frame `from`: the element
   * reports the new target, and the late callback of frame `from` clears the display target.
   */
  function stepThatKeepsTheFrame(
    from: number,
    delta: number,
    shown: PlaybackSource = source,
  ) {
    const shownKey = getSourceRevisionKey(shown);
    const { store, video } = showing(from, shown);
    store.getState().seekNominal(delta);
    expect(video.currentTime).toBeCloseTo(frameMiddle(from + delta), 9);
    fireSeeked(store, shownKey, video);
    store.getState().syncPresentedFrame(shownKey, frameStart(from), 3, video);
    const state = store.getState();
    expect(state.presentedFrame?.inferredSourcePts).toBe(ptsOf(from));
    expect(state.seekTargetSeconds).toBeNull();
    return { store, video };
  }

  let requestSpy: MockInstance<typeof scrubAudioController.request>;
  let stopSpy: MockInstance<typeof scrubAudioController.stop>;

  beforeEach(() => {
    requestSpy = vi.spyOn(scrubAudioController, "request").mockImplementation(() => {});
    stopSpy = vi.spyOn(scrubAudioController, "stop").mockImplementation(() => {});
  });

  afterEach(() => {
    requestSpy.mockRestore();
    stopSpy.mockRestore();
  });

  it("aims a step back at the frame before the frame of the element, with one seek", () => {
    const { store, video } = stepThatKeepsTheFrame(100, -1);
    const sets = video.currentTimeSets;
    requestSpy.mockClear();

    const outcome = store.getState().seekNominal(-1);

    expect(outcome).toBe("stepped");
    expect(video.currentTimeSets).toBe(sets + 1);
    expect(video.currentTime).toBeCloseTo(frameMiddle(98), 9);
    // The display target and the cue name the frame that the seek shows.
    expect(store.getState().presentedFrame).toBeNull();
    expect(store.getState().seekTargetSeconds).toBeCloseTo(frameStart(98), 9);
    expect(requestSpy).toHaveBeenCalledTimes(1);
    expect(requestSpy.mock.calls[0]?.[0]).toBeCloseTo(frameMiddle(98), 9);
    expect(requestSpy.mock.calls[0]?.[1]).toBe(-1);

    fireSeeked(store, key, video);
    expect(video.currentTimeSets).toBe(sets + 1);
    store.getState().syncPresentedFrame(key, frameStart(98), 4, video);
    expect(store.getState().presentedFrame?.inferredSourcePts).toBe(ptsOf(98));
    expect(store.getState().seekTargetSeconds).toBeNull();

    // The next step goes on from there as usual.
    store.getState().seekNominal(-1);
    expect(video.currentTimeSets).toBe(sets + 2);
    expect(video.currentTime).toBeCloseTo(frameMiddle(97), 9);
  });

  it("aims a step of ten frames back at the frame before the frame of the element", () => {
    const { store, video } = stepThatKeepsTheFrame(100, -10);
    const sets = video.currentTimeSets;

    expect(store.getState().seekNominal(-10)).toBe("stepped");

    expect(video.currentTimeSets).toBe(sets + 1);
    expect(video.currentTime).toBeCloseTo(frameMiddle(89), 9);
    expect(store.getState().seekTargetSeconds).toBeCloseTo(frameStart(89), 9);
  });

  it("stops the cue for a held step back", () => {
    const { store, video } = stepThatKeepsTheFrame(100, -1);
    requestSpy.mockClear();
    stopSpy.mockClear();

    expect(store.getState().seekNominal(-1, { held: true })).toBe("stepped");

    expect(video.currentTime).toBeCloseTo(frameMiddle(98), 9);
    expect(requestSpy).not.toHaveBeenCalled();
    expect(stopSpy).toHaveBeenCalled();
  });

  it("keeps the edge rule for a step forward to the position of the element", () => {
    // The same state forward: frame 100 on screen and the element in frame 101. It is also the
    // state of a video that ends at frame 100 while the audio goes on, where frame 101 does
    // not exist, so the step stays an edge.
    const { store, video } = stepThatKeepsTheFrame(100, 1);
    const sets = video.currentTimeSets;

    expect(store.getState().seekNominal(1)).toBe("edge");

    expect(video.currentTimeSets).toBe(sets);
    expect(store.getState().presentedFrame?.inferredSourcePts).toBe(ptsOf(100));
  });

  it("keeps the edge rule for a typed frame at the position of the element", () => {
    const { store, video } = stepThatKeepsTheFrame(100, -1);
    const sets = video.currentTimeSets;

    store.getState().seekToFrameIndex(99);
    store.getState().seekToFrameIndex(99, { keepPlaying: true });

    expect(video.currentTimeSets).toBe(sets);
  });

  it("keeps the edge rule while the element still seeks", () => {
    // A seek that the store did not send runs to the position of the element, and its frame
    // can still arrive.
    const { store, video } = stepThatKeepsTheFrame(100, -1);
    video.seeking = true;
    const sets = video.currentTimeSets;

    expect(store.getState().seekNominal(-1)).toBe("edge");

    expect(video.currentTimeSets).toBe(sets);
  });

  it("keeps the edge rule at the first frame, and a step forward moves the picture", () => {
    // Frame 1 on screen and the element in frame 0: no frame lies before the frame of the
    // element.
    const { store, video } = stepThatKeepsTheFrame(1, -1);
    const sets = video.currentTimeSets;

    expect(store.getState().seekNominal(-1)).toBe("edge");
    expect(video.currentTimeSets).toBe(sets);
    expect(store.getState().presentedFrame?.inferredSourcePts).toBe(ptsOf(1));

    expect(store.getState().seekNominal(1)).toBe("stepped");
    expect(video.currentTimeSets).toBe(sets + 1);
    expect(video.currentTime).toBeCloseTo(frameMiddle(2), 9);
  });

  it("keeps the edge rule when the frame on screen holds the position of the element", () => {
    // A file that reports 60 fps while its frames are uneven: a frame starts at PTS 15232, in
    // the middle of nominal frame 59, and the element stands at that start. The frame rounds to
    // nominal frame 60, and a step back aims at the middle of 59, its own start.
    const { store, video } = showing(0);
    store.getState().seekToPts("15232" as Pts);
    fireSeeked(store, key, video);
    store.getState().syncPresentedFrame(key, 15232 / 15360, 3, video);
    expect(store.getState().presentedFrame?.inferredSourcePts).toBe("15232");
    expect(video.currentTime).toBeCloseTo(aimed(frameMiddle(59)), 9);
    const sets = video.currentTimeSets;

    expect(store.getState().seekNominal(-1)).toBe("edge");

    expect(video.currentTimeSets).toBe(sets);
    expect(store.getState().presentedFrame?.inferredSourcePts).toBe("15232");
  });

  it("keeps the edge rule for a source that plays through a MediaSource", () => {
    // The same state on the exact grid, with a known anchor and no frame table (ADR 046).
    const live: PlaybackSource = { ...source, mediaSource: true, anchorMediaTime: 0 };
    const { store, video } = stepThatKeepsTheFrame(100, -1, live);
    const sets = video.currentTimeSets;

    expect(store.getState().seekNominal(-1)).toBe("edge");

    expect(video.currentTimeSets).toBe(sets);
  });

  it("aims at the frame before in a native source with a known anchor too (ADR 107)", () => {
    const cut: PlaybackSource = { ...source, anchorMediaTime: 0 };
    const { store, video } = stepThatKeepsTheFrame(100, -1, cut);

    expect(store.getState().seekNominal(-1)).toBe("stepped");

    expect(video.currentTime).toBeCloseTo(frameMiddle(98), 9);
  });

  it("seeks once to a target away from the frame of the element", () => {
    // The picture keeps frame 100 and the element stands in frame 99. A step forward aims at
    // frame 101, which a direct seek reaches.
    const { store, video } = stepThatKeepsTheFrame(100, -1);
    const sets = video.currentTimeSets;

    expect(store.getState().seekNominal(1)).toBe("stepped");

    expect(video.currentTimeSets).toBe(sets + 1);
    expect(video.currentTime).toBeCloseTo(frameMiddle(101), 9);
    fireSeeked(store, key, video);
    expect(video.currentTimeSets).toBe(sets + 1);
  });

  it("steps one frame when the frame on screen holds the position of the element", () => {
    const { store, video } = showing(100);
    const sets = video.currentTimeSets;

    expect(store.getState().seekNominal(-1)).toBe("stepped");

    expect(video.currentTimeSets).toBe(sets + 1);
    expect(video.currentTime).toBeCloseTo(frameMiddle(99), 9);
    fireSeeked(store, key, video);
    expect(video.currentTimeSets).toBe(sets + 1);
  });

  it("steps one frame from the element while the display target is still set", () => {
    // The seek ended without any frame callback: the step counts from the element.
    const { store, video } = showing(100);
    store.getState().seekNominal(-1);
    fireSeeked(store, key, video);
    expect(store.getState().seekTargetSeconds).toBeCloseTo(frameStart(99), 9);
    const sets = video.currentTimeSets;

    expect(store.getState().seekNominal(-1)).toBe("stepped");

    expect(video.currentTimeSets).toBe(sets + 1);
    expect(video.currentTime).toBeCloseTo(frameMiddle(98), 9);
  });
});
