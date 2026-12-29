import { describe, expect, it } from "vitest";
import type { Clip, Pts, TickCount } from "@/types/project";
import type { SequenceSource, SequenceSources } from "./sequence";
import { createTimelineStore } from "./store";
import {
  buildVirtualTimeline,
  clipAtVirtualPts,
  clipStartSeconds,
  fromVirtualPts,
  junctionPtsOf,
  keepsClipPlaces,
  nearestSourcePts,
  toVirtualPts,
} from "./virtualTime";

const pts = (value: string) => value as Pts;
const ticks = (value: string) => value as TickCount;

const sourceA: SequenceSource = {
  id: "A",
  videoTimeBase: { n: 1, d: 90000 },
  videoStartPts: pts("-1800"),
  videoEndPts: pts("898200"), // 10 s
  videoDurationTicks: ticks("900000"),
  approximateDurationSeconds: 10,
};
const sourceB: SequenceSource = {
  id: "B",
  videoTimeBase: { n: 1, d: 1000 },
  videoStartPts: pts("0"),
  videoEndPts: pts("5000"), // 5 s
  videoDurationTicks: ticks("5000"),
  approximateDurationSeconds: 5,
};
const sourceC: SequenceSource = {
  id: "C",
  videoTimeBase: { n: 1, d: 12800 },
  videoStartPts: pts("128000"),
  videoEndPts: pts("179200"), // 4 s
  videoDurationTicks: null,
  approximateDurationSeconds: 4,
};
// An extent from an estimate of 2.123456 s only: 2123456 µs, which 1/1000 does not divide.
const sourceN: SequenceSource = {
  id: "N",
  videoTimeBase: { n: 1, d: 1000 },
  videoStartPts: pts("0"),
  videoEndPts: null,
  videoDurationTicks: null,
  approximateDurationSeconds: 2.123456,
};
const sources: SequenceSources = new Map(
  [sourceA, sourceB, sourceC, sourceN].map((source) => [source.id, source]),
);
const a1: Clip = { id: "a1", sourceId: "A" };
const b1: Clip = { id: "b1", sourceId: "B" };
const c1: Clip = { id: "c1", sourceId: "C" };
const n1: Clip = { id: "n1", sourceId: "N" };

