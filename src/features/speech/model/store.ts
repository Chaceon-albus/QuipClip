/**
 * The state of the speech model in the Settings window (ADR 085, "The model download"): the offer
 * of the download that the consent dialog shows, the one install that the window runs, and the
 * removal.
 *
 * The state goes into no file and no web view storage. A reload or a close of the Settings window
 * cancels the install in Rust, and the new page starts from `idle`.
 *
 * The store of the engines holds the latest answer of a read of the state of the engines. This
 * store holds the model state that an operation of this window confirmed, until a read that can
 * replace it succeeds (the confirmed model state, below).
 *
 * Rust sends `speech:engines-changed` when an install ends with success, and when a removal ends
 * with success or fails after it took the lock of the model. The sync of the engines then reads
 * the state again (`startSpeechEngineSync`). Rust sends the event before the page gets the end of
 * the operation, so the page can ask that read before the operation ends on the page, and
 * another copy of QuipClip can change the model before Rust reads it. After an install that ends
 * in another way, Rust sends no event, but the install can have changed the model directory, as
 * a move that fails after the first move does. A removal whose thread stops on an internal error
 * (`commandExecutionFailed`) sends no event either, and it can have deleted a part of the
 * directory. So after each end of an install and of a removal, the store asks the store of the
 * engines to read the state again. After an end for which Rust sends the event, the state is then
 * read twice. The store of the engines sends the reads one after the other.
 *
 * The store cannot cancel the offer command in Rust. A removal, and a Speech tab that hides,
 * supersede a read of the offer that is in flight: the store ignores its answer, so that answer
 * opens no consent dialog, also during a removal. The store asks no offer while a removal runs.
 *
 * The tab tells the store whether it shows (`setTabVisible`). While it is hidden, the store starts
 * no install, no removal and no read of the offer, so a confirmation that the user answers after
 * the tab hid starts nothing.
 *
 * The confirmed model state. An install that ended with success, and a start that Rust refused
 * with `alreadyInstalled`, show that the model is available. A removal that ended with success
 * shows that it is missing. The store keeps that state apart from the result that the tab shows,
 * with the number of the first read of the state of the engines that the page asks after the
 * operation ended (`statusRead` in `features/speech/store.ts`). The store takes that number, and
 * then asks that read itself. A read that the page asked before can give a state that is older
 * than the operation, so the tab shows the confirmed state until a read with that number or a
 * larger one gives a state (`acceptStatusRead`). A read that fails changes nothing. The next
 * operation clears the result of the last one, and keeps the confirmed state.
 */

import { useStore } from "zustand";
import { createStore, type StoreApi } from "zustand/vanilla";
import { speechEngineStore } from "../store";
import {
  removeSpeechModel,
  speechModelOffer,
  startSpeechModelInstall,
  type SpeechModelInstallHandlers,
  type SpeechModelInstallJob,
} from "./client";
import { toSpeechModelInstallError, toSpeechModelRemoveError } from "./protocol";
import type {
  SpeechModelInstallEnd,
  SpeechModelInstallErrorCode,
  SpeechModelInstallPhase,
  SpeechModelOffer,
  SpeechModelRemoveErrorCode,
} from "./types";

/** A model state that an operation of this window confirmed (module comment). */
export interface SpeechModelConfirmed {
  readonly model: "available" | "missing";
  /** The number of the first read of the state of the engines asked after the operation ended. */
  readonly read: number;
}

/** The offer, as the tab knows it. */
export type SpeechModelOfferState =
  /** No current offer and no pending request. */
  | { readonly status: "idle" }
  /** Asked, and Rust has not answered yet. */
  | { readonly status: "loading" }
  | { readonly status: "ready"; readonly offer: SpeechModelOffer }
  | {
      readonly status: "failed";
      readonly code: SpeechModelInstallErrorCode;
      readonly detail: string | null;
    };

/** The install, as the tab shows it. */
export type SpeechModelInstallState =
  | { readonly status: "idle" }
  | {
      readonly status: "running";
      /** Null until the first progress message, while Rust prepares the install. */
      readonly phase: SpeechModelInstallPhase | null;
      readonly received: number | null;
      readonly total: number | null;
      /** True after the user asked for the cancel, until the end comes. */
      readonly cancelRequested: boolean;
    }
  | { readonly status: "installed" }
  | { readonly status: "canceled" }
  | {
      readonly status: "failed";
      readonly code: SpeechModelInstallErrorCode;
      readonly detail: string | null;
    };

/** The removal, as the tab shows it. */
export type SpeechModelRemovalState =
  | { readonly status: "idle" }
  | { readonly status: "running" }
  | { readonly status: "removed" }
  | {
      readonly status: "failed";
      readonly code: SpeechModelRemoveErrorCode;
      readonly detail: string | null;
    };

