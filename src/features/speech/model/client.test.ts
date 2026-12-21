import { describe, expect, it, vi } from "vitest";
import { BACKEND_COMMANDS, type InvokeFn } from "@/lib/ipc";
import {
  cancelSpeechModelInstall,
  nextSpeechModelInstallSequence,
  removeSpeechModel,
  speechModelOffer,
  startSpeechModelInstall,
  type SpeechModelInstallChannel,
  type SpeechModelInstallHandlers,
} from "./client";
import { SpeechModelInstallError, SpeechModelRemoveError } from "./types";

const OFFER = {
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
  const started = deferred<unknown>();
  const calls: { cmd: string; args: Record<string, unknown> | undefined }[] = [];
  const invoke = vi.fn((cmd: string, args?: Record<string, unknown>) => {
    calls.push({ cmd, args });
    if (cmd === BACKEND_COMMANDS.START_SPEECH_MODEL_INSTALL) {
      return started.promise;
    }
    return Promise.resolve(null);
  }) as unknown as InvokeFn;
  const channel: SpeechModelInstallChannel = { onmessage: () => undefined };
  const handlers = {
    onProgress: vi.fn<SpeechModelInstallHandlers["onProgress"]>(),
    onEnd: vi.fn<SpeechModelInstallHandlers["onEnd"]>(),
  };
  const job = startSpeechModelInstall(handlers, {
    invoke,
    createChannel: () => channel,
    now: () => 1_000_000,
  });
  const cancels = () =>
    calls.filter((call) => call.cmd === BACKEND_COMMANDS.CANCEL_SPEECH_MODEL_INSTALL);
  return { started, calls, channel, handlers, job, cancels };
}

describe("nextSpeechModelInstallSequence", () => {
  it("counts microseconds and always rises", () => {
    const a = nextSpeechModelInstallSequence(() => 5_000_000_000_000);
    expect(a).toBe(5_000_000_000_000_000);
    const b = nextSpeechModelInstallSequence(() => 5_000_000_000_000);
    expect(b).toBe(a + 1);
    expect(nextSpeechModelInstallSequence(() => 1)).toBe(b + 1);
  });
});

describe("speechModelOffer", () => {
  it("calls the command and gives the offer", async () => {
    const invoke = vi.fn(() => Promise.resolve(OFFER)) as unknown as InvokeFn;
    await expect(speechModelOffer({ invoke })).resolves.toEqual(OFFER);
    expect(invoke).toHaveBeenCalledWith(BACKEND_COMMANDS.SPEECH_MODEL_OFFER, undefined);
  });

  it("rejects a reply of the wrong shape and a refused command", async () => {
    for (const reply of [null, { ...OFFER, hosts: [] }]) {
      const invoke = vi.fn(() => Promise.resolve(reply)) as unknown as InvokeFn;
      await expect(speechModelOffer({ invoke })).rejects.toMatchObject({
        code: "invalidResponse",
      });
    }
    const refused = vi
      .fn()
      .mockRejectedValue({ code: "appDataUnavailable" }) as unknown as InvokeFn;
    const error = await speechModelOffer({ invoke: refused }).catch((e: unknown) => e);
    expect(error).toBeInstanceOf(SpeechModelInstallError);
    expect(error).toMatchObject({ code: "appDataUnavailable", detail: null });
  });
});

