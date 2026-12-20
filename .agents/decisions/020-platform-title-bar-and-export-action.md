# 020. Split the title bar by platform and keep one export action in it

- Status: Accepted
- Date: 2026-09-21
- Deciders: capric98
- Amended by: ADR 038, ADR 049, ADR 072, ADR 081, ADR 086

## Context

QuipClip draws its own title bar. No record stated why, or what each platform
gets. The rules existed only in one component and in two configuration files.

Tauri merges a platform configuration file over the base file. A platform file
replaces the whole `windows` array. It does not merge the entries of that array.
`src-tauri/tauri.macos.conf.json` and `src-tauri/tauri.windows.conf.json`
therefore repeat every window property. A file that listed only the difference
would discard the size, the minimum size and the drag-and-drop setting.

The two platforms need different chrome:

- macOS takes `titleBarStyle: "Overlay"` and `hiddenTitle: true`. The system
  draws the three window buttons over the top left of the web view. The system
  draws no title text.
- Windows takes `decorations: false`. The system draws nothing. The application
  therefore draws a minimize button, a maximize button and a close button.

The title bar has three zones. The left zone held the application icon, the
application name, a separator and the File menu. The centre zone holds the name
of the open file. The right zone held the window buttons of Windows. The right
zone held nothing on macOS.

The left zone starts 78 pixels from the left edge on macOS. The three system
buttons occupy that space. That reservation pushed the icon and the name to the
right, and the result looked unbalanced. The user reported it.

Export had one entry point, an item in the File menu. Export is the purpose of
the application. A user does it every session, and a menu item is a poor place
for such an action.

## Decision

The three zones carry different content on each platform.

The left zone holds only the File menu on macOS. It holds the application icon,
the application name, a separator and the File menu on every other platform.

macOS puts the identity of an application in the menu bar. A document window
there shows the name of the document. A window that repeats the name of the
application disagrees with every other application on that system. The centre
zone already shows the name of the open file, so the bar already carries the
identity the user needs.

The 78 pixel reservation stays. It is the width the three system buttons need.
The space to the left of the File menu is empty on macOS, and that is correct.

(Changed on 2026-09-24.) The three system buttons are centred vertically in the 40 pixel
bar. Tauri 2.11 cannot move them in a window that is already open, so on macOS the main
window is not created from the configuration (`create: false`). A setup hook measures the
close button of a hidden probe window of the same style, its height `h` and its distance
`b` from the bottom of the title bar, and builds the main window from the same
configuration with the vertical position `y = floor((39 − h) / 2) + b` and the horizontal
position 12. On macOS 26 and later that gives `y = 21`, which is also the configured
fallback. The reservation is 84 pixels: 12, three buttons at a 23 point spacing, and a 12
pixel gap. In full screen the buttons are hidden, and the reservation becomes the normal
12 pixel padding.

(Changed on 2026-11-29.) Every configuration file now marks the main window `create: false`,
and the setup hook builds the window on every platform, at a size that it computes from the
screen (ADR 081). `src-tauri/src/main_window.rs` holds that build. `traffic_lights` keeps the
measurement of the close button, and it writes the position into the configuration that the
build uses.

The right zone holds the export button, before the window buttons. The zone is
empty on macOS, so the button sits at the right edge there. The button sits to
the left of the minimize button on Windows. Both positions agree with the
conventions of their platform.

The export button and the File menu item call one handler. The dialog has one
mount, in the title bar component, so the button needs no new state.

The button is disabled only while no media is open. The export flow controller
examines the segments, the source revision and the `ffmpeg` installation. It
reports each failure with its own code. A second condition on the button would
duplicate a rule that already exists, and the two copies would disagree.

`src/lib/platform.ts` holds the platform test. It has a pure function that reads
a user agent string. It has a second function that reads the environment. The
pure function has unit tests. The title bar component held that logic before this
decision, as a private function, and no unit test covered it.

(Changed on 2026-10-02.) The Settings window has the title bar of the system on both platforms (ADR 038). This record still governs the title bar of the main window.

