import { describe, expect, it } from "vitest";
import type { ListedAudioStream } from "@/features/media/types";
import {
  applyEffectiveAudioTrack,
  followEffectiveAudioTrack,
  nativeAudioTrackRuleApplies,
  type NativeAudioTrack,
  type NativeAudioTrackList,
  type NativeAudioTrackResult,
} from "./nativeAudioTrack";

/** The audio streams of a probe: absolute indexes 1, 3 and 4, in the order of the file. */
const STREAMS = [{ index: 1 }, { index: 3 }, { index: 4 }];

/**
 * A track whose `enabled` counts the writes, or ignores them when `refuses` holds. A write that
 * changes the value fires `change` on the list that holds the track, as WebKit does.
 */
type FakeTrack = NativeAudioTrack & { writes: number; onChange: (() => void) | null };

function fakeTrack(enabled: boolean, refuses = false): FakeTrack {
  let value = enabled;
  return {
    writes: 0,
    onChange: null,
    get enabled() {
      return value;
    },
    set enabled(next: boolean) {
      this.writes += 1;
      if (!refuses && next !== value) {
        value = next;
        this.onChange?.();
      }
    },
  };
}

type FakeList = NativeAudioTrackList & {
  [index: number]: NativeAudioTrack | undefined;
  /** Adds a track and fires `addtrack`. */
  add: (track: FakeTrack) => void;
  /** Fires the event `type` to the listeners of that type only. */
  fire: (type: "addtrack" | "change") => void;
  listen: (type: "addtrack" | "change", listener: () => void) => void;
  listenerCount: (type: "addtrack" | "change") => number;
};

/** An `AudioTrackList` with the tracks `tracks`, with one set of listeners for each event. */
function fakeList(tracks: FakeTrack[]): FakeList {
  const listeners = new Map<string, Set<() => void>>();
  const listenersOf = (type: string) => {
    const set = listeners.get(type) ?? new Set<() => void>();
    listeners.set(type, set);
    return set;
  };
  const hold = (track: FakeTrack, position: number) => {
    list[position] = track;
    track.onChange = () => list.fire("change");
  };
  // The list is indexed like the DOM list: each track is also a numbered property.
  const list: FakeList = {
    get length() {
      return tracks.length;
    },
    addEventListener: (type: string, listener: () => void) => {
      listenersOf(type).add(listener);
    },
    removeEventListener: (type: string, listener: () => void) => {
      listenersOf(type).delete(listener);
    },
    add: (track) => {
      hold(track, tracks.length);
      tracks.push(track);
      list.fire("addtrack");
    },
    fire: (type) => {
      for (const listener of [...listenersOf(type)]) {
        listener();
      }
    },
    listen: (type, listener) => {
      listenersOf(type).add(listener);
    },
    listenerCount: (type) => listenersOf(type).size,
  };
  tracks.forEach(hold);
  return list;
}

const enabledOf = (list: NativeAudioTrackList) =>
  Array.from({ length: list.length }, (_, position) => list[position]?.enabled);

const writesOf = (tracks: readonly FakeTrack[]) => tracks.map((track) => track.writes);

/** A follower whose element is current while `current.value` holds, and that keeps each result. */
function fakeFollower(current = { value: true }) {
  const results: NativeAudioTrackResult[] = [];
  return {
    results,
    current,
    follower: {
      isCurrent: () => current.value,
      onResult: (result: NativeAudioTrackResult) => {
        results.push(result);
      },
    },
  };
}

function listed(index: number): ListedAudioStream {
  return {
    index,
    codec: "aac",
    sampleRate: 48000,
    channels: 2,
    default: false,
    language: null,
    title: null,
  };
}

