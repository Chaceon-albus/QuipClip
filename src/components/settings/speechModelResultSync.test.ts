import { describe, expect, it } from "vitest";
import {
  createSpeechModelStore,
  SpeechModelInstallError,
  SpeechModelRemoveError,
  type SpeechModelInstallHandlers,
  type SpeechModelOffer,
} from "@/features/speech/model";
import { createSpeechEngineStore } from "@/features/speech/store";
import type {
  AppleSpeechReason,
  SpeechEngineStatus,
  SpeechModelState,
} from "@/features/speech/types";
import {
  presentSpeechEngines,
  presentSpeechModel,
  shownSpeechEngineStatus,
} from "./speechSectionPresenter";
import { startSpeechModelResultSync } from "./speechModelResultSync";

/** Lets the promise callbacks that are queued now run. */
async function settle(): Promise<void> {
  for (let i = 0; i < 10; i++) {
    await Promise.resolve();
  }
}

/** A state of the engines: `appleSpeech` available or with `reason`, and the model state. */
function status(
  apple: AppleSpeechReason | "available",
  model: SpeechModelState,
): SpeechEngineStatus {
  return {
    appleSpeech:
      apple === "available"
        ? {
            available: true,
            locales: [
              { language: "en", locale: "en-US", supported: true, installed: true },
            ],
          }
        : { available: false, reason: apple, locales: [] },
    funAsrNano: { model },
  };
}

const OFFER: SpeechModelOffer = {
  name: "Fun-ASR-Nano-2512 Q8_0",
  authors: "Tongyi Lab, Alibaba Group",
  license: { name: "FunASR Model License", url: "https://example.test/LICENSE" },
  downloadSize: 100,
  hosts: ["hf-mirror.com", "huggingface.co"],
  directory: "/data/models/fun-asr-nano-2512-q8_0",
};

/**
 * The store of the engines, the store of the model and the sync of the results, wired as in the
 * Settings window, with reads and operations whose ends the test gives. `shown()` computes what
 * the tab renders.
 */
function wiredStores(first: SpeechEngineStatus) {
  const reads: {
    resolve: (value: SpeechEngineStatus) => void;
    reject: (error: unknown) => void;
  }[] = [];
  const engines = createSpeechEngineStore({
    speechEngineStatus: () =>
      new Promise<SpeechEngineStatus>((resolve, reject) => {
        reads.push({ resolve, reject });
      }),
  });
  const jobs: {
    handlers: SpeechModelInstallHandlers;
    started: {
      resolve: (value: { jobId: number }) => void;
      reject: (e: unknown) => void;
    };
  }[] = [];
  const removals: { resolve: () => void; reject: (e: unknown) => void }[] = [];
  const models = createSpeechModelStore({
    loadOffer: () => Promise.resolve(OFFER),
    startInstall: (handlers) => {
      let started!: (typeof jobs)[number]["started"];
      const promise = new Promise<{ jobId: number }>((resolve, reject) => {
        started = { resolve, reject };
      });
      jobs.push({ handlers, started });
      return { started: promise, cancel: () => undefined };
    },
    removeModel: () =>
      new Promise<void>((resolve, reject) => {
        removals.push({ resolve, reject });
      }),
    reloadStatus: () => engines.getState().load(),
    nextStatusRead: () => engines.getState().requestedReads + 1,
  });
  const stop = startSpeechModelResultSync(engines, models);
  const shown = () => {
    const state = engines.getState();
    const model = models.getState();
    const shownStatus = shownSpeechEngineStatus(
      state.status,
      state.statusRead,
      model.confirmed,
    );
    return {
      model: shownStatus?.funAsrNano.model ?? null,
      engines: presentSpeechEngines(
        { status: shownStatus, phase: state.phase },
        "automatic",
        // macOS, which has the rows of the engines.
        true,
      ),
      view: presentSpeechModel(shownStatus, model, "en"),
    };
  };
  /** The first read gives `first`, and the store of the model reads the offer. */
  const start = async () => {
    const load = engines.getState().load();
    await settle();
    reads[0].resolve(first);
    await load;
    await models.getState().loadOffer();
  };
  /** Settles read `index` with `outcome`, and lets the queue go on. */
  const answer = async (index: number, outcome: SpeechEngineStatus | Error) => {
    await settle();
    if (outcome instanceof Error) {
      reads[index].reject(outcome);
    } else {
      reads[index].resolve(outcome);
    }
    await settle();
  };
  return { engines, models, reads, jobs, removals, shown, start, answer, stop };
}

