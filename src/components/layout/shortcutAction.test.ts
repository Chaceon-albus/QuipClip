import { describe, expect, it, vi } from "vitest";
import { SUBTITLES_SHORTCUT_ACTIONS } from "@/features/speech/subtitlesWindow";
import type { Pts, TickCount } from "@/types/project";
import { beginShortcutAction, planShortcutAction } from "./shortcutAction";
import { planShortcutCommand, type ShortcutSnapshot } from "./shortcutCommands";

const pts = (value: string): Pts => value as Pts;

/** A calibrated source of 10 s at 30 fps, with frame 30 on screen. */
function snapshotOf(playback: Partial<ShortcutSnapshot["playback"]> = {}) {
  return {
    probe: {
      videoStartPts: pts("0"),
      videoTimeBase: { n: 1, d: 90_000 },
      videoDurationTicks: "900000" as TickCount,
      approximateDurationSeconds: 10,
      avgFrameRate: { n: 30, d: 1 },
      rFrameRate: { n: 30, d: 1 },
    },
    playback: {
      isAttached: true,
      isReady: true,
      isPlaying: false,
      calibrationStatus: "ready",
      presentedFrame: { mediaTime: 1, inferredSourcePts: pts("90000") },
      seekTargetSeconds: null,
      runtimeBrowserDurationSeconds: 10,
      approximateBrowserTimeSeconds: 1,
      displayedStepPts: null,
      ...playback,
    },
    timeline: {
      clips: [],
      sequenceSegments: [],
      sequenceSources: {},
      sourceId: "source-1",
      segments: [],
      currentSegmentId: null,
      selectedSegmentIds: [],
      pendingInPts: null,
      nextUndo: "timeline",
      nextRedo: "timeline",
    },
    viewport: { zoom: 1, maxZoom: 8 },
  } satisfies ShortcutSnapshot;
}

/** The stores of a page, with a program play that runs when `runs` is true. */
function pageOf(runs: boolean) {
  let playing = runs;
  const readSnapshot = vi.fn(() => snapshotOf({ isPlaying: playing }));
  const endProgramPlay = vi.fn(() => {
    const ended = playing;
    // The end of a run pauses the playback.
    playing = false;
    return ended;
  });
  return { readSnapshot, endProgramPlay };
}

const PRESS = { repeat: false };
const HELD = { repeat: true };

describe("planShortcutAction", () => {
  it.each(SUBTITLES_SHORTCUT_ACTIONS)(
    "plans %s as the key of the main window does with no program play",
    (action) => {
      for (const press of [PRESS, HELD]) {
        const page = pageOf(false);
        expect(planShortcutAction(action, press, page)).toEqual(
          planShortcutCommand(action, snapshotOf(), press),
        );
        expect(page.readSnapshot).toHaveBeenCalledOnce();
      }
    },
  );

  it("steps with the mark of a held key", () => {
    expect(planShortcutAction("stepOrJumpBack", HELD, pageOf(false))).toEqual({
      kind: "seekNominal",
      frames: -1,
      held: true,
    });
    expect(planShortcutAction("stepForwardTenFrames", PRESS, pageOf(false))).toEqual({
      kind: "seekNominal",
      frames: 10,
      held: false,
    });
  });

  it("only ends a program play for Space", () => {
    const page = pageOf(true);
    expect(planShortcutAction("togglePlayback", PRESS, page)).toBeNull();
    expect(page.endProgramPlay).toHaveBeenCalledOnce();
  });

  it("ends a program play and plans the action from the paused playback", () => {
    // While the video plays, the arrow jumps. After the end of the run, it steps one frame.
    expect(planShortcutAction("stepOrJumpForward", PRESS, pageOf(true))).toEqual({
      kind: "seekNominal",
      frames: 1,
      held: false,
    });
  });

  it("ends no program play for a mark or an edit", () => {
    for (const action of ["markIn", "markOut", "undo", "redo"] as const) {
      const page = pageOf(true);
      expect(planShortcutAction(action, PRESS, page)).toEqual(
        planShortcutCommand(action, snapshotOf({ isPlaying: true }), PRESS),
      );
      expect(page.endProgramPlay).not.toHaveBeenCalled();
    }
  });
});

describe("beginShortcutAction", () => {
  it("ends no run for Play Program while a pointer holds a gesture that seeks", () => {
    const endProgramPlay = vi.fn(() => true);
    const run = beginShortcutAction({
      readSnapshot: () => ({ ...snapshotOf(), isPointerSeekHeld: true }),
      endProgramPlay,
    });
    expect(run.takeOver("playProgram")).toBe(true);
    expect(endProgramPlay).not.toHaveBeenCalled();
  });
});
