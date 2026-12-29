# 022. Draw the playhead at the seek target, and run one seek at a time

- Status: Accepted
- Date: 2026-09-22
- Deciders: capric98
- Amends: ADR 019
- Amended by: ADR 035, ADR 039, ADR 046, ADR 052, ADR 063, ADR 074, ADR 078, ADR 107, ADR 108,
  ADR 109

## Context

The user reported two faults in the timeline.

1. The playhead does not follow a seek at once. A click on the ruler calls `seekToPts` or
   `seekApproximate` in `src/features/playback/store.ts`. The action assigns
   `currentTime` and sets `presentedFrame` to null. ADR 003 forbids an optimistic inferred
   PTS, so the store then waits for `requestVideoFrameCallback`. While it waits,
   `TimelinePanel` draws the playhead from the approximate clock, and that clock still
   holds the old position. The playhead moves only after the video presents the new
   frame. The position that the user sees therefore depends on the decoder.
2. The user cannot drag the playhead. The ruler and the track surface have only a click
   handler.

A drag gives a fast series of seek requests. A media element stops a seek that is not
complete when it receives a new `currentTime`. If each pointer move assigns
`currentTime`, no seek completes, and the picture does not change until the user releases
the pointer.

Premiere and similar editors separate two things. The playhead follows the pointer at
once. The picture samples that position as fast as the decoder permits. The user always
sees where the seek goes, even when the picture is late.

## Decision

(Changed on 2026-10-28.) On a sequence of several clips, the table "What replaces the active
source" in ADR 052 gives the replacement for each rule here that names the active source.

### A display target that is not an edit position

The playback store gets one new public field, `seekTargetSeconds`. It holds the position
of the last seek request, in seconds from the start of the source. That is the same axis
as the ruler and the approximate clock.

Each seek action sets the field when it accepts a request: `seekToPts`,
`seekApproximate` and `seekNominal`. The timeline and the preview timecode draw this
field before all other positions. The order is:

1. `seekTargetSeconds`, when it is set.
2. The inferred PTS of `presentedFrame`, when calibration is `ready`.
3. The approximate clock.

The field is for display only. It is never an edit position. `canMarkIn`, `canMarkOut`
and `canSplitCurrentSegment` read their PTS from `presentedFrame` only, and they do not
read this field. Each seek action still sets `presentedFrame` to null. The edit actions
therefore stay disabled until RVFC reports the frame that the browser presented. This is
the ADR 003 rule. This decision does not change it. (Changed on 2026-10-02.) The `seeked`
event can now also restore a frame that RVFC reported before the seek, when that frame
holds the position of the element (the `seeked` rule below). The PTS of an edit still comes
only from a frame callback.

The store clears the field when the seek settles:

- In the `ready` state, it clears the field on the first RVFC callback that arrives while
  the element is not seeking and no seek is queued. After a queued seek starts, an RVFC
  callback for an intermediate frame can still arrive, and a cleared field would move the
  playhead back. (Changed on 2026-09-24. Before, the `ready` state never cleared the field
  on the `seeked` event.) The `seeked` event also clears the field when no seek is queued,
  the last seek was not a scrub seek, no navigation is deferred, and the frame of
  `presentedFrame` holds the position of the element. The HTML specification does not
  order the frame callback of a seek against the end of that seek, so the only callback of
  a paused seek can arrive while the element still reports `seeking`. That callback sets
  `presentedFrame` and keeps the field, and a paused element may present no later frame.
  The frame holds the position when it starts no more than 2 µs after the position, and:
  - on the frame grid, its ADR 028 index is the index of the position by the rule of the
    frame step, with 2 µs more margin, or it is the last frame of the extent in ticks
    (ADR 026) and the position has the next index. A step that the end clamped, Go to Out at
    the end of the extent, and a click at the right end of the ruler land on the index of
    the last frame or on the next one;
  - off the grid, it starts less than one tick of the video time base, minus 2 µs, before
    the position. Every frame starts on a tick, and no two frames start less than one tick
    apart, so no other frame starts between that frame and the position.

  A tick of 4 µs or less is too fine for the tolerance, on the grid or off it, and the
  target is kept.

  The tolerance of 2 µs covers the rounding of the three values that the test compares: the
  frame time, the calibrated origin, which is itself a frame time, and the position that the
  element reports. A web view can round each of them to a whole microsecond, or truncate
  them. The extra margin of
  the index on the grid covers a clock that truncates: it can only raise the index of the
  position, so it never names an earlier frame, and the start test still refuses a later
  one.

  Without a nominal rate, the `seeked` event does not clear the field. On the grid the test
  does not use seconds alone: a container that rounds each PTS can start the next frame
  less than one interval after a frame start, so the late callback of the frame before a
  stored PTS would clear the field.

  (Added on 2026-12-28.) The last frame of the file also holds each later position, on the grid
  or off it, because no frame follows it. The store knows that frame only for a source that
  plays through a `MediaSource` (ADR 046). There, the controller appends the frames. When the
  appended data reaches the end of the file, the controller knows the start of the last frame
  (`lastFrameStart`). It forgets this start when a seek drops the data. It does not know it when
  it does not know the frames, as after a `moof` that did not parse. The rule needs this start,
  and the time of the frame must equal it to within 2 µs. The end of the video from the import
  (`videoEndPts`, ADR 052) is not enough. A frame before the last one can start less than one
  nominal interval in front of that end. The rule still needs a nominal rate and a tick of more
  than 4 µs. Before this change, Mark In and Mark Out could stay disabled there when the seek
  brought no frame callback. A test page in WKWebView showed this on an FLV with no audio, for a
  frame step and for End from the last frame. Other parts of this decision and of ADR 026 say
  that a target stays inside the last frame or behind it, or that this frame does not come back.
  A last frame that the store knows is the exception.

  (Added on 2026-10-02.) The `seeked` event can also restore the frame on screen. A seek
  that lands on the frame on screen may bring no frame callback, and every seek sets
  `presentedFrame` to null. Mark In, Mark Out and Split then stayed disabled until the next
  seek, and a user reported that fault. The store records the last frame that a frame
  callback confirmed: its `mediaTime` and the PTS that the store inferred from it. When the
  test above does not clear the field, and all of these conditions are true, the store tests
  that frame with the same rule:
  - The calibration is ready.
  - `presentedFrame` is null.
  - The store does not report playback, and the element reports that it is paused.
  - The conditions of the clear also hold: no seek is queued, the last seek was not a scrub
    seek, and no navigation is deferred.

  When that frame holds the position of the element, the store sets `presentedFrame` to it
  and clears the field in the same update. The PTS of that frame came from its own callback,
  so the store infers no PTS from `currentTime`, and ADR 003 still holds. The store does not
  change its record of distinct frames. A later callback of the same frame repeats its
  `mediaTime`, so it is not a distinct frame.
