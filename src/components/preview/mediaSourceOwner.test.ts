import { describe, expect, it, vi } from "vitest";
import { getSourceRevisionKey } from "@/features/media";
import { createPlaybackStore, type PlaybackSource } from "@/features/playback";
import type { ScrubCue } from "@/features/playback/cue";
import type {
  MseControllerEvents,
  MseSource,
  MseVideoElement,
} from "@/features/playback/mse/controller";
import type { PcmCue } from "@/features/playback/mse/pcmCue";
import { aimed } from "@/features/playback/seekTestSupport";
import type { Pts } from "@/types/project";
import {
  createMediaSourceOwner,
  createMediaSourceStoreActions,
  SEEK_HOLD_MS,
  stalledSeekWaitMs,
  type MediaSourceTarget,
} from "./mediaSourceOwner";

const SOURCE: MseSource = {
  path: "/media/live.flv",
  size: 10,
  mtime: 1,
  container: "flv",
  formatStartTime: null,
  videoStartSeconds: 1234.567,
  durationSeconds: 240,
  audio: "copy",
  audioCodec: "aac",
  audioStreamIndex: 1,
  videoStreamIndex: 0,
  pcm: true,
  rescanConfig: false,
};

const TARGET: MediaSourceTarget = {
  sourceRevisionKey: "live",
  source: SOURCE,
  hasAudio: true,
};

/** A video element with the events that the owner and the controller use. */
function fakeElement(): HTMLVideoElement & { fire: (type: string) => void } {
  const listeners = new Map<string, Set<() => void>>();
  const element = {
    currentTime: 0,
    addEventListener: (type: string, listener: () => void) => {
      const set = listeners.get(type) ?? new Set();
      set.add(listener);
      listeners.set(type, set);
    },
    removeEventListener: (type: string, listener: () => void) => {
      listeners.get(type)?.delete(listener);
    },
    fire: (type: string) => {
      for (const listener of listeners.get(type) ?? []) {
        listener();
      }
    },
  };
  return element as unknown as HTMLVideoElement & { fire: (type: string) => void };
}

function fakeCue(): PcmCue & { added: unknown[][] } {
  const added: unknown[][] = [];
  return {
    added,
    request: vi.fn(),
    stop: vi.fn(),
    addPcm: (...args: unknown[]) => {
      added.push(args);
    },
    endPcm: vi.fn(),
    ensure: vi.fn(),
    prime: vi.fn(),
    setGain: vi.fn(),
    destroy: vi.fn(),
  };
}

function setup(repairsLateSeeks = true) {
  const controllers: {
    element: MseVideoElement;
    source: MseSource;
    events: MseControllerEvents;
    destroy: ReturnType<typeof vi.fn>;
  }[] = [];
  const cues: ReturnType<typeof fakeCue>[] = [];
  const installed: (ScrubCue | null)[] = [];
  const traced: [string, Record<string, unknown>][] = [];
  let ready = true;
  const waiting: (() => void)[] = [];
  const store = {
    syncExpectedFirstFrame: vi.fn(),
    syncPresentationUnavailable: vi.fn(),
    denySourcePrecision: vi.fn(),
    syncFrameTable: vi.fn(),
    seekOverGap: vi.fn(),
    repairSeek: vi.fn(),
    repairStalledSeek: vi.fn(),
    holdSeeks: vi.fn(),
    releaseSeekHold: vi.fn(),
    whenReady: (run: () => void) => {
      if (ready) {
        run();
        return () => undefined;
      }
      waiting.push(run);
      return () => {
        const index = waiting.indexOf(run);
        if (index >= 0) {
          waiting.splice(index, 1);
        }
      };
    },
  };
  const pane = {
    onNonMonotonic: vi.fn(),
    onAudioOmitted: vi.fn(),
    onFailure: vi.fn(),
  };
  const warn = vi.fn();
  const gestures = new Set<() => void>();
  const owner = createMediaSourceOwner({
    createController: (element, source, events) => {
      const destroy = vi.fn();
      controllers.push({ element, source, events, destroy });
      return { destroy, frameStarts: () => [1, 1.05], lastFrameStart: () => 1.05 };
    },
    createCue: (source, gain) => {
      void source;
      const cue = fakeCue();
      cue.setGain(gain);
      cues.push(cue);
      return cue;
    },
    setScrubCue: (cue) => installed.push(cue),
    listenForGestures: (callback) => {
      gestures.add(callback);
      return () => gestures.delete(callback);
    },
    trace: (event, fields = {}) => traced.push([event, { ...fields }]),
    store,
    pane,
    repairsLateSeeks,
    holdsSeeksAfterSeeked: repairsLateSeeks,
    warn,
  });
  return {
    owner,
    controllers,
    cues,
    installed,
    traced,
    gesture: () => {
      for (const callback of [...gestures]) {
        callback();
      }
    },
    gestureCount: () => gestures.size,
    store,
    pane,
    warn,
    setReady: (value: boolean) => {
      ready = value;
      if (value) {
        for (const run of waiting.splice(0)) {
          run();
        }
      }
    },
  };
}

