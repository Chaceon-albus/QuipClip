import { describe, expect, it, vi } from "vitest";
import type { SpeechModelInstallHandlers, SpeechModelInstallJob } from "./client";
import { createSpeechModelStore } from "./store";
import {
  SpeechModelInstallError,
  SpeechModelRemoveError,
  type SpeechModelOffer,
} from "./types";

const OFFER: SpeechModelOffer = {
  name: "Fun-ASR-Nano-2512 Q8_0",
  authors: "Tongyi Lab, Alibaba Group",
  license: { name: "FunASR Model License", url: "https://example.test/LICENSE" },
  downloadSize: 100,
  hosts: ["hf-mirror.com", "huggingface.co"],
  directory: "/data/models/fun-asr-nano-2512-q8_0",
};

function deferred<T>() {
  let resolve!: (value: T) => void;
  let reject!: (error: unknown) => void;
  const promise = new Promise<T>((res, rej) => {
    resolve = res;
    reject = rej;
  });
  return { promise, resolve, reject };
}

/** Lets the promise callbacks that are queued now run. */
async function settle(): Promise<void> {
  for (let i = 0; i < 5; i++) {
    await Promise.resolve();
  }
}

function setup() {
  const loadOffer = vi.fn(() => Promise.resolve(OFFER));
  // The reads of the state of the engines that were asked, as the store of the engines counts.
  const statusReads = { asked: 0 };
  const reloadStatus = vi.fn(() => {
    statusReads.asked++;
    return Promise.resolve(null);
  });
  const removals: ReturnType<typeof deferred<void>>[] = [];
  const removeModel = vi.fn(() => {
    const removal = deferred<void>();
    removals.push(removal);
    return removal.promise;
  });
  const jobs: {
    handlers: SpeechModelInstallHandlers;
    started: ReturnType<typeof deferred<{ jobId: number }>>;
    cancel: ReturnType<typeof vi.fn>;
  }[] = [];
  const startInstall = vi.fn(
    (handlers: SpeechModelInstallHandlers): SpeechModelInstallJob => {
      const started = deferred<{ jobId: number }>();
      const cancel = vi.fn();
      jobs.push({ handlers, started, cancel });
      return { started: started.promise, cancel };
    },
  );
  const store = createSpeechModelStore({
    loadOffer,
    startInstall,
    removeModel,
    reloadStatus,
    nextStatusRead: () => statusReads.asked + 1,
  });
  return {
    store,
    loadOffer,
    startInstall,
    removeModel,
    reloadStatus,
    jobs,
    removals,
    statusReads,
  };
}

/** A store that read the offer, so an install can start. */
async function withOffer() {
  const context = setup();
  await context.store.getState().loadOffer();
  return context;
}

describe("speech model store: the offer", () => {
  it("loads the offer, and the newest request wins", async () => {
    const first = deferred<SpeechModelOffer>();
    const second = deferred<SpeechModelOffer>();
    const loadOffer = vi
      .fn()
      .mockReturnValueOnce(first.promise)
      .mockReturnValueOnce(second.promise);
    const store = createSpeechModelStore({ loadOffer });
    const older = store.getState().loadOffer();
    expect(store.getState().offer).toEqual({ status: "loading" });
    const newer = store.getState().loadOffer();
    const other = { ...OFFER, directory: "/other" };
    second.resolve(other);
    await expect(newer).resolves.toEqual(other);
    first.resolve(OFFER);
    await expect(older).resolves.toBeNull();
    expect(store.getState().offer).toEqual({ status: "ready", offer: other });
  });

  it("keeps the error of an offer that failed", async () => {
    const loadOffer = vi.fn(() =>
      Promise.reject(new SpeechModelInstallError("appDataUnavailable", "no home")),
    );
    const store = createSpeechModelStore({ loadOffer });
    await expect(store.getState().loadOffer()).resolves.toBeNull();
    expect(store.getState().offer).toEqual({
      status: "failed",
      code: "appDataUnavailable",
      detail: "no home",
    });
  });

  it("asks for no offer while an install or a removal runs", async () => {
    const { store, loadOffer } = await withOffer();
    store.getState().startInstall();
    await expect(store.getState().loadOffer()).resolves.toBeNull();
    expect(loadOffer).toHaveBeenCalledTimes(1);

    const second = setup();
    void second.store.getState().removeModel();
    await expect(second.store.getState().loadOffer()).resolves.toBeNull();
    expect(second.loadOffer).not.toHaveBeenCalled();
  });
});