describe("the rule of the native audio track (ADR 070)", () => {
  const MP4 = {
    audioStreams: STREAMS.map((stream) => listed(stream.index)),
    formatNames: ["mov", "mp4", "m4a"],
  };

  it("runs only on macOS, for a native path, and a source with two or more streams", () => {
    expect(
      nativeAudioTrackRuleApplies({
        platform: "macos",
        pathKind: "native",
        probe: MP4,
      }),
    ).toBe(true);
    // WebView2 was not measured, so Windows keeps the track that the web view chooses.
    expect(
      nativeAudioTrackRuleApplies({
        platform: "windows",
        pathKind: "native",
        probe: MP4,
      }),
    ).toBe(false);
    expect(
      nativeAudioTrackRuleApplies({
        platform: "other",
        pathKind: "native",
        probe: MP4,
      }),
    ).toBe(false);
    // The windows of a MediaSource already map the effective stream.
    expect(
      nativeAudioTrackRuleApplies({
        platform: "macos",
        pathKind: "mediaSource",
        probe: MP4,
      }),
    ).toBe(false);
    expect(
      nativeAudioTrackRuleApplies({
        platform: "macos",
        pathKind: "native",
        probe: { audioStreams: [listed(1)], formatNames: MP4.formatNames },
      }),
    ).toBe(false);
    expect(
      nativeAudioTrackRuleApplies({
        platform: "macos",
        pathKind: "native",
        probe: { formatNames: MP4.formatNames },
      }),
    ).toBe(false);
    expect(
      nativeAudioTrackRuleApplies({
        platform: "macos",
        pathKind: "native",
        probe: { audioStreams: MP4.audioStreams, formatNames: ["flv"] },
      }),
    ).toBe(false);
  });

  it("turns on only the track at the position of the effective stream", () => {
    const list = fakeList([fakeTrack(true), fakeTrack(false), fakeTrack(false)]);
    expect(applyEffectiveAudioTrack(list, STREAMS, 3)).toBe("follows");
    expect(enabledOf(list)).toEqual([false, true, false]);
    expect(applyEffectiveAudioTrack(list, STREAMS, 4)).toBe("follows");
    expect(enabledOf(list)).toEqual([false, false, true]);
  });

  it("writes no track whose value is already right", () => {
    const tracks = [fakeTrack(true), fakeTrack(false), fakeTrack(false)];
    expect(applyEffectiveAudioTrack(fakeList(tracks), STREAMS, 1)).toBe("follows");
    expect(writesOf(tracks)).toEqual([0, 0, 0]);
  });

  it("changes nothing when the counts differ", () => {
    // A file whose tracks are each in their own group lists one track.
    const tracks = [fakeTrack(true), fakeTrack(false)];
    expect(applyEffectiveAudioTrack(fakeList(tracks), STREAMS, 3)).toBe(
      "doesNotFollow",
    );
    expect(tracks.map((track) => [track.enabled, track.writes])).toEqual([
      [true, 0],
      [false, 0],
    ]);
  });

  it("does not follow without the list", () => {
    expect(applyEffectiveAudioTrack(undefined, STREAMS, 3)).toBe("doesNotFollow");
    expect(applyEffectiveAudioTrack(null, STREAMS, 3)).toBe("doesNotFollow");
  });

  it("changes nothing when the effective stream is not in the list", () => {
    const tracks = [fakeTrack(true), fakeTrack(false), fakeTrack(false)];
    expect(applyEffectiveAudioTrack(fakeList(tracks), STREAMS, 2)).toBe(
      "doesNotFollow",
    );
    expect(applyEffectiveAudioTrack(fakeList(tracks), STREAMS, null)).toBe(
      "doesNotFollow",
    );
    expect(writesOf(tracks)).toEqual([0, 0, 0]);
  });

  it("keeps the track that played when the web view refuses the chosen track", () => {
    // Only the chosen track refuses: the other tracks must not go off, or the preview is silent.
    const tracks = [fakeTrack(true), fakeTrack(false, true), fakeTrack(false)];
    const list = fakeList(tracks);
    expect(applyEffectiveAudioTrack(list, STREAMS, 3)).toBe("doesNotFollow");
    expect(enabledOf(list)).toEqual([true, false, false]);
    expect(writesOf(tracks)).toEqual([0, 1, 0]);
  });

  it("does not follow when the web view refuses to turn another track off", () => {
    const list = fakeList([fakeTrack(true, true), fakeTrack(false), fakeTrack(false)]);
    expect(applyEffectiveAudioTrack(list, STREAMS, 3)).toBe("doesNotFollow");
    expect(enabledOf(list)).toEqual([true, true, false]);
  });
});