describe("buildVirtualTimeline", () => {
  it("keeps the time base and the PTS of a single clip", () => {
    const timeline = buildVirtualTimeline([a1], sources);
    expect(timeline?.timeBase).toEqual({ n: 1, d: 90000 });
    expect(timeline?.originPts).toBe("-1800");
    for (const value of ["-1800", "0", "3003", "898200"]) {
      expect(
        timeline && toVirtualPts(timeline, { clipId: "a1", pts: pts(value) }),
      ).toBe(value);
    }
    expect(timeline?.totalTicks).toBe(900000n);
  });

  it("keeps a single clip with an estimated extent on its own time base", () => {
    const timeline = buildVirtualTimeline([n1], sources);
    expect(timeline?.timeBase).toEqual({ n: 1, d: 1000 });
    expect(timeline && toVirtualPts(timeline, { clipId: "n1", pts: pts("1234") })).toBe(
      "1234",
    );
  });

  it("finds a time base that every clip divides", () => {
    const timeline = buildVirtualTimeline([a1, b1, c1], sources);
    // lcm(90000, 1000, 12800) = 2880000.
    expect(timeline?.timeBase).toEqual({ n: 1, d: 2880000 });
    expect(timeline?.clips.map((clip) => clip.startTicks)).toEqual([
      0n,
      28800000n,
      43200000n,
    ]);
    expect(timeline?.clips.map((clip) => clip.scale)).toEqual([32n, 2880n, 225n]);
    expect(timeline?.totalTicks).toBe(54720000n);
    expect(timeline?.exact).toBe(true);
  });

  it("puts the end of a clip and the start of the next clip on one virtual PTS", () => {
    const timeline = buildVirtualTimeline([a1, b1, c1], sources);
    if (timeline === null) throw new Error("timeline");
    expect(toVirtualPts(timeline, { clipId: "a1", pts: pts("898200") })).toBe(
      toVirtualPts(timeline, { clipId: "b1", pts: pts("0") }),
    );
    expect(toVirtualPts(timeline, { clipId: "b1", pts: pts("5000") })).toBe(
      toVirtualPts(timeline, { clipId: "c1", pts: pts("128000") }),
    );
  });

  it("divides the estimate when it sets a later start", () => {
    const timeline = buildVirtualTimeline([n1, b1], sources);
    // 2123456/1000000 s reduces to 132716/62500, and lcm(1000, 62500) = 125000.
    expect(timeline?.timeBase).toEqual({ n: 1, d: 125000 });
    expect(timeline?.clips[1]?.startTicks).toBe(265432n);
    expect(timeline?.exact).toBe(false);
  });

  it("refuses audio clips whose exact end is no PTS (ADR 109)", () => {
    // One hour at each rate. The common time base has 8.8e14 ticks a second, and 3 hours of them are more
    // than 2 ** 63.
    const hour = (rate: number, audioOnly = true): SequenceSource => {
      const end = String(3600 * rate);
      return {
        id: String(rate),
        videoTimeBase: { n: 1, d: rate },
        videoStartPts: pts("0"),
        videoEndPts: pts(end),
        videoDurationTicks: ticks(end),
        approximateDurationSeconds: 3600,
        ...(audioOnly ? { audioOnly } : {}),
      };
    };
    const files = [hour(96_001), hour(95_999), hour(96_000)];
    const all = (sourcesOfClips: SequenceSource[]): SequenceSources =>
      new Map(sourcesOfClips.map((file) => [file.id, file]));
    const clips = files.map(({ id }) => ({ id, sourceId: id }));
    const two = buildVirtualTimeline(clips.slice(0, 2), all(files));
    expect(two?.totalTicks).toBe(7200n * 96_001n * 95_999n);
    expect(buildVirtualTimeline(clips, all(files))).toBeNull();
    // The timeline refuses the third clip, and keeps the two that it has.
    const store = createTimelineStore();
    expect(store.getState().insertClips(0, clips.slice(0, 2), files)).toBe(true);
    expect(store.getState().insertClips(2, clips.slice(2), files)).toBe(false);
    expect(store.getState().clips).toHaveLength(2);
    // With a negative start, the end can be a PTS while the length is too large.
    const second = (rate: number, seconds = 1, start = 0): SequenceSource => ({
      ...hour(rate),
      id: `${rate} from ${start}`,
      videoStartPts: pts(String(start)),
      videoEndPts: pts(String(start + rate * seconds)),
      videoDurationTicks: ticks(String(rate * seconds)),
      approximateDurationSeconds: seconds,
    });
    const long = [
      second(1000, 1, -100),
      second(95_999),
      second(96_001),
      second(96_000, 10_422),
    ];
    const longClips = long.map(({ id }) => ({ id, sourceId: id }));
    expect(buildVirtualTimeline(longClips, all(long))).toBeNull();
    expect(buildVirtualTimeline(longClips.slice(0, 3), all(long))).not.toBeNull();
    // Videos keep the axis, without the end.
    const videos = all([hour(96_001, false), hour(95_999, false), hour(96_000, false)]);
    expect(buildVirtualTimeline(clips, videos)).toMatchObject({ totalTicks: null });
  });

  it("keeps the length of videos whose end is a PTS, also when the length is none", () => {
    // One second has 884735999904000 ticks. The sequence starts at -0.1 s, and its length is 10425 s.
    const video = (id: string, d: number, start: number, seconds: number) => ({
      id,
      videoTimeBase: { n: 1, d },
      videoStartPts: pts(String(start)),
      videoEndPts: pts(String(start + seconds * d)),
      videoDurationTicks: ticks(String(seconds * d)),
      approximateDurationSeconds: seconds,
    });
    const files: SequenceSource[] = [
      video("a", 1000, -100, 1),
      video("b", 95_999, 0, 1),
      video("c", 96_001, 0, 1),
      video("d", 96_000, 0, 10_422),
    ];
    const timeline = buildVirtualTimeline(
      files.map(({ id }) => ({ id, sourceId: id })),
      new Map(files.map((file) => [file.id, file])),
    );
    const total = timeline?.totalTicks ?? 0n;
    expect(total).toBe(10_425n * 884_735_999_904_000n);
    expect(total).toBeGreaterThan(2n ** 63n - 1n);
    expect(BigInt(timeline?.originPts ?? "0") + total).toBeLessThan(2n ** 63n);
  });

  it("refuses an empty sequence and an unknown source", () => {
    expect(buildVirtualTimeline([], sources)).toBeNull();
    expect(
      buildVirtualTimeline([{ id: "q", sourceId: "missing" }], sources),
    ).toBeNull();
  });
});

