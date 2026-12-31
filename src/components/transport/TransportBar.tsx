import { useId, useMemo, useState, useSyncExternalStore } from "react";
import { useTranslation } from "react-i18next";
import {
  ChevronLeft,
  ChevronRight,
  ImageDown,
  ListVideo,
  Loader2,
  Pause,
  Play,
  Redo2,
  Scissors,
  SquareCheck,
  Trash2,
  Undo2,
} from "lucide-react";
import { preventFocusOnMouseDown } from "@/components/common/preventFocusOnMouseDown";
import { ShortcutTooltipContent } from "@/components/common/ShortcutTooltipContent";
import { useShortcutLabels } from "@/components/common/useShortcutLabels";
import { Button } from "@/components/ui/button";
import { Separator } from "@/components/ui/separator";
import { Tooltip, TooltipTrigger } from "@/components/ui/tooltip";
import {
  canDeleteSegment,
  canRedoEdit,
  canStepFrames,
  canTogglePlayback,
  canUndoEdit,
  isSourceActive,
} from "@/components/layout/actionConditions";
import { isFrameExportAvailable } from "@/components/layout/frameExportPlan";
import { segmentTrimSession } from "@/components/timeline/segmentTrimSession";
import { isPageOverlayOpen } from "@/components/layout/nativeContextMenuState";
import { pointerSeekHold } from "@/components/layout/pointerSeekHold";
import {
  isProgramPlayAvailable,
  planControlCommand,
  programPlayStallOf,
  segmentToPlay,
} from "@/components/layout/shortcutCommands";
import {
  readShortcutSnapshot,
  runShortcutCommand,
} from "@/components/layout/useKeyboardShortcuts";
import { useFrameExportStore } from "@/features/frameExport";
import { useMediaStore, type MediaStoreState } from "@/features/media";
import { hasNominalFrameRate, usePlaybackStore } from "@/features/playback";
import {
  canMarkIn,
  canMarkOut,
  canSplitCurrentSegment,
  findCurrentSegment,
  findSelectedSegments,
  getCurrentSegmentTarget,
  planFinishSegment,
  timelineStore,
  useTimelineStore,
  type TimelineStoreState,
} from "@/features/timeline";
import { cn } from "@/lib/utils";
import { AiButton } from "./AiButton";
import { FrameStepButton } from "./FrameStepButton";
import {
  isPlayProgramButtonDisabled,
  presentPlayButton,
  presentProgramRunStatus,
  pressPlayButton,
  pressPlayProgramButton,
} from "./programPlayButton";
import { MarkInIcon, MarkOutIcon } from "./markPointIcons";
import { SegmentDurationReadout } from "./SegmentDurationReadout";
import { SubtitlesButton } from "./SubtitlesButton";
import { VolumeControl } from "./VolumeControl";
import {
  presentEditDisabledReason,
  presentFinishSegmentDescription,
  presentMarkInFinishesSegment,
  presentMarkOutFinishesSegment,
  presentPlayDisabledReason,
  presentStepDisabledReason,
  settleDisabledReason,
  type EDIT_REASON_PENDING,
  type EditReasonContext,
  type FinishSegmentDescriptionKey,
  type MarkInFinishesSegmentKey,
  type MarkOutFinishesSegmentKey,
  type TransportDisabledReasonKey,
} from "./transportDisabledReason";
import {
  mediaBySourceOf,
  sequencePlayback,
  useSequenceMediaStore,
  useSequencePlaybackStore,
} from "@/features/sequence";
import { useAttachedMediaStore } from "@/features/sequence/attachedMedia";

const selectMedia = (s: MediaStoreState) => s.media;

const selectNextUndo = (s: TimelineStoreState) => s.nextUndo;
const selectNextRedo = (s: TimelineStoreState) => s.nextRedo;
const selectIsSequenceEmpty = (s: TimelineStoreState) => s.clips.length === 0;
const selectClips = (s: TimelineStoreState) => s.clips;
const selectSequenceSegments = (s: TimelineStoreState) => s.sequenceSegments;
const selectSequenceSources = (s: TimelineStoreState) => s.sequenceSources;
const selectAttachedClipId = (s: TimelineStoreState) => s.attachedClipId;
const selectMediaSources = (s: MediaStoreState) => s.sources;
const selectPendingInPts = (s: TimelineStoreState) => s.pendingInPts;
const selectSegments = (s: TimelineStoreState) => s.segments;
const selectSourceId = (s: TimelineStoreState) => s.sourceId;
const selectCurrentSegmentId = (s: TimelineStoreState) => s.currentSegmentId;
const selectSelectedSegmentIds = (s: TimelineStoreState) => s.selectedSegmentIds;
const selectMarkIn = (s: TimelineStoreState) => s.markIn;
const selectMarkOut = (s: TimelineStoreState) => s.markOut;
const selectSplit = (s: TimelineStoreState) => s.split;
const selectFinishSegment = (s: TimelineStoreState) => s.finishSegment;
const selectDeleteSelectedSegments = (s: TimelineStoreState) =>
  s.deleteSelectedSegments;
const selectUndo = (s: TimelineStoreState) => s.undo;
const selectRedo = (s: TimelineStoreState) => s.redo;

