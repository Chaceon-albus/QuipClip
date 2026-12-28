import {
  afterEach,
  beforeEach,
  describe,
  expect,
  it,
  vi,
  type MockInstance,
} from "vitest";
import {
  APPROXIMATE_SHORTCUT_SEEK_OPTIONS,
  EXTENT_END_SEEK_OPTIONS,
  planBoundarySeek,
  planEndSeek,
  type ShortcutProbe,
} from "@/components/layout/shortcutCommands";
import { getSourceRevisionKey } from "@/features/media";
import { canMarkIn } from "@/features/timeline";
import * as timeLib from "@/lib/time";
import {
  formatElapsedTimecode,
  formatFrameTimecodeFromTicks,
  frameBoundaryMarginSeconds,
  frameIndexOfTicks,
  isFrameGridExact,
} from "@/lib/timecode";
import type { Pts, Rational, TickCount } from "@/types/project";
import { scrubCue, setScrubCue } from "./cue";
import { getDisplayedElapsedSeconds } from "./presentation";
import { scrubAudioController } from "./scrubAudio";
import {
  ANCHOR_TOLERANCE_SECONDS,
  canPlaySegment,
  createPlaybackStore,
  FIRST_FRAME_PRIMING_RATE,
  getNominalFrameRate,
  hasNominalFrameRate,
  hasVariableFrameRate,
  type PlaybackStore,
  SAME_PRESENTATION_TOLERANCE_SECONDS,
} from "./store";
import { aimed } from "./seekTestSupport";
import { resolveTimecodeDisplay } from "./timecodeDisplay";
import type {
  PlaybackMediaElement,
  PlaybackSource,
  PlaybackStop,
  SeekOptions,
  SegmentPlayback,
} from "./types";

/** How a web view turns a time into whole microseconds. */
type MicrosecondClock = "round" | "truncate";

/** A time in seconds on a clock of whole microseconds. */
function toMicrosecondClock(seconds: number, clock: MicrosecondClock): number {
  const micros = seconds * 1e6;
  return (clock === "round" ? Math.round(micros) : Math.floor(micros)) / 1e6;
}

/**
 * Creates a minimal fake video element for isolated unit testing.
 */
function createFakeVideo(options?: {
  playImpl?: () => Promise<void> | void;
  pauseImpl?: () => void;
  initialCurrentTime?: number;
  throwOnCurrentTimeSet?: boolean;
  readyState?: number;
  duration?: number;
  seeking?: boolean;
  autoSeeking?: boolean;
  fastSeek?: ((time: number) => void) | boolean;
  throwOnFastSeek?: boolean;
  /** Stops a seek at `duration`, as a browser does with a time past the end of the media. */
  clampToDuration?: boolean;
  /** Reads a seek back rounded, or truncated, to the whole microsecond, as a web view can. */
  microsecondClock?: MicrosecondClock;
  /** Reports the target of a `fastSeek` from `currentTime` while it runs, as WebKit does. */
  fastSeekMovesTime?: boolean;
}): PlaybackMediaElement & {
  playCalls: number;
  pauseCalls: number;
  readyState: number;
  seeking: boolean;
  /** Follows play and pause, as `HTMLMediaElement.paused` does. */
  paused: boolean;
  ended: boolean;
  throwOnCurrentTimeSet: boolean;
  currentTimeSets: number;
  fastSeek?: ReturnType<typeof vi.fn>;
  play: ReturnType<typeof vi.fn>;
  pause: ReturnType<typeof vi.fn>;
} {
  let currentTimeVal = options?.initialCurrentTime ?? 0;
  let readyStateVal = options?.readyState ?? 0;
  let seekingVal = options?.seeking ?? false;
  let currentTimeSets = 0;

  const fastSeekSpy =
    options?.fastSeek !== undefined && options?.fastSeek !== false
      ? vi.fn((val: number) => {
          if (options?.throwOnFastSeek) {
            throw new DOMException(
              "The element cannot be seeked in its current state.",
              "InvalidStateError",
            );
          }
          if (typeof options.fastSeek === "function") {
            options.fastSeek(val);
          }
          if (options.fastSeekMovesTime === true) {
            currentTimeVal = val;
          }
          if (options?.autoSeeking !== false) {
            seekingVal = true;
          }
        })
      : undefined;

  const fake = {
    playCalls: 0,
    pauseCalls: 0,
    paused: true,
    ended: false,
    throwOnCurrentTimeSet: options?.throwOnCurrentTimeSet ?? false,
    get currentTimeSets() {
      return currentTimeSets;
    },
    get readyState() {
      return readyStateVal;
    },
    set readyState(val: number) {
      readyStateVal = val;
    },
    get seeking() {
      return seekingVal;
    },
    set seeking(val: boolean) {
      seekingVal = val;
    },
    get currentTime() {
      return currentTimeVal;
    },
    duration: options?.duration ?? Number.NaN,
    set currentTime(val: number) {
      currentTimeSets++;
      if (fake.throwOnCurrentTimeSet) {
        throw new DOMException(
          "The element cannot be seeked in its current state.",
          "InvalidStateError",
        );
      }
      const reached =
        options?.clampToDuration === true && Number.isFinite(fake.duration)
          ? Math.min(val, fake.duration)
          : val;
      currentTimeVal =
        options?.microsecondClock === undefined
          ? reached
          : toMicrosecondClock(reached, options.microsecondClock);
      if (options?.autoSeeking !== false) {
        seekingVal = true;
      }
    },
    ...(fastSeekSpy ? { fastSeek: fastSeekSpy } : {}),
    play: vi.fn(() => {
      fake.playCalls++;
      fake.paused = false;
      if (options?.playImpl) {
        return options.playImpl();
      }
      return Promise.resolve();
    }),
    pause: vi.fn(() => {
      fake.pauseCalls++;
      fake.paused = true;
      if (options?.pauseImpl) {
        options.pauseImpl();
      }
    }),
  };
  return fake;
}

/**
 * Simulates the media element finishing a seek and dispatching the onSeeked event.
 */
function fireSeeked(
  store: PlaybackStore,
  sourceRevisionKey: string,
  element: PlaybackMediaElement,
): void {
  element.seeking = false;
  store.getState().syncSeeked(sourceRevisionKey, element);
}

/**
 * Flushes pending microtasks.
 */
async function flushAsync(): Promise<void> {
  await Promise.resolve();
  await Promise.resolve();
}

