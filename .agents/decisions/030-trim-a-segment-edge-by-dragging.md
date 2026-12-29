# 030. Trim a segment edge by dragging it, and commit the frame that the browser shows

- Status: Accepted
- Date: 2026-09-24
- Deciders: capric98
- Amends: ADR 007
- Amended by: ADR 045, ADR 052, ADR 109

## Context

ADR 007 gives each segment an edge area at each end. A click on an edge seeks to the stored
boundary, and a drag on it does nothing. To move a boundary, the user must seek to the new
frame and press Mark In or Mark Out. Premiere Pro, DaVinci Resolve and Final Cut Pro let the
user drag the edge of a clip to trim it. The user asked for drag trimming after the click
version.

A drag gives pixel positions. ADR 002 and ADR 003 forbid an edit boundary that comes from a
pixel position or from an approximate clock. A boundary must be the PTS of a frame that the
browser presented, or a PTS that the project already stores.

## Decision

(Changed on 2026-10-28.) ADR 052 puts several clips on one sequence. A trim then follows these
rules, and the rules below that name the active source or the source apply as follows:

- A trim belongs to its segment. A change of the attached clip during the drag does not end
  the trim and does not drop it. The reset of the calibration that the attach causes does not
  drop it either. Only a calibration that becomes unavailable for another reason does.
- The edge can cross a junction into the next or the previous clip. The new boundary then
  names that clip. A release on a junction writes the one form of ADR 052: an Out at a
  junction is the end of the earlier clip. (Changed on 2026-11-02: on a sequence whose clips
  share no frame grid, the edge stays inside its clip, ADR 052.)
- The snap targets are the boundaries of the other segments of the sequence, the playhead at
  the start of the drag, and each junction. The press clears the pending In, as before.
- At the release, the rule "`inPts < outPts`" uses the comparison of ADR 052.
- An edge stops on the last frame before a junction after a clip with no `videoEndPts`.
- The frame under the edge, and the width of one frame, come from the frame grid and the
  nominal rate of the clip under the edge.
- The Out edge of the last clip still stops on its last frame. The Out edge of a clip that
  another clip follows, and that has a `videoEndPts`, can reach the end of that clip, which is
  the junction. (Changed on 2026-11-02: on a sequence whose clips share no frame grid, only an
  Out that is already on the junction reaches it, ADR 052.)

A drag on an edge trims that edge. The drag moves the playhead as a scrub does, and the
release commits the frame that the browser presents at the end of the drag.

### During the drag

1. The press on an edge selects the segment and starts a trim of that edge. The trim needs
   the condition of Mark In and Mark Out: an active source and a ready calibration. Without
   it, the press does what a click does.
2. Each pointer move sends a scrub seek, with the rules of ADR 022. The playhead follows the
   pointer. The snap of ADR 022 applies: the pointer snaps to the other boundaries of the
   active source, to the pending In, and to the playhead position at the start of the drag.
   A snap seeks to the stored PTS of its target.
3. The auto-scroll of ADR 022 applies at the edges of the view.
4. A preview of the new edge follows the display target of the playhead. The stored segment
   does not change during the drag, and no history entry is made.
5. The trim cannot cross the other edge of the same segment. The In edge stops one nominal
   frame before the Out, and the Out edge stops one nominal frame after the In. The limit
   applies to the seek target, so the browser never presents a frame outside it.
6. `Escape` cancels the trim. The segment keeps its boundaries, and the playhead returns to
   the position that it had at the start of the drag.

### At the release

1. The release sends the exact seek of ADR 022 for the last target, or no seek when the last
   target was a snap that the element already shows.
2. The trim waits for the frame callback that answers that seek. It then writes the PTS of
   `presentedFrame`: `inPts` for the In edge, `outPts` for the Out edge. The write is one
   history entry, so one undo restores the old boundary.
3. A seek onto the frame already on screen can bring no frame callback (ADR 022). When the
   target is on screen and no seek is pending, the trim writes the PTS of the frame on screen
   at once.
4. A snap to a stored boundary writes that stored PTS, because it is already an exact
   boundary.
5. The write must keep `inPts < outPts`. A result that breaks this makes no change and no
   history entry.
6. If the calibration becomes unavailable before the frame arrives, or the source changes,
   the trim is dropped and makes no change.

### What does not change

- Overlap with a neighbouring segment stays allowed, as ADR 007 allows it. The export order
  is the order of the segment array.
- The keyboard path to a boundary stays Shift+I and Shift+O, then Mark In or Mark Out.
- A click on an edge, with no movement past the drag threshold, still only seeks, as ADR 007
  says.

