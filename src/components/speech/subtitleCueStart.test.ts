import { describe, expect, it } from "vitest";
import type { MediaProbe } from "@/features/media/types";
import { cueStartOf } from "./subtitleCueStart";
import { testImported } from "./speechTestSupport";

/** 10 s of video at 25 fps, one frame each 40 ms, with the changes of `probe`. */
const probeOf = (probe: Partial<MediaProbe> = {}): MediaProbe =>
  testImported("/a.mp4", 10, 1, probe).probe;

const frameOf = (startMs: number, endMs: number, probe = probeOf()) =>
  cueStartOf({ startMs, endMs }, probe).target.frameIndex;

describe("cueStartOf", () => {
  it.each([
    ["a cue at 0", 0, 1500, 0],
    ["a cue at 0 that is shorter than a frame", 0, 10, 0],
    ["a cue between two frames", 990, 2000, 25],
    ["a cue exactly 2 ms before a frame", 998, 2000, 25],
    ["a cue less than 2 ms before a frame", 999, 2000, 26],
    ["a cue at the start of a frame", 1000, 2000, 26],
    // Frame 26 starts at 1040 ms, after the end of the cue.
    ["a short cue with a frame less than 2 ms after its start", 999, 1020, 25],
    ["a short cue at the start of a frame", 1000, 1040, 25],
    ["a cue inside one frame", 1005, 1035, 25],
    // The last frame is frame 249, at 9960 ms.
    ["a cue before the last frame", 9950, 9999, 249],
    ["a cue inside the last frame", 9970, 10_400, 249],
    ["a cue after the last frame", 10_500, 10_900, 249],
  ])("gives the frame of %s", (_name, startMs, endMs, frame) => {
    const { target, labelSeconds } = cueStartOf({ startMs, endMs }, probeOf());
    expect(target).toEqual({ seconds: startMs / 1000, frameIndex: frame });
    expect(labelSeconds).toBe(frame / 25);
  });

  it("counts frames exactly at a rate that is not whole", () => {
    const ntsc = { n: 30_000, d: 1001 };
    const probe = probeOf({
      avgFrameRate: ntsc,
      rFrameRate: ntsc,
      videoTimeBase: { n: 1, d: 30_000 },
      videoEndPts: "300300" as MediaProbe["videoEndPts"],
    });
    // Frame 30 starts at 1001 ms, and frame 31 at 1034.4 ms.
    expect(frameOf(999, 2000, probe)).toBe(30);
    expect(frameOf(1000, 2000, probe)).toBe(31);
    expect(cueStartOf({ startMs: 999, endMs: 2000 }, probe).labelSeconds).toBe(1.001);
  });

  it("takes the last frame from the first extent that the probe gives", () => {
    const late = [20_000, 21_000] as const;
    expect(
      frameOf(...late, probeOf({ videoEndPts: "8000" as MediaProbe["videoEndPts"] })),
    ).toBe(199);
    expect(frameOf(...late, probeOf({ videoEndPts: null }))).toBe(249);
    // The approximate length ends a few milliseconds after the last frame.
    const approximate = { videoEndPts: null, videoDurationTicks: null };
    expect(
      frameOf(...late, probeOf({ ...approximate, approximateDurationSeconds: 6.01 })),
    ).toBe(149);
    // With no extent, no frame is the last one.
    expect(
      frameOf(...late, probeOf({ ...approximate, approximateDurationSeconds: null })),
    ).toBe(501);
  });

  it.each([
    ["a variable frame rate", { avgFrameRate: { n: 24, d: 1 } }],
    ["no frame rate", { avgFrameRate: null, rFrameRate: null }],
    // One tick is almost one frame, so a tick does not name a frame.
    [
      "a coarse time base",
      {
        avgFrameRate: { n: 24_000, d: 1001 },
        rFrameRate: { n: 24_000, d: 1001 },
        videoTimeBase: { n: 1, d: 24 },
      },
    ],
  ] satisfies [string, Partial<MediaProbe>][])(
    "gives the time of the cue with %s",
    (_name, probe) => {
      expect(cueStartOf({ startMs: 990, endMs: 2000 }, probeOf(probe))).toEqual({
        target: { seconds: 0.99, frameIndex: null },
        labelSeconds: 0.99,
      });
    },
  );
});