export interface SpeechModelStoreState {
  readonly offer: SpeechModelOfferState;
  readonly install: SpeechModelInstallState;
  readonly removal: SpeechModelRemovalState;
  /**
   * The model state that the last operation confirmed, until a read that the page asked after
   * that operation ended gives a state, or null (module comment).
   */
  readonly confirmed: SpeechModelConfirmed | null;
  /** True while the Speech tab shows. True until the tab says otherwise. */
  readonly tabVisible: boolean;
  /**
   * Asks Rust for the offer. The newest request wins. Resolves with the offer when this request
   * is still the newest and was not superseded, and Rust gave the offer, and with null otherwise.
   * It asks nothing, and resolves null, while an install or a removal runs or the tab is hidden.
   */
  loadOffer: () => Promise<SpeechModelOffer | null>;
  /**
   * The tab shows or hides. When it hides, a read of the offer that is in flight is superseded:
   * it then resolves null, and the offer returns to `idle`. An offer that Rust gave already stays.
   */
  setTabVisible: (visible: boolean) => void;
  /**
   * A read of the state of the engines with number `read` gave a state. It drops the confirmed
   * state when that read was asked after the operation that confirmed it ended.
   */
  acceptStatusRead: (read: number) => void;
  /**
   * Starts the install. Returns false, and does nothing, while an install or a removal runs,
   * while the tab is hidden, and when the store has no offer: the tab starts an install only
   * after the user agreed to the offer that the consent dialog showed, or with Try Again after
   * such an install.
   */
  startInstall: () => boolean;
  /**
   * Asks Rust to cancel the running install. The end then sets the result. It does nothing in the
   * `install` step: Rust reads the cancel for the last time before it reports that step.
   */
  cancelInstall: () => void;
  /** Returns an install that ended to `idle`, so the tab no longer shows its result. */
  dismissResult: () => void;
  /**
   * Removes the model. Returns false, and does nothing, while an install or a removal runs or the
   * tab is hidden. It supersedes a read of the offer that is in flight. Resolves when the removal
   * ends; `removal` then holds its result.
   */
  removeModel: () => Promise<boolean>;
  /** Returns a removal that ended to `idle`, so the tab no longer shows its result. */
  dismissRemoval: () => void;
}

/** Collaborators of the store. Tests give fakes. */
export interface SpeechModelStoreDependencies {
  readonly loadOffer?: () => Promise<SpeechModelOffer>;
  readonly startInstall?: (
    handlers: SpeechModelInstallHandlers,
  ) => SpeechModelInstallJob;
  readonly removeModel?: () => Promise<void>;
  /**
   * Reads the state of the engines again, after each end of an install and of a removal.
   * Defaults to `speechEngineStore.getState().load`.
   */
  readonly reloadStatus?: () => Promise<unknown>;
  /**
   * The number that the next read of the state of the engines will get. Defaults to one more
   * than `requestedReads` of `speechEngineStore`.
   */
  readonly nextStatusRead?: () => number;
}

const IDLE_OFFER: SpeechModelOfferState = { status: "idle" };
const IDLE_INSTALL: SpeechModelInstallState = { status: "idle" };
const IDLE_REMOVAL: SpeechModelRemovalState = { status: "idle" };

/** The state of an install that ended with `end`. */
function endState(end: SpeechModelInstallEnd): SpeechModelInstallState {
  switch (end.outcome) {
    case "installed":
      return { status: "installed" };
    case "canceled":
      return { status: "canceled" };
    case "failed":
      return { status: "failed", code: end.code, detail: end.detail };
  }
}