- In all other states, it clears the field on the `seeked` event when no seek is queued.
  The same event updates the approximate clock.
- A scrub seek (see below) that settles does not clear the field. `fastSeek` lands on a
  keyframe, not on the target, and a cleared field would move the playhead from the
  pointer to that keyframe. The field is cleared when the exact seek at the end of the drag
  settles.
- `attach`, `detach`, `reset`, `syncUnready` and each failed seek clear the field.

### One seek at a time, and the latest request wins

The store runs one element seek at a time. When a request arrives and the element reports
`seeking`, the store does not assign `currentTime`. It keeps the request as the queued
seek, and it replaces any older queued seek. The `seeked` event starts the queued seek.
`play` starts a queued seek as an exact seek before it plays, so playback starts at the
last target and not at a keyframe.

Each seek that starts also completes. The picture therefore changes during a drag, at the
speed of the decoder.

`seekNominal` calculates its step from the queued target when one exists, and from
`currentTime` when none exists. A held arrow key therefore continues from the last
request.

(Changed on 2026-10-17.) A source that plays through a `MediaSource` (ADR 046) has one
exception. Its seek outside the buffered data stays `seeking` until a window delivers that data.
A request that is not a scrub sample therefore replaces the running seek at once in one case.
The target of the running seek is not buffered, and the window of that seek does not deliver the
new target. ADR 046 states the part that the window delivers. A forward frame step and the exact
seek at the release of a drag still wait in the queue. A scrub sample still waits in the queue,
so a drag still shows a picture each time a window arrives.

(Changed on 2026-11-30.) On macOS, a seek of such a source into buffered data can also not
complete. WKWebView sometimes never ends it (ADR 046, measurement 30), and the queued request
then never started. The wait for such a seek grows with its distance from the keyframe. When the
seek still runs after that wait, the queued request starts, or the seek gets one repair 3 ms from
its target. ADR 046 states the rule. When the store sends such a new seek, a seek that decodes
for longer than that wait does not complete.

(Changed on 2026-11-30, ADR 046 measurement 31.) On macOS, a request for such a source that
arrives within 20 ms after a `seeked`, while no seek runs, also waits in the queue. WKWebView
sometimes never ends a seek that starts 5 to 13 ms after a `seeked`. The end of the 20 ms starts
the request, unless a seek runs then: the request then waits for the `seeked` of that seek. A
request that keeps the playback running lets the element play on during that wait. The seek
over a gap, a play and the repairs of ADR 046 do not wait, and the seek over a gap and a play
start the request that waits. ADR 046 states the rule.

(Changed on 2026-12-27, ADR 108.) On macOS, the first paused seek behind a playback also waits in the
queue, for two animation frames. This is so for a source that does not play through a `MediaSource`. A
play of the user does not wait, and it starts the request that waits.

(Added on 2026-12-27, ADR 107.) A seek to a PTS goes 3 µs behind the start of its tick, and at most
0.4 ticks. The web view can cut the target to its own time, and before this change it could then show
the frame in front. `seekTargetSeconds` stays the time of the PTS.

(Changed on 2026-09-23.) On the frame grid, the step aims at the middle of the target
nominal frame, not at its nominal start. Containers such as Matroska store each PTS rounded
to the millisecond, so a real frame can start after its nominal start. A target on the
nominal start then lies before the real frame, and the browser shows the old frame again.
A simulation of Matroska files found that repeat in about 37% of steps at 29.97 fps and in
about 70% at 23.976 and 59.94 fps.

- **When the grid applies.** All three conditions must hold:
  - The calibration is ready, so the first video frame is known.
  - The rate is constant: the average and the real frame rate agree, by the test that ADR
    028 uses. On a variable-rate source the nominal grid does not follow the frames. (Added on
    2026-12-27: a step of an audio source is 10 ms, and the grid treats it as a frame at 100 frames
    per second, ADR 109.)
  - The grid is exact for the time base: the margin of ADR 028 is one tick or 1 µs, not a
    quarter of the interval. On a coarse time base, such as 1/24 at 23.976 fps, a real frame
    start can lie most of a frame away from its nominal start.
- **The frame the step starts from.** When no seek is pending, no display target is set and
  a frame is on screen, the step starts from the frame on screen. That is the presented
  frame's time, measured from the calibrated first frame, times the rate, rounded to the
  nearest whole frame. On the grid a real frame start lies within one tick of its nominal
  start, so the rounding is exact. Otherwise, when a seek is pending, a display target is
  set, or no frame is on screen, the step counts from the pending target, or else from
  `currentTime`, rounded down after the margin of ADR 028. The pending target of an earlier
  step is the middle of a frame, so repeated steps advance by exactly one frame each.