describe("createMediaSourceOwner", () => {
  it("starts the controller and installs the cue of the element", () => {
    const { owner, controllers, cues, installed } = setup();
    const element = fakeElement();
    owner.attach(element, TARGET, 1);
    expect(controllers).toHaveLength(1);
    expect(controllers[0]?.element).toBe(element);
    expect(controllers[0]?.source).toBe(SOURCE);
    expect(installed).toEqual([cues[0]]);
    expect(owner.element()).toBe(element);

    owner.attach(element, TARGET, 1);
    expect(controllers).toHaveLength(1);
  });

  it("traces the start and the stop of its cue (ADR 077)", () => {
    const { owner, traced } = setup();
    const element = fakeElement();
    owner.attach(element, TARGET, 1);
    owner.detach(element);
    expect(traced).toEqual([
      ["cueStart", { kind: "flv", file: "live.flv", stream: 1 }],
      ["cueStop", { kind: "flv" }],
    ]);
  });

  it("gives the store the frames of the controller, and takes them back when it stops", () => {
    const { owner, store } = setup();
    const element = fakeElement();
    owner.attach(element, TARGET, 1);
    expect(store.syncFrameTable).toHaveBeenCalledTimes(1);
    const [key, given, table] = store.syncFrameTable.mock.calls[0] as [
      string,
      HTMLVideoElement,
      { frameStarts: () => readonly number[]; lastFrameStart: () => number | null },
    ];
    expect([key, given]).toEqual(["live", element]);
    expect(table.frameStarts()).toEqual([1, 1.05]);
    expect(table.lastFrameStart()).toBe(1.05);

    owner.detach(element);
    expect(store.syncFrameTable).toHaveBeenLastCalledWith("live", element, null);
  });

  it("starts no cue for a source without audio or with its audio left out", () => {
    const { owner, cues, installed } = setup();
    owner.attach(fakeElement(), { ...TARGET, hasAudio: false }, 1);
    owner.attach(fakeElement(), { ...TARGET, source: { ...SOURCE, audio: "omit" } }, 1);
    expect(cues).toHaveLength(0);
    expect(installed).toEqual([]);
  });

  it("repairs a late seek 100 ms after its seeked, or after a second without one", () => {
    vi.useFakeTimers();
    try {
      const { owner, controllers, store } = setup();
      const element = Object.assign(fakeElement(), { seeking: true });
      owner.attach(element, TARGET, 1);
      controllers[0]?.events.onSeekDataArrived?.(64.533, true);
      vi.advanceTimersByTime(500);
      element.seeking = false;
      element.fire("seeked");
      vi.advanceTimersByTime(99);
      expect(store.repairSeek).not.toHaveBeenCalled();
      vi.advanceTimersByTime(1);
      expect(store.repairSeek).toHaveBeenCalledWith("live", element, 64.533, true);
      element.fire("seeked");
      vi.advanceTimersByTime(2000);
      expect(store.repairSeek).toHaveBeenCalledTimes(1);

      // A seek that never ends gets the repair after a second.
      element.seeking = true;
      controllers[0]?.events.onSeekDataArrived?.(10, false);
      vi.advanceTimersByTime(999);
      expect(store.repairSeek).toHaveBeenCalledTimes(1);
      vi.advanceTimersByTime(1);
      expect(store.repairSeek).toHaveBeenLastCalledWith("live", element, 10, false);

      // A seek that already ended gets it after 100 ms.
      element.seeking = false;
      controllers[0]?.events.onSeekDataArrived?.(12, true);
      vi.advanceTimersByTime(100);
      expect(store.repairSeek).toHaveBeenLastCalledWith("live", element, 12, true);

      // Another web view lands right, and a released element gets none.
      const other = setup(false);
      other.owner.attach(fakeElement(), TARGET, 1);
      other.controllers[0]?.events.onSeekDataArrived?.(64.533, true);
      vi.advanceTimersByTime(2000);
      expect(other.store.repairSeek).not.toHaveBeenCalled();
      controllers[0]?.events.onSeekDataArrived?.(20, true);
      owner.detach(element);
      vi.advanceTimersByTime(2000);
      expect(store.repairSeek).toHaveBeenCalledTimes(3);
    } finally {
      vi.useRealTimers();
    }
  });

  it("holds the seeks of the store for 20 ms after a seeked that leaves the element idle", () => {
    vi.useFakeTimers();
    try {
      const { owner, store } = setup();
      const element = Object.assign(fakeElement(), { seeking: false });
      owner.attach(element, TARGET, 1);
      element.fire("seeked");
      expect(store.holdSeeks).toHaveBeenCalledWith("live", element);
      vi.advanceTimersByTime(SEEK_HOLD_MS - 1);
      expect(store.releaseSeekHold).not.toHaveBeenCalled();
      vi.advanceTimersByTime(1);
      expect(store.releaseSeekHold).toHaveBeenCalledWith("live", element);

      // A queued seek that started inside the seeked leaves the element seeking: no hold.
      element.seeking = true;
      element.fire("seeked");
      expect(store.holdSeeks).toHaveBeenCalledTimes(1);

      // A seeked during a hold starts the hold again from that seeked.
      element.seeking = false;
      element.fire("seeked");
      vi.advanceTimersByTime(10);
      element.fire("seeked");
      vi.advanceTimersByTime(SEEK_HOLD_MS - 1);
      expect(store.releaseSeekHold).toHaveBeenCalledTimes(1);
      vi.advanceTimersByTime(1);
      expect(store.releaseSeekHold).toHaveBeenCalledTimes(2);

      // A released element holds nothing, and neither does another web view.
      element.fire("seeked");
      owner.detach(element);
      vi.advanceTimersByTime(100);
      expect(store.releaseSeekHold).toHaveBeenCalledTimes(2);
      element.fire("seeked");
      expect(store.holdSeeks).toHaveBeenCalledTimes(4);
      const other = setup(false);
      const otherElement = Object.assign(fakeElement(), { seeking: false });
      other.owner.attach(otherElement, TARGET, 1);
      otherElement.fire("seeked");
      expect(other.store.holdSeeks).not.toHaveBeenCalled();
    } finally {
      vi.useRealTimers();
    }
  });

  it("waits longer for a seek far from its keyframe, up to 10 s", () => {
    expect(stalledSeekWaitMs(null)).toBe(1000);
    expect(stalledSeekWaitMs(0)).toBe(1000);
    expect(stalledSeekWaitMs(1.98)).toBe(1000);
    expect(stalledSeekWaitMs(6)).toBe(3000);
    expect(stalledSeekWaitMs(60)).toBe(10_000);
    expect(stalledSeekWaitMs(Number.NaN)).toBe(1000);
  });

  it("asks the store to end a seek into buffered data at each wait while it runs", () => {
    vi.useFakeTimers();
    try {
      const { owner, controllers, store } = setup();
      const element = Object.assign(fakeElement(), { seeking: true });
      owner.attach(element, TARGET, 1);
      controllers[0]?.events.onBufferedSeek?.(64.5, true, 0.5);
      vi.advanceTimersByTime(999);
      expect(store.repairStalledSeek).not.toHaveBeenCalled();
      vi.advanceTimersByTime(1);
      expect(store.repairStalledSeek).toHaveBeenCalledWith("live", element, 64.5, true);
      vi.advanceTimersByTime(1000);
      expect(store.repairStalledSeek).toHaveBeenCalledTimes(2);

      // The seek ended: the watch stops.
      element.seeking = false;
      vi.advanceTimersByTime(5000);
      expect(store.repairStalledSeek).toHaveBeenCalledTimes(2);

      // A decode of 6 s from the keyframe gets 3 s before the first ask.
      element.seeking = true;
      controllers[0]?.events.onBufferedSeek?.(70, true, 6);
      vi.advanceTimersByTime(2999);
      expect(store.repairStalledSeek).toHaveBeenCalledTimes(2);
      vi.advanceTimersByTime(1);
      expect(store.repairStalledSeek).toHaveBeenCalledTimes(3);

      // The next seeking or seeked event of the element ends the watch, as when another seek,
      // which the controller does not report, replaces this one.
      element.fire("seeking");
      vi.advanceTimersByTime(10_000);
      expect(store.repairStalledSeek).toHaveBeenCalledTimes(3);
      controllers[0]?.events.onBufferedSeek?.(71, true, null);
      element.seeking = false;
      element.fire("seeked");
      element.seeking = true;
      vi.advanceTimersByTime(10_000);
      expect(store.repairStalledSeek).toHaveBeenCalledTimes(3);
      store.repairStalledSeek.mockClear();

      // A late seeked event of an older seek, while this seek runs, keeps the watch.
      controllers[0]?.events.onBufferedSeek?.(72, true, null);
      element.fire("seeked");
      vi.advanceTimersByTime(1000);
      expect(store.repairStalledSeek).toHaveBeenLastCalledWith(
        "live",
        element,
        72,
        true,
      );
      element.fire("seeking");
      store.repairStalledSeek.mockClear();

      // A newer seek ends the watch of the one before it.
      controllers[0]?.events.onBufferedSeek?.(10, true, null);
      vi.advanceTimersByTime(500);
      controllers[0]?.events.onBufferedSeek?.(20, false, null);
      vi.advanceTimersByTime(999);
      expect(store.repairStalledSeek).not.toHaveBeenCalled();
      vi.advanceTimersByTime(1);
      expect(store.repairStalledSeek).toHaveBeenCalledTimes(1);
      expect(store.repairStalledSeek).toHaveBeenLastCalledWith(
        "live",
        element,
        20,
        false,
      );

      // A released element gets no more, and another web view ends its seeks.
      owner.detach(element);
      vi.advanceTimersByTime(5000);
      expect(store.repairStalledSeek).toHaveBeenCalledTimes(1);
      const other = setup(false);
      other.owner.attach(Object.assign(fakeElement(), { seeking: true }), TARGET, 1);
      other.controllers[0]?.events.onBufferedSeek?.(64.5, true, null);
      vi.advanceTimersByTime(5000);
      expect(other.store.repairStalledSeek).not.toHaveBeenCalled();
    } finally {
      vi.useRealTimers();
    }
  });

  it("connects the reports to the store and the pane", () => {
    const { owner, controllers, cues, store, pane, warn } = setup();
    const element = fakeElement();
    owner.attach(element, TARGET, 1);
    const events = controllers[0]?.events;
    events?.onExpectedFirstFrame(0.08);
    expect(store.syncExpectedFirstFrame).toHaveBeenCalledWith("live", element, 0.08);
    events?.onFirstFrameMismatch("the tag is at 1 ms");
    expect(warn).toHaveBeenCalledTimes(1);
    expect(store.syncPresentationUnavailable).toHaveBeenCalledWith("live", element);
    events?.onNonMonotonic();
    expect(store.denySourcePrecision).toHaveBeenCalledWith("live", element);
    expect(pane.onNonMonotonic).toHaveBeenCalledWith("live");
    events?.onAudioOmitted();
    expect(pane.onAudioOmitted).toHaveBeenCalledWith("live");
    events?.onFailure({ kind: "ffmpegMissing" });
    expect(pane.onFailure).toHaveBeenCalledWith("live", element, {
      kind: "ffmpegMissing",
    });
    const bytes = new Uint8Array([1, 2]);
    events?.onPcm?.(3, 1234.5, bytes);
    expect(cues[0]?.added).toEqual([[3, 1234.5, bytes]]);
    const end = {
      status: "failed" as const,
      reachedEnd: false,
      next: null,
      bytesRead: 0,
      nonMonotonic: false,
      damaged: false,
      detail: "Decoder not found",
    };
    events?.onPcmEnd?.(end, 3);
    expect(cues[0]?.endPcm).toHaveBeenCalledWith(end, 3);
  });

  it("seeks over a gap once the store is ready", () => {
    const { owner, controllers, store, setReady } = setup();
    setReady(false);
    owner.attach(fakeElement(), TARGET, 1);
    controllers[0]?.events.onGap(0.08, 0);
    expect(store.seekOverGap).not.toHaveBeenCalled();
    setReady(true);
    expect(store.seekOverGap).toHaveBeenCalledWith(0.08);
  });

  it("drops a gap seek when another seek took the element out of the gap", () => {
    const { owner, controllers, store, setReady } = setup();
    setReady(false);
    const element = fakeElement();
    owner.attach(element, TARGET, 1);
    controllers[0]?.events.onGap(0.08, 0);
    // The seek of a reload ran first.
    element.currentTime = 120;
    setReady(true);
    expect(store.seekOverGap).not.toHaveBeenCalled();
  });

  it("seeks back over a gap for an element that waits after its start", () => {
    const { owner, controllers, store } = setup();
    const element = fakeElement();
    owner.attach(element, TARGET, 1);
    element.currentTime = 33.98;
    controllers[0]?.events.onGap(29.749, 33.98);
    expect(store.seekOverGap).toHaveBeenCalledWith(29.749);
  });

  it("drops a gap seek when a seek took the element past the end of the gap", () => {
    const { owner, controllers, store, setReady } = setup();
    setReady(false);
    const element = fakeElement();
    owner.attach(element, TARGET, 1);
    controllers[0]?.events.onGap(0.08, 0);
    // The seek of a reload landed just after the first frame.
    element.currentTime = 0.09;
    setReady(true);
    expect(store.seekOverGap).not.toHaveBeenCalled();

    element.currentTime = 29.7;
    controllers[0]?.events.onGap(29.749, 33.98);
    expect(store.seekOverGap).not.toHaveBeenCalled();
  });

  it("drops a gap seek that waits when the element leaves", () => {
    const { owner, controllers, store, setReady } = setup();
    setReady(false);
    const element = fakeElement();
    owner.attach(element, TARGET, 1);
    controllers[0]?.events.onGap(0.08, 0);
    owner.detach(element);
    setReady(true);
    expect(store.seekOverGap).not.toHaveBeenCalled();
  });

  it("stops everything when the element leaves, and ignores the reports of a stopped one", () => {
    const { owner, controllers, cues, installed, store } = setup();
    const element = fakeElement();
    owner.attach(element, TARGET, 1);
    owner.detach(fakeElement());
    expect(controllers[0]?.destroy).not.toHaveBeenCalled();

    owner.detach(element);
    expect(controllers[0]?.destroy).toHaveBeenCalledTimes(1);
    expect(cues[0]?.destroy).toHaveBeenCalledTimes(1);
    expect(installed).toEqual([cues[0], null]);
    expect(owner.element()).toBeNull();
    controllers[0]?.events.onExpectedFirstFrame(0.08);
    expect(store.syncExpectedFirstFrame).not.toHaveBeenCalled();
  });

  it("stops the previous element when another one attaches", () => {
    const { owner, controllers } = setup();
    owner.attach(fakeElement(), TARGET, 1);
    owner.attach(fakeElement(), TARGET, 1);
    expect(controllers[0]?.destroy).toHaveBeenCalledTimes(1);
    expect(controllers).toHaveLength(2);
  });

  it("reports the stream that the windows of the held element map (ADR 070)", () => {
    const { owner, controllers } = setup();
    expect(owner.held()).toBeNull();
    const first = fakeElement();
    owner.attach(first, TARGET, 1);
    expect(owner.held()).toEqual({ sourceRevisionKey: "live", audioStreamIndex: 1 });

    // A new stream comes with a new element, which gets its own controller.
    const matroska: MseSource = {
      ...SOURCE,
      container: "matroska",
      audioStreamIndex: 3,
    };
    const second = fakeElement();
    owner.attach(second, { ...TARGET, source: matroska }, 1);
    expect(controllers[0]?.destroy).toHaveBeenCalledTimes(1);
    expect(controllers[1]?.source.audioStreamIndex).toBe(3);
    expect(owner.held()).toEqual({ sourceRevisionKey: "live", audioStreamIndex: 3 });

    // One element keeps one controller: the stream changes only with the element.
    owner.attach(second, TARGET, 1);
    expect(controllers).toHaveLength(2);
    expect(owner.held()).toEqual({ sourceRevisionKey: "live", audioStreamIndex: 3 });
    owner.detach(second);
    expect(owner.held()).toBeNull();
  });

  it("asks for the PCM at each seek target on MPEG-TS and Matroska only", () => {
    const { owner, cues } = setup();
    const ts = fakeElement();
    owner.attach(ts, { ...TARGET, source: { ...SOURCE, container: "mpegTs" } }, 1);
    ts.currentTime = 42;
    ts.fire("seeking");
    expect(cues[0]?.ensure).toHaveBeenCalledWith(42);
    owner.detach(ts);
    ts.fire("seeking");
    expect(cues[0]?.ensure).toHaveBeenCalledTimes(1);

    const flv = fakeElement();
    owner.attach(flv, TARGET, 1);
    flv.fire("seeking");
    expect(cues[1]?.ensure).not.toHaveBeenCalled();
  });

  it("starts the AudioContext of the cue at each gesture while the cue is installed", () => {
    const { owner, cues, gesture, gestureCount } = setup();
    const element = fakeElement();
    owner.attach(element, TARGET, 1);
    gesture();
    expect(cues[0]?.prime).toHaveBeenCalledTimes(1);
    owner.detach(element);
    expect(gestureCount()).toBe(0);

    owner.attach(fakeElement(), { ...TARGET, hasAudio: false }, 1);
    expect(gestureCount()).toBe(0);
  });

  it("passes the gain of the mute toggle and the volume to the cue", () => {
    const { owner, cues } = setup();
    owner.attach(fakeElement(), TARGET, 0);
    expect(cues[0]?.setGain).toHaveBeenCalledWith(0);
    owner.setGain(0.4);
    expect(cues[0]?.setGain).toHaveBeenLastCalledWith(0.4);
  });
});

