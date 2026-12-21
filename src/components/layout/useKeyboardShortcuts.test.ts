import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { recognizeSpeechDialogStore } from "@/components/speech/recognizeSpeechDialogController";
import { recognizeSpeechDialog } from "@/components/speech/recognizeSpeechDialogPage";
import { subtitleSave } from "@/components/speech/subtitleSavePage";
import { playbackStore, type PlaybackStoreState } from "@/features/playback";
import { projectSaveErrorStore } from "@/features/project/saveErrorStore";
import { sequencePlayback } from "@/features/sequence";
import type { Pts } from "@/types/project";
import {
  APPROXIMATE_SHORTCUT_SEEK_OPTIONS,
  EXTENT_END_SEEK_OPTIONS,
} from "./shortcutCommands";
import { TIME_JUMP_SEEK_OPTIONS } from "./timeJump";
import { runShortcutCommand } from "./useKeyboardShortcuts";

type SeekActions = Pick<
  PlaybackStoreState,
  | "seekNominal"
  | "seekToPts"
  | "seekToFrameIndex"
  | "seekApproximate"
  | "playSegment"
  | "pause"
>;

// The calls of the real command runner, on the production playback store. The seek actions are
// replaced for each test and put back after it, so no element is needed.
describe("runShortcutCommand", () => {
  let original: SeekActions;
  const seekNominal = vi.fn<PlaybackStoreState["seekNominal"]>();
  const seekToPts = vi.fn<PlaybackStoreState["seekToPts"]>();
  const seekToFrameIndex = vi.fn<PlaybackStoreState["seekToFrameIndex"]>();
  const seekApproximate = vi.fn<PlaybackStoreState["seekApproximate"]>();
  const playSegment = vi.fn<PlaybackStoreState["playSegment"]>();
  const pause = vi.fn<PlaybackStoreState["pause"]>();

  beforeEach(() => {
    const state = playbackStore.getState();
    original = {
      seekNominal: state.seekNominal,
      seekToPts: state.seekToPts,
      seekToFrameIndex: state.seekToFrameIndex,
      seekApproximate: state.seekApproximate,
      playSegment: state.playSegment,
      pause: state.pause,
    };
    seekNominal.mockReset();
    seekToPts.mockReset();
    seekToFrameIndex.mockReset();
    seekApproximate.mockReset();
    playSegment.mockReset();
    pause.mockReset();
    playbackStore.setState({
      seekNominal,
      seekToPts,
      seekToFrameIndex,
      seekApproximate,
      playSegment,
      pause,
    });
  });

  afterEach(() => {
    playbackStore.setState(original);
  });

  // ADR 019: a held backward step plays no cue, so the runner passes the key repeat through.
  it("passes held to seekNominal for a key repeat, and not held for a press", () => {
    runShortcutCommand({ kind: "seekNominal", frames: -1, held: true });
    runShortcutCommand({ kind: "seekNominal", frames: -1, held: false });
    runShortcutCommand({ kind: "seekNominal", frames: 10, held: true });
    expect(seekNominal.mock.calls).toEqual([
      [-1, { held: true }],
      [-1, { held: false }],
      [10, { held: true }],
    ]);
  });

  it("runs End on the frame grid as seekToFrameIndex, with no options", () => {
    runShortcutCommand({ kind: "seekToFrameIndex", frameIndex: 249 });
    expect(seekToFrameIndex).toHaveBeenCalledExactlyOnceWith(249, undefined);
    expect(seekToPts).not.toHaveBeenCalled();
  });

  it("passes keepPlaying of a time jump to each seek", () => {
    runShortcutCommand({
      kind: "seekToFrameIndex",
      frameIndex: 125,
      options: TIME_JUMP_SEEK_OPTIONS,
    });
    runShortcutCommand({
      kind: "seekToPts",
      pts: "450000" as Pts,
      options: TIME_JUMP_SEEK_OPTIONS,
    });
    runShortcutCommand({
      kind: "seekApproximate",
      seconds: 6,
      options: TIME_JUMP_SEEK_OPTIONS,
    });
    expect(seekToFrameIndex).toHaveBeenCalledExactlyOnceWith(125, {
      keepPlaying: true,
    });
    expect(seekToPts).toHaveBeenCalledExactlyOnceWith("450000", { keepPlaying: true });
    // A jump on the approximate clock passes its own options, not those of Home and End.
    expect(seekApproximate).toHaveBeenCalledExactlyOnceWith(6, { keepPlaying: true });
  });

  it("passes the options of End off the grid to seekToPts, and none for the other seeks", () => {
    runShortcutCommand({
      kind: "seekToPts",
      pts: "899999" as Pts,
      options: EXTENT_END_SEEK_OPTIONS,
    });
    runShortcutCommand({ kind: "seekToPts", pts: "25" as Pts });
    expect(seekToPts).toHaveBeenNthCalledWith(1, "899999", EXTENT_END_SEEK_OPTIONS);
    expect(seekToPts).toHaveBeenNthCalledWith(2, "25", undefined);
  });

  it("keeps the approximate clock for End and Home on the approximate clock", () => {
    runShortcutCommand({ kind: "seekApproximate", seconds: 10 });
    expect(seekApproximate).toHaveBeenCalledExactlyOnceWith(
      10,
      APPROXIMATE_SHORTCUT_SEEK_OPTIONS,
    );
  });

  it("runs Play Segment with the In and the Out, and a second press as a pause", () => {
    runShortcutCommand({
      kind: "playSegment",
      inPts: "50" as Pts,
      outPts: "100" as Pts,
    });
    expect(playSegment).toHaveBeenCalledExactlyOnceWith("50", "100");
    runShortcutCommand({ kind: "pause" });
    expect(pause).toHaveBeenCalledOnce();
  });
});