describe("speech model store: the install", () => {
  it("starts only with an offer, and only one install at a time", async () => {
    const { store, startInstall } = setup();
    expect(store.getState().startInstall()).toBe(false);
    expect(startInstall).not.toHaveBeenCalled();
    await store.getState().loadOffer();
    expect(store.getState().startInstall()).toBe(true);
    expect(store.getState().startInstall()).toBe(false);
    expect(startInstall).toHaveBeenCalledTimes(1);
    expect(store.getState().install).toEqual({
      status: "running",
      phase: null,
      received: null,
      total: null,
      cancelRequested: false,
    });
  });

  it("does not start while a removal runs", async () => {
    const { store, startInstall, removals } = await withOffer();
    void store.getState().removeModel();
    expect(store.getState().startInstall()).toBe(false);
    expect(startInstall).not.toHaveBeenCalled();
    removals[0].resolve();
    await settle();
    expect(store.getState().startInstall()).toBe(true);
  });

  it("shows the progress, then one end, and reads the state after a success", async () => {
    const { store, jobs, reloadStatus, statusReads } = await withOffer();
    store.getState().startInstall();
    const [job] = jobs;
    job.handlers.onProgress({ phase: "download", received: 10, total: 100 });
    expect(store.getState().install).toMatchObject({
      status: "running",
      phase: "download",
      received: 10,
      total: 100,
    });
    job.handlers.onProgress({ phase: "install", received: null, total: null });
    job.handlers.onEnd({ outcome: "installed" });
    expect(store.getState().install).toEqual({ status: "installed" });
    // A second end and a late message change nothing.
    job.handlers.onEnd({ outcome: "failed", code: "writeFailed", detail: null });
    job.handlers.onProgress({ phase: "download", received: 1, total: 100 });
    job.started.reject(new SpeechModelInstallError("busy"));
    await settle();
    expect(store.getState().install).toEqual({ status: "installed" });
    // Rust sends `speech:engines-changed` before the end, so the read of that event can be older
    // than the end. The store reads once more, with the number of its confirmed state.
    expect(reloadStatus).toHaveBeenCalledTimes(1);
    expect(statusReads.asked).toBe(1);
    expect(store.getState().confirmed).toEqual({ model: "available", read: 1 });
  });

  it("shows a failed install with its code and detail, and reads the state again", async () => {
    const { store, jobs, reloadStatus } = await withOffer();
    store.getState().startInstall();
    jobs[0].handlers.onEnd({ outcome: "failed", code: "hashMismatch", detail: "x" });
    expect(store.getState().install).toEqual({
      status: "failed",
      code: "hashMismatch",
      detail: "x",
    });
    expect(reloadStatus).toHaveBeenCalledTimes(1);
  });

  it("sends no cancel in the install step, which Rust no longer cancels", async () => {
    const { store, jobs } = await withOffer();
    store.getState().startInstall();
    jobs[0].handlers.onProgress({ phase: "download", received: 1, total: 2 });
    jobs[0].handlers.onProgress({ phase: "install", received: null, total: null });
    store.getState().cancelInstall();
    expect(jobs[0].cancel).not.toHaveBeenCalled();
    expect(store.getState().install).toMatchObject({
      status: "running",
      phase: "install",
      cancelRequested: false,
    });
  });

  it("sends the cancel once and shows it until the end", async () => {
    const { store, jobs, reloadStatus } = await withOffer();
    store.getState().startInstall();
    store.getState().cancelInstall();
    store.getState().cancelInstall();
    expect(jobs[0].cancel).toHaveBeenCalledTimes(1);
    expect(store.getState().install).toMatchObject({
      status: "running",
      cancelRequested: true,
    });
    jobs[0].handlers.onEnd({ outcome: "canceled" });
    expect(store.getState().install).toEqual({ status: "canceled" });
    expect(reloadStatus).toHaveBeenCalledTimes(1);
  });

  it("shows a refused start, and a start that a reload of the page refused as canceled", async () => {
    const { store, jobs, reloadStatus } = await withOffer();
    store.getState().startInstall();
    jobs[0].started.reject(new SpeechModelInstallError("busy"));
    await settle();
    expect(store.getState().install).toEqual({
      status: "failed",
      code: "busy",
      detail: null,
    });
    expect(store.getState().startInstall()).toBe(true);
    jobs[1].started.reject({ code: "canceled" });
    await settle();
    expect(store.getState().install).toEqual({ status: "canceled" });
    expect(reloadStatus).toHaveBeenCalledTimes(2);
  });

  it("ends an install whose start throws as failed, so it does not stay running", async () => {
    const reloadStatus = vi.fn(() => Promise.resolve(null));
    const store = createSpeechModelStore({
      loadOffer: () => Promise.resolve(OFFER),
      startInstall: () => {
        throw new Error("no channel");
      },
      reloadStatus,
    });
    await store.getState().loadOffer();
    expect(store.getState().startInstall()).toBe(true);
    expect(store.getState().install).toEqual({
      status: "failed",
      code: "commandExecutionFailed",
      detail: "no channel",
    });
    expect(reloadStatus).toHaveBeenCalledTimes(1);
  });

  it("ignores the callbacks of an install that ended", async () => {
    const { store, jobs } = await withOffer();
    store.getState().startInstall();
    jobs[0].handlers.onEnd({ outcome: "canceled" });
    store.getState().startInstall();
    jobs[0].handlers.onProgress({ phase: "install", received: null, total: null });
    jobs[0].handlers.onEnd({ outcome: "installed" });
    expect(store.getState().install).toMatchObject({ status: "running", phase: null });
  });

  it("keeps a running install when the result is dismissed, and drops an ended one", async () => {
    const { store, jobs } = await withOffer();
    store.getState().startInstall();
    store.getState().dismissResult();
    expect(store.getState().install.status).toBe("running");
    jobs[0].handlers.onEnd({ outcome: "installed" });
    store.getState().dismissResult();
    expect(store.getState().install).toEqual({ status: "idle" });
  });

  it("starts from no offer while a read of the offer is in flight", async () => {
    const late = deferred<SpeechModelOffer>();
    const loadOffer = vi
      .fn()
      .mockResolvedValueOnce(OFFER)
      .mockReturnValueOnce(late.promise);
    const startInstall = vi.fn((): SpeechModelInstallJob => ({
      started: new Promise(() => undefined),
      cancel: vi.fn(),
    }));
    const store = createSpeechModelStore({ loadOffer, startInstall });
    await store.getState().loadOffer();
    const pending = store.getState().loadOffer();
    // The second read is in flight, so the store has no offer to start from.
    expect(store.getState().startInstall()).toBe(false);
    late.resolve({ ...OFFER, directory: "/late" });
    await pending;
    expect(store.getState().startInstall()).toBe(true);
    expect(store.getState().offer).toEqual({
      status: "ready",
      offer: { ...OFFER, directory: "/late" },
    });
  });
});

