import { describe, expect, it } from "vitest";
import { sequenceAudioSteps } from "./audioSteps";
import { audioSequence, wav, type AudioFile } from "./audioTestSupport";

describe("sequenceAudioSteps", () => {
  it("has no steps for one clip, for a video, and for a source without facts", () => {
    const { virtual, media } = audioSequence(wav(44_100, 44_100), wav(48_000, 48_000));
    const one = { ...virtual, clips: virtual.clips.slice(0, 1) };
    expect(sequenceAudioSteps(one, media)).toBeNull();
    expect(sequenceAudioSteps(null, media)).toBeNull();
    const videos = Object.fromEntries(
      Object.entries(media).map(([id, { probe }]) => [
        id,
        { probe: { ...probe, audioOnly: undefined } },
      ]),
    );
    expect(sequenceAudioSteps(virtual, videos)).toBeNull();
    const second = media["/1.wav"].probe;
    for (const probe of [
      { ...second, videoTimeBase: null },
      { ...second, videoDurationTicks: null },
    ]) {
      expect(sequenceAudioSteps(virtual, { ...media, "/1.wav": { probe } })).toBeNull();
    }
    expect(sequenceAudioSteps(virtual, { "/0.wav": media["/0.wav"] })).toBeNull();
  });

  describe("the step of a place", () => {
    it("counts from the start of the clip that holds the place", () => {
      // The first clip has 100 steps and a rest of 20 samples, which is step 100.
      const { steps, at } = audioSequence(wav(44_100, 44_120), wav(44_100, 44_120));
      expect(steps.stepAt(0n)).toBe(0n);
      expect(steps.stepAt(43_659n)).toBe(43_659n);
      expect(steps.stepAt(44_099n)).toBe(43_659n);
      expect(steps.stepAt(44_100n)).toBe(44_100n);
      expect(steps.stepAt(44_119n)).toBe(44_100n);
      // The join belongs to the later clip.
      expect(steps.stepAt(44_120n)).toBe(at(1, 0));
      expect(steps.stepAt(44_122n)).toBe(at(1, 0));
      expect(steps.stepAt(at(1, 441))).toBe(at(1, 441));
    });

    it("gives the end, and a place directly in front of it, to the last step", () => {
      // The last step of the second clip is step 98, at 21609. The place in front of it is at its margin.
      const { steps, at } = audioSequence(wav(22_050, 22_050), wav(22_050, 21_800));
      const last = at(1, 21_609);
      expect(last).toBe(43_659n);
      for (const place of [43_658n, 43_659n, 43_849n, 43_850n]) {
        expect(steps.stepAt(place)).toBe(last);
      }
      expect(steps.last).toBe(last);
      expect(steps.stepAt(43_657n)).toBe(at(1, 21_389));
    });

    it("takes a place between two samples down to the sample in front", () => {
      const { steps, at, virtual } = audioSequence(
        wav(44_100, 44_100),
        wav(48_000, 48_000),
      );
      // One sample of the first clip has 160 ticks, and one of the second has 147.
      expect(virtual.clips.map(({ scale }) => scale)).toEqual([160n, 147n]);
      expect(steps.stepAt(at(0, 441))).toBe(at(0, 441));
      expect(steps.stepAt(at(0, 441) - 1n)).toBe(0n);
      expect(steps.stepAt(at(1, 480) - 1n)).toBe(at(1, 0));
    });
  });

  describe("a jump", () => {
    it("is a whole number of steps in a clip, so a jump back returns to the first step", () => {
      // AAC in an AVI: a tick has 16 ms, and it is a step. 1 s is 62.5 steps, so 63.
      const aac: AudioFile = [{ n: 2, d: 125 }, 200];
      const { steps } = audioSequence(aac, aac);
      expect(steps.jump(22n, 1)).toBe(85n);
      expect(steps.jump(85n, -1)).toBe(22n);
      // 5 s behind 22 is 334.5, in the second clip.
      expect(steps.jump(22n, 5)).toBe(335n);
    });

    it("stops at the last step of the clip, also when the time is in the clip", () => {
      // 2 s and one sample at 22050 Hz. That sample is no step, so the last step is step 199.
      const { steps } = audioSequence(wav(22_050, 44_101), wav(44_100, 44_100));
      const last = 2n * 43_880n;
      expect(steps.jump(2n * 22_050n, 1)).toBe(last);
      expect(steps.jump(last, -1)).toBe(2n * 21_830n);
    });

    it("counts from the step that holds the place", () => {
      const { steps } = audioSequence(wav(44_100, 441_000), wav(44_100, 441_000));
      expect(steps.jump(44_099n, 1)).toBe(87_759n);
      expect(steps.jump(44_100n, 1)).toBe(88_200n);
    });

    it("goes to the step at the time in another clip", () => {
      const { steps, at } = audioSequence(
        wav(44_101, 1_323_030),
        wav(48_001, 1_440_030),
        wav(44_100, 1_323_000),
      );
      // The steps of the clips are at whole times of 10 ms here, because each clip has 30 s.
      const place = (index: number, step: number, rate: number) =>
        at(index, Math.round((step * rate) / 100));
      expect(steps.jump(place(2, 301, 44_100), 1)).toBe(place(2, 401, 44_100));
      expect(steps.jump(place(1, 2901, 48_001), 1)).toBe(place(2, 1, 44_100));
      expect(steps.jump(place(2, 1, 44_100), -1)).toBe(place(1, 2901, 48_001));
      expect(steps.jump(place(0, 2999, 44_101), 30)).toBe(place(1, 2999, 48_001));
      expect(steps.jump(place(1, 2999, 48_001), -30)).toBe(place(0, 2999, 44_101));
    });

    it("goes to the step that a click at the time shows, in another clip", () => {
      // The target is 1 s, in the middle of the lane. That is 440.54 samples behind the start of the second
      // clip, whose step 1 starts at 441.
      const { steps, at, virtual } = audioSequence(
        wav(96_000, 95_041),
        wav(44_100, 44_100),
        wav(96_000, 959),
      );
      expect(virtual.totalTicks).toBe(28_224_000n);
      expect(steps.jump(0n, 1)).toBe(steps.stepAt(14_112_000n));
      expect(steps.jump(0n, 1)).toBe(at(1, 0));
    });

    it("leaves the clip when the time is in front of it", () => {
      // An MP3 in an AVI: a tick has 26 ms, and it is a step. Step 38 is at 0.99265 s of the clip, and 1 s is
      // 38.28 steps.
      const mp3: AudioFile = [{ n: 1152, d: 44_100 }, 400];
      const { steps, at } = audioSequence(wav(44_100, 44_100), mp3, mp3);
      expect(steps.jump(at(1, 38), -1)).toBe(at(0, 99 * 441));
      expect(steps.jump(at(1, 39), -1)).toBe(at(1, 1));
      // Step 362 is 38 steps in front of the end of the clip, so the time is 0.007 s behind the end.
      expect(steps.jump(at(1, 362), 1)).toBe(at(2, 0));
      expect(steps.jump(at(1, 361), 1)).toBe(at(1, 399));
      // The start and the end are the limits of the sequence.
      const alone = audioSequence(mp3, mp3).steps;
      expect(alone.jump(38n, -1)).toBe(0n);
      expect(alone.jump(37n, -1)).toBeNull();
      expect(alone.jump(761n, 1)).toBe(799n);
      expect(alone.jump(762n, 1)).toBeNull();
    });

    it("counts from the exact start of a step whose PTS is rounded", () => {
      // Step 2901 at 11025 Hz starts at the tick 319835.25, so its PTS is about 23 µs early. That is one
      // sample of the next clip, and 1 s behind it is then in the step in front.
      const { steps, at } = audioSequence(wav(11_025, 330_750), wav(44_100, 44_100));
      expect(steps.jump(at(0, 319_835), 1)).toBe(at(1, 441));
      expect(steps.jump(at(1, 441), -1)).toBe(at(0, 319_835));
    });

    it("goes to the last step of a clip for a time in the rest of that clip", () => {
      // Each clip has 2 s and 88 samples: step 200 starts at 88200.
      const { steps, at } = audioSequence(wav(44_100, 88_288), wav(44_100, 88_288));
      // 1 s in front of step 0 of the second clip is 88 samples behind step 100.
      expect(steps.jump(at(1, 0), -1)).toBe(at(0, 44_100));
      expect(steps.jump(at(0, 44_100), 1)).toBe(at(0, 88_200));
      // The margin of ADR 028 is one tick at 22050 Hz, so a rest of one tick is no step. The PTS of step
      // 199 is 43879.5, rounded.
      const rest = audioSequence(wav(22_050, 44_101), wav(22_050, 44_100));
      expect(rest.steps.jump(rest.at(0, 22_050), 1)).toBe(rest.at(0, 43_880));
      expect(rest.steps.jump(rest.at(0, 22_271), 1)).toBe(rest.at(1, 221));
    });

    it("is null for a target outside the sequence", () => {
      const { steps, at } = audioSequence(wav(44_100, 44_100), wav(44_100, 44_100));
      expect(steps.jump(at(0, 43_659), -1)).toBeNull();
      expect(steps.jump(0n, 1)).toBe(at(1, 0));
      expect(steps.jump(at(1, 0), -1)).toBe(0n);
      expect(steps.jump(at(1, 0), 1)).toBeNull();
      expect(steps.jump(88_200n, -1)).toBe(at(0, 43_659));
    });
  });
});