- **What the display shows.** The element seeks to the middle of the target frame. The
  playhead and the timecode show the nominal start of that frame, so the playhead does not
  jump back by half a frame when the frame arrives. A target that the end bound pulled back
  shows the nominal start of the frame that contains it. A target that the lower bound
  raised shows its time. While a calibration holds, on the grid or off it, the display
  target of a step counts from the calibrated first frame. `seekApproximate`, and a step
  without a calibration, still count from the start of the browser timeline.
- **The audio cue.** ADR 019 plays the cue from the same target as the element, so a step on
  the grid starts its cue at the middle of the frame, about half a frame later than before.
- **The direction of a step.** A step that starts outside the bounds never moves against its
  direction. Inside the bounds, a step from the frame on screen can aim behind `currentTime`
  during playback, when the element has run past the frame that it last reported. The step
  then goes to the frame next to the one on screen, which is the frame that the user sees.
- **Off the grid.** The step keeps the relative target: the position it steps from plus the
  step count times the frame interval. The edge no-op then tests the position only.
- **The edges.** The clamps and the edge no-op still apply to the result. On the grid, a
  clamped target that stays inside the start frame also counts as the edge. (Changed on
  2026-09-24.) When the probe gives the extent in ticks, a forward step on the grid that the
  end bound clamped is also the edge when it starts at the last frame of the extent (ADR 026)
  or later, and the display of a clamped step shows that frame at most.
- **A picture that WebKit kept.** (Changed on 2026-11-24.) WKWebView can end the last seek of
  a quick series of steps back on the frame of the seek before it. `currentTime` reports the
  new target, but the picture and the frame callback keep the frame before, and no later
  callback comes. That callback arrives after `seeked`, so it clears the display target. The
  next step back then starts from the frame on screen, which lies after the frame of the
  element. That step aims at the position of the element. The edge no-op dropped that press
  and every press after it. The playhead stopped there, and no cue sounded. A seek to the
  position of the element, or 3 ms from it, does not move that picture.

  When all of these conditions are true, the step aims at the frame before the frame of the
  element instead:
  - The request is a relative step back.
  - The source is native and on the grid.
  - The target is at the position of the element. No bound and no direction rule moved the
    target, and the element is inside the bounds.
  - The element is paused and does not seek, no seek is pending, no display target is set,
    and a frame is on screen. The step therefore starts from the frame on screen.
  - The frame on screen starts after the position of the element. The picture and the
    element therefore disagree.
  - The frame before the frame of the element is inside the bounds.

  The step then sends one ordinary seek to another frame, so the picture moves. The picture
  skips the frame of the element once. The display target and the cue name the frame that
  the seek shows. The frame callback names the frame on screen, so a mark stays exact
  (ADR 003, ADR 026). The step adds no state. If the picture showed the frame of the element
  and only its callback was lost, a step of one frame goes one frame back from that picture.
  That is the correct step. A step of ten frames then goes one frame back from that picture,
  and not ten.

  The conditions keep the edge no-op in these cases:
  - A step forward keeps the edge no-op. The same state also comes from a video that ends
    before its audio. There the element stands after the last video frame, and that frame is
    rightly on screen. A typed frame (`seekToFrameIndex`) keeps the edge no-op too.
  - Off the grid no frame boundary is known. A source that plays through a MediaSource has
    the repair of ADR 046. Its real frames can be longer than the grid, so there a target at
    the element can lie in the frame on screen.
  - At the first frame, no frame lies before the frame of the element. The step back stays
    the edge no-op, and a step forward moves the picture.
  - A file can report a constant rate while its frames are uneven. A frame that starts in the
    middle of a nominal frame then rounds to the next nominal frame, and a step back from it
    aims at its own start. That frame holds the position of the element, so the edge no-op
    stays, as before this change.

  A seek to the frame on screen and then to the target also moves the picture, without the
  skip. This decision does not use it. Between the two seeks the store must keep a frame that
  the element left. That state interacts with marks, scrub seeks, playback and the `seeked`
  rule in rare orders of events.

  These measurements came from a 60 fps MP4 with B-frames in a WKWebView, with seeks issued
  as the store issues them:
  - Of 28 series of steps back, with one step every 17 or 33 ms, 2 to 4 ended with the
    picture on the frame of the step before. That frame is one frame after the target. Slow
    single steps over the same frames never did.
  - A seek to the position of the element, or 3 ms from it, brought a `seeked` and left the
    same picture.
  - A seek to the frame on screen and then to the target moved the picture to the target in
    9 tests of 9.
  - A seek to the frame before the target and back moved it too, and showed the frame before
    the target for a moment. That first seek is the seek that this rule sends.
- **Calibration lost during a step.** If the calibration leaves `ready` while a display
  target is set, the target moves to the axis of the browser timeline: the last accepted
  request, measured from the timeline start. After `play` there is no such request, so the
  target stays until the next `seeked` event or frame callback clears it.

On a coarse time base or a variable-rate source, the step keeps the relative target, and
the picture and the frame label can still repeat or skip a frame, as they did before this
change. Such sources are rare.

(Added with the real-frame step.) A live recording can meet the conditions of "When the grid
applies", and its frames can still lie off the grid. The probe gave an FLV of 1360 s as 30/1 on
a time base of 1/1000. Its first frame lies about 7 ms after the grid of the frames that follow
it. Most of the frames after it start 1 to 1.33 ms before their nominal start. From 19:28 the
frames come every 50 ms, and after 22:20 about every 45 ms. These measurements came from that
file:

- A replay of the step on those frames found forward steps that aimed inside the frame on
  screen. This was 48 % of the frames from 19:28 to 22:20 and 36 % after 22:20. At 30 fps, it
  was 0 to 6 frames a minute.
- In Chromium 152, a paused seek inside the frame on screen brought one frame callback with the
  same media time. So the store had that frame on screen again, and the next press aimed at the
  same place. The edge no-op dropped that press, and every press after it. The forward step
  stopped at that frame.
- The statement above that such a seek "may bring no frame callback" did not apply in that
  test: Chromium 152 brought a callback each time. WebKit was not measured.

