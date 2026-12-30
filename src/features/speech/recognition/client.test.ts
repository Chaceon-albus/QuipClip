import { describe, expect, it, vi } from "vitest";
import { createPresetDraft } from "@/features/settings/presetDocument";
import { BACKEND_COMMANDS, type InvokeFn } from "@/lib/ipc";
import type { Pts } from "@/types/project";
import {
  INVALID_END_WAIT_MS,
  cancelSpeechRecognition,
  nextRecognitionSequence,
  startSpeechRecognition,
  type RecognitionChannel,
  type RecognitionHandlers,
} from "./client";
import { RecognitionError, type RecognitionScope } from "./types";

const SCOPE: RecognitionScope = {
  sources: [{ id: "a", path: "/media/a.mp4", expectedRevision: { size: 1, mtime: 2 } }],
  pieces: [
    { sourceId: "a", inPts: "0" as Pts, outPts: "9000" as Pts },
    { sourceId: "a", inPts: "18000" as Pts, outPts: "27000" as Pts },
  ],
  segmentCount: 2,
  preset: createPresetDraft("p", "P"),
  streams: "videoAndAudio",
  // Only the page reads it: the request below does not carry it.
  effectiveAudio: { a: { index: 1, codec: "aac", sampleRate: 48000, channels: 2 } },
};

const FINISHED = {
  type: "end",
  status: "finished",
  code: null,
  detail: null,
  cues: [{ startMs: 0, endMs: 900, text: "hello" }],
  starts: [0, 1.04],
  lengthSeconds: 2.08,
};

