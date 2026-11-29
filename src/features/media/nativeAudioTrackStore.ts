/**
 * What the preview found about the native element of a source (ADR 070, "The native preview"),
 * by source id.
 *
 * On macOS the preview turns on the track of the effective stream in the `audioTracks` list of a
 * native element, reads the tracks back, and records here the stream that it checked and whether
 * the element then plays that stream. The submenu of the source hides its note only when the
 * record says that the element plays the stream that is effective now. A count of tracks that
 * differs from the count of streams, or a refused change, records `follows: false`. No entry
 * means that the preview has not checked the source, that the element it checked stalled, failed
 * or was retired by a recalibration (`forget`), or that the rule does not run for it, as on
 * Windows. A source id names one revision of a file (ADR 007), and the tracks of a file do not
 * change, so the record holds for the session. A source that leaves the media store loses its
 * record.
 */

import { useStore } from "zustand";
import { createStore, type StoreApi } from "zustand/vanilla";
import { mediaStore } from "./store";

/** The result of the rule for one source. */
export interface NativeAudioTrackRecord {
  /** The absolute index of the effective stream that the preview checked. */
  readonly streamIndex: number;
  /** True when the read-back showed exactly the track of that stream on. */
  readonly follows: boolean;
}

export interface NativeAudioTrackState {
  /** The record of each source that the rule ran for. */
  readonly records: Readonly<Record<string, NativeAudioTrackRecord>>;
}

export interface NativeAudioTrackActions {
  /**
   * Records whether the native element of `sourceId` plays the stream `streamIndex`, the
   * effective stream that the preview checked.
   */
  record: (sourceId: string, streamIndex: number, follows: boolean) => void;
  /** Drops the record of each source that is not in `sourceIds`. */
  retain: (sourceIds: Iterable<string>) => void;
  /**
   * Drops the record of `sourceId`, for an element that stalled, failed or was retired by a
   * recalibration: the note then shows until a live element applies the rule again.
   */
  forget: (sourceId: string) => void;
}

export type NativeAudioTrackStoreState = NativeAudioTrackState &
  NativeAudioTrackActions;

export type NativeAudioTrackStore = StoreApi<NativeAudioTrackStoreState>;

export function createNativeAudioTrackStore(): NativeAudioTrackStore {
  return createStore<NativeAudioTrackStoreState>()((set, get) => ({
    records: {},

    record: (sourceId, streamIndex, follows) => {
      const current = get().records[sourceId];
      // The same record again changes no state, so no reader renders again.
      if (current?.streamIndex === streamIndex && current.follows === follows) {
        return;
      }
      set((state) => ({
        records: { ...state.records, [sourceId]: { streamIndex, follows } },
      }));
    },

    forget: (sourceId) => {
      const { records } = get();
      if (!(sourceId in records)) {
        return;
      }
      const next = { ...records };
      delete next[sourceId];
      set({ records: next });
    },

    retain: (sourceIds) => {
      const kept = new Set(sourceIds);
      const { records } = get();
      const dropped = Object.keys(records).filter((id) => !kept.has(id));
      if (dropped.length === 0) {
        return;
      }
      const next = { ...records };
      for (const id of dropped) {
        delete next[id];
      }
      set({ records: next });
    },
  }));
}

/** The records of this page. */
export const nativeAudioTrackStore: NativeAudioTrackStore =
  createNativeAudioTrackStore();

// A source that leaves the media store leaves the session, so its record goes too, as its
// override does.
mediaStore.subscribe((state, previous) => {
  if (state.sources !== previous.sources) {
    nativeAudioTrackStore.getState().retain(Object.keys(state.sources));
  }
});

/**
 * React hook for the record of one source. A record changes only when the rule gives a new one for
 * that source, so a reader of one source does not render again for another source.
 */
export function useNativeAudioTrackRecord(
  sourceId: string,
): NativeAudioTrackRecord | undefined {
  return useStore(nativeAudioTrackStore, (state) => state.records[sourceId]);
}