A source that plays through a MediaSource (ADR 046) knows the start of each frame of its
buffered data. While a calibration holds, a relative step of such a source moves by these
frames:

- It counts from the frame on screen, by the rule of "The frame the step starts from" above, or
  else from the frame that holds the position the step starts from.
- It seeks into the frame that it reaches. The target lies halfway to the start of the next
  frame, and at most half a nominal interval after the start of the frame. For the last known
  frame, the interval in front of it takes the place of the next frame.
- The display target is the start of that frame, which its frame callback then reports.

The step keeps the rules of the grid, or the relative target, in these cases:

- The table does not know the frame that the step counts from or the frame that it reaches, as
  beyond the appended data.
- The target lies outside the bounds of the step, as for a frame that the extent leaves out.
  The clamp, the edge no-op and the display of ADR 026 then apply.
- The steps of a deferred navigation count nominal frames, as a deferred frame index does.
  This includes the presses during the calibration.
- An appended fragment gave no frame times, or a `moof` did not parse. The page then gives no
  frames until a seek drops the data.

A test page ran the store and the controller of this rule on that file in Chromium 152. Six
presses from 1181.149 s showed six new frames, forward and back. On the grid they showed none.
At 30 fps both rules showed the same frames.

These parts stay on the grid, for a later decision:

- `seekToFrameIndex`, the typed frame of ADR 028, and the frame timecode `FF`. On that file the
  frame timecode repeats about 30 % of the frames and skips about 30 %, also at 30 fps.
- The test at `seeked` that a frame holds the position. A step by real frames aims inside its
  frame. On the grid, the index of that position can differ from the index of the frame. Off the
  grid, the test needs a position less than one tick after the frame start, so it fails. When
  the frame callback arrives during the seek, the display target can then stay set until the
  next callback. Mark In and Mark Out read the frame on screen, so they stay available. Go to In,
  Go to Out and End can then seek again onto the frame on screen. (Added on 2026-12-28.) The last
  frame of the file is the exception (the `seeked` rule above).
- A video `traf` with no `tfhd` or no `tfdt` gives no fragment and no frame times. A step can
  then pass over its frames. The windows of FFmpeg always hold both boxes.

This supersedes two statements of ADR 021: that the step reads `currentTime` and adds one
nominal frame interval, and that calibration never enters that path. The step now reads the
calibration to choose the grid. ADR 021 still lets the step keys and buttons act without a
calibrated source. It also qualifies the axis that the section above gives for
`seekTargetSeconds`: while a calibration holds, the display target of a step counts from the
calibrated first frame, not from the start of the browser timeline.

A scrub seek that already started also counts as the pending target while it is the last
accepted request, because its `fastSeek` can land on a keyframe away from the target. `play`
then assigns its time as an exact seek, and `seekNominal` calculates its step from it.

### Navigation while the calibration is open

(Added on 2026-09-24.) While calibration is `calibrating`, `seekNominal`, `seekApproximate`
and `seekToPts` do not move the element (ADR 003). The store keeps one deferred request.
The flag `hasDeferredNavigation` is true while a request waits, and it is never true
outside `calibrating`.

- **Accepting a request.** A deferred request counts as accepted. It pauses the element as
  a seek does, sets `seekTargetSeconds` as its action would, keeps `presentedFrame` null,
  and requests no cue. A `seeked` event does not clear its target. (Changed on 2026-11-19.)
  It does not pause the priming play of ADR 003 on macOS. That play pauses at its first frame,
  before the anchor runs the request.
- **The latest seek wins.** `seekApproximate` and `seekToPts` replace the deferred request.
- **Steps add up.** `seekNominal` adds its frames to the deferred request, counted from the
  deferred seek or from the position of the element, one frame for each press as ADR 021
  requires. The count stays between the first frame and the frame that contains the end. A
  press past either end changes nothing and only pauses. (Changed on 2026-09-24.) When the
  probe gives the extent in ticks, the upper limit is the last frame of the extent (ADR 026),
  as it is after the anchor.
- **A frame index.** `seekToFrameIndex` defers as a seek to the first frame followed by that
  many steps.
- **When calibration becomes ready.** The request runs through the ordinary actions.
  - A ruler position becomes a `seekToPts` of the same elapsed time, with the rounding of
    the ruler, so the playhead does not move when the seek runs. A seek that carries
    `keepBrowserTimeline` stays a browser-time seek. (Changed on 2026-09-24.) The keyboard
    gives this option only to End on the approximate clock, on a source whose probe gives no
    extent in ticks (ADR 026). End then lands where it lands after the anchor.
  - A seek to the anchor frame is dropped, because that frame is on screen: a PTS at or
    before `videoStartPts`, or on the frame grid a target inside the first frame.
  - A seek followed by steps gives the element one seek. The seek target becomes the
    pending target, and one `seekNominal` with the net count replaces it.
- **When calibration becomes unavailable.** The request runs on the approximate clock. A
  PTS goes to its elapsed seconds, and then the steps run.
- **What drops it.** Attach, detach, reset, a loss of readiness, a failed seek, `play` and
  a play that the element starts by itself. `play` then plays from where the element
  stands, because a seek before the anchor would spoil the calibration.
- (Added on 2026-10-02.) **A second source.** The reload request of a stall (ADR 039) becomes
  a deferred request when the new element is ready. Its detach before the metadata, and the
  attach of a new element of the same source, do not drop it.
- (Added on 2026-11-25.) **A wait that runs out.** When the store permits an automatic
  recalibration (ADR 063), the deferred request becomes the request of a reload with no stall,
  and it runs at the anchor of the new element. Otherwise it runs on the approximate clock.
