import { describe, expect, it, vi } from "vitest";
import {
  createOneClipTimelineStore,
  TEST_SEQUENCE_SOURCE_ID,
} from "@/features/timeline/storeTestSupport";
import { getSourceRevisionKey } from "@/features/media";
import {
  createPlaybackStore,
  getDisplayedElapsedSeconds,
  scrubAudioController,
  type PlaybackMediaElement,
  type PlaybackSource,
} from "@/features/playback";
import { aimed } from "@/features/playback/seekTestSupport";
import type { ImportMediaResult } from "@/features/media/types";
import {
  audioSequence,
  playAudioSequence,
  wav,
} from "@/features/sequence/audioTestSupport";
import { buildProgramParts } from "@/features/sequence/programParts";
import { virtualMediaOf, type MediaBySource } from "@/features/sequence/virtualMedia";
import { createTimelineViewportStore } from "@/features/timeline";
import { createTimelineStore } from "@/features/timeline/store";
import type { SequenceSource } from "@/features/timeline/sequence";
import type { Pts, Segment, TickCount } from "@/types/project";
import { resolveShortcut } from "./keyboardShortcutController";
import {
  createNativeContextMenuState,
  isPageOverlayOpen,
} from "./nativeContextMenuState";
import { SHORTCUT_ACTIONS, type ShortcutAction } from "./shortcutBindings";
import {
  APPROXIMATE_SHORTCUT_SEEK_OPTIONS,
  EXTENT_END_SEEK_OPTIONS,
  LARGE_FRAME_STEP,
  isMenuItemAvailable,
  planControlCommand,
  planMenuItemCommand,
  planShortcutCommand,
  EDGE_PRESS_LOCKED_ACTIONS,
  TRIM_LOCKED_ACTIONS,
  isProgramPlayAvailable,
  planProgramParts,
  POINTER_SEEK_LOCKED_ACTIONS,
  type ProgramPlayFacts,
  type ShortcutCommand,
  type ShortcutPress,
  type ShortcutProbe,
  type ShortcutSnapshot,
} from "./shortcutCommands";
import {
  TIME_JUMP_SECONDS,
  TIME_JUMP_SEEK_OPTIONS,
  type TimeJumpAction,
} from "./timeJump";
import type { FrameExportSnapshot } from "./frameExportPlan";

const pts = (value: string): Pts => value as Pts;
const ticks = (value: string): TickCount => value as TickCount;

const SOURCE_ID = TEST_SEQUENCE_SOURCE_ID;

function createProbe(overrides: Partial<ShortcutProbe> = {}): ShortcutProbe {
  return {
    videoStartPts: pts("0"),
    videoTimeBase: { n: 1, d: 90_000 },
    videoDurationTicks: ticks("900000"),
    approximateDurationSeconds: 10.01,
    avgFrameRate: { n: 30, d: 1 },
    rFrameRate: { n: 30, d: 1 },
    ...overrides,
  };
}

function segment(
  id: string,
  inPts: string,
  outPts: string,
  sourceId = SOURCE_ID,
): Segment {
  return { id, sourceId, inPts: pts(inPts), outPts: pts(outPts) };
}

/** The timing facts of the one source of the tests, as the timeline keeps them (ADR 052). */
const SOURCE_FACTS: SequenceSource = {
  id: SOURCE_ID,
  videoTimeBase: { n: 1, d: 90_000 },
  videoStartPts: pts("0"),
  videoEndPts: pts("900000"),
  videoDurationTicks: ticks("900000"),
  approximateDurationSeconds: 10.01,
};

/** The media of the one source of the tests, which a program play reads (ADR 074). */
function createMediaBySource(probe: ShortcutProbe = createProbe()): MediaBySource {
  return { [SOURCE_ID]: { probe } as unknown as ImportMediaResult };
}

interface SnapshotOverrides {
  readonly probe?: ShortcutProbe | null;
  readonly playback?: Partial<ShortcutSnapshot["playback"]>;
  readonly timeline?: Partial<ShortcutSnapshot["timeline"]>;
  readonly viewport?: Partial<ShortcutSnapshot["viewport"]>;
}

/**
 * A calibrated, attached, ready and paused source at 1 s (PTS 90000), with no segment, no
 * pending In mark and an empty edit history. The timeline is zoomed to 2 of a ceiling of 8,
 * so every zoom action can act.
 */
function createSnapshot(overrides: SnapshotOverrides = {}): ShortcutSnapshot {
  const timeline = {
    // No clip list: the snapshot reads the derived segments of one clip (ADR 066).
    clips: [],
    sequenceSegments: [],
    sequenceSources: {},
    sourceId: SOURCE_ID,
    segments: [],
    currentSegmentId: null,
    pendingInPts: null,
    nextUndo: null,
    nextRedo: null,
    ...overrides.timeline,
  };
  return {
    probe: overrides.probe === undefined ? createProbe() : overrides.probe,
    playback: {
      isAttached: true,
      isReady: true,
      isPlaying: false,
      calibrationStatus: "ready",
      presentedFrame: { mediaTime: 1, inferredSourcePts: pts("90000") },
      seekTargetSeconds: null,
      runtimeBrowserDurationSeconds: 10.02,
      approximateBrowserTimeSeconds: 1,
      displayedStepPts: null,
      ...overrides.playback,
    },
    timeline: {
      ...timeline,
      // The store selects the current segment alone (ADR 045), so a snapshot that names only
      // a current segment selects it.
      selectedSegmentIds:
        timeline.selectedSegmentIds ??
        (timeline.currentSegmentId === null ? [] : [timeline.currentSegmentId]),
    },
    viewport: {
      zoom: 2,
      maxZoom: 8,
      ...overrides.viewport,
    },
  };
}

/**
 * The state of the plan of Export Frame (ADR 069) that accepts the action: the element of
 * `clip.mp4` shows its frame at PTS 270000, a source PTS that differs from the sequence PTS of
 * `createSnapshot`, so a test sees which of the two the plan records.
 */
function acceptingFrameExport(
  overrides: Partial<FrameExportSnapshot> = {},
): FrameExportSnapshot {
  const media = {
    path: "/media/clip.mp4",
    fileName: "clip.mp4",
    size: 1000,
    mtime: 7,
    probe: {},
  };
  return {
    playback: {
      isAttached: true,
      isReady: true,
      calibrationStatus: "ready",
      presentedFrame: { mediaTime: 3, inferredSourcePts: pts("270000") },
      decodeStall: null,
      isRecalibrating: false,
      attachedSourceRevisionKey: getSourceRevisionKey(media),
    },
    attachedMedia: media,
    sessionSourcePaths: ["/media/clip.mp4", "/media/other.mov"],
    displayedTime: "00:00:01.000",
    isBusy: false,
    ...overrides,
  };
}

/** The three ways the source can be inactive. */
const INACTIVE_SNAPSHOTS: readonly [string, ShortcutSnapshot][] = [
  ["no media is open", createSnapshot({ probe: null })],
  ["no element is attached", createSnapshot({ playback: { isAttached: false } })],
  [
    "the element has not loaded metadata",
    createSnapshot({ playback: { isReady: false } }),
  ],
];

/**
 * The actions whose control carries no source condition. The open of the Save Subtitles dialog
 * (ADR 091) tests the results of the page, not the plan.
 */
const SOURCE_FREE_ACTIONS: readonly ShortcutAction[] = [
  "openMedia",
  "openAutosaves",
  "saveSubtitles",
  "openSettings",
];

/**
 * The actions whose control needs open media only: Export, and the zoom, which is view state over
 * the extent of the probe (ADR 007) and needs no attached element.
 */
const MEDIA_ONLY_ACTIONS: readonly ShortcutAction[] = [
  "export",
  "zoomIn",
  "zoomOut",
  "zoomToFit",
];

/**
 * A media element that records each seek and reports `seeking` until the test settles it. A seek
 * past `duration` stops at it, as it does in a browser. `advanceTo` moves the position as playback
 * does, with no seek.
 */
interface FakeElement extends PlaybackMediaElement {
  seeking: boolean;
  readonly currentTimeSets: number;
  advanceTo: (time: number) => void;
}

function createFakeElement(duration = 10): FakeElement {
  let time = 0;
  let sets = 0;
  const element: FakeElement = {
    seeking: false,
    readyState: 1,
    duration,
    get currentTime() {
      return time;
    },
    set currentTime(value: number) {
      time = Math.min(value, duration);
      sets++;
      element.seeking = true;
    },
    get currentTimeSets() {
      return sets;
    },
    advanceTo: (value: number) => {
      time = value;
    },
    play: () => Promise.resolve(),
    pause: () => {},
  };
  return element;
}

/**
 * The real playback and timeline stores on a 25 fps source whose PTS counts frames, with the
 * calibration anchored on PTS 0. `press` plans an action from the store states and runs the
 * planned call the way the keyboard hook does.
 *
 * With `anchored: false`, the metadata has loaded and the first frame has not arrived yet, so
 * the calibration is still open. `anchor` then presents the first frame. `media` replaces probe
 * facts of the source, in the probe and in the source of the playback store alike.
 *
 * The element reports `duration` seconds, 10 by default, and the store reads it as the preview
 * does when metadata loads. With an audio lead the element ends later than the video extent, so
 * a test with a lead passes the lead plus 10 s.
 */
function createStoreHarness({
  anchored = true,
  media = {},
  duration = 10,
}: { anchored?: boolean; media?: Partial<ShortcutProbe>; duration?: number } = {}) {
  const probe: ShortcutProbe = {
    videoStartPts: pts("0"),
    videoTimeBase: { n: 1, d: 25 },
    videoDurationTicks: ticks("250"),
    approximateDurationSeconds: 10,
    avgFrameRate: { n: 25, d: 1 },
    rFrameRate: { n: 25, d: 1 },
    ...media,
  };
  const source: PlaybackSource = {
    path: "/media/clip.mp4",
    size: 1024,
    mtime: 1_724_976_000,
    ...probe,
  };
  const key = getSourceRevisionKey(source);
  const playback = createPlaybackStore();
  let nextId = 0;
  const timeline = createOneClipTimelineStore(
    {},
    { generateId: () => `segment-${++nextId}` },
  );
  const element = createFakeElement(duration);
  let presentedFrames = 0;

  playback.getState().attach(source, element);
  playback.getState().syncReady(key, element);
  playback.getState().syncBrowserDuration(key, element);
  // The first presented frame anchors the calibration on videoStartPts (ADR 003). A first frame
  // after 0 on the browser timeline models an audio track that starts before the video.
  const anchor = (mediaTime = 0): void => {
    playback.getState().syncPresentedFrame(key, mediaTime, ++presentedFrames, element);
  };
  if (anchored) {
    anchor();
  }

  const snapshot = (): ShortcutSnapshot => ({
    probe,
    playback: { ...playback.getState(), displayedStepPts: null },
    timeline: timeline.getState(),
    viewport: { zoom: 1, maxZoom: 1 },
  });

  const run = (command: ShortcutCommand): void => {
    switch (command.kind) {
      case "playSegment":
        playback.getState().playSegment(command.inPts, command.outPts);
        return;
      case "pause":
        playback.getState().pause();
        return;
      case "seekToPts":
        playback.getState().seekToPts(command.pts, command.options);
        return;
      case "seekToFrameIndex":
        playback.getState().seekToFrameIndex(command.frameIndex, command.options);
        return;
      case "seekApproximate":
        playback
          .getState()
          .seekApproximate(
            command.seconds,
            command.options ?? APPROXIMATE_SHORTCUT_SEEK_OPTIONS,
          );
        return;
      case "seekNominal":
        playback.getState().seekNominal(command.frames, { held: command.held });
        return;
      case "markIn":
        timeline.getState().markIn(command.pts);
        return;
      case "markOut":
        timeline.getState().markOut(command.pts);
        return;
      case "finishSegment":
        timeline.getState().finishSegment(command.outPts);
        return;
      default:
        throw new Error(`The harness does not run ${command.kind}`);
    }
  };

  const press = (
    action: ShortcutAction,
    keyPress?: ShortcutPress,
  ): ShortcutCommand | null => {
    const command = planShortcutCommand(action, snapshot(), keyPress);
    if (command !== null) {
      run(command);
    }
    return command;
  };

  /**
   * The element finishes the running seek, and the browser presents a frame. The calls follow
   * the `seeked` handler of the preview: the approximate clock first, then the seek state. The
   * frame is at the position of the element, unless `mediaTime` names another one, as at the
   * end of the source, where the last frame starts one interval before the end.
   */
  const presentSeekedFrame = (mediaTime: number = element.currentTime): void => {
    element.seeking = false;
    playback.getState().syncBrowserTime(key, element);
    playback.getState().syncSeeked(key, element);
    playback.getState().syncPresentedFrame(key, mediaTime, ++presentedFrames, element);
  };

  /** A click on the ruler at a frame: one exact seek, then the frame it presents. */
  const clickRulerAt = (target: string): void => {
    playback.getState().seekToPts(pts(target));
    presentSeekedFrame();
  };

  const shownPts = (): string | null =>
    playback.getState().presentedFrame?.inferredSourcePts ?? null;

  /** The position that the playhead and the timecode show (ADR 022). */
  const playheadSeconds = (): number =>
    getDisplayedElapsedSeconds(
      playback.getState(),
      probe.videoStartPts,
      probe.videoTimeBase,
    );

  /** The preview reports that frame callbacks are unavailable (ADR 003). */
  const failCalibration = (): void => {
    playback.getState().syncPresentationUnavailable(key, element);
  };

  return {
    playback,
    timeline,
    element,
    snapshot,
    press,
    anchor,
    presentSeekedFrame,
    clickRulerAt,
    shownPts,
    playheadSeconds,
    failCalibration,
  };
}

