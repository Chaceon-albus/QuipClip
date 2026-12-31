import { describe, expect, it, vi } from "vitest";
import {
  pts,
  testImported,
  testSource,
  TWO_CLIPS,
  twoClipTimeline,
} from "@/components/speech/speechTestSupport";
import type {
  McpAction,
  McpActionOutcome,
  McpPlaybackAction,
} from "@/features/mcpProject/action";
import type { MediaProbe } from "@/features/media";
import type { SegmentEdit } from "@/features/timeline/types";
import { elapsedSecondsToPts } from "@/lib/time";
import type { Rational, TickCount } from "@/types/project";
import { createMcpActionRunner, type McpActionDependencies } from "./mcpActions";
import type { ShortcutCommand, ShortcutSnapshot } from "./shortcutCommands";

const OWNER = "a".repeat(32);
const OTHER = "b".repeat(32);
const ACCEPTED = { ok: true };
const refusal = (error: string) => ({ ok: false, error });

/**
 * A runner over a real timeline with the clips `a1` and `b1` of 10 s, and a fake playback. `probe`
 * replaces facts of the probe of the source `A`.
 */
function harness({
  timeline = twoClipTimeline(),
  playback: fields = {},
  probe = {},
}: {
  timeline?: ReturnType<typeof twoClipTimeline>;
  playback?: object;
  probe?: Partial<MediaProbe>;
} = {}) {
  const state = {
    isAttached: true,
    isReady: true,
    isPlaying: false,
    isRecalibrating: false,
    switching: false,
    hasDeferredNavigation: false,
    programRun: null,
    calibrationStatus: "ready",
    presentedFrame: null,
    seekTargetSeconds: null,
    play: vi.fn(),
    pause: vi.fn(),
    ...fields,
  };
  const media: NonNullable<ShortcutSnapshot["media"]> = {
    A: testImported("/a.mp4", 10, 1, probe),
    B: testImported("/b.mp4", 20, 2),
  };
  const playback = {
    store: { getState: () => state },
    seekToClipTime: vi.fn<McpActionDependencies["playback"]["seekToClipTime"]>(),
    dropPlayIntent: vi.fn(),
  };
  const facts = { busy: false, opening: false, hasMedia: true };
  const runCommand = vi.fn<(command: ShortcutCommand) => void>();
  const run = createMcpActionRunner({
    isBusy: () => facts.busy,
    isExportOpening: () => facts.opening,
    readSnapshot: () => ({
      probe: facts.hasMedia ? media.A.probe : null,
      playback: state as unknown as ShortcutSnapshot["playback"],
      timeline: timeline.getState(),
      viewport: { zoom: 1, maxZoom: 1 },
      media,
    }),
    runCommand,
    timeline: () => timeline.getState(),
    playback: playback as unknown as McpActionDependencies["playback"],
  });
  return {
    timeline,
    state,
    playback,
    facts,
    runCommand,
    run,
    control: (control: McpPlaybackAction): McpActionOutcome =>
      run({ tool: "control_playback", control }, OWNER),
    select: (segmentId: string) => run({ tool: "select_segment", segmentId }, OWNER),
    edit: (edit: SegmentEdit, owner = OWNER) =>
      run({ tool: "edit_segment", edit }, owner),
    openExport: (scope: "all" | "selected") =>
      run({ tool: "open_export", scope }, OWNER),
  };
}