describe("startSpeechModelResultSync", () => {
  it("checks the results at once, and on each change of either store until it stops", async () => {
    const wired = wiredStores(status("available", "missing"));
    wired.stop();
    await wired.start();
    wired.models.getState().startInstall();
    wired.jobs[0].handlers.onEnd({ outcome: "installed" });
    await wired.answer(1, status("available", "missing"));
    // A change of the store of the model after the read checks nothing either.
    wired.models.getState().setTabVisible(true);
    // The store of the engines gave a read asked after the install, but nothing checked it.
    expect(wired.models.getState().install).toEqual({ status: "installed" });
    expect(wired.models.getState().confirmed).not.toBeNull();
    // The check at the start drops the confirmed state and the result.
    const stop = startSpeechModelResultSync(wired.engines, wired.models);
    expect(wired.models.getState().confirmed).toBeNull();
    expect(wired.models.getState().install).toEqual({ status: "idle" });
    stop();
  });

  it("checks a result when an operation ends, with no change of the store of the engines", async () => {
    const engines = createSpeechEngineStore({
      speechEngineStatus: () => Promise.resolve(status("available", "available")),
    });
    await engines.getState().load();
    let fail!: (error: unknown) => void;
    const models = createSpeechModelStore({
      loadOffer: () => Promise.resolve(OFFER),
      startInstall: () => ({
        started: new Promise<{ jobId: number }>((_resolve, reject) => {
          fail = reject;
        }),
        cancel: () => undefined,
      }),
      // The read after the end does not reach the store of the engines.
      reloadStatus: () => Promise.resolve(null),
      nextStatusRead: () => engines.getState().requestedReads + 1,
    });
    await models.getState().loadOffer();
    const stop = startSpeechModelResultSync(engines, models);
    models.getState().startInstall();
    fail(new SpeechModelInstallError("busy"));
    await settle();
    expect(engines.getState().requestedReads).toBe(1);
    expect(models.getState().install).toEqual({ status: "idle" });
    stop();
  });

  it("keeps a result that the shown state does not make out of date", async () => {
    const wired = wiredStores(status("available", "missing"));
    await wired.start();
    wired.models.getState().startInstall();
    wired.jobs[0].handlers.onEnd({
      outcome: "failed",
      code: "networkFailed",
      detail: null,
    });
    await wired.answer(1, status("available", "missing"));
    expect(wired.models.getState().install).toMatchObject({ status: "failed" });
    expect(wired.shown().view.install).toMatchObject({ kind: "failed", retry: true });
  });
});

