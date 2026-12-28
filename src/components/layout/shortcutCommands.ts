/**
 * Plans the store call for a shortcut action of the window keyboard layer (ADR 026).
 *
 * `planShortcutCommand` reads one snapshot of the media, playback, timeline and viewport
 * state. It returns the call that the action makes, or null when the condition of the action
 * is false. The condition and the target of the call come from the same snapshot, so they
 * cannot disagree. The keyboard layer uses a null plan as "owned, no action".
 *
 * Every condition that a control also carries comes from `actionConditions.ts`, or from the
 * timeline feature for Mark In and Mark Out. The module has no React, DOM or store dependency.
 */

import { isPositiveRational, type MediaProbe } from "@/features/media";
import {
  canPlaySegment,
  getNominalFrameRate,
  hasExactFrameGrid,
  hasNominalFrameRate,
  NOMINAL_STEP_EDGE_TOLERANCE_SECONDS,
  type FrameIndexSeekOptions,
  type PlaybackState,
  type SeekOptions,
} from "@/features/playback";
import {
  canMarkIn,
  canMarkOut,
  findCurrentSegment,
  findSegmentAtPts,
  findSelectedSegments,
  getCurrentSegmentTarget,
  getTimelineDurationSeconds,
  planFinishSegment,
  selectActiveSourceSegmentCount,
  selectExportSegmentCount,
  type CurrentSegmentRef,
  type TimelineState,
  type TimelineViewportState,
} from "@/features/timeline";
import type { FrameExportFacts } from "@/features/frameExport/controller";
import { lastAudioStep } from "@/features/media/audioSource";
import type {
  ProgramRunState,
  SequencePlaybackState,
} from "@/features/sequence/playback";
import {
  buildProgramParts,
  type ProgramAction,
  type ProgramPart,
} from "@/features/sequence/programParts";
import {
  sequenceAudioSteps,
  type SequenceAudioSteps,
} from "@/features/sequence/audioSteps";
import type { MediaBySource } from "@/features/sequence/virtualMedia";
import type { ExportSegmentsInput } from "@/features/timeline/exportSegments";
import { I64_MAX, isPtsString, isTickCountString } from "@/lib/time";
import { frameIndexOfTicks, lastFrameIndexOfExtent } from "@/lib/timecode";
import type { Pts, Segment } from "@/types/project";
import {
  canDeleteSegment,
  canExportMedia,
  canExportSelectedSegments,
  canFitTimeline,
  canOpenExportOrder,
  canRedoEdit,
  canSaveProject,
  canSelectAllSegments,
  canStepFrames,
  canTogglePlayback,
  canUndoEdit,
  canZoomTimelineIn,
  canZoomTimelineOut,
  isSourceActive,
} from "./actionConditions";
import { findEditPoint } from "./editPointJump";
import { planFrameExport, type FrameExportSnapshot } from "./frameExportPlan";
import type { ShortcutAction } from "./shortcutBindings";
import {
  PLAYING_ARROW_JUMP_SECONDS,
  planTimeJump,
  TIME_JUMP_SECONDS,
  TIME_JUMP_SEEK_OPTIONS,
} from "./timeJump";

/** The number of nominal frame intervals that one ten-frame step moves (ADR 026). */
export const LARGE_FRAME_STEP = 10;

/**
 * The options of a `seekApproximate` command: Home on a source that cannot calibrate, and End on
 * a source whose probe gives no extent in ticks (`planEndSeek`). Both seek on the approximate
 * clock also after the anchor, so a request that the store defers before the anchor keeps that
 * clock (ADR 022). End then goes to the same place before and after the anchor, and a second End
 * finds the element at the end.
 */
export const APPROXIMATE_SHORTCUT_SEEK_OPTIONS: SeekOptions = {
  keepBrowserTimeline: true,
};

/**
 * The options of the `seekToPts` command of End off the frame grid, whose target is the last
 * tick of the extent. The store then does nothing when the element already stands at or after
 * the position that the seek can reach, with its frame on screen (`extentEnd`, ADR 026). That
 * position is the last tick, or the duration of the element when it is earlier, because the
 * element stops a seek at its duration.
 */
export const EXTENT_END_SEEK_OPTIONS: SeekOptions = { extentEnd: true };

/** The probe facts that the plans read. */
export type ShortcutProbe = Pick<
  MediaProbe,
  | "videoStartPts"
  | "videoTimeBase"
  | "videoDurationTicks"
  | "approximateDurationSeconds"
  | "avgFrameRate"
  | "rFrameRate"
  | "audioOnly"
>;

/** One read of the state that the plans need. The store states satisfy it as they are. */
export interface ShortcutSnapshot {
  /** The probe of the open media, or null while no media is open. */
  readonly probe: ShortcutProbe | null;
  /**
   * The rates of the clip that the preview shows (ADR 052). The frame steps read them, because
   * a step moves on the grid of that clip. On a sequence of several clips, `probe` has a rate
   * only while every clip starts on one frame grid (`sequenceNominalRate`), which the frame
   * timecode needs and a step does not. Absent means `probe`, the probe of the one clip.
   */
  readonly attachedProbe?: Pick<MediaProbe, "avgFrameRate" | "rFrameRate"> | null;
  readonly playback: Pick<
    PlaybackState,
    | "isAttached"
    | "isReady"
    | "calibrationStatus"
    | "presentedFrame"
    | "seekTargetSeconds"
    | "runtimeBrowserDurationSeconds"
    | "approximateBrowserTimeSeconds"
    | "isPlaying"
  > & {
    /**
     * The PTS of the step at the displayed position, on a sequence of several audio clips (ADR 109). The
     * jumps in time and to an edit point need it there. Null for every other timeline.
     */
    readonly displayedStepPts: SequencePlaybackState["displayedStepPts"];
    /** The stop point of a segment playback (ADR 026). Absent means none. */
    readonly playbackStop?: PlaybackState["playbackStop"];
    /**
     * The decode stall of the preview element. While it is set, play, Play Segment and the
     * frame steps do nothing, and a seek reloads the preview. Absent means none.
     */
    readonly decodeStall?: PlaybackState["decodeStall"];
    /**
     * The program play that runs (ADR 074), or null. While a run exists, Play Segment plans a
     * new segment playback and not a pause: the stop point of the run is not the stop point of
     * a Play Segment. Absent means none.
     */
    readonly programRun?: ProgramRunState | null;
  };
  readonly timeline: Pick<
    TimelineState,
    | "clips"
    | "sequenceSegments"
    | "sequenceSources"
    | "sourceId"
    | "segments"
    | "currentSegmentId"
    | "selectedSegmentIds"
    | "pendingInPts"
    | "nextUndo"
    | "nextRedo"
  > & {
    /**
     * The clip whose source the preview attached (ADR 052). A program play reads it for a
     * decode stall (`programPlayStallOf`). Absent means none.
     */
    readonly attachedClipId?: TimelineState["attachedClipId"];
    /**
     * The virtual axis of the sequence (ADR 052). The jumps in time and to an edit point read it for
     * the steps of several audio clips (`stepsOf`). Absent means none.
     */
    readonly virtual?: TimelineState["virtual"];
  };
  /** The zoom of the timeline (ADR 007), which is view state and not timeline state. */
  readonly viewport: Pick<TimelineViewportState, "zoom" | "maxZoom">;
  /**
   * True while the pointer drags a segment edge to trim it (ADR 030). `Escape` then cancels
   * the trim and does not finish the segment, and the edit keys do nothing
   * (`TRIM_LOCKED_ACTIONS`). Absent means false.
   */
  readonly isTrimDragging?: boolean;
  /**
   * True while an edge press is armed and has not crossed the drag threshold yet
   * (`segmentTrimSession.isPressArmed`). A move of the held pointer can still start a trim, so
   * the actions of `EDGE_PRESS_LOCKED_ACTIONS` do nothing. Absent means false.
   */
  readonly isTrimArmed?: boolean;
  /**
   * True while a pointer holds a gesture that seeks: a press, a scrub or a trim on the
   * timeline, or a held frame step button (`pointerSeekHold`). The actions of
   * POINTER_SEEK_LOCKED_ACTIONS do nothing then (ADR 074). Absent means false.
   */
  readonly isPointerSeekHeld?: boolean;
  /**
   * The state that the plan of Export Frame reads (ADR 069): the playback store of the attached
   * element, whose PTS is a source PTS, and the facts that the action records. Absent means that
   * Export Frame does nothing.
   */
  readonly frameExport?: FrameExportSnapshot;
  /**
   * True while an import loads (the status `loading` of the media store), the fact that a file
   * drop also reads. Export Selected Segments does nothing then (ADR 067). Absent means false.
   */
  readonly isImporting?: boolean;
  /**
   * The media of every source of the session, by source ID. Play Program and Play Joins read
   * the probe of the source of each part (ADR 074), and the jumps in time and to an edit point read the
   * probes of audio clips (`stepsOf`). Absent means none, and the two play actions then do nothing.
   */
  readonly media?: MediaBySource;
}