describe("startSpeechModelInstall", () => {
  it("sends a sequence and the channel", () => {
    const { calls, channel } = setup();
    expect(calls[0].cmd).toBe(BACKEND_COMMANDS.START_SPEECH_MODEL_INSTALL);
    expect(calls[0].args?.channel).toBe(channel);
    expect(typeof calls[0].args?.sequence).toBe("number");
  });

  it("delivers the progress in order and the end once", async () => {
    const { started, channel, handlers, job } = setup();
    channel.onmessage({ type: "progress", phase: "download", received: 1, total: 4 });
    channel.onmessage({ type: "progress", phase: "install" });
    started.resolve({ jobId: 7 });
    await expect(job.started).resolves.toEqual({ jobId: 7 });
    channel.onmessage({ type: "end", outcome: "installed" });
    channel.onmessage({ type: "end", outcome: "canceled" });
    channel.onmessage({ type: "progress", phase: "install" });
    expect(handlers.onProgress.mock.calls).toEqual([
      [{ phase: "download", received: 1, total: 4 }],
      [{ phase: "install", received: null, total: null }],
    ]);
    expect(handlers.onEnd.mock.calls).toEqual([[{ outcome: "installed" }]]);
  });

  it("holds a cancel until the id is known, and sends it once", async () => {
    const { started, job, cancels } = setup();
    job.cancel();
    job.cancel();
    expect(cancels()).toHaveLength(0);
    started.resolve({ jobId: 7 });
    await job.started;
    await settle();
    expect(cancels()).toHaveLength(1);
    expect(cancels()[0].args).toEqual({ jobId: 7 });
    job.cancel();
    expect(cancels()).toHaveLength(1);
  });

  it("sends no cancel after Rust ended the install", async () => {
    const { started, channel, job, cancels } = setup();
    channel.onmessage({ type: "end", outcome: "installed" });
    job.cancel();
    started.resolve({ jobId: 7 });
    await job.started;
    await settle();
    expect(cancels()).toHaveLength(0);
  });

  it("ends a message of the wrong shape as invalidResponse and cancels the install", async () => {
    const { started, channel, handlers, job, cancels } = setup();
    channel.onmessage({ type: "progress", phase: "download" });
    expect(handlers.onEnd.mock.calls).toEqual([
      [{ outcome: "failed", code: "invalidResponse", detail: null }],
    ]);
    started.resolve({ jobId: 7 });
    await job.started;
    await settle();
    expect(cancels()).toHaveLength(1);
    // The end of Rust that follows changes nothing.
    channel.onmessage({ type: "end", outcome: "canceled" });
    expect(handlers.onEnd).toHaveBeenCalledTimes(1);
  });

  it("sends one cancel when a message of the wrong shape follows a cancel", async () => {
    const { started, channel, handlers, job, cancels } = setup();
    started.resolve({ jobId: 7 });
    await job.started;
    job.cancel();
    expect(cancels()).toHaveLength(1);
    channel.onmessage({ type: "progress", phase: "extract" });
    expect(cancels()).toHaveLength(1);
    expect(handlers.onEnd.mock.calls).toEqual([
      [{ outcome: "failed", code: "invalidResponse", detail: null }],
    ]);
  });

  it("rejects a refused start with its code, and a reply with no id", async () => {
    const refused = setup();
    refused.started.reject({ code: "busy" });
    await expect(refused.job.started).rejects.toMatchObject({ code: "busy" });
    const unknown = setup();
    unknown.started.reject("no such command");
    await expect(unknown.job.started).rejects.toMatchObject({
      code: "commandExecutionFailed",
      detail: "no such command",
    });
    const invalid = setup();
    invalid.started.resolve({ id: 3 });
    await expect(invalid.job.started).rejects.toMatchObject({
      code: "invalidResponse",
    });
  });
});

describe("cancelSpeechModelInstall", () => {
  it("names the job, maps a rejection, and refuses another answer than null", async () => {
    const invoke = vi.fn(() => Promise.resolve(null)) as unknown as InvokeFn;
    await cancelSpeechModelInstall(4, { invoke });
    expect(invoke).toHaveBeenCalledWith(BACKEND_COMMANDS.CANCEL_SPEECH_MODEL_INSTALL, {
      jobId: 4,
    });
    const refused = vi
      .fn()
      .mockRejectedValue({ code: "unsupportedTarget" }) as unknown as InvokeFn;
    await expect(
      cancelSpeechModelInstall(4, { invoke: refused }),
    ).rejects.toMatchObject({
      code: "unsupportedTarget",
    });
    const other = vi.fn(() => Promise.resolve(1)) as unknown as InvokeFn;
    await expect(cancelSpeechModelInstall(4, { invoke: other })).rejects.toMatchObject({
      code: "invalidResponse",
    });
  });
});

describe("removeSpeechModel", () => {
  it("calls the command and resolves on null", async () => {
    const invoke = vi.fn(() => Promise.resolve(null)) as unknown as InvokeFn;
    await expect(removeSpeechModel({ invoke })).resolves.toBeUndefined();
    expect(invoke).toHaveBeenCalledWith(
      BACKEND_COMMANDS.REMOVE_SPEECH_MODEL,
      undefined,
    );
  });

  it("rejects with the error of the removal, or invalidResponse", async () => {
    const refused = vi.fn().mockRejectedValue({
      code: "removeFailed",
      detail: "Permission denied",
    }) as unknown as InvokeFn;
    const error = await removeSpeechModel({ invoke: refused }).catch((e: unknown) => e);
    expect(error).toBeInstanceOf(SpeechModelRemoveError);
    expect(error).toMatchObject({ code: "removeFailed", detail: "Permission denied" });
    const busy = vi.fn().mockRejectedValue({ code: "busy" }) as unknown as InvokeFn;
    await expect(removeSpeechModel({ invoke: busy })).rejects.toMatchObject({
      code: "busy",
    });
    const other = vi.fn(() => Promise.resolve({})) as unknown as InvokeFn;
    await expect(removeSpeechModel({ invoke: other })).rejects.toMatchObject({
      code: "invalidResponse",
    });
  });
});