describe("control_playback", () => {
  it("plays and pauses, and never toggles", () => {
    const paused = harness();
    expect(paused.control({ action: "pause" })).toEqual(ACCEPTED);
    // A pause here would stop the play that shows the first frame.
    expect(paused.state.pause).not.toHaveBeenCalled();
    expect(paused.control({ action: "play" })).toEqual(ACCEPTED);
    expect(paused.state.play).toHaveBeenCalledOnce();

    const playing = harness({ playback: { isPlaying: true } });
    expect(playing.control({ action: "play" })).toEqual(ACCEPTED);
    expect(playing.state.play).not.toHaveBeenCalled();
    expect(playing.control({ action: "pause" })).toEqual(ACCEPTED);
    expect(playing.state.pause).toHaveBeenCalledOnce();
  });

  it("keeps a program play for a play, and ends it for a pause", () => {
    const h = harness({
      playback: { programRun: { action: "program", part: 1, count: 2 } },
    });
    expect(h.control({ action: "play" })).toEqual(ACCEPTED);
    expect(h.state.play).not.toHaveBeenCalled();
    expect(h.control({ action: "pause" })).toEqual(ACCEPTED);
    expect(h.state.pause).toHaveBeenCalledOnce();
  });

  it("does not lose a seek that waits", () => {
    const switching = harness({ playback: { switching: true, isReady: false } });
    for (const action of ["play", "stepForward", "stepBackward"] as const) {
      expect(switching.control({ action })).toEqual(refusal("busy"));
    }
    // The pause ends the play at the target, and the seek stays.
    expect(switching.control({ action: "pause" })).toEqual(ACCEPTED);
    expect(switching.playback.dropPlayIntent).toHaveBeenCalledOnce();
    expect(switching.state.pause).not.toHaveBeenCalled();
    expect(switching.runCommand).not.toHaveBeenCalled();

    const deferred = harness({
      playback: { hasDeferredNavigation: true, calibrationStatus: "calibrating" },
    });
    expect(deferred.control({ action: "play" })).toEqual(refusal("busy"));
    expect(deferred.state.play).not.toHaveBeenCalled();
  });

  it("runs the frame step of a key press", () => {
    const h = harness();
    expect(h.control({ action: "stepForward" })).toEqual(ACCEPTED);
    expect(h.control({ action: "stepBackward" })).toEqual(ACCEPTED);
    expect(h.runCommand.mock.calls).toEqual([
      [{ kind: "seekNominal", frames: 1, held: false }],
      [{ kind: "seekNominal", frames: -1, held: false }],
    ]);
  });

  it("is not available without a preview that can play", () => {
    for (const playback of [
      { isReady: false },
      { isAttached: false },
      { decodeStall: { atSeconds: 1 } },
    ]) {
      const h = harness({ playback });
      expect(h.control({ action: "play" })).toEqual(refusal("actionUnavailable"));
      expect(h.control({ action: "stepForward" })).toEqual(
        refusal("actionUnavailable"),
      );
      expect(h.state.play).not.toHaveBeenCalled();
      expect(h.runCommand).not.toHaveBeenCalled();
    }
    const empty = harness();
    empty.facts.hasMedia = false;
    expect(empty.control({ action: "pause" })).toEqual(refusal("actionUnavailable"));
  });

  it("seeks to a time of a clip, and to the start of a clip", () => {
    const h = harness();
    const options = { keepPlaying: true };
    // The last millisecond before the exact end of the clip.
    expect(h.control({ action: "seek", clipId: "b1", atMs: 9999 })).toEqual(ACCEPTED);
    expect(h.control({ action: "selectClip", clipId: "a1" })).toEqual(ACCEPTED);
    expect(h.playback.seekToClipTime.mock.calls).toEqual([
      ["b1", { seconds: 9.999, frameIndex: null }, options],
      ["a1", { seconds: 0, frameIndex: null }, options],
    ]);
  });

  it("refuses a time outside the clip, and a clip that is not on the sequence", () => {
    const h = harness();
    expect(h.control({ action: "seek", clipId: "b1", atMs: 10_000 })).toEqual(
      refusal("rangeOutOfBounds"),
    );
    expect(h.control({ action: "seek", clipId: "gone", atMs: 0 })).toEqual(
      refusal("clipNotFound"),
    );
    expect(h.control({ action: "selectClip", clipId: "gone" })).toEqual(
      refusal("clipNotFound"),
    );
    expect(h.playback.seekToClipTime).not.toHaveBeenCalled();
  });

  // Both ends lie between the ticks 101 and 102 of the source. Frame 30 holds 1016 ms, and its middle
  // is at 1.016667 s.
  it.each([
    { end: 1.0165, target: { seconds: 1.01, frameIndex: null } },
    { end: 1.0168, target: { seconds: 1.016, frameIndex: 30 } },
  ])("tests the middle of a frame against an estimated end of $end s", (item) => {
    const rate = { n: 30, d: 1 };
    const facts = {
      videoTimeBase: { n: 1, d: 100 },
      videoEndPts: null,
      videoDurationTicks: null,
      approximateDurationSeconds: item.end,
    };
    const timeline = twoClipTimeline(
      [],
      [{ ...testSource("A"), ...facts }, testSource("B")],
    );
    const probe = { ...facts, avgFrameRate: rate, rFrameRate: rate };
    const h = harness({ timeline, probe });
    expect(h.control({ action: "seek", clipId: "a1", atMs: 1016 })).toEqual(ACCEPTED);
    expect(h.playback.seekToClipTime.mock.calls).toEqual([
      ["a1", item.target, { keepPlaying: true }],
    ]);
    expect(h.control({ action: "seek", clipId: "a1", atMs: 1017 })).toEqual(
      refusal("rangeOutOfBounds"),
    );
  });

  it("tells when the one clip of a timeline cannot take the seek", () => {
    const load = (source: Partial<ReturnType<typeof testSource>> = {}) => {
      const timeline = twoClipTimeline();
      const loaded = timeline
        .getState()
        .loadSequence(
          [{ id: "a1", sourceId: "A" }],
          [{ ...testSource("A"), ...source }],
          [],
        );
      expect(loaded.ok).toBe(true);
      return timeline;
    };
    const seek = { action: "seek", clipId: "a1", atMs: 1 } as const;
    const loading = harness({ timeline: load(), playback: { isReady: false } });
    expect(loading.control(seek)).toEqual(refusal("actionUnavailable"));
    expect(loading.playback.seekToClipTime).not.toHaveBeenCalled();

    // Nothing gives the length, so only the start is known to be on the clip.
    const endless = harness({
      timeline: load({
        videoEndPts: null,
        videoDurationTicks: null,
        approximateDurationSeconds: null,
      }),
    });
    expect(endless.control(seek)).toEqual(refusal("actionUnavailable"));
    expect(endless.control({ action: "selectClip", clipId: "a1" })).toEqual(ACCEPTED);
  });
});