/**
 * The edit actions that do nothing while a drag trims a segment edge (ADR 030). The layer
 * still owns their key presses. An edit during the drag would change the segment under the
 * trim, and the limit, the snap and the preview of the trim would then be stale. Select All
 * would move the selection away from the segment that the trim selected (ADR 045). Rename
 * Segment, Export Order and Export Selected Segments would open a modal dialog while the drag
 * holds the pointer (ADR 065, ADR 066, ADR 067). Export Frame does nothing during a trim
 * (ADR 069). Save and Save As do nothing during a trim, as Rename (ADR 072): a save during the
 * drag would write a segment that the trim still changes, and Save As opens a modal dialog.
 * Play Program and Play Joins do nothing during a trim (ADR 074).
 */
export const TRIM_LOCKED_ACTIONS: ReadonlySet<ShortcutAction> = new Set<ShortcutAction>(
  [
    "markIn",
    "markOut",
    "deleteSegment",
    "renameSegment",
    "saveProject",
    "saveProjectAs",
    "exportOrder",
    "exportSelectedSegments",
    "exportFrame",
    "selectAllSegments",
    "undo",
    "redo",
    "playProgram",
    "playJoins",
  ],
);

/**
 * The actions that also do nothing while an edge press is armed (`isTrimArmed`), before it
 * becomes a trim. Rename Segment, Export Order and Export Selected Segments open a modal dialog,
 * and a move of the held pointer behind it would start a trim while the dialog is open (ADR 065,
 * ADR 066, ADR 067). Export Frame opens the save dialog of the system, which is modal in the same
 * way (ADR 069). Save and Save As can open that dialog too, and they act as Rename (ADR 072).
 */
export const EDGE_PRESS_LOCKED_ACTIONS: ReadonlySet<ShortcutAction> =
  new Set<ShortcutAction>([
    "renameSegment",
    "saveProject",
    "saveProjectAs",
    "exportOrder",
    "exportSelectedSegments",
    "exportFrame",
  ]);

/**
 * The actions that do nothing while a pointer holds a gesture that seeks (`isPointerSeekHeld`,
 * ADR 074). The gesture seeks again later with no new act of the user, and such a seek would end
 * the run that the action starts. The other actions keep what they do during the gesture.
 */
export const POINTER_SEEK_LOCKED_ACTIONS: ReadonlySet<ShortcutAction> =
  new Set<ShortcutAction>(["playProgram", "playJoins"]);

/**
 * The key press that a plan reads, beside the snapshot. A caller that is not a key press, such
 * as a menu item, passes none, which plans a single press.
 */
export interface ShortcutPress {
  /** True for a key repeat of a held key (`KeyboardEvent.repeat`). */
  readonly repeat: boolean;
}

/** The store call that one shortcut action makes. */
export type ShortcutCommand =
  | { readonly kind: "togglePlayback" }
  | { readonly kind: "pause" }
  | { readonly kind: "playSegment"; readonly inPts: Pts; readonly outPts: Pts }
  | {
      /** Play Program or Play Joins (ADR 074): a run of the program play. */
      readonly kind: "playProgram";
      readonly action: ProgramAction;
      /** The list of the parts that the plan made, so the run plays what the plan saw. */
      readonly parts: readonly ProgramPart[];
    }
  | {
      readonly kind: "seekNominal";
      readonly frames: number;
      /**
       * True for a key repeat of a held step key, the `held` option of `seekNominal`: a held
       * backward step plays no cue (FrameStepOptions, ADR 019).
       */
      readonly held: boolean;
    }
  | {
      readonly kind: "seekToPts";
      readonly pts: Pts;
      /**
       * End at the last tick passes options (EXTENT_END_SEEK_OPTIONS): off the frame grid, or on it
       * when the grid gives no index. A time jump passes its options too.
       */
      readonly options?: SeekOptions;
    }
  | {
      readonly kind: "seekToFrameIndex";
      readonly frameIndex: number;
      /** Only a time jump passes options: it keeps the playback running (`timeJump.ts`). */
      readonly options?: FrameIndexSeekOptions;
    }
  | {
      readonly kind: "seekApproximate";
      readonly seconds: number;
      /**
       * Only a time jump passes options. Without them, the seek is Home or End on the
       * approximate clock, and the runner passes APPROXIMATE_SHORTCUT_SEEK_OPTIONS.
       */
      readonly options?: SeekOptions;
    }
  | { readonly kind: "markIn"; readonly pts: Pts }
  | { readonly kind: "markOut"; readonly pts: Pts }
  | { readonly kind: "deleteSegment" }
  | {
      readonly kind: "renameSegment";
      /** The current segment, which the rename dialog names from the moment it opens (ADR 065). */
      readonly segmentId: string;
    }
  | { readonly kind: "exportOrder" }
  | { readonly kind: "selectAllSegments" }
  | {
      readonly kind: "finishSegment";
      /**
       * The Out that completes a pending In mark: the frame on screen. Null ends what is in
       * progress and makes no segment (`planFinishSegment`).
       */
      readonly outPts: Pts | null;
    }
  | { readonly kind: "cancelTrim" }
  | { readonly kind: "undo" }
  | { readonly kind: "redo" }
  | { readonly kind: "openMedia" }
  /** Save (`save`) or Save As (`saveAs`) of the project (ADR 072). */
  | { readonly kind: "saveProject"; readonly mode: "save" | "saveAs" }
  /** Opens the Autosaves dialog (ADR 089). */
  | { readonly kind: "openAutosaves" }
  | { readonly kind: "export" }
  /** Opens the Save Subtitles dialog (ADR 091). */
  | { readonly kind: "saveSubtitles" }
  | {
      readonly kind: "exportSelectedSegments";
      /**
       * The selected segments of the active source, in array order (ADR 067). The run makes the
       * list of the export of them, with its record, from these ids.
       */
      readonly segmentIds: readonly string[];
    }
  | {
      readonly kind: "exportFrame";
      /** The facts that the plan recorded when it accepted the action (ADR 069). */
      readonly facts: FrameExportFacts;
    }
  | { readonly kind: "openSettings" }
  | { readonly kind: "zoomIn" }
  | { readonly kind: "zoomOut" }
  | { readonly kind: "zoomToFit" };

