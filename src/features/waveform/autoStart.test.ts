import { describe, expect, it, vi } from "vitest";
import { createStore } from "zustand/vanilla";
import type { AudioStreamOverride } from "@/features/media/audioStream";
import type { ImportMediaResult } from "@/features/media/types";
import type { Clip, Pts } from "@/types/project";
import { startWaveformsOfAudioSources } from "./autoStart";
import type { WaveformHandlers } from "./client";
import { createWaveformController, type WaveformMediaSources } from "./controller";
import { createWaveformDataRegistry } from "./data";
import { createWaveformStore, selectWaveformSource } from "./store";
import {
  NO_WAVEFORM_FLAGS,
  WaveformError,
  type WaveformEnd,
  type WaveformRequest,
} from "./types";

/** The import result of a file with two audio streams, 0 and 1. */
function media(path: string, audioOnly = true): ImportMediaResult {
  return {
    path,
    fileName: path,
    size: 1000,
    mtime: 1,
    probe: {
      formatNames: ["matroska", "webm"],
      formatLongName: null,
      videoCodec: audioOnly ? "" : "h264",
      videoProfile: null,
      pixelFormat: null,
      bitDepth: null,
      width: audioOnly ? 0 : 1920,
      height: audioOnly ? 0 : 1080,
      videoStreamIndex: 0,
      videoTimeBase: { n: 1, d: 1000 },
      videoStartPts: "0" as Pts,
      videoDurationTicks: null,
      approximateDurationSeconds: 100,
      avgFrameRate: null,
      rFrameRate: null,
      reportedFrameCount: null,
      sampleAspectRatio: null,
      rotation: 0,
      videoEndPts: null,
      audio: { index: 0, codec: "aac", sampleRate: 48000, channels: 2 },
      ...(audioOnly ? { audioOnly: true } : {}),
    },
  };
}

/** The real controller and store of the waveform, over a start that the test answers. */
function setup(videos: readonly string[] = []) {
  const jobs: {
    readonly request: WaveformRequest;
    readonly handlers: WaveformHandlers;
    readonly refuse: (error: unknown) => void;
    readonly cancel: ReturnType<typeof vi.fn<() => void>>;
  }[] = [];
  const timeline = createStore<{ clips: readonly Clip[]; replacements: number }>()(
    () => ({ clips: [], replacements: 0 }),
  );
  const sources = createStore<WaveformMediaSources>()(() => ({ sources: {} }));
  const overrides: Record<string, AudioStreamOverride> = {};
  const store = createWaveformStore({ now: () => 0 });
  const controller = createWaveformController({
    start: (request, handlers) => {
      let refuse!: (error: unknown) => void;
      const started = new Promise<never>((_, reject) => {
        refuse = reject;
      });
      const cancel = vi.fn<() => void>();
      jobs.push({ request, handlers, refuse, cancel });
      return { started, cancel, close: vi.fn(), isClosed: () => false };
    },
    mediaStore: sources,
    data: createWaveformDataRegistry(),
    store,
    audioOverrides: () => overrides,
  });
  const stop = startWaveformsOfAudioSources({
    timeline,
    media: sources,
    store,
    controller,
  });
  const settle = () => new Promise<void>((resolve) => setTimeout(resolve, 0));
  /** Gives the media store the files of these sources. */
  const giveFiles = (...ids: string[]) => {
    sources.setState({
      sources: Object.fromEntries(
        ids.map((id) => [id, media(id, !videos.includes(id))]),
      ),
    });
  };
  /** Gives the timeline clips of these sources. */
  const giveClips = (...ids: string[]) => {
    timeline.setState({
      clips: ids.map((sourceId, index) => ({ id: `clip ${index}`, sourceId })),
    });
  };
  return {
    controller,
    giveClips,
    giveFiles,
    overrides,
    settle,
    stop,
    /** Puts clips of these sources on the timeline, as an import or an open does in one step. */
    place: async (...ids: string[]) => {
      giveFiles(...ids);
      giveClips(...ids);
      await settle();
    },
    /** Counts a replacement or a clear of the whole sequence. The clips stay. */
    replace: async () => {
      timeline.setState((state) => ({ replacements: state.replacements + 1 }));
      await settle();
    },
    /** Ends the last job. */
    end: async (end: Partial<WaveformEnd> = {}) => {
      jobs[jobs.length - 1]?.handlers.onEnd({
        status: "complete",
        code: null,
        detail: null,
        bucketCount: 2,
        cached: false,
        flags: NO_WAVEFORM_FLAGS,
        ...end,
      });
      await settle();
    },
    /** Refuses the start of the last job. */
    refuse: async (error: unknown) => {
      jobs[jobs.length - 1]?.refuse(error);
      await settle();
    },
    /** The path and the stream of each job, in the order of their starts. */
    started: () =>
      jobs.map(({ request }) => `${request.path}:${request.audioStreamIndex}`),
    /** The number of cancels of each job. */
    canceled: () => jobs.map(({ cancel }) => cancel.mock.calls.length),
    phase: (id: string) => selectWaveformSource(store.getState(), id).phase,
  };
}