- (Added on 2026-11-25.) **The latest request at each report.** The request of a reload
  becomes the deferred request before the store reports the new element as ready. A navigation
  that the store runs at once, because calibration is not `calibrating`, drops a deferred
  request that still waits. So a seek that a listener sends when the store reports the element
  as ready, or calibration as `ready` or `unavailable`, is the latest request, and no older
  request runs after it (ADR 063).
- **The display of a deferred step** assumes the frame grid. If the calibration fails
  instead, the playhead moves by less than one frame when the step runs.

(Added on 2026-09-24.) `seekToPts` takes the option `{ extentEnd: true }`. Only End off the
frame grid gives it, and its target is then the last tick of the extent (ADR 026). With this
option, the seek does nothing when all of these conditions are true:

- The calibration is ready.
- The element does not play.
- A frame is on screen.
- No seek is pending: there is no display target, no queued seek and no scrub target, and
  the element does not report `seeking`.
- The element stands at or after the target, or at or after the duration that the element
  reports when that is earlier, within 1 µs. (Changed on 2026-12-27, ADR 107: within 5 µs.)

The frame that holds the last tick also holds every later position, so the frame on screen
is that frame, and a seek to it may bring no frame callback. The element never stands after
its duration, and a seek past it stops there, so the duration is the latest position that
the seek can reach. The test reads the position only, as the edge no-op off the grid does.
The option changes no other seek. A request that the store defers during the calibration
runs without the option, because at the anchor the element stands on the first frame.

### The stop point of a segment playback

(Added on 2026-09-24.) The playback store has one more public field, `playbackStop`. It holds
`inPts`, `outPts` and a phase, `playing` or `stopped`, or it is null. In the `stopped` phase
it also holds `restPts`, the PTS of the frame that the stop rested on, and
`windowEndSeconds`, the end of the seek-back window. `playSegment` sets it after it seeks to
`inPts` and plays (ADR 026). It is not a display target. The playhead and the timecode never
read it, and the other rules of this record do not change.

**The last frame.** On the frame grid, the last frame is the last nominal frame whose start
lies before `outPts` by more than the margin of ADR 028. This is `lastFrameIndexOfExtent` of
the ticks from `videoStartPts` to `outPts`, the rule of End (ADR 026). For an Out that a
frame presented, it is the ADR 028 index of the Out minus one. For an Out at the end of the
extent, it is the frame that End goes to, also when that frame is shorter than an interval.
An Out after the extent stops on the last frame of the extent. Off the grid, the last frame
is the frame that holds `outPts − 1`.

A segment cannot play in these cases:

- Its In lies at or after its Out, or its Out lies at or before `videoStartPts`.
- On the grid, its last frame lies before the ADR 028 frame of its In. Examples are a
  segment after the end of the extent, and a segment of one tick on a grid whose margin is
  one tick.
- When the probe gives the extent in ticks, its In lies at or after
  `videoStartPts + videoDurationTicks`, on the grid or off it.

**When the stop is reached.** (Changed on 2026-12-27: the tests of this part and of "A window
that presents no frames" are for a video. The player of an audio source finds its Out itself, and
the store then makes the stop, ADR 109.) The store tests each frame callback that arrives while no
seek runs or waits. This is the condition under which a frame callback clears the display target,
so a frame from before the seek to `inPts` is never tested. The `seeked` event does not test
the stop: a frame that arrives while the seek to `inPts` runs is not tested, and the next
frame of the playback is. The stop is reached at the first frame that meets one
of these conditions:

- On the grid, its ADR 028 index is the index of the last frame, or a later index.
- Off the grid, it starts at or after the last tick before the Out, `outPts − 1`, or
  `outPts` lies less than 1.5 nominal intervals after it. Without a nominal rate, only the
  first test applies.

**What the stop does.** The store pauses the element. When the frame is the last frame, the
pause is the whole stop, and the phase becomes `stopped`, with that frame and the end of the
seek-back window. On the grid, the last frame has the index of the last frame. Off the grid,
it is any frame that starts before `outPts`: the frame at `outPts − 1`, which proves the
last frame, or a frame that the prediction names. That frame can start before `inPts` when
it is the frame that holds `inPts`. When the prediction is right, which is the usual case,
the frame already holds `outPts − 1`, so a seek to that tick would land on the frame on
screen.

The position of the element does not decide whether the frame is the last frame. A frame
callback runs after the browser presented the frame, and the pause runs later still, so the
paused position can lie some frames past the last frame while the picture still shows it.
At 50 or 60 fps the delay is close to one frame. When the frame lies past the last frame,
because a callback came late or was skipped, the store clears the field and seeks back from
it: on the grid with the absolute frame step that `seekToFrameIndex` uses, off the grid with
`seekToPts(outPts − 1)`. That seek starts from another frame than the last frame, so it
brings a frame callback. Neither seek requests a cue.

**After the pause.** In the `stopped` phase, the element is paused. The seek-back window
ends 0.1 s after `outPts`, or one nominal interval after it when that is longer. When the
element paused after `outPts`, as after a stall of the page or with a decoder that lags, the
window ends at least one such distance after the position where the element paused, on the
calibrated mapping, so the frame at that position lies in it. The store reads that position
right after the pause; the margin covers an engine that reports it early. On the grid, the
window holds the indices after the last frame up to the index of the frame that holds its
end. Off the grid, it holds the frames that start at or after `outPts` and at or before its
end.

A frame in the window is a frame that the browser presented from a position that the element
reached before the pause took effect. It gets one seek back to the last frame, and the field
goes. That seek starts from a frame after the last frame, so it does not land on the frame on
screen. A frame of the stop keeps the field: on the grid, the last frame shown again; off the
grid, a frame that starts at or after `restPts` and before `outPts`. After an early
prediction, such a later frame lies in the segment at or before the real last frame, and it
can still lie before it. Any other frame, before the frame of the stop or past the window,
clears the field with no seek.

