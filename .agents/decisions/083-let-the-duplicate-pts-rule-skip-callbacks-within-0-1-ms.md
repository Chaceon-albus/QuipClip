# 083. Let the duplicate PTS rule skip callbacks within 0.1 ms

- Status: Accepted
- Date: 2026-12-16
- Deciders: capric98
- Amends: ADR 003

## Context

The user reported a macOS session with an MP4 that was converted from an FLV. During seeks, the
status bar changed to "Approximate position · marking unavailable". No seek and no play ended
that state. A new open of the project file ended it.

That line of the status bar shows when the calibration is `unavailable` and the store does not
permit a recalibration (`canRecalibrate` is false, ADR 063). One cause of it is the duplicate
PTS rule of ADR 003: when two frame callbacks with different `mediaTime` values infer the same
source PTS, the store denies precise editing for the source. The denial holds for each later
attachment of the source, so no seek and no play removes it.

The store compared the two `mediaTime` values for exact equality. Any difference, also one of
1e-7 seconds, made the two callbacks two distinct frames.

The measurement below reproduces that status with this rule. It does not prove that this rule
caused the session of the report. An open of a project resets the playback store, and the reset
keeps the denials. In one run of the application, a denial therefore also holds after the open.
A load of the page, at a new start of the application, ends it. The report matches this cause only if
the application started again before the open. This record did not confirm that.

## Measurements

A WKWebView on this Mac played two files natively, with the muted priming play of ADR 003.
Each file was an FLV with H.264 and B-frames that ffmpeg remuxed to MP4 with `-c copy`: one at
30 and one at 60 frames per second. Each MP4 has the time base 1/16000 s, frame times in whole
milliseconds and a first frame at 21 ms. The page applied the duplicate PTS rule of the store to
each frame callback. It computed a target at the start of a frame with the formula of the store,
`anchor + (pts - videoStartPts) × timeBase`. A target inside a frame was the start of the frame
plus 10.1 ms, or a random point in the frame.

1. A seek of a paused element reported the time of the frame that it showed. This held also
   when the target was inside a frame.
2. A seek that ended while the element played reported the target of the seek as `mediaTime`,
   cut down to a multiple of 1e-7 seconds. A target of 20.0311, inside a frame that starts at
   20.021, reported 20.0311. A target of 1.3539999999999999 reported 1.3539999.
3. For about 3% of the frame starts at 30 frames per second, the double of the target lies
   just below the start of the frame. Sometimes a callback after such a seek reported the same
   frame again at its own time, such as 1.3539999 and then 1.354. The two values infer the same
   PTS, and the rule denied precise editing for the source.
4. A paused seek with a play at once, which a segment playback from its In makes, gave the same
   pairs.

A run of 400 seeks that ended while the element played, onto frame starts and inside frames,
gave 4073 frame callbacks. It found 3 pairs of successive callbacks that infer one PTS. Each
pair was 1e-7 seconds apart. Plain playback gave none.

## Decision

The duplicate PTS rule of ADR 003 does not read two successive frame callbacks as two distinct
frames when their `mediaTime` values are not more than 0.1 ms apart. Such a pair does not deny
precise editing, also when the two callbacks infer one PTS.
`SAME_PRESENTATION_TOLERANCE_SECONDS` in `src/features/playback/store.ts` holds the value.

The inference does not change. Each callback infers its own PTS and becomes the frame on
screen, as before. For the pair of the measurement, the second callback has the same PTS, and
its `mediaTime` replaces the first one.

0.1 ms is 1000 times the step of 1e-7 seconds that WebKit cuts a time to. It is far below the
interval between two real frames: 1 ms at 1000 frames per second, and 4 ms for the short frames
that ADR 046 describes.

The rule compares the difference of the two `mediaTime` doubles with the double of 0.1 ms. Two
decimal times that lie exactly 0.1 ms apart can lie a little more or a little less than that as
doubles. For example, the doubles of 0.08 and 0.0801 lie 0.1 ms and about 3e-18 seconds apart.
Such a pair can therefore fall on either side of the limit. The measured pairs lie 1e-7 seconds
apart, far from it.

## Consequences

- The pair of the measurement no longer denies precise editing, so the status of the report
  does not start from this pair.
- With a time base finer than 1/10000 s, two callbacks that infer one PTS are always less than
  0.1 ms apart, so the duplicate PTS rule never fires for such a source.
- A denial from another cause still holds for each attachment of the source in the run of the
  application, as ADR 003 and ADR 063 state. This record adds no recovery from it.
- These limits stay, and this record does not change them:
  - The first callback after a seek that ends while the element plays reports the target, not
    the time of the frame. For a target inside a frame, the frame on screen can then infer a PTS
    that is not the PTS of the frame, until the next callback. A pause soon after the seek can
    keep that PTS on the frame. In a check with 6 such seeks, a pause 0 to 20 ms after the seek
    kept it 3 times, and no callback in the next 600 ms replaced it. A Mark In then takes that
    PTS.
  - For a time base whose step is half a frame interval or longer, a target inside a frame and
    the time of that frame can infer one PTS and lie more than 0.1 ms apart. The rule then still
    denies precise editing for the source. The measurement did not include such a source.