describe.each([1, 2])("a seek on a coarse time base, with %i clip(s)", (clipCount) => {
  const START = 7n;
  const FPS_25 = { n: 25, d: 1 };
  const FPS_29_97 = { n: 30_000, d: 1001 };
  const rates = (avgFrameRate: Rational | null, rFrameRate = avgFrameRate) => ({
    avgFrameRate,
    rFrameRate,
  });

  /**
   * Seeks on the clip `a1`, whose source has `ticks` ticks of 1/`perSecond` from the PTS `START`. A
   * second clip, on another time base, gives the virtual axis shorter ticks than the source has.
   */
  const seekOn = (
    ticks: number,
    perSecond: number,
    probe: Partial<MediaProbe>,
    atMs: number,
  ) => {
    const facts = {
      videoTimeBase: { n: 1, d: perSecond },
      videoStartPts: pts(String(START)),
      videoEndPts: pts(String(START + BigInt(ticks))),
      videoDurationTicks: String(ticks) as TickCount,
      approximateDurationSeconds: ticks / perSecond,
    };
    const kind = probe.audioOnly === true ? { audioOnly: true } : {};
    const timeline = twoClipTimeline();
    const loaded = timeline.getState().loadSequence(
      TWO_CLIPS.slice(0, clipCount),
      [
        { ...testSource("A"), ...facts, ...kind },
        { ...testSource("B"), ...kind },
      ],
      [],
    );
    expect(loaded.ok).toBe(true);
    const h = harness({ timeline, probe: { ...facts, ...probe } });
    const outcome = h.control({ action: "seek", clipId: "a1", atMs });
    return { outcome, target: h.playback.seekToClipTime.mock.calls[0]?.[1] };
  };

  /** The ticks from the start of the source to the PTS that the playback makes of `seconds`. */
  const ticksOf = (seconds: number, perSecond: number): bigint | null => {
    const value = elapsedSecondsToPts(seconds, pts(String(START)), {
      n: 1,
      d: perSecond,
    });
    return value === null ? null : BigInt(value) - START;
  };

  it("names the frame that holds a time whose nearest tick is a later frame", () => {
    // The nearest tick of 999 ms is 25, the exclusive end of the clip.
    expect(ticksOf(0.999, 25)).toBe(25n);
    expect(seekOn(25, 25, rates(FPS_25), 999)).toEqual({
      outcome: ACCEPTED,
      target: { seconds: 0.999, frameIndex: 24 },
    });
    expect(seekOn(25, 25, rates(FPS_25), 39).target).toEqual({
      seconds: 0.039,
      frameIndex: 0,
    });
  });

  it("keeps a time whose nearest tick is in the frame that holds it", () => {
    for (const atMs of [40, 960, 970]) {
      expect(seekOn(25, 25, rates(FPS_25), atMs).target).toEqual({
        seconds: atMs / 1000,
        frameIndex: null,
      });
    }
    // 41 ms is 24.6 ticks, and frame 1 has the ticks 24 to 47.
    expect(seekOn(600, 600, rates(FPS_25), 41).target).toEqual({
      seconds: 0.041,
      frameIndex: null,
    });
  });

  it("still refuses the exact end of the clip", () => {
    expect(seekOn(25, 25, rates(FPS_25), 1000)).toEqual({
      outcome: refusal("rangeOutOfBounds"),
      target: undefined,
    });
  });

  it("names no frame after the last one", () => {
    // With its margin of one tick, the tick 600 has the index 30, and the last frame is 29.
    expect(seekOn(601, 600, rates(FPS_29_97), 1001).target).toEqual({
      seconds: 1.001,
      frameIndex: 29,
    });
  });

  it("goes to the last tick when the middle of the last frame is after the end", () => {
    // Frame 24 starts at the tick 576, the last one, and its middle would be the tick 588.
    const { target } = seekOn(577, 600, rates(FPS_25), 961);
    expect(target).toEqual({ seconds: 0.96, frameIndex: null });
    expect(ticksOf(0.96, 600)).toBe(576n);
  });

  it.each([
    ["a variable rate", rates({ n: 24, d: 1 }, FPS_25)],
    ["no rate", rates(null)],
    ["a rate with no exact grid", rates(FPS_29_97)],
  ])("goes no further than the last tick with %s", (_name, probe) => {
    expect(seekOn(25, 25, probe, 999)).toEqual({
      outcome: ACCEPTED,
      target: { seconds: 0.96, frameIndex: null },
    });
    expect(ticksOf(0.96, 25)).toBe(24n);
    // Before the end, the nearest tick stays the target.
    expect(seekOn(25, 25, probe, 39).target).toEqual({
      seconds: 0.039,
      frameIndex: null,
    });
  });

  it("keeps the time in an audio source, up to its last tick", () => {
    const probe = { audioOnly: true, ...rates({ n: 100, d: 1 }) };
    // 999 ms is 44055.9 ticks, and the clip ends at the tick 44056.
    expect(ticksOf(0.999, 44_100)).toBe(44_056n);
    const { target } = seekOn(44_056, 44_100, probe, 999);
    expect(target).toEqual({ seconds: 44_055 / 44_100, frameIndex: null });
    expect(ticksOf(44_055 / 44_100, 44_100)).toBe(44_055n);
    // 499 ms is 22005.9 ticks. The step of 10 ms that holds it is not the target.
    expect(seekOn(44_056, 44_100, probe, 499).target).toEqual({
      seconds: 0.499,
      frameIndex: null,
    });
  });
});

