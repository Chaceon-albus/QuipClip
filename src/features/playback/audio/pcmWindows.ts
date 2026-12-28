/**
 * The PCM of the player of an audio source (ADR 109). FFmpeg decodes it in windows at fixed places, one
 * at a time, in the video lane of ADR 046.
 *
 * Window `k` has the samples from `k * WINDOW_SAMPLES`, and `OVERLAP_SAMPLES` more behind its end. In a
 * window that completed, each sample that did not come is silence. A window that still runs can bring
 * it. The samples of a window that failed go, because they can stop anywhere. So do those of a window
 * that the page canceled before it had all that the page reads (`isFull`).
 *
 * The page plays a **run** of samples with no gap. Where a run goes over the join of two windows, the end
 * of the first window blends with the start of the second one. A run that starts behind a join needs no
 * blend, so it does not wait for the window in front of the join.
 */

import type { MseFailure } from "@/features/playback/mse/controller";
import { PCM_SAMPLE_RATE } from "@/features/playback/mse/pcmCue";
import {
  toPreviewWindowError,
  type WindowEnd,
  type WindowListener,
  type WindowSession,
} from "@/features/playback/mse/windowClient";

/** The samples of one window, as `WINDOW_SECONDS` in Rust. */
export const WINDOW_SAMPLES = 20 * PCM_SAMPLE_RATE;
/** The samples that a window has behind its end, as `OVERLAP_SAMPLES` in Rust. */
export const OVERLAP_SAMPLES = PCM_SAMPLE_RATE / 2;
/** The samples in which the PCM changes from one window to the next one: 5 ms. */
export const BLEND_SAMPLES = 240;
const CAPACITY = WINDOW_SAMPLES + OVERLAP_SAMPLES;
const BYTES_PER_SAMPLE = 4;

/** The samples of each channel. */
export type PcmChannels = readonly Float32Array<ArrayBuffer>[];

export interface PcmWindowsOptions {
  readonly channels: 1 | 2;
  /** Opens the window whose first sample is `sample`. */
  readonly open: (sample: number, listener: WindowListener) => WindowSession;
  /** Samples came, or a window completed. */
  readonly onChange: () => void;
  /** A window failed. No window opens after that. */
  readonly onFailure: (failure: MseFailure) => void;
}

export interface PcmWindows {
  /**
   * Opens the first window of the samples `[from, to)` that is not there, unless one of these windows in
   * front of it still brings samples. It drops each window that is not the one of `from` or a neighbor of
   * that one.
   */
  readonly load: (from: number, to: number) => void;
  /** The number of samples from `from` that are there, `limit` at most, for a run from `runStart`. */
  readonly available: (from: number, limit: number, runStart: number) => number;
  /** `count` samples from `from`, which `available` counted. */
  readonly read: (from: number, count: number, runStart: number) => PcmChannels;
  /** True when a sample of the source came. */
  readonly hasPcm: () => boolean;
  readonly destroy: () => void;
}

interface PcmWindow {
  readonly samples: PcmChannels;
  /** The samples that came. All of them, for a window that completed. */
  length: number;
  /** The first bytes of samples whose other bytes did not come yet. */
  rest: Uint8Array;
  /** Null for a window that brings nothing more. */
  session: WindowSession | null;
}

/** True for a window with all samples that the page reads: its own, and its part of the next blend. */
function isFull(window: PcmWindow): boolean {
  return window.length >= WINDOW_SAMPLES + BLEND_SAMPLES;
}

