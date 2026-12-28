/**
 * The conditions of the editing actions.
 *
 * Each action has one condition. The control that performs the action and the window
 * keyboard layer both read it from here, so a key and a button for one action cannot disagree
 * about when that action is available (ADR 026).
 *
 * The conditions of Mark In, Mark Out and Split are `canMarkIn`, `canMarkOut` and
 * `canSplitCurrentSegment` in the timeline feature. Finish Segment is available while its plan
 * there, `planFinishSegment`, is not null. They stay there, beside the PTS rules that they
 * apply, and both callers read them from there.
 *
 * Every function takes plain facts and no store, so a store selector can call it and settle on
 * a boolean, and the tests need no document.
 */

import { MIN_TIMELINE_ZOOM, type HistoryStepKind } from "@/features/timeline";

/**
 * True while media is open and an attached element of it has loaded metadata. Every
 * transport action and every edit action needs this.
 */
export function isSourceActive(
  hasMedia: boolean,
  isAttached: boolean,
  isReady: boolean,
): boolean {
  return hasMedia && isAttached && isReady;
}

/**
 * Play and pause need an active source whose preview element can play: no decode stall
 * (`decodeStall` of the playback store). A stalled element does not play again, and a seek
 * reloads the preview.
 */
export function canTogglePlayback(
  hasActiveSource: boolean,
  isDecodeStalled: boolean,
): boolean {
  return hasActiveSource && !isDecodeStalled;
}

/**
 * A nominal frame step needs an active source, a valid nominal frame rate (ADR 021), and no
 * decode stall: a stalled element shows no frame to step from. It does not need a calibrated
 * source. `seekNominal` aims at the frame grid when a calibration holds and the grid applies,
 * and otherwise it moves the position by one nominal interval (ADR 022).
 */
export function canStepFrames(
  hasActiveSource: boolean,
  hasNominalRate: boolean,
  isDecodeStalled: boolean,
): boolean {
  return hasActiveSource && hasNominalRate && !isDecodeStalled;
}

/**
 * The rule of Undo and Redo for the step that comes next, or null with none.
 *
 * - An edit of the timeline needs an active source or a sequence with no clip (ADR 072). So Undo
 *   works after Clear Timeline, while no video is in the preview.
 * - A step outside the timeline, such as an edit of a subtitle, needs neither, because it changes
 *   nothing that the preview shows a frame for (ADR 095).
 *
 * The edit locks of the callers stay as they are.
 */
function canRunHistoryStep(
  hasActiveSource: boolean,
  isSequenceEmpty: boolean,
  next: HistoryStepKind | null,
): boolean {
  return (
    next === "outside" || (next === "timeline" && (hasActiveSource || isSequenceEmpty))
  );
}

/** Undo needs a step in the history that can run now. `nextUndo` is the kind of the step. */
export function canUndoEdit(
  hasActiveSource: boolean,
  isSequenceEmpty: boolean,
  nextUndo: HistoryStepKind | null,
): boolean {
  return canRunHistoryStep(hasActiveSource, isSequenceEmpty, nextUndo);
}

/** Redo needs an undone step that can run now, under the rule of Undo. */
export function canRedoEdit(
  hasActiveSource: boolean,
  isSequenceEmpty: boolean,
  nextRedo: HistoryStepKind | null,
): boolean {
  return canRunHistoryStep(hasActiveSource, isSequenceEmpty, nextRedo);
}

/**
 * Delete Segment needs an active source and at least one selected segment to name its targets
 * (ADR 007, ADR 045).
 *
 * @param selectedSegmentCount The number of selected segments of the active source
 *   (`findSelectedSegments`).
 */
export function canDeleteSegment(
  hasActiveSource: boolean,
  selectedSegmentCount: number,
): boolean {
  return hasActiveSource && selectedSegmentCount > 0;
}

/**
 * Select All Segments needs an active source and at least one segment of it (ADR 045).
 *
 * @param segmentCount The number of segments of the active source
 *   (`selectActiveSourceSegmentCount`).
 */
export function canSelectAllSegments(
  hasActiveSource: boolean,
  segmentCount: number,
): boolean {
  return hasActiveSource && segmentCount > 0;
}

/**
 * Export Order opens its dialog while the export has two or more segments (ADR 066). One segment
 * has no order to change. It needs no active source: it reads no frame and no time of the
 * preview, so it stays available while the preview loads the next clip of a sequence.
 *
 * @param exportSegmentCount The number of segments of the export (`selectExportSegmentCount`).
 */
