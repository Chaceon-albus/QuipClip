import { describe, expect, it, vi } from "vitest";
import { getSourceRevisionKey } from "@/features/media";
import type { Pts } from "@/types/project";
import { createPlaybackStore } from "./store";
import { aimed } from "./seekTestSupport";
import {
  createFakeVideo,
  flushAsync,
  identityA,
  identityB,
  sourceA,
  sourceB,
} from "./storeTestSupport";
import type { PlaybackMediaElement, PlaybackSource } from "./types";

describe("Playback Store & PTS Presentation Engine", () => {
  describe("Initial State & No-Media No-Op", () => {
    it("initializes with default serializable public state", () => {
      const store = createPlaybackStore();
      const state = store.getState();

      expect(state.presentedFrame).toBeNull();
      expect(state.calibrationStatus).toBe("unavailable");
      expect(state.runtimeBrowserDurationSeconds).toBeNull();
      expect(state.approximateBrowserTimeSeconds).toBeNull();
      expect(state.seekTargetSeconds).toBeNull();
      expect(state.isPlaying).toBe(false);
      expect(state.isAttached).toBe(false);
      expect(state.attachedSourceRevisionKey).toBeNull();
      expect(state.isReady).toBe(false);
      expect(state.error).toBeNull();
    });

    it("safely ignores actions when no media is attached without throwing", () => {
      const store = createPlaybackStore();
      const fakeVideo = createFakeVideo();

      expect(() => {
        store.getState().play();
        store.getState().pause();
        store.getState().togglePlayback();
        store.getState().seekToPts("0" as Pts);
        store.getState().seekNominal(1);
        store.getState().seekNominal(-1);
        store.getState().seekApproximate(1);
        store.getState().syncReady("some-id", fakeVideo);
        store.getState().syncUnready("some-id", fakeVideo);
        store.getState().syncPresentedFrame("some-id", 0.0, 1, fakeVideo);
        store.getState().syncSeeked("some-id", fakeVideo);
        store.getState().syncPlay("some-id", fakeVideo);
        store.getState().syncPause("some-id", fakeVideo);
        store.getState().syncEnded("some-id", fakeVideo);
        store.getState().detach("some-id", fakeVideo);
        store.getState().reset();
      }).not.toThrow();

      expect(store.getState().presentedFrame).toBeNull();
      expect(store.getState().calibrationStatus).toBe("unavailable");
      expect(store.getState().isPlaying).toBe(false);
      expect(store.getState().isAttached).toBe(false);
      expect(store.getState().attachedSourceRevisionKey).toBeNull();
      expect(store.getState().isReady).toBe(false);
      expect(store.getState().error).toBeNull();
    });
  });

  describe("Attachment, Readiness Lifecycle & Source Validation", () => {
    it("attaches unready in calibrating state when videoStartPts exists", () => {
      const store = createPlaybackStore();
      const video = createFakeVideo();

      store.getState().attach(sourceA, video);
      expect(store.getState().isAttached).toBe(true);
      expect(store.getState().attachedSourceRevisionKey).toBe(identityA);
      expect(store.getState().isReady).toBe(false);
      expect(store.getState().calibrationStatus).toBe("calibrating");
      expect(store.getState().presentedFrame).toBeNull();

      // syncReady with matching source and element
      store.getState().syncReady(identityA, video);
      expect(store.getState().isReady).toBe(true);
    });

    it("rejects syncReady with mismatched source identity or mismatched element", () => {
      const store = createPlaybackStore();
      const video1 = createFakeVideo();
      const video2 = createFakeVideo();

      store.getState().attach(sourceA, video1);

      // Mismatched source identity
      store.getState().syncReady(identityB, video1);
      expect(store.getState().isReady).toBe(false);

      // Mismatched element
      store.getState().syncReady(identityA, video2);
      expect(store.getState().isReady).toBe(false);

      // Correct source identity and element
      store.getState().syncReady(identityA, video1);
      expect(store.getState().isReady).toBe(true);
    });

    it("keeps playback attached but makes precise editing unavailable for an invalid videoTimeBase", () => {
      const store = createPlaybackStore();
      const video = createFakeVideo();

      // Non-positive timebase numerator
      store.getState().attach({ ...sourceA, videoTimeBase: { n: 0, d: 25 } }, video);
      expect(store.getState().isAttached).toBe(true);
      expect(store.getState().calibrationStatus).toBe("unavailable");
      store.getState().reset();

      // Non-positive timebase denominator
      store.getState().attach({ ...sourceA, videoTimeBase: { n: 1, d: 0 } }, video);
      expect(store.getState().isAttached).toBe(true);
      expect(store.getState().calibrationStatus).toBe("unavailable");
      store.getState().reset();

      // Fractional timebase component
      store.getState().attach({ ...sourceA, videoTimeBase: { n: 1.5, d: 25 } }, video);
      expect(store.getState().isAttached).toBe(true);
      expect(store.getState().calibrationStatus).toBe("unavailable");
    });

    it("syncUnready clears readiness and playing, and invalidates pending play session", () => {
      const store = createPlaybackStore();
      const video = createFakeVideo();

      store.getState().attach(sourceA, video);
      store.getState().syncReady(identityA, video);
      store.getState().syncPlay(identityA, video);
      expect(store.getState().isPlaying).toBe(true);
      expect(store.getState().isReady).toBe(true);

      // Mismatched syncUnready is ignored
      store.getState().syncUnready(identityB, video);
      expect(store.getState().isReady).toBe(true);
      expect(store.getState().isPlaying).toBe(true);

      // Matching syncUnready
      store.getState().syncUnready(identityA, video);
      expect(store.getState().isReady).toBe(false);
      expect(store.getState().isPlaying).toBe(false);
    });

    it("detach clears attachment, readiness, playing, and calibration", () => {
      const store = createPlaybackStore();
      const video = createFakeVideo();

      store.getState().attach(sourceA, video);
      store.getState().syncReady(identityA, video);
      store.getState().syncPresentedFrame(identityA, 0.0, 1, video);
      expect(store.getState().calibrationStatus).toBe("ready");

      store.getState().detach(identityA, video);
      expect(store.getState().isAttached).toBe(false);
      expect(store.getState().attachedSourceRevisionKey).toBeNull();
      expect(store.getState().isReady).toBe(false);
      expect(store.getState().isPlaying).toBe(false);
      expect(store.getState().calibrationStatus).toBe("unavailable");
      expect(store.getState().presentedFrame).toBeNull();
    });

    it("synchronously derives readiness when attached element readyState >= HAVE_METADATA", () => {
      const store = createPlaybackStore();
      const readyVideo = createFakeVideo({ readyState: 1 });

      store.getState().attach(sourceA, readyVideo);
      expect(store.getState().isAttached).toBe(true);
      expect(store.getState().attachedSourceRevisionKey).toBe(identityA);
      expect(store.getState().isReady).toBe(true);
    });

    it("guards detachment against mismatched element instance or old source identity", () => {
      const store = createPlaybackStore();
      const video1 = createFakeVideo();
      const video2 = createFakeVideo();

      store.getState().attach(sourceA, video1);
      store.getState().syncReady(identityA, video1);

      // Detach called with wrong element
      store.getState().detach(identityA, video2);
      expect(store.getState().isAttached).toBe(true);
      expect(store.getState().attachedSourceRevisionKey).toBe(identityA);
      expect(store.getState().isReady).toBe(true);

      // Detach called with wrong source identity
      store.getState().detach(identityB, video1);
      expect(store.getState().isAttached).toBe(true);
      expect(store.getState().attachedSourceRevisionKey).toBe(identityA);
      expect(store.getState().isReady).toBe(true);
    });

    it("source replacement pauses previous element, clears readiness, and resets calibration", () => {
      const store = createPlaybackStore();
      const video1 = createFakeVideo();
      const video2 = createFakeVideo();

      store.getState().attach(sourceA, video1);
      store.getState().syncReady(identityA, video1);
      store.getState().syncPresentedFrame(identityA, 0.0, 1, video1);
      expect(store.getState().calibrationStatus).toBe("ready");

      // Replace with source B
      store.getState().attach(sourceB, video2);
      expect(video1.pauseCalls).toBe(1);
      expect(store.getState().calibrationStatus).toBe("calibrating");
      expect(store.getState().presentedFrame).toBeNull();
      expect(store.getState().isPlaying).toBe(false);
      expect(store.getState().isAttached).toBe(true);
      expect(store.getState().attachedSourceRevisionKey).toBe(identityB);
      expect(store.getState().isReady).toBe(false);
    });

    it("tracks attachedSourceRevisionKey across attach, detach, and reset", () => {
      const store = createPlaybackStore();
      const video1 = createFakeVideo();
      const video2 = createFakeVideo();

      expect(store.getState().attachedSourceRevisionKey).toBeNull();

      store.getState().attach(sourceA, video1);
      expect(store.getState().attachedSourceRevisionKey).toBe(identityA);

      // Re-attaching same source and element preserves attachedSourceRevisionKey
      store.getState().attach(sourceA, video1);
      expect(store.getState().attachedSourceRevisionKey).toBe(identityA);

      // Guarded detach does not clear attachedSourceRevisionKey
      store.getState().detach(identityB, video1);
      expect(store.getState().attachedSourceRevisionKey).toBe(identityA);
      store.getState().detach(identityA, video2);
      expect(store.getState().attachedSourceRevisionKey).toBe(identityA);

      // Matching detach clears attachedSourceRevisionKey
      store.getState().detach(identityA, video1);
      expect(store.getState().attachedSourceRevisionKey).toBeNull();

      // Replacement updates attachedSourceRevisionKey
      store.getState().attach(sourceA, video1);
      expect(store.getState().attachedSourceRevisionKey).toBe(identityA);
      store.getState().attach(sourceB, video2);
      expect(store.getState().attachedSourceRevisionKey).toBe(identityB);

      // Reset clears attachedSourceRevisionKey
      store.getState().reset();
      expect(store.getState().attachedSourceRevisionKey).toBeNull();
    });
  });

  describe("dismissError", () => {
    it("clears a seek error and keeps the attachment and calibration", () => {
      const store = createPlaybackStore();
      const video = createFakeVideo();

      store.getState().attach(sourceA, video);
      store.getState().syncReady(identityA, video);
      store.getState().syncPresentedFrame(identityA, 0.0, 1, video);
      store.getState().seekToPts("invalid" as Pts);
      expect(store.getState().error).toBe("seekFailed");
      const before = store.getState();

      store.getState().dismissError();

      const after = store.getState();
      expect(after.error).toBeNull();
      expect(after.isAttached).toBe(true);
      expect(after.isReady).toBe(true);
      expect(after.attachedSourceRevisionKey).toBe(identityA);
      expect(after.calibrationStatus).toBe(before.calibrationStatus);
      expect(after.presentedFrame).toBe(before.presentedFrame);
    });

    it("clears the error only while the store still holds the code it names", () => {
      const store = createPlaybackStore({ error: "seekFailed" });
      const listener = vi.fn();
      store.subscribe(listener);

      // A timer of an older notice names a code that the store no longer holds.
      store.getState().dismissError("playbackFailed");
      expect(store.getState().error).toBe("seekFailed");
      expect(listener).not.toHaveBeenCalled();

      store.getState().dismissError("seekFailed");
      expect(store.getState().error).toBeNull();
    });

    it("clears any error when no code is named", () => {
      const store = createPlaybackStore({ error: "playbackFailed" });

      store.getState().dismissError();

      expect(store.getState().error).toBeNull();
    });

    it("does not notify subscribers when no error is set", () => {
      const store = createPlaybackStore();
      const listener = vi.fn();
      store.subscribe(listener);

      store.getState().dismissError();

      expect(listener).not.toHaveBeenCalled();
    });
  });

  describe("Runtime Browser Duration and Approximate Seek", () => {
    it("stores only finite non-negative browser duration", () => {
      const store = createPlaybackStore();
      const video = createFakeVideo({ duration: 12.5 });
      store.getState().attach(sourceA, video);
      store.getState().syncBrowserDuration(identityA, video);
      expect(store.getState().runtimeBrowserDurationSeconds).toBe(12.5);

      video.duration = Infinity;
      store.getState().syncBrowserDuration(identityA, video);
      expect(store.getState().runtimeBrowserDurationSeconds).toBeNull();
    });

    it("seeks approximately without creating or retaining inferred PTS", () => {
      const store = createPlaybackStore();
      const video = createFakeVideo({ duration: 10 });
      store.getState().attach(sourceA, video);
      store.getState().syncReady(identityA, video);
      store.getState().syncPresentedFrame(identityA, 0, 1, video);
      store.getState().syncBrowserDuration(identityA, video);

      store.getState().seekApproximate(20);
      expect(video.currentTime).toBe(10);
      expect(store.getState().presentedFrame).toBeNull();
      expect(store.getState().calibrationStatus).toBe("ready");
    });

    it("rejects invalid approximate seek values", () => {
      const store = createPlaybackStore();
      const video = createFakeVideo();
      store.getState().attach(sourceA, video);
      store.getState().syncReady(identityA, video);

      store.getState().seekApproximate(Number.NaN);
      store.getState().seekApproximate(Infinity);
      store.getState().seekApproximate(-1);
      expect(video.currentTime).toBe(0);
      expect(video.pauseCalls).toBe(0);
    });
  });

  describe("Approximate Browser Time Clock", () => {
    it("stores only a finite non-negative browser time", () => {
      const store = createPlaybackStore();
      const video = createFakeVideo({ initialCurrentTime: 3.5 });
      store.getState().attach(sourceA, video);

      store.getState().syncBrowserTime(identityA, video);
      expect(store.getState().approximateBrowserTimeSeconds).toBe(3.5);

      video.currentTime = Number.NaN;
      store.getState().syncBrowserTime(identityA, video);
      expect(store.getState().approximateBrowserTimeSeconds).toBeNull();

      video.currentTime = 4;
      store.getState().syncBrowserTime(identityA, video);
      expect(store.getState().approximateBrowserTimeSeconds).toBe(4);

      video.currentTime = -1;
      store.getState().syncBrowserTime(identityA, video);
      expect(store.getState().approximateBrowserTimeSeconds).toBeNull();
    });

    it("refuses a write for the wrong revision key or a different element", () => {
      const store = createPlaybackStore();
      const video = createFakeVideo({ initialCurrentTime: 2 });
      const otherVideo = createFakeVideo({ initialCurrentTime: 9 });
      store.getState().attach(sourceA, video);

      store.getState().syncBrowserTime(identityB, video);
      expect(store.getState().approximateBrowserTimeSeconds).toBeNull();

      store.getState().syncBrowserTime(identityA, otherVideo);
      expect(store.getState().approximateBrowserTimeSeconds).toBeNull();

      store.getState().syncBrowserTime(identityA, video);
      expect(store.getState().approximateBrowserTimeSeconds).toBe(2);
    });

    it("skips an identical write, because timeupdate also fires while paused", () => {
      const store = createPlaybackStore();
      const video = createFakeVideo({ initialCurrentTime: 2 });
      store.getState().attach(sourceA, video);
      store.getState().syncBrowserTime(identityA, video);

      const listener = vi.fn();
      const unsubscribe = store.subscribe(listener);

      store.getState().syncBrowserTime(identityA, video);
      store.getState().syncBrowserTime(identityA, video);
      expect(listener).not.toHaveBeenCalled();

      video.currentTime = 2.04;
      store.getState().syncBrowserTime(identityA, video);
      expect(listener).toHaveBeenCalledTimes(1);

      unsubscribe();
    });

    it("nulls the clock on attach, detach and reset", () => {
      const store = createPlaybackStore();
      const video = createFakeVideo({ initialCurrentTime: 2 });

      store.getState().attach(sourceA, video);
      expect(store.getState().approximateBrowserTimeSeconds).toBeNull();

      store.getState().syncBrowserTime(identityA, video);
      expect(store.getState().approximateBrowserTimeSeconds).toBe(2);

      store.getState().detach(identityA, video);
      expect(store.getState().approximateBrowserTimeSeconds).toBeNull();

      const secondVideo = createFakeVideo({ initialCurrentTime: 5 });
      store.getState().attach(sourceA, secondVideo);
      store.getState().syncBrowserTime(identityA, secondVideo);
      expect(store.getState().approximateBrowserTimeSeconds).toBe(5);

      store.getState().reset();
      expect(store.getState().approximateBrowserTimeSeconds).toBeNull();
    });

    // A decode error does not move the clock, so syncUnready must leave it alone.
    it("keeps the clock through syncUnready", () => {
      const store = createPlaybackStore();
      const video = createFakeVideo();
      store.getState().attach(sourceA, video);
      store.getState().syncReady(identityA, video);
      // The element plays past the start of the timeline before it fails to decode
      video.currentTime = 2;
      store.getState().syncBrowserTime(identityA, video);

      store.getState().syncUnready(identityA, video);
      expect(store.getState().approximateBrowserTimeSeconds).toBe(2);
    });

    // The element's own `seeked` event reports the position it reached, exactly as RVFC
    // reports the presented frame instead of seekToPts updating presentedFrame.
    it("does not write the clock from seekApproximate", () => {
      const store = createPlaybackStore();
      const video = createFakeVideo({ duration: 10 });
      store.getState().attach(sourceA, video);
      store.getState().syncReady(identityA, video);
      store.getState().syncBrowserDuration(identityA, video);
      store.getState().syncPresentationUnavailable(identityA, video);

      store.getState().seekApproximate(4);
      expect(video.currentTime).toBe(4);
      expect(store.getState().approximateBrowserTimeSeconds).toBeNull();

      store.getState().syncBrowserTime(identityA, video);
      expect(store.getState().approximateBrowserTimeSeconds).toBe(4);
    });
  });

  describe("Exact Element Guards & Stale Event Rejection", () => {
    it("ignores old element events after same-identity element replacement", () => {
      const store = createPlaybackStore();
      const video1 = createFakeVideo();
      const video2 = createFakeVideo();

      // 1. Attach video1 and mark ready
      store.getState().attach(sourceA, video1);
      store.getState().syncReady(identityA, video1);
      expect(store.getState().isReady).toBe(true);

      // 2. Replace element with video2 under same source identity
      store.getState().attach(sourceA, video2);
      expect(store.getState().isReady).toBe(false);

      // 3. Stale events from video1 must be rejected
      store.getState().syncReady(identityA, video1);
      expect(store.getState().isReady).toBe(false);

      store.getState().syncPlay(identityA, video1);
      expect(store.getState().isPlaying).toBe(false);

      store.getState().syncPresentedFrame(identityA, 1.0, 26, video1);
      expect(store.getState().presentedFrame).toBeNull();

      store.getState().syncPause(identityA, video1);
      store.getState().syncEnded(identityA, video1);
      store.getState().detach(identityA, video1);
      expect(store.getState().isAttached).toBe(true);

      // 4. Mark video2 ready
      store.getState().syncReady(identityA, video2);
      expect(store.getState().isReady).toBe(true);

      // 5. video2 events now work
      store.getState().syncPlay(identityA, video2);
      expect(store.getState().isPlaying).toBe(true);

      store.getState().syncPresentedFrame(identityA, 0.0, 1, video2);
      expect(store.getState().presentedFrame?.inferredSourcePts).toBe("0");
    });
  });

  describe("Synchronous Play Activation & Session Invalidation", () => {
    it("calls video.play() synchronously from togglePlayback() and play() when ready", () => {
      const store = createPlaybackStore();
      const video = createFakeVideo();

      store.getState().attach(sourceA, video);
      // Play should no-op before readiness
      store.getState().play();
      expect(video.playCalls).toBe(0);

      // Mark ready
      store.getState().syncReady(identityA, video);

      store.getState().togglePlayback();
      expect(video.playCalls).toBe(1);
      expect(store.getState().isPlaying).toBe(true);

      store.getState().pause();
      expect(video.pauseCalls).toBe(1);
      expect(store.getState().isPlaying).toBe(false);

      store.getState().play();
      expect(video.playCalls).toBe(2);
    });

    it("handles resolved play promise and maintains isPlaying true", async () => {
      let resolvePlay!: () => void;
      const playPromise = new Promise<void>((res) => {
        resolvePlay = res;
      });

      const video = createFakeVideo({
        playImpl: () => playPromise,
      });

      const store = createPlaybackStore();
      store.getState().attach(sourceA, video);
      store.getState().syncReady(identityA, video);

      store.getState().play();
      expect(store.getState().isPlaying).toBe(true);

      resolvePlay();
      await playPromise;
      await flushAsync();

      expect(store.getState().isPlaying).toBe(true);
      expect(store.getState().error).toBeNull();
    });

    it("catches rejected play promise and sets localized error code", async () => {
      let rejectPlay!: (err: unknown) => void;
      const playPromise = new Promise<void>((_, rej) => {
        rejectPlay = rej;
      });

      const video = createFakeVideo({
        playImpl: () => playPromise,
      });

      const store = createPlaybackStore();
      store.getState().attach(sourceA, video);
      store.getState().syncReady(identityA, video);

      store.getState().play();

      rejectPlay(
        new DOMException("The play() request was rejected.", "NotAllowedError"),
      );
      try {
        await playPromise;
      } catch {
        // Expected promise rejection
      }
      await flushAsync();

      expect(store.getState().isPlaying).toBe(false);
      expect(store.getState().error).toBe("playbackFailed");
    });

    it("invalidates pending play promise on pause()", async () => {
      let rejectPlay!: (err: unknown) => void;
      const playPromise = new Promise<void>((_, rej) => {
        rejectPlay = rej;
      });

      const video = createFakeVideo({
        playImpl: () => playPromise,
      });

      const store = createPlaybackStore();
      store.getState().attach(sourceA, video);
      store.getState().syncReady(identityA, video);

      store.getState().play();

      // Pause immediately
      store.getState().pause();
      expect(store.getState().isPlaying).toBe(false);

      rejectPlay(new DOMException("Interrupted by pause()", "AbortError"));
      try {
        await playPromise;
      } catch {
        // Expected
      }
      await flushAsync();

      expect(store.getState().isPlaying).toBe(false);
      expect(store.getState().error).toBeNull();
    });

    it("invalidates pending play promise on seekNominal()", async () => {
      let resolvePlay1!: () => void;
      const playPromise1 = new Promise<void>((res) => {
        resolvePlay1 = res;
      });

      const video = createFakeVideo({
        playImpl: () => playPromise1,
      });

      const store = createPlaybackStore();
      store.getState().attach(sourceA, video);
      store.getState().syncReady(identityA, video);

      store.getState().play();

      // Nominal seek while play is pending
      store.getState().seekNominal(1);
      expect(store.getState().isPlaying).toBe(false);

      resolvePlay1();
      await playPromise1;
      await flushAsync();

      // Late resolve must NOT resume playing
      expect(store.getState().isPlaying).toBe(false);
    });

    it("handles repeated play calls, ensuring only the latest play session takes effect", async () => {
      let resolvePlay1!: () => void;
      let rejectPlay2!: (err: unknown) => void;

      const playPromise1 = new Promise<void>((res) => {
        resolvePlay1 = res;
      });
      const playPromise2 = new Promise<void>((_, rej) => {
        rejectPlay2 = rej;
      });

      let callCount = 0;
      const video = createFakeVideo({
        playImpl: () => {
          callCount++;
          return callCount === 1 ? playPromise1 : playPromise2;
        },
      });

      const store = createPlaybackStore();
      store.getState().attach(sourceA, video);
      store.getState().syncReady(identityA, video);

      // First play call
      store.getState().play();
      // Second play call
      store.getState().play();

      // First promise resolves later -> ignored because session 1 was superseded
      resolvePlay1();
      await playPromise1;
      await flushAsync();

      expect(store.getState().isPlaying).toBe(true);

      // Second promise rejects -> session 2 is active, so it reports error
      rejectPlay2(new DOMException("Error", "NotAllowedError"));
      try {
        await playPromise2;
      } catch {
        // Expected
      }
      await flushAsync();

      expect(store.getState().isPlaying).toBe(false);
      expect(store.getState().error).toBe("playbackFailed");
    });

    it("clamps nominal seek to approximateDurationSeconds when specified", () => {
      const store = createPlaybackStore();
      const video = createFakeVideo();

      // sourceA has approximateDurationSeconds: 10.0
      store.getState().attach(sourceA, video);
      store.getState().syncReady(identityA, video);
      store.getState().syncPresentationUnavailable(identityA, video);
      // The element moves on after metadata loaded, so the timeline origin stays 0.
      video.currentTime = 9.98;
      video.seeking = false;

      // Seek +10 frames (0.40s) from 9.98s -> 10.38s, clamped to 10.0s
      store.getState().seekNominal(10);
      expect(video.currentTime).toBe(10.0);
    });

    it("handles large PTS values within signed i64 range safely", () => {
      const store = createPlaybackStore();
      const video = createFakeVideo();

      const largeSource: PlaybackSource = {
        path: "/media/large.mp4",
        size: 1000,
        mtime: 1000,
        videoTimeBase: { n: 1, d: 1000 },
        videoStartPts: "1000000000000" as Pts,
      };
      const largeIdentity = getSourceRevisionKey(largeSource);

      store.getState().attach(largeSource, video);
      store.getState().syncReady(largeIdentity, video);

      // Calibrate at 0.0s
      store.getState().syncPresentedFrame(largeIdentity, 0.0, 1, video);
      expect(store.getState().calibrationStatus).toBe("ready");
      expect(store.getState().presentedFrame?.inferredSourcePts).toBe("1000000000000");

      // Seek to PTS 1000000005000 (delta 5000 ticks at 1/1000 = 5.0s)
      store.getState().seekToPts("1000000005000" as Pts);
      expect(video.currentTime).toBeCloseTo(aimed(5.0), 9);
    });

    it("clears error on next successful seek, nominal seek, or source change", async () => {
      const video = createFakeVideo({
        playImpl: () => Promise.reject(new Error("Playback failed")),
      });

      const store = createPlaybackStore();
      store.getState().attach(sourceA, video);
      store.getState().syncReady(identityA, video);
      store.getState().syncPresentedFrame(identityA, 0.0, 1, video);

      // Trigger playback error
      store.getState().play();
      await flushAsync();
      expect(store.getState().error).toBe("playbackFailed");

      // Nominal seek clears error
      store.getState().seekNominal(1);
      expect(store.getState().error).toBeNull();

      // Trigger error again
      store.getState().play();
      await flushAsync();
      expect(store.getState().error).toBe("playbackFailed");

      // PTS seek clears error
      store.getState().seekToPts("25" as Pts);
      expect(store.getState().error).toBeNull();

      // Trigger error again
      store.getState().play();
      await flushAsync();
      expect(store.getState().error).toBe("playbackFailed");

      // Source replacement clears error
      store.getState().attach(sourceB, createFakeVideo());
      expect(store.getState().error).toBeNull();
    });
  });

  describe("Unavailable State Store Writes", () => {
    it("does not write to the store for later callbacks once calibration is unavailable", () => {
      const store = createPlaybackStore();
      const video = createFakeVideo();

      const noStartPtsSource: PlaybackSource = { ...sourceA, videoStartPts: null };
      const identity = getSourceRevisionKey(noStartPtsSource);

      store.getState().attach(noStartPtsSource, video);
      store.getState().syncReady(identity, video);

      const listener = vi.fn();
      const unsubscribe = store.subscribe(listener);

      store.getState().syncPresentedFrame(identity, 0.0, 1, video);
      store.getState().syncPresentedFrame(identity, 0.04, 2, video);
      store.getState().syncPresentedFrame(identity, 0.08, 3, video);

      expect(listener).not.toHaveBeenCalled();
      expect(store.getState().calibrationStatus).toBe("unavailable");
      expect(store.getState().presentedFrame).toBeNull();

      unsubscribe();
    });
  });

  describe("A pause Event After a Play (syncPause)", () => {
    function attachCalibrated(options?: Parameters<typeof createFakeVideo>[0]) {
      const store = createPlaybackStore();
      const video = createFakeVideo(options);
      store.getState().attach(sourceA, video);
      video.readyState = 1;
      store.getState().syncReady(identityA, video);
      store.getState().syncPresentedFrame(identityA, 0.0, 1, video);
      return { store, video };
    }

    it("keeps isPlaying and the play session when the event finds the element playing again", async () => {
      let rejectPlay!: (err: unknown) => void;
      const playPromise = new Promise<void>((_, rej) => {
        rejectPlay = rej;
      });
      const { store, video } = attachCalibrated({ playImpl: () => playPromise });

      // A seek, then play, as Play Segment and the release of a drag do. The `pause` event of
      // the seek arrives after the play.
      store.getState().seekToPts("50" as Pts);
      store.getState().play();
      expect(video.paused).toBe(false);
      store.getState().syncPause(identityA, video);
      expect(store.getState().isPlaying).toBe(true);

      // The session of that play still counts: its failure is reported.
      rejectPlay(
        new DOMException("The element has no supported sources.", "NotSupportedError"),
      );
      try {
        await playPromise;
      } catch {
        // Expected
      }
      await flushAsync();
      expect(store.getState().isPlaying).toBe(false);
      expect(store.getState().error).toBe("playbackFailed");
    });

    it("reports the pause when the event finds the element paused", async () => {
      const { store, video } = attachCalibrated();
      store.getState().play();
      video.pause();
      store.getState().syncPause(identityA, video);
      expect(store.getState().isPlaying).toBe(false);
      // The resolution of the play promise does not report playback again.
      await flushAsync();
      expect(store.getState().isPlaying).toBe(false);
    });

    it("reports the pause for an element that does not report paused, as before", () => {
      const store = createPlaybackStore();
      const video: PlaybackMediaElement = {
        play: () => Promise.resolve(),
        pause: () => {},
        currentTime: 0,
        readyState: 1,
      };
      store.getState().attach(sourceA, video);
      store.getState().syncReady(identityA, video);
      store.getState().play();
      expect(store.getState().isPlaying).toBe(true);
      store.getState().syncPause(identityA, video);
      expect(store.getState().isPlaying).toBe(false);
    });
  });
});
