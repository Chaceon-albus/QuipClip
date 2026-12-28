import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { ShortcutAction } from "@/components/layout/shortcutBindings";
import { planShortcutCommand } from "@/components/layout/shortcutCommands";
import { getSourceRevisionKey } from "@/features/media/sourceIdentity";
import type { ImportMediaResult } from "@/features/media/types";
import { createPlaybackStore } from "@/features/playback";
import { RUN_LEAD_FRAMES } from "@/features/playback/audio/audioPlayer";
import { createAudioTimeline } from "@/features/playback/audio/audioTimeline";
import { createPcmWindows } from "@/features/playback/audio/pcmWindows";
import { FakeOutput, FakeWindows, settle } from "@/features/playback/audio/testSupport";
import { scrubCue } from "@/features/playback/cue";
import { sequenceAudioSteps } from "@/features/sequence/audioSteps";
import { createSequencePlayback } from "@/features/sequence/playback";
import { virtualMediaOf } from "@/features/sequence/virtualMedia";
import type { SequenceSource } from "@/features/timeline/sequence";
import { createTimelineStore } from "@/features/timeline/store";
import { MILLISECONDS_TIMECODE_DISPLAY } from "@/lib/timecode";
import type { Clip, Pts, TickCount } from "@/types/project";
import { startAudioPreview, type AudioPreview } from "./audioPreview";
import type { DecodeFailureTrigger } from "./decodeFailure";
import { planTimecodeEntrySeek } from "./timecodeEntrySeek";

/**
 * The audio player with the real playback store and the real sequence playback (ADR 109). The windows
 * and the output are fakes.
 */

const RATE = 48_000;
/** The ticks of one step of 10 ms. */
const STEP = 441;

/** An audio source. One tick is one sample. */
function audio(path: string, seconds: number, rate = 44_100) {
  const ticks = String(Math.round(seconds * rate));
  const probe = {
    videoTimeBase: { n: 1, d: rate },
    videoStartPts: "0" as Pts,
    videoEndPts: ticks as Pts,
    videoDurationTicks: ticks as TickCount,
    approximateDurationSeconds: seconds,
    avgFrameRate: { n: 100, d: 1 },
    rFrameRate: { n: 100, d: 1 },
    reportedFrameCount: null,
    audioOnly: true,
  };
  const revision = { path, size: 1024, mtime: 1_724_976_000 };
  const clip: Clip = { id: `clip of ${path}`, sourceId: path };
  const facts: SequenceSource = { id: path, ...probe };
  return {
    media: { ...revision, fileName: path.slice(1), probe } as ImportMediaResult,
    playback: { ...revision, ...probe, anchorMediaTime: 0 },
    probe,
    clip,
    facts,
    key: getSourceRevisionKey(revision),
  };
}
type Audio = ReturnType<typeof audio>;

const A = audio("/a.m4a", 10);
const B = audio("/b.m4a", 10);

