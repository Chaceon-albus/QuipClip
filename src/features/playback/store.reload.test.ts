import { describe, expect, it, vi } from "vitest";
import {
  APPROXIMATE_SHORTCUT_SEEK_OPTIONS,
  EXTENT_END_SEEK_OPTIONS,
} from "@/components/layout/shortcutCommands";
import { getSourceRevisionKey } from "@/features/media";
import type { Pts, TickCount } from "@/types/project";
import { getDisplayedElapsedSeconds } from "./presentation";
import { scrubAudioController } from "./scrubAudio";
import { createPlaybackStore, type PlaybackStore } from "./store";
import { aimed } from "./seekTestSupport";
import { createFakeVideo, fireSeeked } from "./storeTestSupport";
import type { PlaybackSource } from "./types";

describe("Decode Stall and Reload (decodeStall)", () => {
  /**
   * A join of two parts by stream copy: 20 s at 25 fps on 1/12800, so one frame is 512 ticks and
   * the grid is exact. The second part does not decode in the web view.
   */
  const joined: PlaybackSource = {
    path: "/media/joined.mp4",
    size: 9405735,
    mtime: 1727841000,
    videoTimeBase: { n: 1, d: 12800 },
    videoStartPts: "0" as Pts,
    videoDurationTicks: "256000" as TickCount,
    approximateDurationSeconds: 20,
    avgFrameRate: { n: 25, d: 1 },
    rFrameRate: { n: 25, d: 1 },
  };
  const joinedKey = getSourceRevisionKey(joined);

  /** Another file, for a source change during a stall. */
  const other: PlaybackSource = { ...joined, path: "/media/other.mp4" };
  const otherKey = getSourceRevisionKey(other);

  /** The PTS of a position on the grid of `joined`. */
  const ptsAt = (seconds: number): Pts => String(Math.round(seconds * 12800)) as Pts;

  type FakeVideo = ReturnType<typeof createFakeVideo>;

  /** Loads the metadata of a new element, which is before its first frame callback. */
  function loadMetadata(
    store: PlaybackStore,
    video: FakeVideo,
    source: PlaybackSource = joined,
  ): void {
    video.readyState = 1;
    store.getState().syncReady(getSourceRevisionKey(source), video);
    store.getState().syncBrowserDuration(getSourceRevisionKey(source), video);
  }

  /** Attaches an element, loads its metadata and takes the calibration anchor. */
  function attachCalibrated(
    store: PlaybackStore,
    source: PlaybackSource = joined,
    video: FakeVideo = createFakeVideo({ duration: 20 }),
  ): FakeVideo {
    store.getState().attach(source, video);
    loadMetadata(store, video, source);
    store.getState().syncPresentedFrame(getSourceRevisionKey(source), 0, 1, video);
    expect(store.getState().calibrationStatus).toBe("ready");
    return video;
  }

  /**
   * Lets the element play to `seconds`, and then stalls it there, as an `error` event after a
   * presented frame does. Returns the number of seeks that the element got before the stall.
   */
  function stallAt(store: PlaybackStore, video: FakeVideo, seconds: number): number {
    store.getState().play();
    video.currentTime = seconds;
    video.seeking = false;
    store.getState().syncBrowserTime(joinedKey, video);
    expect(store.getState().syncDecodeStall(joinedKey, video)).toBe(true);
    return video.currentTimeSets;
  }

  /**
   * Replaces the stalled element with a new one for the same source, in the order of the ref
   * callbacks when React replaces a keyed node: the detach of the old element first.
   */
  function replaceElement(store: PlaybackStore, stalled: FakeVideo): FakeVideo {
    const next = createFakeVideo({ duration: 20 });
    store.getState().detach(joinedKey, stalled);
    store.getState().attach(joined, next);
    return next;
  }

  function playhead(store: PlaybackStore): number {
    return getDisplayedElapsedSeconds(
      store.getState(),
      joined.videoStartPts,
      joined.videoTimeBase,
    );
  }

  describe("the stall", () => {
    it("records a stall where a remux window could not read the file (ADR 046)", () => {
      const store = createPlaybackStore();
      const video = attachCalibrated(store);
      video.currentTime = 7;
      video.seeking = false;
      expect(store.getState().syncDecodeStall(joinedKey, video, "read")).toBe(true);
      expect(store.getState().decodeStall).toEqual({ atSeconds: 7, cause: "read" });
    });

    it("pauses the element, drops what waits for it, and keeps the store attached and ready", () => {
      const store = createPlaybackStore();
      const video = attachCalibrated(store);
      const stopSpy = vi.spyOn(scrubAudioController, "stop");
      try {
        // A segment playback whose seek to the In still runs, with a seek queued behind it.
        store.getState().playSegment(ptsAt(8), ptsAt(12));
        expect(store.getState().playbackStop?.phase).toBe("playing");
        expect(video.seeking).toBe(true);
        store.getState().seekToPts(ptsAt(4), { keepPlaying: true });
        const pausesBefore = video.pauseCalls;
        // The element reached the part that does not decode. The fake counts this as a seek.
        video.currentTime = 10.02;
        video.seeking = true;
        const seeksBefore = video.currentTimeSets;
        stopSpy.mockClear();

        expect(store.getState().syncDecodeStall(joinedKey, video)).toBe(true);

        const state = store.getState();
        expect(state.decodeStall).toEqual({ atSeconds: 10.02 });
        expect(state.presentedFrame).toBeNull();
        expect(state.isPlaying).toBe(false);
        expect(state.playbackStop).toBeNull();
        expect(state.seekTargetSeconds).toBeNull();
        expect(state.hasDeferredNavigation).toBe(false);
        expect(state.isAttached).toBe(true);
        expect(state.isReady).toBe(true);
        expect(state.attachedSourceRevisionKey).toBe(joinedKey);
        expect(state.reloadGeneration).toBe(0);
        // The playhead shows where the element stopped.
        expect(state.approximateBrowserTimeSeconds).toBe(10.02);
        expect(playhead(store)).toBe(10.02);
        expect(video.pauseCalls).toBe(pausesBefore + 1);
        expect(stopSpy).toHaveBeenCalled();

        // The queued seek is gone: the end of the running seek starts nothing.
        video.seeking = false;
        store.getState().syncSeeked(joinedKey, video);
        expect(video.currentTimeSets).toBe(seeksBefore);
      } finally {
        stopSpy.mockRestore();
      }
    });

    it("changes nothing on a second call for the same stall", () => {
      const store = createPlaybackStore();
      const video = attachCalibrated(store);
      stallAt(store, video, 10.02);
      const stall = store.getState().decodeStall;
      video.currentTime = 10.5;
      expect(store.getState().syncDecodeStall(joinedKey, video)).toBe(true);
      expect(store.getState().decodeStall).toBe(stall);
    });

    it("ends with a loss of readiness, which also drops a request of the reload", () => {
      const store = createPlaybackStore();
      const video = attachCalibrated(store);
      stallAt(store, video, 10.02);
      store.getState().seekToPts(ptsAt(15));
      store.getState().syncUnready(joinedKey, video);
      expect(store.getState().decodeStall).toBeNull();
      expect(store.getState().seekTargetSeconds).toBeNull();

      // The element that replaces it gets no request.
      const next = replaceElement(store, video);
      loadMetadata(store, next);
      expect(store.getState().hasDeferredNavigation).toBe(false);
    });

    it("refuses an element or a source that is not attached, and an element that is not ready", () => {
      const store = createPlaybackStore();
      const video = attachCalibrated(store);
      const stranger = createFakeVideo();
      expect(store.getState().syncDecodeStall(joinedKey, stranger)).toBe(false);
      expect(store.getState().syncDecodeStall(otherKey, video)).toBe(false);
      expect(store.getState().decodeStall).toBeNull();

      const unready = createPlaybackStore();
      const fresh = createFakeVideo();
      unready.getState().attach(joined, fresh);
      expect(unready.getState().syncDecodeStall(joinedKey, fresh)).toBe(false);
      expect(unready.getState().decodeStall).toBeNull();
    });

    it("ignores the late frame callbacks, seeked, play and timeupdate events of the stalled element", () => {
      const store = createPlaybackStore();
      const video = attachCalibrated(store);
      stallAt(store, video, 10.02);
      store.getState().seekToPts(ptsAt(15));
      expect(store.getState().seekTargetSeconds).toBe(15);

      store.getState().syncPresentedFrame(joinedKey, 9.96, 2, video);
      expect(store.getState().presentedFrame).toBeNull();
      fireSeeked(store, joinedKey, video);
      expect(store.getState().seekTargetSeconds).toBe(15);
      expect(store.getState().presentedFrame).toBeNull();
      video.paused = false;
      store.getState().syncPlay(joinedKey, video);
      expect(store.getState().isPlaying).toBe(false);
      video.currentTime = 11;
      store.getState().syncBrowserTime(joinedKey, video);
      expect(store.getState().approximateBrowserTimeSeconds).toBe(10.02);
    });
  });

  describe("requests during the stall", () => {
    it("never writes currentTime on the stalled element, and raises the generation once", () => {
      const store = createPlaybackStore();
      const video = attachCalibrated(
        store,
        joined,
        createFakeVideo({ duration: 20, fastSeek: true }),
      );
      const seeks = stallAt(store, video, 10.02);

      store.getState().seekToPts(ptsAt(15));
      expect(store.getState().reloadGeneration).toBe(1);
      expect(store.getState().seekTargetSeconds).toBe(15);

      // The latest request wins, and no request raises the generation again.
      store.getState().seekApproximate(3);
      expect(store.getState().seekTargetSeconds).toBe(3);
      store.getState().seekToPts(ptsAt(6), { scrub: true });
      expect(store.getState().seekTargetSeconds).toBe(6);
      store.getState().seekApproximate(7, { scrub: true });
      expect(store.getState().seekTargetSeconds).toBe(7);
      store.getState().seekToFrameIndex(125);
      expect(store.getState().seekTargetSeconds).toBe(5);
      store.getState().seekApproximate(18, APPROXIMATE_SHORTCUT_SEEK_OPTIONS);
      expect(store.getState().seekTargetSeconds).toBe(18);
      store.getState().seekToPts(ptsAt(19.96), EXTENT_END_SEEK_OPTIONS);
      expect(store.getState().seekTargetSeconds).toBeCloseTo(19.96, 9);

      expect(store.getState().reloadGeneration).toBe(1);
      expect(video.currentTimeSets).toBe(seeks);
      expect(video.fastSeek).not.toHaveBeenCalled();
      expect(store.getState().presentedFrame).toBeNull();
      expect(store.getState().error).toBeNull();
      expect(store.getState().decodeStall).not.toBeNull();
    });

    it("does nothing for play, Play Segment and a frame step", () => {
      const store = createPlaybackStore();
      const video = attachCalibrated(store);
      const seeks = stallAt(store, video, 10.02);
      const playCalls = video.playCalls;

      store.getState().play();
      store.getState().togglePlayback();
      store.getState().playSegment(ptsAt(2), ptsAt(4));
      store.getState().seekNominal(1);
      store.getState().seekNominal(-10, { held: true });

      expect(video.playCalls).toBe(playCalls);
      expect(video.currentTimeSets).toBe(seeks);
      const state = store.getState();
      expect(state.isPlaying).toBe(false);
      expect(state.playbackStop).toBeNull();
      expect(state.seekTargetSeconds).toBeNull();
      expect(state.reloadGeneration).toBe(0);
      expect(state.decodeStall).toEqual({ atSeconds: 10.02 });
    });
  });

  describe("the reload", () => {
    it("keeps the request through the detach and the attach of the same source, and runs it at the anchor", () => {
      const store = createPlaybackStore();
      const stalled = attachCalibrated(store);
      stallAt(store, stalled, 10.02);
      store.getState().seekToPts(ptsAt(15));

      store.getState().detach(joinedKey, stalled);
      expect(store.getState().isAttached).toBe(false);
      expect(store.getState().decodeStall).toBeNull();
      expect(store.getState().seekTargetSeconds).toBe(15);

      const next = createFakeVideo({ duration: 20 });
      store.getState().attach(joined, next);
      expect(store.getState().calibrationStatus).toBe("calibrating");
      expect(store.getState().decodeStall).toBeNull();
      expect(store.getState().seekTargetSeconds).toBe(15);
      expect(store.getState().hasDeferredNavigation).toBe(false);
      expect(store.getState().reloadGeneration).toBe(1);

      // The request waits for the metadata, and then for the anchor, as a deferred seek does.
      loadMetadata(store, next);
      expect(store.getState().hasDeferredNavigation).toBe(true);
      expect(store.getState().seekTargetSeconds).toBe(15);
      expect(next.currentTimeSets).toBe(0);

      store.getState().syncPresentedFrame(joinedKey, 0, 1, next);
      expect(store.getState().calibrationStatus).toBe("ready");
      expect(store.getState().hasDeferredNavigation).toBe(false);
      expect(next.currentTimeSets).toBe(1);
      expect(next.currentTime).toBe(aimed(15));
      expect(store.getState().seekTargetSeconds).toBe(15);

      fireSeeked(store, joinedKey, next);
      store.getState().syncPresentedFrame(joinedKey, 15, 2, next);
      expect(store.getState().presentedFrame?.inferredSourcePts).toBe(ptsAt(15));
      expect(store.getState().seekTargetSeconds).toBeNull();
      // The stalled element got nothing.
      expect(stalled.currentTime).toBe(10.02);
    });

    it("keeps the request when StrictMode detaches and attaches the new element again", () => {
      const store = createPlaybackStore();
      const stalled = attachCalibrated(store);
      stallAt(store, stalled, 10.02);
      store.getState().seekToPts(ptsAt(15));
      const next = replaceElement(store, stalled);

      // React in StrictMode detaches the ref of a node that it has just placed, and attaches it
      // again, before the metadata of the element loads.
      store.getState().detach(joinedKey, next);
      expect(store.getState().seekTargetSeconds).toBe(15);
      store.getState().attach(joined, next);
      expect(store.getState().seekTargetSeconds).toBe(15);
      expect(store.getState().reloadGeneration).toBe(1);

      loadMetadata(store, next);
      expect(store.getState().hasDeferredNavigation).toBe(true);
      store.getState().syncPresentedFrame(joinedKey, 0, 1, next);
      expect(next.currentTimeSets).toBe(1);
      expect(next.currentTime).toBe(aimed(15));
      expect(store.getState().seekTargetSeconds).toBe(15);
    });

    it("drops the request when the new element leaves and another source attaches", () => {
      const store = createPlaybackStore();
      const stalled = attachCalibrated(store);
      stallAt(store, stalled, 10.02);
      store.getState().seekToPts(ptsAt(15));
      const next = replaceElement(store, stalled);
      store.getState().detach(joinedKey, next);

      const another = createFakeVideo({ duration: 20 });
      store.getState().attach(other, another);
      expect(store.getState().seekTargetSeconds).toBeNull();
      loadMetadata(store, another, other);
      expect(store.getState().hasDeferredNavigation).toBe(false);
      store.getState().syncPresentedFrame(otherKey, 0, 1, another);
      expect(another.currentTimeSets).toBe(0);
    });

    it("drops a target in the anchor frame, which is on screen", () => {
      const store = createPlaybackStore();
      const stalled = attachCalibrated(store);
      stallAt(store, stalled, 10.02);
      // A click inside the first frame.
      store.getState().seekToPts(ptsAt(0.02));
      expect(store.getState().seekTargetSeconds).toBe(0.02);

      const next = replaceElement(store, stalled);
      loadMetadata(store, next);
      store.getState().syncPresentedFrame(joinedKey, 0, 1, next);

      expect(next.currentTimeSets).toBe(0);
      expect(store.getState().seekTargetSeconds).toBeNull();
      expect(store.getState().presentedFrame?.inferredSourcePts).toBe("0");
    });

    it("goes to a typed frame with one seek at the anchor", () => {
      const store = createPlaybackStore();
      const stalled = attachCalibrated(store);
      stallAt(store, stalled, 10.02);
      store.getState().seekToFrameIndex(375);
      expect(store.getState().seekTargetSeconds).toBe(15);

      const next = replaceElement(store, stalled);
      loadMetadata(store, next);
      store.getState().syncPresentedFrame(joinedKey, 0, 1, next);

      // The middle of frame 375.
      expect(next.currentTimeSets).toBe(1);
      expect(next.currentTime).toBeCloseTo(15.02, 9);
      expect(store.getState().seekTargetSeconds).toBe(15);
    });

    it("runs the request on the approximate path when the anchor wait ends with no frame", () => {
      const store = createPlaybackStore();
      const stalled = attachCalibrated(store);
      stallAt(store, stalled, 10.02);
      store.getState().seekToPts(ptsAt(15));

      const next = replaceElement(store, stalled);
      loadMetadata(store, next);
      expect(store.getState().hasDeferredNavigation).toBe(true);
      store.getState().syncPresentationUnavailable(joinedKey, next);

      expect(store.getState().calibrationStatus).toBe("unavailable");
      expect(next.currentTimeSets).toBe(1);
      expect(next.currentTime).toBe(15);
      fireSeeked(store, joinedKey, next);
      expect(store.getState().seekTargetSeconds).toBeNull();
    });

    it("runs the request at once on a source that cannot calibrate", () => {
      const noStart: PlaybackSource = { ...joined, videoStartPts: null };
      const key = getSourceRevisionKey(noStart);
      const store = createPlaybackStore();
      const stalled = createFakeVideo({ duration: 20 });
      store.getState().attach(noStart, stalled);
      loadMetadata(store, stalled, noStart);
      store.getState().syncPresentedFrame(key, 0, 1, stalled);
      expect(store.getState().calibrationStatus).toBe("unavailable");
      stalled.currentTime = 10.02;
      stalled.seeking = false;
      expect(store.getState().syncDecodeStall(key, stalled)).toBe(true);

      // The ruler of such a source seeks on the approximate clock.
      store.getState().seekApproximate(12);
      expect(store.getState().reloadGeneration).toBe(1);
      expect(store.getState().seekTargetSeconds).toBe(12);

      const next = createFakeVideo({ duration: 20 });
      store.getState().detach(key, stalled);
      store.getState().attach(noStart, next);
      expect(next.currentTimeSets).toBe(0);
      loadMetadata(store, next, noStart);

      expect(store.getState().hasDeferredNavigation).toBe(false);
      expect(next.currentTimeSets).toBe(1);
      expect(next.currentTime).toBe(12);
    });

    it("does not reload by itself when the reloaded element stalls again", () => {
      const store = createPlaybackStore();
      const stalled = attachCalibrated(store);
      stallAt(store, stalled, 10.02);
      store.getState().seekToPts(ptsAt(12));
      const next = replaceElement(store, stalled);
      loadMetadata(store, next);
      store.getState().syncPresentedFrame(joinedKey, 0, 1, next);
      expect(next.currentTime).toBe(aimed(12));
      expect(store.getState().reloadGeneration).toBe(1);

      // The seek went into the part that does not decode.
      next.seeking = false;
      expect(store.getState().syncDecodeStall(joinedKey, next)).toBe(true);
      expect(store.getState().decodeStall).toEqual({ atSeconds: aimed(12) });
      expect(store.getState().seekTargetSeconds).toBeNull();
      expect(store.getState().reloadGeneration).toBe(1);

      // Only the next seek of the user reloads, once.
      store.getState().seekToPts(ptsAt(3));
      store.getState().seekToPts(ptsAt(4));
      expect(store.getState().reloadGeneration).toBe(2);
    });

    it("clears the stall and the request when another source attaches", () => {
      const store = createPlaybackStore();
      const stalled = attachCalibrated(store);
      stallAt(store, stalled, 10.02);
      store.getState().seekToPts(ptsAt(15));

      store.getState().detach(joinedKey, stalled);
      const next = createFakeVideo({ duration: 20 });
      store.getState().attach(other, next);
      expect(store.getState().decodeStall).toBeNull();
      expect(store.getState().seekTargetSeconds).toBeNull();
      loadMetadata(store, next, other);
      expect(store.getState().hasDeferredNavigation).toBe(false);
      store.getState().syncPresentedFrame(otherKey, 0, 1, next);
      expect(next.currentTimeSets).toBe(0);
      expect(store.getState().seekTargetSeconds).toBeNull();
    });

    it("clears the stall and the request when another source attaches before the detach", () => {
      const store = createPlaybackStore();
      const stalled = attachCalibrated(store);
      stallAt(store, stalled, 10.02);
      store.getState().seekToPts(ptsAt(15));

      const next = createFakeVideo({ duration: 20 });
      store.getState().attach(other, next);
      store.getState().detach(joinedKey, stalled);
      expect(store.getState().isAttached).toBe(true);
      expect(store.getState().decodeStall).toBeNull();
      expect(store.getState().seekTargetSeconds).toBeNull();
      loadMetadata(store, next, other);
      expect(store.getState().hasDeferredNavigation).toBe(false);
    });

    it("keeps nothing when the stalled element leaves with no reload, as when the video closes", () => {
      const store = createPlaybackStore();
      const stalled = attachCalibrated(store);
      stallAt(store, stalled, 10.02);
      store.getState().detach(joinedKey, stalled);
      expect(store.getState().decodeStall).toBeNull();

      // The same file opens again later: a new element with no request.
      const next = createFakeVideo({ duration: 20 });
      store.getState().attach(joined, next);
      loadMetadata(store, next);
      expect(store.getState().hasDeferredNavigation).toBe(false);
      expect(store.getState().seekTargetSeconds).toBeNull();
      expect(store.getState().reloadGeneration).toBe(0);
    });

    it("clears the stall and the request on a reset, and keeps the count", () => {
      const store = createPlaybackStore();
      const stalled = attachCalibrated(store);
      stallAt(store, stalled, 10.02);
      store.getState().seekToPts(ptsAt(15));
      store.getState().reset();
      expect(store.getState().decodeStall).toBeNull();
      expect(store.getState().seekTargetSeconds).toBeNull();
      // The count only goes up, so a key of the elements is never used twice.
      expect(store.getState().reloadGeneration).toBe(1);

      const next = createFakeVideo({ duration: 20 });
      store.getState().attach(joined, next);
      loadMetadata(store, next);
      expect(store.getState().hasDeferredNavigation).toBe(false);
    });

    it("lets a failed request drop the request of the reload, and still reloads at the start", () => {
      const store = createPlaybackStore();
      const stalled = attachCalibrated(store);
      const seeks = stallAt(store, stalled, 10.02);
      store.getState().seekToPts(ptsAt(15));
      store.getState().seekToPts("not a pts" as Pts);
      expect(store.getState().error).toBe("seekFailed");
      expect(store.getState().seekTargetSeconds).toBeNull();
      expect(stalled.currentTimeSets).toBe(seeks);
      expect(store.getState().reloadGeneration).toBe(1);

      const next = replaceElement(store, stalled);
      loadMetadata(store, next);
      expect(store.getState().hasDeferredNavigation).toBe(false);
      store.getState().syncPresentedFrame(joinedKey, 0, 1, next);
      expect(next.currentTimeSets).toBe(0);
    });

    it("adds the steps pressed while the new element calibrates to the request", () => {
      const store = createPlaybackStore();
      const stalled = attachCalibrated(store);
      stallAt(store, stalled, 10.02);
      store.getState().seekToPts(ptsAt(4));
      const next = replaceElement(store, stalled);
      loadMetadata(store, next);

      // The step buttons are enabled again, and the steps defer as before the anchor.
      store.getState().seekNominal(2);
      expect(store.getState().seekTargetSeconds).toBeCloseTo(4.08, 9);
      store.getState().syncPresentedFrame(joinedKey, 0, 1, next);
      expect(next.currentTimeSets).toBe(1);
      expect(next.currentTime).toBeCloseTo(4.1, 9);
    });
  });

  describe("an error of the new element before its metadata", () => {
    it("drops the reload and its target, so a later element of the same source starts at its anchor", () => {
      const store = createPlaybackStore();
      const stalled = attachCalibrated(store);
      stallAt(store, stalled, 10.02);
      store.getState().seekToPts(ptsAt(4));
      const next = replaceElement(store, stalled);

      // The new element fails before its metadata: the pane reports it unready, then React
      // detaches it.
      store.getState().syncUnready(joinedKey, next);
      store.getState().detach(joinedKey, next);
      expect(store.getState().seekTargetSeconds).toBeNull();
      expect(store.getState().hasDeferredNavigation).toBe(false);

      const later = createFakeVideo({ duration: 20 });
      store.getState().attach(joined, later);
      loadMetadata(store, later);
      store.getState().syncPresentedFrame(joinedKey, 0, 1, later);
      expect(later.currentTimeSets).toBe(0);
    });
  });

  describe("a new import of the open file during the stall", () => {
    it("raises the generation once, and the new element loads at the start", () => {
      const store = createPlaybackStore();
      const stalled = attachCalibrated(store);
      stallAt(store, stalled, 10.02);

      store.getState().reloadStalledPreview(otherKey);
      expect(store.getState().reloadGeneration).toBe(0);
      store.getState().reloadStalledPreview(joinedKey);
      expect(store.getState().reloadGeneration).toBe(1);
      store.getState().reloadStalledPreview(joinedKey);
      expect(store.getState().reloadGeneration).toBe(1);

      const next = replaceElement(store, stalled);
      expect(store.getState().decodeStall).toBeNull();
      loadMetadata(store, next);
      expect(store.getState().hasDeferredNavigation).toBe(false);
      expect(store.getState().seekTargetSeconds).toBeNull();
      store.getState().syncPresentedFrame(joinedKey, 0, 1, next);
      expect(next.currentTimeSets).toBe(0);
    });

    it("keeps the request of a seek that comes after it, with no second raise", () => {
      const store = createPlaybackStore();
      const stalled = attachCalibrated(store);
      stallAt(store, stalled, 10.02);
      store.getState().reloadStalledPreview(joinedKey);
      store.getState().seekToPts(ptsAt(15));
      expect(store.getState().reloadGeneration).toBe(1);

      const next = replaceElement(store, stalled);
      loadMetadata(store, next);
      store.getState().syncPresentedFrame(joinedKey, 0, 1, next);
      expect(next.currentTime).toBe(aimed(15));
    });

    it("does nothing without a stall", () => {
      const store = createPlaybackStore();
      attachCalibrated(store);
      store.getState().reloadStalledPreview(joinedKey);
      expect(store.getState().reloadGeneration).toBe(0);
    });
  });
});