/** The playback facts that a seek to a stored boundary PTS reads. */
export type BoundarySeekPlayback = Pick<
  ShortcutSnapshot["playback"],
  "calibrationStatus" | "presentedFrame" | "seekTargetSeconds"
>;

/** True while the preview element is stopped by a decode stall (`decodeStall`). */
function isDecodeStalled(playback: ShortcutSnapshot["playback"]): boolean {
  return playback.decodeStall != null;
}

function currentSegmentOf(
  timeline: Pick<
    ShortcutSnapshot["timeline"],
    "segments" | "sourceId" | "currentSegmentId"
  >,
): CurrentSegmentRef | null {
  return findCurrentSegment(
    timeline.segments,
    timeline.currentSegmentId,
    timeline.sourceId,
  );
}

/** The number of selected segments of the active source (ADR 045). */
function selectedSegmentCountOf(timeline: ShortcutSnapshot["timeline"]): number {
  return findSelectedSegments(
    timeline.segments,
    timeline.selectedSegmentIds,
    timeline.sourceId,
  ).length;
}

/**
 * True when a precise seek to the target would land on the frame that is already on screen
 * while no seek is pending.
 *
 * Such a seek changes nothing the user can see, and it can harm the state: `seekToPts` clears
 * `presentedFrame`, and a seek onto the frame on screen may bring no frame callback (ADR 022).
 * The `seeked` event restores that frame in most cases, but not off the grid inside a frame,
 * with a tick of 4 µs or less, or without a nominal rate, and Mark In, Mark Out and Split then
 * stay disabled. ADR 026 therefore owns the key press and performs nothing. A pending seek (a
 * set `seekTargetSeconds`) means that the element is moving away from the presented frame, so
 * the seek still runs then.
 *
 * The comparison is exact, with `BigInt`, on two parsed PTS values.
 *
 * The release of a segment trim reads the same rule, to tell a target that needs no seek
 * (ADR 030).
 */
export function isTargetOnScreen(playback: BoundarySeekPlayback, target: Pts): boolean {
  const frame = playback.presentedFrame;
  if (
    frame === null ||
    playback.seekTargetSeconds !== null ||
    !isPtsString(frame.inferredSourcePts) ||
    !isPtsString(target)
  ) {
    return false;
  }
  return BigInt(frame.inferredSourcePts) === BigInt(target);
}

/**
 * True when a key press needs no seek to `target`, because the target is on screen (`isTargetOnScreen`).
 *
 * An audio source needs the seek, because its player can be behind the start of the step on screen (ADR
 * 109). The player reports each seek, so the marks stay enabled.
 */
function isAlreadyThere(
  playback: BoundarySeekPlayback,
  target: Pts,
  probe: Pick<ShortcutProbe, "audioOnly"> | null,
): boolean {
  return probe?.audioOnly !== true && isTargetOnScreen(playback, target);
}

/**
 * True when the element already stands at the End target of the approximate clock on a
 * calibrated source, with a frame on screen, no seek pending and no playback.
 *
 * This is the rule of `isTargetOnScreen` for End on a calibrated source whose probe gives no
 * extent in ticks (`planEndSeek`). End then seeks on the approximate clock, so no PTS names its
 * target. The presented frame is also not the value to compare: the last frame
 * starts one frame interval before the end, so its time never equals the target. The plan
 * therefore compares the position of the element, `approximateBrowserTimeSeconds`. It is on
 * the axis of the target, seconds from the start of the source, and the `seeked` handler of
 * the preview updates it when a seek completes. `seekApproximate` can clamp the target to the
 * duration of the element, and the plan does not repeat that clamp. When the clamp moves the
 * target by the tolerance or more, End seeks again, as it did before this rule.
 *
 * The tolerance is half a nominal frame interval. A position nearer than that to the target
 * is nearer to it than to any other nominal frame position, so the seek would show the frame
 * already on screen. A position one frame before the end is outside it, and End still moves
 * there. Without a nominal frame rate no interval is known, and the tolerance is
 * `NOMINAL_STEP_EDGE_TOLERANCE_SECONDS`. The nominal step uses the same value to compare a
 * clamp target with the position that the element reads back after a seek to it. After End,
 * the two values differ only by the rounding of one instant, and the value is far below the
 * frame interval of any real source.
 *
 * During playback the rule never applies. The approximate clock is then a `timeupdate` sample
 * that lags the element, and the seek of End also stops the playback.
 */
function isElementAtEnd(
  playback: ShortcutSnapshot["playback"],
  probe: ShortcutProbe,
  endSeconds: number,
): boolean {
  const position = playback.approximateBrowserTimeSeconds;
  if (
    playback.calibrationStatus !== "ready" ||
    playback.presentedFrame === null ||
    playback.seekTargetSeconds !== null ||
    playback.isPlaying ||
    position === null
  ) {
    return false;
  }
  const rate = getNominalFrameRate(probe);
  const tolerance =
    rate === null ? NOMINAL_STEP_EDGE_TOLERANCE_SECONDS : rate.d / (2 * rate.n);
  return Math.abs(position - endSeconds) < tolerance;
}

/**
 * The seek to one stored boundary PTS, or null when the seek must not run.
 *
 * `seekToPts` reports a failed seek on a source that cannot calibrate, so the plan does nothing
 * there, and an uncalibrated source never shows that error. While the calibration is open,
 * the store defers the seek until the first frame callback takes the anchor, and then runs it
 * on the calibrated mapping (ADR 022), so the plan asks for it then too. The latest request
 * then wins, also over the frame steps before it. A target that is already on screen gives no
 * seek, except in an audio source (`isAlreadyThere`). While the calibration is open no frame is on
 * screen yet.
 *
 * Go to In, Go to Out and a click on the edge of a timeline segment use this one rule, so the
 * key and the edge seek under the same condition (ADR 026).
 *
 * @param playback The playback state of the snapshot.
 * @param hasActiveSource True while media is open and its element is attached and ready.
 * @param target The stored boundary PTS, or null when there is none.
 * @param probe The probe of the open media, or null while no media is open.
 */