/**
 * Runs Export Frame from the button: the plan of the key on the state at click time (ADR 069).
 * The button does nothing while an overlay of the page owns the commands, as the key does not
 * (`planControlCommand`).
 */
const exportFrame = () => {
  const command = planControlCommand(
    "exportFrame",
    isPageOverlayOpen(),
    readShortcutSnapshot(),
  );
  if (command !== null) {
    runShortcutCommand(command);
  }
};

/**
 * A click on the Play button (ADR 074): it does nothing while an overlay of the page owns the
 * commands, such as a native context menu that is on its way. Otherwise it ends a program play
 * and does nothing more, so the playback stays paused, or else plays or pauses.
 */
const pressPlay = () => {
  pressPlayButton({
    isOverlayOpen: isPageOverlayOpen,
    endProgramPlay: sequencePlayback.endProgramPlay,
    togglePlayback: () => sequencePlayback.store.getState().togglePlayback(),
  });
};

/**
 * A click on the Play Program button (ADR 074). It does nothing while an overlay of the page
 * owns the commands, as the key does not, and while a pointer holds a gesture that seeks, as
 * the key does not (`pointerSeekHold`). Otherwise it ends a program play, with or without
 * Shift, or else it plans Play Program, or Play Joins with Shift, on the state at click time,
 * as the key does.
 */
const pressPlayProgram = (event: React.MouseEvent<HTMLButtonElement>) => {
  pressPlayProgramButton(event.shiftKey, {
    isOverlayOpen: isPageOverlayOpen,
    isPointerSeekHeld: pointerSeekHold.isHeld,
    endProgramPlay: sequencePlayback.endProgramPlay,
    plan: (action) =>
      planControlCommand(action, isPageOverlayOpen(), readShortcutSnapshot()),
    run: runShortcutCommand,
  });
};

/** Each glyph of the Play button: one grid cell, and the cross-fade of the two states. */
const PLAY_GLYPH_CLASS =
  "col-start-1 row-start-1 size-5 fill-current transition-[opacity,scale] duration-(--motion-fast) ease-standard motion-reduce:scale-100";
/** The glyph of the current state. */
const PLAY_GLYPH_SHOWN_CLASS = "scale-100 opacity-100";
/** The glyph of the other state. */
const PLAY_GLYPH_HIDDEN_CLASS = "scale-80 opacity-0";

// A transport button does not keep the focus after a mouse click (`preventFocusOnMouseDown`).
// The window shortcut layer takes Space from a focused button. Without this rule a user who
// pressed an edit action with the mouse and then pressed Space repeated that action instead of
// starting playback. A button reached with the Tab key still takes the focus, and Enter still
// operates it.

/**
 * Returns the reason to show for an edit control, and keeps the last one while a pending seek
 * hides the reason (`settleDisabledReason`). A frame step then leaves the reason line as it
 * was until the frame callback answers, the same window in which the dimming waits. The
 * descriptions of Mark In and Mark Out that depend on the playhead settle the same way.
 *
 * The setter runs during the render only when the value changes, which is the React pattern
 * for state derived from the previous render.
 */
function useSettledReason<
  K extends
    | TransportDisabledReasonKey
    | MarkInFinishesSegmentKey
    | MarkOutFinishesSegmentKey
    | FinishSegmentDescriptionKey,
>(presented: K | typeof EDIT_REASON_PENDING | null): K | null {
  const [shown, setShown] = useState<K | null>(null);
  const next = settleDisabledReason(shown, presented);
  if (next !== shown) {
    setShown(next);
  }
  return next;
}

