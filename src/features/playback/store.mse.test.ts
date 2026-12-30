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
import type { Pts, TickCount } from "@/types/project";
import { setScrubCue } from "./cue";
import { scrubAudioController } from "./scrubAudio";
import { createPlaybackStore, type PlaybackStore } from "./store";
import { aimed } from "./seekTestSupport";
import {
  createFakeVideo,
  fireSeeked,
  flushAsync,
  fps25,
  identityA,
  sourceA,
} from "./storeTestSupport";
import type { PlaybackMediaElement, PlaybackSource } from "./types";

describe("Playback Store & PTS Presentation Engine", () => {
  describe("A MediaSource Source With a Known Anchor (ADR 046)", () => {
    /**
     * A live recording on 1/1000 that starts at 1234.567 s, played through remux windows. One
     * frame is 40 ticks, and half a frame is 20 ms.
     */
    const flvSource: PlaybackSource = {
      path: "/media/live.flv",
      size: 427000000,
      mtime: 1729000000,
      videoTimeBase: { n: 1, d: 1000 },
      videoStartPts: "1234567" as Pts,
      avgFrameRate: fps25,
      rFrameRate: fps25,
      approximateDurationSeconds: 240,
      mediaSource: true,
      anchorMediaTime: 0,
    };
    const flvKey = getSourceRevisionKey(flvSource);

    let warnSpy: MockInstance<typeof console.warn>;

    beforeEach(() => {
      warnSpy = vi.spyOn(console, "warn").mockImplementation(() => undefined);
    });

    afterEach(() => {
      warnSpy.mockRestore();
    });

    /** Attaches an element for `source` and loads its metadata. */
    function attachWithMetadata(
      store: PlaybackStore,
      video: ReturnType<typeof createFakeVideo> = createFakeVideo({ duration: 240 }),
      source: PlaybackSource = flvSource,
    ): ReturnType<typeof createFakeVideo> {
      store.getState().attach(source, video);
      video.readyState = 1;
      store.getState().syncReady(getSourceRevisionKey(source), video);
      return video;
    }

    describe("the anchor", () => {
      it("is ready at the metadata, before any frame callback", () => {
        const store = createPlaybackStore();
        const video = createFakeVideo({ duration: 240 });
        store.getState().attach(flvSource, video);
        expect(store.getState().calibrationStatus).toBe("calibrating");

        video.readyState = 1;
        store.getState().syncReady(flvKey, video);
        expect(store.getState().isReady).toBe(true);
        expect(store.getState().calibrationStatus).toBe("ready");
        expect(store.getState().presentedFrame).toBeNull();
      });

      it("infers the first presented frame from the anchor, not from videoStartPts", () => {
        const store = createPlaybackStore();
        const video = attachWithMetadata(store);

        // The file starts in the middle of a GOP: the first keyframe is the third frame.
        store.getState().syncPresentedFrame(flvKey, 0.08, 1, video);
        expect(store.getState().calibrationStatus).toBe("ready");
        expect(store.getState().presentedFrame).toEqual({
          mediaTime: 0.08,
          inferredSourcePts: "1234647",
        });

        store.getState().syncPresentedFrame(flvKey, 0.12, 2, video);
        expect(store.getState().presentedFrame).toEqual({
          mediaTime: 0.12,
          inferredSourcePts: "1234687",
        });
      });

      it("takes the anchor at a first frame callback that comes before the metadata", () => {
        const store = createPlaybackStore();
        const video = createFakeVideo({ duration: 240 });
        store.getState().attach(flvSource, video);

        store.getState().syncPresentedFrame(flvKey, 0.08, 1, video);
        expect(store.getState().calibrationStatus).toBe("ready");
        expect(store.getState().presentedFrame?.inferredSourcePts).toBe("1234647");
      });

      it("takes the anchor at attach for an element that already has its metadata", () => {
        const store = createPlaybackStore();
        const video = createFakeVideo({ duration: 240, readyState: 1 });
        store.getState().attach(flvSource, video);
        expect(store.getState().isReady).toBe(true);
        expect(store.getState().calibrationStatus).toBe("ready");
        store.getState().syncPresentedFrame(flvKey, 0.08, 1, video);
        expect(store.getState().presentedFrame?.inferredSourcePts).toBe("1234647");
      });

      it("keeps the anchor when the element loses and regains its data", () => {
        const store = createPlaybackStore();
        const video = attachWithMetadata(store);
        store.getState().syncPresentedFrame(flvKey, 0.08, 1, video);

        store.getState().syncUnready(flvKey, video);
        store.getState().syncReady(flvKey, video);
        expect(store.getState().calibrationStatus).toBe("ready");
        store.getState().syncPresentedFrame(flvKey, 0.12, 2, video);
        expect(store.getState().presentedFrame?.inferredSourcePts).toBe("1234687");
      });

      it.each([Number.NaN, Number.POSITIVE_INFINITY])(
        "takes no known anchor from %s",
        (anchorMediaTime) => {
          const store = createPlaybackStore();
          attachWithMetadata(store, createFakeVideo({ duration: 240 }), {
            ...flvSource,
            anchorMediaTime,
          });
          expect(store.getState().calibrationStatus).toBe("calibrating");
        },
      );

      it("keeps the duplicate PTS rule", () => {
        const store = createPlaybackStore();
        const video = attachWithMetadata(store);
        store.getState().syncPresentedFrame(flvKey, 0.08, 1, video);

        // A distinct presented frame that infers the same PTS.
        store.getState().syncPresentedFrame(flvKey, 0.0804, 2, video);
        expect(store.getState().calibrationStatus).toBe("unavailable");
      });

      it("leaves a source without a known anchor to the first frame callback", () => {
        const store = createPlaybackStore();
        const video = attachWithMetadata(store, createFakeVideo({ duration: 240 }), {
          ...flvSource,
          anchorMediaTime: null,
        });
        expect(store.getState().calibrationStatus).toBe("calibrating");
        store.getState().syncPresentedFrame(flvKey, 0, 1, video);
        expect(store.getState().calibrationStatus).toBe("ready");
        expect(store.getState().presentedFrame?.inferredSourcePts).toBe("1234567");
      });

      it("stays unavailable for a source that lost precise editing", () => {
        const store = createPlaybackStore();
        const first = attachWithMetadata(store);
        store.getState().denySourcePrecision(flvKey, first);
        store.getState().detach(flvKey, first);

        const second = attachWithMetadata(store);
        expect(store.getState().calibrationStatus).toBe("unavailable");
        store.getState().syncPresentedFrame(flvKey, 0, 1, second);
        expect(store.getState().calibrationStatus).toBe("unavailable");
        expect(store.getState().presentedFrame).toBeNull();
      });

      it("runs the request of a reload at once at the metadata of the new element", () => {
        const store = createPlaybackStore();
        const stalled = attachWithMetadata(store);
        store.getState().syncPresentedFrame(flvKey, 0, 1, stalled);
        store.getState().play();
        stalled.currentTime = 10;
        stalled.seeking = false;
        store.getState().syncBrowserTime(flvKey, stalled);
        expect(store.getState().syncDecodeStall(flvKey, stalled)).toBe(true);
        store.getState().seekToPts("1239567" as Pts);

        store.getState().detach(flvKey, stalled);
        const next = createFakeVideo({ duration: 240 });
        store.getState().attach(flvSource, next);
        store.getState().syncExpectedFirstFrame(flvKey, next, 0);
        next.readyState = 1;
        store.getState().syncReady(flvKey, next);

        expect(store.getState().calibrationStatus).toBe("ready");
        expect(store.getState().hasDeferredNavigation).toBe(false);
        expect(next.currentTimeSets).toBe(1);
        expect(next.currentTime).toBe(aimed(5));

        // The seek moved the element away from the first frame, so the check is skipped.
        // (The element of the reload is the new attachment, which the check covers.)
        fireSeeked(store, flvKey, next);
        store.getState().syncPresentedFrame(flvKey, 5, 1, next);
        expect(store.getState().calibrationStatus).toBe("ready");
        expect(store.getState().presentedFrame?.inferredSourcePts).toBe("1239567");
        expect(warnSpy).not.toHaveBeenCalled();
      });
    });

    describe("repairSeek", () => {
      it("seeks 3 ms toward the middle of the frame of the target, once", () => {
        const store = createPlaybackStore();
        const video = attachWithMetadata(store);
        store.getState().seekApproximate(64.533);
        const sets = video.currentTimeSets;
        // 25 frames per second: 64.533 s lies 13 ms into its frame of 40 ms.
        store.getState().repairSeek(flvKey, video, 64.533);
        expect(video.currentTimeSets).toBe(sets + 1);
        expect(video.currentTime).toBeCloseTo(64.536, 9);
        fireSeeked(store, flvKey, video);
        expect(video.currentTimeSets).toBe(sets + 1);

        // 35 ms into its frame, the seek goes before the target.
        store.getState().seekApproximate(64.555);
        store.getState().repairSeek(flvKey, video, 64.555);
        expect(video.currentTime).toBeCloseTo(64.552, 9);
      });

      it("seeks before the target when no video follows it", () => {
        const store = createPlaybackStore();
        const video = attachWithMetadata(store);
        store.getState().seekApproximate(239.961);
        store.getState().repairSeek(flvKey, video, video.currentTime, false);
        expect(video.currentTime).toBeCloseTo(239.958, 9);
      });

      it("seeks 3 ms from the target once when WebKit moved the position itself", () => {
        const store = createPlaybackStore();
        const video = attachWithMetadata(store);
        store.getState().seekApproximate(14.358);
        // WebKit ends the seek near the next keyframe.
        video.currentTime = 16.448;
        video.seeking = true;
        const before = video.currentTimeSets;
        // While WebKit still seeks, a seek to the target can hang, so it gets no repair.
        store.getState().repairSeek(flvKey, video, 14.358);
        expect(video.currentTimeSets).toBe(before);
        video.seeking = false;
        const sets = video.currentTimeSets;
        // A seek back to the target itself can end at once with no new frame. 14.358 s lies
        // 38 ms into its frame of 40 ms, so the seek goes 3 ms before the target.
        store.getState().repairSeek(flvKey, video, 14.358);
        expect(video.currentTimeSets).toBe(sets + 1);
        expect(video.currentTime).toBeCloseTo(14.355, 9);

        // A newer seek of the store, and a playback, move the position, and stay.
        fireSeeked(store, flvKey, video);
        store.getState().seekApproximate(30);
        expect(video.currentTime).toBe(30);
        video.currentTime = 31;
        store.getState().repairSeek(flvKey, video, 14.358);
        expect(video.currentTime).toBe(31);
        const playing = createPlaybackStore();
        const element = attachWithMetadata(playing);
        playing.getState().syncPresentedFrame(flvKey, 0, 1, element);
        playing.getState().seekApproximate(14.358);
        playing.getState().play();
        element.currentTime = 15;
        element.seeking = false;
        playing.getState().repairSeek(flvKey, element, 14.358);
        expect(element.currentTime).toBe(15);

        // A play and a pause during the wait leave the position alone too.
        playing.getState().pause();
        playing.getState().repairSeek(flvKey, element, 14.358);
        expect(element.currentTime).toBe(15);
      });

      it("seeks after a frame start whose PTS lies on a whole millisecond", () => {
        const store = createPlaybackStore();
        const video = attachWithMetadata(store);
        // 25 frames per second on 1/1000 is an exact grid: the frame at 64.52 s starts there.
        store.getState().seekApproximate(64.52);
        store.getState().repairSeek(flvKey, video, 64.52);
        expect(video.currentTime).toBeCloseTo(64.523, 9);

        // At 30000/1001 the nominal start of frame 31 is 1034.37 ms, and its PTS is 1034 ms.
        // A tick more puts it inside its frame, so the seek goes after it.
        const ntsc = {
          ...flvSource,
          avgFrameRate: { n: 30000, d: 1001 },
          rFrameRate: { n: 30000, d: 1001 },
        };
        const other = createPlaybackStore();
        const element = attachWithMetadata(
          other,
          createFakeVideo({ duration: 240 }),
          ntsc,
        );
        other.getState().seekApproximate(1.034);
        other.getState().repairSeek(getSourceRevisionKey(ntsc), element, 1.034);
        expect(element.currentTime).toBeCloseTo(1.037, 9);
      });

      it("seeks after an In whose PTS lies a tick before its nominal start", () => {
        // At 30000/1001 the nominal start of frame 2 is 66.73 ms, and a muxer that truncates
        // writes 66 ms. A whole tick more puts it inside its frame.
        const ntsc = {
          ...flvSource,
          avgFrameRate: { n: 30000, d: 1001 },
          rFrameRate: { n: 30000, d: 1001 },
        };
        const store = createPlaybackStore();
        const video = attachWithMetadata(
          store,
          createFakeVideo({ duration: 240 }),
          ntsc,
        );
        store.getState().seekApproximate(0.066);
        store.getState().repairSeek(getSourceRevisionKey(ntsc), video, 0.066);
        expect(video.currentTime).toBeCloseTo(0.069, 9);
      });

      it("forgets the target when a play starts outside the store", () => {
        const store = createPlaybackStore();
        const video = attachWithMetadata(store);
        store.getState().seekApproximate(14.358);
        video.seeking = false;
        video.paused = false;
        store.getState().syncPlay(flvKey, video);
        video.paused = true;
        store.getState().syncPause(flvKey, video);
        video.currentTime = 15;
        store.getState().repairSeek(flvKey, video, 14.358);
        expect(video.currentTime).toBe(15);
      });

      it("repairs a click made during a playback, which paused it", () => {
        const store = createPlaybackStore();
        const video = attachWithMetadata(store);
        store.getState().syncPresentedFrame(flvKey, 0, 1, video);
        store.getState().play();
        store.getState().seekApproximate(14.358);
        expect(video.paused).toBe(true);
        // WebKit ends the seek near the next keyframe.
        video.currentTime = 16.448;
        video.seeking = false;
        store.getState().repairSeek(flvKey, video, 14.358);
        expect(video.currentTime).toBeCloseTo(14.355, 9);
      });

      it("starts a queued click behind a seek that kept the playback running", () => {
        const store = createPlaybackStore();
        const video = attachWithMetadata(store);
        store.getState().syncPresentedFrame(flvKey, 0, 1, video);
        store.getState().play();
        store.getState().seekApproximate(14.358, { keepPlaying: true });
        // A click during the wait pauses and waits in the queue.
        store.getState().seekApproximate(16);
        video.currentTime = 16.448;
        store.getState().repairSeek(flvKey, video, 14.358);
        expect(video.currentTime).toBeCloseTo(16, 9);
      });

      it("starts a queued click behind a seek that WebKit moved and still runs", () => {
        const store = createPlaybackStore();
        const video = attachWithMetadata(store);
        store.getState().syncPresentedFrame(flvKey, 0, 1, video);
        store.getState().seekApproximate(14.358);
        store.getState().seekApproximate(16);
        video.currentTime = 16.448;
        expect(video.seeking).toBe(true);
        store.getState().repairSeek(flvKey, video, 14.358);
        expect(video.currentTime).toBeCloseTo(16, 9);
      });

      it("starts a seek that waits in the queue behind a seek that WebKit did not end", () => {
        const store = createPlaybackStore();
        const video = attachWithMetadata(store);
        store.getState().syncPresentedFrame(flvKey, 0, 1, video);
        store.getState().seekApproximate(64.533);
        // A click during the wait lies within the window of the seek, so it waits in the queue.
        store.getState().seekApproximate(66);
        expect(video.currentTime).toBeCloseTo(64.533, 9);
        store.getState().repairSeek(flvKey, video, 64.533);
        expect(video.currentTime).toBeCloseTo(66, 9);
      });

      it("reads the position where the repair left the element as the target", () => {
        const store = createPlaybackStore();
        const video = attachWithMetadata(store);
        store.getState().syncPresentedFrame(flvKey, 0, 1, video);
        store.getState().seekApproximate(64.52);
        // The frame of the target arrives while the element still seeks, so it keeps the target.
        store.getState().syncPresentedFrame(flvKey, 64.52, 2, video);
        expect(store.getState().seekTargetSeconds).not.toBeNull();
        store.getState().repairSeek(flvKey, video, 64.52);
        expect(video.currentTime).toBeCloseTo(64.523, 9);
        // The seeked of the repair finds the frame of the target at the target.
        fireSeeked(store, flvKey, video);
        expect(store.getState().seekTargetSeconds).toBeNull();
      });

      it("reads the landing of the repair after a move as the target", () => {
        const store = createPlaybackStore();
        const video = attachWithMetadata(store);
        store.getState().syncPresentedFrame(flvKey, 0, 1, video);
        store.getState().seekApproximate(14.358);
        // WebKit ends the seek near the next keyframe and shows that frame.
        video.currentTime = 16.448;
        fireSeeked(store, flvKey, video);
        store.getState().repairSeek(flvKey, video, 14.358);
        expect(video.currentTime).toBeCloseTo(14.355, 9);
        // The clock shows the target, not the landing.
        store.getState().syncBrowserTime(flvKey, video);
        expect(store.getState().approximateBrowserTimeSeconds).toBeCloseTo(14.358, 9);
        // The frame of the target arrives while the element still seeks, and the seeked of the
        // repair finds the frame of the target at the target.
        store.getState().syncPresentedFrame(flvKey, 14.32, 2, video);
        fireSeeked(store, flvKey, video);
        expect(store.getState().seekTargetSeconds).toBeNull();
        expect(store.getState().presentedFrame?.mediaTime).toBeCloseTo(14.32, 9);
      });

      it("seeks to the target itself after a move when the frame is too short", () => {
        const fast = {
          ...flvSource,
          avgFrameRate: { n: 200, d: 1 },
          rFrameRate: { n: 200, d: 1 },
        };
        const store = createPlaybackStore();
        const video = attachWithMetadata(
          store,
          createFakeVideo({ duration: 240 }),
          fast,
        );
        store.getState().seekApproximate(14.358);
        video.currentTime = 16.448;
        video.seeking = false;
        store.getState().repairSeek(getSourceRevisionKey(fast), video, 14.358);
        expect(video.currentTime).toBeCloseTo(14.358, 9);
      });

      describe("with the real frame starts of the controller", () => {
        /** The place where the repair of a seek to `target` lands. */
        function repaired(target: number, starts: number[], moved = false): number {
          const store = createPlaybackStore();
          const video = attachWithMetadata(store);
          store.getState().syncFrameTable(flvKey, video, { frameStarts: () => starts });
          store.getState().seekApproximate(target);
          if (moved) {
            video.currentTime = target + 2;
            video.seeking = false;
          }
          store.getState().repairSeek(flvKey, video, target);
          return video.currentTime;
        }

        it("goes to the other side when the nominal side leaves the frame", () => {
          // The nominal frame holds 64.52 to 64.56 s. A gap moved the real frames off that grid.
          expect(repaired(64.555, [64.515, 64.555, 64.595])).toBeCloseTo(64.558, 9);
          expect(repaired(64.533, [64.495, 64.535, 64.575])).toBeCloseTo(64.53, 9);
        });

        it("does so too when WebKit moved the position itself", () => {
          expect(repaired(14.358, [14.318, 14.358, 14.398], true)).toBeCloseTo(
            14.361,
            9,
          );
        });

        it("keeps the nominal side where the starts do not show that it leaves the frame", () => {
          expect(repaired(64.555, [64.54, 64.58])).toBeCloseTo(64.552, 9);
          expect(repaired(64.555, [])).toBeCloseTo(64.552, 9);
          // The starts end in front of the target.
          expect(repaired(64.555, [10, 10.04])).toBeCloseTo(64.552, 9);
        });

        it("keeps the nominal side when neither side is safe", () => {
          expect(repaired(64.555, [64.553, 64.555, 64.557])).toBeCloseTo(64.552, 9);
        });

        it("keeps the nominal side when its data is not in the buffered ranges yet", () => {
          const store = createPlaybackStore();
          const video = attachWithMetadata(
            store,
            Object.assign(createFakeVideo({ duration: 240 }), {
              buffered: { length: 1, start: () => 60, end: () => 64.534 },
            }),
          );
          store.getState().syncFrameTable(flvKey, video, { frameStarts: () => [64.5] });
          store.getState().seekApproximate(64.533);
          store.getState().repairSeek(flvKey, video, 64.533);
          expect(video.currentTime).toBeCloseTo(64.536, 9);
        });

        it("repairs a frame too short for the nominal grid where the starts show room", () => {
          const fast = {
            ...flvSource,
            avgFrameRate: { n: 100, d: 1 },
            rFrameRate: { n: 100, d: 1 },
          };
          const key = getSourceRevisionKey(fast);
          const store = createPlaybackStore();
          const video = attachWithMetadata(
            store,
            createFakeVideo({ duration: 240 }),
            fast,
          );
          store.getState().seekApproximate(10.005);
          const sets = video.currentTimeSets;
          store.getState().repairSeek(key, video, 10.005);
          expect(video.currentTimeSets).toBe(sets);
          store
            .getState()
            .syncFrameTable(key, video, { frameStarts: () => [10, 10.01, 10.02] });
          store.getState().repairSeek(key, video, 10.005);
          expect(video.currentTime).toBeCloseTo(10.008, 9);
        });
      });

      it("repairs a scrub sample with one fastSeek", () => {
        const store = createPlaybackStore();
        const video = attachWithMetadata(
          store,
          createFakeVideo({ duration: 240, fastSeek: true, fastSeekMovesTime: true }),
        );
        store.getState().seekApproximate(64.533, { scrub: true });
        expect(video.fastSeek).toHaveBeenCalledTimes(1);
        const sets = video.currentTimeSets;
        store.getState().repairSeek(flvKey, video, video.currentTime);
        expect(video.fastSeek).toHaveBeenCalledTimes(2);
        expect(video.fastSeek?.mock.calls[1]?.[0]).toBeCloseTo(64.536, 9);
        expect(video.currentTimeSets).toBe(sets);
      });

      it("leaves an element that a newer seek moved, another element, and a stall", () => {
        const store = createPlaybackStore();
        const video = attachWithMetadata(store);
        video.currentTime = 10;
        const sets = video.currentTimeSets;
        store.getState().repairSeek(flvKey, video, 64.533);
        expect(video.currentTimeSets).toBe(sets);

        const stranger = createFakeVideo({ duration: 240, initialCurrentTime: 64.533 });
        store.getState().repairSeek(flvKey, stranger, 64.533);
        expect(stranger.currentTimeSets).toBe(0);
        store.getState().repairSeek("other", video, 10);
        expect(video.currentTimeSets).toBe(sets);

        store.getState().syncPresentedFrame(flvKey, 0, 1, video);
        expect(store.getState().syncDecodeStall(flvKey, video)).toBe(true);
        store.getState().repairSeek(flvKey, video, 10);
        expect(video.currentTimeSets).toBe(sets);
      });

      it("does nothing before the metadata", () => {
        const store = createPlaybackStore();
        const video = createFakeVideo({ duration: 240 });
        store.getState().attach(flvSource, video);
        store.getState().repairSeek(flvKey, video, 0);
        expect(video.currentTimeSets).toBe(0);
      });
    });

    describe("holdSeeks (ADR 046, measurement 31)", () => {
      /** An element that shows the frame of 64.52 s after a seek that ended. */
      function idleAtFrame(store: PlaybackStore): ReturnType<typeof createFakeVideo> {
        const video = attachWithMetadata(store);
        store.getState().syncPresentedFrame(flvKey, 0, 1, video);
        store.getState().seekApproximate(64.52);
        fireSeeked(store, flvKey, video);
        store.getState().syncPresentedFrame(flvKey, 64.52, 2, video);
        return video;
      }

      it("queues the steps during the hold and starts the last target at the release", () => {
        const store = createPlaybackStore();
        const video = idleAtFrame(store);
        store.getState().holdSeeks(flvKey, video);
        const sets = video.currentTimeSets;
        expect(store.getState().seekNominal(-1)).toBe("stepped");
        expect(store.getState().seekNominal(-1)).toBe("stepped");
        expect(video.currentTimeSets).toBe(sets);
        expect(store.getState().presentedFrame).toBeNull();
        // 25 frames per second: two frames back from the frame of 64.52 s, at its middle.
        expect(store.getState().seekTargetSeconds).toBeCloseTo(64.44, 9);
        store.getState().releaseSeekHold(flvKey, video);
        expect(video.currentTimeSets).toBe(sets + 1);
        expect(video.currentTime).toBeCloseTo(64.46, 9);
        // The hold is over: the next request after that seek ended starts at once.
        fireSeeked(store, flvKey, video);
        store.getState().seekApproximate(70);
        expect(video.currentTime).toBe(70);
      });

      it("holds nothing while a seek runs, and nothing on another element", () => {
        const store = createPlaybackStore();
        const video = idleAtFrame(store);
        store.getState().seekApproximate(66);
        expect(video.seeking).toBe(true);
        store.getState().holdSeeks(flvKey, video);
        fireSeeked(store, flvKey, video);
        store.getState().seekApproximate(67);
        expect(video.currentTime).toBe(67);

        fireSeeked(store, flvKey, video);
        const stranger = createFakeVideo({ duration: 240 });
        store.getState().holdSeeks(flvKey, stranger);
        store.getState().holdSeeks("other", video);
        store.getState().seekApproximate(68);
        expect(video.currentTime).toBe(68);
      });

      it("starts nothing at a release with no request, or while a seek runs", () => {
        const store = createPlaybackStore();
        const video = idleAtFrame(store);
        store.getState().holdSeeks(flvKey, video);
        const sets = video.currentTimeSets;
        store.getState().releaseSeekHold(flvKey, video);
        expect(video.currentTimeSets).toBe(sets);

        // A play during the hold flushes the request at once, and the release leaves the queue
        // to the seeked of that seek.
        store.getState().holdSeeks(flvKey, video);
        store.getState().seekApproximate(66);
        store.getState().play();
        expect(video.currentTime).toBe(66);
        store.getState().seekApproximate(67, { keepPlaying: true });
        store.getState().releaseSeekHold(flvKey, video);
        expect(video.currentTime).toBe(66);
        fireSeeked(store, flvKey, video);
        expect(video.currentTime).toBe(67);
      });

      it("lets the element play on while a request that keeps the playback waits", () => {
        const store = createPlaybackStore();
        const video = idleAtFrame(store);
        store.getState().play();
        expect(video.paused).toBe(false);
        // The seeked of a seek that kept the playback running opens a hold.
        store.getState().holdSeeks(flvKey, video);
        const sets = video.currentTimeSets;
        store.getState().seekApproximate(70, { keepPlaying: true });
        expect(video.currentTimeSets).toBe(sets);
        expect(video.paused).toBe(false);
        expect(store.getState().isPlaying).toBe(true);
        store.getState().releaseSeekHold(flvKey, video);
        expect(video.currentTime).toBe(70);
        expect(video.paused).toBe(false);
      });

      it("lets the seek over a gap go at once during the hold", () => {
        const store = createPlaybackStore();
        const video = idleAtFrame(store);
        store.getState().holdSeeks(flvKey, video);
        store.getState().seekApproximate(70, { keepPlaying: true, overGap: true });
        expect(video.currentTime).toBe(70);
      });

      it("drops the hold when the element detaches", () => {
        const store = createPlaybackStore();
        const video = idleAtFrame(store);
        store.getState().holdSeeks(flvKey, video);
        store.getState().detach(flvKey, video);
        const next = idleAtFrame(store);
        store.getState().seekApproximate(66);
        expect(next.currentTime).toBe(66);
        store.getState().releaseSeekHold(flvKey, video);
        expect(next.currentTime).toBe(66);
      });
    });

    describe("repairStalledSeek (ADR 046, measurement 30)", () => {
      /** An element whose data is buffered over the whole file. */
      function bufferedElement(): ReturnType<typeof createFakeVideo> {
        return Object.assign(createFakeVideo({ duration: 240 }), {
          buffered: { length: 1, start: () => 0, end: () => 240 },
        });
      }

      it("starts a click that waits behind a step back that WebKit did not end", () => {
        const store = createPlaybackStore();
        const video = attachWithMetadata(store, bufferedElement());
        store.getState().syncPresentedFrame(flvKey, 0, 1, video);
        store.getState().seekApproximate(64.52);
        fireSeeked(store, flvKey, video);
        store.getState().syncPresentedFrame(flvKey, 64.52, 2, video);
        expect(store.getState().presentedFrame).not.toBeNull();

        // The step back seeks into buffered data, and WebKit never ends that seek: no seeked
        // event and no frame callback follow. The edit actions wait for a frame.
        expect(store.getState().seekNominal(-1)).toBe("stepped");
        const stepTarget = video.currentTime;
        expect(video.seeking).toBe(true);
        expect(store.getState().presentedFrame).toBeNull();

        // A click on the ruler 1.5 s later waits in the queue behind that seek, because the
        // position of the element is buffered.
        store.getState().seekApproximate(66);
        expect(video.currentTime).toBe(stepTarget);
        expect(store.getState().seekTargetSeconds).toBe(66);

        // A second later the preview finds the element still seeking at the step target.
        store.getState().repairStalledSeek(flvKey, video, stepTarget);
        expect(video.currentTime).toBe(66);
        fireSeeked(store, flvKey, video);
        store.getState().syncPresentedFrame(flvKey, 66, 3, video);
        expect(store.getState().presentedFrame?.mediaTime).toBe(66);
        expect(store.getState().seekTargetSeconds).toBeNull();
      });

      it("repairs the last seek of the store once, 3 ms from its target", () => {
        const store = createPlaybackStore();
        const video = attachWithMetadata(store);
        store.getState().syncPresentedFrame(flvKey, 0, 1, video);
        store.getState().seekApproximate(64.533);
        const sets = video.currentTimeSets;

        // 64.533 s lies 13 ms into its frame of 40 ms, so the repair goes after it.
        store.getState().repairStalledSeek(flvKey, video, 64.533);
        expect(video.currentTimeSets).toBe(sets + 1);
        expect(video.currentTime).toBeCloseTo(64.536, 9);

        // WebKit does not end the repair either. Its own watch, and the watch of the seek before
        // it, change nothing.
        store.getState().repairStalledSeek(flvKey, video, video.currentTime);
        store.getState().repairStalledSeek(flvKey, video, 64.533);
        expect(video.currentTimeSets).toBe(sets + 1);

        // A click made later waits in the queue, and the next watch of the repair starts it.
        store.getState().seekApproximate(66);
        expect(video.currentTimeSets).toBe(sets + 1);
        store.getState().repairStalledSeek(flvKey, video, 64.536);
        expect(video.currentTime).toBe(66);

        // That click is a new seek of the store, so it can get its own repair.
        store.getState().repairStalledSeek(flvKey, video, 66);
        expect(video.currentTime).toBeCloseTo(66.003, 9);
      });

      it("turns a request that waits for the hung target into the repair", () => {
        const store = createPlaybackStore();
        const video = attachWithMetadata(
          store,
          createFakeVideo({ duration: 240, fastSeek: true, fastSeekMovesTime: true }),
        );
        store.getState().syncPresentedFrame(flvKey, 0, 1, video);
        // The last scrub sample of a drag, and the exact seek at its release to the same time,
        // which waits in the queue behind it.
        store.getState().seekApproximate(64.533, { scrub: true });
        expect(video.fastSeek).toHaveBeenCalledTimes(1);
        store.getState().seekApproximate(64.533);
        const sets = video.currentTimeSets;

        // WebKit does not end the scrub seek. A seek to the same time can hang too, so the
        // request becomes one exact seek 3 ms from the target.
        store.getState().repairStalledSeek(flvKey, video, 64.533);
        expect(video.fastSeek).toHaveBeenCalledTimes(1);
        expect(video.currentTimeSets).toBe(sets + 1);
        expect(video.currentTime).toBeCloseTo(64.536, 9);

        // The repair reads its landing as the target, and its own watch changes nothing.
        store.getState().repairStalledSeek(flvKey, video, video.currentTime);
        expect(video.currentTimeSets).toBe(sets + 1);
        store.getState().syncPresentedFrame(flvKey, 64.52, 2, video);
        fireSeeked(store, flvKey, video);
        expect(store.getState().seekTargetSeconds).toBeNull();
        expect(store.getState().presentedFrame?.mediaTime).toBe(64.52);
      });

      it("keeps the repair out of a hole in the buffered data", () => {
        const store = createPlaybackStore();
        // The windows skipped 60 s to 60.26 s, and the page sought over the hole to 60.26 s.
        const video = attachWithMetadata(
          store,
          Object.assign(createFakeVideo({ duration: 240 }), {
            buffered: {
              length: 2,
              start: (index: number) => (index === 0 ? 0 : 60.26),
              end: (index: number) => (index === 0 ? 60 : 120),
            },
          }),
        );
        store.getState().syncPresentedFrame(flvKey, 0, 1, video);
        store.getState().seekApproximate(60.26);
        // 60.26 s lies 21 ms into its frame of 40 ms, counted a tick later, so the grid prefers
        // the side before it, which lies in the hole. The repair goes after it.
        store.getState().repairStalledSeek(flvKey, video, 60.26);
        expect(video.currentTime).toBeCloseTo(60.263, 9);
      });

      it("repairs at a later ask when an append made a safe place", () => {
        const store = createPlaybackStore();
        let end = 64.522;
        const video = attachWithMetadata(
          store,
          Object.assign(createFakeVideo({ duration: 240 }), {
            buffered: { length: 1, start: () => 0, end: () => end },
          }),
        );
        store.getState().syncPresentedFrame(flvKey, 0, 1, video);
        store
          .getState()
          .syncFrameTable(flvKey, video, { frameStarts: () => [64.48, 64.52, 64.56] });
        store.getState().seekApproximate(64.521);
        const sets = video.currentTimeSets;
        // 3 ms after the target is not buffered yet, and 3 ms before it is the frame before.
        store.getState().repairStalledSeek(flvKey, video, 64.521);
        expect(video.currentTimeSets).toBe(sets);
        // The next window arrives, and the next ask repairs the seek.
        end = 120;
        store.getState().repairStalledSeek(flvKey, video, 64.521);
        expect(video.currentTimeSets).toBe(sets + 1);
        expect(video.currentTime).toBeCloseTo(64.524, 9);
      });

      it("reads a target on another clock than its frame start as that frame", () => {
        const store = createPlaybackStore();
        const video = attachWithMetadata(store);
        store.getState().syncPresentedFrame(flvKey, 0, 1, video);
        store.getState().syncFrameTable(flvKey, video, {
          frameStarts: () => [64.12, 64.16000000000008, 64.2],
        });
        store.getState().seekApproximate(64.16);
        store.getState().repairStalledSeek(flvKey, video, 64.16);
        expect(video.currentTime).toBeCloseTo(64.163, 9);
      });

      it("keeps a target one tick before a frame start in the frame before it", () => {
        const store = createPlaybackStore();
        const video = attachWithMetadata(store);
        store.getState().syncPresentedFrame(flvKey, 0, 1, video);
        // The seek back to the last frame before an exclusive Out at 10.05 s, one 90 kHz tick
        // before it.
        store
          .getState()
          .syncFrameTable(flvKey, video, { frameStarts: () => [10, 10.05, 10.1] });
        store.getState().seekApproximate(10.049989);
        store.getState().repairStalledSeek(flvKey, video, 10.049989);
        expect(video.currentTime).toBeCloseTo(10.046989, 9);
      });

      it("repairs a frame too short for the nominal rule where the real frames show room", () => {
        const fast = {
          ...flvSource,
          avgFrameRate: { n: 100, d: 1 },
          rFrameRate: { n: 100, d: 1 },
        };
        const key = getSourceRevisionKey(fast);
        const store = createPlaybackStore();
        const video = attachWithMetadata(
          store,
          createFakeVideo({ duration: 240 }),
          fast,
        );
        store.getState().syncPresentedFrame(key, 0, 1, video);
        store.getState().seekApproximate(10.005);
        const sets = video.currentTimeSets;
        // Without the real frames, a frame of 10 ms gets no repair.
        store.getState().repairStalledSeek(key, video, 10.005);
        expect(video.currentTimeSets).toBe(sets);
        // The real frames show both ends of the frame of the target.
        store
          .getState()
          .syncFrameTable(key, video, { frameStarts: () => [10, 10.01, 10.02] });
        store.getState().repairStalledSeek(key, video, 10.005);
        expect(video.currentTime).toBeCloseTo(10.008, 9);
      });

      it("asks for the burst of a scrub sample that becomes the repair", () => {
        const cue = { request: vi.fn(), stop: vi.fn() };
        try {
          setScrubCue(cue);
          const store = createPlaybackStore();
          const video = attachWithMetadata(
            store,
            createFakeVideo({ duration: 240, fastSeek: true, fastSeekMovesTime: true }),
          );
          store.getState().syncPresentedFrame(flvKey, 0, 1, video);
          store.getState().seekApproximate(64.533);
          // A drag from the left reaches 0.5 ms after the hung target while the step seek runs.
          store.getState().seekApproximate(60, { scrub: true });
          store.getState().seekApproximate(64.5335, { scrub: true });
          cue.request.mockClear();
          store.getState().repairStalledSeek(flvKey, video, 64.533);
          expect(cue.request).toHaveBeenCalledTimes(1);
          expect(cue.request.mock.calls[0]?.[0]).toBe(64.5335);
        } finally {
          setScrubCue(null);
        }
      });

      it("repairs a request within 1 ms of the hung target in the frame of the request", () => {
        const store = createPlaybackStore();
        const video = attachWithMetadata(store);
        store.getState().syncPresentedFrame(flvKey, 0, 1, video);
        store
          .getState()
          .syncFrameTable(flvKey, video, { frameStarts: () => [64.48, 64.52, 64.56] });
        // A click at 64.5195 s hangs, and Go to In asks for the frame that starts at 64.52 s.
        store.getState().seekApproximate(64.5195);
        store.getState().seekApproximate(64.52);
        store.getState().repairStalledSeek(flvKey, video, 64.5195);
        expect(video.currentTime).toBeCloseTo(64.523, 9);
      });

      it("keeps the repair in the real frame of the target", () => {
        const store = createPlaybackStore();
        const video = attachWithMetadata(store);
        store.getState().syncPresentedFrame(flvKey, 0, 1, video);
        // A live recording whose frame after the target starts 2 ms after it.
        store
          .getState()
          .syncFrameTable(flvKey, video, { frameStarts: () => [64.5, 64.537, 64.58] });
        store.getState().seekApproximate(64.535);
        // The grid prefers the side after the target, which lies in the next real frame.
        store.getState().repairStalledSeek(flvKey, video, 64.535);
        expect(video.currentTime).toBeCloseTo(64.532, 9);
      });

      it("starts a request for the hung target as it is when no side is safe", () => {
        const store = createPlaybackStore();
        const video = attachWithMetadata(store);
        store.getState().syncPresentedFrame(flvKey, 0, 1, video);
        // A real frame of 4 ms holds no place 3 ms from its target.
        store
          .getState()
          .syncFrameTable(flvKey, video, { frameStarts: () => [64.533, 64.537] });
        store.getState().seekApproximate(64.535);
        const sets = video.currentTimeSets;
        // With no request in the queue, the seek gets no repair.
        store.getState().repairStalledSeek(flvKey, video, 64.535);
        expect(video.currentTimeSets).toBe(sets);
        // A request for the same target is not lost.
        store.getState().seekApproximate(64.535);
        store.getState().repairStalledSeek(flvKey, video, 64.535);
        expect(video.currentTimeSets).toBe(sets + 1);
        expect(video.currentTime).toBe(64.535);
      });

      it("repairs no seek that the browser makes after the seek of the store ended", () => {
        const store = createPlaybackStore();
        const video = attachWithMetadata(store);
        store.getState().syncPresentedFrame(flvKey, 0, 1, video);
        store.getState().seekApproximate(0.02);
        fireSeeked(store, flvKey, video);
        // A play at the end of the media seeks to the start in WebKit, to the same time.
        video.currentTime = 0.02;
        const sets = video.currentTimeSets;
        store.getState().repairStalledSeek(flvKey, video, 0.02);
        expect(video.currentTimeSets).toBe(sets);
      });

      it("repairs no seek that ended, moved on, or that the store did not send", () => {
        const store = createPlaybackStore();
        const video = attachWithMetadata(store);
        store.getState().syncPresentedFrame(flvKey, 0, 1, video);
        store.getState().seekApproximate(64.533);
        fireSeeked(store, flvKey, video);
        const sets = video.currentTimeSets;

        // The seek ended.
        store.getState().repairStalledSeek(flvKey, video, 64.533);
        expect(video.currentTimeSets).toBe(sets);

        // A seek from outside the store, such as the media controls of the system.
        video.currentTime = 30;
        expect(video.seeking).toBe(true);
        store.getState().repairStalledSeek(flvKey, video, 30);
        expect(video.currentTimeSets).toBe(sets + 1);
        fireSeeked(store, flvKey, video);

        // A newer seek runs at another target. A click that waits behind it stays in the queue.
        store.getState().seekApproximate(70);
        store.getState().seekApproximate(71);
        const queued = video.currentTimeSets;
        store.getState().repairStalledSeek(flvKey, video, 64.533);
        expect(video.currentTimeSets).toBe(queued);
        expect(video.currentTime).toBe(70);

        // Another element, another source, and a stalled element get nothing.
        const stranger = createFakeVideo({ duration: 240, initialCurrentTime: 70 });
        stranger.seeking = true;
        store.getState().repairStalledSeek(flvKey, stranger, 70);
        expect(stranger.currentTimeSets).toBe(0);
        store.getState().repairStalledSeek("other", video, 70);
        expect(video.currentTimeSets).toBe(queued);
        expect(store.getState().syncDecodeStall(flvKey, video)).toBe(true);
        store.getState().repairStalledSeek(flvKey, video, 70);
        expect(video.currentTimeSets).toBe(queued);
      });
    });

    it("drops the request of a reload in the anchor frame, where the element stands", () => {
      const store = createPlaybackStore();
      const stalled = attachWithMetadata(store);
      store.getState().syncPresentedFrame(flvKey, 0, 1, stalled);
      store.getState().play();
      stalled.currentTime = 10;
      stalled.seeking = false;
      store.getState().syncBrowserTime(flvKey, stalled);
      expect(store.getState().syncDecodeStall(flvKey, stalled)).toBe(true);
      // A click inside the first frame.
      store.getState().seekToPts("1234587" as Pts);

      store.getState().detach(flvKey, stalled);
      const next = createFakeVideo({ duration: 240 });
      store.getState().attach(flvSource, next);
      next.readyState = 1;
      store.getState().syncReady(flvKey, next);
      expect(store.getState().calibrationStatus).toBe("ready");
      expect(next.currentTimeSets).toBe(0);
      expect(store.getState().seekTargetSeconds).toBeNull();
    });

    describe("the self-check of the first frame", () => {
      it("passes when the first frame shows at the expected media time", () => {
        const store = createPlaybackStore();
        const video = createFakeVideo({ duration: 240 });
        store.getState().attach(flvSource, video);
        // The page reads the first moof before it appends the window, which is before the
        // metadata loads.
        store.getState().syncExpectedFirstFrame(flvKey, video, 0.08);
        video.readyState = 1;
        store.getState().syncReady(flvKey, video);

        store.getState().syncPresentedFrame(flvKey, 0.08, 1, video);
        expect(store.getState().calibrationStatus).toBe("ready");
        expect(store.getState().presentedFrame?.inferredSourcePts).toBe("1234647");
        expect(warnSpy).not.toHaveBeenCalled();
      });

      it("passes within half a frame interval", () => {
        const store = createPlaybackStore();
        const video = attachWithMetadata(store);
        store.getState().syncExpectedFirstFrame(flvKey, video, 0.08);

        store.getState().syncPresentedFrame(flvKey, 0.099, 1, video);
        expect(store.getState().calibrationStatus).toBe("ready");
      });

      it("makes the calibration unavailable for the attachment when the first frame shows elsewhere", () => {
        const store = createPlaybackStore();
        const video = attachWithMetadata(store);
        store.getState().syncExpectedFirstFrame(flvKey, video, 0.08);

        store.getState().syncPresentedFrame(flvKey, 0.12, 1, video);
        expect(store.getState().calibrationStatus).toBe("unavailable");
        expect(store.getState().presentedFrame).toBeNull();
        expect(warnSpy).toHaveBeenCalledTimes(1);
        const message = String(warnSpy.mock.calls[0]?.[0]);
        expect(message).toContain("0.12");
        expect(message).toContain("0.08");

        // The next attachment of the same file, such as a reload, calibrates and checks again.
        store.getState().detach(flvKey, video);
        const next = attachWithMetadata(store);
        expect(store.getState().calibrationStatus).toBe("ready");
        store.getState().syncExpectedFirstFrame(flvKey, next, 0.08);
        store.getState().syncPresentedFrame(flvKey, 0.08, 1, next);
        expect(store.getState().calibrationStatus).toBe("ready");
      });

      it("keeps a pending display target on the timeline axis when the check fails", () => {
        const store = createPlaybackStore();
        const video = attachWithMetadata(store);
        store.getState().syncExpectedFirstFrame(flvKey, video, 0.08);
        store.getState().seekApproximate(0.08);
        expect(store.getState().seekTargetSeconds).toBe(0.08);

        // A frame that arrives while the seek still runs.
        store.getState().syncPresentedFrame(flvKey, 0.2, 1, video);
        expect(store.getState().calibrationStatus).toBe("unavailable");
        expect(store.getState().seekTargetSeconds).toBe(0.08);
      });

      it("takes 20 ms as half a frame when the source reports no nominal rate", () => {
        const noRate: PlaybackSource = {
          ...flvSource,
          avgFrameRate: null,
          rFrameRate: null,
        };
        const noRateKey = getSourceRevisionKey(noRate);
        for (const [mediaTime, status] of [
          [0.099, "ready"],
          [0.101, "unavailable"],
        ] as const) {
          const store = createPlaybackStore();
          const video = attachWithMetadata(
            store,
            createFakeVideo({ duration: 240 }),
            noRate,
          );
          store.getState().syncExpectedFirstFrame(noRateKey, video, 0.08);
          store.getState().syncPresentedFrame(noRateKey, mediaTime, 1, video);
          expect(store.getState().calibrationStatus).toBe(status);
        }
      });

      it("checks the first frame callback only", () => {
        const store = createPlaybackStore();
        const video = attachWithMetadata(store);
        store.getState().syncExpectedFirstFrame(flvKey, video, 0.08);
        store.getState().syncPresentedFrame(flvKey, 0.08, 1, video);

        store.getState().syncPresentedFrame(flvKey, 5, 2, video);
        expect(store.getState().calibrationStatus).toBe("ready");
        expect(store.getState().presentedFrame?.inferredSourcePts).toBe("1239567");
      });

      it("is skipped after a seek to another position before the first frame", () => {
        const store = createPlaybackStore();
        const video = attachWithMetadata(store);
        store.getState().syncExpectedFirstFrame(flvKey, video, 0.08);

        store.getState().seekApproximate(5);
        expect(video.currentTime).toBe(5);
        fireSeeked(store, flvKey, video);
        store.getState().syncPresentedFrame(flvKey, 5, 1, video);
        expect(store.getState().calibrationStatus).toBe("ready");
        expect(store.getState().presentedFrame?.inferredSourcePts).toBe("1239567");
        expect(warnSpy).not.toHaveBeenCalled();
      });

      it("is skipped after a play before the first frame", () => {
        const store = createPlaybackStore();
        const video = attachWithMetadata(store);
        store.getState().syncExpectedFirstFrame(flvKey, video, 0.08);

        // A playing element can report a later frame at its first callback.
        store.getState().play();
        store.getState().syncPresentedFrame(flvKey, 0.2, 1, video);
        expect(store.getState().calibrationStatus).toBe("ready");
        expect(store.getState().presentedFrame?.inferredSourcePts).toBe("1234767");
        expect(warnSpy).not.toHaveBeenCalled();
      });

      it("is skipped after a play that the store did not start", () => {
        const store = createPlaybackStore();
        const video = attachWithMetadata(store);
        store.getState().syncExpectedFirstFrame(flvKey, video, 0.08);

        // A media key plays the element.
        store.getState().syncPlay(flvKey, video);
        store.getState().syncPresentedFrame(flvKey, 0.2, 1, video);
        expect(store.getState().calibrationStatus).toBe("ready");
        expect(warnSpy).not.toHaveBeenCalled();
      });

      it("is skipped when a queued seek leaves the expected first frame", () => {
        const store = createPlaybackStore();
        const video = attachWithMetadata(store);
        store.getState().syncExpectedFirstFrame(flvKey, video, 0.08);
        store.getState().seekApproximate(0.08);
        store.getState().seekApproximate(5);
        expect(video.currentTime).toBe(0.08);

        // The seeked event issues the queued seek.
        fireSeeked(store, flvKey, video);
        expect(video.currentTime).toBe(5);
        fireSeeked(store, flvKey, video);
        store.getState().syncPresentedFrame(flvKey, 5, 1, video);
        expect(store.getState().calibrationStatus).toBe("ready");
        expect(warnSpy).not.toHaveBeenCalled();
      });

      it("still runs after a seek into the middle of the expected first frame", () => {
        const store = createPlaybackStore();
        const video = attachWithMetadata(store);
        store.getState().syncExpectedFirstFrame(flvKey, video, 0.08);

        // The frame covers 0.08 to 0.12, so 0.1 is in its middle, where a frame step aims.
        store.getState().seekApproximate(0.1);
        fireSeeked(store, flvKey, video);
        store.getState().syncPresentedFrame(flvKey, 0.2, 1, video);
        expect(store.getState().calibrationStatus).toBe("unavailable");
      });

      it.each([0.12, 0.119, 0.115, 0.069])(
        "is skipped after a seek to %s, which can show another frame",
        (target) => {
          const store = createPlaybackStore();
          const video = attachWithMetadata(store);
          store.getState().syncExpectedFirstFrame(flvKey, video, 0.08);

          store.getState().seekApproximate(target);
          fireSeeked(store, flvKey, video);
          store.getState().syncPresentedFrame(flvKey, 0.12, 1, video);
          expect(store.getState().calibrationStatus).toBe("ready");
          expect(warnSpy).not.toHaveBeenCalled();
        },
      );

      it("still runs after a seek to the expected first frame, as over a start gap", () => {
        const store = createPlaybackStore();
        const video = attachWithMetadata(store);
        store.getState().syncExpectedFirstFrame(flvKey, video, 0.08);

        store.getState().seekApproximate(0.08);
        expect(video.currentTime).toBe(0.08);
        fireSeeked(store, flvKey, video);
        store.getState().syncPresentedFrame(flvKey, 0.2, 1, video);
        expect(store.getState().calibrationStatus).toBe("unavailable");
        expect(warnSpy).toHaveBeenCalledTimes(1);
      });

      it("is skipped after a scrub seek, which lands on a keyframe", () => {
        const store = createPlaybackStore();
        const video = attachWithMetadata(
          store,
          createFakeVideo({ duration: 240, fastSeek: true }),
        );
        store.getState().syncExpectedFirstFrame(flvKey, video, 0.08);

        store.getState().seekApproximate(0.08, { scrub: true });
        expect(video.fastSeek).toHaveBeenCalledWith(0.08);
        fireSeeked(store, flvKey, video);
        store.getState().syncPresentedFrame(flvKey, 0, 1, video);
        expect(store.getState().calibrationStatus).toBe("ready");
        expect(warnSpy).not.toHaveBeenCalled();
      });

      it("is skipped when the page gave no expected first frame", () => {
        const store = createPlaybackStore();
        const video = attachWithMetadata(store);

        store.getState().syncPresentedFrame(flvKey, 0.5, 1, video);
        expect(store.getState().calibrationStatus).toBe("ready");
        expect(store.getState().presentedFrame?.inferredSourcePts).toBe("1235067");
      });

      it("ignores an expected first frame that arrives after the first frame callback", () => {
        const store = createPlaybackStore();
        const video = attachWithMetadata(store);
        store.getState().syncPresentedFrame(flvKey, 0.08, 1, video);

        store.getState().syncExpectedFirstFrame(flvKey, video, 3);
        store.getState().syncPresentedFrame(flvKey, 0.12, 2, video);
        expect(store.getState().calibrationStatus).toBe("ready");
        expect(warnSpy).not.toHaveBeenCalled();
      });

      it("keeps the first expected media time of an attachment", () => {
        const store = createPlaybackStore();
        const video = attachWithMetadata(store);
        store.getState().syncExpectedFirstFrame(flvKey, video, 0.08);
        // A later window, such as a prefetch, names its own first frame.
        store.getState().syncExpectedFirstFrame(flvKey, video, 60);

        store.getState().syncPresentedFrame(flvKey, 0.08, 1, video);
        expect(store.getState().calibrationStatus).toBe("ready");
      });

      it("ignores an expected first frame for another element or source", () => {
        const store = createPlaybackStore();
        const video = attachWithMetadata(store);
        store.getState().syncExpectedFirstFrame(flvKey, createFakeVideo(), 0.5);
        store.getState().syncExpectedFirstFrame(identityA, video, 0.5);

        store.getState().syncPresentedFrame(flvKey, 0.08, 1, video);
        expect(store.getState().calibrationStatus).toBe("ready");
      });

      it("does not run for a source without a known anchor", () => {
        const store = createPlaybackStore();
        const video = createFakeVideo();
        store.getState().attach(sourceA, video);
        store.getState().syncReady(identityA, video);
        store.getState().syncExpectedFirstFrame(identityA, video, 5);

        store.getState().syncPresentedFrame(identityA, 0, 1, video);
        expect(store.getState().calibrationStatus).toBe("ready");
        expect(store.getState().presentedFrame?.inferredSourcePts).toBe("0");
      });
    });

    describe("denySourcePrecision", () => {
      it("turns precise editing off for the source and keeps the denial", () => {
        const store = createPlaybackStore();
        const video = attachWithMetadata(store);
        store.getState().syncPresentedFrame(flvKey, 0.08, 1, video);

        store.getState().denySourcePrecision(flvKey, video);
        expect(store.getState().calibrationStatus).toBe("unavailable");
        expect(store.getState().presentedFrame).toBeNull();
        store.getState().syncPresentedFrame(flvKey, 0.12, 2, video);
        expect(store.getState().presentedFrame).toBeNull();

        store.getState().detach(flvKey, video);
        attachWithMetadata(store);
        expect(store.getState().calibrationStatus).toBe("unavailable");
      });

      it("ignores a call for another element or source", () => {
        const store = createPlaybackStore();
        const video = attachWithMetadata(store);
        store.getState().denySourcePrecision(flvKey, createFakeVideo());
        store.getState().denySourcePrecision(identityA, video);
        expect(store.getState().calibrationStatus).toBe("ready");
      });
    });

    describe("the frame step by real frames (ADR 022)", () => {
      /** A live recording that the probe gives as 30 fps, whose frames here come each 50 ms. */
      const liveSource: PlaybackSource = {
        ...flvSource,
        avgFrameRate: { n: 30, d: 1 },
        rFrameRate: { n: 30, d: 1 },
      };
      const liveKey = getSourceRevisionKey(liveSource);
      /** The frame starts at 20 fps, from 10.049 s. */
      const starts = Array.from(
        { length: 40 },
        (_, index) => Math.round((10.049 + 0.05 * index) * 1000) / 1000,
      );
      const HALF = 1 / 60;

      /** An element of the live source on the frame at `mediaTime`, with a frame table. */
      function onFrame(store: PlaybackStore, mediaTime: number, table = true) {
        const video = attachWithMetadata(
          store,
          createFakeVideo({ duration: 240 }),
          liveSource,
        );
        if (table) {
          store
            .getState()
            .syncFrameTable(liveKey, video, { frameStarts: () => starts });
        }
        video.currentTime = mediaTime;
        video.seeking = false;
        store.getState().syncPresentedFrame(liveKey, mediaTime, 1, video);
        return video;
      }

      /** Ends the seek of `video` on the frame at `mediaTime`. */
      function land(
        store: PlaybackStore,
        video: ReturnType<typeof createFakeVideo>,
        mediaTime: number,
      ) {
        video.seeking = false;
        store.getState().syncSeeked(liveKey, video);
        store.getState().syncPresentedFrame(liveKey, mediaTime, 2, video);
      }

      it("aims the grid step inside the frame on screen, where no table is given", () => {
        const store = createPlaybackStore();
        const video = onFrame(store, 10.149, false);
        store.getState().seekNominal(1);
        // The middle of nominal frame 305 lies inside the frame of 10.149 s, which lasts to
        // 10.199 s: the fault that the table removes.
        expect(video.currentTime).toBeCloseTo(305.5 / 30, 9);
      });

      it("moves one real frame for each press, forward and back", () => {
        const store = createPlaybackStore();
        const video = onFrame(store, 10.149);

        store.getState().seekNominal(1);
        expect(video.currentTime).toBeCloseTo(10.199 + HALF, 9);
        expect(store.getState().seekTargetSeconds).toBeCloseTo(10.199, 9);
        land(store, video, 10.199);
        expect(store.getState().seekTargetSeconds).toBeNull();

        store.getState().seekNominal(1);
        expect(video.currentTime).toBeCloseTo(10.249 + HALF, 9);
        land(store, video, 10.249);

        store.getState().seekNominal(-2);
        expect(video.currentTime).toBeCloseTo(10.149 + HALF, 9);
      });

      it("counts a held key from the target of the step that runs", () => {
        const store = createPlaybackStore();
        const video = onFrame(store, 10.149);
        store.getState().seekNominal(1, { held: true });
        store.getState().seekNominal(1, { held: true });
        // The second step waits behind the first and starts at its seeked.
        expect(video.currentTime).toBeCloseTo(10.199 + HALF, 9);
        video.seeking = false;
        store.getState().syncSeeked(liveKey, video);
        expect(video.currentTime).toBeCloseTo(10.249 + HALF, 9);
      });

      it("counts from the position of the element when no frame is on screen", () => {
        const store = createPlaybackStore();
        const video = attachWithMetadata(
          store,
          createFakeVideo({ duration: 240 }),
          liveSource,
        );
        store.getState().syncFrameTable(liveKey, video, { frameStarts: () => starts });
        video.currentTime = 10.17;
        video.seeking = false;
        store.getState().seekNominal(1);
        expect(video.currentTime).toBeCloseTo(10.199 + HALF, 9);
      });

      it("keeps the grid step where the table does not know the next frame", () => {
        const store = createPlaybackStore();
        const video = attachWithMetadata(
          store,
          createFakeVideo({ duration: 240 }),
          liveSource,
        );
        store
          .getState()
          .syncFrameTable(liveKey, video, { frameStarts: () => [10.049, 10.099] });
        video.currentTime = 10.099;
        video.seeking = false;
        store.getState().syncPresentedFrame(liveKey, 10.099, 1, video);
        store.getState().seekNominal(1);
        // round(302.97) is 303, so the grid aims at the middle of nominal frame 304.
        expect(video.currentTime).toBeCloseTo(304.5 / 30, 9);
      });

      it("keeps the edge of the grid for a frame that the extent leaves out", () => {
        // The extent holds 306 frames of 30 fps, and the table knows frame 306 after it.
        const endSource: PlaybackSource = {
          ...liveSource,
          approximateDurationSeconds: 10.2,
          videoDurationTicks: "10200" as TickCount,
        };
        const endKey = getSourceRevisionKey(endSource);
        const table = Array.from({ length: 307 }, (_, index) => index / 30);
        const store = createPlaybackStore();
        const video = attachWithMetadata(
          store,
          createFakeVideo({ duration: 240 }),
          endSource,
        );
        store.getState().syncFrameTable(endKey, video, { frameStarts: () => table });
        video.currentTime = 305 / 30;
        video.seeking = false;
        store.getState().syncPresentedFrame(endKey, 305 / 30, 1, video);
        const seeks = video.currentTimeSets;

        // A step forward from the last frame of the extent moves nothing (ADR 026).
        store.getState().seekNominal(1);
        expect(video.currentTimeSets).toBe(seeks);
        expect(store.getState().presentedFrame?.mediaTime).toBe(305 / 30);
      });

      it("runs a deferred frame index on the grid", () => {
        const noAnchor: PlaybackSource = { ...liveSource, anchorMediaTime: null };
        const noAnchorKey = getSourceRevisionKey(noAnchor);
        const table = Array.from({ length: 40 }, (_, index) => index * 0.05);
        const store = createPlaybackStore();
        const video = attachWithMetadata(
          store,
          createFakeVideo({ duration: 240 }),
          noAnchor,
        );
        store
          .getState()
          .syncFrameTable(noAnchorKey, video, { frameStarts: () => table });
        expect(store.getState().calibrationStatus).toBe("calibrating");
        store.getState().seekToFrameIndex(10);
        store.getState().syncPresentedFrame(noAnchorKey, 0, 1, video);
        // The middle of nominal frame 10, not real frame 10 at 0.5 s.
        expect(video.currentTime).toBeCloseTo(10.5 / 30, 9);
      });

      it("drops the table of an element at its detach and takes none for another element", () => {
        const store = createPlaybackStore();
        const first = onFrame(store, 10.149);
        store.getState().detach(liveKey, first);

        const second = attachWithMetadata(
          store,
          createFakeVideo({ duration: 240 }),
          liveSource,
        );
        store.getState().syncFrameTable(liveKey, first, { frameStarts: () => starts });
        second.currentTime = 10.149;
        second.seeking = false;
        store.getState().syncPresentedFrame(liveKey, 10.149, 1, second);
        store.getState().seekNominal(1);
        expect(second.currentTime).toBeCloseTo(305.5 / 30, 9);

        store.getState().syncFrameTable(liveKey, second, { frameStarts: () => starts });
        land(store, second, 10.149);
        store.getState().syncFrameTable(liveKey, second, null);
        store.getState().seekNominal(1);
        expect(second.currentTime).toBeCloseTo(305.5 / 30, 9);
      });
    });

    describe("a seek outside the buffered data", () => {
      /** The `buffered` ranges of an element. */
      function bufferedRanges(
        ranges: ReadonlyArray<readonly [number, number]>,
      ): NonNullable<PlaybackMediaElement["buffered"]> {
        const range = (index: number): readonly [number, number] => {
          const found = ranges[index];
          if (found === undefined) {
            throw new RangeError("The index is outside the ranges.");
          }
          return found;
        };
        return {
          length: ranges.length,
          start: (index) => range(index)[0],
          end: (index) => range(index)[1],
        };
      }

      function bufferedVideo(
        ranges: ReadonlyArray<readonly [number, number]>,
        options?: Parameters<typeof createFakeVideo>[0],
      ) {
        return Object.assign(createFakeVideo({ duration: 240, ...options }), {
          buffered: bufferedRanges(ranges),
        });
      }

      it("gives way at once to a newer exact seek that its window does not deliver", () => {
        const store = createPlaybackStore();
        const video = attachWithMetadata(store, bufferedVideo([[0, 10]]));
        store.getState().syncPresentedFrame(flvKey, 0, 1, video);

        store.getState().seekApproximate(20);
        expect(video.seeking).toBe(true);
        store.getState().seekApproximate(60);
        expect(video.currentTimeSets).toBe(2);
        expect(video.currentTime).toBe(60);
        expect(store.getState().seekTargetSeconds).toBe(60);

        // The seeked event of the new seek issues nothing more.
        fireSeeked(store, flvKey, video);
        expect(video.currentTimeSets).toBe(2);
      });

      it("gives way to a target more than one second before it", () => {
        const store = createPlaybackStore();
        const video = attachWithMetadata(store, bufferedVideo([[0, 10]]));
        store.getState().syncPresentedFrame(flvKey, 0, 1, video);

        store.getState().seekApproximate(20);
        store.getState().seekApproximate(19.5);
        expect(video.currentTimeSets).toBe(1);
        store.getState().seekApproximate(18.9);
        expect(video.currentTimeSets).toBe(2);
        expect(video.currentTime).toBe(18.9);
      });

      it("keeps a target up to 10 s after the waiting target in the queue", () => {
        const store = createPlaybackStore();
        const video = attachWithMetadata(store, bufferedVideo([[0, 10]]));
        store.getState().syncPresentedFrame(flvKey, 0, 1, video);

        store.getState().seekApproximate(20);
        store.getState().seekApproximate(29.5);
        expect(video.currentTimeSets).toBe(1);
        store.getState().seekApproximate(30.5);
        expect(video.currentTimeSets).toBe(2);
        expect(video.currentTime).toBe(30.5);
      });

      it("gives way to a target in the buffered data, which the seek reaches at once", () => {
        const store = createPlaybackStore();
        const video = attachWithMetadata(store, bufferedVideo([[0.08, 10]]));
        store.getState().syncPresentedFrame(flvKey, 0.08, 1, video);

        // A seek to the start waits before the first keyframe of the file, which never comes.
        store.getState().seekApproximate(0);
        store.getState().seekApproximate(0.08);
        expect(video.currentTimeSets).toBe(2);
        expect(video.currentTime).toBe(0.08);
      });

      it("gives way at once to the seek over the gap before the first frame", () => {
        const store = createPlaybackStore();
        // The audio starts later than the video, so the buffered intersection starts after the
        // first frame.
        const video = attachWithMetadata(store, bufferedVideo([[0.36, 10]]));
        store.getState().syncPresentedFrame(flvKey, 0.08, 1, video);

        store.getState().seekApproximate(0);
        store.getState().seekApproximate(0.08);
        expect(video.currentTimeSets).toBe(1);
        store.getState().seekApproximate(0.08, { overGap: true });
        expect(video.currentTimeSets).toBe(2);
        expect(video.currentTime).toBe(0.08);
      });

      it("issues a click that waits behind the stuck seek instead of the seek over the gap", () => {
        const store = createPlaybackStore();
        const video = attachWithMetadata(store, bufferedVideo([[0.08, 3]]));
        store.getState().syncPresentedFrame(flvKey, 0.08, 1, video);

        store.getState().seekApproximate(0);
        // A click at 8 s waits in the queue behind the seek that never completes.
        store.getState().seekApproximate(8);
        expect(video.currentTimeSets).toBe(1);
        store.getState().seekApproximate(0.08, { overGap: true });
        expect(video.currentTimeSets).toBe(2);
        expect(video.currentTime).toBe(8);
        expect(store.getState().seekTargetSeconds).toBe(8);
      });

      it("issues a scrub sample that waits behind the stuck seek as an exact seek", () => {
        const store = createPlaybackStore();
        const video = attachWithMetadata(store, bufferedVideo([[0.08, 3]]));
        store.getState().syncPresentedFrame(flvKey, 0.08, 1, video);

        store.getState().seekApproximate(0);
        store.getState().seekApproximate(2, { scrub: true });
        expect(video.currentTimeSets).toBe(1);
        store.getState().seekApproximate(0.08, { overGap: true });
        expect(video.currentTimeSets).toBe(2);
        expect(video.currentTime).toBe(2);
      });

      it("keeps the playback and the stop point of a segment at the seek over a gap", () => {
        const store = createPlaybackStore();
        const video = attachWithMetadata(
          store,
          bufferedVideo([
            [0, 20],
            [24, 60],
          ]),
        );
        store.getState().syncPresentedFrame(flvKey, 0, 1, video);
        // A segment from 18 s to 30 s plays across a stretch from 20 s to 24 s that the windows
        // skip.
        store.getState().playSegment("1252567" as Pts, "1264567" as Pts);
        fireSeeked(store, flvKey, video);
        expect(store.getState().playbackStop?.phase).toBe("playing");
        // The playback stops at the end of the first range.
        video.currentTime = 19.9;
        video.seeking = false;

        store.getState().seekApproximate(24, { keepPlaying: true, overGap: true });
        expect(video.currentTime).toBe(24);
        expect(video.paused).toBe(false);
        expect(store.getState().isPlaying).toBe(true);
        expect(store.getState().playbackStop?.phase).toBe("playing");

        // Every other seek ends the segment playback (ADR 026).
        store.getState().seekApproximate(26, { keepPlaying: true });
        expect(store.getState().playbackStop).toBeNull();
      });

      it("keeps the release after a fastSeek in the queue, and gives way to a far click", () => {
        const store = createPlaybackStore();
        const video = attachWithMetadata(
          store,
          bufferedVideo([[0, 10]], { fastSeek: true, fastSeekMovesTime: true }),
        );
        store.getState().syncPresentedFrame(flvKey, 0, 1, video);

        store.getState().seekApproximate(20, { scrub: true });
        expect(video.fastSeek).toHaveBeenCalledWith(20);
        expect(video.currentTime).toBe(20);
        store.getState().seekApproximate(20);
        expect(video.currentTimeSets).toBe(0);

        store.getState().seekApproximate(80);
        expect(video.currentTimeSets).toBe(1);
        expect(video.currentTime).toBe(80);
      });

      it("keeps the exact seek at the release of a drag in the queue", () => {
        const store = createPlaybackStore();
        const video = attachWithMetadata(store, bufferedVideo([[0, 10]]));
        store.getState().syncPresentedFrame(flvKey, 0, 1, video);

        store.getState().seekApproximate(20, { scrub: true });
        store.getState().seekApproximate(20);
        expect(video.currentTimeSets).toBe(1);
        fireSeeked(store, flvKey, video);
        expect(video.currentTimeSets).toBe(2);
        expect(video.currentTime).toBe(20);
      });

      it("keeps a frame step from the waiting target in the queue", () => {
        const store = createPlaybackStore();
        const video = attachWithMetadata(store, bufferedVideo([[0, 10]]));
        store.getState().syncPresentedFrame(flvKey, 0, 1, video);

        store.getState().seekApproximate(20);
        store.getState().seekNominal(1);
        store.getState().seekNominal(1);
        expect(video.currentTimeSets).toBe(1);
        expect(video.currentTime).toBe(20);
      });

      it("drops a queued scrub sample when an exact seek replaces the running seek", () => {
        const store = createPlaybackStore();
        const video = attachWithMetadata(store, bufferedVideo([[0, 10]]));
        store.getState().syncPresentedFrame(flvKey, 0, 1, video);

        store.getState().seekApproximate(20);
        store.getState().seekApproximate(25, { scrub: true });
        store.getState().seekApproximate(70);
        expect(video.currentTimeSets).toBe(2);
        expect(video.currentTime).toBe(70);
        fireSeeked(store, flvKey, video);
        expect(video.currentTimeSets).toBe(2);
      });

      it("keeps the playback of a seek that keeps playing", async () => {
        const store = createPlaybackStore();
        const video = attachWithMetadata(store, bufferedVideo([[0, 10]]));
        store.getState().syncPresentedFrame(flvKey, 0, 1, video);
        store.getState().play();
        await flushAsync();
        store.getState().syncPlay(flvKey, video);
        const pausesBefore = video.pauseCalls;

        store.getState().seekApproximate(20, { keepPlaying: true });
        store.getState().seekApproximate(70, { keepPlaying: true });
        expect(video.currentTimeSets).toBe(2);
        expect(video.pauseCalls).toBe(pausesBefore);
        expect(store.getState().isPlaying).toBe(true);
      });

      it("counts buffered ranges that cannot be read as buffered", () => {
        const store = createPlaybackStore();
        const video = Object.assign(createFakeVideo({ duration: 240 }), {
          buffered: {
            get length(): number {
              throw new DOMException(
                "The source buffer was removed.",
                "InvalidStateError",
              );
            },
            start: () => 0,
            end: () => 0,
          },
        });
        attachWithMetadata(store, video);
        store.getState().syncPresentedFrame(flvKey, 0, 1, video);

        store.getState().seekApproximate(20);
        store.getState().seekApproximate(70);
        expect(video.currentTimeSets).toBe(1);
      });

      it("keeps the queue while the running seek lands in the buffered data", () => {
        const store = createPlaybackStore();
        const video = attachWithMetadata(store, bufferedVideo([[0, 40]]));
        store.getState().syncPresentedFrame(flvKey, 0, 1, video);

        store.getState().seekApproximate(20);
        store.getState().seekApproximate(70);
        expect(video.currentTimeSets).toBe(1);
        expect(video.currentTime).toBe(20);
        fireSeeked(store, flvKey, video);
        expect(video.currentTime).toBe(70);
      });

      it("reads every buffered range", () => {
        const store = createPlaybackStore();
        const video = attachWithMetadata(
          store,
          bufferedVideo([
            [0, 10],
            [18, 25],
          ]),
        );
        store.getState().syncPresentedFrame(flvKey, 0, 1, video);

        store.getState().seekApproximate(20);
        store.getState().seekApproximate(70);
        expect(video.currentTimeSets).toBe(1);
      });

      it("keeps a scrub sample in the queue behind a starving seek", () => {
        const store = createPlaybackStore();
        const video = attachWithMetadata(store, bufferedVideo([[0, 10]]));
        store.getState().syncPresentedFrame(flvKey, 0, 1, video);

        store.getState().seekApproximate(20);
        store.getState().seekApproximate(80, { scrub: true });
        expect(video.currentTimeSets).toBe(1);
        expect(video.currentTime).toBe(20);
      });

      it("keeps the queue of a native source", () => {
        const store = createPlaybackStore();
        const video = Object.assign(createFakeVideo({ duration: 10 }), {
          buffered: bufferedRanges([[0, 1]]),
        });
        store.getState().attach(sourceA, video);
        store.getState().syncReady(identityA, video);
        store.getState().syncPresentedFrame(identityA, 0, 1, video);

        store.getState().seekApproximate(5);
        store.getState().seekApproximate(9);
        store.getState().seekApproximate(1);
        expect(video.currentTimeSets).toBe(1);
        expect(video.currentTime).toBe(5);
      });

      it("counts an element without buffered ranges as buffered", () => {
        const store = createPlaybackStore();
        const video = attachWithMetadata(store);
        store.getState().syncPresentedFrame(flvKey, 0, 1, video);

        store.getState().seekApproximate(20);
        store.getState().seekApproximate(70);
        expect(video.currentTimeSets).toBe(1);
      });
    });

    describe("the scrub cue", () => {
      afterEach(() => {
        setScrubCue(null);
      });

      it("sends the bursts of the store to the cue that the preview set", () => {
        const cue = { request: vi.fn(), stop: vi.fn() };
        const elementRequest = vi.spyOn(scrubAudioController, "request");
        try {
          setScrubCue(cue);
          const store = createPlaybackStore();
          const video = attachWithMetadata(store);
          store.getState().syncPresentedFrame(flvKey, 0, 1, video);

          store.getState().seekNominal(1);
          // A calibrated step goes to the middle of the next frame.
          expect(cue.request).toHaveBeenCalledWith(video.currentTime, 1);
          expect(elementRequest).not.toHaveBeenCalled();
        } finally {
          elementRequest.mockRestore();
        }
      });
    });
  });
});