describe("the listener of the native audio track (ADR 070)", () => {
  it("applies the rule at the setup and again when a track arrives", () => {
    const list = fakeList([]);
    const { results, follower } = fakeFollower();
    const cleanup = followEffectiveAudioTrack(
      { audioTracks: list },
      STREAMS,
      3,
      follower,
    );
    // The list can still be incomplete at the setup.
    expect(results).toEqual(["doesNotFollow"]);
    list.add(fakeTrack(true));
    list.add(fakeTrack(false));
    expect(results).toEqual(["doesNotFollow", "doesNotFollow", "doesNotFollow"]);
    expect(enabledOf(list)).toEqual([true, false]);
    list.add(fakeTrack(false));
    expect(results[results.length - 1]).toBe("follows");
    expect(enabledOf(list)).toEqual([false, true, false]);
    cleanup();
  });

  it("applies the rule at the setup when the tracks are already there", () => {
    const list = fakeList([fakeTrack(true), fakeTrack(false), fakeTrack(false)]);
    const { results, follower } = fakeFollower();
    const cleanup = followEffectiveAudioTrack(
      { audioTracks: list },
      STREAMS,
      4,
      follower,
    );
    expect(results).toEqual(["follows"]);
    expect(enabledOf(list)).toEqual([false, false, true]);
    cleanup();
  });

  it("does not listen to change, which its own writes fire", () => {
    const tracks = [fakeTrack(true), fakeTrack(false), fakeTrack(false)];
    const list = fakeList(tracks);
    let changes = 0;
    list.listen("change", () => {
      changes += 1;
    });
    const { results, follower } = fakeFollower();
    const cleanup = followEffectiveAudioTrack(
      { audioTracks: list },
      STREAMS,
      3,
      follower,
    );
    // The rule turned track 2 on and track 1 off, and each write fired `change`.
    expect(changes).toBe(2);
    expect(list.listenerCount("change")).toBe(1);
    const before = writesOf(tracks);
    list.fire("change");
    expect(writesOf(tracks)).toEqual(before);
    expect(results).toEqual(["follows"]);
    cleanup();
  });

  it("removes its listener on cleanup", () => {
    const list = fakeList([fakeTrack(true), fakeTrack(false)]);
    const { results, follower } = fakeFollower();
    const cleanup = followEffectiveAudioTrack(
      { audioTracks: list },
      STREAMS,
      3,
      follower,
    );
    expect(list.listenerCount("addtrack")).toBe(1);
    cleanup();
    expect(list.listenerCount("addtrack")).toBe(0);
    list.add(fakeTrack(false));
    expect(results).toEqual(["doesNotFollow"]);
    expect(enabledOf(list)).toEqual([true, false, false]);
  });

  it("reports that an element without the list does not follow", () => {
    const { results, follower } = fakeFollower();
    const cleanup = followEffectiveAudioTrack({}, STREAMS, 3, follower);
    expect(results).toEqual(["doesNotFollow"]);
    cleanup();
  });

  it("neither writes nor reports for an element that is not current", () => {
    // A stalled, retired or replaced element, or one whose source or stream changed.
    const tracks = [fakeTrack(true), fakeTrack(false), fakeTrack(false)];
    const list = fakeList(tracks);
    const { results, follower } = fakeFollower({ value: false });
    const cleanup = followEffectiveAudioTrack(
      { audioTracks: list },
      STREAMS,
      3,
      follower,
    );
    list.fire("addtrack");
    expect(results).toEqual([]);
    expect(writesOf(tracks)).toEqual([0, 0, 0]);
    cleanup();
  });

  it("lets only the replacement report after an element was replaced", () => {
    // The pane replaces the element (a new `elementKey`): the old element stops being current,
    // its cleanup runs, and the effect follows the new element.
    const oldTracks = [fakeTrack(true), fakeTrack(false)];
    const oldList = fakeList(oldTracks);
    const old = fakeFollower();
    const cleanupOld = followEffectiveAudioTrack(
      { audioTracks: oldList },
      STREAMS,
      3,
      old.follower,
    );
    expect(old.results).toEqual(["doesNotFollow"]);
    old.current.value = false;
    // A late `addtrack` before the cleanup ran acts on nothing.
    oldList.add(fakeTrack(false));
    expect(old.results).toEqual(["doesNotFollow"]);
    expect(writesOf(oldTracks)).toEqual([0, 0, 0]);
    cleanupOld();
    // A late `addtrack` after the cleanup acts on nothing either, even if the check would pass.
    old.current.value = true;
    oldList.fire("addtrack");
    expect(old.results).toEqual(["doesNotFollow"]);
    expect(writesOf(oldTracks)).toEqual([0, 0, 0]);

    const newList = fakeList([fakeTrack(true), fakeTrack(false), fakeTrack(false)]);
    const replacement = fakeFollower();
    const cleanupNew = followEffectiveAudioTrack(
      { audioTracks: newList },
      STREAMS,
      3,
      replacement.follower,
    );
    expect(replacement.results).toEqual(["follows"]);
    cleanupNew();
  });
});
