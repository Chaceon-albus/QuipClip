# 007. Show one source-PTS timeline and keep ordered half-open segments

- Status: Accepted
- Date: 2026-08-31
- Deciders: capric98
- Amended by: ADR 030, ADR 045, ADR 052, ADR 056, ADR 065, ADR 066, ADR 095

## Context

The user marks several source intervals. QuipClip joins those intervals in project order.
The source file stays unchanged.

The project needs durable source metadata and temporary playback state. Proxy paths,
browser object URLs, and calibration state depend on one machine and one application run.
They must not enter a project file.

## Decision

(Changed on 2026-10-28.) ADR 052 replaces the one-source axis. The axis is a sequence of
clips, and each clip places one source. A segment names a clip for its In and for its Out, and
`activeSourceId` is gone. The rules below for the current segment, the pending In mark, Split,
zoom, the edges and the menu still apply, on the sequence. The segment array stays the export
order. The table "What replaces the active source" in ADR 052 gives the replacement for each
rule here that names the active source.

Use one timeline whose horizontal axis is the active source's elapsed presentation time.
The segments for that source appear on the axis. The timeline can zoom and pan.

Each segment stores `sourceId`, inclusive `inPts`, and exclusive `outPts`. The project
segment array is the authoritative export order. `activeSourceId` is persisted and selects
the source shown on the ruler.

For the current one-source UI, timeline operations compare boundaries only within that
source. A future multi-source UI must not sort segments by raw PTS. It must preserve array
order.

Split at an inferred PTS `p` creates `[inPts, p)` and `[p, outPts)`. The split point must
be strictly inside the segment. Mark Out uses the current inferred PTS as the first
excluded frame. Exact inclusion of the final source frame needs discovery of its following
boundary.

The ruler uses source extent in this order:

1. Use `videoDurationTicks` with `videoTimeBase` when it exists.
2. Otherwise, use finite, non-negative persisted `approximateDurationSeconds`.
3. Otherwise, use a finite runtime `HTMLMediaElement.duration`.
4. Otherwise, show an indeterminate ruler and disable absolute click-to-seek.

Approximate extent can control layout and a browser seek request. It cannot create a
canonical edit boundary. An invalid approximate duration is unavailable and falls through
to the next source in the list.

The project stores `PersistedSource` objects. The runtime uses `Source` objects that can
also contain a proxy and other temporary state. Serialization must call an explicit
`toPersistedSource` projection for each runtime source. The projection constructs a new
object and lists every persisted field. TypeScript's `never` fields and structural typing
are not serialization controls.

For future multi-source output positions, calculate each segment duration with `BigInt`
and its source time base. Accumulate exact rationals or rescale exactly to a runtime common
time base. Convert to floating-point only for browser APIs and pixel layout. Do not persist
the common time base or segment timeline starts.

Multi-track editing remains out of scope.

### One current segment names the target of every edit

The timeline holds a `currentSegmentId`. Mark In, Mark Out, Split and Delete act on the segment
it names, and never on a segment inferred from the playhead position.

The reason is a fault the earlier model could not avoid. Split resolved to the first entry of the
array that contained the playhead, while the last such entry is the one painted on top, so with
overlapping segments Split cut a segment the user could not see. No rule for choosing between
overlapping segments fixes that. First-match and last-match are both guesses, and the user has no
way to tell which segment a guess will pick.

So the target is named rather than inferred, and overlapping segments become legal.

Mark In and Mark Out adjust the current segment's boundaries. **New Segment** (the interface now calls it Finish Segment) ends the current
segment, so the next Mark In starts a fresh one; the first segment of a session needs no press.
Clicking a segment on the timeline makes it current. **Delete Segment** removes it and leaves
nothing current, because selecting a neighbour automatically would make an unseen segment the
operand of the next Delete or Split, which is the ambiguity this rule removes.

(Changed on 2026-10-14.) ADR 045 lets the user select several segments, with `primary` and a
click or with `primary` and `A`. A selection of one segment makes it current, as before. A
selection of several leaves nothing current, so Mark In, Mark Out and Split still never guess a
target. Delete removes every selected segment, as one edit.

