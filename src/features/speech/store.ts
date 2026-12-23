/**
 * The state of the speech engines in one window (ADR 085, "The engines").
 *
 * The store holds the last answer of `speech_engine_status`. `startSpeechEngineSync` reads it
 * when it starts, and again on each `speech:engines-changed`, which Rust sends to each window
 * when an install of the model ends with success and when a removal of the model ends. Those
 * reads ask for no new probe of the Apple worker: Rust gives the last result of the probe, and
 * only the first request of the process starts one. `refresh()` asks for a new probe, as the
 * Recognize Speech dialog does each time it opens, because macOS can install a locale at any
 * time.
 *
 * The store sends one read at a time. A read that is asked while another is in flight starts when
 * that one ends, and none is dropped. So each answer comes from a request that started after the
 * one before it ended, and it holds a state that is not older: an answer never replaces the
 * answer of a read that started later. Two reads in flight could end in the other order, as when
 * a read without refresh gives the old result of the probe and ends after a refresh. The wait
 * costs little: Rust gives a request that comes while a probe runs the result of that probe, so a
 * read behind a refresh would wait for the same probe in Rust.
 *
 * Each read gets a number when it is asked, 1 for the first and one more for each next read, and
 * the state that the store keeps carries the number of the read that gave it. Because the reads
 * end in the order in which they were asked, that number only rises. The Speech tab of the
 * Settings window compares it with the number of the first read asked after an operation on the
 * model ended, to know whether the page asked for the read that gave a state before or after that
 * operation ended (`features/speech/model/store.ts`). The number does not tell when Rust read the
 * disk: a read asked before the end can wait behind another read and reach Rust after the end.
 *
 * On a target that is not macOS and not Windows, Rust refuses with `unsupportedTarget`, and the
 * phase is `unsupported` (ADR 092). On Windows, Rust gives a state in which `appleSpeech` is not
 * available, and no read starts a probe.
 */

import { useEffect } from "react";
import { useStore } from "zustand";
import { createStore, type StoreApi } from "zustand/vanilla";
import {
  BACKEND_EVENTS,
  listenEvent,
  startEventListener,
  type EventSubscribe,
} from "@/lib/ipc";
import { speechEngineStatus } from "./client";
import type { SpeechEngineStatus, SpeechStatusError } from "./types";
import { normalizeSpeechStatusError } from "./validation";

/**
 * Where the store is: no read yet, the first read in flight, an answer, a target with no speech
 * recognition, or a last read that failed.
 */
export type SpeechEnginePhase = "idle" | "loading" | "ready" | "unsupported" | "error";

export interface SpeechEngineState {
  /**
   * The last answer. A read that fails keeps it, so a window can still show the state that it
   * knew. Null before the first answer, and on a target with no speech recognition.
   */
  readonly status: SpeechEngineStatus | null;
  readonly phase: SpeechEnginePhase;
  /** The rejection of the last read, when it failed. */
  readonly error: SpeechStatusError | null;
  /**
   * The number of the read that gave `status`, or of the read that found a target with no speech
   * recognition. 0 before the first such answer. A read that fails keeps it.
   */
  readonly statusRead: number;
  /** The number of the last read that was asked. 0 before the first read. */
  readonly requestedReads: number;
  /**
   * True while a read with refresh waits or is in flight: the Apple worker can be in a probe.
   */
  readonly refreshing: boolean;
}

export interface SpeechEngineActions {
  /**
   * Reads the state with no new probe, after the reads asked before it end. Resolves with the
   * answer of this read, or null when it failed.
   */
  readonly load: () => Promise<SpeechEngineStatus | null>;
  /**
   * Reads the state with a new probe of the Apple worker, which can take some seconds, after the
   * reads asked before it end. Resolves with the answer of this read, or null when it failed.
   */
  readonly refresh: () => Promise<SpeechEngineStatus | null>;
}

export type SpeechEngineStoreState = SpeechEngineState & SpeechEngineActions;

export type SpeechEngineStore = StoreApi<SpeechEngineStoreState>;

/** The dependencies of the store. A test passes fakes. */
export interface SpeechEngineStoreDependencies {
  /** Calls `speech_engine_status`. Defaults to `speechEngineStatus`. */
  readonly speechEngineStatus?: (refresh: boolean) => Promise<SpeechEngineStatus>;
}