describe("the seek over a gap, with the playback store", () => {
  const FLV: PlaybackSource = {
    path: SOURCE.path,
    size: SOURCE.size,
    mtime: SOURCE.mtime,
    videoTimeBase: { n: 1, d: 1000 },
    videoStartPts: "1234567" as Pts,
    avgFrameRate: { n: 25, d: 1 },
    rFrameRate: { n: 25, d: 1 },
    approximateDurationSeconds: 240,
    mediaSource: true,
    anchorMediaTime: 0,
  };
  const key = getSourceRevisionKey(FLV);

  /** An element for the owner and for the store. */
  function element() {
    return Object.assign(fakeElement(), {
      readyState: 0,
      seeking: false,
      paused: true,
      ended: false,
      duration: 240,
      play: vi.fn(() => Promise.resolve()),
      pause: vi.fn(),
    });
  }

  function setupWithStore() {
    const store = createPlaybackStore();
    const controllers: MseControllerEvents[] = [];
    const owner = createMediaSourceOwner({
      createController: (_element, _source, events) => {
        controllers.push(events);
        return { destroy: vi.fn(), frameStarts: () => [], lastFrameStart: () => null };
      },
      createCue: () => fakeCue(),
      setScrubCue: vi.fn(),
      listenForGestures: () => () => undefined,
      store: createMediaSourceStoreActions(store),
      pane: { onNonMonotonic: vi.fn(), onAudioOmitted: vi.fn(), onFailure: vi.fn() },
      repairsLateSeeks: true,
      holdsSeeksAfterSeeked: false,
      warn: vi.fn(),
    });
    const target = { ...TARGET, sourceRevisionKey: key };
    return { store, owner, controllers, target };
  }

  it("runs after the metadata when the gap shows before it", async () => {
    const { store, owner, controllers, target } = setupWithStore();
    const video = element();
    store.getState().attach(FLV, video);
    owner.attach(video, target, 1);
    controllers[0]?.onGap(0.08, 0);
    expect(video.currentTime).toBe(0);

    video.readyState = 1;
    store.getState().syncReady(key, video);
    await Promise.resolve();
    expect(video.currentTime).toBeCloseTo(0.08, 6);
  });

  it("seeks over a gap in the middle, and keeps the playback and the segment stop", async () => {
    const { store, owner, controllers, target } = setupWithStore();
    const video = element();
    store.getState().attach(FLV, video);
    owner.attach(video, target, 1);
    video.readyState = 1;
    store.getState().syncReady(key, video);
    store.getState().syncPresentedFrame(key, 0, 1, video);
    // A segment from 18 s to 30 s plays across a stretch from 20 s to 24 s that the windows skip.
    store.getState().playSegment("1252567" as Pts, "1264567" as Pts);
    video.paused = false;
    store.getState().syncSeeked(key, video);
    video.currentTime = 19.9;
    const pause = vi.spyOn(video, "pause");
    pause.mockClear();

    controllers[0]?.onGap(24, 19.9);
    await Promise.resolve();
    expect(video.currentTime).toBeCloseTo(24, 6);
    expect(pause).not.toHaveBeenCalled();
    expect(store.getState().isPlaying).toBe(true);
    expect(store.getState().playbackStop?.phase).toBe("playing");
  });

  it("leaves the seek of a reload after a stall to its target", async () => {
    const { store, owner, controllers, target } = setupWithStore();
    const stalled = element();
    store.getState().attach(FLV, stalled);
    stalled.readyState = 1;
    store.getState().syncReady(key, stalled);
    store.getState().syncPresentedFrame(key, 0, 1, stalled);
    store.getState().play();
    stalled.currentTime = 10;
    store.getState().syncBrowserTime(key, stalled);
    expect(store.getState().syncDecodeStall(key, stalled)).toBe(true);
    // The user seeks to 5 s, which reloads the preview.
    store.getState().seekToPts("1239567" as Pts);
    store.getState().detach(key, stalled);

    // The new controller loads the start of the file and reports its gap before the metadata
    // of the new element. The metadata then runs the seek of the reload at once.
    const next = element();
    store.getState().attach(FLV, next);
    owner.attach(next, target, 1);
    controllers[0]?.onGap(0.08, 0);
    next.readyState = 1;
    store.getState().syncReady(key, next);
    expect(next.currentTime).toBe(aimed(5));
    await Promise.resolve();
    expect(next.currentTime).toBe(aimed(5));
  });
});