(Changed on 2026-10-02.) Mark In at or after the Out of the current segment finishes that
segment and marks an In point at the frame on screen. Mark Out makes the segment that it
completes current, and the playhead then stands on the Out of that segment. Before this change,
Mark In, Mark Out and Split were all disabled in that state, and the user had to press Finish
Segment first. A user reported that state as a fault. Mark In now acts as follows when a segment
is current:

- The frame is at or after the Out: Mark In finishes the segment and sets the pending In to the
  frame. This is one action, and it adds one history entry. The first Undo makes the segment
  current again with no pending In. A second Undo removes the segment, as before.
- The frame is before the Out and is not the In: Mark In moves the In, as before.
- The frame is the In: Mark In is disabled, because the move changes nothing.
- A stored PTS of the segment does not parse: Mark In is disabled.

A pending In alone still adds no history entry. The tooltip of Mark In says when a press
finishes the segment.

(Changed on 2026-10-04.) Two more actions finish a segment. A user asked for both.

- Mark Out on the Out of the current segment finishes that segment and moves no point. Mark Out
  leaves the playhead on the Out, so a second press of Mark Out at the same frame ends the
  segment. Before this change, Mark Out was disabled there, and the second press did nothing.
  The finish adds no history entry, as Finish Segment does for a current segment. The tooltip of
  Mark Out says when a press finishes the segment.
- Finish Segment with a pending In and a frame on screen after the In completes a segment from
  the In to that frame. Nothing is current after it. Before this change, Finish Segment dropped
  the pending In. The Out is the frame on screen, the frame that Mark Out writes (ADR 003,
  ADR 022). The action adds one history entry. Undo removes the segment and restores the
  pending In.

Finish Segment still drops a pending In when the frame on screen is at or before the In,
because no segment can end there (ADR 002). The user discards a pending In in this way. The
tooltip of Finish says which of the two a press does. While no frame is on screen, Finish
Segment with a pending In is disabled, as Mark Out is. A pending seek and a decode stall
(ADR 039) clear the frame. A fast press after a seek therefore does not drop a mark that the user
wanted to complete. With an unavailable calibration no frame can be marked, so the action drops
the mark.

A consequence: after the playhead moves past a pending In, Finish Segment no longer discards the
In. To discard it, the user moves the playhead to the In or before it, or selects a segment.
During a decode stall, Finish Segment cannot discard a pending In either. The seek that clears
the stall shows a frame again.

While a current segment resolves for the active source, there is no pending In mark. The two
fields describe the same thing — the segment being built — so they never both hold a value.

A split leaves the left half current. It already keeps the segment's identifier, so a split
touches no selection field and undo restores the same target with no special case. The right half
is the one under the playhead, so making it current would move the target under the operand the
user just used.

(Changed on 2026-11-26.) A segment can have a name (ADR 065). A split gives the name of the
segment to its two halves.

(Changed on 2026-11-26.) The user can change the export order in the Export Order dialog
(ADR 066). The array is still the only source of that order, and nothing sorts it without a
request of the user. The numbers `#N` count the segments of the export, as that record defines
them.

(Changed on 2026-12-23.) The undo history also holds the edits of subtitles (ADR 095). Such a
step changes no clip, no segment and no selection. Its Undo and its Redo do not need a preview
that is ready.

`currentSegmentId` restores through undo and redo only while the restored array still holds that
segment and it belongs to the active source. That rule is keyed on the source alone and not on
the source revision, unlike the pending In mark: segments survive a revision change and a pending
timestamp does not.

Clicking a segment selects it and does not seek. The playhead is the operand of every edit
action, so a selection click that moved it would reintroduce the surprise this rule removes. The
ruler is the click-to-seek surface.

(Changed on 2026-10-02.) The track lane seeks too, wherever no segment and no playhead hit
area lies above it. That includes the 8px above and below the source bar. Before this change
a press in those two bands did nothing, although the hover line showed a time there, and a
user reported it. A press on a segment still selects it and does not seek.

### Zoom and pan are view state

The zoom factor of the timeline is view state. It never enters the timeline store, the
undo and redo stacks, or the project file. A factor of 1 fits the whole source extent in
the panel. A larger factor makes the lane wider than the panel, and the panel scrolls
horizontally. The factor returns to 1 when the active source changes.

