# 107. Show the right picture in a cut MP4 and after each seek

- Status: Accepted
- Date: 2026-12-27
- Deciders: capric98
- Amends: ADR 003, ADR 022, ADR 026, ADR 046, ADR 103
- Amended by: ADR 108

## Context

Two faults of the preview put a wrong picture under a PTS.

**A cut MP4.** In this record, a cut MP4 is a file that a program cut without a new encode, such as FFmpeg with `-ss`
and `-c copy`. It starts at the keyframe in front of the cut, and an edit list hides the pictures between this
keyframe and the cut. The store takes the first frame callback after the load for the picture of `videoStartPts` (ADR
003). On macOS, a muted play brings this callback. In a cut MP4, WebKit starts this play at the next keyframe. The
store then took a later picture for the first one, and each mark was up to one keyframe interval off. With some files
no callback came, and the status bar said that marking is not available.

**A seek to a PTS.** Such a seek went to the exact start of the picture (`seekToPts`). The web view converts the
seconds to its own time. With a time base such as 1/90000 or 1/15360, the result can lie just in front of the picture.
The web view then showed the picture in front of the right one.

## Measurements

All measurements are of 2026-12-27 on macOS, in a hidden WKWebView. Measurements 1 to 3 used a page with only a
`<video>` element. The other ones used the page code of the application, with a test server in place of Tauri. Each
picture showed its number.

1. **The two timelines of a cut MP4.** The cut can lie inside of a picture. FFmpeg gives the first PTS to the first
   picture that starts at the cut or behind it. WebKit counts its media time from the cut itself. So the first picture
   has a media time from 0 to less than one picture interval. It was 21.3 ms in one file. Before that time, WebKit
   shows the picture in front, and it reports the time 0. The answer of ffprobe does not have this difference. The
   tables of the file have it.
2. **The muted play.** The first callback named the next keyframe, 0.5 s to 2 s behind the start. In one file, 5 of 8
   runs had no callback. No callback came on that element later, also not after a seek and another play.
3. **One seek of the paused element in front of any play.** The seek went into the first picture. In 549 of 550 runs,
   the callback named this picture with its right time. The other run had no callback. When a play starts at the end
   of this seek, the callback can report the position of the clock in place of a picture.
4. **Two faults of WebKit at this seek.**
   - Some elements sent no callback, also not for a later seek or a play. The pictures were right. This was 13 of 33
     starts in files whose first picture is a keyframe, and 1 of about 50 starts in other files. After a new request
     for the callback, the later seeks had their callbacks.
   - A second seek that started before the first callback was lost in 22 of 24 starts. The first picture stayed on the
     screen. When the second seek started behind the first callback, 72 of 72 starts were right.
5. **The rule for the first picture.** FFmpeg hides pictures at the start of 23 of the 162 MP4 and MOV files of the
   tests. The rule of this record found exactly these 23. In each of them, FFmpeg gave the first PTS to the picture
   that the rule names. A second program that reads the tables gave the same times as the code of the application.
   Each first callback of measurement 6 had the time of the rule.
6. **Cut files in the preview.** Each test made seven seeks and a playback over 60 pictures.

   | Cut MP4                                               | Before                    | Right seeks now |
   | ----------------------------------------------------- | ------------------------- | --------------- |
   | Cut inside a picture, H.264, 1/15360                  | 23 pictures late, 0 right | 7 of 7          |
   | Cut inside a picture, HEVC                            | 23 pictures late, 0 right | 7 of 7          |
   | Cut inside a picture, variable rate                   | 23 pictures late, 0 right | 7 of 7          |
   | Cut inside a picture, 1280x720                        | 21 pictures late, 0 right | 7 of 7          |
   | Copy of an FLV, 60 pictures per second, first at 4 ms | 49 pictures late, 0 right | 7 of 7          |
   | The same, first at 3 ms                               | No marks                  | 7 of 7          |
   | The same, first at 16 ms                              | No marks                  | 7 of 7          |
   | Copy of an FLV, 30 pictures per second                | No marks                  | 7 of 7          |
   | Next keyframe at 0.5 s                                | No marks                  | 7 of 7          |
   | Next keyframe at 2 s                                  | No marks                  | 7 of 7          |
   | 60 pictures per second, 1/15360                       | No marks                  | 7 of 7          |
   | The first picture is a keyframe                       | No marks                  | 6 of 7          |
   | Cut at a keyframe, with no hidden picture             | 2 of 7 right              | 7 of 7          |

   The old code did not give the same result each time. In other runs, four of the files with no marks had marks that
   were 15 to 48 pictures late. In the files with hidden pictures, the calibration was now ready after 170 ms to 215
   ms. The playbacks brought 53 to 61 callbacks, and each of them named the picture on the screen, within 0.6 ms. The
   one wrong seek went to the picture that was already on the screen, in a start with no callback. This picture had no
   PTS, so marking was not available before the next seek.