describe("virtual PTS and edit points", () => {
  const timeline = buildVirtualTimeline([a1, b1, c1], sources);
  if (timeline === null) throw new Error("timeline");

  it("goes back to the same edit point on its clip", () => {
    for (const point of [
      { clipId: "a1", pts: pts("-1800") },
      { clipId: "a1", pts: pts("45045") },
      { clipId: "b1", pts: pts("2500") },
      { clipId: "c1", pts: pts("134400") },
    ]) {
      const virtual = toVirtualPts(timeline, point);
      expect(virtual && fromVirtualPts(timeline, virtual, point.clipId)).toEqual(point);
    }
  });

  it("refuses a virtual PTS off the tick grid of the named clip", () => {
    const virtual = toVirtualPts(timeline, { clipId: "b1", pts: pts("1") });
    if (virtual === null) throw new Error("virtual");
    const off = (BigInt(virtual) + 1n).toString() as Pts;
    expect(fromVirtualPts(timeline, off, "b1")).toBeNull();
    expect(fromVirtualPts(timeline, virtual, "zz")).toBeNull();
  });

  it("names the tick of a clip that holds a virtual PTS", () => {
    const [, clip] = timeline.clips;
    const start = BigInt(toVirtualPts(timeline, { clipId: "b1", pts: pts("7") }) ?? "");
    const next = BigInt(toVirtualPts(timeline, { clipId: "b1", pts: pts("8") }) ?? "");
    expect(next - start).toBeGreaterThan(1n);
    const tickAt = (value: bigint) =>
      nearestSourcePts(timeline, clip, pts(String(value)));
    expect(tickAt(start - 1n)).toBe("6");
    expect(tickAt(start)).toBe("7");
    expect(tickAt(next - 1n)).toBe("7");
    expect(tickAt(next)).toBe("8");
    // The same holds in front of the clip.
    const first = BigInt(toVirtualPts(timeline, { clipId: "b1", pts: pts("0") }) ?? "");
    expect(tickAt(first - 1n)).toBe("-1");
  });

  it("gives a junction to the later clip", () => {
    const junction = toVirtualPts(timeline, { clipId: "b1", pts: pts("0") });
    if (junction === null) throw new Error("junction");
    expect(clipAtVirtualPts(timeline, junction)?.clipId).toBe("b1");
    const before = (BigInt(junction) - 1n).toString() as Pts;
    expect(clipAtVirtualPts(timeline, before)?.clipId).toBe("a1");
    expect(clipAtVirtualPts(timeline, pts("-99999999"))?.clipId).toBe("a1");
  });

  it("gives the PTS of each junction, which is the start of the later clip", () => {
    const junctions = junctionPtsOf(timeline);
    expect(junctions).toEqual([
      toVirtualPts(timeline, { clipId: "b1", pts: pts("0") }),
      toVirtualPts(timeline, { clipId: "c1", pts: pts("128000") }),
    ]);
    expect(junctions.map((value) => clipAtVirtualPts(timeline, value)?.clipId)).toEqual(
      ["b1", "c1"],
    );
    // The origin of this sequence is not 0, and it counts.
    expect(timeline.originPts).not.toBe("0");
    const single = buildVirtualTimeline([a1], sources);
    expect(single && junctionPtsOf(single)).toEqual([]);
  });

  it("gives no junction at a clip with no range", () => {
    const unknown: SequenceSource = { ...sourceB, id: "U", videoStartPts: null };
    const withUnknown = buildVirtualTimeline(
      [a1, { id: "u1", sourceId: "U" }, c1],
      new Map([...sources, ["U", unknown]]),
    );
    if (withUnknown === null) throw new Error("timeline");
    expect(withUnknown.clips.map((clip) => clip.rangeStart)).toEqual([
      -1800n,
      null,
      128000n,
    ]);
    expect(junctionPtsOf(withUnknown)).toEqual([
      toVirtualPts(withUnknown, { clipId: "c1", pts: pts("128000") }),
    ]);
  });

  it("finds each clip at its place on another axis, also with more clips behind them", () => {
    const { n, d } = timeline.timeBase;
    const kept = [
      buildVirtualTimeline([a1, b1, c1], sources),
      buildVirtualTimeline([a1, b1, c1, { id: "a2", sourceId: "A" }], sources),
      // The same time base in other terms.
      { ...timeline, timeBase: { n: 2 * n, d: 2 * d } },
    ];
    for (const now of kept) {
      if (now === null) throw new Error("timeline");
      expect(now).not.toBe(timeline);
      expect(keepsClipPlaces(timeline, now)).toBe(true);
    }
    const others = [
      buildVirtualTimeline([a1, c1, b1], sources),
      buildVirtualTimeline([a1, b1], sources),
      { ...timeline, timeBase: { n: 2 * n, d } },
      { ...timeline, originPts: pts("7") },
      ...[{ clipId: "x1" }, { startTicks: 1n }].map((change) => ({
        ...timeline,
        clips: timeline.clips.map((clip, index) =>
          index === 1 ? { ...clip, ...change } : clip,
        ),
      })),
    ];
    for (const now of others) {
      if (now === null) throw new Error("timeline");
      expect(keepsClipPlaces(timeline, now)).toBe(false);
    }
  });

  it("gives the start of each clip in seconds", () => {
    expect(clipStartSeconds(timeline, "a1")).toBe(0);
    expect(clipStartSeconds(timeline, "b1")).toBe(10);
    expect(clipStartSeconds(timeline, "c1")).toBe(15);
    expect(clipStartSeconds(timeline, "zz")).toBeNull();
  });
});