Two bounds apply. The lane is never narrower than the panel, so the minimum is 1. The
maximum is the smaller of a ceiling on lane pixels and a ceiling on pixels for each second
of source. An indeterminate source extent gives a maximum of 1, so a lane with no time axis
cannot zoom, and the panel does not take the wheel gesture away from the page.
(Changed on 2026-09-24.) The ceiling for each second is 200 px, or 8 px times the nominal
frame rate when the probe gives one, whichever is larger. The rate that feeds it is capped at
240 frames per second. At the maximum, one frame can then be 8 px wide, which the frame band
of ADR 028 needs. The ceiling on lane pixels still applies, so a long source can stop before
that width.

Zoom changes the CSS width of the lane. It does not change the time axis. Every layout
value stays a percentage of the source extent, so the layout helpers do not change, and the
two inverse maps read the lane rectangle at the time of the event, so they do not change
either.

The ruler lane and the track lane must always span the same rectangle. Both are
click-to-seek surfaces, and this record requires one coordinate to map to one time. One
width on the element that holds both rows makes that true by construction, and not by
agreement between two pieces of code. A later viewport model must keep that property.

(Added on 2026-10-02.) One coordinate must also look like one time. The playhead line is 2px
wide and centred on its position, in the ruler and in the track. Each part is placed by its
`left` value, with no translation, so no part lies at a half pixel and the two parts meet as
one line. The vertical strokes of the pending In marks are centred on the In in the same way:
the left stroke of the bracket, and both side borders of the dashed region. At Mark In the
playhead line then covers the In stroke exactly. Before this change the marks opened to the
right of the In, and a 1px ring around the playhead covered the stroke. The In then looked
offset from the position where the user marked it. The ring is in the timeline background
colour, and it now shows on the track line and on the frame band only while a segment is
current and no In is pending. Only the fill of the selected segment needs the ring for
contrast. The ruler line has no ring.

(Changed on 2026-10-04. The colour, the opaque trail and its gradient changed on 2026-10-14,
below.)
The pending In mark has its own colour, `--timeline-mark`. It is an
orange in the light theme and an amber in the dark theme, far from the teal of the playhead on
the hue circle. While an In is pending, the Mark In button takes the same tint. A user found the
mark hard to see right after Mark In, because the playhead stood on it in almost the same
colour. The mark is a 2px line over the full height of the track lane, centred on the In as
before. A 12px flag at the top of the lane points from the line into the segment that the In
starts. The playhead line is 2px wide, so the flag stays in view while the playhead stands on
the In.

The dashed region is gone. A user saw its right border beside the playhead, where it looked like
a second In mark. The engine snapped that border and the playhead line to device pixels on their
own. The dashes and the rounded corners also moved on each frame of playback, because a dashed
border spaces its dashes over the length of each side. A trail now fills the part of the source
from the In to the playhead, in the rectangle of a segment. It has no border at either end.
Its left end lies under the line of the mark, and its right end lies under the playhead line.
Its tint grows toward the playhead, and it hides the hatch of the source bar. Its fill lies under
the segments, so a segment that it crosses stays in view. Two solid edges lie above and below the
rectangle of a segment, where no segment covers them, so the extent of the trail also shows where
it crosses a segment.

(Changed on 2026-10-14.) The mark colour is now a teal of the palette. It is darker than the
playhead in the light theme and lighter in the dark theme. A user saw the orange mark as red, and
found it out of place in the teal palette. The user accepted the colour of the timeline, on the
condition that the mark stays easy to see. While the In is pending, the Mark In button takes the
same tint, as before.

The new colour has more contrast against the track and the segments than the orange had. Against
the playhead it has only 1.4:1 in the light theme and 1.3:1 in the dark theme. So the shape tells
the two apart: the flag stands beside the playhead line, where the playhead line draws nothing.
The border of a segment has almost the same colour as the mark. When the In lies on the edge of a
segment, the flag also tells the mark from that border.

The trail is lighter. The hatch of the source bar shows faintly through its fill, because the
track colour under its tint is at 70%. Its two edges are at 40% of the mark colour. The user found
the opaque trail heavy, and a part that is not a segment yet must not look solid.

(Changed on 2026-10-14, after the change above.) The tint of the trail is even along its whole
length: the mark colour at 16% over the track colour at 70%. Before, the tint grew from the In
toward the playhead. The user liked the lighter trail but not the gradient from left to right.
The user chose the even tint from three options. The other two were a stronger fill that hid the
hatch, and the two edges with no fill.