describe("The replacement of the element for a new audio stream (ADR 070)", () => {
  /**
   * A Matroska file of 240 s at 25 fps on 1/1000, played through remux windows (ADR 046). One
   * frame is 40 ticks. The anchor is known, so the calibration is ready at the metadata.
   */
  const mkv: PlaybackSource = {
    path: "/media/two-tracks.mkv",
    size: 52428800,
    mtime: 1732600000,
    videoTimeBase: { n: 1, d: 1000 },
    videoStartPts: "0" as Pts,
    videoDurationTicks: "240000" as TickCount,
    approximateDurationSeconds: 240,
    avgFrameRate: { n: 25, d: 1 },
    rFrameRate: { n: 25, d: 1 },
    mediaSource: true,
    anchorMediaTime: 0,
  };
  const key = getSourceRevisionKey(mkv);
  const otherKey = getSourceRevisionKey({ ...mkv, path: "/media/other.mkv" });

  type FakeVideo = ReturnType<typeof createFakeVideo>;

  /** Attaches an element of `source` and loads its metadata. */
  function attachLoaded(
    store: PlaybackStore,
    source: PlaybackSource = mkv,
    video: FakeVideo = createFakeVideo({ duration: 240 }),
  ): FakeVideo {
    store.getState().attach(source, video);
    video.readyState = 1;
    store.getState().syncReady(getSourceRevisionKey(source), video);
    return video;
  }

  /** Shows the frame at `seconds` after a seek to it: the confirmed frame of the playhead. */
  function showFrameAt(store: PlaybackStore, video: FakeVideo, seconds: number): void {
    store.getState().seekToPts(String(Math.round(seconds * 1000)) as Pts);
    fireSeeked(store, key, video);
    store.getState().syncPresentedFrame(key, seconds, 2, video);
  }

  /** The detach of the old element and the attach of the new one, as React replaces a node. */
  function replaceWith(store: PlaybackStore, old: FakeVideo): FakeVideo {
    store.getState().detach(key, old);
    const next = createFakeVideo({ duration: 240 });
    store.getState().attach(mkv, next);
    return next;
  }

  it("replaces a ready element with no stall, and goes back to the confirmed frame", () => {
    const store = createPlaybackStore();
    const video = attachLoaded(store);
    showFrameAt(store, video, 12);
    expect(store.getState().presentedFrame?.inferredSourcePts).toBe("12000");
    expect(store.getState().seekTargetSeconds).toBeNull();

    store.getState().replacePreviewElement(key);
    let state = store.getState();
    expect(state.reloadGeneration).toBe(1);
    expect(state.isRecalibrating).toBe(true);
    expect(state.decodeStall).toBeNull();
    expect(state.presentedFrame).toBeNull();
    // The playhead stays on the start of the frame.
    expect(state.seekTargetSeconds).toBe(12);
    // The old element is retired: its events belong to nobody, and the transport waits.
    expect(state.isRetiredElement(key, video)).toBe(true);
    expect(state.refusesTransportForReload()).toBe(true);
    const sets = video.currentTimeSets;
    store.getState().syncPresentedFrame(key, 12.04, 3, video);
    expect(store.getState().presentedFrame).toBeNull();

    const next = replaceWith(store, video);
    expect(store.getState().isRecalibrating).toBe(true);
    expect(store.getState().seekTargetSeconds).toBe(12);
    next.readyState = 1;
    store.getState().syncReady(key, next);
    state = store.getState();
    // The anchor of the new element is known, so its request runs at its metadata.
    expect(state.isRecalibrating).toBe(false);
    expect(state.calibrationStatus).toBe("ready");
    expect(next.currentTimeSets).toBe(1);
    expect(next.currentTime).toBe(aimed(12));
    expect(next.playCalls).toBe(0);
    expect(video.currentTimeSets).toBe(sets);
    fireSeeked(store, key, next);
    store.getState().syncPresentedFrame(key, 12, 1, next);
    expect(store.getState().presentedFrame?.inferredSourcePts).toBe("12000");
  });

  it("stops a playback, which does not start again on the new element", () => {
    const store = createPlaybackStore();
    const video = attachLoaded(store);
    showFrameAt(store, video, 12);
    store.getState().play();
    store.getState().syncPlay(key, video);
    video.currentTime = 12.05;
    video.seeking = false;
    store.getState().syncPresentedFrame(key, 12.04, 3, video);
    expect(store.getState().isPlaying).toBe(true);
    const pauses = video.pauseCalls;

    store.getState().replacePreviewElement(key);
    expect(store.getState().isPlaying).toBe(false);
    expect(video.pauseCalls).toBe(pauses + 1);
    expect(store.getState().seekTargetSeconds).toBeCloseTo(12.04, 9);

    const next = replaceWith(store, video);
    next.readyState = 1;
    store.getState().syncReady(key, next);
    expect(next.currentTime).toBeCloseTo(aimed(12.04), 9);
    expect(next.playCalls).toBe(0);
    expect(store.getState().isPlaying).toBe(false);
  });

  it("goes back to the target of a seek that is pending", () => {
    const store = createPlaybackStore();
    const video = attachLoaded(store);
    showFrameAt(store, video, 12);
    store.getState().seekToPts("30000" as Pts);
    expect(store.getState().seekTargetSeconds).toBe(30);

    store.getState().replacePreviewElement(key);
    expect(store.getState().seekTargetSeconds).toBe(30);
    const next = replaceWith(store, video);
    next.readyState = 1;
    store.getState().syncReady(key, next);
    expect(next.currentTime).toBe(aimed(30));
  });

  describe("a pending frame seek at 23.976 fps on 1/90000", () => {
    /**
     * One frame is 3753.75 ticks. The muxer writes each frame at the tick at or after its
     * nominal start, so frame 7 starts at tick 26277, and its nominal start, 26276.25 ticks,
     * rounds to tick 26276: one tick before the frame.
     */
    const ntsc: PlaybackSource = {
      ...mkv,
      path: "/media/film.mkv",
      videoTimeBase: { n: 1, d: 90000 },
      videoDurationTicks: "21600000" as TickCount,
      avgFrameRate: { n: 24000, d: 1001 },
      rFrameRate: { n: 24000, d: 1001 },
    };
    const ntscKey = getSourceRevisionKey(ntsc);
    /** The real start of frame `index` in seconds: the tick at or after its nominal start. */
    const realStart = (index: number): number => Math.ceil(index * 3753.75) / 90000;
    /** The nominal start of frame `index`, the display target of a frame seek. */
    const nominalStart = (index: number): number => (index * 1001) / 24000;

    /** Replaces the element, and returns the new element after its metadata. */
    function replaceLoaded(store: PlaybackStore, old: FakeVideo): FakeVideo {
      store.getState().detach(ntscKey, old);
      const next = createFakeVideo({ duration: 240 });
      store.getState().attach(ntsc, next);
      next.readyState = 1;
      store.getState().syncReady(ntscKey, next);
      return next;
    }

    it("comes back inside the frame that the seek named, and the playhead stays", () => {
      const store = createPlaybackStore();
      const video = attachLoaded(store, ntsc);
      store.getState().seekToFrameIndex(7);
      expect(video.seeking).toBe(true);
      expect(store.getState().seekTargetSeconds).toBeCloseTo(nominalStart(7), 12);

      store.getState().replacePreviewElement(ntscKey);
      expect(store.getState().seekTargetSeconds).toBeCloseTo(nominalStart(7), 12);
      const next = replaceLoaded(store, video);
      expect(next.currentTime).toBeGreaterThanOrEqual(realStart(7));
      expect(next.currentTime).toBeLessThan(realStart(8));
      // The playhead does not move to the middle of the frame while the seek runs.
      expect(store.getState().seekTargetSeconds).toBeCloseTo(nominalStart(7), 12);

      fireSeeked(store, ntscKey, next);
      store.getState().syncPresentedFrame(ntscKey, realStart(7), 1, next);
      expect(store.getState().presentedFrame?.inferredSourcePts).toBe("26277");
      expect(store.getState().seekTargetSeconds).toBeNull();
    });

    it("takes the seek that waits in the queue behind a running seek", () => {
      const store = createPlaybackStore();
      const video = attachLoaded(store, ntsc);
      store.getState().seekToFrameIndex(7);
      // Frame 11 starts at tick 41292, and its nominal start rounds to 41291.
      store.getState().seekToFrameIndex(11);
      expect(video.currentTimeSets).toBe(1);
      expect(store.getState().seekTargetSeconds).toBeCloseTo(nominalStart(11), 12);

      store.getState().replacePreviewElement(ntscKey);
      const next = replaceLoaded(store, video);
      expect(next.currentTime).toBeGreaterThanOrEqual(realStart(11));
      expect(next.currentTime).toBeLessThan(realStart(12));
    });

    it("comes back inside the frame of a pending typed frame after Play", () => {
      // Frame 2407 starts at tick 9035277, and its nominal start rounds to tick 9035276.
      const store = createPlaybackStore();
      const video = attachLoaded(store, ntsc);
      store.getState().seekToFrameIndex(2407);
      store.getState().play();
      expect(store.getState().isPlaying).toBe(true);
      expect(store.getState().seekTargetSeconds).toBeCloseTo(nominalStart(2407), 12);

      store.getState().replacePreviewElement(ntscKey);
      expect(store.getState().isPlaying).toBe(false);
      const next = replaceLoaded(store, video);
      expect(next.currentTime).toBeGreaterThanOrEqual(realStart(2407));
      expect(next.currentTime).toBeLessThan(realStart(2408));
      expect(store.getState().seekTargetSeconds).toBeCloseTo(nominalStart(2407), 12);
      expect(next.playCalls).toBe(0);
      expect(store.getState().isPlaying).toBe(false);
    });

    it("comes back inside the frame of a queued seek that Play flushed", () => {
      const store = createPlaybackStore();
      const video = attachLoaded(store, ntsc);
      store.getState().seekToFrameIndex(7);
      store.getState().seekToFrameIndex(2407);
      expect(video.currentTimeSets).toBe(1);
      // Play sends the queued seek to the element as an exact seek, and plays from there.
      store.getState().play();
      expect(video.currentTimeSets).toBe(2);

      store.getState().replacePreviewElement(ntscKey);
      const next = replaceLoaded(store, video);
      expect(next.currentTime).toBeGreaterThanOrEqual(realStart(2407));
      expect(next.currentTime).toBeLessThan(realStart(2408));
      expect(store.getState().isPlaying).toBe(false);
    });

    it("comes back to the seek, not to the clock, after Play and a `seeked` with no frame", () => {
      const store = createPlaybackStore();
      const video = attachLoaded(store, ntsc);
      store.getState().seekToFrameIndex(2407);
      store.getState().play();
      // The pane delivers `seeked` before the frame callback that confirms the frame.
      fireSeeked(store, ntscKey, video);
      expect(store.getState().seekTargetSeconds).toBeCloseTo(nominalStart(2407), 12);
      // The element plays on, and its clock moves two seconds past the seek.
      const issued = video.currentTime;
      video.currentTime = issued + 2;
      video.seeking = false;
      store.getState().syncBrowserTime(ntscKey, video);
      expect(store.getState().seekTargetSeconds).toBeCloseTo(nominalStart(2407), 12);

      store.getState().replacePreviewElement(ntscKey);
      expect(store.getState().isPlaying).toBe(false);
      const next = replaceLoaded(store, video);
      expect(next.currentTime).toBeGreaterThanOrEqual(realStart(2407));
      expect(next.currentTime).toBeLessThan(realStart(2408));
      expect(store.getState().isPlaying).toBe(false);
      expect(store.getState().seekTargetSeconds).toBeCloseTo(nominalStart(2407), 12);
    });

    it("never goes back to a seek that settled before the pending one", () => {
      const store = createPlaybackStore();
      const video = attachLoaded(store, ntsc);
      store.getState().seekToFrameIndex(7);
      fireSeeked(store, ntscKey, video);
      store.getState().syncPresentedFrame(ntscKey, realStart(7), 2, video);
      expect(store.getState().seekTargetSeconds).toBeNull();
      store.getState().play();
      store.getState().pause();
      store.getState().seekToFrameIndex(11);
      expect(store.getState().seekTargetSeconds).toBeCloseTo(nominalStart(11), 12);

      store.getState().replacePreviewElement(ntscKey);
      const next = replaceLoaded(store, video);
      expect(next.currentTime).toBeGreaterThanOrEqual(realStart(11));
      expect(next.currentTime).toBeLessThan(realStart(12));
    });

    it("comes back to the frame of a pending seek to a PTS", () => {
      const store = createPlaybackStore();
      const video = attachLoaded(store, ntsc);
      store.getState().seekToPts("26277" as Pts);
      store.getState().replacePreviewElement(ntscKey);
      expect(store.getState().seekTargetSeconds).toBeCloseTo(realStart(7), 12);
      const next = replaceLoaded(store, video);
      expect(next.currentTime).toBe(aimed(26277 / 90000));
    });

    it("keeps the display target in seconds when no calibration is ready", () => {
      const store = createPlaybackStore();
      const video = attachLoaded(store, ntsc);
      store.getState().syncPresentationUnavailable(ntscKey, video);
      store.getState().seekApproximate(7);
      expect(store.getState().seekTargetSeconds).toBe(7);

      store.getState().replacePreviewElement(ntscKey);
      expect(store.getState().seekTargetSeconds).toBe(7);
      const next = replaceLoaded(store, video);
      expect(next.currentTime).toBe(aimed(7));
      // The new element shows the elapsed seconds of its own request.
      expect(store.getState().seekTargetSeconds).toBeCloseTo(7, 4);
    });
  });

  it("goes back to the approximate clock when the calibration is unavailable", () => {
    const store = createPlaybackStore();
    const video = attachLoaded(store);
    store.getState().syncPresentationUnavailable(key, video);
    video.currentTime = 7;
    video.seeking = false;
    store.getState().syncBrowserTime(key, video);
    expect(store.getState().approximateBrowserTimeSeconds).toBe(7);

    store.getState().replacePreviewElement(key);
    expect(store.getState().seekTargetSeconds).toBe(7);
    const next = replaceWith(store, video);
    next.readyState = 1;
    store.getState().syncReady(key, next);
    // The new element calibrates from its own anchor, and the position runs on it.
    expect(store.getState().calibrationStatus).toBe("ready");
    expect(next.currentTime).toBe(aimed(7));
  });

  it("takes a navigation that waits for the anchor with it", () => {
    // A native source, whose first frame anchors the calibration (ADR 003).
    const native: PlaybackSource = {
      ...mkv,
      mediaSource: false,
      anchorMediaTime: null,
    };
    const store = createPlaybackStore();
    const video = attachLoaded(store, native);
    expect(store.getState().calibrationStatus).toBe("calibrating");
    store.getState().seekApproximate(12, { scrub: true });
    expect(store.getState().hasDeferredNavigation).toBe(true);

    store.getState().replacePreviewElement(key);
    expect(store.getState().reloadGeneration).toBe(1);
    expect(store.getState().hasDeferredNavigation).toBe(false);
    expect(store.getState().seekTargetSeconds).toBe(12);

    store.getState().detach(key, video);
    const next = createFakeVideo({ duration: 240, fastSeek: true });
    attachLoaded(store, native, next);
    expect(store.getState().hasDeferredNavigation).toBe(true);
    store.getState().syncPresentedFrame(key, 0, 1, next);
    // The scrub request runs as an exact seek.
    expect(next.fastSeek).not.toHaveBeenCalled();
    expect(next.currentTime).toBe(aimed(12));
  });

  it("loads the new element at the start when the old one had no metadata", () => {
    const store = createPlaybackStore();
    const video = createFakeVideo({ duration: 240 });
    store.getState().attach(mkv, video);
    expect(store.getState().isReady).toBe(false);

    store.getState().replacePreviewElement(key);
    expect(store.getState().reloadGeneration).toBe(1);
    expect(store.getState().isRecalibrating).toBe(true);
    expect(store.getState().seekTargetSeconds).toBeNull();
    const next = replaceWith(store, video);
    next.readyState = 1;
    store.getState().syncReady(key, next);
    expect(store.getState().isRecalibrating).toBe(false);
    expect(next.currentTimeSets).toBe(0);
  });

  it("replaces the new element of a reload before its metadata, and keeps the request", () => {
    // The user chooses a stream, and then another one while the new element loads.
    const store = createPlaybackStore();
    const video = attachLoaded(store);
    showFrameAt(store, video, 12);
    store.getState().replacePreviewElement(key);
    const loading = replaceWith(store, video);
    expect(store.getState().isRetiredElement(key, loading)).toBe(false);

    store.getState().replacePreviewElement(key);
    expect(store.getState().reloadGeneration).toBe(2);
    expect(store.getState().isRecalibrating).toBe(true);
    expect(store.getState().isRetiredElement(key, loading)).toBe(true);
    expect(store.getState().seekTargetSeconds).toBe(12);

    const last = replaceWith(store, loading);
    last.readyState = 1;
    store.getState().syncReady(key, last);
    expect(last.currentTime).toBe(aimed(12));
    expect(loading.currentTimeSets).toBe(0);
  });

  it("starts one reload for two quick changes before the pane replaces the element", () => {
    const store = createPlaybackStore();
    const video = attachLoaded(store);
    showFrameAt(store, video, 12);
    store.getState().replacePreviewElement(key);
    store.getState().replacePreviewElement(key);
    expect(store.getState().reloadGeneration).toBe(1);
    expect(store.getState().seekTargetSeconds).toBe(12);
  });

  it("keeps the request of a seek on the retired element, as the latest request", () => {
    const store = createPlaybackStore();
    const video = attachLoaded(store);
    showFrameAt(store, video, 12);
    store.getState().replacePreviewElement(key);
    store.getState().seekToPts("40000" as Pts);
    expect(store.getState().reloadGeneration).toBe(1);
    expect(store.getState().seekTargetSeconds).toBe(40);
    expect(video.currentTimeSets).toBe(1);

    const next = replaceWith(store, video);
    next.readyState = 1;
    store.getState().syncReady(key, next);
    expect(next.currentTime).toBe(aimed(40));
  });

  it("does nothing for another source, with no element, or for a stalled element", () => {
    const store = createPlaybackStore();
    store.getState().replacePreviewElement(key);
    expect(store.getState().reloadGeneration).toBe(0);

    const video = attachLoaded(store);
    showFrameAt(store, video, 12);
    store.getState().replacePreviewElement(otherKey);
    expect(store.getState().reloadGeneration).toBe(0);

    // A stalled element is replaced at the next seek, and the new element reads the stream.
    video.currentTime = 12.5;
    expect(store.getState().syncDecodeStall(key, video)).toBe(true);
    store.getState().replacePreviewElement(key);
    expect(store.getState().reloadGeneration).toBe(0);
    expect(store.getState().isRecalibrating).toBe(false);
    store.getState().seekToPts("20000" as Pts);
    expect(store.getState().reloadGeneration).toBe(1);
    store.getState().replacePreviewElement(key);
    expect(store.getState().reloadGeneration).toBe(1);
    expect(store.getState().isRecalibrating).toBe(false);
  });

  it("removes no denial of the source and permits no automatic recalibration", () => {
    const store = createPlaybackStore();
    const video = attachLoaded(store);
    store.getState().denySourcePrecision(key, video);
    expect(store.getState().calibrationStatus).toBe("unavailable");
    store.getState().replacePreviewElement(key);
    const next = replaceWith(store, video);
    next.readyState = 1;
    store.getState().syncReady(key, next);
    expect(store.getState().calibrationStatus).toBe("unavailable");
    expect(store.getState().canRecalibrate).toBe(false);
  });
});