describe("speech model store: the offer and the removal exclude each other", () => {
  it("drops a read of the offer that is in flight when a removal starts", async () => {
    const pending = deferred<SpeechModelOffer>();
    const removal = deferred<void>();
    const loadOffer = vi.fn(() => pending.promise);
    const store = createSpeechModelStore({
      loadOffer,
      removeModel: () => removal.promise,
    });
    const offer = store.getState().loadOffer();
    expect(store.getState().offer).toEqual({ status: "loading" });
    const removed = store.getState().removeModel();
    expect(store.getState().offer).toEqual({ status: "idle" });
    expect(store.getState().removal).toEqual({ status: "running" });
    // The late answer opens no consent dialog, and no install can start from it.
    pending.resolve(OFFER);
    await expect(offer).resolves.toBeNull();
    expect(store.getState().offer).toEqual({ status: "idle" });
    removal.resolve();
    await removed;
    expect(store.getState().startInstall()).toBe(false);
  });

  it("drops a failed read of the offer that is in flight when a removal starts", async () => {
    const pending = deferred<SpeechModelOffer>();
    const store = createSpeechModelStore({
      loadOffer: () => pending.promise,
      removeModel: () => new Promise<void>(() => undefined),
    });
    const offer = store.getState().loadOffer();
    void store.getState().removeModel();
    pending.reject(new SpeechModelInstallError("networkFailed"));
    await expect(offer).resolves.toBeNull();
    expect(store.getState().offer).toEqual({ status: "idle" });
  });

  it("asks no offer while a removal runs, and asks again after it", async () => {
    const { store, loadOffer, removals } = setup();
    const removed = store.getState().removeModel();
    await expect(store.getState().loadOffer()).resolves.toBeNull();
    expect(loadOffer).not.toHaveBeenCalled();
    expect(store.getState().offer).toEqual({ status: "idle" });
    removals[0].resolve();
    await removed;
    await expect(store.getState().loadOffer()).resolves.toEqual(OFFER);
  });

  it("gives up a read of the offer that is in flight when the tab hides", async () => {
    const pending = deferred<SpeechModelOffer>();
    const store = createSpeechModelStore({ loadOffer: () => pending.promise });
    const offer = store.getState().loadOffer();
    store.getState().setTabVisible(false);
    expect(store.getState().offer).toEqual({ status: "idle" });
    pending.resolve(OFFER);
    await expect(offer).resolves.toBeNull();
    expect(store.getState().offer).toEqual({ status: "idle" });
  });

  it("keeps an offer that Rust gave when the tab hides", async () => {
    const { store } = await withOffer();
    store.getState().setTabVisible(false);
    expect(store.getState().offer).toEqual({ status: "ready", offer: OFFER });
    store.getState().setTabVisible(true);
    expect(store.getState().startInstall()).toBe(true);
  });
});

