import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { createAudioOutput as CreateAudioOutput } from "./audioOutput";

/** A node that plays one buffer. */
class FakeNode {
  buffer: unknown = null;
  onended: (() => void) | null = null;
  readonly starts: number[] = [];
  stops = 0;
  isConnected = false;
  connect = (): void => {
    this.isConnected = true;
  };
  disconnect = (): void => {
    this.isConnected = false;
  };
  start = (when: number): void => {
    this.starts.push(when);
  };
  stop = (): void => {
    this.stops++;
  };
}

/** The part of an `AudioContext` that the output uses. */
class FakeAudioContext {
  static made: FakeAudioContext[] = [];
  state = "running";
  currentTime = 0;
  baseLatency: number | undefined = undefined;
  outputLatency: number | undefined = undefined;
  resumes = 0;
  readonly destination = {};
  readonly nodes: FakeNode[] = [];
  readonly gains: { gain: { value: number }; isConnected: boolean }[] = [];
  readonly listeners = new Set<() => void>();
  constructor(readonly options: AudioContextOptions) {
    FakeAudioContext.made.push(this);
  }
  createGain = () => {
    const gain = {
      gain: { value: 1 },
      isConnected: false,
      connect: () => {
        gain.isConnected = true;
      },
      disconnect: () => {
        gain.isConnected = false;
      },
    };
    this.gains.push(gain);
    return gain;
  };
  createBuffer = (channels: number, length: number, rate: number) => {
    const data: Float32Array[] = [];
    return {
      channels,
      length,
      rate,
      data,
      copyToChannel: (samples: Float32Array, channel: number) => {
        data[channel] = samples.slice();
      },
    };
  };
  createBufferSource = () => {
    const node = new FakeNode();
    this.nodes.push(node);
    return node;
  };
  addEventListener = (_type: string, listener: () => void): void => {
    this.listeners.add(listener);
  };
  removeEventListener = (_type: string, listener: () => void): void => {
    this.listeners.delete(listener);
  };
  resume = (): Promise<void> => {
    this.resumes++;
    return Promise.resolve();
  };
}

describe("createAudioOutput", () => {
  let createAudioOutput: typeof CreateAudioOutput;

  beforeEach(async () => {
    FakeAudioContext.made = [];
    vi.stubGlobal("AudioContext", FakeAudioContext);
    // The module keeps its context.
    vi.resetModules();
    ({ createAudioOutput } = await import("./audioOutput"));
  });
  afterEach(() => {
    vi.unstubAllGlobals();
  });

  it("gives all players one context at the rate of the PCM", () => {
    const first = createAudioOutput(0.5, () => undefined);
    const second = createAudioOutput(1, () => undefined);
    expect(FakeAudioContext.made).toHaveLength(1);
    const [context] = FakeAudioContext.made;
    expect(context.options).toEqual({ sampleRate: 48_000 });
    expect(context.gains.map(({ gain }) => gain.value)).toEqual([0.5, 1]);
    first.setGain(0);
    first.close();
    expect(context.gains.map(({ gain }) => gain.value)).toEqual([0, 1]);
    expect(context.gains.map(({ isConnected }) => isConnected)).toEqual([false, true]);
    expect(context.listeners.size).toBe(1);
    second.close();
    expect(context.listeners.size).toBe(0);
  });

  it("plays samples at a frame of the context", () => {
    const output = createAudioOutput(1, () => undefined);
    const [context] = FakeAudioContext.made;
    context.currentTime = 48_128 / 48_000;
    expect(output.now()).toBe(48_128);
    let ends = 0;
    // Each sample has a value of its own, so the test finds a sample or a channel in another place.
    const left = Float32Array.from({ length: 10 }, (_, index) => (index + 1) / 16);
    const right = left.map((value) => -value / 2);
    const voice = output.prepare([left, right], () => {
      ends++;
    });
    const [node] = context.nodes;
    expect(node.starts).toEqual([]);
    voice.start(48_960);
    expect(node.starts).toEqual([1.02]);
    expect(node.isConnected).toBe(true);
    expect(node.buffer).toMatchObject({ channels: 2, length: 10, rate: 48_000 });
    expect(node.buffer).toMatchObject({ data: [left, right] });
    node.onended?.();
    expect(ends).toBe(1);
    // Web Audio also sends the event behind a stop.
    voice.stop();
    expect(node.onended).toBeNull();
    expect(node.stops).toBe(1);
    expect(node.isConnected).toBe(false);
  });

  it("gives the latency that the web view reports", () => {
    const output = createAudioOutput(1, () => undefined);
    const [context] = FakeAudioContext.made;
    expect(output.latency()).toBe(0);
    context.baseLatency = 256 / 48_000;
    expect(output.latency()).toBe(256);
    context.outputLatency = 0.008;
    expect(output.latency()).toBe(640);
    context.outputLatency = Number.NaN;
    expect(output.latency()).toBe(256);
  });

  it("resumes a context that does not run", () => {
    const output = createAudioOutput(1, () => undefined);
    const [context] = FakeAudioContext.made;
    output.resume();
    expect(context.resumes).toBe(0);
    for (const state of ["suspended", "interrupted"]) {
      context.state = state;
      output.resume();
    }
    expect(context.resumes).toBe(2);
  });
});