7. **Seeks to a PTS.** Each test made 60 seeks to different pictures.

   | Source                                  | Right before | Right now |
   | --------------------------------------- | ------------ | --------- |
   | MP4, 1/15360, 30 pictures per second    | 19           | 59        |
   | MP4, 1/15360, 60 pictures per second    | 20           | 59        |
   | MP4, 1/90000                            | 19           | 60        |
   | MP4, 1/10000000                         | 57           | 60        |
   | MPEG-TS, 1/90000, two files             | 40           | 60        |
   | FLV, 1/1000                             | 60           | 60        |
   | Three of the cut files of measurement 6 | 0            | 60        |

   The two wrong seeks were each the first seek of a run, and they kept the old picture. The old code also did this,
   in the runs of the first three files (see "Consequences").

8. **A cut MP4 as the second clip.** In five such files, a playback over the join and a click into the clip showed the
   right pictures.
   - Play Program (ADR 074) sends the seek of its part and the play at once, in front of the first callback. In the 15
     parts of this test, each PTS belonged to the picture on the screen. With the old code, 12 of 16 parts were 22 to
     48 pictures late.
   - A click on the first picture of the clip while the first clip plays sends no seek, because the new element stands
     there. The playback then started at the next keyframe, 23 pictures late, in two of three files. With a seek in
     front of this play, the first PTS was the one of the second picture, in each of the five files. The first picture
     gets no PTS there, because the store does not use the first callback behind a play.
9. **The time of the import.** One MP4 had 12 hours with 60 pictures per second. The import read this time and made
   the check of ADR 103 in 11 ms. The file was in the memory of the computer.

## Decision

### The first picture of a cut MP4

On macOS, the import reads the media time of the first picture from the tables of each MP4 and MOV file
(`read_facts`). It reads the `moov` once, for this time and for the check of ADR 103. The two share the limit of 2 s.
The rule is:

1. The edit list of the video has one edit with media, at the normal rate. Empty edits can lie in front of this edit.
2. At least one picture starts in front of the media time of the edit. At least one starts at that time or behind it.
3. The first picture is the earliest one that starts at that time or behind it. Its media time is the length of the
   empty edits, plus its distance from the media time of the edit.

The result of the import then has `firstPictureTime`, an exact fraction of a second. A file that hides no picture has
no such time. A project file does not hold it, because each open of a project imports its sources again.

(Changed on 2026-12-27, ADR 108.) A file with no edit list whose first picture starts behind 0 has this time too.

For a file with this time, the page does not wait for a frame to know the anchor:

- The time is the known anchor of the source, as for a source that plays through windows (ADR 046). The calibration is
  ready when the metadata loads.
- The store sends one seek of the paused element to `videoStartPts` in place of the muted play. A request that already
  moves the element shows its own picture, so this seek is not necessary then.
- The first callback is a check of the anchor. When its time is more than half a tick from the anchor, and more than 2
  µs, marking is not available in this element. The hidden picture reports the time 0, so half a picture is too much
  here. As in ADR 046, a play in front of this callback turns the check off. So does each seek that does not go to the
  first PTS. The second picture can start one tick behind the first one, also when ffprobe reports two equal frame
  rates.
- The first callback behind a play gives no PTS, because it can report the position of the clock (measurement 3). The
  next callback gives one.