describe("Playback Store & PTS Presentation Engine", () => {
  const tb25 = { n: 1, d: 25 };
  const tbNtsc = { n: 1001, d: 30000 };
  const fps25 = { n: 25, d: 1 };
  const fpsNtsc = { n: 30000, d: 1001 };

  const sourceA: PlaybackSource = {
    path: "/media/clipA.mp4",
    size: 1048576,
    mtime: 1724976000,
    videoTimeBase: tb25,
    videoStartPts: "0" as Pts,
    avgFrameRate: fps25,
    rFrameRate: fps25,
    approximateDurationSeconds: 10.0,
  };

  const sourceB: PlaybackSource = {
    path: "/media/clipB.mp4",
    size: 2097152,
    mtime: 1724976500,
    videoTimeBase: tbNtsc,
    videoStartPts: "1000" as Pts,
    avgFrameRate: fpsNtsc,
    rFrameRate: fpsNtsc,
    approximateDurationSeconds: 15.0,
  };

  const identityA = getSourceRevisionKey(sourceA);
  const identityB = getSourceRevisionKey(sourceB);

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

  // A container such as Matroska stores each PTS rounded to the millisecond, so a real frame can
  // start up to half a millisecond before or after its nominal start. A seek to the nominal start
  // of the next frame then often lands before that frame, and the element presents the frame
  // before it again. These tests simulate the element: it presents the last frame whose PTS is
  // not after the target, which is the frame that contains the target.
  describe("Nominal Step to the Middle of a Frame", () => {
    let requestSpy: MockInstance<typeof scrubAudioController.request>;

    beforeEach(() => {
      requestSpy = vi.spyOn(scrubAudioController, "request");
    });

    afterEach(() => {
      requestSpy.mockRestore();
    });

    // No interval of these rates is a whole number of milliseconds, so the frame boundary margin
    // of the timecode is one tick (ADR 028).
    const tbMs: Rational = { n: 1, d: 1000 };
    const TICK_SECONDS = 0.001;
    const SIMULATED_SECONDS = 10;
    const fps2997: Rational = { n: 30000, d: 1001 };
    const fps23976: Rational = { n: 24000, d: 1001 };
    const fps5994: Rational = { n: 60000, d: 1001 };

    /**
     * Matroska-like sources. `firstFrame` is the nominal frame of the first video frame. A first
     * frame after frame 0 has a rounded first PTS: 67 ms for frame 2 at 29.97 fps (66.73 ms),
     * 42 ms for frame 1 at 23.976 fps (41.71 ms) and 17 ms for frame 1 at 59.94 fps (16.68 ms).
     * Measured from that first PTS, a later frame can start up to one tick before its nominal
     * start.
     */
    const matroskaCases: { label: string; fps: Rational; firstFrame: number }[] = [
      { label: "29.97 fps, first frame 0", fps: fps2997, firstFrame: 0 },
      { label: "23.976 fps, first frame 0", fps: fps23976, firstFrame: 0 },
      { label: "59.94 fps, first frame 0", fps: fps5994, firstFrame: 0 },
      { label: "29.97 fps, first frame 2", fps: fps2997, firstFrame: 2 },
      { label: "23.976 fps, first frame 1", fps: fps23976, firstFrame: 1 },
      { label: "59.94 fps, first frame 1", fps: fps5994, firstFrame: 1 },
    ];

    /** A source with frame PTS values `ptsTicks` in `timeBase`, calibrated on its first frame. */
    interface SimulatedSource {
      readonly source: PlaybackSource;
      readonly identity: string;
      readonly ptsTicks: readonly number[];
      readonly startSeconds: readonly number[];
    }

    /**
     * Frame i is nominal frame firstFrame + i. It starts at its nominal start, rounded to the
     * nearest tick with a tie away from zero, as the FFmpeg rescale in a muxer does. Integer
     * arithmetic keeps the rounding exact.
     *
     * The browser timeline starts at 0 and presents the first frame at its PTS. The browser time
     * of a later frame is the conversion ptsToMediaTime makes from that calibration anchor, so a
     * seek to a PTS lands exactly on the start of its frame.
     */
    function simulateSource(
      fps: Rational,
      timeBase: Rational,
      frameCount: number,
      firstFrame = 0,
    ): SimulatedSource {
      const ptsTicks: number[] = [];
      for (let i = 0; i < frameCount; i++) {
        const numerator = (firstFrame + i) * fps.d * timeBase.d;
        const denominator = fps.n * timeBase.n;
        const quotient = Math.floor(numerator / denominator);
        const remainder = numerator - quotient * denominator;
        ptsTicks.push(2 * remainder >= denominator ? quotient + 1 : quotient);
      }
      const anchor = (ptsTicks[0] * timeBase.n) / timeBase.d;
      const startSeconds = ptsTicks.map(
        (ticks) => anchor + ((ticks - ptsTicks[0]) * timeBase.n) / timeBase.d,
      );
      const source: PlaybackSource = {
        path: `/media/sim-${fps.n}-${fps.d}-${timeBase.d}-${firstFrame}.mkv`,
        size: 4096,
        mtime: 1724977000,
        videoTimeBase: timeBase,
        videoStartPts: String(ptsTicks[0]) as Pts,
        avgFrameRate: fps,
        rFrameRate: fps,
        approximateDurationSeconds: (frameCount * fps.d) / fps.n,
      };
      return { source, identity: getSourceRevisionKey(source), ptsTicks, startSeconds };
    }

    /** The frame the simulated element presents for a target: the one that contains it. */
    function presentedIndex(startSeconds: readonly number[], target: number): number {
      let index = 0;
      while (index + 1 < startSeconds.length && startSeconds[index + 1] <= target) {
        index++;
      }
      return index;
    }

    /** The frame timecode of frame k: its exact nominal start, k * fps.d / fps.n seconds. */
    function frameLabel(fps: Rational, k: number): string {
      return formatFrameTimecodeFromTicks(
        BigInt(k) * BigInt(fps.d),
        { n: 1, d: fps.n },
        fps,
      );
    }

    function attachSimulated(
      store: PlaybackStore,
      sim: SimulatedSource,
      video: ReturnType<typeof createFakeVideo>,
    ): void {
      store.getState().attach(sim.source, video);
      video.readyState = 1;
      store.getState().syncReady(sim.identity, video);
      store.getState().syncPresentedFrame(sim.identity, sim.startSeconds[0], 1, video);
      expect(store.getState().calibrationStatus).toBe("ready");
    }

    /** Reports the frame the element presents for its position, as RVFC does. */
    function presentFrameAtPosition(
      store: PlaybackStore,
      sim: SimulatedSource,
      video: ReturnType<typeof createFakeVideo>,
    ): number {
      const index = presentedIndex(sim.startSeconds, video.currentTime);
      store
        .getState()
        .syncPresentedFrame(sim.identity, sim.startSeconds[index], index + 2, video);
      expect(store.getState().presentedFrame?.inferredSourcePts).toBe(
        String(sim.ptsTicks[index]),
      );
      return index;
    }

    /** Completes the running seek, and the element presents the frame that contains its target. */
    function settleOnTarget(
      store: PlaybackStore,
      sim: SimulatedSource,
      video: ReturnType<typeof createFakeVideo>,
    ): number {
      fireSeeked(store, sim.identity, video);
      return presentFrameAtPosition(store, sim, video);
    }

    /** Seeks to the start of frame k, as Home or a go-to-mark does, and settles there. */
    function goToFrameStart(
      store: PlaybackStore,
      sim: SimulatedSource,
      video: ReturnType<typeof createFakeVideo>,
      k: number,
    ): void {
      store.getState().seekToPts(String(sim.ptsTicks[k]) as Pts);
      expect(video.currentTime).toBe(aimed(sim.startSeconds[k]));
      expect(settleOnTarget(store, sim, video)).toBe(k);
    }

    /** The position the playhead and the pending In region show now (ADR 022). */
    function displayedSeconds(store: PlaybackStore, sim: SimulatedSource): number {
      return getDisplayedElapsedSeconds(
        store.getState(),
        sim.source.videoStartPts,
        sim.source.videoTimeBase,
      );
    }

    /**
     * The timecode the preview shows now: the displayed position of ADR 022, in the frame
     * format that ADR 028 resolves for the source, with its frame boundary margin.
     */
    function displayedLabel(store: PlaybackStore, sim: SimulatedSource): string {
      const display = resolveTimecodeDisplay("frames", sim.source);
      expect(display.format).toBe("frames");
      return formatElapsedTimecode(displayedSeconds(store, sim), display);
    }

    /** The browser target of the last cue, which is the target the element receives. */
    function lastCueTarget(): number {
      const call = requestSpy.mock.lastCall;
      expect(call).toBeDefined();
      return call?.[0] ?? Number.NaN;
    }

    it.each(matroskaCases)(
      "$label: a step from each real frame start presents the next or the previous real frame",
      ({ fps, firstFrame }) => {
        const frameCount = Math.floor((SIMULATED_SECONDS * fps.n) / fps.d);
        const sim = simulateSource(fps, tbMs, frameCount, firstFrame);
        const store = createPlaybackStore();
        const video = createFakeVideo();
        attachSimulated(store, sim, video);

        // Control: the old target, the start position plus one nominal interval, lands before
        // the next real frame for many of these frames.
        let nominalStartRepeats = 0;
        for (let k = 0; k + 1 < frameCount; k++) {
          if (
            presentedIndex(sim.startSeconds, sim.startSeconds[k] + fps.d / fps.n) === k
          ) {
            nominalStartRepeats++;
          }
        }
        expect(nominalStartRepeats).toBeGreaterThan(frameCount / 4);

        for (let k = 0; k + 1 < frameCount; k++) {
          goToFrameStart(store, sim, video, k);
          expect(displayedLabel(store, sim)).toBe(frameLabel(fps, k));

          store.getState().seekNominal(1);
          expect(presentedIndex(sim.startSeconds, video.currentTime)).toBe(k + 1);
          // The display target is the nominal start of the target frame, so the timecode names
          // the frame that the callback then reports (ADR 022, ADR 028), and the playhead moves
          // less than one tick when that frame arrives.
          expect(displayedLabel(store, sim)).toBe(frameLabel(fps, k + 1));
          const pendingSeconds = displayedSeconds(store, sim);
          expect(settleOnTarget(store, sim, video)).toBe(k + 1);
          expect(store.getState().seekTargetSeconds).toBeNull();
          expect(Math.abs(displayedSeconds(store, sim) - pendingSeconds)).toBeLessThan(
            TICK_SECONDS,
          );
          expect(displayedLabel(store, sim)).toBe(frameLabel(fps, k + 1));

          if (k > 0) {
            goToFrameStart(store, sim, video, k);
            store.getState().seekNominal(-1);
            expect(presentedIndex(sim.startSeconds, video.currentTime)).toBe(k - 1);
            expect(displayedLabel(store, sim)).toBe(frameLabel(fps, k - 1));
            expect(settleOnTarget(store, sim, video)).toBe(k - 1);
          }
        }
      },
    );

    it.each(matroskaCases)(
      "$label: a step while a seek to a real frame start is pending counts from that frame",
      ({ fps, firstFrame }) => {
        const frameCount = Math.floor((SIMULATED_SECONDS * fps.n) / fps.d);
        const sim = simulateSource(fps, tbMs, frameCount, firstFrame);
        const store = createPlaybackStore();
        const video = createFakeVideo();
        attachSimulated(store, sim, video);

        // No frame is on screen for the pending seek, so the start frame comes from its target,
        // a real frame start. Measured from a rounded first PTS, that start can lie up to one
        // tick before its nominal start, and the one-tick margin keeps it in its own frame.
        for (let k = 0; k + 1 < frameCount; k++) {
          const direction = k > 0 && k % 2 === 0 ? -1 : 1;
          store.getState().seekToPts(String(sim.ptsTicks[k]) as Pts);
          expect(video.seeking).toBe(true);
          store.getState().seekNominal(direction);
          expect(presentedIndex(sim.startSeconds, lastCueTarget())).toBe(k + direction);
          expect(displayedLabel(store, sim)).toBe(frameLabel(fps, k + direction));
          fireSeeked(store, sim.identity, video);
          expect(settleOnTarget(store, sim, video)).toBe(k + direction);
        }
      },
    );

    it.each(matroskaCases)(
      "$label: repeated steps, each after its frame arrives, advance one real frame each, and the playhead never moves back",
      ({ fps, firstFrame }) => {
        const frameCount = Math.floor((SIMULATED_SECONDS * fps.n) / fps.d);
        const sim = simulateSource(fps, tbMs, frameCount, firstFrame);
        const store = createPlaybackStore();
        const video = createFakeVideo();
        attachSimulated(store, sim, video);

        // Each seek settles, and the callback of its frame arrives after the seeked event and
        // clears the display target. Each press therefore starts from the frame on screen. The
        // displayed position moves forward by about one frame for each press, and less than one
        // tick when the frame arrives.
        let settledSeconds = displayedSeconds(store, sim);
        for (let k = 1; k < frameCount; k++) {
          store.getState().seekNominal(1);
          expect(presentedIndex(sim.startSeconds, video.currentTime)).toBe(k);
          expect(displayedLabel(store, sim)).toBe(frameLabel(fps, k));
          const pendingSeconds = displayedSeconds(store, sim);
          expect(pendingSeconds).toBeGreaterThan(settledSeconds);
          expect(settleOnTarget(store, sim, video)).toBe(k);
          settledSeconds = displayedSeconds(store, sim);
          expect(Math.abs(settledSeconds - pendingSeconds)).toBeLessThan(TICK_SECONDS);
        }
        for (let k = frameCount - 2; k >= 0; k--) {
          store.getState().seekNominal(-1);
          expect(presentedIndex(sim.startSeconds, video.currentTime)).toBe(k);
          expect(displayedLabel(store, sim)).toBe(frameLabel(fps, k));
          const pendingSeconds = displayedSeconds(store, sim);
          expect(pendingSeconds).toBeLessThan(settledSeconds);
          expect(settleOnTarget(store, sim, video)).toBe(k);
          settledSeconds = displayedSeconds(store, sim);
          expect(Math.abs(settledSeconds - pendingSeconds)).toBeLessThan(TICK_SECONDS);
        }
        // One cue for each press (ADR 019, ADR 021).
        expect(requestSpy).toHaveBeenCalledTimes(2 * (frameCount - 1));
      },
    );

    // RVFC can report the new frame before the element fires `seeked`. That callback keeps the
    // display target, and a paused element may present no later frame. The frame holds the
    // middle target that the element reports as currentTime, so `seeked` clears the target
    // (ADR 022), and the next press starts from the frame on screen. The frame starts can lie
    // one tick away from their nominal starts, and the frame of each target is still found.
    it.each(matroskaCases)(
      "$label: repeated steps whose frame arrived before seeked clear the target at seeked and advance one real frame each",
      ({ fps, firstFrame }) => {
        const frameCount = Math.floor((SIMULATED_SECONDS * fps.n) / fps.d);
        const sim = simulateSource(fps, tbMs, frameCount, firstFrame);
        const store = createPlaybackStore();
        const video = createFakeVideo();
        attachSimulated(store, sim, video);

        const settleCallbackFirst = (): number => {
          expect(video.seeking).toBe(true);
          const index = presentFrameAtPosition(store, sim, video);
          expect(store.getState().seekTargetSeconds).not.toBeNull();
          fireSeeked(store, sim.identity, video);
          expect(store.getState().seekTargetSeconds).toBeNull();
          expect(displayedLabel(store, sim)).toBe(frameLabel(fps, index));
          return index;
        };

        store.getState().seekNominal(1);
        expect(settleCallbackFirst()).toBe(1);
        for (let k = 2; k < frameCount; k++) {
          store.getState().seekNominal(1);
          expect(presentedIndex(sim.startSeconds, video.currentTime)).toBe(k);
          expect(displayedLabel(store, sim)).toBe(frameLabel(fps, k));
          expect(settleCallbackFirst()).toBe(k);
        }
        for (let k = frameCount - 2; k >= 0; k--) {
          store.getState().seekNominal(-1);
          expect(presentedIndex(sim.startSeconds, video.currentTime)).toBe(k);
          expect(displayedLabel(store, sim)).toBe(frameLabel(fps, k));
          expect(settleCallbackFirst()).toBe(k);
        }
      },
    );

    // A seek to a stored PTS, such as Go to In, lands on the real start of its frame. Its callback
    // can run before `seeked`, and so can a late callback of the frame before it. Measured from a
    // rounded first PTS, a real start can lie one tick away from its nominal start, so the next
    // real start can lie less than one interval after a frame start. A test on seconds alone
    // would then take the late callback for the frame on screen. The index of the frame tells
    // the two apart.
    it.each(matroskaCases)(
      "$label: a seek to each real frame start clears the target at seeked on its own frame, and a late callback of the frame before keeps it",
      ({ fps, firstFrame }) => {
        const frameCount = Math.floor((SIMULATED_SECONDS * fps.n) / fps.d);
        const sim = simulateSource(fps, tbMs, frameCount, firstFrame);
        const store = createPlaybackStore();
        const video = createFakeVideo();
        attachSimulated(store, sim, video);

        let shortGaps = 0;
        for (let k = 1; k < frameCount; k++) {
          const pts = String(sim.ptsTicks[k]) as Pts;
          if (sim.startSeconds[k] - sim.startSeconds[k - 1] < fps.d / fps.n) {
            shortGaps++;
          }

          // The late callback of frame k - 1 runs during the seek to frame k.
          goToFrameStart(store, sim, video, k - 1);
          store.getState().seekToPts(pts);
          store
            .getState()
            .syncPresentedFrame(sim.identity, sim.startSeconds[k - 1], k + 1, video);
          fireSeeked(store, sim.identity, video);
          expect(store.getState().seekTargetSeconds).not.toBeNull();
          expect(presentFrameAtPosition(store, sim, video)).toBe(k);
          expect(store.getState().seekTargetSeconds).toBeNull();

          // The callback of frame k runs during the seek to it.
          goToFrameStart(store, sim, video, k - 1);
          store.getState().seekToPts(pts);
          expect(presentFrameAtPosition(store, sim, video)).toBe(k);
          fireSeeked(store, sim.identity, video);
          expect(store.getState().seekTargetSeconds).toBeNull();
          expect(planBoundarySeek(store.getState(), true, pts, null)).toBeNull();
        }
        // Control: for many frames the next real start lies less than one interval later.
        expect(shortGaps).toBeGreaterThan(frameCount / 4);
      },
    );

    // A late frame callback can report the old frame while the seek of a step still runs. The
    // display target is still set, so the next press starts from the pending middle target and
    // not from that old frame. From the old frame it would aim at the pending target itself,
    // and the edge rule would drop the press.
    it.each(matroskaCases)(
      "$label: a press after a late callback of the old frame during a step still moves one frame",
      ({ fps, firstFrame }) => {
        const frameCount = Math.floor((SIMULATED_SECONDS * fps.n) / fps.d);
        const sim = simulateSource(fps, tbMs, frameCount, firstFrame);
        const store = createPlaybackStore();
        const video = createFakeVideo();
        attachSimulated(store, sim, video);

        for (let k = 0; k + 2 < frameCount; k++) {
          goToFrameStart(store, sim, video, k);
          requestSpy.mockClear();
          const setsBefore = video.currentTimeSets;

          // The step to frame k + 1 is in flight.
          store.getState().seekNominal(1);
          expect(video.seeking).toBe(true);
          expect(presentedIndex(sim.startSeconds, video.currentTime)).toBe(k + 1);

          // The late callback of frame k arrives while the seek runs. It sets presentedFrame,
          // and the display target stays.
          store
            .getState()
            .syncPresentedFrame(sim.identity, sim.startSeconds[k], k + 2, video);
          expect(store.getState().presentedFrame?.inferredSourcePts).toBe(
            String(sim.ptsTicks[k]),
          );
          expect(store.getState().seekTargetSeconds).not.toBeNull();

          // The next press still moves one frame: it queues the middle of frame k + 2.
          store.getState().seekNominal(1);
          expect(requestSpy).toHaveBeenCalledTimes(2);
          expect(presentedIndex(sim.startSeconds, lastCueTarget())).toBe(k + 2);
          expect(displayedLabel(store, sim)).toBe(frameLabel(fps, k + 2));
          expect(video.currentTimeSets).toBe(setsBefore + 1);

          // The seeked event starts the queued seek, and the element presents frame k + 2.
          fireSeeked(store, sim.identity, video);
          expect(video.currentTimeSets).toBe(setsBefore + 2);
          expect(settleOnTarget(store, sim, video)).toBe(k + 2);
        }
      },
    );

    it.each(matroskaCases)(
      "$label: presses during a pending seek build on the pending middle target, one frame each",
      ({ fps, firstFrame }) => {
        const frameCount = Math.floor((SIMULATED_SECONDS * fps.n) / fps.d);
        const sim = simulateSource(fps, tbMs, frameCount, firstFrame);
        const store = createPlaybackStore();
        const video = createFakeVideo();
        attachSimulated(store, sim, video);
        const presses = 90;

        // The first press seeks at once. The element then reports seeking until fireSeeked, so
        // every later press replaces the queued seek and steps from its target (ADR 022).
        for (let k = 1; k <= presses; k++) {
          store.getState().seekNominal(1);
          expect(presentedIndex(sim.startSeconds, lastCueTarget())).toBe(k);
          expect(displayedLabel(store, sim)).toBe(frameLabel(fps, k));
        }
        expect(video.currentTimeSets).toBe(1);
        for (let k = presses - 1; k >= presses - 30; k--) {
          store.getState().seekNominal(-1);
          expect(presentedIndex(sim.startSeconds, lastCueTarget())).toBe(k);
          expect(displayedLabel(store, sim)).toBe(frameLabel(fps, k));
        }
        expect(video.currentTimeSets).toBe(1);
        expect(requestSpy).toHaveBeenCalledTimes(presses + 30);

        // The seeked event starts the last queued seek, and the element presents its frame.
        fireSeeked(store, sim.identity, video);
        expect(video.currentTimeSets).toBe(2);
        expect(settleOnTarget(store, sim, video)).toBe(presses - 30);
      },
    );

    it.each(matroskaCases)(
      "$label: a step of ten frames is one request that presents the tenth real frame",
      ({ fps, firstFrame }) => {
        const frameCount = Math.floor((SIMULATED_SECONDS * fps.n) / fps.d);
        const sim = simulateSource(fps, tbMs, frameCount, firstFrame);
        const store = createPlaybackStore();
        const video = createFakeVideo();
        attachSimulated(store, sim, video);

        for (let k = 0; k + 10 < frameCount; k++) {
          goToFrameStart(store, sim, video, k);
          requestSpy.mockClear();
          const setsBefore = video.currentTimeSets;

          store.getState().seekNominal(10);
          expect(video.currentTimeSets).toBe(setsBefore + 1);
          expect(requestSpy).toHaveBeenCalledTimes(1);
          expect(requestSpy).toHaveBeenLastCalledWith(video.currentTime, 1);
          expect(presentedIndex(sim.startSeconds, video.currentTime)).toBe(k + 10);
          expect(displayedLabel(store, sim)).toBe(frameLabel(fps, k + 10));
          expect(settleOnTarget(store, sim, video)).toBe(k + 10);

          // Ten frames back from the frame on screen is the frame the step started on.
          store.getState().seekNominal(-10);
          expect(video.currentTimeSets).toBe(setsBefore + 2);
          expect(requestSpy).toHaveBeenCalledTimes(2);
          expect(requestSpy).toHaveBeenLastCalledWith(video.currentTime, -1);
          expect(presentedIndex(sim.startSeconds, video.currentTime)).toBe(k);
          expect(settleOnTarget(store, sim, video)).toBe(k);
        }
      },
    );

    // After a click or a drag release, currentTime is the requested position, anywhere in the
    // frame on screen, and it can lie one tick before the next real frame start. The frame on
    // screen, which RVFC reported, is then the start of the step.
    it.each(matroskaCases)(
      "$label: a step after a click one tick before the next real frame start counts from the frame on screen",
      ({ fps, firstFrame }) => {
        const frameCount = Math.floor((SIMULATED_SECONDS * fps.n) / fps.d);
        const sim = simulateSource(fps, tbMs, frameCount, firstFrame);
        const store = createPlaybackStore();
        const video = createFakeVideo();
        attachSimulated(store, sim, video);
        const margin = frameBoundaryMarginSeconds(fps, tbMs);
        const origin = sim.startSeconds[0];

        // Control: the frame of that position after the margin is the next frame for many of
        // these frames.
        let nextFrameCount = 0;
        for (let k = 0; k + 2 < frameCount; k++) {
          const clickSeconds = (sim.ptsTicks[k + 1] - 1 - sim.ptsTicks[0]) / 1000;
          if (Math.floor(((clickSeconds + margin) * fps.n) / fps.d) === k + 1) {
            nextFrameCount++;
          }
        }
        expect(nextFrameCount).toBeGreaterThan(frameCount / 10);

        for (let k = 0; k + 2 < frameCount; k++) {
          const direction = k > 0 && k % 2 === 1 ? -1 : 1;
          // The click asks for the PTS one tick before the next frame starts.
          store.getState().seekToPts(String(sim.ptsTicks[k + 1] - 1) as Pts);
          expect(video.currentTime).toBeCloseTo(
            aimed(origin + (sim.ptsTicks[k + 1] - 1 - sim.ptsTicks[0]) / 1000),
            12,
          );
          expect(settleOnTarget(store, sim, video)).toBe(k);

          store.getState().seekNominal(direction);
          expect(presentedIndex(sim.startSeconds, video.currentTime)).toBe(
            k + direction,
          );
          expect(displayedLabel(store, sim)).toBe(frameLabel(fps, k + direction));
          expect(settleOnTarget(store, sim, video)).toBe(k + direction);
        }
      },
    );

    it.each(matroskaCases)(
      "$label: a step after a pause 0.3 ms before the next real frame start counts from the frame on screen",
      ({ fps, firstFrame }) => {
        const frameCount = Math.floor((SIMULATED_SECONDS * fps.n) / fps.d);
        const sim = simulateSource(fps, tbMs, frameCount, firstFrame);
        const store = createPlaybackStore();
        const video = createFakeVideo();
        attachSimulated(store, sim, video);
        const margin = frameBoundaryMarginSeconds(fps, tbMs);
        const origin = sim.startSeconds[0];

        // Control: the frame of that position after the margin is the next frame for most of
        // these frames.
        let nextFrameCount = 0;
        for (let k = 0; k + 2 < frameCount; k++) {
          const pausedSeconds = sim.startSeconds[k + 1] - 0.0003 - origin;
          if (Math.floor(((pausedSeconds + margin) * fps.n) / fps.d) === k + 1) {
            nextFrameCount++;
          }
        }
        expect(nextFrameCount).toBeGreaterThan(frameCount / 2);

        for (let k = 0; k + 2 < frameCount; k++) {
          const direction = k > 0 && k % 2 === 1 ? -1 : 1;
          // Playback presents frame k and pauses 0.3 ms before frame k + 1 starts.
          store.getState().play();
          video.currentTime = sim.startSeconds[k + 1] - 0.0003;
          video.seeking = false;
          expect(presentFrameAtPosition(store, sim, video)).toBe(k);
          store.getState().pause();
          expect(store.getState().seekTargetSeconds).toBeNull();

          store.getState().seekNominal(direction);
          expect(presentedIndex(sim.startSeconds, video.currentTime)).toBe(
            k + direction,
          );
          expect(displayedLabel(store, sim)).toBe(frameLabel(fps, k + direction));
          expect(settleOnTarget(store, sim, video)).toBe(k + direction);
        }
      },
    );

    // Without a calibration no frame grid is known. The start of the timeline is not a frame
    // boundary when the audio starts first, so the step moves the position by the nominal
    // interval, as before the grid existed.
    it("without a calibration, steps on an audio-first source advance one real frame each", () => {
      const fps = fps2997;
      const frameCount = Math.floor((SIMULATED_SECONDS * fps.n) / fps.d);
      // The first video frame starts 17 ms after the start of the timeline.
      const startSeconds: number[] = [];
      for (let i = 0; i < frameCount; i++) {
        const numerator = i * fps.d * 1000;
        const quotient = Math.floor(numerator / fps.n);
        const remainder = numerator - quotient * fps.n;
        startSeconds.push(
          (17 + (2 * remainder >= fps.n ? quotient + 1 : quotient)) / 1000,
        );
      }
      const source: PlaybackSource = {
        path: "/media/audio-first.mkv",
        size: 4096,
        mtime: 1724977000,
        videoTimeBase: tbMs,
        videoStartPts: null,
        avgFrameRate: fps,
        rFrameRate: fps,
        approximateDurationSeconds: (frameCount * fps.d) / fps.n,
      };
      const identity = getSourceRevisionKey(source);
      const store = createPlaybackStore();
      const video = createFakeVideo();
      store.getState().attach(source, video);
      video.readyState = 1;
      store.getState().syncReady(identity, video);
      expect(store.getState().calibrationStatus).toBe("unavailable");

      // Control: middle targets on a grid from the start of the timeline repeat or skip a frame
      // for many presses.
      let gridErrors = 0;
      for (let p = 1; p + 1 < frameCount; p++) {
        const before = presentedIndex(startSeconds, ((p - 0.5) * fps.d) / fps.n);
        const after = presentedIndex(startSeconds, ((p + 0.5) * fps.d) / fps.n);
        if (after - before !== 1) {
          gridErrors++;
        }
      }
      expect(gridErrors).toBeGreaterThan(frameCount / 5);

      let previous = presentedIndex(startSeconds, video.currentTime);
      for (let p = 1; p + 1 < frameCount; p++) {
        store.getState().seekNominal(1);
        expect(video.currentTime).toBeCloseTo((p * fps.d) / fps.n, 9);
        const shown = presentedIndex(startSeconds, video.currentTime);
        if (p > 1) {
          expect(shown).toBe(previous + 1);
        }
        previous = shown;
        fireSeeked(store, identity, video);
        expect(store.getState().seekTargetSeconds).toBeNull();
      }
      for (let p = frameCount - 3; p >= 1; p--) {
        store.getState().seekNominal(-1);
        const shown = presentedIndex(startSeconds, video.currentTime);
        expect(shown).toBe(previous - 1);
        previous = shown;
        fireSeeked(store, identity, video);
      }
    });

    /**
     * A calibrated source whose frames start at `ptsTicks` in `timeBase`, with the rates the
     * probe reports. The browser presents the first frame at its PTS.
     */
    function calibratedSourceFromPts(
      ptsTicks: readonly number[],
      timeBase: Rational,
      avgFrameRate: Rational,
      rFrameRate: Rational,
      path: string,
    ): SimulatedSource {
      const anchor = (ptsTicks[0] * timeBase.n) / timeBase.d;
      const startSeconds = ptsTicks.map(
        (ticks) => anchor + ((ticks - ptsTicks[0]) * timeBase.n) / timeBase.d,
      );
      const last = startSeconds[startSeconds.length - 1];
      const source: PlaybackSource = {
        path,
        size: 4096,
        mtime: 1724977000,
        videoTimeBase: timeBase,
        videoStartPts: String(ptsTicks[0]) as Pts,
        avgFrameRate,
        rFrameRate,
        approximateDurationSeconds:
          last - anchor + (avgFrameRate.d / avgFrameRate.n) * 2,
      };
      return { source, identity: getSourceRevisionKey(source), ptsTicks, startSeconds };
    }

    /**
     * Off the frame grid, a step moves the position by the nominal interval. From each real
     * frame start it therefore presents the same frame or the next one, and never skips one.
     */
    function expectRelativeStepsFromEachFrameStart(
      sim: SimulatedSource,
      rate: Rational,
    ): void {
      const store = createPlaybackStore();
      const video = createFakeVideo();
      attachSimulated(store, sim, video);
      const interval = rate.d / rate.n;
      let skipped = 0;
      for (let k = 0; k + 2 < sim.startSeconds.length; k++) {
        goToFrameStart(store, sim, video, k);
        store.getState().seekNominal(1);
        expect(video.currentTime).toBeCloseTo(
          aimed(sim.startSeconds[k] + interval),
          12,
        );
        // The display target is the target itself, counted from the calibrated first frame.
        expect(store.getState().seekTargetSeconds).toBeCloseTo(
          video.currentTime - sim.startSeconds[0],
          12,
        );
        const shown = settleOnTarget(store, sim, video);
        expect(shown === k || shown === k + 1).toBe(true);
        if (shown > k + 1) {
          skipped++;
        }
      }
      expect(skipped).toBe(0);
    }

    /**
     * What single presses from each real frame start would do on the frame grid: round the
     * frame on screen to its nominal frame and aim at the middle of the next one. `wrong`
     * counts the presses that do not present the next frame, and `skipped` the presses that
     * present a later one.
     */
    function gridOutcomes(
      sim: SimulatedSource,
      rate: Rational,
    ): { wrong: number; skipped: number } {
      const origin = sim.startSeconds[0];
      let wrong = 0;
      let skipped = 0;
      for (let k = 0; k + 2 < sim.startSeconds.length; k++) {
        const exact = ((sim.startSeconds[k] - origin) * rate.n) / rate.d;
        const target = origin + ((2 * Math.round(exact) + 3) * rate.d) / (2 * rate.n);
        const shown = presentedIndex(sim.startSeconds, target);
        if (shown !== k + 1) {
          wrong++;
        }
        if (shown > k + 1) {
          skipped++;
        }
      }
      return { wrong, skipped };
    }

    /** PTS of nominal frames `first` to `first + count - 1`, each rounded to the time base. */
    function roundedPts(
      rate: Rational,
      timeBase: Rational,
      first: number,
      count: number,
      keep: (k: number) => boolean = () => true,
    ): number[] {
      const ptsTicks: number[] = [];
      for (let k = first; k < first + count; k++) {
        if (keep(k)) {
          const numerator = k * rate.d * timeBase.d;
          const denominator = rate.n * timeBase.n;
          const quotient = Math.floor(numerator / denominator);
          const remainder = numerator - quotient * denominator;
          ptsTicks.push(2 * remainder >= denominator ? quotient + 1 : quotient);
        }
      }
      return ptsTicks;
    }

    it("at a variable frame rate, a calibrated step keeps the relative target and never skips a frame", () => {
      // A 30 fps stream that drops 5% of its frames at pseudo-random places. The real rate is
      // 30 fps, and the average rate is the kept frames over the duration. The probe reports
      // both, and they differ, so the rate is variable.
      let seed = 12345;
      const random = (): number => {
        seed = (seed * 1103515245 + 12345) % 2147483648;
        return seed / 2147483648;
      };
      const rFrameRate: Rational = { n: 30, d: 1 };
      const ptsTicks = roundedPts(
        rFrameRate,
        tbMs,
        0,
        3000,
        (k) => k === 0 || random() >= 0.05,
      );
      const avgFrameRate: Rational = { n: ptsTicks.length, d: 100 };
      const sim = calibratedSourceFromPts(
        ptsTicks,
        tbMs,
        avgFrameRate,
        rFrameRate,
        "/media/dropped.mkv",
      );
      expect(hasVariableFrameRate(sim.source)).toBe(true);
      // Control: the frame grid of the average rate would skip frames for many presses.
      expect(gridOutcomes(sim, avgFrameRate).skipped).toBeGreaterThan(
        sim.startSeconds.length / 20,
      );

      expectRelativeStepsFromEachFrameStart(sim, avgFrameRate);
    });

    it("on a time base where the frame grid is not exact, a calibrated step keeps the relative target", () => {
      // 29.97 fps at 1/50: each PTS is the nominal start rounded to 20 ms, and the first frame
      // is nominal frame 29, at 0.96 s. Measured from that rounded first PTS, a real start can
      // lie more than half a frame from its nominal start.
      const rate = fps2997;
      const timeBase: Rational = { n: 1, d: 50 };
      expect(isFrameGridExact(rate, timeBase)).toBe(false);
      const sim = calibratedSourceFromPts(
        roundedPts(rate, timeBase, 29, 600),
        timeBase,
        rate,
        rate,
        "/media/coarse.avi",
      );
      expect(hasVariableFrameRate(sim.source)).toBe(false);
      // Control: rounding the frame on screen to the nominal grid would name the wrong frame
      // for many presses.
      expect(gridOutcomes(sim, rate).wrong).toBeGreaterThan(
        sim.startSeconds.length / 20,
      );

      expectRelativeStepsFromEachFrameStart(sim, rate);
    });

    // During playback currentTime can run ahead of the frame that RVFC reported last. A step
    // starts from the frame on screen, so its target can lie behind currentTime, and it must
    // still seek. The rule that a step never moves against its direction applies only to a
    // start position outside the bounds.
    describe("A Step from the Frame on Screen Against currentTime", () => {
      const k = 40;

      function playingOnFrame(
        store: PlaybackStore,
        sim: SimulatedSource,
        video: ReturnType<typeof createFakeVideo>,
        currentTime: number,
      ): void {
        attachSimulated(store, sim, video);
        store.getState().play();
        video.currentTime = sim.startSeconds[k];
        video.seeking = false;
        expect(presentFrameAtPosition(store, sim, video)).toBe(k);
        video.currentTime = currentTime;
        video.seeking = false;
        expect(store.getState().isPlaying).toBe(true);
        expect(store.getState().seekTargetSeconds).toBeNull();
        requestSpy.mockClear();
      }

      it("a step forward seeks to the middle of the next frame when currentTime is past it", () => {
        const fps = fps2997;
        const sim = simulateSource(fps, tbMs, 120);
        const store = createPlaybackStore();
        const video = createFakeVideo();
        const nextMiddle = ((2 * (k + 1) + 1) * fps.d) / (2 * fps.n);
        playingOnFrame(store, sim, video, nextMiddle + 0.005);
        const setsBefore = video.currentTimeSets;

        store.getState().seekNominal(1);
        expect(video.currentTimeSets).toBe(setsBefore + 1);
        expect(video.currentTime).toBeCloseTo(nextMiddle, 12);
        expect(requestSpy).toHaveBeenCalledTimes(1);
        expect(requestSpy).toHaveBeenLastCalledWith(video.currentTime, 1);
        expect(store.getState().isPlaying).toBe(false);
        expect(settleOnTarget(store, sim, video)).toBe(k + 1);
      });

      it("a step back seeks to the middle of the previous frame when currentTime is before it", () => {
        const fps = fps2997;
        const sim = simulateSource(fps, tbMs, 120);
        const store = createPlaybackStore();
        const video = createFakeVideo();
        const previousMiddle = ((2 * (k - 1) + 1) * fps.d) / (2 * fps.n);
        playingOnFrame(store, sim, video, previousMiddle - 0.005);
        const setsBefore = video.currentTimeSets;

        store.getState().seekNominal(-1);
        expect(video.currentTimeSets).toBe(setsBefore + 1);
        expect(video.currentTime).toBeCloseTo(previousMiddle, 12);
        expect(requestSpy).toHaveBeenCalledTimes(1);
        expect(requestSpy).toHaveBeenLastCalledWith(video.currentTime, -1);
        expect(store.getState().isPlaying).toBe(false);
        expect(settleOnTarget(store, sim, video)).toBe(k - 1);
      });
    });

    it("at 29.97 fps, a step back from the middle of the first frame does nothing", () => {
      const fps = fps2997;
      const sim = simulateSource(fps, tbMs, 60);
      const store = createPlaybackStore();
      const video = createFakeVideo();
      attachSimulated(store, sim, video);

      // At the calibrated first frame, a step back is at the edge.
      store.getState().seekNominal(-1);
      expect(video.currentTimeSets).toBe(0);

      // Forward to frame 1, then back to the middle of frame 0.
      store.getState().seekNominal(1);
      expect(settleOnTarget(store, sim, video)).toBe(1);
      store.getState().seekNominal(-1);
      expect(video.currentTime).toBeCloseTo((0.5 * fps.d) / fps.n, 12);
      expect(settleOnTarget(store, sim, video)).toBe(0);
      const presented = store.getState().presentedFrame;
      const setsBefore = video.currentTimeSets;
      requestSpy.mockClear();

      // The clamp pulls each target back to the start of frame 0, the frame on screen. A seek
      // there could bring no frame callback (ADR 022), so the presses do nothing.
      store.getState().seekNominal(-1);
      store.getState().seekNominal(-10);
      expect(video.currentTimeSets).toBe(setsBefore);
      expect(store.getState().presentedFrame).toBe(presented);
      expect(store.getState().seekTargetSeconds).toBeNull();
      expect(requestSpy).not.toHaveBeenCalled();
      expect(canMarkIn("ready", store.getState().presentedFrame, true)).toBe(true);

      // A step forward still moves.
      store.getState().seekNominal(1);
      expect(video.currentTimeSets).toBe(setsBefore + 1);
      expect(settleOnTarget(store, sim, video)).toBe(1);
    });

    it("at 29.97 fps, a step that the end position clamps inside the frame on screen does nothing", () => {
      const fps = fps2997;
      // Sixty frames. The last frame, 59, starts at 1.969 s. The element reports a duration of
      // 1.99 s, which lies inside that frame.
      const sim = simulateSource(fps, tbMs, 60);
      expect(sim.startSeconds[59]).toBe(1.969);
      const store = createPlaybackStore();
      const video = createFakeVideo({ duration: 1.99 });
      attachSimulated(store, sim, video);
      store.getState().syncBrowserDuration(sim.identity, video);
      expect(store.getState().runtimeBrowserDurationSeconds).toBe(1.99);

      // Ten frames from frame 55 pass the end, so the target clamps to the end position, which
      // presents the last frame. The display target is the nominal start of the frame that
      // contains the end position, so the playhead does not move back when that frame arrives.
      goToFrameStart(store, sim, video, 55);
      store.getState().seekNominal(10);
      expect(video.currentTime).toBe(1.99);
      expect(store.getState().seekTargetSeconds).toBe((59 * fps.d) / fps.n);
      expect(displayedLabel(store, sim)).toBe(frameLabel(fps, 59));
      const pendingSeconds = displayedSeconds(store, sim);
      expect(settleOnTarget(store, sim, video)).toBe(59);
      expect(Math.abs(displayedSeconds(store, sim) - pendingSeconds)).toBeLessThan(
        TICK_SECONDS,
      );
      const setsBefore = video.currentTimeSets;
      requestSpy.mockClear();

      store.getState().seekNominal(1);
      expect(video.currentTimeSets).toBe(setsBefore);
      expect(requestSpy).not.toHaveBeenCalled();

      // Back to frame 58, then forward to the middle of the last frame.
      store.getState().seekNominal(-1);
      expect(settleOnTarget(store, sim, video)).toBe(58);
      store.getState().seekNominal(1);
      expect(video.currentTime).toBeCloseTo((59.5 * fps.d) / fps.n, 12);
      expect(settleOnTarget(store, sim, video)).toBe(59);
      const presented = store.getState().presentedFrame;
      const setsAtLast = video.currentTimeSets;
      requestSpy.mockClear();

      // The clamp pulls the target to 1.99 s. That is a different position in the same frame,
      // so the presses do nothing.
      store.getState().seekNominal(1);
      store.getState().seekNominal(10);
      expect(video.currentTimeSets).toBe(setsAtLast);
      expect(store.getState().presentedFrame).toBe(presented);
      expect(store.getState().seekTargetSeconds).toBeNull();
      expect(requestSpy).not.toHaveBeenCalled();
    });

    // At an integer rate with a time base whose ticks divide the interval, each frame starts on
    // its nominal start, so the old target was the start of the next frame. The middle target
    // lies in that same frame.
    it.each([
      { label: "1/25", timeBase: { n: 1, d: 25 } },
      { label: "1/1000", timeBase: { n: 1, d: 1000 } },
      { label: "1/12800", timeBase: { n: 1, d: 12800 } },
    ])(
      "at 25 fps with time base $label, a step presents the same frame as before",
      ({ timeBase }) => {
        const fps: Rational = { n: 25, d: 1 };
        const frameCount = 250;
        const sim = simulateSource(fps, timeBase, frameCount);
        const store = createPlaybackStore();
        const video = createFakeVideo();
        attachSimulated(store, sim, video);

        for (let k = 0; k + 1 < frameCount; k++) {
          goToFrameStart(store, sim, video, k);
          // The old target, (k + 1) / 25, was the nominal start of frame k + 1, and here also
          // its real start.
          expect(sim.startSeconds[k + 1]).toBeCloseTo((k + 1) / 25, 12);

          store.getState().seekNominal(1);
          expect(video.currentTime).toBeCloseTo((k + 1.5) / 25, 12);
          expect(presentedIndex(sim.startSeconds, video.currentTime)).toBe(k + 1);
          // The display target is the nominal start, the position the old step displayed.
          expect(store.getState().seekTargetSeconds).toBeCloseTo((k + 1) / 25, 12);
          expect(displayedLabel(store, sim)).toBe(frameLabel(fps, k + 1));
          expect(settleOnTarget(store, sim, video)).toBe(k + 1);

          if (k > 0) {
            goToFrameStart(store, sim, video, k);
            store.getState().seekNominal(-1);
            expect(video.currentTime).toBeCloseTo((k - 0.5) / 25, 12);
            expect(presentedIndex(sim.startSeconds, video.currentTime)).toBe(k - 1);
            expect(settleOnTarget(store, sim, video)).toBe(k - 1);
          }
        }
      },
    );

    // While the calibration holds, a step displays its target from the calibrated first frame.
    // Without a calibration, the playhead counts from the start of the timeline.
    describe("A Pending Display Target When the Calibration Stops Holding", () => {
      /** Attaches sourceA (25 fps) whose first frame lies 0.08 s after the timeline start. */
      function attachLateFirstFrame(
        store: PlaybackStore,
        video: ReturnType<typeof createFakeVideo>,
      ): void {
        store.getState().attach(sourceA, video);
        video.readyState = 1;
        store.getState().syncReady(identityA, video);
        store.getState().syncPresentedFrame(identityA, 0.08, 1, video);
        expect(store.getState().calibrationStatus).toBe("ready");
      }

      it("moves to the timeline axis when a callback refuses the calibration during the seek", () => {
        const store = createPlaybackStore();
        const video = createFakeVideo();
        attachLateFirstFrame(store, video);

        store.getState().seekNominal(1);
        expect(video.currentTime).toBeCloseTo(0.14, 9);
        expect(store.getState().seekTargetSeconds).toBeCloseTo(0.04, 9);
        expect(video.seeking).toBe(true);

        // A distinct frame that infers the same PTS refuses the calibration (ADR 003) while the
        // seek still runs. The target now counts from the start of the timeline.
        store.getState().syncPresentedFrame(identityA, 0.09, 2, video);
        expect(store.getState().calibrationStatus).toBe("unavailable");
        expect(store.getState().seekTargetSeconds).toBeCloseTo(0.14, 9);

        // The seeked event clears it, as for every seek without a calibration.
        fireSeeked(store, identityA, video);
        expect(store.getState().seekTargetSeconds).toBeNull();
      });

      it("moves to the timeline axis when frame callbacks stop being available during the seek", () => {
        const store = createPlaybackStore();
        const video = createFakeVideo();
        attachLateFirstFrame(store, video);

        store.getState().seekNominal(2);
        expect(video.currentTime).toBeCloseTo(0.18, 9);
        expect(store.getState().seekTargetSeconds).toBeCloseTo(0.08, 9);

        store.getState().syncPresentationUnavailable(identityA, video);
        expect(store.getState().calibrationStatus).toBe("unavailable");
        expect(store.getState().seekTargetSeconds).toBeCloseTo(0.18, 9);
      });

      it("does not write a target when no seek is pending", () => {
        const store = createPlaybackStore();
        const video = createFakeVideo();
        attachLateFirstFrame(store, video);
        expect(store.getState().seekTargetSeconds).toBeNull();

        store.getState().syncPresentationUnavailable(identityA, video);
        expect(store.getState().calibrationStatus).toBe("unavailable");
        expect(store.getState().seekTargetSeconds).toBeNull();
      });
    });

    // A typed frame timecode goes to nominal frame J of the grid with the frame step of
    // seekNominal and an absolute target frame (ADR 022, ADR 028).
    describe("seekToFrameIndex", () => {
      let stopSpy: MockInstance<typeof scrubAudioController.stop>;

      beforeEach(() => {
        stopSpy = vi.spyOn(scrubAudioController, "stop");
      });

      afterEach(() => {
        stopSpy.mockRestore();
      });

      /** Sources on an exact grid: Matroska milliseconds, and fine time bases. */
      const gridCases: {
        label: string;
        fps: Rational;
        timeBase: Rational;
        firstFrame: number;
      }[] = [
        ...matroskaCases.map((entry) => ({ ...entry, timeBase: tbMs })),
        { label: "25 fps, 1/1000", fps: fps25, timeBase: tbMs, firstFrame: 0 },
        {
          label: "24 fps, 1/1000",
          fps: { n: 24, d: 1 },
          timeBase: tbMs,
          firstFrame: 0,
        },
        { label: "25 fps, 1/25", fps: fps25, timeBase: tb25, firstFrame: 0 },
        {
          label: "29.97 fps, 1001/30000",
          fps: fps2997,
          timeBase: tbNtsc,
          firstFrame: 0,
        },
        {
          label: "29.97 fps, 1/30000",
          fps: fps2997,
          timeBase: { n: 1, d: 30000 },
          firstFrame: 0,
        },
        {
          label: "29.97 fps, 1/90000",
          fps: fps2997,
          timeBase: { n: 1, d: 90000 },
          firstFrame: 3,
        },
      ];

      it.each(gridCases)(
        "$label: goes to the middle of each frame, shows its timecode, and presents it",
        ({ fps, timeBase, firstFrame }) => {
          const frameCount = Math.floor((SIMULATED_SECONDS * fps.n) / fps.d);
          const sim = simulateSource(fps, timeBase, frameCount, firstFrame);
          const store = createPlaybackStore();
          const video = createFakeVideo();
          attachSimulated(store, sim, video);

          for (let k = 0; k < frameCount; k++) {
            // A jump from a frame far away, in both directions.
            const from = (k * 37 + 11) % frameCount;
            if (from === k) {
              continue;
            }
            goToFrameStart(store, sim, video, from);
            requestSpy.mockClear();
            stopSpy.mockClear();
            const setsBefore = video.currentTimeSets;

            store.getState().seekToFrameIndex(k);
            expect(video.currentTimeSets).toBe(setsBefore + 1);
            // The middle of nominal frame k, from the calibrated first frame.
            expect(video.currentTime).toBeCloseTo(
              sim.startSeconds[0] + ((2 * k + 1) * fps.d) / (2 * fps.n),
              9,
            );
            expect(presentedIndex(sim.startSeconds, video.currentTime)).toBe(k);
            // The preview shows the typed timecode at once, and a jump sounds no cue.
            expect(displayedLabel(store, sim)).toBe(frameLabel(fps, k));
            expect(requestSpy).not.toHaveBeenCalled();
            expect(stopSpy).toHaveBeenCalled();
            expect(store.getState().presentedFrame).toBeNull();

            expect(settleOnTarget(store, sim, video)).toBe(k);
            expect(store.getState().seekTargetSeconds).toBeNull();
            expect(displayedLabel(store, sim)).toBe(frameLabel(fps, k));
          }
        },
      );

      it("does nothing for the frame on screen while paused", () => {
        const sim = simulateSource(fps2997, tbMs, 300, 2);
        const store = createPlaybackStore();
        const video = createFakeVideo();
        attachSimulated(store, sim, video);
        goToFrameStart(store, sim, video, 40);
        const frameBefore = store.getState().presentedFrame;
        const setsBefore = video.currentTimeSets;

        store.getState().seekToFrameIndex(40);
        expect(video.currentTimeSets).toBe(setsBefore);
        expect(store.getState().presentedFrame).toBe(frameBefore);
        expect(store.getState().seekTargetSeconds).toBeNull();
      });

      /**
       * Settles on frame 40, starts playback, and lets the element play on to `position`
       * without a seek, as playback moves currentTime before the next frame callback.
       */
      function playFromFrame40To(position: (sim: SimulatedSource) => number) {
        const sim = simulateSource(fps2997, tbMs, 300, 2);
        const store = createPlaybackStore();
        const video = createFakeVideo();
        attachSimulated(store, sim, video);
        goToFrameStart(store, sim, video, 40);
        store.getState().play();
        expect(store.getState().isPlaying).toBe(true);
        video.currentTime = position(sim);
        video.seeking = false;
        return { sim, store, video, frameBefore: store.getState().presentedFrame };
      }

      it("only pauses during playback while the element is still in the frame on screen", () => {
        const { sim, store, video, frameBefore } = playFromFrame40To(
          (source) => (source.startSeconds[40] + source.startSeconds[41]) / 2,
        );
        expect(presentedIndex(sim.startSeconds, video.currentTime)).toBe(40);
        const setsBefore = video.currentTimeSets;

        store.getState().seekToFrameIndex(40);
        // The edge rule of ADR 022: no seek onto the frame on screen, which could bring no frame
        // callback, so presentedFrame stays valid and the marks stay enabled.
        expect(store.getState().isPlaying).toBe(false);
        expect(video.currentTimeSets).toBe(setsBefore);
        expect(store.getState().presentedFrame).toBe(frameBefore);
        expect(store.getState().seekTargetSeconds).toBeNull();
      });

      it("seeks back during playback once the element has moved into the next frame", () => {
        const { sim, store, video } = playFromFrame40To(
          (source) => source.startSeconds[41] + 0.001,
        );
        expect(presentedIndex(sim.startSeconds, video.currentTime)).toBe(41);
        const setsBefore = video.currentTimeSets;

        store.getState().seekToFrameIndex(40);
        // Frame 40 is still the frame last reported, but the picture has moved on, so the typed
        // frame is sought: the seek stops playback and goes to the middle of frame 40.
        expect(store.getState().isPlaying).toBe(false);
        expect(video.currentTimeSets).toBe(setsBefore + 1);
        expect(presentedIndex(sim.startSeconds, video.currentTime)).toBe(40);
        expect(displayedLabel(store, sim)).toBe(frameLabel(fps2997, 40));
        expect(settleOnTarget(store, sim, video)).toBe(40);
      });

      it("seeks to the frame behind the one on screen, also when the element is in it", () => {
        const { sim, store, video } = playFromFrame40To(
          (source) => source.startSeconds[41] + 0.001,
        );
        const setsBefore = video.currentTimeSets;

        store.getState().seekToFrameIndex(41);
        // The browser did not report frame 41, so only a seek shows it for sure.
        expect(store.getState().isPlaying).toBe(false);
        expect(video.currentTimeSets).toBe(setsBefore + 1);
        expect(settleOnTarget(store, sim, video)).toBe(41);
      });

      it("keeps the edge rule for a relative step during playback", () => {
        const sim = simulateSource(fps2997, tbMs, 300, 2);
        const store = createPlaybackStore();
        const video = createFakeVideo();
        attachSimulated(store, sim, video);
        goToFrameStart(store, sim, video, 0);
        store.getState().play();
        const setsAtStart = video.currentTimeSets;

        // A step back at the first frame only pauses.
        store.getState().seekNominal(-1);
        expect(store.getState().isPlaying).toBe(false);
        expect(video.currentTimeSets).toBe(setsAtStart);
      });

      it("keeps a pending exact seek to the same frame, and replaces a pending scrub seek", () => {
        const sim = simulateSource(fps25, tbMs, 250);
        const store = createPlaybackStore();
        const video = createFakeVideo({ fastSeek: true });
        attachSimulated(store, sim, video);

        // A pending exact step to frame 10 already goes to the frame.
        goToFrameStart(store, sim, video, 9);
        store.getState().seekNominal(1);
        const setsAfterStep = video.currentTimeSets;
        store.getState().seekToFrameIndex(10);
        expect(video.currentTimeSets).toBe(setsAfterStep);
        expect(displayedLabel(store, sim)).toBe(frameLabel(fps25, 10));
        expect(settleOnTarget(store, sim, video)).toBe(10);

        // A scrub seek inside frame 10 lands on a keyframe, so the same frame still needs an
        // exact seek.
        const tenMiddle = (2 * 10 + 1) / (2 * 25);
        store.getState().seekApproximate(0.41, { scrub: true });
        expect(video.fastSeek).toHaveBeenCalledTimes(1);
        const setsAfterScrub = video.currentTimeSets;
        store.getState().seekToFrameIndex(10);
        fireSeeked(store, sim.identity, video);
        expect(video.currentTimeSets).toBe(setsAfterScrub + 1);
        expect(video.currentTime).toBeCloseTo(tenMiddle, 9);
      });

      it("stops at the end of the source", () => {
        const sim = simulateSource(fps25, tbMs, 250);
        const store = createPlaybackStore();
        const video = createFakeVideo();
        attachSimulated(store, sim, video);

        store.getState().seekToFrameIndex(10_000);
        expect(video.currentTime).toBe(10);
        expect(presentedIndex(sim.startSeconds, video.currentTime)).toBe(249);
      });

      it("does nothing off the grid, without a calibration, or for an index that is not a frame", () => {
        // 1/24 at 23.976 fps: one tick is almost a whole frame.
        const coarse = simulateSource(fps23976, { n: 1, d: 24 }, 240);
        const store = createPlaybackStore();
        const video = createFakeVideo();
        attachSimulated(store, coarse, video);
        store.getState().seekToFrameIndex(50);
        expect(video.currentTimeSets).toBe(0);

        const noStart = createPlaybackStore();
        const noStartVideo = createFakeVideo({ readyState: 1 });
        noStart.getState().attach({ ...sourceA, videoStartPts: null }, noStartVideo);
        expect(noStart.getState().calibrationStatus).toBe("unavailable");
        noStart.getState().seekToFrameIndex(5);
        expect(noStartVideo.currentTimeSets).toBe(0);

        const exact = simulateSource(fps25, tbMs, 250);
        const exactStore = createPlaybackStore();
        const exactVideo = createFakeVideo();
        attachSimulated(exactStore, exact, exactVideo);
        for (const index of [-1, 1.5, Number.NaN, Number.POSITIVE_INFINITY, 2 ** 53]) {
          exactStore.getState().seekToFrameIndex(index);
        }
        expect(exactVideo.currentTimeSets).toBe(0);
      });

      it("is deferred while the calibration is open, and runs on the grid at the anchor", () => {
        const sim = simulateSource(fps2997, tbMs, 300, 2);
        const store = createPlaybackStore();
        const video = createFakeVideo();
        store.getState().attach(sim.source, video);
        video.readyState = 1;
        store.getState().syncReady(sim.identity, video);
        expect(store.getState().calibrationStatus).toBe("calibrating");

        store.getState().seekToFrameIndex(100);
        expect(video.currentTimeSets).toBe(0);
        expect(store.getState().hasDeferredNavigation).toBe(true);
        expect(displayedLabel(store, sim)).toBe(frameLabel(fps2997, 100));

        // A step after it adds to it, one frame for each press (ADR 021).
        store.getState().seekNominal(2);
        expect(displayedLabel(store, sim)).toBe(frameLabel(fps2997, 102));

        // The first frame takes the anchor, and one seek goes to the middle of frame 102.
        store
          .getState()
          .syncPresentedFrame(sim.identity, sim.startSeconds[0], 1, video);
        expect(store.getState().calibrationStatus).toBe("ready");
        expect(store.getState().hasDeferredNavigation).toBe(false);
        expect(video.currentTimeSets).toBe(1);
        expect(presentedIndex(sim.startSeconds, video.currentTime)).toBe(102);
        expect(displayedLabel(store, sim)).toBe(frameLabel(fps2997, 102));
        expect(settleOnTarget(store, sim, video)).toBe(102);
      });

      it("is replaced by a later seek while the calibration is open", () => {
        const sim = simulateSource(fps25, tbMs, 250);
        const store = createPlaybackStore();
        const video = createFakeVideo();
        store.getState().attach(sim.source, video);
        video.readyState = 1;
        store.getState().syncReady(sim.identity, video);

        store.getState().seekToFrameIndex(100);
        store.getState().seekToPts(String(sim.ptsTicks[30]) as Pts);
        store
          .getState()
          .syncPresentedFrame(sim.identity, sim.startSeconds[0], 1, video);
        expect(video.currentTimeSets).toBe(1);
        expect(video.currentTime).toBe(aimed(sim.startSeconds[30]));
      });

      it("runs on the approximate path when the calibration becomes unavailable", () => {
        const sim = simulateSource(fps25, tbMs, 250);
        const store = createPlaybackStore();
        const video = createFakeVideo();
        store.getState().attach(sim.source, video);
        video.readyState = 1;
        store.getState().syncReady(sim.identity, video);

        store.getState().seekToFrameIndex(100);
        store.getState().syncPresentationUnavailable(sim.identity, video);
        expect(store.getState().calibrationStatus).toBe("unavailable");
        // The first frame and 100 steps from it, on the browser timeline.
        expect(video.currentTimeSets).toBe(1);
        expect(video.currentTime).toBeCloseTo(4, 9);
        expect(store.getState().seekTargetSeconds).toBeCloseTo(4, 9);
      });
    });
  });

  // A navigation that arrives while the calibration anchor is open waits for the anchor, so the
  // element never moves before the first frame callback and the attachment still calibrates
  // (ADR 003). The display target shows where the request goes (ADR 022), the steps add up to
  // one step for each press (ADR 021), and the request runs once when the calibration settles.
  describe("Navigation Deferred During Calibration", () => {
    let requestSpy: MockInstance<typeof scrubAudioController.request>;

    beforeEach(() => {
      requestSpy = vi.spyOn(scrubAudioController, "request");
    });

    afterEach(() => {
      requestSpy.mockRestore();
    });

    /** Loads the metadata of the source, which is before the first frame callback. */
    function attachCalibrating(
      store: PlaybackStore,
      video: ReturnType<typeof createFakeVideo>,
      source: PlaybackSource = sourceA,
    ): void {
      store.getState().attach(source, video);
      video.readyState = 1;
      store.getState().syncReady(getSourceRevisionKey(source), video);
      store.getState().syncBrowserDuration(getSourceRevisionKey(source), video);
      expect(store.getState().calibrationStatus).toBe("calibrating");
    }

    function displayed(store: PlaybackStore, source: PlaybackSource = sourceA): number {
      return getDisplayedElapsedSeconds(
        store.getState(),
        source.videoStartPts,
        source.videoTimeBase,
      );
    }

    function canMarkNow(store: PlaybackStore): boolean {
      const state = store.getState();
      return canMarkIn(state.calibrationStatus, state.presentedFrame, true);
    }

    it("requests no cue for a held step that it defers, and the step at the anchor requests one (ADR 019)", () => {
      const store = createPlaybackStore();
      const video = createFakeVideo();
      attachCalibrating(store, video);
      const stopSpy = vi.spyOn(scrubAudioController, "stop");
      try {
        store.getState().seekNominal(3);
        store.getState().seekNominal(1, { held: true });
        store.getState().seekNominal(-1, { held: true });
        store.getState().seekNominal(-1, { held: true });
        expect(video.currentTimeSets).toBe(0);
        expect(displayed(store)).toBeCloseTo(0.08, 9);
        expect(requestSpy).not.toHaveBeenCalled();
        expect(stopSpy).not.toHaveBeenCalled();

        // The net step of 2 frames runs once at the anchor. It is not held, so it requests the
        // cue, which no element plays yet.
        store.getState().syncPresentedFrame(identityA, 0, 1, video);
        expect(video.currentTimeSets).toBe(1);
        expect(requestSpy).toHaveBeenCalledExactlyOnceWith(video.currentTime, 1);
      } finally {
        stopSpy.mockRestore();
      }
    });

    it("defers a step, shows its target, and runs it once on the frame grid at the anchor", () => {
      const store = createPlaybackStore();
      const video = createFakeVideo();
      attachCalibrating(store, video);
      const pauseCallsBefore = video.pauseCalls;

      store.getState().seekNominal(1);

      // The element stays where the anchor expects it, and the step stops playback as a seek does
      expect(video.currentTimeSets).toBe(0);
      expect(video.pauseCalls).toBe(pauseCallsBefore + 1);
      expect(store.getState().isPlaying).toBe(false);
      // The playhead goes to frame 1 at once, and no frame is confirmed
      expect(store.getState().seekTargetSeconds).toBeCloseTo(0.04, 9);
      expect(displayed(store)).toBeCloseTo(0.04, 9);
      expect(store.getState().presentedFrame).toBeNull();
      expect(canMarkNow(store)).toBe(false);
      // No cue before the step runs
      expect(requestSpy).not.toHaveBeenCalled();

      // The first callback reports the first frame, which anchors videoStartPts
      store.getState().syncPresentedFrame(identityA, 0, 1, video);
      expect(store.getState().calibrationStatus).toBe("ready");

      // The step runs once, to the middle of frame 1, and requests the cue once from the same
      // target. No scrub audio element is mounted before the calibration settles, so that
      // request makes no sound (ADR 019).
      expect(video.currentTimeSets).toBe(1);
      expect(video.currentTime).toBeCloseTo(0.06, 9);
      expect(requestSpy).toHaveBeenCalledTimes(1);
      expect(requestSpy).toHaveBeenCalledWith(video.currentTime, 1);
      // The playhead does not move, and the marks wait for the frame of the step (ADR 003)
      expect(store.getState().seekTargetSeconds).toBeCloseTo(0.04, 9);
      expect(store.getState().presentedFrame).toBeNull();
      expect(canMarkNow(store)).toBe(false);

      fireSeeked(store, identityA, video);
      store.getState().syncPresentedFrame(identityA, 0.04, 2, video);
      expect(store.getState().presentedFrame?.inferredSourcePts).toBe("1");
      expect(store.getState().seekTargetSeconds).toBeNull();
      expect(canMarkNow(store)).toBe(true);
    });

    it.each([
      [
        "frame callbacks are not available",
        (store: PlaybackStore, video: PlaybackMediaElement) =>
          store.getState().syncPresentationUnavailable(identityA, video),
      ],
      [
        "the first callback reports no usable time",
        (store: PlaybackStore, video: PlaybackMediaElement) =>
          store.getState().syncPresentedFrame(identityA, Number.NaN, 1, video),
      ],
    ])(
      "runs a deferred step on the approximate path when %s",
      (_reason, makeUnavailable) => {
        const store = createPlaybackStore();
        const video = createFakeVideo();
        attachCalibrating(store, video);

        store.getState().seekNominal(1);
        expect(video.currentTimeSets).toBe(0);
        expect(store.getState().seekTargetSeconds).toBeCloseTo(0.04, 9);

        makeUnavailable(store, video);
        expect(store.getState().calibrationStatus).toBe("unavailable");

        // One nominal interval from the position of the element, and one cue request
        expect(video.currentTimeSets).toBe(1);
        expect(video.currentTime).toBeCloseTo(0.04, 9);
        expect(requestSpy).toHaveBeenCalledTimes(1);
        expect(requestSpy).toHaveBeenCalledWith(video.currentTime, 1);
        expect(store.getState().seekTargetSeconds).toBeCloseTo(0.04, 9);
        expect(canMarkNow(store)).toBe(false);

        // The seeked event settles the approximate path
        fireSeeked(store, identityA, video);
        expect(store.getState().seekTargetSeconds).toBeNull();
      },
    );

    it("adds several steps into one seek and one cue request, one frame for each press", () => {
      const store = createPlaybackStore();
      const video = createFakeVideo();
      attachCalibrating(store, video);

      // A held key: three presses forward, one back, one forward
      store.getState().seekNominal(1);
      store.getState().seekNominal(1);
      store.getState().seekNominal(1);
      expect(store.getState().seekTargetSeconds).toBeCloseTo(0.12, 9);
      store.getState().seekNominal(-1);
      expect(store.getState().seekTargetSeconds).toBeCloseTo(0.08, 9);
      store.getState().seekNominal(1);
      expect(store.getState().seekTargetSeconds).toBeCloseTo(0.12, 9);
      expect(video.currentTimeSets).toBe(0);
      expect(requestSpy).not.toHaveBeenCalled();

      store.getState().syncPresentedFrame(identityA, 0, 1, video);

      expect(video.currentTimeSets).toBe(1);
      expect(video.currentTime).toBeCloseTo(0.14, 9);
      expect(requestSpy).toHaveBeenCalledTimes(1);
      expect(requestSpy).toHaveBeenCalledWith(video.currentTime, 1);
      expect(store.getState().seekTargetSeconds).toBeCloseTo(0.12, 9);

      fireSeeked(store, identityA, video);
      store.getState().syncPresentedFrame(identityA, 0.12, 2, video);
      expect(store.getState().presentedFrame?.inferredSourcePts).toBe("3");
    });

    it("adds a ten-frame step as ten frames", () => {
      const store = createPlaybackStore();
      const video = createFakeVideo();
      attachCalibrating(store, video);

      store.getState().seekNominal(10);
      store.getState().seekNominal(1);
      expect(store.getState().seekTargetSeconds).toBeCloseTo(0.44, 9);

      store.getState().syncPresentedFrame(identityA, 0, 1, video);
      expect(video.currentTime).toBeCloseTo(0.46, 9);
      expect(requestSpy).toHaveBeenCalledTimes(1);
    });

    it("treats a step back at the start as an edge press that does not take the next step", () => {
      const store = createPlaybackStore();
      const video = createFakeVideo();
      attachCalibrating(store, video);
      const pauseCallsBefore = video.pauseCalls;

      // No frame precedes the first one, so the press moves nothing (ADR 022)
      store.getState().seekNominal(-1);
      expect(video.pauseCalls).toBe(pauseCallsBefore);
      expect(store.getState().seekTargetSeconds).toBeNull();

      store.getState().seekNominal(1);
      expect(store.getState().seekTargetSeconds).toBeCloseTo(0.04, 9);

      store.getState().syncPresentedFrame(identityA, 0, 1, video);
      expect(video.currentTime).toBeCloseTo(0.06, 9);
    });

    it("clears the deferred request when the steps return to the start", () => {
      const store = createPlaybackStore();
      const video = createFakeVideo();
      attachCalibrating(store, video);

      store.getState().seekNominal(2);
      store.getState().seekNominal(-5);
      expect(store.getState().seekTargetSeconds).toBeNull();

      store.getState().syncPresentedFrame(identityA, 0, 1, video);
      expect(video.currentTimeSets).toBe(0);
      expect(requestSpy).not.toHaveBeenCalled();
      expect(store.getState().presentedFrame?.inferredSourcePts).toBe("0");
      expect(canMarkNow(store)).toBe(true);
    });

    it("stops the deferred steps at the frame that contains the end of the source", () => {
      const shortSource: PlaybackSource = {
        ...sourceA,
        path: "/media/short.mp4",
        approximateDurationSeconds: 0.1,
      };
      const store = createPlaybackStore();
      const video = createFakeVideo();
      attachCalibrating(store, video, shortSource);

      // The end, 0.1 s, lies in frame 2
      store.getState().seekNominal(5);
      expect(store.getState().seekTargetSeconds).toBeCloseTo(0.08, 9);
      // A press past it is an edge press, so the step back after it reaches frame 1
      store.getState().seekNominal(1);
      expect(store.getState().seekTargetSeconds).toBeCloseTo(0.08, 9);
      store.getState().seekNominal(-1);
      expect(store.getState().seekTargetSeconds).toBeCloseTo(0.04, 9);

      store
        .getState()
        .syncPresentedFrame(getSourceRevisionKey(shortSource), 0, 1, video);
      expect(video.currentTime).toBeCloseTo(0.06, 9);
    });

    it.each([
      [
        "an approximate seek to 0",
        (store: PlaybackStore) => store.getState().seekApproximate(0),
      ],
      [
        "a seek to videoStartPts",
        (store: PlaybackStore) => store.getState().seekToPts("0" as Pts),
      ],
    ])(
      "keeps the anchor frame on screen after %s during calibration",
      (_name, seekToStart) => {
        const store = createPlaybackStore();
        const video = createFakeVideo();
        attachCalibrating(store, video);

        // The seek to the start is the latest request, so it replaces the steps
        store.getState().seekNominal(3);
        seekToStart(store);
        expect(store.getState().seekTargetSeconds).toBe(0);
        expect(store.getState().error).toBeNull();

        store.getState().syncPresentedFrame(identityA, 0, 1, video);

        // The anchor frame is the frame the seek asks for, so nothing moves, and that frame
        // stays confirmed for Mark In
        expect(store.getState().calibrationStatus).toBe("ready");
        expect(video.currentTimeSets).toBe(0);
        expect(requestSpy).not.toHaveBeenCalled();
        expect(store.getState().presentedFrame?.inferredSourcePts).toBe("0");
        expect(store.getState().seekTargetSeconds).toBeNull();
        expect(canMarkNow(store)).toBe(true);
      },
    );

    it("counts a step after a seek to the start from the anchor frame", () => {
      const store = createPlaybackStore();
      const video = createFakeVideo();
      attachCalibrating(store, video);

      store.getState().seekApproximate(0);
      store.getState().seekNominal(1);
      expect(store.getState().seekTargetSeconds).toBeCloseTo(0.04, 9);

      store.getState().syncPresentedFrame(identityA, 0, 1, video);
      expect(video.currentTimeSets).toBe(1);
      expect(video.currentTime).toBeCloseTo(0.06, 9);
      expect(requestSpy).toHaveBeenCalledTimes(1);
    });

    it("runs a deferred seek to the start on the approximate path when the calibration fails", () => {
      const store = createPlaybackStore();
      const video = createFakeVideo();
      attachCalibrating(store, video);

      store.getState().seekApproximate(0);
      store.getState().syncPresentationUnavailable(identityA, video);

      expect(video.currentTimeSets).toBe(1);
      expect(video.currentTime).toBe(0);
      expect(store.getState().seekTargetSeconds).toBe(0);
      fireSeeked(store, identityA, video);
      expect(store.getState().seekTargetSeconds).toBeNull();
    });

    it("runs the latest deferred approximate seek once at the anchor", () => {
      const store = createPlaybackStore();
      const video = createFakeVideo({ duration: 600 });
      attachCalibrating(store, video);

      store.getState().seekApproximate(3);
      store.getState().seekApproximate(5, { scrub: true });
      store.getState().seekApproximate(7);
      expect(store.getState().seekTargetSeconds).toBe(7);
      expect(video.currentTimeSets).toBe(0);

      store.getState().syncPresentedFrame(identityA, 0, 1, video);
      expect(video.currentTimeSets).toBe(1);
      expect(video.currentTime).toBe(aimed(7));
      expect(store.getState().seekTargetSeconds).toBe(7);
      expect(store.getState().presentedFrame).toBeNull();

      store.getState().syncPresentedFrame(identityA, 7, 2, video);
      expect(store.getState().presentedFrame?.inferredSourcePts).toBe("175");
    });

    it("runs a deferred scrub sample as a scrub seek, so the drag goes on from a keyframe", () => {
      const store = createPlaybackStore();
      const video = createFakeVideo({ duration: 600, fastSeek: true });
      attachCalibrating(store, video);

      store.getState().seekApproximate(5, { scrub: true });
      expect(video.fastSeek).not.toHaveBeenCalled();

      store.getState().syncPresentedFrame(identityA, 0, 1, video);
      expect(video.fastSeek).toHaveBeenCalledTimes(1);
      expect(video.fastSeek).toHaveBeenCalledWith(aimed(5));
      expect(video.currentTimeSets).toBe(0);
    });

    it("clamps the display target of a deferred approximate seek to the browser duration", () => {
      const store = createPlaybackStore();
      const video = createFakeVideo({ duration: 8 });
      attachCalibrating(store, video);

      store.getState().seekApproximate(100);
      expect(store.getState().seekTargetSeconds).toBe(8);
    });

    describe("A Deferred seekToPts", () => {
      /** Loads sourceB on a browser timeline that starts at 1.5 s. */
      function attachSourceBAtOrigin(
        store: PlaybackStore,
        video: ReturnType<typeof createFakeVideo>,
      ): void {
        store.getState().attach(sourceB, video);
        video.readyState = 1;
        video.currentTime = 1.5;
        video.seeking = false;
        store.getState().syncReady(identityB, video);
        expect(store.getState().calibrationStatus).toBe("calibrating");
      }

      // sourceB: time base 1001/30000, videoStartPts 1000. PTS 1300 lies 300 ticks, 10.01 s,
      // after the first frame.
      it("runs on the calibrated mapping at the anchor", () => {
        const store = createPlaybackStore();
        const video = createFakeVideo();
        attachSourceBAtOrigin(store, video);
        const setsBefore = video.currentTimeSets;

        store.getState().seekToPts("1300" as Pts);
        expect(video.currentTimeSets).toBe(setsBefore);
        expect(store.getState().seekTargetSeconds).toBeCloseTo(10.01, 9);

        store.getState().syncPresentedFrame(identityB, 1.5, 1, video);
        expect(store.getState().calibrationStatus).toBe("ready");
        expect(video.currentTimeSets).toBe(setsBefore + 1);
        expect(video.currentTime).toBeCloseTo(aimed(11.51), 9);

        store.getState().syncPresentedFrame(identityB, video.currentTime, 2, video);
        expect(store.getState().presentedFrame?.inferredSourcePts).toBe("1300");
      });

      it("runs on the approximate clock when the calibration fails", () => {
        const store = createPlaybackStore();
        const video = createFakeVideo();
        attachSourceBAtOrigin(store, video);
        const setsBefore = video.currentTimeSets;

        store.getState().seekToPts("1300" as Pts);
        store.getState().syncPresentationUnavailable(identityB, video);

        // The elapsed time goes on the start of the browser timeline, and no error shows
        expect(video.currentTimeSets).toBe(setsBefore + 1);
        expect(video.currentTime).toBeCloseTo(11.51, 9);
        expect(store.getState().error).toBeNull();
        expect(store.getState().seekTargetSeconds).toBeCloseTo(10.01, 9);
      });

      it("drops the deferred request when it fails", () => {
        const store = createPlaybackStore();
        const video = createFakeVideo();
        attachSourceBAtOrigin(store, video);
        const setsBefore = video.currentTimeSets;

        store.getState().seekNominal(1);
        store.getState().seekToPts("+5" as Pts);
        expect(store.getState().error).toBe("seekFailed");
        expect(store.getState().seekTargetSeconds).toBeNull();

        store.getState().syncPresentedFrame(identityB, 1.5, 1, video);
        expect(store.getState().calibrationStatus).toBe("ready");
        expect(video.currentTimeSets).toBe(setsBefore);
        expect(requestSpy).not.toHaveBeenCalled();
      });
    });

    it("counts deferred steps from a deferred seek, and gives the element one seek", () => {
      const store = createPlaybackStore();
      const video = createFakeVideo({ duration: 600, fastSeek: true });
      attachCalibrating(store, video);

      store.getState().seekApproximate(2);
      store.getState().seekNominal(2);
      // The nominal start of frame 52 on the frame grid
      expect(store.getState().seekTargetSeconds).toBeCloseTo(2.08, 9);

      store.getState().syncPresentedFrame(identityA, 0, 1, video);

      // The step counts from the seek target, and the element receives only the step: one
      // seek, to the middle of frame 52
      expect(video.currentTimeSets).toBe(1);
      expect(video.fastSeek).not.toHaveBeenCalled();
      expect(video.currentTime).toBeCloseTo(2.1, 9);
      expect(store.getState().seekTargetSeconds).toBeCloseTo(2.08, 9);
      expect(requestSpy).toHaveBeenCalledTimes(1);
      expect(requestSpy).toHaveBeenCalledWith(video.currentTime, 1);

      // The seeked event of that seek starts nothing more
      fireSeeked(store, identityA, video);
      expect(video.currentTimeSets).toBe(1);
      store.getState().syncPresentedFrame(identityA, 2.08, 2, video);
      expect(store.getState().presentedFrame?.inferredSourcePts).toBe("52");
      expect(store.getState().seekTargetSeconds).toBeNull();
    });

    it("runs the seek alone when the step after it cannot move from its target", () => {
      const store = createPlaybackStore();
      const video = createFakeVideo({ duration: 10 });
      attachCalibrating(store, video);

      // A click just before the end and one step. Counted from the start of the timeline, the
      // step reaches the frame that contains the end.
      store.getState().seekApproximate(9.98);
      store.getState().seekNominal(1);
      expect(store.getState().seekTargetSeconds).toBeCloseTo(10, 9);

      // The audio leads by 0.5 s, so on the calibrated axis the click lies past the end that
      // the element reports, and the step there is an edge press. The click runs alone, as one
      // seek to its PTS.
      store.getState().syncPresentedFrame(identityA, 0.5, 1, video);
      expect(store.getState().calibrationStatus).toBe("ready");
      expect(video.currentTimeSets).toBe(1);
      expect(video.currentTime).toBeCloseTo(aimed(10.5), 9);
      expect(store.getState().seekTargetSeconds).toBeCloseTo(10, 9);
      expect(requestSpy).not.toHaveBeenCalled();
    });

    it("shows the relative target of a deferred step on a source off the frame grid", () => {
      const variableSource: PlaybackSource = {
        ...sourceA,
        path: "/media/variable.mp4",
        rFrameRate: { n: 50, d: 1 },
      };
      const gridStore = createPlaybackStore();
      attachCalibrating(gridStore, createFakeVideo({ duration: 600 }));
      const variableStore = createPlaybackStore();
      attachCalibrating(
        variableStore,
        createFakeVideo({ duration: 600 }),
        variableSource,
      );

      for (const store of [gridStore, variableStore]) {
        store.getState().seekApproximate(0.05);
        store.getState().seekNominal(1);
      }

      // On the grid, the nominal start of frame 2. Off it, 0.05 s plus one interval.
      expect(gridStore.getState().seekTargetSeconds).toBeCloseTo(0.08, 9);
      expect(variableStore.getState().seekTargetSeconds).toBeCloseTo(0.09, 9);
    });

    it("counts a deferred step from the calibrated first frame when it lies after the timeline start", () => {
      const store = createPlaybackStore();
      const video = createFakeVideo();
      attachCalibrating(store, video);

      store.getState().seekNominal(1);
      expect(store.getState().seekTargetSeconds).toBeCloseTo(0.04, 9);

      // The audio starts before the video, so the first frame is at 0.5 s
      store.getState().syncPresentedFrame(identityA, 0.5, 1, video);
      expect(store.getState().calibrationStatus).toBe("ready");
      expect(video.currentTime).toBeCloseTo(0.56, 9);
      expect(store.getState().seekTargetSeconds).toBeCloseTo(0.04, 9);
    });

    it("keeps the deferred target through a seeked event that it did not cause", () => {
      const store = createPlaybackStore();
      const video = createFakeVideo();
      attachCalibrating(store, video);

      store.getState().seekNominal(1);
      fireSeeked(store, identityA, video);
      expect(store.getState().seekTargetSeconds).toBeCloseTo(0.04, 9);

      store.getState().syncPresentedFrame(identityA, 0, 1, video);
      expect(video.currentTime).toBeCloseTo(0.06, 9);
    });

    it("drops the deferred request on a source change", () => {
      const store = createPlaybackStore();
      const video = createFakeVideo();
      attachCalibrating(store, video);
      store.getState().seekNominal(2);
      expect(store.getState().seekTargetSeconds).toBeCloseTo(0.08, 9);

      const videoB = createFakeVideo();
      store.getState().attach(sourceB, videoB);
      expect(store.getState().seekTargetSeconds).toBeNull();
      videoB.readyState = 1;
      store.getState().syncReady(identityB, videoB);

      store.getState().syncPresentedFrame(identityB, 0, 1, videoB);
      expect(store.getState().calibrationStatus).toBe("ready");
      expect(videoB.currentTimeSets).toBe(0);
      expect(video.currentTimeSets).toBe(0);
      expect(requestSpy).not.toHaveBeenCalled();
    });

    it.each([
      [
        "a detach",
        (store: PlaybackStore, video: ReturnType<typeof createFakeVideo>) => {
          store.getState().detach(identityA, video);
          store.getState().attach(sourceA, video);
        },
      ],
      [
        "a reset",
        (store: PlaybackStore, video: ReturnType<typeof createFakeVideo>) => {
          store.getState().reset();
          store.getState().attach(sourceA, video);
        },
      ],
      [
        "a loss of readiness",
        (store: PlaybackStore, video: ReturnType<typeof createFakeVideo>) => {
          store.getState().syncUnready(identityA, video);
        },
      ],
    ])("drops the deferred request on %s", (_name, drop) => {
      const store = createPlaybackStore();
      const video = createFakeVideo();
      attachCalibrating(store, video);
      store.getState().seekNominal(2);

      drop(store, video);
      expect(store.getState().seekTargetSeconds).toBeNull();
      expect(store.getState().calibrationStatus).toBe("calibrating");

      store.getState().syncReady(identityA, video);
      store.getState().syncPresentedFrame(identityA, 0, 1, video);
      expect(store.getState().calibrationStatus).toBe("ready");
      expect(video.currentTimeSets).toBe(0);
      expect(requestSpy).not.toHaveBeenCalled();
    });

    it("drops the deferred request on the playback toggle and plays from the start", async () => {
      const store = createPlaybackStore();
      const video = createFakeVideo();
      attachCalibrating(store, video);
      store.getState().seekNominal(2);
      expect(store.getState().seekTargetSeconds).toBeCloseTo(0.08, 9);

      store.getState().togglePlayback();
      await flushAsync();

      // play calls the element at once and does not seek it before the anchor
      expect(video.playCalls).toBe(1);
      expect(video.currentTimeSets).toBe(0);
      expect(store.getState().isPlaying).toBe(true);
      expect(store.getState().seekTargetSeconds).toBeNull();

      // The first frame of the playback anchors the calibration, and the step does not run
      store.getState().syncPresentedFrame(identityA, 0, 1, video);
      expect(store.getState().calibrationStatus).toBe("ready");
      expect(store.getState().presentedFrame?.inferredSourcePts).toBe("0");
      expect(video.currentTimeSets).toBe(0);
      expect(requestSpy).not.toHaveBeenCalled();
      expect(store.getState().isPlaying).toBe(true);

      store.getState().togglePlayback();
      expect(store.getState().isPlaying).toBe(false);
    });

    it("pauses playback for a step during calibration and defers the step", () => {
      const store = createPlaybackStore();
      const video = createFakeVideo();
      attachCalibrating(store, video);
      store.getState().togglePlayback();
      expect(store.getState().isPlaying).toBe(true);
      const pauseCallsBefore = video.pauseCalls;

      store.getState().seekNominal(1);
      expect(video.pauseCalls).toBe(pauseCallsBefore + 1);
      expect(store.getState().isPlaying).toBe(false);
      expect(video.currentTimeSets).toBe(0);
      expect(store.getState().seekTargetSeconds).toBeCloseTo(0.04, 9);
    });

    it("pauses playback for an edge press during calibration", () => {
      const store = createPlaybackStore();
      const video = createFakeVideo();
      attachCalibrating(store, video);
      store.getState().togglePlayback();
      expect(store.getState().isPlaying).toBe(true);

      store.getState().seekNominal(-1);
      expect(store.getState().isPlaying).toBe(false);
      expect(video.currentTimeSets).toBe(0);
      expect(store.getState().seekTargetSeconds).toBeNull();
    });

    it("defers nothing on a source whose calibration is unavailable from the attach", () => {
      const store = createPlaybackStore();
      const video = createFakeVideo();
      const noStartSource: PlaybackSource = {
        ...sourceA,
        path: "/media/no-start.mp4",
        videoStartPts: null,
      };
      store.getState().attach(noStartSource, video);
      video.readyState = 1;
      store.getState().syncReady(getSourceRevisionKey(noStartSource), video);
      expect(store.getState().calibrationStatus).toBe("unavailable");

      store.getState().seekNominal(1);
      expect(video.currentTimeSets).toBe(1);
      expect(video.currentTime).toBeCloseTo(0.04, 9);
      expect(requestSpy).toHaveBeenCalledTimes(1);
    });

    describe("A Deferred Ruler Position When the Audio Leads", () => {
      // The first video frame is presented 0.5 s after the start of the browser timeline. The
      // ruler of a calibrated source counts from that frame, so a deferred click must land
      // where the same click lands after the anchor.
      const LEAD = 0.5;

      it("runs a deferred click at the PTS that the same ruler position names", () => {
        const store = createPlaybackStore();
        const video = createFakeVideo({ duration: 600 });
        attachCalibrating(store, video);

        store.getState().seekApproximate(3);
        expect(store.getState().seekTargetSeconds).toBe(3);

        store.getState().syncPresentedFrame(identityA, LEAD, 1, video);
        expect(store.getState().calibrationStatus).toBe("ready");

        // PTS 75 is 3 s after the calibrated first frame. The playhead does not move back.
        expect(video.currentTimeSets).toBe(1);
        expect(video.currentTime).toBeCloseTo(aimed(LEAD + 3), 9);
        expect(store.getState().seekTargetSeconds).toBeCloseTo(3, 9);

        fireSeeked(store, identityA, video);
        store.getState().syncPresentedFrame(identityA, LEAD + 3, 2, video);
        expect(store.getState().presentedFrame?.inferredSourcePts).toBe("75");
      });

      it("counts the steps after a deferred click from that PTS, so they do not jump", () => {
        const store = createPlaybackStore();
        const video = createFakeVideo({ duration: 600 });
        attachCalibrating(store, video);

        store.getState().seekApproximate(2);
        store.getState().seekNominal(2);
        expect(store.getState().seekTargetSeconds).toBeCloseTo(2.08, 9);

        store.getState().syncPresentedFrame(identityA, LEAD, 1, video);

        // One seek to the middle of frame 52 on the calibrated grid, and the playhead stays
        expect(video.currentTimeSets).toBe(1);
        expect(video.currentTime).toBeCloseTo(LEAD + 2.1, 9);
        expect(store.getState().seekTargetSeconds).toBeCloseTo(2.08, 9);

        fireSeeked(store, identityA, video);
        store.getState().syncPresentedFrame(identityA, LEAD + 2.08, 2, video);
        expect(store.getState().presentedFrame?.inferredSourcePts).toBe("52");
      });

      it("drops a deferred click at 0, whose frame is the anchor on screen", () => {
        const store = createPlaybackStore();
        const video = createFakeVideo({ duration: 600 });
        attachCalibrating(store, video);

        store.getState().seekApproximate(0);
        store.getState().syncPresentedFrame(identityA, LEAD, 1, video);

        expect(video.currentTimeSets).toBe(0);
        expect(store.getState().presentedFrame?.inferredSourcePts).toBe("0");
        expect(canMarkNow(store)).toBe(true);
      });

      it("keeps a deferred click on the browser timeline when the calibration fails", () => {
        const store = createPlaybackStore();
        const video = createFakeVideo({ duration: 600 });
        attachCalibrating(store, video);

        store.getState().seekApproximate(3);
        store.getState().syncPresentationUnavailable(identityA, video);

        expect(video.currentTimeSets).toBe(1);
        expect(video.currentTime).toBe(3);
        expect(store.getState().seekTargetSeconds).toBe(3);
      });
    });

    describe("A Deferred Seek Into the Frame on Screen", () => {
      // 25 fps on a time base of 1/90000: one frame is 3600 ticks, so a target can lie inside
      // frame 0 without being videoStartPts.
      const fineSource: PlaybackSource = {
        ...sourceA,
        path: "/media/fine.mp4",
        videoTimeBase: { n: 1, d: 90000 },
      };
      const fineIdentity = getSourceRevisionKey(fineSource);

      it.each([
        [
          "a ruler position",
          (store: PlaybackStore) => store.getState().seekApproximate(0.02),
        ],
        ["a PTS", (store: PlaybackStore) => store.getState().seekToPts("1800" as Pts)],
      ])("drops %s inside frame 0 on the frame grid", (_name, seekIntoFrameZero) => {
        const store = createPlaybackStore();
        const video = createFakeVideo({ duration: 600 });
        attachCalibrating(store, video, fineSource);

        seekIntoFrameZero(store);
        expect(store.getState().seekTargetSeconds).toBeCloseTo(0.02, 9);

        store.getState().syncPresentedFrame(fineIdentity, 0, 1, video);
        expect(video.currentTimeSets).toBe(0);
        expect(store.getState().presentedFrame?.inferredSourcePts).toBe("0");
        expect(store.getState().seekTargetSeconds).toBeNull();
        expect(canMarkNow(store)).toBe(true);
      });

      it("still runs a seek into frame 1", () => {
        const store = createPlaybackStore();
        const video = createFakeVideo({ duration: 600 });
        attachCalibrating(store, video, fineSource);

        store.getState().seekToPts("3600" as Pts);
        store.getState().syncPresentedFrame(fineIdentity, 0, 1, video);
        expect(video.currentTimeSets).toBe(1);
        expect(video.currentTime).toBeCloseTo(aimed(0.04), 9);
      });

      it("runs a seek inside frame 0 off the frame grid, where no frame boundary is known", () => {
        const variableSource: PlaybackSource = {
          ...fineSource,
          path: "/media/fine-variable.mp4",
          rFrameRate: { n: 50, d: 1 },
        };
        const store = createPlaybackStore();
        const video = createFakeVideo({ duration: 600 });
        attachCalibrating(store, video, variableSource);

        store.getState().seekToPts("1800" as Pts);
        store
          .getState()
          .syncPresentedFrame(getSourceRevisionKey(variableSource), 0, 1, video);
        expect(video.currentTimeSets).toBe(1);
        expect(video.currentTime).toBeCloseTo(aimed(0.02), 9);
      });
    });

    it("drops the deferred request when the element starts to play on its own", () => {
      const store = createPlaybackStore();
      const video = createFakeVideo();
      attachCalibrating(store, video);
      store.getState().seekNominal(2);
      expect(store.getState().seekTargetSeconds).toBeCloseTo(0.08, 9);

      // A media key starts the element, and the element reports it
      store.getState().syncPlay(identityA, video);
      expect(store.getState().isPlaying).toBe(true);
      expect(store.getState().seekTargetSeconds).toBeNull();

      store.getState().syncPresentedFrame(identityA, 0, 1, video);
      expect(store.getState().calibrationStatus).toBe("ready");
      expect(video.currentTimeSets).toBe(0);
      expect(requestSpy).not.toHaveBeenCalled();
    });

    describe("No Action Moves the Element Before the Anchor", () => {
      // The anchor guard still refuses an anchor after a seek (seekedBeforeCalibration). This
      // checks that no action of the store gives it a reason: each one defers, or it only
      // plays. Home, End, Go to In and Go to Out are the calls that the keyboard layer plans
      // for them while the calibration is open.
      const ACTIONS: readonly [string, (store: PlaybackStore) => void][] = [
        ["a step forward", (store) => store.getState().seekNominal(1)],
        ["a step back", (store) => store.getState().seekNominal(-1)],
        ["ten frames forward", (store) => store.getState().seekNominal(10)],
        ["ten frames back", (store) => store.getState().seekNominal(-10)],
        ["a ruler click", (store) => store.getState().seekApproximate(3)],
        [
          "a scrub sample",
          (store) => store.getState().seekApproximate(4, { scrub: true }),
        ],
        [
          "a scrub sample to a PTS",
          (store) => store.getState().seekToPts("100" as Pts, { scrub: true }),
        ],
        ["a seek to a PTS", (store) => store.getState().seekToPts("50" as Pts)],
        ["Home", (store) => store.getState().seekToPts("0" as Pts)],
        ["End on the frame grid", (store) => store.getState().seekToFrameIndex(249)],
        [
          "End off the frame grid",
          (store) => store.getState().seekToPts("249" as Pts, EXTENT_END_SEEK_OPTIONS),
        ],
        [
          "End without the extent in ticks",
          (store) =>
            store.getState().seekApproximate(10, APPROXIMATE_SHORTCUT_SEEK_OPTIONS),
        ],
        ["a ruler click at the end", (store) => store.getState().seekApproximate(10)],
        ["Go to In", (store) => store.getState().seekToPts("25" as Pts)],
        ["Go to Out", (store) => store.getState().seekToPts("75" as Pts)],
        ["a typed frame timecode", (store) => store.getState().seekToFrameIndex(40)],
        [
          "a typed frame timecode at the first frame",
          (store) => store.getState().seekToFrameIndex(0),
        ],
        ["play", (store) => store.getState().play()],
        ["the playback toggle", (store) => store.getState().togglePlayback()],
      ];

      it.each(ACTIONS)("%s neither seeks nor refuses the anchor", (_name, act) => {
        const store = createPlaybackStore();
        const video = createFakeVideo({ duration: 600, fastSeek: true });
        attachCalibrating(store, video);

        act(store);
        expect(video.currentTimeSets).toBe(0);
        expect(video.fastSeek).not.toHaveBeenCalled();

        // The first frame still anchors the calibration. The deferred request may run then.
        store.getState().syncPresentedFrame(identityA, 0, 1, video);
        expect(store.getState().calibrationStatus).toBe("ready");
      });

      it("all of them, one after the other, neither seek nor refuse the anchor", () => {
        const store = createPlaybackStore();
        const video = createFakeVideo({ duration: 600, fastSeek: true });
        attachCalibrating(store, video);

        for (const [, act] of ACTIONS) {
          act(store);
        }
        expect(video.currentTimeSets).toBe(0);
        expect(video.fastSeek).not.toHaveBeenCalled();

        store.getState().syncPresentedFrame(identityA, 0, 1, video);
        expect(store.getState().calibrationStatus).toBe("ready");
        expect(store.getState().presentedFrame?.inferredSourcePts).toBe("0");
      });
    });

    describe("The Public Report of a Deferred Navigation", () => {
      it("reports a deferral from the first request until it runs at the anchor", () => {
        const store = createPlaybackStore();
        const video = createFakeVideo();
        expect(store.getState().hasDeferredNavigation).toBe(false);
        attachCalibrating(store, video);
        expect(store.getState().hasDeferredNavigation).toBe(false);

        store.getState().seekNominal(1);
        expect(store.getState().hasDeferredNavigation).toBe(true);
        store.getState().seekApproximate(3);
        expect(store.getState().hasDeferredNavigation).toBe(true);

        store.getState().syncPresentedFrame(identityA, 0, 1, video);
        expect(store.getState().hasDeferredNavigation).toBe(false);
      });

      it("reports no deferral when the steps return to the element position", () => {
        const store = createPlaybackStore();
        const video = createFakeVideo();
        attachCalibrating(store, video);

        store.getState().seekNominal(1);
        store.getState().seekNominal(-1);
        expect(store.getState().hasDeferredNavigation).toBe(false);
        // A press at the edge defers nothing
        store.getState().seekNominal(-1);
        expect(store.getState().hasDeferredNavigation).toBe(false);
      });

      it.each([
        ["play", (store: PlaybackStore) => store.getState().play()],
        [
          "a failed seek",
          (store: PlaybackStore) => store.getState().seekToPts("+5" as Pts),
        ],
        [
          "the calibration failing",
          (store: PlaybackStore, video: PlaybackMediaElement) =>
            store.getState().syncPresentationUnavailable(identityA, video),
        ],
      ])("reports the end of a deferral on %s", (_name, end) => {
        const store = createPlaybackStore();
        const video = createFakeVideo();
        attachCalibrating(store, video);
        store.getState().seekNominal(1);

        end(store, video);
        expect(store.getState().hasDeferredNavigation).toBe(false);
      });
    });

    describe("Deferred Steps at the Last Frame of the Extent (ADR 026)", () => {
      // sourceA with its extent in ticks: 250 frames, and the last one is frame 249. The end
      // position, 10 s, is the start of frame 250, which does not exist.
      const gridSource: PlaybackSource = {
        ...sourceA,
        videoDurationTicks: "250" as TickCount,
      };

      it("End then → before the anchor stays on the last frame, as after the anchor", () => {
        const store = createPlaybackStore();
        const video = createFakeVideo();
        attachCalibrating(store, video, gridSource);

        store.getState().seekToFrameIndex(249);
        expect(store.getState().seekTargetSeconds).toBeCloseTo(249 / 25, 9);
        store.getState().seekNominal(1);
        store.getState().seekNominal(10);
        expect(store.getState().seekTargetSeconds).toBeCloseTo(249 / 25, 9);
        expect(store.getState().hasDeferredNavigation).toBe(true);

        store.getState().syncPresentedFrame(identityA, 0, 1, video);
        expect(video.currentTimeSets).toBe(1);
        expect(video.currentTime).toBeCloseTo(249.5 / 25, 9);
        expect(store.getState().seekTargetSeconds).toBeCloseTo(249 / 25, 9);
      });

      it("steps before the anchor stop at the last frame of the extent", () => {
        const store = createPlaybackStore();
        const video = createFakeVideo();
        attachCalibrating(store, video, gridSource);

        store.getState().seekNominal(1000);
        expect(store.getState().seekTargetSeconds).toBeCloseTo(249 / 25, 9);
        store.getState().syncPresentedFrame(identityA, 0, 1, video);
        expect(video.currentTime).toBeCloseTo(249.5 / 25, 9);
      });
    });

    describe("A Deferred Seek That Keeps the Browser Timeline", () => {
      // End seeks on the approximate clock also after the anchor when the probe gives no extent
      // in ticks (ADR 026). Deferred, it keeps that clock, so it lands where the same End lands
      // after the anchor.
      const LEAD = 0.5;

      it("lands where the same call lands after the anchor, also with an audio lead", () => {
        const deferredStore = createPlaybackStore();
        const deferredVideo = createFakeVideo({ duration: 600 });
        attachCalibrating(deferredStore, deferredVideo);
        deferredStore.getState().seekApproximate(3, { keepBrowserTimeline: true });
        expect(deferredStore.getState().seekTargetSeconds).toBe(3);
        deferredStore.getState().syncPresentedFrame(identityA, LEAD, 1, deferredVideo);

        const laterStore = createPlaybackStore();
        const laterVideo = createFakeVideo({ duration: 600 });
        attachCalibrating(laterStore, laterVideo);
        laterStore.getState().syncPresentedFrame(identityA, LEAD, 1, laterVideo);
        laterStore.getState().seekApproximate(3, { keepBrowserTimeline: true });

        expect(deferredVideo.currentTimeSets).toBe(1);
        expect(deferredVideo.currentTime).toBe(3);
        expect(laterVideo.currentTime).toBe(3);
        expect(deferredStore.getState().seekTargetSeconds).toBe(
          laterStore.getState().seekTargetSeconds,
        );
      });

      it("drops such a seek at or before the anchor frame", () => {
        const store = createPlaybackStore();
        const video = createFakeVideo({ duration: 600 });
        attachCalibrating(store, video);
        store.getState().seekApproximate(0.2, { keepBrowserTimeline: true });
        store.getState().syncPresentedFrame(identityA, LEAD, 1, video);

        expect(video.currentTimeSets).toBe(0);
        expect(store.getState().presentedFrame?.inferredSourcePts).toBe("0");
      });

      it("runs such a seek on the approximate clock when the calibration fails", () => {
        const store = createPlaybackStore();
        const video = createFakeVideo({ duration: 600 });
        attachCalibrating(store, video);
        store.getState().seekApproximate(3, { keepBrowserTimeline: true });
        store.getState().syncPresentationUnavailable(identityA, video);

        expect(video.currentTimeSets).toBe(1);
        expect(video.currentTime).toBe(3);
      });
    });
  });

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

describe("Play Segment (ADR 026)", () => {
  /**
   * A media element that plays: `advanceTo` moves the position as playback does, with no seek,
   * and only an assignment of `currentTime` counts as a seek. A seek past `duration` stops there.
   */
  interface PlayingVideo extends PlaybackMediaElement {
    seeking: boolean;
    paused: boolean;
    ended: boolean;
    readonly seeks: number;
    readonly playCalls: number;
    readonly pauseCalls: number;
    advanceTo: (time: number) => void;
  }

  function createPlayingVideo(duration: number): PlayingVideo {
    let time = 0;
    let seeks = 0;
    let playCalls = 0;
    let pauseCalls = 0;
    const video: PlayingVideo = {
      seeking: false,
      paused: true,
      ended: false,
      readyState: 1,
      duration,
      get currentTime() {
        return time;
      },
      set currentTime(value: number) {
        time = Math.min(value, duration);
        seeks++;
        video.seeking = true;
      },
      get seeks() {
        return seeks;
      },
      get playCalls() {
        return playCalls;
      },
      get pauseCalls() {
        return pauseCalls;
      },
      advanceTo: (value: number) => {
        time = value;
      },
      play: () => {
        playCalls++;
        video.paused = false;
        return Promise.resolve();
      },
      pause: () => {
        pauseCalls++;
        video.paused = true;
      },
    };
    return video;
  }

  /** 25 fps on 1/25: PTS k is frame k. 250 frames, 10 s. An exact grid. */
  const gridSource: PlaybackSource = {
    path: "/media/grid.mp4",
    size: 4096,
    mtime: 1724978000,
    videoTimeBase: { n: 1, d: 25 },
    videoStartPts: "0" as Pts,
    videoDurationTicks: "250" as TickCount,
    approximateDurationSeconds: 10,
    avgFrameRate: { n: 25, d: 1 },
    rFrameRate: { n: 25, d: 1 },
  };

  /** A second source, for a source change. */
  const otherSource: PlaybackSource = { ...gridSource, path: "/media/other.mp4" };

  /**
   * A calibrated source with its first frame at `lead` on the browser timeline. `frame(pts)` plays
   * to the frame at that PTS and presents it, with the position `offset` seconds into the frame.
   * `seeked(pts)` finishes the running seek and presents the frame at that PTS.
   */
  function attachPlaying(
    source: PlaybackSource,
    { lead = 0, duration = 10 }: { lead?: number; duration?: number } = {},
  ) {
    const store = createPlaybackStore();
    const video = createPlayingVideo(lead + duration);
    const key = getSourceRevisionKey(source);
    let presented = 0;
    store.getState().attach(source, video);
    store.getState().syncReady(key, video);
    store.getState().syncBrowserDuration(key, video);
    store.getState().syncPresentedFrame(key, lead, ++presented, video);
    expect(store.getState().calibrationStatus).toBe("ready");

    const tb = source.videoTimeBase;
    const start = BigInt(source.videoStartPts ?? "0");
    const timeOf = (pts: string): number =>
      lead + (Number(BigInt(pts) - start) * tb.n) / tb.d;
    const present = (pts: string): void => {
      store.getState().syncPresentedFrame(key, timeOf(pts), ++presented, video);
    };
    const frame = (pts: string, offset = 0.001): void => {
      video.advanceTo(timeOf(pts) + offset);
      present(pts);
    };
    const seeked = (pts: string): void => {
      video.seeking = false;
      store.getState().syncSeeked(key, video);
      present(pts);
    };
    const shown = (): string | null =>
      store.getState().presentedFrame?.inferredSourcePts ?? null;
    const playhead = (): number =>
      getDisplayedElapsedSeconds(
        store.getState(),
        source.videoStartPts,
        source.videoTimeBase,
      );
    return { store, video, key, timeOf, present, frame, seeked, shown, playhead };
  }

  type Harness = ReturnType<typeof attachPlaying>;

  /** Starts Play Segment and lets the seek to the In finish on the In frame. */
  function startSegment(h: Harness, inPts: string, outPts: string): void {
    h.store.getState().playSegment(inPts as Pts, outPts as Pts);
    expect(h.store.getState().playbackStop).toEqual({
      inPts,
      outPts,
      phase: "playing",
    });
    expect(h.store.getState().isPlaying).toBe(true);
    h.seeked(inPts);
  }

  /** Plays the frames from `from` to `to` on a source whose PTS counts frames. */
  function playFrames(h: Harness, from: number, to: number): void {
    for (let k = from; k <= to; k++) {
      h.frame(String(k));
    }
  }

  describe("on the frame grid", () => {
    it("seeks to the In exactly and plays, with no cue", () => {
      const requestSpy = vi.spyOn(scrubAudioController, "request");
      try {
        const h = attachPlaying(gridSource);
        h.store.getState().playSegment("50" as Pts, "100" as Pts);
        expect(h.video.seeks).toBe(1);
        expect(h.video.currentTime).toBe(aimed(2));
        expect(h.video.playCalls).toBe(1);
        expect(h.store.getState().seekTargetSeconds).toBe(2);
        h.seeked("50");
        playFrames(h, 51, 99);
        expect(requestSpy).not.toHaveBeenCalled();
      } finally {
        requestSpy.mockRestore();
      }
    });

    it("pauses on the last frame of a segment in the middle, with no seek", () => {
      const h = attachPlaying(gridSource);
      startSegment(h, "50", "100");
      playFrames(h, 51, 98);
      expect(h.store.getState().isPlaying).toBe(true);
      expect(h.store.getState().playbackStop?.phase).toBe("playing");
      const pauses = h.video.pauseCalls;

      h.frame("99");
      expect(h.video.pauseCalls).toBe(pauses + 1);
      expect(h.video.paused).toBe(true);
      expect(h.store.getState().isPlaying).toBe(false);
      expect(h.video.seeks).toBe(1);
      expect(h.shown()).toBe("99");
      expect(h.store.getState().seekTargetSeconds).toBeNull();
      expect(h.playhead()).toBeCloseTo(99 / 25, 9);
      expect(h.store.getState().playbackStop).toMatchObject({
        inPts: "50",
        outPts: "100",
        phase: "stopped",
        restPts: "99",
      });
      // The element paused inside frame 99, so the window reaches 0.1 s past the Out.
      const stop = h.store.getState().playbackStop;
      expect(stop?.phase === "stopped" ? stop.windowEndSeconds : null).toBeCloseTo(
        4.1,
        9,
      );
      // The pause event of the stop keeps the stopped phase.
      h.store.getState().syncPause(h.key, h.video);
      expect(h.store.getState().playbackStop?.phase).toBe("stopped");
    });

    it("keeps the stop when the In frame arrives while its seek runs, clears the target at seeked, and still stops on the last frame", () => {
      const h = attachPlaying(gridSource);
      h.store.getState().playSegment("50" as Pts, "100" as Pts);
      expect(h.video.seeking).toBe(true);
      // A frame that arrives while a seek runs is not tested against the stop.
      h.present("50");
      expect(h.store.getState().seekTargetSeconds).toBe(2);
      h.video.seeking = false;
      h.store.getState().syncSeeked(h.key, h.video);
      expect(h.store.getState().seekTargetSeconds).toBeNull();
      expect(h.store.getState().playbackStop?.phase).toBe("playing");
      expect(h.store.getState().isPlaying).toBe(true);

      playFrames(h, 51, 98);
      expect(h.store.getState().isPlaying).toBe(true);
      h.frame("99");
      expect(h.store.getState().isPlaying).toBe(false);
      expect(h.video.seeks).toBe(1);
      expect(h.store.getState().playbackStop).toMatchObject({
        phase: "stopped",
        restPts: "99",
      });
    });

    it("seeks back to the last frame when its callback was skipped and the Out frame came", () => {
      const h = attachPlaying(gridSource);
      startSegment(h, "50", "100");
      playFrames(h, 51, 98);

      h.frame("100");
      expect(h.video.seeks).toBe(2);
      expect(h.video.currentTime).toBeCloseTo(99.5 / 25, 9);
      expect(h.store.getState().isPlaying).toBe(false);
      expect(h.store.getState().playbackStop).toBeNull();
      // The display target of the seek is set in the same call as the frame, so the playhead
      // never draws the Out frame: it shows the start of the last frame.
      expect(h.store.getState().seekTargetSeconds).toBeCloseTo(99 / 25, 9);
      expect(h.playhead()).toBeLessThan(100 / 25);

      h.seeked("99");
      expect(h.shown()).toBe("99");
      expect(h.store.getState().seekTargetSeconds).toBeNull();
    });

    it("pauses with no seek when the callback of the last frame came after the element left it", () => {
      const h = attachPlaying(gridSource);
      startSegment(h, "50", "100");
      playFrames(h, 51, 98);

      // The callback reports frame 99, but the element stands in frame 100 when it pauses. The
      // picture can still show frame 99, so a seek to it could land on the frame on screen.
      h.video.advanceTo(h.timeOf("100") + 0.004);
      h.present("99");
      expect(h.video.seeks).toBe(1);
      expect(h.store.getState().isPlaying).toBe(false);
      expect(h.store.getState().playbackStop?.phase).toBe("stopped");
      expect(h.shown()).toBe("99");

      // When the browser shows frame 100 after all, its callback seeks back once, to another
      // frame than the one on screen.
      h.present("100");
      expect(h.video.seeks).toBe(2);
      expect(h.video.currentTime).toBeCloseTo(99.5 / 25, 9);
      expect(h.store.getState().seekTargetSeconds).toBeCloseTo(99 / 25, 9);
      expect(h.store.getState().playbackStop).toBeNull();
    });

    it("pauses with no seek after a stall, and seeks back from each frame in the window", () => {
      // The window ends at the frame that holds the Out plus 0.1 s: frame 102 at 25 fps.
      for (const late of ["100", "101", "102"]) {
        const h = attachPlaying(gridSource);
        startSegment(h, "50", "100");
        playFrames(h, 51, 98);
        // The element stands 0.09 s past the Out when the late callback of frame 99 runs. The
        // picture can still show frame 99, so the store does not seek yet.
        h.video.advanceTo(h.timeOf("100") + 0.09);
        h.present("99");
        expect(h.video.seeks).toBe(1);
        expect(h.store.getState().playbackStop?.phase).toBe("stopped");

        h.present(late);
        expect(h.video.seeks).toBe(2);
        expect(h.video.currentTime).toBeCloseTo(99.5 / 25, 9);
        expect(h.store.getState().seekTargetSeconds).toBeCloseTo(99 / 25, 9);
        expect(h.store.getState().playbackStop).toBeNull();
      }
    });

    it.each([0, 0.5])(
      "seeks back after a long stall from the frame where the element paused, audio lead %s s",
      (lead) => {
        const h = attachPlaying(gridSource, { lead });
        startSegment(h, "50", "100");
        playFrames(h, 51, 98);
        // The late callback of frame 99 runs 0.2 s past the Out, and the element pauses there, in
        // frame 105. The window reaches that position plus 0.1 s, counted from the calibrated first
        // frame.
        h.video.advanceTo(h.timeOf("100") + 0.2);
        h.present("99");
        expect(h.store.getState().playbackStop?.phase).toBe("stopped");
        const stop = h.store.getState().playbackStop;
        expect(stop?.phase === "stopped" ? stop.windowEndSeconds : null).toBeCloseTo(
          4.3,
          9,
        );
        expect(h.video.seeks).toBe(1);

        h.present("105");
        expect(h.video.seeks).toBe(2);
        expect(h.video.currentTime).toBeCloseTo(lead + 99.5 / 25, 9);
        expect(h.store.getState().playbackStop).toBeNull();
      },
    );

    it("seeks back when a decoder that lags presents the frame where the element paused", () => {
      const h = attachPlaying(gridSource);
      startSegment(h, "50", "100");
      playFrames(h, 51, 98);
      // The decoder trails the clock by 0.5 s: frame 99 is on screen, and the element pauses in
      // frame 112. No seek lands on frame 99.
      h.video.advanceTo(h.timeOf("112") + 0.01);
      h.present("99");
      expect(h.video.seeks).toBe(1);
      expect(h.shown()).toBe("99");

      // The decoder catches up and presents frame 112.
      h.present("112");
      expect(h.video.seeks).toBe(2);
      expect(h.video.currentTime).toBeCloseTo(99.5 / 25, 9);
      expect(h.store.getState().playbackStop).toBeNull();
    });

    it("clears the stop with no seek for a frame past the window where the element paused", () => {
      const h = attachPlaying(gridSource);
      startSegment(h, "50", "100");
      playFrames(h, 51, 98);
      h.video.advanceTo(h.timeOf("100") + 0.2);
      h.present("99");
      // The window ends 0.1 s after the position where the element paused, in frame 107. Frame
      // 108 lies past it, as a frame of an outside seek does.
      h.present("108");
      expect(h.video.seeks).toBe(1);
      expect(h.store.getState().playbackStop).toBeNull();
    });

    it("seeks back from a frame a little past the reported position, as WKWebView may report it", () => {
      const h = attachPlaying(gridSource);
      startSegment(h, "50", "100");
      playFrames(h, 51, 98);
      // The web view reports the paused position in frame 105, and the element stops in frame
      // 106, a little later.
      h.video.advanceTo(h.timeOf("105") + 0.01);
      h.present("99");
      h.present("106");
      expect(h.video.seeks).toBe(2);
      expect(h.video.currentTime).toBeCloseTo(99.5 / 25, 9);
    });

    it("clears the stop when a seek from outside starts, so its frame is not pulled back", () => {
      const h = attachPlaying(gridSource);
      startSegment(h, "50", "100");
      playFrames(h, 51, 98);
      // A long stall makes a large window, up to frame 107.
      h.video.advanceTo(h.timeOf("100") + 0.2);
      h.present("99");
      expect(h.store.getState().playbackStop?.phase).toBe("stopped");

      // The media controls of the system seek to frame 103, inside the window.
      h.video.currentTime = h.timeOf("103");
      h.store.getState().syncSeeking(h.key, h.video);
      expect(h.store.getState().playbackStop).toBeNull();
      h.seeked("103");
      expect(h.video.seeks).toBe(2);
      expect(h.shown()).toBe("103");
    });

    it("keeps the stop through the seeking events of the store itself", () => {
      const h = attachPlaying(gridSource);
      h.store.getState().playSegment("50" as Pts, "100" as Pts);
      // The `seeking` event of the seek to the In runs after playSegment set the stop point.
      h.store.getState().syncSeeking(h.key, h.video);
      expect(h.store.getState().playbackStop?.phase).toBe("playing");
      h.seeked("50");
      playFrames(h, 51, 99);
      expect(h.store.getState().playbackStop?.phase).toBe("stopped");

      // The seek back of the stop clears the stop point before it seeks, so its `seeking`
      // event finds none.
      h.present("100");
      expect(h.store.getState().playbackStop).toBeNull();
      h.store.getState().syncSeeking(h.key, h.video);
      expect(h.store.getState().playbackStop).toBeNull();

      // Every seek action clears it before it moves the element.
      const other = attachPlaying(gridSource);
      startSegment(other, "50", "100");
      playFrames(other, 51, 99);
      other.store.getState().seekToPts("20" as Pts);
      expect(other.store.getState().playbackStop).toBeNull();
    });

    it("clears the stop with no seek when a frame arrives before the play event of a system play", () => {
      const h = attachPlaying(gridSource);
      startSegment(h, "50", "100");
      playFrames(h, 51, 99);
      expect(h.store.getState().playbackStop?.phase).toBe("stopped");
      // The system starts the element, and a frame callback for frame 100 runs before `play`.
      h.video.paused = false;
      h.present("100");
      expect(h.store.getState().playbackStop).toBeNull();
      expect(h.video.seeks).toBe(1);
      expect(h.video.paused).toBe(false);
      h.store.getState().syncPlay(h.key, h.video);
      expect(h.store.getState().isPlaying).toBe(true);
    });

    describe("at 60 fps", () => {
      // 60 fps on 1/60: PTS k is frame k. The window ends at the frame that holds the Out plus
      // 0.1 s, six frames after the Out.
      const source60: PlaybackSource = {
        ...gridSource,
        path: "/media/sixty.mp4",
        videoTimeBase: { n: 1, d: 60 },
        videoDurationTicks: "600" as TickCount,
        avgFrameRate: { n: 60, d: 1 },
        rFrameRate: { n: 60, d: 1 },
      };

      it("seeks back from the second frame after the last frame", () => {
        const h = attachPlaying(source60);
        startSegment(h, "100", "200");
        playFrames(h, 101, 198);
        // The callback of frame 199 comes about one frame late, and the browser then presents
        // frame 201.
        h.video.advanceTo(h.timeOf("201") + 0.005);
        h.present("199");
        expect(h.video.seeks).toBe(1);
        h.present("201");
        expect(h.video.seeks).toBe(2);
        expect(h.video.currentTime).toBeCloseTo(199.5 / 60, 9);
        expect(h.store.getState().playbackStop).toBeNull();
      });

      it("seeks back up to the frame that holds the Out plus 0.1 s, and not after it", () => {
        const inside = attachPlaying(source60);
        startSegment(inside, "100", "200");
        playFrames(inside, 101, 199);
        inside.present("206");
        expect(inside.video.seeks).toBe(2);
        expect(inside.video.currentTime).toBeCloseTo(199.5 / 60, 9);

        const outside = attachPlaying(source60);
        startSegment(outside, "100", "200");
        playFrames(outside, 101, 199);
        outside.present("207");
        expect(outside.video.seeks).toBe(1);
        expect(outside.store.getState().playbackStop).toBeNull();
      });
    });

    it("clears the stop with no seek when a seek from outside moves the element after the stop", () => {
      const h = attachPlaying(gridSource);
      startSegment(h, "50", "100");
      playFrames(h, 51, 99);
      expect(h.store.getState().playbackStop?.phase).toBe("stopped");

      // The media controls of the system seek to frame 150.
      h.video.currentTime = h.timeOf("150");
      expect(h.video.seeks).toBe(2);
      h.present("150");
      expect(h.store.getState().playbackStop?.phase).toBe("stopped");
      h.seeked("150");
      expect(h.store.getState().playbackStop).toBeNull();
      expect(h.video.seeks).toBe(2);
      expect(h.shown()).toBe("150");

      // A frame before the last frame does not seek back either.
      const other = attachPlaying(gridSource);
      startSegment(other, "50", "100");
      playFrames(other, 51, 99);
      other.present("60");
      expect(other.store.getState().playbackStop).toBeNull();
      expect(other.video.seeks).toBe(1);
    });

    it("requests no cue on any seek back", () => {
      const requestSpy = vi.spyOn(scrubAudioController, "request");
      try {
        // A skipped callback.
        const skipped = attachPlaying(gridSource);
        startSegment(skipped, "50", "100");
        playFrames(skipped, 51, 98);
        skipped.frame("100");
        // A late frame after the pause.
        const late = attachPlaying(gridSource);
        startSegment(late, "50", "100");
        playFrames(late, 51, 99);
        late.present("100");
        // The backstop of a hidden window.
        const hidden = attachPlaying(gridSource);
        startSegment(hidden, "50", "100");
        hidden.video.advanceTo(hidden.timeOf("104"));
        hidden.store.getState().syncBrowserTime(hidden.key, hidden.video);
        // The end of the media.
        const ended = attachPlaying(gridSource);
        startSegment(ended, "50", "100");
        ended.video.advanceTo(10);
        ended.video.ended = true;
        ended.store.getState().syncEnded(ended.key, ended.video);

        for (const h of [skipped, late, hidden, ended]) {
          expect(h.video.seeks).toBe(2);
          expect(h.video.currentTime).toBeCloseTo(99.5 / 25, 9);
        }
        expect(requestSpy).not.toHaveBeenCalled();
      } finally {
        requestSpy.mockRestore();
      }
    });

    it("stops a segment of one frame whose In callback came while the element still seeked", () => {
      const h = attachPlaying(gridSource);
      h.store.getState().playSegment("50" as Pts, "51" as Pts);
      // The callback of frame 50 runs before `seeking` turns false, so it is not tested.
      h.present("50");
      expect(h.store.getState().playbackStop?.phase).toBe("playing");
      h.video.seeking = false;
      h.store.getState().syncSeeked(h.key, h.video);

      // The next callback is frame 51, the Out frame: the store seeks back to frame 50.
      h.frame("51");
      expect(h.video.seeks).toBe(2);
      expect(h.video.currentTime).toBeCloseTo(50.5 / 25, 9);
      expect(h.store.getState().seekTargetSeconds).toBeCloseTo(50 / 25, 9);
      expect(h.store.getState().playbackStop).toBeNull();
      h.seeked("50");
      expect(h.shown()).toBe("50");
      expect(h.video.seeks).toBe(2);
    });

    it("seeks back once for a frame past the last one that arrives after the pause", () => {
      const h = attachPlaying(gridSource);
      startSegment(h, "50", "100");
      playFrames(h, 51, 99);
      expect(h.store.getState().playbackStop?.phase).toBe("stopped");

      // The browser had already picked frame 100 when the pause took effect.
      h.present("100");
      expect(h.video.seeks).toBe(2);
      expect(h.video.currentTime).toBeCloseTo(99.5 / 25, 9);
      expect(h.store.getState().playbackStop).toBeNull();

      h.seeked("99");
      h.present("100");
      expect(h.video.seeks).toBe(2);
    });

    it("stops a segment of one frame on its first frame", () => {
      const h = attachPlaying(gridSource);
      h.store.getState().playSegment("50" as Pts, "51" as Pts);
      h.seeked("50");
      expect(h.store.getState().isPlaying).toBe(false);
      expect(h.store.getState().playbackStop?.phase).toBe("stopped");
      expect(h.shown()).toBe("50");
      expect(h.video.seeks).toBe(1);
    });

    it("ignores a frame that arrives while the seek to the In runs", () => {
      const h = attachPlaying(gridSource);
      // The frame on screen lies after the segment when the user plays it.
      h.store.getState().seekToPts("200" as Pts);
      h.seeked("200");
      h.store.getState().playSegment("50" as Pts, "100" as Pts);
      // A late callback of frame 200 comes while the element still seeks.
      h.present("200");
      expect(h.store.getState().isPlaying).toBe(true);
      expect(h.store.getState().playbackStop?.phase).toBe("playing");
      expect(h.video.seeks).toBe(2);
    });

    it("keeps the stop through the late pause event of the seek to the In", () => {
      const h = attachPlaying(gridSource);
      h.store.getState().play();
      h.frame("10");
      h.store.getState().playSegment("50" as Pts, "100" as Pts);
      // The seek paused the element and play started it again, so the element plays when the
      // `pause` event of the seek arrives.
      expect(h.video.paused).toBe(false);
      h.store.getState().syncPause(h.key, h.video);
      expect(h.store.getState().playbackStop?.phase).toBe("playing");
      h.store.getState().syncPlay(h.key, h.video);
      expect(h.store.getState().playbackStop?.phase).toBe("playing");

      h.seeked("50");
      playFrames(h, 51, 99);
      expect(h.store.getState().playbackStop?.phase).toBe("stopped");
      expect(h.shown()).toBe("99");
    });

    it("counts the grid from the calibrated first frame when the audio leads", () => {
      const h = attachPlaying(gridSource, { lead: 0.5 });
      startSegment(h, "50", "100");
      playFrames(h, 51, 98);
      h.frame("100");
      expect(h.video.currentTime).toBeCloseTo(0.5 + 99.5 / 25, 9);
      expect(h.store.getState().seekTargetSeconds).toBeCloseTo(99 / 25, 9);
    });
  });

  describe("an Out at the end of the extent (the rule of End)", () => {
    // 25 fps on 1/1000: 40 ticks for each frame, a whole-tick grid.
    const msSource = (extent: string): PlaybackSource => ({
      path: `/media/end-${extent}.mp4`,
      size: 4096,
      mtime: 1724978100,
      videoTimeBase: { n: 1, d: 1000 },
      videoStartPts: "0" as Pts,
      videoDurationTicks: extent as TickCount,
      approximateDurationSeconds: Number(extent) / 1000,
      avgFrameRate: { n: 25, d: 1 },
      rFrameRate: { n: 25, d: 1 },
    });
    const framePts = (k: number): string => String(k * 40);
    const playMsFrames = (h: Harness, from: number, to: number): void => {
      for (let k = from; k <= to; k++) {
        h.frame(framePts(k));
      }
    };

    it("stops on the last frame of the extent", () => {
      const h = attachPlaying(msSource("10000"));
      startSegment(h, framePts(240), "10000");
      playMsFrames(h, 241, 248);
      expect(h.store.getState().isPlaying).toBe(true);
      h.frame(framePts(249));
      expect(h.store.getState().playbackStop?.phase).toBe("stopped");
      expect(h.video.seeks).toBe(1);
      expect(h.shown()).toBe(framePts(249));
    });

    it("stops on a last frame shorter than an interval, which End also reaches", () => {
      // Frame 249 starts at 9960, and the extent ends at 9976. The index of the Out minus one
      // would be 248, and End goes to 249 (ADR 026).
      const h = attachPlaying(msSource("9976"));
      startSegment(h, framePts(240), "9976");
      playMsFrames(h, 241, 248);
      expect(h.store.getState().isPlaying).toBe(true);
      h.frame(framePts(249), 0.004);
      expect(h.store.getState().playbackStop?.phase).toBe("stopped");
      expect(h.video.seeks).toBe(1);
    });

    it("stops on the last frame of the extent for an Out past the extent", () => {
      const h = attachPlaying(msSource("10000"));
      startSegment(h, framePts(240), "12000");
      playMsFrames(h, 241, 249);
      expect(h.store.getState().playbackStop?.phase).toBe("stopped");
      expect(h.video.seeks).toBe(1);
    });

    it("ends at the end of the media with no seek when the extent names a frame that does not exist", () => {
      // The extent claims a frame 250, which the file does not have, so no presented frame
      // reaches the index of the last frame, and the element plays to its end.
      const h = attachPlaying(msSource("10040"), { duration: 10 });
      startSegment(h, framePts(240), "10040");
      playMsFrames(h, 241, 249);
      expect(h.store.getState().isPlaying).toBe(true);

      // The element reaches its end: it sends `pause`, then `ended`.
      h.video.advanceTo(10);
      h.video.paused = true;
      h.video.ended = true;
      h.store.getState().syncPause(h.key, h.video);
      expect(h.store.getState().playbackStop).toBeNull();
      h.store.getState().syncEnded(h.key, h.video);
      expect(h.store.getState().isPlaying).toBe(false);
      expect(h.video.seeks).toBe(1);
      expect(h.shown()).toBe(framePts(249));
    });

    it("stops on the frame before the Out when the Out is the last frame, as End then O marks it", () => {
      const h = attachPlaying(msSource("10000"));
      startSegment(h, framePts(240), framePts(249));
      playMsFrames(h, 241, 248);
      expect(h.store.getState().playbackStop?.phase).toBe("stopped");
      expect(h.shown()).toBe(framePts(248));
    });

    it("does not seek at the end when the segment ends with the video and the audio lasts longer", () => {
      // The element ends at 10.5 s, and the video at 10 s. The callback of frame 249 was skipped.
      const h = attachPlaying(msSource("10000"), { duration: 10.5 });
      startSegment(h, framePts(240), "10000");
      playMsFrames(h, 241, 248);
      h.video.advanceTo(10.5);
      h.video.paused = true;
      h.video.ended = true;
      h.store.getState().syncPause(h.key, h.video);
      h.store.getState().syncEnded(h.key, h.video);
      expect(h.store.getState().playbackStop).toBeNull();
      expect(h.video.seeks).toBe(1);
    });

    it("pauses with no seek on the backstop when the segment ends with the video", () => {
      // A hidden window: the audio plays on after the last frame of the video, which stays.
      const h = attachPlaying(msSource("10000"), { duration: 10.5 });
      startSegment(h, framePts(240), "10000");
      h.video.advanceTo(10.1);
      h.store.getState().syncBrowserTime(h.key, h.video);
      expect(h.store.getState().isPlaying).toBe(false);
      expect(h.video.paused).toBe(true);
      expect(h.store.getState().playbackStop).toBeNull();
      expect(h.video.seeks).toBe(1);
    });

    it("seeks back from the end when the playback passed the Out with no frame callback", () => {
      const h = attachPlaying(gridSource);
      startSegment(h, "50", "100");
      playFrames(h, 51, 98);
      h.video.advanceTo(10);
      h.video.paused = true;
      h.video.ended = true;
      h.store.getState().syncEnded(h.key, h.video);
      expect(h.video.seeks).toBe(2);
      expect(h.video.currentTime).toBeCloseTo(99.5 / 25, 9);
      expect(h.store.getState().seekTargetSeconds).toBeCloseTo(99 / 25, 9);
      expect(h.store.getState().playbackStop).toBeNull();
    });
  });

  describe("off the frame grid", () => {
    // A variable rate on 1/90000 (the average and the real rate differ). The frames lie 3000
    // ticks apart, and the nominal interval is 3003 ticks.
    const vfrSource: PlaybackSource = {
      path: "/media/phone-play.mp4",
      size: 4096,
      mtime: 1724978200,
      videoTimeBase: { n: 1, d: 90000 },
      videoStartPts: "0" as Pts,
      videoDurationTicks: "900000" as TickCount,
      approximateDurationSeconds: 10,
      avgFrameRate: { n: 2997, d: 100 },
      rFrameRate: { n: 30, d: 1 },
    };
    const playVfr = (h: Harness, from: number, to: number): void => {
      for (let p = from; p <= to; p += 3000) {
        h.frame(String(p));
      }
    };

    it("pauses on the predicted last frame with no seek, and seeks back from the Out frame", () => {
      const h = attachPlaying(vfrSource);
      startSegment(h, "90000", "180000");
      // 174000 lies 6000 ticks before the Out, more than one and a half intervals.
      playVfr(h, 93000, 174000);
      expect(h.store.getState().isPlaying).toBe(true);

      // The prediction is right: 177000 holds the last tick before the Out, and a seek to that
      // tick would land on the frame on screen.
      h.frame("177000");
      expect(h.store.getState().isPlaying).toBe(false);
      expect(h.store.getState().playbackStop?.phase).toBe("stopped");
      expect(h.video.seeks).toBe(1);
      expect(h.shown()).toBe("177000");
      expect(h.store.getState().seekTargetSeconds).toBeNull();
      expect(h.playhead()).toBeCloseTo(177000 / 90000, 9);

      // The element had moved on to the Out when the pause took effect, and the browser shows
      // the Out frame: the store seeks back from it to the last tick before the Out.
      h.present("180000");
      expect(h.video.seeks).toBe(2);
      expect(h.video.currentTime).toBeCloseTo(aimed(179999 / 90000), 9);
      expect(h.store.getState().seekTargetSeconds).toBeCloseTo(179999 / 90000, 9);
      expect(h.store.getState().playbackStop).toBeNull();
      h.seeked("177000");
      expect(h.shown()).toBe("177000");
    });

    it("keeps the stop for the real last frame after an early prediction", () => {
      const h = attachPlaying(vfrSource);
      startSegment(h, "90000", "180000");
      playVfr(h, 93000, 174000);
      // A short interval: 176000 lies 4000 ticks before the Out, so the prediction names it,
      // and the real last frame starts at 178500.
      h.frame("176000");
      expect(h.store.getState().playbackStop?.phase).toBe("stopped");
      expect(h.video.seeks).toBe(1);

      // The browser presents the real last frame after the pause. It lies in the segment.
      h.present("178500");
      expect(h.store.getState().playbackStop?.phase).toBe("stopped");
      expect(h.video.seeks).toBe(1);
      // The Out frame after it is still pulled back.
      h.present("180000");
      expect(h.video.seeks).toBe(2);
      expect(h.video.currentTime).toBeCloseTo(aimed(179999 / 90000), 9);
    });

    it("clears the stop with no seek for a frame before the In after the stop", () => {
      const h = attachPlaying(vfrSource);
      startSegment(h, "90000", "180000");
      playVfr(h, 93000, 177000);
      expect(h.store.getState().playbackStop?.phase).toBe("stopped");
      h.present("30000");
      expect(h.store.getState().playbackStop).toBeNull();
      expect(h.video.seeks).toBe(1);
    });

    it("reaches the window off the grid to 0.1 s past the position where the element paused", () => {
      const h = attachPlaying(vfrSource);
      startSegment(h, "90000", "180000");
      playVfr(h, 93000, 174000);
      // The callback of 177000 runs late, and the element pauses 0.3 s past the Out, at 2.3 s.
      h.video.advanceTo(2.3);
      h.present("177000");
      const stop = h.store.getState().playbackStop;
      expect(stop?.phase === "stopped" ? stop.windowEndSeconds : null).toBeCloseTo(
        2.4,
        9,
      );
      expect(h.video.seeks).toBe(1);

      // A frame at 2.39 s lies in the window, and one at 2.41 s past it.
      const inside = attachPlaying(vfrSource);
      startSegment(inside, "90000", "180000");
      playVfr(inside, 93000, 174000);
      inside.video.advanceTo(2.3);
      inside.present("177000");
      inside.present("215100");
      expect(inside.video.seeks).toBe(2);
      expect(inside.video.currentTime).toBeCloseTo(aimed(179999 / 90000), 9);

      h.present("216900");
      expect(h.video.seeks).toBe(1);
      expect(h.store.getState().playbackStop).toBeNull();
    });

    it("clears the stop for a seek back inside the segment, so a later seek is not pulled back", () => {
      const h = attachPlaying(vfrSource);
      startSegment(h, "90000", "180000");
      playVfr(h, 93000, 177000);
      expect(h.store.getState().playbackStop).toMatchObject({
        phase: "stopped",
        restPts: "177000",
      });
      // The media controls of the system seek back to 150000, inside the segment and before the
      // frame of the stop.
      h.present("150000");
      expect(h.store.getState().playbackStop).toBeNull();
      // A later seek from the system to the Out frame stays where it lands.
      h.present("180000");
      expect(h.video.seeks).toBe(1);
      expect(h.shown()).toBe("180000");
    });

    it("refuses a segment after the extent in ticks off the grid", () => {
      // The extent ends at 900000.
      expect(canPlaySegment(vfrSource, "900000" as Pts, "950000" as Pts)).toBe(false);
      expect(canPlaySegment(vfrSource, "920000" as Pts, "950000" as Pts)).toBe(false);
      // A segment that starts inside the extent plays, also with an Out past it.
      expect(canPlaySegment(vfrSource, "899000" as Pts, "950000" as Pts)).toBe(true);
      // Without an extent in ticks, no such limit applies.
      expect(
        canPlaySegment(
          { ...vfrSource, videoDurationTicks: null },
          "920000" as Pts,
          "950000" as Pts,
        ),
      ).toBe(true);
      const h = attachPlaying(vfrSource);
      h.store.getState().playSegment("920000" as Pts, "950000" as Pts);
      expect(h.video.seeks).toBe(0);
      expect(h.video.playCalls).toBe(0);
    });

    it("seeks back to the last tick when the playback reached the Out", () => {
      const h = attachPlaying(vfrSource);
      startSegment(h, "90000", "180000");
      playVfr(h, 93000, 174000);
      // The callback of 177000 was skipped.
      h.frame("180000");
      expect(h.video.seeks).toBe(2);
      expect(h.video.currentTime).toBeCloseTo(aimed(179999 / 90000), 9);
      expect(h.store.getState().playbackStop).toBeNull();
    });

    it("waits for the Out without a nominal rate, then seeks back", () => {
      const h = attachPlaying({
        ...vfrSource,
        path: "/media/no-rate.mp4",
        avgFrameRate: null,
        rFrameRate: null,
      });
      startSegment(h, "90000", "180000");
      playVfr(h, 93000, 177000);
      expect(h.store.getState().isPlaying).toBe(true);
      h.frame("180000");
      expect(h.video.seeks).toBe(2);
      expect(h.video.currentTime).toBeCloseTo(aimed(179999 / 90000), 9);
    });

    // 23.976 fps on 1/24: one tick is almost one frame, so the grid is not exact.
    const coarseSource: PlaybackSource = {
      path: "/media/coarse.mkv",
      size: 4096,
      mtime: 1724978300,
      videoTimeBase: { n: 1, d: 24 },
      videoStartPts: "0" as Pts,
      videoDurationTicks: "240" as TickCount,
      approximateDurationSeconds: 10,
      avgFrameRate: { n: 24000, d: 1001 },
      rFrameRate: { n: 24000, d: 1001 },
    };

    it("pauses with no seek on a coarse time base when the frame on screen is the last tick", () => {
      const h = attachPlaying(coarseSource);
      startSegment(h, "48", "96");
      playFrames(h, 49, 94);
      expect(h.store.getState().isPlaying).toBe(true);
      h.frame("95");
      expect(h.store.getState().isPlaying).toBe(false);
      expect(h.store.getState().playbackStop?.phase).toBe("stopped");
      expect(h.video.seeks).toBe(1);
      expect(h.shown()).toBe("95");

      // A frame after the pause that is not the last tick gets one seek back.
      h.present("96");
      expect(h.video.seeks).toBe(2);
      expect(h.video.currentTime).toBeCloseTo(aimed(95 / 24), 9);
      expect(h.store.getState().playbackStop).toBeNull();
    });

    it("seeks back on a coarse time base where two ticks separate the last frame and the Out", () => {
      const h = attachPlaying(coarseSource);
      startSegment(h, "48", "96");
      playFrames(h, 49, 93);
      // The frame after 94 starts at 96: 94 is the last frame, it does not start at the last
      // tick, and it is not predicted, so the playback reaches the Out.
      h.frame("94");
      expect(h.store.getState().isPlaying).toBe(true);
      h.frame("96");
      expect(h.video.seeks).toBe(2);
      expect(h.video.currentTime).toBeCloseTo(aimed(95 / 24), 9);
    });
  });

  describe("what cancels the stop", () => {
    /** A grid source that plays [50, 100) and stands on frame 70. */
    function midSegment(): Harness {
      const h = attachPlaying(gridSource);
      startSegment(h, "50", "100");
      playFrames(h, 51, 70);
      return h;
    }

    it("Space pauses and clears it, and a later play has no stop point", () => {
      const h = midSegment();
      h.store.getState().togglePlayback();
      expect(h.store.getState().isPlaying).toBe(false);
      expect(h.store.getState().playbackStop).toBeNull();

      h.store.getState().togglePlayback();
      const pauses = h.video.pauseCalls;
      playFrames(h, 71, 110);
      expect(h.store.getState().isPlaying).toBe(true);
      expect(h.video.pauseCalls).toBe(pauses);
      expect(h.video.seeks).toBe(1);
    });

    it("Space after the stop plays on with no stop point", () => {
      const h = attachPlaying(gridSource);
      startSegment(h, "50", "100");
      playFrames(h, 51, 99);
      expect(h.store.getState().playbackStop?.phase).toBe("stopped");
      h.store.getState().togglePlayback();
      expect(h.store.getState().playbackStop).toBeNull();
      playFrames(h, 100, 105);
      expect(h.store.getState().isPlaying).toBe(true);
      expect(h.video.seeks).toBe(1);
    });

    it("a frame step clears it", () => {
      const h = midSegment();
      h.store.getState().seekNominal(1);
      expect(h.store.getState().playbackStop).toBeNull();
      expect(h.store.getState().isPlaying).toBe(false);
    });

    it("a seek of any kind clears it: a click, a scrub, a typed frame and End", () => {
      const seeks: readonly ((h: Harness) => void)[] = [
        (h) => h.store.getState().seekToPts("20" as Pts),
        (h) => h.store.getState().seekToPts("20" as Pts, { scrub: true }),
        (h) => h.store.getState().seekApproximate(1),
        (h) => h.store.getState().seekToFrameIndex(249),
        (h) => h.store.getState().seekToPts("249" as Pts, EXTENT_END_SEEK_OPTIONS),
      ];
      for (const seek of seeks) {
        const h = midSegment();
        seek(h);
        expect(h.store.getState().playbackStop).toBeNull();
      }
    });

    it("a click that keeps playing clears it, and the playback goes on with no stop point", () => {
      const h = midSegment();
      const pauses = h.video.pauseCalls;
      // A click on the ruler during the segment playback, inside the segment.
      h.store.getState().seekToPts("60" as Pts, { keepPlaying: true });
      expect(h.store.getState().playbackStop).toBeNull();
      expect(h.store.getState().isPlaying).toBe(true);
      expect(h.video.paused).toBe(false);
      expect(h.video.pauseCalls).toBe(pauses);
      expect(h.video.seeks).toBe(2);

      // The playback passes the Out of the segment and does not stop there.
      h.seeked("60");
      playFrames(h, 61, 110);
      expect(h.store.getState().isPlaying).toBe(true);
      expect(h.store.getState().playbackStop).toBeNull();
      expect(h.video.pauseCalls).toBe(pauses);
      expect(h.video.seeks).toBe(2);
    });

    it("a second segment replaces the first", () => {
      const h = midSegment();
      h.store.getState().playSegment("150" as Pts, "160" as Pts);
      expect(h.store.getState().playbackStop).toEqual({
        inPts: "150",
        outPts: "160",
        phase: "playing",
      });
      h.seeked("150");
      playFrames(h, 151, 158);
      expect(h.store.getState().isPlaying).toBe(true);
      h.frame("159");
      expect(h.store.getState().playbackStop?.phase).toBe("stopped");
    });

    it("a new source, a detach, a reset and a loss of readiness clear it", () => {
      const attached = midSegment();
      attached.store.getState().attach(otherSource, createPlayingVideo(10));
      expect(attached.store.getState().playbackStop).toBeNull();

      const detached = midSegment();
      detached.store.getState().detach(detached.key, detached.video);
      expect(detached.store.getState().playbackStop).toBeNull();

      const reset = midSegment();
      reset.store.getState().reset();
      expect(reset.store.getState().playbackStop).toBeNull();

      const unready = midSegment();
      unready.store.getState().syncUnready(unready.key, unready.video);
      expect(unready.store.getState().playbackStop).toBeNull();
    });

    it("a seek from outside while the segment plays keeps it, and a later frame is pulled back", () => {
      const h = midSegment();
      // The media controls of the system seek to frame 150 while the segment plays. The store
      // cannot tell this `seeking` event from the late one of the seek to the In.
      h.video.currentTime = h.timeOf("150");
      h.store.getState().syncSeeking(h.key, h.video);
      expect(h.store.getState().playbackStop?.phase).toBe("playing");

      // Frame 150 lies past the last frame, so it meets the stop, and the store seeks back.
      h.seeked("150");
      expect(h.video.seeks).toBe(3);
      expect(h.video.currentTime).toBeCloseTo(99.5 / 25, 9);
      expect(h.store.getState().playbackStop).toBeNull();
    });

    it("a pause from the system clears it", () => {
      const h = midSegment();
      h.video.pause();
      h.store.getState().syncPause(h.key, h.video);
      expect(h.store.getState().playbackStop).toBeNull();
      expect(h.store.getState().isPlaying).toBe(false);
    });

    it("a play that the element starts after the stop clears it", () => {
      const h = attachPlaying(gridSource);
      startSegment(h, "50", "100");
      playFrames(h, 51, 99);
      expect(h.store.getState().playbackStop?.phase).toBe("stopped");
      h.video.paused = false;
      h.store.getState().syncPlay(h.key, h.video);
      expect(h.store.getState().playbackStop).toBeNull();
      playFrames(h, 100, 102);
      expect(h.video.seeks).toBe(1);
    });

    it("a play that fails clears it", async () => {
      const store = createPlaybackStore();
      const video = createFakeVideo({
        playImpl: () => Promise.reject(new DOMException("blocked", "NotAllowedError")),
      });
      const key = getSourceRevisionKey(gridSource);
      store.getState().attach(gridSource, video);
      store.getState().syncReady(key, video);
      store.getState().syncPresentedFrame(key, 0, 1, video);
      store.getState().playSegment("50" as Pts, "100" as Pts);
      expect(store.getState().playbackStop?.phase).toBe("playing");
      await flushAsync();
      expect(store.getState().error).toBe("playbackFailed");
      expect(store.getState().playbackStop).toBeNull();
    });

    it("a loss of the calibration clears it, and the playback goes on", () => {
      const h = midSegment();
      h.store.getState().syncPresentationUnavailable(h.key, h.video);
      expect(h.store.getState().playbackStop).toBeNull();
      expect(h.store.getState().isPlaying).toBe(true);
    });
  });

  describe("the conditions", () => {
    it("does nothing while the calibration is open or unavailable", () => {
      const store = createPlaybackStore();
      const video = createPlayingVideo(10);
      const key = getSourceRevisionKey(gridSource);
      store.getState().attach(gridSource, video);
      store.getState().syncReady(key, video);
      expect(store.getState().calibrationStatus).toBe("calibrating");
      store.getState().playSegment("50" as Pts, "100" as Pts);
      expect(video.seeks).toBe(0);
      expect(video.playCalls).toBe(0);
      expect(store.getState().playbackStop).toBeNull();
      expect(store.getState().hasDeferredNavigation).toBe(false);

      store.getState().syncPresentationUnavailable(key, video);
      store.getState().playSegment("50" as Pts, "100" as Pts);
      expect(video.seeks).toBe(0);
      expect(video.playCalls).toBe(0);
      expect(store.getState().playbackStop).toBeNull();
    });

    it("does nothing for a segment that holds no frame", () => {
      const source: PlaybackSource = { ...gridSource, videoStartPts: "10" as Pts };
      const h = attachPlaying(source);
      for (const [inPts, outPts] of [
        ["100", "50"],
        ["50", "50"],
        ["0", "10"],
        ["5O", "100"],
      ]) {
        expect(canPlaySegment(source, inPts as Pts, outPts as Pts)).toBe(false);
        h.store.getState().playSegment(inPts as Pts, outPts as Pts);
      }
      expect(h.video.seeks).toBe(0);
      expect(h.video.playCalls).toBe(0);
      expect(h.store.getState().playbackStop).toBeNull();
      expect(canPlaySegment(source, "0" as Pts, "11" as Pts)).toBe(true);
    });

    it("does not play when the seek to the In fails", () => {
      const h = attachPlaying({ ...gridSource, videoStartPts: "100" as Pts });
      // PTS 0 lies 4 s before the first frame, before the start of the browser timeline.
      h.store.getState().playSegment("0" as Pts, "150" as Pts);
      expect(h.store.getState().error).toBe("seekFailed");
      expect(h.video.playCalls).toBe(0);
      expect(h.store.getState().playbackStop).toBeNull();
    });
  });

  describe("the backstop of a window that presents no frames", () => {
    it("stops on the approximate clock once the position lies far enough past the Out", () => {
      const h = attachPlaying(gridSource);
      startSegment(h, "50", "100");
      // A hidden window: the clock runs on, and no frame callback comes.
      h.video.advanceTo(h.timeOf("98"));
      h.store.getState().syncBrowserTime(h.key, h.video);
      // 0.05 s past the Out is less than the distance of the backstop, 0.1 s.
      h.video.advanceTo(h.timeOf("100") + 0.05);
      h.store.getState().syncBrowserTime(h.key, h.video);
      expect(h.store.getState().isPlaying).toBe(true);
      expect(h.store.getState().playbackStop?.phase).toBe("playing");
      expect(h.video.seeks).toBe(1);

      h.video.advanceTo(h.timeOf("100") + 0.1);
      h.store.getState().syncBrowserTime(h.key, h.video);
      expect(h.store.getState().isPlaying).toBe(false);
      expect(h.video.paused).toBe(true);
      expect(h.video.seeks).toBe(2);
      expect(h.video.currentTime).toBeCloseTo(99.5 / 25, 9);
      expect(h.store.getState().seekTargetSeconds).toBeCloseTo(99 / 25, 9);
      expect(h.store.getState().playbackStop).toBeNull();

      // The window shows again, and the frame of the seek arrives.
      h.seeked("99");
      expect(h.shown()).toBe("99");
      expect(h.video.seeks).toBe(2);
    });

    it("leaves a visible window to the frame callbacks, which stop the playback first", () => {
      const h = attachPlaying(gridSource);
      startSegment(h, "50", "100");
      playFrames(h, 51, 98);
      // A `timeupdate` just past the Out comes before the callback of the last frame.
      h.video.advanceTo(h.timeOf("100") + 0.02);
      h.store.getState().syncBrowserTime(h.key, h.video);
      expect(h.store.getState().playbackStop?.phase).toBe("playing");
      expect(h.video.seeks).toBe(1);
      // The callback of frame 99 then stops the playback with no seek.
      h.present("99");
      expect(h.store.getState().playbackStop?.phase).toBe("stopped");
      expect(h.video.seeks).toBe(1);
      // A later `timeupdate` does nothing in the stopped phase.
      h.video.advanceTo(h.timeOf("100") + 0.3);
      h.store.getState().syncBrowserTime(h.key, h.video);
      expect(h.video.seeks).toBe(1);
    });

    it("waits at least one nominal interval past the Out on a slow rate", () => {
      // 5 fps on 1/5: one interval is 0.2 s, more than the distance of 0.1 s.
      const slow: PlaybackSource = {
        ...gridSource,
        path: "/media/slow.mp4",
        videoTimeBase: { n: 1, d: 5 },
        videoDurationTicks: "50" as TickCount,
        avgFrameRate: { n: 5, d: 1 },
        rFrameRate: { n: 5, d: 1 },
      };
      const h = attachPlaying(slow);
      startSegment(h, "10", "20");
      h.video.advanceTo(h.timeOf("20") + 0.15);
      h.store.getState().syncBrowserTime(h.key, h.video);
      expect(h.store.getState().playbackStop?.phase).toBe("playing");
      h.video.advanceTo(h.timeOf("20") + 0.2);
      h.store.getState().syncBrowserTime(h.key, h.video);
      expect(h.store.getState().playbackStop).toBeNull();
      expect(h.video.currentTime).toBeCloseTo(19.5 / 5, 9);
    });

    it("does not act while the seek to the In runs", () => {
      const h = attachPlaying(gridSource);
      h.video.advanceTo(h.timeOf("200"));
      h.store.getState().playSegment("50" as Pts, "100" as Pts);
      // A seek assigns the element position at once, but a late `timeupdate` must not act before
      // the seek settles.
      h.video.advanceTo(h.timeOf("200"));
      h.store.getState().syncBrowserTime(h.key, h.video);
      expect(h.store.getState().playbackStop?.phase).toBe("playing");
      expect(h.video.seeks).toBe(1);
    });

    it("seeks off the grid to the last tick before the Out", () => {
      const vfr: PlaybackSource = {
        path: "/media/phone-hidden.mp4",
        size: 4096,
        mtime: 1724978400,
        videoTimeBase: { n: 1, d: 90000 },
        videoStartPts: "0" as Pts,
        videoDurationTicks: "900000" as TickCount,
        approximateDurationSeconds: 10,
        avgFrameRate: { n: 2997, d: 100 },
        rFrameRate: { n: 30, d: 1 },
      };
      const h = attachPlaying(vfr);
      startSegment(h, "90000", "180000");
      h.video.advanceTo(2.1);
      h.store.getState().syncBrowserTime(h.key, h.video);
      expect(h.video.seeks).toBe(2);
      expect(h.video.currentTime).toBeCloseTo(aimed(179999 / 90000), 9);
      expect(h.store.getState().playbackStop).toBeNull();
    });
  });

  describe("a late ended event", () => {
    it("does not end a segment playback that started after the end of the media", () => {
      const h = attachPlaying(gridSource);
      h.store.getState().seekToPts("240" as Pts);
      h.seeked("240");
      h.store.getState().play();
      playFrames(h, 241, 249);
      // The element reaches its end, and its `pause` and `ended` events wait in the queue.
      h.video.advanceTo(10);
      h.video.paused = true;
      h.video.ended = true;

      // The user presses / before they run. The seek leaves the end and play starts the element.
      h.store.getState().playSegment("50" as Pts, "100" as Pts);
      h.video.ended = false;
      h.store.getState().syncPause(h.key, h.video);
      h.store.getState().syncEnded(h.key, h.video);
      h.store.getState().syncPlay(h.key, h.video);
      expect(h.store.getState().playbackStop?.phase).toBe("playing");

      h.seeked("50");
      playFrames(h, 51, 99);
      expect(h.store.getState().playbackStop?.phase).toBe("stopped");
      expect(h.shown()).toBe("99");
      expect(h.video.seeks).toBe(2);
    });
  });

  describe("off the grid, after the stop", () => {
    // 23.976 fps on 1/24, as above: the frames lie one tick apart.
    const coarse: PlaybackSource = {
      path: "/media/coarse-after.mkv",
      size: 4096,
      mtime: 1724978500,
      videoTimeBase: { n: 1, d: 24 },
      videoStartPts: "0" as Pts,
      videoDurationTicks: "240" as TickCount,
      approximateDurationSeconds: 10,
      avgFrameRate: { n: 24000, d: 1001 },
      rFrameRate: { n: 24000, d: 1001 },
    };

    it("pauses with no seek on the last tick even when the element passed the Out", () => {
      const h = attachPlaying(coarse);
      startSegment(h, "48", "96");
      playFrames(h, 49, 94);
      h.video.advanceTo(h.timeOf("96") + 0.01);
      h.present("95");
      expect(h.store.getState().playbackStop?.phase).toBe("stopped");
      expect(h.video.seeks).toBe(1);
    });

    it("seeks back for the Out frame, and not for a frame from a seek elsewhere", () => {
      const back = attachPlaying(coarse);
      startSegment(back, "48", "96");
      playFrames(back, 49, 95);
      back.present("96");
      expect(back.video.seeks).toBe(2);
      expect(back.store.getState().playbackStop).toBeNull();

      // The window ends 0.1 s after the Out: two ticks after it lie inside, three lie outside.
      const inside = attachPlaying(coarse);
      startSegment(inside, "48", "96");
      playFrames(inside, 49, 95);
      inside.present("98");
      expect(inside.video.seeks).toBe(2);
      expect(inside.video.currentTime).toBeCloseTo(aimed(95 / 24), 9);

      const elsewhere = attachPlaying(coarse);
      startSegment(elsewhere, "48", "96");
      playFrames(elsewhere, 49, 95);
      elsewhere.present("99");
      expect(elsewhere.video.seeks).toBe(1);
      expect(elsewhere.store.getState().playbackStop).toBeNull();
    });
  });

  describe("a last frame before the frame of the In", () => {
    it("refuses a segment that starts at the end of the extent on the grid", () => {
      // 25 fps on 1/1000, with an extent of 9976 ticks: the last frame, 249, starts at 9960. An
      // In at 9976 has the ADR 028 index 249 too, so only the end of the extent refuses it.
      const shortEnd: PlaybackSource = {
        ...gridSource,
        path: "/media/short-end.mp4",
        videoTimeBase: { n: 1, d: 1000 },
        videoDurationTicks: "9976" as TickCount,
        approximateDurationSeconds: 9.976,
      };
      const h = attachPlaying(shortEnd);
      expect(canPlaySegment(shortEnd, "9976" as Pts, "10000" as Pts)).toBe(false);
      h.store.getState().playSegment("9976" as Pts, "10000" as Pts);
      expect(h.video.seeks).toBe(0);
      expect(h.video.playCalls).toBe(0);
      // A segment that starts on the last frame of the extent still plays.
      expect(canPlaySegment(shortEnd, "9960" as Pts, "10000" as Pts)).toBe(true);
      // A segment past the extent is refused as well.
      expect(canPlaySegment(gridSource, "255" as Pts, "260" as Pts)).toBe(false);
    });

    it("refuses a segment of one tick on a grid whose margin is one tick", () => {
      // 29.97 fps on 1/1000: an exact grid, and one tick is the margin. Frame 30 starts at 1001.
      const ntscMs: PlaybackSource = {
        ...gridSource,
        path: "/media/ntsc-ms.mkv",
        videoTimeBase: { n: 1, d: 1000 },
        videoDurationTicks: "10010" as TickCount,
        avgFrameRate: { n: 30000, d: 1001 },
        rFrameRate: { n: 30000, d: 1001 },
      };
      expect(canPlaySegment(ntscMs, "1001" as Pts, "1002" as Pts)).toBe(false);
      expect(canPlaySegment(ntscMs, "1001" as Pts, "1035" as Pts)).toBe(true);
      // On a grid whose frames start on ticks, one tick holds the start of its frame.
      const ms25: PlaybackSource = {
        ...ntscMs,
        path: "/media/25-ms.mp4",
        avgFrameRate: { n: 25, d: 1 },
        rFrameRate: { n: 25, d: 1 },
      };
      expect(canPlaySegment(ms25, "400" as Pts, "401" as Pts)).toBe(true);
    });
  });

  describe("the number of a segment playback and its stop (ADR 074)", () => {
    /** One write of the store, with the count of the calls of the element before it. */
    interface Write {
      readonly playback: SegmentPlayback | null;
      readonly stop: PlaybackStop | null;
      readonly isPlaying: boolean;
      readonly pauses: number;
      readonly seeks: number;
    }

    /**
     * Records each write of the store from now on, and the writes that published "reached": a new
     * value of segmentPlayback with `reached` true.
     */
    function watch(h: Harness): { writes: Write[]; published: Write[] } {
      const writes: Write[] = [];
      const published: Write[] = [];
      h.store.subscribe((state, prev) => {
        const write: Write = {
          playback: state.segmentPlayback,
          stop: state.playbackStop,
          isPlaying: state.isPlaying,
          pauses: h.video.pauseCalls,
          seeks: h.video.seeks,
        };
        writes.push(write);
        if (
          state.segmentPlayback !== prev.segmentPlayback &&
          state.segmentPlayback?.reached === true
        ) {
          published.push(write);
        }
      });
      return { writes, published };
    }

    /**
     * Expects one publication of "reached" for `id`, as the last write of the store so far, and
     * returns it.
     */
    function expectReachedLast(w: ReturnType<typeof watch>, id: number): Write {
      expect(w.published).toHaveLength(1);
      const write = w.published[0];
      expect(write.playback).toEqual({ id, reached: true });
      expect(w.writes[w.writes.length - 1]).toBe(write);
      return write;
    }

    /** 25 fps on 1/1000: 40 ticks for each frame, with the extent `extent` in ticks. */
    const msSource = (extent: string): PlaybackSource => ({
      path: `/media/reached-${extent}.mp4`,
      size: 4096,
      mtime: 1724978600,
      videoTimeBase: { n: 1, d: 1000 },
      videoStartPts: "0" as Pts,
      videoDurationTicks: extent as TickCount,
      approximateDurationSeconds: Number(extent) / 1000,
      avgFrameRate: { n: 25, d: 1 },
      rFrameRate: { n: 25, d: 1 },
    });
    const msFrame = (k: number): string => String(k * 40);

    /** Attaches a new element of `source` to `store` and calibrates it on its first frame. */
    function attachAgain(store: PlaybackStore, source: PlaybackSource): PlayingVideo {
      const video = createPlayingVideo(10);
      const key = getSourceRevisionKey(source);
      store.getState().attach(source, video);
      store.getState().syncReady(key, video);
      store.getState().syncPresentedFrame(key, 0, 1, video);
      expect(store.getState().calibrationStatus).toBe("ready");
      return video;
    }

    describe("the number", () => {
      it("gives an accepted playback a new number, not reached, in the write of its stop point", () => {
        const h = attachPlaying(gridSource);
        expect(h.store.getState().segmentPlayback).toBeNull();
        const w = watch(h);
        h.store.getState().playSegment("50" as Pts, "100" as Pts);
        expect(h.store.getState().segmentPlayback).toEqual({ id: 1, reached: false });
        const first = w.writes.findIndex((write) => write.stop !== null);
        expect(first).toBeGreaterThanOrEqual(0);
        expect(w.writes[first].playback).toEqual({ id: 1, reached: false });
        expect(w.writes.slice(0, first).every((write) => write.playback === null)).toBe(
          true,
        );
      });

      it("gives a second segment a new number, and no write pairs a stop point with the other number", () => {
        const h = attachPlaying(gridSource);
        startSegment(h, "50", "100");
        playFrames(h, 51, 70);
        const w = watch(h);
        h.store.getState().playSegment("150" as Pts, "160" as Pts);
        expect(h.store.getState().segmentPlayback).toEqual({ id: 2, reached: false });
        h.seeked("150");
        playFrames(h, 151, 159);
        expect(h.store.getState().segmentPlayback).toEqual({ id: 2, reached: true });
        expect(w.published).toHaveLength(1);
        for (const write of w.writes) {
          if (write.stop?.inPts === "50") {
            expect(write.playback?.id).toBe(1);
          }
          if (write.stop?.inPts === "150") {
            expect(write.playback?.id).toBe(2);
          }
        }
      });

      it("gives a new number, not reached, to a playback after one that reached its stop", () => {
        const h = attachPlaying(gridSource);
        startSegment(h, "50", "100");
        playFrames(h, 51, 99);
        expect(h.store.getState().segmentPlayback).toEqual({ id: 1, reached: true });
        startSegment(h, "150", "160");
        expect(h.store.getState().segmentPlayback).toEqual({ id: 2, reached: false });
        const w = watch(h);
        playFrames(h, 151, 159);
        expectReachedLast(w, 2);
      });

      it("gives no number for each call that returns early", () => {
        const key = getSourceRevisionKey(gridSource);
        const play = (store: PlaybackStore): void => {
          store.getState().playSegment("50" as Pts, "100" as Pts);
          expect(store.getState().playbackStop).toBeNull();
          expect(store.getState().segmentPlayback).toBeNull();
        };

        // No element.
        play(createPlaybackStore());

        // An element with no metadata.
        const unready = createPlaybackStore();
        unready.getState().attach(gridSource, createPlayingVideo(10));
        play(unready);

        // A calibration that is open, and then unavailable.
        const uncalibrated = createPlaybackStore();
        const video = createPlayingVideo(10);
        uncalibrated.getState().attach(gridSource, video);
        uncalibrated.getState().syncReady(key, video);
        expect(uncalibrated.getState().calibrationStatus).toBe("calibrating");
        play(uncalibrated);
        uncalibrated.getState().syncPresentationUnavailable(key, video);
        play(uncalibrated);

        // A decode stall.
        const stalled = attachPlaying(gridSource);
        expect(
          stalled.store.getState().syncDecodeStall(stalled.key, stalled.video),
        ).toBe(true);
        play(stalled.store);

        // A segment that holds no frame.
        const empty = attachPlaying(gridSource);
        empty.store.getState().playSegment("100" as Pts, "50" as Pts);
        expect(empty.store.getState().segmentPlayback).toBeNull();

        // A seek to the In that fails: PTS 0 lies before the start of the browser timeline.
        const failed = attachPlaying({ ...gridSource, videoStartPts: "100" as Pts });
        failed.store.getState().playSegment("0" as Pts, "150" as Pts);
        expect(failed.store.getState().error).toBe("seekFailed");
        expect(failed.store.getState().segmentPlayback).toBeNull();
      });

      it("gives no number when the play does not start, and keeps the last number", () => {
        const store = createPlaybackStore();
        let refuse = false;
        const video = createFakeVideo({
          playImpl: () => {
            if (refuse) {
              throw new DOMException("blocked", "NotAllowedError");
            }
            return Promise.resolve();
          },
        });
        const key = getSourceRevisionKey(gridSource);
        store.getState().attach(gridSource, video);
        store.getState().syncReady(key, video);
        store.getState().syncPresentedFrame(key, 0, 1, video);
        store.getState().playSegment("50" as Pts, "100" as Pts);
        const accepted = store.getState().segmentPlayback;
        expect(accepted).toEqual({ id: 1, reached: false });

        refuse = true;
        store.getState().playSegment("150" as Pts, "160" as Pts);
        expect(store.getState().isPlaying).toBe(false);
        expect(store.getState().error).toBe("playbackFailed");
        expect(store.getState().playbackStop).toBeNull();
        expect(store.getState().segmentPlayback).toBe(accepted);
      });

      it("keeps the last number for a call that it refuses or whose seek fails", () => {
        const h = attachPlaying({ ...gridSource, videoStartPts: "100" as Pts });
        startSegment(h, "110", "150");
        playFrames(h, 111, 149);
        const reached = h.store.getState().segmentPlayback;
        expect(reached).toEqual({ id: 1, reached: true });

        h.store.getState().playSegment("200" as Pts, "150" as Pts);
        expect(h.store.getState().segmentPlayback).toBe(reached);
        h.store.getState().playSegment("0" as Pts, "150" as Pts);
        expect(h.store.getState().error).toBe("seekFailed");
        expect(h.store.getState().segmentPlayback).toBe(reached);
      });

      it("keeps the number through a detach and a reset, and never gives it again", () => {
        const h = attachPlaying(gridSource);
        startSegment(h, "50", "100");
        playFrames(h, 51, 99);
        const reached = h.store.getState().segmentPlayback;
        expect(reached).toEqual({ id: 1, reached: true });

        h.store.getState().detach(h.key, h.video);
        expect(h.store.getState().segmentPlayback).toBe(reached);
        attachAgain(h.store, gridSource);
        h.store.getState().playSegment("50" as Pts, "100" as Pts);
        expect(h.store.getState().segmentPlayback).toEqual({ id: 2, reached: false });

        h.store.getState().reset();
        expect(h.store.getState().segmentPlayback).toEqual({ id: 2, reached: false });
        attachAgain(h.store, gridSource);
        h.store.getState().playSegment("50" as Pts, "100" as Pts);
        expect(h.store.getState().segmentPlayback).toEqual({ id: 3, reached: false });
      });

      it("counts on from the number of an initial state", () => {
        const store = createPlaybackStore({
          segmentPlayback: { id: 7, reached: true },
        });
        attachAgain(store, gridSource);
        store.getState().playSegment("50" as Pts, "100" as Pts);
        expect(store.getState().segmentPlayback).toEqual({ id: 8, reached: false });
      });
    });

    describe("reached, one time, as the last write of the handler that made the stop", () => {
      it("the pause on the last frame, after the pause", () => {
        const h = attachPlaying(gridSource);
        startSegment(h, "50", "100");
        playFrames(h, 51, 98);
        const w = watch(h);
        const pauses = h.video.pauseCalls;
        h.frame("99");
        const write = expectReachedLast(w, 1);
        expect(write.pauses).toBe(pauses + 1);
        expect(write.seeks).toBe(1);
        expect(write.isPlaying).toBe(false);
        expect(write.stop?.phase).toBe("stopped");

        // The pause event of the stop, the same frame again and a later timeupdate add nothing.
        h.store.getState().syncPause(h.key, h.video);
        h.present("99");
        h.store.getState().syncBrowserTime(h.key, h.video);
        expect(w.published).toHaveLength(1);
        expect(h.store.getState().segmentPlayback).toEqual({ id: 1, reached: true });
      });

      it("the seek back from a frame after the last frame, after the pause and the start of the seek", () => {
        const h = attachPlaying(gridSource);
        startSegment(h, "50", "100");
        playFrames(h, 51, 98);
        const w = watch(h);
        const pauses = h.video.pauseCalls;
        h.frame("100");
        const write = expectReachedLast(w, 1);
        // The stop pauses, and the frame step of the seek back pauses again.
        expect(write.pauses).toBeGreaterThan(pauses);
        expect(write.seeks).toBe(2);
        expect(write.stop).toBeNull();
        expect(h.video.currentTime).toBeCloseTo(99.5 / 25, 9);

        // The events of the seek back add nothing.
        h.store.getState().syncSeeking(h.key, h.video);
        h.seeked("99");
        expect(w.published).toHaveLength(1);
      });

      it("no second time for a frame in the seek-back window after the stop", () => {
        const h = attachPlaying(gridSource);
        startSegment(h, "50", "100");
        playFrames(h, 51, 99);
        const reached = h.store.getState().segmentPlayback;
        expect(reached).toEqual({ id: 1, reached: true });
        const w = watch(h);
        h.present("100");
        expect(h.video.seeks).toBe(2);
        expect(h.store.getState().playbackStop).toBeNull();
        expect(w.published).toHaveLength(0);
        expect(h.store.getState().segmentPlayback).toBe(reached);
      });

      it("the stop of the clock with a seek back, after the pause and the start of the seek", () => {
        const h = attachPlaying(gridSource);
        startSegment(h, "50", "100");
        const w = watch(h);
        const pauses = h.video.pauseCalls;
        h.video.advanceTo(h.timeOf("100") + 0.1);
        h.store.getState().syncBrowserTime(h.key, h.video);
        const write = expectReachedLast(w, 1);
        expect(write.pauses).toBeGreaterThan(pauses);
        expect(write.seeks).toBe(2);
        expect(write.stop).toBeNull();
        h.store.getState().syncPause(h.key, h.video);
        h.seeked("99");
        expect(w.published).toHaveLength(1);
      });

      it("the stop of the clock with the pause alone, when the segment ends with the video", () => {
        const h = attachPlaying(msSource("10000"), { duration: 10.5 });
        startSegment(h, msFrame(240), "10000");
        const w = watch(h);
        const pauses = h.video.pauseCalls;
        h.video.advanceTo(10.1);
        h.store.getState().syncBrowserTime(h.key, h.video);
        const write = expectReachedLast(w, 1);
        expect(write.pauses).toBe(pauses + 1);
        expect(write.seeks).toBe(1);
        expect(write.stop).toBeNull();
        h.store.getState().syncPause(h.key, h.video);
        expect(w.published).toHaveLength(1);
      });

      it("the end of the media with a seek back, at an `ended` event with no `pause` before it", () => {
        const h = attachPlaying(gridSource);
        startSegment(h, "50", "100");
        playFrames(h, 51, 98);
        h.video.advanceTo(10);
        h.video.paused = true;
        h.video.ended = true;
        const w = watch(h);
        h.store.getState().syncEnded(h.key, h.video);
        const write = expectReachedLast(w, 1);
        expect(write.seeks).toBe(2);
        expect(write.stop).toBeNull();
        expect(write.isPlaying).toBe(false);
      });

      it("the end of the media with no seek when the segment ends with the video, at its `pause` event", () => {
        const h = attachPlaying(msSource("10000"), { duration: 10.5 });
        startSegment(h, msFrame(240), "10000");
        for (let k = 241; k <= 248; k++) {
          h.frame(msFrame(k));
        }
        h.video.advanceTo(10.5);
        h.video.paused = true;
        h.video.ended = true;
        const w = watch(h);
        h.store.getState().syncPause(h.key, h.video);
        const write = expectReachedLast(w, 1);
        expect(write.seeks).toBe(1);
        expect(write.stop).toBeNull();
        expect(write.isPlaying).toBe(false);
        // The `ended` event that follows adds nothing.
        h.store.getState().syncEnded(h.key, h.video);
        expect(w.published).toHaveLength(1);
      });

      it("the end of the media with no seek when the Out lies at the position where the element ended", () => {
        // The extent claims frames 250 and 251 that the file does not have, so the element ends
        // at 10 s, exactly at the Out. The last frame of the segment, 249, is not the last frame
        // of the extent, so the store compares the Out with the position (not endsWithVideo). The
        // callback of frame 249 does not run before the end.
        const h = attachPlaying(msSource("10080"), { duration: 10 });
        startSegment(h, msFrame(240), "10000");
        for (let k = 241; k <= 248; k++) {
          h.frame(msFrame(k));
        }
        expect(h.store.getState().isPlaying).toBe(true);
        h.video.advanceTo(10);
        h.video.paused = true;
        h.video.ended = true;
        const w = watch(h);
        h.store.getState().syncPause(h.key, h.video);
        const write = expectReachedLast(w, 1);
        expect(write.seeks).toBe(1);
        expect(write.stop).toBeNull();
        h.store.getState().syncEnded(h.key, h.video);
        expect(w.published).toHaveLength(1);
      });

      it("the end of the media with no seek when the extent ends after the last frame of the file", () => {
        // The extent claims a frame 250 that the file does not have, so the element ends first.
        // The Out is the end of the extent, so the segment ends with the video (endsWithVideo).
        const h = attachPlaying(msSource("10040"), { duration: 10 });
        startSegment(h, msFrame(240), "10040");
        for (let k = 241; k <= 249; k++) {
          h.frame(msFrame(k));
        }
        expect(h.store.getState().isPlaying).toBe(true);
        h.video.advanceTo(10);
        h.video.paused = true;
        h.video.ended = true;
        const w = watch(h);
        h.store.getState().syncPause(h.key, h.video);
        const write = expectReachedLast(w, 1);
        expect(write.seeks).toBe(1);
        expect(write.stop).toBeNull();
        h.store.getState().syncEnded(h.key, h.video);
        expect(w.published).toHaveLength(1);
      });
    });

    describe("nothing for each other end of a segment playback", () => {
      const ends: readonly (readonly [string, (h: Harness) => void])[] = [
        ["pause", (h) => h.store.getState().pause()],
        ["Space", (h) => h.store.getState().togglePlayback()],
        ["play", (h) => h.store.getState().play()],
        ["a click", (h) => h.store.getState().seekToPts("20" as Pts)],
        [
          "a scrub seek",
          (h) => h.store.getState().seekToPts("20" as Pts, { scrub: true }),
        ],
        [
          "a click that keeps playing",
          (h) => h.store.getState().seekToPts("60" as Pts, { keepPlaying: true }),
        ],
        ["an approximate seek", (h) => h.store.getState().seekApproximate(1)],
        ["a jump to a frame", (h) => h.store.getState().seekToFrameIndex(249)],
        ["a frame step", (h) => h.store.getState().seekNominal(1)],
        ["a decode stall", (h) => h.store.getState().syncDecodeStall(h.key, h.video)],
        ["a detach", (h) => h.store.getState().detach(h.key, h.video)],
        ["a reset", (h) => h.store.getState().reset()],
        ["a loss of readiness", (h) => h.store.getState().syncUnready(h.key, h.video)],
        [
          "an attach of another source",
          (h) => h.store.getState().attach(otherSource, createPlayingVideo(10)),
        ],
        [
          "a new element on the path of a recalibration",
          (h) => h.store.getState().replacePreviewElement(h.key),
        ],
        [
          "a loss of the calibration",
          (h) => h.store.getState().syncPresentationUnavailable(h.key, h.video),
        ],
        [
          "a pause from the system",
          (h) => {
            h.video.pause();
            h.store.getState().syncPause(h.key, h.video);
          },
        ],
      ];

      it.each(ends)("%s", (_name, end) => {
        const h = attachPlaying(gridSource);
        startSegment(h, "50", "100");
        playFrames(h, 51, 70);
        const w = watch(h);
        end(h);
        expect(h.store.getState().playbackStop).toBeNull();
        expect(h.store.getState().segmentPlayback).toEqual({ id: 1, reached: false });
        // Nothing later reads as the stop of that playback.
        playFrames(h, 71, 110);
        h.store.getState().syncBrowserTime(h.key, h.video);
        expect(w.published).toHaveLength(0);
        expect(h.store.getState().segmentPlayback).toEqual({ id: 1, reached: false });
      });

      it("a play that fails", async () => {
        const store = createPlaybackStore();
        const video = createFakeVideo({
          playImpl: () =>
            Promise.reject(new DOMException("blocked", "NotAllowedError")),
        });
        const key = getSourceRevisionKey(gridSource);
        store.getState().attach(gridSource, video);
        store.getState().syncReady(key, video);
        store.getState().syncPresentedFrame(key, 0, 1, video);
        store.getState().playSegment("50" as Pts, "100" as Pts);
        expect(store.getState().segmentPlayback).toEqual({ id: 1, reached: false });
        await flushAsync();
        expect(store.getState().error).toBe("playbackFailed");
        expect(store.getState().playbackStop).toBeNull();
        expect(store.getState().segmentPlayback).toEqual({ id: 1, reached: false });
      });

      it("a seek that fails", () => {
        const h = attachPlaying({ ...gridSource, videoStartPts: "100" as Pts });
        startSegment(h, "110", "150");
        playFrames(h, 111, 120);
        const w = watch(h);
        h.store.getState().seekToPts("0" as Pts);
        expect(h.store.getState().error).toBe("seekFailed");
        expect(h.store.getState().playbackStop).toBeNull();
        expect(h.store.getState().segmentPlayback).toEqual({ id: 1, reached: false });
        expect(w.published).toHaveLength(0);
      });

      it("a seek that the store did not make, while the segment plays and after its stop", () => {
        const h = attachPlaying(gridSource);
        startSegment(h, "50", "100");
        playFrames(h, 51, 70);
        const w = watch(h);
        // While the segment plays, the store cannot tell the event from the late one of the seek
        // to the In: it keeps the stop point and publishes nothing.
        h.store.getState().syncSeeking(h.key, h.video);
        expect(h.store.getState().playbackStop?.phase).toBe("playing");
        expect(w.published).toHaveLength(0);

        // After the stop, the event drops the stop point and publishes nothing more.
        playFrames(h, 71, 99);
        expect(w.published).toHaveLength(1);
        const reached = h.store.getState().segmentPlayback;
        h.video.currentTime = h.timeOf("150");
        h.store.getState().syncSeeking(h.key, h.video);
        expect(h.store.getState().playbackStop).toBeNull();
        h.seeked("150");
        expect(w.published).toHaveLength(1);
        expect(h.store.getState().segmentPlayback).toBe(reached);
      });

      it("a late `ended` event of an earlier end keeps the stop point and the number, and ends the play session", () => {
        const h = attachPlaying(gridSource);
        h.store.getState().seekToPts("240" as Pts);
        h.seeked("240");
        h.store.getState().play();
        playFrames(h, 241, 249);
        h.video.advanceTo(10);
        h.video.paused = true;
        h.video.ended = true;

        // The user plays a segment before the `pause` and `ended` events of the end run.
        h.store.getState().playSegment("50" as Pts, "100" as Pts);
        h.video.ended = false;
        const w = watch(h);
        // The `pause` event finds the element playing again, and it changes nothing.
        h.store.getState().syncPause(h.key, h.video);
        expect(h.store.getState().isPlaying).toBe(true);
        // The preview drops such an `ended` event (dispatchEndedEvent). When the store gets it,
        // the stop point and the number stay, but the event ends the play session: the store
        // reports no playback while the element plays.
        h.store.getState().syncEnded(h.key, h.video);
        expect(h.store.getState().playbackStop?.phase).toBe("playing");
        expect(h.store.getState().segmentPlayback).toEqual({ id: 1, reached: false });
        expect(h.store.getState().isPlaying).toBe(false);
        expect(h.video.paused).toBe(false);
        expect(w.published).toHaveLength(0);

        // The element plays on, and the stop still ends the segment playback.
        h.seeked("50");
        playFrames(h, 51, 99);
        expectReachedLast(w, 1);
      });
    });

    describe("an element that something else paused", () => {
      it("is no stop for the frame test away from the end of the media", () => {
        const h = attachPlaying(gridSource);
        startSegment(h, "50", "100");
        playFrames(h, 51, 98);
        const w = watch(h);
        // The system pauses the element. The callbacks of the last frame and of a frame after it
        // run before its `pause` event.
        h.video.pause();
        const pauses = h.video.pauseCalls;
        h.present("99");
        h.present("100");
        expect(h.video.pauseCalls).toBe(pauses);
        expect(h.video.seeks).toBe(1);
        expect(h.store.getState().playbackStop?.phase).toBe("playing");
        expect(w.published).toHaveLength(0);

        // The `pause` event then drops the stop point, as for any pause from the system.
        h.store.getState().syncPause(h.key, h.video);
        expect(h.store.getState().playbackStop).toBeNull();
        expect(h.store.getState().isPlaying).toBe(false);
        expect(h.store.getState().segmentPlayback).toEqual({ id: 1, reached: false });
        expect(w.published).toHaveLength(0);
      });

      it("is no stop for the clock test away from the end of the media", () => {
        const h = attachPlaying(gridSource);
        startSegment(h, "50", "100");
        const w = watch(h);
        // A hidden window: the system pauses the element past the Out, and a `timeupdate` runs
        // before the `pause` event.
        h.video.advanceTo(h.timeOf("100") + 0.2);
        h.video.pause();
        const pauses = h.video.pauseCalls;
        h.store.getState().syncBrowserTime(h.key, h.video);
        expect(h.video.pauseCalls).toBe(pauses);
        expect(h.video.seeks).toBe(1);
        expect(h.store.getState().playbackStop?.phase).toBe("playing");

        h.store.getState().syncPause(h.key, h.video);
        expect(h.store.getState().playbackStop).toBeNull();
        expect(h.store.getState().segmentPlayback).toEqual({ id: 1, reached: false });
        expect(w.published).toHaveLength(0);
      });

      it("still stops in the frame test at the end of the media, where the browser paused it", () => {
        const h = attachPlaying(gridSource);
        startSegment(h, "240", "250");
        playFrames(h, 241, 248);
        // The element reaches its end before the callback of its last frame runs.
        h.video.advanceTo(10);
        h.video.paused = true;
        h.video.ended = true;
        const w = watch(h);
        h.present("249");
        const write = expectReachedLast(w, 1);
        expect(write.stop?.phase).toBe("stopped");
        expect(h.video.seeks).toBe(1);
        h.store.getState().syncPause(h.key, h.video);
        h.store.getState().syncEnded(h.key, h.video);
        expect(w.published).toHaveLength(1);
      });

      it("still stops in the clock test at the end of the media, where the browser paused it", () => {
        const h = attachPlaying(gridSource);
        startSegment(h, "50", "100");
        // A hidden window: the `timeupdate` of the end runs before its `pause` and `ended`.
        h.video.advanceTo(10);
        h.video.paused = true;
        h.video.ended = true;
        const w = watch(h);
        h.store.getState().syncBrowserTime(h.key, h.video);
        const write = expectReachedLast(w, 1);
        expect(write.seeks).toBe(2);
        expect(h.video.currentTime).toBeCloseTo(99.5 / 25, 9);
        h.store.getState().syncPause(h.key, h.video);
        h.store.getState().syncEnded(h.key, h.video);
        expect(w.published).toHaveLength(1);
      });
    });

    describe("a frame that leads the position before the playback is confirmed", () => {
      /**
       * A seek toward frame 200 runs when Play Segment starts. The play of Play Segment flushes
       * its seek to the In over it, and that seek ends. Only then does the frame callback of
       * frame 200 run (ADR 022). The element stands at the In.
       */
      function lateFrameAfterSeekToIn(late: string, inPts: string, outPts: string) {
        const h = attachPlaying(gridSource);
        h.store.getState().seekToPts(late as Pts);
        expect(h.video.seeking).toBe(true);
        h.store.getState().playSegment(inPts as Pts, outPts as Pts);
        expect(h.store.getState().playbackStop?.phase).toBe("playing");
        expect(h.video.currentTime).toBe(aimed(h.timeOf(inPts)));
        const w = watch(h);
        h.video.seeking = false;
        h.store.getState().syncSeeked(h.key, h.video);
        const seeks = h.video.seeks;
        const pauses = h.video.pauseCalls;
        h.present(late);
        expect(h.shown()).toBe(late);
        expect(h.video.paused).toBe(false);
        expect(h.video.pauseCalls).toBe(pauses);
        expect(h.video.seeks).toBe(seeks);
        expect(h.store.getState().isPlaying).toBe(true);
        expect(h.store.getState().playbackStop?.phase).toBe("playing");
        expect(h.store.getState().segmentPlayback).toEqual({ id: 1, reached: false });
        expect(w.published).toHaveLength(0);
        return { h, w };
      }

      it("does not stop a segment playback for a frame of the seek before its seek to the In", () => {
        const { h, w } = lateFrameAfterSeekToIn("200", "50", "100");
        // The frames of the segment come, and the stop on frame 99 publishes "reached" one time.
        h.present("50");
        playFrames(h, 51, 98);
        expect(h.store.getState().isPlaying).toBe(true);
        h.frame("99");
        const write = expectReachedLast(w, 1);
        expect(write.stop?.phase).toBe("stopped");
        expect(h.video.paused).toBe(true);
      });

      it("does not take a late frame that is the last frame of a long segment as its rest", () => {
        const { h, w } = lateFrameAfterSeekToIn("99", "50", "100");
        expect(h.store.getState().playbackStop).toEqual({
          inPts: "50",
          outPts: "100",
          phase: "playing",
        });
        h.present("50");
        playFrames(h, 51, 99);
        expectReachedLast(w, 1);
      });

      it("stops by the clock when no frame comes after the late frame", () => {
        const { h, w } = lateFrameAfterSeekToIn("200", "50", "100");
        // A hidden window: no frame of the segment comes.
        h.video.advanceTo(h.timeOf("100") + 0.1);
        h.store.getState().syncBrowserTime(h.key, h.video);
        const write = expectReachedLast(w, 1);
        expect(write.stop).toBeNull();
        expect(h.video.paused).toBe(true);
        expect(h.video.currentTime).toBeCloseTo(99.5 / 25, 9);
      });

      it("still stops on a last frame that leads the position by less than the tolerance", () => {
        const h = attachPlaying(gridSource);
        startSegment(h, "50", "100");
        playFrames(h, 51, 98);
        const w = watch(h);
        // The web view samples the position a little before the frame on screen.
        h.video.advanceTo(h.timeOf("99") - 0.05);
        h.present("99");
        const write = expectReachedLast(w, 1);
        expect(write.stop?.phase).toBe("stopped");
        expect(h.video.seeks).toBe(1);
      });

      it("stops at once on the last frame of a confirmed playback whose clock trails", () => {
        const h = attachPlaying(gridSource);
        startSegment(h, "50", "100");
        playFrames(h, 51, 98);
        const w = watch(h);
        // The callback of frame 99 at 3.96 s, with the position at 3.84 s: 0.12 s behind.
        h.video.advanceTo(3.84);
        h.present("99");
        const write = expectReachedLast(w, 1);
        expect(write.stop?.phase).toBe("stopped");
        expect(write.isPlaying).toBe(false);
        expect(h.video.seeks).toBe(1);
      });

      /**
       * Starts segment `inPts` to `outPts`, and lets its seek to the In end with no frame, as a
       * web view that has not presented the In yet. The playback is not confirmed.
       */
      function startUnconfirmed(h: Harness, inPts: string, outPts: string): void {
        h.store.getState().playSegment(inPts as Pts, outPts as Pts);
        expect(h.store.getState().playbackStop?.phase).toBe("playing");
        h.video.seeking = false;
        h.store.getState().syncSeeked(h.key, h.video);
      }

      /** Presents frames `from` to `to` with a position that trails each one by 0.2 s. */
      function trailFrames(h: Harness, from: number, to: number): void {
        for (let k = from; k <= to; k++) {
          h.video.advanceTo(h.timeOf(String(k)) - 0.2);
          h.present(String(k));
        }
      }

      /** Expects that the segment playback 1 still plays, with nothing published. */
      function expectStillPlaying(h: Harness, w: ReturnType<typeof watch>): void {
        expect(h.video.paused).toBe(false);
        expect(h.store.getState().isPlaying).toBe(true);
        expect(h.store.getState().playbackStop?.phase).toBe("playing");
        expect(h.store.getState().segmentPlayback).toEqual({ id: 1, reached: false });
        expect(w.published).toHaveLength(0);
      }

      it("does not stop for a late frame of the last frame before any new frame, and stops on it later", () => {
        // A seek toward frame 53 runs, and Play Segment 50 to 53 starts. Its seek to the In ends
        // at 2.00 s, and only then does the old callback of frame 53 (2.12 s) run: it is in doubt.
        const { h, w } = lateFrameAfterSeekToIn("53", "50", "54");
        // A `timeupdate` at 2.035 s, before the callback of frame 50.
        h.video.advanceTo(2.035);
        h.store.getState().syncBrowserTime(h.key, h.video);
        expectStillPlaying(h, w);
        // The frames of the segment come, and the stop on frame 53 publishes one time.
        playFrames(h, 50, 52);
        expectStillPlaying(h, w);
        h.frame("53");
        const write = expectReachedLast(w, 1);
        expect(write.stop).toMatchObject({ phase: "stopped", restPts: "53" });
      });

      it("lets the clock test stop a playback whose only frame is in doubt, with its seek back", () => {
        const { h, w } = lateFrameAfterSeekToIn("53", "50", "54");
        // A hidden window: no newer frame, and a `timeupdate` at 2.30 s, past the clock test at
        // 2.26 s.
        h.video.advanceTo(2.3);
        h.store.getState().syncBrowserTime(h.key, h.video);
        const write = expectReachedLast(w, 1);
        expect(write.stop).toBeNull();
        expect(h.video.seeks).toBe(3);
        expect(h.video.currentTime).toBeCloseTo(53.5 / 25, 9);
      });

      it("confirms by the second frame while the clock trails, and stops on the last frame at once", () => {
        const h = attachPlaying(gridSource);
        const w = watch(h);
        startUnconfirmed(h, "50", "100");
        // The frame of the In leads the position by 0.2 s: it is in doubt.
        trailFrames(h, 50, 50);
        // The second frame, with another media time, confirms the playback.
        trailFrames(h, 51, 98);
        expectStillPlaying(h, w);
        trailFrames(h, 99, 99);
        const write = expectReachedLast(w, 1);
        expect(write.stop).toMatchObject({ phase: "stopped", restPts: "99" });
        expect(h.video.seeks).toBe(1);
      });

      it("keeps the same frame in doubt when it is reported two times", () => {
        const { h, w } = lateFrameAfterSeekToIn("99", "50", "100");
        h.present("99");
        expectStillPlaying(h, w);
        expect(h.video.seeks).toBe(2);
      });

      it("stops at once on a last frame that is the first frame after the seek and leads by less than the tolerance", () => {
        const h = attachPlaying(gridSource);
        const w = watch(h);
        startUnconfirmed(h, "50", "100");
        h.video.advanceTo(h.timeOf("99") - 0.05);
        h.present("99");
        const write = expectReachedLast(w, 1);
        expect(write.stop).toMatchObject({ phase: "stopped", restPts: "99" });
      });

      it("confirms by a frame after the last frame when the last frame was in doubt, and seeks back", () => {
        const h = attachPlaying(gridSource);
        const w = watch(h);
        startUnconfirmed(h, "50", "100");
        h.video.advanceTo(h.timeOf("99") - 0.2);
        h.present("99");
        expectStillPlaying(h, w);
        h.video.advanceTo(h.timeOf("100") - 0.2);
        h.present("100");
        const write = expectReachedLast(w, 1);
        expect(write.stop).toBeNull();
        expect(h.video.seeks).toBe(2);
        expect(h.video.currentTime).toBeCloseTo(99.5 / 25, 9);
      });

      it("opens the doubt again at a seek of the system during a confirmed playback", () => {
        const h = attachPlaying(gridSource);
        startSegment(h, "50", "100");
        playFrames(h, 51, 70);
        const w = watch(h);
        h.video.seeking = true;
        h.store.getState().syncSeeking(h.key, h.video);
        expect(h.store.getState().playbackStop?.phase).toBe("playing");
        h.video.seeking = false;
        h.store.getState().syncSeeked(h.key, h.video);
        // A late frame that meets the stop and leads the position does nothing.
        h.present("99");
        expectStillPlaying(h, w);
        expect(h.video.seeks).toBe(1);

        // The frames of the playback come again, and the stop on frame 99 publishes one time.
        playFrames(h, 71, 99);
        expectReachedLast(w, 1);
      });

      it("opens the doubt at a seek of the store over a gap before its `seeking` event runs", () => {
        const h = attachPlaying(gridSource);
        startSegment(h, "50", "100");
        playFrames(h, 51, 55);
        const w = watch(h);
        // The seek over a gap keeps the stop point and the playback (ADR 046).
        h.store.getState().seekApproximate(2.4, { keepPlaying: true, overGap: true });
        expect(h.store.getState().playbackStop?.phase).toBe("playing");
        expect(h.video.seeks).toBe(2);
        h.video.seeking = false;
        h.store.getState().syncSeeked(h.key, h.video);
        // The `seeking` event of that seek has not run. A late frame that meets the stop and
        // leads the position does nothing.
        h.present("99");
        expectStillPlaying(h, w);
        h.store.getState().syncSeeking(h.key, h.video);
        expectStillPlaying(h, w);

        playFrames(h, 61, 99);
        expectReachedLast(w, 1);
      });

      it("holds a frame in doubt again after a seek that keeps the stop point", () => {
        // The late frame 99 is in doubt, and the playback is not confirmed.
        const { h, w } = lateFrameAfterSeekToIn("99", "50", "100");
        // A seek of the system keeps the stop point in the "playing" phase.
        h.video.seeking = true;
        h.store.getState().syncSeeking(h.key, h.video);
        h.video.seeking = false;
        h.store.getState().syncSeeked(h.key, h.video);
        expect(h.store.getState().playbackStop?.phase).toBe("playing");
        // A frame with another media time leads the position and meets the stop. The frame in
        // doubt from before the seek is gone, so this frame is in doubt, and it does not confirm.
        h.present("100");
        expectStillPlaying(h, w);
        expect(h.video.seeks).toBe(2);
      });

      it("opens the doubt at a repair seek before its `seeking` event runs", () => {
        // A grid on 1/1000, where a frame holds a seek 3 ms from its target.
        const h = attachPlaying(msSource("10000"));
        startSegment(h, msFrame(50), msFrame(100));
        for (let k = 51; k <= 55; k++) {
          h.frame(msFrame(k));
        }
        const w = watch(h);
        // The element stands at the target that the repair names, so the repair seeks 3 ms from
        // it while the segment playback runs (ADR 046).
        h.store.getState().repairSeek(h.key, h.video, h.video.currentTime);
        expect(h.video.seeks).toBe(2);
        expect(h.store.getState().playbackStop?.phase).toBe("playing");
        h.video.seeking = false;
        h.store.getState().syncSeeked(h.key, h.video);
        // The `seeking` event of the repair has not run. A late frame that meets the stop and
        // leads the position does nothing.
        h.present(msFrame(99));
        expectStillPlaying(h, w);
        h.store.getState().syncSeeking(h.key, h.video);

        for (let k = 56; k <= 99; k++) {
          h.frame(msFrame(k));
        }
        expectReachedLast(w, 1);
      });

      it("drops the frame in doubt with its stop point at a new Play Segment", () => {
        const { h, w } = lateFrameAfterSeekToIn("99", "50", "100");
        h.store.getState().playSegment("150" as Pts, "160" as Pts);
        h.video.seeking = false;
        h.store.getState().syncSeeked(h.key, h.video);
        // The first frame of the new playback leads the position and meets its stop. The frame in
        // doubt of the old playback does not confirm the new one, so this frame is in doubt.
        h.present("159");
        expect(h.store.getState().playbackStop).toEqual({
          inPts: "150",
          outPts: "160",
          phase: "playing",
        });
        expect(h.store.getState().segmentPlayback).toEqual({ id: 2, reached: false });
        expect(h.store.getState().isPlaying).toBe(true);
        expect(w.published).toHaveLength(0);
      });

      it("takes the first frame when the position is not a finite number", () => {
        const h = attachPlaying(gridSource);
        const w = watch(h);
        startUnconfirmed(h, "50", "100");
        h.video.advanceTo(Number.NaN);
        h.present("99");
        const write = expectReachedLast(w, 1);
        expect(write.stop?.phase).toBe("stopped");
      });

      it("does nothing for a second frame when something else paused the element", () => {
        const { h, w } = lateFrameAfterSeekToIn("200", "50", "100");
        h.video.pause();
        const pauses = h.video.pauseCalls;
        const seeks = h.video.seeks;
        h.present("99");
        expect(h.video.pauseCalls).toBe(pauses);
        expect(h.video.seeks).toBe(seeks);
        expect(h.store.getState().playbackStop?.phase).toBe("playing");
        expect(h.store.getState().segmentPlayback).toEqual({ id: 1, reached: false });
        expect(w.published).toHaveLength(0);
      });
    });

    describe("an element that reports its end during a seek", () => {
      it("is no end of the media: the scrub of the system drops the stop point and publishes nothing", () => {
        const h = attachPlaying(gridSource);
        startSegment(h, "50", "100");
        playFrames(h, 51, 70);
        const w = watch(h);
        const seeks = h.video.seeks;
        // The scrub of the system in WebKit: a seek to the end, which pauses the element, and the
        // element reports `ended` from the target of that seek while it runs.
        h.video.advanceTo(10);
        h.video.seeking = true;
        h.video.paused = true;
        h.video.ended = true;
        h.store.getState().syncSeeking(h.key, h.video);
        expect(h.store.getState().playbackStop?.phase).toBe("playing");
        h.store.getState().syncPause(h.key, h.video);
        expect(h.store.getState().playbackStop).toBeNull();
        expect(h.store.getState().segmentPlayback).toEqual({ id: 1, reached: false });
        expect(h.store.getState().isPlaying).toBe(false);
        expect(h.video.seeks).toBe(seeks);
        expect(w.published).toHaveLength(0);

        // The seek ends at the end of the media. No seek back waited for it, and nothing is
        // published.
        h.video.seeking = false;
        h.store.getState().syncSeeked(h.key, h.video);
        h.store.getState().syncEnded(h.key, h.video);
        expect(h.video.seeks).toBe(seeks);
        expect(h.store.getState().segmentPlayback).toEqual({ id: 1, reached: false });
        expect(w.published).toHaveLength(0);
      });

      it("is no end of the media for an `ended` call during the seek", () => {
        const h = attachPlaying(gridSource);
        startSegment(h, "50", "100");
        playFrames(h, 51, 70);
        const w = watch(h);
        h.video.advanceTo(10);
        h.video.seeking = true;
        h.video.ended = true;
        h.store.getState().syncEnded(h.key, h.video);
        expect(h.store.getState().playbackStop?.phase).toBe("playing");
        expect(w.published).toHaveLength(0);
      });
    });

    describe("a listener that starts a new segment playback inside the stop", () => {
      /**
       * Starts segment playback 2 from the write of the stop of playback 1 that reports the
       * pause, one time.
       */
      function startSecondOnPause(h: Harness): void {
        let started = false;
        h.store.subscribe((state, prev) => {
          if (
            !started &&
            prev.isPlaying &&
            !state.isPlaying &&
            state.segmentPlayback?.id === 1
          ) {
            started = true;
            h.store.getState().playSegment("150" as Pts, "160" as Pts);
          }
        });
      }

      function expectSecondPlays(h: Harness, w: ReturnType<typeof watch>): void {
        expect(h.store.getState().playbackStop).toEqual({
          inPts: "150",
          outPts: "160",
          phase: "playing",
        });
        expect(h.store.getState().segmentPlayback).toEqual({ id: 2, reached: false });
        expect(h.store.getState().isPlaying).toBe(true);
        expect(w.published).toHaveLength(0);
        // The seek to the In of playback 2 is the last seek: no seek back of playback 1.
        expect(h.video.seeks).toBe(2);
        expect(h.video.currentTime).toBe(aimed(h.timeOf("150")));
        for (const write of w.writes) {
          if (write.stop?.inPts === "50") {
            expect(write.playback?.id).toBe(1);
          }
        }
      }

      it("keeps playback 2 in the frame test", () => {
        const h = attachPlaying(gridSource);
        startSegment(h, "50", "100");
        playFrames(h, 51, 98);
        const w = watch(h);
        startSecondOnPause(h);
        // A frame after the last frame: the stop of playback 1 would seek back from it.
        h.frame("100");
        expectSecondPlays(h, w);
      });

      it("keeps playback 2 in the frame test on the last frame", () => {
        const h = attachPlaying(gridSource);
        startSegment(h, "50", "100");
        playFrames(h, 51, 98);
        const w = watch(h);
        startSecondOnPause(h);
        h.frame("99");
        expectSecondPlays(h, w);
      });

      it("keeps playback 2 in the clock test", () => {
        const h = attachPlaying(gridSource);
        startSegment(h, "50", "100");
        const w = watch(h);
        startSecondOnPause(h);
        h.video.advanceTo(h.timeOf("100") + 0.1);
        h.store.getState().syncBrowserTime(h.key, h.video);
        expectSecondPlays(h, w);
      });

      /**
       * Starts segment playback 2 from the write that drops the stop point of playback 1, one
       * time: the first write of the end of the media.
       */
      function startSecondOnDrop(h: Harness): void {
        let started = false;
        h.store.subscribe((state, prev) => {
          if (
            !started &&
            prev.playbackStop !== null &&
            state.playbackStop === null &&
            state.segmentPlayback?.id === 1
          ) {
            started = true;
            h.store.getState().playSegment("150" as Pts, "160" as Pts);
          }
        });
      }

      /** Plays segment 50 to 100 past its Out with no frame, to the end of the media. */
      function endWithoutFrames(h: Harness): void {
        startSegment(h, "50", "100");
        playFrames(h, 51, 98);
        h.video.advanceTo(10);
        h.video.paused = true;
        h.video.ended = true;
      }

      it("keeps playback 2, and its play session, at the `pause` event of the end", () => {
        const h = attachPlaying(gridSource);
        endWithoutFrames(h);
        const w = watch(h);
        startSecondOnDrop(h);
        h.store.getState().syncPause(h.key, h.video);
        expectSecondPlays(h, w);
      });

      it("keeps playback 2, and its play session, at an `ended` event with no `pause` before it", () => {
        const h = attachPlaying(gridSource);
        endWithoutFrames(h);
        const w = watch(h);
        startSecondOnDrop(h);
        h.store.getState().syncEnded(h.key, h.video);
        expectSecondPlays(h, w);
      });
    });

    describe("a seek back that does not start", () => {
      /** Makes each later assignment of the position throw, as a seek that cannot start. */
      function failSeeks(video: PlaybackMediaElement): void {
        const descriptor = Object.getOwnPropertyDescriptor(video, "currentTime");
        Object.defineProperty(video, "currentTime", {
          get: () => descriptor?.get?.call(video) as number,
          set: () => {
            throw new DOMException("The element cannot seek.", "InvalidStateError");
          },
          configurable: true,
        });
      }

      function expectNothingPublished(h: Harness, w: ReturnType<typeof watch>): void {
        expect(h.store.getState().error).toBe("seekFailed");
        expect(h.store.getState().playbackStop).toBeNull();
        expect(h.store.getState().isPlaying).toBe(false);
        expect(h.store.getState().segmentPlayback).toEqual({ id: 1, reached: false });
        expect(w.published).toHaveLength(0);
      }

      it("publishes nothing in the frame test", () => {
        const h = attachPlaying(gridSource);
        startSegment(h, "50", "100");
        playFrames(h, 51, 98);
        const w = watch(h);
        failSeeks(h.video);
        h.frame("100");
        expectNothingPublished(h, w);
      });

      it("publishes nothing in the clock test", () => {
        const h = attachPlaying(gridSource);
        startSegment(h, "50", "100");
        const w = watch(h);
        failSeeks(h.video);
        h.video.advanceTo(h.timeOf("100") + 0.1);
        h.store.getState().syncBrowserTime(h.key, h.video);
        expectNothingPublished(h, w);
      });

      it("publishes nothing in the clock test off the grid", () => {
        const vfr: PlaybackSource = {
          path: "/media/phone-failed.mp4",
          size: 4096,
          mtime: 1724978700,
          videoTimeBase: { n: 1, d: 90000 },
          videoStartPts: "0" as Pts,
          videoDurationTicks: "900000" as TickCount,
          approximateDurationSeconds: 10,
          avgFrameRate: { n: 2997, d: 100 },
          rFrameRate: { n: 30, d: 1 },
        };
        const h = attachPlaying(vfr);
        startSegment(h, "90000", "180000");
        const w = watch(h);
        failSeeks(h.video);
        h.video.advanceTo(2.1);
        h.store.getState().syncBrowserTime(h.key, h.video);
        expectNothingPublished(h, w);
      });

      it("publishes nothing at the end of the media", () => {
        const h = attachPlaying(gridSource);
        startSegment(h, "50", "100");
        playFrames(h, 51, 98);
        h.video.advanceTo(10);
        h.video.paused = true;
        h.video.ended = true;
        const w = watch(h);
        failSeeks(h.video);
        h.store.getState().syncPause(h.key, h.video);
        expectNothingPublished(h, w);
        h.store.getState().syncEnded(h.key, h.video);
        expect(w.published).toHaveLength(0);
      });
    });
  });
});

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

describe("primeFirstFrame (ADR 003, WKWebView)", () => {
  // The shape of an MP4 that a recorder writes with B-frames: an empty edit of one frame interval
  // at the start, so the first frame shows at 1/60 s and no frame shows at position 0.
  const tb = { n: 1, d: 15360 };
  const fps60 = { n: 60, d: 1 };
  const source: PlaybackSource = {
    path: "/media/recording.mp4",
    size: 135394884,
    mtime: 1795151828,
    videoTimeBase: tb,
    videoStartPts: "256" as Pts,
    avgFrameRate: fps60,
    rFrameRate: fps60,
    approximateDurationSeconds: 10,
  };
  const key = getSourceRevisionKey(source);
  const FIRST_FRAME = 256 / 15360;
  const SECOND_FRAME = 512 / 15360;

  /** A loaded element of `source` with the mute and rate of a real element. */
  function setup(options?: {
    playImpl?: () => Promise<void> | void;
    autoSeeking?: boolean;
  }) {
    const store = createPlaybackStore();
    const video = Object.assign(
      createFakeVideo({
        duration: 10,
        playImpl: options?.playImpl,
        autoSeeking: options?.autoSeeking,
      }),
      { muted: false, playbackRate: 1 },
    );
    store.getState().attach(source, video);
    video.readyState = 1;
    store.getState().syncReady(key, video);
    let userMuted = false;
    const readMuted = vi.fn(() => userMuted);
    const setUserMuted = (value: boolean) => {
      userMuted = value;
    };
    return { store, video, readMuted, setUserMuted };
  }

  it("plays the element muted at the priming rate, as no playback of the user", () => {
    const { store, video, readMuted } = setup();

    store.getState().primeFirstFrame(key, video, readMuted);

    expect(video.playCalls).toBe(1);
    expect(video.muted).toBe(true);
    expect(video.playbackRate).toBe(FIRST_FRAME_PRIMING_RATE);
    store.getState().syncPlay(key, video);
    expect(store.getState().isPlaying).toBe(false);
    expect(store.getState().calibrationStatus).toBe("calibrating");
  });

  it("pauses on the first frame, anchors it, and gives back the rate and the current mute state", () => {
    const { store, video, readMuted, setUserMuted } = setup();
    store.getState().primeFirstFrame(key, video, readMuted);
    store.getState().syncPlay(key, video);
    // The user mutes while the priming runs, so the state from before the priming is out of date.
    setUserMuted(true);

    store.getState().syncPresentedFrame(key, FIRST_FRAME, 1, video);

    expect(video.pauseCalls).toBe(1);
    expect(video.paused).toBe(true);
    expect(video.playbackRate).toBe(1);
    expect(video.muted).toBe(true);
    expect(store.getState().calibrationStatus).toBe("ready");
    expect(store.getState().presentedFrame?.inferredSourcePts).toBe("256");
    expect(store.getState().isPlaying).toBe(false);

    // The next frame of the source maps on the anchor of the first frame.
    store.getState().syncPause(key, video);
    store.getState().play();
    store.getState().syncPresentedFrame(key, SECOND_FRAME, 2, video);
    expect(store.getState().presentedFrame?.inferredSourcePts).toBe("512");
  });

  it("gives back the sound when the user unmutes during the priming", () => {
    const { store, video, readMuted, setUserMuted } = setup();
    setUserMuted(true);
    video.muted = true;
    store.getState().primeFirstFrame(key, video, readMuted);
    setUserMuted(false);

    store.getState().syncPresentedFrame(key, FIRST_FRAME, 1, video);

    expect(video.muted).toBe(false);
    expect(readMuted).toHaveBeenCalledTimes(1);
  });

  it("keeps a navigation deferred during the priming and runs it on a paused element", () => {
    const { store, video, readMuted } = setup();
    store.getState().primeFirstFrame(key, video, readMuted);
    store.getState().syncPlay(key, video);

    store.getState().seekToPts("1024" as Pts);
    expect(video.currentTimeSets).toBe(0);
    expect(store.getState().hasDeferredNavigation).toBe(true);
    // The request does not pause the priming: a paused WKWebView element shows no frame, and
    // the anchor would never come.
    expect(video.paused).toBe(false);
    expect(video.pauseCalls).toBe(0);
    // The `play` event of the priming does not drop it.
    store.getState().syncPlay(key, video);
    expect(store.getState().hasDeferredNavigation).toBe(true);

    store.getState().syncPresentedFrame(key, FIRST_FRAME, 1, video);

    // The first frame pauses the element, and the deferred seek that runs then pauses it again.
    expect(video.pauseCalls).toBeGreaterThanOrEqual(1);
    expect(video.paused).toBe(true);
    expect(video.currentTimeSets).toBe(1);
    expect(video.currentTime).toBeCloseTo(1024 / 15360, 3);
    expect(store.getState().isPlaying).toBe(false);
    expect(store.getState().hasDeferredNavigation).toBe(false);
  });

  it("keeps a frame step deferred during the priming and steps from the anchor", () => {
    const { store, video, readMuted } = setup();
    store.getState().primeFirstFrame(key, video, readMuted);

    store.getState().seekNominal(1);
    expect(video.paused).toBe(false);
    expect(store.getState().hasDeferredNavigation).toBe(true);

    store.getState().syncPresentedFrame(key, FIRST_FRAME, 1, video);

    expect(video.paused).toBe(true);
    expect(video.currentTimeSets).toBe(1);
    // The step aims inside the second frame, away from its boundaries.
    expect(video.currentTime).toBeGreaterThan(SECOND_FRAME);
    expect(video.currentTime).toBeLessThan(SECOND_FRAME + 1 / 60);
  });

  it("reaches the anchor when a step forward and a step back leave nothing deferred", () => {
    const { store, video, readMuted } = setup();
    store.getState().primeFirstFrame(key, video, readMuted);

    store.getState().seekNominal(1);
    store.getState().seekNominal(-1);
    expect(store.getState().hasDeferredNavigation).toBe(false);
    expect(video.paused).toBe(false);

    store.getState().syncPresentedFrame(key, FIRST_FRAME, 1, video);

    expect(video.paused).toBe(true);
    expect(video.currentTimeSets).toBe(0);
    expect(store.getState().calibrationStatus).toBe("ready");
  });

  it("does not pause the priming at a seek that fails", () => {
    const { store, video, readMuted } = setup();
    store.getState().primeFirstFrame(key, video, readMuted);

    store.getState().seekToPts("invalid" as Pts);
    expect(store.getState().error).toBe("seekFailed");
    expect(video.paused).toBe(false);

    store.getState().syncPresentedFrame(key, FIRST_FRAME, 1, video);
    expect(video.paused).toBe(true);
    expect(store.getState().calibrationStatus).toBe("ready");
  });

  it("makes a play during the priming the playback of the user, with its sound and rate", () => {
    const { store, video, readMuted } = setup();
    store.getState().primeFirstFrame(key, video, readMuted);

    store.getState().play();

    expect(store.getState().isPlaying).toBe(true);
    expect(video.muted).toBe(false);
    expect(video.playbackRate).toBe(1);
    expect(video.pauseCalls).toBe(0);

    store.getState().syncPresentedFrame(key, FIRST_FRAME, 1, video);
    expect(video.pauseCalls).toBe(0);
    expect(store.getState().isPlaying).toBe(true);
    expect(store.getState().calibrationStatus).toBe("ready");
    expect(store.getState().presentedFrame?.inferredSourcePts).toBe("256");
  });

  it("pauses the element and gives it back when the user pauses during the priming", () => {
    const { store, video, readMuted } = setup();
    store.getState().primeFirstFrame(key, video, readMuted);

    store.getState().pause();

    expect(video.paused).toBe(true);
    expect(video.muted).toBe(false);
    expect(video.playbackRate).toBe(1);
    expect(store.getState().calibrationStatus).toBe("calibrating");
  });

  it("does nothing for a calibrated source, a playing element, or an element without mute", () => {
    const calibrated = setup();
    calibrated.store
      .getState()
      .syncPresentedFrame(key, FIRST_FRAME, 1, calibrated.video);
    calibrated.store
      .getState()
      .primeFirstFrame(key, calibrated.video, calibrated.readMuted);
    expect(calibrated.video.playCalls).toBe(0);

    const playing = setup();
    playing.store.getState().play();
    playing.store.getState().primeFirstFrame(key, playing.video, playing.readMuted);
    expect(playing.video.playCalls).toBe(1);
    expect(playing.video.playbackRate).toBe(1);

    const store = createPlaybackStore();
    const bare = createFakeVideo({ duration: 10 });
    store.getState().attach(source, bare);
    store.getState().syncReady(key, bare);
    store.getState().primeFirstFrame(key, bare, () => false);
    expect(bare.playCalls).toBe(0);
  });

  it("does nothing for a source whose anchor is known (ADR 046)", () => {
    const store = createPlaybackStore();
    const video = Object.assign(createFakeVideo({ duration: 10 }), {
      muted: false,
      playbackRate: 1,
    });
    const known: PlaybackSource = { ...source, anchorMediaTime: 0 };
    const knownKey = getSourceRevisionKey(known);
    store.getState().attach(known, video);
    store.getState().syncReady(knownKey, video);

    store.getState().primeFirstFrame(knownKey, video, () => false);

    expect(video.playCalls).toBe(0);
    expect(video.muted).toBe(false);
  });

  it("stops at the anchor tolerance with no frame and makes the calibration unavailable", () => {
    const { store, video, readMuted } = setup({ autoSeeking: false });
    store.getState().primeFirstFrame(key, video, readMuted);

    video.currentTime = ANCHOR_TOLERANCE_SECONDS / 2;
    store.getState().syncBrowserTime(key, video);
    expect(store.getState().calibrationStatus).toBe("calibrating");
    expect(video.pauseCalls).toBe(0);

    video.currentTime = ANCHOR_TOLERANCE_SECONDS + 0.1;
    store.getState().syncBrowserTime(key, video);

    expect(video.pauseCalls).toBe(1);
    expect(video.muted).toBe(false);
    expect(video.playbackRate).toBe(1);
    expect(store.getState().calibrationStatus).toBe("unavailable");
  });

  it("gives the element back when the priming play fails, and can prime again", async () => {
    let fail = true;
    const { store, video, readMuted } = setup({
      playImpl: () =>
        fail
          ? Promise.reject(new DOMException("denied", "NotAllowedError"))
          : undefined,
    });
    store.getState().primeFirstFrame(key, video, readMuted);
    await flushAsync();

    expect(video.muted).toBe(false);
    expect(video.playbackRate).toBe(1);

    fail = false;
    store.getState().primeFirstFrame(key, video, readMuted);
    expect(video.playCalls).toBe(2);
    expect(video.muted).toBe(true);
  });

  it("ignores the late rejection of an earlier priming play while a newer priming runs", async () => {
    const rejects: Array<(error: unknown) => void> = [];
    const { store, video, readMuted } = setup({
      playImpl: () =>
        new Promise<void>((_resolve, reject) => {
          rejects.push(reject);
        }),
    });
    store.getState().primeFirstFrame(key, video, readMuted);
    store.getState().pause();
    store.getState().primeFirstFrame(key, video, readMuted);
    expect(video.playCalls).toBe(2);

    // The pause rejects the first play only now, while the second priming runs.
    rejects[0]?.(new DOMException("aborted", "AbortError"));
    await flushAsync();

    expect(video.paused).toBe(false);
    expect(video.muted).toBe(true);
    expect(video.playbackRate).toBe(FIRST_FRAME_PRIMING_RATE);
  });

  it("ends the priming at a detach and at a stall", () => {
    const detached = setup();
    detached.store.getState().primeFirstFrame(key, detached.video, detached.readMuted);
    detached.store.getState().detach(key, detached.video);
    expect(detached.video.paused).toBe(true);
    expect(detached.video.muted).toBe(false);
    expect(detached.video.playbackRate).toBe(1);

    const stalled = setup();
    stalled.store.getState().primeFirstFrame(key, stalled.video, stalled.readMuted);
    stalled.store.getState().syncDecodeStall(key, stalled.video);
    expect(stalled.video.paused).toBe(true);
    expect(stalled.video.muted).toBe(false);
    expect(stalled.video.playbackRate).toBe(1);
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

describe("An MP4 that hides pictures in front of its first one (ADR 107)", () => {
  // An MP4 that was cut with `ffmpeg -ss … -c copy`. Its first picture starts 1440 ticks behind the
  // cut, and WebKit counts its media time from the cut.
  const START = 0.016;
  const cutSource: PlaybackSource = {
    path: "/media/cut.mp4",
    size: 4194304,
    mtime: 1795151828,
    videoTimeBase: { n: 1, d: 90000 },
    videoStartPts: "0" as Pts,
    videoDurationTicks: "1504920" as TickCount,
    avgFrameRate: { n: 30, d: 1 },
    rFrameRate: { n: 30, d: 1 },
    approximateDurationSeconds: 16.72,
    anchorMediaTime: START,
  };

  /** A loaded element of `source`, and the calls of the preview for it. */
  function setup(source: PlaybackSource = cutSource) {
    const store = createPlaybackStore();
    const key = getSourceRevisionKey(source);
    const load = () => {
      const video = Object.assign(createFakeVideo({ duration: 16.72 }), {
        muted: false,
        playbackRate: 1,
      });
      store.getState().attach(source, video);
      video.readyState = 1;
      store.getState().syncReady(key, video);
      return video;
    };
    const video = load();
    const prime = (element = video) =>
      store.getState().primeFirstFrame(key, element, () => false);
    let presented = 0;
    const frame = (mediaTime: number, element = video) => {
      presented += 1;
      store.getState().syncPresentedFrame(key, mediaTime, presented, element);
    };
    const shownPts = () => store.getState().presentedFrame?.inferredSourcePts;
    return { store, key, video, load, prime, frame, shownPts };
  }

  it("gets one paused seek to its first picture, and no play", () => {
    const { store, video, prime } = setup();

    prime();
    prime();

    expect(video.playCalls).toBe(0);
    expect(video.muted).toBe(false);
    expect(video.playbackRate).toBe(1);
    expect(video.currentTimeSets).toBe(1);
    expect(video.currentTime).toBeCloseTo(aimed(START), 12);
    expect(store.getState().seekTargetSeconds).toBe(0);
  });

  it.each(["in front of", "behind"])(
    "names the first picture and the later ones with the callback %s seeked",
    (order) => {
      const { store, key, video, prime, frame, shownPts } = setup();
      const show = (mediaTime: number) => {
        if (order === "behind") {
          fireSeeked(store, key, video);
        }
        frame(mediaTime);
        if (order === "in front of") {
          fireSeeked(store, key, video);
        }
      };
      prime();

      show(START);
      expect(store.getState().calibrationStatus).toBe("ready");
      expect(shownPts()).toBe("0");
      expect(store.getState().seekTargetSeconds).toBeNull();
      expect(canMarkIn("ready", store.getState().presentedFrame, true)).toBe(true);

      store.getState().seekToPts("63000" as Pts);
      expect(video.currentTime).toBeCloseTo(aimed(START + 0.7), 12);
      show(START + 0.7);
      expect(shownPts()).toBe("63000");
      expect(store.getState().seekTargetSeconds).toBeNull();
    },
  );

  it.each([
    ["the hidden picture in front of the first one", 0],
    ["the next tick", START + 1 / 90000],
    ["the next picture", START + 1 / 30],
    ["the next keyframe", START + 0.7],
  ])("loses its calibration when the first callback names %s", (_name, mediaTime) => {
    const warn = vi.spyOn(console, "warn").mockImplementation(() => undefined);
    const { store, prime, frame } = setup();
    prime();

    frame(mediaTime);

    expect(store.getState().calibrationStatus).toBe("unavailable");
    expect(store.getState().presentedFrame).toBeNull();
    expect(store.getState().canRecalibrate).toBe(false);
    expect(warn).toHaveBeenCalledTimes(1);
    warn.mockRestore();
  });

  it("allows for the rounding of the time of the first callback", () => {
    const { store, prime, frame, shownPts } = setup({
      ...cutSource,
      videoTimeBase: { n: 1, d: 10000000 },
    });
    prime();
    frame(START - 1e-6);
    expect(store.getState().calibrationStatus).toBe("ready");
    expect(shownPts()).toBe("-10");
  });

  it.each([
    ["the store", (store: PlaybackStore) => store.getState().play()],
    [
      "a media key",
      (
        store: PlaybackStore,
        key: string,
        video: ReturnType<typeof createFakeVideo>,
      ) => {
        video.paused = false;
        store.getState().syncPlay(key, video);
      },
    ],
  ])(
    "takes no PTS from the first callback behind a play of %s during the seek",
    (_name, play) => {
      const { store, key, video, prime, frame, shownPts } = setup();
      prime();
      play(store, key, video);
      video.seeking = false;

      // The position of the clock, inside of the first picture.
      frame(START + 0.0009);
      expect(store.getState().calibrationStatus).toBe("ready");
      expect(store.getState().presentedFrame).toBeNull();
      expect(store.getState().seekTargetSeconds).toBeNull();

      frame(START + 1 / 30);
      expect(shownPts()).toBe("3000");
      expect(store.getState().isPlaying).toBe(true);
    },
  );

  it("gets the seek from a play that no seek came before, and only once", () => {
    const { store, key, video, frame, shownPts } = setup();
    // A jump to the first frame of the next clip while the video plays: the element stands there.
    store.getState().seekToFrameIndex(0);
    expect(video.currentTimeSets).toBe(0);

    store.getState().play();
    expect(video.playCalls).toBe(1);
    expect(video.currentTimeSets).toBe(1);
    expect(video.currentTime).toBeCloseTo(aimed(START), 12);
    fireSeeked(store, key, video);
    frame(START);
    frame(START + 1 / 30);
    expect(shownPts()).toBe("3000");

    store.getState().pause();
    store.getState().play();
    expect(video.currentTimeSets).toBe(1);
  });

  it("takes the PTS from the first callback of a MediaSource source behind a play", () => {
    const { store, video, frame, shownPts } = setup({
      ...cutSource,
      mediaSource: true,
    });
    store.getState().play();
    expect(video.currentTimeSets).toBe(0);
    frame(START + 1 / 30);
    expect(shownPts()).toBe("3000");
  });

  it("gets no seek of its own while a navigation is pending", () => {
    const { store, key, video, prime, frame, shownPts } = setup();
    store.getState().seekToPts("90000" as Pts);

    prime();

    expect(store.getState().seekTargetSeconds).toBe(1);
    fireSeeked(store, key, video);
    expect(video.currentTimeSets).toBe(1);
    expect(video.currentTime).toBeCloseTo(aimed(START + 1), 12);
    frame(START + 1);
    expect(store.getState().calibrationStatus).toBe("ready");
    expect(shownPts()).toBe("90000");
  });

  it.each([
    ["equal rates", { n: 30, d: 1 }],
    ["different rates", { n: 2997, d: 100 }],
  ])(
    "shows a second picture one tick behind the first one with %s",
    (_name, avgFrameRate) => {
      const { store, prime, frame, shownPts } = setup({ ...cutSource, avgFrameRate });
      store.getState().seekToPts("1" as Pts);
      prime();

      frame(START + 1 / 90000);
      expect(store.getState().calibrationStatus).toBe("ready");
      expect(shownPts()).toBe("1");
    },
  );

  it.each([
    ["the first PTS", (store: PlaybackStore) => store.getState().seekToPts("0" as Pts)],
    ["frame 0", (store: PlaybackStore) => store.getState().seekToFrameIndex(0)],
  ])("checks its anchor with the picture of a pending seek to %s", (_name, seek) => {
    const warn = vi.spyOn(console, "warn").mockImplementation(() => undefined);
    const { store, prime, frame } = setup();
    seek(store);
    prime();

    frame(0);
    expect(store.getState().calibrationStatus).toBe("unavailable");
    warn.mockRestore();
  });

  it("runs a step during the seek behind it", () => {
    const { store, key, video, prime, frame, shownPts } = setup();
    prime();
    store.getState().seekNominal(1);
    expect(video.currentTimeSets).toBe(1);

    fireSeeked(store, key, video);
    expect(video.currentTimeSets).toBe(2);
    expect(video.currentTime).toBeCloseTo(START + 1.5 / 30, 9);
    frame(START + 1 / 30);
    fireSeeked(store, key, video);
    expect(store.getState().calibrationStatus).toBe("ready");
    expect(shownPts()).toBe("3000");
  });

  it("gets the seek on each new element", () => {
    const { store, key, video, load, prime, frame, shownPts } = setup();
    prime();
    store.getState().detach(key, video);

    const next = load();
    prime(next);
    expect(next.currentTimeSets).toBe(1);
    frame(START, next);
    expect(shownPts()).toBe("0");
  });

  it("gets neither a seek nor a play when it cannot calibrate", () => {
    const { store, key, video, prime } = setup();
    store.getState().denySourcePrecision(key, video);
    prime();
    expect(store.getState().calibrationStatus).toBe("unavailable");
    expect(store.getState().error).toBeNull();
    expect(video.currentTimeSets).toBe(0);
    expect(video.playCalls).toBe(0);
  });

  it("gets no seek when it plays through a MediaSource", () => {
    const { video, prime } = setup({ ...cutSource, mediaSource: true });
    prime();
    expect(video.currentTimeSets).toBe(0);
    expect(video.playCalls).toBe(0);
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

describe("Recalibration (ADR 063)", () => {
  /**
   * A native source: 20 s at 25 fps on 1/12800, so one frame is 512 ticks and the grid is exact.
   * Its first frame anchors the calibration (ADR 003).
   */
  const slow: PlaybackSource = {
    path: "/media/slow-first-frame.mp4",
    size: 7340032,
    mtime: 1732500000,
    videoTimeBase: { n: 1, d: 12800 },
    videoStartPts: "0" as Pts,
    videoDurationTicks: "256000" as TickCount,
    approximateDurationSeconds: 20,
    avgFrameRate: { n: 25, d: 1 },
    rFrameRate: { n: 25, d: 1 },
  };
  const key = getSourceRevisionKey(slow);

  /** Another file, for a source change. */
  const other: PlaybackSource = { ...slow, path: "/media/other.mp4" };
  const otherKey = getSourceRevisionKey(other);

  /** The PTS of a position on the grid of `slow`. */
  const ptsAt = (seconds: number): Pts => String(Math.round(seconds * 12800)) as Pts;

  type FakeVideo = ReturnType<typeof createFakeVideo>;

  /** Loads the metadata of an element, which is before its first frame callback. */
  function loadMetadata(
    store: PlaybackStore,
    video: FakeVideo,
    source: PlaybackSource = slow,
  ): void {
    video.readyState = 1;
    store.getState().syncReady(getSourceRevisionKey(source), video);
    store.getState().syncBrowserDuration(getSourceRevisionKey(source), video);
  }

  /** Attaches an element and loads its metadata, with no first frame yet. */
  function attachLoaded(
    store: PlaybackStore,
    source: PlaybackSource = slow,
    video: FakeVideo = createFakeVideo({ duration: 20 }),
  ): FakeVideo {
    store.getState().attach(source, video);
    loadMetadata(store, video, source);
    expect(store.getState().calibrationStatus).toBe("calibrating");
    return video;
  }

  /**
   * Replaces the element with a new one for the same source, in the order of the ref callbacks
   * when React replaces a keyed node: the detach of the old element first.
   */
  function replaceElement(
    store: PlaybackStore,
    old: FakeVideo,
    next: FakeVideo = createFakeVideo({ duration: 20 }),
  ): FakeVideo {
    store.getState().detach(key, old);
    store.getState().attach(slow, next);
    return next;
  }

  /**
   * Brings the source to the recoverable state: a seek waits for the anchor, the first wait runs
   * out and loads a new element, and the wait of that element runs out too. Returns the element
   * on screen, which plays on the approximate clock.
   */
  function reachRecoverable(store: PlaybackStore): FakeVideo {
    const first = attachLoaded(store);
    store.getState().seekApproximate(12);
    store.getState().syncAnchorWaitExpired(key, first);
    const next = replaceElement(store, first);
    loadMetadata(store, next);
    store.getState().syncAnchorWaitExpired(key, next);
    expect(store.getState().calibrationStatus).toBe("unavailable");
    expect(store.getState().canRecalibrate).toBe(true);
    return next;
  }

  /** Stalls the element, as an `error` event after a presented frame does. */
  function stall(store: PlaybackStore, video: FakeVideo, seconds: number): void {
    video.currentTime = seconds;
    video.seeking = false;
    expect(store.getState().syncDecodeStall(key, video)).toBe(true);
  }

  describe("the automatic recalibration", () => {
    it("loads a new element the first time the wait runs out, and keeps the request", () => {
      const store = createPlaybackStore();
      const video = attachLoaded(store);
      store.getState().seekApproximate(12);
      expect(store.getState().hasDeferredNavigation).toBe(true);
      const pauses = video.pauseCalls;

      store.getState().syncAnchorWaitExpired(key, video);

      let state = store.getState();
      expect(state.calibrationStatus).toBe("calibrating");
      expect(state.isRecalibrating).toBe(true);
      expect(state.reloadGeneration).toBe(1);
      expect(state.seekTargetSeconds).toBe(12);
      expect(state.hasDeferredNavigation).toBe(false);
      expect(state.decodeStall).toBeNull();
      expect(state.canRecalibrate).toBe(false);
      expect(state.isPlaying).toBe(false);
      expect(video.pauseCalls).toBe(pauses + 1);
      expect(video.currentTimeSets).toBe(0);

      const next = replaceElement(store, video);
      expect(store.getState().isRecalibrating).toBe(true);
      expect(store.getState().seekTargetSeconds).toBe(12);
      loadMetadata(store, next);
      state = store.getState();
      expect(state.isRecalibrating).toBe(false);
      expect(state.hasDeferredNavigation).toBe(true);
      expect(state.seekTargetSeconds).toBe(12);
      expect(next.currentTimeSets).toBe(0);

      store.getState().syncPresentedFrame(key, 0, 1, next);
      expect(store.getState().calibrationStatus).toBe("ready");
      expect(next.currentTime).toBe(aimed(12));
      // The old element got nothing.
      expect(video.currentTimeSets).toBe(0);
    });

    it("keeps a scrub request as an exact seek", () => {
      const store = createPlaybackStore();
      const video = attachLoaded(store);
      store.getState().seekApproximate(12, { scrub: true });
      store.getState().syncAnchorWaitExpired(key, video);

      const next = replaceElement(
        store,
        video,
        createFakeVideo({ duration: 20, fastSeek: true }),
      );
      loadMetadata(store, next);
      store.getState().syncPresentedFrame(key, 0, 1, next);
      expect(next.fastSeek).not.toHaveBeenCalled();
      expect(next.currentTimeSets).toBe(1);
      expect(next.currentTime).toBe(aimed(12));
    });

    it("keeps the steps of the request", () => {
      const store = createPlaybackStore();
      const video = attachLoaded(store);
      store.getState().seekToPts(ptsAt(4));
      store.getState().seekNominal(2);
      expect(store.getState().seekTargetSeconds).toBeCloseTo(4.08, 9);
      store.getState().syncAnchorWaitExpired(key, video);
      expect(store.getState().seekTargetSeconds).toBeCloseTo(4.08, 9);

      const next = replaceElement(store, video);
      loadMetadata(store, next);
      store.getState().syncPresentedFrame(key, 0, 1, next);
      expect(next.currentTimeSets).toBe(1);
      expect(next.currentTime).toBeCloseTo(4.1, 9);
    });

    it("runs the request on the approximate clock when the wait of the new element runs out", () => {
      const store = createPlaybackStore();
      const next = reachRecoverable(store);
      const state = store.getState();
      expect(state.reloadGeneration).toBe(1);
      expect(state.isRecalibrating).toBe(false);
      expect(state.hasDeferredNavigation).toBe(false);
      expect(next.currentTimeSets).toBe(1);
      expect(next.currentTime).toBe(12);
      fireSeeked(store, key, next);
      expect(store.getState().seekTargetSeconds).toBeNull();
    });

    it("acts only while a navigation waits for the anchor of the attached element", () => {
      const store = createPlaybackStore();
      const video = attachLoaded(store);
      // Nothing waits.
      store.getState().syncAnchorWaitExpired(key, video);
      store.getState().seekApproximate(12);
      // Another element, and another source.
      store.getState().syncAnchorWaitExpired(key, createFakeVideo());
      store.getState().syncAnchorWaitExpired(otherKey, video);
      expect(store.getState().reloadGeneration).toBe(0);
      expect(store.getState().hasDeferredNavigation).toBe(true);

      // A calibration that is ready has nothing to wait for.
      store.getState().syncPresentedFrame(key, 0, 1, video);
      store.getState().syncAnchorWaitExpired(key, video);
      expect(store.getState().reloadGeneration).toBe(0);
      expect(store.getState().calibrationStatus).toBe("ready");
    });

    it("gives no second automatic recalibration to a new attach of the same source", () => {
      const store = createPlaybackStore();
      const shown = reachRecoverable(store);
      // A new import of the open file attaches a new element with no reload.
      store.getState().detach(key, shown);
      const again = attachLoaded(store);
      store.getState().seekApproximate(5);
      store.getState().syncAnchorWaitExpired(key, again);
      expect(store.getState().reloadGeneration).toBe(1);
      expect(store.getState().calibrationStatus).toBe("unavailable");
      expect(store.getState().canRecalibrate).toBe(true);
    });

    it("permits one more after a calibration of the source becomes ready", () => {
      const store = createPlaybackStore();
      const video = attachLoaded(store);
      store.getState().seekApproximate(12);
      store.getState().syncAnchorWaitExpired(key, video);
      const next = replaceElement(store, video);
      loadMetadata(store, next);
      store.getState().syncPresentedFrame(key, 0, 1, next);
      expect(store.getState().calibrationStatus).toBe("ready");

      // A decode stall reloads the element, and its request waits for the anchor again.
      store.getState().play();
      stall(store, next, 10.02);
      store.getState().seekApproximate(3);
      expect(store.getState().reloadGeneration).toBe(2);
      const third = replaceElement(store, next);
      loadMetadata(store, third);
      expect(store.getState().hasDeferredNavigation).toBe(true);

      store.getState().syncAnchorWaitExpired(key, third);
      expect(store.getState().reloadGeneration).toBe(3);
      expect(store.getState().isRecalibrating).toBe(true);
    });

    it("permits one more after the attach of a different source", () => {
      const store = createPlaybackStore();
      const video = attachLoaded(store);
      store.getState().seekApproximate(12);
      store.getState().syncAnchorWaitExpired(key, video);
      expect(store.getState().reloadGeneration).toBe(1);

      store.getState().attach(other, createFakeVideo({ duration: 20 }));
      expect(store.getState().isRecalibrating).toBe(false);
      const back = attachLoaded(store);
      store.getState().seekApproximate(4);
      store.getState().syncAnchorWaitExpired(key, back);
      expect(store.getState().reloadGeneration).toBe(2);
      expect(store.getState().isRecalibrating).toBe(true);
    });

    it("permits one more after a reset", () => {
      const store = createPlaybackStore();
      const video = attachLoaded(store);
      store.getState().seekApproximate(12);
      store.getState().syncAnchorWaitExpired(key, video);
      store.getState().reset();
      expect(store.getState().isRecalibrating).toBe(false);
      expect(store.getState().seekTargetSeconds).toBeNull();
      expect(store.getState().reloadGeneration).toBe(1);

      const again = attachLoaded(store);
      store.getState().seekApproximate(4);
      store.getState().syncAnchorWaitExpired(key, again);
      expect(store.getState().reloadGeneration).toBe(2);
    });
  });

  describe("the manual recalibration", () => {
    it("goes back to the position of the approximate clock at the anchor of the new element", () => {
      const store = createPlaybackStore();
      const shown = reachRecoverable(store);
      fireSeeked(store, key, shown);
      shown.currentTime = 7;
      shown.seeking = false;
      store.getState().syncBrowserTime(key, shown);
      expect(store.getState().approximateBrowserTimeSeconds).toBe(7);

      store.getState().recalibrate(key);
      let state = store.getState();
      expect(state.reloadGeneration).toBe(2);
      expect(state.isRecalibrating).toBe(true);
      expect(state.canRecalibrate).toBe(false);
      expect(state.seekTargetSeconds).toBe(7);
      expect(state.decodeStall).toBeNull();

      const next = replaceElement(store, shown);
      expect(store.getState().calibrationStatus).toBe("calibrating");
      loadMetadata(store, next);
      expect(store.getState().hasDeferredNavigation).toBe(true);
      store.getState().syncPresentedFrame(key, 0, 1, next);
      state = store.getState();
      expect(state.calibrationStatus).toBe("ready");
      expect(next.currentTime).toBe(aimed(7));
      expect(next.playCalls).toBe(0);
      expect(state.isPlaying).toBe(false);
      fireSeeked(store, key, next);
      store.getState().syncPresentedFrame(key, 7, 2, next);
      expect(store.getState().presentedFrame?.inferredSourcePts).toBe(ptsAt(7));
    });

    it("goes back to the display target while a seek is pending", () => {
      const store = createPlaybackStore();
      const shown = reachRecoverable(store);
      // The seek of the deferred request to 12 s has not ended.
      expect(store.getState().seekTargetSeconds).toBe(12);
      store.getState().recalibrate(key);
      expect(store.getState().seekTargetSeconds).toBe(12);

      const next = replaceElement(store, shown);
      loadMetadata(store, next);
      store.getState().syncPresentedFrame(key, 0, 1, next);
      expect(next.currentTime).toBe(aimed(12));
    });

    it("ends the playback, the cue and the queued seek, and sets no stall", () => {
      const store = createPlaybackStore();
      const shown = reachRecoverable(store);
      fireSeeked(store, key, shown);
      store.getState().play();
      expect(store.getState().isPlaying).toBe(true);
      const stopSpy = vi.spyOn(scrubAudioController, "stop");
      try {
        const pauses = shown.pauseCalls;
        store.getState().recalibrate(key);
        expect(store.getState().isPlaying).toBe(false);
        expect(store.getState().decodeStall).toBeNull();
        expect(shown.pauseCalls).toBe(pauses + 1);
        expect(stopSpy).toHaveBeenCalled();
      } finally {
        stopSpy.mockRestore();
      }
    });

    it("does not permit one more automatic recalibration", () => {
      const store = createPlaybackStore();
      const shown = reachRecoverable(store);
      store.getState().recalibrate(key);
      const next = replaceElement(store, shown);
      loadMetadata(store, next);
      expect(store.getState().hasDeferredNavigation).toBe(true);

      store.getState().syncAnchorWaitExpired(key, next);
      expect(store.getState().reloadGeneration).toBe(2);
      expect(store.getState().calibrationStatus).toBe("unavailable");
      expect(store.getState().canRecalibrate).toBe(true);
    });

    it("does nothing for another source, or while a recalibration cannot help", () => {
      const store = createPlaybackStore();
      reachRecoverable(store);
      store.getState().recalibrate(otherKey);
      expect(store.getState().reloadGeneration).toBe(1);

      const fresh = createPlaybackStore();
      attachLoaded(fresh);
      fresh.getState().recalibrate(key);
      expect(fresh.getState().reloadGeneration).toBe(0);
    });
  });

  describe("the causes that a recalibration does not help", () => {
    it("keeps an anchor guard refusal final", () => {
      const store = createPlaybackStore();
      const video = attachLoaded(store);
      store.getState().syncPresentedFrame(key, 5, 1, video);
      expect(store.getState().calibrationStatus).toBe("unavailable");
      expect(store.getState().canRecalibrate).toBe(false);
      store.getState().recalibrate(key);
      expect(store.getState().reloadGeneration).toBe(0);
    });

    it("keeps a web view with no frame callbacks final, and a priming drift too", () => {
      const store = createPlaybackStore();
      const video = attachLoaded(store);
      store.getState().syncPresentationUnavailable(key, video);
      expect(store.getState().calibrationStatus).toBe("unavailable");
      expect(store.getState().canRecalibrate).toBe(false);

      const primed = createPlaybackStore();
      const element = Object.assign(createFakeVideo({ duration: 20 }), {
        muted: false,
        playbackRate: 1,
      });
      attachLoaded(primed, slow, element);
      primed.getState().seekApproximate(12);
      primed.getState().primeFirstFrame(key, element, () => false);
      expect(element.playCalls).toBe(1);
      // The priming play moved the element past the tolerance with no frame.
      element.currentTime = ANCHOR_TOLERANCE_SECONDS + 0.1;
      primed.getState().syncBrowserTime(key, element);
      expect(primed.getState().calibrationStatus).toBe("unavailable");
      expect(primed.getState().canRecalibrate).toBe(false);
      primed.getState().recalibrate(key);
      expect(primed.getState().reloadGeneration).toBe(0);
    });

    it("keeps a denial of the source, also for a new attach of it", () => {
      const store = createPlaybackStore();
      const video = attachLoaded(store);
      store.getState().syncPresentedFrame(key, 0, 1, video);
      store.getState().syncPresentedFrame(key, Number.NaN, 2, video);
      expect(store.getState().calibrationStatus).toBe("unavailable");
      expect(store.getState().canRecalibrate).toBe(false);

      store.getState().detach(key, video);
      const again = createFakeVideo({ duration: 20 });
      store.getState().attach(slow, again);
      loadMetadata(store, again);
      expect(store.getState().calibrationStatus).toBe("unavailable");
      expect(store.getState().canRecalibrate).toBe(false);
    });

    it("drops the recoverable state when a later frame callback denies the source", () => {
      const store = createPlaybackStore();
      const shown = reachRecoverable(store);
      store.getState().syncPresentedFrame(key, Number.NaN, 3, shown);
      expect(store.getState().canRecalibrate).toBe(false);
      store.getState().recalibrate(key);
      expect(store.getState().reloadGeneration).toBe(1);
    });

    it("never reports a source with no valid start as recoverable", () => {
      const noStart: PlaybackSource = { ...slow, videoStartPts: null };
      const store = createPlaybackStore();
      const video = createFakeVideo({ duration: 20 });
      store.getState().attach(noStart, video);
      loadMetadata(store, video, noStart);
      expect(store.getState().calibrationStatus).toBe("unavailable");
      expect(store.getState().canRecalibrate).toBe(false);
    });
  });

  describe("the retired element", () => {
    it("changes nothing with its frame callbacks and its events", () => {
      const store = createPlaybackStore();
      const video = attachLoaded(store);
      store.getState().seekApproximate(12);
      store.getState().syncAnchorWaitExpired(key, video);
      expect(store.getState().isRetiredElement(key, video)).toBe(true);
      expect(store.getState().isRetiredElement(key, createFakeVideo())).toBe(false);
      const clock = store.getState().approximateBrowserTimeSeconds;

      // A late first frame must not anchor and must not clear the display target.
      store.getState().syncPresentedFrame(key, 0, 1, video);
      expect(store.getState().calibrationStatus).toBe("calibrating");
      expect(store.getState().presentedFrame).toBeNull();
      expect(store.getState().seekTargetSeconds).toBe(12);
      fireSeeked(store, key, video);
      expect(store.getState().seekTargetSeconds).toBe(12);
      video.paused = false;
      store.getState().syncPlay(key, video);
      expect(store.getState().isPlaying).toBe(false);
      store.getState().syncPause(key, video);
      store.getState().syncEnded(key, video);
      video.currentTime = 3;
      store.getState().syncBrowserTime(key, video);
      expect(store.getState().approximateBrowserTimeSeconds).toBe(clock);
      store.getState().syncPresentationUnavailable(key, video);
      store.getState().syncAnchorWaitExpired(key, video);
      store.getState().syncUnready(key, video);
      // An error of the element changes nothing, and the pane shows no panel for it.
      expect(store.getState().syncDecodeStall(key, video)).toBe(true);

      const state = store.getState();
      expect(state.calibrationStatus).toBe("calibrating");
      expect(state.decodeStall).toBeNull();
      expect(state.isReady).toBe(true);
      expect(state.isRecalibrating).toBe(true);
      expect(state.reloadGeneration).toBe(1);
      expect(state.seekTargetSeconds).toBe(12);
    });

    it("does not let a late first frame permit another automatic recalibration", () => {
      const store = createPlaybackStore();
      const video = attachLoaded(store);
      store.getState().seekApproximate(12);
      store.getState().syncAnchorWaitExpired(key, video);
      store.getState().syncPresentedFrame(key, 0, 1, video);

      const next = replaceElement(store, video);
      loadMetadata(store, next);
      store.getState().syncAnchorWaitExpired(key, next);
      expect(store.getState().reloadGeneration).toBe(1);
      expect(store.getState().calibrationStatus).toBe("unavailable");
    });

    it("takes a seek of the user as the request, latest wins, as an exact seek", () => {
      const store = createPlaybackStore();
      const video = attachLoaded(store);
      store.getState().seekApproximate(12);
      store.getState().syncAnchorWaitExpired(key, video);

      store.getState().seekToPts(ptsAt(6));
      expect(store.getState().seekTargetSeconds).toBe(6);
      store.getState().seekToFrameIndex(200);
      expect(store.getState().seekTargetSeconds).toBe(8);
      store.getState().seekApproximate(9, { scrub: true });
      expect(store.getState().seekTargetSeconds).toBe(9);
      expect(store.getState().reloadGeneration).toBe(1);
      expect(video.currentTimeSets).toBe(0);
      expect(store.getState().error).toBeNull();

      const next = replaceElement(
        store,
        video,
        createFakeVideo({ duration: 20, fastSeek: true }),
      );
      loadMetadata(store, next);
      store.getState().syncPresentedFrame(key, 0, 1, next);
      expect(next.fastSeek).not.toHaveBeenCalled();
      expect(next.currentTime).toBe(aimed(9));
    });

    it("does nothing for play, Play Segment, a frame step, a recalibration and a reload of a stall", () => {
      const store = createPlaybackStore();
      const video = attachLoaded(store);
      store.getState().seekApproximate(12);
      store.getState().syncAnchorWaitExpired(key, video);
      const playCalls = video.playCalls;

      store.getState().play();
      store.getState().togglePlayback();
      store.getState().playSegment(ptsAt(2), ptsAt(4));
      expect(store.getState().seekNominal(1)).toBe("none");
      store.getState().recalibrate(key);
      store.getState().reloadStalledPreview(key);

      expect(video.playCalls).toBe(playCalls);
      expect(video.currentTimeSets).toBe(0);
      const state = store.getState();
      expect(state.isPlaying).toBe(false);
      expect(state.playbackStop).toBeNull();
      expect(state.seekTargetSeconds).toBe(12);
      expect(state.reloadGeneration).toBe(1);
    });
  });

  describe("the reload", () => {
    it("keeps the request when StrictMode detaches and attaches the new element again", () => {
      const store = createPlaybackStore();
      const video = attachLoaded(store);
      store.getState().seekApproximate(12);
      store.getState().syncAnchorWaitExpired(key, video);
      const next = replaceElement(store, video);

      store.getState().detach(key, next);
      expect(store.getState().isRecalibrating).toBe(true);
      expect(store.getState().seekTargetSeconds).toBe(12);
      store.getState().attach(slow, next);
      expect(store.getState().isRecalibrating).toBe(true);
      expect(store.getState().seekTargetSeconds).toBe(12);

      loadMetadata(store, next);
      expect(store.getState().isRecalibrating).toBe(false);
      store.getState().syncPresentedFrame(key, 0, 1, next);
      expect(next.currentTime).toBe(aimed(12));
    });

    it("ends with the attach of another source", () => {
      const store = createPlaybackStore();
      const video = attachLoaded(store);
      store.getState().seekApproximate(12);
      store.getState().syncAnchorWaitExpired(key, video);
      store.getState().detach(key, video);

      const another = createFakeVideo({ duration: 20 });
      store.getState().attach(other, another);
      expect(store.getState().isRecalibrating).toBe(false);
      expect(store.getState().seekTargetSeconds).toBeNull();
      loadMetadata(store, another, other);
      expect(store.getState().hasDeferredNavigation).toBe(false);
    });

    it("ends with a loss of readiness of the new element", () => {
      const store = createPlaybackStore();
      const video = attachLoaded(store);
      store.getState().seekApproximate(12);
      store.getState().syncAnchorWaitExpired(key, video);
      const next = replaceElement(store, video);

      store.getState().syncUnready(key, next);
      expect(store.getState().isRecalibrating).toBe(false);
      expect(store.getState().seekTargetSeconds).toBeNull();
      store.getState().detach(key, next);
      const later = attachLoaded(store);
      expect(store.getState().hasDeferredNavigation).toBe(false);
      store.getState().syncPresentedFrame(key, 0, 1, later);
      expect(later.currentTimeSets).toBe(0);
    });

    it("keeps going after a failed seek, which drops only the request", () => {
      const store = createPlaybackStore();
      const video = attachLoaded(store);
      store.getState().seekApproximate(12);
      store.getState().syncAnchorWaitExpired(key, video);

      store.getState().seekToPts("not a pts" as Pts);
      expect(store.getState().error).toBe("seekFailed");
      expect(store.getState().seekTargetSeconds).toBeNull();
      expect(store.getState().isRecalibrating).toBe(true);

      const next = replaceElement(store, video);
      expect(store.getState().isRecalibrating).toBe(true);
      loadMetadata(store, next);
      expect(store.getState().isRecalibrating).toBe(false);
      expect(store.getState().hasDeferredNavigation).toBe(false);
      store.getState().syncPresentedFrame(key, 0, 1, next);
      expect(next.currentTimeSets).toBe(0);
    });

    it("primes the first frame of the new element on macOS after syncReady", () => {
      const store = createPlaybackStore();
      const video = attachLoaded(store);
      store.getState().seekApproximate(12);
      store.getState().syncAnchorWaitExpired(key, video);
      const next = Object.assign(createFakeVideo({ duration: 20 }), {
        muted: false,
        playbackRate: 1,
      });
      replaceElement(store, video, next);
      loadMetadata(store, next);
      store.getState().primeFirstFrame(key, next, () => false);
      expect(next.playCalls).toBe(1);
      expect(next.muted).toBe(true);

      store.getState().syncPresentedFrame(key, 0, 1, next);
      expect(store.getState().calibrationStatus).toBe("ready");
      expect(next.muted).toBe(false);
      expect(next.playbackRate).toBe(1);
      expect(next.currentTime).toBe(aimed(12));
    });

    it("is not set by the reload of a decode stall, and a stall turns the manual one off", () => {
      const store = createPlaybackStore();
      const video = attachLoaded(store);
      store.getState().syncPresentedFrame(key, 0, 1, video);
      store.getState().play();
      stall(store, video, 10.02);
      store.getState().seekApproximate(3);
      expect(store.getState().reloadGeneration).toBe(1);
      expect(store.getState().isRecalibrating).toBe(false);

      const recoverable = createPlaybackStore();
      const shown = reachRecoverable(recoverable);
      fireSeeked(recoverable, key, shown);
      recoverable.getState().play();
      stall(recoverable, shown, 13);
      expect(recoverable.getState().canRecalibrate).toBe(false);
      recoverable.getState().recalibrate(key);
      expect(recoverable.getState().reloadGeneration).toBe(1);
      expect(recoverable.getState().decodeStall).toEqual({ atSeconds: 13 });
    });
  });

  describe("canRecalibrate", () => {
    it("follows the readiness, the attach and a reset", () => {
      const store = createPlaybackStore();
      const shown = reachRecoverable(store);
      store.getState().syncUnready(key, shown);
      expect(store.getState().canRecalibrate).toBe(false);

      const again = createPlaybackStore();
      const element = reachRecoverable(again);
      again.getState().detach(key, element);
      expect(again.getState().canRecalibrate).toBe(false);

      const reset = createPlaybackStore();
      reachRecoverable(reset);
      reset.getState().reset();
      expect(reset.getState().canRecalibrate).toBe(false);
    });

    it("is false while the reload runs, and true again when the new element waits in vain", () => {
      const store = createPlaybackStore();
      const shown = reachRecoverable(store);
      store.getState().recalibrate(key);
      expect(store.getState().canRecalibrate).toBe(false);
      const next = replaceElement(store, shown);
      expect(store.getState().canRecalibrate).toBe(false);
      loadMetadata(store, next);
      expect(store.getState().canRecalibrate).toBe(false);
      store.getState().syncAnchorWaitExpired(key, next);
      expect(store.getState().canRecalibrate).toBe(true);
    });

    it("writes nothing for the later frame callbacks of the recoverable state", () => {
      const store = createPlaybackStore();
      const shown = reachRecoverable(store);
      fireSeeked(store, key, shown);
      const listener = vi.fn();
      const unsubscribe = store.subscribe(listener);
      store.getState().syncPresentedFrame(key, 12, 3, shown);
      store.getState().syncPresentedFrame(key, 12.04, 4, shown);
      expect(listener).not.toHaveBeenCalled();
      expect(store.getState().canRecalibrate).toBe(true);
      unsubscribe();
    });
  });

  describe("the latest request wins at each report", () => {
    /** Sends `seek` once, from a store listener, when `when` first holds for a notification. */
    function seekOnReport(
      store: PlaybackStore,
      when: (state: ReturnType<PlaybackStore["getState"]>) => boolean,
      seek: () => void,
    ): void {
      let sent = false;
      store.subscribe((state) => {
        if (!sent && when(state)) {
          sent = true;
          seek();
        }
      });
    }

    it("lets a seek on the ready report of the new element of a recalibration replace its request", () => {
      const store = createPlaybackStore();
      const video = attachLoaded(store);
      store.getState().seekApproximate(12);
      store.getState().syncAnchorWaitExpired(key, video);
      const next = replaceElement(store, video);
      seekOnReport(
        store,
        (state) => state.isReady,
        () => store.getState().seekApproximate(3),
      );
      loadMetadata(store, next);
      expect(store.getState().seekTargetSeconds).toBe(3);
      store.getState().syncPresentedFrame(key, 0, 1, next);
      expect(next.currentTimeSets).toBe(1);
      expect(next.currentTime).toBe(aimed(3));
    });

    it("lets a seek on the ready report of the new element of a stall replace its request", () => {
      const store = createPlaybackStore();
      const video = attachLoaded(store);
      store.getState().syncPresentedFrame(key, 0, 1, video);
      store.getState().play();
      stall(store, video, 10.02);
      store.getState().seekApproximate(15);
      const next = replaceElement(store, video);
      seekOnReport(
        store,
        (state) => state.isReady,
        () => store.getState().seekApproximate(3),
      );
      loadMetadata(store, next);
      store.getState().syncPresentedFrame(key, 0, 1, next);
      expect(next.currentTimeSets).toBe(1);
      expect(next.currentTime).toBe(aimed(3));
    });

    it("lets a seek on the report of the anchor replace the deferred request", () => {
      const store = createPlaybackStore();
      const video = attachLoaded(store);
      store.getState().seekApproximate(12);
      seekOnReport(
        store,
        (state) => state.calibrationStatus === "ready",
        () => store.getState().seekApproximate(4),
      );
      store.getState().syncPresentedFrame(key, 0, 1, video);
      expect(video.currentTimeSets).toBe(1);
      expect(video.currentTime).toBe(4);
      expect(store.getState().seekTargetSeconds).toBe(4);
    });

    it.each([
      [
        "a web view with no frame callbacks",
        (store: PlaybackStore, video: FakeVideo): FakeVideo => {
          store.getState().syncPresentationUnavailable(key, video);
          return video;
        },
      ],
      [
        "a refused first callback",
        (store: PlaybackStore, video: FakeVideo): FakeVideo => {
          store.getState().syncPresentedFrame(key, 5, 1, video);
          return video;
        },
      ],
      [
        "a second wait that runs out",
        (store: PlaybackStore, video: FakeVideo): FakeVideo => {
          store.getState().syncAnchorWaitExpired(key, video);
          const next = replaceElement(store, video);
          loadMetadata(store, next);
          store.getState().syncAnchorWaitExpired(key, next);
          return next;
        },
      ],
    ])(
      "lets a seek on the report of an unavailable calibration replace the deferred request: %s",
      (_name, lose) => {
        const store = createPlaybackStore();
        const video = attachLoaded(store);
        store.getState().seekApproximate(12);
        seekOnReport(
          store,
          (state) => state.calibrationStatus === "unavailable" && state.isReady,
          () => store.getState().seekApproximate(4),
        );
        const shown = lose(store, video);
        expect(store.getState().calibrationStatus).toBe("unavailable");
        expect(shown.currentTimeSets).toBe(1);
        expect(shown.currentTime).toBe(4);
        expect(store.getState().seekTargetSeconds).toBe(4);
      },
    );

    /**
     * Sends `seek` once, from a store listener, on the first notification after `arm` whose
     * previous state already had the status `status`: the write of runDeferredNavigation that
     * follows the report of the status itself.
     */
    function seekOnSecondReport(
      store: PlaybackStore,
      status: "ready" | "unavailable",
      seek: () => void,
    ): void {
      let sent = false;
      store.subscribe((state, previous) => {
        if (
          !sent &&
          state.calibrationStatus === status &&
          previous.calibrationStatus === status
        ) {
          sent = true;
          seek();
        }
      });
    }

    it("lets a seek on the write that drops the deferred request replace that request at the anchor", () => {
      const store = createPlaybackStore();
      const video = attachLoaded(store);
      store.getState().seekApproximate(12);
      seekOnSecondReport(store, "ready", () => store.getState().seekApproximate(4));
      store.getState().syncPresentedFrame(key, 0, 1, video);
      fireSeeked(store, key, video);
      expect(video.currentTimeSets).toBe(1);
      expect(video.currentTime).toBe(4);
      expect(store.getState().seekTargetSeconds).toBe(4);
    });

    it("lets a seek on the write that drops the deferred request replace that request on the approximate clock", () => {
      const store = createPlaybackStore();
      const video = attachLoaded(store);
      store.getState().seekApproximate(12);
      seekOnSecondReport(store, "unavailable", () =>
        store.getState().seekApproximate(4),
      );
      store.getState().syncPresentationUnavailable(key, video);
      fireSeeked(store, key, video);
      expect(video.currentTimeSets).toBe(1);
      expect(video.currentTime).toBe(4);
    });

    it("lets a play on the write that drops the deferred request keep the element where it is", () => {
      const store = createPlaybackStore();
      const video = attachLoaded(store);
      store.getState().seekApproximate(12);
      seekOnSecondReport(store, "ready", () => store.getState().play());
      store.getState().syncPresentedFrame(key, 0, 1, video);
      expect(video.currentTimeSets).toBe(0);
      expect(store.getState().isPlaying).toBe(true);
    });
  });

  describe("faults found in review", () => {
    it("keeps a seek on the retired element after a manual recalibration as the request", () => {
      const store = createPlaybackStore();
      const shown = reachRecoverable(store);
      fireSeeked(store, key, shown);
      store.getState().recalibrate(key);
      expect(store.getState().calibrationStatus).toBe("unavailable");

      store.getState().seekToPts(ptsAt(6));
      expect(store.getState().error).toBeNull();
      expect(store.getState().seekTargetSeconds).toBe(6);
      expect(store.getState().reloadGeneration).toBe(2);

      const next = replaceElement(store, shown);
      loadMetadata(store, next);
      store.getState().syncPresentedFrame(key, 0, 1, next);
      expect(next.currentTime).toBe(aimed(6));
    });

    it("keeps a frame index on the retired element after a manual recalibration in its deferred form", () => {
      const store = createPlaybackStore();
      const shown = reachRecoverable(store);
      fireSeeked(store, key, shown);
      store.getState().recalibrate(key);

      store.getState().seekToFrameIndex(200);
      expect(store.getState().seekTargetSeconds).toBe(8);
      const next = replaceElement(store, shown);
      loadMetadata(store, next);
      store.getState().syncPresentedFrame(key, 0, 1, next);
      // The middle of frame 200.
      expect(next.currentTimeSets).toBe(1);
      expect(next.currentTime).toBeCloseTo(8.02, 9);
    });

    it("still fails a PTS that does not parse on the retired element", () => {
      const store = createPlaybackStore();
      const shown = reachRecoverable(store);
      fireSeeked(store, key, shown);
      store.getState().recalibrate(key);
      store.getState().seekToPts("not a pts" as Pts);
      expect(store.getState().error).toBe("seekFailed");
      expect(store.getState().isRecalibrating).toBe(true);
    });

    it("tests the priming drift before the first wait spends the allowance", () => {
      const store = createPlaybackStore();
      const video = Object.assign(createFakeVideo({ duration: 20 }), {
        muted: false,
        playbackRate: 1,
      });
      attachLoaded(store, slow, video);
      store.getState().seekApproximate(12);
      store.getState().primeFirstFrame(key, video, () => false);
      expect(video.playCalls).toBe(1);
      // The element moved past the tolerance, and the wait ends before the `timeupdate`.
      video.currentTime = ANCHOR_TOLERANCE_SECONDS + 0.1;
      video.seeking = false;

      store.getState().syncAnchorWaitExpired(key, video);
      const state = store.getState();
      expect(state.reloadGeneration).toBe(0);
      expect(state.isRecalibrating).toBe(false);
      expect(state.calibrationStatus).toBe("unavailable");
      expect(state.canRecalibrate).toBe(false);
      // The deferred navigation ran on the approximate clock.
      expect(video.currentTime).toBe(12);
    });

    it("tests the priming drift before the second wait makes the calibration recoverable", () => {
      const store = createPlaybackStore();
      const first = attachLoaded(store);
      store.getState().seekApproximate(12);
      store.getState().syncAnchorWaitExpired(key, first);
      const next = Object.assign(createFakeVideo({ duration: 20 }), {
        muted: false,
        playbackRate: 1,
      });
      replaceElement(store, first, next);
      loadMetadata(store, next);
      store.getState().primeFirstFrame(key, next, () => false);
      next.currentTime = ANCHOR_TOLERANCE_SECONDS + 0.1;
      next.seeking = false;

      store.getState().syncAnchorWaitExpired(key, next);
      expect(store.getState().calibrationStatus).toBe("unavailable");
      expect(store.getState().canRecalibrate).toBe(false);
      expect(store.getState().reloadGeneration).toBe(1);
    });

    it("hands the request over to a new element that attaches with its metadata", () => {
      const store = createPlaybackStore();
      const video = attachLoaded(store);
      store.getState().seekApproximate(12);
      store.getState().syncAnchorWaitExpired(key, video);

      const next = createFakeVideo({ duration: 20, readyState: 1 });
      replaceElement(store, video, next);
      const state = store.getState();
      expect(state.isReady).toBe(true);
      expect(state.isRecalibrating).toBe(false);
      expect(state.hasDeferredNavigation).toBe(true);
      expect(state.seekTargetSeconds).toBe(12);
      store.getState().syncPresentedFrame(key, 0, 1, next);
      expect(next.currentTime).toBe(aimed(12));
    });

    it("hands the request of a stall over to a new element that attaches with its metadata", () => {
      const store = createPlaybackStore();
      const video = attachLoaded(store);
      store.getState().syncPresentedFrame(key, 0, 1, video);
      store.getState().play();
      stall(store, video, 10.02);
      store.getState().seekApproximate(15);

      const next = createFakeVideo({ duration: 20, readyState: 1 });
      replaceElement(store, video, next);
      expect(store.getState().hasDeferredNavigation).toBe(true);
      store.getState().syncPresentedFrame(key, 0, 1, next);
      expect(next.currentTime).toBe(aimed(15));
    });

    it("recomputes canRecalibrate when the same element attaches again with a source that cannot calibrate", () => {
      const store = createPlaybackStore();
      const shown = reachRecoverable(store);
      store.getState().attach({ ...slow, videoStartPts: null }, shown);
      expect(store.getState().attachedSourceRevisionKey).toBe(key);
      expect(store.getState().canRecalibrate).toBe(false);
      store.getState().recalibrate(key);
      expect(store.getState().reloadGeneration).toBe(1);
      expect(store.getState().isRecalibrating).toBe(false);
    });

    it("validates the attached source in recalibrate, not only the published flag", () => {
      // A stale flag: nothing recoverable is attached, and a write outside the store set it.
      const store = createPlaybackStore();
      attachLoaded(store);
      store.setState({ canRecalibrate: true });
      store.getState().recalibrate(key);
      expect(store.getState().reloadGeneration).toBe(0);
    });
  });

  describe("faults found in the second review", () => {
    /** Runs the first automatic recalibration of a request to 12 s. Returns the old element. */
    function firstRecalibration(store: PlaybackStore): FakeVideo {
      const video = attachLoaded(store);
      store.getState().seekApproximate(12);
      store.getState().syncAnchorWaitExpired(key, video);
      expect(store.getState().isRecalibrating).toBe(true);
      return video;
    }

    /** Calls `act` once, from a store listener, on the write of runDeferredNavigation. */
    function onDeferredRunWrite(
      store: PlaybackStore,
      status: "ready" | "unavailable",
      act: () => void,
    ): void {
      let done = false;
      store.subscribe((state, previous) => {
        if (
          !done &&
          state.calibrationStatus === status &&
          previous.calibrationStatus === status &&
          previous.hasDeferredNavigation === state.hasDeferredNavigation
        ) {
          done = true;
          act();
        }
      });
    }

    it("takes the baseline when the same new element attaches again with its metadata", () => {
      const store = createPlaybackStore();
      const old = firstRecalibration(store);
      const next = replaceElement(store, old);
      // The element loaded its metadata at 1.5 s, the start of its timeline, before its ref
      // callback attached it again.
      next.readyState = 1;
      next.currentTime = 1.5;
      next.seeking = false;
      store.getState().attach(slow, next);
      expect(store.getState().isReady).toBe(true);
      expect(store.getState().hasDeferredNavigation).toBe(true);

      store.getState().syncPresentedFrame(key, 1.5, 1, next);
      expect(store.getState().calibrationStatus).toBe("ready");
      // 12 s after the anchor at 1.5 s.
      expect(next.currentTime).toBe(aimed(13.5));
    });

    it("takes the origin of a new element that attaches with its metadata", () => {
      const store = createPlaybackStore();
      const old = firstRecalibration(store);
      const next = createFakeVideo({
        duration: 20,
        readyState: 1,
        initialCurrentTime: 0.75,
      });
      replaceElement(store, old, next);
      // The wait of the new element runs out too: the request runs on the approximate clock,
      // 12 s after the start of its timeline.
      store.getState().syncAnchorWaitExpired(key, next);
      expect(store.getState().calibrationStatus).toBe("unavailable");
      expect(next.currentTime).toBeCloseTo(12.75, 9);
    });

    it("drops a deferred request when a listener of its write attaches another element", () => {
      const noStart: PlaybackSource = {
        ...slow,
        path: "/media/no-start.mp4",
        videoStartPts: null,
      };
      const store = createPlaybackStore();
      const video = attachLoaded(store);
      store.getState().seekApproximate(12);
      const replacement = createFakeVideo({ duration: 20, readyState: 1 });
      onDeferredRunWrite(store, "unavailable", () => {
        store.getState().detach(key, video);
        // A source that cannot calibrate is ready and unavailable at once, so a request that
        // ran would move it.
        store.getState().attach(noStart, replacement);
      });
      store.getState().syncPresentationUnavailable(key, video);
      expect(store.getState().attachedSourceRevisionKey).toBe(
        getSourceRevisionKey(noStart),
      );
      expect(replacement.currentTimeSets).toBe(0);
      expect(video.currentTimeSets).toBe(0);
    });

    it("keeps a deferred request when a listener of its write sends a command that the store refuses", () => {
      const store = createPlaybackStore();
      const video = attachLoaded(store);
      store.getState().seekApproximate(12);
      onDeferredRunWrite(store, "ready", () => store.getState().seekToFrameIndex(-1));
      store.getState().syncPresentedFrame(key, 0, 1, video);
      expect(video.currentTimeSets).toBe(1);
      expect(video.currentTime).toBe(aimed(12));
    });

    it("keeps a deferred request when a command that the store refuses comes before the anchor", () => {
      const store = createPlaybackStore();
      const video = attachLoaded(store);
      store.getState().seekApproximate(12);
      store.getState().seekToFrameIndex(-1);
      store.getState().seekApproximate(Number.NaN);
      expect(store.getState().hasDeferredNavigation).toBe(true);
      store.getState().syncPresentedFrame(key, 0, 1, video);
      expect(video.currentTime).toBe(aimed(12));
    });

    it.each([
      ["no valid start PTS", { videoStartPts: null }],
      ["a time base whose numerator is 0", { videoTimeBase: { n: 0, d: 12800 } }],
    ])(
      "does not reload when the wait runs out for a source with %s",
      (_name, change: Partial<PlaybackSource>) => {
        const store = createPlaybackStore();
        const video = attachLoaded(store);
        store.getState().seekApproximate(12);
        // The same element attaches again with the same key and new metadata.
        store.getState().attach({ ...slow, ...change }, video);
        expect(store.getState().calibrationStatus).toBe("calibrating");

        store.getState().syncAnchorWaitExpired(key, video);
        const state = store.getState();
        expect(state.reloadGeneration).toBe(0);
        expect(state.isRecalibrating).toBe(false);
        expect(state.calibrationStatus).toBe("unavailable");
        expect(state.canRecalibrate).toBe(false);
        expect(video.currentTime).toBe(12);
      },
    );

    it("does not let play start an element that a listener of its write retired", () => {
      const store = createPlaybackStore();
      const shown = reachRecoverable(store);
      fireSeeked(store, key, shown);
      let started = false;
      store.subscribe((state) => {
        if (!started && state.isPlaying) {
          started = true;
          store.getState().recalibrate(key);
        }
      });
      store.getState().play();
      expect(started).toBe(true);
      expect(shown.playCalls).toBe(0);
      expect(store.getState().isPlaying).toBe(false);
      expect(store.getState().isRecalibrating).toBe(true);
    });
  });

  describe("faults found in the third review", () => {
    /**
     * The partial states that the store hands to Zustand while `act` runs. Zustand merges each
     * partial with `Object.assign({}, state, partial)`, so the third argument is the partial.
     */
    function capturePartials(act: () => void): Record<string, unknown>[] {
      const partials: Record<string, unknown>[] = [];
      const original = Object.assign;
      const spy = vi
        .spyOn(Object, "assign")
        .mockImplementation((target: object, ...sources: object[]) => {
          const state = sources[0];
          const partial = sources[1];
          if (
            sources.length === 2 &&
            typeof state === "object" &&
            state !== null &&
            "reloadGeneration" in state &&
            typeof partial === "object" &&
            partial !== null
          ) {
            partials.push({ ...partial });
          }
          return original(target, ...sources) as object;
        });
      try {
        act();
      } finally {
        spy.mockRestore();
      }
      return partials;
    }

    it("writes each of the two flags only when it changes", () => {
      const store = createPlaybackStore();
      const video = attachLoaded(store);
      store.getState().seekApproximate(12);

      // isRecalibrating changes, and canRecalibrate stays false.
      const atHandoff = capturePartials(() =>
        store.getState().syncAnchorWaitExpired(key, video),
      );
      const raised = atHandoff.filter((partial) => "isRecalibrating" in partial);
      expect(raised).toHaveLength(1);
      expect(raised[0]?.isRecalibrating).toBe(true);
      expect(atHandoff.some((partial) => "canRecalibrate" in partial)).toBe(false);

      // canRecalibrate changes at the second wait, and isRecalibrating stays false.
      const next = replaceElement(store, video);
      loadMetadata(store, next);
      const atLoss = capturePartials(() =>
        store.getState().syncAnchorWaitExpired(key, next),
      );
      const recoverable = atLoss.filter((partial) => "canRecalibrate" in partial);
      expect(recoverable).toHaveLength(1);
      expect(recoverable[0]?.canRecalibrate).toBe(true);
      expect(atLoss.some((partial) => "isRecalibrating" in partial)).toBe(false);
    });

    it("leaves the request of a listener alone when it replaces the element on the ready report", () => {
      const noStart: PlaybackSource = {
        ...slow,
        path: "/media/no-start.mp4",
        videoStartPts: null,
      };
      const noStartKey = getSourceRevisionKey(noStart);
      const store = createPlaybackStore();
      const stalled = createFakeVideo({ duration: 20 });
      store.getState().attach(noStart, stalled);
      loadMetadata(store, stalled, noStart);
      store.getState().play();
      stalled.currentTime = 10.02;
      stalled.seeking = false;
      expect(store.getState().syncDecodeStall(noStartKey, stalled)).toBe(true);
      // The source cannot calibrate, so the request of the reload runs at once at the ready
      // report of the new element.
      store.getState().seekApproximate(12);
      store.getState().detach(noStartKey, stalled);
      const next = createFakeVideo({ duration: 20 });
      store.getState().attach(noStart, next);

      const other = createFakeVideo({ duration: 20 });
      let done = false;
      store.subscribe((state, previous) => {
        if (!done && state.isReady && !previous.isReady) {
          done = true;
          store.getState().detach(noStartKey, next);
          store.getState().attach(slow, other);
          loadMetadata(store, other);
          store.getState().seekApproximate(5);
        }
      });
      loadMetadata(store, next, noStart);

      expect(done).toBe(true);
      expect(next.currentTimeSets).toBe(0);
      expect(store.getState().attachedSourceRevisionKey).toBe(key);
      expect(store.getState().hasDeferredNavigation).toBe(true);
      expect(store.getState().seekTargetSeconds).toBe(5);
      store.getState().syncPresentedFrame(key, 0, 1, other);
      expect(other.currentTime).toBe(aimed(5));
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

describe("The player of an audio source (ADR 109)", () => {
  /** 10 s at 44100 Hz. One step is 441 ticks. */
  const source: PlaybackSource = {
    path: "/a.m4a",
    size: 1024,
    mtime: 1,
    videoTimeBase: { n: 1, d: 44_100 },
    videoStartPts: "2112" as Pts,
    videoDurationTicks: "441000" as TickCount,
    approximateDurationSeconds: 10,
    avgFrameRate: { n: 100, d: 1 },
    rFrameRate: { n: 100, d: 1 },
    reportedFrameCount: null,
    audioOnly: true,
    anchorMediaTime: 0,
  };
  const key = getSourceRevisionKey(source);
  const ptsAt = (seconds: number) => String(2112 + seconds * 44_100) as Pts;

  /** The store with a player that is ready, or that plays from 1 s to 2 s. */
  function attached({ segment = false }: { segment?: boolean } = {}) {
    const store = createPlaybackStore();
    const player = createFakeVideo({ duration: 10 });
    store.getState().attach(source, player);
    store.getState().syncReady(key, player);
    const report = (mediaTime: number) => {
      store.getState().syncPresentedFrame(key, mediaTime, undefined, player);
    };
    report(0);
    if (segment) {
      store.getState().playSegment(ptsAt(1), ptsAt(2));
      fireSeeked(store, key, player);
      report(1);
      // The seek to the In paused the player.
      player.pauseCalls = 0;
    }
    return { store, player, report };
  }

  it("sends no seek at its start, and a seek to a PTS has no aim", () => {
    const { store, player, report } = attached();
    expect(player.currentTimeSets).toBe(0);
    expect(store.getState()).toMatchObject({
      calibrationStatus: "ready",
      presentedFrame: { inferredSourcePts: "2112" },
    });
    // A video element of the same source sends one before it plays (ADR 107).
    store.getState().play();
    expect(player.currentTimeSets).toBe(0);
    report(0.01);
    expect(store.getState().presentedFrame?.inferredSourcePts).toBe("2553");
    store.getState().seekToPts(ptsAt(3));
    expect(player.currentTime).toBe(3);
  });

  it("goes to the PTS of a step, and not to the middle of the step", () => {
    // At 22050 Hz, 10 ms has 220.5 ticks, so the PTS of an odd step is rounded.
    const timeBase = { n: 1, d: 22_050 };
    const slow: PlaybackSource = {
      ...source,
      videoTimeBase: timeBase,
      videoDurationTicks: "220500" as TickCount,
    };
    const slowKey = getSourceRevisionKey(slow);
    const store = createPlaybackStore();
    const player = createFakeVideo({ duration: 10 });
    store.getState().attach(slow, player);
    store.getState().syncReady(slowKey, player);
    /** Ends the seek, as the player does: the report of the step comes in front of the event. */
    const end = () => {
      const mediaTime = player.currentTime;
      store.getState().syncPresentedFrame(slowKey, mediaTime, undefined, player);
      fireSeeked(store, slowKey, player);
      return mediaTime;
    };
    expect(end()).toBe(0);
    store.getState().seekNominal(1);
    // A step that comes during a seek counts from the target of that seek.
    store.getState().seekNominal(1);
    expect(end()).toBe(221 / 22_050);
    expect(end()).toBe(441 / 22_050);
    expect(store.getState().presentedFrame?.inferredSourcePts).toBe(String(2112 + 441));
    store.getState().seekNominal(-1);
    expect(end()).toBe(221 / 22_050);
    store.getState().seekToFrameIndex(35);
    expect(end()).toBe(7718 / 22_050);
  });

  /** A store whose player stands at `position` and reported the step at `step`, both in seconds. */
  function standing(facts: Partial<PlaybackSource>, position: number, step: number) {
    const audio: PlaybackSource = { ...source, ...facts };
    const audioKey = getSourceRevisionKey(audio);
    const store = createPlaybackStore();
    const player = createFakeVideo({ duration: audio.approximateDurationSeconds ?? 0 });
    store.getState().attach(audio, player);
    store.getState().syncReady(audioKey, player);
    // The first report of the player is the step at its start.
    store.getState().syncPresentedFrame(audioKey, 0, undefined, player);
    player.currentTime = position;
    player.seeking = false;
    store.getState().syncPresentedFrame(audioKey, step, undefined, player);
    const { currentTimeSets } = player;
    /** The number of seeks that the store sent after that. */
    const seeks = () => player.currentTimeSets - currentTimeSets;
    return { store, player, seeks };
  }

  it("steps from the step on screen, also when the player is at the start of the next one", () => {
    // Behind a segment, the player stands at the Out, and the last step of the segment is on screen.
    const out = standing({}, 1, 0.99);
    expect(out.store.getState().seekNominal(1)).toBe("stepped");
    expect(out.seeks()).toBe(1);
    expect(out.player.currentTime).toBe(1);
    const back = standing({}, 1, 0.99);
    expect(back.store.getState().seekNominal(-1)).toBe("stepped");
    expect(back.player.currentTime).toBe(0.98);

    // A click 1.06 µs in front of step 1 of an MP3 shows step 0.
    const timeBase = { n: 1, d: 14_112_000 };
    const facts = {
      videoTimeBase: timeBase,
      videoStartPts: "353600" as Pts,
      videoDurationTicks: "141120000" as TickCount,
    };
    const click = standing(facts, 141_105 / 14_112_000, 0);
    expect(click.store.getState().seekNominal(1)).toBe("stepped");
    expect(click.player.currentTime).toBe(0.01);
  });

  it("seeks to the start of a step by its number, also to the step on screen", () => {
    // Behind a segment, the player stands at the Out, and the last step of the segment is on screen.
    const { player, seeks, store } = standing({}, 1, 0.99);
    store.getState().seekToFrameIndex(99);
    expect(seeks()).toBe(1);
    expect(player.currentTime).toBe(0.99);
    expect(store.getState().seekTargetSeconds).toBe(0.99);
    // No step is behind the last one.
    store.getState().seekToFrameIndex(1000);
    fireSeeked(store, key, player);
    expect(player.currentTime).toBe(9.99);
  });

  it("takes a scrub request at the time of an exact seek with no sound, and drops the repeat of a scrub request", () => {
    const request = vi.spyOn(scrubCue, "request").mockImplementation(() => {});
    type Player = ReturnType<typeof createFakeVideo>;
    /** The player ends its seek at `step`. */
    const settle = (store: PlaybackStore, player: Player, step: number) => {
      store.getState().syncPresentedFrame(key, step, undefined, player);
      fireSeeked(store, key, player);
    };
    // The end of the source is behind the start of its last step, which the player reports.
    const end = 440_999;
    const cases: readonly [
      name: string,
      ticks: number,
      step: number,
      run: (store: PlaybackStore, player: Player) => void,
    ][] = [
      ["a settled seek", end, 9.99, (store, player) => settle(store, player, 9.99)],
      ["a seek that runs", end, 9.99, () => {}],
      [
        "a seek that kept a playback running, which paused later",
        2 * 44_100,
        2,
        (store, player) => {
          store.getState().play();
          store.getState().seekToPts(ptsAt(2), { keepPlaying: true });
          fireSeeked(store, key, player);
          fireSeeked(store, key, player);
          // The playback goes on to 2.504 s.
          player.currentTime = 2.504;
          player.seeking = false;
          store.getState().syncPresentedFrame(key, 2.5, undefined, player);
          store.getState().pause();
        },
      ],
    ];
    for (const [name, ticks, step, run] of cases) {
      const { store, player } = standing({}, 1, 0.99);
      const place = String(2112 + ticks) as Pts;
      store.getState().seekToPts(place);
      run(store, player);
      expect(store.getState().isPlaying, name).toBe(false);
      store.getState().seekToPts(place, { scrub: true });
      while (player.seeking) {
        settle(store, player, step);
      }
      // The display keeps the target until the exact seek at the release.
      expect(store.getState().seekTargetSeconds, name).toBe(ticks / 44_100);
      expect(player.currentTime, name).toBe(ticks / 44_100);
      const { currentTimeSets } = player;
      store.getState().seekToPts(place, { scrub: true });
      expect(player.currentTimeSets, name).toBe(currentTimeSets);
      expect(store.getState().seekTargetSeconds, name).toBe(ticks / 44_100);
      // The sample did not move away from the exact seek (ADR 022).
      expect(request, name).not.toHaveBeenCalled();
    }
    request.mockRestore();
  });

  it("stays at the step on screen when its player fails", () => {
    // The player is inside the step, or at an Out, which is the start of the next one.
    for (const position of [0.994, 1]) {
      const { store, player } = standing({}, position, 0.99);
      expect(store.getState().syncDecodeStall(key, player)).toBe(true);
      expect(store.getState()).toMatchObject({
        decodeStall: { atSeconds: 0.99 },
        approximateBrowserTimeSeconds: 0.99,
        presentedFrame: null,
      });
    }
    // During a seek, the player is at its target, and no step is on screen.
    const seeking = standing({}, 1, 0.99);
    seeking.store.getState().seekToPts(ptsAt(3));
    seeking.store.getState().syncDecodeStall(key, seeking.player);
    expect(seeking.store.getState().decodeStall).toEqual({ atSeconds: 3 });
  });

  it("does not move at the first and at the last step", () => {
    // The last step can be short: here it has 1 ms.
    for (const [ticks, last] of [
      ["44100", 0.99],
      ["44144", 1],
    ] as const) {
      const seconds = Number(ticks) / 44_100;
      const facts = {
        videoDurationTicks: ticks as TickCount,
        approximateDurationSeconds: seconds,
      };
      // End puts the player at the start of the last step, and a playback leaves it at the end.
      for (const position of [last, seconds]) {
        const end = standing(facts, position, last);
        expect(end.store.getState().seekNominal(1)).toBe("edge");
        expect(end.seeks()).toBe(0);
        expect(end.store.getState().seekNominal(-1)).toBe("stepped");
        expect(end.player.currentTime).toBeCloseTo(last - 0.01, 12);
      }
      const start = standing(facts, 0.004, 0);
      expect(start.store.getState().seekNominal(-1)).toBe("edge");
      expect(start.seeks()).toBe(0);
      // A longer step ends at the last step.
      expect(start.store.getState().seekNominal(500)).toBe("stepped");
      expect(start.player.currentTime).toBe(last);
      expect(start.store.getState().seekTargetSeconds).toBe(last);
    }
  });

  it("steps back from a seek to the end that did not end yet", () => {
    const { store, player } = standing({}, 0, 0);
    store.getState().seekToPts(String(2112 + 441_000) as Pts);
    expect(player.currentTime).toBe(10);
    // The end belongs to the last step.
    store.getState().seekNominal(-1);
    player.seeking = false;
    store.getState().syncSeeked(key, player);
    expect(player.currentTime).toBe(9.98);
  });

  it("plays a segment that starts at the last tick", () => {
    // At 22050 Hz, the margin of ADR 028 is one tick, so the last tick would be in a later step.
    const slow: PlaybackSource = {
      ...source,
      videoTimeBase: { n: 1, d: 22_050 },
      videoDurationTicks: "220500" as TickCount,
    };
    const pts = (ticks: number) => String(2112 + ticks) as Pts;
    expect(canPlaySegment(slow, pts(220_499), pts(220_500))).toBe(true);
    expect(canPlaySegment(slow, pts(220_500), pts(220_501))).toBe(false);
    // A source that is not longer than the margin has step 0. A video has no frame there.
    const short: PlaybackSource = { ...slow, videoDurationTicks: "1" as TickCount };
    expect(canPlaySegment(short, pts(0), pts(1))).toBe(true);
    expect(canPlaySegment(short, pts(0), pts(300))).toBe(true);
    expect(canPlaySegment({ ...short, audioOnly: false }, pts(0), pts(1))).toBe(false);
  });

  it("starts a new player at the exact place of the seek that loads it", () => {
    // A failure keeps the player, and the next seek loads a new one (ADR 039). Its first step answers no
    // seek behind the start, because the playback must start there. With 1 µs ticks, the tick 9999 is
    // exactly at the margin of step 1 (ADR 028).
    const facts = {
      videoTimeBase: { n: 1, d: 1_000_000 },
      videoStartPts: "0" as Pts,
      videoDurationTicks: "9999000" as TickCount,
      approximateDurationSeconds: 9.999,
    };
    const audio: PlaybackSource = { ...source, ...facts };
    const audioKey = getSourceRevisionKey(audio);
    for (const [ticks, seeks] of [
      [0, 0],
      [1, 1],
      [5000, 1],
      [9999, 1],
      [10_000, 1],
    ]) {
      const { store, player } = standing(facts, 3, 3);
      expect(store.getState().syncDecodeStall(audioKey, player)).toBe(true);
      store.getState().seekToPts(String(ticks) as Pts);
      expect(store.getState().reloadGeneration).toBe(1);
      const next = createFakeVideo({ duration: 9.999 });
      store.getState().attach(audio, next);
      store.getState().syncReady(audioKey, next);
      expect(next.currentTime).toBe(ticks / 1_000_000);
      expect(next.currentTimeSets).toBe(seeks);
    }
  });

  it("steps from the step that a scrub shows, while the pointer is down", () => {
    // At these rates, 10 ms is not a whole number of ticks, and the tick in front of some steps is exactly
    // at their margin (ADR 028). The step of each place must be the one that the player reports.
    for (const [d, seconds] of [
      [22_050, 2],
      [11_025, 3],
    ] as const) {
      const timeBase = { n: 1, d };
      const facts = {
        videoTimeBase: timeBase,
        videoStartPts: "0" as Pts,
        videoDurationTicks: String(seconds * d) as TickCount,
        approximateDurationSeconds: seconds,
      };
      const { store, player } = standing(facts, 0, 0);
      const slowKey = getSourceRevisionKey({ ...source, ...facts });
      const wrong: number[] = [];
      for (let ticks = 0; ticks < seconds * d; ticks++) {
        store.getState().seekToPts(String(ticks) as Pts, { scrub: true });
        fireSeeked(store, slowKey, player);
        store.getState().seekNominal(1);
        fireSeeked(store, slowKey, player);
        const rate = { n: 100, d: 1 };
        const step = Number(frameIndexOfTicks(BigInt(ticks), timeBase, rate, timeBase));
        const next = Math.min(step + 1, seconds * 100 - 1);
        if (Math.round(player.currentTime * d) !== Math.round((next * d) / 100)) {
          wrong.push(ticks);
        }
      }
      expect(wrong).toEqual([]);
    }
  });

  it("does not stop a segment at the report of its last step", () => {
    const { store, player, report } = attached({ segment: true });
    report(1.99);
    report(1.99);
    expect(player.paused).toBe(false);
    expect(store.getState()).toMatchObject({
      isPlaying: true,
      playbackStop: { phase: "playing" },
      segmentPlayback: { reached: false },
    });
  });

  it("stops a segment once when the player is at the Out", () => {
    const { store, player, report } = attached({ segment: true });
    report(1.99);
    store.getState().syncStopReached(key, player);
    expect(player.pauseCalls).toBe(1);
    const stopped = {
      isPlaying: false,
      presentedFrame: { inferredSourcePts: ptsAt(1.99) },
      playbackStop: {
        phase: "stopped",
        inPts: ptsAt(1),
        outPts: ptsAt(2),
        restPts: ptsAt(1.99),
        windowEndSeconds: null,
      },
      segmentPlayback: { reached: true },
    };
    expect(store.getState()).toMatchObject(stopped);
    // The pause of the player reports the step again and sends its event.
    report(1.99);
    store.getState().syncPause(key, player);
    store.getState().syncStopReached(key, player);
    expect(store.getState()).toMatchObject(stopped);
    expect(player.pauseCalls).toBe(1);
    expect(player.currentTimeSets).toBe(1);
  });

  it("does not stop for another player, or with no Out", () => {
    const { store, player } = attached({ segment: true });
    store.getState().syncStopReached(key, createFakeVideo());
    store.getState().syncStopReached("/b.m4a:1:1", player);
    expect(store.getState().playbackStop?.phase).toBe("playing");
    store.getState().play();
    expect(store.getState().playbackStop).toBeNull();
    store.getState().syncStopReached(key, player);
    expect(store.getState().isPlaying).toBe(true);
    expect(player.pauseCalls).toBe(0);
  });

  it("keeps the stop of a listener that starts another segment at the pause", () => {
    const { store, player } = attached({ segment: true });
    const end = store.subscribe((state, before) => {
      if (before.isPlaying && !state.isPlaying) {
        end();
        store.getState().playSegment(ptsAt(4), ptsAt(5));
      }
    });
    store.getState().syncStopReached(key, player);
    expect(store.getState()).toMatchObject({
      isPlaying: true,
      playbackStop: { phase: "playing", inPts: ptsAt(4) },
      segmentPlayback: { reached: false },
    });
  });

  it("does not reach the Out when a listener of the stop seeks", () => {
    const { store, player, report } = attached({ segment: true });
    report(1.99);
    const end = store.subscribe(({ playbackStop }) => {
      if (playbackStop?.phase === "stopped") {
        end();
        store.getState().seekToPts(ptsAt(4));
      }
    });
    store.getState().syncStopReached(key, player);
    expect(player.currentTime).toBe(4);
    expect(store.getState()).toMatchObject({
      isPlaying: false,
      playbackStop: null,
      segmentPlayback: { reached: false },
    });
  });
});
