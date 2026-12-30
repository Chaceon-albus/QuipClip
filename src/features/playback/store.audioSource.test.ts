import { describe, expect, it, vi } from "vitest";
import { getSourceRevisionKey } from "@/features/media";
import { frameIndexOfTicks } from "@/lib/timecode";
import type { Pts, TickCount } from "@/types/project";
import { scrubCue } from "./cue";
import { canPlaySegment, createPlaybackStore, type PlaybackStore } from "./store";
import { createFakeVideo, fireSeeked } from "./storeTestSupport";
import type { PlaybackSource } from "./types";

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
