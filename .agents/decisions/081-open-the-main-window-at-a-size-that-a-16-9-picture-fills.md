# 081. Open the main window at a size that a 16:9 picture fills

- Status: Accepted
- Date: 2026-11-29
- Deciders: capric98
- Amends: ADR 020
- Amended by: ADR 082

## Context

The main window opened at 1440 by 900 logical pixels on every screen. A 16:9 picture did not
fill the preview area at that size. An empty band showed at each side of the picture.

The user asked for a window at start in which a 16:9 picture fills the preview area. The
padding of the preview pane stays around the picture.

The shell is one column: the title bar, the preview, the transport bar, the timeline area and
the status bar. Only the preview changes its height with the window. These sizes are fixed:

| Part                                           | Size | Source                       |
| ---------------------------------------------- | ---- | ---------------------------- |
| Title bar, height                              | 40   | `h-10`                       |
| Preview pane, padding at each side             | 12   | `p-3`                        |
| Preview frame, border at each side             | 1    | `--preview-frame-edges`      |
| Timecode row, height                           | 32   | `pt-2` and `h-6`             |
| Transport bar, height                          | 72   | `h-[72px]`                   |
| Timeline area, height on a fresh install       | 180  | `DEFAULT_TIMELINE_HEIGHT_PX` |
| Status bar, height                             | 28   | `h-7`                        |

The frame fits the ratio of the picture inside its border. The window therefore holds 26
pixels of width and 378 pixels of height that are not picture. For a picture of `16k` by `9k`
pixels, the window is `16k + 26` wide and `9k + 378` high.

Such a window is almost square. A window that is 1440 wide must be approximately 1173 high.
The smallest window above the minimum width of 1024 is 1034 by 945.

A change of the layout does not help much. Each pixel that leaves a fixed part lowers the
necessary height by one pixel. Only the default height of the timeline area can change, from
180 to its minimum of 108. That gives 72 pixels, and it makes the track row low. The layout
therefore stays.

One fixed size cannot fit every screen. A window of 1034 by 945 needs a work area that is 945
high. Many notebook screens have a lower work area.

The user chose a size that follows the screen. The other choice was one fixed size in the
configuration files.

## Measurements

A browser showed the page of the main window at three viewport sizes, with no video open. The
frame of the empty state is 16:9.

| Viewport     | Preview area | Frame        | Band at each side |
| ------------ | ------------ | ------------ | ----------------- |
| 1440 by 900  | 1416 by 524  | 930 by 524   | 243               |
| 1146 by 1008 | 1122 by 632  | 1122 by 632  | 0                 |
| 1034 by 870  | 1010 by 494  | 876.7 by 494 | 66.7              |

At 1146 by 1008, the content box of the frame was 1120 by 630, which is 16:9. The five parts
of the column were 40, 688, 72, 180 and 28 pixels high.

This record did not start the application. It did not measure the size of the real window on
macOS or on Windows.

## Decision

### The size at start

`src-tauri/src/main_window.rs` computes the size of the main window when the application
starts. It reads the work area of the primary monitor, in logical pixels. The work area is the
screen less the areas that the system keeps, such as the menu bar, the Dock and the task bar.

The picture is `16 × unit` by `9 × unit` pixels, and the unit is a whole number. The size is
the window of the largest unit that these three limits allow:

- The window leaves 24 pixels of each axis of the work area free.
- The unit is not more than 80. That is a picture of 1280 by 720 in a window of 1306 by 1098.
- The window is not smaller than the minimum size of the configuration, 1024 by 640. The unit
  is therefore not less than 63.

When no unit satisfies the three limits, the rule starts from the window of the smallest unit,
1034 by 945. It cuts each axis to the work area. Then it raises each axis to the minimum size.
A window with a cut height shows the picture with a band at each side.

| Work area    | Window       | Picture      | Band at each side |
| ------------ | ------------ | ------------ | ----------------- |
| 2560 by 1392 | 1306 by 1098 | 1280 by 720  | 0                 |
| 1920 by 1032 | 1146 by 1008 | 1120 by 630  | 0                 |
| 1728 by 1000 | 1082 by 972  | 1056 by 594  | 0                 |
| 1512 by 950  | 1034 by 945  | 1008 by 567  | 0                 |
| 1512 by 870  | 1034 by 870  | 875 by 492   | 67                |
| 1536 by 816  | 1034 by 816  | 779 by 438   | 115               |

Tauri centres the window on the primary monitor, as before.

### The build of the main window

Every configuration file marks the main window `"create": false`. The setup hook calls
`main_window::create`, which builds the window from its configuration on every platform. It
writes the computed width and height into a copy of the configuration first.

ADR 020 gave this build to macOS only, in `traffic_lights`. That module now only measures the
position of the window buttons. `main_window::create` writes the measured position into the
same copy of the configuration.

The configured size is the fallback. The window uses it when the system reports no primary
monitor. It is 1050 by 954, the window of unit 64.

### The numbers of the frontend

`main_window.rs` repeats the sizes of the table in the context. Most of them are classes in a
component, not constants. `src/components/layout/startupWindowSize.test.ts` reads the Rust
source and the component sources, and compares each size. The tests of `main_window.rs` check
that each configuration file has the flag, the minimum size and a fallback size that a 16:9
picture fills.

## Alternatives

**One fixed size, with `preventOverflow`.** Tauri cuts a window that is larger than the work
area. It cuts each axis alone, so a low screen keeps the full width. For a fixed size of 1146
by 1008, a work area that is 870 high then gives a band of 123 pixels at each side, not 67.

**A size that the page sets.** The page can measure the column, and it knows the stored
timeline height. But the window must then start hidden, or the user sees it change its size.
The page needs the permissions to set the size and to show the window. A page that fails
leaves the window hidden.

## Consequences

- The window at start is at most 1306 wide, where it was 1440. The timeline lane is shorter.
  The user can make the window larger. The application does not keep the size of the window
  between two starts.
- The size is exact only at the default timeline height. The stored height is in the storage
  of the web view, which Rust cannot read before the page loads. With a taller timeline, the
  band at each side shows again. A double click on the splitter restores the default height.
- A work area that is less than 945 high cannot hold a window that the picture fills. The
  picture then has a band at each side. The narrow width keeps the band small.
- Only a 16:9 picture fills the preview area. The frame takes the ratio of each picture, so a
  picture of another ratio shows with a band at two sides.
- The size is in whole logical pixels. At a scale that is not a whole number, such as 1.25,
  the system rounds the window to whole physical pixels. A band of less than one pixel can
  then stay on one axis.
- The size follows the primary monitor only.
- On Windows, the setup hook now builds the main window. Before this record, Tauri built it
  from the configuration, immediately before the setup hook ran.
- Linux reads the base configuration, which has the flag too, so the hook builds the window
  there. Linux keeps the native decorations (ADR 020), and they are outside the computed size.
  Linux is not a target.
- A change to a fixed size of the shell must change the constant in `main_window.rs`. The
  comparison test fails when only one side changes.
- A new part in the column needs a new constant. No test finds a part that the sum does not
  include. The measurement of this record, in a browser, finds it.