export function createPcmWindows(options: PcmWindowsOptions): PcmWindows {
  const { channels } = options;
  const windows = new Map<number, PcmWindow>();
  let hasPcm = false;
  /** True after a failure and after `destroy`. */
  let isOver = false;

  const drop = (index: number): void => {
    windows.get(index)?.session?.close();
    windows.delete(index);
  };

  const fail = (failure: MseFailure): void => {
    isOver = true;
    options.onFailure(failure);
  };

  const onChunk = (window: PcmWindow, bytes: Uint8Array): void => {
    // The page does not wait for the playback, so FFmpeg ends as soon as it can (ADR 109).
    window.session?.ack(bytes.byteLength);
    let data = bytes;
    if (window.rest.length > 0) {
      data = new Uint8Array(window.rest.length + bytes.length);
      data.set(window.rest);
      data.set(bytes, window.rest.length);
    }
    const count = Math.floor(data.length / (channels * BYTES_PER_SAMPLE));
    const taken = Math.min(count, CAPACITY - window.length);
    const view = new DataView(data.buffer, data.byteOffset, data.byteLength);
    window.samples.forEach((samples, channel) => {
      for (let index = 0; index < taken; index++) {
        const at = (index * channels + channel) * BYTES_PER_SAMPLE;
        samples[window.length + index] = view.getFloat32(at, true);
      }
    });
    window.length += taken;
    window.rest = data.slice(count * channels * BYTES_PER_SAMPLE);
    if (taken > 0) {
      hasPcm = true;
      options.onChange();
    }
  };

  const onEnd = (index: number, window: PcmWindow, end: WindowEnd): void => {
    if (end.status === "complete") {
      window.session = null;
      window.length = CAPACITY;
      options.onChange();
      return;
    }
    // The page did not cancel this window. So a canceled one failed too, as when FFmpeg does not exit.
    windows.delete(index);
    fail({ kind: "windowFailed", code: "ffmpegFailed", detail: end.detail });
  };

  const onRefused = (index: number, error: unknown): void => {
    const { code, detail } = toPreviewWindowError(error);
    windows.delete(index);
    fail(
      code === "ffmpegNotFound"
        ? { kind: "ffmpegMissing" }
        : { kind: "windowFailed", code, detail },
    );
  };

  const open = (index: number): void => {
    const window: PcmWindow = {
      samples: Array.from({ length: channels }, () => new Float32Array(CAPACITY)),
      length: 0,
      rest: new Uint8Array(0),
      session: null,
    };
    windows.set(index, window);
    // A window whose session `load` closed brings nothing more.
    const isKept = (): boolean =>
      windows.get(index) === window && window.session !== null;
    window.session = options.open(index * WINDOW_SAMPLES, {
      onChunk: (bytes) => {
        if (isKept()) {
          onChunk(window, bytes);
        }
      },
      onEnd: (end) => {
        if (isKept()) {
          onEnd(index, window, end);
        }
      },
    });
    window.session.opened.catch((error: unknown) => {
      if (isKept()) {
        onRefused(index, error);
      }
    });
  };

  /** The window in front of `index`, for a run that goes over their join. */
  const windowBefore = (index: number, runStart: number): PcmWindow | undefined =>
    runStart < index * WINDOW_SAMPLES ? windows.get(index - 1) : undefined;

  const available = (from: number, limit: number, runStart: number): number => {
    let count = 0;
    while (count < limit) {
      const at = from + count;
      const index = Math.floor(at / WINDOW_SAMPLES);
      const offset = at - index * WINDOW_SAMPLES;
      const length = Math.min(windows.get(index)?.length ?? 0, WINDOW_SAMPLES);
      const before = windowBefore(index, runStart);
      const waitsForBlend =
        offset < BLEND_SAMPLES && before !== undefined && !isFull(before);
      if (length <= offset || waitsForBlend) {
        break;
      }
      count += length - offset;
      if (length < WINDOW_SAMPLES) {
        break;
      }
    }
    return Math.min(count, limit);
  };

  return {
    load: (from, to) => {
      if (isOver || from >= to) {
        return;
      }
      const first = Math.floor(from / WINDOW_SAMPLES);
      for (const index of [...windows.keys()]) {
        if (Math.abs(index - first) > 1) {
          drop(index);
        }
      }
      for (let index = first; index * WINDOW_SAMPLES < to; index++) {
        const window = windows.get(index);
        if (window !== undefined) {
          if (window.session !== null && !isFull(window)) {
            return;
          }
          continue;
        }
        // One window runs at a time. The one that runs is not needed first. When it is full, only the
        // rest of its overlap is missing, so its samples stay for the blend.
        for (const [other, running] of [...windows]) {
          if (running.session === null) {
            continue;
          }
          if (isFull(running)) {
            running.session.close();
            running.session = null;
          } else {
            drop(other);
          }
        }
        open(index);
        return;
      }
    },
    available,
    read: (from, count, runStart) => {
      const read = Array.from({ length: channels }, () => new Float32Array(count));
      let done = 0;
      while (done < count) {
        const at = from + done;
        const index = Math.floor(at / WINDOW_SAMPLES);
        const offset = at - index * WINDOW_SAMPLES;
        const taken = Math.min(count - done, WINDOW_SAMPLES - offset);
        const window = windows.get(index);
        const before = windowBefore(index, runStart);
        read.forEach((samples, channel) => {
          const source = window?.samples[channel];
          if (source === undefined) {
            return;
          }
          samples.set(source.subarray(offset, offset + taken), done);
          // The two windows can have different samples behind a place where the timestamps and the samples
          // of the file disagree. The blend makes that change less sharp.
          const earlier = before?.samples[channel];
          if (earlier !== undefined) {
            for (
              let place = offset;
              place < Math.min(offset + taken, BLEND_SAMPLES);
              place++
            ) {
              const weight = (place + 0.5) / BLEND_SAMPLES;
              samples[done + place - offset] =
                source[place] * weight + earlier[WINDOW_SAMPLES + place] * (1 - weight);
            }
          }
        });
        done += taken;
      }
      return read;
    },
    hasPcm: () => hasPcm,
    destroy: () => {
      isOver = true;
      for (const index of [...windows.keys()]) {
        drop(index);
      }
    },
  };
}
