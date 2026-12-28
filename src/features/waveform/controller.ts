/**
 * Starts, cancels and hides the envelope of a source (ADR 056).
 *
 * `show` builds the request from the import result of the source and starts one job. The data of
 * the job goes into the data registry, and its state into the store. The end of the job follows
 * the table "The end of a job" of ADR 056:
 *
 * - `complete`: the envelope shows, with the flags of the end.
 * - `canceled`: the page drops the data, and the source is idle again.
 * - `failed`: the page drops the data and shows the error.
 *
 * Each job of a source has a token. A message of a job that is no longer the current job of its
 * source changes nothing, so a late end of an older job cannot end a newer one.
 *
 * The controller also keeps the choice of the user for the envelopes that start by themselves
 * (`isDeclined`, ADR 109), and the sources whose job it ended because no clip used them
 * (`isInterrupted`, ADR 056).
 */

import type { StoreApi } from "zustand/vanilla";
import { audioOverrideStore } from "@/features/media/audioOverrideStore";
import {
  effectiveAudioStreamOf,
  type AudioStreamOverride,
} from "@/features/media/audioStream";
import type { ImportMediaResult } from "@/features/media/types";
import { startWaveform, type WaveformHandlers, type WaveformJob } from "./client";
import { waveformData, type WaveformDataRegistry } from "./data";
import { waveformStore, selectWaveformSource, type WaveformStore } from "./store";
import {
  WAVEFORM_BUCKET_RATE,
  WaveformError,
  type WaveformEnd,
  type WaveformProgress,
  type WaveformRequest,
} from "./types";

/** The part of the media store that the controller reads. */
export interface WaveformMediaSources {
  readonly sources: Readonly<Record<string, ImportMediaResult>>;
}

export interface WaveformControllerDependencies {
  readonly start?: (
    request: WaveformRequest,
    handlers: WaveformHandlers,
  ) => WaveformJob;
  readonly mediaStore: Pick<StoreApi<WaveformMediaSources>, "getState">;
  readonly data?: WaveformDataRegistry;
  readonly store?: WaveformStore;
  /** Milliseconds since the Unix epoch, for the request numbers. */
  readonly now?: () => number;
  /**
   * The audio stream overrides of the session, by source id (ADR 070). Defaults to the override
   * store of the page.
   */
  readonly audioOverrides?: () => Readonly<Record<string, AudioStreamOverride>>;
}

export interface WaveformController {
  /** Starts the envelope of a source. Returns false when it starts nothing. */
  show: (sourceId: string) => boolean;
  /** The user cancels the job of a source. Its end message returns the source to idle. */
  cancel: (sourceId: string) => void;
  /** The user hides the envelope of a source that does not run, and the source is idle again. */
  hide: (sourceId: string) => void;
  dismissNotice: (sourceId: string) => void;
  /**
   * Drops the envelope of a source, and not by a choice of the user: its effective audio stream
   * changed (ADR 070), it left the media store, or it is an audio source whose job failed, and a project
   * opened or the user cleared the timeline (ADR 109). A failure goes too, so an audio source then starts
   * again by itself. A choice of the user stays (`isDeclined`).
   *
   * The envelope that the timeline shows for the source goes at once, and the page refuses each later
   * message of its job. The job ends as a cancel of the user ends it: it holds the slot until Rust
   * sends its end, and only then is the source idle and can an envelope start again. The entries of
   * the cache on disk stay under their keys.
   */
  discard: (sourceId: string) => void;
  /**
   * Ends the job of a source that no clip uses any more (ADR 056), as `discard` does. When the user had
   * not canceled the job, its envelope can then start again by itself (`isInterrupted`). It does
   * nothing for a source with no job, and for a job that `discard` or `interrupt` ended before.
   */
  interrupt: (sourceId: string) => void;
  /**
   * True after `interrupt` ended a job that the user had not canceled, until a new start for the source,
   * a cancel of the user, or a `discard`.
   */
  isInterrupted: (sourceId: string) => boolean;
  /**
   * True after a cancel or a hide of the user, until a new start for the source. The envelope of
   * such a source does not start by itself (ADR 109). It is also true after a job that Rust canceled
   * without a request of the page.
   */
  isDeclined: (sourceId: string) => boolean;
}