- A play of an element that got no seek sends the seek to `videoStartPts` first (measurement 8).
- The store gets a `seeked` event of the element only behind the first callback, because this event starts a seek that
  waits. New seeks wait during this time too (`holdSeeks`). A play does not wait, and it sends its seek at once
  (measurement 8). When no callback comes within 100 ms, the page requests the callback again, and the store gets the
  event (`firstPictureWait.ts`). This rule is for the two faults of measurement 4.

Every other file keeps the muted play and its first callback. On Windows, the import does not read the time, and the
preview works as before.

### The target of a seek to a PTS

A seek to a PTS goes 3 µs behind the start of its tick, and at most 0.4 ticks (`SEEK_AIM_SECONDS`).

- WebKit cuts the target to 1e-7 s, and Chromium to 1 µs. In Chromium, the start of the picture and the time of the
  first picture can each be 0.5 µs off. The sum is 2 µs, so 3 µs are enough.
- Some seeks go to the tick in front of an Out point, and the next picture can start one tick later. So the target
  stays inside its tick. Below half a tick, the target also rounds back to its PTS. This is not always true for the
  position that a web view reports after the seek.

`seekTargetSeconds` stays the time of the PTS, so the timeline shows the same position as before. Two tolerances
change with the target:

- The position of the element after a seek to an edge now lies up to 3 µs behind the edge. So the tolerance of the
  tests at an edge is 5 µs, and no longer 1 µs (`NOMINAL_STEP_EDGE_TOLERANCE_SECONDS`).
- The repair of a seek that WebKit does not end looks for the frame of the target (ADR 046). A frame that starts up to
  0.1 µs behind the target now counts as this frame, and no longer up to 1 µs. With the old value, the last tick in
  front of an Out point counted as the next frame on a clock of 1/720000.

## Rejected alternatives

- **The anchor 0 for each cut file.** It is wrong by the time of the first picture (measurement 1).
- **The anchor from the first callback behind the seek.** The seek must go into the first picture, and its place is
  not known without the tables. A callback can also come late, or not at all (measurement 4).
- **A rule from the answer of ffprobe.** The count of the pictures times the picture interval is longer than the video
  in most cut files. But a cut at the end of a file does the same, and a variable rate can hide the difference. The
  rule also does not give the time of the first picture.
- **The muted play, and a seek back after a late callback.** Often no callback comes at all (measurement 2).
- **A seek to the middle of the picture, as for a frame step (ADR 022).** The target of a seek is not always the start
  of a picture. From the tick in front of an Out point, half an interval goes behind this Out point.

## Consequences

- On macOS, the marks and the seeks in a cut MP4 are right, and marking is available in it.
- A seek to a stored PTS, such as an In point, shows the picture of that PTS also on a time base such as 1/90000.

These limits are known:

- A cut MP4 works as before when the rule does not fit. Examples are two edits with media, another rate, and a
  fragmented file. It also works as before when the check of ADR 103 takes longer than 2 s.
- After a start with no callback, the first picture can have no PTS until the next seek. In one test, this next seek
  also kept the old picture. The later seeks were right.
- On a time base finer than 1/133333, the target lies less than 3 µs behind its tick. Chromium can then still show the
  picture in front.
- One limit is for Chromium and a time base between 1/250000 and about 1/150000. A seek to the tick in front of the
  picture on screen can end less than 2 µs in front of this picture. At the `seeked` event, the store then takes the
  old picture for the right one. The callback of the right picture corrects this. This comes from the code, and not
  from a measurement.
- A step or a seek to the end can take a last picture of less than 5 µs for the edge.
- A frame step off the frame grid keeps its exact interval (ADR 022), so it can still show the picture in front.
- A cut MP4 whose picture size changes plays through windows (ADR 103). Its pictures in front of the first keyframe at
  or after 0 still do not show.
- On macOS, the first seek behind the load of an MP4 with no cut can keep the old picture until the next seek. The old
  code did this in 14 of 72 loads, and the new code in 18 of 72. A page with only a `<video>` element does it too.
  This fault is older than this record. (Changed on 2026-12-27: ADR 108 repairs it. The test read the picture that
  came with the last frame callback, and not the picture on the screen.)
- There was no test on Windows or in the built application.