describe("speech model store: a hidden tab", () => {
  it("starts no install, no removal and no read of the offer while the tab is hidden", async () => {
    const { store, startInstall, removeModel, loadOffer } = await withOffer();
    store.getState().setTabVisible(false);
    expect(store.getState().tabVisible).toBe(false);
    // A confirmation that the user answers after the tab hid starts nothing.
    expect(store.getState().startInstall()).toBe(false);
    await expect(store.getState().removeModel()).resolves.toBe(false);
    await expect(store.getState().loadOffer()).resolves.toBeNull();
    expect(startInstall).not.toHaveBeenCalled();
    expect(removeModel).not.toHaveBeenCalled();
    expect(loadOffer).toHaveBeenCalledTimes(1);
    expect(store.getState().install).toEqual({ status: "idle" });
    expect(store.getState().removal).toEqual({ status: "idle" });
    store.getState().setTabVisible(true);
    expect(store.getState().startInstall()).toBe(true);
  });

  it("lets a running install go on and be canceled when the tab hides", async () => {
    const { store, jobs } = await withOffer();
    store.getState().startInstall();
    store.getState().setTabVisible(false);
    store.getState().cancelInstall();
    expect(jobs[0].cancel).toHaveBeenCalledTimes(1);
    jobs[0].handlers.onEnd({ outcome: "canceled" });
    expect(store.getState().install).toEqual({ status: "canceled" });
  });
});

