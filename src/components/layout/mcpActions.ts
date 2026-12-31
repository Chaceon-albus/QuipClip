/**
 * Does the actions of the MCP tools in the main window, with the conditions of the controls that do the
 * same thing: the plans of the key table (`planShortcutCommand`), the seek of a subtitle
 * (`seekToClipTime`, ADR 091), and the explicit edits of the timeline (`editSegment`).
 *
 * Each action runs at once or gives the reason why not. Nothing waits here, and nothing runs again later.
 * The bridge tests the project, the revision and the time of the request before it calls the runner.
 *
 * The module has no React and no DOM dependency. `mcpActionsPage.ts` gives it the stores of the page.
 */

import type {
  McpActionErrorCode,
  McpActionOutcome,
  McpActionRunner,
  McpPlaybackAction,
} from "@/features/mcpProject/action";
import type { MediaProbe } from "@/features/media";
import { getNominalFrameRate, hasExactFrameGrid } from "@/features/playback";
import type { ClipTime, SequencePlayback } from "@/features/sequence/playback";
import { selectExportSegmentCount } from "@/features/timeline";
import type { SegmentEdit, TimelineStoreState } from "@/features/timeline/types";
import type { VirtualTimeline } from "@/features/timeline/virtualTime";
import { roundedQuotient } from "@/lib/time";
import { frameIndexOfTicks, lastFrameIndexOfExtent } from "@/lib/timecode";
import type { EditPoint } from "@/types/project";
import type { ShortcutAction } from "./shortcutBindings";
import {
  planShortcutCommand,
  type ShortcutCommand,
  type ShortcutSnapshot,
} from "./shortcutCommands";
import { TIME_JUMP_SEEK_OPTIONS } from "./timeJump";

export interface McpActionDependencies {
  /** True while the user or another task of the page holds the editor. No action runs then. */
  readonly isBusy: () => boolean;
  /**
   * True while an open of the export dialog, by the user or by a client, still reads the settings or
   * checks its sources. No edit of a segment and no other open runs then.
   */
  readonly isExportOpening: () => boolean;
  readonly readSnapshot: () => ShortcutSnapshot;
  readonly runCommand: (command: ShortcutCommand) => void;
  readonly timeline: () => TimelineStoreState;
  readonly playback: Pick<
    SequencePlayback,
    "store" | "seekToClipTime" | "dropPlayIntent"
  >;
}

const ACCEPTED: McpActionOutcome = { ok: true };

function refused(error: McpActionErrorCode): McpActionOutcome {
  return { ok: false, error };
}

/**
 * True when `atMs` from the start of the clip is before its end, by an exact comparison. Null when
 * nothing gives the length of the clip. The start is always on the clip.
 */
function isOnClip(
  virtual: VirtualTimeline | null,
  clipId: string,
  atMs: number,
): boolean | null {
  if (atMs === 0) {
    return true;
  }
  const ticks = virtual?.clips.find((clip) => clip.clipId === clipId)?.durationTicks;
  if (virtual === null || ticks == null) {
    return null;
  }
  const { n, d } = virtual.timeBase;
  return BigInt(atMs) * BigInt(d) < ticks * BigInt(n) * 1000n;
}

/**
 * The target of a seek to `atMs`, a time that `isOnClip` accepts.
 *
 * The playback rounds the seconds of a target to the nearest tick of the source. On a coarse time base,
 * that tick can be the start of the next frame, or the exclusive end of the clip, where a running
 * playback goes on to the next clip. When the nearest tick is after the time:
 *
 * - On the exact frame grid of a video (ADR 022), the target is the frame that holds the time, if the
 *   nearest tick is not in that frame. The seek goes to the middle of a frame, so a last frame whose
 *   middle is not on the clip gives its last tick.
 * - In every other source, the nearest tick stays the target, but not after the last tick of the clip.
 *   The steps of an audio source are no pictures, so they do not move the time (ADR 109).
 */