export function planBoundarySeek(
  playback: BoundarySeekPlayback,
  hasActiveSource: boolean,
  target: Pts | null,
  probe: Pick<ShortcutProbe, "audioOnly"> | null,
): ShortcutCommand | null {
  if (!hasActiveSource || playback.calibrationStatus === "unavailable") {
    return null;
  }
  if (target === null || !isPtsString(target)) {
    return null;
  }
  // Already there: I then Shift+I, or O then Shift+O, moves nothing and keeps the frame.
  if (isAlreadyThere(playback, target, probe)) {
    return null;
  }
  return { kind: "seekToPts", pts: target };
}

/**
 * The end of the source on the ruler, in seconds from its start, or null when the extent is
 * indeterminate. It is the extent rule of the timeline, with the same inputs (ADR 007).
 */
export function sourceEndSeconds(
  playback: Pick<ShortcutSnapshot["playback"], "runtimeBrowserDurationSeconds">,
  probe: ShortcutProbe,
): number | null {
  return getTimelineDurationSeconds({
    videoDurationTicks: probe.videoDurationTicks,
    videoTimeBase: probe.videoTimeBase,
    approximateDurationSeconds: probe.approximateDurationSeconds,
    runtimeBrowserDuration: playback.runtimeBrowserDurationSeconds,
  });
}

/**
 * The last video frame of the extent, the target of End on a calibrated source (ADR 026), or the last step
 * of an audio source or of a sequence of several audio clips (ADR 109).
 */
interface LastFrameTarget {
  /**
   * Ticks from videoStartPts to the last tick of the extent: videoDurationTicks - 1. On a sequence of
   * several audio clips, the ticks to the start of the last step.
   */
  readonly ticks: bigint;
  /** The PTS that `ticks` gives. */
  readonly pts: Pts;
  /**
   * The ADR 028 index of the last nominal frame of the extent on the frame grid
   * (`hasExactFrameGrid`, `lastFrameIndexOfExtent`), or the last step of one audio source
   * (`lastAudioStep`). Null off the grid, for the extent of a video no longer than the frame boundary
   * margin, or for an index past the safe integers.
   */
  readonly frameIndex: bigint | null;
}

/**
 * The last video frame of the source, or null when the probe does not name it: it needs a valid
 * videoStartPts, a positive videoDurationTicks and a valid video time base.
 *
 * `videoDurationTicks` is the reported extent (ADR 002), so its last tick is the last position
 * that the extent covers. The browser shows the frame that holds that tick, the frame with the
 * latest start at or before it, which is the last frame of the extent. On the frame grid the
 * frames are known: the last frame is the last nominal frame that starts inside the extent by
 * more than the frame boundary margin (`lastFrameIndexOfExtent`), also when it is shorter than
 * an interval. A seek to that index, the display target and the timecode of the frame that
 * arrives then name one frame (ADR 022, ADR 028). The frame that holds the last tick by the frame
 * boundary margin can be one frame too late: a container rounds the end of the extent as it
 * rounds each PTS.
 *
 * @param steps The steps of a sequence of several audio clips, or null for every other timeline.
 */
function lastFrameTarget(
  probe: ShortcutProbe,
  steps: SequenceAudioSteps | null,
): LastFrameTarget | null {
  const { videoStartPts, videoDurationTicks, videoTimeBase } = probe;
  if (
    !isPtsString(videoStartPts) ||
    !isTickCountString(videoDurationTicks) ||
    !isPositiveRational(videoTimeBase)
  ) {
    return null;
  }
  const duration = BigInt(videoDurationTicks);
  const ticks = steps?.last ?? duration - 1n;
  const pts = BigInt(videoStartPts) + ticks;
  if (ticks < 0n || pts > I64_MAX) {
    return null;
  }
  const rate = getNominalFrameRate(probe);
  const index =
    rate !== null && hasExactFrameGrid(probe)
      ? (lastAudioStep(probe) ?? lastFrameIndexOfExtent(duration, videoTimeBase, rate))
      : null;
  // An index past the safe integers cannot reach seekToFrameIndex, so the tick goes by PTS.
  const frameIndex =
    index !== null && index <= BigInt(Number.MAX_SAFE_INTEGER) ? index : null;
  return { ticks, pts: pts.toString() as Pts, frameIndex };
}

/**
 * True when the last frame is already on screen, with no seek pending and no playback: the
 * no-op of End (ADR 026). It is the rule of `isTargetOnScreen`, and it compares exact values.
 *
 * - On the frame grid, the frame on screen is the last frame when its ADR 028 index is the index
 *   of the last frame. The index of a real frame is exact on the grid (ADR 022).
 * - Off the grid, no frame boundary is known. The frame on screen is the last frame when it
 *   starts at the last tick. A last frame that starts earlier is found by the store instead, from
 *   the position of the element (`extentEnd`), which this snapshot does not carry on the
 *   calibrated axis.
 *
 * A frame after that index or that tick also counts. The source then has a frame that the
 * reported extent leaves out, and End never moves back from it.
 *
 * During playback the rule does not apply: the frame on screen changes before the seek could
 * run, and the seek of End also stops the playback. On the grid the store then only pauses while
 * the element is still inside the last frame (`seekToFrameIndex`). In an audio source, End always
 * seeks (`isAlreadyThere`).
 */
function isLastFrameOnScreen(
  playback: ShortcutSnapshot["playback"],
  probe: ShortcutProbe,
  last: LastFrameTarget,
): boolean {
  const frame = playback.presentedFrame;
  if (
    probe.audioOnly === true ||
    playback.calibrationStatus !== "ready" ||
    frame === null ||
    playback.seekTargetSeconds !== null ||
    playback.isPlaying ||
    !isPtsString(frame.inferredSourcePts) ||
    !isPtsString(probe.videoStartPts)
  ) {
    return false;
  }
  const ticks = BigInt(frame.inferredSourcePts) - BigInt(probe.videoStartPts);
  if (last.frameIndex === null) {
    return ticks >= last.ticks;
  }
  const rate = getNominalFrameRate(probe);
  const index =
    rate === null
      ? null
      : frameIndexOfTicks(ticks, probe.videoTimeBase, rate, probe.videoTimeBase);
  return index !== null && index >= last.frameIndex;
}

/** A command that End plans. */
export type EndSeekCommand = Extract<
  ShortcutCommand,
  { readonly kind: "seekToFrameIndex" | "seekToPts" | "seekApproximate" }
>;

