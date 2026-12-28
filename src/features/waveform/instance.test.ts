/**
 * The envelopes of the page over the stores of the page: a source that leaves the media store, a
 * change of its audio stream, and the start of the next envelope (ADR 056, ADR 070, ADR 109).
 */

import { beforeEach, describe, expect, it, vi } from "vitest";
import { audioOverrideStore } from "@/features/media/audioOverrideStore";
import {
  overrideOfStream,
  type AudioStreamOverride,
} from "@/features/media/audioStream";
import { toSequenceSource } from "@/features/media/sequenceSource";
import { mediaStore } from "@/features/media/store";
import type { ImportMediaResult, ListedAudioStream } from "@/features/media/types";
import type { SequenceSource } from "@/features/timeline/sequence";
import { timelineStore } from "@/features/timeline/store";
import type { Pts, TickCount } from "@/types/project";
import type { WaveformHandlers, WaveformJob } from "./client";
import { waveformController } from "./instance";
import { selectWaveformSource, waveformStore } from "./store";
import { NO_WAVEFORM_FLAGS, type WaveformEnd, type WaveformRequest } from "./types";

interface StartedJob {
  readonly request: WaveformRequest;
  readonly handlers: WaveformHandlers;
  readonly cancel: () => void;
}

const { jobs, startWaveform } = vi.hoisted(() => {
  const jobs: StartedJob[] = [];
  return {
    jobs,
    startWaveform: (
      request: WaveformRequest,
      handlers: WaveformHandlers,
    ): WaveformJob => {
      const cancel = vi.fn();
      jobs.push({ request, handlers, cancel });
      return {
        started: new Promise(() => undefined),
        cancel,
        close: vi.fn(),
        isClosed: () => false,
      };
    },
  };
});

vi.mock("./client", () => ({ startWaveform }));

/** The audio streams of each file. The first one is the default. */
const STREAMS: ListedAudioStream[] = [
  {
    index: 0,
    codec: "aac",
    sampleRate: 48000,
    channels: 2,
    default: true,
    language: null,
    title: null,
  },
  {
    index: 1,
    codec: "opus",
    sampleRate: 48000,
    channels: 1,
    default: false,
    language: null,
    title: null,
  },
];
const SECOND = overrideOfStream(STREAMS[1]);

/** An audio file. */
function recording(path: string): ImportMediaResult {
  return {
    path,
    fileName: path,
    size: 1000,
    mtime: 1,
    probe: {
      formatNames: ["matroska", "webm"],
      formatLongName: null,
      videoCodec: "",
      videoProfile: null,
      pixelFormat: null,
      bitDepth: null,
      width: 0,
      height: 0,
      videoStreamIndex: 0,
      videoTimeBase: { n: 1, d: 1000 },
      videoStartPts: "0" as Pts,
      videoDurationTicks: "100000" as TickCount,
      approximateDurationSeconds: 100,
      avgFrameRate: { n: 100, d: 1 },
      rFrameRate: { n: 100, d: 1 },
      reportedFrameCount: null,
      sampleAspectRatio: null,
      rotation: 0,
      videoEndPts: "100000" as Pts,
      audio: overrideOfStream(STREAMS[0]),
      audioStreams: STREAMS,
      audioOnly: true,
    },
  };
}

const settle = () => new Promise<void>((resolve) => setTimeout(resolve, 0));

function sourceOf(file: ImportMediaResult): SequenceSource {
  const source = toSequenceSource(file);
  if (source === null) {
    throw new Error("the file gives no source");
  }
  return source;
}

const idOf = (path: string) => sourceOf(recording(path)).id;

/**
 * Opens a project with these files, one clip each, in one step, as `openStep.ts` does. `overrides`
 * has the audio stream that the user chose for a file, by its path.
 */
async function open(
  paths: readonly string[],
  overrides: Readonly<Record<string, AudioStreamOverride>> = {},
): Promise<void> {
  const files = paths.map(recording);
  const sources = files.map(sourceOf);
  mediaStore
    .getState()
    .replaceSources(
      Object.fromEntries(files.map((file) => [sourceOf(file).id, file])),
      files[0] ?? null,
    );
  const loaded = timelineStore.getState().loadSequence(
    sources.map(({ id }) => ({ id: `clip of ${id}`, sourceId: id })),
    sources,
    [],
  );
  expect(loaded.ok).toBe(true);
  audioOverrideStore
    .getState()
    .replaceOverrides(
      Object.fromEntries(
        Object.entries(overrides).map(([path, chosen]) => [idOf(path), chosen]),
      ),
    );
  await settle();
}

/** Ends the last job. */
async function end(outcome: Partial<WaveformEnd> = {}): Promise<void> {
  jobs[jobs.length - 1]?.handlers.onEnd({
    status: "complete",
    code: null,
    detail: null,
    bucketCount: 2,
    cached: false,
    flags: NO_WAVEFORM_FLAGS,
    ...outcome,
  });
  await settle();
}