/**
 * The request of a source, or null when the source has no audio or no start PTS. It names the
 * effective audio stream of the source (ADR 070), which the cache key on disk includes. Rust maps
 * the audio of an FLV as `0:a:0` whatever the index.
 */
export function buildWaveformRequest(
  media: ImportMediaResult,
  override?: AudioStreamOverride,
): WaveformRequest | null {
  const { probe } = media;
  const audio = effectiveAudioStreamOf(probe, override);
  if (audio === null || probe.videoStartPts === null) {
    return null;
  }
  return {
    path: media.path,
    size: media.size,
    mtime: media.mtime,
    audioStreamIndex: audio.index,
    videoStartPts: probe.videoStartPts,
    videoTimeBase: probe.videoTimeBase,
    durationSeconds: probe.approximateDurationSeconds,
  };
}

/**
 * The part of a job that is done: the bytes read against the size when Rust sends them, as it
 * does for an FLV, whose envelope can jump or start again; else the buckets against the
 * duration when the probe has one; else null.
 */
export function waveformProgressFraction(
  progress: WaveformProgress,
  durationSeconds: number | null,
): number | null {
  let fraction: number | null = null;
  if (
    progress.bytesRead !== null &&
    progress.totalBytes !== null &&
    progress.totalBytes > 0
  ) {
    fraction = progress.bytesRead / progress.totalBytes;
  } else if (
    durationSeconds !== null &&
    Number.isFinite(durationSeconds) &&
    durationSeconds > 0
  ) {
    fraction = progress.highWater / (durationSeconds * WAVEFORM_BUCKET_RATE);
  }
  return fraction === null ? null : Math.min(1, Math.max(0, fraction));
}

interface CurrentJob {
  readonly token: number;
  job: WaveformJob | null;
  cancelRequested: boolean;
  /**
   * `discard` ran while the job ran, as after a change of the effective audio stream of the source
   * (ADR 070). So the page refuses the data, the progress and the result of the job. It stays the
   * current job until its end, because Rust holds the one slot until then.
   */
  stale: boolean;
}