/**
 * The seek of End (ADR 026), or null when End must not seek.
 *
 * While the calibration holds or is still open, and the probe names the last video frame
 * (`lastFrameTarget`), End goes to that frame exactly:
 *
 * - On the frame grid, `seekToFrameIndex` of its index. The element seeks to the middle of the
 *   frame, and the playhead shows its nominal start, so the playhead does not move when the frame
 *   arrives (ADR 022).
 * - Off the grid, or on it when the grid gives no index (`LastFrameTarget.frameIndex`),
 *   `seekToPts` of the last tick, which the browser shows as the frame that holds it, with
 *   `extentEnd` for the no-op that only the store can test.
 * - In an audio source, a seek to the PTS of the last step (ADR 109): `seekToFrameIndex` for one source,
 *   and `seekToPts` for a sequence of several clips.
 *
 * Both count from the calibrated first frame, so an audio track that starts before the video
 * does not move the target. While the calibration is open, the store defers the call until the
 * anchor and then runs it on the calibrated mapping (ADR 022): `seekToFrameIndex` as a seek to
 * the first frame followed by that many steps, and `seekToPts` as the same seek. When the
 * calibration fails instead, the store runs the request on the approximate clock.
 *
 * Without a calibration, or when the probe does not name the last frame, End goes to the end of
 * the ruler (`sourceEndSeconds`) on the approximate clock. This is the seek that a press at the
 * right end of the ruler makes on the approximate clock, and `seekApproximate` clamps it to the
 * duration of the element. An indeterminate extent has no end to go to, as it has no
 * click-to-seek. While the calibration is open, the store defers that seek until the anchor, and
 * then runs it on the approximate clock too (APPROXIMATE_SHORTCUT_SEEK_OPTIONS, ADR 022).
 *
 * A typed time at or after the end uses the same seek (`planTimecodeEntrySeek`).
 *
 * @param playback The playback state of the snapshot.
 * @param hasActiveSource True while media is open and its element is attached and ready.
 * @param probe The probe of the open media, or null while no media is open.
 * @param steps The steps of a sequence of several audio clips, or null for every other timeline.
 */
export function planEndSeek(
  playback: ShortcutSnapshot["playback"],
  hasActiveSource: boolean,
  probe: ShortcutProbe | null,
  steps: SequenceAudioSteps | null,
): EndSeekCommand | null {
  if (!hasActiveSource || probe === null) {
    return null;
  }
  const last =
    playback.calibrationStatus === "unavailable" ? null : lastFrameTarget(probe, steps);
  if (last !== null) {
    // Already there: End, End moves nothing and keeps the frame for Mark Out.
    if (isLastFrameOnScreen(playback, probe, last)) {
      return null;
    }
    return last.frameIndex !== null
      ? { kind: "seekToFrameIndex", frameIndex: Number(last.frameIndex) }
      : steps === null
        ? { kind: "seekToPts", pts: last.pts, options: EXTENT_END_SEEK_OPTIONS }
        : { kind: "seekToPts", pts: last.pts };
  }
  const endSeconds = sourceEndSeconds(playback, probe);
  if (endSeconds === null) {
    return null;
  }
  // Already there: End, End moves nothing and keeps the frame for Mark Out.
  if (isElementAtEnd(playback, probe, endSeconds)) {
    return null;
  }
  return { kind: "seekApproximate", seconds: endSeconds };
}

/**
 * The seek of Home (ADR 026), or null when Home must not seek.
 *
 * A calibrated source goes to the frame that `videoStartPts` names. So does a source whose
 * calibration is still open: the store defers the seek until the anchor, and then drops it,
 * because the anchor is that frame and it is on screen (ADR 022). Home still replaces the frame
 * steps before it, so the latest request wins. A source that cannot calibrate goes to time zero
 * on the approximate clock, because `seekToPts` would report a failed seek there (ADR 026).
 *
 * A time jump to a target before the start uses the same seek (`planTimeJump`).
 *
 * @param playback The playback state of the snapshot.
 * @param hasActiveSource True while media is open and its element is attached and ready.
 * @param probe The probe of the open media, or null while no media is open.
 */
export function planStartSeek(
  playback: BoundarySeekPlayback,
  hasActiveSource: boolean,
  probe: ShortcutProbe | null,
): ShortcutCommand | null {
  if (!hasActiveSource || probe === null) {
    return null;
  }
  if (
    playback.calibrationStatus !== "unavailable" &&
    probe.videoStartPts !== null &&
    isPtsString(probe.videoStartPts)
  ) {
    // Already there: Home, Home moves nothing and keeps the frame for Mark In.
    if (isAlreadyThere(playback, probe.videoStartPts, probe)) {
      return null;
    }
    return { kind: "seekToPts", pts: probe.videoStartPts };
  }
  return { kind: "seekApproximate", seconds: 0 };
}

/**
 * Gives the seek of Home or End the option of a time jump, `keepPlaying`, so a jump past an end
 * goes where Home or End goes and plays on from there, as every other jump does. The target and
 * the no-op of Home and End do not change. A seek on the approximate clock keeps the options of
 * Home and End too (APPROXIMATE_SHORTCUT_SEEK_OPTIONS).
 */
function keepPlayingOf(command: ShortcutCommand | null): ShortcutCommand | null {
  switch (command?.kind) {
    case "seekToPts":
      return { ...command, options: { ...command.options, ...TIME_JUMP_SEEK_OPTIONS } };
    case "seekToFrameIndex":
      return { ...command, options: TIME_JUMP_SEEK_OPTIONS };
    case "seekApproximate":
      return {
        ...command,
        options: { ...APPROXIMATE_SHORTCUT_SEEK_OPTIONS, ...TIME_JUMP_SEEK_OPTIONS },
      };
    default:
      return command ?? null;
  }
}

/** The steps of a sequence of several audio clips, or null for every other timeline (ADR 109). */
function stepsOf({ timeline, media }: ShortcutSnapshot): SequenceAudioSteps | null {
  return sequenceAudioSteps(timeline.virtual, media ?? {});
}

/**
 * The call of a time jump of `seconds` (`planTimeJump`), or null when it must not act. A target
 * before the start goes where Home goes, and a target at or after the end goes where End goes,
 * with the no-op of each, and every seek keeps the playback running.
 */
function planTimeJumpCommand(
  seconds: number,
  snapshot: ShortcutSnapshot,
  hasActiveSource: boolean,
): ShortcutCommand | null {
  const steps = stepsOf(snapshot);
  const plan = planTimeJump(seconds, { ...snapshot, steps });
  switch (plan?.kind) {
    case undefined:
      return null;
    case "start":
      return keepPlayingOf(
        planStartSeek(snapshot.playback, hasActiveSource, snapshot.probe),
      );
    case "end":
      return keepPlayingOf(
        planEndSeek(snapshot.playback, hasActiveSource, snapshot.probe, steps),
      );
    default:
      return plan;
  }
}

/**
 * The PTS of the named segment that Go to In (`inPts`) or Go to Out (`outPts`) seeks to.
 *
 * With no current segment, Go to In goes to the pending In mark. The two never hold a value
 * together (ADR 007), so the order of the two tests does not decide anything. Go to Out has
 * no pending counterpart.
 */