The wheel zooms, and it holds the time under the pointer in place. A gesture that is
clearly horizontal pans instead, and so does the shift key with the wheel. The panel gives
those gestures to the web view, which already scrolls the container.

(Added on 2026-09-24.) The height of the timeline is view state too. A splitter above the
timeline sets it, and the web view storage keeps it as an application preference. It is not
in the project file, the undo stack or the settings file. The default is 180 px. The minimum
is 108 px, which still holds the ruler, one track row and the thickest scroll bar. The
maximum leaves the preview at least 256 px, and the height is clamped again when the window
changes size. The stored value is the height that the user chose, so a window that grows
again gets it back. Only the track row grows, and the ruler keeps its height.

### The edges of a segment

(Added on 2026-09-24.) On a segment at least 24 px wide, the 6 px at each end is its own
control area, the edge. A pointer click on the In edge selects the segment and seeks to its
stored `inPts`. A pointer click on the Out edge selects the segment and seeks to its stored
`outPts`, the first frame after the segment. The seek has the condition of Shift+I and
Shift+O (ADR 026). A click on the body, and a click from the keyboard or from assistive
technology, only selects. A press and a drag on an edge do nothing more than a click, until a
later record adds drag trimming. The edge is not a Tab stop, and the hit area of the
playhead stays above the edges. No edit value comes from the pixel position of an edge.

### The context menu of a segment

(Added on 2026-09-24.) A segment has a context menu. A right-click on the body or on an edge
opens it. A Control click on macOS, and the Menu key or Shift+F10 on a focused segment, also
open it. The request selects the segment, as a click does, and it does not seek. A secondary
press on an edge does not trim the edge and does not seek to its boundary. On macOS the click
that follows a Control press does nothing. On Windows a Control click stays a plain click.

(Changed on 2026-10-14.) A request on a segment that is one of several selected segments keeps
the selection, and the menu acts on all of it (ADR 045). On Windows a Control click now adds the
segment to the selection or removes it.

The menu opens at the pointer. A request from the keyboard opens the menu at the bottom left
of the visible part of the segment. The menu does not open while a press, a scrub or a trim
of the timeline runs, while a dialog or a menu is open, or for a segment of another source.
A request that does not open the menu does not select the segment. While the menu is
prepared or open, a press on the timeline starts no scrub and no trim.

The menu is a native menu of the operating system. The segment cancels the `contextmenu`
event before the context menu rule of the window runs, so the menu of the web view never
opens on a segment. The rule of the window does not change for other elements. Escape and a
click outside the menu close it and change nothing else. ADR 026 gives the items.

### Motion and display aids

(Added on 2026-09-24.) A segment, the playhead and the pending In never animate their
position or size. They follow the time model with no delay. Only colour changes transition,
at the fast motion step of the design tokens. A segment that appears in the list of the
active source fades in, by opacity only: Mark Out, the right half of a Split, and an Undo or
Redo that brings a segment back. The first list after a source loads is the baseline, and a
zoom, a scroll, a selection, a trim or a Mark on the current segment does not replay the
fade. After a Split, the cut point flashes once. With reduced motion, neither the fade nor
the flash runs.

(Added on 2026-10-28.) The audio envelope of ADR 056 is a translucent layer above the segments
and below the clip labels. It takes no pointer events. It grows while its data comes from the
backend. That growth is data, not an animation, so it has no transition and reduced motion does
not change it.

The gutter of the track row shows the number of segments and the total export duration. They
come from the same selectors and the same formatter as the Export button (ADR 024), so the two
totals always agree.

On the exact frame grid, while one frame is at least 8 px wide, a dashed box one frame wide
follows the Out edge of the current segment. It shows that the Out frame is not in the
segment (ADR 002). It is hidden while a drag trims that segment. It is display only and takes
no pointer events.

## Consequences

- The user can see each segment in its original source context.
- The source ruler is not an output timeline.
- Project order and source position remain separate concepts.
- Runtime caches cannot leak through generic object serialization.
- A separate ordered list can support future cross-source reordering.
- Zoom and pan need no change to the project file, the timeline store, or the layout
  math.
- A change to the way the lane takes its width must keep the two seek rectangles equal.
