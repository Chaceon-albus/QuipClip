/** Fakes for the tests of the audio player (ADR 109). */

import type { MseFailure } from "@/features/playback/mse/controller";
import {
  PreviewWindowError,
  type PreviewWindowErrorCode,
  type WindowEnd,
  type WindowListener,
  type WindowOpened,
  type WindowSession,
} from "@/features/playback/mse/windowClient";
import type { AudioOutput, AudioVoice } from "./audioOutput";
import type { PcmChannels } from "./pcmWindows";

const END: WindowEnd = {
  status: "complete",
  reachedEnd: false,
  next: null,
  bytesRead: 0,
  nonMonotonic: false,
  damaged: false,
  detail: null,
};

/** A window that a test feeds. */
export class FakeWindow implements WindowSession {
  private closed = false;
  acknowledged = 0;
  readonly opened: Promise<WindowOpened>;
  private refuse: (error: unknown) => void = () => undefined;

  constructor(
    readonly sample: number,
    readonly channels: number,
    private readonly listener: WindowListener,
  ) {
    this.opened = new Promise((_, reject) => {
      this.refuse = reject;
    });
  }

  ack = (bytes: number): void => {
    this.acknowledged += bytes;
  };
  close = (): void => {
    this.closed = true;
  };
  isClosed = (): boolean => this.closed;

  /** Sends samples whose value is `value(sample)`, and its negative in the second channel. */
  send(from: number, count: number, value: (sample: number) => number): void {
    this.bytes(pcmOf(from, count, this.channels, value));
  }
  bytes(bytes: Uint8Array<ArrayBuffer>): void {
    this.listener.onChunk(bytes);
  }
  end(end: Partial<WindowEnd> = {}): void {
    this.listener.onEnd({ ...END, ...end });
  }
  async refuseWith(code: PreviewWindowErrorCode, detail?: string): Promise<void> {
    this.refuse(new PreviewWindowError(code, detail ?? null));
    await settle();
  }
}

/** Lets the microtasks run. */
export async function settle(): Promise<void> {
  for (let turn = 0; turn < 10; turn++) {
    await Promise.resolve();
  }
}

export function pcmOf(
  from: number,
  count: number,
  channels: number,
  value: (sample: number) => number,
): Uint8Array<ArrayBuffer> {
  const view = new DataView(new ArrayBuffer(count * channels * 4));
  for (let index = 0; index < count; index++) {
    for (let channel = 0; channel < channels; channel++) {
      const sample = value(from + index) * (channel === 0 ? 1 : -1);
      view.setFloat32((index * channels + channel) * 4, sample, true);
    }
  }
  return new Uint8Array(view.buffer);
}

export class FakeWindows {
  readonly opened: FakeWindow[] = [];
  readonly failures: MseFailure[] = [];
  changes = 0;
  constructor(readonly channels: 1 | 2) {}
  open = (sample: number, listener: WindowListener): WindowSession => {
    const window = new FakeWindow(sample, this.channels, listener);
    this.opened.push(window);
    return window;
  };
  last(): FakeWindow {
    const window = this.opened[this.opened.length - 1];
    if (window === undefined) {
      throw new Error("no window");
    }
    return window;
  }
}

class FakeVoice implements AudioVoice {
  at = 0;
  /** The first frame that a stop leaves silent. */
  stoppedAt: number | null = null;
  constructor(
    private readonly output: FakeOutput,
    readonly samples: PcmChannels,
    readonly onEnded: () => void,
  ) {}
  start = (at: number): void => {
    if (at < this.output.frame) {
      throw new Error("The sound starts in the past.");
    }
    this.at = at;
    this.output.voices.push(this);
  };
  stop = (): void => {
    if (!this.output.voices.includes(this)) {
      throw new Error("The sound did not start.");
    }
    this.stoppedAt ??= this.output.frame;
  };
  end(): number {
    return this.at + this.samples[0].length;
  }
}

/** An output whose clock a test moves. */
export class FakeOutput implements AudioOutput {
  /** The frame of the clock at the start. */
  readonly opened = 100_000;
  frame = this.opened;
  delay = 0;
  /** The frames that pass while the page copies one sound. */
  busy = 0;
  gain: number;
  resumes = 0;
  isClosed = false;
  readonly voices: FakeVoice[] = [];
  constructor(
    level: number,
    readonly onStateChange: () => void,
  ) {
    this.gain = level;
  }
  now = (): number => this.frame;
  latency = (): number => this.delay;
  prepare = (samples: PcmChannels, onEnded: () => void): AudioVoice => {
    this.frame += this.busy;
    return new FakeVoice(this, samples, onEnded);
  };
  resume = (): void => {
    this.resumes++;
  };
  setGain = (value: number): void => {
    this.gain = value;
  };
  close = (): void => {
    this.isClosed = true;
  };

  private readonly ended = new Set<FakeVoice>();

  /** Moves the clock, and ends each voice at its time. */
  advance(frames: number): void {
    const target = this.frame + frames;
    for (;;) {
      const next = this.voices
        .filter((voice) => voice.stoppedAt === null && !this.ended.has(voice))
        .sort((a, b) => a.end() - b.end())[0];
      if (next === undefined || next.end() > target) {
        break;
      }
      this.frame = Math.max(this.frame, next.end());
      this.ended.add(next);
      next.onEnded();
    }
    // A copy in `onEnded` can take longer than the rest of this time.
    this.frame = Math.max(this.frame, target);
  }

  /** The sound that the output gave from the frame `from`, the first channel, with silence as 0. */
  heard(from: number, count: number): Float32Array {
    const sound = new Float32Array(count);
    for (const voice of this.voices) {
      const end = Math.min(voice.end(), voice.stoppedAt ?? Infinity);
      const first = Math.max(from, voice.at);
      for (let frame = first; frame < Math.min(end, from + count); frame++) {
        sound[frame - from] += voice.samples[0][frame - voice.at];
      }
    }
    return sound;
  }
}