/** The path and the stream of each job, in the order of their starts. */
const started = () =>
  jobs.map(({ request }) => `${request.path}:${request.audioStreamIndex}`);
const phase = (path: string) =>
  selectWaveformSource(waveformStore.getState(), idOf(path)).phase;

describe("the envelopes of the page", () => {
  let count = 0;
  let a = "";
  let b = "";

  beforeEach(async () => {
    // The page keeps a choice of the user, so each test has files of its own.
    count += 1;
    a = `/${count}/a.mka`;
    b = `/${count}/b.mka`;
    await open([]);
    if (waveformStore.getState().runningSourceId !== null) {
      await end({ status: "canceled" });
    }
    jobs.length = 0;
  });

  it("tries a file that failed again at each open and after a clear", async () => {
    await open([a]);
    await end({ status: "failed", code: "readFailed" });
    // An edit and its Undo do not try it again.
    timelineStore.getState().removeClip(0);
    timelineStore.getState().undo();
    await settle();
    expect(phase(a)).toBe("failed");
    expect(started()).toEqual([`${a}:0`]);

    // The same project, another project with the file, and the file after another project.
    const failsAgain = async () => {
      expect(started().slice(-1)).toEqual([`${a}:0`]);
      expect(phase(a)).toBe("running");
      await end({ status: "failed", code: "readFailed" });
    };
    await open([a]);
    await failsAgain();
    await open([b, a]);
    await end();
    await failsAgain();
    await open([b]);
    await open([a]);
    await failsAgain();
    timelineStore.getState().clearTimeline();
    timelineStore.getState().undo();
    await settle();
    await failsAgain();
    expect(started()).toEqual([
      ...[`${a}:0`, `${a}:0`],
      ...[`${b}:0`, `${a}:0`],
      ...[`${a}:0`, `${a}:0`],
    ]);
  });

  it("reads the stream that the project has, once", async () => {
    await open([a, b]);
    await end({ status: "failed", code: "decodeFailed" });
    await end();
    // `a` failed, and `b` is ready.
    await open([a, b], { [a]: SECOND, [b]: SECOND });
    await end();
    await end();
    expect(started()).toEqual([`${a}:0`, `${b}:0`, `${a}:1`, `${b}:1`]);
    // Each envelope of a stream that stays the same stays too.
    await open([b, a], { [a]: SECOND, [b]: SECOND });
    expect(started()).toHaveLength(4);
    expect([phase(a), phase(b)]).toEqual(["ready", "ready"]);
    // A job that runs goes on, unless the open changes its stream.
    await open([a], {});
    await open([a, b], {});
    expect(jobs[4]?.cancel).not.toHaveBeenCalled();
    await open([a], { [a]: SECOND });
    expect(jobs[4]?.cancel).toHaveBeenCalledTimes(1);
    await end({ status: "canceled" });
    expect(started().slice(4)).toEqual([`${a}:0`, `${a}:1`]);
  });

  it("keeps the choice of the user over the open of a project", async () => {
    await open([a]);
    await end();
    waveformController.hide(idOf(a));
    await open([a]);
    await open([b]);
    waveformController.cancel(idOf(b));
    await end({ status: "canceled" });
    await open([a, b]);
    expect(started()).toEqual([`${a}:0`, `${b}:0`]);
    expect([phase(a), phase(b)]).toEqual(["idle", "idle"]);
  });

  it("starts the job of the new stream after a failure, and none after a hide", async () => {
    await open([a]);
    await end({ status: "failed", code: "decodeFailed" });
    audioOverrideStore.getState().replaceOverrides({ [idOf(a)]: SECOND });
    await settle();
    expect(started()).toEqual([`${a}:0`, `${a}:1`]);
    await end();
    waveformController.hide(idOf(a));
    audioOverrideStore.getState().replaceOverrides({});
    await settle();
    expect(started()).toHaveLength(2);
    expect(phase(a)).toBe("idle");
  });

  it("waits for the end of a job whose source left the page", async () => {
    await open([a]);
    await open([b]);
    expect(jobs[0]?.cancel).toHaveBeenCalledTimes(1);
    expect(started()).toEqual([`${a}:0`]);
    await end({ status: "canceled" });
    expect(started()).toEqual([`${a}:0`, `${b}:0`]);
    // That cancel was no choice of the user.
    await end();
    await open([a]);
    expect(started()).toEqual([`${a}:0`, `${b}:0`, `${a}:0`]);
  });

  it("ends the job of a file with no clip, and starts it again after an Undo", async () => {
    await open([a]);
    timelineStore.getState().clearTimeline();
    await settle();
    expect(jobs[0]?.cancel).toHaveBeenCalledTimes(1);
    await end({ status: "canceled" });
    expect(started()).toEqual([`${a}:0`]);
    timelineStore.getState().undo();
    await settle();
    expect(started()).toEqual([`${a}:0`, `${a}:0`]);
    expect(phase(a)).toBe("running");
  });
});