function setup(...sources: Audio[]) {
  const store = createPlaybackStore();
  const timeline = createTimelineStore();
  timeline.getState().insertClips(
    0,
    sources.map((source) => source.clip),
    sources.map((source) => source.facts),
  );
  timeline.getState().setAttachedClip(sources[0].clip.id);
  const media = Object.fromEntries(
    sources.map(({ facts, media }) => [facts.id, media]),
  );
  const sequence = createSequencePlayback({
    playback: store,
    timeline,
    media: () => media,
  });
  /** What the interface reads for the plan of a seek. */
  const read = () => ({
    probe: virtualMediaOf(timeline.getState(), media)?.probe ?? null,
    playback: sequence.store.getState(),
  });
  /** Runs the seek that a plan gives. */
  const run = (command: ReturnType<typeof planShortcutCommand>) => {
    const { seekToFrameIndex, seekToPts } = sequence.store.getState();
    if (command?.kind === "seekToPts") {
      seekToPts(command.pts, command.options);
    } else if (command?.kind === "seekToFrameIndex") {
      seekToFrameIndex(command.frameIndex, command.options);
    } else if (command !== null) {
      throw new Error(`not a seek: ${command.kind}`);
    }
  };
  /** Presses the key of a seek. */
  const press = async (action: ShortcutAction) => {
    const viewport = { zoom: 1, maxZoom: 8 };
    run(
      planShortcutCommand(action, {
        ...read(),
        timeline: timeline.getState(),
        media,
        viewport,
      }),
    );
    await settle();
  };
  /** Types a time in milliseconds. */
  const type = async (milliseconds: bigint) => {
    const plan = planTimecodeEntrySeek(
      { kind: "millisecond", milliseconds },
      {
        ...read(),
        steps: sequenceAudioSteps(timeline.getState().virtual, media),
        display: MILLISECONDS_TIMECODE_DISPLAY,
      },
    );
    run(plan.ok ? (plan.command as ReturnType<typeof planShortcutCommand>) : null);
    await settle();
  };
  const decodedSources = new Set<string>();
  const failures: DecodeFailureTrigger[] = [];

  /** Starts the preview of a source, as the pane does for a new element key. */
  const start = async (source: Audio) => {
    const windows = new FakeWindows(1);
    const outputs: FakeOutput[] = [];
    let frames: (() => void)[] = [];
    const preview: AudioPreview = startAudioPreview({
      source: source.playback,
      timeline: createAudioTimeline(source.probe)!,
      level: 1,
      parts: {
        createWindows: (events) =>
          createPcmWindows({ channels: 1, open: windows.open, ...events }),
        createOutput: (level, onStateChange) => {
          const output = new FakeOutput(level, onStateChange);
          outputs.push(output);
          return output;
        },
        requestFrame: (callback) => frames.push(callback),
        cancelFrame: () => {
          frames = [];
        },
      },
      store,
      sequence,
      decodedSources,
      onFailure: (trigger) => {
        failures.push(trigger);
      },
    });
    await settle();
    return {
      ...preview,
      windows,
      /** Lets the player get the PCM of its window. Each sample has the value 0.5. */
      fill: () => {
        const window = windows.last();
        window.send(window.sample, 10 * RATE, () => 0.5);
        window.end();
      },
      output: () => outputs[0],
      /** Plays for some frames of the output, and then lets one animation frame come. */
      advance: async (count: number) => {
        outputs[0].advance(count);
        await settle();
        frames.splice(0).forEach((callback) => {
          callback();
        });
      },
    };
  };
  return { store, timeline, sequence, decodedSources, failures, press, type, start };
}

/** The number of samples of the source that the output played. */
function samplesPlayed(output: FakeOutput): number {
  const { opened, frame } = output;
  return output.heard(opened, frame - opened).filter((value) => value !== 0).length;
}

