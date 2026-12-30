import { describe, expect, it } from "vitest";
import { getSourceRevisionKey } from "@/features/media";
import type { Pts } from "@/types/project";
import { createPlaybackStore, SAME_PRESENTATION_TOLERANCE_SECONDS } from "./store";
import { aimed } from "./seekTestSupport";
import {
  createFakeVideo,
  identityA,
  identityB,
  sourceA,
  sourceB,
} from "./storeTestSupport";
import type { PlaybackSource } from "./types";

describe("Playback Store & PTS Presentation Engine", () => {
  describe("PTS Calibration & Inferred PTS from RVFC", () => {
    it("calibrates first presented frame to videoStartPts and infers later PTS with slope-one mapping", () => {
      const store = createPlaybackStore();
      const video = createFakeVideo();

      store.getState().attach(sourceA, video);
      store.getState().syncReady(identityA, video);
      expect(store.getState().calibrationStatus).toBe("calibrating");
      expect(store.getState().presentedFrame).toBeNull();

      // First RVFC callback at mediaTime 0.0
      store.getState().syncPresentedFrame(identityA, 0.0, 1, video);
      expect(store.getState().calibrationStatus).toBe("ready");
      expect(store.getState().presentedFrame).toEqual({
        mediaTime: 0.0,
        inferredSourcePts: "0",
      });

      // Second RVFC callback 1.0s later (25 ticks delta at tb25)
      store.getState().syncPresentedFrame(identityA, 1.0, 26, video);
      expect(store.getState().calibrationStatus).toBe("ready");
      expect(store.getState().presentedFrame).toEqual({
        mediaTime: 1.0,
        inferredSourcePts: "25",
      });

      // Third RVFC callback at 2.04s (51 ticks delta at tb25)
      store.getState().syncPresentedFrame(identityA, 2.04, 52, video);
      expect(store.getState().presentedFrame).toEqual({
        mediaTime: 2.04,
        inferredSourcePts: "51",
      });
    });

    it("calibrates correctly with nonzero videoStartPts and nonzero initial mediaTime (no seekable origin)", () => {
      const store = createPlaybackStore();
      const video = createFakeVideo();

      // sourceB has videoStartPts "1000"
      store.getState().attach(sourceB, video);

      // The media timeline of this source starts at 1.5s. An element without metadata reports
      // 0, and the browser moves currentTime to the start of the timeline when it loads the
      // metadata, which is the event syncReady models.
      video.readyState = 1;
      video.currentTime = 1.5;
      store.getState().syncReady(identityB, video);

      // Browser begins playback at mediaTime 1.5s
      store.getState().syncPresentedFrame(identityB, 1.5, 1, video);
      expect(store.getState().calibrationStatus).toBe("ready");
      expect(store.getState().presentedFrame).toEqual({
        mediaTime: 1.5,
        inferredSourcePts: "1000",
      });

      // Next frame at mediaTime 2.501s (~30 frames later in 1001/30000 timebase = ~30 ticks)
      const deltaSeconds = (30 * 1001) / 30000;
      store.getState().syncPresentedFrame(identityB, 1.5 + deltaSeconds, 31, video);
      expect(store.getState().presentedFrame).toEqual({
        mediaTime: 1.5 + deltaSeconds,
        inferredSourcePts: "1030",
      });
    });

    it("calibrates correctly with negative videoStartPts (ADR 002)", () => {
      const store = createPlaybackStore();
      const video = createFakeVideo();

      const negativeSource: PlaybackSource = {
        ...sourceA,
        videoStartPts: "-50" as Pts,
      };
      const negIdentity = getSourceRevisionKey(negativeSource);

      store.getState().attach(negativeSource, video);
      store.getState().syncReady(negIdentity, video);

      // First callback
      store.getState().syncPresentedFrame(negIdentity, 0.0, 1, video);
      expect(store.getState().calibrationStatus).toBe("ready");
      expect(store.getState().presentedFrame).toEqual({
        mediaTime: 0.0,
        inferredSourcePts: "-50",
      });

      // 1.0s later (25 ticks at tb25): -50 + 25 = -25
      store.getState().syncPresentedFrame(negIdentity, 1.0, 26, video);
      expect(store.getState().presentedFrame).toEqual({
        mediaTime: 1.0,
        inferredSourcePts: "-25",
      });

      // 2.0s later (50 ticks at tb25): -50 + 50 = 0
      store.getState().syncPresentedFrame(negIdentity, 2.0, 51, video);
      expect(store.getState().presentedFrame).toEqual({
        mediaTime: 2.0,
        inferredSourcePts: "0",
      });
    });
  });

  describe("Missing start_pts & Missing RVFC", () => {
    it("handles missing start_pts by setting calibrationStatus to unavailable while allowing playback", () => {
      const store = createPlaybackStore();
      const video = createFakeVideo();

      const noStartPtsSource: PlaybackSource = {
        ...sourceA,
        videoStartPts: null,
      };
      const identity = getSourceRevisionKey(noStartPtsSource);

      store.getState().attach(noStartPtsSource, video);
      store.getState().syncReady(identity, video);

      expect(store.getState().calibrationStatus).toBe("unavailable");
      expect(store.getState().presentedFrame).toBeNull();

      // RVFC callback does not make calibration ready
      store.getState().syncPresentedFrame(identity, 0.0, 1, video);
      expect(store.getState().calibrationStatus).toBe("unavailable");
      expect(store.getState().presentedFrame).toBeNull();

      // Playback still works
      store.getState().play();
      expect(store.getState().isPlaying).toBe(true);
      expect(video.playCalls).toBe(1);

      store.getState().pause();
      expect(store.getState().isPlaying).toBe(false);

      // seekToPts fails
      store.getState().seekToPts("0" as Pts);
      expect(store.getState().error).toBe("seekFailed");
    });

    it("handles missing RVFC without corrupting playback state", () => {
      const store = createPlaybackStore();
      const video = createFakeVideo();

      store.getState().attach(sourceA, video);
      store.getState().syncReady(identityA, video);
      store.getState().syncPresentationUnavailable(identityA, video);

      // Element plays and pauses without any RVFC calls
      store.getState().play();
      expect(store.getState().isPlaying).toBe(true);

      store.getState().pause();
      expect(store.getState().isPlaying).toBe(false);

      expect(store.getState().calibrationStatus).toBe("unavailable");
      expect(store.getState().presentedFrame).toBeNull();
    });
  });

  describe("Duplicate Inferred PTS Detection & Precision Loss", () => {
    it("detects a later distinct presented frame that maps to the same inferred PTS and makes precision unavailable", () => {
      const store = createPlaybackStore();
      const video = createFakeVideo();

      store.getState().attach(sourceA, video);
      store.getState().syncReady(identityA, video);

      // 1. Initial calibration callback
      store.getState().syncPresentedFrame(identityA, 0.0, 1, video);
      expect(store.getState().calibrationStatus).toBe("ready");
      expect(store.getState().presentedFrame?.inferredSourcePts).toBe("0");

      // A mediaTime 10 ms later identifies a distinct presentation, even without
      // presentedFrames. The time base of 1/25 s maps it to the same PTS.
      store.getState().syncPresentedFrame(identityA, 0.01, undefined, video);

      // Calibration becomes unavailable
      expect(store.getState().calibrationStatus).toBe("unavailable");
      expect(store.getState().presentedFrame).toBeNull();

      // Subsequent frame callbacks do not restore precision
      store.getState().syncPresentedFrame(identityA, 1.0, 26, video);
      expect(store.getState().calibrationStatus).toBe("unavailable");
      expect(store.getState().presentedFrame).toBeNull();
    });

    it("does not trigger duplicate detection when mediaTime identifies the same presentation", () => {
      const store = createPlaybackStore();
      const video = createFakeVideo();

      store.getState().attach(sourceA, video);
      store.getState().syncReady(identityA, video);

      store.getState().syncPresentedFrame(identityA, 0.0, 1, video);
      expect(store.getState().calibrationStatus).toBe("ready");

      store.getState().syncPresentedFrame(identityA, 0.0, 2, video);
      expect(store.getState().calibrationStatus).toBe("ready");
      expect(store.getState().presentedFrame?.inferredSourcePts).toBe("0");
    });

    it("does not deny a source for one frame that WebKit reports 1e-7 s apart (ADR 083)", () => {
      // A remux of an FLV to MP4: times in milliseconds, in a time base of 1/16000 s, and the
      // first frame at 21 ms.
      const remux: PlaybackSource = {
        ...sourceA,
        path: "/media/remux.mp4",
        videoTimeBase: { n: 1, d: 16000 },
        videoStartPts: "336" as Pts,
        avgFrameRate: { n: 30, d: 1 },
        rFrameRate: { n: 30, d: 1 },
      };
      const key = getSourceRevisionKey(remux);
      const store = createPlaybackStore();
      const video = createFakeVideo();
      store.getState().attach(remux, video);
      store.getState().syncReady(key, video);
      store.getState().syncPresentedFrame(key, 0.021, 1, video);
      expect(store.getState().calibrationStatus).toBe("ready");

      // A seek that ends while the element plays, to the frame at 1.354 s. The double of the
      // target lies just below that time, and WebKit reports the target cut to 1e-7 s. The next
      // callback reports the same frame at its own time.
      store.getState().syncPresentedFrame(key, 1.3539999, 40, video);
      expect(store.getState().presentedFrame?.inferredSourcePts).toBe("21664");
      store.getState().syncPresentedFrame(key, 1.354, 41, video);

      expect(store.getState().calibrationStatus).toBe("ready");
      expect(store.getState().presentedFrame).toEqual({
        mediaTime: 1.354,
        inferredSourcePts: "21664",
      });
      // The next frame infers its own PTS.
      store.getState().syncPresentedFrame(key, 1.388, 42, video);
      expect(store.getState().calibrationStatus).toBe("ready");
      expect(store.getState().presentedFrame?.inferredSourcePts).toBe("22208");

      // No denial of the source stays: a new attach of it calibrates.
      store.getState().detach(key, video);
      store.getState().attach(remux, createFakeVideo());
      expect(store.getState().calibrationStatus).toBe("calibrating");
    });

    // The time base of 1/25 s maps the last two callbacks of each case to one PTS. Each case
    // that ends unavailable first passes a pair inside the tolerance, which the rule denied
    // before ADR 083, so every case fails with the exact comparison.
    it.each([
      { lead: [0], last: SAME_PRESENTATION_TOLERANCE_SECONDS / 2, status: "ready" },
      { lead: [0], last: SAME_PRESENTATION_TOLERANCE_SECONDS, status: "ready" },
      {
        lead: [0, SAME_PRESENTATION_TOLERANCE_SECONDS / 2],
        last: (5 * SAME_PRESENTATION_TOLERANCE_SECONDS) / 2,
        status: "unavailable",
      },
      {
        lead: [0, 0.04],
        last: 0.04 - SAME_PRESENTATION_TOLERANCE_SECONDS / 2,
        status: "ready",
      },
      {
        lead: [0, 0.04, 0.04 - SAME_PRESENTATION_TOLERANCE_SECONDS / 2],
        last: 0.04 - (5 * SAME_PRESENTATION_TOLERANCE_SECONDS) / 2,
        status: "unavailable",
      },
    ])(
      "applies the duplicate PTS rule only to callbacks further apart than the tolerance: $lead, $last",
      ({ lead, last, status }) => {
        const store = createPlaybackStore();
        const video = createFakeVideo();
        store.getState().attach(sourceA, video);
        store.getState().syncReady(identityA, video);
        lead.forEach((mediaTime, index) => {
          store.getState().syncPresentedFrame(identityA, mediaTime, index + 1, video);
        });
        expect(store.getState().calibrationStatus).toBe("ready");

        store.getState().syncPresentedFrame(identityA, last, lead.length + 1, video);
        expect(store.getState().calibrationStatus).toBe(status);
      },
    );

    it.each([Number.NaN, Infinity, -1])(
      "makes calibration unavailable for invalid RVFC mediaTime %s",
      (mediaTime) => {
        const store = createPlaybackStore();
        const video = createFakeVideo();
        store.getState().attach(sourceA, video);
        store.getState().syncReady(identityA, video);

        store.getState().syncPresentedFrame(identityA, mediaTime, undefined, video);
        expect(store.getState().calibrationStatus).toBe("unavailable");
        expect(store.getState().presentedFrame).toBeNull();
      },
    );

    it("makes ready calibration unavailable when inference conversion fails", () => {
      const store = createPlaybackStore();
      const video = createFakeVideo();
      store.getState().attach(sourceA, video);
      store.getState().syncReady(identityA, video);
      store.getState().syncPresentedFrame(identityA, 0, undefined, video);
      expect(store.getState().calibrationStatus).toBe("ready");

      store
        .getState()
        .syncPresentedFrame(identityA, Number.MAX_VALUE, undefined, video);
      expect(store.getState().calibrationStatus).toBe("unavailable");
      expect(store.getState().presentedFrame).toBeNull();
    });
  });

  describe("calibrationAnchorMediaTime (ADR 062)", () => {
    it("keeps the anchor when a navigation that waited for it clears the frame", () => {
      const store = createPlaybackStore();
      const video = createFakeVideo();
      store.getState().attach(sourceA, video);
      store.getState().syncReady(identityA, video);
      expect(store.getState().calibrationAnchorMediaTime()).toBeNull();

      // A seek before the first frame callback waits for the anchor (ADR 022).
      store.getState().seekToPts("50" as Pts);
      expect(store.getState().hasDeferredNavigation).toBe(true);
      store.getState().syncPresentedFrame(identityA, 0, 1, video);

      // The same update makes the calibration ready and runs the seek, which clears the frame.
      expect(store.getState().calibrationStatus).toBe("ready");
      expect(store.getState().presentedFrame).toBeNull();
      expect(store.getState().calibrationAnchorMediaTime()).toBe(0);
    });

    it("is null when the calibration is unavailable and after a detach", () => {
      const store = createPlaybackStore();
      const video = createFakeVideo();
      store.getState().attach(sourceA, video);
      store.getState().syncReady(identityA, video);
      store.getState().syncPresentedFrame(identityA, 0, 1, video);
      expect(store.getState().calibrationAnchorMediaTime()).toBe(0);

      store.getState().detach(identityA, video);
      expect(store.getState().calibrationAnchorMediaTime()).toBeNull();

      const other = createFakeVideo();
      store.getState().attach(sourceA, other);
      store.getState().syncReady(identityA, other);
      store.getState().syncPresentationUnavailable(identityA, other);
      expect(store.getState().calibrationStatus).toBe("unavailable");
      expect(store.getState().calibrationAnchorMediaTime()).toBeNull();
    });
  });

  // ADR 003 does not require the browser media timeline to start at 0, and every other
  // position the timeline reports is seconds elapsed from the start of the source. The clock
  // and the approximate seek carry the origin so both sit on that one axis.
  describe("Browser Timeline Origin", () => {
    /**
     * Mounts a source whose browser media timeline starts at `origin`.
     *
     * React creates the node, so the element reports 0 at attach time; the browser moves
     * currentTime to the start of the timeline when metadata loads, which is the reading
     * syncReady takes.
     */
    function attachWithOrigin(
      store: ReturnType<typeof createPlaybackStore>,
      origin: number,
      duration?: number,
    ) {
      const video = createFakeVideo({ duration });
      store.getState().attach(sourceA, video);
      video.readyState = 1;
      video.currentTime = origin;
      video.seeking = false;
      store.getState().syncReady(identityA, video);
      return video;
    }

    it("keeps the raw position while metadata has not loaded", () => {
      const store = createPlaybackStore();
      const video = createFakeVideo({ initialCurrentTime: 5 });
      store.getState().attach(sourceA, video);

      store.getState().syncBrowserTime(identityA, video);
      expect(store.getState().approximateBrowserTimeSeconds).toBe(5);
    });

    it("reports elapsed source seconds for a timeline that starts away from 0", () => {
      const store = createPlaybackStore();
      const video = attachWithOrigin(store, 5, 65);

      store.getState().syncBrowserTime(identityA, video);
      expect(store.getState().approximateBrowserTimeSeconds).toBe(0);

      video.currentTime = 12;
      store.getState().syncBrowserTime(identityA, video);
      expect(store.getState().approximateBrowserTimeSeconds).toBe(7);
    });

    it("offsets an approximate seek by the origin, so the seek and the clock agree", () => {
      const store = createPlaybackStore();
      const video = attachWithOrigin(store, 5, 65);
      store.getState().syncBrowserDuration(identityA, video);
      store.getState().syncPresentationUnavailable(identityA, video);

      store.getState().seekApproximate(10);
      expect(video.currentTime).toBe(15);

      store.getState().syncBrowserTime(identityA, video);
      expect(store.getState().approximateBrowserTimeSeconds).toBe(10);
    });

    it("clamps an offset approximate seek to the browser duration", () => {
      const store = createPlaybackStore();
      const video = attachWithOrigin(store, 5, 65);
      store.getState().syncBrowserDuration(identityA, video);
      store.getState().syncPresentationUnavailable(identityA, video);

      store.getState().seekApproximate(100);
      expect(video.currentTime).toBe(65);
    });

    // The three seek actions null presentedFrame, so a calibrated source falls back to this
    // clock for the length of every seek. A missing origin would jump the playhead forward
    // and snap it back when RVFC lands.
    it("agrees with the inferred PTS of a calibrated source at the same position", () => {
      const store = createPlaybackStore();
      const video = attachWithOrigin(store, 5, 65);

      store.getState().syncPresentedFrame(identityA, 5, 1, video);
      expect(store.getState().calibrationStatus).toBe("ready");
      // videoStartPts of sourceA, which is elapsed second 0 of the source
      expect(store.getState().presentedFrame?.inferredSourcePts).toBe("0");

      store.getState().syncBrowserTime(identityA, video);
      expect(store.getState().approximateBrowserTimeSeconds).toBe(0);
    });

    it("takes the origin again for the next attachment", () => {
      const store = createPlaybackStore();
      const video = attachWithOrigin(store, 5, 65);
      store.getState().syncBrowserTime(identityA, video);
      expect(store.getState().approximateBrowserTimeSeconds).toBe(0);

      store.getState().detach(identityA, video);
      const secondVideo = attachWithOrigin(store, 2);

      secondVideo.currentTime = 3;
      store.getState().syncBrowserTime(identityA, secondVideo);
      expect(store.getState().approximateBrowserTimeSeconds).toBe(1);
    });
  });

  describe("Calibration Anchor Guard", () => {
    it("refuses the anchor when a re-attached element already played past the start", () => {
      const store = createPlaybackStore();
      const video = createFakeVideo({ readyState: 1 });

      // Load and calibrate normally
      store.getState().attach(sourceA, video);
      store.getState().syncPresentedFrame(identityA, 0.0, 1, video);
      expect(store.getState().calibrationStatus).toBe("ready");

      // The user plays to 42.4s
      video.currentTime = 42.4;
      store.getState().syncPresentedFrame(identityA, 42.4, 1061, video);
      expect(store.getState().presentedFrame?.inferredSourcePts).toBe("1060");

      // The same file is imported again: the element is detached and re-attached where it stands
      store.getState().detach(identityA, video);
      store.getState().attach(sourceA, video);
      expect(store.getState().calibrationStatus).toBe("calibrating");

      // The first callback after the re-attach reports the position the element already reached.
      // It must not become the anchor of videoStartPts.
      store.getState().syncPresentedFrame(identityA, 42.4, 1062, video);
      expect(store.getState().calibrationStatus).toBe("unavailable");
      expect(store.getState().presentedFrame).toBeNull();

      // A later callback does not restore precision either
      store.getState().syncPresentedFrame(identityA, 43.4, 1087, video);
      expect(store.getState().calibrationStatus).toBe("unavailable");
      expect(store.getState().presentedFrame).toBeNull();
    });

    it("accepts the anchor when the re-attached element still stands where it was attached", () => {
      const store = createPlaybackStore();
      const video = createFakeVideo({ readyState: 1 });

      store.getState().attach(sourceA, video);
      store.getState().detach(identityA, video);
      store.getState().attach(sourceA, video);

      store.getState().syncPresentedFrame(identityA, 0.0, 1, video);
      expect(store.getState().calibrationStatus).toBe("ready");
      expect(store.getState().presentedFrame?.inferredSourcePts).toBe("0");
    });

    it("refuses the anchor when the element moved between the attach and the first callback", () => {
      const store = createPlaybackStore();
      const video = createFakeVideo({ readyState: 1 });

      store.getState().attach(sourceA, video);

      // The element was seeked before the frame callback loop reported anything
      video.currentTime = 42.4;
      store.getState().syncPresentedFrame(identityA, 42.4, 1061, video);

      expect(store.getState().calibrationStatus).toBe("unavailable");
      expect(store.getState().presentedFrame).toBeNull();
    });

    it("takes the baseline from the timeline start the browser reports with the metadata", () => {
      const store = createPlaybackStore();
      const video = createFakeVideo();

      // sourceB reports videoStartPts "1000" and its browser timeline starts at 1.5s, while an
      // element without metadata still reports currentTime 0. The baseline recorded at the
      // attach would refuse the first callback at 1.5, so loading the metadata takes it again.
      store.getState().attach(sourceB, video);
      video.readyState = 1;
      video.currentTime = 1.5;
      store.getState().syncReady(identityB, video);
      store.getState().syncPresentedFrame(identityB, 1.5, 1, video);

      expect(store.getState().calibrationStatus).toBe("ready");
      expect(store.getState().presentedFrame?.inferredSourcePts).toBe("1000");
    });

    it("refuses the anchor when an element without metadata moved before the first callback", () => {
      const store = createPlaybackStore();
      // The application attaches the node React has just created, which reports readyState 0
      const video = createFakeVideo();

      store.getState().attach(sourceA, video);

      // The element left the start before the frame callback loop reported anything
      video.currentTime = 42.4;
      store.getState().syncPresentedFrame(identityA, 42.4, 1061, video);

      expect(store.getState().calibrationStatus).toBe("unavailable");
      expect(store.getState().presentedFrame).toBeNull();
    });

    it("keeps the anchor after a ruler click that precedes the first presented frame", () => {
      const store = createPlaybackStore();
      const video = createFakeVideo({ duration: 600 });

      // React mounts the node, so the element carries no metadata yet
      store.getState().attach(sourceA, video);
      expect(store.getState().calibrationStatus).toBe("calibrating");

      // Loaded metadata makes the ruler clickable
      video.readyState = 1;
      store.getState().syncReady(identityA, video);
      store.getState().syncBrowserDuration(identityA, video);

      // The user clicks the ruler at half of a 10-minute clip before the first RVFC callback.
      // The seek waits for the anchor, so the element stays at the start.
      store.getState().seekApproximate(300);
      expect(video.currentTimeSets).toBe(0);
      expect(store.getState().seekTargetSeconds).toBe(300);

      // The first callback reports the first frame, which anchors videoStartPts. The click
      // then runs.
      store.getState().syncPresentedFrame(identityA, 0, 1, video);
      expect(store.getState().calibrationStatus).toBe("ready");
      expect(video.currentTime).toBe(aimed(300));
      expect(store.getState().presentedFrame).toBeNull();

      store.getState().syncPresentedFrame(identityA, 300, 2, video);
      expect(store.getState().presentedFrame?.inferredSourcePts).toBe("7500");
    });

    it("keeps the anchor after a nominal step that precedes the first presented frame", () => {
      const store = createPlaybackStore();
      const video = createFakeVideo();

      store.getState().attach(sourceA, video);
      video.readyState = 1;
      store.getState().syncReady(identityA, video);

      // The step waits for the anchor, so the first callback is still the first frame
      store.getState().seekNominal(1);
      expect(video.currentTimeSets).toBe(0);

      store.getState().syncPresentedFrame(identityA, 0, 1, video);
      expect(store.getState().calibrationStatus).toBe("ready");
      // The step runs on the frame grid, to the middle of frame 1
      expect(video.currentTime).toBeCloseTo(0.06, 9);

      store.getState().syncPresentedFrame(identityA, 0.04, 2, video);
      expect(store.getState().calibrationStatus).toBe("ready");
      expect(store.getState().presentedFrame?.inferredSourcePts).toBe("1");
    });

    it("keeps calibration ready for a seek that follows the anchor", () => {
      const store = createPlaybackStore();
      const video = createFakeVideo({ duration: 600 });

      store.getState().attach(sourceA, video);
      video.readyState = 1;
      store.getState().syncReady(identityA, video);
      store.getState().syncBrowserDuration(identityA, video);

      store.getState().syncPresentedFrame(identityA, 0, 1, video);
      expect(store.getState().calibrationStatus).toBe("ready");

      store.getState().seekApproximate(300);
      store.getState().syncPresentedFrame(identityA, 300, 2, video);
      expect(store.getState().calibrationStatus).toBe("ready");
      expect(store.getState().presentedFrame?.inferredSourcePts).toBe("7500");
    });

    it("clears the recorded seek when the element is attached again", () => {
      const store = createPlaybackStore();
      const video = createFakeVideo({ duration: 600 });

      store.getState().attach(sourceA, video);
      video.readyState = 1;
      store.getState().syncReady(identityA, video);
      store.getState().syncBrowserDuration(identityA, video);
      store.getState().seekApproximate(300);

      // A new import returns the element to the start of the source
      store.getState().detach(identityA, video);
      video.currentTime = 0;
      store.getState().attach(sourceA, video);

      store.getState().syncPresentedFrame(identityA, 0, 1, video);
      expect(store.getState().calibrationStatus).toBe("ready");
      expect(store.getState().presentedFrame?.inferredSourcePts).toBe("0");
    });
  });

  describe("Precision Denial Held Against the Source (ADR 003)", () => {
    it("keeps a duplicate-PTS denial across a re-attachment of the same source", () => {
      const store = createPlaybackStore();
      const video = createFakeVideo();

      store.getState().attach(sourceA, video);
      store.getState().syncReady(identityA, video);
      store.getState().syncPresentedFrame(identityA, 0.0, 1, video);
      store.getState().syncPresentedFrame(identityA, 0.01, 2, video);
      expect(store.getState().calibrationStatus).toBe("unavailable");

      // Re-import of the same file: the element is detached and attached again
      store.getState().detach(identityA, video);
      store.getState().attach(sourceA, video);

      expect(store.getState().calibrationStatus).toBe("unavailable");
      store.getState().syncPresentedFrame(identityA, 0.0, 1, video);
      expect(store.getState().calibrationStatus).toBe("unavailable");
      expect(store.getState().presentedFrame).toBeNull();
    });

    it("keeps an invalid mediaTime denial across a re-attachment of the same source", () => {
      const store = createPlaybackStore();
      const video = createFakeVideo();

      store.getState().attach(sourceA, video);
      store.getState().syncPresentedFrame(identityA, Number.NaN, 1, video);
      expect(store.getState().calibrationStatus).toBe("unavailable");

      store.getState().detach(identityA, video);
      store.getState().attach(sourceA, video);

      expect(store.getState().calibrationStatus).toBe("unavailable");
      store.getState().syncPresentedFrame(identityA, 0.0, 1, video);
      expect(store.getState().presentedFrame).toBeNull();
    });

    it("keeps an unsafe conversion denial across a re-attachment of the same source", () => {
      const store = createPlaybackStore();
      const video = createFakeVideo();

      store.getState().attach(sourceA, video);
      store.getState().syncPresentedFrame(identityA, 0.0, 1, video);
      store.getState().syncPresentedFrame(identityA, Number.MAX_VALUE, 2, video);
      expect(store.getState().calibrationStatus).toBe("unavailable");

      store.getState().detach(identityA, video);
      store.getState().attach(sourceA, video);

      expect(store.getState().calibrationStatus).toBe("unavailable");
    });

    it("denies precision for the failing source only, and not for another source", () => {
      const store = createPlaybackStore();
      const videoA = createFakeVideo();

      store.getState().attach(sourceA, videoA);
      store.getState().syncPresentedFrame(identityA, 0.0, 1, videoA);
      store.getState().syncPresentedFrame(identityA, 0.01, 2, videoA);
      expect(store.getState().calibrationStatus).toBe("unavailable");

      const videoB = createFakeVideo();
      store.getState().attach(sourceB, videoB);
      expect(store.getState().calibrationStatus).toBe("calibrating");
    });

    it("tries a source again once the file on disk has a new revision key", () => {
      const store = createPlaybackStore();
      const video = createFakeVideo();

      store.getState().attach(sourceA, video);
      store.getState().syncPresentedFrame(identityA, 0.0, 1, video);
      store.getState().syncPresentedFrame(identityA, 0.01, 2, video);
      expect(store.getState().calibrationStatus).toBe("unavailable");

      // The file changed on disk, so its revision key changed
      const editedSource: PlaybackSource = { ...sourceA, mtime: sourceA.mtime + 60 };
      store.getState().attach(editedSource, createFakeVideo());
      expect(store.getState().calibrationStatus).toBe("calibrating");
    });
  });
});
