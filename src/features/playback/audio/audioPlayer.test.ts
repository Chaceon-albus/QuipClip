import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { MseFailure } from "@/features/playback/mse/controller";
import type { Pts, Rational, TickCount } from "@/types/project";
import {
  createAudioPlayer,
  LOAD_AHEAD_SAMPLES,
  REST_MILLISECONDS,
  RUN_LEAD_FRAMES,
  START_SAMPLES,
  type AudioPlayer,
  type AudioPlayerEvent,
} from "./audioPlayer";
import { createAudioTimeline } from "./audioTimeline";
import { createPcmWindows, WINDOW_SAMPLES } from "./pcmWindows";
import { FakeOutput, FakeWindows, settle, type FakeWindow } from "./testSupport";

const RATE = 48_000;
const EVENTS: readonly AudioPlayerEvent[] = [
  "loadedmetadata",
  "durationchange",
  "seeking",
  "seeked",
  "timeupdate",
  "play",
  "playing",
  "waiting",
  "pause",
  "ended",
];

/**
 * The value of each sample of the source, so a test can find a sample in the sound. The prime number
 * makes two chunks, and two windows, different.
 */
const PERIOD = 1009;
const valueOf = (sample: number): number => ((sample % PERIOD) + 1) / (PERIOD + 1);

interface SetupOptions {
  readonly timeBase?: Rational;
  readonly startPts?: string;
  readonly ticks?: string;
  /** The web view gives no `AudioContext`. */
  readonly hasNoOutput?: boolean;
}

class Page {
  readonly fake = new FakeWindows(1);
  readonly log: string[] = [];
  readonly steps: number[] = [];
  readonly failures: MseFailure[] = [];
  out: Pts | null = null;
  outs = 0;
  onStep: () => void = () => undefined;
  /** What the store does at the Out. */
  onOut: () => void = () => {
    this.player.pause();
  };
  output: FakeOutput | null = null;
  /** The samples that each window has. */
  private readonly sent = new Map<FakeWindow, number>();
  private frames: (() => void)[] = [];
  readonly player: AudioPlayer;

  constructor(options: SetupOptions = {}) {
    const timeline = createAudioTimeline({
      videoStartPts: (options.startPts ?? "0") as Pts,
      videoTimeBase: options.timeBase ?? { n: 1, d: RATE },
      videoDurationTicks: (options.ticks ?? String(60 * RATE)) as TickCount,
    });
    if (timeline === null) {
      throw new Error("no timeline");
    }
    this.player = createAudioPlayer({
      timeline,
      level: 0.5,
      createWindows: (events) =>
        createPcmWindows({ channels: 1, open: this.fake.open, ...events }),
      createOutput: (level, onStateChange) => {
        if (options.hasNoOutput === true) {
          throw new Error("no device");
        }
        this.output = new FakeOutput(level, onStateChange);
        return this.output;
      },
      requestFrame: (callback) => this.frames.push(callback),
      cancelFrame: () => {
        this.frames = [];
      },
      readOut: () => this.out,
      onOut: () => {
        this.outs++;
        this.onOut();
      },
      onStep: (mediaTime) => {
        this.steps.push(mediaTime);
        this.log.push(`step ${mediaTime}`);
        this.onStep();
      },
      onFailure: (failure) => {
        this.failures.push(failure);
        this.log.push("failure");
      },
    });
    for (const type of EVENTS) {
      this.player.addEventListener(type, () => {
        this.log.push(type);
      });
    }
  }

  get sound(): FakeOutput {
    if (this.output === null) {
      throw new Error("no output");
    }
    return this.output;
  }
  lastStep(): number {
    return this.steps[this.steps.length - 1];
  }
  takeLog(): string[] {
    return this.log.splice(0);
  }
  count(entry: string): number {
    return this.log.filter((found) => found === entry).length;
  }
  waitsForFrame(): boolean {
    return this.frames.length > 0;
  }
  /** Runs one animation frame. A hidden window runs none. */
  draw(): void {
    this.frames.splice(0).forEach((callback) => {
      callback();
    });
  }
  /** Sends `count` samples of the last window, behind those that it has. */
  send(count: number): void {
    const window = this.fake.last();
    const sent = this.sent.get(window) ?? 0;
    this.sent.set(window, sent + count);
    window.send(window.sample + sent, count, valueOf);
  }
  /** Sends the whole last window. The player can open the next one before this window ends. */
  fill(): void {
    const window = this.fake.last();
    this.send(WINDOW_SAMPLES + 24_000);
    window.end();
  }
}

/** A page whose player is ready, with an empty log. */
async function ready(options?: SetupOptions): Promise<Page> {
  const page = new Page(options);
  await settle();
  page.takeLog();
  page.steps.length = 0;
  return page;
}