const second: AudioStreamOverride = {
  index: 1,
  codec: "opus",
  sampleRate: 48000,
  channels: 1,
};

describe("startWaveformsOfAudioSources", () => {
  it("starts the waveforms one after another, in the order of the clips", async () => {
    const { end, phase, place, started } = setup();
    await place("a", "b", "a", "c");
    expect(started()).toEqual(["a:0"]);
    await end();
    expect(started()).toEqual(["a:0", "b:0"]);
    // A clip that joins in front of the others is the next one.
    await place("d", "a", "b", "c");
    expect(started()).toHaveLength(2);
    await end();
    await end();
    await end();
    expect(started()).toEqual(["a:0", "b:0", "d:0", "c:0"]);
    expect(["a", "b", "c", "d"].map(phase)).toEqual(Array(4).fill("ready"));
  });

  it("looks when only the clips change, and when only the files change", async () => {
    const first = setup();
    first.giveFiles("a");
    await first.settle();
    expect(first.started()).toEqual([]);
    first.giveClips("a");
    await first.settle();
    expect(first.started()).toEqual(["a:0"]);

    const other = setup();
    other.giveClips("a");
    await other.settle();
    expect(other.started()).toEqual([]);
    other.giveFiles("a");
    await other.settle();
    expect(other.started()).toEqual(["a:0"]);
  });

  it("leaves a video to the menu of its clip", async () => {
    const { canceled, controller, end, phase, place, started } = setup([
      "film",
      "other",
    ]);
    await place("film");
    expect(started()).toEqual([]);
    controller.show("film");
    // The job goes on while a clip has the video.
    await place("other", "film");
    expect(canceled()).toEqual([0]);
    await end();
    expect(phase("film")).toBe("ready");
    expect(started()).toEqual(["film:0"]);
  });

  it("ends the job of a video that no clip uses, and starts it again with the clip", async () => {
    const { canceled, controller, end, giveClips, phase, place, settle, started } =
      setup(["film"]);
    await place("film");
    controller.show("film");
    giveClips();
    await settle();
    expect(canceled()).toEqual([1]);
    await end({ status: "canceled" });
    expect(phase("film")).toBe("idle");
    expect(started()).toEqual(["film:0"]);
    giveClips("film");
    await settle();
    expect(started()).toEqual(["film:0", "film:0"]);

    // The clip can also come back before the job ended.
    giveClips();
    await settle();
    giveClips("film");
    await settle();
    expect(canceled()).toEqual([1, 1]);
    expect(started()).toHaveLength(2);
    await end({ status: "canceled" });
    expect(started()).toHaveLength(3);
    await end();
    expect(phase("film")).toBe("ready");

    // From now on the video waits for the menu again, for example after a change of the stream.
    controller.discard("film");
    await settle();
    expect(phase("film")).toBe("idle");
    expect(started()).toHaveLength(3);
  });

  it("starts each video again whose job ended without its clip", async () => {
    const { controller, end, giveClips, giveFiles, settle, started } = setup([
      "film",
      "other",
    ]);
    giveFiles("film", "other");
    giveClips("film");
    controller.show("film");
    giveClips("other");
    await settle();
    await end({ status: "canceled" });
    controller.show("other");
    giveClips("film");
    await settle();
    await end({ status: "canceled" });
    expect(started()).toEqual(["film:0", "other:0", "film:0"]);
    // The other video waits for its clip, and then for the end of the job that runs.
    giveClips("film", "other");
    await settle();
    expect(started()).toHaveLength(3);
    await end();
    expect(started()).toEqual(["film:0", "other:0", "film:0", "other:0"]);
  });

  it("does not start a video again after a cancel of the user", async () => {
    const { controller, end, giveClips, phase, place, settle, started } = setup([
      "film",
    ]);
    await place("film");
    controller.show("film");
    controller.cancel("film");
    giveClips();
    await settle();
    giveClips("film");
    await end({ status: "canceled" });
    expect(started()).toHaveLength(1);
    expect(phase("film")).toBe("idle");

    // The clip is back, and the user cancels the job that still ends.
    controller.show("film");
    giveClips();
    await settle();
    giveClips("film");
    await settle();
    controller.cancel("film");
    await end({ status: "canceled" });
    expect(started()).toHaveLength(2);
    expect(phase("film")).toBe("idle");
  });

  it("does not start a video again when its job ended for another reason", async () => {
    const { controller, end, giveClips, phase, place, settle, started } = setup([
      "film",
    ]);
    await place("film");
    // A change of the stream ends the job, and then the clip goes and comes back.
    controller.show("film");
    controller.discard("film");
    giveClips();
    await settle();
    giveClips("film");
    await end({ status: "canceled" });
    expect(started()).toHaveLength(1);
    expect(phase("film")).toBe("idle");

    // The stream changes while the job ends, and after its end.
    for (const endsFirst of [false, true]) {
      const count = started().length;
      controller.show("film");
      giveClips();
      await settle();
      if (endsFirst) {
        await end({ status: "canceled" });
      }
      controller.discard("film");
      giveClips("film");
      await settle();
      if (!endsFirst) {
        await end({ status: "canceled" });
      }
      expect(started()).toHaveLength(count + 1);
      expect(phase("film")).toBe("idle");
    }
  });

  it("ends the job of an audio source that no clip uses, and takes the next one", async () => {
    const { canceled, end, giveClips, giveFiles, settle, started } = setup();
    giveFiles("a", "b");
    giveClips("a", "a");
    await settle();
    giveClips("b", "a");
    await settle();
    expect(canceled()).toEqual([0]);
    giveClips("b");
    await settle();
    expect(canceled()).toEqual([1]);
    expect(started()).toEqual(["a:0"]);
    await end({ status: "canceled" });
    expect(started()).toEqual(["a:0", "b:0"]);
  });

  it("looks at the end of the step that changes the timeline", async () => {
    const { overrides, place, started } = setup();
    const placed = place("a");
    // The open of a project sets the audio streams behind the clips, in the same step.
    overrides.a = second;
    await placed;
    expect(started()).toEqual(["a:1"]);
  });

  it("does not start again after a hide or a cancel, until the menu starts it", async () => {
    const { controller, end, phase, place, settle, started } = setup();
    await place("a", "b");
    controller.cancel("a");
    await end({ status: "canceled" });
    // The next clip has its turn.
    expect(started()).toEqual(["a:0", "b:0"]);
    await end();
    controller.hide("b");
    await place("b", "a");
    expect(started()).toHaveLength(2);
    expect([phase("a"), phase("b")]).toEqual(["idle", "idle"]);

    controller.show("a");
    await end();
    expect(started()).toEqual(["a:0", "b:0", "a:0"]);
    // From now on it follows the audio stream again.
    controller.discard("a");
    await settle();
    expect(started()).toHaveLength(4);
  });

  it("does not start again after a failure", async () => {
    const { end, phase, place, refuse, started } = setup();
    await place("a", "b");
    await end({ status: "failed", code: "decodeFailed" });
    await refuse(new WaveformError("ffmpegNotFound"));
    await place("b", "a");
    expect(started()).toEqual(["a:0", "b:0"]);
    expect([phase("a"), phase("b")]).toEqual(["failed", "failed"]);
  });

  it("tries a file that failed again when the sequence is replaced", async () => {
    const { controller, end, phase, place, replace, started } = setup(["film"]);
    await place("film", "a", "b", "c");
    await end({ status: "failed", code: "readFailed" });
    await end();
    controller.hide("b");
    await end({ status: "failed", code: "decodeFailed" });
    controller.show("film");
    await end({ status: "failed", code: "readFailed" });
    expect(started()).toEqual(["a:0", "b:0", "c:0", "film:0"]);

    // Also when all the clips are the same. The failure of a video stays, as the menu shows it.
    await replace();
    await end();
    await end({ status: "failed", code: "decodeFailed" });
    expect(started().slice(4)).toEqual(["a:0", "c:0"]);
    expect(["film", "a", "b", "c"].map(phase)).toEqual([
      "failed",
      "ready",
      "idle",
      "failed",
    ]);
    // Each replacement gives one try.
    await place("film", "c", "a", "b");
    expect(started()).toHaveLength(6);
  });

  it("does not start again after a cancel that Rust made by itself", async () => {
    const { end, place, started } = setup();
    await place("a");
    await end({ status: "canceled" });
    await place("a", "a");
    expect(started()).toEqual(["a:0"]);
  });

  it("starts again for another audio stream", async () => {
    const { controller, end, overrides, phase, place, settle, started } = setup();
    await place("a");
    // While the job runs: the new job waits for the end of the old one.
    overrides.a = second;
    controller.discard("a");
    await settle();
    expect(started()).toEqual(["a:0"]);
    await end({ status: "canceled" });
    expect(started()).toEqual(["a:0", "a:1"]);
    // While the envelope shows, and after a failure.
    await end();
    delete overrides.a;
    controller.discard("a");
    await settle();
    expect(started()).toEqual(["a:0", "a:1", "a:0"]);
    await end({ status: "failed", code: "readFailed" });
    controller.discard("a");
    await settle();
    expect(started()).toHaveLength(4);
    expect(phase("a")).toBe("running");
  });

  it("keeps the choice of the user for another audio stream", async () => {
    const { controller, end, place, settle, started } = setup();
    await place("a", "b");
    await end();
    controller.hide("a");
    controller.discard("a");
    // The user cancels the job while it still ends for the change of the stream.
    controller.discard("b");
    controller.cancel("b");
    await end({ status: "canceled" });
    await settle();
    expect(started()).toEqual(["a:0", "b:0"]);
  });

  it("starts nothing more after its stop", async () => {
    const { end, place, started, stop } = setup();
    await place("a", "b");
    stop();
    await end();
    await place("b");
    expect(started()).toEqual(["a:0"]);

    // Also not in the look that already waits.
    const other = setup();
    const placed = other.place("a");
    other.stop();
    await placed;
    expect(other.started()).toEqual([]);
  });
});