describe("startAudioPreview", () => {
  beforeEach(() => {
    vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout"] });
  });
  afterEach(() => {
    vi.useRealTimers();
    vi.restoreAllMocks();
  });

  it("attaches a player that is ready with no picture, and shows its first step", async () => {
    const page = setup(A);
    const preview = await page.start(A);
    expect(page.store.getState()).toMatchObject({
      attachedSourceRevisionKey: A.key,
      isReady: true,
      calibrationStatus: "ready",
      presentedFrame: { mediaTime: 0, inferredSourcePts: "0" },
      runtimeBrowserDurationSeconds: 10,
      isPlaying: false,
    });
    preview.stop();
    expect(page.store.getState().attachedSourceRevisionKey).toBeNull();
  });

  it("shows the step that holds the target of a seek", async () => {
    const page = setup(A);
    await page.start(A);
    page.store.getState().seekToPts(String(3 * 44_100 + STEP + 40) as Pts);
    expect(page.store.getState().seekTargetSeconds).not.toBeNull();
    await settle();
    expect(page.store.getState()).toMatchObject({
      presentedFrame: { inferredSourcePts: String(3 * 44_100 + STEP) },
      seekTargetSeconds: null,
    });
  });

  it("plays, and names a step from the first report on", async () => {
    const page = setup(A);
    const preview = await page.start(A);
    page.store.getState().play();
    await settle();
    expect(page.store.getState().isPlaying).toBe(true);
    preview.fill();
    await preview.advance(RUN_LEAD_FRAMES + RATE);
    expect(page.store.getState()).toMatchObject({
      presentedFrame: { inferredSourcePts: "44100" },
      calibrationStatus: "ready",
      approximateBrowserTimeSeconds: 1,
    });
    page.store.getState().pause();
    await settle();
    expect(preview.player.paused).toBe(true);
    expect(page.store.getState()).toMatchObject({
      isPlaying: false,
      presentedFrame: { inferredSourcePts: "44100" },
    });
  });

  it("plays a segment up to its Out, and rests on its last step", async () => {
    const page = setup(A);
    const preview = await page.start(A);
    // From 1 s to 1.505 s. The last step starts at 1.5 s.
    page.store.getState().playSegment("44100" as Pts, "66370" as Pts);
    await settle();
    preview.fill();
    await preview.advance(RUN_LEAD_FRAMES + RATE / 2);
    // The last step plays, and its rest must still sound.
    expect(page.store.getState()).toMatchObject({
      isPlaying: true,
      presentedFrame: { inferredSourcePts: "66150" },
      playbackStop: { phase: "playing" },
      segmentPlayback: { reached: false },
    });
    await preview.advance(RATE);
    expect(samplesPlayed(preview.output())).toBe(
      Math.ceil((66_370 - 44_100) / 0.91875),
    );
    expect(preview.player.paused).toBe(true);
    expect(preview.player.currentTime).toBe(66_370 / 44_100);
    expect(page.store.getState()).toMatchObject({
      isPlaying: false,
      presentedFrame: { inferredSourcePts: "66150" },
      playbackStop: { phase: "stopped", restPts: "66150" },
      segmentPlayback: { reached: true },
    });
    // The next playback goes on behind the Out.
    page.store.getState().play();
    await settle();
    expect(page.store.getState().playbackStop).toBeNull();
    await preview.advance(RATE);
    expect(page.store.getState().isPlaying).toBe(true);
  });

  it("plays the whole of a segment that a listener starts at the Out of another one", async () => {
    const page = setup(A);
    const preview = await page.start(A);
    page.store.getState().playSegment("0" as Pts, "44100" as Pts);
    await settle();
    preview.fill();
    const first = page.store.getState().segmentPlayback?.id;
    let id: number | undefined;
    const stop = page.store.subscribe(({ presentedFrame }, before) => {
      // The report of the last step comes directly in front of the Out.
      if (
        preview.player.currentTime === 1 &&
        presentedFrame !== before.presentedFrame
      ) {
        stop();
        page.store.getState().playSegment("88200" as Pts, "132300" as Pts);
        id = page.store.getState().segmentPlayback?.id;
      }
    });
    await preview.advance(RUN_LEAD_FRAMES + RATE + 128);
    expect(id).toBeDefined();
    expect(id).not.toBe(first);
    expect(page.store.getState()).toMatchObject({
      isPlaying: true,
      playbackStop: { phase: "playing", outPts: "132300" },
      segmentPlayback: { id, reached: false },
    });
    await preview.advance(2 * RATE);
    expect(samplesPlayed(preview.output())).toBe(2 * RATE);
    expect(page.store.getState()).toMatchObject({
      isPlaying: false,
      presentedFrame: { inferredSourcePts: String(132_300 - STEP) },
      segmentPlayback: { id, reached: true },
    });
  });

  it("steps from the Out of a segment to the step that starts there", async () => {
    const page = setup(A);
    const preview = await page.start(A);
    page.store.getState().playSegment("0" as Pts, "44100" as Pts);
    await settle();
    preview.fill();
    await preview.advance(2 * RATE);
    expect(preview.player.currentTime).toBe(1);
    expect(page.store.getState().presentedFrame?.inferredSourcePts).toBe(
      String(44_100 - STEP),
    );
    // The step moves the page, and the player is there already.
    expect(page.store.getState().seekNominal(1)).toBe("stepped");
    await settle();
    expect(preview.player.currentTime).toBe(1);
    expect(page.store.getState().presentedFrame?.inferredSourcePts).toBe("44100");
  });

  // 1 s and one sample, which is step 100.
  const LONG = audio("/d.wav", 44_101 / 44_100);

  it.each([
    ["one clip", [LONG]],
    ["several clips", [A, LONG]],
  ])("goes to a last step that starts at the Out: %s", async (_, sources) => {
    const page = setup(...sources);
    page.timeline.getState().setAttachedClip(LONG.clip.id);
    const preview = await page.start(LONG);
    const shown = () => page.store.getState().presentedFrame?.inferredSourcePts;
    page.store.getState().playSegment("0" as Pts, "44100" as Pts);
    await settle();
    preview.fill();
    await preview.advance(2 * RATE);
    expect(page.store.getState().isPlaying).toBe(false);
    expect(shown()).toBe(String(44_100 - STEP));
    // The player is at the start of the last step already.
    expect(preview.player.currentTime).toBe(1);
    const seeks = vi.spyOn(preview.player, "currentTime", "set");
    await page.press("goToEnd");
    expect(shown()).toBe("44100");
    expect(seeks).toHaveBeenCalledTimes(1);
  });

  it.each([
    ["one clip", [A]],
    ["several clips", [A, B]],
  ])("goes from the Out of a segment to the step on screen: %s", async (_, sources) => {
    const page = setup(...sources);
    const preview = await page.start(A);
    page.store.getState().playSegment("0" as Pts, "44100" as Pts);
    await settle();
    preview.fill();
    await preview.advance(2 * RATE);
    expect(preview.player.currentTime).toBe(1);
    await page.type(990n);
    expect(preview.player.currentTime).toBe(0.99);
    expect(page.store.getState().presentedFrame?.inferredSourcePts).toBe(
      String(44_100 - STEP),
    );
  });

  it.each([
    ["one clip", [LONG]],
    ["several clips", [A, LONG]],
  ])("goes to the last step in the lead of a playback: %s", async (_, sources) => {
    const page = setup(...sources);
    page.timeline.getState().setAttachedClip(LONG.clip.id);
    const preview = await page.start(LONG);
    page.store.getState().playSegment("0" as Pts, "44100" as Pts);
    await settle();
    preview.fill();
    await preview.advance(2 * RATE);
    // The step in front of the Out stays on screen until the output reaches the start.
    page.store.getState().play();
    await settle();
    expect(page.store.getState()).toMatchObject({
      isPlaying: true,
      presentedFrame: { inferredSourcePts: String(44_100 - STEP) },
    });
    await page.press("goToEnd");
    expect(page.store.getState()).toMatchObject({
      isPlaying: false,
      presentedFrame: { inferredSourcePts: "44100" },
    });
  });

  describe.each([
    ["one clip", [A]],
    ["several clips", [A, B]],
  ])("a seek during a playback: %s", (_, sources) => {
    /** Plays A up to a time, with an animation frame there, and then for some more milliseconds. */
    const playTo = async (seconds: number, more: number) => {
      const page = setup(...sources);
      const preview = await page.start(A);
      page.timeline.getState().markIn("44100" as Pts);
      page.timeline.getState().markOut("88200" as Pts);
      page.store.getState().play();
      await settle();
      preview.fill();
      await preview.advance(RUN_LEAD_FRAMES + RATE * seconds);
      preview.output().advance((RATE * more) / 1000);
      expect(page.store.getState()).toMatchObject({
        isPlaying: true,
        presentedFrame: { inferredSourcePts: String(44_100 * seconds) },
      });
      expect(preview.player.currentTime).toBeCloseTo(seconds + more / 1000, 9);
      return {
        ...page,
        result: () => ({
          at: preview.player.currentTime,
          isPlaying: page.store.getState().isPlaying,
          shown: Number(page.store.getState().presentedFrame?.inferredSourcePts) / STEP,
        }),
      };
    };

    it("goes to the start of the step for a typed time", async () => {
      const inside = await playTo(1, 5);
      await inside.type(1000n);
      expect(inside.result()).toEqual({ at: 1, isPlaying: false, shown: 100 });
      // The player is in step 101, and step 100 is still on screen.
      const next = await playTo(1, 13);
      await next.type(1010n);
      expect(next.result()).toEqual({ at: 1.01, isPlaying: false, shown: 101 });
      const left = await playTo(1, 13);
      await left.type(1000n);
      expect(left.result()).toEqual({ at: 1, isPlaying: false, shown: 100 });
    });

    it.each<[ShortcutAction, number, boolean]>([
      ["goToStart", 0, false],
      ["jumpBackOneSecond", 0, true],
      ["goToSegmentIn", 1, false],
      ["goToSegmentOut", 2, false],
    ])(
      "%s goes to the step on screen, which the player already left",
      async (action, seconds, isPlaying) => {
        const page = await playTo(seconds, 13);
        await page.press(action);
        expect(page.result()).toEqual({ at: seconds, isPlaying, shown: seconds * 100 });
      },
    );
  });

  it("jumps from one clip to another clip of the same file", async () => {
    const short = audio("/s.wav", 1, RATE);
    const page = setup(short, { ...short, clip: { ...short.clip, id: "again" } });
    page.timeline.getState().setAttachedClip("again");
    const preview = await page.start(short);
    page.sequence.store.getState().play();
    await settle();
    preview.fill();
    await preview.advance(2 * RATE);
    expect(preview.player.ended).toBe(true);
    // The two clips have the same step on screen, and one player.
    await page.press("jumpBackOneSecond");
    expect(page.timeline.getState().attachedClipId).toBe(short.clip.id);
    expect(preview.player.ended).toBe(false);
    expect(preview.player.currentTime).toBe(0.99);
    page.sequence.store.getState().play();
    await settle();
    await preview.advance(RUN_LEAD_FRAMES + RATE / 200);
    expect(preview.player.currentTime).toBeCloseTo(0.995, 9);
  });

  it("jumps to a step of another clip, and plays on there", async () => {
    const page = setup(A, B);
    const first = await page.start(A);
    page.sequence.store.getState().seekToPts("440559" as Pts);
    await settle();
    page.store.getState().play();
    await settle();
    // From 9.99 s to 10.99 s, which is step 99 of the second clip.
    await page.press("jumpForwardOneSecond");
    expect(page.timeline.getState().attachedClipId).toBe(B.clip.id);
    first.stop();
    const second = await page.start(B);
    expect(second.player.currentTime).toBe(0.99);
    expect(page.store.getState().isPlaying).toBe(true);
    expect(page.sequence.store.getState().displayedStepPts).toBe(String(1099 * STEP));
  });

  it("goes on behind a jump to a last step that is shorter than 5 µs", async () => {
    // The last step of the second clip has one sample, which is 2.6 µs.
    const [a, b, c] = [
      audio("/a.wav", 1, 48_000),
      audio("/b.wav", 192_001 / 384_000, 384_000),
      audio("/c.wav", 1, 48_000),
    ];
    const page = setup(a, b, c);
    const first = await page.start(a);
    page.store.getState().play();
    await settle();
    first.fill();
    await first.advance(RUN_LEAD_FRAMES + RATE / 2);
    await page.press("jumpForwardOneSecond");
    expect(page.timeline.getState().attachedClipId).toBe(b.clip.id);
    first.stop();
    const second = await page.start(b);
    expect(second.player.currentTime).toBe(0.5);
    expect(page.store.getState().isPlaying).toBe(true);
    second.fill();
    await second.advance(RUN_LEAD_FRAMES + 128);
    expect(page.timeline.getState().attachedClipId).toBe(c.clip.id);
    second.stop();
    await page.start(c);
    expect(page.store.getState().isPlaying).toBe(true);
  });

  type Page = ReturnType<typeof setup>;
  describe.each([
    ["one clip", [A]],
    ["several clips", [A, B]],
  ])("a seek behind a failure: %s", (_, sources) => {
    it.each<[string, (page: Page) => Promise<void>]>([
      ["a jump", (page) => page.press("jumpForwardOneSecond")],
      ["a typed time", (page) => page.type(1000n)],
    ])("loads the player at its step, with no step sound: %s", async (_name, seek) => {
      vi.spyOn(console, "warn").mockImplementation(() => undefined);
      const cue = vi.spyOn(scrubCue, "request");
      const page = setup(...sources);
      const preview = await page.start(A);
      page.store.getState().play();
      await settle();
      preview.windows.last().send(0, 100, () => 0.5);
      preview.windows.last().end({ status: "failed" });
      expect(page.store.getState().decodeStall).toMatchObject({ cause: "read" });
      await seek(page);
      preview.stop();
      await page.start(A);
      expect(page.store.getState()).toMatchObject({
        decodeStall: null,
        presentedFrame: { inferredSourcePts: "44100" },
      });
      expect(cue).not.toHaveBeenCalled();
    });
  });

  it.each([
    ["one clip", 1],
    ["several clips", 2],
  ])("keeps the step on screen at a failure: %s", async (_, count) => {
    vi.spyOn(console, "warn").mockImplementation(() => undefined);
    // The sample 48479 of the player is 0.01 ticks behind the last tick in front of step 101.
    const wide = audio("/w.wav", 2, 48_001);
    const clips = Array.from({ length: count }, (_, index) => ({
      ...wide,
      clip: { ...wide.clip, id: `clip ${index}` },
    }));
    const page = setup(...clips);
    const preview = await page.start(wide);
    // The In is step 101.
    page.timeline.getState().markIn("48481" as Pts);
    page.timeline.getState().markOut("72002" as Pts);
    page.sequence.store.getState().play();
    await settle();
    preview.windows.last().send(0, 2 * RATE, () => 0.5);
    await preview.advance(RUN_LEAD_FRAMES + 48_479);
    expect(preview.player.currentTime).toBe(48_479 / RATE);
    expect(page.store.getState().presentedFrame?.inferredSourcePts).toBe("48001");
    preview.windows.last().end({ status: "failed" });
    expect(page.store.getState().decodeStall).toEqual({ atSeconds: 1, cause: "read" });
    await page.press("goToNextEditPoint");
    preview.stop();
    await page.start(wide);
    expect(page.store.getState().presentedFrame?.inferredSourcePts).toBe("48481");
  });

  it("keeps the last step of a segment when a window fails at the Out", async () => {
    vi.spyOn(console, "warn").mockImplementation(() => undefined);
    const page = setup(A);
    const preview = await page.start(A);
    page.store.getState().playSegment("0" as Pts, "44100" as Pts);
    await settle();
    // The window has the samples in front of the Out, and it still runs.
    preview.windows.last().send(0, RATE, () => 0.5);
    await preview.advance(2 * RATE);
    expect(preview.player.currentTime).toBe(1);
    expect(page.store.getState()).toMatchObject({
      isPlaying: false,
      presentedFrame: { inferredSourcePts: String(99 * STEP) },
      segmentPlayback: { reached: true },
    });
    preview.windows.last().end({ status: "failed" });
    expect(page.store.getState().decodeStall).toEqual({
      atSeconds: 0.99,
      cause: "read",
    });
    await page.press("jumpForwardOneSecond");
    preview.stop();
    await page.start(A);
    expect(page.store.getState().presentedFrame?.inferredSourcePts).toBe(
      String(199 * STEP),
    );
  });

  it("plays the last step behind a step key at the end", async () => {
    const page = setup(A);
    const preview = await page.start(A);
    page.store.getState().seekToFrameIndex(999);
    await settle();
    expect(page.store.getState().seekNominal(1)).toBe("edge");
    page.store.getState().play();
    await settle();
    preview.fill();
    await preview.advance(RATE);
    expect(samplesPlayed(preview.output())).toBe(RATE / 100);
    expect(preview.player.ended).toBe(true);
  });

  it("ends a segment whose Out is the end of the source", async () => {
    const page = setup(A);
    const preview = await page.start(A);
    page.store.getState().playSegment(String(9 * 44_100) as Pts, "441000" as Pts);
    await settle();
    preview.fill();
    await preview.advance(2 * RATE);
    expect(page.store.getState()).toMatchObject({
      isPlaying: false,
      presentedFrame: { inferredSourcePts: String(441_000 - STEP) },
      segmentPlayback: { reached: true },
    });
  });

  it("plays a source that is shorter than one step", async () => {
    // One sample at 22050 Hz is also not longer than the margin of ADR 028.
    const short = audio("/c.wav", 1 / 22_050, 22_050);
    const page = setup(short);
    const preview = await page.start(short);
    page.store.getState().playSegment("0" as Pts, "1" as Pts);
    await settle();
    preview.fill();
    await preview.advance(RATE);
    expect(samplesPlayed(preview.output())).toBe(3);
    expect(page.store.getState()).toMatchObject({
      isPlaying: false,
      presentedFrame: { inferredSourcePts: "0" },
      segmentPlayback: { reached: true },
    });
  });

  it("goes on with the next clip at the end of a clip", async () => {
    const page = setup(A, B);
    const first = await page.start(A);
    page.store.getState().seekToPts(String(9 * 44_100) as Pts);
    page.sequence.store.getState().play();
    await settle();
    first.fill();
    await first.advance(2 * RATE);
    expect(page.timeline.getState().attachedClipId).toBe(B.clip.id);
    // The pane replaces the player of the first clip.
    first.stop();
    const second = await page.start(B);
    await settle();
    second.fill();
    await second.advance(RUN_LEAD_FRAMES + RATE);
    expect(page.store.getState()).toMatchObject({
      attachedSourceRevisionKey: B.key,
      isPlaying: true,
      presentedFrame: { inferredSourcePts: "44100" },
    });
  });

  it("shows the panel for a window that fails before the source gave sound", async () => {
    vi.spyOn(console, "warn").mockImplementation(() => undefined);
    const page = setup(A);
    const preview = await page.start(A);
    page.store.getState().play();
    await settle();
    preview.windows.last().end({ status: "failed", detail: "no decoder" });
    expect(page.failures).toEqual([
      { kind: "windowFailed", detail: "ffmpegFailed: no decoder" },
    ]);
    expect(page.store.getState()).toMatchObject({ isReady: false, decodeStall: null });
  });

  it("stops with a notice for a window that fails later, and loads the player again at a seek", async () => {
    vi.spyOn(console, "warn").mockImplementation(() => undefined);
    const page = setup(A);
    const preview = await page.start(A);
    page.store.getState().play();
    await settle();
    preview.windows.last().send(0, 100, () => 0.5);
    preview.windows.last().end({ status: "failed" });
    expect(page.failures).toEqual([]);
    expect(page.store.getState().decodeStall).toMatchObject({ cause: "read" });
    const { reloadGeneration } = page.store.getState();
    page.store.getState().seekToPts("44100" as Pts);
    expect(page.store.getState().reloadGeneration).toBe(reloadGeneration + 1);
    preview.stop();

    // The next player goes to the target. It got no PCM, and the source still has the notice when it fails.
    const again = await page.start(A);
    expect(page.store.getState()).toMatchObject({
      decodeStall: null,
      presentedFrame: { inferredSourcePts: "44100" },
    });
    page.store.getState().play();
    await settle();
    again.windows.last().end({ status: "failed" });
    expect(page.failures).toEqual([]);
    expect(page.store.getState().decodeStall).toMatchObject({ cause: "read" });
  });

  it("takes nothing from a player that the store replaces", async () => {
    const page = setup(A, B);
    const preview = await page.start(A);
    page.store.getState().play();
    await settle();
    preview.windows.last().send(0, RATE, () => 0.5);
    // Another audio track replaces the player.
    page.store.getState().replacePreviewElement(A.key);
    const notePause = vi.spyOn(page.sequence, "notePause");
    await settle();
    preview.windows.last().end({ status: "failed" });
    expect(notePause).not.toHaveBeenCalled();
    expect(page.failures).toEqual([]);
    expect(page.store.getState().decodeStall).toBeNull();
  });

  it("stops with a notice when the next player fails behind a player that gave sound", async () => {
    vi.spyOn(console, "warn").mockImplementation(() => undefined);
    const page = setup(A);
    const preview = await page.start(A);
    page.store.getState().play();
    await settle();
    preview.windows.last().send(0, RATE, () => 0.5);
    // Another audio track replaces the player, and the file cannot be read any more.
    page.store.getState().replacePreviewElement(A.key);
    preview.stop();
    const next = await page.start(A);
    page.store.getState().play();
    await settle();
    next.windows.last().end({ status: "failed" });
    expect(page.failures).toEqual([]);
    expect(page.store.getState().decodeStall).toMatchObject({ cause: "read" });
  });

  it("ends the player and its window at the stop", async () => {
    const page = setup(A);
    const preview = await page.start(A);
    page.store.getState().play();
    await settle();
    preview.stop();
    expect(preview.windows.last().isClosed()).toBe(true);
    expect(preview.output().isClosed).toBe(true);
    await settle();
    expect(page.store.getState()).toMatchObject({
      attachedSourceRevisionKey: null,
      isPlaying: false,
      error: null,
    });
  });
});