// ADR 074: Play Program and Play Joins start a run with the list of the parts that the plan made.
describe("runShortcutCommand for a program play", () => {
  afterEach(() => {
    vi.restoreAllMocks();
  });

  it("starts the run of the action with the parts of the command", () => {
    const startProgramPlay = vi
      .spyOn(sequencePlayback, "startProgramPlay")
      .mockReturnValue(true);
    const parts = [
      {
        segmentId: "s1",
        clipId: "c1",
        sourceId: "/a.mp4",
        startPts: "0" as Pts,
        endPts: "50" as Pts,
        piece: {
          segmentId: "s1",
          clipId: "c1",
          sourceId: "/a.mp4",
          inPts: "0" as Pts,
          outPts: "50" as Pts,
          position: 0,
        },
      },
    ];
    runShortcutCommand({ kind: "playProgram", action: "joins", parts });
    expect(startProgramPlay).toHaveBeenCalledExactlyOnceWith("joins", parts);
  });
});

// The Save command runs the Save action of the page, which shows the error of a failed save
// (ADR 072). The production sequence has no clip, so the save step fails at once with `noClip`
// and opens no dialog. The key and the menus never plan the command then (`canSaveProject`).
describe("runShortcutCommand for Save", () => {
  afterEach(() => {
    projectSaveErrorStore.getState().dismiss();
  });

  it("runs the save step and reports its error to the save error dialog", async () => {
    runShortcutCommand({ kind: "saveProject", mode: "save" });
    await vi.waitFor(() => {
      expect(projectSaveErrorStore.getState().error).toEqual({ kind: "noClip" });
    });
  });
});

// The command of the item Recognize Speech… of the File menus (ADR 085). The dialog of the page
// opens only on macOS.
describe("runShortcutCommand for Recognize Speech", () => {
  afterEach(() => {
    recognizeSpeechDialog.close();
    vi.unstubAllGlobals();
  });

  it("opens the Recognize Speech dialog on macOS", () => {
    vi.stubGlobal("navigator", {
      userAgent: "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7)",
    });
    runShortcutCommand({ kind: "recognizeSpeech" });
    expect(recognizeSpeechDialogStore.getState().phase).toEqual({ kind: "open" });
  });

  it("opens nothing on another target", () => {
    vi.stubGlobal("navigator", {
      userAgent: "Mozilla/5.0 (Windows NT 10.0; Win64; x64)",
    });
    runShortcutCommand({ kind: "recognizeSpeech" });
    expect(recognizeSpeechDialogStore.getState().phase).toEqual({ kind: "closed" });
  });
});

// The command of the item Save Subtitles… of the File menus (ADR 085). The save tests the result
// itself (`subtitleSave.start`).
describe("runShortcutCommand for Save Subtitles", () => {
  afterEach(() => {
    vi.restoreAllMocks();
  });

  it("starts the save of the page", () => {
    const start = vi.spyOn(subtitleSave, "start").mockResolvedValue(undefined);
    runShortcutCommand({ kind: "saveSubtitles" });
    expect(start).toHaveBeenCalledTimes(1);
  });
});
