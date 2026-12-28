import { describe, expect, it } from "vitest";
import { rationalsEqual } from "@/lib/time";
import { frameBoundaryMarginSeconds, frameIndexOfTicks } from "@/lib/timecode";
import type { Pts, Rational, TickCount } from "@/types/project";
import {
  audioStepRate,
  audioStepSeconds,
  audioStepTicks,
  capAudioStep,
  lastAudioStep,
  lastAudioStepPts,
  nominalFrameAt,
} from "./audioSource";

const TENTH: Rational = { n: 100, d: 1 };

/** The step ticks of the first steps on a time base of 1/`d`. */
const firstSteps = (d: number) =>
  [0n, 1n, 2n, 3n].map((step) => audioStepTicks(step, { n: 1, d }));

const lastOf = (d: number, ticks: number, n = 1) =>
  lastAudioStep({
    audioOnly: true,
    videoTimeBase: { n, d },
    videoDurationTicks: String(ticks) as TickCount,
  });

describe("the steps of an audio source (ADR 109)", () => {
  it("has 100 steps in a second, or one step for each tick when a tick is long", () => {
    for (const d of [100, 200, 1000, 8000, 22_050, 44_100, 14_112_000]) {
      expect(audioStepRate({ n: 1, d })).toEqual(TENTH);
    }
    // An MP3 in an AVI: 1152 samples at 44100 Hz, about 26 ms.
    const long = audioStepRate({ n: 1152, d: 44_100 });
    expect(rationalsEqual(long, { n: 44_100, d: 1152 })).toBe(true);
    // A tick of 5.3 ms, and 10 ms is no whole number of ticks.
    expect(audioStepRate({ n: 1, d: 190 })).toEqual({ n: 190, d: 1 });
  });

  it("starts each step at the nearest tick, and a tie goes up (ADR 002)", () => {
    expect(firstSteps(44_100)).toEqual([0n, 441n, 882n, 1323n]);
    // 220.5 and 661.5 ticks.
    expect(firstSteps(22_050)).toEqual([0n, 221n, 441n, 662n]);
    // 480.48, 960.96 and 1441.44 ticks.
    expect(firstSteps(48_048)).toEqual([0n, 480n, 961n, 1441n]);
    expect(audioStepTicks(7n, { n: 1152, d: 44_100 })).toBe(7n);
    expect(audioStepSeconds(1, { n: 1, d: 22_050 })).toBe(221 / 22_050);
  });

  it("ends with the step that starts in front of the end by more than the margin", () => {
    expect(lastOf(44_100, 44_100)).toBe(99n);
    // One tick of 23 µs is longer than the margin of 1 µs.
    expect(lastOf(44_100, 44_101)).toBe(100n);
    // At 22050 Hz, the margin is one tick.
    expect(lastOf(22_050, 22_051)).toBe(99n);
    expect(lastOf(22_050, 22_052)).toBe(100n);
    expect(lastOf(44_100, 10, 1152)).toBe(9n);
    // An audio source always has one step.
    expect(lastOf(22_050, 1)).toBe(0n);
  });

  it("gives no later step to the end, and no limit to a video", () => {
    const facts = {
      videoTimeBase: { n: 1, d: 44_100 },
      videoDurationTicks: "44100" as TickCount,
    };
    const audio = { ...facts, audioOnly: true };
    expect(capAudioStep(98n, audio)).toBe(98n);
    expect(capAudioStep(100n, audio)).toBe(99n);
    expect(lastAudioStep(facts)).toBeNull();
    expect(capAudioStep(100n, facts)).toBe(100n);
    expect(lastAudioStep({ ...audio, videoDurationTicks: null })).toBeNull();
    const videoStartPts = "2112" as Pts;
    expect(lastAudioStepPts({ ...audio, videoStartPts })).toBe(2112n + 43_659n);
    expect(lastAudioStepPts({ ...audio, videoStartPts: null })).toBeNull();
    expect(lastAudioStepPts({ ...facts, videoStartPts })).toBeNull();
  });

  it("counts the step of a place from its PTS with whole numbers", () => {
    // At these rates, the margin of ADR 028 is one tick, and the tick in front of some steps is exactly
    // at it. The sum of two doubles can come out on either side.
    for (const d of [11_025, 22_050]) {
      const videoTimeBase = { n: 1, d };
      const extent = String(3 * d) as TickCount;
      const facts = { videoTimeBase, videoDurationTicks: extent };
      const audio = { ...facts, audioOnly: true };
      const margin = frameBoundaryMarginSeconds(TENTH, videoTimeBase);
      for (let tick = 0; tick <= 3 * d; tick++) {
        const exact = frameIndexOfTicks(
          BigInt(tick),
          videoTimeBase,
          TENTH,
          videoTimeBase,
        );
        const step = nominalFrameAt(audio, tick / d, TENTH);
        expect(step).toBe(Math.min(Number(exact), 299));
        // A video keeps the rule with doubles, and has no last frame here.
        expect(nominalFrameAt(facts, tick / d, TENTH)).toBe(
          Math.floor((tick / d + margin) * 100),
        );
      }
    }
    // A place between two ticks, which a playback and a click in the ruler of a video have.
    const audio = {
      audioOnly: true,
      videoTimeBase: { n: 1, d: 44_100 },
      videoDurationTicks: "441000" as TickCount,
    };
    expect(nominalFrameAt(audio, 0.0299999, TENTH)).toBe(3);
    expect(nominalFrameAt(audio, 0.02999, TENTH)).toBe(2);
    expect(nominalFrameAt(audio, 11, TENTH)).toBe(999);
  });
});