Every seek of the store clears the field before it starts. A `seeking` event in the `stopped`
phase therefore comes from a seek that the store did not make, such as one from the media
controls of the system, and it clears the field. In the `playing` phase a `seeking` event
does not clear it, because the late event of the seek to `inPts` arrives there. A seek from
the system while the segment plays therefore keeps the stop, and a frame past the last frame
is pulled back. So does a frame callback that finds the
element playing before its `play` event arrived.

(Changed on 2026-10-18.) The seek over a gap of a source that plays through a `MediaSource`
(ADR 046) keeps the field. It continues the playback that the user started. In the `stopped`
phase the element is paused, and the page asks for that seek only from a seek into a gap. That
seek cleared the field: a seek of the store clears it before it starts, and the `seeking` event
of a seek from the system clears it.

**A window that presents no frames.** A hidden or minimized window presents no frames, so no
frame callback stops the playback. Each `timeupdate` in the `playing` phase, while no seek
runs or waits, therefore compares the position with `outPts` on the calibrated mapping. When
the position lies 0.1 s or more past `outPts`, and also one nominal interval or more past it,
the store pauses. When the last frame of the segment is the last frame of the video, the
pause ends the segment playback and the field goes, with no seek. On the grid, that is the
last frame of the extent by the rule of End. Off the grid, `outPts` lies at or after
`videoStartPts + videoDurationTicks`. Otherwise the store seeks to the last frame, counted
from the position.

On a visible window, the frame callbacks stop the playback first, because at the usual rates
two or more of them come between the Out and that distance. While the decoder keeps up, the
picture follows the element clock, so a backstop that still acts seeks to another frame than
the one on screen. A decoder that lags, as with a heavy file that a web view decodes in
software, can leave the last frame on screen, and the seek can then land on it. The backstop
acts at the next `timeupdate`, which can come up to 250 ms later, and later still in a
hidden window, where the engine can slow its timers.

**The end of the media.** When the element reaches its end, it sends `pause` and then
`ended`. In the `playing` phase, the first of the two ends the segment playback, and only
while the element reports `ended`. A late `ended` event of an earlier end therefore does not
end a segment playback that started after it. The field goes. The store does not seek in two
cases: when the last frame of the segment is the last frame of the video, by the rule of the
previous paragraph, because the element ends with the audio, which can last longer than the
video, and the picture keeps the last frame of the video; and when `outPts` lies at or after
the position where the element ended, within 1 µs. (Changed on 2026-12-27, ADR 107: within 5 µs.) In
every other case the playback passed the Out with no frame callback, and the store seeks back to the
last frame.

**What clears it.**

- `play`, `pause`, `seekToPts`, `seekApproximate`, `seekNominal` and `seekToFrameIndex`. So a
  click, a scrub, a trim, a step, Home, End, Go to In, Go to Out and a typed timecode all
  clear it when they call the store, also when the store then moves nothing.
- A `playSegment` that passes its checks, also when its seek or its play then fails. A
  refused call changes nothing.
- A detach, a reset, `syncUnready`, and an attach of another element or source.
- A failed play, and a loss of the calibration.
- A `pause` event in the `playing` phase, while the element reports `paused` and not
  `ended`. This is a pause from the system. A `pause` event that finds the element playing
  again is the late event of the seek to `inPts`, and it does not clear the field.
- A `play` event in the `stopped` phase, or a frame callback in that phase that finds the
  element playing.
- A `seeking` event in the `stopped` phase. In the `playing` phase it keeps the field.
- The end of the media in the `playing` phase.
- The seek back of the stop itself, and the pause of the backstop.
- A frame callback that finds that the segment no longer holds a frame.
- In the `stopped` phase, a settled frame that is neither a frame of the stop nor in the
  seek-back window.

An edit of the timeline does not clear it. Mark Out, Delete, Undo and Redo change a segment
with no seek, so a segment playback keeps the Out that it started with when one of them moves
or removes that Out while the segment plays. A trim seeks, so it ends the playback.

**What the user sees.**

- On the grid, the playback normally stops on the last frame with no seek. When a frame
  callback comes late or is skipped, or when the browser presents a frame in the window after
  the pause, the browser shows that frame briefly, and the store then seeks back. The
  playhead does not draw a frame that the store seeks back from, because the display target
  of the seek is set in the same call.
- Off the grid, the playback also stops with no seek on a proven or predicted last frame. A
  late prediction lets the Out frame show briefly, and the store seeks back from it. An early
  prediction pauses one frame or more before the last frame. When the element had moved on,
  the browser presents a later frame, which lies in the segment when it lies before the Out
  and is pulled back when it lies in the window. When the element had not moved on, the
  playback rests one frame or more early. The seek to `outPts − 1` after a frame at or after
  the Out starts from another frame, so it brings a frame callback. End keeps its own limit
  off the grid (ADR 026).
- On a hidden window, the sound can play past the Out by 0.1 s, or by one nominal interval
  when that is longer, and up to one `timeupdate` interval more.
- If the calibration becomes unavailable while the segment plays, the field goes, and the
  playback continues as a normal playback.
- Three rules need a check in the built application, in WKWebView and in WebView2: that a
  paused element whose picture moves past the last frame always brings a later frame
  callback, that the position read right after the pause is within the margin of the real
  paused position, and that the engine never sends a `seeking` event of its own on a paused
  element.

### Scrub mode: keyframes and sound during a drag

`seekToPts` and `seekApproximate` take the option `{ scrub: true }`. The timeline sets it
for each sample during the move of a drag. It clears it for the seek at pointer down and
for the seek at release. A click is therefore one exact seek, and it never goes through
scrub mode. A drag is an exact seek at pointer down, scrub seeks during the move, and an
exact seek at release.

A scrub seek uses `HTMLMediaElement.fastSeek` when the element has it. `fastSeek` goes to
a nearby keyframe, so a long-GOP source shows more pictures during a drag. WKWebView has
`fastSeek`. WebView2 does not, and a scrub seek there assigns `currentTime`. The final
seek always assigns `currentTime`, so the drag ends on the exact frame. The store never
drops an exact seek because a scrub seek to the same time came before it: the scrub seek
went to a keyframe, not to that time.

