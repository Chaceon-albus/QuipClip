# 002. Store edit points as source video presentation timestamps

- Status: Accepted
- Date: 2026-08-31
- Deciders: capric98
- Amended by: ADR 028, ADR 046, ADR 052, ADR 091, ADR 109

## Context

The old model stored edit points as integer indices on a synthetic frame grid. It built
that grid from `avg_frame_rate`. This model cannot represent the actual presentation times
of variable-frame-rate video. It also does not match FFmpeg's timestamp model.

Each video stream has a `time_base`. A presentation timestamp, or PTS, is an integer in
that time base. A source can start at a positive or negative PTS. Two sources can use
different time bases and unrelated PTS origins.

JavaScript cannot represent every signed 64-bit integer as a `number`. The project format
and the Tauri interface must not lose timestamp precision.

## Decision

Store each edit boundary as a source video PTS. The boundary belongs to the video stream
named by the segment's `sourceId`.

```rust
pub struct Pts(i64);
pub struct TickCount(i64);
```

```ts
type Pts = string & { readonly __brand: "Pts" }
type TickCount = string & { readonly __brand: "TickCount" }
```

(Changed on 2026-10-28.) ADR 052 moves the owner of a boundary from the source to a clip. A
segment names a clip for each boundary, and the boundary belongs to the video stream of that
clip's source. The rules of this record for the PTS do not change.

The JSON representation is a canonical decimal string. `Pts` accepts the full signed
`i64` range. `TickCount` accepts the non-negative `i64` range. Parsers reject whitespace,
leading plus signs, non-decimal text, and values outside these ranges.

Each persisted source stores this timing metadata:

- `videoTimeBase`, as the rational number of seconds per video tick
- `videoStartPts`, which can be null when ffprobe does not report `start_pts`
- `videoDurationTicks`, which can be null when ffprobe does not report `duration_ts`
- `approximateDurationSeconds`, for UI layout and browser seek estimates only
- optional reported frame-rate and frame-count metadata

`videoDurationTicks` describes the reported source extent. It is not an edit boundary. It
does not identify the end of the final presented frame.

(Changed on 2026-10-28.) Each source also stores `videoEndPts`, the PTS that follows the last
presented frame, or null (ADR 052). The probe reads it from the last video packets. It is an
exact end boundary, so an Out can be the end of a clip. That closes the gap that the
consequence "Exact inclusion of the final source frame needs discovery of its following
boundary" names.

`approximateDurationSeconds` must be finite and non-negative when it exists. An invalid
value is unavailable metadata. It cannot affect canonical project state.

(Changed on 2026-10-17.) `approximateDurationSeconds` counts from the first video frame, as
`videoDurationTicks` does (ADR 046). When ffprobe gives no stream duration, the probe subtracts
the lead of the video start over the container start from `format.duration`. FLV and Matroska
have their own rules in ADR 046. ADR 046 also gives a `MediaSource` this duration. That is a
browser value for seeks, so the rule above still holds.

(Changed on 2026-12-21.) `approximateDurationSeconds` can also give the end of the range that a
recognition of speech reads, when the probe gives no exact end (ADR 091). That range is not an
edit boundary, and no project state comes from it.

(Changed on 2026-12-27.) A source can have audio and no pictures (ADR 109). Its fields with `video` in
their names then describe its preferred audio stream, and its edit points are PTS of that stream.

(Changed on 2026-10-28.) The interval rules below, `inPts < outPts` and the duration formula,
apply to a segment on one clip (ADR 052). A segment that crosses a junction has an In and an
Out on two clips. Its duration is the sum of the durations of its pieces, each computed with
the time base of its own source.

A segment is a half-open source interval `[inPts, outPts)`. `inPts` is inclusive.
`outPts` is the PTS of the first excluded presented frame. A valid segment has
`inPts < outPts`.

The exact segment duration is `(outPts - inPts) * videoTimeBase`.

QuipClip uses `BigInt` and exact rational arithmetic for internal duration calculations.
It can instead rescale values to a runtime common time base when the rescaling is exact.
QuipClip converts exact values to floating-point seconds only at browser and UI
boundaries. It does not persist a project time base or timeline start.

Raw PTS values from different sources are not comparable. Code must first apply each
source's time base and compare exact durations or elapsed times.

V1 precise editing requires separately editable presented frames to have distinguishable
presentation timestamps. QuipClip does not add a frame ordinal to disambiguate equal PTS
values.

Every conversion that rounds a time value breaks a tie away from zero. `round(-0.5)` is
`-1` and `round(0.5)` is `1`. Both languages follow this one rule. TypeScript must not use
`Math.round` on a value that can be negative, because the ECMAScript specification breaks
that tie toward positive infinity, and an inferred PTS behind the calibration anchor is
negative. A tie that rounds two ways gives a different edit point for the same distance
forward and backward.

All conversions between browser numbers and PTS ticks use checked helpers. A conversion
rejects non-finite input and output. A number-to-tick conversion also rejects an unsafe
integer result. A tick-to-number conversion subtracts the source origin with `BigInt`
before it checks the safe-integer range. It also rejects a result that is not a valid media
element time. An approximate conversion cannot create project state.

(Changed on 2026-12-28.) The interface draws a PTS or a count of ticks as a place on the lane. The
two conversions to the seconds of such a place do not test the safe-integer range. A sequence of
audio files with unusual sample rates can have a common time base whose ticks are so short that this
range ends after less than two minutes (ADR 109). Above the range, the seconds have the precision of
a double, and their error is much less than one pixel. This error does not reach an edit point:

- The place of the pointer is an exact fraction of the extent in ticks. It rounds to the nearest
  tick. So the right end of the lane is the exact end of the extent.
- In a sequence of audio clips, the target of a seek also exists in the seconds of its own source,
  and there a double names each tick. The playback finds the step of the target there. The jumps,
  the trim and the frame band read the PTS of that step (ADR 109).

The conversions from seconds to a PTS keep the test, and the conversions with a calibration too.

The project keeps output frame rate in `renderSettings.frameRate`. This rate is a render
setting. It does not define edit positions.

## Consequences

- VFR edit boundaries preserve the source stream's presentation timing.
- The project and Tauri interface carry timestamps without JavaScript integer loss.
- Split at PTS `p` produces adjacent intervals `[inPts, p)` and `[p, outPts)`.
- Exact inclusion of the final source frame needs discovery of its following boundary.
- Frame-rate metadata can support diagnostics and nominal navigation only.
- Tests must cover signed `i64` PTS values, checked browser conversions, and time bases
  that differ between sources.