### What the implementation settled

(Changed on 2026-09-24.) Review of the first implementation changed these points.

- **The frame grid.** A drag trim needs an exact frame grid: a ready calibration, a constant
  rate and a time base fine enough for a real frame start to round to its own frame (ADR 022).
  On any other source, such as a variable-rate source or a coarse time base, a press on an
  edge is the click of ADR 007, and the user moves a boundary with Mark In and Mark Out. Off
  the grid, only the timing of the browser events could tell which frame answers the release
  seek, and WebView2 presents that frame before it sends `seeked`, so that rule is not
  reliable.
- **The committed frame.** `J` is the ADR 028 index of the release target, kept inside the
  limit. If the frame on screen is `J`, its PTS is written at once. Otherwise the release
  calls `seekToFrameIndex(J)`, and the first frame on screen that is `J` is written. A frame
  with any other index is never written. A later request for another target drops the trim.
  (Changed on 2026-11-02: after a release during a cold switch of a sequence, a request during
  the switch does not drop the trim, because the seek of the release can set its target only
  at the end of the switch. The trim then waits for frame `J` until the bound. After the switch,
  the rule applies again to the target that the switch left.)
- **The end of the source.** An Out edge dragged to the end stops on the last frame of the
  extent, the same result as Mark Out on the last frame. (Changed on 2026-09-24.) When the
  probe gives the video duration in ticks, the last frame is the frame that End goes to
  (ADR 026): the last nominal frame whose start lies more than the margin of ADR 028 inside
  that extent. When the probe gives no video duration in ticks, the extent comes from the
  container duration, and the last frame is that extent rounded to the nearest frame, minus
  one. A container duration usually ends a few milliseconds after the last video frame,
  because the audio runs longer, and the rounding allows up to half a frame of that. It can
  still pass the last video frame by more. An Out trim to the very end of such a source can
  then fail with the notice below, and End followed by Mark Out is the path to that boundary.
  A container duration can also end before the last frame. The cap for an Out edge is
  therefore never earlier than the frame of its stored Out, which the browser already
  showed, so a drag never moves a stored Out back by itself. When the reported extent ends at
  the start of the real last frame, or within one tick of it, the cap is the frame before,
  as End is (ADR 026). A stored Out on the real last frame then keeps the cap there, but a
  release that must seek to it can stop one frame early and fail with the notice.
- **The snaps.** The press selects the segment, and a selection clears the pending In (ADR
  007), so the pending In is not a snap target. The snap targets are the other boundaries of
  the active source and the playhead at the start of the drag. A stored boundary writes its
  PTS, and the release seeks with `seekToFrameIndex` to the frame of that boundary. The start
  playhead is the frame on screen only when no seek was pending; it then writes its PTS. When
  a seek was pending, it is only a seek target, and the trim commits its frame `J` as above.

  (Changed on 2026-12-28.) Each junction of the sequence is a snap target too. The start of this
  decision names it, but the code did not snap to it before. Its PTS is exact, so a release on it
  writes the boundary at once, in the one form of ADR 052. The seek of that release goes to the
  PTS of the junction, and not to its nominal frame. When the later clip has only one frame, the
  middle of that nominal frame can be in the clip after it, where the boundary has no place.

  On a sequence whose clips share no frame grid, and on a sequence of audio clips, the edge stays
  inside its clip. The start of that clip can then be a target. Its end is a target only for an Out
  that was there at the start, and the seek then goes to the last tick of the clip.

  The snap has the junctions that the sequence had at the start of the drag. An import that ends
  during the drag adds none.
- (Added on 2026-12-28.) **An Out that comes back to the end of its clip.** Play Segment usually
  rests on the last frame of the segment (ADR 026). When the segment ends with its clip, a drag
  of the Out back to that end can snap to this playhead. The release wrote the PTS of that frame,
  so the segment lost its last frame. When the lane shows the whole of a long video, one frame is
  much narrower than one pixel, so the user could not see it. Now the release leaves the Out
  where it is when all of these conditions are true:
  - At the start of the drag, the Out was at the exact end of its clip, the `videoEndPts` of
    ADR 052.
  - At the start of the drag, the last frame of that clip was on screen, with no pending seek. A
    frame counts as the last one when it starts less than one and a half nominal frames in front
    of the end.
  - The pointer snapped to that playhead, and no stored boundary has the PTS of that frame.
  - The distance from the PTS of that frame to the end is not larger than the snap distance (ADR
    022). The width of the lane and the duration of the ruler convert it to pixels. A millionth of
    a pixel more is allowed, because the code calculates with rounded numbers.

  The preview of the trim then shows the Out at the end. The snap and each seek are the same as
  before. To cut the last frame, use Mark Out on that frame. When the distance is larger, nothing
  changed: a drag to the playhead can cut that frame too. ADR 109 gives the rule for an audio
  source.

  When the end of the clip is a junction, the junction is a snap target too ("The snaps"). The
  nearest target still wins. When that is the junction, the release writes the Out at the same
  place.
