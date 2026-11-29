# 078. Carry the frame step cue to the frame that the step shows

- Status: Accepted
- Date: 2026-11-28
- Deciders: capric98
- Amends: ADR 019, ADR 022, ADR 052, ADR 062

## Context

A frame step plays a short burst of the source audio at the new frame (ADR 019). On
2026-11-28 a review of the cue found two kinds of frame step that played no burst:

1. **A step across a join.** At the last frame of a clip, a step forward goes to the first frame
   of the next clip, and a step back from the first frame goes to the last frame of the clip
   before it (ADR 052). The sequence makes that step with `seekToPts`, an exact seek. An exact
   seek stops the cue and requests none.
2. **A step that the calibration released.** A step before the first frame of a new element waits
   for the calibration anchor (ADR 022). The calibration runs the step in the same call that makes
   it ready. At that moment the cue cannot take the request:
   - The hidden `<audio>` element of ADR 019 mounts only in the render after the calibration
     leaves "calibrating". ADR 019 already lists that step as silent.
   - The PCM cue of a native source on macOS starts in an effect after the calibration is ready
     (ADR 062).

   A step across a join to a clip of another native source takes this path, because the new
   source needs a new element that calibrates at its first frame. A source that plays through a
   `MediaSource` knows its anchor before its first frame (ADR 046), so its seek runs at once.

The review also found that the cue of a step that waits in the seek queue (ADR 022) sounds when
the step arrives. The picture of that step comes when the running seek ends, so the burst can
come before its frame, by the time of one seek.

## Decision

### A request before the cue is ready

- The element cue keeps a request that arrives while it has no element. It keeps the latest
  request, for at most `SCRUB_HANDOFF_MS`, 1000 ms. When its element attaches in that time, it
  plays the request. A stop, which every other action of the store sends (ADR 019), forgets the
  request. The store also stops the cue when it detaches the element of the step, so a request
  never reaches the cue of the next source.
- When the router installs a cue (`setScrubCue`), it takes the request that the element cue keeps,
  and gives it to that cue. The PCM cue of a native source on macOS gets the released step in
  this way. The PCM cue then waits for the PCM of the target, as for every request (ADR 046).

### A step across a join

- `SeekOptions.stepCue` gives the direction of the frame step that an exact `seekToPts` shows.
  The store then requests the step cue at the target of the seek, after it sends the seek. A
  scrub seek ignores the option.
- The sequence sets the option on the three steps across a join of ADR 052: forward to the first
  frame of the next clip, back to the last frame of the clip before, and forward from a clip
  whose extent is an estimate. It leaves the option out for a held backward step, which plays no
  cue (ADR 019).
- A step across a join to an element that fails waits as a seek for a later element of that
  source. That later element answers another action of the user, so the sequence drops the
  option, as it drops the play intent of that seek.
- A seek that the store defers during the calibration keeps the option. The deferred seek
  requests the cue when it runs. When the frame of the step is the frame that the anchor shows,
  the store sends no seek, and it requests the cue at the anchor.

### Not changed

The cue of a step that waits in the seek queue still sounds when the step arrives. The cue could
wait for the seek of its frame to start. But during a series of quick presses each press replaces
the queued seek, so only the last press would sound. The burst comes before its frame by the time
of one seek at most.

## Consequences

- The hand-off also carries the drag burst of a scrub seek that waits for a new element. Before,
  the element cue dropped it.
- In a development build, React mounts the hidden element twice. The second mount finds no
  request, so the step that the calibration released makes no sound there on the element cue. A
  release build mounts the element once.
- A single step across a join requests a burst at its frame, on every kind of source.
- The step that the calibration releases reaches the element cue and the PCM cue. This removes
  the limit of ADR 019 for the step that the store deferred during the calibration. A new PCM
  cue plays it when the PCM of the target arrives within the wait of ADR 046, 1.05 seconds. The
  application has not measured that time for a new cue yet.
- A request that no cue takes in 1000 ms goes. A source without audio mounts no element and
  installs no cue, so its requests go in this way, with no effect.
- The cue of a step that waits in the seek queue can come before its frame, by the time of one
  seek.