function planSegmentBoundarySeek(
  snapshot: ShortcutSnapshot,
  hasActiveSource: boolean,
  boundary: "inPts" | "outPts",
): ShortcutCommand | null {
  const current = currentSegmentOf(snapshot.timeline);
  let target: Pts | null;
  if (current !== null) {
    target = current.segment[boundary];
  } else {
    target = boundary === "inPts" ? snapshot.timeline.pendingInPts : null;
  }
  return planBoundarySeek(snapshot.playback, hasActiveSource, target, snapshot.probe);
}

/**
 * The segment that Play Segment plays (ADR 026), or null when there is none.
 *
 * - The current segment, the one the user selected (ADR 007). The segment under the frame on
 *   screen does not replace a current segment that cannot play.
 * - With no current segment, the segment that holds the frame on screen, half open (ADR 002):
 *   the PTS of `presentedFrame`, the frame the browser confirmed (ADR 003). A pending seek
 *   clears that frame, so no segment is found until the frame arrives. Where segments overlap,
 *   no segment is found (`findSegmentAtPts`).
 *
 * The segment must hold a frame of the source (`canPlaySegment`), the rule of the store.
 *
 * A program play starts at this segment when it is in the program (ADR 074).
 */
export function segmentToPlay(
  snapshot: {
    readonly timeline: Pick<
      ShortcutSnapshot["timeline"],
      "segments" | "sourceId" | "currentSegmentId"
    >;
    readonly playback: Pick<ShortcutSnapshot["playback"], "presentedFrame">;
  },
  probe: ShortcutProbe,
): Segment | null {
  const { timeline, playback } = snapshot;
  const current = currentSegmentOf(timeline);
  let segment: Segment | null;
  if (current !== null) {
    segment = current.segment;
  } else if (playback.presentedFrame !== null) {
    segment =
      findSegmentAtPts(
        timeline.segments,
        timeline.sourceId,
        playback.presentedFrame.inferredSourcePts,
      )?.segment ?? null;
  } else {
    segment = null;
  }
  return segment !== null && canPlaySegment(probe, segment.inPts, segment.outPts)
    ? segment
    : null;
}

/**
 * The call of Play Segment (ADR 026), or null when it must not act.
 *
 * A second press while a segment plays toward its stop pauses, as Space does, and the pause
 * clears the stop point. The stop point of a part of a program play is not such a stop: while a
 * run exists, the action plans a new segment playback, as with no run (ADR 074). Otherwise the
 * action needs an active source and a ready calibration: the stop reads the exact PTS of each
 * presented frame, which only a ready calibration gives (ADR 003). While the calibration is
 * open, the store defers every seek until the anchor (ADR 022), and play drops a deferred seek,
 * so a segment playback cannot start then. With an unavailable calibration no presented frame
 * has a PTS. The action is not available in either state. No control shows the action yet, so
 * no disabled reason is shown for it.
 */
function planPlaySegment(
  snapshot: ShortcutSnapshot,
  hasActiveSource: boolean,
): ShortcutCommand | null {
  const { probe, playback } = snapshot;
  // A stalled preview element does not play again (decodeStall).
  if (!hasActiveSource || probe === null || isDecodeStalled(playback)) {
    return null;
  }
  if (playback.playbackStop?.phase === "playing" && playback.programRun == null) {
    return { kind: "pause" };
  }
  if (playback.calibrationStatus !== "ready") {
    return null;
  }
  const segment = segmentToPlay(snapshot, probe);
  return segment === null
    ? null
    : { kind: "playSegment", inPts: segment.inPts, outPts: segment.outPts };
}

/**
 * The decode stall of the element on screen, as the plan of a program play reads it: the source
 * of that element, or null when no clip names it. Null for no stall.
 */
export type ProgramPlayStall = { readonly sourceId: string | null } | null;

/**
 * The stall of the element on screen for `planProgramParts`: the source of the attached clip,
 * or of the one clip of the sequence when no clip is named as attached. Null with no stall.
 */
export function programPlayStallOf(
  timeline: Pick<TimelineState, "clips"> & {
    readonly attachedClipId?: string | null;
  },
  isDecodeStalled: boolean,
): ProgramPlayStall {
  if (!isDecodeStalled) {
    return null;
  }
  const clip =
    timeline.clips.find((entry) => entry.id === timeline.attachedClipId) ??
    (timeline.clips.length === 1 ? timeline.clips[0] : undefined);
  return { sourceId: clip?.sourceId ?? null };
}

/** The facts that the plan of Play Program and Play Joins reads (`planProgramParts`). */
export interface ProgramPlayFacts {
  /** True while media is open and its element on screen is attached and ready. */
  readonly hasActiveSource: boolean;
  /** The decode stall of the element on screen (`programPlayStallOf`). */
  readonly stall: ProgramPlayStall;
  /** True while a drag trims a segment edge (TRIM_LOCKED_ACTIONS). */
  readonly isTrimDragging: boolean;
  /**
   * True while a pointer holds a gesture that seeks: the gesture of the timeline, or a held
   * frame step button (`pointerSeekHold`, POINTER_SEEK_LOCKED_ACTIONS).
   */
  readonly isPointerSeekHeld: boolean;
  readonly timeline: ExportSegmentsInput;
  /** The media of every source of the session, or undefined for none. */
  readonly media: MediaBySource | undefined;
  /**
   * The current segment of ADR 074: the segment that Play Segment would play
   * (`segmentToPlay`), or null.
   */
  readonly currentSegmentId: string | null;
}

/**
 * The list of the parts of Play Program (`program`) or Play Joins (`joins`), or null when the
 * action is not available (ADR 074).
 *
 * The action needs a clip on screen whose element is attached, as each transport action, no
 * drag that trims a segment edge, no pointer that holds a seek gesture, and a list with one or
 * more parts (`buildProgramParts`). So Play Joins needs a program with two or more segments.
 * The clip of the first part can be another clip: it then loads. A decode stall of the element
 * on screen blocks the action only when the first part is on the source of that element, or
 * when no clip names that source: the store does not play a stalled element again, and a part
 * on another source loads a new element (ADR 039). The window keyboard layer refuses the
 * action while a dialog is open, and the Play Program button reads the same rule
 * (`planControlCommand`).
 */
export function planProgramParts(
  action: ProgramAction,
  facts: ProgramPlayFacts,
): readonly ProgramPart[] | null {
  if (
    !facts.hasActiveSource ||
    facts.isTrimDragging ||
    facts.isPointerSeekHeld ||
    facts.media === undefined
  ) {
    return null;
  }
  const parts = buildProgramParts(
    action,
    facts.timeline,
    facts.media,
    facts.currentSegmentId,
  );
  const first = parts[0];
  if (first === undefined) {
    return null;
  }
  if (
    facts.stall !== null &&
    (facts.stall.sourceId === null || facts.stall.sourceId === first.sourceId)
  ) {
    return null;
  }
  return parts;
}

/**
 * True when Play Program or Play Joins is available (`planProgramParts`). The Play Program
 * button is enabled while this is true, or while a run exists.
 */
export function isProgramPlayAvailable(facts: ProgramPlayFacts): boolean {
  return (
    planProgramParts("program", facts) !== null ||
    planProgramParts("joins", facts) !== null
  );
}