A scrub seek plays a burst through the ADR 019 controller. The store requests the burst
when the seek starts, and not when it queues the seek. The sound therefore has the same
cadence as the picture. The direction is the sign of the move from the last burst target,
or from the last exact seek when that came later. The exact seek at pointer down is
therefore the start point of the first burst of a drag. The store makes no request for a
zero move. It also drops a scrub request that repeats the time of the last accepted
request. The continuation rule of ADR 019 makes a slow
forward drag sound continuous.

(Changed on 2026-10-02.) A scrub sample whose direction is backward requests no burst. It
stops a burst that sounds. A backward drag made a stutter of short forward pieces, as a held
backward step did (ADR 019). The store still records the target of the backward sample, so
the direction of the next sample is measured from it. A forward drag does not change.

(Changed on 2026-09-25.) The store sends each scrub burst with the kind `drag`. The
controller of ADR 019 then continues a drag burst only while the element is at most 0.1
seconds behind the target, so the sound of a drag stays near the pointer. A frame step has
a longer lag limit, so a held key near real time stays continuous. A drag in Chrome was not
measured. After a seek, the clock of Chrome stands still longer than the drag limit allows,
so a drag there starts a new seek on most requests, as it did before this change.

This amends ADR 019. ADR 019 makes `seekNominal` the only action that requests a burst,
and it makes `seekToPts` and `seekApproximate` stop a burst. After this decision, both
actions request a burst in scrub mode. An exact seek, from a click or from the end of a
drag, still stops the burst.

### The pointer gesture

A primary-button pointer down on the ruler or on the uncovered track starts a gesture, and
the surface captures the pointer. The gesture sends at most one sample for each animation
frame. A move counts only after the pointer is 3 CSS pixels or more from the pointer-down
position. A click with a small jitter is therefore still one exact seek. The playhead in the track row has a narrow hit area above the segments, so the user
can drag the playhead also when it is over a segment. A segment button keeps its click, and
a click on it selects the segment without a seek.

A drag that the browser cancels, or that ends because seeking stops being possible, sends
one exact seek at the last pointer position. A drag therefore never ends on a keyframe.

(Changed on 2026-09-24.) The drag has three aids.

- **Snap.** A scrub sample, and the release or cancel of a drag, snaps to a boundary within
  6 px of the pointer: the In and Out of each segment of the active source, and the pending
  In. (Changed on 2026-12-28.) On a sequence of several clips, each junction is a boundary too.
  ADR 052 names it, but the code did not snap to it before. A snap to a junction seeks to the
  start of the later clip. Only a boundary inside the visible lane and inside the source extent
  can snap. The nearest boundary wins, and a tie goes to the direction of the drag. A snap seeks
  with `seekToPts` to the exact PTS of the boundary, never to a PTS from the pointer position,
  and only while the calibration is ready. The seek at pointer down of a click never snaps.
  Holding `Alt` (`Option` on macOS) turns the snap off. A read-only listener on the window
  follows that key in the capture phase. It never cancels the event, so the one keyboard
  layer of ADR 021 stays the only owner of key presses. A change of `Alt`, of the segments,
  of the pending In or of the calibration takes a new sample at once. (Changed on 2026-12-28.) On
  a sequence of several clips, a change of the segments or of the clips gives a new axis (ADR 052).
  The sample of a playhead drag then waits for the render of that axis. A sample before that render
  would mix the new boundaries with the origin and the extent of the old axis. Each new axis takes a
  sample of a playhead drag. An edit of the clips, such as an undo during the drag, can move a
  junction and no segment. A new axis takes a sample of a trim only when the trim cannot go on (ADR
  030). A line and a diamond show the snap while the playhead is drawn on the boundary. (Added on
  2026-12-28.) Each sample decides whether they show. A snap to a junction can load the later clip,
  and at that sample the playhead is not on the boundary yet. While the pointer then rests, they can
  stay hidden.
- **Auto-scroll.** Within 24 px of either edge of the visible lane, or past it, the view
  scrolls. It starts only after the drag enters that zone, or after it moves toward the edge
  inside the zone where it started. The speed grows with the distance past the start of the
  zone, up to a cap. Each step writes `scrollLeft`, reads the kept value back, and takes a
  sample at the pointer position clamped to the visible lane, so the playhead stays at the
  edge. The lane ends at its true, fractional edge, so a drag can reach the exact start and
  end of the source at any display scale. The follow of the playhead does not page while a
  gesture runs.
- **Hover line.** Over the ruler and the track, a thin line and an approximate time, marked
  with ≈, follow the pointer when no drag runs. They are a display only. They are never a
  seek target or an edit position.

A blur of the window also cancels a drag, with one exact seek at the last clamped and snapped
target. The cancel and the release use the same snap as the last sample, so a drag ends
where the indicator showed.

(Changed on 2026-11-27.) The playback store gives each segment playback that it accepts a
number, and it says of the last one whether it reached its stop (ADR 074): the store itself
ended the playback because of the stop point. The frame test and the clock test of the stop
do nothing for an element that something else paused away from the end of the media. An
`ended` event that comes when the element is not at its end is dropped. Play Segment changes
in one point. After each seek, the store first confirms the playback: a frame that lies at
most 0.1 seconds after the position of the element confirms it. Until then, the frame test of
the stop does nothing for one frame that lies more than 0.1 seconds after that position,
because such a frame can come from before the seek to the In. A frame with another time than
that frame confirms the playback too. After the playback is confirmed, each frame counts as
before (ADR 074).

## Consequences

- The playhead moves in the same frame as the click or the pointer move, on every
  platform.
- The picture changes during a drag. On macOS it shows keyframes. On Windows it shows
  exact frames at a lower rate.
