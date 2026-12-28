import { describe, expect, it } from "vitest";
import { audioStepRate, audioStepTicks } from "@/features/media/audioSource";
import { mediaTimeToPts, ptsToMediaTime } from "@/lib/time";
import { frameIndexOfTicks } from "@/lib/timecode";
import type { Pts, Rational, TickCount } from "@/types/project";
import { createAudioTimeline, type AudioTimeline } from "./audioTimeline";

function timelineOf(
  startPts: string,
  timeBase: Rational,
  durationTicks: string,
): AudioTimeline {
  const timeline = createAudioTimeline({
    videoStartPts: startPts as Pts,
    videoTimeBase: timeBase,
    videoDurationTicks: durationTicks as TickCount,
  });
  if (timeline === null) {
    throw new Error("no timeline");
  }
  return timeline;
}

describe("createAudioTimeline", () => {
  it("counts samples and media time from the start PTS", () => {
    // An M4A of 44100 Hz that starts at 2112 ticks, which is sample 2298.77 at 48000 Hz.
    const timeline = timelineOf("2112", { n: 1, d: 44_100 }, "441000");
    expect(timeline.durationSeconds).toBe(10);
    expect(timeline.sourceSecondsOf(0)).toBe(2299 / 48_000);
    expect(timeline.originSeconds).toBeCloseTo(2112 / 44_100, 12);
    // Sample 0 lies 0.22 samples behind the start.
    expect(timeline.sampleAt(0)).toBe(0);
    expect(timeline.mediaTimeOf(0)).toBeCloseTo((2299 - 2298.7755) / 48_000, 9);
    for (const sample of [1, 480, 47_999, 479_000]) {
      expect(timeline.sampleAt(timeline.mediaTimeOf(sample))).toBe(sample);
    }
    // The last sample that starts in front of the end plays.
    expect(timeline.end.sample).toBe(480_000);
    expect(timeline.end.mediaTime).toBe(10);
    expect(timeline.end.lastStep).toBe(999);
  });

  it("takes a start PTS that is no safe number", () => {
    // A Matroska file with ticks of 1 ns that starts at 10 000 000 s and lasts 200 ms.
    const timeline = timelineOf("10000000000000000", { n: 1, d: 1e9 }, "200000000");
    expect(timeline.originSeconds).toBe(10_000_000);
    expect(timeline.sourceSecondsOf(480)).toBe(10_000_000.01);
    expect(timeline.end.sample).toBe(9600);
  });

  it("gives an Out as the first sample that does not play", () => {
    // An MP3: 10 ms has 141120 ticks, and 1 sample at 48000 Hz has 294.
    const timeline = timelineOf("353600", { n: 1, d: 14_112_000 }, "14112000");
    const out = (ticks: number) => timeline.outAt(String(353_600 + ticks) as Pts);
    // At step 5, the steps 0 to 4 play.
    expect(out(5 * 141_120)).toMatchObject({ mediaTime: 0.05, lastStep: 4 });
    const { sample } = out(5 * 141_120) ?? { sample: 0 };
    expect(timeline.mediaTimeOf(sample)).toBeGreaterThanOrEqual(0.05);
    expect(timeline.mediaTimeOf(sample - 1)).toBeLessThan(0.05);
    // A start at the Out plays the sample that the stop left.
    expect(timeline.sampleAt(0.05)).toBe(sample);
    // Between two steps, the step that holds the Out plays in part.
    expect(out(5 * 141_120 + 70_000)?.lastStep).toBe(5);
    // An Out at the end or behind it is the end of the source.
    expect(out(14_112_000)).toBeNull();
    expect(out(14_112_001)).toBeNull();
    expect(out(14_111_999)).not.toBeNull();
  });

  it("gives the step that holds a position (ADR 028)", () => {
    const wav = timelineOf("0", { n: 1, d: 48_000 }, "48000");
    expect(wav.stepAt(0)).toBe(0);
    expect(wav.stepAt(0.0099)).toBe(0);
    // 0.29 * 100 is 28.999999999999996.
    expect(wav.stepAt(0.29)).toBe(29);
    expect(wav.stepMediaTime(29)).toBe(0.29);
    // At 22050 Hz, 10 ms has 220.5 ticks. A mark at step 1 has the tick 221, and with the margin of
    // one tick, the tick 220 is in that step too.
    const slow = timelineOf("0", { n: 1, d: 22_050 }, "22050");
    expect(slow.stepAt(220 / 22_050)).toBe(1);
    expect(slow.stepAt(221 / 22_050)).toBe(1);
    expect(slow.stepAt(219 / 22_050)).toBe(0);
    // An MP3: step 1 starts at 141120 ticks, and the margin of 1 µs has 14.112 ticks.
    const mp3 = timelineOf("353600", { n: 1, d: 14_112_000 }, "141104960");
    expect(mp3.stepAt(141_105 / 14_112_000)).toBe(0);
    expect(mp3.stepAt(141_106 / 14_112_000)).toBe(1);
  });

  it("gives one sample to a stop and to a start at one PTS, and the step of the page", () => {
    const rates = [8000, 11_025, 22_050, 44_100, 48_000, 96_000, 191_999, 192_000];
    const timeBases: Rational[] = [
      ...rates.map((d) => ({ n: 1, d })),
      { n: 1, d: 1000 },
      { n: 1, d: 90_000 },
      { n: 1, d: 14_112_000 },
      { n: 1, d: 1_000_000_000 },
      { n: 1152, d: 44_100 },
    ];
    for (const timeBase of timeBases) {
      // 5 hours, from a place that is no whole number of samples.
      const length = Math.floor((18_000 * timeBase.d) / timeBase.n);
      for (const start of ["0", "353601", "-1105"]) {
        const timeline = timelineOf(start, timeBase, String(length));
        for (let index = 1; index < 60; index++) {
          const ticks = BigInt(Math.floor((length * index * index) / 3600));
          const pts = String(BigInt(start) + ticks) as Pts;
          // The store sends this time for the PTS.
          const mediaTime = ptsToMediaTime(pts, start as Pts, 0, timeBase) ?? NaN;
          const sample = timeline.sampleAt(mediaTime);
          const place = `${pts} in ${timeBase.n}/${timeBase.d}`;
          expect(timeline.outAt(pts)?.sample, place).toBe(sample);
          const rate = audioStepRate(timeBase);
          expect(timeline.stepAt(mediaTime), place).toBe(
            Number(frameIndexOfTicks(ticks, timeBase, rate, timeBase)),
          );
        }
      }
    }
  });

  it("gives the step of a sample from whole numbers", () => {
    // Each sample of this MP3 is at a tick: 294 ticks have one sample.
    const mp3 = timelineOf("353600", { n: 1, d: 14_112_000 }, "141120000");
    // The start PTS is behind sample 1202 and in front of sample 1203, which is the nearest one.
    const first = 1203 * 294 - 353_600;
    for (let sample = 0; sample < 100_000; sample++) {
      const step = mp3.stepAt((first + 294 * sample) / 14_112_000);
      if (mp3.stepOfSample(sample) !== step) {
        expect(mp3.stepOfSample(sample), `sample ${sample}`).toBe(step);
      }
    }
    // Sample 3358 is exactly one tick in front of 70 ms, so step 7 holds it (ADR 028).
    const slow = timelineOf("1", { n: 1, d: 22_050 }, "44100");
    expect([3357, 3358].map(slow.stepOfSample)).toEqual([6, 7]);
    // Sample 0 is half a sample in front of the start PTS.
    expect(timelineOf("-3", { n: 1, d: 96_000 }, "96000").stepOfSample(0)).toBe(0);
  });

  it("starts at the sample of a time that is no PTS", () => {
    // 0.035 * 48000 is 1680.0000000000002.
    expect(timelineOf("0", { n: 1, d: 48_048 }, "480480").sampleAt(0.035)).toBe(1680);
  });

  it("plays the last sample of a source that ends directly behind it", () => {
    // The end is at sample 48001.0000052, so sample 48001 is in the source.
    const timeline = timelineOf("0", { n: 1, d: 191_999 }, "192003");
    expect(timeline.end.sample).toBe(48_002);
  });

  it("gives the media time of the PTS of a step (ADR 002)", () => {
    // Step 35 is at 7717.5 ticks, and 0.35 * 22050 is 7717.499999999999.
    const timeBase = { n: 1, d: 22_050 };
    const slow = timelineOf("0", timeBase, "22050");
    const ptsOf = (step: number) =>
      mediaTimeToPts(slow.stepMediaTime(step), 0, "0" as Pts, timeBase);
    expect(ptsOf(35)).toBe("7718");
    expect(ptsOf(36)).toBe("7938");
    expect(slow.stepAt(slow.stepMediaTime(35))).toBe(35);
  });

  it("takes each tick as a step where a tick is longer than half of 10 ms", () => {
    // An MP3 in an AVI has one tick for each frame of 1152 samples.
    const avi = timelineOf("0", { n: 1152, d: 44_100 }, "100");
    const tick = 1152 / 44_100;
    expect(avi.end.lastStep).toBe(99);
    expect(avi.stepAt(2.9 * tick)).toBe(2);
    expect(avi.stepAt(3 * tick)).toBe(3);
    expect(avi.stepMediaTime(3)).toBe(3 * tick);
    expect(avi.outAt("3" as Pts)).toMatchObject({ mediaTime: 3 * tick, lastStep: 2 });
  });

  it("has one step in a source that is not longer than the margin", () => {
    // One sample at 22050 Hz.
    const timeline = timelineOf("0", { n: 1, d: 22_050 }, "1");
    expect(timeline.end).toEqual({ sample: 3, mediaTime: 1 / 22_050, lastStep: 0 });
    // An Out directly behind the start is a stop too.
    const long = timelineOf("0", { n: 1, d: 22_050 }, "22050");
    expect(long.outAt("1" as Pts)).toMatchObject({ sample: 3, lastStep: 0 });
  });

  it("starts in front of the time 0", () => {
    const timeline = timelineOf("-1024", { n: 1, d: 48_000 }, "48000");
    expect(timeline.sourceSecondsOf(0)).toBe(-1024 / 48_000);
    expect(timeline.sampleAt(0)).toBe(0);
    expect(timeline.end.sample).toBe(48_000);
    // A tie rounds away from zero (ADR 002). Sample 0 is then half a sample in front of the start.
    const half = timelineOf("-3", { n: 1, d: 96_000 }, "96000");
    expect(half.sourceSecondsOf(0)).toBe(-2 / 48_000);
    expect(half.mediaTimeOf(1)).toBe(0.5 / 48_000);
    expect(half.sampleAt(0)).toBe(1);
  });

  it("refuses times that the import does not give", () => {
    const source = { videoTimeBase: { n: 1, d: 1000 }, videoStartPts: "0" as Pts };
    const ticks = (value: string) =>
      createAudioTimeline({ ...source, videoDurationTicks: value as TickCount });
    expect(ticks("0")).toBeNull();
    expect(ticks("x")).toBeNull();
    expect(ticks("9".repeat(18))).toBeNull();
    expect(ticks("1000")).not.toBeNull();
  });

  it("refuses a sample that the backend does not take", () => {
    // `sample_of` in Rust takes the samples nearer to the time 0 than 2^51.
    const limit = 2 ** 51;
    const isTaken = (start: number, length: number) =>
      createAudioTimeline({
        videoStartPts: String(start) as Pts,
        videoTimeBase: { n: 1, d: 48_000 },
        videoDurationTicks: String(length) as TickCount,
      }) !== null;
    expect(isTaken(limit - 48_001, 48_000)).toBe(true);
    expect(isTaken(limit - 48_000, 48_000)).toBe(false);
    expect(isTaken(limit, 48_000)).toBe(false);
    // The start is the end that is farther from the time 0 here.
    expect(isTaken(-(limit - 48_000), 48_000)).toBe(true);
    expect(isTaken(-(limit - 1), 48_000)).toBe(true);
    expect(isTaken(-limit, 48_000)).toBe(false);
    expect(isTaken(-limit - 1, 48_000)).toBe(false);
  });

  it("finds each sample again when a tick is much shorter than a sample", () => {
    // A sample then starts less than one tick from a PTS, but not at it. Sample 0 is in front of the start.
    for (const d of [2 ** 31 - 1, 1_000_000_000, 14_112_000]) {
      const timeline = timelineOf("1234567", { n: 1, d }, String(10 * d));
      for (let sample = 1; sample < 5000; sample++) {
        expect(timeline.sampleAt(timeline.mediaTimeOf(sample)), `${d}`).toBe(sample);
      }
    }
  });

  it("finds each PTS again up to the limit of the ticks", () => {
    const limit = 2 ** 49;
    // The finest tick that FFmpeg can name, 1 ns, and a tick with a numerator.
    const timeBases: Rational[] = [
      { n: 1, d: 2 ** 31 - 1 },
      { n: 1, d: 1_000_000_000 },
      { n: 1001, d: 1_000_000_000 },
    ];
    for (const timeBase of timeBases) {
      const refused = createAudioTimeline({
        videoStartPts: "0" as Pts,
        videoTimeBase: timeBase,
        videoDurationTicks: String(limit) as TickCount,
      });
      expect(refused).toBeNull();
      const length = BigInt(limit) - 1n;
      const timeline = timelineOf("0", timeBase, String(length));
      const place = `${timeBase.n}/${timeBase.d}`;
      const { lastStep } = timeline.end;
      const rate = audioStepRate(timeBase);
      for (let back = 0; back < 2000; back++) {
        // The seek to a step, and an Out at the PTS of that step.
        const mediaTime = timeline.stepMediaTime(lastStep - back);
        const pts = mediaTimeToPts(mediaTime, 0, "0" as Pts, timeBase);
        const exact = audioStepTicks(BigInt(lastStep - back), timeBase);
        expect(pts, place).toBe(String(exact));
        expect(timeline.outAt(pts ?? ("" as Pts))?.sample, place).toBe(
          timeline.sampleAt(mediaTime),
        );
        expect(timeline.stepAt(mediaTime), place).toBe(lastStep - back);
        // The last ticks of the source.
        const ticks = length - BigInt(back);
        const time = ptsToMediaTime(String(ticks) as Pts, "0" as Pts, 0, timeBase);
        expect(mediaTimeToPts(time ?? NaN, 0, "0" as Pts, timeBase), place).toBe(
          String(ticks),
        );
        expect(timeline.stepAt(time ?? NaN), place).toBe(
          Number(frameIndexOfTicks(ticks, timeBase, rate, timeBase)),
        );
      }
    }
  });
});