/**
 * The call of Finish Segment, or null when it must do nothing now.
 *
 * The plan is the rule that the Finish button also reads (`planFinishSegment`), and a null plan
 * is the condition of both. With a pending In mark, the press completes a segment at the frame
 * on screen, drops the mark when no segment can end there, and is unavailable while no frame is
 * on screen.
 */
function planFinishSegmentCommand(
  snapshot: ShortcutSnapshot,
  hasActiveSource: boolean,
): ShortcutCommand | null {
  const { playback, timeline } = snapshot;
  const plan = planFinishSegment(
    playback.calibrationStatus,
    playback.presentedFrame,
    timeline.pendingInPts,
    hasActiveSource,
    getCurrentSegmentTarget(currentSegmentOf(timeline)),
    selectedSegmentCountOf(timeline),
  );
  switch (plan?.kind) {
    case undefined:
      return null;
    case "end":
      return { kind: "finishSegment", outPts: null };
    case "complete":
      return { kind: "finishSegment", outPts: plan.outPts };
  }
}

/**
 * Returns the store call that the action makes now, or null when its condition is false.
 *
 * @param press The key press, or undefined for a single press. Only the frame steps read it.
 */
export function planShortcutCommand(
  action: ShortcutAction,
  snapshot: ShortcutSnapshot,
  press?: ShortcutPress,
): ShortcutCommand | null {
  const { probe, playback, timeline, viewport } = snapshot;
  const hasMedia = probe !== null;
  const hasActiveSource = isSourceActive(
    hasMedia,
    playback.isAttached,
    playback.isReady,
  );
  // The frame steps need the rate of the attached clip, not one rate of the whole sequence.
  const hasStepRate = hasNominalFrameRate(
    snapshot.attachedProbe === undefined ? probe : snapshot.attachedProbe,
  );

  if (snapshot.isTrimDragging === true && TRIM_LOCKED_ACTIONS.has(action)) {
    return null;
  }
  if (snapshot.isTrimArmed === true && EDGE_PRESS_LOCKED_ACTIONS.has(action)) {
    return null;
  }
  if (snapshot.isPointerSeekHeld === true && POINTER_SEEK_LOCKED_ACTIONS.has(action)) {
    return null;
  }

  switch (action) {
    case "togglePlayback":
      return canTogglePlayback(hasActiveSource, isDecodeStalled(playback))
        ? { kind: "togglePlayback" }
        : null;

    case "playSegment":
      return planPlaySegment(snapshot, hasActiveSource);

    case "playProgram":
    case "playJoins": {
      const programAction: ProgramAction =
        action === "playProgram" ? "program" : "joins";
      const parts = planProgramParts(programAction, {
        hasActiveSource,
        stall: programPlayStallOf(timeline, isDecodeStalled(playback)),
        isTrimDragging: snapshot.isTrimDragging === true,
        isPointerSeekHeld: snapshot.isPointerSeekHeld === true,
        timeline,
        media: snapshot.media,
        currentSegmentId:
          probe === null ? null : (segmentToPlay(snapshot, probe)?.id ?? null),
      });
      return parts === null
        ? null
        : { kind: "playProgram", action: programAction, parts };
    }

    case "stepBackOneFrame":
    case "stepForwardOneFrame":
    case "stepBackTenFrames":
    case "stepForwardTenFrames": {
      if (!canStepFrames(hasActiveSource, hasStepRate, isDecodeStalled(playback))) {
        return null;
      }
      const size =
        action === "stepBackTenFrames" || action === "stepForwardTenFrames"
          ? LARGE_FRAME_STEP
          : 1;
      const sign =
        action === "stepBackOneFrame" || action === "stepBackTenFrames" ? -1 : 1;
      // One request with all the frame intervals, never one request for each frame: ADR 019
      // then sounds one cue for the step. A key repeat is a held step, whose backward cue is
      // silent (FrameStepOptions).
      return { kind: "seekNominal", frames: sign * size, held: press?.repeat === true };
    }

    case "stepOrJumpBack":
    case "stepOrJumpForward": {
      // The arrow with no modifier. While the video plays it jumps, as in a media player, and a
      // frame step there would only stop the playback. While the video is paused it steps one
      // frame, the same step as `,` and `.`. When no frame step can run (no nominal frame rate
      // of the attached clip, or a decode stall), it jumps, so the key still moves the playhead,
      // and the seek of the jump also loads a stalled preview again.
      const sign = action === "stepOrJumpBack" ? -1 : 1;
      if (
        !playback.isPlaying &&
        canStepFrames(hasActiveSource, hasStepRate, isDecodeStalled(playback))
      ) {
        return { kind: "seekNominal", frames: sign, held: press?.repeat === true };
      }
      return planTimeJumpCommand(
        sign * PLAYING_ARROW_JUMP_SECONDS,
        snapshot,
        hasActiveSource,
      );
    }

    case "jumpBackOneSecond":
    case "jumpForwardOneSecond":
    case "jumpBackThirtySeconds":
    case "jumpForwardThirtySeconds":
      return planTimeJumpCommand(TIME_JUMP_SECONDS[action], snapshot, hasActiveSource);

    case "goToPreviousEditPoint":
    case "goToNextEditPoint":
      // A seek to a stored boundary PTS, as Go to In and Go to Out make, under the same
      // condition: it needs a calibration, and it pauses the playback.
      return planBoundarySeek(
        playback,
        hasActiveSource,
        findEditPoint(action === "goToPreviousEditPoint" ? "previous" : "next", {
          ...snapshot,
          steps: stepsOf(snapshot),
        }),
        probe,
      );

    case "goToStart":
      return planStartSeek(playback, hasActiveSource, probe);

    case "goToEnd":
      return planEndSeek(playback, hasActiveSource, probe, stepsOf(snapshot));

    case "markIn": {
      // The same predicate as the Mark In button, and the same PTS: the frame that the browser
      // confirmed (ADR 003, ADR 022). A pending seek clears `presentedFrame`, so a key press
      // during it does nothing.
      const frame = playback.presentedFrame;
      const target = getCurrentSegmentTarget(currentSegmentOf(timeline));
      if (
        frame === null ||
        !canMarkIn(playback.calibrationStatus, frame, hasActiveSource, target)
      ) {
        return null;
      }
      return { kind: "markIn", pts: frame.inferredSourcePts };
    }

    case "markOut": {
      const frame = playback.presentedFrame;
      const target = getCurrentSegmentTarget(currentSegmentOf(timeline));
      if (
        frame === null ||
        !canMarkOut(
          playback.calibrationStatus,
          frame,
          timeline.pendingInPts,
          hasActiveSource,
          target,
        )
      ) {
        return null;
      }
      return { kind: "markOut", pts: frame.inferredSourcePts };
    }

    case "goToSegmentIn":
      return planSegmentBoundarySeek(snapshot, hasActiveSource, "inPts");

    case "goToSegmentOut":
      // `outPts` is the first frame after the half-open segment (ADR 002). It is also the
      // frame at which the user pressed Mark Out, so a mark and a return to it show one frame.
      return planSegmentBoundarySeek(snapshot, hasActiveSource, "outPts");

    case "renameSegment": {
      // Rename opens the dialog for the live current segment (ADR 065), with the trim locks
      // above. It reads no time, so it does not read the preview: while the preview loads the
      // next clip of a sequence, the segment stays current and the action stays available.
      const current = currentSegmentOf(timeline);
      return current === null
        ? null
        : { kind: "renameSegment", segmentId: current.segment.id };
    }

    case "exportOrder":
      // Export Order opens its dialog while the export has two or more segments (ADR 066), with
      // the trim locks above. It reads no frame and no time, so it does not read the preview,
      // and it names no segment, so it needs no current segment.
      return canOpenExportOrder(selectExportSegmentCount(timeline))
        ? { kind: "exportOrder" }
        : null;

    case "deleteSegment":
      // Delete removes every selected segment (ADR 045).
      return canDeleteSegment(hasActiveSource, selectedSegmentCountOf(timeline))
        ? { kind: "deleteSegment" }
        : null;

    case "selectAllSegments":
      return canSelectAllSegments(
        hasActiveSource,
        selectActiveSourceSegmentCount(timeline),
      )
        ? { kind: "selectAllSegments" }
        : null;

    case "finishSegment":
      // While a drag trims a segment edge, Escape cancels the trim (ADR 030). The layer
      // still owns the key press under its own rules, so this is the one path of the key,
      // and it never also finishes the segment that the trim selected.
      if (snapshot.isTrimDragging === true) {
        return { kind: "cancelTrim" };
      }
      return planFinishSegmentCommand(snapshot, hasActiveSource);

    case "undo":
      // Also on a sequence with no clip, as after Clear Timeline (ADR 072), and for the edit of a
      // subtitle while no preview is ready (ADR 095).
      return canUndoEdit(
        hasActiveSource,
        timeline.clips.length === 0,
        timeline.nextUndo,
      )
        ? { kind: "undo" }
        : null;

    case "redo":
      return canRedoEdit(
        hasActiveSource,
        timeline.clips.length === 0,
        timeline.nextRedo,
      )
        ? { kind: "redo" }
        : null;

    case "openMedia":
      // The Open action (ADR 072) has no condition. The quit guard decides what its files do.
      return { kind: "openMedia" };

    case "saveProject":
    case "saveProjectAs":
      // ADR 072. A sequence with a clip, with the trim locks above. A save reads no frame and no
      // time, so it does not read the preview.
      return canSaveProject(timeline.clips.length)
        ? { kind: "saveProject", mode: action === "saveProject" ? "save" : "saveAs" }
        : null;

    case "openAutosaves":
      // The Autosaves dialog (ADR 089) has the conditions of the Open action: none here. The
      // dialog does not open while the quit guard takes no request (`autosavesDialog.open`).
      return { kind: "openAutosaves" };

    case "export":
      return canExportMedia(hasMedia) ? { kind: "export" } : null;

    case "saveSubtitles":
      // ADR 091: Save Subtitles has no condition here. The dialog does not open on a platform that
      // recognizes no speech (ADR 092), and while no video on the timeline has a result with a cue
      // (`saveSubtitlesDialog.open`), because the native File menu keeps its item enabled
      // (ADR 026).
      return { kind: "saveSubtitles" };

    case "exportSelectedSegments": {
      // ADR 067. The condition of Export, the selected segments, and no import, with the trim
      // locks above. It reads no frame and no time, so it does not read the preview.
      const segmentIds = findSelectedSegments(
        timeline.segments,
        timeline.selectedSegmentIds,
        timeline.sourceId,
      ).map(({ segment }) => segment.id);
      return canExportSelectedSegments(
        hasMedia,
        segmentIds.length,
        snapshot.isImporting === true,
      )
        ? { kind: "exportSelectedSegments", segmentIds }
        : null;
    }

    case "exportFrame": {
      // ADR 069. The plan reads the playback store of the attached element, and records the
      // facts of the action at once. The locks above already refused a drag and an armed edge
      // press. The plan reads both again, for the button.
      if (snapshot.frameExport === undefined) {
        return null;
      }
      const facts = planFrameExport(snapshot.frameExport, {
        isTrimDragging: snapshot.isTrimDragging === true,
        isTrimArmed: snapshot.isTrimArmed === true,
      });
      return facts === null ? null : { kind: "exportFrame", facts };
    }

    case "openSettings":
      // The settings button of the status bar has no condition.
      return { kind: "openSettings" };

    // The zoom buttons of the timeline carry the same conditions. At a limit the key press is
    // owned and does nothing, so a held key that reaches the limit stops there.
    case "zoomIn":
      return canZoomTimelineIn(hasMedia, viewport.zoom, viewport.maxZoom)
        ? { kind: "zoomIn" }
        : null;

    case "zoomOut":
      return canZoomTimelineOut(hasMedia, viewport.zoom) ? { kind: "zoomOut" } : null;

    case "zoomToFit":
      return canFitTimeline(hasMedia, viewport.zoom) ? { kind: "zoomToFit" } : null;
  }
}

