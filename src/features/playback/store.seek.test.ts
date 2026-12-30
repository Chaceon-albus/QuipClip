import { describe, expect, it } from "vitest";
import { EXTENT_END_SEEK_OPTIONS } from "@/components/layout/shortcutCommands";
import { getSourceRevisionKey } from "@/features/media";
import type { Pts, TickCount } from "@/types/project";
import { createPlaybackStore } from "./store";
import { aimed } from "./seekTestSupport";
import { createFakeVideo, fireSeeked, identityA, sourceA } from "./storeTestSupport";
import type { PlaybackSource } from "./types";

describe("Playback Store & PTS Presentation Engine", () => {
  describe("seekToPts & Pending Seek Until RVFC", () => {
    it("seeks to target PTS via inverse mapping without updating inferred PTS optimistically", () => {
      const store = createPlaybackStore();
      const video = createFakeVideo();

      store.getState().attach(sourceA, video);
      store.getState().syncReady(identityA, video);

      // Calibrate at 0.0
      store.getState().syncPresentedFrame(identityA, 0.0, 1, video);
      expect(store.getState().presentedFrame?.inferredSourcePts).toBe("0");

      // Seek to PTS 50 (at tb25: 50 * 1/25 = 2.0s)
      store.getState().seekToPts("50" as Pts);
      expect(video.currentTime).toBeCloseTo(aimed(2.0), 9);
      expect(video.pauseCalls).toBe(1);

      expect(store.getState().presentedFrame).toBeNull();

      // RVFC fires for the sought frame
      store.getState().syncPresentedFrame(identityA, 2.0, 51, video);
      expect(store.getState().presentedFrame?.inferredSourcePts).toBe("50");
    });

    describe("the aim of the seek", () => {
      const onTimeBase = (d: number): PlaybackSource => ({
        ...sourceA,
        videoTimeBase: { n: 1, d },
        avgFrameRate: { n: 30, d: 1 },
        rFrameRate: { n: 30, d: 1 },
      });
      /** An element of a source on 1/`d`, calibrated at 0. */
      function calibratedOn(d: number) {
        const store = createPlaybackStore();
        const video = createFakeVideo();
        store.getState().attach(onTimeBase(d), video);
        store.getState().syncReady(identityA, video);
        store.getState().syncPresentedFrame(identityA, 0, 1, video);
        return { store, video };
      }

      it.each([
        [1000, 3e-6],
        [15360, 3e-6],
        [90000, 3e-6],
        [1000000, 4e-7],
        [10000000, 4e-8],
      ])(
        "goes behind the start of the tick and stays inside it on 1/%i",
        (d, distance) => {
          const { store, video } = calibratedOn(d);
          const pts = 2 * d - 1;

          store.getState().seekToPts(String(pts) as Pts);

          expect(video.currentTime - pts / d).toBeCloseTo(distance, 10);
          expect(video.currentTime).toBeLessThan((pts + 0.5) / d);
          // The timeline shows the time of the PTS.
          expect(store.getState().seekTargetSeconds).toBe(pts / d);
        },
      );

      it.each([15360, 90000])(
        "reaches each frame on 1/%i after a web view cuts the target to its own time",
        (d) => {
          const { store, video } = calibratedOn(d);
          const early = { chromium: 0, webkit: 0 };
          for (let frame = 1; frame < 600; frame++) {
            const ticks = (frame * d) / 30;
            store.getState().seekToPts(String(ticks) as Pts);
            fireSeeked(store, identityA, video);
            // Chromium rounds the start of the frame to 1 µs, and it cuts the target to 1 µs.
            if (Math.floor(video.currentTime * 1e6) < Math.round((ticks / d) * 1e6)) {
              early.chromium++;
            }
            if (Math.floor(video.currentTime * 1e7) / 1e7 < ticks / d) {
              early.webkit++;
            }
          }
          expect(early).toEqual({ chromium: 0, webkit: 0 });
        },
      );

      it("does not make a step at the edge of the source a seek", () => {
        // Off the frame grid a step compares the position of the element with the edge.
        const store = createPlaybackStore();
        const video = createFakeVideo();
        const source: PlaybackSource = {
          ...onTimeBase(90000),
          avgFrameRate: { n: 2997, d: 100 },
        };
        store.getState().attach(source, video);
        store.getState().syncReady(identityA, video);
        store.getState().syncPresentedFrame(identityA, 0, 1, video);
        store.getState().seekToPts("90000" as Pts);
        fireSeeked(store, identityA, video);
        store.getState().syncPresentedFrame(identityA, 1, 2, video);
        store.getState().seekToPts("0" as Pts);
        fireSeeked(store, identityA, video);
        store.getState().syncPresentedFrame(identityA, 0, 3, video);
        const sets = video.currentTimeSets;
        expect(video.currentTime).toBe(aimed(0));

        expect(store.getState().seekNominal(-1)).toBe("edge");
        expect(video.currentTimeSets).toBe(sets);
      });
    });

    it("reports seekFailed when targetPts is invalid string or causes arithmetic failure", () => {
      const store = createPlaybackStore();
      const video = createFakeVideo();

      store.getState().attach(sourceA, video);
      store.getState().syncReady(identityA, video);
      store.getState().syncPresentedFrame(identityA, 0.0, 1, video);

      // Invalid PTS formats
      store.getState().seekToPts("invalid" as Pts);
      expect(store.getState().error).toBe("seekFailed");

      store.getState().seekToPts("+50" as Pts);
      expect(store.getState().error).toBe("seekFailed");

      store.getState().seekToPts("01" as Pts);
      expect(store.getState().error).toBe("seekFailed");
    });

    it("reports seekFailed when seekToPts is called on a source that cannot calibrate", () => {
      const store = createPlaybackStore();
      const video = createFakeVideo();

      store.getState().attach(sourceA, video);
      store.getState().syncReady(identityA, video);
      store.getState().syncPresentationUnavailable(identityA, video);

      store.getState().seekToPts("25" as Pts);
      expect(store.getState().error).toBe("seekFailed");
      expect(video.currentTimeSets).toBe(0);
    });

    it("defers seekToPts while the calibration is still open, and reports no error", () => {
      const store = createPlaybackStore();
      const video = createFakeVideo();

      store.getState().attach(sourceA, video);
      store.getState().syncReady(identityA, video);

      // Still in calibrating state. The display target needs no anchor.
      store.getState().seekToPts("25" as Pts);
      expect(store.getState().error).toBeNull();
      expect(video.currentTimeSets).toBe(0);
      expect(store.getState().seekTargetSeconds).toBeCloseTo(1.0, 9);
    });

    it("reports seekFailed when video.currentTime setter throws", () => {
      const throwingVideo = createFakeVideo({ throwOnCurrentTimeSet: true });
      const store = createPlaybackStore();

      store.getState().attach(sourceA, throwingVideo);
      store.getState().syncReady(identityA, throwingVideo);
      store.getState().syncPresentedFrame(identityA, 0.0, 1, throwingVideo);

      store.getState().seekToPts("25" as Pts);
      expect(store.getState().error).toBe("seekFailed");
    });
  });

  describe("seekToPts to the End of the Extent (ADR 026)", () => {
    // End off the frame grid: 10 s on 1/90000 at a variable rate, with an audio lead of 0.5 s.
    // The last tick is PTS 899999, and the last frame starts before it, at PTS 897030.
    const vfrSource: PlaybackSource = {
      path: "/media/phone.mp4",
      size: 4096,
      mtime: 1724977000,
      videoTimeBase: { n: 1, d: 90000 },
      videoStartPts: "0" as Pts,
      videoDurationTicks: "900000" as TickCount,
      approximateDurationSeconds: 10,
      avgFrameRate: { n: 2997, d: 100 },
      rFrameRate: { n: 30, d: 1 },
    };
    const vfrKey = getSourceRevisionKey(vfrSource);
    const LEAD = 0.5;
    const LAST_TICK = "899999" as Pts;
    const LAST_TICK_TIME = LEAD + 899999 / 90000;
    const LAST_FRAME_TIME = LEAD + 897030 / 90000;

    /** A calibrated source whose element stands at the last tick, with the last frame on screen. */
    function atExtentEnd() {
      const store = createPlaybackStore();
      const video = createFakeVideo({ duration: 10.6 });
      store.getState().attach(vfrSource, video);
      store.getState().syncReady(vfrKey, video);
      store.getState().syncPresentedFrame(vfrKey, LEAD, 1, video);
      expect(store.getState().calibrationStatus).toBe("ready");

      store.getState().seekToPts(LAST_TICK, EXTENT_END_SEEK_OPTIONS);
      expect(video.currentTimeSets).toBe(1);
      expect(video.currentTime).toBeCloseTo(aimed(LAST_TICK_TIME), 9);
      fireSeeked(store, vfrKey, video);
      store.getState().syncPresentedFrame(vfrKey, LAST_FRAME_TIME, 2, video);
      expect(store.getState().presentedFrame?.inferredSourcePts).toBe("897030");
      expect(store.getState().seekTargetSeconds).toBeNull();
      return { store, video };
    }

    it("does nothing when the element already stands at the last tick with its frame on screen", () => {
      const { store, video } = atExtentEnd();
      const frame = store.getState().presentedFrame;

      store.getState().seekToPts(LAST_TICK, EXTENT_END_SEEK_OPTIONS);
      expect(video.currentTimeSets).toBe(1);
      expect(store.getState().presentedFrame).toBe(frame);
      expect(store.getState().seekTargetSeconds).toBeNull();
      expect(store.getState().error).toBeNull();
    });

    it.each([
      [4e-6, 0],
      [6e-6, 1],
    ])(
      "allows for 5 µs in front of the last tick: at %s s it seeks %s times",
      (gap, seeks) => {
        const { store, video } = atExtentEnd();
        video.currentTime = LAST_TICK_TIME - gap;
        video.seeking = false;
        const sets = video.currentTimeSets;
        store.getState().seekToPts(LAST_TICK, EXTENT_END_SEEK_OPTIONS);
        expect(video.currentTimeSets).toBe(sets + seeks);
      },
    );

    it("does nothing when the element stands after the last tick, as at the end of playback", () => {
      const { store, video } = atExtentEnd();
      store.getState().play();
      // The element plays on to the end of its audio, and the last video frame stays.
      video.currentTime = 10.6;
      video.seeking = false;
      store.getState().syncEnded(vfrKey, video);
      expect(store.getState().isPlaying).toBe(false);
      const sets = video.currentTimeSets;

      store.getState().seekToPts(LAST_TICK, EXTENT_END_SEEK_OPTIONS);
      expect(video.currentTimeSets).toBe(sets);
      expect(store.getState().presentedFrame?.inferredSourcePts).toBe("897030");
    });

    it("seeks from a position before the last tick", () => {
      const { store, video } = atExtentEnd();
      store.getState().seekToPts("450000" as Pts);
      fireSeeked(store, vfrKey, video);
      store.getState().syncPresentedFrame(vfrKey, LEAD + 5, 3, video);
      const sets = video.currentTimeSets;

      store.getState().seekToPts(LAST_TICK, EXTENT_END_SEEK_OPTIONS);
      expect(video.currentTimeSets).toBe(sets + 1);
      expect(video.currentTime).toBeCloseTo(aimed(LAST_TICK_TIME), 9);
    });

    it("seeks from the last tick while a seek is pending, the source plays, or without the option", () => {
      // A pending seek: the element is moving away from the last tick.
      const pending = atExtentEnd();
      pending.store.getState().seekToPts("450000" as Pts);
      pending.store.getState().seekToPts(LAST_TICK, EXTENT_END_SEEK_OPTIONS);
      fireSeeked(pending.store, vfrKey, pending.video);
      expect(pending.video.currentTimeSets).toBe(3);
      expect(pending.video.currentTime).toBeCloseTo(aimed(LAST_TICK_TIME), 9);

      // Playback: the frame on screen changes, and the seek also stops the playback.
      const playing = atExtentEnd();
      playing.store.getState().play();
      playing.store.getState().seekToPts(LAST_TICK, EXTENT_END_SEEK_OPTIONS);
      expect(playing.video.currentTimeSets).toBe(2);
      expect(playing.store.getState().isPlaying).toBe(false);

      // Without the option the store seeks onto the frame on screen, which clears it.
      const plain = atExtentEnd();
      plain.store.getState().seekToPts(LAST_TICK);
      expect(plain.video.currentTimeSets).toBe(2);
      expect(plain.store.getState().presentedFrame).toBeNull();
    });

    describe("an element whose duration ends before the last tick", () => {
      // An MP4 with B-frames and no edit list reports the composition offset as its start PTS,
      // so the calibrated mapping puts the last tick past the end of the element. The element
      // stops the seek of End at its duration.
      const DURATION = 10.45;

      function attachShort() {
        const store = createPlaybackStore();
        const video = createFakeVideo({ duration: DURATION, clampToDuration: true });
        store.getState().attach(vfrSource, video);
        store.getState().syncReady(vfrKey, video);
        store.getState().syncBrowserDuration(vfrKey, video);
        store.getState().syncPresentedFrame(vfrKey, LEAD, 1, video);
        expect(store.getState().runtimeBrowserDurationSeconds).toBe(DURATION);
        return { store, video };
      }

      it("two Ends make one seek", () => {
        const { store, video } = attachShort();
        store.getState().seekToPts(LAST_TICK, EXTENT_END_SEEK_OPTIONS);
        expect(video.currentTimeSets).toBe(1);
        expect(video.currentTime).toBe(DURATION);
        fireSeeked(store, vfrKey, video);
        store.getState().syncPresentedFrame(vfrKey, LEAD + 893700 / 90000, 2, video);
        expect(store.getState().presentedFrame?.inferredSourcePts).toBe("893700");

        store.getState().seekToPts(LAST_TICK, EXTENT_END_SEEK_OPTIONS);
        expect(video.currentTimeSets).toBe(1);
        expect(store.getState().presentedFrame?.inferredSourcePts).toBe("893700");
        expect(store.getState().seekTargetSeconds).toBeNull();
      });

      it("End after the end of playback makes no seek", () => {
        const { store, video } = attachShort();
        store.getState().play();
        video.currentTime = DURATION;
        video.seeking = false;
        store.getState().syncPresentedFrame(vfrKey, LEAD + 893700 / 90000, 2, video);
        store.getState().syncEnded(vfrKey, video);
        const sets = video.currentTimeSets;

        store.getState().seekToPts(LAST_TICK, EXTENT_END_SEEK_OPTIONS);
        expect(video.currentTimeSets).toBe(sets);
        expect(store.getState().presentedFrame?.inferredSourcePts).toBe("893700");
      });

      it("seeks from a position before the duration", () => {
        const { store, video } = attachShort();
        store.getState().seekToPts("450000" as Pts);
        fireSeeked(store, vfrKey, video);
        store.getState().syncPresentedFrame(vfrKey, LEAD + 5, 2, video);

        store.getState().seekToPts(LAST_TICK, EXTENT_END_SEEK_OPTIONS);
        expect(video.currentTimeSets).toBe(2);
        expect(video.currentTime).toBe(DURATION);
      });
    });

    it("defers as any seek while the calibration is open", () => {
      const store = createPlaybackStore();
      const video = createFakeVideo({ duration: 10.6 });
      store.getState().attach(vfrSource, video);
      store.getState().syncReady(vfrKey, video);

      store.getState().seekToPts(LAST_TICK, EXTENT_END_SEEK_OPTIONS);
      expect(video.currentTimeSets).toBe(0);
      expect(store.getState().hasDeferredNavigation).toBe(true);
      expect(store.getState().seekTargetSeconds).toBeCloseTo(899999 / 90000, 9);

      store.getState().syncPresentedFrame(vfrKey, LEAD, 1, video);
      expect(video.currentTimeSets).toBe(1);
      expect(video.currentTime).toBeCloseTo(aimed(LAST_TICK_TIME), 9);
    });
  });
});