describe("speech model store: the confirmed model state", () => {
  it("confirms an available model after an install, with the number of the next read", async () => {
    const { store, jobs, statusReads } = await withOffer();
    statusReads.asked = 6;
    store.getState().startInstall();
    expect(store.getState().confirmed).toBeNull();
    jobs[0].handlers.onEnd({ outcome: "installed" });
    expect(store.getState().confirmed).toEqual({ model: "available", read: 7 });
  });

  it("confirms an available model after alreadyInstalled, before the read that follows", async () => {
    for (const refuse of ["start", "end"] as const) {
      const { store, jobs, statusReads, reloadStatus } = await withOffer();
      statusReads.asked = 3;
      store.getState().startInstall();
      const failure = new SpeechModelInstallError("alreadyInstalled");
      if (refuse === "start") {
        jobs[0].started.reject(failure);
        await settle();
      } else {
        jobs[0].handlers.onEnd({
          outcome: "failed",
          code: "alreadyInstalled",
          detail: null,
        });
      }
      // The read that the store asks for after the failure gets number 4, so it can replace the
      // confirmed state.
      expect(reloadStatus, refuse).toHaveBeenCalledTimes(1);
      expect(store.getState().confirmed, refuse).toEqual({
        model: "available",
        read: 4,
      });
      expect(statusReads.asked, refuse).toBe(4);
    }
  });

  it("confirms a missing model after a removal that ended with success", async () => {
    const { store, removals, statusReads } = setup();
    statusReads.asked = 2;
    const removed = store.getState().removeModel();
    removals[0].resolve();
    await removed;
    expect(store.getState().confirmed).toEqual({ model: "missing", read: 3 });
  });

  it("confirms nothing after a cancel or another failure", async () => {
    const { store, jobs, removals } = await withOffer();
    store.getState().startInstall();
    jobs[0].handlers.onEnd({ outcome: "canceled" });
    store.getState().startInstall();
    jobs[1].handlers.onEnd({ outcome: "failed", code: "busy", detail: null });
    const removed = store.getState().removeModel();
    removals[0].reject(new SpeechModelRemoveError("removeFailed"));
    await removed;
    expect(store.getState().confirmed).toBeNull();
  });

  it("keeps the confirmed state when the next operation starts and when a read fails", async () => {
    const { store, removals, statusReads } = await withOffer();
    const removed = store.getState().removeModel();
    removals[0].resolve();
    await removed;
    const confirmed = store.getState().confirmed;
    expect(confirmed).toEqual({ model: "missing", read: 1 });
    // The read that the store asked failed: nothing gave the store a read number.
    expect(statusReads.asked).toBe(1);
    // The next operation clears the result of the removal, not the confirmed state.
    await store.getState().loadOffer();
    store.getState().startInstall();
    expect(store.getState().removal).toEqual({ status: "idle" });
    expect(store.getState().confirmed).toBe(confirmed);
  });

  it("drops the confirmed state for a read asked after the operation ended, only", async () => {
    const { store, removals } = setup();
    const removed = store.getState().removeModel();
    removals[0].resolve();
    await removed;
    expect(store.getState().confirmed).toEqual({ model: "missing", read: 1 });
    store.getState().acceptStatusRead(0);
    expect(store.getState().confirmed).toEqual({ model: "missing", read: 1 });
    store.getState().acceptStatusRead(1);
    expect(store.getState().confirmed).toBeNull();
    // Starting the next operation confirms nothing.
    await store.getState().loadOffer();
    store.getState().startInstall();
    expect(store.getState().confirmed).toBeNull();
  });

  it("drops the confirmed state for a read with a larger number", async () => {
    const { store, jobs, statusReads } = await withOffer();
    statusReads.asked = 4;
    store.getState().startInstall();
    jobs[0].handlers.onEnd({ outcome: "installed" });
    store.getState().acceptStatusRead(4);
    expect(store.getState().confirmed).toEqual({ model: "available", read: 5 });
    store.getState().acceptStatusRead(9);
    expect(store.getState().confirmed).toBeNull();
  });
});

describe("speech model store: the removal", () => {
  it("removes the model, and reads the state after a success", async () => {
    const { store, removals, reloadStatus, statusReads } = setup();
    const removed = store.getState().removeModel();
    expect(store.getState().removal).toEqual({ status: "running" });
    // A second removal does not start while one runs.
    await expect(store.getState().removeModel()).resolves.toBe(false);
    removals[0].resolve();
    await expect(removed).resolves.toBe(true);
    expect(store.getState().removal).toEqual({ status: "removed" });
    // As after an install, with the number of the confirmed state.
    expect(reloadStatus).toHaveBeenCalledTimes(1);
    expect(statusReads.asked).toBe(1);
    expect(store.getState().confirmed).toEqual({ model: "missing", read: 1 });
  });

  it("shows a failed removal with its code and detail, and reads the state again", async () => {
    const { store, removals, reloadStatus } = setup();
    const removed = store.getState().removeModel();
    removals[0].reject(new SpeechModelRemoveError("removeFailed", "denied"));
    await removed;
    expect(store.getState().removal).toEqual({
      status: "failed",
      code: "removeFailed",
      detail: "denied",
    });
    expect(reloadStatus).toHaveBeenCalledTimes(1);
  });

  it("does not start while an install runs, and drops the result of the other task", async () => {
    const { store, jobs, removeModel, removals } = await withOffer();
    store.getState().startInstall();
    await expect(store.getState().removeModel()).resolves.toBe(false);
    expect(removeModel).not.toHaveBeenCalled();
    jobs[0].handlers.onEnd({ outcome: "installed" });
    const removed = store.getState().removeModel();
    expect(store.getState().install).toEqual({ status: "idle" });
    removals[0].reject({ code: "busy" });
    await removed;
    expect(store.getState().removal).toMatchObject({ status: "failed", code: "busy" });
    store.getState().startInstall();
    expect(store.getState().removal).toEqual({ status: "idle" });
  });

  it("keeps a running removal when the result is dismissed, and drops an ended one", async () => {
    const { store, removals } = setup();
    const removed = store.getState().removeModel();
    store.getState().dismissRemoval();
    expect(store.getState().removal.status).toBe("running");
    removals[0].resolve();
    await removed;
    store.getState().dismissRemoval();
    expect(store.getState().removal).toEqual({ status: "idle" });
  });
});
