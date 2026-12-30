import { describe, expect, it } from "vitest";
import {
  EXTENT_END_SEEK_OPTIONS,
  planBoundarySeek,
  planEndSeek,
  type ShortcutProbe,
} from "@/components/layout/shortcutCommands";
import { getSourceRevisionKey } from "@/features/media";
import { canMarkIn } from "@/features/timeline";
import type { Pts, TickCount } from "@/types/project";
import { getDisplayedElapsedSeconds } from "./presentation";
import { createPlaybackStore, type PlaybackStore } from "./store";
import { aimed } from "./seekTestSupport";
import {
  createFakeVideo,
  fireSeeked,
  identityA,
  sourceA,
  toMicrosecondClock,
} from "./storeTestSupport";
import type { PlaybackSource } from "./types";

describe("Playback Store & PTS Presentation Engine", () => {
  describe("A Frame Callback That Runs Before seeked (ADR 022)", () => {
    // The HTML specification does not order the frame callback of a seek against the end of the
    // seek. In the ready state, a callback that runs while the element still reports `seeking`
    // sets presentedFrame and keeps the display target, and a paused element may present no
    // later frame. `seeked` then clears the target when that frame holds the element position.

    /** The probe facts that the keyboard layer reads (ADR 026). */
    function probeOf(source: PlaybackSource): ShortcutProbe {
      return {
        videoStartPts: source.videoStartPts,
        videoTimeBase: source.videoTimeBase,
        videoDurationTicks: source.videoDurationTicks ?? null,
        approximateDurationSeconds: source.approximateDurationSeconds ?? null,
        avgFrameRate: source.avgFrameRate ?? null,
        rFrameRate: source.rFrameRate ?? null,
      };
    }

    /** sourceA with its extent in ticks: 250 frames at 25 fps on 1/25, 10 s. */
    const gridExtentSource: PlaybackSource = {
      ...sourceA,
      path: "/media/clipA-extent.mp4",
      videoDurationTicks: "250" as TickCount,
    };

    /**
     * Off the frame grid: a variable rate on 1/90000. The nominal interval is 100 / 2997 s, 3003
     * ticks. The frames follow the real rate of 30: they start 3000 ticks apart, so each frame is
     * shorter than the nominal interval, and the last frame of the extent starts at PTS 897000.
     */
    const offGridSource: PlaybackSource = {
      path: "/media/phone-vfr.mp4",
      size: 4096,
      mtime: 1724977500,
      videoTimeBase: { n: 1, d: 90000 },
      videoStartPts: "0" as Pts,
      videoDurationTicks: "900000" as TickCount,
      approximateDurationSeconds: 10,
      avgFrameRate: { n: 2997, d: 100 },
      rFrameRate: { n: 30, d: 1 },
    };

    /**
     * Off the frame grid: a constant 23.976 fps on the coarse time base 1/24. One tick is almost
     * one interval, so frame k starts at tick k for most k, and two frames start one tick apart.
     */
    const coarseSource: PlaybackSource = {
      path: "/media/coarse.mkv",
      size: 4096,
      mtime: 1724977600,
      videoTimeBase: { n: 1, d: 24 },
      videoStartPts: "0" as Pts,
      videoDurationTicks: "240" as TickCount,
      approximateDurationSeconds: 10,
      avgFrameRate: { n: 24000, d: 1001 },
      rFrameRate: { n: 24000, d: 1001 },
    };

    /**
     * A source calibrated at 0 whose element stands at `pts`, with the frame at `pts` on screen and
     * no seek pending. `frame(mediaTime)` reports a presented frame, as RVFC does.
     */
    function settledOn(source: PlaybackSource, pts: string, duration?: number) {
      const store = createPlaybackStore();
      const video = createFakeVideo({
        duration,
        clampToDuration: duration !== undefined,
      });
      const key = getSourceRevisionKey(source);
      let presented = 0;
      const frame = (mediaTime: number): void => {
        store.getState().syncPresentedFrame(key, mediaTime, ++presented, video);
      };
      store.getState().attach(source, video);
      video.readyState = 1;
      store.getState().syncReady(key, video);
      frame(0);
      expect(store.getState().calibrationStatus).toBe("ready");
      store.getState().seekToPts(pts as Pts);
      fireSeeked(store, key, video);
      frame((Number(pts) * source.videoTimeBase.n) / source.videoTimeBase.d);
      expect(store.getState().presentedFrame?.inferredSourcePts).toBe(pts);
      expect(store.getState().seekTargetSeconds).toBeNull();
      return { store, video, key, frame };
    }

    it("clears the target at seeked when the only callback of a paused seek ran during the seek, and a boundary key on that frame does nothing", () => {
      const { store, video, key, frame } = settledOn(sourceA, "25");

      store.getState().seekToPts("50" as Pts);
      expect(video.seeking).toBe(true);
      frame(2.0);
      expect(store.getState().presentedFrame?.inferredSourcePts).toBe("50");
      expect(store.getState().seekTargetSeconds).toBe(2.0);
      // While the target stays, Go to In would seek onto the frame on screen, which can bring no
      // frame callback and leave presentedFrame null (ADR 026).
      expect(planBoundarySeek(store.getState(), true, "50" as Pts, null)).toEqual({
        kind: "seekToPts",
        pts: "50",
      });

      fireSeeked(store, key, video);
      expect(store.getState().seekTargetSeconds).toBeNull();
      expect(store.getState().presentedFrame?.inferredSourcePts).toBe("50");
      expect(
        getDisplayedElapsedSeconds(
          store.getState(),
          sourceA.videoStartPts,
          sourceA.videoTimeBase,
        ),
      ).toBe(2.0);
      expect(planBoundarySeek(store.getState(), true, "50" as Pts, null)).toBeNull();
      expect(canMarkIn("ready", store.getState().presentedFrame, true)).toBe(true);
    });

    it("a play after that clear plays from the element position with no seek", () => {
      const { store, video, key, frame } = settledOn(sourceA, "25");
      store.getState().seekToPts("50" as Pts);
      frame(2.0);
      fireSeeked(store, key, video);
      expect(store.getState().seekTargetSeconds).toBeNull();
      const sets = video.currentTimeSets;

      store.getState().play();
      expect(video.playCalls).toBe(1);
      expect(video.currentTimeSets).toBe(sets);
      expect(store.getState().isPlaying).toBe(true);
      frame(2.04);
      expect(store.getState().presentedFrame?.inferredSourcePts).toBe("51");
      expect(store.getState().seekTargetSeconds).toBeNull();
    });

    it("on the frame grid, clears the target of a step at seeked, and the next step starts from the frame on screen", () => {
      const { store, video, key, frame } = settledOn(sourceA, "50");

      store.getState().seekNominal(1);
      // The element seeks to the middle of frame 51, and the playhead shows its start.
      expect(video.currentTime).toBeCloseTo(2.06, 9);
      expect(store.getState().seekTargetSeconds).toBeCloseTo(2.04, 9);
      frame(2.04);
      fireSeeked(store, key, video);
      expect(store.getState().seekTargetSeconds).toBeNull();
      expect(store.getState().presentedFrame?.inferredSourcePts).toBe("51");

      store.getState().seekNominal(1);
      expect(video.currentTime).toBeCloseTo(2.1, 9);
      expect(store.getState().seekTargetSeconds).toBeCloseTo(2.08, 9);
    });

    it("on the frame grid, keeps the target when the callback during the seek reports the frame before the target or the frame a step started from", () => {
      // Go to In from the frame before it: the late callback of that frame runs during the seek.
      const goToIn = settledOn(sourceA, "49");
      goToIn.store.getState().seekToPts("50" as Pts);
      goToIn.frame(1.96);
      expect(goToIn.store.getState().presentedFrame?.inferredSourcePts).toBe("49");
      fireSeeked(goToIn.store, identityA, goToIn.video);
      expect(goToIn.store.getState().seekTargetSeconds).toBe(2.0);
      // The frame of the seek arrives after seeked and clears the target.
      goToIn.frame(2.0);
      expect(goToIn.store.getState().seekTargetSeconds).toBeNull();

      // A step: the late callback of the frame it started from runs during the seek.
      const step = settledOn(sourceA, "50");
      step.store.getState().seekNominal(1);
      step.frame(2.0);
      fireSeeked(step.store, identityA, step.video);
      expect(step.store.getState().seekTargetSeconds).toBeCloseTo(2.04, 9);
      step.frame(2.04);
      expect(step.store.getState().seekTargetSeconds).toBeNull();
    });

    it("on the frame grid, a step that the end clamped clears the target on the last frame of the extent, and End and a step then do nothing", () => {
      const { store, video, key, frame } = settledOn(gridExtentSource, "245");

      store.getState().seekNominal(10);
      // The end position clamps the target, and the display shows the last frame of the extent.
      expect(video.currentTime).toBe(10);
      expect(store.getState().seekTargetSeconds).toBeCloseTo(249 / 25, 9);
      frame(249 / 25);
      fireSeeked(store, key, video);
      // The element stands one interval after the start of frame 249, where the index of the
      // position names frame 250, which does not exist. Frame 249 holds that position.
      expect(store.getState().seekTargetSeconds).toBeNull();
      expect(store.getState().presentedFrame?.inferredSourcePts).toBe("249");

      const shown = { ...store.getState(), displayedStepPts: null };
      expect(planEndSeek(shown, true, probeOf(gridExtentSource), null)).toBeNull();
      const sets = video.currentTimeSets;
      store.getState().seekNominal(1);
      expect(video.currentTimeSets).toBe(sets);
      expect(store.getState().presentedFrame?.inferredSourcePts).toBe("249");
    });

    it("on the frame grid without the extent in ticks, a step that the end clamped keeps the target until the next frame", () => {
      // No rule names the last frame without the extent, so the target stays, as before.
      const { store, video, key, frame } = settledOn(sourceA, "245");
      store.getState().seekNominal(10);
      expect(video.currentTime).toBe(10);
      frame(249 / 25);
      fireSeeked(store, key, video);
      expect(store.getState().seekTargetSeconds).toBe(10);
    });

    it("on the frame grid, the late callback of the last frame of the extent keeps the target after a seek past the frame after it", () => {
      // The extent can leave out frames of the source, and a click past it can show one of them.
      const { store, video, key, frame } = settledOn(gridExtentSource, "249");
      store.getState().seekToPts("260" as Pts);
      expect(video.currentTime).toBe(aimed(10.4));
      frame(249 / 25);
      fireSeeked(store, key, video);
      expect(store.getState().seekTargetSeconds).toBe(10.4);
      // The frame of the seek arrives after seeked and clears the target.
      frame(10.4);
      expect(store.getState().seekTargetSeconds).toBeNull();
      expect(store.getState().presentedFrame?.inferredSourcePts).toBe("260");
    });

    it("on the frame grid, a seek to the end of the extent shows its last frame, and that callback during the seek clears the target", () => {
      // Go to Out on an Out at the end of the extent, or a click at the right end of the ruler.
      const { store, video, key, frame } = settledOn(gridExtentSource, "245", 10);
      store.getState().seekToPts("250" as Pts);
      expect(video.currentTime).toBe(10);
      frame(249 / 25);
      fireSeeked(store, key, video);
      expect(store.getState().seekTargetSeconds).toBeNull();
      expect(store.getState().presentedFrame?.inferredSourcePts).toBe("249");
    });

    it("on the frame grid of a 1 µs time base, keeps the target on the late callback of the frame one tick after the position", () => {
      // 25 fps on 1/1000000. The position one tick before frame 50 has the index of frame 50 by
      // the margin, and frame 50 starts within the rounding after it, so only the tick threshold
      // keeps the target.
      const fineGridSource: PlaybackSource = {
        ...sourceA,
        path: "/media/clipA-fine.mkv",
        videoTimeBase: { n: 1, d: 1000000 },
      };
      const { store, video, key, frame } = settledOn(fineGridSource, "2000000");

      store.getState().seekToPts("1999999" as Pts);
      expect(video.currentTime).toBeCloseTo(1.999999 + 4e-7, 9);
      frame(2.0);
      fireSeeked(store, key, video);
      expect(store.getState().seekTargetSeconds).toBeCloseTo(1.999999, 9);
      // The frame that holds the position arrives and clears the target.
      frame(1.96);
      expect(store.getState().seekTargetSeconds).toBeNull();
      expect(store.getState().presentedFrame?.inferredSourcePts).toBe("1960000");
    });

    it("on a time base of 1 µs, keeps the target on the late callback of a frame one or two ticks after the position", () => {
      // The seek back of a segment playback aims at `outPts - 1`, the last tick before a frame
      // (ADR 026). On a tick this fine, the rounding of a web view cannot tell that frame from
      // the frame that holds the position.
      const fineSource: PlaybackSource = {
        ...offGridSource,
        path: "/media/phone-vfr-fine.mkv",
        videoTimeBase: { n: 1, d: 1000000 },
        videoDurationTicks: "10000000" as TickCount,
      };
      for (const ticksBefore of [1, 2]) {
        const { store, video, key, frame } = settledOn(fineSource, "1234567");

        const position = (1234567 - ticksBefore) / 1e6;
        store.getState().seekToPts(String(1234567 - ticksBefore) as Pts);
        expect(video.currentTime).toBeCloseTo(position + 4e-7, 9);
        frame(1.234567);
        fireSeeked(store, key, video);
        expect(store.getState().seekTargetSeconds).toBeCloseTo(position, 9);
        // The frame that holds the position arrives and clears the target.
        frame(1.201234);
        expect(store.getState().seekTargetSeconds).toBeNull();
        expect(store.getState().presentedFrame?.inferredSourcePts).toBe("1201234");
      }
    });

    // A web view can round each time to the whole microsecond: the mediaTime of a frame, the
    // calibrated first frame, which is such a mediaTime, and the position that it reads back
    // after a seek. Here the first frame starts away from 0, at its PTS, so no time lies on a
    // whole microsecond.
    const microsecondCases = [
      {
        label: "29.97 fps on the frame grid of 1/90000",
        videoTimeBase: { n: 1, d: 90000 },
        avgFrameRate: { n: 30000, d: 1001 },
        rFrameRate: { n: 30000, d: 1001 },
        startTicks: 77777,
        frameTicks: 3003,
      },
      {
        label: "a variable rate on 1/90000",
        videoTimeBase: { n: 1, d: 90000 },
        avgFrameRate: { n: 2997, d: 100 },
        rFrameRate: { n: 30, d: 1 },
        startTicks: 77777,
        frameTicks: 3000,
      },
      {
        label: "29.97 fps on the coarse time base 1/30",
        videoTimeBase: { n: 1, d: 30 },
        avgFrameRate: { n: 30000, d: 1001 },
        rFrameRate: { n: 30000, d: 1001 },
        startTicks: 7,
        frameTicks: 1,
      },
    ].flatMap((sourceCase) =>
      (["round", "truncate"] as const).map((clock) => ({ ...sourceCase, clock })),
    );

    it.each(microsecondCases)(
      "$label, with a $clock microsecond clock: the frame of each seek clears the target at seeked, and the late callback of the frame before keeps it",
      ({
        label,
        videoTimeBase,
        avgFrameRate,
        rFrameRate,
        startTicks,
        frameTicks,
        clock,
      }) => {
        const frameCount = 300;
        const source: PlaybackSource = {
          path: `/media/microseconds-${label}.mp4`,
          size: 4096,
          mtime: 1724977700,
          videoTimeBase,
          videoStartPts: String(startTicks) as Pts,
          videoDurationTicks: String(frameCount * frameTicks) as TickCount,
          approximateDurationSeconds:
            (frameCount * frameTicks * videoTimeBase.n) / videoTimeBase.d,
          avgFrameRate,
          rFrameRate,
        };
        const key = getSourceRevisionKey(source);
        const store = createPlaybackStore();
        const video = createFakeVideo({ microsecondClock: clock });
        const ptsOf = (k: number): Pts => String(startTicks + k * frameTicks) as Pts;
        // The browser time of frame k, from its PTS, on the clock of the web view.
        const timeOf = (k: number): number =>
          toMicrosecondClock(
            ((startTicks + k * frameTicks) * videoTimeBase.n) / videoTimeBase.d,
            clock,
          );
        let presented = 0;
        const frame = (k: number): void => {
          store.getState().syncPresentedFrame(key, timeOf(k), ++presented, video);
          expect(store.getState().presentedFrame?.inferredSourcePts).toBe(ptsOf(k));
        };
        const settleOn = (k: number): void => {
          store.getState().seekToPts(ptsOf(k));
          fireSeeked(store, key, video);
          frame(k);
          expect(store.getState().seekTargetSeconds).toBeNull();
        };
        store.getState().attach(source, video);
        video.readyState = 1;
        store.getState().syncReady(key, video);
        frame(0);
        expect(store.getState().calibrationStatus).toBe("ready");

        for (let k = 1; k < frameCount; k++) {
          // The callback of frame k runs during the seek to it.
          settleOn(k - 1);
          store.getState().seekToPts(ptsOf(k));
          frame(k);
          fireSeeked(store, key, video);
          expect(store.getState().seekTargetSeconds).toBeNull();

          // The late callback of frame k - 1 runs during the seek to frame k.
          settleOn(k - 1);
          store.getState().seekToPts(ptsOf(k));
          frame(k - 1);
          fireSeeked(store, key, video);
          expect(store.getState().seekTargetSeconds).not.toBeNull();
          frame(k);
          expect(store.getState().seekTargetSeconds).toBeNull();
        }
      },
    );

    it("off the frame grid, a seek to the PTS of a frame clears the target at seeked when its callback ran during the seek", () => {
      const { store, video, key, frame } = settledOn(offGridSource, "90000");

      store.getState().seekToPts("93000" as Pts);
      frame(93000 / 90000);
      expect(store.getState().seekTargetSeconds).not.toBeNull();
      fireSeeked(store, key, video);
      expect(store.getState().seekTargetSeconds).toBeNull();
      expect(store.getState().presentedFrame?.inferredSourcePts).toBe("93000");
      expect(planBoundarySeek(store.getState(), true, "93000" as Pts, null)).toBeNull();
    });

    it("off the frame grid, the late callback of the frame before a seek to the PTS of a frame keeps the target", () => {
      const { store, video, key, frame } = settledOn(offGridSource, "90000");

      store.getState().seekToPts("93000" as Pts);
      // The frame before starts 3000 ticks earlier, less than one nominal interval before the
      // position, and it does not hold the position.
      expect(93000 / 90000 - 1).toBeLessThan(100 / 2997);
      frame(1);
      fireSeeked(store, key, video);
      expect(store.getState().seekTargetSeconds).toBeCloseTo(93000 / 90000, 9);
      expect(planBoundarySeek(store.getState(), true, "90000" as Pts, null)).toEqual({
        kind: "seekToPts",
        pts: "90000",
      });
      // The frame of the seek arrives after seeked and clears the target.
      frame(93000 / 90000);
      expect(store.getState().seekTargetSeconds).toBeNull();
      expect(store.getState().presentedFrame?.inferredSourcePts).toBe("93000");
    });

    it("on a coarse time base, frames one tick apart: the late callback of the frame before keeps the target, and the callback of the frame of the seek clears it at seeked", () => {
      const { store, video, key, frame } = settledOn(coarseSource, "24");

      // Frame 24 starts one tick, less than one nominal interval, before PTS 25.
      store.getState().seekToPts("25" as Pts);
      frame(1.0);
      fireSeeked(store, key, video);
      expect(store.getState().seekTargetSeconds).toBeCloseTo(25 / 24, 9);
      frame(25 / 24);
      expect(store.getState().seekTargetSeconds).toBeNull();

      store.getState().seekToPts("26" as Pts);
      frame(26 / 24);
      expect(store.getState().seekTargetSeconds).not.toBeNull();
      fireSeeked(store, key, video);
      expect(store.getState().seekTargetSeconds).toBeNull();
      expect(store.getState().presentedFrame?.inferredSourcePts).toBe("26");
    });

    it("off the frame grid, a step and End land later in their frame and keep the target until the next frame", () => {
      // No frame boundary is known off the grid, so a position more than one tick after the
      // start of the frame on screen keeps the target, as before.
      const { store, video, key, frame } = settledOn(offGridSource, "90000");

      store.getState().seekNominal(1);
      expect(video.currentTime).toBe(aimed(1 + 100 / 2997));
      frame(93000 / 90000);
      fireSeeked(store, key, video);
      expect(store.getState().seekTargetSeconds).toBeCloseTo(aimed(1 + 100 / 2997), 9);
      expect(store.getState().presentedFrame?.inferredSourcePts).toBe("93000");

      // End: the last frame starts 2999 ticks before the last tick.
      store.getState().seekToPts("899999" as Pts, EXTENT_END_SEEK_OPTIONS);
      expect(video.currentTime).toBeCloseTo(aimed(899999 / 90000), 9);
      frame(897000 / 90000);
      fireSeeked(store, key, video);
      expect(store.getState().seekTargetSeconds).toBeCloseTo(899999 / 90000, 9);
      expect(store.getState().presentedFrame?.inferredSourcePts).toBe("897000");
    });

    it("keeps the target at seeked after a scrub seek, also on the frame that holds its position, and the exact seek of the release clears it", () => {
      // WebView2 has no fastSeek, so a scrub seek assigns currentTime (ADR 022).
      const { store, video, key, frame } = settledOn(sourceA, "25");

      store.getState().seekToPts("50" as Pts, { scrub: true });
      expect(video.currentTime).toBe(aimed(2.0));
      frame(2.0);
      fireSeeked(store, key, video);
      expect(store.getState().seekTargetSeconds).toBe(2.0);

      // The release seeks exactly to the same time, and its frame arrives during the seek.
      store.getState().seekToPts("50" as Pts);
      expect(video.seeking).toBe(true);
      frame(2.0);
      expect(store.getState().seekTargetSeconds).toBe(2.0);
      fireSeeked(store, key, video);
      expect(store.getState().seekTargetSeconds).toBeNull();
    });

    it("keeps a deferred target at seeked, and clears the target of the seek that the anchor runs when its frame arrived during that seek", () => {
      const store = createPlaybackStore();
      const video = createFakeVideo();
      store.getState().attach(sourceA, video);
      video.readyState = 1;
      store.getState().syncReady(identityA, video);
      expect(store.getState().calibrationStatus).toBe("calibrating");

      store.getState().seekToPts("50" as Pts);
      expect(store.getState().hasDeferredNavigation).toBe(true);
      expect(video.currentTimeSets).toBe(0);
      // The request has not reached the element, so no seeked event answers it.
      fireSeeked(store, identityA, video);
      expect(store.getState().seekTargetSeconds).toBe(2.0);
      expect(store.getState().hasDeferredNavigation).toBe(true);

      // The anchor runs the seek, and its frame arrives before seeked.
      store.getState().syncPresentedFrame(identityA, 0.0, 1, video);
      expect(store.getState().calibrationStatus).toBe("ready");
      expect(video.currentTime).toBe(aimed(2.0));
      expect(video.seeking).toBe(true);
      store.getState().syncPresentedFrame(identityA, 2.0, 2, video);
      expect(store.getState().seekTargetSeconds).toBe(2.0);
      fireSeeked(store, identityA, video);
      expect(store.getState().seekTargetSeconds).toBeNull();
      expect(store.getState().presentedFrame?.inferredSourcePts).toBe("50");
    });

    it("keeps the target while a queued seek runs, and clears it at the seeked of the last seek", () => {
      const { store, video, key, frame } = settledOn(sourceA, "25");

      store.getState().seekToPts("50" as Pts);
      store.getState().seekToPts("75" as Pts);
      expect(video.currentTime).toBe(aimed(2.0));
      // The frame of the first seek arrives while it runs.
      frame(2.0);
      fireSeeked(store, key, video);
      expect(video.currentTime).toBe(aimed(3.0));
      expect(store.getState().seekTargetSeconds).toBe(3.0);

      // The frame of the queued seek arrives while it runs.
      frame(3.0);
      expect(store.getState().seekTargetSeconds).toBe(3.0);
      fireSeeked(store, key, video);
      expect(store.getState().seekTargetSeconds).toBeNull();
      expect(store.getState().presentedFrame?.inferredSourcePts).toBe("75");
    });

    it("clears the target when a queued seek lands on the frame that the first seek presented, which brings no later callback", () => {
      const { store, video, key, frame } = settledOn(sourceA, "25");

      store.getState().seekToPts("50" as Pts);
      // A position inside frame 50, which spans 2.00 s to 2.04 s.
      store.getState().seekApproximate(2.01);
      frame(2.0);
      fireSeeked(store, key, video);
      expect(video.currentTime).toBe(2.01);
      expect(store.getState().seekTargetSeconds).toBe(2.01);

      // The frame on screen does not change, so no frame callback comes.
      fireSeeked(store, key, video);
      expect(store.getState().seekTargetSeconds).toBeNull();
      expect(store.getState().presentedFrame?.inferredSourcePts).toBe("50");
    });

    describe("A Seek That Lands on the Frame on Screen and Brings No Frame Callback", () => {
      // Every seek sets presentedFrame to null. A paused seek that lands on the frame on screen
      // may bring no frame callback, and the edit actions would stay disabled until the next
      // seek. At seeked, the store restores the last frame that a frame callback confirmed when
      // that frame holds the position of the element, by the rule above.

      /** True when Mark In is enabled with no current segment. */
      function markInEnabled(store: PlaybackStore): boolean {
        const state = store.getState();
        return canMarkIn(state.calibrationStatus, state.presentedFrame, true);
      }

      it.each([
        {
          label: "a click inside it",
          seek: (store: PlaybackStore) => store.getState().seekApproximate(2.01),
        },
        {
          label: "a click near its end",
          seek: (store: PlaybackStore) => store.getState().seekApproximate(2.035),
        },
        {
          label: "Go to In on its PTS",
          seek: (store: PlaybackStore) => store.getState().seekToPts("50" as Pts),
        },
      ])(
        "on the frame grid, $label restores the frame on screen at seeked, clears the target and enables Mark In",
        ({ seek }) => {
          const { store, video, key } = settledOn(sourceA, "50");

          seek(store);
          expect(video.seeking).toBe(true);
          expect(store.getState().presentedFrame).toBeNull();
          expect(markInEnabled(store)).toBe(false);

          // The frame on screen does not change, so no frame callback comes.
          fireSeeked(store, key, video);
          expect(store.getState().presentedFrame).toEqual({
            mediaTime: 2.0,
            inferredSourcePts: "50",
          });
          expect(store.getState().seekTargetSeconds).toBeNull();
          expect(store.getState().calibrationStatus).toBe("ready");
          expect(markInEnabled(store)).toBe(true);
          // The playhead shows the frame on screen.
          expect(
            getDisplayedElapsedSeconds(
              store.getState(),
              sourceA.videoStartPts,
              sourceA.videoTimeBase,
            ),
          ).toBe(2.0);
        },
      );

      it("off the frame grid, restores the frame for a seek to its exact PTS", () => {
        const { store, video, key } = settledOn(offGridSource, "93000");

        store.getState().seekToPts("93000" as Pts);
        expect(store.getState().presentedFrame).toBeNull();
        fireSeeked(store, key, video);
        expect(store.getState().presentedFrame?.inferredSourcePts).toBe("93000");
        expect(store.getState().seekTargetSeconds).toBeNull();
        expect(markInEnabled(store)).toBe(true);
      });

      it("on the frame grid, a seek to the end of the extent from its last frame restores that frame by the rule of the index after it", () => {
        // Go to Out on an Out at the end of the extent, or a click at the right end of the ruler,
        // while the last frame of the extent is on screen. The position has the index of the end
        // of the extent, which the last frame also holds.
        const { store, video, key } = settledOn(gridExtentSource, "249", 10);

        store.getState().seekToPts("250" as Pts);
        expect(video.currentTime).toBe(10);
        expect(store.getState().presentedFrame).toBeNull();
        fireSeeked(store, key, video);
        expect(store.getState().presentedFrame?.inferredSourcePts).toBe("249");
        expect(store.getState().seekTargetSeconds).toBeNull();
        expect(markInEnabled(store)).toBe(true);
      });

      describe("with no length in ticks and a frame table", () => {
        // The last frame starts at 11967. The frame before it starts at 11933, or at 11947 with uneven
        // times. The element ends at 12.6 s, with the audio.
        const onGrid: PlaybackSource = {
          ...sourceA,
          path: "/media/live.flv",
          videoTimeBase: { n: 1, d: 1000 },
          approximateDurationSeconds: 12.6,
          avgFrameRate: { n: 30, d: 1 },
          rFrameRate: { n: 30, d: 1 },
        };
        const uneven: PlaybackSource = { ...onGrid, avgFrameRate: { n: 2497, d: 100 } };

        function settledWithTable(
          source: PlaybackSource,
          pts: string,
          lastFrameStart: number | null = 11.967,
        ) {
          const settled = settledOn(source, pts, 12.6);
          const frameStarts = [source === uneven ? 11.947 : 11.933, 11.967];
          settled.store.getState().syncFrameTable(settled.key, settled.video, {
            frameStarts: () => frameStarts,
            lastFrameStart: () => lastFrameStart,
          });
          return settled;
        }

        // The import adds one nominal interval to the start of the last frame, rounded up to a tick.
        describe.each([
          { file: "on the frame grid", source: onGrid, end: 12001 },
          { file: "off the frame grid", source: uneven, end: 12008 },
        ])("$file", ({ source, end }) => {
          it.each<[string, (store: PlaybackStore) => void]>([
            ["to the end", (store) => store.getState().seekToPts(String(end) as Pts)],
            [
              "to the last tick",
              (store) => store.getState().seekToPts(String(end - 1) as Pts),
            ],
            ["of one frame step", (store) => void store.getState().seekNominal(1)],
            [
              "to the end of the audio",
              (store) => store.getState().seekApproximate(12.6),
            ],
          ])("a seek %s from the last frame restores that frame", (_, seek) => {
            const { store, video, key } = settledWithTable(source, "11967");
            seek(store);
            expect(video.seeking).toBe(true);
            expect(markInEnabled(store)).toBe(false);

            fireSeeked(store, key, video);
            expect(store.getState().presentedFrame).toEqual({
              mediaTime: 11.967,
              inferredSourcePts: "11967",
            });
            expect(store.getState().seekTargetSeconds).toBeNull();
            expect(markInEnabled(store)).toBe(true);
          });

          it("clears the target of a seek to the end when the callback of the last frame ran during the seek", () => {
            const { store, video, key, frame } = settledWithTable(source, "11967");
            store.getState().seekToPts(String(end) as Pts);
            frame(11.967);
            expect(store.getState().seekTargetSeconds).toBeCloseTo(end / 1000, 9);
            fireSeeked(store, key, video);
            expect(store.getState().seekTargetSeconds).toBeNull();
            expect(store.getState().presentedFrame?.inferredSourcePts).toBe("11967");
          });

          it("a step to the last frame waits for its frame callback", () => {
            const before = source === uneven ? "11947" : "11933";
            const { store, video, key, frame } = settledWithTable(source, before);
            store.getState().seekNominal(1);
            fireSeeked(store, key, video);
            expect(store.getState().presentedFrame).toBeNull();
            expect(markInEnabled(store)).toBe(false);

            frame(11.967);
            expect(store.getState().presentedFrame?.inferredSourcePts).toBe("11967");
            expect(store.getState().seekTargetSeconds).toBeNull();
            expect(markInEnabled(store)).toBe(true);
          });

          it("a step back from the last frame waits for its frame callback", () => {
            const { store, video, key, frame } = settledWithTable(source, "11967");
            store.getState().seekNominal(-1);
            fireSeeked(store, key, video);
            expect(store.getState().presentedFrame).toBeNull();
            expect(markInEnabled(store)).toBe(false);

            frame(source === uneven ? 11.947 : 11.933);
            expect(markInEnabled(store)).toBe(true);
          });

          it("a seek to the end waits for a frame callback while the table does not know the last frame", () => {
            const { store, video, key, frame } = settledWithTable(
              source,
              "11967",
              null,
            );
            store.getState().seekToPts(String(end) as Pts);
            fireSeeked(store, key, video);
            expect(store.getState().presentedFrame).toBeNull();
            expect(store.getState().seekTargetSeconds).toBeCloseTo(end / 1000, 9);
            expect(markInEnabled(store)).toBe(false);

            frame(11.967);
            expect(store.getState().seekTargetSeconds).toBeNull();
            expect(markInEnabled(store)).toBe(true);
          });
        });

        it.each([
          ["on", { n: 50, d: 1 }],
          ["off", { n: 4_490_000, d: 90_003 }],
        ])(
          "%s the frame grid, a seek to the end from a frame one tick in front of the last one waits for a frame callback",
          (_, avgFrameRate) => {
            // An MPEG-TS that joins two recordings can end like this.
            const joined: PlaybackSource = {
              ...onGrid,
              path: "/media/joined.ts",
              videoTimeBase: { n: 1, d: 90_000 },
              avgFrameRate,
              rFrameRate: { n: 50, d: 1 },
            };
            const { store, video, key, frame } = settledOn(joined, "178299", 2.1);
            store.getState().syncFrameTable(key, video, {
              frameStarts: () => [178_299 / 90_000],
              lastFrameStart: () => 178_300 / 90_000,
            });
            store.getState().seekToPts("180100" as Pts);
            fireSeeked(store, key, video);
            expect(store.getState().presentedFrame).toBeNull();
            expect(markInEnabled(store)).toBe(false);

            frame(178_300 / 90_000);
            expect(store.getState().presentedFrame?.inferredSourcePts).toBe("178300");
            expect(markInEnabled(store)).toBe(true);
          },
        );
      });

      it("on the frame grid, a seek past the index after the extent does not restore its last frame", () => {
        // The extent can leave out frames of the source, and a seek past it can show one of
        // them, so the last frame of the extent does not hold that position.
        const { store, video, key } = settledOn(gridExtentSource, "249");

        store.getState().seekToPts("260" as Pts);
        fireSeeked(store, key, video);
        expect(store.getState().presentedFrame).toBeNull();
        expect(store.getState().seekTargetSeconds).toBe(10.4);
        expect(markInEnabled(store)).toBe(false);
      });

      it("off the frame grid, keeps presentedFrame null and the target for a seek into the middle of the frame, and the frame callback still confirms it", () => {
        const { store, video, key, frame } = settledOn(offGridSource, "93000");

        // The next frame starts at PTS 96000, but off the grid no frame boundary is known, so a
        // position more than one tick after the start of the frame keeps the target.
        store.getState().seekToPts("94500" as Pts);
        fireSeeked(store, key, video);
        expect(store.getState().presentedFrame).toBeNull();
        expect(store.getState().seekTargetSeconds).toBeCloseTo(94500 / 90000, 9);
        expect(markInEnabled(store)).toBe(false);

        frame(93000 / 90000);
        expect(store.getState().presentedFrame?.inferredSourcePts).toBe("93000");
        expect(store.getState().seekTargetSeconds).toBeNull();
        expect(store.getState().calibrationStatus).toBe("ready");
      });

      it.each([
        {
          label: "the start of the next frame, on the grid",
          source: sourceA,
          from: "50",
          seek: (store: PlaybackStore) => store.getState().seekApproximate(2.04),
        },
        {
          label: "the frame before, on the grid",
          source: sourceA,
          from: "50",
          seek: (store: PlaybackStore) => store.getState().seekApproximate(1.99),
        },
        {
          label: "a frame far away, on the grid",
          source: sourceA,
          from: "50",
          seek: (store: PlaybackStore) => store.getState().seekToPts("75" as Pts),
        },
        {
          label: "the PTS of the next frame, off the grid",
          source: offGridSource,
          from: "90000",
          seek: (store: PlaybackStore) => store.getState().seekToPts("93000" as Pts),
        },
      ])(
        "does not restore the frame for a position in another frame: $label",
        ({ source, from, seek }) => {
          const { store, video, key } = settledOn(source, from);

          seek(store);
          const target = store.getState().seekTargetSeconds;
          expect(target).not.toBeNull();
          fireSeeked(store, key, video);
          expect(store.getState().presentedFrame).toBeNull();
          expect(store.getState().seekTargetSeconds).toBe(target);
          expect(markInEnabled(store)).toBe(false);
        },
      );

      it("does not restore the frame while a seek is queued, and restores it at the seeked of the last seek", () => {
        const { store, video, key } = settledOn(sourceA, "50");

        store.getState().seekApproximate(2.01);
        store.getState().seekApproximate(2.02);
        expect(video.currentTime).toBe(2.01);
        fireSeeked(store, key, video);
        // The seeked of the first seek starts the queued seek.
        expect(video.currentTime).toBe(2.02);
        expect(store.getState().presentedFrame).toBeNull();
        expect(store.getState().seekTargetSeconds).toBe(2.02);

        fireSeeked(store, key, video);
        expect(store.getState().presentedFrame?.inferredSourcePts).toBe("50");
        expect(store.getState().seekTargetSeconds).toBeNull();
        expect(markInEnabled(store)).toBe(true);
      });

      it("does not restore the frame after a scrub seek, and restores it after the exact seek of the release", () => {
        // WebView2 has no fastSeek, so a scrub seek assigns currentTime (ADR 022).
        const { store, video, key } = settledOn(sourceA, "50");

        store.getState().seekApproximate(2.01, { scrub: true });
        expect(video.currentTime).toBe(2.01);
        fireSeeked(store, key, video);
        expect(store.getState().presentedFrame).toBeNull();
        expect(store.getState().seekTargetSeconds).toBe(2.01);

        store.getState().seekApproximate(2.01);
        fireSeeked(store, key, video);
        expect(store.getState().presentedFrame?.inferredSourcePts).toBe("50");
        expect(store.getState().seekTargetSeconds).toBeNull();
      });

      it("does not restore a frame while a navigation is deferred during the calibration", () => {
        // No frame callback confirms a frame before the anchor.
        const store = createPlaybackStore();
        const video = createFakeVideo();
        store.getState().attach(sourceA, video);
        video.readyState = 1;
        store.getState().syncReady(identityA, video);
        expect(store.getState().calibrationStatus).toBe("calibrating");

        store.getState().seekApproximate(0.01);
        expect(store.getState().hasDeferredNavigation).toBe(true);
        fireSeeked(store, identityA, video);
        expect(store.getState().presentedFrame).toBeNull();
        expect(store.getState().seekTargetSeconds).toBe(0.01);
        expect(store.getState().hasDeferredNavigation).toBe(true);
      });

      it("does not restore the frame when play started before seeked, and the frames of the playback report the frame on screen", () => {
        const { store, video, key, frame } = settledOn(sourceA, "50");

        store.getState().seekApproximate(2.01);
        store.getState().play();
        expect(store.getState().isPlaying).toBe(true);
        expect(video.paused).toBe(false);
        fireSeeked(store, key, video);
        expect(store.getState().presentedFrame).toBeNull();
        expect(store.getState().seekTargetSeconds).toBe(2.01);

        frame(2.04);
        expect(store.getState().presentedFrame?.inferredSourcePts).toBe("51");
        expect(store.getState().seekTargetSeconds).toBeNull();
      });

      it("does not restore the frame while the store plays, also on an element that does not report paused", () => {
        const { store, video, key } = settledOn(sourceA, "50");

        store.getState().seekApproximate(2.01);
        store.getState().play();
        // `paused` is optional on the element, so the play state of the store counts too.
        Reflect.deleteProperty(video, "paused");
        expect(video.paused).toBeUndefined();
        expect(store.getState().isPlaying).toBe(true);
        fireSeeked(store, key, video);
        expect(store.getState().presentedFrame).toBeNull();
        expect(store.getState().seekTargetSeconds).toBe(2.01);
      });

      it("does not restore the frame when the element plays before the store reports it", () => {
        // A media key can start the element; its play event has not run yet.
        const { store, video, key } = settledOn(sourceA, "50");

        store.getState().seekApproximate(2.01);
        video.paused = false;
        expect(store.getState().isPlaying).toBe(false);
        fireSeeked(store, key, video);
        expect(store.getState().presentedFrame).toBeNull();
        expect(store.getState().seekTargetSeconds).toBe(2.01);
      });

      it("does not restore the frame when the calibration is not ready, also when a frame was confirmed before the precision was denied", () => {
        const { store, video, key, frame } = settledOn(sourceA, "50");

        // A distinct mediaTime that infers the same PTS denies precise editing (ADR 003).
        frame(2.001);
        expect(store.getState().calibrationStatus).toBe("unavailable");
        expect(store.getState().presentedFrame).toBeNull();

        store.getState().seekApproximate(2.01);
        fireSeeked(store, key, video);
        expect(store.getState().presentedFrame).toBeNull();
        expect(store.getState().calibrationStatus).toBe("unavailable");
        // Outside the ready state, seeked clears the target, as before.
        expect(store.getState().seekTargetSeconds).toBeNull();
        expect(markInEnabled(store)).toBe(false);
      });

      it("a late callback of the restored frame keeps precise editing, and a later frame is still checked for a distinct PTS", () => {
        const { store, video, key, frame } = settledOn(sourceA, "50");

        store.getState().seekApproximate(2.01);
        fireSeeked(store, key, video);
        expect(store.getState().presentedFrame?.inferredSourcePts).toBe("50");

        // The same frame repeats its mediaTime, so it is not a distinct frame.
        frame(2.0);
        expect(store.getState().calibrationStatus).toBe("ready");
        expect(store.getState().presentedFrame).toEqual({
          mediaTime: 2.0,
          inferredSourcePts: "50",
        });
        expect(store.getState().seekTargetSeconds).toBeNull();
        expect(markInEnabled(store)).toBe(true);

        // The next frame infers the next PTS.
        store.getState().play();
        frame(2.04);
        expect(store.getState().calibrationStatus).toBe("ready");
        expect(store.getState().presentedFrame?.inferredSourcePts).toBe("51");

        // A distinct mediaTime that infers the same PTS as the frame before still denies precise
        // editing (ADR 003).
        frame(2.041);
        expect(store.getState().calibrationStatus).toBe("unavailable");
        expect(store.getState().presentedFrame).toBeNull();
      });

      it("a distinct mediaTime after the restore that infers the PTS of the restored frame still denies precise editing", () => {
        const { store, video, key, frame } = settledOn(sourceA, "50");

        store.getState().seekApproximate(2.01);
        fireSeeked(store, key, video);
        expect(store.getState().presentedFrame?.inferredSourcePts).toBe("50");

        frame(2.001);
        expect(store.getState().calibrationStatus).toBe("unavailable");
        expect(store.getState().presentedFrame).toBeNull();
      });

      it("a segment playback from the restored frame takes the late callback of that frame and stops on its last frame", () => {
        const { store, video, key, frame } = settledOn(sourceA, "50");

        store.getState().seekApproximate(2.01);
        fireSeeked(store, key, video);
        expect(store.getState().presentedFrame?.inferredSourcePts).toBe("50");

        // The last frame of [50, 52) is frame 51.
        store.getState().playSegment("50" as Pts, "52" as Pts);
        expect(store.getState().isPlaying).toBe(true);
        expect(store.getState().playbackStop?.phase).toBe("playing");
        // The late callback of the frame on screen runs while the seek to the In runs.
        frame(2.0);
        fireSeeked(store, key, video);
        expect(store.getState().calibrationStatus).toBe("ready");
        expect(store.getState().playbackStop?.phase).toBe("playing");
        expect(video.paused).toBe(false);

        frame(2.04);
        expect(video.paused).toBe(true);
        expect(store.getState().playbackStop).toMatchObject({
          phase: "stopped",
          restPts: "51",
        });
        expect(store.getState().presentedFrame?.inferredSourcePts).toBe("51");
      });
    });
  });
});