export function canOpenExportOrder(exportSegmentCount: number): boolean {
  return Number.isSafeInteger(exportSegmentCount) && exportSegmentCount >= 2;
}

/** The facts that decide whether Export Frame can start (ADR 069). */
export interface ExportFrameConditions {
  /** Media is open, and its element is attached and ready (`isSourceActive`). */
  readonly hasActiveSource: boolean;
  /** The attached source has a video. An audio source has no frame to save (ADR 109). */
  readonly hasVideo: boolean;
  /** The calibration of the attached element is ready (ADR 003). */
  readonly isCalibrated: boolean;
  /** The playback store holds a confirmed frame with an inferred PTS. */
  readonly hasConfirmedFrame: boolean;
  /** The attached element is stopped by a decode stall (ADR 039). */
  readonly isDecodeStalled: boolean;
  /** A recalibration retired the attached element (ADR 063). */
  readonly isRecalibrating: boolean;
  /** A drag trims the edge of a segment (ADR 030). */
  readonly isTrimDragging: boolean;
  /**
   * A press on a segment edge is armed and has not become a trim yet. The save dialog would
   * open while the pointer is held, as the dialogs of ADR 065 and ADR 066 would.
   */
  readonly isTrimArmed: boolean;
  /** Another Export Frame action is in progress. */
  readonly isBusy: boolean;
}

/**
 * Export Frame starts only under the condition of Mark In with no current segment: a confirmed
 * frame of the attached element while the calibration is ready (ADR 003, ADR 007). The element
 * must not be stalled or retired, no drag may trim a segment edge, no press on a segment edge
 * may be armed, and no other Export Frame action may be in progress (ADR 069). The source must
 * have a video (ADR 109).
 */
export function canExportFrame(conditions: ExportFrameConditions): boolean {
  return (
    conditions.hasActiveSource &&
    conditions.hasVideo &&
    conditions.isCalibrated &&
    conditions.hasConfirmedFrame &&
    !conditions.isDecodeStalled &&
    !conditions.isRecalibrating &&
    !conditions.isTrimDragging &&
    !conditions.isTrimArmed &&
    !conditions.isBusy
  );
}

/**
 * The Export button and the Export item of the File menu need open media, and nothing more.
 * The export flow itself reports a missing segment in its dialog (ADR 024).
 */
export function canExportMedia(hasMedia: boolean): boolean {
  return hasMedia;
}

/**
 * Save and Save As need a sequence with one or more clips (ADR 072). So no save writes a document
 * with no clip. They read no preview: a save writes the content of the project, not a frame.
 *
 * @param clipCount The number of the clips of the sequence.
 */
export function canSaveProject(clipCount: number): boolean {
  return clipCount >= 1;
}

/**
 * Export Selected Segments (ADR 067) needs what Export needs, one or more selected segments
 * (ADR 045), and no import that runs. An import that ends can insert a clip and split a segment
 * (ADR 052), which would change what the list of the action names.
 *
 * @param selectedSegmentCount The number of the selected segments of the active source.
 * @param isImporting True while an import loads.
 */
export function canExportSelectedSegments(
  hasMedia: boolean,
  selectedSegmentCount: number,
  isImporting: boolean,
): boolean {
  return canExportMedia(hasMedia) && selectedSegmentCount >= 1 && !isImporting;
}

/**
 * Zoom In needs open media and a zoom factor below the ceiling. The zoom is view state over
 * the extent of the probe (ADR 007), so it does not need an attached element. An
 * indeterminate extent has a ceiling of 1, so it cannot zoom.
 */
export function canZoomTimelineIn(
  hasMedia: boolean,
  zoom: number,
  maxZoom: number,
): boolean {
  return hasMedia && zoom < maxZoom;
}

/** Zoom Out needs open media and a lane wider than the panel, which is a zoom above 1. */
export function canZoomTimelineOut(hasMedia: boolean, zoom: number): boolean {
  return hasMedia && zoom > MIN_TIMELINE_ZOOM;
}

/** Fit has the condition of Zoom Out: at zoom 1 the whole source already fits the panel. */
export function canFitTimeline(hasMedia: boolean, zoom: number): boolean {
  return canZoomTimelineOut(hasMedia, zoom);
}
