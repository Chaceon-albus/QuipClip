/**
 * A media element that plays, and the steps of a Play Segment (ADR 026), for the suites of
 * the playback store. Only test files import this module.
 */

import { expect } from "vitest";
import { getSourceRevisionKey } from "@/features/media";
import type { Pts, TickCount } from "@/types/project";
import { getDisplayedElapsedSeconds } from "./presentation";
import { createPlaybackStore } from "./store";
import type { PlaybackMediaElement, PlaybackSource } from "./types";

/**
 * A media element that plays: `advanceTo` moves the position as playback does, with no seek,
 * and only an assignment of `currentTime` counts as a seek. A seek past `duration` stops there.
 */
export interface PlayingVideo extends PlaybackMediaElement {
  seeking: boolean;
  paused: boolean;
  ended: boolean;
  readonly seeks: number;
  readonly playCalls: number;
  readonly pauseCalls: number;
  advanceTo: (time: number) => void;
}

export function createPlayingVideo(duration: number): PlayingVideo {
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
export const gridSource: PlaybackSource = {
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
export const otherSource: PlaybackSource = { ...gridSource, path: "/media/other.mp4" };

/**
 * A calibrated source with its first frame at `lead` on the browser timeline. `frame(pts)` plays
 * to the frame at that PTS and presents it, with the position `offset` seconds into the frame.
 * `seeked(pts)` finishes the running seek and presents the frame at that PTS.
 */
export function attachPlaying(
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

export type Harness = ReturnType<typeof attachPlaying>;

/** Starts Play Segment and lets the seek to the In finish on the In frame. */
export function startSegment(h: Harness, inPts: string, outPts: string): void {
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
export function playFrames(h: Harness, from: number, to: number): void {
  for (let k = from; k <= to; k++) {
    h.frame(String(k));
  }
}
