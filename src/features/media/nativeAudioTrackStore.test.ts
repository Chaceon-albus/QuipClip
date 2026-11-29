import { afterEach, describe, expect, it } from "vitest";
import {
  createNativeAudioTrackStore,
  nativeAudioTrackStore,
} from "./nativeAudioTrackStore";
import { mediaStore } from "./store";
import type { ImportMediaResult } from "./types";

describe("the records of the native audio track (ADR 070)", () => {
  afterEach(() => {
    mediaStore.getState().reset();
  });

  it("keeps one record for each source id, with the stream it checked", () => {
    const store = createNativeAudioTrackStore();
    expect(store.getState().records).toEqual({});
    store.getState().record("a", 1, false);
    store.getState().record("b", 2, true);
    store.getState().record("a", 3, true);
    expect(store.getState().records).toEqual({
      a: { streamIndex: 3, follows: true },
      b: { streamIndex: 2, follows: true },
    });
  });

  it("changes no state for the same record again", () => {
    const store = createNativeAudioTrackStore();
    store.getState().record("a", 1, true);
    const before = store.getState().records;
    store.getState().record("a", 1, true);
    expect(store.getState().records).toBe(before);
    // Another stream with the same result is a new record.
    store.getState().record("a", 2, true);
    expect(store.getState().records).not.toBe(before);
  });

  it("forgets the record of one source", () => {
    const store = createNativeAudioTrackStore();
    store.getState().record("a", 3, true);
    store.getState().record("b", 1, false);
    store.getState().forget("a");
    expect(store.getState().records).toEqual({ b: { streamIndex: 1, follows: false } });
    // A source with no record changes no state.
    const before = store.getState().records;
    store.getState().forget("a");
    expect(store.getState().records).toBe(before);
  });

  it("drops a record when its source leaves the media store", () => {
    const media = { path: "/a.mp4" } as ImportMediaResult;
    mediaStore.setState({ sources: { a: media, b: media } });
    nativeAudioTrackStore.getState().record("a", 1, true);
    nativeAudioTrackStore.getState().record("b", 1, false);
    mediaStore.setState({ sources: { b: media } });
    expect(nativeAudioTrackStore.getState().records).toEqual({
      b: { streamIndex: 1, follows: false },
    });
    // A clear of the timeline empties the media store, and every record goes.
    mediaStore.getState().reset();
    expect(nativeAudioTrackStore.getState().records).toEqual({});
  });
});
