import { afterEach, describe, expect, it, vi } from "vitest";
import { createWebAudioOutput } from "./webAudio";

/** The part of an `AudioContext` that the output uses, with a state that a test sets. */
class FakeAudioContext {
  static last: FakeAudioContext | null = null;
  state = "running";
  resumes = 0;
  currentTime = 0;
  destination = {};
  constructor() {
    FakeAudioContext.last = this;
  }
  createGain() {
    return { gain: { value: 1 }, connect: () => undefined };
  }
  createBuffer(_channels: number, length: number) {
    return { length, copyToChannel: () => undefined };
  }
  createBufferSource() {
    return {
      buffer: null as unknown,
      connect: () => undefined,
      start: () => undefined,
      stop: () => undefined,
    };
  }
  resume() {
    this.resumes++;
    return Promise.resolve();
  }
  close() {
    return Promise.resolve();
  }
}

function contextOf(): FakeAudioContext {
  const context = FakeAudioContext.last;
  if (context === null) {
    throw new Error("no context");
  }
  return context;
}

describe("createWebAudioOutput", () => {
  afterEach(() => {
    vi.unstubAllGlobals();
    FakeAudioContext.last = null;
  });

  it("resumes a suspended or an interrupted context, and leaves a running one", () => {
    vi.stubGlobal("AudioContext", FakeAudioContext);
    const output = createWebAudioOutput(1);
    const context = contextOf();

    output.resume();
    output.play(new Float32Array(4), 0);
    expect(context.resumes).toBe(0);

    context.state = "suspended";
    output.resume();
    output.play(new Float32Array(4), 0);
    expect(context.resumes).toBe(2);

    // WebKit gives this state when the system takes the audio away (ADR 064).
    context.state = "interrupted";
    output.resume();
    output.play(new Float32Array(4), 0);
    expect(context.resumes).toBe(4);

    context.state = "closed";
    output.resume();
    expect(context.resumes).toBe(4);
  });

  it("reports the state of its context at the start and at each change (ADR 077)", () => {
    vi.stubGlobal("AudioContext", FakeAudioContext);
    const states: string[] = [];
    createWebAudioOutput(1, (state) => states.push(state));
    const context = contextOf() as FakeAudioContext & { onstatechange?: () => void };
    context.state = "interrupted";
    context.onstatechange?.();
    context.state = "running";
    context.onstatechange?.();
    expect(states).toEqual(["running", "interrupted", "running"]);
  });
});