describe("select_segment", () => {
  it("selects one segment", () => {
    const h = harness();
    h.timeline.getState().selectAllSegments();
    expect(h.select("y")).toEqual({ ok: true, segmentId: "y" });
    expect(h.timeline.getState().selectedSegmentIds).toEqual(["y"]);
    expect(h.select("gone")).toEqual(refusal("segmentNotFound"));
    expect(h.timeline.getState().selectedSegmentIds).toEqual(["y"]);
  });

  it("keeps a pending In", () => {
    const h = harness();
    h.timeline.getState().markIn(pts("0"));
    const { pendingIn } = h.timeline.getState();
    expect(pendingIn).not.toBeNull();
    expect(h.select("x")).toEqual(refusal("busy"));
    expect(h.timeline.getState()).toMatchObject({ pendingIn, currentSegmentId: null });
  });
});

describe("edit_segment", () => {
  const CREATE = {
    action: "create",
    start: { clipId: "a1", pts: pts("3000") },
    end: { clipId: "a1", pts: pts("4000") },
    name: "Intro",
  } satisfies SegmentEdit;

  it("makes the edit for the owner of the request, who alone can undo it", () => {
    const h = harness();
    const created = h.edit(CREATE);
    expect(created).toMatchObject({ ok: true, changed: true });
    const { sequenceSegments } = h.timeline.getState();
    expect(sequenceSegments).toHaveLength(3);
    expect(sequenceSegments[2]).toEqual({
      id: created.ok ? created.segmentId : null,
      inClipId: "a1",
      inPts: "3000",
      outClipId: "a1",
      outPts: "4000",
      name: "Intro",
    });
    expect(h.edit({ action: "undo" }, OTHER)).toEqual(refusal("historyUnavailable"));
    expect(h.timeline.getState().sequenceSegments).toBe(sequenceSegments);
    expect(h.edit({ action: "undo" })).toMatchObject({ ok: true, changed: true });
    expect(h.timeline.getState().sequenceSegments).toHaveLength(2);
  });

  it("does not take back an edit of the user", () => {
    const h = harness();
    h.timeline.getState().renameSegment("x", "Mine");
    expect(h.edit({ action: "undo" })).toEqual(refusal("historyUnavailable"));
    expect(h.timeline.getState().sequenceSegments[0]?.name).toBe("Mine");
  });

  it("tells an unknown clip from bounds that are not valid", () => {
    const h = harness();
    const gone = { clipId: "gone", pts: pts("0") };
    expect(h.edit({ ...CREATE, end: gone })).toEqual(refusal("clipNotFound"));
    expect(h.edit({ action: "update", segmentId: "x", start: gone })).toEqual(
      refusal("clipNotFound"),
    );
    // A half-open range with no length.
    expect(h.edit({ ...CREATE, end: CREATE.start })).toEqual(refusal("invalidEdit"));
    expect(h.edit({ action: "delete", segmentId: "gone" })).toEqual(
      refusal("segmentNotFound"),
    );
    expect(h.timeline.getState().canUndo).toBe(false);
  });

  it("does not take the last segment from an export that still opens", () => {
    const h = harness({ timeline: twoClipTimeline([]) });
    const created = h.edit(CREATE);
    if (!created.ok || created.segmentId === undefined) {
      throw new Error("the segment was not created");
    }
    const { segmentId } = created;
    h.facts.opening = true;
    const before = h.timeline.getState();
    const edits: SegmentEdit[] = [
      CREATE,
      { action: "update", segmentId, name: "Other" },
      { action: "delete", segmentId },
      { action: "reorder", segmentIds: [segmentId] },
      // The undo of the create also takes the last segment away.
      { action: "undo" },
      { action: "redo" },
    ];
    for (const edit of edits) {
      expect(h.edit(edit)).toEqual(refusal("busy"));
    }
    expect(h.timeline.getState()).toBe(before);

    // The refusal ends with the open step, and the history of the client is still there.
    h.facts.opening = false;
    expect(h.edit({ action: "undo" })).toMatchObject({ ok: true, changed: true });
    expect(h.timeline.getState().sequenceSegments).toHaveLength(0);
  });
});