function clipTimeOf(
  virtual: VirtualTimeline | null,
  clipId: string,
  atMs: number,
  probe: MediaProbe,
): ClipTime {
  const time: ClipTime = { seconds: atMs / 1000, frameIndex: null };
  const clip = virtual?.clips.find((item) => item.clipId === clipId);
  if (atMs === 0 || clip === undefined || clip.durationTicks === null) {
    return time;
  }
  const { videoTimeBase: timeBase } = probe;
  const numerator = BigInt(atMs) * BigInt(timeBase.d);
  const denominator = BigInt(timeBase.n) * 1000n;
  // Ticks of the source from its start: the tick that holds the time, and the tick of the playback.
  const holding = numerator / denominator;
  const nearest = roundedQuotient(numerator, denominator);
  if (nearest === holding) {
    return time;
  }
  // The last tick of the source that starts before the end of the clip.
  const last = (clip.durationTicks - 1n) / clip.scale;
  const reachesEnd = nearest > last;
  const rate =
    probe.audioOnly !== true && hasExactFrameGrid(probe)
      ? getNominalFrameRate(probe)
      : null;
  if (rate !== null) {
    const lastFrame = lastFrameIndexOfExtent(last + 1n, timeBase, rate) ?? 0n;
    // The margin of ADR 028 can name a frame after the last one for a tick directly before the end.
    const frameOf = (ticks: bigint): bigint => {
      const index = frameIndexOfTicks(ticks, timeBase, rate, timeBase) ?? 0n;
      return index > lastFrame ? lastFrame : index;
    };
    const frame = frameOf(holding);
    if (!reachesEnd && frameOf(nearest) === frame) {
      return time;
    }
    // An estimated end can lie between two ticks of the source, so the tick after `last` can be after
    // the end. The test uses the end itself, in the ticks of the virtual axis.
    const isMiddleOnClip =
      (2n * frame + 1n) * BigInt(rate.d) * BigInt(timeBase.d) * clip.scale <
      2n * clip.durationTicks * BigInt(timeBase.n) * BigInt(rate.n);
    if (isMiddleOnClip) {
      return { ...time, frameIndex: Number(frame) };
    }
  }
  return reachesEnd
    ? { ...time, seconds: (Number(last) * timeBase.n) / timeBase.d }
    : time;
}