describe("planShortcutCommand", () => {
  describe("every action needs an active source, except the app commands and the zoom", () => {
    for (const [name, snapshot] of INACTIVE_SNAPSHOTS) {
      it(`plans nothing but the app commands and the zoom while ${name}`, () => {
        for (const action of SHORTCUT_ACTIONS) {
          const command = planShortcutCommand(action, snapshot);
          if (SOURCE_FREE_ACTIONS.includes(action)) {
            expect(command).not.toBeNull();
          } else if (MEDIA_ONLY_ACTIONS.includes(action)) {
            // The Export button and the zoom buttons need open media only.
            expect(command === null).toBe(snapshot.probe === null);
          } else {
            expect(command).toBeNull();
          }
        }
      });
    }
  });

  describe("the zoom of the timeline", () => {
    it("zooms in, zooms out and fits between the limits", () => {
      const snapshot = createSnapshot({ viewport: { zoom: 2, maxZoom: 8 } });
      expect(planShortcutCommand("zoomIn", snapshot)).toEqual({ kind: "zoomIn" });
      expect(planShortcutCommand("zoomOut", snapshot)).toEqual({ kind: "zoomOut" });
      expect(planShortcutCommand("zoomToFit", snapshot)).toEqual({ kind: "zoomToFit" });
    });

    it("does not zoom in at the ceiling", () => {
      const snapshot = createSnapshot({ viewport: { zoom: 8, maxZoom: 8 } });
      expect(planShortcutCommand("zoomIn", snapshot)).toBeNull();
      expect(planShortcutCommand("zoomOut", snapshot)).toEqual({ kind: "zoomOut" });
      expect(planShortcutCommand("zoomToFit", snapshot)).toEqual({ kind: "zoomToFit" });
    });

    it("does not zoom out or fit at zoom 1, where the whole source fits", () => {
      const snapshot = createSnapshot({ viewport: { zoom: 1, maxZoom: 8 } });
      expect(planShortcutCommand("zoomIn", snapshot)).toEqual({ kind: "zoomIn" });
      expect(planShortcutCommand("zoomOut", snapshot)).toBeNull();
      expect(planShortcutCommand("zoomToFit", snapshot)).toBeNull();
    });

    it("does not zoom an indeterminate extent, whose ceiling is 1", () => {
      const snapshot = createSnapshot({ viewport: { zoom: 1, maxZoom: 1 } });
      for (const action of ["zoomIn", "zoomOut", "zoomToFit"] as const) {
        expect(planShortcutCommand(action, snapshot)).toBeNull();
      }
    });

    it("zooms while a seek is pending and while the source plays", () => {
      for (const snapshot of [
        createSnapshot({ playback: { seekTargetSeconds: 3, presentedFrame: null } }),
        createSnapshot({ playback: { isPlaying: true } }),
        createSnapshot({ playback: { calibrationStatus: "calibrating" } }),
      ]) {
        expect(planShortcutCommand("zoomIn", snapshot)).toEqual({ kind: "zoomIn" });
        expect(planShortcutCommand("zoomOut", snapshot)).toEqual({ kind: "zoomOut" });
      }
    });

    it("a held zoom key stops at each limit on the real viewport store", () => {
      const viewport = createTimelineViewportStore({ maxZoom: 3 });
      const press = (action: ShortcutAction): ShortcutCommand | null => {
        const command = planShortcutCommand(
          action,
          createSnapshot({ viewport: viewport.getState() }),
        );
        if (command?.kind === "zoomIn") viewport.getState().zoomIn();
        if (command?.kind === "zoomOut") viewport.getState().zoomOut();
        if (command?.kind === "zoomToFit") viewport.getState().fit();
        return command;
      };

      // 1.25^5 > 3, so five repeats reach the ceiling, and every repeat after that does
      // nothing.
      for (let repeat = 0; repeat < 5; repeat++) {
        expect(press("zoomIn")).toEqual({ kind: "zoomIn" });
      }
      expect(viewport.getState().zoom).toBe(3);
      expect(press("zoomIn")).toBeNull();

      expect(press("zoomOut")).toEqual({ kind: "zoomOut" });
      expect(viewport.getState().zoom).toBeCloseTo(3 / 1.25, 12);

      expect(press("zoomToFit")).toEqual({ kind: "zoomToFit" });
      expect(viewport.getState().zoom).toBe(1);
      expect(viewport.getState().anchor).toEqual({ kind: "start" });
      expect(press("zoomToFit")).toBeNull();
      expect(press("zoomOut")).toBeNull();
    });
  });

  describe("playback and frame steps", () => {
    it("toggles playback with an active source, with or without a nominal rate", () => {
      expect(planShortcutCommand("togglePlayback", createSnapshot())).toEqual({
        kind: "togglePlayback",
      });
      const noRate = createSnapshot({
        probe: createProbe({ avgFrameRate: null, rFrameRate: null }),
      });
      expect(planShortcutCommand("togglePlayback", noRate)).toEqual({
        kind: "togglePlayback",
      });
    });

    it("toggles playback on a source that never calibrates", () => {
      const uncalibrated = createSnapshot({
        playback: { calibrationStatus: "unavailable", presentedFrame: null },
      });
      expect(planShortcutCommand("togglePlayback", uncalibrated)).toEqual({
        kind: "togglePlayback",
      });
    });

    it("steps one frame with one nominal interval in each direction", () => {
      expect(planShortcutCommand("stepBackOneFrame", createSnapshot())).toEqual({
        kind: "seekNominal",
        frames: -1,
        held: false,
      });
      expect(planShortcutCommand("stepForwardOneFrame", createSnapshot())).toEqual({
        kind: "seekNominal",
        frames: 1,
        held: false,
      });
    });

    it("steps ten frames as one request with ten nominal intervals", () => {
      expect(LARGE_FRAME_STEP).toBe(10);
      expect(planShortcutCommand("stepBackTenFrames", createSnapshot())).toEqual({
        kind: "seekNominal",
        frames: -10,
        held: false,
      });
      expect(planShortcutCommand("stepForwardTenFrames", createSnapshot())).toEqual({
        kind: "seekNominal",
        frames: 10,
        held: false,
      });
    });

    // ADR 019: a held backward step plays no cue, so the plan tells a key repeat from a press.
    it("marks the step of a key repeat as held, and a press or no press as not held", () => {
      const steps = [
        ["stepBackOneFrame", -1],
        ["stepForwardOneFrame", 1],
        ["stepBackTenFrames", -10],
        ["stepForwardTenFrames", 10],
      ] as const;
      for (const [action, frames] of steps) {
        expect(planShortcutCommand(action, createSnapshot(), { repeat: true })).toEqual(
          {
            kind: "seekNominal",
            frames,
            held: true,
          },
        );
        expect(
          planShortcutCommand(action, createSnapshot(), { repeat: false }),
        ).toEqual({
          kind: "seekNominal",
          frames,
          held: false,
        });
        // A menu item plans no press: a single step.
        expect(planShortcutCommand(action, createSnapshot())).toEqual({
          kind: "seekNominal",
          frames,
          held: false,
        });
      }
    });

    it("plans the same command for a repeat and a press of an action that is not a step", () => {
      for (const action of SHORTCUT_ACTIONS) {
        // The arrows with no modifier step a frame while the video is paused, as here.
        if (
          action === "stepBackOneFrame" ||
          action === "stepForwardOneFrame" ||
          action === "stepBackTenFrames" ||
          action === "stepForwardTenFrames" ||
          action === "stepOrJumpBack" ||
          action === "stepOrJumpForward"
        ) {
          continue;
        }
        expect(planShortcutCommand(action, createSnapshot(), { repeat: true })).toEqual(
          planShortcutCommand(action, createSnapshot()),
        );
      }
    });

    it("steps on a source that never calibrates, as the step buttons do (ADR 021)", () => {
      const uncalibrated = createSnapshot({
        playback: { calibrationStatus: "unavailable", presentedFrame: null },
      });
      expect(planShortcutCommand("stepForwardOneFrame", uncalibrated)).toEqual({
        kind: "seekNominal",
        frames: 1,
        held: false,
      });
      expect(planShortcutCommand("stepBackTenFrames", uncalibrated)).toEqual({
        kind: "seekNominal",
        frames: -10,
        held: false,
      });
    });

    it("steps with the rFrameRate when the avgFrameRate is not valid", () => {
      const rOnly = createSnapshot({ probe: createProbe({ avgFrameRate: null }) });
      expect(planShortcutCommand("stepForwardOneFrame", rOnly)).not.toBeNull();
    });

    it("does not step without a valid nominal frame rate", () => {
      const noRate = createSnapshot({
        probe: createProbe({ avgFrameRate: null, rFrameRate: { n: 0, d: 1 } }),
      });
      for (const action of [
        "stepBackOneFrame",
        "stepForwardOneFrame",
        "stepBackTenFrames",
        "stepForwardTenFrames",
      ] as const) {
        expect(planShortcutCommand(action, noRate)).toBeNull();
      }
    });

    it("plays, plays a segment and steps nothing during a decode stall, and still seeks", () => {
      // The stalled element shows no frame, and a seek reloads the preview.
      const stalled = createSnapshot({
        playback: { decodeStall: { atSeconds: 1 }, presentedFrame: null },
        timeline: {
          segments: [segment("seg-1", "0", "180000")],
          currentSegmentId: "seg-1",
        },
      });
      for (const action of [
        "togglePlayback",
        "playSegment",
        "stepBackOneFrame",
        "stepForwardOneFrame",
        "stepBackTenFrames",
        "stepForwardTenFrames",
      ] as const) {
        expect(planShortcutCommand(action, stalled)).toBeNull();
      }
      expect(planShortcutCommand("goToStart", stalled)).toEqual({
        kind: "seekToPts",
        pts: pts("0"),
      });
      expect(planShortcutCommand("goToSegmentOut", stalled)).not.toBeNull();
      expect(planShortcutCommand("goToEnd", stalled)).not.toBeNull();

      // The same snapshot with no stall plays the segment.
      const playable = createSnapshot({
        playback: { decodeStall: null },
        timeline: {
          segments: [segment("seg-1", "0", "180000")],
          currentSegmentId: "seg-1",
        },
      });
      expect(planShortcutCommand("playSegment", playable)).toEqual({
        kind: "playSegment",
        inPts: pts("0"),
        outPts: pts("180000"),
      });
    });
  });

  describe("the time jumps", () => {
    const KEEP_PLAYING = { keepPlaying: true };
    /** A snapshot of a video that plays, where an arrow with no modifier jumps 5 s. */
    const playing = (overrides: SnapshotOverrides = {}): ShortcutSnapshot =>
      createSnapshot({
        ...overrides,
        playback: { isPlaying: true, ...overrides.playback },
      });

    it("jumps 5 s, 1 s and 30 s on the frame grid, and keeps the playback running", () => {
      // Frame 30 (1 s) is on screen at 30 fps, and the extent ends at 10 s.
      expect(planShortcutCommand("stepOrJumpForward", playing())).toEqual({
        kind: "seekToFrameIndex",
        frameIndex: 180,
        options: KEEP_PLAYING,
      });
      expect(planShortcutCommand("jumpForwardOneSecond", createSnapshot())).toEqual({
        kind: "seekToFrameIndex",
        frameIndex: 60,
        options: KEEP_PLAYING,
      });
      expect(planShortcutCommand("jumpBackOneSecond", createSnapshot())).toEqual({
        kind: "seekToFrameIndex",
        frameIndex: 0,
        options: KEEP_PLAYING,
      });
      const atSix = playing({
        playback: { presentedFrame: null, seekTargetSeconds: 6 },
      });
      expect(planShortcutCommand("stepOrJumpBack", atSix)).toEqual({
        kind: "seekToFrameIndex",
        frameIndex: 30,
        options: KEEP_PLAYING,
      });
    });

    it("steps one frame with an arrow while paused, and jumps 5 s while playing", () => {
      expect(planShortcutCommand("stepOrJumpForward", createSnapshot())).toEqual({
        kind: "seekNominal",
        frames: 1,
        held: false,
      });
      // A held arrow is a held step, as a held . is: its backward cue is silent (ADR 019).
      expect(
        planShortcutCommand("stepOrJumpBack", createSnapshot(), { repeat: true }),
      ).toEqual({ kind: "seekNominal", frames: -1, held: true });
      // The same press during playback jumps, and keeps playing.
      expect(planShortcutCommand("stepOrJumpForward", playing())).toEqual({
        kind: "seekToFrameIndex",
        frameIndex: 180,
        options: KEEP_PLAYING,
      });
      // A segment playback plays too, so the arrow jumps there as well.
      const segmentPlayback = playing({
        playback: {
          playbackStop: {
            inPts: pts("60000"),
            outPts: pts("240000"),
            phase: "playing",
          },
        },
      });
      expect(planShortcutCommand("stepOrJumpForward", segmentPlayback)).toEqual({
        kind: "seekToFrameIndex",
        frameIndex: 180,
        options: KEEP_PLAYING,
      });
    });

    it("jumps 5 s with a paused arrow when no frame step can run", () => {
      // No nominal frame rate: the step buttons are disabled, and the arrow still moves.
      const noRate = createSnapshot({
        probe: createProbe({ avgFrameRate: null, rFrameRate: null }),
      });
      expect(planShortcutCommand("stepForwardOneFrame", noRate)).toBeNull();
      expect(planShortcutCommand("stepOrJumpForward", noRate)).not.toBeNull();
      expect(planShortcutCommand("stepOrJumpForward", noRate)?.kind).not.toBe(
        "seekNominal",
      );
      // A decode stall: the step does nothing, and the seek of the jump loads the preview.
      const stalled = createSnapshot({
        playback: { presentedFrame: null, decodeStall: { atSeconds: 1 } },
      });
      expect(planShortcutCommand("stepBackOneFrame", stalled)).toBeNull();
      expect(planShortcutCommand("stepOrJumpBack", stalled)?.kind).not.toBe(
        "seekNominal",
      );
      expect(planShortcutCommand("stepOrJumpBack", stalled)).not.toBeNull();
    });

    it("steps with the rate of the attached clip on a sequence with no one rate", () => {
      // Several clips that do not start on one frame grid: the probe of the sequence has no
      // rate, for the timecode only, and the clip on screen has one (ADR 052).
      const sequence = createSnapshot({
        probe: createProbe({ avgFrameRate: null, rFrameRate: null }),
      });
      const attached: ShortcutSnapshot = { ...sequence, attachedProbe: createProbe() };
      expect(planShortcutCommand("stepOrJumpForward", attached)).toEqual({
        kind: "seekNominal",
        frames: 1,
        held: false,
      });
      expect(planShortcutCommand("stepBackOneFrame", attached)).toEqual({
        kind: "seekNominal",
        frames: -1,
        held: false,
      });
      // The rate of the clip on screen decides, also over a probe that has one: with no rate
      // there, the arrow jumps, and the step does nothing.
      const noClipRate: ShortcutSnapshot = {
        ...createSnapshot(),
        attachedProbe: createProbe({ avgFrameRate: null, rFrameRate: null }),
      };
      expect(planShortcutCommand("stepBackOneFrame", noClipRate)).toBeNull();
      expect(planShortcutCommand("stepOrJumpForward", noClipRate)?.kind).not.toBe(
        "seekNominal",
      );
      expect(planShortcutCommand("stepOrJumpForward", noClipRate)).not.toBeNull();
    });

    it("plans the same jump for a key repeat, a press and a menu", () => {
      for (const action of Object.keys(TIME_JUMP_SECONDS) as TimeJumpAction[]) {
        const once = planShortcutCommand(action, createSnapshot());
        expect(planShortcutCommand(action, createSnapshot(), { repeat: true })).toEqual(
          once,
        );
        expect(
          planShortcutCommand(action, createSnapshot(), { repeat: false }),
        ).toEqual(once);
      }
    });

    it("goes where Home goes for a target before the start, and plays on", () => {
      expect(planShortcutCommand("stepOrJumpBack", playing())).toEqual({
        kind: "seekToPts",
        pts: "0",
        options: KEEP_PLAYING,
      });
      expect(planShortcutCommand("jumpBackThirtySeconds", createSnapshot())).toEqual({
        kind: "seekToPts",
        pts: "0",
        options: KEEP_PLAYING,
      });
      // Home does nothing on the first frame, and so does the jump.
      const atStart = createSnapshot({
        playback: {
          presentedFrame: { mediaTime: 0, inferredSourcePts: pts("0") },
          approximateBrowserTimeSeconds: 0,
        },
      });
      expect(planShortcutCommand("jumpBackOneSecond", atStart)).toBeNull();
      // Without a calibration, Home goes to time zero on the approximate clock.
      const uncalibrated = playing({
        playback: {
          calibrationStatus: "unavailable",
          presentedFrame: null,
          approximateBrowserTimeSeconds: 2,
        },
      });
      expect(planShortcutCommand("stepOrJumpBack", uncalibrated)).toEqual({
        kind: "seekApproximate",
        seconds: 0,
        options: { ...APPROXIMATE_SHORTCUT_SEEK_OPTIONS, keepPlaying: true },
      });
    });

    it("goes where End goes for a target at or after the end, and plays on", () => {
      // The last frame of 10 s at 30 fps is frame 299.
      expect(planShortcutCommand("jumpForwardThirtySeconds", createSnapshot())).toEqual(
        {
          kind: "seekToFrameIndex",
          frameIndex: 299,
          options: KEEP_PLAYING,
        },
      );
      // End does nothing on the last frame, and so does the jump.
      const atLast = createSnapshot({
        playback: {
          presentedFrame: { mediaTime: 299 / 30, inferredSourcePts: pts("897000") },
        },
      });
      expect(planShortcutCommand("jumpForwardOneSecond", atLast)).toBeNull();
      // Off the grid, End seeks to the last tick with its own option.
      const variable = createSnapshot({
        probe: createProbe({ rFrameRate: { n: 60, d: 1 } }),
      });
      expect(planShortcutCommand("jumpForwardThirtySeconds", variable)).toEqual({
        kind: "seekToPts",
        pts: "899999",
        options: { ...EXTENT_END_SEEK_OPTIONS, keepPlaying: true },
      });
      // Without a calibration, End goes to the end of the ruler on the approximate clock.
      const uncalibrated = playing({
        playback: {
          calibrationStatus: "unavailable",
          presentedFrame: null,
          approximateBrowserTimeSeconds: 8,
        },
      });
      expect(planShortcutCommand("stepOrJumpForward", uncalibrated)).toEqual({
        kind: "seekApproximate",
        seconds: 10,
        options: { ...APPROXIMATE_SHORTCUT_SEEK_OPTIONS, keepPlaying: true },
      });
    });

    it("seeks off the grid by PTS, and without a calibration on the approximate clock", () => {
      const variable = playing({
        probe: createProbe({ rFrameRate: { n: 60, d: 1 } }),
      });
      expect(planShortcutCommand("stepOrJumpForward", variable)).toEqual({
        kind: "seekToPts",
        pts: "540000",
        options: KEEP_PLAYING,
      });
      const uncalibrated = createSnapshot({
        playback: {
          calibrationStatus: "unavailable",
          presentedFrame: null,
          approximateBrowserTimeSeconds: 2,
        },
      });
      expect(planShortcutCommand("jumpForwardOneSecond", uncalibrated)).toEqual({
        kind: "seekApproximate",
        seconds: 3,
        options: KEEP_PLAYING,
      });
    });

    it("does nothing while the extent is indeterminate", () => {
      const indeterminate = createSnapshot({
        probe: createProbe({
          videoDurationTicks: null,
          approximateDurationSeconds: null,
        }),
        playback: { runtimeBrowserDurationSeconds: null },
      });
      for (const action of Object.keys(TIME_JUMP_SECONDS) as TimeJumpAction[]) {
        expect(planShortcutCommand(action, indeterminate)).toBeNull();
      }
    });

    it("jumps while a drag trims a segment edge, as Home and End do", () => {
      expect(
        planShortcutCommand("jumpForwardOneSecond", {
          ...createSnapshot(),
          isTrimDragging: true,
        }),
      ).toEqual({ kind: "seekToFrameIndex", frameIndex: 60, options: KEEP_PLAYING });
    });
  });

  describe("the edit points", () => {
    /** Two segments, [0.5 s, 1 s) and [2 s, 3 s), and frame 30 (1 s) on screen. */
    const withSegments = (overrides: SnapshotOverrides = {}) =>
      createSnapshot({
        ...overrides,
        timeline: {
          segments: [segment("a", "45000", "90000"), segment("b", "180000", "270000")],
          ...overrides.timeline,
        },
      });

    it("goes to the previous and the next point, past the point on screen", () => {
      // The Out of a is on screen.
      expect(planShortcutCommand("goToPreviousEditPoint", withSegments())).toEqual({
        kind: "seekToPts",
        pts: "45000",
      });
      expect(planShortcutCommand("goToNextEditPoint", withSegments())).toEqual({
        kind: "seekToPts",
        pts: "180000",
      });
    });

    it("goes to the pending In", () => {
      const pending = createSnapshot({ timeline: { pendingInPts: pts("150000") } });
      expect(planShortcutCommand("goToNextEditPoint", pending)).toEqual({
        kind: "seekToPts",
        pts: "150000",
      });
      expect(planShortcutCommand("goToPreviousEditPoint", pending)).toBeNull();
    });

    it("owns the key and does nothing when no point lies on that side", () => {
      expect(planShortcutCommand("goToPreviousEditPoint", createSnapshot())).toBeNull();
      expect(planShortcutCommand("goToNextEditPoint", createSnapshot())).toBeNull();
      const afterAll = withSegments({
        playback: {
          presentedFrame: { mediaTime: 5, inferredSourcePts: pts("450000") },
        },
      });
      expect(planShortcutCommand("goToNextEditPoint", afterAll)).toBeNull();
      expect(planShortcutCommand("goToPreviousEditPoint", afterAll)).toEqual({
        kind: "seekToPts",
        pts: "270000",
      });
    });

    it("needs a calibration, as Go to In does, and asks for the seek while it is open", () => {
      const unavailable = withSegments({
        playback: { calibrationStatus: "unavailable", presentedFrame: null },
      });
      expect(planShortcutCommand("goToNextEditPoint", unavailable)).toBeNull();
      expect(planShortcutCommand("goToPreviousEditPoint", unavailable)).toBeNull();
      // While the calibration is open, the store defers the seek until the anchor.
      const calibrating = withSegments({
        playback: {
          calibrationStatus: "calibrating",
          presentedFrame: null,
          approximateBrowserTimeSeconds: 0,
        },
      });
      expect(planShortcutCommand("goToNextEditPoint", calibrating)).toEqual({
        kind: "seekToPts",
        pts: "45000",
      });
    });

    it("counts from the pending target", () => {
      const pending = withSegments({
        playback: { presentedFrame: null, seekTargetSeconds: 2 },
      });
      expect(planShortcutCommand("goToNextEditPoint", pending)).toEqual({
        kind: "seekToPts",
        pts: "270000",
      });
      expect(planShortcutCommand("goToPreviousEditPoint", pending)).toEqual({
        kind: "seekToPts",
        pts: "90000",
      });
    });

    it("ignores the points of another source", () => {
      const other = createSnapshot({
        timeline: { segments: [segment("x", "180000", "270000", "source-2")] },
      });
      expect(planShortcutCommand("goToNextEditPoint", other)).toBeNull();
    });

    it("takes the end of a sequence of audio clips as a point in its last step (ADR 109)", () => {
      // Clips of 1 s at 44100 Hz. The Out of the segment is at the start of the third clip.
      const facts = {
        videoTimeBase: { n: 1, d: 44_100 },
        videoStartPts: pts("0"),
        videoEndPts: pts("44100"),
        videoDurationTicks: ticks("44100"),
        approximateDurationSeconds: 1,
      };
      const steps = { n: 100, d: 1 };
      const media = {
        "/a.wav": {
          path: "/a.wav",
          probe: { ...facts, avgFrameRate: steps, rFrameRate: steps, audioOnly: true },
        } as unknown as ImportMediaResult,
      };
      const store = createTimelineStore();
      store.getState().loadSequence(
        ["a", "b", "c"].map((id) => ({ id, sourceId: "/a.wav" })),
        [{ id: "/a.wav", ...facts }],
        [
          {
            id: "s",
            inClipId: "b",
            inPts: pts("22050"),
            outClipId: "b",
            outPts: pts("44100"),
          },
        ],
      );
      store.getState().setAttachedClip("b");
      const press = (action: "goToNextEditPoint" | "goToPreviousEditPoint") => {
        const timeline = store.getState();
        return planShortcutCommand(action, {
          ...createSnapshot({
            probe: virtualMediaOf(timeline, media)?.probe,
            playback: {
              // The last step of the second clip.
              presentedFrame: { mediaTime: 0.99, inferredSourcePts: pts("87759") },
            },
          }),
          timeline,
          media,
        });
      };
      // The Out is the first step of the third clip.
      expect(press("goToNextEditPoint")).toEqual({ kind: "seekToPts", pts: "88200" });
      store.getState().removeClip(2);
      expect(store.getState().segments).toMatchObject([
        { inPts: "66150", outPts: "88200" },
      ]);
      expect(press("goToNextEditPoint")).toBeNull();
      expect(press("goToPreviousEditPoint")).toEqual({
        kind: "seekToPts",
        pts: "66150",
      });
    });

    it("jumps from step to step in a sequence of audio clips (ADR 109)", () => {
      const sequence = audioSequence(
        wav(44_101, 2_646_060),
        wav(48_001, 2_880_060),
        wav(44_100, 2_646_000),
      );
      const { at, media, probe, store } = sequence;
      const player = playAudioSequence(sequence);
      const press = (action: ShortcutAction, place: bigint) => {
        player.seek(place);
        return planShortcutCommand(action, {
          ...createSnapshot({ probe, playback: player.present() }),
          timeline: store.getState(),
          media,
        });
      };
      const from = at(2, 3001 * 441);
      const to = at(2, 3101 * 441);
      const options = TIME_JUMP_SEEK_OPTIONS;
      expect(press("jumpForwardOneSecond", from)).toEqual({
        kind: "seekToPts",
        pts: to.toString(),
        options,
      });
      expect(press("jumpBackOneSecond", to)).toEqual({
        kind: "seekToPts",
        pts: from.toString(),
        options,
      });
      expect(press("jumpBackOneSecond", 0n)).toEqual({
        kind: "seekToPts",
        pts: "0",
        options,
      });
      // Past the end: the seek of End, to the last step.
      const last = at(2, 5999 * 441);
      expect(press("jumpForwardThirtySeconds", from)).toEqual({
        kind: "seekToPts",
        pts: last.toString(),
        options,
      });
      for (const place of [from, last]) {
        expect(press("goToEnd", place)).toEqual({
          kind: "seekToPts",
          pts: last.toString(),
        });
      }
      expect(press("jumpForwardOneSecond", last)).toBeNull();
    });
  });

  describe("a target that is on screen (ADR 109)", () => {
    const at = (probe: ShortcutProbe, target: string) =>
      createSnapshot({
        probe,
        playback: {
          presentedFrame: {
            mediaTime: Number(target) / probe.videoTimeBase.d,
            inferredSourcePts: pts(target),
          },
        },
        timeline: {
          segments: [segment("s", "45000", "90000")],
          currentSegmentId: "s",
        },
      });
    const video = createProbe({ videoDurationTicks: ticks("180000") });
    const audio = createProbe({
      ...video,
      avgFrameRate: { n: 100, d: 1 },
      rFrameRate: { n: 100, d: 1 },
      audioOnly: true,
    });
    const options = TIME_JUMP_SEEK_OPTIONS;

    it.each<[ShortcutAction, string, object]>([
      ["goToStart", "0", {}],
      ["jumpBackOneSecond", "0", { options }],
      ["goToSegmentIn", "45000", {}],
      ["goToSegmentOut", "90000", {}],
    ])("%s seeks there only in an audio source", (action, target, more) => {
      expect(planShortcutCommand(action, at(audio, target))).toEqual({
        kind: "seekToPts",
        pts: target,
        ...more,
      });
      expect(planShortcutCommand(action, at(video, target))).toBeNull();
    });

    it("End seeks there only in an audio source, and a jump past the end does not", () => {
      const lastStep = at(audio, String(199 * 900));
      expect(planShortcutCommand("goToEnd", lastStep)).toEqual({
        kind: "seekToFrameIndex",
        frameIndex: 199,
      });
      expect(planShortcutCommand("jumpForwardOneSecond", lastStep)).toBeNull();
      const lastFrame = at(video, String(59 * 3000));
      expect(planShortcutCommand("goToEnd", lastFrame)).toBeNull();
      expect(planShortcutCommand("jumpForwardOneSecond", lastFrame)).toBeNull();
    });
  });

  describe("Home and End", () => {
    it("goes to videoStartPts on a calibrated source", () => {
      const snapshot = createSnapshot({
        probe: createProbe({ videoStartPts: pts("-3003") }),
      });
      expect(planShortcutCommand("goToStart", snapshot)).toEqual({
        kind: "seekToPts",
        pts: "-3003",
      });
    });

    it("goes to time zero on the approximate clock when the source never calibrates", () => {
      const snapshot = createSnapshot({
        playback: { calibrationStatus: "unavailable", presentedFrame: null },
      });
      expect(planShortcutCommand("goToStart", snapshot)).toEqual({
        kind: "seekApproximate",
        seconds: 0,
      });
    });

    it("plans Home and End while the calibration is open, for the store to defer", () => {
      // The store defers a seek until the anchor, so a seek in that window no longer refuses
      // precise editing (ADR 022). Home goes to videoStartPts, and End to the last frame, as on
      // a calibrated source.
      const calibrating = createSnapshot({
        playback: { calibrationStatus: "calibrating", presentedFrame: null },
      });
      expect(planShortcutCommand("goToStart", calibrating)).toEqual({
        kind: "seekToPts",
        pts: "0",
      });
      expect(planShortcutCommand("goToEnd", calibrating)).toEqual({
        kind: "seekToFrameIndex",
        frameIndex: 299,
      });
      // Off the frame grid End goes to the last tick while the calibration is open too.
      const vfrCalibrating = createSnapshot({
        probe: createProbe({ avgFrameRate: { n: 2997, d: 100 } }),
        playback: { calibrationStatus: "calibrating", presentedFrame: null },
      });
      expect(planShortcutCommand("goToEnd", vfrCalibrating)).toEqual({
        kind: "seekToPts",
        pts: "899999",
        options: EXTENT_END_SEEK_OPTIONS,
      });
      // The frame step keeps the looser condition of the step buttons (ADR 021).
      expect(planShortcutCommand("stepForwardOneFrame", calibrating)).not.toBeNull();
    });

    it("goes to step 0 of an audio file that is shorter than one step (ADR 109)", () => {
      // One sample at 22050 Hz, which the margin of ADR 028 covers.
      const probe = createProbe({
        videoTimeBase: { n: 1, d: 22_050 },
        videoDurationTicks: ticks("1"),
        approximateDurationSeconds: 1 / 22_050,
        avgFrameRate: { n: 100, d: 1 },
        rFrameRate: { n: 100, d: 1 },
        audioOnly: true,
      });
      const presentedFrame = { mediaTime: 0, inferredSourcePts: pts("0") };
      expect(
        planShortcutCommand(
          "goToEnd",
          createSnapshot({ probe, playback: { presentedFrame } }),
        ),
      ).toEqual({ kind: "seekToFrameIndex", frameIndex: 0 });
    });

    it("does nothing on Home when the first frame is already on screen", () => {
      const atStart = createSnapshot({
        playback: { presentedFrame: { mediaTime: 0, inferredSourcePts: pts("0") } },
      });
      expect(planShortcutCommand("goToStart", atStart)).toBeNull();
    });

    it("goes to the start when the first frame is on screen but a seek is pending", () => {
      // The element is moving away from the presented frame, so the seek must still run.
      const leaving = createSnapshot({
        playback: {
          presentedFrame: { mediaTime: 0, inferredSourcePts: pts("0") },
          seekTargetSeconds: 3,
        },
      });
      expect(planShortcutCommand("goToStart", leaving)).toEqual({
        kind: "seekToPts",
        pts: "0",
      });
    });

    it("goes to time zero on the approximate clock when videoStartPts is missing", () => {
      const snapshot = createSnapshot({ probe: createProbe({ videoStartPts: null }) });
      expect(planShortcutCommand("goToStart", snapshot)).toEqual({
        kind: "seekApproximate",
        seconds: 0,
      });
    });

    it("goes to the index of the last frame on the frame grid of a calibrated source", () => {
      // 900000 ticks at 1/90000 is 10 s, 300 frames at 30 fps: the last one is frame 299.
      expect(planShortcutCommand("goToEnd", createSnapshot())).toEqual({
        kind: "seekToFrameIndex",
        frameIndex: 299,
      });
      // The index counts from videoStartPts.
      const offset = createSnapshot({
        probe: createProbe({ videoStartPts: pts("-3003") }),
        playback: { presentedFrame: { mediaTime: 1, inferredSourcePts: pts("87000") } },
      });
      expect(planShortcutCommand("goToEnd", offset)).toEqual({
        kind: "seekToFrameIndex",
        frameIndex: 299,
      });
    });

    it("takes the index of the last frame that starts inside the extent by more than the margin", () => {
      // On these time bases the ADR 028 margin is one tick. The frame that holds the last tick
      // with that margin added is the frame after the last one, which End does not go to.
      const cases: readonly [Partial<ShortcutProbe>, number][] = [
        [
          {
            videoTimeBase: { n: 1, d: 1000 },
            videoDurationTicks: ticks("10010"),
            avgFrameRate: { n: 30000, d: 1001 },
            rFrameRate: { n: 30000, d: 1001 },
          },
          299,
        ],
        [
          {
            videoTimeBase: { n: 1, d: 1000 },
            videoDurationTicks: ticks("10000"),
          },
          299,
        ],
        [
          {
            videoTimeBase: { n: 1, d: 600 },
            videoDurationTicks: ticks("25025"),
            approximateDurationSeconds: 41.75,
            avgFrameRate: { n: 24000, d: 1001 },
            rFrameRate: { n: 24000, d: 1001 },
          },
          999,
        ],
      ];
      for (const [probe, frameIndex] of cases) {
        const snapshot = createSnapshot({
          probe: createProbe(probe),
          playback: { presentedFrame: null },
        });
        expect(planShortcutCommand("goToEnd", snapshot)).toEqual({
          kind: "seekToFrameIndex",
          frameIndex,
        });
      }
    });

    it("goes to the last tick of the extent off the frame grid", () => {
      const lastTick: ShortcutCommand = {
        kind: "seekToPts",
        pts: pts("899999"),
        options: EXTENT_END_SEEK_OPTIONS,
      };
      // A variable frame rate: the average and the real rate differ.
      const vfr = createSnapshot({
        probe: createProbe({ avgFrameRate: { n: 2997, d: 100 } }),
      });
      expect(planShortcutCommand("goToEnd", vfr)).toEqual(lastTick);
      // No nominal rate, so no grid.
      const noRate = createSnapshot({
        probe: createProbe({ avgFrameRate: null, rFrameRate: null }),
      });
      expect(planShortcutCommand("goToEnd", noRate)).toEqual(lastTick);
      // A coarse time base: 1/24 at 23.976 fps, where one tick is almost a whole frame.
      const coarse = createSnapshot({
        probe: createProbe({
          videoTimeBase: { n: 1, d: 24 },
          videoDurationTicks: ticks("240"),
          avgFrameRate: { n: 24000, d: 1001 },
          rFrameRate: { n: 24000, d: 1001 },
        }),
        playback: { presentedFrame: { mediaTime: 1, inferredSourcePts: pts("24") } },
      });
      expect(planShortcutCommand("goToEnd", coarse)).toEqual({
        ...lastTick,
        pts: "239",
      });
      // The last tick counts from videoStartPts.
      const offset = createSnapshot({
        probe: createProbe({
          videoStartPts: pts("-3003"),
          avgFrameRate: { n: 2997, d: 100 },
        }),
        playback: { presentedFrame: { mediaTime: 1, inferredSourcePts: pts("87000") } },
      });
      expect(planShortcutCommand("goToEnd", offset)).toEqual({
        ...lastTick,
        pts: "896996",
      });
    });

    it("goes to the end of the ruler on the approximate clock without a calibration", () => {
      const uncalibrated = createSnapshot({
        playback: { calibrationStatus: "unavailable", presentedFrame: null },
      });
      expect(planShortcutCommand("goToEnd", uncalibrated)).toEqual({
        kind: "seekApproximate",
        seconds: 10,
      });
    });

    it("keeps the approximate clock without the extent in ticks, with the extent rule of the ruler (ADR 007)", () => {
      const noTicks = createSnapshot({
        probe: createProbe({ videoDurationTicks: null }),
      });
      expect(planShortcutCommand("goToEnd", noTicks)).toEqual({
        kind: "seekApproximate",
        seconds: 10.01,
      });
      // An empty extent names no last frame either.
      const emptyExtent = createSnapshot({
        probe: createProbe({ videoDurationTicks: ticks("0") }),
      });
      expect(planShortcutCommand("goToEnd", emptyExtent)).toEqual({
        kind: "seekApproximate",
        seconds: 10.01,
      });
      // Nor does a source without videoStartPts, which also cannot calibrate.
      const noStart = createSnapshot({
        probe: createProbe({ videoStartPts: null }),
        playback: { calibrationStatus: "unavailable", presentedFrame: null },
      });
      expect(planShortcutCommand("goToEnd", noStart)).toEqual({
        kind: "seekApproximate",
        seconds: 10,
      });

      const browserOnly = createSnapshot({
        probe: createProbe({
          videoDurationTicks: null,
          approximateDurationSeconds: null,
        }),
      });
      expect(planShortcutCommand("goToEnd", browserOnly)).toEqual({
        kind: "seekApproximate",
        seconds: 10.02,
      });
    });

    it("does not go to the end of an indeterminate extent", () => {
      const indeterminate = createSnapshot({
        probe: createProbe({
          videoDurationTicks: null,
          approximateDurationSeconds: null,
        }),
        playback: { runtimeBrowserDurationSeconds: null },
      });
      expect(planShortcutCommand("goToEnd", indeterminate)).toBeNull();
    });

    // End on the approximate clock of a calibrated source whose probe gives no extent in
    // ticks. The end of the ruler is the approximate duration, 10 s at 30 fps. The last frame
    // (PTS 897000) starts one interval before it, so End compares the position of the element,
    // not the presented frame.
    const APPROXIMATE_PROBE = createProbe({
      videoDurationTicks: null,
      approximateDurationSeconds: 10,
    });
    const LAST_FRAME = { mediaTime: 299 / 30, inferredSourcePts: pts("897000") };
    const END_SEEK: ShortcutCommand = { kind: "seekApproximate", seconds: 10 };
    const atEndSnapshot = (
      playback: Partial<ShortcutSnapshot["playback"]> = {},
      probe: ShortcutProbe = APPROXIMATE_PROBE,
    ): ShortcutSnapshot =>
      createSnapshot({
        probe,
        playback: {
          presentedFrame: LAST_FRAME,
          approximateBrowserTimeSeconds: 10,
          ...playback,
        },
      });

    it("does nothing on End when the element already stands at the end", () => {
      expect(planShortcutCommand("goToEnd", atEndSnapshot())).toBeNull();
      // Less than half a frame interval from the end, on either side of it.
      for (const position of [10 - 0.4 / 30, 10 + 0.4 / 30]) {
        expect(
          planShortcutCommand(
            "goToEnd",
            atEndSnapshot({ approximateBrowserTimeSeconds: position }),
          ),
        ).toBeNull();
      }
    });

    it("goes to the end from one frame before it", () => {
      const oneFrameBefore = atEndSnapshot({
        approximateBrowserTimeSeconds: 10 - 1 / 30,
      });
      expect(planShortcutCommand("goToEnd", oneFrameBefore)).toEqual(END_SEEK);
    });

    it("goes to the end when a seek is pending, even from the end", () => {
      // The element is moving away from the end, so the seek must still run.
      const leaving = atEndSnapshot({ seekTargetSeconds: 3 });
      expect(planShortcutCommand("goToEnd", leaving)).toEqual(END_SEEK);
    });

    it("goes to the end from the end without a frame, a clock, a calibration or a pause", () => {
      const cases: Partial<ShortcutSnapshot["playback"]>[] = [
        { presentedFrame: null },
        { approximateBrowserTimeSeconds: null },
        { calibrationStatus: "unavailable", presentedFrame: null },
        // The clock is a timeupdate sample during playback, and the seek stops the playback.
        { isPlaying: true },
      ];
      for (const playback of cases) {
        expect(planShortcutCommand("goToEnd", atEndSnapshot(playback))).toEqual(
          END_SEEK,
        );
      }
    });

    it("does nothing on End at the end without a nominal rate, within one microsecond", () => {
      const noRate: ShortcutProbe = {
        ...APPROXIMATE_PROBE,
        avgFrameRate: null,
        rFrameRate: null,
      };
      expect(planShortcutCommand("goToEnd", atEndSnapshot({}, noRate))).toBeNull();
      expect(
        planShortcutCommand(
          "goToEnd",
          atEndSnapshot({ approximateBrowserTimeSeconds: 10 + 1e-7 }, noRate),
        ),
      ).toBeNull();
      // No frame interval is known, so a position one millisecond away still seeks.
      expect(
        planShortcutCommand(
          "goToEnd",
          atEndSnapshot({ approximateBrowserTimeSeconds: 10 - 1e-3 }, noRate),
        ),
      ).toEqual(END_SEEK);
    });

    describe("the last frame on screen (ADR 026)", () => {
      const onScreen = (
        inferredSourcePts: string,
        playback: Partial<ShortcutSnapshot["playback"]> = {},
        probe: ShortcutProbe = createProbe(),
      ): ShortcutSnapshot =>
        createSnapshot({
          probe,
          playback: {
            presentedFrame: {
              mediaTime: 9.9,
              inferredSourcePts: pts(inferredSourcePts),
            },
            // The position of the element does not decide: the rule compares the frame.
            approximateBrowserTimeSeconds: 3,
            ...playback,
          },
        });
      const LAST_INDEX: ShortcutCommand = { kind: "seekToFrameIndex", frameIndex: 299 };

      it("does nothing on the grid when the frame on screen has the index of the last frame", () => {
        expect(planShortcutCommand("goToEnd", onScreen("897000"))).toBeNull();
        // A frame start that the container stored a tick late is the same frame (ADR 028).
        expect(planShortcutCommand("goToEnd", onScreen("897001"))).toBeNull();
        // The frame before it.
        expect(planShortcutCommand("goToEnd", onScreen("894000"))).toEqual(LAST_INDEX);
      });

      it("does nothing on a grid with a one-tick margin at the last of the whole frames", () => {
        // 29.97 fps on 1/1000: frame 299 starts at 9976.6 ms, stored as 9977.
        const matroska = createProbe({
          videoTimeBase: { n: 1, d: 1000 },
          videoDurationTicks: ticks("10010"),
          avgFrameRate: { n: 30000, d: 1001 },
          rFrameRate: { n: 30000, d: 1001 },
        });
        expect(
          planShortcutCommand("goToEnd", onScreen("9977", {}, matroska)),
        ).toBeNull();
        expect(planShortcutCommand("goToEnd", onScreen("9943", {}, matroska))).toEqual({
          kind: "seekToFrameIndex",
          frameIndex: 299,
        });
      });

      it("never moves back from a frame past the last frame of the extent", () => {
        // The source shows a frame that the reported extent leaves out: index 300 on the grid,
        // and a frame after the last tick off the grid.
        expect(planShortcutCommand("goToEnd", onScreen("900000"))).toBeNull();
        expect(planShortcutCommand("goToEnd", onScreen("903000"))).toBeNull();
        const vfr = createProbe({ avgFrameRate: { n: 2997, d: 100 } });
        expect(planShortcutCommand("goToEnd", onScreen("900500", {}, vfr))).toBeNull();
      });

      it("seeks on the grid when a seek is pending or the source plays", () => {
        expect(
          planShortcutCommand("goToEnd", onScreen("897000", { seekTargetSeconds: 3 })),
        ).toEqual(LAST_INDEX);
        // The store then only pauses while the element is inside the last frame.
        expect(
          planShortcutCommand("goToEnd", onScreen("897000", { isPlaying: true })),
        ).toEqual(LAST_INDEX);
      });

      it("does nothing off the grid when the frame on screen starts at the last tick", () => {
        const coarse = createProbe({
          videoTimeBase: { n: 1, d: 24 },
          videoDurationTicks: ticks("240"),
          avgFrameRate: { n: 24000, d: 1001 },
          rFrameRate: { n: 24000, d: 1001 },
        });
        expect(planShortcutCommand("goToEnd", onScreen("239", {}, coarse))).toBeNull();
        expect(
          planShortcutCommand("goToEnd", onScreen("239", { isPlaying: true }, coarse)),
        ).toEqual({
          kind: "seekToPts",
          pts: "239",
          options: EXTENT_END_SEEK_OPTIONS,
        });
      });

      it("leaves a last frame that starts before the last tick to the store off the grid", () => {
        // A variable rate: the frame on screen can be the last frame, but no boundary says so.
        // The store answers from the position of the element (extentEnd).
        const vfr = createProbe({ avgFrameRate: { n: 2997, d: 100 } });
        expect(planShortcutCommand("goToEnd", onScreen("897030", {}, vfr))).toEqual({
          kind: "seekToPts",
          pts: "899999",
          options: EXTENT_END_SEEK_OPTIONS,
        });
      });
    });
  });

  describe("Mark In and Mark Out", () => {
    it("marks In at the PTS of the presented frame", () => {
      expect(planShortcutCommand("markIn", createSnapshot())).toEqual({
        kind: "markIn",
        pts: "90000",
      });
    });

    it("does not mark during a pending seek, which clears the presented frame", () => {
      const pending = createSnapshot({
        playback: { presentedFrame: null },
        timeline: { pendingInPts: pts("0") },
      });
      expect(planShortcutCommand("markIn", pending)).toBeNull();
      expect(planShortcutCommand("markOut", pending)).toBeNull();
    });

    it("does not mark on a source that is not calibrated", () => {
      for (const calibrationStatus of ["calibrating", "unavailable"] as const) {
        const snapshot = createSnapshot({
          playback: { calibrationStatus },
          timeline: { pendingInPts: pts("0") },
        });
        expect(planShortcutCommand("markIn", snapshot)).toBeNull();
        expect(planShortcutCommand("markOut", snapshot)).toBeNull();
      }
    });

    it("applies the canMarkIn rule to a current segment", () => {
      // The playhead at 90000 is inside [0, 180000), so Mark In moves the In boundary.
      const inside = createSnapshot({
        timeline: {
          segments: [segment("a", "0", "180000")],
          currentSegmentId: "a",
        },
      });
      expect(planShortcutCommand("markIn", inside)).toEqual({
        kind: "markIn",
        pts: "90000",
      });

      // The playhead at or after the Out boundary: Mark In finishes the segment and starts the
      // next one at the frame on screen, so the key plans the same call with that PTS.
      for (const outPts of ["90000", "60000"]) {
        const atOrAfterOut = createSnapshot({
          timeline: {
            segments: [segment("a", "0", outPts)],
            currentSegmentId: "a",
          },
        });
        expect(planShortcutCommand("markIn", atOrAfterOut)).toEqual({
          kind: "markIn",
          pts: "90000",
        });
      }

      // The playhead before the In boundary moves the In earlier.
      const beforeIn = createSnapshot({
        timeline: {
          segments: [segment("a", "120000", "180000")],
          currentSegmentId: "a",
        },
      });
      expect(planShortcutCommand("markIn", beforeIn)).toEqual({
        kind: "markIn",
        pts: "90000",
      });

      // The playhead at the In boundary would change nothing.
      const atIn = createSnapshot({
        timeline: {
          segments: [segment("a", "90000", "180000")],
          currentSegmentId: "a",
        },
      });
      expect(planShortcutCommand("markIn", atIn)).toBeNull();
    });

    it("marks Out only after a pending In mark that lies before the frame", () => {
      expect(planShortcutCommand("markOut", createSnapshot())).toBeNull();

      const before = createSnapshot({ timeline: { pendingInPts: pts("3000") } });
      expect(planShortcutCommand("markOut", before)).toEqual({
        kind: "markOut",
        pts: "90000",
      });

      const same = createSnapshot({ timeline: { pendingInPts: pts("90000") } });
      expect(planShortcutCommand("markOut", same)).toBeNull();
    });

    it("applies the canMarkOut rule to a current segment", () => {
      const inside = createSnapshot({
        timeline: {
          segments: [segment("a", "0", "180000")],
          currentSegmentId: "a",
        },
      });
      expect(planShortcutCommand("markOut", inside)).toEqual({
        kind: "markOut",
        pts: "90000",
      });

      const atIn = createSnapshot({
        timeline: {
          segments: [segment("a", "90000", "180000")],
          currentSegmentId: "a",
        },
      });
      expect(planShortcutCommand("markOut", atIn)).toBeNull();
    });
  });

  describe("Go to In and Go to Out", () => {
    const withSegment = (overrides: SnapshotOverrides = {}) =>
      createSnapshot({
        ...overrides,
        timeline: {
          segments: [segment("a", "30000", "60000"), segment("b", "120000", "150000")],
          currentSegmentId: "b",
          ...overrides.timeline,
        },
      });

    it("goes to the In and the Out of the named segment", () => {
      expect(planShortcutCommand("goToSegmentIn", withSegment())).toEqual({
        kind: "seekToPts",
        pts: "120000",
      });
      // outPts is the first frame after the half-open segment (ADR 002).
      expect(planShortcutCommand("goToSegmentOut", withSegment())).toEqual({
        kind: "seekToPts",
        pts: "150000",
      });
    });

    it("goes to the pending In mark when no segment is current", () => {
      const pending = createSnapshot({ timeline: { pendingInPts: pts("45000") } });
      expect(planShortcutCommand("goToSegmentIn", pending)).toEqual({
        kind: "seekToPts",
        pts: "45000",
      });
      // A pending mark has no Out.
      expect(planShortcutCommand("goToSegmentOut", pending)).toBeNull();
    });

    it("does nothing with no current segment and no pending In mark", () => {
      expect(planShortcutCommand("goToSegmentIn", createSnapshot())).toBeNull();
      expect(planShortcutCommand("goToSegmentOut", createSnapshot())).toBeNull();
    });

    it("does not go to a segment of another source", () => {
      const foreign = createSnapshot({
        timeline: {
          segments: [segment("x", "30000", "60000", "source-2")],
          currentSegmentId: "x",
        },
      });
      expect(planShortcutCommand("goToSegmentIn", foreign)).toBeNull();
      expect(planShortcutCommand("goToSegmentOut", foreign)).toBeNull();
    });

    it("does not go to a stored PTS that does not parse", () => {
      const malformed = createSnapshot({
        timeline: {
          segments: [segment("a", "+30000", "6e4")],
          currentSegmentId: "a",
        },
      });
      expect(planShortcutCommand("goToSegmentIn", malformed)).toBeNull();
      expect(planShortcutCommand("goToSegmentOut", malformed)).toBeNull();
    });

    it("does not go anywhere on a source that cannot calibrate", () => {
      // seekToPts would report a failed seek there.
      const snapshot = withSegment({
        playback: { calibrationStatus: "unavailable", presentedFrame: null },
      });
      expect(planShortcutCommand("goToSegmentIn", snapshot)).toBeNull();
      expect(planShortcutCommand("goToSegmentOut", snapshot)).toBeNull();
    });

    it("goes while the calibration is open, for the store to defer", () => {
      // The store defers seekToPts until the anchor, and then runs it on the calibrated
      // mapping (ADR 022). No frame is on screen yet, so the target is never the frame there.
      const snapshot = withSegment({
        playback: { calibrationStatus: "calibrating", presentedFrame: null },
      });
      expect(planShortcutCommand("goToSegmentIn", snapshot)).toEqual({
        kind: "seekToPts",
        pts: "120000",
      });
      expect(planShortcutCommand("goToSegmentOut", snapshot)).not.toBeNull();
    });

    it("goes during a pending seek, which needs no presented frame", () => {
      const pendingSeek = withSegment({ playback: { presentedFrame: null } });
      expect(planShortcutCommand("goToSegmentIn", pendingSeek)).toEqual({
        kind: "seekToPts",
        pts: "120000",
      });
    });

    it("does nothing when the In or the Out is the frame on screen", () => {
      const atIn = withSegment({
        playback: {
          presentedFrame: { mediaTime: 4 / 3, inferredSourcePts: pts("120000") },
        },
      });
      expect(planShortcutCommand("goToSegmentIn", atIn)).toBeNull();
      expect(planShortcutCommand("goToSegmentOut", atIn)).toEqual({
        kind: "seekToPts",
        pts: "150000",
      });

      const atOut = withSegment({
        playback: {
          presentedFrame: { mediaTime: 5 / 3, inferredSourcePts: pts("150000") },
        },
      });
      expect(planShortcutCommand("goToSegmentOut", atOut)).toBeNull();
      expect(planShortcutCommand("goToSegmentIn", atOut)).toEqual({
        kind: "seekToPts",
        pts: "120000",
      });
    });

    it("does nothing when the pending In mark is the frame on screen", () => {
      const atPending = createSnapshot({ timeline: { pendingInPts: pts("90000") } });
      expect(planShortcutCommand("goToSegmentIn", atPending)).toBeNull();
    });

    it("goes to the frame on screen when a seek is pending", () => {
      // ADR 022: an RVFC callback for an earlier seek can leave presentedFrame set while the
      // last seek runs. The element then moves, so the return must still seek.
      const leaving = withSegment({
        playback: {
          presentedFrame: { mediaTime: 4 / 3, inferredSourcePts: pts("120000") },
          seekTargetSeconds: 8,
        },
      });
      expect(planShortcutCommand("goToSegmentIn", leaving)).toEqual({
        kind: "seekToPts",
        pts: "120000",
      });
    });
  });

  describe("Play Segment", () => {
    const withSegments = (
      timeline: Partial<ShortcutSnapshot["timeline"]>,
      playback: Partial<ShortcutSnapshot["playback"]> = {},
    ): ShortcutSnapshot => createSnapshot({ timeline, playback });

    it("plays the selected segment, wherever the frame on screen is", () => {
      const snapshot = withSegments({
        segments: [segment("a", "300000", "360000"), segment("b", "60000", "120000")],
        currentSegmentId: "a",
      });
      expect(planShortcutCommand("playSegment", snapshot)).toEqual({
        kind: "playSegment",
        inPts: "300000",
        outPts: "360000",
      });
      // The selection needs no frame on screen, so a pending seek does not stop it.
      expect(
        planShortcutCommand(
          "playSegment",
          withSegments(
            { segments: [segment("a", "300000", "360000")], currentSegmentId: "a" },
            { presentedFrame: null, seekTargetSeconds: 2 },
          ),
        ),
      ).toEqual({ kind: "playSegment", inPts: "300000", outPts: "360000" });
    });

    it("plays the segment that holds the frame on screen when none is selected", () => {
      const segments = [segment("a", "0", "60000"), segment("b", "60000", "120000")];
      // The frame on screen is PTS 90000.
      expect(planShortcutCommand("playSegment", withSegments({ segments }))).toEqual({
        kind: "playSegment",
        inPts: "60000",
        outPts: "120000",
      });
      // Half open: the In belongs to the segment, and the Out does not (ADR 002).
      const atIn = withSegments(
        { segments },
        { presentedFrame: { mediaTime: 0.667, inferredSourcePts: pts("60000") } },
      );
      expect(planShortcutCommand("playSegment", atIn)).toMatchObject({
        inPts: "60000",
      });
      const atOut = withSegments({ segments: [segment("a", "0", "90000")] });
      expect(planShortcutCommand("playSegment", atOut)).toBeNull();
    });

    it("does nothing with no segment there, with overlapping segments there, or with no frame", () => {
      expect(planShortcutCommand("playSegment", withSegments({}))).toBeNull();
      expect(
        planShortcutCommand(
          "playSegment",
          withSegments({ segments: [segment("a", "0", "30000")] }),
        ),
      ).toBeNull();
      // Two segments hold PTS 90000, and ADR 007 refuses a guess between them.
      expect(
        planShortcutCommand(
          "playSegment",
          withSegments({
            segments: [segment("a", "0", "120000"), segment("b", "60000", "180000")],
          }),
        ),
      ).toBeNull();
      // A pending seek clears the frame on screen.
      expect(
        planShortcutCommand(
          "playSegment",
          withSegments(
            { segments: [segment("a", "0", "120000")] },
            { presentedFrame: null, seekTargetSeconds: 1 },
          ),
        ),
      ).toBeNull();
    });

    it("does not use a segment of another source, and does not replace a selection that cannot play", () => {
      // A current segment of another source does not resolve, so the frame on screen decides.
      const foreign = withSegments({
        segments: [
          segment("x", "0", "900000", "source-2"),
          segment("b", "60000", "120000"),
        ],
        currentSegmentId: "x",
      });
      expect(planShortcutCommand("playSegment", foreign)).toMatchObject({
        inPts: "60000",
        outPts: "120000",
      });
      // A selected segment that ends at or before videoStartPts holds no frame.
      const empty = withSegments({
        segments: [segment("a", "-3000", "0"), segment("b", "60000", "120000")],
        currentSegmentId: "a",
      });
      expect(planShortcutCommand("playSegment", empty)).toBeNull();
      // A selected segment after the last frame of the extent (frame 299 of 900000 ticks) has
      // its last frame before the frame of its In, so it does not play either.
      const pastExtent = withSegments({
        segments: [segment("a", "930000", "960000")],
        currentSegmentId: "a",
      });
      expect(planShortcutCommand("playSegment", pastExtent)).toBeNull();
    });

    it("needs a ready calibration", () => {
      const segments = [segment("a", "60000", "120000")];
      for (const calibrationStatus of ["calibrating", "unavailable"] as const) {
        for (const currentSegmentId of [null, "a"]) {
          expect(
            planShortcutCommand(
              "playSegment",
              withSegments(
                { segments, currentSegmentId },
                { calibrationStatus, presentedFrame: null },
              ),
            ),
          ).toBeNull();
        }
      }
    });

    it("pauses on a second press while the segment plays, and plays it again after the stop", () => {
      const segments = [segment("a", "60000", "120000")];
      const playing = withSegments(
        { segments },
        {
          isPlaying: true,
          playbackStop: {
            inPts: pts("60000"),
            outPts: pts("120000"),
            phase: "playing",
          },
        },
      );
      expect(planShortcutCommand("playSegment", playing)).toEqual({ kind: "pause" });

      const stopped = withSegments(
        { segments },
        {
          playbackStop: {
            inPts: pts("60000"),
            outPts: pts("120000"),
            phase: "stopped",
            restPts: pts("117000"),
            windowEndSeconds: 1.4,
          },
        },
      );
      expect(planShortcutCommand("playSegment", stopped)).toEqual({
        kind: "playSegment",
        inPts: "60000",
        outPts: "120000",
      });
    });

    // ADR 074: the stop point of a part of a program play is not the stop of a Play Segment.
    it("plays the segment from its In while a program play runs, and does not pause", () => {
      const segments = [segment("a", "60000", "120000")];
      const running = withSegments(
        { segments },
        {
          isPlaying: true,
          playbackStop: {
            inPts: pts("60000"),
            outPts: pts("120000"),
            phase: "playing",
          },
          programRun: { action: "program", part: 1, count: 2 },
        },
      );
      expect(planShortcutCommand("playSegment", running)).toEqual({
        kind: "playSegment",
        inPts: "60000",
        outPts: "120000",
      });
      // A run that ended (null) leaves the rule of ADR 026.
      expect(
        planShortcutCommand("playSegment", {
          ...running,
          playback: { ...running.playback, programRun: null },
        }),
      ).toEqual({ kind: "pause" });
    });
  });

  describe("Play Program and Play Joins (ADR 074)", () => {
    // Segment b lasts 5 s, more than a head and a tail of 2 s, so they are two parts of Play
    // Joins.
    const segments = [
      segment("a", "45000", "225000"),
      segment("b", "270000", "720000"),
      segment("c", "765000", "855000"),
    ];

    /** A source with three segments, nothing selected, and the frame at 1 s on screen. */
    function programSnapshot(
      timeline: Partial<ShortcutSnapshot["timeline"]> = {},
      playback: Partial<ShortcutSnapshot["playback"]> = {},
    ): ShortcutSnapshot {
      return {
        ...createSnapshot({
          timeline: {
            clips: [{ id: "c1", sourceId: SOURCE_ID }],
            sequenceSources: { [SOURCE_ID]: SOURCE_FACTS },
            segments,
            ...timeline,
          },
          playback,
        }),
        media: createMediaBySource(),
      };
    }

    function segmentsOfParts(command: ShortcutCommand | null): string[] {
      return command?.kind === "playProgram"
        ? command.parts.map((part) => part.segmentId)
        : [];
    }

    it("plans the list of the parts, and the command carries it", () => {
      const snapshot = programSnapshot();
      expect(planShortcutCommand("playProgram", snapshot)).toEqual({
        kind: "playProgram",
        action: "program",
        parts: buildProgramParts(
          "program",
          snapshot.timeline,
          createMediaBySource(),
          null,
        ),
      });
      expect(planShortcutCommand("playJoins", snapshot)).toEqual({
        kind: "playProgram",
        action: "joins",
        parts: buildProgramParts(
          "joins",
          snapshot.timeline,
          createMediaBySource(),
          null,
        ),
      });
      // Play Program has one part for each segment, and Play Joins a tail, a head and a tail,
      // and a head.
      expect(segmentsOfParts(planShortcutCommand("playProgram", snapshot))).toEqual([
        "a",
        "b",
        "c",
      ]);
      expect(segmentsOfParts(planShortcutCommand("playJoins", snapshot))).toEqual([
        "a",
        "b",
        "b",
        "c",
      ]);
    });

    it("starts at the selected segment, as Play Segment names it", () => {
      const snapshot = programSnapshot({ currentSegmentId: "b" });
      expect(segmentsOfParts(planShortcutCommand("playProgram", snapshot))).toEqual([
        "b",
        "c",
      ]);
      expect(segmentsOfParts(planShortcutCommand("playJoins", snapshot))).toEqual([
        "b",
        "c",
      ]);
    });

    it("starts at the segment under the frame on screen when nothing is selected", () => {
      const snapshot = programSnapshot(
        {},
        { presentedFrame: { mediaTime: 8.5, inferredSourcePts: pts("765000") } },
      );
      expect(segmentsOfParts(planShortcutCommand("playProgram", snapshot))).toEqual([
        "c",
      ]);
      // The last segment of the program is as no current segment for Play Joins.
      expect(segmentsOfParts(planShortcutCommand("playJoins", snapshot))).toEqual([
        "a",
        "b",
        "b",
        "c",
      ]);
    });

    it("needs a list with one part or more: Play Joins needs two segments", () => {
      const one = programSnapshot({ segments: [segment("a", "90000", "270000")] });
      expect(segmentsOfParts(planShortcutCommand("playProgram", one))).toEqual(["a"]);
      expect(planShortcutCommand("playJoins", one)).toBeNull();
      const none = programSnapshot({ segments: [] });
      expect(planShortcutCommand("playProgram", none)).toBeNull();
      expect(planShortcutCommand("playJoins", none)).toBeNull();
    });

    it("needs an attached element, the media, no trim and no pointer that seeks", () => {
      const cases: readonly [string, ShortcutSnapshot][] = [
        ["no element", programSnapshot({}, { isAttached: false })],
        ["no metadata", programSnapshot({}, { isReady: false })],
        // The first part is on the one clip, whose element is stalled.
        ["a decode stall", programSnapshot({}, { decodeStall: { atSeconds: 1 } })],
        ["no media", { ...programSnapshot(), media: undefined }],
        ["no open media", { ...programSnapshot(), probe: null }],
        ["a drag that trims", { ...programSnapshot(), isTrimDragging: true }],
        // A scrub of the timeline or a held frame step button would end the run later.
        ["a pointer that seeks", { ...programSnapshot(), isPointerSeekHeld: true }],
      ];
      for (const [name, snapshot] of cases) {
        expect(planShortcutCommand("playProgram", snapshot), name).toBeNull();
        expect(planShortcutCommand("playJoins", snapshot), name).toBeNull();
      }
      // The calibration of the clip on screen is not a condition: the first part can be on
      // another clip, and the run waits for the calibration of its clip.
      expect(
        planShortcutCommand(
          "playProgram",
          programSnapshot({}, { calibrationStatus: "calibrating" }),
        ),
      ).not.toBeNull();
    });

    it("keeps the other actions during a pointer that seeks", () => {
      const held: ShortcutSnapshot = { ...programSnapshot(), isPointerSeekHeld: true };
      expect([...POINTER_SEEK_LOCKED_ACTIONS].sort()).toEqual([
        "playJoins",
        "playProgram",
      ]);
      for (const action of SHORTCUT_ACTIONS) {
        if (POINTER_SEEK_LOCKED_ACTIONS.has(action)) {
          continue;
        }
        expect(planShortcutCommand(action, held), action).toEqual(
          planShortcutCommand(action, programSnapshot()),
        );
      }
    });

    it("tells whether either action is available, from the facts of the button", () => {
      const facts: ProgramPlayFacts = {
        hasActiveSource: true,
        stall: null,
        isTrimDragging: false,
        isPointerSeekHeld: false,
        timeline: programSnapshot().timeline,
        media: createMediaBySource(),
        currentSegmentId: null,
      };
      expect(planProgramParts("joins", facts)).toHaveLength(4);
      expect(isProgramPlayAvailable(facts)).toBe(true);
      expect(isProgramPlayAvailable({ ...facts, hasActiveSource: false })).toBe(false);
      expect(isProgramPlayAvailable({ ...facts, isTrimDragging: true })).toBe(false);
      expect(isProgramPlayAvailable({ ...facts, isPointerSeekHeld: true })).toBe(false);
      expect(isProgramPlayAvailable({ ...facts, stall: { sourceId: SOURCE_ID } })).toBe(
        false,
      );
      expect(isProgramPlayAvailable({ ...facts, stall: { sourceId: null } })).toBe(
        false,
      );
      expect(
        isProgramPlayAvailable({ ...facts, stall: { sourceId: "/other.mp4" } }),
      ).toBe(true);
      expect(isProgramPlayAvailable({ ...facts, media: undefined })).toBe(false);
      expect(
        isProgramPlayAvailable({
          ...facts,
          timeline: programSnapshot({ segments: [] }).timeline,
        }),
      ).toBe(false);
    });
  });

  // ADR 074: the clip of the first part can be another clip than the clip on screen.
  describe("Play Program and Play Joins on a sequence of two clips", () => {
    /** A source of 10 s at 25 fps on 1/25, so PTS k is frame k. */
    function sequenceSource(path: string): {
      media: ImportMediaResult;
      facts: SequenceSource;
    } {
      const probe = {
        videoTimeBase: { n: 1, d: 25 },
        videoStartPts: pts("0"),
        videoEndPts: pts("250"),
        videoDurationTicks: ticks("250"),
        approximateDurationSeconds: 10,
        avgFrameRate: { n: 25, d: 1 },
        rFrameRate: { n: 25, d: 1 },
      };
      return {
        media: { path, probe } as unknown as ImportMediaResult,
        facts: { id: path, ...probe },
      };
    }
    const A = sequenceSource("/a.mp4");
    const B = sequenceSource("/b.mp4");

    /**
     * Clip a1 on screen, then clip b1. Both segments of the program are on b1, so the first
     * part is on b1. Nothing is selected and no frame is on screen yet.
     */
    function twoClipSnapshot(
      attachedClipId: string | null,
      playback: Partial<ShortcutSnapshot["playback"]> = {},
    ): ShortcutSnapshot {
      const store = createTimelineStore();
      store.getState().loadSequence(
        [
          { id: "a1", sourceId: "/a.mp4" },
          { id: "b1", sourceId: "/b.mp4" },
        ],
        [A.facts, B.facts],
        [
          {
            id: "s1",
            inClipId: "b1",
            inPts: pts("25"),
            outClipId: "b1",
            outPts: pts("125"),
          },
          {
            id: "s2",
            inClipId: "b1",
            inPts: pts("150"),
            outClipId: "b1",
            outPts: pts("200"),
          },
        ],
      );
      return {
        ...createSnapshot({ playback: { presentedFrame: null, ...playback } }),
        timeline: { ...store.getState(), attachedClipId },
        media: { "/a.mp4": A.media, "/b.mp4": B.media },
      };
    }

    it("plays a first part on another clip than the healthy clip on screen", () => {
      const command = planShortcutCommand("playProgram", twoClipSnapshot("a1"));
      expect(command).toEqual({
        kind: "playProgram",
        action: "program",
        parts: [
          {
            segmentId: "s1",
            clipId: "b1",
            sourceId: "/b.mp4",
            startPts: "25",
            endPts: "125",
          },
          {
            segmentId: "s2",
            clipId: "b1",
            sourceId: "/b.mp4",
            startPts: "150",
            endPts: "200",
          },
        ],
      });
    });

    it("is available with a stall on the clip on screen when the first part is on another", () => {
      const stalled = twoClipSnapshot("a1", { decodeStall: { atSeconds: 1 } });
      const command = planShortcutCommand("playJoins", stalled);
      expect(command?.kind).toBe("playProgram");
      expect(command?.kind === "playProgram" ? command.parts[0] : null).toEqual({
        segmentId: "s1",
        clipId: "b1",
        sourceId: "/b.mp4",
        startPts: "75",
        endPts: "125",
      });
      expect(planShortcutCommand("playProgram", stalled)).toEqual(
        planShortcutCommand("playProgram", twoClipSnapshot("a1")),
      );
    });

    it("is not available when the first part is on the stalled clip, or no clip is named", () => {
      for (const attached of ["b1", null]) {
        const stalled = twoClipSnapshot(attached, { decodeStall: { atSeconds: 1 } });
        expect(
          planShortcutCommand("playProgram", stalled),
          String(attached),
        ).toBeNull();
        expect(planShortcutCommand("playJoins", stalled), String(attached)).toBeNull();
      }
    });
  });

  describe("Rename Segment (ADR 065)", () => {
    it("opens the dialog for the current segment, with no frame or calibration needed", () => {
      const current = createSnapshot({
        timeline: {
          segments: [segment("a", "0", "3000"), segment("b", "6000", "9000")],
          currentSegmentId: "b",
        },
        playback: { calibrationStatus: "unavailable", presentedFrame: null },
      });
      expect(planShortcutCommand("renameSegment", current)).toEqual({
        kind: "renameSegment",
        segmentId: "b",
      });
    });

    it("does nothing with no current segment, or with several selected segments", () => {
      expect(planShortcutCommand("renameSegment", createSnapshot())).toBeNull();
      const pending = createSnapshot({ timeline: { pendingInPts: pts("0") } });
      expect(planShortcutCommand("renameSegment", pending)).toBeNull();
      const several = createSnapshot({
        timeline: {
          segments: [segment("a", "0", "3000"), segment("b", "6000", "9000")],
          currentSegmentId: null,
          selectedSegmentIds: ["a", "b"],
        },
      });
      expect(planShortcutCommand("renameSegment", several)).toBeNull();
      // A current segment of another source is not on the timeline.
      const foreign = createSnapshot({
        timeline: {
          segments: [segment("a", "0", "3000", "other-source")],
          currentSegmentId: "a",
        },
      });
      expect(planShortcutCommand("renameSegment", foreign)).toBeNull();
    });

    it("stays available while the preview loads the next clip of a sequence", () => {
      // Playback crossed a junction: the next clip is attached and has no metadata yet, so no
      // frame is on screen and no calibration holds. The segment stays current.
      const loading = createSnapshot({
        timeline: { segments: [segment("a", "0", "3000")], currentSegmentId: "a" },
        playback: {
          isReady: false,
          calibrationStatus: "calibrating",
          presentedFrame: null,
          seekTargetSeconds: 2,
        },
        probe: null,
      });
      expect(planShortcutCommand("renameSegment", loading)).toEqual({
        kind: "renameSegment",
        segmentId: "a",
      });
      for (const [, inactive] of INACTIVE_SNAPSHOTS) {
        expect(
          planShortcutCommand("renameSegment", {
            ...inactive,
            timeline: loading.timeline,
          }),
        ).toEqual({ kind: "renameSegment", segmentId: "a" });
      }
    });

    it("does nothing while a trim drags or an edge press is armed", () => {
      const current = createSnapshot({
        timeline: { segments: [segment("a", "0", "3000")], currentSegmentId: "a" },
      });
      expect(
        planShortcutCommand("renameSegment", { ...current, isTrimDragging: true }),
      ).toBeNull();
      // The press on an edge has not crossed the drag threshold yet: a move can still start
      // a trim behind the dialog.
      expect(
        planShortcutCommand("renameSegment", { ...current, isTrimArmed: true }),
      ).toBeNull();
      // Export Order and Export Selected Segments open a modal dialog too (ADR 066, ADR 067),
      // and Export Frame the save dialog of the system (ADR 069). Save and Save As act as
      // Rename (ADR 072).
      expect([...EDGE_PRESS_LOCKED_ACTIONS]).toStrictEqual([
        "renameSegment",
        "saveProject",
        "saveProjectAs",
        "exportOrder",
        "exportSelectedSegments",
        "exportFrame",
      ]);
      // An armed press locks no other action: a click on an edge still seeks at its release.
      expect(
        planShortcutCommand("deleteSegment", { ...current, isTrimArmed: true }),
      ).toEqual({ kind: "deleteSegment" });
    });
  });

  describe("Export Order (ADR 066)", () => {
    const two = [segment("a", "0", "3000"), segment("b", "6000", "9000")];

    it("opens the dialog while the export has two or more segments", () => {
      expect(
        planShortcutCommand(
          "exportOrder",
          createSnapshot({ timeline: { segments: two } }),
        ),
      ).toEqual({ kind: "exportOrder" });
      expect(planShortcutCommand("exportOrder", createSnapshot())).toBeNull();
      expect(
        planShortcutCommand(
          "exportOrder",
          createSnapshot({ timeline: { segments: [segment("a", "0", "3000")] } }),
        ),
      ).toBeNull();
      // A segment of another source is not a segment of the export.
      expect(
        planShortcutCommand(
          "exportOrder",
          createSnapshot({
            timeline: {
              segments: [segment("a", "0", "3000"), segment("x", "0", "3000", "other")],
            },
          }),
        ),
      ).toBeNull();
    });

    it("does nothing from the button or the key while a native segment menu is being built", () => {
      const ready = createSnapshot({ timeline: { segments: two } });
      const menus = createNativeContextMenuState({ input: null });
      const noModalLayer = () => false;
      expect(
        planControlCommand(
          "exportOrder",
          isPageOverlayOpen(menus, noModalLayer),
          ready,
        ),
      ).toEqual({ kind: "exportOrder" });

      // The segment menu marks itself open before it waits for the build of the native menu,
      // so no popup shows yet. A click on the button in that interval opens nothing.
      const mark = menus.open();
      const isOverlayOpen = isPageOverlayOpen(menus, noModalLayer);
      expect(isOverlayOpen).toBe(true);
      expect(planControlCommand("exportOrder", isOverlayOpen, ready)).toBeNull();
      // The key reads the same test, so it opens nothing either (ADR 021).
      const pressKey = (overlay: boolean) =>
        resolveShortcut(
          {
            key: "E",
            code: "KeyE",
            repeat: false,
            isComposing: false,
            ctrlKey: false,
            metaKey: true,
            altKey: false,
            shiftKey: true,
            defaultPrevented: false,
            target: null,
            isOverlayOpen: overlay,
            isTooltipOpen: false,
          },
          {
            platform: "macos",
            isActionAvailable: (action) => planShortcutCommand(action, ready) !== null,
          },
        );
      expect(pressKey(isOverlayOpen)).toEqual({ claimed: false, action: null });
      expect(pressKey(false)).toEqual({ claimed: true, action: "exportOrder" });

      // A dialog, a menu or a list box of the page blocks the button too.
      mark.close();
      expect(
        planControlCommand(
          "exportOrder",
          isPageOverlayOpen(menus, () => true),
          ready,
        ),
      ).toBeNull();
      expect(
        planControlCommand(
          "exportOrder",
          isPageOverlayOpen(menus, noModalLayer),
          ready,
        ),
      ).toEqual({ kind: "exportOrder" });
    });

    it("counts the live anchored segments of a sequence of several clips", () => {
      const facts = {
        videoTimeBase: { n: 1, d: 1000 },
        videoStartPts: pts("0"),
        videoEndPts: pts("10000"),
        videoDurationTicks: null,
        approximateDurationSeconds: null,
      };
      const anchored = (id: string, clipId: string) => ({
        id,
        inClipId: clipId,
        inPts: pts("0"),
        outClipId: clipId,
        outPts: pts("1000"),
      });
      const sequence = createSnapshot({
        timeline: {
          clips: [
            { id: "a1", sourceId: "A" },
            { id: "b1", sourceId: "B" },
          ],
          sequenceSources: { A: { ...facts, id: "A" }, B: { ...facts, id: "B" } },
          // The derived array is empty, as when the sequence has no virtual axis.
          segments: [],
          sequenceSegments: [anchored("x", "a1"), anchored("y", "b1")],
        },
      });
      expect(planShortcutCommand("exportOrder", sequence)).toEqual({
        kind: "exportOrder",
      });
      const oneLive = createSnapshot({
        timeline: {
          ...sequence.timeline,
          sequenceSegments: [anchored("x", "a1"), anchored("gone", "c1")],
        },
      });
      expect(planShortcutCommand("exportOrder", oneLive)).toBeNull();
    });

    it("needs no frame, no calibration, no ready preview and no current segment", () => {
      const loading = createSnapshot({
        timeline: { segments: two, currentSegmentId: null, selectedSegmentIds: [] },
        playback: {
          isReady: false,
          calibrationStatus: "calibrating",
          presentedFrame: null,
          seekTargetSeconds: 2,
        },
        probe: null,
      });
      expect(planShortcutCommand("exportOrder", loading)).toEqual({
        kind: "exportOrder",
      });
      for (const [, inactive] of INACTIVE_SNAPSHOTS) {
        expect(
          planShortcutCommand("exportOrder", {
            ...inactive,
            timeline: loading.timeline,
          }),
        ).toEqual({ kind: "exportOrder" });
      }
    });

    it("does nothing while a trim drags or an edge press is armed", () => {
      const snapshot = createSnapshot({ timeline: { segments: two } });
      expect(
        planShortcutCommand("exportOrder", { ...snapshot, isTrimDragging: true }),
      ).toBeNull();
      expect(
        planShortcutCommand("exportOrder", { ...snapshot, isTrimArmed: true }),
      ).toBeNull();
      expect(TRIM_LOCKED_ACTIONS.has("exportOrder")).toBe(true);
      expect(EDGE_PRESS_LOCKED_ACTIONS.has("exportOrder")).toBe(true);
    });
  });

  describe("Save and Save As (ADR 072)", () => {
    const withClip = createSnapshot({
      timeline: { clips: [{ id: "c1", sourceId: SOURCE_ID }] },
    });

    it("saves while the sequence has a clip, with the mode of the action", () => {
      expect(planShortcutCommand("saveProject", withClip)).toEqual({
        kind: "saveProject",
        mode: "save",
      });
      expect(planShortcutCommand("saveProjectAs", withClip)).toEqual({
        kind: "saveProject",
        mode: "saveAs",
      });
    });

    it("does nothing while the sequence has no clip", () => {
      const empty = createSnapshot({
        probe: null,
        playback: { isAttached: false, isReady: false, presentedFrame: null },
        timeline: { clips: [], sourceId: null },
      });
      expect(planShortcutCommand("saveProject", empty)).toBeNull();
      expect(planShortcutCommand("saveProjectAs", empty)).toBeNull();
    });

    it("reads no preview: it saves while the next clip loads", () => {
      const loading = createSnapshot({
        playback: { isAttached: false, isReady: false, presentedFrame: null },
        timeline: { clips: [{ id: "c1", sourceId: SOURCE_ID }] },
      });
      expect(planShortcutCommand("saveProject", loading)).toEqual({
        kind: "saveProject",
        mode: "save",
      });
    });

    it("does nothing while a trim drags or an edge press is armed, as Rename", () => {
      for (const action of ["saveProject", "saveProjectAs"] as const) {
        expect(
          planShortcutCommand(action, { ...withClip, isTrimDragging: true }),
        ).toBeNull();
        expect(
          planShortcutCommand(action, { ...withClip, isTrimArmed: true }),
        ).toBeNull();
        expect(TRIM_LOCKED_ACTIONS.has(action)).toBe(true);
        expect(EDGE_PRESS_LOCKED_ACTIONS.has(action)).toBe(true);
      }
    });

    it("runs from the File menu of the title bar under the trim locks of the key", () => {
      // The menu is an overlay itself, so the item has no test for an open overlay.
      expect(planControlCommand("saveProject", true, withClip)).toBeNull();
      expect(planMenuItemCommand("saveProject", withClip)).toEqual({
        kind: "saveProject",
        mode: "save",
      });
      expect(planMenuItemCommand("saveProjectAs", withClip)).toEqual({
        kind: "saveProject",
        mode: "saveAs",
      });
      for (const action of ["saveProject", "saveProjectAs"] as const) {
        expect(
          planMenuItemCommand(action, { ...withClip, isTrimDragging: true }),
        ).toBeNull();
        expect(
          planMenuItemCommand(action, { ...withClip, isTrimArmed: true }),
        ).toBeNull();
        expect(planMenuItemCommand(action, createSnapshot())).toBeNull();
      }
    });

    it("shows the items disabled under the trim locks and with no clip", () => {
      for (const action of ["saveProject", "saveProjectAs"] as const) {
        expect(isMenuItemAvailable(action, withClip)).toBe(true);
        expect(isMenuItemAvailable(action, { ...withClip, isTrimDragging: true })).toBe(
          false,
        );
        expect(isMenuItemAvailable(action, { ...withClip, isTrimArmed: true })).toBe(
          false,
        );
        expect(isMenuItemAvailable(action, createSnapshot())).toBe(false);
      }
    });
  });

  describe("Export Selected Segments (ADR 067)", () => {
    const three = [
      segment("a", "0", "3000"),
      segment("b", "3000", "6000"),
      segment("c", "6000", "9000"),
    ];

    it("names the selected segments of the active source, in array order", () => {
      const several = createSnapshot({
        timeline: {
          segments: three,
          currentSegmentId: null,
          selectedSegmentIds: ["c", "a"],
        },
      });
      expect(planShortcutCommand("exportSelectedSegments", several)).toEqual({
        kind: "exportSelectedSegments",
        segmentIds: ["a", "c"],
      });
      const one = createSnapshot({
        timeline: { segments: three, currentSegmentId: "b" },
      });
      expect(planShortcutCommand("exportSelectedSegments", one)).toEqual({
        kind: "exportSelectedSegments",
        segmentIds: ["b"],
      });
    });

    it("needs a selected segment", () => {
      const none = createSnapshot({
        timeline: { segments: three, currentSegmentId: null, selectedSegmentIds: [] },
      });
      expect(planShortcutCommand("exportSelectedSegments", none)).toBeNull();
      // An id that names no segment of the active source is no selected segment.
      const stale = createSnapshot({
        timeline: {
          segments: three,
          currentSegmentId: null,
          selectedSegmentIds: ["x"],
        },
      });
      expect(planShortcutCommand("exportSelectedSegments", stale)).toBeNull();
    });

    it("needs what Export needs: open media, and no attached element or frame", () => {
      const selected = { segments: three, currentSegmentId: "a" };
      expect(
        planShortcutCommand(
          "exportSelectedSegments",
          createSnapshot({ timeline: selected, probe: null }),
        ),
      ).toBeNull();
      expect(planShortcutCommand("export", createSnapshot({ probe: null }))).toBeNull();
      const loading = createSnapshot({
        timeline: selected,
        playback: {
          isAttached: false,
          isReady: false,
          calibrationStatus: "calibrating",
          presentedFrame: null,
        },
      });
      expect(planShortcutCommand("exportSelectedSegments", loading)).toEqual({
        kind: "exportSelectedSegments",
        segmentIds: ["a"],
      });
    });

    it("does nothing while an import runs", () => {
      const snapshot = createSnapshot({
        timeline: { segments: three, currentSegmentId: "a" },
      });
      expect(
        planShortcutCommand("exportSelectedSegments", {
          ...snapshot,
          isImporting: true,
        }),
      ).toBeNull();
      expect(
        planShortcutCommand("exportSelectedSegments", {
          ...snapshot,
          isImporting: false,
        }),
      ).not.toBeNull();
      // Export itself does not read the import.
      expect(planShortcutCommand("export", { ...snapshot, isImporting: true })).toEqual(
        {
          kind: "export",
        },
      );
    });

    it("does nothing while a trim drags or an edge press is armed", () => {
      const snapshot = createSnapshot({
        timeline: { segments: three, currentSegmentId: "a" },
      });
      expect(
        planShortcutCommand("exportSelectedSegments", {
          ...snapshot,
          isTrimDragging: true,
        }),
      ).toBeNull();
      expect(
        planShortcutCommand("exportSelectedSegments", {
          ...snapshot,
          isTrimArmed: true,
        }),
      ).toBeNull();
      expect(TRIM_LOCKED_ACTIONS.has("exportSelectedSegments")).toBe(true);
      expect(EDGE_PRESS_LOCKED_ACTIONS.has("exportSelectedSegments")).toBe(true);
    });
  });

  describe("Export Frame (ADR 069)", () => {
    it("records the facts of its plan, with the PTS of the element and not of the sequence", () => {
      const snapshot: ShortcutSnapshot = {
        ...createSnapshot(),
        frameExport: acceptingFrameExport(),
      };
      expect(planShortcutCommand("exportFrame", snapshot)).toEqual({
        kind: "exportFrame",
        facts: {
          sourcePath: "/media/clip.mp4",
          sourceFileName: "clip.mp4",
          sourceRevision: { size: 1000, mtime: 7 },
          pts: "270000",
          displayedTime: "00:00:01.000",
          sessionSourcePaths: ["/media/clip.mp4", "/media/other.mov"],
        },
      });
    });

    it("does nothing without the state of its plan, or while the plan refuses", () => {
      expect(planShortcutCommand("exportFrame", createSnapshot())).toBeNull();
      expect(
        planShortcutCommand("exportFrame", {
          ...createSnapshot(),
          frameExport: acceptingFrameExport({ isBusy: true }),
        }),
      ).toBeNull();
    });

    it("does nothing while a trim drags or an edge press is armed", () => {
      const snapshot: ShortcutSnapshot = {
        ...createSnapshot(),
        frameExport: acceptingFrameExport(),
      };
      expect(
        planShortcutCommand("exportFrame", { ...snapshot, isTrimDragging: true }),
      ).toBeNull();
      // The press on an edge has not crossed the drag threshold yet: a move can still start
      // a trim behind the save dialog.
      expect(
        planShortcutCommand("exportFrame", { ...snapshot, isTrimArmed: true }),
      ).toBeNull();
      // The button plans through the same lock.
      expect(
        planControlCommand("exportFrame", false, { ...snapshot, isTrimArmed: true }),
      ).toBeNull();
      expect(TRIM_LOCKED_ACTIONS.has("exportFrame")).toBe(true);
      expect(EDGE_PRESS_LOCKED_ACTIONS.has("exportFrame")).toBe(true);
    });

    it("plans nothing for the button while an overlay of the page is open", () => {
      const snapshot: ShortcutSnapshot = {
        ...createSnapshot(),
        frameExport: acceptingFrameExport(),
      };
      expect(planControlCommand("exportFrame", true, snapshot)).toBeNull();
      expect(planControlCommand("exportFrame", false, snapshot)).toEqual(
        planShortcutCommand("exportFrame", snapshot),
      );
    });
  });

  describe("Delete, Escape, undo and redo", () => {
    it("deletes the current segment only", () => {
      expect(planShortcutCommand("deleteSegment", createSnapshot())).toBeNull();
      const current = createSnapshot({
        timeline: { segments: [segment("a", "0", "3000")], currentSegmentId: "a" },
      });
      expect(planShortcutCommand("deleteSegment", current)).toEqual({
        kind: "deleteSegment",
      });
      // A pending In mark is not a segment.
      const pending = createSnapshot({ timeline: { pendingInPts: pts("0") } });
      expect(planShortcutCommand("deleteSegment", pending)).toBeNull();
    });

    it("deletes every selected segment, also with nothing current (ADR 045)", () => {
      const several = createSnapshot({
        timeline: {
          segments: [segment("a", "0", "3000"), segment("b", "6000", "9000")],
          currentSegmentId: null,
          selectedSegmentIds: ["a", "b"],
        },
      });
      expect(planShortcutCommand("deleteSegment", several)).toEqual({
        kind: "deleteSegment",
      });
      // A selection that names no segment of the active source deletes nothing.
      const stale = createSnapshot({
        timeline: {
          segments: [segment("a", "0", "3000")],
          currentSegmentId: null,
          selectedSegmentIds: ["missing"],
        },
      });
      expect(planShortcutCommand("deleteSegment", stale)).toBeNull();
      for (const [, inactive] of INACTIVE_SNAPSHOTS) {
        expect(
          planShortcutCommand("deleteSegment", {
            ...inactive,
            timeline: several.timeline,
          }),
        ).toBeNull();
      }
    });

    it("selects all segments while the active source has a segment (ADR 045)", () => {
      expect(planShortcutCommand("selectAllSegments", createSnapshot())).toBeNull();
      const withSegments = createSnapshot({
        timeline: {
          segments: [segment("a", "0", "3000"), segment("b", "6000", "9000")],
        },
      });
      expect(planShortcutCommand("selectAllSegments", withSegments)).toEqual({
        kind: "selectAllSegments",
      });
      // A segment of another source does not count.
      const foreign = createSnapshot({
        timeline: { segments: [{ ...segment("a", "0", "3000"), sourceId: "other" }] },
      });
      expect(planShortcutCommand("selectAllSegments", foreign)).toBeNull();
      for (const [, inactive] of INACTIVE_SNAPSHOTS) {
        expect(
          planShortcutCommand("selectAllSegments", {
            ...inactive,
            timeline: withSegments.timeline,
          }),
        ).toBeNull();
      }
    });

    it("ends a selection of several segments with the finishSegment call", () => {
      const several = createSnapshot({
        timeline: {
          segments: [segment("a", "0", "3000"), segment("b", "6000", "9000")],
          currentSegmentId: null,
          selectedSegmentIds: ["a", "b"],
        },
      });
      expect(planShortcutCommand("finishSegment", several)).toEqual({
        kind: "finishSegment",
        outPts: null,
      });
    });

    it("finishes a current segment or a pending In mark, with the finishSegment call", () => {
      expect(planShortcutCommand("finishSegment", createSnapshot())).toBeNull();
      const current = createSnapshot({
        timeline: { segments: [segment("a", "0", "3000")], currentSegmentId: "a" },
      });
      expect(planShortcutCommand("finishSegment", current)).toEqual({
        kind: "finishSegment",
        outPts: null,
      });
      // A pending In before the frame on screen: the press completes a segment there.
      const pending = createSnapshot({ timeline: { pendingInPts: pts("0") } });
      expect(planShortcutCommand("finishSegment", pending)).toEqual({
        kind: "finishSegment",
        outPts: "90000",
      });
    });

    it("drops a pending In that no segment can end after, and waits for a pending seek", () => {
      // The frame on screen is 90000. On the In and after it, no segment can end there.
      for (const pendingInPts of ["90000", "120000"]) {
        expect(
          planShortcutCommand(
            "finishSegment",
            createSnapshot({ timeline: { pendingInPts: pts(pendingInPts) } }),
          ),
        ).toEqual({ kind: "finishSegment", outPts: null });
      }
      // A pending seek hides the frame, and so does a decode stall (ADR 039), which leaves no
      // seek target: the action is unavailable, and the mark stays.
      for (const seekTargetSeconds of [2, null]) {
        expect(
          planShortcutCommand(
            "finishSegment",
            createSnapshot({
              playback: { presentedFrame: null, seekTargetSeconds },
              timeline: { pendingInPts: pts("0") },
            }),
          ),
        ).toBeNull();
      }
      // With no calibration, no frame can ever be marked, so the press drops the mark.
      expect(
        planShortcutCommand(
          "finishSegment",
          createSnapshot({
            playback: { calibrationStatus: "unavailable", presentedFrame: null },
            timeline: { pendingInPts: pts("0") },
          }),
        ),
      ).toEqual({ kind: "finishSegment", outPts: null });
    });

    it("cancels a trim with Escape while the drag runs, and never finishes the segment", () => {
      const trimming = createSnapshot({
        timeline: { segments: [segment("a", "0", "3000")], currentSegmentId: "a" },
      });
      expect(
        planShortcutCommand("finishSegment", { ...trimming, isTrimDragging: true }),
      ).toEqual({ kind: "cancelTrim" });
      // The cancel does not need a segment in progress: the key always ends the drag.
      expect(
        planShortcutCommand("finishSegment", {
          ...createSnapshot(),
          isTrimDragging: true,
        }),
      ).toEqual({ kind: "cancelTrim" });
      // With no drag, the key finishes the segment as before.
      expect(
        planShortcutCommand("finishSegment", { ...trimming, isTrimDragging: false }),
      ).toEqual({ kind: "finishSegment", outPts: null });
      expect(planShortcutCommand("finishSegment", trimming)).toEqual({
        kind: "finishSegment",
        outPts: null,
      });
    });

    it("takes the edit keys and does nothing while a trim drags", () => {
      // The frame on screen (PTS 90000) lies inside the segment, so each action can act. A
      // second segment gives Export Order an order to change (ADR 066).
      // Export Frame reads the state of its own plan (ADR 069).
      // A clip on the sequence gives Save and Save As a project to write (ADR 072).
      const editable: ShortcutSnapshot = {
        ...createSnapshot({
          timeline: {
            clips: [{ id: "c1", sourceId: SOURCE_ID }],
            segments: [segment("a", "0", "180000"), segment("b", "270000", "360000")],
            currentSegmentId: "a",
            nextUndo: "timeline",
            nextRedo: "timeline",
          },
        }),
        frameExport: acceptingFrameExport(),
      };
      // Play Program and Play Joins read the media and the timing facts of the source.
      const playable: ShortcutSnapshot = {
        ...editable,
        timeline: {
          ...editable.timeline,
          sequenceSources: { [SOURCE_ID]: SOURCE_FACTS },
        },
        media: createMediaBySource(),
      };
      for (const action of TRIM_LOCKED_ACTIONS) {
        expect(planShortcutCommand(action, playable)).not.toBeNull();
        expect(
          planShortcutCommand(action, { ...playable, isTrimDragging: true }),
        ).toBeNull();
      }
      expect([...TRIM_LOCKED_ACTIONS].sort()).toEqual(
        [
          "deleteSegment",
          "exportFrame",
          "exportOrder",
          "exportSelectedSegments",
          "markIn",
          "markOut",
          "redo",
          "renameSegment",
          "saveProject",
          "saveProjectAs",
          "selectAllSegments",
          "undo",
          "playProgram",
          "playJoins",
        ].sort(),
      );
      // Playback and the steps stay available.
      expect(
        planShortcutCommand("togglePlayback", { ...editable, isTrimDragging: true }),
      ).toEqual({ kind: "togglePlayback" });
    });

    it("gives the trim cancel to no other action", () => {
      const snapshot: ShortcutSnapshot = { ...createSnapshot(), isTrimDragging: true };
      for (const action of SHORTCUT_ACTIONS) {
        if (action === "finishSegment") {
          continue;
        }
        expect(planShortcutCommand(action, snapshot)).not.toEqual({
          kind: "cancelTrim",
        });
      }
    });

    it("undoes and redoes only with a history entry", () => {
      expect(planShortcutCommand("undo", createSnapshot())).toBeNull();
      expect(planShortcutCommand("redo", createSnapshot())).toBeNull();

      const history = createSnapshot({
        timeline: { nextUndo: "timeline", nextRedo: "timeline" },
      });
      expect(planShortcutCommand("undo", history)).toEqual({ kind: "undo" });
      expect(planShortcutCommand("redo", history)).toEqual({ kind: "redo" });
    });

    it("undoes and redoes on a sequence with no clip and no video in the preview (ADR 072)", () => {
      // After Clear Timeline: no media, no attached element, and an entry in the history.
      const cleared = createSnapshot({
        probe: null,
        playback: { isAttached: false, isReady: false, presentedFrame: null },
        timeline: {
          clips: [],
          sourceId: null,
          nextUndo: "timeline",
          nextRedo: "timeline",
        },
      });
      expect(planShortcutCommand("undo", cleared)).toEqual({ kind: "undo" });
      expect(planShortcutCommand("redo", cleared)).toEqual({ kind: "redo" });
      // With no entry, nothing to do.
      const empty = createSnapshot({
        probe: null,
        playback: { isAttached: false, isReady: false, presentedFrame: null },
        timeline: { clips: [], sourceId: null },
      });
      expect(planShortcutCommand("undo", empty)).toBeNull();
      expect(planShortcutCommand("redo", empty)).toBeNull();
      // A sequence with a clip whose video is not ready keeps the old rule.
      const loading = createSnapshot({
        playback: { isReady: false },
        timeline: {
          clips: [{ id: "c1", sourceId: "s1" }],
          nextUndo: "timeline",
          nextRedo: "timeline",
        },
      });
      expect(planShortcutCommand("undo", loading)).toBeNull();
      expect(planShortcutCommand("redo", loading)).toBeNull();
      // The trim locks stay.
      expect(
        planShortcutCommand("undo", { ...cleared, isTrimDragging: true }),
      ).toBeNull();
    });

    it("undoes and redoes an edit of a subtitle while the preview is not ready (ADR 095)", () => {
      const loading = createSnapshot({
        playback: { isReady: false },
        timeline: {
          clips: [{ id: "c1", sourceId: "s1" }],
          nextUndo: "outside",
          nextRedo: "outside",
        },
      });
      expect(planShortcutCommand("undo", loading)).toEqual({ kind: "undo" });
      expect(planShortcutCommand("redo", loading)).toEqual({ kind: "redo" });
      // The step that comes next decides, and not each step of the history.
      const mixed = createSnapshot({
        playback: { isReady: false },
        timeline: {
          clips: [{ id: "c1", sourceId: "s1" }],
          nextUndo: "timeline",
          nextRedo: "outside",
        },
      });
      expect(planShortcutCommand("undo", mixed)).toBeNull();
      expect(planShortcutCommand("redo", mixed)).toEqual({ kind: "redo" });
      // The trim locks stay.
      expect(
        planShortcutCommand("undo", { ...loading, isTrimDragging: true }),
      ).toBeNull();
    });

    it("keeps the edit actions that need no frame available during a pending seek", () => {
      const snapshot = createSnapshot({
        playback: { presentedFrame: null },
        timeline: {
          segments: [segment("a", "0", "3000")],
          currentSegmentId: "a",
          nextUndo: "timeline",
        },
      });
      expect(planShortcutCommand("deleteSegment", snapshot)).not.toBeNull();
      expect(planShortcutCommand("finishSegment", snapshot)).not.toBeNull();
      expect(planShortcutCommand("undo", snapshot)).not.toBeNull();
    });
  });

  describe("the app commands", () => {
    it("opens media and Settings in every state", () => {
      for (const snapshot of [
        createSnapshot(),
        ...INACTIVE_SNAPSHOTS.map(([, s]) => s),
      ]) {
        expect(planShortcutCommand("openMedia", snapshot)).toEqual({
          kind: "openMedia",
        });
        expect(planShortcutCommand("openSettings", snapshot)).toEqual({
          kind: "openSettings",
        });
      }
    });

    it("opens the Autosaves dialog in every state, as the Open action (ADR 089)", () => {
      // The dialog itself does nothing while the quit guard takes no request. The plan has no
      // condition and no trim lock, as Open has none.
      for (const snapshot of [
        createSnapshot(),
        ...INACTIVE_SNAPSHOTS.map(([, s]) => s),
        { ...createSnapshot(), isTrimDragging: true },
        { ...createSnapshot(), isTrimArmed: true },
      ]) {
        expect(planShortcutCommand("openAutosaves", snapshot)).toEqual({
          kind: "openAutosaves",
        });
        expect(planMenuItemCommand("openAutosaves", snapshot)).toEqual({
          kind: "openAutosaves",
        });
      }
      expect(planControlCommand("openAutosaves", true, createSnapshot())).toBeNull();
      expect(TRIM_LOCKED_ACTIONS.has("openAutosaves")).toBe(false);
      expect(EDGE_PRESS_LOCKED_ACTIONS.has("openAutosaves")).toBe(false);
    });

    it("exports whenever media is open, as the Export button does", () => {
      expect(planShortcutCommand("export", createSnapshot())).toEqual({
        kind: "export",
      });
      // Open media whose element is not ready still exports: the button reads the media only.
      expect(
        planShortcutCommand("export", createSnapshot({ playback: { isReady: false } })),
      ).toEqual({ kind: "export" });
      expect(planShortcutCommand("export", createSnapshot({ probe: null }))).toBeNull();
    });

    it("plans Save Subtitles with no condition, because the open of the dialog tests the results (ADR 091)", () => {
      // The dialog does not open unless a video on the timeline has a subtitle
      // (`saveSubtitlesDialog.open`). It has no trim lock, as Export has none.
      for (const snapshot of [
        createSnapshot(),
        createSnapshot({ probe: null }),
        createSnapshot({ playback: { isAttached: false } }),
        { ...createSnapshot(), isTrimDragging: true },
        { ...createSnapshot(), isTrimArmed: true },
      ]) {
        expect(planShortcutCommand("saveSubtitles", snapshot)).toEqual({
          kind: "saveSubtitles",
        });
        expect(planMenuItemCommand("saveSubtitles", snapshot)).toEqual({
          kind: "saveSubtitles",
        });
      }
      expect(TRIM_LOCKED_ACTIONS.has("saveSubtitles")).toBe(false);
      expect(EDGE_PRESS_LOCKED_ACTIONS.has("saveSubtitles")).toBe(false);
    });
  });

  // ADR 026: a seek onto the frame on screen owns the key press and performs nothing. The
  // store would clear presentedFrame, and ADR 022 says that such a seek may bring no frame
  // callback, so the edit actions would stay disabled.
  describe("key sequences on the real stores", () => {
    it("a held → adds one jump for each repeat while the element still seeks", () => {
      const request = vi.spyOn(scrubAudioController, "request");
      try {
        const h = createStoreHarness();
        h.clickRulerAt("25");
        const seeks = h.element.currentTimeSets;

        // The key down of a held Shift+→, then two key repeats, while the first seek runs.
        expect(h.press("jumpForwardOneSecond", { repeat: false })).toEqual({
          kind: "seekToFrameIndex",
          frameIndex: 50,
          options: { keepPlaying: true },
        });
        expect(h.element.seeking).toBe(true);
        h.press("jumpForwardOneSecond", { repeat: true });
        h.press("jumpForwardOneSecond", { repeat: true });
        // Each repeat counts from the pending target, so the playhead shows 4 s at once. The
        // element got one seek, and the store keeps the latest target as the queued seek.
        expect(h.playheadSeconds()).toBeCloseTo(4, 9);
        expect(h.element.currentTimeSets).toBe(seeks + 1);
        expect(h.element.currentTime).toBeCloseTo(50.5 / 25, 9);

        // The first seek ends, and the queued seek goes to the middle of frame 100.
        h.presentSeekedFrame();
        expect(h.element.currentTime).toBeCloseTo(100.5 / 25, 9);
        h.presentSeekedFrame(100 / 25);
        expect(h.shownPts()).toBe("100");
        expect(h.playheadSeconds()).toBeCloseTo(4, 9);
        // A jump is a seek, not a frame step: it plays no cue (ADR 019).
        expect(request).not.toHaveBeenCalled();

        // ⌘← from 4 s goes back past the start, where Home goes.
        expect(h.press("jumpBackThirtySeconds")).toEqual({
          kind: "seekToPts",
          pts: "0",
          options: { keepPlaying: true },
        });
        h.presentSeekedFrame();
        expect(h.shownPts()).toBe("0");
        // And from the first frame it does nothing, as Home, Home does.
        const atStart = h.element.currentTimeSets;
        expect(h.press("jumpBackOneSecond")).toBeNull();
        expect(h.element.currentTimeSets).toBe(atStart);
      } finally {
        request.mockRestore();
      }
    });

    it("a jump while the video plays keeps it playing, and Shift+, pauses", () => {
      const h = createStoreHarness();
      h.clickRulerAt("25");
      const pause = vi.spyOn(h.element, "pause");
      h.playback.getState().play();
      expect(h.playback.getState().isPlaying).toBe(true);

      h.press("stepOrJumpForward");
      expect(h.element.currentTime).toBeCloseTo(150.5 / 25, 9);
      expect(h.playback.getState().isPlaying).toBe(true);
      expect(pause).not.toHaveBeenCalled();

      // A jump past the end goes where End goes, and plays on from there.
      h.presentSeekedFrame(150 / 25);
      h.press("jumpForwardThirtySeconds");
      expect(h.element.currentTime).toBeCloseTo(249.5 / 25, 9);
      expect(h.playback.getState().isPlaying).toBe(true);

      // A frame step means that the user stops to look at frames, so it pauses (ADR 022).
      h.presentSeekedFrame(249 / 25);
      h.press("stepBackTenFrames");
      expect(h.playback.getState().isPlaying).toBe(false);
    });

    it("a held ↓ walks the edit points from the pending target, and ↑ walks back", () => {
      const h = createStoreHarness();
      // The segment [25, 50), finished, and a pending In at 100.
      h.timeline.getState().markIn(pts("25"));
      h.timeline.getState().markOut(pts("50"));
      h.timeline.getState().finishSegment(null);
      h.timeline.getState().markIn(pts("100"));
      expect(h.timeline.getState().pendingInPts).toBe("100");
      const seeks = h.element.currentTimeSets;

      // The key down and three repeats of a held ↓, while the first seek runs.
      expect(h.press("goToNextEditPoint", { repeat: false })).toEqual({
        kind: "seekToPts",
        pts: "25",
      });
      expect(h.press("goToNextEditPoint", { repeat: true })).toEqual({
        kind: "seekToPts",
        pts: "50",
      });
      expect(h.press("goToNextEditPoint", { repeat: true })).toEqual({
        kind: "seekToPts",
        pts: "100",
      });
      // No point lies after the pending In: the key is owned, and nothing moves.
      expect(h.press("goToNextEditPoint", { repeat: true })).toBeNull();
      expect(h.playheadSeconds()).toBeCloseTo(4, 9);
      expect(h.element.currentTimeSets).toBe(seeks + 1);

      // The first seek ends, and the queued seek goes to the pending In.
      h.presentSeekedFrame();
      h.presentSeekedFrame(4);
      expect(h.shownPts()).toBe("100");

      // ↑ walks back, also from the target of its own pending seek.
      expect(h.press("goToPreviousEditPoint")).toEqual({
        kind: "seekToPts",
        pts: "50",
      });
      expect(h.press("goToPreviousEditPoint", { repeat: true })).toEqual({
        kind: "seekToPts",
        pts: "25",
      });
      expect(h.press("goToPreviousEditPoint", { repeat: true })).toBeNull();
    });

    // ADR 019: audio does not play backwards, so a held , sounds only its first step.
    it("a held , cues its first step only, and a held . cues every step", () => {
      const request = vi.spyOn(scrubAudioController, "request");
      const stop = vi.spyOn(scrubAudioController, "stop");
      try {
        const h = createStoreHarness();
        // The browser presents the frame that a step aims at, from its start (PTS = frame).
        const presentFrame = (frame: number): void => {
          h.presentSeekedFrame(frame / 25);
        };
        h.clickRulerAt("50");
        request.mockClear();
        stop.mockClear();

        // The key down of a held ←, then two key repeats.
        h.press("stepBackOneFrame", { repeat: false });
        expect(request).toHaveBeenCalledExactlyOnceWith(49.5 / 25, -1);
        expect(stop).not.toHaveBeenCalled();
        presentFrame(49);
        h.press("stepBackOneFrame", { repeat: true });
        presentFrame(48);
        h.press("stepBackTenFrames", { repeat: true });
        presentFrame(38);
        expect(request).toHaveBeenCalledOnce();
        expect(stop).toHaveBeenCalledTimes(2);
        // The silent steps still move the frames of each press, to the middle of the frame.
        expect(h.element.currentTime).toBeCloseTo(38.5 / 25, 9);
        expect(h.shownPts()).toBe("38");

        // A held → cues the key down and each repeat.
        request.mockClear();
        stop.mockClear();
        h.press("stepForwardOneFrame", { repeat: false });
        presentFrame(39);
        h.press("stepForwardOneFrame", { repeat: true });
        presentFrame(40);
        expect(request.mock.calls).toEqual([
          [39.5 / 25, 1],
          [40.5 / 25, 1],
        ]);
        expect(stop).not.toHaveBeenCalled();
        expect(h.shownPts()).toBe("40");
      } finally {
        request.mockRestore();
        stop.mockRestore();
      }
    });

    it("shows why: a seek onto the frame on screen clears the presented frame", () => {
      const h = createStoreHarness();
      expect(h.shownPts()).toBe("0");
      h.playback.getState().seekToPts(pts("0"));
      // No frame callback arrives for the frame already on screen.
      expect(h.playback.getState().presentedFrame).toBeNull();
      expect(planShortcutCommand("markIn", h.snapshot())).toBeNull();
    });

    it("Home, Home, I: the second Home does nothing and I marks the first frame", () => {
      const h = createStoreHarness();
      h.clickRulerAt("25");
      expect(h.shownPts()).toBe("25");

      expect(h.press("goToStart")).toEqual({ kind: "seekToPts", pts: "0" });
      h.presentSeekedFrame();
      expect(h.shownPts()).toBe("0");
      expect(h.playback.getState().seekTargetSeconds).toBeNull();

      const seeks = h.element.currentTimeSets;
      expect(h.press("goToStart")).toBeNull();
      expect(h.element.currentTimeSets).toBe(seeks);
      expect(h.shownPts()).toBe("0");

      expect(h.press("markIn")).toEqual({ kind: "markIn", pts: "0" });
      expect(h.timeline.getState().pendingInPts).toBe("0");
    });

    it("End, End, O: the second End does nothing and O marks an Out at the last frame", () => {
      const h = createStoreHarness();
      h.clickRulerAt("25");
      expect(h.press("markIn")).toEqual({ kind: "markIn", pts: "25" });

      // The extent is 250 frames at 25 fps. End goes to the middle of the last frame, 249, and
      // the playhead shows its start at once.
      expect(h.press("goToEnd")).toEqual({ kind: "seekToFrameIndex", frameIndex: 249 });
      expect(h.element.currentTime).toBeCloseTo(249.5 / 25, 9);
      expect(h.playheadSeconds()).toBeCloseTo(249 / 25, 9);
      h.presentSeekedFrame(249 / 25);
      expect(h.shownPts()).toBe("249");
      expect(h.playback.getState().seekTargetSeconds).toBeNull();
      expect(h.playheadSeconds()).toBeCloseTo(249 / 25, 9);

      const seeks = h.element.currentTimeSets;
      expect(h.press("goToEnd")).toBeNull();
      expect(h.element.currentTimeSets).toBe(seeks);
      expect(h.shownPts()).toBe("249");

      expect(h.press("markOut")).toEqual({ kind: "markOut", pts: "249" });
      expect(h.timeline.getState().segments).toEqual([
        { id: "segment-1", sourceId: SOURCE_ID, inPts: "25", outPts: "249" },
      ]);
    });

    it("End with an audio lead of 0.5 s lands on the last frame, and the playhead does not jump", () => {
      // The audio starts first, so the first video frame is at 0.5 s on the browser timeline.
      const h = createStoreHarness({ anchored: false, duration: 10.5 });
      h.anchor(0.5);
      expect(h.playback.getState().calibrationStatus).toBe("ready");

      expect(h.press("goToEnd")).toEqual({ kind: "seekToFrameIndex", frameIndex: 249 });
      // The middle of frame 249, counted from the calibrated first frame.
      expect(h.element.currentTime).toBeCloseTo(0.5 + 249.5 / 25, 9);
      expect(h.playheadSeconds()).toBeCloseTo(249 / 25, 9);
      h.presentSeekedFrame(0.5 + 249 / 25);
      expect(h.shownPts()).toBe("249");
      expect(h.playheadSeconds()).toBeCloseTo(249 / 25, 9);

      const seeks = h.element.currentTimeSets;
      expect(h.press("goToEnd")).toBeNull();
      expect(h.element.currentTimeSets).toBe(seeks);
      expect(h.press("markOut")).toBeNull();
      h.timeline.getState().markIn(pts("25"));
      expect(h.press("markOut")).toEqual({ kind: "markOut", pts: "249" });
    });

    it("End off the grid, on a variable rate with an audio lead: a second End does nothing", () => {
      // 10 s on 1/90000. The rates differ, so End goes to the last tick of the extent, and the
      // browser shows the frame that holds it, which starts before it.
      const h = createStoreHarness({
        anchored: false,
        duration: 10.5,
        media: {
          videoTimeBase: { n: 1, d: 90_000 },
          videoDurationTicks: ticks("900000"),
          avgFrameRate: { n: 2997, d: 100 },
          rFrameRate: { n: 30, d: 1 },
        },
      });
      h.anchor(0.5);

      expect(h.press("goToEnd")).toEqual({
        kind: "seekToPts",
        pts: "899999",
        options: EXTENT_END_SEEK_OPTIONS,
      });
      expect(h.element.currentTime).toBeCloseTo(aimed(0.5 + 899_999 / 90_000), 9);
      // The last frame starts at 9.967 s.
      h.presentSeekedFrame(0.5 + 897_030 / 90_000);
      expect(h.shownPts()).toBe("897030");
      // The playhead moved back by less than one frame, and not by the lead.
      expect(h.playheadSeconds()).toBeCloseTo(9.967, 9);

      const seeks = h.element.currentTimeSets;
      expect(h.press("goToEnd")).not.toBeNull();
      expect(h.element.currentTimeSets).toBe(seeks);
      expect(h.shownPts()).toBe("897030");
      expect(h.playback.getState().seekTargetSeconds).toBeNull();

      h.timeline.getState().markIn(pts("90000"));
      expect(h.press("markOut")).toEqual({ kind: "markOut", pts: "897030" });
    });

    it("End off the grid, on a coarse time base: the frame at the last tick stays", () => {
      // 1/24 at 23.976 fps: one tick is almost a whole frame, so the grid is not exact.
      const h = createStoreHarness({
        media: {
          videoTimeBase: { n: 1, d: 24 },
          videoDurationTicks: ticks("240"),
          avgFrameRate: { n: 24000, d: 1001 },
          rFrameRate: { n: 24000, d: 1001 },
        },
      });

      expect(h.press("goToEnd")).toEqual({
        kind: "seekToPts",
        pts: "239",
        options: EXTENT_END_SEEK_OPTIONS,
      });
      h.presentSeekedFrame(239 / 24);
      expect(h.shownPts()).toBe("239");
      expect(h.playheadSeconds()).toBeCloseTo(239 / 24, 9);

      const seeks = h.element.currentTimeSets;
      expect(h.press("goToEnd")).toBeNull();
      expect(h.element.currentTimeSets).toBe(seeks);
    });

    it("End off the grid on an element that ends before the last tick: two Ends make one seek", () => {
      // An MP4 with B-frames and no edit list: the calibrated mapping puts the last tick past
      // the end of the element, and the element stops the seek at its duration.
      const h = createStoreHarness({
        anchored: false,
        duration: 10.45,
        media: {
          videoTimeBase: { n: 1, d: 90_000 },
          videoDurationTicks: ticks("900000"),
          avgFrameRate: { n: 2997, d: 100 },
          rFrameRate: { n: 30, d: 1 },
        },
      });
      h.anchor(0.5);

      expect(h.press("goToEnd")).not.toBeNull();
      expect(h.element.currentTime).toBe(10.45);
      h.presentSeekedFrame(0.5 + 893_700 / 90_000);
      expect(h.shownPts()).toBe("893700");

      const seeks = h.element.currentTimeSets;
      h.press("goToEnd");
      expect(h.element.currentTimeSets).toBe(seeks);
      expect(h.shownPts()).toBe("893700");
    });

    it("End on the grid on an element that ends inside the last frame: two Ends make one seek", () => {
      const h = createStoreHarness({ anchored: false, duration: 10.47 });
      h.anchor(0.5);

      expect(h.press("goToEnd")).toEqual({ kind: "seekToFrameIndex", frameIndex: 249 });
      // The end of the element pulls the target back into the last frame.
      expect(h.element.currentTime).toBe(10.47);
      expect(h.playheadSeconds()).toBeCloseTo(249 / 25, 9);
      h.presentSeekedFrame(0.5 + 249 / 25);
      expect(h.shownPts()).toBe("249");

      const seeks = h.element.currentTimeSets;
      expect(h.press("goToEnd")).toBeNull();
      expect(h.element.currentTimeSets).toBe(seeks);
    });

    it("a paused →, held: steps one frame at each repeat, and the video stays paused", () => {
      const h = createStoreHarness();
      h.clickRulerAt("25");
      expect(h.playback.getState().isPlaying).toBe(false);
      // The browser presents the frame of the step, which starts at a whole frame (ADR 022).
      const presentFrame = (frame: number): void => {
        h.presentSeekedFrame(frame / 25);
      };

      expect(h.press("stepOrJumpForward", { repeat: false })).toEqual({
        kind: "seekNominal",
        frames: 1,
        held: false,
      });
      presentFrame(26);
      expect(h.shownPts()).toBe("26");
      expect(h.press("stepOrJumpForward", { repeat: true })).toEqual({
        kind: "seekNominal",
        frames: 1,
        held: true,
      });
      presentFrame(27);
      expect(h.shownPts()).toBe("27");
      // ← steps back the same way, and nothing starts the playback.
      expect(h.press("stepOrJumpBack")).toEqual({
        kind: "seekNominal",
        frames: -1,
        held: false,
      });
      presentFrame(26);
      expect(h.shownPts()).toBe("26");
      expect(h.playback.getState().isPlaying).toBe(false);
    });

    it("End then → on the grid: the step does nothing, and O marks the last frame", () => {
      const h = createStoreHarness();
      h.clickRulerAt("25");
      h.press("markIn");
      h.press("goToEnd");
      h.presentSeekedFrame(249 / 25);
      expect(h.shownPts()).toBe("249");

      const seeks = h.element.currentTimeSets;
      expect(h.press("stepForwardOneFrame")).toEqual({
        kind: "seekNominal",
        frames: 1,
        held: false,
      });
      expect(h.press("stepForwardTenFrames")).toEqual({
        kind: "seekNominal",
        frames: 10,
        held: false,
      });
      expect(h.element.currentTimeSets).toBe(seeks);
      expect(h.shownPts()).toBe("249");
      expect(h.press("markOut")).toEqual({ kind: "markOut", pts: "249" });
    });

    it("End then → off the grid, with an audio lead: the step does nothing", () => {
      const h = createStoreHarness({
        anchored: false,
        duration: 10.5,
        media: {
          videoTimeBase: { n: 1, d: 90_000 },
          videoDurationTicks: ticks("900000"),
          avgFrameRate: { n: 2997, d: 100 },
          rFrameRate: { n: 30, d: 1 },
        },
      });
      h.anchor(0.5);
      h.press("goToEnd");
      h.presentSeekedFrame(0.5 + 897_030 / 90_000);
      expect(h.shownPts()).toBe("897030");

      const seeks = h.element.currentTimeSets;
      h.press("stepForwardOneFrame");
      expect(h.element.currentTimeSets).toBe(seeks);
      expect(h.shownPts()).toBe("897030");
    });

    it("a last frame shorter than an interval: End goes to it, and → reaches it from the frame before", () => {
      // 25 fps on 1/1000, an extent of 376 ticks: frames 0 to 9, and frame 9 covers only 360 to
      // 376. The element ends with it.
      const h = createStoreHarness({
        duration: 0.376,
        media: {
          videoTimeBase: { n: 1, d: 1000 },
          videoDurationTicks: ticks("376"),
          approximateDurationSeconds: 0.376,
        },
      });

      expect(h.press("goToEnd")).toEqual({ kind: "seekToFrameIndex", frameIndex: 9 });
      expect(h.element.currentTime).toBe(0.376);
      expect(h.playheadSeconds()).toBeCloseTo(0.36, 9);
      h.presentSeekedFrame(0.36);
      expect(h.shownPts()).toBe("360");
      expect(h.press("goToEnd")).toBeNull();

      // → from frame 8 reaches frame 9, and → from frame 9 does nothing.
      h.clickRulerAt("320");
      expect(h.shownPts()).toBe("320");
      h.press("stepForwardOneFrame");
      expect(h.element.currentTime).toBe(0.376);
      expect(h.playheadSeconds()).toBeCloseTo(0.36, 9);
      h.presentSeekedFrame(0.36);
      expect(h.shownPts()).toBe("360");
      const seeks = h.element.currentTimeSets;
      h.press("stepForwardOneFrame");
      expect(h.element.currentTimeSets).toBe(seeks);
      expect(h.shownPts()).toBe("360");
    });

    it("End then → before the anchor stays on the last frame, as End then → after it", () => {
      const h = createStoreHarness({ anchored: false });
      h.press("goToEnd");
      expect(h.press("stepForwardOneFrame")).toEqual({
        kind: "seekNominal",
        frames: 1,
        held: false,
      });
      // The step past the last frame changes nothing: the playhead stays on frame 249.
      expect(h.playheadSeconds()).toBeCloseTo(249 / 25, 9);

      h.anchor();
      expect(h.element.currentTimeSets).toBe(1);
      expect(h.element.currentTime).toBeCloseTo(249.5 / 25, 9);
      expect(h.playheadSeconds()).toBeCloseTo(249 / 25, 9);
      h.presentSeekedFrame(249 / 25);
      expect(h.shownPts()).toBe("249");
    });

    it("known limit: off the grid, End from inside the last frame seeks onto the frame on screen", () => {
      // The last frame starts at PTS 897030, before the last tick. No frame boundary tells the
      // plan or the store that the element already shows the frame that holds the last tick, so
      // End seeks to that tick. In a real element that seek can bring no frame callback
      // (ADR 022), and Mark Out stays disabled until the next frame arrives. On the frame grid
      // the index of the frame on screen finds the last frame, so this happens off the grid only.
      const h = createStoreHarness({
        media: {
          videoTimeBase: { n: 1, d: 90_000 },
          videoDurationTicks: ticks("900000"),
          avgFrameRate: { n: 2997, d: 100 },
          rFrameRate: { n: 30, d: 1 },
        },
      });
      h.clickRulerAt("897030");
      expect(h.shownPts()).toBe("897030");
      h.timeline.getState().markIn(pts("90000"));
      const seeks = h.element.currentTimeSets;

      expect(h.press("goToEnd")).toEqual({
        kind: "seekToPts",
        pts: "899999",
        options: EXTENT_END_SEEK_OPTIONS,
      });
      expect(h.element.currentTimeSets).toBe(seeks + 1);
      expect(h.playback.getState().presentedFrame).toBeNull();
      expect(h.press("markOut")).toBeNull();
    });

    it("End on a source that cannot calibrate goes to the end of the ruler", () => {
      const h = createStoreHarness({ anchored: false });
      h.failCalibration();
      expect(h.playback.getState().calibrationStatus).toBe("unavailable");

      expect(h.press("goToEnd")).toEqual({ kind: "seekApproximate", seconds: 10 });
      expect(h.element.currentTime).toBe(10);
    });

    it("O then Shift+O: the return does nothing, and Escape then I marks a new In there", () => {
      const h = createStoreHarness();
      expect(h.press("markIn")).toEqual({ kind: "markIn", pts: "0" });
      h.clickRulerAt("50");
      expect(h.press("markOut")).toEqual({ kind: "markOut", pts: "50" });
      expect(h.timeline.getState().segments).toEqual([
        { id: "segment-1", sourceId: SOURCE_ID, inPts: "0", outPts: "50" },
      ]);

      const seeks = h.element.currentTimeSets;
      expect(h.press("goToSegmentOut")).toBeNull();
      expect(h.element.currentTimeSets).toBe(seeks);
      expect(h.shownPts()).toBe("50");

      expect(h.press("finishSegment")).toEqual({ kind: "finishSegment", outPts: null });
      expect(h.press("markIn")).toEqual({ kind: "markIn", pts: "50" });
      expect(h.timeline.getState().pendingInPts).toBe("50");
    });

    it("I, O, O: a second O at the Out finishes the segment, and I then starts a new one", () => {
      const h = createStoreHarness();
      expect(h.press("markIn")).toEqual({ kind: "markIn", pts: "0" });
      h.clickRulerAt("50");
      expect(h.press("markOut")).toEqual({ kind: "markOut", pts: "50" });
      expect(h.timeline.getState().currentSegmentId).toBe("segment-1");
      const canUndo = h.timeline.getState().canUndo;

      // The playhead stands on the Out, so the second press finishes the segment and moves no
      // point. It adds no history entry.
      expect(h.press("markOut")).toEqual({ kind: "markOut", pts: "50" });
      expect(h.timeline.getState()).toMatchObject({
        segments: [{ id: "segment-1", sourceId: SOURCE_ID, inPts: "0", outPts: "50" }],
        currentSegmentId: null,
        pendingInPts: null,
        canUndo,
      });
      // Nothing is current, so the next segment starts at the same frame.
      expect(h.press("markIn")).toEqual({ kind: "markIn", pts: "50" });
      expect(h.timeline.getState().pendingInPts).toBe("50");
    });

    it("I, move, Escape: Finish ends the segment at the playhead, and Undo restores the In", () => {
      const h = createStoreHarness();
      expect(h.press("markIn")).toEqual({ kind: "markIn", pts: "0" });
      h.clickRulerAt("50");
      expect(h.press("finishSegment")).toEqual({ kind: "finishSegment", outPts: "50" });
      expect(h.timeline.getState()).toMatchObject({
        segments: [{ id: "segment-1", sourceId: SOURCE_ID, inPts: "0", outPts: "50" }],
        currentSegmentId: null,
        pendingInPts: null,
        canUndo: true,
      });

      // One history entry: Undo removes the segment and brings the pending In back.
      h.timeline.getState().undo();
      expect(h.timeline.getState()).toMatchObject({
        segments: [],
        currentSegmentId: null,
        pendingInPts: "0",
      });
    });

    it("I, O, I: an I at or after the Out finishes the segment and starts the next one", () => {
      const h = createStoreHarness();
      expect(h.press("markIn")).toEqual({ kind: "markIn", pts: "0" });
      h.clickRulerAt("50");
      expect(h.press("markOut")).toEqual({ kind: "markOut", pts: "50" });
      expect(h.timeline.getState().currentSegmentId).toBe("segment-1");

      // No Escape between the two segments: the same key, with the same PTS, does both.
      expect(h.press("markIn")).toEqual({ kind: "markIn", pts: "50" });
      expect(h.timeline.getState()).toMatchObject({
        currentSegmentId: null,
        pendingInPts: "50",
        segments: [{ id: "segment-1", sourceId: SOURCE_ID, inPts: "0", outPts: "50" }],
      });

      // A frame after the Out works the same way, and O then makes the next segment.
      h.clickRulerAt("75");
      expect(h.press("markOut")).toEqual({ kind: "markOut", pts: "75" });
      h.clickRulerAt("90");
      expect(h.press("markIn")).toEqual({ kind: "markIn", pts: "90" });
      expect(h.timeline.getState()).toMatchObject({
        currentSegmentId: null,
        pendingInPts: "90",
      });
      expect(h.timeline.getState().segments).toEqual([
        { id: "segment-1", sourceId: SOURCE_ID, inPts: "0", outPts: "50" },
        { id: "segment-2", sourceId: SOURCE_ID, inPts: "50", outPts: "75" },
      ]);
    });

    it("I then Shift+I: the return does nothing, and the frame stays markable", () => {
      const h = createStoreHarness();
      h.clickRulerAt("25");
      expect(h.press("markIn")).toEqual({ kind: "markIn", pts: "25" });

      const seeks = h.element.currentTimeSets;
      expect(h.press("goToSegmentIn")).toBeNull();
      expect(h.element.currentTimeSets).toBe(seeks);
      expect(h.shownPts()).toBe("25");
      expect(planShortcutCommand("markIn", h.snapshot())).toEqual({
        kind: "markIn",
        pts: "25",
      });

      // With a current segment: Shift+I from the Out returns to the In, and a second Shift+I
      // there does nothing, while Shift+O still goes back to the Out.
      h.clickRulerAt("75");
      expect(h.press("markOut")).toEqual({ kind: "markOut", pts: "75" });
      expect(h.press("goToSegmentIn")).toEqual({ kind: "seekToPts", pts: "25" });
      h.presentSeekedFrame();
      expect(h.shownPts()).toBe("25");
      expect(h.press("goToSegmentIn")).toBeNull();
      expect(h.shownPts()).toBe("25");
      expect(h.press("goToSegmentOut")).toEqual({ kind: "seekToPts", pts: "75" });
    });

    // ADR 022: while the calibration is open, the store defers each seek until the first frame
    // callback, and the latest request wins.
    it("→ → → Home before the anchor: Home wins, and the first frame stays for Mark In", () => {
      const h = createStoreHarness({ anchored: false });
      expect(h.playback.getState().calibrationStatus).toBe("calibrating");

      for (let press = 0; press < 3; press++) {
        expect(h.press("stepForwardOneFrame")).toEqual({
          kind: "seekNominal",
          frames: 1,
          held: false,
        });
      }
      expect(h.playback.getState().seekTargetSeconds).toBeCloseTo(0.12, 9);
      expect(h.press("goToStart")).toEqual({ kind: "seekToPts", pts: "0" });
      expect(h.playback.getState().seekTargetSeconds).toBe(0);

      h.anchor();
      expect(h.playback.getState().calibrationStatus).toBe("ready");
      // The anchor is the first frame, so the seek to it is dropped and nothing moves
      expect(h.element.currentTimeSets).toBe(0);
      expect(h.shownPts()).toBe("0");
      expect(h.press("markIn")).toEqual({ kind: "markIn", pts: "0" });
    });

    it("→ → → before the anchor: the three steps run as one step of three frames", () => {
      const h = createStoreHarness({ anchored: false });
      for (let press = 0; press < 3; press++) {
        h.press("stepForwardOneFrame");
      }
      h.anchor();
      expect(h.element.currentTimeSets).toBe(1);
      h.presentSeekedFrame(3 / 25);
      expect(h.shownPts()).toBe("3");
    });

    it("End before the anchor goes to the last frame once the anchor arrives", () => {
      const h = createStoreHarness({ anchored: false });
      expect(h.press("goToEnd")).toEqual({ kind: "seekToFrameIndex", frameIndex: 249 });
      expect(h.element.currentTimeSets).toBe(0);
      // The store defers it as the first frame and 249 steps, and shows the last frame at once.
      expect(h.playback.getState().hasDeferredNavigation).toBe(true);
      expect(h.playheadSeconds()).toBeCloseTo(249 / 25, 9);

      h.anchor();
      expect(h.element.currentTimeSets).toBe(1);
      expect(h.element.currentTime).toBeCloseTo(249.5 / 25, 9);
      expect(h.playheadSeconds()).toBeCloseTo(249 / 25, 9);
      h.presentSeekedFrame(249 / 25);
      expect(h.shownPts()).toBe("249");
    });

    it("End before the anchor with an audio lead: the same last frame, and a second End does nothing", () => {
      const h = createStoreHarness({ anchored: false, duration: 10.5 });
      expect(h.press("goToEnd")).toEqual({ kind: "seekToFrameIndex", frameIndex: 249 });
      expect(h.playheadSeconds()).toBeCloseTo(249 / 25, 9);

      // The audio leads, so the first video frame is at 0.5 s on the browser timeline
      h.anchor(0.5);
      expect(h.playback.getState().calibrationStatus).toBe("ready");
      // One seek, to the middle of frame 249 from the calibrated first frame. The playhead does
      // not move when the request runs, nor when the frame arrives.
      expect(h.element.currentTimeSets).toBe(1);
      expect(h.element.currentTime).toBeCloseTo(0.5 + 249.5 / 25, 9);
      expect(h.playheadSeconds()).toBeCloseTo(249 / 25, 9);
      h.presentSeekedFrame(0.5 + 249 / 25);
      expect(h.shownPts()).toBe("249");
      expect(h.playheadSeconds()).toBeCloseTo(249 / 25, 9);

      const seeks = h.element.currentTimeSets;
      expect(h.press("goToEnd")).toBeNull();
      expect(h.element.currentTimeSets).toBe(seeks);
    });

    it("End before the anchor off the grid goes to the last tick once the anchor arrives", () => {
      const h = createStoreHarness({
        anchored: false,
        duration: 10.5,
        media: { avgFrameRate: { n: 2497, d: 100 } },
      });
      expect(h.press("goToEnd")).toEqual({
        kind: "seekToPts",
        pts: "249",
        options: EXTENT_END_SEEK_OPTIONS,
      });
      expect(h.element.currentTimeSets).toBe(0);
      expect(h.playheadSeconds()).toBeCloseTo(249 / 25, 9);

      h.anchor(0.5);
      expect(h.element.currentTimeSets).toBe(1);
      expect(h.element.currentTime).toBeCloseTo(aimed(0.5 + 249 / 25), 9);
      h.presentSeekedFrame();
      expect(h.shownPts()).toBe("249");

      const seeks = h.element.currentTimeSets;
      expect(h.press("goToEnd")).toBeNull();
      expect(h.element.currentTimeSets).toBe(seeks);
    });

    it("End before the anchor keeps the approximate clock without the extent in ticks", () => {
      // The end of the ruler is then the approximate duration, and End seeks there on the
      // browser timeline before and after the anchor (keepBrowserTimeline), so a second End
      // finds the element at the end.
      const h = createStoreHarness({
        anchored: false,
        media: { videoDurationTicks: null },
      });
      expect(h.press("goToEnd")).toEqual({ kind: "seekApproximate", seconds: 10 });

      // The audio leads, so the first video frame is at 0.5 s on the browser timeline
      h.anchor(0.5);
      expect(h.playback.getState().calibrationStatus).toBe("ready");
      // The approximate clock of End, as after the anchor: 10 s on the browser timeline
      expect(h.element.currentTimeSets).toBe(1);
      expect(h.element.currentTime).toBeCloseTo(10, 9);
      h.presentSeekedFrame(9.96);
      expect(h.playback.getState().approximateBrowserTimeSeconds).toBe(10);

      const seeks = h.element.currentTimeSets;
      expect(h.press("goToEnd")).toBeNull();
      expect(h.element.currentTimeSets).toBe(seeks);
    });

    it("End before the anchor runs on the approximate clock when the calibration fails", () => {
      const h = createStoreHarness({ anchored: false });
      expect(h.press("goToEnd")).toEqual({ kind: "seekToFrameIndex", frameIndex: 249 });

      h.failCalibration();
      // The first frame and 249 steps, from the start of the browser timeline.
      expect(h.element.currentTimeSets).toBe(1);
      expect(h.element.currentTime).toBeCloseTo(249 / 25, 9);
      expect(h.playheadSeconds()).toBeCloseTo(249 / 25, 9);
    });

    it("Shift+I and Shift+O before the anchor go to the mark once the anchor arrives", () => {
      const h = createStoreHarness({ anchored: false });
      h.timeline.getState().markIn(pts("25"));
      h.timeline.getState().markOut(pts("75"));

      expect(h.press("goToSegmentOut")).toEqual({ kind: "seekToPts", pts: "75" });
      expect(h.press("goToSegmentIn")).toEqual({ kind: "seekToPts", pts: "25" });
      expect(h.element.currentTimeSets).toBe(0);
      expect(h.playback.getState().seekTargetSeconds).toBeCloseTo(1, 9);

      h.anchor();
      expect(h.element.currentTimeSets).toBe(1);
      expect(h.element.currentTime).toBeCloseTo(aimed(1), 9);
      h.presentSeekedFrame();
      expect(h.shownPts()).toBe("25");
    });

    describe("Play Segment", () => {
      /**
       * The playback reaches frame k: the position of the element moves to the start of the frame,
       * as a playing element moves it, with no seek, and the browser presents the frame. On the
       * harness source PTS k is frame k, at k / 25 s.
       */
      const playTo = (
        h: ReturnType<typeof createStoreHarness>,
        from: number,
        to: number,
      ) => {
        for (let k = from; k <= to; k++) {
          h.element.advanceTo(k / 25);
          h.anchor(k / 25);
        }
      };

      /** A harness with one segment [50, 100), selected. */
      function withSegment() {
        const h = createStoreHarness();
        h.timeline.getState().markIn(pts("50"));
        h.timeline.getState().markOut(pts("100"));
        expect(h.timeline.getState().currentSegmentId).toBe("segment-1");
        return h;
      }

      it("/ plays the selected segment and stops on its last frame, and / plays it again", () => {
        const h = withSegment();
        expect(h.press("playSegment")).toEqual({
          kind: "playSegment",
          inPts: "50",
          outPts: "100",
        });
        expect(h.element.currentTime).toBe(aimed(2));
        expect(h.playback.getState().isPlaying).toBe(true);
        h.presentSeekedFrame();
        playTo(h, 51, 99);
        expect(h.playback.getState().isPlaying).toBe(false);
        expect(h.shownPts()).toBe("99");
        expect(h.playheadSeconds()).toBeCloseTo(99 / 25, 9);
        expect(h.element.currentTimeSets).toBe(1);
        // The last frame stays markable.
        expect(planShortcutCommand("markOut", h.snapshot())).toEqual({
          kind: "markOut",
          pts: "99",
        });

        expect(h.press("playSegment")).toMatchObject({ kind: "playSegment" });
        expect(h.element.currentTimeSets).toBe(2);
        expect(h.element.currentTime).toBe(aimed(2));
        expect(h.playback.getState().playbackStop?.phase).toBe("playing");
      });

      it("/ / pauses the playback, and the stop point goes", () => {
        const h = withSegment();
        h.press("playSegment");
        h.presentSeekedFrame();
        playTo(h, 51, 70);
        expect(h.press("playSegment")).toEqual({ kind: "pause" });
        expect(h.playback.getState().isPlaying).toBe(false);
        expect(h.playback.getState().playbackStop).toBeNull();
      });

      it("/ then Space pauses, and a later Space plays past the Out", () => {
        const h = withSegment();
        h.press("playSegment");
        h.presentSeekedFrame();
        playTo(h, 51, 70);
        h.playback.getState().togglePlayback();
        expect(h.playback.getState().playbackStop).toBeNull();
        h.playback.getState().togglePlayback();
        playTo(h, 71, 110);
        expect(h.playback.getState().isPlaying).toBe(true);
        expect(h.shownPts()).toBe("110");
      });

      it("/ then → steps, and the step clears the stop", () => {
        const h = withSegment();
        h.press("playSegment");
        h.presentSeekedFrame();
        playTo(h, 51, 70);
        expect(h.press("stepForwardOneFrame")).toEqual({
          kind: "seekNominal",
          frames: 1,
          held: false,
        });
        expect(h.playback.getState().playbackStop).toBeNull();
        expect(h.playback.getState().isPlaying).toBe(false);
      });

      it("/ then a click on the ruler seeks, and the seek clears the stop", () => {
        const h = withSegment();
        h.press("playSegment");
        h.presentSeekedFrame();
        playTo(h, 51, 70);
        h.clickRulerAt("200");
        expect(h.playback.getState().playbackStop).toBeNull();
        expect(h.shownPts()).toBe("200");
      });

      it("/ with no selection plays the segment under the frame on screen, and does nothing outside one", () => {
        const h = withSegment();
        h.press("finishSegment");
        expect(h.timeline.getState().currentSegmentId).toBeNull();
        h.clickRulerAt("200");
        expect(h.press("playSegment")).toBeNull();
        expect(h.playback.getState().isPlaying).toBe(false);

        h.clickRulerAt("75");
        expect(h.press("playSegment")).toEqual({
          kind: "playSegment",
          inPts: "50",
          outPts: "100",
        });
        h.presentSeekedFrame();
        playTo(h, 51, 99);
        expect(h.shownPts()).toBe("99");
        expect(h.playback.getState().isPlaying).toBe(false);
      });

      it("/ before the anchor does nothing, and plays once the anchor arrives", () => {
        const h = createStoreHarness({ anchored: false });
        h.timeline.getState().markIn(pts("50"));
        h.timeline.getState().markOut(pts("100"));
        expect(h.press("playSegment")).toBeNull();
        expect(h.element.currentTimeSets).toBe(0);
        expect(h.playback.getState().playbackStop).toBeNull();

        h.anchor();
        expect(h.press("playSegment")).toMatchObject({ kind: "playSegment" });
        expect(h.element.currentTimeSets).toBe(1);
      });
    });
  });
});