describe("open_export", () => {
  it("runs the command of Export and of Export Selected Segments", () => {
    const h = harness();
    expect(h.openExport("all")).toEqual(ACCEPTED);
    h.timeline.getState().selectSegment("y");
    expect(h.openExport("selected")).toEqual(ACCEPTED);
    expect(h.runCommand.mock.calls).toEqual([
      [{ kind: "export" }],
      [{ kind: "exportSelectedSegments", segmentIds: ["y"] }],
    ]);
  });

  it("never opens another scope for an empty one", () => {
    const h = harness();
    expect(h.openExport("selected")).toEqual(refusal("actionUnavailable"));
    const empty = harness({ timeline: twoClipTimeline([]) });
    expect(empty.openExport("all")).toEqual(refusal("actionUnavailable"));
    expect(h.runCommand).not.toHaveBeenCalled();
    expect(empty.runCommand).not.toHaveBeenCalled();
  });

  it("tells when an earlier open still runs", () => {
    const h = harness();
    h.facts.opening = true;
    expect(h.openExport("all")).toEqual(refusal("busy"));
    expect(h.runCommand).not.toHaveBeenCalled();
  });

  it("lets a client seek and select while it opens", () => {
    const h = harness();
    h.facts.opening = true;
    expect(h.control({ action: "seek", clipId: "b1", atMs: 500 })).toEqual(ACCEPTED);
    expect(h.playback.seekToClipTime).toHaveBeenCalledOnce();
    expect(h.select("y")).toEqual({ ok: true, segmentId: "y" });
  });
});

describe("a busy window", () => {
  it("does no action at all", () => {
    const h = harness();
    h.facts.busy = true;
    const before = h.timeline.getState();
    const actions: McpAction[] = [
      { tool: "control_playback", control: { action: "play" } },
      { tool: "control_playback", control: { action: "selectClip", clipId: "a1" } },
      { tool: "select_segment", segmentId: "x" },
      { tool: "edit_segment", edit: { action: "delete", segmentId: "x" } },
      { tool: "open_export", scope: "all" },
    ];
    for (const action of actions) {
      expect(h.run(action, OWNER)).toEqual(refusal("busy"));
    }
    expect(h.timeline.getState()).toBe(before);
    expect(h.state.play).not.toHaveBeenCalled();
    expect(h.playback.seekToClipTime).not.toHaveBeenCalled();
    expect(h.runCommand).not.toHaveBeenCalled();
  });
});
