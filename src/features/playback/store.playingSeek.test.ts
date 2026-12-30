import { describe, expect, it, vi } from "vitest";
import { getSourceRevisionKey } from "@/features/media";
import type { Pts, TickCount } from "@/types/project";
import { setScrubCue } from "./cue";
import { createPlaybackStore, type PlaybackStore } from "./store";
import { aimed } from "./seekTestSupport";
import {
  createFakeVideo,
  fireSeeked,
  flushAsync,
  identityA,
  sourceA,
} from "./storeTestSupport";
import type { PlaybackSource, SeekOptions } from "./types";

describe("Playback Store & PTS Presentation Engine", () => {
  describe("A Seek That Keeps Playing (keepPlaying, ADR 035)", () => {
    /** sourceA, calibrated on its first frame at 0 s and playing: 25 fps on 1/25. */
    function attachAndPlay(options?: Parameters<typeof createFakeVideo>[0]) {
      const store = createPlaybackStore();
      const video = createFakeVideo(options);
      store.getState().attach(sourceA, video);
      video.readyState = 1;
      store.getState().syncReady(identityA, video);
      store.getState().syncPresentedFrame(identityA, 0.0, 1, video);
      expect(store.getState().calibrationStatus).toBe("ready");
      store.getState().play();
      expect(store.getState().isPlaying).toBe(true);
      expect(video.paused).toBe(false);
      return { store, video };
    }

    /** The public state that a seek can change. */
    function snapshot(store: PlaybackStore) {
      const state = store.getState();
      return {
        presentedFrame: state.presentedFrame,
        calibrationStatus: state.calibrationStatus,
        seekTargetSeconds: state.seekTargetSeconds,
        hasDeferredNavigation: state.hasDeferredNavigation,
        playbackStop: state.playbackStop,
        isPlaying: state.isPlaying,
        error: state.error,
      };
    }

    it("seeks without a pause, keeps isPlaying, and the next frame of the playback settles the target", async () => {
      const { store, video } = attachAndPlay();
      const pauses = video.pauseCalls;

      store.getState().seekToPts("100" as Pts, { keepPlaying: true });
      expect(video.pauseCalls).toBe(pauses);
      expect(video.paused).toBe(false);
      expect(video.currentTime).toBe(aimed(4));
      expect(store.getState().isPlaying).toBe(true);
      expect(store.getState().error).toBeNull();
      // The display target and the null presented frame follow the rules of any seek (ADR 003).
      expect(store.getState().seekTargetSeconds).toBe(4);
      expect(store.getState().presentedFrame).toBeNull();

      // The play session of the playback still counts.
      await flushAsync();
      expect(store.getState().isPlaying).toBe(true);

      // seeked keeps the target: no frame of the seek has arrived yet.
      fireSeeked(store, identityA, video);
      expect(store.getState().seekTargetSeconds).toBe(4);
      expect(store.getState().presentedFrame).toBeNull();

      store.getState().syncPresentedFrame(identityA, 4.0, 2, video);
      expect(store.getState().seekTargetSeconds).toBeNull();
      expect(store.getState().presentedFrame?.inferredSourcePts).toBe("100");
      expect(store.getState().isPlaying).toBe(true);
      expect(video.pauseCalls).toBe(pauses);
    });

    it("restores no frame at seeked, because the frames of the playback report the frame on screen", () => {
      const { store, video } = attachAndPlay();
      // A seek to the frame that a frame callback confirmed last, which holds the position.
      store.getState().seekToPts("0" as Pts, { keepPlaying: true });
      fireSeeked(store, identityA, video);
      expect(store.getState().presentedFrame).toBeNull();
      expect(store.getState().seekTargetSeconds).toBe(0);
      store.getState().syncPresentedFrame(identityA, 0.04, 2, video);
      expect(store.getState().presentedFrame?.inferredSourcePts).toBe("1");
      expect(store.getState().seekTargetSeconds).toBeNull();
      expect(store.getState().isPlaying).toBe(true);
    });

    it("queues a second seek while the first runs, and seeked starts it on the element that still plays", () => {
      const { store, video } = attachAndPlay();
      const pauses = video.pauseCalls;

      store.getState().seekToPts("50" as Pts, { keepPlaying: true });
      expect(video.seeking).toBe(true);
      expect(video.currentTimeSets).toBe(1);
      store.getState().seekToPts("100" as Pts, { keepPlaying: true });
      // One seek at a time: the second waits, and the target shows it.
      expect(video.currentTimeSets).toBe(1);
      expect(video.currentTime).toBe(aimed(2));
      expect(store.getState().seekTargetSeconds).toBe(4);
      expect(store.getState().isPlaying).toBe(true);

      // A frame of the first seek arrives while the second waits, and keeps the target.
      store.getState().syncPresentedFrame(identityA, 2.0, 2, video);
      expect(store.getState().seekTargetSeconds).toBe(4);

      fireSeeked(store, identityA, video);
      expect(video.currentTimeSets).toBe(2);
      expect(video.currentTime).toBe(aimed(4));
      expect(video.seeking).toBe(true);
      expect(video.paused).toBe(false);
      expect(store.getState().isPlaying).toBe(true);

      fireSeeked(store, identityA, video);
      store.getState().syncPresentedFrame(identityA, 4.0, 3, video);
      expect(store.getState().seekTargetSeconds).toBeNull();
      expect(store.getState().isPlaying).toBe(true);
      expect(video.pauseCalls).toBe(pauses);
    });

    it("pauses for a seek without the option that replaces a queued seek that kept playing", () => {
      const { store, video } = attachAndPlay();
      const pauses = video.pauseCalls;
      store.getState().seekToPts("50" as Pts, { keepPlaying: true });
      store.getState().seekToPts("100" as Pts, { keepPlaying: true });
      store.getState().seekToPts("75" as Pts);
      expect(video.pauseCalls).toBe(pauses + 1);
      expect(store.getState().isPlaying).toBe(false);

      fireSeeked(store, identityA, video);
      expect(video.currentTime).toBe(aimed(3));
      expect(video.paused).toBe(true);
      expect(store.getState().isPlaying).toBe(false);
    });

    it("ignores the option for a scrub seek, which pauses", () => {
      for (const seek of [
        (store: PlaybackStore) =>
          store.getState().seekToPts("50" as Pts, { scrub: true, keepPlaying: true }),
        (store: PlaybackStore) =>
          store.getState().seekApproximate(2, { scrub: true, keepPlaying: true }),
      ]) {
        const { store, video } = attachAndPlay({ fastSeek: true });
        const pauses = video.pauseCalls;
        seek(store);
        expect(video.pauseCalls).toBe(pauses + 1);
        expect(video.paused).toBe(true);
        expect(store.getState().isPlaying).toBe(false);
      }
    });

    it("pauses as an ordinary seek when the element paused on its own before its pause event ran", () => {
      const { store, video } = attachAndPlay();
      // The element reached its end, and its `pause` and `ended` events wait in the queue.
      video.paused = true;
      video.ended = true;
      const pauses = video.pauseCalls;
      store.getState().seekToPts("50" as Pts, { keepPlaying: true });
      expect(video.pauseCalls).toBe(pauses + 1);
      expect(video.currentTime).toBe(aimed(2));
      expect(store.getState().isPlaying).toBe(false);
    });

    it("keeps playing for a seek on the approximate clock", () => {
      const store = createPlaybackStore();
      const video = createFakeVideo({ duration: 10 });
      store.getState().attach(sourceA, video);
      video.readyState = 1;
      store.getState().syncReady(identityA, video);
      store.getState().syncBrowserDuration(identityA, video);
      store.getState().syncPresentationUnavailable(identityA, video);
      store.getState().play();
      const pauses = video.pauseCalls;

      store.getState().seekApproximate(3, { keepPlaying: true });
      expect(video.currentTime).toBe(3);
      expect(video.pauseCalls).toBe(pauses);
      expect(video.paused).toBe(false);
      expect(store.getState().isPlaying).toBe(true);
      expect(store.getState().seekTargetSeconds).toBe(3);

      fireSeeked(store, identityA, video);
      expect(store.getState().seekTargetSeconds).toBeNull();
      expect(store.getState().isPlaying).toBe(true);
    });

    it("keeps playing for a jump to a frame index, and does nothing for the frame on screen", () => {
      const { store, video } = attachAndPlay();
      const pauses = video.pauseCalls;

      store.getState().seekToFrameIndex(50, { keepPlaying: true });
      // The middle of frame 50, and the display shows its nominal start (ADR 022).
      expect(video.currentTime).toBeCloseTo(50.5 / 25, 12);
      expect(store.getState().seekTargetSeconds).toBe(2);
      expect(store.getState().isPlaying).toBe(true);
      expect(video.pauseCalls).toBe(pauses);
      fireSeeked(store, identityA, video);
      store.getState().syncPresentedFrame(identityA, 2.0, 2, video);
      expect(store.getState().seekTargetSeconds).toBeNull();

      // The element is still inside frame 50: the jump moves nothing, and the playback goes on.
      const seeks = video.currentTimeSets;
      store.getState().seekToFrameIndex(50, { keepPlaying: true });
      expect(video.currentTimeSets).toBe(seeks);
      expect(video.pauseCalls).toBe(pauses);
      expect(store.getState().isPlaying).toBe(true);
      expect(store.getState().presentedFrame?.inferredSourcePts).toBe("50");

      // Without the option the same request pauses, as before.
      store.getState().seekToFrameIndex(50);
      expect(video.currentTimeSets).toBe(seeks);
      expect(video.pauseCalls).toBe(pauses + 1);
      expect(store.getState().isPlaying).toBe(false);
    });

    it("behaves exactly as a seek without the option while paused", () => {
      const run = (keepPlaying: boolean) => {
        const store = createPlaybackStore();
        const video = createFakeVideo();
        store.getState().attach(sourceA, video);
        video.readyState = 1;
        store.getState().syncReady(identityA, video);
        store.getState().syncPresentedFrame(identityA, 0.0, 1, video);
        const options = keepPlaying ? { keepPlaying: true } : undefined;
        const states: ReturnType<typeof snapshot>[] = [];

        store.getState().seekToPts("50" as Pts, options);
        states.push(snapshot(store));
        // A second seek while the first runs is queued.
        store.getState().seekToPts("60" as Pts, options);
        states.push(snapshot(store));
        fireSeeked(store, identityA, video);
        fireSeeked(store, identityA, video);
        store.getState().syncPresentedFrame(identityA, 2.4, 2, video);
        states.push(snapshot(store));
        store.getState().seekToFrameIndex(75, options);
        fireSeeked(store, identityA, video);
        store.getState().syncPresentedFrame(identityA, 3.0, 3, video);
        states.push(snapshot(store));
        // The frame on screen: the edge no-op.
        store.getState().seekToFrameIndex(75, options);
        states.push(snapshot(store));
        store.getState().seekApproximate(1, options);
        states.push(snapshot(store));
        return {
          states,
          pauseCalls: video.pauseCalls,
          currentTimeSets: video.currentTimeSets,
          currentTime: video.currentTime,
        };
      };
      expect(run(true)).toEqual(run(false));
    });

    it("defers and pauses while the calibration is open, and the seek runs on the paused element at the anchor", () => {
      for (const seek of [
        (store: PlaybackStore) =>
          store.getState().seekToPts("50" as Pts, { keepPlaying: true }),
        (store: PlaybackStore) =>
          store.getState().seekApproximate(2, { keepPlaying: true }),
        (store: PlaybackStore) =>
          store.getState().seekToFrameIndex(50, { keepPlaying: true }),
      ]) {
        const store = createPlaybackStore();
        const video = createFakeVideo();
        store.getState().attach(sourceA, video);
        video.readyState = 1;
        store.getState().syncReady(identityA, video);
        expect(store.getState().calibrationStatus).toBe("calibrating");
        store.getState().play();
        expect(store.getState().isPlaying).toBe(true);
        const pauses = video.pauseCalls;

        seek(store);
        expect(video.pauseCalls).toBe(pauses + 1);
        expect(video.paused).toBe(true);
        expect(video.currentTimeSets).toBe(0);
        expect(store.getState().isPlaying).toBe(false);
        expect(store.getState().hasDeferredNavigation).toBe(true);
        expect(store.getState().seekTargetSeconds).toBe(2);

        // The first frame takes the anchor, and the deferred seek runs without the option.
        store.getState().syncPresentedFrame(identityA, 0.0, 1, video);
        expect(store.getState().calibrationStatus).toBe("ready");
        expect(video.currentTimeSets).toBe(1);
        expect(video.currentTime).toBeGreaterThanOrEqual(2);
        expect(video.currentTime).toBeLessThan(2.04);
        expect(video.paused).toBe(true);
        expect(store.getState().isPlaying).toBe(false);
      }
    });

    it("pauses the element when the seek fails, as every failed seek does", () => {
      const { store, video } = attachAndPlay();
      video.throwOnCurrentTimeSet = true;
      const pauses = video.pauseCalls;
      store.getState().seekToPts("50" as Pts, { keepPlaying: true });
      expect(store.getState().error).toBe("seekFailed");
      expect(store.getState().isPlaying).toBe(false);
      expect(store.getState().seekTargetSeconds).toBeNull();
      expect(video.pauseCalls).toBe(pauses + 1);
      expect(video.paused).toBe(true);
    });

    it("pauses the element when a queued seek that kept playing fails at seeked", () => {
      const { store, video } = attachAndPlay();
      const pauses = video.pauseCalls;
      store.getState().seekToPts("50" as Pts, { keepPlaying: true });
      store.getState().seekToPts("100" as Pts, { keepPlaying: true });
      expect(video.pauseCalls).toBe(pauses);

      video.throwOnCurrentTimeSet = true;
      fireSeeked(store, identityA, video);
      expect(store.getState().error).toBe("seekFailed");
      expect(store.getState().isPlaying).toBe(false);
      expect(video.pauseCalls).toBe(pauses + 1);
      expect(video.paused).toBe(true);
    });

    it("keeps the play session, so a play that fails after the seek still reports its failure", async () => {
      let rejectPlay!: (err: unknown) => void;
      const playPromise = new Promise<void>((_, rej) => {
        rejectPlay = rej;
      });
      const { store } = attachAndPlay({ playImpl: () => playPromise });

      store.getState().seekToPts("50" as Pts, { keepPlaying: true });
      expect(store.getState().isPlaying).toBe(true);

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

    it("runs the seeks of a drag during playback: the press plays on, a scrub pauses, and play after the release starts at its target", () => {
      const { store, video } = attachAndPlay({ fastSeek: true });

      // Pointer down.
      store.getState().seekToPts("50" as Pts, { keepPlaying: true });
      expect(store.getState().isPlaying).toBe(true);

      // The first scrub sample waits for the seek of the press, and it pauses.
      store.getState().seekToPts("60" as Pts, { scrub: true });
      expect(video.paused).toBe(true);
      expect(store.getState().isPlaying).toBe(false);
      store.getState().syncPause(identityA, video);
      expect(store.getState().isPlaying).toBe(false);
      fireSeeked(store, identityA, video);
      expect(video.fastSeek).toHaveBeenCalledWith(aimed(2.4));

      // The release: its exact seek waits for the scrub seek, and play starts it at once.
      store.getState().seekToPts("75" as Pts);
      expect(store.getState().isPlaying).toBe(false);
      store.getState().play();
      expect(video.currentTime).toBe(aimed(3));
      expect(video.paused).toBe(false);
      expect(store.getState().isPlaying).toBe(true);
      expect(store.getState().seekTargetSeconds).toBe(3);

      fireSeeked(store, identityA, video);
      store.getState().syncPresentedFrame(identityA, 3.0, 2, video);
      expect(store.getState().seekTargetSeconds).toBeNull();
      expect(store.getState().isPlaying).toBe(true);
    });

    it("does not drop a scrub sample that repeats the time of a press that kept playing", () => {
      const { store, video } = attachAndPlay({ fastSeek: true });
      store.getState().seekToPts("50" as Pts, { keepPlaying: true });
      const pauses = video.pauseCalls;

      // The first scrub sample of the drag lands on the pixel of the press. The element plays on
      // from the press, so the sample must pause it.
      store.getState().seekToPts("50" as Pts, { scrub: true });
      expect(video.pauseCalls).toBe(pauses + 1);
      expect(video.paused).toBe(true);
      expect(store.getState().isPlaying).toBe(false);
      // It waits for the seek of the press, and then brings the picture back to the pointer.
      fireSeeked(store, identityA, video);
      expect(video.fastSeek).toHaveBeenCalledWith(aimed(2));

      // While paused, the same sample again is a repeat, and the store drops it as before.
      fireSeeked(store, identityA, video);
      const fastSeeks = video.fastSeek?.mock.calls.length;
      store.getState().seekToPts("50" as Pts, { scrub: true });
      expect(video.fastSeek?.mock.calls.length).toBe(fastSeeks);
      expect(video.pauseCalls).toBe(pauses + 1);
    });

    it("runs a burst of seeks that keep playing one at a time, with no pause, and the last one lands", () => {
      const { store, video } = attachAndPlay();
      const pauses = video.pauseCalls;
      let issued = 0;
      for (let i = 1; i <= 30; i++) {
        const setsBefore = video.currentTimeSets;
        const wasSeeking = video.seeking;
        store.getState().seekToPts(String(i * 5) as Pts, { keepPlaying: true });
        // One seek at a time: a request while a seek runs is queued and moves nothing.
        expect(video.currentTimeSets).toBe(wasSeeking ? setsBefore : setsBefore + 1);
        expect(store.getState().seekTargetSeconds).toBeCloseTo(i / 5, 12);
        expect(store.getState().isPlaying).toBe(true);
        if (i % 4 === 0) {
          // The running seek ends, and seeked starts the latest queued request.
          fireSeeked(store, identityA, video);
          issued++;
          expect(video.currentTime).toBeCloseTo(aimed(i / 5), 12);
        }
      }
      // The first request, and one for each seeked that found a queued request.
      expect(video.currentTimeSets).toBe(1 + issued);

      // The queued request of the last press starts, and its frame settles the target.
      fireSeeked(store, identityA, video);
      expect(video.currentTime).toBe(aimed(6));
      fireSeeked(store, identityA, video);
      expect(video.currentTimeSets).toBe(2 + issued);
      store.getState().syncPresentedFrame(identityA, 6.0, 2, video);
      expect(store.getState().seekTargetSeconds).toBeNull();
      expect(store.getState().presentedFrame?.inferredSourcePts).toBe("150");
      expect(store.getState().isPlaying).toBe(true);
      expect(video.paused).toBe(false);
      expect(video.pauseCalls).toBe(pauses);
    });
  });

  describe("Resume After the Seek of a Drag (resumeAfterSeek, ADR 035)", () => {
    /**
     * sourceA on an element of 10 s that plays, calibrated on its first frame at 0 s. `play` on
     * the element at its end seeks to the start of the media, as WebKit and Chromium do, and the
     * element stops a seek at its duration. WebView2 has no fastSeek, so the scrub seeks assign
     * currentTime.
     */
    function attachPlayingToEnd() {
      const store = createPlaybackStore();
      const video: ReturnType<typeof createFakeVideo> = createFakeVideo({
        duration: 10,
        clampToDuration: true,
        playImpl: () => {
          if (video.currentTime >= (video.duration ?? Number.NaN)) {
            video.currentTime = 0;
            video.ended = false;
          }
          return Promise.resolve();
        },
      });
      store.getState().attach(sourceA, video);
      video.readyState = 1;
      store.getState().syncReady(identityA, video);
      store.getState().syncBrowserDuration(identityA, video);
      store.getState().syncPresentedFrame(identityA, 0.0, 1, video);
      store.getState().play();
      return { store, video };
    }

    /** The seeks of a drag during playback from 2 s to `scrubPts`, up to its last scrub sample. */
    function dragTo(
      store: PlaybackStore,
      video: ReturnType<typeof createFakeVideo>,
      scrubPts: string,
    ): void {
      store.getState().seekToPts("50" as Pts, { keepPlaying: true });
      store.getState().seekToPts(scrubPts as Pts, { scrub: true });
      expect(store.getState().isPlaying).toBe(false);
      fireSeeked(store, identityA, video);
    }

    it("stays paused at the end when the release seeks to the end of the media", () => {
      const { store, video } = attachPlayingToEnd();
      dragTo(store, video, "240");
      const plays = video.playCalls;

      // The release: the pointer clamps to the end of the lane. Its exact seek waits for the
      // scrub seek that runs.
      store.getState().seekToPts("250" as Pts);
      store.getState().resumeAfterSeek();
      expect(video.playCalls).toBe(plays);
      expect(store.getState().isPlaying).toBe(false);

      fireSeeked(store, identityA, video);
      expect(video.currentTime).toBe(10);
      expect(video.paused).toBe(true);
    });

    it("resumes from the target of a running release seek, also in an engine that still reports the end there", () => {
      const { store, video } = attachPlayingToEnd();
      // The scrub seeks reached the end, and the element ended there.
      dragTo(store, video, "250");
      fireSeeked(store, identityA, video);
      video.ended = true;
      const plays = video.playCalls;

      // The pointer flicks back within one animation frame, so the release seek to 4 s starts at
      // once. An engine that moves the position only when the seek runs still reports the end and
      // `ended` while the element seeks.
      store.getState().seekToPts("100" as Pts);
      expect(video.seeking).toBe(true);
      video.currentTime = 10;
      store.getState().resumeAfterSeek();
      expect(video.playCalls).toBe(plays + 1);
    });

    it("stays paused when the release seek has started at the end, and when the element reports ended", () => {
      const { store, video } = attachPlayingToEnd();
      // The scrub seeks reached the end, and the element ended there.
      dragTo(store, video, "250");
      fireSeeked(store, identityA, video);
      video.ended = true;
      const plays = video.playCalls;

      // The release seek starts at once, at the end.
      store.getState().seekToPts("250" as Pts);
      expect(video.currentTime).toBe(10);
      store.getState().resumeAfterSeek();
      expect(video.playCalls).toBe(plays);

      // An element that reports ended with no pending seek stays paused too.
      fireSeeked(store, identityA, video);
      video.currentTime = 9.5;
      video.seeking = false;
      video.ended = true;
      store.getState().resumeAfterSeek();
      expect(video.playCalls).toBe(plays);
      expect(store.getState().isPlaying).toBe(false);
    });

    it("resumes from a release target just before the end", () => {
      const { store, video } = attachPlayingToEnd();
      dragTo(store, video, "240");
      const plays = video.playCalls;

      // The last frame: 9.96 s.
      store.getState().seekToPts("249" as Pts);
      store.getState().resumeAfterSeek();
      expect(video.playCalls).toBe(plays + 1);
      expect(video.currentTime).toBeCloseTo(aimed(9.96), 12);
      expect(video.paused).toBe(false);
      expect(store.getState().isPlaying).toBe(true);
    });

    it("resumes from a queued release target inside the media while the element stands at its end", () => {
      const { store, video } = attachPlayingToEnd();
      dragTo(store, video, "250");
      video.ended = true;
      const plays = video.playCalls;

      // The scrub seek to the end still runs, and the release seek to 4 s waits for it. play
      // starts that seek at once, so the playback starts at 4 s.
      store.getState().seekToPts("100" as Pts);
      store.getState().resumeAfterSeek();
      expect(video.playCalls).toBe(plays + 1);
      expect(video.currentTime).toBe(aimed(4));
      expect(store.getState().isPlaying).toBe(true);
    });

    it("does nothing while the store plays, or while a navigation waits for the anchor", () => {
      const { store, video } = attachPlayingToEnd();
      const plays = video.playCalls;
      store.getState().resumeAfterSeek();
      expect(video.playCalls).toBe(plays);

      const calibrating = createPlaybackStore();
      const element = createFakeVideo({ duration: 10 });
      calibrating.getState().attach(sourceA, element);
      element.readyState = 1;
      calibrating.getState().syncReady(identityA, element);
      calibrating.getState().seekToPts("50" as Pts);
      expect(calibrating.getState().hasDeferredNavigation).toBe(true);
      calibrating.getState().resumeAfterSeek();
      expect(element.playCalls).toBe(0);
      expect(calibrating.getState().hasDeferredNavigation).toBe(true);
    });
  });
});

describe("The first paused seek behind a playback (setSeekSettler, ADR 108)", () => {
  const source: PlaybackSource = {
    path: "/media/plain.mp4",
    size: 4194304,
    mtime: 1795151828,
    videoTimeBase: { n: 1, d: 15360 },
    videoStartPts: "0" as Pts,
    videoDurationTicks: "307200" as TickCount,
    avgFrameRate: { n: 30, d: 1 },
    rFrameRate: { n: 30, d: 1 },
    approximateDurationSeconds: 20,
  };
  const key = getSourceRevisionKey(source);
  type FakeVideo = ReturnType<typeof createFakeVideo>;

  /** Attaches a new element with its metadata, and gives the store `settle` for it. */
  function load(
    store: PlaybackStore,
    settle: (() => void) | null,
    options?: Parameters<typeof createFakeVideo>[0],
  ) {
    const video = Object.assign(createFakeVideo({ duration: 20, ...options }), {
      muted: false,
      playbackRate: 1,
    });
    store.getState().attach(source, video);
    video.readyState = 1;
    store.getState().syncReady(key, video);
    if (settle !== null) {
      store.getState().setSeekSettler(key, video, settle);
    }
    return video;
  }

  /** A calibrated element that never played, and the function that settles it. */
  function setup(options?: Parameters<typeof createFakeVideo>[0]) {
    const store = createPlaybackStore();
    const settle = vi.fn();
    const video = load(store, settle, options);
    store.getState().syncPresentedFrame(key, 0, 1, video);
    expect(store.getState().calibrationStatus).toBe("ready");
    return { store, video, settle };
  }

  /** The playback of the user, with its event and the frame of 1 s. */
  function playOn(store: PlaybackStore, video: FakeVideo): void {
    store.getState().play();
    store.getState().syncPlay(key, video);
    video.currentTime = 1;
    video.seeking = false;
    store.getState().syncPresentedFrame(key, 1, 30, video);
    expect(store.getState().isPlaying).toBe(true);
  }

  const seekTo = (store: PlaybackStore, seconds: number, options?: SeekOptions) =>
    store.getState().seekToPts(String(seconds * 15360) as Pts, options);

  it("waits until the preview settled the element, and then goes to its exact target", () => {
    const { store, video, settle } = setup();
    playOn(store, video);
    const sets = video.currentTimeSets;

    seekTo(store, 3);

    expect(settle).toHaveBeenCalledTimes(1);
    expect(video.currentTimeSets).toBe(sets);
    // The user sees the request at once.
    expect(video.paused).toBe(true);
    expect(store.getState().isPlaying).toBe(false);
    expect(store.getState().presentedFrame).toBeNull();
    expect(store.getState().seekTargetSeconds).toBe(3);

    store.getState().releaseSeekHold(key, video);
    expect(video.currentTimeSets).toBe(sets + 1);
    expect(video.currentTime).toBeCloseTo(aimed(3), 12);
    fireSeeked(store, key, video);
    store.getState().syncPresentedFrame(key, 3, 31, video);
    expect(store.getState().presentedFrame?.inferredSourcePts).toBe("46080");
    expect(store.getState().seekTargetSeconds).toBeNull();
    expect(settle).toHaveBeenCalledTimes(1);
  });

  it("can start inside of the call that settles the element", () => {
    const { store, video, settle } = setup();
    settle.mockImplementation(() => store.getState().releaseSeekHold(key, video));
    playOn(store, video);
    seekTo(store, 3);
    expect(video.currentTime).toBeCloseTo(aimed(3), 12);
    expect(settle).toHaveBeenCalledTimes(1);
  });

  it("does not make the second seek wait", () => {
    const { store, video, settle } = setup();
    playOn(store, video);
    seekTo(store, 3);
    store.getState().releaseSeekHold(key, video);
    fireSeeked(store, key, video);

    seekTo(store, 5);
    expect(video.currentTime).toBeCloseTo(aimed(5), 12);
    expect(settle).toHaveBeenCalledTimes(1);
  });

  it("makes a frame step wait, and the seek of a playback that the user paused before", () => {
    const { store, video, settle } = setup();
    playOn(store, video);
    store.getState().pause();
    store.getState().syncPause(key, video);
    expect(settle).not.toHaveBeenCalled();
    const sets = video.currentTimeSets;

    expect(store.getState().seekNominal(1)).toBe("stepped");
    expect(settle).toHaveBeenCalledTimes(1);
    expect(video.currentTimeSets).toBe(sets);
    store.getState().releaseSeekHold(key, video);
    expect(video.currentTime).toBeCloseTo(31.5 / 30, 9);
  });

  it("starts the latest request, and settles the element one time", () => {
    const { store, video, settle } = setup();
    playOn(store, video);
    const sets = video.currentTimeSets;
    seekTo(store, 3);
    seekTo(store, 5);
    store.getState().seekNominal(1);
    store.getState().seekNominal(1);

    expect(settle).toHaveBeenCalledTimes(1);
    store.getState().releaseSeekHold(key, video);
    expect(video.currentTimeSets).toBe(sets + 1);
    expect(video.currentTime).toBeCloseTo(152.5 / 30, 9);
  });

  it("gives no late frame of the playback to the edit actions while the seek waits", () => {
    const { store, video } = setup();
    playOn(store, video);
    seekTo(store, 3);
    store.getState().syncPresentedFrame(key, 31 / 30, 31, video);
    expect(store.getState().presentedFrame).toBeNull();
    expect(store.getState().seekTargetSeconds).toBe(3);

    store.getState().releaseSeekHold(key, video);
    expect(store.getState().presentedFrame).toBeNull();
    store.getState().syncPresentedFrame(key, 3, 32, video);
    fireSeeked(store, key, video);
    expect(store.getState().presentedFrame?.inferredSourcePts).toBe("46080");
    expect(store.getState().seekTargetSeconds).toBeNull();
  });

  it("gives the frames of a playback that starts in the wait at once", () => {
    const { store, video } = setup();
    playOn(store, video);
    seekTo(store, 3);
    store.getState().play();
    fireSeeked(store, key, video);
    store.getState().syncPresentedFrame(key, 3, 31, video);
    expect(store.getState().presentedFrame?.inferredSourcePts).toBe("46080");
  });

  it("names that late frame when the seek lands on it and gets no callback", () => {
    const { store, video } = setup();
    playOn(store, video);
    store.getState().seekToPts("15872" as Pts);
    store.getState().syncPresentedFrame(key, 31 / 30, 31, video);
    expect(store.getState().presentedFrame).toBeNull();

    store.getState().releaseSeekHold(key, video);
    fireSeeked(store, key, video);
    expect(store.getState().presentedFrame?.inferredSourcePts).toBe("15872");
    expect(store.getState().seekTargetSeconds).toBeNull();
  });

  it("does not start at a late seeked", () => {
    const { store, video } = setup();
    playOn(store, video);
    seekTo(store, 2, { keepPlaying: true });
    // The element ended this seek, and its event is still on its way.
    video.seeking = false;
    const sets = video.currentTimeSets;
    seekTo(store, 3);
    store.getState().syncSeeked(key, video);
    expect(video.currentTimeSets).toBe(sets);
    expect(store.getState().seekTargetSeconds).toBe(3);
    store.getState().releaseSeekHold(key, video);
    expect(video.currentTime).toBeCloseTo(aimed(3), 12);
  });

  it("makes no seek wait that keeps the playback running, and none over a gap", () => {
    const { store, video, settle } = setup();
    playOn(store, video);
    seekTo(store, 3, { keepPlaying: true });
    expect(video.currentTime).toBeCloseTo(aimed(3), 12);
    expect(video.paused).toBe(false);
    fireSeeked(store, key, video);

    store.getState().seekApproximate(5, { overGap: true });
    expect(video.currentTime).toBe(5);
    expect(settle).not.toHaveBeenCalled();
  });

  it("makes a paused seek wait that was behind a seek of the playback", () => {
    const { store, video, settle } = setup();
    playOn(store, video);
    seekTo(store, 3, { keepPlaying: true });
    seekTo(store, 5);
    expect(settle).not.toHaveBeenCalled();
    const sets = video.currentTimeSets;
    // The frame of the first seek comes in front of its `seeked`.
    store.getState().syncPresentedFrame(key, 3, 31, video);

    fireSeeked(store, key, video);
    expect(settle).toHaveBeenCalledTimes(1);
    expect(video.currentTimeSets).toBe(sets);
    expect(store.getState().presentedFrame).toBeNull();
    expect(store.getState().seekTargetSeconds).toBe(5);
    store.getState().releaseSeekHold(key, video);
    expect(video.currentTime).toBeCloseTo(aimed(5), 12);
  });

  it("goes at once at a play, and a seek behind that play waits again", () => {
    const { store, video, settle } = setup();
    playOn(store, video);
    seekTo(store, 3);
    store.getState().play();
    expect(video.currentTime).toBeCloseTo(aimed(3), 12);
    expect(video.paused).toBe(false);
    expect(store.getState().isPlaying).toBe(true);
    fireSeeked(store, key, video);
    const sets = video.currentTimeSets;

    // Still in the first wait, whose end starts the second one.
    seekTo(store, 5);
    expect(settle).toHaveBeenCalledTimes(1);
    store.getState().releaseSeekHold(key, video);
    expect(settle).toHaveBeenCalledTimes(2);
    expect(video.currentTimeSets).toBe(sets);
    store.getState().releaseSeekHold(key, video);
    expect(video.currentTime).toBeCloseTo(aimed(5), 12);
    expect(settle).toHaveBeenCalledTimes(2);
  });

  it("starts the sound of a scrub sample together with its seek", () => {
    const request = vi.fn();
    setScrubCue({ request, stop: vi.fn() });
    try {
      const { store, video } = setup();
      playOn(store, video);
      seekTo(store, 3, { scrub: true });
      expect(request).not.toHaveBeenCalled();
      store.getState().releaseSeekHold(key, video);
      expect(request.mock.calls).toEqual([[aimed(3), 1, "drag"]]);
    } finally {
      setScrubCue(null);
    }
  });

  it("waits behind the muted play of the first picture", () => {
    const store = createPlaybackStore();
    const settle = vi.fn();
    const video = load(store, settle);
    store.getState().primeFirstFrame(key, video, () => false);
    expect(video.playCalls).toBe(1);
    store.getState().syncPresentedFrame(key, 0, 1, video);
    expect(video.paused).toBe(true);

    seekTo(store, 3);
    expect(settle).toHaveBeenCalledTimes(1);
    expect(video.currentTimeSets).toBe(0);
    store.getState().releaseSeekHold(key, video);
    expect(video.currentTime).toBeCloseTo(aimed(3), 12);
  });

  it.each([
    ["a seek", (store: PlaybackStore) => seekTo(store, 3), aimed(3)],
    ["a step", (store: PlaybackStore) => store.getState().seekNominal(4), 4.5 / 30],
    [
      "a seek and a step",
      (store: PlaybackStore) => {
        seekTo(store, 3);
        store.getState().seekNominal(1);
      },
      91.5 / 30,
    ],
  ])("makes %s wait that already waited for the first picture", (_name, go, target) => {
    const store = createPlaybackStore();
    const settle = vi.fn();
    const video = load(store, settle);
    store.getState().primeFirstFrame(key, video, () => false);
    go(store);
    expect(settle).not.toHaveBeenCalled();

    store.getState().syncPresentedFrame(key, 0, 1, video);
    expect(settle).toHaveBeenCalledTimes(1);
    expect(video.currentTimeSets).toBe(0);
    store.getState().releaseSeekHold(key, video);
    expect(video.currentTimeSets).toBe(1);
    expect(video.currentTime).toBeCloseTo(target, 9);
  });

  it("does not wait on an element that never played", () => {
    const { store, video, settle } = setup();
    seekTo(store, 3);
    expect(video.currentTime).toBeCloseTo(aimed(3), 12);
    expect(settle).not.toHaveBeenCalled();
  });

  it("counts a play from outside the store", () => {
    const { store, video, settle } = setup();
    // The store does not know of this play, such as from a media key.
    video.paused = false;
    store.getState().syncPlay(key, video);
    seekTo(store, 3);
    expect(settle).toHaveBeenCalledTimes(1);
  });

  it("does not count a play again when its event comes behind the pause of the seek", () => {
    const { store, video, settle } = setup();
    store.getState().play();
    seekTo(store, 3);
    expect(settle).toHaveBeenCalledTimes(1);

    // The event of that play finds the element paused.
    store.getState().syncPlay(key, video);
    store.getState().releaseSeekHold(key, video);
    expect(video.currentTime).toBeCloseTo(aimed(3), 12);
    fireSeeked(store, key, video);
    seekTo(store, 5);
    expect(video.currentTime).toBeCloseTo(aimed(5), 12);
    expect(settle).toHaveBeenCalledTimes(1);
  });

  it("does not wait with no function, or with one that the preview took back", () => {
    const store = createPlaybackStore();
    const video = load(store, null);
    store.getState().syncPresentedFrame(key, 0, 1, video);
    playOn(store, video);
    seekTo(store, 3);
    expect(video.currentTime).toBeCloseTo(aimed(3), 12);
    fireSeeked(store, key, video);

    const settle = vi.fn();
    store.getState().setSeekSettler(key, video, settle);
    playOn(store, video);
    store.getState().setSeekSettler(key, video, null);
    seekTo(store, 5);
    expect(video.currentTime).toBeCloseTo(aimed(5), 12);
    expect(settle).not.toHaveBeenCalled();
  });

  it("leaves the queue behind a seek as it was when the preview gave no function", () => {
    const store = createPlaybackStore();
    const video = load(store, null);
    store.getState().syncPresentedFrame(key, 0, 1, video);
    // The hold of a MediaSource source, and in it a play that sends the seek and a new request.
    store.getState().holdSeeks(key, video);
    seekTo(store, 3);
    store.getState().play();
    seekTo(store, 5);
    expect(video.currentTime).toBeCloseTo(aimed(3), 12);
    fireSeeked(store, key, video);
    expect(video.currentTime).toBeCloseTo(aimed(5), 12);
  });

  it("starts a seek that waits when the preview takes the function back and ends the hold", () => {
    const { store, video, settle } = setup();
    playOn(store, video);
    seekTo(store, 3);
    // With the function, the seek to 5 s would wait again for this play.
    store.getState().play();
    fireSeeked(store, key, video);
    seekTo(store, 5);
    store.getState().setSeekSettler(key, video, null);
    store.getState().releaseSeekHold(key, video);
    expect(video.currentTime).toBeCloseTo(aimed(5), 12);
    expect(settle).toHaveBeenCalledTimes(1);
  });

  it("takes no function for another element or another source", () => {
    const { store, video, settle } = setup();
    const other = vi.fn();
    store.getState().setSeekSettler(key, createFakeVideo(), other);
    store.getState().setSeekSettler("other", video, other);
    store.getState().setSeekSettler("other", video, null);
    playOn(store, video);
    seekTo(store, 3);
    expect(other).not.toHaveBeenCalled();
    expect(settle).toHaveBeenCalledTimes(1);
  });

  it.each([
    [
      "a detach",
      (store: PlaybackStore, video: FakeVideo) => store.getState().detach(key, video),
    ],
    ["an attach", () => undefined],
    ["a reset", (store: PlaybackStore) => store.getState().reset()],
  ])("%s drops the wait, the function and the memory of the play", (_name, drop) => {
    const { store, video, settle } = setup();
    playOn(store, video);
    seekTo(store, 3);
    // The element plays once more in the wait.
    store.getState().play();
    drop(store, video);

    // The wait and the play of the old element do not reach the new one.
    const settleNext = vi.fn();
    const next = load(store, settleNext);
    store.getState().syncPresentedFrame(key, 0, 1, next);
    seekTo(store, 5);
    expect(next.currentTime).toBeCloseTo(aimed(5), 12);
    expect(settleNext).not.toHaveBeenCalled();
    store.getState().releaseSeekHold(key, video);
    expect(next.currentTimeSets).toBe(1);

    // Neither does its function.
    drop(store, next);
    const last = load(store, null);
    store.getState().syncPresentedFrame(key, 0, 1, last);
    playOn(store, last);
    seekTo(store, 7);
    expect(last.currentTime).toBeCloseTo(aimed(7), 12);
    expect(settle).toHaveBeenCalledTimes(1);
    expect(settleNext).not.toHaveBeenCalled();
  });
});
