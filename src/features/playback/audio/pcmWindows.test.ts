import { describe, expect, it } from "vitest";
import { PCM_SAMPLE_RATE } from "@/features/playback/mse/pcmCue";
import {
  createPcmWindows,
  OVERLAP_SAMPLES,
  WINDOW_SAMPLES,
  type PcmChannels,
  type PcmWindows,
} from "./pcmWindows";
import { FakeWindows, pcmOf, settle } from "./testSupport";

function setup(channels: 1 | 2 = 1): { fake: FakeWindows; windows: PcmWindows } {
  const fake = new FakeWindows(channels);
  const windows = createPcmWindows({
    channels,
    open: fake.open,
    onChange: () => {
      fake.changes++;
    },
    onFailure: (failure) => {
      fake.failures.push(failure);
    },
  });
  return { fake, windows };
}

const one = () => 1;
const quarter = () => 0.25;
/** The blend of ADR 109 has 5 ms. */
const FIVE_MILLISECONDS = 240;

/** `available` and `read` for a run that starts at `from`. */
const countFrom = (windows: PcmWindows, from: number, limit: number): number =>
  windows.available(from, limit, from);
const readFrom = (windows: PcmWindows, from: number, count: number): PcmChannels =>
  windows.read(from, count, from);

describe("createPcmWindows", () => {
  it("opens the window of a place, and the next one when the place needs it", () => {
    const { fake, windows } = setup();
    windows.load(WINDOW_SAMPLES + 5, WINDOW_SAMPLES + 10);
    expect(fake.opened.map((window) => window.sample)).toEqual([WINDOW_SAMPLES]);
    // The window runs, so the next one waits for its end.
    windows.load(WINDOW_SAMPLES + 5, 2 * WINDOW_SAMPLES + 1);
    expect(fake.opened).toHaveLength(1);
    fake.last().end();
    windows.load(WINDOW_SAMPLES + 5, 2 * WINDOW_SAMPLES);
    expect(fake.opened).toHaveLength(1);
    windows.load(WINDOW_SAMPLES + 5, 2 * WINDOW_SAMPLES + 1);
    expect(fake.last().sample).toBe(2 * WINDOW_SAMPLES);
  });

  it("closes a window that a new place does not need, and drops its samples", () => {
    const { fake, windows } = setup();
    windows.load(0, 10);
    const [first] = fake.opened;
    first.send(0, 100, one);
    expect(countFrom(windows, 0, 500)).toBe(100);
    // The window in front of the new place is a neighbor, but it still runs.
    windows.load(WINDOW_SAMPLES, WINDOW_SAMPLES + 10);
    expect(first.isClosed()).toBe(true);
    expect(countFrom(windows, 0, 500)).toBe(0);
    // Samples that were on their way change nothing.
    const changes = fake.changes;
    first.send(100, 100, one);
    first.end();
    expect(fake.changes).toBe(changes);
    expect(countFrom(windows, 0, 500)).toBe(0);
  });

  it("keeps the window of a place and its two neighbors", () => {
    const { fake, windows } = setup();
    const there = () =>
      [0, 1, 2].map((index) => countFrom(windows, index * WINDOW_SAMPLES, 1));
    windows.load(0, 1);
    fake.last().end();
    windows.load(WINDOW_SAMPLES, WINDOW_SAMPLES + 1);
    fake.last().end();
    windows.load(WINDOW_SAMPLES, 2 * WINDOW_SAMPLES + 1);
    fake.last().end();
    expect(there()).toEqual([1, 1, 1]);
    windows.load(2 * WINDOW_SAMPLES, 2 * WINDOW_SAMPLES + 1);
    expect(there()).toEqual([0, 1, 1]);
    expect(fake.opened).toHaveLength(3);
  });

  it("reads both channels from pieces of any length, and acknowledges each piece at once", () => {
    const { fake, windows } = setup(2);
    windows.load(0, 10);
    const bytes = pcmOf(0, 50, 2, (sample) => sample / 100);
    // The pieces cut samples, frames and the alignment of the numbers.
    for (const [from, to] of [
      [0, 3],
      [3, 4],
      [4, 13],
      [13, 14],
      [14, 400],
    ]) {
      fake.last().bytes(bytes.subarray(from, to));
    }
    expect(fake.last().acknowledged).toBe(400);
    expect(countFrom(windows, 0, 1000)).toBe(50);
    const [left, right] = readFrom(windows, 10, 40);
    left.forEach((value, index) => {
      expect(value).toBeCloseTo((10 + index) / 100, 6);
      expect(right[index]).toBeCloseTo(-(10 + index) / 100, 6);
    });
    expect(windows.hasPcm()).toBe(true);
  });

  it("gives silence only in a window that completed", () => {
    const { fake, windows } = setup();
    windows.load(0, 10);
    expect(windows.hasPcm()).toBe(false);
    fake.last().send(0, 1000, one);
    expect(countFrom(windows, 0, WINDOW_SAMPLES)).toBe(1000);
    fake.last().end();
    expect(countFrom(windows, 0, 2 * WINDOW_SAMPLES)).toBe(WINDOW_SAMPLES);
    expect([...readFrom(windows, 998, 4)[0]]).toEqual([1, 1, 0, 0]);
  });

  it("drops the samples behind the overlap of a window", () => {
    const { fake, windows } = setup();
    windows.load(0, 10);
    fake.last().send(0, WINDOW_SAMPLES + OVERLAP_SAMPLES + 5000, one);
    expect(countFrom(windows, 0, 2 * WINDOW_SAMPLES)).toBe(WINDOW_SAMPLES);
    // The overlap belongs to the next window, which is not there.
    expect(countFrom(windows, WINDOW_SAMPLES, 10)).toBe(0);
  });

  it("blends the start of a window with the overlap of the window in front", () => {
    const { fake, windows } = setup();
    windows.load(0, 1);
    fake.last().send(0, WINDOW_SAMPLES + OVERLAP_SAMPLES, one);
    fake.last().end();
    windows.load(WINDOW_SAMPLES - 1, WINDOW_SAMPLES + 1);
    fake.last().send(WINDOW_SAMPLES, 5000, quarter);
    const from = WINDOW_SAMPLES - 100;
    const [read] = readFrom(windows, from, 500);
    expect([...read.subarray(0, 100)].every((value) => value === 1)).toBe(true);
    // The sound goes from the earlier window to the later one in 5 ms, with no step in it. The shape of
    // the way is free.
    const blend = read.subarray(100, 100 + FIVE_MILLISECONDS);
    expect(blend[0]).toBeGreaterThan(0.98);
    expect(blend[FIVE_MILLISECONDS - 1]).toBeLessThan(0.27);
    expect(blend[FIVE_MILLISECONDS - 1]).toBeGreaterThanOrEqual(0.25);
    for (let index = 1; index < blend.length; index++) {
      expect(blend[index]).toBeLessThan(blend[index - 1]);
      expect(blend[index]).toBeGreaterThan(blend[index - 1] - 0.02);
    }
    const behind = read.subarray(100 + FIVE_MILLISECONDS);
    expect([...behind].every((value) => value === 0.25)).toBe(true);
    // A later read of this run starts inside the blend, and it gives the same samples.
    const [later] = windows.read(WINDOW_SAMPLES + 50, 10, from);
    expect([...later]).toEqual([...read.subarray(150, 160)]);
    // A run that starts there has no sound in front of it.
    expect(readFrom(windows, WINDOW_SAMPLES + 50, 1)[0][0]).toBe(0.25);
  });

  it("plays over a join only when the window in front has its part of the blend", () => {
    const { fake, windows } = setup();
    windows.load(WINDOW_SAMPLES, WINDOW_SAMPLES + 10);
    fake.last().send(WINDOW_SAMPLES, WINDOW_SAMPLES, quarter);
    fake.last().end();
    // A place in front of the join: the window there comes last.
    const from = WINDOW_SAMPLES - 100;
    windows.load(from, WINDOW_SAMPLES);
    const front = fake.last();
    front.send(0, WINDOW_SAMPLES, one);
    expect(countFrom(windows, from, 1000)).toBe(100);
    expect(windows.available(WINDOW_SAMPLES, 1000, from)).toBe(0);
    // A run that starts at the join needs no blend.
    expect(countFrom(windows, WINDOW_SAMPLES, 1000)).toBe(1000);
    front.send(WINDOW_SAMPLES, FIVE_MILLISECONDS - 1, one);
    expect(countFrom(windows, from, 1000)).toBe(100);
    front.send(WINDOW_SAMPLES + FIVE_MILLISECONDS - 1, 1, one);
    expect(countFrom(windows, from, 1000)).toBe(1000);
    const [read] = readFrom(windows, from, 1000);
    expect(read[100]).toBeGreaterThan(0.98);
    expect(read[100 + FIVE_MILLISECONDS]).toBe(0.25);
  });

  it("opens a window at once when the place is behind the join with one that runs", () => {
    for (const offset of [0, 100, 15 * PCM_SAMPLE_RATE]) {
      const { fake, windows } = setup();
      windows.load(0, 1);
      const front = fake.last();
      // It has all its own samples, and its part of the blend does not come.
      front.send(0, WINDOW_SAMPLES, one);
      const from = WINDOW_SAMPLES + offset;
      windows.load(from, from + 10);
      expect(front.isClosed()).toBe(true);
      expect(fake.last().sample).toBe(WINDOW_SAMPLES);
      fake.last().send(WINDOW_SAMPLES, offset + 10, quarter);
      expect(countFrom(windows, from, 1000)).toBe(10);
    }
  });

  it("does not wait for the end of a window that has all samples that the page reads", () => {
    const { fake, windows } = setup();
    windows.load(0, 1);
    const front = fake.last();
    front.send(0, WINDOW_SAMPLES + FIVE_MILLISECONDS - 1, one);
    const from = WINDOW_SAMPLES - 1;
    windows.load(from, WINDOW_SAMPLES + 1);
    expect(fake.opened).toHaveLength(1);
    front.send(WINDOW_SAMPLES + FIVE_MILLISECONDS - 1, 1, one);
    windows.load(from, WINDOW_SAMPLES + 1);
    expect(front.isClosed()).toBe(true);
    expect(fake.last().sample).toBe(WINDOW_SAMPLES);
    // What the closed window still brings does not count.
    front.end({ status: "canceled" });
    expect(fake.failures).toEqual([]);
    fake.last().send(WINDOW_SAMPLES, 5000, quarter);
    expect(countFrom(windows, from, 1000)).toBe(1000);
    expect(windows.read(WINDOW_SAMPLES, 1, from)[0][0]).toBeGreaterThan(0.98);
  });

  it("opens no window for a range with no sample", () => {
    const { fake, windows } = setup();
    windows.load(100, 100);
    expect(fake.opened).toHaveLength(0);
  });

  it("reports a window that fails, and opens none after that", async () => {
    const failed = setup();
    failed.windows.load(0, 10);
    failed.fake.last().end({ status: "failed", detail: "broken" });
    expect(failed.fake.failures).toEqual([
      { kind: "windowFailed", code: "ffmpegFailed", detail: "broken" },
    ]);
    failed.windows.load(0, 10);
    expect(failed.fake.opened).toHaveLength(1);

    const refused = setup();
    refused.windows.load(0, 10);
    await refused.fake.last().refuseWith("sourceChanged");
    const missing = setup();
    missing.windows.load(0, 10);
    await missing.fake.last().refuseWith("ffmpegNotFound");
    expect([...refused.fake.failures, ...missing.fake.failures]).toEqual([
      { kind: "windowFailed", code: "sourceChanged", detail: null },
      { kind: "ffmpegMissing" },
    ]);
  });

  it("reports a window that the backend cancels, because nothing would open it again", async () => {
    const canceled = setup();
    canceled.windows.load(0, 10);
    canceled.fake.last().send(0, 100, one);
    canceled.fake.last().end({ status: "canceled" });
    expect(countFrom(canceled.windows, 0, 10)).toBe(0);
    const superseded = setup();
    superseded.windows.load(0, 10);
    await superseded.fake.last().refuseWith("superseded");
    expect([...canceled.fake.failures, ...superseded.fake.failures]).toEqual([
      { kind: "windowFailed", code: "ffmpegFailed", detail: null },
      { kind: "windowFailed", code: "superseded", detail: null },
    ]);
  });

  it("closes its window when the player goes", async () => {
    const { fake, windows } = setup();
    windows.load(0, 10);
    windows.destroy();
    expect(fake.last().isClosed()).toBe(true);
    fake.last().send(0, 100, one);
    await fake.last().refuseWith("readFailed");
    windows.load(0, 10);
    await settle();
    expect(fake.opened).toHaveLength(1);
    expect(fake.failures).toEqual([]);
    expect(fake.changes).toBe(0);
  });
});