export function createWaveformController(
  dependencies: WaveformControllerDependencies,
): WaveformController {
  const now = dependencies.now;
  const start =
    dependencies.start ??
    ((request: WaveformRequest, handlers: WaveformHandlers) =>
      startWaveform(request, handlers, { now }));
  const data = dependencies.data ?? waveformData;
  const store = dependencies.store ?? waveformStore;
  const audioOverrides =
    dependencies.audioOverrides ?? (() => audioOverrideStore.getState().overrides);
  const current = new Map<string, CurrentJob>();
  const declined = new Set<string>();
  const interrupted = new Set<string>();
  let nextToken = 0;

  const isCurrent = (sourceId: string, token: number): boolean =>
    current.get(sourceId)?.token === token;

  /** True when a message of the job `token` may change the envelope of the source. */
  const accepts = (sourceId: string, token: number): boolean => {
    const entry = current.get(sourceId);
    return entry?.token === token && !entry.stale;
  };

  const end = (sourceId: string, token: number, outcome: WaveformEnd): void => {
    const entry = current.get(sourceId);
    if (entry === undefined || entry.token !== token) {
      return;
    }
    current.delete(sourceId);
    // The end of a job that the page discarded frees the slot and shows nothing of the job.
    if (entry.stale) {
      data.drop(sourceId);
      store.getState().finish(sourceId, { phase: "idle" });
      return;
    }
    // A cache hit cannot be canceled in Rust, so a cancel of the user drops its data here.
    if (outcome.status === "complete" && !entry.cancelRequested) {
      store.getState().finish(sourceId, {
        phase: "ready",
        cached: outcome.cached,
        flags: outcome.flags,
      });
      return;
    }
    data.drop(sourceId);
    if (outcome.status !== "failed") {
      if (outcome.status === "canceled") {
        // Also for a cancel that Rust made by itself, as at the exit: a new job would end the same.
        declined.add(sourceId);
      }
      store.getState().finish(sourceId, { phase: "idle" });
    } else {
      store.getState().finish(sourceId, {
        phase: "failed",
        errorCode: outcome.code ?? "invalidResponse",
        errorDetail: outcome.detail,
      });
    }
  };

  const discard = (sourceId: string): void => {
    interrupted.delete(sourceId);
    const entry = current.get(sourceId);
    if (entry === undefined) {
      data.drop(sourceId);
      store.getState().reset(sourceId);
      return;
    }
    // Nobody needs the envelope of this job. It goes now, and the page refuses each later
    // message of the job. As for a cancel of the user, the job stays the running job until its end
    // message, because Rust holds the one slot until then. A job whose start reply has not come
    // gets the cancel when the reply names it (`startWaveform`), or at once in `show` when the
    // job object does not exist yet.
    entry.stale = true;
    data.drop(sourceId);
    if (!entry.cancelRequested) {
      entry.cancelRequested = true;
      entry.job?.cancel();
    }
  };

  return {
    show: (sourceId) => {
      const state = store.getState();
      if (
        state.runningSourceId !== null ||
        selectWaveformSource(state, sourceId).phase === "ready"
      ) {
        return false;
      }
      const media = dependencies.mediaStore.getState().sources[sourceId];
      const request =
        media === undefined
          ? null
          : buildWaveformRequest(media, audioOverrides()[sourceId]);
      if (request === null) {
        return false;
      }
      const token = ++nextToken;
      const entry: CurrentJob = {
        token,
        job: null,
        cancelRequested: false,
        stale: false,
      };
      current.set(sourceId, entry);
      declined.delete(sourceId);
      interrupted.delete(sourceId);
      data.reset(sourceId);
      state.begin(sourceId);

      const job = start(request, {
        onChunk: (chunk) => {
          if (accepts(sourceId, token)) {
            data.write(sourceId, chunk.startBucket, chunk.pairs);
          }
        },
        onProgress: (progress) => {
          if (accepts(sourceId, token)) {
            store
              .getState()
              .setProgress(
                sourceId,
                waveformProgressFraction(progress, request.durationSeconds),
              );
          }
        },
        onEnd: (outcome) => {
          end(sourceId, token, outcome);
        },
      });
      // The end can come before `start` returns, for a cache hit.
      if (!isCurrent(sourceId, token)) {
        job.close();
        job.started.catch(() => undefined);
        return true;
      }
      entry.job = job;
      if (entry.cancelRequested) {
        job.cancel();
      }
      job.started.then(
        (started) => {
          if (accepts(sourceId, token)) {
            store.getState().setCached(sourceId, started.cached);
          }
        },
        (error: unknown) => {
          job.close();
          if (!isCurrent(sourceId, token)) {
            return;
          }
          current.delete(sourceId);
          data.drop(sourceId);
          // A cancel of the user wins over the refusal that raced it.
          if (entry.cancelRequested) {
            store.getState().finish(sourceId, { phase: "idle" });
            return;
          }
          const failure =
            error instanceof WaveformError
              ? error
              : new WaveformError("commandExecutionFailed", String(error));
          store.getState().finish(sourceId, {
            phase: "failed",
            errorCode: failure.code,
            errorDetail: failure.detail,
          });
        },
      );
      return true;
    },

    cancel: (sourceId) => {
      const entry = current.get(sourceId);
      if (entry === undefined) {
        return;
      }
      // Also for the job of an old audio stream that still ends: the user wants none for the new
      // stream.
      declined.add(sourceId);
      interrupted.delete(sourceId);
      if (entry.cancelRequested) {
        return;
      }
      entry.cancelRequested = true;
      entry.job?.cancel();
    },

    hide: (sourceId) => {
      if (current.has(sourceId)) {
        return;
      }
      declined.add(sourceId);
      data.drop(sourceId);
      store.getState().reset(sourceId);
    },

    dismissNotice: (sourceId) => {
      store.getState().dismissNotice(sourceId);
    },

    isDeclined: (sourceId) => declined.has(sourceId),

    discard,

    interrupt: (sourceId) => {
      const entry = current.get(sourceId);
      if (entry === undefined || entry.stale) {
        return;
      }
      const isCanceledByUser = entry.cancelRequested;
      discard(sourceId);
      if (!isCanceledByUser) {
        interrupted.add(sourceId);
      }
    },

    isInterrupted: (sourceId) => interrupted.has(sourceId),
  };
}