- (Added on 2026-12-28.) **A lane that moves during the drag.** A zoom, a resize of the window or a
  pan by the user can move the lane while the pointer rests. None of them takes a sample, so the
  playhead and the preview stay at their time. The release then took a sample on the new lane. So
  it could write another boundary than the one that the preview showed, for example after Zoom to
  Fit. Now the release uses the target of the last sample when all of these conditions are true:
  - The lane or its visible part is not the same as in that sample, but the lane has the same
    duration.
  - The pointer is less than 3 px to the left or to the right of its place in that sample.
  - The preview still shows that target. A step key can move the playhead of a video away from it,
    and the preview with it. While another clip loads, both can still be at another place.

  In each other case, the release takes its sample on the new lane, as before. The exact seek of a
  cancelled drag follows the same rule. A drag of the playhead writes no boundary, and it did not
  change.
- (Added on 2026-12-28.) **A clip that gets another place during the drag.** The PTS values and the
  range of a trim come from the sequence at the start of the drag. During the drag, the user can
  move or remove a clip with the keyboard, an import can put a clip in front of another one, and
  the browser can report another length for a clip. An old PTS can then name another time. The
  segment can still have its PTS values, so the check of the segment did not always stop the write.
  In one test, the release wrote an Out 12 s later than the preview showed, with no notice.

  Now a trim that drags ends when a clip that the sequence had at the start gets another place or
  leaves, or when the axis gets another time base. It writes nothing, and the notice below appears.
  While a seek is possible, the rest of the drag then moves the playhead. The rule is the same for a
  change behind the segment, where a release could write before.

  A released trim that waits for its frame compares the places when that frame arrives. When a clip
  has another place then, the trim writes nothing, and the same notice appears. An undo can bring
  each clip back before that. Each PTS then names its time again, so a trim that still waits can
  write.

  A clip that joins the end of a sequence of several clips changes no place, so the trim goes on
  when the axis keeps its time base. When a second clip joins one clip, the source of the playback
  changes, and the trim ends as before.
- **Escape** returns through `seekToFrameIndex` to the frame of the start playhead.
- (Added on 2026-09-24.) **A secondary press** on an edge, and a Control press on macOS,
  opens the context menu of the segment (ADR 007) and never starts a trim.
- **A trim that cannot finish.** (Changed on 2026-11-02: on a sequence, the 3 seconds also
  count the attach and the calibration of a cold switch that the release waits for. A slow file
  can then end in the notice, and the next trim works because the clip is loaded. A cold switch
  does not drop the trim, as the note of 2026-10-28 says. A playback error ends the switch and
  drops it.) If no frame `J` arrives within 3 seconds of visible time
  after the release, counted as the anchor wait of ADR 003 counts it, or if the calibration,
  the source or the segment changes before it arrives, the trim is dropped, and a short
  notice says "The trim was not applied." (Added on 2026-12-28: the notice also appears when the
  timeline store refuses the boundary.) Escape and a cancel by the browser drop the trim
  with no notice. While a trim drags, Mark In, Mark Out, Delete, Undo and Redo do nothing,
  and Escape cancels the trim instead of finishing the segment (ADR 026).
- (Added on 2026-10-14.) **Select several segments.** While a trim drags, Select All
  (`primary` with `A`) also does nothing, because it would change the selection from the
  segment of the trim (ADR 045). A press with the primary modifier on an edge never starts a
  trim. Its click adds the segment to the selection or removes it.
- (Added on 2026-12-28.) **An audio source.** The rule of ADR 109 gives the PTS of each step, and
  the player reports the same PTS. So the release writes the PTS of the step that holds the target
  at once, and it waits for no report. The preview of the edge shows this PTS, and not the playhead.

## Consequences

- A boundary always comes from a presented frame or from a stored boundary, never from a
  pixel position. (Changed on 2026-12-28: it can also be a junction of the sequence. In an audio
  source, it can also be the PTS of a step, ADR 109.)
- The commit of a trim can wait for one decoder answer after the release. The preview of the
  edge shows the target in the meantime.
- The edge area gets the resize cursor again.
- One trim is one undo step.
