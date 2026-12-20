# 086. Style the scroll bar of the timeline on macOS

- Status: Accepted
- Date: 2026-12-19
- Deciders: capric98
- Amends: ADR 020

## Context

ADR 020 gives thin scroll bars in the palette to Windows only. On macOS, WKWebView draws the
system scroll bar, which follows the system setting "Show scroll bars".

The default value of that setting is "Automatically based on mouse or trackpad". With a
trackpad, the system scroll bar is an overlay. It takes no height, and the system hides it
when the view does not scroll.

After a zoom, the timeline can scroll horizontally. The wheel zooms the timeline. A
horizontal gesture and the wheel with Shift pan it (ADR 007). The user zoomed the timeline.
The scroll bar showed, and then the system hid it. The user found no way to show it again,
except another zoom. So the user could not move the visible part of the timeline.

On the Mac of the user (macOS 27.3, WebKit 22626), a test page in a `WKWebView` held two boxes
with `overflow-x: scroll` and content wider than the box. The scroll bar of the plain box took
0 pixels of the box height. The scroll bar of the box with `::-webkit-scrollbar` rules took
8 pixels. So WebKit draws the styled scroll bar as a scroll bar that is not an overlay.

## Decision

1. On macOS, the horizontal scroll bar of the timeline takes the thin scroll bar of Windows:
   an 8 pixel lane with a transparent track, and a round thumb in the palette.
2. The rule applies to the scroll container of the timeline only. Each other scroll bar on
   macOS stays the system scroll bar, as ADR 020 says. The rule finds the container by an
   attribute inside `:where()`, so the shared rule keeps its specificity on Windows.
3. Windows and Linux do not change.

## Consequences

- On macOS, the lane of the scroll bar of the timeline is always there. Its thumb shows while
  the timeline is wider than the view, with each value of the system setting. When the
  timeline is not wider than the view, as after Fit, the lane shows no thumb, as on Windows.
- On macOS, the scroll bar takes 8 pixels of the height of the timeline with each value of
  the system setting. Before this record it took 0 pixels with an overlay scroll bar, and
  15 pixels with "Always", as the comment of the timeline panel said. The track row is
  shorter or taller by that difference. The minimum height of the timeline (ADR 007) holds
  the 8 pixel lane.
- On macOS, the scroll bar of the timeline does not follow the system setting, and it does not
  take the look of the system scroll bar.
- This record did not start the application. It did not check the scroll bar in the real
  window on macOS.