- The preview timecode shows the target while a seek is pending. It then shows the time
  of the presented frame, which can differ from the target by less than one frame.
- The edit actions keep the ADR 003 behaviour. They are disabled while a seek is pending,
  and a mark always writes the PTS of the presented frame.
- A seek that lands on the frame that is already on screen may not cause an RVFC
  callback. In the `ready` state the target then stays until the next presented frame, or
  (changed on 2026-09-24) until the `seeked` event finds that `presentedFrame` holds the
  position of the element.
  The `presentedFrame` can be null or not null in that condition:
  - It is null when no frame arrived after the last request. The edit actions then stay
    disabled, as they did before this decision. (Changed on 2026-10-02.) In the `ready`
    state, on a paused element, the `seeked` event now restores the last confirmed frame
    when that frame holds the position (the `seeked` rule above). The edit actions are then
    enabled, and a mark writes the PTS of that frame. The frame stays null when the rule
    keeps the target: off the grid inside a frame, with a tick of 4 µs or less, and with no
    nominal rate. The restore is wrong in the same rare cases as the wrong clears listed
    below. There, the wrong frame can also be marked until the callback of the frame on
    screen arrives. These cases are now more frequent. A wrong clear needs a late callback
    that runs during the seek. A wrong restore needs only a frame that was the last one
    confirmed before the seek. An example is a click at the right end of the ruler, on a grid
    whose extent leaves out a real frame, while the last frame of the extent is on screen.
  - It is not null when an RVFC callback for an earlier seek arrived while the last seek
    ran. The last seek then landed on that same frame. The edit actions are enabled, and a
    mark writes the PTS of that frame, which is the frame on screen. (Changed on
    2026-09-24.) The `seeked` event of the last seek clears the target when that frame
    holds the position of the element. Otherwise the timecode shows the target, and the
    target is less than one frame from that frame.
- (Added on 2026-09-24.) When the only callback of a seek arrived while the element
  reported `seeking`, the `seeked` rule still keeps the target in these cases, until the
  next presented frame, as before:
  - Off the grid, a seek to a position one tick minus 2 µs or more after the start of its
    frame: a frame step, End with `extentEnd` (so the no-op of a second End does not
    apply), a click inside a frame, and the seek back of a segment playback to
    `outPts − 1` (the stop point above). Only a seek to a position from 2 µs before the PTS
    of a frame to less than one tick minus 2 µs after it clears the target there.
  - With a tick of 4 µs or less, on the grid or off it, no seek.
  - On the grid, with no `videoDurationTicks`: End on the approximate clock (ADR 026), and
    a step that the end position clamped. The element then usually stands one interval or
    more after the start of the last frame. This is mostly Matroska and WebM.
  - On the grid, a position more than one index past the last frame of the extent, and an
    extent that ends more than the margin after the last real frame (ADR 026).
  - On the grid, a position just before a frame start that lies at or after its nominal
    start, or less than about 2 µs before it, within the margin of ADR 028. For example, on
    a Matroska file at 29.97 fps with millisecond timestamps, a click at 1000 ms gives index
    30 while frame 29 is on screen, because frame 30 starts at 1001 ms. On that grid this is
    the last tick before about half of all frame starts.
  - No nominal rate.

  Wrong clears remain only in rare cases, and each one lasts until the callback of the frame
  that the seek shows, which is a different frame:
  - On the grid, when the extent leaves out a real frame, a seek into the index just after
    the extent, with a late callback of the last frame of the extent. The bound allows that
    index for the three seeks named above, and at the `seeked` event nothing tells a missing
    frame from a real one.
  - A position up to 2 µs before the start of the frame that a late callback reports, when
    the web view shows the frame before it. A seek on a time base whose ticks are not whole
    microseconds, such as 1/90000, can land there when the web view truncates the seek
    time, and so can a frame step off the grid. (Changed on 2026-12-27, ADR 107.) A seek to a PTS no
    longer lands there on a time base of 1/133333 or coarser.
- (Added on 2026-09-24.) The `seeked` rule reads `currentTime` at the `seeked` event. The
  HTML specification sets the position before that event. If WebView2 truncates positions
  instead of rounding them, a position can read up to 1 µs low, which the 2 µs tolerance
  still covers. This needs a check in the built application, in WKWebView and in WebView2.
- During a drag on macOS, `presentedFrame` holds a keyframe while the target holds the
  pointer position. The two can be a whole GOP apart. The exact seek at release ends that
  state.
- The `seeked` event can run after a newer seek started. `syncSeeked` therefore does
  nothing while the element reports `seeking`. The `seeked` event of the running seek
  starts the queued seek.
- A drag during playback pauses it. The playback stays paused after the release.
  (Changed on 2026-10-02: ADR 035 supersedes this. A click during playback keeps playing, and
  a drag resumes playback at its release when it played at pointer down.)
- The timeline does not scroll when a drag goes past the visible edge. That is a possible
  later step. (Changed on 2026-09-24: the auto-scroll above does this now.)
- The pending In region follows the same displayed position as the playhead: the seek
  target first, then the presented frame. This is a display only. Mark Out and every
  other edit action still read `presentedFrame`. (Changed on 2026-09-23. Before that,
  the region followed `presentedFrame`. Each seek sets `presentedFrame` to null until
  the next frame callback, so the region disappeared on every click and frame step, and
  it flickered while an arrow key was held.)
- (Added on 2026-09-24.) Two more displays read the pending-seek state. The In and Out
  badges of the preview show only while `seekTargetSeconds` is null, a frame is on screen,
  playback is paused and the calibration is ready, and they compare the exact PTS of
  `presentedFrame` with the stored boundaries. The segment duration of the transport bar
  reads `presentedFrame` for a pending In, as Mark Out does. Neither display reads the
  target itself, so neither can name a frame that is not on screen.