(Changed on 2026-10-02.) The main window stays movable while a dialog is open. The scrim of
the export dialog and of the confirmation prompts starts below the title bar, at the height
`--title-bar-height`, and the dialog centres in the area below it. The scrim has no blur. Radix
sets `pointer-events: none` on the body while a modal dialog is open, so the title bar takes the
pointer again. Its application controls, the File menu, Export and the file title, take no
pointer then, so a press on them falls through to the bar and moves the window. A press on the
bar keeps the focus in the dialog and does not close it. On Windows the three window buttons
work, and the close button takes the quit path of ADR 027. The Settings window sets the height
to 0, because it has the title bar of the system (ADR 038).

(Changed on 2026-10-02.) On Windows the undecorated main window keeps a 1 px border that the
system draws for its shadow. Its colour follows the dark mode flag of the window: light gray on
Windows 11 in the light theme, and dark on Windows 10 in the dark theme, where it stood out
against the light title bar. On Windows 11, build 22000 and later, the main window now sets
`DWMWA_BORDER_COLOR` to the `--border` token of the resolved theme of the application, `#c8d3d4`
in the light theme and `#263031` in the dark theme. The theme sync calls the command
`set_window_border_theme` at start and at each change of the resolved theme, also when the
system appearance changes under the System theme. The command takes only `light` or `dark` and
acts only on the main window. The Windows calls `DwmSetWindowAttribute` and `RtlGetVersion` are
declared by hand, as ADR 018 does for its calls, so no dependency is added.

- The colour replaces the setting of Windows 11 that shows the accent colour on window borders,
  for the active and the inactive window.
- Until the page runs its first theme sync, a few hundred milliseconds after start, the border
  has the colour of the system.
- Windows 10 has no attribute for the colour of the border. Its border does not change.
- The links to `dwmapi` and `ntdll` are not checked on macOS. A build on Windows checks them.

(Changed on 2026-11-26.) When the project has a file, the centre of the title bar shows the
name of the project file in front of the name of the video, with a dot for a modified project
(ADR 072). The File menu gets "Save" and "Save As…" after its Open item, and that item has the
label "Open…".

## Consequences

- The platform test reads the user agent. Everything that is not macOS takes the
  Windows branch. Linux therefore gets the Windows title bar.
- Linux has no configuration file of its own. It keeps the native decorations of
  the base configuration, and it also draws the application title bar. The result
  is two title bars. This is a known fault. Linux is not a target of version 1,
  and this record does not correct it.
- A change to one platform configuration file must repeat every window property.
  A reader who removes a repeated property removes it from that platform.
  (Added on 2026-11-29.) A window property that is added to the base file only does not
  reach macOS or Windows. `backgroundThrottling` (ADR 049) was such a property. A test in
  `src-tauri/src/main_window.rs` now checks that each platform file repeats every property
  of the base window with the same value.
- The export action has two entry points. A change to the export flow must keep
  both correct, because both call one handler.
- The title bar is the drag surface of the window. Every control added to it must
  take its own clicks. If a control does not, the user drags the window instead
  of operating the control.
- (Added on 2026-09-23.) The centre of the title bar shows the open file name, with the
  extension kept when the name is cut, and the number of segments. With no media, macOS
  shows a muted "QuipClip" and Windows shows nothing, because its left area already names
  the application. The native window title follows the file as "<file> — QuipClip", so
  Mission Control, the Window menu, the task bar and Alt+Tab name the file, although no
  platform draws that title in the window. This needs the `core:window:allow-set-title`
  permission. The full path is in a hover tooltip only, because a focusable title would
  stop the window drag.
- (Added on 2026-09-24.) While the window does not have the focus, `<html>` carries
  `data-window-inactive`, which the one focus listener of the window state sets. The title
  bar and the status bar then use quieter text colours, as native windows do, and the
  Windows window glyphs dim to 60 %. Every dimmed text keeps 4.5:1 and every glyph 3:1. The
  selected segment keeps its colour, because an open or save panel also takes the focus
  while the user still works on that segment.
- (Added on 2026-09-24.) `<html>` carries `data-platform`, `macos` or `windows`, from the
  platform test, before the first render. On Windows only, the scroll bars are thin and
  follow the theme, because WebView2 draws classic scroll bars that ignore it. macOS keeps
  the system scroll bars, which follow the system setting. (Changed on 2026-12-19.) The
  horizontal scroll bar of the timeline is the one exception on macOS: it takes the thin
  scroll bar of Windows. Its lane is always there, and its thumb shows while the timeline
  is wider than the view (ADR 086).
