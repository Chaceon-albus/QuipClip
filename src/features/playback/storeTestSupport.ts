/**
 * The fake media element and the sources that the suites of the playback store share.
 * Only test files import this module.
 */

import { vi } from "vitest";
import { getSourceRevisionKey } from "@/features/media";
import type { Pts } from "@/types/project";
import type { PlaybackStore } from "./store";
import type { PlaybackMediaElement, PlaybackSource } from "./types";

/** How a web view turns a time into whole microseconds. */
type MicrosecondClock = "round" | "truncate";

/** A time in seconds on a clock of whole microseconds. */
export function toMicrosecondClock(seconds: number, clock: MicrosecondClock): number {
  const micros = seconds * 1e6;
  return (clock === "round" ? Math.round(micros) : Math.floor(micros)) / 1e6;
}

/**
 * Creates a minimal fake video element for isolated unit testing.
 */
export function createFakeVideo(options?: {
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
export function fireSeeked(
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
export async function flushAsync(): Promise<void> {
  await Promise.resolve();
  await Promise.resolve();
}

export const tb25 = { n: 1, d: 25 };
export const tbNtsc = { n: 1001, d: 30000 };
export const fps25 = { n: 25, d: 1 };
export const fpsNtsc = { n: 30000, d: 1001 };

/** 25 fps on 1/25, from PTS 0. 10 s. */
export const sourceA: PlaybackSource = {
  path: "/media/clipA.mp4",
  size: 1048576,
  mtime: 1724976000,
  videoTimeBase: tb25,
  videoStartPts: "0" as Pts,
  avgFrameRate: fps25,
  rFrameRate: fps25,
  approximateDurationSeconds: 10.0,
};

/** 29.97 fps on 1001/30000, from PTS 1000. 15 s. */
export const sourceB: PlaybackSource = {
  path: "/media/clipB.mp4",
  size: 2097152,
  mtime: 1724976500,
  videoTimeBase: tbNtsc,
  videoStartPts: "1000" as Pts,
  avgFrameRate: fpsNtsc,
  rFrameRate: fpsNtsc,
  approximateDurationSeconds: 15.0,
};

export const identityA = getSourceRevisionKey(sourceA);
export const identityB = getSourceRevisionKey(sourceB);