export function TransportBar() {
  const { t } = useTranslation();
  const shortcutOf = useShortcutLabels();
  const media = useSequenceMediaStore(selectMedia);
  // A frame step moves on the grid of the clip on screen, so it needs the rate of that clip
  // (ADR 052). The sequence has a rate only while every clip starts on one frame grid.
  const attachedProbe = useAttachedMediaStore((s) => s.media?.probe);

  const nextUndo = useTimelineStore(selectNextUndo);
  const nextRedo = useTimelineStore(selectNextRedo);
  const isSequenceEmpty = useTimelineStore(selectIsSequenceEmpty);
  const pendingInPts = useTimelineStore(selectPendingInPts);
  const segments = useTimelineStore(selectSegments);
  const sourceId = useTimelineStore(selectSourceId);
  const currentSegmentId = useTimelineStore(selectCurrentSegmentId);
  const selectedSegmentIds = useTimelineStore(selectSelectedSegmentIds);
  const markIn = useTimelineStore(selectMarkIn);
  const markOut = useTimelineStore(selectMarkOut);
  const split = useTimelineStore(selectSplit);
  const finishSegment = useTimelineStore(selectFinishSegment);
  const deleteSelectedSegments = useTimelineStore(selectDeleteSelectedSegments);
  const undo = useTimelineStore(selectUndo);
  const redo = useTimelineStore(selectRedo);

  const hasMedia = media !== null;
  // The playback store replaces presentedFrame on every presented frame. Selecting the
  // derived booleans instead of the object keeps this tree off the frame-rate render path.
  // Every condition below is shared with the window keyboard layer (ADR 026).
  const hasActiveSource = useSequencePlaybackStore((s) =>
    isSourceActive(hasMedia, s.isAttached, s.isReady),
  );
  const isPlaying = useSequencePlaybackStore((s) => s.isPlaying);
  // A stalled preview element does not play or step again, and a seek reloads it. The notice of
  // the preview says so.
  const isDecodeStalled = useSequencePlaybackStore((s) => s.decodeStall !== null);
  const isReadStall = useSequencePlaybackStore((s) => s.decodeStall?.cause === "read");
  // The program play that runs (ADR 074). The store keeps one object for each part, so a frame
  // does not render this tree.
  const programRun = useSequencePlaybackStore((s) => s.programRun);
  const hasProgramRun = programRun !== null;

  const hasNominalRate = hasNominalFrameRate(attachedProbe);
  // The clips of a sequence are of one kind (ADR 109).
  const isAudioSource = attachedProbe?.audioOnly === true;

  // Every segment action names this target instead of guessing from the playhead.
  const currentSegment = useMemo(
    () => findCurrentSegment(segments, currentSegmentId, sourceId),
    [segments, currentSegmentId, sourceId],
  );
  // Delete removes every selected segment, and Finish clears a selection of several (ADR 045).
  const selectedSegmentCount = useMemo(
    () => findSelectedSegments(segments, selectedSegmentIds, sourceId).length,
    [segments, selectedSegmentIds, sourceId],
  );
  // Parsed once per change of the target, so the per-frame boundary tests stay cheap.
  const currentTarget = useMemo(
    () => getCurrentSegmentTarget(currentSegment),
    [currentSegment],
  );

  const isMarkInEnabled = useSequencePlaybackStore((s) =>
    canMarkIn(s.calibrationStatus, s.presentedFrame, hasActiveSource, currentTarget),
  );
  const isMarkOutEnabled = useSequencePlaybackStore((s) =>
    canMarkOut(
      s.calibrationStatus,
      s.presentedFrame,
      pendingInPts,
      hasActiveSource,
      currentTarget,
    ),
  );
  const isSplitEnabled = useSequencePlaybackStore((s) =>
    canSplitCurrentSegment(
      currentTarget,
      s.calibrationStatus,
      s.presentedFrame,
      hasActiveSource,
    ),
  );

  // The reasons read the same facts as the three conditions above. Each selector settles on a
  // key or null, so a frame that does not change the reason does not render this tree.
  const reasonContext = useMemo<EditReasonContext>(
    () => ({ hasActiveSource, pendingInPts, currentTarget, selectedSegmentCount }),
    [hasActiveSource, pendingInPts, currentTarget, selectedSegmentCount],
  );
  const markInReason = useSettledReason(
    useSequencePlaybackStore((s) =>
      presentEditDisabledReason("markIn", s, reasonContext),
    ),
  );
  const markOutReason = useSettledReason(
    useSequencePlaybackStore((s) =>
      presentEditDisabledReason("markOut", s, reasonContext),
    ),
  );
  const splitReason = useSettledReason(
    useSequencePlaybackStore((s) =>
      presentEditDisabledReason("split", s, reasonContext),
    ),
  );
  // At or after the Out of the current segment, Mark In finishes that segment and starts the
  // next one at the frame on screen. The selector settles on a key or null, as the reasons do,
  // so a frame that does not change the description does not render this tree.
  const markInFinishes = useSettledReason(
    useSequencePlaybackStore((s) => presentMarkInFinishesSegment(s, reasonContext)),
  );
  // On the Out of the current segment, Mark Out finishes that segment. A second Mark Out at
  // the frame of the first one therefore ends the segment, as Finish does.
  const markOutFinishes = useSettledReason(
    useSequencePlaybackStore((s) => presentMarkOutFinishesSegment(s, reasonContext)),
  );
  // With a pending In, Finish makes a segment that ends at the frame on screen, or discards
  // the In when that frame is at or before it. The description says which.
  const finishDescription = useSettledReason(
    useSequencePlaybackStore((s) => presentFinishSegmentDescription(s, reasonContext)),
  );
  const stepReason = presentStepDisabledReason(
    hasActiveSource,
    hasNominalRate,
    isDecodeStalled,
    isReadStall,
  );
  const playReason = presentPlayDisabledReason(
    hasActiveSource,
    isDecodeStalled,
    isReadStall,
  );
  const reasonText = (key: TransportDisabledReasonKey | null) =>
    key === null ? null : t(key);
  // While a program play exists, Play is enabled, so it shows no reason (ADR 074).
  const playReasonText = hasProgramRun ? null : reasonText(playReason);
  // Each disabled-reason element is always in the document, and its button names it in
  // `aria-describedby`, so assistive technology reads the reason on the button itself. The
  // tooltip only opens on hover or focus, and a disabled button takes neither.
  const markInReasonId = useId();
  const markInStateId = useId();
  const markOutReasonId = useId();
  const markOutStateId = useId();
  const finishStateId = useId();
  const splitReasonId = useId();
  const playReasonId = useId();

  // While an In mark waits for its Out mark, Mark In shows it in the tint of the mark colour, the
  // colour of the pending In mark on the timeline (`--timeline-mark`), so the button and the
  // mark read as one state. The button is not a toggle, so it takes no `aria-pressed`: a
  // pressed state would say that a second press clears the mark, and a second press moves it.
  // The state is a description instead, which the button names in `aria-describedby`, and the
  // second line of the tooltip when no reason takes that line. While Mark In would finish the
  // current segment, the same description says so. The two never apply together, because the
  // store never holds a pending In beside a current segment (ADR 007).
  const isInPending = hasActiveSource && pendingInPts !== null;
  const markInStateText = isInPending
    ? t("transport.state.inPending")
    : markInFinishes === null
      ? null
      : t(markInFinishes);
  const markOutStateText = markOutFinishes === null ? null : t(markOutFinishes);
  const finishStateText = finishDescription === null ? null : t(finishDescription);

  // Every key name comes from the binding table (ADR 026).
  const undoShortcut = shortcutOf("undo");
  const redoShortcut = shortcutOf("redo");
  const markInShortcut = shortcutOf("markIn");
  const markOutShortcut = shortcutOf("markOut");
  const finishSegmentShortcut = shortcutOf("finishSegment");
  const deleteSegmentShortcut = shortcutOf("deleteSegment");
  const previousStepShortcut = shortcutOf("stepBackOneFrame");
  const playShortcut = shortcutOf("togglePlayback");
  const playProgramShortcut = shortcutOf("playProgram");
  const playJoinsShortcut = shortcutOf("playJoins");
  const nextStepShortcut = shortcutOf("stepForwardOneFrame");
  const exportFrameShortcut = shortcutOf("exportFrame");

  // Export Frame reads the playback store of the attached element, whose PTS is a source PTS,
  // and the media of the attached clip (ADR 052, ADR 069). The selector settles on a boolean, so
  // a presented frame that does not change the answer does not render this tree.
  const attachedMedia = useAttachedMediaStore(selectMedia);
  const isExportingFrame = useFrameExportStore((s) => s.busy);
  // A drag or an armed press on a segment edge locks the action, as for the key (ADR 069).
  const isTrimDragging = useSyncExternalStore(
    segmentTrimSession.subscribe,
    segmentTrimSession.isDragging,
  );
  const isTrimArmed = useSyncExternalStore(
    segmentTrimSession.subscribe,
    segmentTrimSession.isPressArmed,
  );
  const canExportFrameNow = usePlaybackStore((s) =>
    isFrameExportAvailable(
      s,
      attachedMedia,
      { isTrimDragging, isTrimArmed },
      isExportingFrame,
    ),
  );
  const exportFrameStateId = useId();
  const exportFrameStateText = isExportingFrame
    ? t("transport.state.exportingFrame")
    : null;

  // Undo and Redo also work on a sequence with no clip, as after Clear Timeline (ADR 072), and for
  // the edit of a subtitle while no preview is ready (ADR 095).
  const isUndoDisabled = !canUndoEdit(hasActiveSource, isSequenceEmpty, nextUndo);
  const isRedoDisabled = !canRedoEdit(hasActiveSource, isSequenceEmpty, nextRedo);
  const isMarkInDisabled = !isMarkInEnabled;
  const isMarkOutDisabled = !isMarkOutEnabled;
  const isSplitDisabled = !isSplitEnabled;
  // Finish is available while its plan is not null (`planFinishSegment`), the condition of
  // the key too. With a pending In, no frame on screen makes it unavailable, as Mark Out is.
  const isFinishSegmentDisabled = useSequencePlaybackStore(
    (s) =>
      planFinishSegment(
        s.calibrationStatus,
        s.presentedFrame,
        pendingInPts,
        hasActiveSource,
        currentTarget,
        selectedSegmentCount,
      ) === null,
  );
  const isDeleteSegmentDisabled = !canDeleteSegment(
    hasActiveSource,
    selectedSegmentCount,
  );
  // The name of Delete gives the count only for a selection of several segments (ADR 045).
  const deleteSegmentLabel =
    selectedSegmentCount > 1
      ? t("transport.action.deleteSelectedSegmentsAria", {
          count: selectedSegmentCount,
        })
      : t("transport.action.deleteSegmentAria");
  const isStepDisabled = !canStepFrames(
    hasActiveSource,
    hasNominalRate,
    isDecodeStalled,
  );
  const canPlay = canTogglePlayback(hasActiveSource, isDecodeStalled);
  // While a program play exists, Play is available and shows Pause (ADR 074).
  const playButton = presentPlayButton(isPlaying, canPlay, hasProgramRun);
  const playLabel = playButton.showsPause
    ? t("transport.action.pause")
    : t("transport.action.play");

  // Play Program and Play Joins (ADR 074). The plan reads the program, the media of every
  // source, and the segment where the run starts: the segment that Play Segment would play. The
  // selector settles on a segment id, so a frame that does not change it does not render this
  // tree, and the list of the parts is built again only when one of its inputs changes.
  const clips = useTimelineStore(selectClips);
  const sequenceSegments = useTimelineStore(selectSequenceSegments);
  const sequenceSources = useTimelineStore(selectSequenceSources);
  const attachedClipId = useTimelineStore(selectAttachedClipId);
  // A press, a scrub or a trim on the timeline, or a held frame step button (ADR 074).
  const isPointerSeekHeld = useSyncExternalStore(
    pointerSeekHold.subscribe,
    pointerSeekHold.isHeld,
  );
  const mediaSources = useMediaStore(selectMediaSources);
  const openMedia = useMediaStore(selectMedia);
  const mediaBySource = useMemo(
    () => mediaBySourceOf({ sources: mediaSources, media: openMedia }),
    [mediaSources, openMedia],
  );
  const sequenceProbe = media?.probe ?? null;
  const programSegmentId = useSequencePlaybackStore((s) =>
    sequenceProbe === null
      ? null
      : (segmentToPlay(
          { timeline: { segments, sourceId, currentSegmentId }, playback: s },
          sequenceProbe,
        )?.id ?? null),
  );
  const canPlayProgram = useMemo(
    () =>
      isProgramPlayAvailable({
        hasActiveSource,
        stall: programPlayStallOf({ clips, attachedClipId }, isDecodeStalled),
        isTrimDragging,
        isPointerSeekHeld,
        timeline: { clips, sequenceSegments, sequenceSources, segments, sourceId },
        media: mediaBySource,
        currentSegmentId: programSegmentId,
      }),
    [
      hasActiveSource,
      attachedClipId,
      isDecodeStalled,
      isTrimDragging,
      isPointerSeekHeld,
      clips,
      sequenceSegments,
      sequenceSources,
      segments,
      sourceId,
      mediaBySource,
      programSegmentId,
    ],
  );
  const isPlayProgramDisabled = isPlayProgramButtonDisabled(
    canPlayProgram,
    hasProgramRun,
    isPointerSeekHeld,
  );
  const programStatus = presentProgramRunStatus(programRun);
  const programStateText =
    programStatus === null
      ? null
      : t(programStatus.key, {
          index: programStatus.index,
          count: programStatus.count,
        });
  const playProgramStateId = useId();

  /*
   * The bar is three columns, and Play is alone in the centre column. The two outer columns
   * are one fraction each, with no minimum from their content (`minmax(0, 1fr)`). They always
   * have the same width, so Play is in the middle of the window at every width, and no
   * content of an outer column moves it (ADR 084). The left column starts with the segment
   * duration at the left end of the bar (ADR 091), then holds the history and the mark groups,
   * and ends with Previous step. The duration takes the free space of that column, so it moves
   * no control when it shows or hides. The right column starts with Next step and Play Program,
   * and then holds the segment group, Export Frame, Subtitles on macOS and Windows, the mute
   * toggle with the volume slider, and AI. AI is at the right end of the bar, and the free space
   * of the column is before it.
   *
   * Content that is wider than its column goes past the column, so the minimum width of the
   * window holds the widest content: 1235 px (`TRANSPORT_BAR_FULL_WIDTH` in
   * `src-tauri/src/main_window.rs`). At that width each outer column is 571.5 px wide. The left
   * one holds 431 px of controls in English and 444 px in Chinese. With the widest duration up
   * to segment 9999, "Segment 2000 duration" in English, it holds 568 px. In Chinese the
   * duration is narrower, and the left column holds 554 px with it. The right one holds 562 px
   * of controls with the Subtitles button, and 506 px on a platform that has no such button.
   * The AI button takes 56 px of that, its minimum width, which holds its label.
   *
   * Every button is 40 px high, and Play is 44 px. A button with its label under the icon
   * takes the 40 px row size, with the flex direction and the padding changed for the stack,
   * and it keeps the 48 px width of the earlier square size.
   *
   * The bar is on the window background, one step over the chrome and not above the timeline
   * track (globals.css, the surface hierarchy). The bordered buttons keep the raised card
   * fill.
   *
   * The size of the main window at start repeats the height of the bar
   * (`src-tauri/src/main_window.rs`, ADR 081), and `startupWindowSize.test.ts` compares the two.
   */
  return (
    <section className="grid h-[72px] shrink-0 grid-cols-[minmax(0,1fr)_auto_minmax(0,1fr)] items-center gap-2 border-y border-border bg-background px-4 select-none">
      <div className="flex items-center justify-end gap-4">
        {/* The duration of the segment that is being edited, at the left end of the bar
            (SegmentDurationReadout). It takes the free space between it and the history group,
            so the groups stay next to Play. */}
        <SegmentDurationReadout hasActiveSource={hasActiveSource} />

        {/* Group 1: History (Undo / Redo with icon over label) */}
        <div className="flex items-center gap-1">
          <Tooltip>
            <TooltipTrigger asChild>
              <Button
                variant="tool-ghost"
                size="tool-row"
                className="min-w-12 flex-col gap-0.5 px-1.5"
                disabled={isUndoDisabled}
                onMouseDown={preventFocusOnMouseDown}
                onClick={undo}
                aria-label={t("transport.action.undo")}
                aria-keyshortcuts={undoShortcut?.aria}
              >
                <Undo2 className="size-4" />
                <span className="text-2xs leading-none font-medium">
                  {t("transport.action.undo")}
                </span>
              </Button>
            </TooltipTrigger>
            <ShortcutTooltipContent
              label={t("transport.action.undo")}
              keys={undoShortcut?.keys}
            />
          </Tooltip>
          <Tooltip>
            <TooltipTrigger asChild>
              <Button
                variant="tool-ghost"
                size="tool-row"
                className="min-w-12 flex-col gap-0.5 px-1.5"
                disabled={isRedoDisabled}
                onMouseDown={preventFocusOnMouseDown}
                onClick={redo}
                aria-label={t("transport.action.redo")}
                aria-keyshortcuts={redoShortcut?.aria}
              >
                <Redo2 className="size-4" />
                <span className="text-2xs leading-none font-medium">
                  {t("transport.action.redo")}
                </span>
              </Button>
            </TooltipTrigger>
            <ShortcutTooltipContent
              label={t("transport.action.redo")}
              keys={redoShortcut?.keys}
            />
          </Tooltip>
        </div>

        <Separator orientation="vertical" className="h-8 bg-border" />

        {/* Group 2: Mark points and cut tools (In, Out, Split) */}
        {/*
          Every seek clears presentedFrame until RVFC reports a frame (ADR 022), which
          disables these three for a few frames on each step. Only the dimming waits 150 ms:
          a delay set in the disabled state applies on the way in, and a return inside it
          cancels the fade. Reduced motion drops the fade and keeps the delay. The reason
          line keeps its last value for that window (useSettledReason), so it does not
          change on each step either.

          A disabled button takes no pointer events, so its own tooltip could never open. The
          span around it is the tooltip trigger: it takes the pointer while the button is
          disabled, and the pointer and focus events of an enabled button reach it by
          bubbling. The span has no tabIndex, so it never takes the focus and the Tab order
          does not change.
        */}
        <div className="flex items-center gap-2">
          <Tooltip>
            <TooltipTrigger asChild>
              <span className="inline-flex">
                {/* The pending state keeps the label in the foreground colour: the mark
                    colour as text on its own tint is below 4.5:1 in the light theme. The
                    border, the fill and the glyph carry the tint. In the light theme the glyph
                    keeps 4.3:1 on the tint at rest and 3.7:1 while pressed, above the 3:1 of an
                    icon. */}
                <Button
                  variant="tool"
                  size="tool-row"
                  disabled={isMarkInDisabled}
                  onMouseDown={preventFocusOnMouseDown}
                  onClick={() => {
                    // Read at click time: the store is the single source, and the click runs
                    // after the render that enabled the button.
                    const frame = sequencePlayback.store.getState().presentedFrame;
                    if (frame) {
                      markIn(frame.inferredSourcePts);
                    }
                  }}
                  className={cn(
                    "disabled:delay-150 motion-reduce:duration-0",
                    isInPending &&
                      "border-timeline-mark bg-timeline-mark/10 hover:bg-timeline-mark/15 active:bg-timeline-mark/20",
                  )}
                  aria-label={t("transport.action.markInAria")}
                  aria-describedby={`${markInReasonId} ${markInStateId}`}
                  aria-keyshortcuts={markInShortcut?.aria}
                >
                  <MarkInIcon
                    className={cn(
                      "size-4",
                      isInPending ? "text-timeline-mark" : "text-muted-foreground",
                    )}
                  />
                  <span className="text-xs font-semibold">
                    {t("transport.action.markIn")}
                  </span>
                </Button>
                <span id={markInReasonId} className="sr-only">
                  {reasonText(markInReason)}
                </span>
                <span id={markInStateId} className="sr-only">
                  {markInStateText}
                </span>
              </span>
            </TooltipTrigger>
            <ShortcutTooltipContent
              label={t("transport.action.markInAria")}
              keys={markInShortcut?.keys}
              reason={reasonText(markInReason) ?? markInStateText}
            />
          </Tooltip>

          <Tooltip>
            <TooltipTrigger asChild>
              <span className="inline-flex">
                <Button
                  variant="tool"
                  size="tool-row"
                  disabled={isMarkOutDisabled}
                  onMouseDown={preventFocusOnMouseDown}
                  onClick={() => {
                    const frame = sequencePlayback.store.getState().presentedFrame;
                    if (frame) {
                      markOut(frame.inferredSourcePts);
                    }
                  }}
                  className="disabled:delay-150 motion-reduce:duration-0"
                  aria-label={t("transport.action.markOutAria")}
                  aria-describedby={`${markOutReasonId} ${markOutStateId}`}
                  aria-keyshortcuts={markOutShortcut?.aria}
                >
                  <MarkOutIcon className="size-4 text-muted-foreground" />
                  <span className="text-xs font-semibold">
                    {t("transport.action.markOut")}
                  </span>
                </Button>
                <span id={markOutReasonId} className="sr-only">
                  {reasonText(markOutReason)}
                </span>
                <span id={markOutStateId} className="sr-only">
                  {markOutStateText}
                </span>
              </span>
            </TooltipTrigger>
            <ShortcutTooltipContent
              label={t("transport.action.markOutAria")}
              keys={markOutShortcut?.keys}
              reason={reasonText(markOutReason) ?? markOutStateText}
            />
          </Tooltip>

          <Tooltip>
            <TooltipTrigger asChild>
              <span className="inline-flex">
                <Button
                  variant="tool"
                  size="tool-row"
                  disabled={isSplitDisabled}
                  onMouseDown={preventFocusOnMouseDown}
                  onClick={() => {
                    const frame = sequencePlayback.store.getState().presentedFrame;
                    if (frame) {
                      split(frame.inferredSourcePts);
                    }
                  }}
                  className="disabled:delay-150 motion-reduce:duration-0"
                  aria-label={t("transport.action.splitAria")}
                  aria-describedby={splitReasonId}
                >
                  <Scissors className="size-4 text-muted-foreground" />
                  <span className="text-xs font-semibold">
                    {t("transport.action.split")}
                  </span>
                </Button>
                <span id={splitReasonId} className="sr-only">
                  {reasonText(splitReason)}
                </span>
              </span>
            </TooltipTrigger>
            {/* Split has no binding in the table of ADR 026, so its tooltip shows no key. */}
            <ShortcutTooltipContent
              label={t("transport.action.splitAria")}
              reason={reasonText(splitReason)}
            />
          </Tooltip>
        </div>

        <Separator orientation="vertical" className="h-8 bg-border" />

        {/* Group 3: Playback Controls (Previous / Next nominal step, Play/Pause, Play
            Program). Play is alone in the centre column, so it is in the middle of the bar.
            Previous step ends the left column and Next step starts the right one, each with
            the gap of the bar from Play. The two step buttons repeat while they are held
            (FrameStepButton). */}
        <FrameStepButton
          delta={-1}
          disabled={isStepDisabled}
          label={t(
            isAudioSource
              ? "transport.action.previousAudioStep"
              : "transport.action.previousStep",
          )}
          shortcut={previousStepShortcut}
          reason={reasonText(stepReason)}
        >
          <ChevronLeft className="size-4" />
        </FrameStepButton>
      </div>

      {/* The two glyphs share one grid cell, and the one of the other state is transparent
          and a little smaller. A change of state cross-fades them, so the glyph does not
          jump, and the name changes at once. Reduced motion keeps the fade and drops the
          scale: a change of opacity is not motion (stepFadeModel). The button is the one
          transport control that shows its press with a movement as well as a colour, a 4%
          scale while it is enabled, because it is the main control of the bar. Reduced
          motion drops that scale too. A scale moves nothing around the button. */}
      <Tooltip>
        <TooltipTrigger asChild>
          {/* The span is the tooltip trigger while the button is disabled, as for the edit
              buttons, so the reason of a decode stall can show. */}
          <span className="inline-flex">
            <Button
              size="tool-icon-lg"
              disabled={playButton.disabled}
              onMouseDown={preventFocusOnMouseDown}
              onClick={pressPlay}
              className="shadow-xs transition-[color,background-color,border-color,box-shadow,opacity,scale] motion-safe:enabled:active:scale-[0.96]"
              aria-label={playLabel}
              aria-describedby={playReasonId}
              aria-keyshortcuts={playShortcut?.aria}
            >
              <span className="grid place-items-center">
                <Play
                  className={cn(
                    PLAY_GLYPH_CLASS,
                    playButton.showsPause
                      ? PLAY_GLYPH_HIDDEN_CLASS
                      : PLAY_GLYPH_SHOWN_CLASS,
                  )}
                />
                <Pause
                  className={cn(
                    PLAY_GLYPH_CLASS,
                    playButton.showsPause
                      ? PLAY_GLYPH_SHOWN_CLASS
                      : PLAY_GLYPH_HIDDEN_CLASS,
                  )}
                />
              </span>
            </Button>
            <span id={playReasonId} className="sr-only">
              {playReasonText}
            </span>
          </span>
        </TooltipTrigger>
        <ShortcutTooltipContent
          label={playLabel}
          keys={playShortcut?.keys}
          reason={playReasonText}
        />
      </Tooltip>

      <div className="flex items-center justify-start gap-4">
        <div className="flex items-center gap-2">
          <FrameStepButton
            delta={1}
            disabled={isStepDisabled}
            label={t(
              isAudioSource
                ? "transport.action.nextAudioStep"
                : "transport.action.nextStep",
            )}
            shortcut={nextStepShortcut}
            reason={reasonText(stepReason)}
          >
            <ChevronRight className="size-4" />
          </FrameStepButton>

          {/* Play Program (ADR 074): a click plays the segments of the export in the export
              order, and a click with Shift plays only the joins. The button is a toggle: it is
              pressed from the start of a run to its end, also between two parts and while a clip
              loads, and a click then ends the run. The name stays the same in both states, and
              the state line of the run is the second line of the tooltip and the description of
              the button, as the other states of the bar are. The span is the tooltip trigger
              while the button is disabled, as for the edit buttons. */}
          <Tooltip>
            <TooltipTrigger asChild>
              <span className="inline-flex">
                <Button
                  variant="tool-ghost"
                  size="tool-icon"
                  disabled={isPlayProgramDisabled}
                  onMouseDown={preventFocusOnMouseDown}
                  onClick={pressPlayProgram}
                  className="aria-pressed:bg-muted aria-pressed:text-foreground aria-pressed:hover:bg-secondary-hover aria-pressed:active:bg-[color-mix(in_oklab,var(--secondary-hover),var(--foreground)_5%)]"
                  aria-label={t("transport.action.playProgram")}
                  aria-pressed={hasProgramRun}
                  aria-describedby={playProgramStateId}
                  aria-keyshortcuts={
                    [playProgramShortcut?.aria, playJoinsShortcut?.aria]
                      .filter((value) => value !== undefined && value !== "")
                      .join(" ") || undefined
                  }
                >
                  <ListVideo className="size-4" />
                </Button>
                {/* A live region, so assistive technology reads each new part of a run. */}
                <span id={playProgramStateId} className="sr-only" role="status">
                  {programStateText}
                </span>
              </span>
            </TooltipTrigger>
            <ShortcutTooltipContent
              label={t("transport.action.playProgram")}
              keys={playProgramShortcut?.keys}
              reason={programStateText ?? t("transport.action.playJoinsHint")}
            />
          </Tooltip>
        </div>

        <Separator orientation="vertical" className="h-8 bg-border" />

        {/* Group 4: Current segment (Finish / Delete, icon over label) */}
        <div className="flex items-center gap-1">
          <Tooltip>
            {/* The span is the tooltip trigger while the button is disabled, as for the edit
                buttons: with a pending In, Finish is disabled while no frame is on screen. */}
            <TooltipTrigger asChild>
              <span className="inline-flex">
                <Button
                  variant="tool-ghost"
                  size="tool-row"
                  className="min-w-12 flex-col gap-0.5 px-1.5 disabled:delay-150 motion-reduce:duration-0"
                  disabled={isFinishSegmentDisabled}
                  onMouseDown={preventFocusOnMouseDown}
                  onClick={() => {
                    // The rule of the key (`planFinishSegment`), on the state at click time:
                    // with a pending In, Finish completes a segment at the frame on screen.
                    const playback = sequencePlayback.store.getState();
                    const timeline = timelineStore.getState();
                    const plan = planFinishSegment(
                      playback.calibrationStatus,
                      playback.presentedFrame,
                      timeline.pendingInPts,
                      hasActiveSource,
                      getCurrentSegmentTarget(
                        findCurrentSegment(
                          timeline.segments,
                          timeline.currentSegmentId,
                          timeline.sourceId,
                        ),
                      ),
                      findSelectedSegments(
                        timeline.segments,
                        timeline.selectedSegmentIds,
                        timeline.sourceId,
                      ).length,
                    );
                    if (plan !== null) {
                      finishSegment(plan.kind === "complete" ? plan.outPts : null);
                    }
                  }}
                  aria-label={t("transport.action.finishSegmentAria")}
                  aria-describedby={finishStateId}
                  aria-keyshortcuts={finishSegmentShortcut?.aria}
                >
                  <SquareCheck className="size-4" />
                  <span className="text-2xs leading-none font-medium">
                    {t("transport.action.finishSegment")}
                  </span>
                </Button>
                <span id={finishStateId} className="sr-only">
                  {finishStateText}
                </span>
              </span>
            </TooltipTrigger>
            <ShortcutTooltipContent
              label={t("transport.action.finishSegmentAria")}
              keys={finishSegmentShortcut?.keys}
              reason={finishStateText}
            />
          </Tooltip>

          <Tooltip>
            <TooltipTrigger asChild>
              <Button
                variant="tool-ghost"
                size="tool-row"
                className="min-w-12 flex-col gap-0.5 px-1.5"
                disabled={isDeleteSegmentDisabled}
                onMouseDown={preventFocusOnMouseDown}
                onClick={deleteSelectedSegments}
                aria-label={deleteSegmentLabel}
                aria-keyshortcuts={deleteSegmentShortcut?.aria}
              >
                <Trash2 className="size-4" />
                <span className="text-2xs leading-none font-medium">
                  {t("transport.action.deleteSegment")}
                </span>
              </Button>
            </TooltipTrigger>
            <ShortcutTooltipContent
              label={deleteSegmentLabel}
              keys={deleteSegmentShortcut?.keys}
            />
          </Tooltip>
        </div>

        <Separator orientation="vertical" className="h-8 bg-border" />

        {/* Export Frame (ADR 069): the frame that Mark In would mark, saved as a PNG image. An
            icon only, so the column keeps its width. While the action runs, from the save dialog
            to the end of the command, the button is disabled, shows a spinner and says why. The
            span is the tooltip trigger while the button is disabled, as for the edit buttons. */}
        <Tooltip>
          <TooltipTrigger asChild>
            <span className="inline-flex">
              <Button
                variant="tool-ghost"
                size="tool-icon"
                className="disabled:delay-150 motion-reduce:duration-0"
                disabled={!canExportFrameNow}
                onMouseDown={preventFocusOnMouseDown}
                onClick={exportFrame}
                aria-label={t("transport.action.exportFrame")}
                aria-busy={isExportingFrame}
                aria-describedby={exportFrameStateId}
                aria-keyshortcuts={exportFrameShortcut?.aria}
              >
                {isExportingFrame ? (
                  <Loader2 className="size-4 animate-spin" />
                ) : (
                  <ImageDown className="size-4" />
                )}
              </Button>
              <span id={exportFrameStateId} className="sr-only">
                {exportFrameStateText}
              </span>
            </span>
          </TooltipTrigger>
          <ShortcutTooltipContent
            label={t("transport.action.exportFrame")}
            keys={exportFrameShortcut?.keys}
            reason={exportFrameStateText}
          />
        </Tooltip>

        {/* Subtitles (ADR 091): the window that lists the subtitles, on macOS and Windows
            only (ADR 092). */}
        <SubtitlesButton />

        {/* Group 5: Mute and volume. A preference and not an edit action, so it needs no
            source and is never disabled (VolumeControl). */}
        <VolumeControl />

        {/* AI: the window that lets AI tools connect to QuipClip. It needs no source and is never
            disabled (AiButton). The automatic margin takes the free space of the column, so the
            button ends at the padding of the bar at every width. */}
        <div className="ml-auto flex">
          <AiButton />
        </div>
      </div>
    </section>
  );
}