/** A page whose player plays from the start of the source with the first window complete. */
async function playing(options?: SetupOptions): Promise<Page> {
  const page = await ready(options);
  void page.player.play();
  await settle();
  page.fill();
  page.takeLog();
  page.steps.length = 0;
  return page;
}

/** The sound from the frame `from` has the samples of the source from `sample`, with no gap. */
function expectSound(page: Page, from: number, sample: number, count: number): void {
  const heard = page.sound.heard(from, count);
  const wrong = heard.findIndex(
    (value, index) =>
      Math.round(value * (PERIOD + 1)) - 1 !== (sample + index) % PERIOD,
  );
  expect(wrong, `sample ${wrong} of ${count} is wrong`).toBe(-1);
}

function expectSilence(page: Page, from: number, count: number): void {
  expect(page.sound.heard(from, count).every((value) => value === 0)).toBe(true);
}

describe("createAudioPlayer", () => {
  beforeEach(() => {
    vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout"] });
  });
  afterEach(() => {
    vi.useRealTimers();
  });

  it("gets ready behind its creation, and reports the first step", async () => {
    const page = new Page();
    expect(page.player.readyState).toBe(0);
    expect(page.log).toEqual([]);
    await settle();
    expect(page.log).toEqual(["durationchange", "loadedmetadata", "step 0"]);
    expect(page.player.readyState).toBe(4);
    expect(page.player.duration).toBe(60);
    expect(page.player.currentTime).toBe(0);
    expect(page.player.paused).toBe(true);
    expect(page.player.ended).toBe(false);
  });

  it("ends a seek with no wait for data, and reports its step", async () => {
    const page = await ready();
    page.player.currentTime = 1.239;
    expect(page.player.seeking).toBe(true);
    expect(page.player.currentTime).toBe(1.239);
    expect(page.log).toEqual([]);
    await settle();
    expect(page.takeLog()).toEqual(["seeking", "step 1.23", "timeupdate", "seeked"]);
    expect(page.player.seeking).toBe(false);
    expect(page.fake.opened).toHaveLength(0);

    // Each seek reports its step, also the step of the seek before it.
    page.player.currentTime = 1.231;
    await settle();
    expect(page.takeLog()).toContain("step 1.23");

    // Only the last one of two seeks ends.
    page.player.currentTime = 5;
    page.player.currentTime = 7;
    await settle();
    expect(page.takeLog()).toEqual(["seeking", "step 7", "timeupdate", "seeked"]);
  });

  it("keeps the position in the source", async () => {
    const page = await ready();
    page.player.currentTime = 61;
    expect(page.player.currentTime).toBe(60);
    await settle();
    // The end belongs to the last step.
    expect(page.steps).toEqual([59.99]);
    expect(page.player.ended).toBe(true);
    page.player.currentTime = -1;
    expect(page.player.currentTime).toBe(0);
    expect(() => {
      page.player.currentTime = Number.NaN;
    }).toThrow(TypeError);
  });

  it("does not report a seek that a listener replaces", async () => {
    const page = await ready();
    const goOn = () => {
      page.player.removeEventListener("seeking", goOn);
      page.player.currentTime = 9;
    };
    page.player.addEventListener("seeking", goOn);
    page.player.currentTime = 3;
    await settle();
    expect(page.steps).toEqual([9]);
    expect(page.count("seeked")).toBe(1);
  });

  it("starts when it has the PCM of the next 0.5 s", async () => {
    const page = await ready();
    page.player.currentTime = 2;
    await settle();
    page.takeLog();
    let isStarted = false;
    void page.player.play().then(() => {
      isStarted = true;
    });
    // The gesture of the user starts the context, and no event comes inside the call.
    expect(page.sound.resumes).toBe(1);
    expect(page.sound.gain).toBe(0.5);
    expect(page.player.paused).toBe(false);
    expect(page.log).toEqual([]);
    await settle();
    expect(page.takeLog()).toEqual(["play", "waiting"]);
    expect(page.fake.last().sample).toBe(0);

    page.send(2 * RATE + START_SAMPLES - 1);
    page.sound.advance(5 * RATE);
    await settle();
    expect(page.log).toEqual([]);
    expect(isStarted).toBe(false);
    expect(page.player.currentTime).toBe(2);

    page.send(1);
    await settle();
    expect(page.takeLog()).toEqual(["playing"]);
    expect(isStarted).toBe(true);
    expectSound(page, page.sound.frame + RUN_LEAD_FRAMES, 2 * RATE, START_SAMPLES);
  });

  it("says that it plays behind the play event, also when the seek in front of it still runs", async () => {
    const page = await ready();
    page.player.currentTime = 2;
    await settle();
    vi.advanceTimersByTime(REST_MILLISECONDS);
    page.fill();
    page.takeLog();
    page.player.currentTime = 1;
    void page.player.play();
    await settle();
    expect(page.takeLog()).toEqual([
      "seeking",
      "step 1",
      "timeupdate",
      "seeked",
      "play",
      "playing",
    ]);
  });

  it("needs less PCM when the end comes before 0.5 s", async () => {
    const page = await ready({ ticks: String(2 * RATE) });
    page.player.currentTime = 1.9;
    void page.player.play();
    await settle();
    page.send(2 * RATE - 1);
    expect(page.sound.voices).toHaveLength(0);
    page.send(1);
    const start = page.sound.frame + RUN_LEAD_FRAMES;
    page.sound.advance(RATE);
    // The last 100 ms of the source, and then nothing.
    expectSound(page, start, 1.9 * RATE, RATE / 10);
    expectSilence(page, start + RATE / 10, RATE / 2);
  });

  it("gives the position that leaves the output", async () => {
    const page = await playing();
    const start = page.sound.frame + RUN_LEAD_FRAMES;
    expect(page.player.currentTime).toBe(0);
    page.sound.delay = 480;
    page.sound.advance(RUN_LEAD_FRAMES + 480);
    expect(page.player.currentTime).toBe(0);
    page.sound.advance(RATE);
    expect(page.player.currentTime).toBe(1);
    // A device with a longer delay does not move the position back.
    page.sound.delay = 9600;
    expect(page.player.currentTime).toBe(1);
    page.sound.advance(9600);
    expect(page.player.currentTime).toBe((RATE + 480) / RATE);
    expectSound(page, start, 0, RATE);
  });

  it("reports each new step at an animation frame", async () => {
    const page = await playing();
    page.draw();
    page.sound.advance(RUN_LEAD_FRAMES + 480);
    page.draw();
    page.sound.advance(100);
    page.draw();
    page.sound.advance(900);
    page.draw();
    expect(page.steps).toEqual([0.01, 0.03]);
  });

  it("plays over the join of two windows with no gap, also in a hidden window", async () => {
    const page = await playing();
    const start = page.sound.frame + RUN_LEAD_FRAMES;
    page.sound.advance(9 * RATE);
    expect(page.fake.opened).toHaveLength(1);
    // The next window loads when less than 10 s are ahead.
    page.sound.advance(2 * RATE);
    expect(page.fake.opened.map((window) => window.sample)).toEqual([
      0,
      WINDOW_SAMPLES,
    ]);
    page.fill();
    page.sound.advance(20 * RATE);
    expectSound(page, start, 0, 30 * RATE);
    expect(page.count("waiting")).toBe(0);
    expect(page.steps).toEqual([]);
  });

  it("moves the approximate clock with no animation frame", async () => {
    // A playback of a program ends when this clock stands still for 10 s (ADR 074).
    const page = await playing();
    const times = [page.player.currentTime];
    page.player.addEventListener("timeupdate", () => {
      times.push(page.player.currentTime);
    });
    page.sound.advance(18 * RATE);
    // The time from the last event to now counts too.
    times.push(page.player.currentTime);
    expect(times[times.length - 1]).toBeGreaterThan(17);
    const steps = times.slice(1).map((time, index) => time - times[index]);
    expect(Math.max(...steps)).toBeLessThan(5);
  });

  it("reports the step that holds the position at a pause", async () => {
    const page = await playing({
      timeBase: { n: 1, d: 22_050 },
      startPts: "1",
      ticks: "44100",
    });
    page.player.currentTime = 43 / 22_050;
    await settle();
    page.sound.delay = 640;
    page.steps.length = 0;
    page.sound.advance(38 * 128);
    page.player.pause();
    await settle();
    // The position is exactly one tick in front of 70 ms, so step 7 holds it. Its PTS is 1544 ticks
    // behind the start.
    expect(page.player.currentTime).toBeCloseTo(0.07 - 1 / 22_050, 12);
    expect(page.steps).toEqual([1544 / 22_050]);
  });

  it("starts with the same sample at the first playback and at each later one", async () => {
    // Sample 0 lies half a sample in front of the start PTS.
    const page = await playing({
      startPts: "-3",
      timeBase: { n: 1, d: 96_000 },
      ticks: "96000",
    });
    expectSound(page, page.sound.voices[0].at, 1, RATE / 2);
    page.sound.advance(2 * RATE);
    await settle();
    expect(page.player.ended).toBe(true);
    void page.player.play();
    await settle();
    expectSound(page, page.sound.frame + RUN_LEAD_FRAMES, 1, RATE / 2);
  });

  it("blends the join of two windows when the first one ends late", async () => {
    const page = await ready();
    page.player.currentTime = 19.4;
    void page.player.play();
    await settle();
    const [front] = page.fake.opened;
    front.send(0, WINDOW_SAMPLES + 512, () => 1);
    const at = page.sound.voices[0].at + 0.6 * RATE;
    page.sound.advance(RATE / 2);
    expect(page.fake.last().sample).toBe(WINDOW_SAMPLES);
    page.fake.last().send(WINDOW_SAMPLES, RATE, () => 0.25);
    page.sound.advance(RATE);
    const heard = page.sound.heard(at - 1, 300);
    // The sound goes from the one window to the other with no jump.
    expect(heard[0]).toBe(1);
    expect(heard[1]).toBeGreaterThan(0.98);
    expect(heard[299]).toBe(0.25);
  });

  it("stands still when the PCM of the position is missing, and loses no sample", async () => {
    const page = await ready();
    void page.player.play();
    await settle();
    const start = page.sound.frame + RUN_LEAD_FRAMES;
    page.send(RATE);
    page.takeLog();
    page.sound.advance(3 * RATE);
    expect(page.log.filter((entry) => entry !== "timeupdate")).toEqual([
      "step 1",
      "waiting",
    ]);
    expect(page.player.currentTime).toBe(1);
    expect(page.player.paused).toBe(false);
    expectSound(page, start, 0, RATE);

    page.takeLog();
    const again = page.sound.frame + RUN_LEAD_FRAMES;
    page.send(START_SAMPLES);
    expect(page.takeLog()).toEqual(["playing"]);
    page.send(RATE);
    page.sound.advance(RATE);
    expectSound(page, again, RATE, RATE);
    expect(page.player.currentTime).toBeCloseTo(2 - RUN_LEAD_FRAMES / RATE, 9);
  });

  it("keeps the position with the sound when the PCM runs out", async () => {
    const page = await ready();
    void page.player.play();
    await settle();
    page.send(START_SAMPLES);
    page.sound.delay = 640;
    page.takeLog();
    // The context rendered the last sample, and 640 samples did not leave the output.
    page.sound.advance(RUN_LEAD_FRAMES + START_SAMPLES);
    expect(page.player.currentTime).toBe((START_SAMPLES - 640) / RATE);
    expect(page.count("waiting")).toBe(0);
    page.sound.advance(640 + 128);
    expect(page.player.currentTime).toBe(0.5);
    // No animation frame reports the last step.
    expect(page.lastStep()).toBe(0.5);
    expect(page.count("waiting")).toBe(1);
  });

  it("does not play a chunk whose time passed while the page copied it", async () => {
    const page = await ready();
    page.player.currentTime = 1;
    await settle();
    vi.advanceTimersByTime(REST_MILLISECONDS);
    page.fill();
    void page.player.play();
    // The copy of each chunk takes 32 ms.
    page.sound.busy = 1536;
    await settle();
    const start = page.sound.voices[0].at;
    page.sound.busy = 0;
    page.sound.advance(3 * RATE);
    expectSound(page, start, RATE, 2 * RATE);

    // 0.5 s of sound is left, and the copy of the next chunk takes longer.
    const late = await ready();
    void late.player.play();
    await settle();
    late.send(START_SAMPLES);
    const first = late.sound.voices[0].at;
    late.sound.advance(RUN_LEAD_FRAMES);
    late.sound.busy = START_SAMPLES;
    late.send(RATE);
    late.sound.busy = 0;
    late.sound.advance(1);
    late.sound.advance(2 * RATE);
    expectSound(late, first, 0, START_SAMPLES);
    // No sample is lost. The sound stops, and it goes on with the next one.
    const stop = first + START_SAMPLES;
    const silence = late.sound.heard(stop, RATE).findIndex((value) => value !== 0);
    expect(silence).toBeGreaterThan(0);
    expectSound(late, stop + silence, START_SAMPLES, RATE);
  });

  it("starts again behind the last sample when new PCM comes too late", async () => {
    const page = await ready();
    void page.player.play();
    await settle();
    page.send(START_SAMPLES);
    const start = page.sound.frame + RUN_LEAD_FRAMES;
    // The first chunk ends in 9 ms. A chunk that comes now could start late.
    page.sound.advance(RUN_LEAD_FRAMES + START_SAMPLES - 432);
    page.takeLog();
    page.send(RATE);
    page.sound.advance(432);
    expect(page.takeLog()).toEqual(["timeupdate", "step 0.5", "playing"]);
    expectSound(page, start, 0, START_SAMPLES);
    expectSilence(page, page.sound.frame, RUN_LEAD_FRAMES);
    expectSound(page, page.sound.frame + RUN_LEAD_FRAMES, START_SAMPLES, RATE);
  });

  it("plays each sample in front of the Out, and tells the store there", async () => {
    // 1.005 s, in the middle of step 100.
    const out = 48_240;
    const page = await ready();
    void page.player.play();
    // The store writes the Out behind the call.
    page.out = String(out) as Pts;
    await settle();
    page.fill();
    const start = page.sound.frame + RUN_LEAD_FRAMES;
    page.sound.delay = 500;
    // The context rendered the last sample, but its sound did not leave the output.
    page.sound.advance(RUN_LEAD_FRAMES + out);
    page.draw();
    expect(page.outs).toBe(0);
    page.sound.advance(500 + 128);
    expect(page.outs).toBe(1);
    expect(page.lastStep()).toBe(1);
    expect(page.player.paused).toBe(true);
    expect(page.player.currentTime).toBe(out / RATE);
    page.takeLog();
    await settle();
    expect(page.takeLog()).toEqual(["step 1", "timeupdate", "pause"]);
    page.sound.advance(RATE);
    expect(page.outs).toBe(1);
    expectSound(page, start, 0, out);
    expectSilence(page, start + out, RATE);
  });

  it("keeps the last step of the segment at an Out between two steps", async () => {
    const page = await ready();
    void page.player.play();
    page.out = String(RATE) as Pts;
    await settle();
    page.fill();
    page.sound.advance(2 * RATE);
    await settle();
    expect(page.player.currentTime).toBe(1);
    expect(page.lastStep()).toBe(0.99);
    // A later play starts at the Out, and it has no Out.
    page.out = null;
    page.steps.length = 0;
    void page.player.play();
    await settle();
    const start = page.sound.frame + RUN_LEAD_FRAMES;
    page.draw();
    page.sound.advance(RUN_LEAD_FRAMES + 1);
    page.draw();
    expect(page.steps).toEqual([1]);
    expectSound(page, start, RATE, RATE);
  });

  it("plays no sample twice, and leaves none out, at an Out between two samples", async () => {
    // The player counts from sample 2299, and the Out is at sample 47999.78 of its count.
    const page = await ready({
      timeBase: { n: 1, d: 44_100 },
      startPts: "2112",
      ticks: "882000",
    });
    void page.player.play();
    page.out = "46212" as Pts;
    await settle();
    page.fill();
    const start = page.sound.voices[0].at;
    page.sound.advance(2 * RATE);
    expect(page.outs).toBe(1);
    expectSound(page, start, 0, RATE);
    expectSilence(page, start + RATE, RATE / 2);
    page.out = null;
    void page.player.play();
    await settle();
    expectSound(page, page.sound.frame + RUN_LEAD_FRAMES, RATE, RATE);
    // A segment that starts at the Out of the one before it starts with the same sample.
    page.player.currentTime = 1;
    await settle();
    expectSound(page, page.sound.frame + RUN_LEAD_FRAMES, RATE, RATE);
  });

  it("plays on at an Out that the store does not have any more", async () => {
    const page = await ready();
    void page.player.play();
    page.out = String(RATE) as Pts;
    page.onOut = () => {
      page.out = null;
    };
    await settle();
    page.fill();
    page.sound.advance(RUN_LEAD_FRAMES + RATE + 128);
    await settle();
    expect(page.outs).toBe(1);
    expect(page.player.paused).toBe(false);
    page.sound.advance(RATE);
    expect(page.player.currentTime).toBeCloseTo(2 - RUN_LEAD_FRAMES / RATE, 9);
  });

  it("does not play sound behind an Out that comes during a playback", async () => {
    const page = await playing();
    page.sound.advance(RUN_LEAD_FRAMES + RATE / 2);
    // Web Audio has the sound of 2 s already.
    page.out = String(RATE) as Pts;
    void page.player.play();
    await settle();
    const from = page.sound.frame + RUN_LEAD_FRAMES;
    page.sound.advance(2 * RATE);
    expect(page.outs).toBe(1);
    expectSound(page, from, RATE / 2, RATE / 2);
    expectSilence(page, from + RATE / 2, RATE);
  });

  it("pauses and ends at the exact end of the source", async () => {
    const page = await playing({ ticks: "48240" });
    // An Out at the end is no Out for the player.
    page.out = "48240" as Pts;
    page.sound.advance(2 * RATE);
    expect(page.player.paused).toBe(true);
    expect(page.player.ended).toBe(true);
    expect(page.player.currentTime).toBe(1.005);
    await settle();
    expect(page.outs).toBe(0);
    expect(page.takeLog().slice(-4)).toEqual([
      "step 1",
      "timeupdate",
      "pause",
      "ended",
    ]);

    // A play at the end starts at 0, as that of a media element.
    void page.player.play();
    await settle();
    expect(page.takeLog()).toEqual([
      "play",
      "seeking",
      "step 0",
      "timeupdate",
      "seeked",
      "playing",
    ]);
    expectSound(page, page.sound.frame + RUN_LEAD_FRAMES, 0, RATE);
  });

  it("ends at a seek to the end during a playback, and loads nothing there", async () => {
    // The end is at sample 960001.09, in the window behind the one that plays.
    const page = await playing({ timeBase: { n: 1, d: 44_100 }, ticks: "882001" });
    page.sound.advance(RATE);
    page.takeLog();
    const { length } = page.sound.voices;
    page.player.currentTime = 30;
    await settle();
    expect(page.player.ended).toBe(true);
    expect(page.player.paused).toBe(true);
    expect(page.takeLog().slice(-2)).toEqual(["pause", "ended"]);
    expect(page.count("waiting")).toBe(0);
    expect(page.sound.voices).toHaveLength(length);
    expect(page.fake.opened).toHaveLength(1);
  });

  it("ends a playback that has no sample in front of the end", async () => {
    const page = await ready();
    page.player.currentTime = 60 - 1e-7;
    await settle();
    page.takeLog();
    await expect(page.player.play()).resolves.toBeUndefined();
    page.sound.advance(RUN_LEAD_FRAMES + 128);
    await settle();
    expect(page.takeLog()).toEqual([
      "play",
      "playing",
      "timeupdate",
      "step 59.99",
      "timeupdate",
      "pause",
      "ended",
    ]);
    expect(page.fake.opened).toHaveLength(0);
  });

  it("does not end in front of the sound that was on its way at a pause", async () => {
    const page = await playing({ ticks: String(RATE) });
    page.sound.delay = 2400;
    // The context rendered the last sample 64 frames ago.
    page.sound.advance(RUN_LEAD_FRAMES + RATE + 64);
    page.player.pause();
    const position = (RATE - 2400 + 64) / RATE;
    expect(page.player.currentTime).toBe(position);
    page.sound.advance(240);
    void page.player.play();
    await settle();
    page.takeLog();
    page.sound.advance(2400 - 64 - 240);
    expect(page.player.currentTime).toBe(position);
    expect(page.player.paused).toBe(false);
    expect(page.player.ended).toBe(false);
    page.sound.advance(RUN_LEAD_FRAMES + 2400);
    await settle();
    expect(page.player.ended).toBe(true);
    expect(page.takeLog()).toEqual([
      "timeupdate",
      "step 0.99",
      "timeupdate",
      "pause",
      "ended",
    ]);
  });

  it("does not stop at an Out in front of the sound that was on its way at a pause", async () => {
    const page = await ready();
    void page.player.play();
    page.out = String(RATE) as Pts;
    await settle();
    page.fill();
    page.sound.delay = 2400;
    page.sound.advance(RUN_LEAD_FRAMES + RATE + 64);
    page.player.pause();
    void page.player.play();
    await settle();
    page.sound.advance(2400 - 64);
    expect(page.outs).toBe(0);
    page.sound.advance(RUN_LEAD_FRAMES + 2400);
    expect(page.outs).toBe(1);
    expect(page.player.currentTime).toBe(1);
  });

  it("stops the sound at a pause, and goes on from the position", async () => {
    const page = await playing();
    page.sound.advance(RUN_LEAD_FRAMES + 24_100);
    page.player.pause();
    expect(page.player.paused).toBe(true);
    const position = page.player.currentTime;
    expect(position).toBe(24_100 / RATE);
    expectSilence(page, page.sound.frame, 2 * RATE);
    page.takeLog();
    await settle();
    expect(page.takeLog()).toEqual(["step 0.5", "timeupdate", "pause"]);
    page.sound.advance(RATE);
    expect(page.player.currentTime).toBe(position);
    page.player.pause();
    await settle();
    expect(page.takeLog()).toEqual([]);
    void page.player.play();
    await settle();
    expectSound(page, page.sound.frame + RUN_LEAD_FRAMES, 24_100, RATE);
  });

  it("does not repeat the sound that was on its way at a pause", async () => {
    const page = await playing();
    const start = page.sound.voices[0].at;
    page.sound.delay = 640;
    page.sound.advance(RUN_LEAD_FRAMES + START_SAMPLES);
    page.player.pause();
    // The position is the sound that the user hears at the pause.
    const position = (START_SAMPLES - 640) / RATE;
    expect(page.player.currentTime).toBe(position);
    page.sound.advance(RATE);
    expect(page.player.currentTime).toBe(position);
    expectSound(page, start, 0, START_SAMPLES);
    expectSilence(page, start + START_SAMPLES, RATE);
    const again = page.sound.frame + RUN_LEAD_FRAMES;
    void page.player.play();
    await settle();
    expect(page.player.currentTime).toBe(position);
    page.sound.advance(RUN_LEAD_FRAMES + 640 + 480);
    expect(page.player.currentTime).toBe((START_SAMPLES + 480) / RATE);
    page.sound.advance(RATE);
    expectSound(page, again, START_SAMPLES, RATE);
  });

  it("ends the promise of a play that a pause interrupts", async () => {
    const page = await ready();
    const started = page.player.play();
    page.player.pause();
    await expect(started).rejects.toMatchObject({ name: "AbortError" });
    await settle();
    expect(page.sound.voices).toHaveLength(0);
    // The events come in the order of the calls, as those of a media element.
    expect(page.log.filter((entry) => entry === "play" || entry === "pause")).toEqual([
      "play",
      "pause",
    ]);
  });

  it("plays on from a seek during a playback", async () => {
    const page = await playing();
    page.sound.advance(RATE);
    page.takeLog();
    page.player.currentTime = 10;
    expectSilence(page, page.sound.frame, 2 * RATE);
    await settle();
    expect(page.takeLog()).toEqual([
      "seeking",
      "step 10",
      "timeupdate",
      "seeked",
      "playing",
    ]);
    expectSound(page, page.sound.frame + RUN_LEAD_FRAMES, 10 * RATE, RATE);
  });

  it("says again that it waits behind a seek", async () => {
    const page = await ready();
    void page.player.play();
    await settle();
    page.takeLog();
    page.player.currentTime = 30;
    await settle();
    expect(page.takeLog()).toEqual([
      "seeking",
      "step 30",
      "timeupdate",
      "seeked",
      "waiting",
    ]);
  });

  it("loads the PCM of a start when it rests at a position", async () => {
    const page = await ready();
    page.player.currentTime = 19.8;
    await settle();
    vi.advanceTimersByTime(REST_MILLISECONDS - 1);
    // Each seek starts the time again.
    page.player.currentTime = 19.7;
    await settle();
    vi.advanceTimersByTime(REST_MILLISECONDS - 1);
    expect(page.fake.opened).toHaveLength(0);
    vi.advanceTimersByTime(1);
    expect(page.fake.opened.map((window) => window.sample)).toEqual([0]);
    // 0.5 s from there reach into the next window.
    page.fill();
    expect(page.fake.opened.map((window) => window.sample)).toEqual([
      0,
      WINDOW_SAMPLES,
    ]);
    page.fill();
    expect(page.fake.opened).toHaveLength(2);
    page.takeLog();
    void page.player.play();
    await settle();
    expect(page.takeLog()).toEqual(["play", "playing"]);
    // The sound goes over the join.
    const start = page.sound.frame + RUN_LEAD_FRAMES;
    page.sound.advance(2 * RATE);
    expectSound(page, start, 19.7 * RATE, RATE);
  });

  it("loads nothing when it rests at the end", async () => {
    // A play there starts at 0.
    const page = await ready();
    page.player.currentTime = 60;
    await settle();
    vi.advanceTimersByTime(REST_MILLISECONDS);
    expect(page.fake.opened).toHaveLength(0);
  });

  it("does not load the PCM behind the Out", async () => {
    const page = await ready();
    page.player.currentTime = 12;
    void page.player.play();
    page.out = String(19 * RATE) as Pts;
    await settle();
    page.fill();
    page.sound.advance(3 * RATE);
    expect(15 * RATE + LOAD_AHEAD_SAMPLES).toBeGreaterThan(WINDOW_SAMPLES);
    expect(page.fake.opened).toHaveLength(1);
  });

  it("reports the failure of a window", async () => {
    const page = await ready();
    void page.player.play();
    await settle();
    expect(page.player.hasPcm()).toBe(false);
    page.send(100);
    expect(page.player.hasPcm()).toBe(true);
    page.fake.last().end({ status: "failed", detail: "x" });
    expect(page.failures).toEqual([
      { kind: "windowFailed", code: "ffmpegFailed", detail: "x" },
    ]);
  });

  it("reports the step of its position in front of a failure", async () => {
    /** Plays up to a place in step 50, and no animation frame comes there. */
    const inStep50 = async () => {
      const page = await ready();
      void page.player.play();
      await settle();
      page.send(RATE);
      page.sound.advance(RUN_LEAD_FRAMES + RATE / 2 + 200);
      page.takeLog();
      return page;
    };
    const page = await inStep50();
    page.fake.last().end({ status: "failed" });
    expect(page.log).toEqual(["step 0.5", "failure"]);

    // The step of a seek comes behind its events.
    const seeking = await inStep50();
    seeking.player.currentTime = 3;
    seeking.fake.last().end({ status: "failed" });
    expect(seeking.log).toEqual(["failure"]);

    const destroyed = await inStep50();
    destroyed.onStep = () => {
      destroyed.player.destroy();
    };
    destroyed.fake.last().end({ status: "failed" });
    expect(destroyed.log).toEqual(["step 0.5"]);
  });

  it("rejects a play when the web view gives no output", async () => {
    const page = await ready({ hasNoOutput: true });
    await expect(page.player.play()).rejects.toThrow("no device");
    expect(page.player.paused).toBe(true);
    await settle();
    expect(page.log).toEqual([]);
  });

  it("starts a context that stopped during a playback", async () => {
    const page = await playing();
    const { sound } = page;
    const { resumes } = sound;
    sound.onStateChange();
    expect(sound.resumes).toBe(resumes + 1);
    page.player.pause();
    sound.onStateChange();
    expect(sound.resumes).toBe(resumes + 1);
    page.player.setGain(0);
    expect(sound.gain).toBe(0);
  });

  it.each(["loadedmetadata", "seeking", "seeked", "playing", "step"] as const)(
    "gives nothing more when a listener of %s destroys it",
    async (type) => {
      const page = new Page();
      let calls = 0;
      const destroy = () => {
        calls++;
        page.player.destroy();
        page.takeLog();
      };
      if (type === "loadedmetadata") {
        page.player.addEventListener(type, destroy);
      }
      await settle();
      if (type === "seeking" || type === "seeked") {
        page.player.addEventListener(type, destroy);
      }
      page.player.currentTime = 1;
      await settle();
      if (type === "playing") {
        page.player.addEventListener(type, destroy);
      }
      page.player.play().catch(() => undefined);
      await settle();
      if (type === "playing" || type === "step") {
        page.fill();
      }
      if (type === "step") {
        page.onStep = destroy;
        page.sound.advance(RATE);
        page.draw();
      }
      await settle();
      expect(calls).toBe(1);
      expect(page.log).toEqual([]);
      expect(page.waitsForFrame()).toBe(false);
      expect(vi.getTimerCount()).toBe(0);
    },
  );

  it("tells no Out when a listener of the last step destroys it", async () => {
    const page = await playing();
    page.out = String(RATE / 2) as Pts;
    page.onStep = () => {
      if (page.player.currentTime === 0.5) {
        page.player.destroy();
      }
    };
    page.sound.advance(RATE);
    await settle();
    page.draw();
    await settle();
    await expect(page.player.play()).rejects.toMatchObject({ name: "AbortError" });
    expect(page.outs).toBe(0);
  });

  it.each([
    ["starts another segment", 2, 3 * RATE],
    ["moves the Out", 0.5, 1.5 * RATE],
  ])(
    "tells no Out when a listener of the last step %s",
    async (_, start, out: number) => {
      const page = await playing();
      page.out = String(RATE / 2) as Pts;
      page.onStep = () => {
        if (page.player.currentTime === 0.5) {
          page.onStep = () => undefined;
          page.out = String(out) as Pts;
          if (start !== 0.5) {
            page.player.currentTime = start;
          }
        }
      };
      page.sound.advance(RUN_LEAD_FRAMES + RATE / 2 + 128);
      await settle();
      expect(page.outs).toBe(0);
      const from = page.sound.frame + RUN_LEAD_FRAMES;
      page.sound.advance(2 * RATE);
      expectSound(page, from, start * RATE, RATE);
      expectSilence(page, from + RATE, RATE / 2);
      expect(page.outs).toBe(1);
      expect(page.player.currentTime).toBe(out / RATE);
    },
  );

  it("goes on to an Out that a listener moves by less than one sample", async () => {
    // At 96000 Hz, the Outs 9601 and 9602 have the same sample. Step 10 starts between them.
    const page = await playing({
      timeBase: { n: 1, d: 96_000 },
      startPts: "1",
      ticks: "960000",
    });
    page.out = "9601" as Pts;
    page.onStep = () => {
      if (page.player.currentTime === 0.1 && page.out === "9601") {
        expect(page.lastStep()).toBe(0.09);
        page.out = "9602" as Pts;
      }
    };
    page.sound.advance(RATE);
    await settle();
    expect(page.outs).toBe(0);
    page.sound.advance(RATE);
    await settle();
    expect(page.outs).toBe(1);
    expect(page.lastStep()).toBe(0.1);
    expect(page.player.currentTime).toBe(9601 / 96_000);
    expect(page.player.paused).toBe(true);
  });

  it.each([
    ["a seek", 3],
    ["a playback", null],
  ])("gives nothing more when it is destroyed during %s", async (_, target) => {
    const page = await playing();
    const started = page.player.play();
    if (target !== null) {
      page.player.currentTime = target;
    }
    page.player.destroy();
    await expect(started).rejects.toMatchObject({ name: "AbortError" });
    page.takeLog();
    await settle();
    vi.advanceTimersByTime(REST_MILLISECONDS);
    page.draw();
    page.sound.advance(RATE);
    page.player.currentTime = 9;
    page.player.pause();
    await settle();
    expect(page.log).toEqual([]);
    expect(page.sound.isClosed).toBe(true);
    expect(page.sound.voices.length).toBeGreaterThan(0);
    expect(page.sound.voices.every((voice) => voice.stoppedAt !== null)).toBe(true);
    await expect(page.player.play()).rejects.toMatchObject({ name: "AbortError" });
    page.player.destroy();
  });
});
