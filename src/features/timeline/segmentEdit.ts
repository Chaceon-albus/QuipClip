/**
 * The rules of the explicit segment edits (`editSegment`): what a create and an update make of the
 * bounds and the name that a caller gives, or null when the timeline cannot take them.
 *
 * Such an edit names each bound as a clip and an exact source PTS (ADR 052), and does not read the
 * playhead. No frame on screen proves the bound, so the rules here are stricter than those of a
 * mark: the clip of each new bound must have a known end, and a bound on the wrong side of a
 * junction is refused, not changed to its other form.
 *
 * Every function is pure. The store owns the history and the write.
 */

import type { EditPoint, SequenceSegment } from "@/types/project";
import { isValidSegmentName } from "./segmentName";
import { clipRange, isValidSequenceSegment } from "./sequence";
import type { SegmentEdit, TimelineState } from "./types";
import { toVirtualPts } from "./virtualTime";

/** The parts of the state that the rules read. */
export type SegmentEditInput = Pick<
  TimelineState,
  "clips" | "sequenceSources" | "virtual"
>;

export function sameEditPoint(a: EditPoint, b: EditPoint): boolean {
  return a.clipId === b.clipId && a.pts === b.pts;
}

/**
 * The segment with the name, or with no `name` field for null (ADR 065). Every other field stays.
 */
export function withSegmentName(
  segment: SequenceSegment,
  name: string | null,
): SequenceSegment {
  const { name: _previous, ...rest } = segment;
  return name === null ? rest : { ...rest, name };
}

/**
 * True when the timeline can take `segment`, whose bounds in `moved` are new: the clip of each new
 * bound has a known end, the segment keeps every rule of ADR 052, and both bounds have a place on
 * the virtual axis. Without the last condition the segment would be in the truth and not in the
 * view.
 */
function acceptsBounds(
  segment: SequenceSegment,
  moved: readonly EditPoint[],
  state: SegmentEditInput,
): boolean {
  const sources = new Map(Object.entries(state.sequenceSources));
  const hasKnownEnd = (point: EditPoint): boolean => {
    const clip = state.clips.find((each) => each.id === point.clipId);
    return clip !== undefined && clipRange(clip, sources)?.endPts != null;
  };
  // The segment rules parse each PTS, so the axis reads only a PTS that is well formed.
  return (
    moved.every(hasKnownEnd) &&
    isValidSequenceSegment(segment, state.clips, sources) &&
    state.virtual !== null &&
    toVirtualPts(state.virtual, { clipId: segment.inClipId, pts: segment.inPts }) !==
      null &&
    toVirtualPts(state.virtual, { clipId: segment.outClipId, pts: segment.outPts }) !==
      null
  );
}

/**
 * The segment of a create, or null when the edit is not valid. Its `id` is empty: the store makes
 * the identifier after the checks, and never takes one from the caller.
 */
export function planSegmentCreate(
  edit: Extract<SegmentEdit, { action: "create" }>,
  state: SegmentEditInput,
): SequenceSegment | null {
  const { start, end, name } = edit;
  if (name !== undefined && !isValidSegmentName(name)) {
    return null;
  }
  const segment = withSegmentName(
    {
      id: "",
      inClipId: start.clipId,
      inPts: start.pts,
      outClipId: end.clipId,
      outPts: end.pts,
    },
    name ?? null,
  );
  return acceptsBounds(segment, [start, end], state) ? segment : null;
}

/**
 * The segment after an update, `segment` itself when the update changes nothing, or null when the
 * edit is not valid. A bound that the update repeats is not new, so a rename of a segment on a clip
 * with an unknown end stays possible.
 */
export function planSegmentUpdate(
  segment: SequenceSegment,
  edit: Extract<SegmentEdit, { action: "update" }>,
  state: SegmentEditInput,
): SequenceSegment | null {
  const oldIn: EditPoint = { clipId: segment.inClipId, pts: segment.inPts };
  const oldOut: EditPoint = { clipId: segment.outClipId, pts: segment.outPts };
  const oldName = segment.name ?? null;
  const { start = oldIn, end = oldOut, name = oldName } = edit;
  if (name !== oldName && name !== null && !isValidSegmentName(name)) {
    return null;
  }
  const moved: EditPoint[] = [];
  if (!sameEditPoint(start, oldIn)) {
    moved.push(start);
  }
  if (!sameEditPoint(end, oldOut)) {
    moved.push(end);
  }
  if (moved.length === 0) {
    return name === oldName ? segment : withSegmentName(segment, name);
  }
  const next = withSegmentName(
    {
      ...segment,
      inClipId: start.clipId,
      inPts: start.pts,
      outClipId: end.clipId,
      outPts: end.pts,
    },
    name,
  );
  return acceptsBounds(next, moved, state) ? next : null;
}