describe("the shown model state in the orders of the review", () => {
  it("shows an available model after alreadyInstalled, while its read runs and after it fails", async () => {
    // macOS before 26, so Fun-ASR-Nano is the only engine.
    const wired = wiredStores(status("macosTooOld", "missing"));
    await wired.start();
    expect(wired.models.getState().startInstall()).toBe(true);
    // Another copy installed the model; Rust refuses the start.
    wired.jobs[0].started.reject(new SpeechModelInstallError("alreadyInstalled"));
    await settle();
    for (const moment of ["the read runs", "the read failed"]) {
      const { model, view, engines } = wired.shown();
      expect(model, moment).toBe("available");
      expect(view.stateKey, moment).toBe("settings.speechModel.state.available");
      expect(view.download, moment).toBeNull();
      expect(view.install, moment).toMatchObject({
        kind: "failed",
        headingKey: null,
        messageKey: "speechModelInstallError.alreadyInstalled",
      });
      expect(engines, moment).toMatchObject({ kind: "ready", noteKey: null });
      if (moment === "the read runs") {
        expect(wired.reads).toHaveLength(2);
        await wired.answer(1, new Error("the read failed"));
        expect(wired.engines.getState().phase).toBe("error");
      }
    }
  });

  it("keeps a successful install when an earlier read lands late and the event read fails", async () => {
    const wired = wiredStores(status("available", "missing"));
    await wired.start();
    wired.models.getState().startInstall();
    // A read on the focus of the window, which Rust answers before the model is published.
    void wired.engines.getState().load();
    // Rust publishes the model and sends `speech:engines-changed`: a second read waits behind.
    void wired.engines.getState().load();
    wired.jobs[0].handlers.onEnd({ outcome: "installed" });
    // The store asks the read with the number of the confirmed state itself.
    expect(wired.models.getState().confirmed).toEqual({ model: "available", read: 4 });
    expect(wired.engines.getState().requestedReads).toBe(4);
    await wired.answer(1, status("available", "missing"));
    expect(wired.engines.getState().statusRead).toBe(2);
    let now = wired.shown();
    expect(now.model).toBe("available");
    expect(wired.models.getState().install).toEqual({ status: "installed" });
    expect(now.view.download).toBeNull();
    await wired.answer(2, new Error("the event read failed"));
    now = wired.shown();
    expect(now.model).toBe("available");
    expect(now.view.install).toEqual({ kind: "installed" });
    // The read of the store, asked after the install ended, replaces the confirmed state.
    await wired.answer(3, status("available", "missing"));
    now = wired.shown();
    expect(wired.models.getState().confirmed).toBeNull();
    expect(now.model).toBe("missing");
    expect(wired.models.getState().install).toEqual({ status: "idle" });
    expect(now.view.download).not.toBeNull();
  });

  it("keeps a removed model missing when the next download starts after failed reads", async () => {
    const wired = wiredStores(status("available", "available"));
    await wired.start();
    const removed = wired.models.getState().removeModel();
    // Rust sends the event before the removal returns, and that read fails.
    void wired.engines.getState().load();
    wired.removals[0].resolve();
    await removed;
    await wired.answer(1, new Error("the event read failed"));
    // The read of the store fails too.
    await wired.answer(2, new Error("the read of the store failed"));
    expect(wired.shown().model).toBe("missing");
    await wired.models.getState().loadOffer();
    expect(wired.models.getState().startInstall()).toBe(true);
    expect(wired.models.getState().removal).toEqual({ status: "idle" });
    const { model, view, engines } = wired.shown();
    expect(model).toBe("missing");
    expect(view.stateKey).toBe("settings.speechModel.state.missing");
    expect(engines).toMatchObject({ kind: "ready" });
    if (engines.kind === "ready") {
      expect(engines.rows[1]).toMatchObject({
        disabled: true,
        stateKey: "settings.speech.reason.modelMissing",
      });
    }
  });

  it("reads after an install although the event read lands with missing after the end", async () => {
    const wired = wiredStores(status("available", "missing"));
    await wired.start();
    wired.models.getState().startInstall();
    // The install publishes the model, and its event asks read 2.
    void wired.engines.getState().load();
    // The install ends on the page: the store confirms `available` with read 3, and asks it.
    wired.jobs[0].handlers.onEnd({ outcome: "installed" });
    expect(wired.models.getState().confirmed).toEqual({ model: "available", read: 3 });
    // Another copy removes the model before Rust reads the state for read 2.
    await wired.answer(1, status("available", "missing"));
    expect(wired.shown().model).toBe("available");
    // No read but the read of the store is pending.
    expect(wired.reads).toHaveLength(3);
    expect(wired.engines.getState().requestedReads).toBe(3);
    await wired.answer(2, status("available", "missing"));
    const { model, view, engines } = wired.shown();
    expect(model).toBe("missing");
    expect(wired.models.getState().confirmed).toBeNull();
    expect(view.install).toEqual({ kind: "none" });
    expect(view.download).not.toBeNull();
    expect(view.remove).toBeNull();
    if (engines.kind === "ready") {
      expect(engines.rows[1]).toMatchObject({ disabled: true });
    }
  });

  it("reads after a removal although the event read lands with available after the end", async () => {
    const wired = wiredStores(status("available", "available"));
    await wired.start();
    const removed = wired.models.getState().removeModel();
    // The removal deletes the model, and its event asks read 2.
    void wired.engines.getState().load();
    wired.removals[0].resolve();
    await removed;
    expect(wired.models.getState().confirmed).toEqual({ model: "missing", read: 3 });
    // Another copy installs the model before Rust reads the state for read 2.
    await wired.answer(1, status("available", "available"));
    expect(wired.shown().model).toBe("missing");
    expect(wired.reads).toHaveLength(3);
    await wired.answer(2, status("available", "available"));
    const { model, view } = wired.shown();
    expect(model).toBe("available");
    expect(wired.models.getState().removal).toEqual({ status: "idle" });
    expect(view.removal).toEqual({ kind: "none" });
    expect(view.remove).not.toBeNull();
  });

  it("drops a failed install at its end when a read during the install found the model", async () => {
    const wired = wiredStores(status("available", "missing"));
    await wired.start();
    wired.models.getState().startInstall();
    // A read on the focus finds the model that another copy published.
    void wired.engines.getState().load();
    await wired.answer(1, status("available", "available"));
    expect(wired.models.getState().install).toMatchObject({ status: "running" });
    // That copy still holds the lock, so the start fails with `busy`.
    wired.jobs[0].started.reject(new SpeechModelInstallError("busy"));
    await settle();
    expect(wired.models.getState().install).toEqual({ status: "idle" });
    // The read after the failure fails, and the failure does not come back.
    await wired.answer(2, new Error("the read failed"));
    const { model, view } = wired.shown();
    expect(model).toBe("available");
    expect(view.install).toEqual({ kind: "none" });
    expect(view.stateKey).toBe("settings.speechModel.state.available");
  });

  it("drops a failed removal at its end when a read during the removal found no model", async () => {
    const wired = wiredStores(status("available", "available"));
    await wired.start();
    const removed = wired.models.getState().removeModel();
    // A read on the focus finds that another copy removed the model.
    void wired.engines.getState().load();
    await wired.answer(1, status("available", "missing"));
    expect(wired.models.getState().removal).toEqual({ status: "running" });
    wired.removals[0].reject(new SpeechModelRemoveError("busy"));
    await removed;
    expect(wired.models.getState().removal).toEqual({ status: "idle" });
    await wired.answer(2, new Error("the read failed"));
    const { model, view } = wired.shown();
    expect(model).toBe("missing");
    expect(view.removal).toEqual({ kind: "none" });
  });
});