/** Creates the runner of the actions. */
export function createMcpActionRunner({
  isBusy,
  isExportOpening,
  readSnapshot,
  runCommand,
  timeline,
  playback,
}: McpActionDependencies): McpActionRunner {
  /** Runs the command that a key press of `action` would run now. */
  const runShortcut = (action: ShortcutAction): McpActionOutcome => {
    const command = planShortcutCommand(action, readSnapshot());
    if (command === null) {
      return refused("actionUnavailable");
    }
    runCommand(command);
    return ACCEPTED;
  };

  const play = (): McpActionOutcome => {
    const state = playback.store.getState();
    // A program play also plays while its next part loads, and a play would end it (ADR 074).
    if (state.isPlaying || state.programRun !== null) {
      return ACCEPTED;
    }
    // A play would drop a seek that waits for its clip or for the calibration (ADR 022, ADR 052).
    if (state.switching || state.hasDeferredNavigation) {
      return refused("busy");
    }
    if (planShortcutCommand("togglePlayback", readSnapshot()) === null) {
      return refused("actionUnavailable");
    }
    state.play();
    return ACCEPTED;
  };

  const pause = (): McpActionOutcome => {
    if (readSnapshot().probe === null) {
      return refused("actionUnavailable");
    }
    const state = playback.store.getState();
    if (state.switching) {
      if (state.isPlaying) {
        return refused("busy");
      }
      // A pause would drop the seek that waits for its clip. This keeps the seek and ends its play.
      playback.dropPlayIntent();
      return ACCEPTED;
    }
    // A pause of a paused preview would stop the play that shows its first frame (ADR 003).
    if (state.isPlaying || state.programRun !== null) {
      state.pause();
    }
    return ACCEPTED;
  };

  const step = (
    action: "stepForwardOneFrame" | "stepBackOneFrame",
  ): McpActionOutcome => {
    // A step would drop the seek that waits for its clip.
    return playback.store.getState().switching ? refused("busy") : runShortcut(action);
  };

  const seek = (clipId: string, atMs: number): McpActionOutcome => {
    const { clips, virtual } = timeline();
    const clip = clips.find(({ id }) => id === clipId);
    const media =
      clip === undefined ? undefined : readSnapshot().media?.[clip.sourceId];
    if (media === undefined) {
      return refused("clipNotFound");
    }
    // `seekToClipTime` does nothing in this case, and does not report it.
    const { isReady, isRecalibrating } = playback.store.getState();
    if ((clips.length === 1 || virtual === null) && !isReady && !isRecalibrating) {
      return refused("actionUnavailable");
    }
    const isOn = isOnClip(virtual, clipId, atMs);
    if (isOn !== true) {
      return refused(isOn === null ? "actionUnavailable" : "rangeOutOfBounds");
    }
    // A video that plays keeps playing, as for the jump to a subtitle.
    playback.seekToClipTime(
      clipId,
      clipTimeOf(virtual, clipId, atMs, media.probe),
      TIME_JUMP_SEEK_OPTIONS,
    );
    return ACCEPTED;
  };

  const control = (request: McpPlaybackAction): McpActionOutcome => {
    switch (request.action) {
      case "play":
        return play();
      case "pause":
        return pause();
      case "stepForward":
        return step("stepForwardOneFrame");
      case "stepBackward":
        return step("stepBackOneFrame");
      case "seek":
        return seek(request.clipId, request.atMs);
      case "selectClip":
        return seek(request.clipId, 0);
    }
  };

  const select = (segmentId: string): McpActionOutcome => {
    // A selection clears the pending In, which only the user can mark again.
    if (timeline().pendingIn !== null) {
      return refused("busy");
    }
    // The store ignores an identifier that names no segment on the sequence.
    timeline().selectSegment(segmentId);
    return timeline().currentSegmentId === segmentId
      ? { ok: true, segmentId }
      : refused("segmentNotFound");
  };

  const editSegments = (owner: string, edit: SegmentEdit): McpActionOutcome => {
    // The open step of an export reads the segments before it waits for the check of the sources. The
    // whole export is always valid after the wait, so the step would show the settings for segments
    // that an edit, an undo or a redo took away. A selection needs no such test: the export of the
    // selected segments records its list when it starts (ADR 067).
    if (isExportOpening()) {
      return refused("busy");
    }
    const state = timeline();
    const bounds: readonly (EditPoint | undefined)[] =
      edit.action === "create" || edit.action === "update"
        ? [edit.start, edit.end]
        : [];
    const isKnown = (clipId: string) => state.clips.some(({ id }) => id === clipId);
    return bounds.some((point) => point !== undefined && !isKnown(point.clipId))
      ? refused("clipNotFound")
      : state.editSegment(owner, edit);
  };

  const openExport = (scope: "all" | "selected"): McpActionOutcome => {
    // The flow ignores a second open during the first one, and does not report it.
    if (isExportOpening()) {
      return refused("busy");
    }
    // With no segment, the flow would show the user an error for an action that the user did not do.
    return selectExportSegmentCount(timeline()) === 0
      ? refused("actionUnavailable")
      : runShortcut(scope === "all" ? "export" : "exportSelectedSegments");
  };

  return (action, owner) => {
    if (isBusy()) {
      return refused("busy");
    }
    switch (action.tool) {
      case "control_playback":
        return control(action.control);
      case "select_segment":
        return select(action.segmentId);
      case "edit_segment":
        return editSegments(owner, action.edit);
      case "open_export":
        return openExport(action.scope);
    }
  };
}