const CANCELED = {
  type: "end",
  status: "canceled",
  code: null,
  detail: null,
  cues: null,
  starts: null,
  lengthSeconds: null,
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

function setup() {
  const started = deferred<unknown>();
  const calls: { cmd: string; args: Record<string, unknown> | undefined }[] = [];
  const invoke = vi.fn((cmd: string, args?: Record<string, unknown>) => {
    calls.push({ cmd, args });
    if (cmd === BACKEND_COMMANDS.START_SPEECH_RECOGNITION) {
      return started.promise;
    }
    // Tauri gives the unit of Rust as null.
    return Promise.resolve(null);
  }) as unknown as InvokeFn;
  const channel: RecognitionChannel = { onmessage: () => undefined };
  const handlers = {
    onPreparing: vi.fn<RecognitionHandlers["onPreparing"]>(),
    onProgress: vi.fn<RecognitionHandlers["onProgress"]>(),
    onEnd: vi.fn<RecognitionHandlers["onEnd"]>(),
  };
  const job = startSpeechRecognition(SCOPE, "appleSpeech", "en", handlers, {
    invoke,
    createChannel: () => channel,
    now: () => 2_000_000_000,
  });
  const cancels = () =>
    calls.filter((call) => call.cmd === BACKEND_COMMANDS.CANCEL_SPEECH_RECOGNITION);
  return { started, calls, channel, handlers, job, cancels };
}

describe("the recognition client (ADR 085)", () => {
  it("sends the scope, the engine and the language with a rising number and the channel", () => {
    const { calls, channel } = setup();
    expect(calls[0].cmd).toBe(BACKEND_COMMANDS.START_SPEECH_RECOGNITION);
    const request = calls[0].args?.request as Record<string, unknown>;
    expect(request).toMatchObject({
      sources: SCOPE.sources,
      pieces: SCOPE.pieces,
      segmentCount: 2,
      preset: SCOPE.preset,
      streams: "videoAndAudio",
      engine: "appleSpeech",
      language: "en",
    });
    expect(request).not.toHaveProperty("effectiveAudio");
    expect(typeof request.sequence).toBe("number");
    expect(calls[0].args?.channel).toBe(channel);
    expect(nextRecognitionSequence(() => 0)).toBeGreaterThan(
      request.sequence as number,
    );
  });

  it("gives the progress, then the end once, with a start for each piece", async () => {
    const { started, channel, handlers, job } = setup();
    started.resolve({ jobId: 3 });
    await expect(job.started).resolves.toEqual({ jobId: 3 });
    const preparing = { step: "readingAudio", doneSeconds: 3, totalSeconds: 4 };
    channel.onmessage({ type: "preparing", ...preparing });
    expect(handlers.onPreparing.mock.calls).toEqual([[preparing]]);
    expect(handlers.onProgress).not.toHaveBeenCalled();
    channel.onmessage({ type: "progress", doneSeconds: 1, totalSeconds: 2 });
    expect(handlers.onPreparing).toHaveBeenCalledTimes(1);
    channel.onmessage(FINISHED);
    channel.onmessage(FINISHED);
    expect(handlers.onProgress).toHaveBeenCalledWith({
      doneSeconds: 1,
      totalSeconds: 2,
    });
    expect(handlers.onEnd).toHaveBeenCalledTimes(1);
    expect(handlers.onEnd).toHaveBeenCalledWith({
      status: "finished",
      cues: FINISHED.cues,
      starts: [0, 1.04],
      lengthSeconds: 2.08,
    });
  });

  it("holds a cancel until it knows the id of the job", async () => {
    const { started, job, cancels } = setup();
    job.cancel();
    expect(cancels()).toHaveLength(0);
    started.resolve({ jobId: 7 });
    await job.started;
    expect(cancels()).toEqual([
      { cmd: BACKEND_COMMANDS.CANCEL_SPEECH_RECOGNITION, args: { jobId: 7 } },
    ]);
    job.cancel();
    expect(cancels()).toHaveLength(1);
  });

  it("ends early: an end with the starts of another count of pieces cancels the job", async () => {
    const { started, channel, handlers, job, cancels } = setup();
    started.resolve({ jobId: 9 });
    await job.started;
    channel.onmessage({ ...FINISHED, starts: [0] });
    expect(cancels()).toHaveLength(1);
    // Rust still holds its slot, so the end waits for the end of Rust.
    expect(handlers.onEnd).not.toHaveBeenCalled();
    channel.onmessage({ type: "progress", doneSeconds: 1, totalSeconds: 2 });
    expect(handlers.onProgress).not.toHaveBeenCalled();
    channel.onmessage(CANCELED);
    expect(handlers.onEnd).toHaveBeenCalledTimes(1);
    expect(handlers.onEnd).toHaveBeenCalledWith({
      status: "failed",
      code: "invalidResponse",
      detail: null,
    });
  });

  it("cancels a job whose message came before its id, when the id comes", async () => {
    const { started, channel, job, cancels } = setup();
    channel.onmessage({ type: "progress", doneSeconds: 3, totalSeconds: 2 });
    expect(cancels()).toHaveLength(0);
    started.resolve({ jobId: 11 });
    await job.started;
    expect(cancels()).toEqual([
      { cmd: BACKEND_COMMANDS.CANCEL_SPEECH_RECOGNITION, args: { jobId: 11 } },
    ]);
  });

  it("ends a job whose end never comes after a message of the wrong shape", () => {
    vi.useFakeTimers();
    try {
      const { channel, handlers } = setup();
      channel.onmessage("garbage");
      vi.advanceTimersByTime(INVALID_END_WAIT_MS - 1);
      expect(handlers.onEnd).not.toHaveBeenCalled();
      vi.advanceTimersByTime(1);
      expect(handlers.onEnd).toHaveBeenCalledTimes(1);
      expect(handlers.onEnd).toHaveBeenCalledWith({
        status: "failed",
        code: "invalidResponse",
        detail: null,
      });
    } finally {
      vi.useRealTimers();
    }
  });

  it("rejects a refused start with its code, and calls no handler", async () => {
    const { started, handlers, job } = setup();
    started.reject({ code: "engineUnavailable", detail: "the model is not installed" });
    await expect(job.started).rejects.toEqual(
      new RecognitionError("engineUnavailable", "the model is not installed"),
    );
    expect(handlers.onEnd).not.toHaveBeenCalled();
  });

  it("sends the cancel when the id comes after the wait for the end", async () => {
    vi.useFakeTimers();
    try {
      const { started, channel, handlers, job, cancels } = setup();
      channel.onmessage("garbage");
      vi.advanceTimersByTime(INVALID_END_WAIT_MS);
      expect(handlers.onEnd).toHaveBeenCalledTimes(1);
      expect(cancels()).toHaveLength(0);
      started.resolve({ jobId: 13 });
      await expect(job.started).resolves.toEqual({ jobId: 13 });
      expect(cancels()).toEqual([
        { cmd: BACKEND_COMMANDS.CANCEL_SPEECH_RECOGNITION, args: { jobId: 13 } },
      ]);
      expect(handlers.onEnd).toHaveBeenCalledTimes(1);
    } finally {
      vi.useRealTimers();
    }
  });

  it("cancels a job whose reply has the wrong shape, rejects the start and ends it once", async () => {
    const { started, channel, handlers, job, cancels } = setup();
    started.resolve({ jobId: 5, extra: true });
    await expect(job.started).rejects.toEqual(new RecognitionError("invalidResponse"));
    expect(cancels()).toEqual([
      { cmd: BACKEND_COMMANDS.CANCEL_SPEECH_RECOGNITION, args: { jobId: 5 } },
    ]);
    // The messages that come late: no progress, and one end as `invalidResponse`.
    channel.onmessage({
      type: "preparing",
      step: "readingAudio",
      doneSeconds: 1,
      totalSeconds: 2,
    });
    expect(handlers.onPreparing).not.toHaveBeenCalled();
    channel.onmessage({ type: "progress", doneSeconds: 1, totalSeconds: 2 });
    expect(handlers.onProgress).not.toHaveBeenCalled();
    expect(handlers.onEnd).not.toHaveBeenCalled();
    channel.onmessage(FINISHED);
    channel.onmessage(CANCELED);
    expect(handlers.onEnd).toHaveBeenCalledTimes(1);
    expect(handlers.onEnd).toHaveBeenCalledWith({
      status: "failed",
      code: "invalidResponse",
      detail: null,
    });
  });

  it("holds an end that comes before the reply, and gives it after a valid reply", async () => {
    const { started, channel, handlers, job, cancels } = setup();
    channel.onmessage(FINISHED);
    expect(handlers.onEnd).not.toHaveBeenCalled();
    started.resolve({ jobId: 3 });
    await expect(job.started).resolves.toEqual({ jobId: 3 });
    expect(handlers.onEnd).toHaveBeenCalledTimes(1);
    expect(handlers.onEnd).toHaveBeenCalledWith({
      status: "finished",
      cues: FINISHED.cues,
      starts: [0, 1.04],
      lengthSeconds: 2.08,
    });
    // Rust ended the job, so no cancel goes.
    job.cancel();
    expect(cancels()).toHaveLength(0);
  });

  it.each<[string, unknown]>([
    ["a canceled end", CANCELED],
    ["a message of the wrong shape", "garbage"],
    ["a progress message", { type: "progress", doneSeconds: 1, totalSeconds: 2.08 }],
  ])(
    "keeps the first end that waits for a valid reply, and ignores %s after it",
    async (_, later) => {
      const { started, channel, handlers, job, cancels } = setup();
      channel.onmessage(FINISHED);
      channel.onmessage(later);
      started.resolve({ jobId: 3 });
      await expect(job.started).resolves.toEqual({ jobId: 3 });
      expect(handlers.onEnd).toHaveBeenCalledTimes(1);
      expect(handlers.onEnd).toHaveBeenCalledWith({
        status: "finished",
        cues: FINISHED.cues,
        starts: [0, 1.04],
        lengthSeconds: 2.08,
      });
      expect(handlers.onProgress).not.toHaveBeenCalled();
      expect(cancels()).toHaveLength(0);
    },
  );

  it("checks the reply after a held end and a later message: a reply of the wrong shape still gives invalidResponse", async () => {
    const { started, channel, handlers, job, cancels } = setup();
    channel.onmessage(FINISHED);
    channel.onmessage(CANCELED);
    started.resolve({ jobId: 3, extra: true });
    await expect(job.started).rejects.toEqual(new RecognitionError("invalidResponse"));
    expect(handlers.onEnd).toHaveBeenCalledTimes(1);
    expect(handlers.onEnd).toHaveBeenCalledWith({
      status: "failed",
      code: "invalidResponse",
      detail: null,
    });
    expect(cancels()).toHaveLength(0);
  });

  it("ends once with invalidResponse when a valid end came before a reply of the wrong shape", async () => {
    const { started, channel, handlers, job, cancels } = setup();
    channel.onmessage(FINISHED);
    started.resolve({ jobId: 5, extra: true });
    await expect(job.started).rejects.toEqual(new RecognitionError("invalidResponse"));
    expect(handlers.onEnd).toHaveBeenCalledTimes(1);
    expect(handlers.onEnd).toHaveBeenCalledWith({
      status: "failed",
      code: "invalidResponse",
      detail: null,
    });
    // Rust ended the job, so no cancel goes, and a late message changes nothing.
    expect(cancels()).toHaveLength(0);
    channel.onmessage(CANCELED);
    expect(handlers.onEnd).toHaveBeenCalledTimes(1);
    expect(handlers.onProgress).not.toHaveBeenCalled();
  });

  it("drops an end that came before a start that fails, and calls no handler", async () => {
    vi.useFakeTimers();
    try {
      const { started, channel, handlers, job } = setup();
      channel.onmessage("garbage");
      channel.onmessage(FINISHED);
      started.reject({ code: "busy", detail: "another task holds the model" });
      await expect(job.started).rejects.toEqual(
        new RecognitionError("busy", "another task holds the model"),
      );
      channel.onmessage({ type: "progress", doneSeconds: 1, totalSeconds: 2 });
      channel.onmessage(FINISHED);
      vi.advanceTimersByTime(INVALID_END_WAIT_MS);
      expect(handlers.onProgress).not.toHaveBeenCalled();
      expect(handlers.onEnd).not.toHaveBeenCalled();
    } finally {
      vi.useRealTimers();
    }
  });

  it("calls no handler for a message that comes after a start that fails with no end before it", async () => {
    vi.useFakeTimers();
    try {
      const { started, channel, handlers, job } = setup();
      started.reject({ code: "busy", detail: "another task holds the model" });
      await expect(job.started).rejects.toEqual(
        new RecognitionError("busy", "another task holds the model"),
      );
      channel.onmessage({ type: "progress", doneSeconds: 1, totalSeconds: 2 });
      channel.onmessage("garbage");
      vi.advanceTimersByTime(INVALID_END_WAIT_MS);
      channel.onmessage(FINISHED);
      expect(handlers.onProgress).not.toHaveBeenCalled();
      expect(handlers.onEnd).not.toHaveBeenCalled();
    } finally {
      vi.useRealTimers();
    }
  });

  it("ends a job whose reply has the wrong shape and no id after the wait", async () => {
    vi.useFakeTimers();
    try {
      const { started, handlers, job, cancels } = setup();
      started.resolve({ id: 5 });
      await expect(job.started).rejects.toEqual(
        new RecognitionError("invalidResponse"),
      );
      expect(cancels()).toHaveLength(0);
      vi.advanceTimersByTime(INVALID_END_WAIT_MS);
      expect(handlers.onEnd).toHaveBeenCalledTimes(1);
      expect(handlers.onEnd).toHaveBeenCalledWith({
        status: "failed",
        code: "invalidResponse",
        detail: null,
      });
    } finally {
      vi.useRealTimers();
    }
  });

  it("accepts only null as the answer of a cancel", async () => {
    const answering = (answer: unknown) =>
      vi.fn(() => Promise.resolve(answer)) as unknown as InvokeFn;
    await expect(
      cancelSpeechRecognition(1, { invoke: answering(null) }),
    ).resolves.toBeUndefined();
    for (const answer of [undefined, 0, {}, "ok"]) {
      await expect(
        cancelSpeechRecognition(1, { invoke: answering(answer) }),
      ).rejects.toEqual(new RecognitionError("invalidResponse"));
    }
  });

  it("gives the refusal of a cancel as a RecognitionError", async () => {
    // Tauri rejects with the serialized error of Rust, which is no Error.
    const refused = deferred<unknown>();
    refused.reject({ code: "unsupportedTarget" });
    const invoke = vi.fn(() => refused.promise) as unknown as InvokeFn;
    await expect(cancelSpeechRecognition(1, { invoke })).rejects.toEqual(
      new RecognitionError("unsupportedTarget"),
    );
  });
});