/**
 * Returns the store call of an action that a control of the page runs, such as the Export Order
 * button of the segment summary (ADR 066), or null when it runs nothing.
 *
 * The control does nothing while an overlay of the page owns the commands: a dialog, a menu or
 * a list box, or a native context menu, also while that menu is still being built and shows
 * nothing yet (`isPageOverlayOpen`). The window keyboard layer (`isShortcutSuppressed`) and the
 * command items of the macOS menu (`planNativeMenuCommand`) read the same test, so the key and
 * the control act under the same conditions (ADR 021).
 *
 * @param isOverlayOpen The value of `isPageOverlayOpen`, read when the control runs.
 */
export function planControlCommand(
  action: ShortcutAction,
  isOverlayOpen: boolean,
  snapshot: ShortcutSnapshot,
): ShortcutCommand | null {
  return isOverlayOpen ? null : planShortcutCommand(action, snapshot);
}

/**
 * Returns the store call of an item of a menu of the page, such as Save in the File menu of the
 * title bar (ADR 072), or null when it runs nothing. The menu reads this when the user selects
 * the item.
 *
 * It is the plan of the key (`planShortcutCommand`), with its conditions and its trim locks
 * (`TRIM_LOCKED_ACTIONS`, `EDGE_PRESS_LOCKED_ACTIONS`). It has no test for an open overlay,
 * because the open menu is itself an overlay of the page (`planControlCommand`).
 */
export function planMenuItemCommand(
  action: ShortcutAction,
  snapshot: ShortcutSnapshot,
): ShortcutCommand | null {
  return planShortcutCommand(action, snapshot);
}

/**
 * True when an item of a menu of the page can run now: its plan (`planMenuItemCommand`) is not
 * null. The menu shows an item disabled while this is false, so a trim lock shows too.
 */
export function isMenuItemAvailable(
  action: ShortcutAction,
  snapshot: ShortcutSnapshot,
): boolean {
  return planMenuItemCommand(action, snapshot) !== null;
}
