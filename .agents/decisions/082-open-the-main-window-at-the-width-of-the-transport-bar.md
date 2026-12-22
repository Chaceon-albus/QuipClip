# 082. Open the main window at the width of the transport bar

- Status: Accepted
- Date: 2026-12-16
- Deciders: capric98
- Amends: ADR 081
- Amended by: ADR 084, ADR 091

## Context

ADR 081 opened the main window at the largest size that the work area of the primary monitor
holds, up to 1306 by 1098. A 16:9 picture filled the preview area of that window. On a work
area of 1920 by 1032, such as a screen of 1920 by 1080 with a task bar of 48 pixels, the window
was 1146 by 1008.

The user found the window too large at start. The user asked for the smallest window in which
each part of the interface shows in full. A 16:9 picture must also fill the preview area of
that window. "In full" includes the duration of the segment that the transport bar shows at its right end
after a Mark In (`SegmentDurationReadout.tsx`).

The rule of ADR 081 for the size of the window does not change. At the default timeline
height, a picture of `16 × unit` by `9 × unit` pixels needs a window of `16 × unit + 26` by
`9 × unit + 378` pixels. All sizes are in logical pixels.

## Measurements

A Chromium browser on macOS showed the page of the main window. Latin letters and digits use
the fonts that the application bundles, Geist and Geist Mono. Geist has no Han glyphs, so
Chinese text uses a font of the system, which was PingFang SC. Windows was not measured.

The measurement put a copy of the duration readout at the end of the transport bar and changed
the width of the bar one pixel at a time. "Fits" is the narrowest bar in which no control and
no text is cut off. "Centred" is the narrowest bar in which the play controls are in the centre
of the bar. Each readout had a duration of 12 characters.

The label of a segment has its number in it, and the digits of Geist do not all have the same
width. The measurement therefore measured the label of each segment number from 1 to 99999. The
table gives the widest label for each count of digits.

| Language | Readout                  | Fits | Centred      |
| -------- | ------------------------ | ---- | ------------ |
| English  | none                     | 957  | 1001         |
| English  | "New segment duration"   | 1087 | 1171         |
| English  | "Segment 5 duration"     | 1072 | 1142         |
| English  | "Segment 20 duration"    | 1080 | 1156         |
| English  | "Segment 200 duration"   | 1087 | 1171         |
| English  | "Segment 2000 duration"  | 1094 | 1186         |
| English  | "Segment 20000 duration" | 1102 | 1201         |
| Chinese  | none                     | 970  | 1028         |
| Chinese  | "新片段时长"             | 1080 | 1131         |
| Chinese  | "片段 20000 时长"        | 1080 | not measured |

In Chinese, each label up to segment 99999 is narrower than a duration of 12 characters, so the
duration sets the width.

Below 100 hours, the duration has 12 characters in the millisecond format. In the frame format
it has 11 characters up to 100 frames per second, and more above. In English the label is wider
than the duration: "New segment duration" over a duration of 13 characters also fit at 1087.

At 1034, the smallest width of ADR 081, the readout was cut off. The title bar, the preview,
the timeline area and the status bar showed in full at 1034.

At a window of 1098 by 981, the content box of the preview frame was 1072 by 603, which is
16:9. A window that is 1098 wide holds each readout up to segment 9999.

This record did not start the application. It did not measure the real window on macOS or on
Windows.

## Decision

The size at start is the window of the smallest whole unit that is not narrower than 1094 and
not smaller than the minimum size of the configuration. That is unit 67, a window of 1098 by
981 with a picture of 1072 by 603. `TRANSPORT_BAR_FULL_WIDTH` in
`src-tauri/src/main_window.rs` holds 1094, the width for the widest readout up to segment 9999.

(Changed on 2026-12-16.) ADR 084 keeps Play in the middle of the transport bar at each width.
`TRANSPORT_BAR_FULL_WIDTH` and the minimum width of the window are now 1235, so the minimum
size is 1235 by 640, and the window cannot be narrower than the bar. The size at start and the
configured size are unit 76, a window of 1242 by 1062. The rule of this section does not
change. The widths, the minimum size and the configured size in the rest of this record are
those before ADR 084. A readout that this record calls cut off by up to 4 pixels went into the
padding of 16 pixels at the end of the bar, and it still showed in full.

(Changed on 2026-12-21.) ADR 091 moves the duration readout to the left end of the transport
bar. The minimum size and the size at start of ADR 084 do not change.

A larger screen gets the same size. On a screen that does not hold it, each axis is cut to the
work area, and then raised to the minimum size of 1024 by 640. ADR 081 left a margin of 24
pixels in the work area. This record removes it: a work area of exactly 1098 by 981 gets the
window of 1098 by 981.

The configured size, which the window uses when the system reports no primary monitor, is
1098 by 981.

## Alternatives

**The narrowest window with centred play controls.** For each English readout up to segment
9999, this needs 1186, which is unit 73 and a window of 1194 by 1035. That is larger than the
window of ADR 081 on a work area of 1920 by 1032, and the user asked for a smaller one.

**A larger minimum size.** A minimum width of 1098 would keep each readout up to segment 9999
in full at each size. The user did not ask to change the minimum size, so it stays at 1024 by 640.

## Consequences

- On a work area in which ADR 081 gave a window larger than 1098 by 981, the window at start
  is now smaller: 1098 by 981 where it was 1146 by 1008 on a work area of 1920 by 1032, and
  where it was 1306 by 1098 on a large screen.
- A work area that is at least 1098 wide and less than 981 high cuts only the height. The
  picture then shows with a band at each side. ADR 081 gave a window of 1034 that the picture
  filled down to a height of 945. At a height of 945, the band is now 32 pixels at each side.
- When the readout shows in a window of 1098, the side columns of the transport bar are not
  equal, so the controls of the bar move to the left. For "New segment duration" in English,
  they moved by about 37 pixels. A window that is wide enough for centred play controls does
  not move them.
- The user can still make the window narrower than 1094. Below the width of a readout in the
  table, that readout is cut off, as before.
- A readout of a segment number of five digits can need up to 1102. When the window opens at
  its full width of 1098, such a readout can be cut off by up to 4 pixels.
- 1094 is a measured width of text. No test can compare it with a source. A change to the
  controls of the transport bar, to their labels or to the readout needs a new measurement, and
  a new value when the bar becomes wider.
- The width of Chinese text on Windows was not measured.
- The size is still exact only at the default timeline height (ADR 081).
