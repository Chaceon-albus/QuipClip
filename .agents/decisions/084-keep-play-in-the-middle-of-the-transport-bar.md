# 084. Keep Play in the middle of the transport bar

- Status: Accepted
- Date: 2026-12-16
- Deciders: capric98
- Amends: ADR 082
- Amended by: ADR 091, ADR 115

## Context

The transport bar was a grid of three columns, `1fr auto 1fr`. The play group was in the
centre column: Previous step, Play, Next step and Play Program. The left column held the
history and the mark groups. The right column held the segment group, Export Frame, the mute
toggle with the volume slider, and the duration readout of the segment at its right end.

An outer column of `1fr` does not become narrower than its content. When the content of one
outer column needed more than half of the free width, that column became wider. The centre
column then moved to the other side. In the window at start of ADR 082, 1098 pixels wide, the
duration readout that a Mark In shows moved the controls about 37 pixels to the left in
English. The readout of a current segment and its label had the same effect.

Play was also not in the middle of the play group. Play Program is after Next step (ADR 074),
so Play was 24 pixels to the left of the middle of the group.

The user saw the controls move when a new In mark showed the duration. The user asked that the
controls always keep a centred layout, with Play/Pause in the middle, and accepted a larger
minimum width of the window for it.

## Measurements

The method of ADR 082 applies. A Chromium browser on macOS showed the page. A copy of the
duration readout was at the end of the transport bar, and the width of the bar changed one
pixel at a time. Each label is the widest label for its count of digits that ADR 082 found.
"Narrowest bar" is the narrowest bar in which no control and no text goes past its column. A
column ends where the padding of 16 pixels at each end of the bar starts. Each readout had a
duration of 12 characters. Play was in the middle of the bar at each measured width.

| Language | Readout                  | Narrowest bar |
| -------- | ------------------------ | ------------- |
| English  | none                     | 960           |
| English  | "New segment duration"   | 1220          |
| English  | "Segment 5 duration"     | 1191          |
| English  | "Segment 20 duration"    | 1205          |
| English  | "Segment 200 duration"   | 1220          |
| English  | "Segment 2000 duration"  | 1235          |
| English  | "Segment 20000 duration" | 1250          |
| Chinese  | none                     | 980           |
| Chinese  | "新片段时长"             | 1180          |
| Chinese  | "片段 20000 时长"        | 1180          |

At a bar of 1235, each outer column was 571.5 pixels wide. The left column held 431 pixels of
controls in English and 444 in Chinese. The right column held 434 pixels of controls. With
"Segment 2000 duration" in English, it held 571.2 pixels, which left 0.3 pixels free. A web
view that draws the text a little wider puts the end of the readout into the padding of the
bar. In a page of 1235 by 1062, the centre of Play was the centre of the bar, and no control
moved when that readout showed.

A bar that is narrower than its content takes the missing width from the two outer columns in
equal parts. A readout that needs a bar of 1250 therefore goes past its column by 7.5 pixels
in a bar of 1235.

This record did not start the application. It did not measure the real window on macOS or on
Windows.

## Decision

1. Play is alone in the centre column. Previous step is the last control of the left column.
   Next step and Play Program are the first controls of the right column. The gap between the
   columns is 8 pixels, the gap of the play group, so the space between two controls does not
   change. The order of the controls in the page does not change, so the order of keyboard
   focus and of a screen reader does not change.
2. The outer columns are `minmax(0, 1fr)`. Their widths are equal and do not depend on their
   content. Play is therefore in the middle of the bar at each width. The duration readout and
   a change of its label move no control. A change of language changes the width of the
   controls in an outer column, so those controls move, but Play stays in the middle.
3. The minimum width of the main window is 1235, the narrowest bar that holds each readout up
   to segment 9999 in its column. `TRANSPORT_BAR_FULL_WIDTH` in `src-tauri/src/main_window.rs`
   holds 1235. A test checks that each configuration file has the same value as `minWidth`.
   The minimum height stays 640.
4. The size at start follows the rule of ADR 082 with the new width: unit 76, a window of 1242
   by 1062 with a picture of 1216 by 684. The configured size, which the window uses when the
   system reports no primary monitor, is 1242 by 1062.

(Changed on 2026-12-21.) ADR 091 moves the duration readout from the right end of the bar to the
left end of the left column. It also adds the Subtitles button to the right column on macOS. Play
stays in the middle, and the readout still moves no control. The narrowest bar that holds each
readout up to segment 9999 is now 1228 pixels wide. The minimum width stays 1235, and the size at
start does not change. The widths in the rest of this record are those before ADR 091.

ADR 115 adds the AI button after the volume slider. The two outer columns
keep the same width. The size at start and the minimum width do not change.

## Alternatives

**Keep `1fr auto 1fr` and keep the space of the readout free at all times.** No control moves
when the readout shows. But Play stays to the left of the middle in a window that is narrower
than the centred layout, and a longer label can still move it. The user asked for Play in the
middle.

**Keep the play group in the centre column, with a free space at its left.** A free space as
wide as Play Program and its gap puts Play in the middle of the group. The bar then shows an
empty space between the mark group and Previous step. The split of the group gives the same
position of Play with no empty space.

**A minimum width for segment numbers of up to three digits.** 1220 gives unit 75, a window of
1226 by 1053. At the minimum width, the readouts of segments 1000 to 9999 would go past their
column, into the padding of the bar. ADR 082 keeps each readout up to segment 9999 in the room
that the bar gives it, and this record keeps that rule.

## Consequences

- Play is in the middle of the transport bar at each width of the window. The duration
  readout and its label move no control. A change of language moves the controls of an outer
  column, but not Play.
- The minimum width of the window is 1235, where it was 1024. A work area that is narrower than
  1235 gets a window that is wider than the work area. A screen of 1366 by 768 at a scale of
  1.25 has a work area of less than 1093. A screen of 1920 by 1200 at a scale of 1.75 has a work
  area of about 1097. The minimum width of 1024 fitted both.
- The window at start is 1242 by 1062, where it was 1098 by 981. A work area of 1920 by 1032 or
  of 1920 by 1055, such as a screen of 1920 by 1080 with a task bar or a menu bar, does not
  hold that height. The height is then cut to the work area, and the picture shows with a band
  at each side. At a height of 1032, the band is about 27 pixels at each side.
- A readout of a segment number of five digits needs up to 1250. It goes past its column by up
  to 7.5 pixels at the minimum width, and by up to 4 pixels at the width at start. The padding
  of 16 pixels at the end of the bar holds that, so the readout still shows in full.
- Content that becomes wider than its column goes into the padding of the bar, and past the
  edge of the bar when it needs more than 16 pixels. A new control or a longer label in a new
  language can do that. No test checks this. A change to the controls of the bar, to their
  labels or to the readout needs a new measurement, and a new minimum width when the bar needs
  more room.
- The widths of the controls on Windows were not measured.