/** Creates a store of the state of the speech engines. See the module comment. */
export function createSpeechEngineStore(
  dependencies: SpeechEngineStoreDependencies = {},
): SpeechEngineStore {
  const read =
    dependencies.speechEngineStatus ??
    ((refresh: boolean) => speechEngineStatus(refresh));
  // The reads with refresh that wait or are in flight.
  let refreshes = 0;
  // The number of the last read that was asked (module comment).
  let requested = 0;
  // Settles when the last read that was asked ends. It never rejects.
  let queue: Promise<unknown> = Promise.resolve();

  return createStore<SpeechEngineStoreState>()((set) => {
    const send = async (
      refresh: boolean,
      readNumber: number,
    ): Promise<SpeechEngineStatus | null> => {
      let answer: SpeechEngineStatus | null = null;
      let failure: SpeechStatusError | null = null;
      try {
        answer = await read(refresh);
      } catch (error) {
        failure = normalizeSpeechStatusError(error);
      }
      if (refresh) {
        refreshes--;
      }
      if (answer !== null) {
        set({
          status: answer,
          statusRead: readNumber,
          phase: "ready",
          error: null,
          refreshing: refreshes > 0,
        });
      } else if (failure?.code === "unsupportedTarget") {
        set({
          status: null,
          statusRead: readNumber,
          phase: "unsupported",
          error: failure,
          refreshing: refreshes > 0,
        });
      } else {
        set({ phase: "error", error: failure, refreshing: refreshes > 0 });
      }
      return answer;
    };

    const request = (refresh: boolean): Promise<SpeechEngineStatus | null> => {
      if (refresh) {
        refreshes++;
      }
      const readNumber = ++requested;
      // Take the place in the queue before the listeners hear of the read. A read that a
      // listener asks for then comes after this one, and a listener that throws does not stop
      // this read, so `send` still counts the refresh as ended.
      const result = queue.then(() => send(refresh, readNumber));
      // `send` catches the error of the read. A listener of the store that throws must still
      // not stop the reads after it.
      queue = result.catch(() => undefined);
      set((state) => ({
        phase: state.phase === "idle" ? "loading" : state.phase,
        refreshing: refreshes > 0,
        requestedReads: readNumber,
      }));
      return result;
    };

    return {
      status: null,
      phase: "idle",
      error: null,
      refreshing: false,
      statusRead: 0,
      requestedReads: 0,
      load: () => request(false),
      refresh: () => request(true),
    };
  });
}

/** The store of this window. */
export const speechEngineStore: SpeechEngineStore = createSpeechEngineStore();

const defaultSelector = (state: SpeechEngineStoreState): SpeechEngineStoreState =>
  state;

/** React hook for the store of this window. */
export function useSpeechEngineStore(): SpeechEngineStoreState;
export function useSpeechEngineStore<T>(
  selector: (state: SpeechEngineStoreState) => T,
): T;
export function useSpeechEngineStore<T>(
  selector?: (state: SpeechEngineStoreState) => T,
): T | SpeechEngineStoreState {
  return useStore(
    speechEngineStore,
    (selector ?? defaultSelector) as (state: SpeechEngineStoreState) => T,
  );
}

/** What `startSpeechEngineSync` reads and calls. A test passes fakes. */
export interface SpeechEngineSyncOptions {
  /** Defaults to the store of this window. */
  readonly store?: SpeechEngineStore;
  /** Subscribes to `speech:engines-changed`. Defaults to the Tauri event. */
  readonly subscribe?: EventSubscribe;
}

/**
 * Reads the state of the engines once the subscription to `speech:engines-changed` is in place
 * (or could not be put in place), and again on each such event, whatever its payload. Returns the
 * function that stops it.
 */
export function startSpeechEngineSync(
  options: SpeechEngineSyncOptions = {},
): () => void {
  const store = options.store ?? speechEngineStore;
  const subscribe =
    options.subscribe ??
    ((handler) => listenEvent<unknown>(BACKEND_EVENTS.SPEECH_ENGINES_CHANGED, handler));
  const load = () => {
    void store.getState().load();
  };
  return startEventListener(subscribe, load, load);
}

/**
 * Mounts `startSpeechEngineSync` for the life of the component. Mount it once in each window
 * that shows the state of the engines.
 */
export function useSpeechEngineSync(): void {
  useEffect(() => startSpeechEngineSync(), []);
}
