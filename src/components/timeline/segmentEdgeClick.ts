/**
 * The click on the edge of a segment (ADR 007): it selects the segment and seeks to the stored
 * boundary that the edge names, under the condition of Shift+I and Shift+O
 * (`planSegmentEdgeSeek`). No value comes from the pointer position.
 *
 * Two paths run it. The segment layer runs it for a click event. The timeline panel runs it for
 * the release of a press that its trim gesture held and that did not move past the drag
 * threshold (ADR 030): that gesture captures the pointer, and the browser then sends its click
 * to another element, or to none. Both paths read the stores at the click, so the segment layer
 * does not subscribe to the playback state.
 *
 * The click takes the playback from a program play (ADR 074): it ends the run first, and the
 * seek then plans against the state that results.
 */

import { isSourceActive } from "@/components/layout/actionConditions";
import { findCurrentSegment, timelineStore } from "@/features/timeline";
import type { Segment } from "@/types/project";
import { planSegmentEdgeSeek, type SegmentEdge } from "./segmentEdges";
import { sequenceMediaStore, sequencePlayback } from "@/features/sequence";

/**
 * Seeks to the stored boundary that an edge names, under the condition of Shift+I and Shift+O
 * (`planSegmentEdgeSeek`). It first ends a program play, as each seek of the user does
 * (ADR 074).
 */
export function seekToSegmentEdge(segment: Segment, edge: SegmentEdge): void {
  sequencePlayback.endProgramPlay();
  const playback = sequencePlayback.store.getState();
  const { media } = sequenceMediaStore.getState();
  const target = planSegmentEdgeSeek(
    edge,
    segment,
    playback,
    isSourceActive(media !== null, playback.isAttached, playback.isReady),
    media?.probe ?? null,
  );
  if (target !== null) {
    playback.seekToPts(target);
  }
}

/**
 * Selects the segment that an identifier names and seeks to its edge, as a click on that edge
 * does. Does nothing for an unknown identifier or a segment of another source.
 */
export function clickSegmentEdge(segmentId: string, edge: SegmentEdge): void {
  const timeline = timelineStore.getState();
  const current = findCurrentSegment(timeline.segments, segmentId, timeline.sourceId);
  if (current === null) {
    return;
  }
  timeline.selectSegment(segmentId);
  seekToSegmentEdge(current.segment, edge);
}