export function createSpeechModelStore(
  dependencies: SpeechModelStoreDependencies = {},
): StoreApi<SpeechModelStoreState> {
  const loadOfferFn = dependencies.loadOffer ?? (() => speechModelOffer());
  const startInstallFn =
    dependencies.startInstall ?? ((handlers) => startSpeechModelInstall(handlers));
  const removeModelFn = dependencies.removeModel ?? (() => removeSpeechModel());
  const reloadStatusFn =
    dependencies.reloadStatus ?? (() => speechEngineStore.getState().load());
  const nextStatusRead =
    dependencies.nextStatusRead ??
    (() => speechEngineStore.getState().requestedReads + 1);

  let offerRequest = 0;
  // The install that the state shows. A callback of another install changes nothing.
  let current: SpeechModelInstallJob | null = null;

  return createStore<SpeechModelStoreState>()((set, get) => {
    const busy = (): boolean =>
      get().install.status === "running" || get().removal.status === "running";

    /**
     * Supersedes the read of the offer that is in flight, if one is: the offer returns to `idle`,
     * which has no current offer and no pending request. The command in Rust still runs, and the
     * store ignores its answer.
     */
    const dropOffer = (): void => {
      if (get().offer.status === "loading") {
        offerRequest++;
        set({ offer: IDLE_OFFER });
      }
    };

    /** Asks the store of the engines to read the state again (module comment). */
    const reload = (after: "install" | "removal"): void => {
      reloadStatusFn().catch((error: unknown) => {
        console.warn(
          `speech model: the read of the engines after the ${after} failed`,
          error,
        );
      });
    };

    /**
     * The install ended: show its result once, confirm an available model after `installed` and
     * `alreadyInstalled`, and read the state again (module comment). The number of the confirmed
     * state is taken before that read is asked, so that read can replace it.
     */
    const finish = (install: SpeechModelInstallState): void => {
      current = null;
      const available =
        install.status === "installed" ||
        (install.status === "failed" && install.code === "alreadyInstalled");
      set(
        available
          ? { install, confirmed: { model: "available", read: nextStatusRead() } }
          : { install },
      );
      reload("install");
    };

    return {
      offer: IDLE_OFFER,
      install: IDLE_INSTALL,
      removal: IDLE_REMOVAL,
      confirmed: null,
      tabVisible: true,
      loadOffer: async () => {
        if (busy() || !get().tabVisible) {
          return null;
        }
        const request = ++offerRequest;
        set({ offer: { status: "loading" } });
        try {
          const offer = await loadOfferFn();
          if (request !== offerRequest) {
            return null;
          }
          set({ offer: { status: "ready", offer } });
          return offer;
        } catch (error) {
          if (request === offerRequest) {
            const { code, detail } = toSpeechModelInstallError(error);
            set({ offer: { status: "failed", code, detail } });
          }
          return null;
        }
      },
      setTabVisible: (visible) => {
        set({ tabVisible: visible });
        if (!visible) {
          dropOffer();
        }
      },
      acceptStatusRead: (read) => {
        const confirmed = get().confirmed;
        if (confirmed !== null && read >= confirmed.read) {
          set({ confirmed: null });
        }
      },
      startInstall: () => {
        // While a read of the offer is in flight, the offer is `loading`, so an install never
        // starts from an offer that the answer of that read would replace.
        if (busy() || !get().tabVisible || get().offer.status !== "ready") {
          return false;
        }
        set({
          install: {
            status: "running",
            phase: null,
            received: null,
            total: null,
            cancelRequested: false,
          },
          removal: IDLE_REMOVAL,
        });
        let job: SpeechModelInstallJob | null = null;
        let ended = false;
        const isCurrent = () => !ended && current !== null && current === job;
        try {
          job = startInstallFn({
            onProgress: (progress) => {
              if (!isCurrent()) {
                return;
              }
              const install = get().install;
              if (install.status !== "running") {
                return;
              }
              set({ install: { ...install, ...progress } });
            },
            onEnd: (end) => {
              if (!isCurrent()) {
                return;
              }
              ended = true;
              finish(endState(end));
            },
          });
        } catch (error) {
          // No request went out, so no message can come. The state must not stay `running`.
          ended = true;
          const { code, detail } = toSpeechModelInstallError(error);
          finish({ status: "failed", code, detail });
          return true;
        }
        current = job;
        job.started.catch((error: unknown) => {
          // A refused request sends no end message.
          if (!isCurrent()) {
            return;
          }
          ended = true;
          const { code, detail } = toSpeechModelInstallError(error);
          // A reload of the page and the exit refuse the start with `canceled`.
          finish(
            code === "canceled"
              ? { status: "canceled" }
              : { status: "failed", code, detail },
          );
        });
        return true;
      },
      cancelInstall: () => {
        const install = get().install;
        if (
          current === null ||
          install.status !== "running" ||
          install.phase === "install" ||
          install.cancelRequested
        ) {
          return;
        }
        set({ install: { ...install, cancelRequested: true } });
        current.cancel();
      },
      dismissResult: () => {
        if (get().install.status !== "running") {
          set({ install: IDLE_INSTALL });
        }
      },
      removeModel: async () => {
        if (busy() || !get().tabVisible) {
          return false;
        }
        dropOffer();
        set({ removal: { status: "running" }, install: IDLE_INSTALL });
        try {
          await removeModelFn();
          // The number is taken before the read below is asked, so that read can replace it.
          set({
            removal: { status: "removed" },
            confirmed: { model: "missing", read: nextStatusRead() },
          });
        } catch (error) {
          const { code, detail } = toSpeechModelRemoveError(error);
          set({ removal: { status: "failed", code, detail } });
        }
        // Also after an end for which Rust sends the event (module comment).
        reload("removal");
        return true;
      },
      dismissRemoval: () => {
        if (get().removal.status !== "running") {
          set({ removal: IDLE_REMOVAL });
        }
      },
    };
  });
}

export type SpeechModelStore = ReturnType<typeof createSpeechModelStore>;

/** The store of the Settings window. */
export const speechModelStore: SpeechModelStore = createSpeechModelStore();

/** React hook for the store of the Settings window. */
export function useSpeechModelStore<T>(
  selector: (state: SpeechModelStoreState) => T,
): T {
  return useStore(speechModelStore, selector);
}
