# 003. Preview with the native video element and infer source PTS from RVFC

- Status: Accepted
- Date: 2026-08-31
- Deciders: capric98
- Amended by: ADR 039, ADR 046, ADR 052, ADR 063, ADR 074, ADR 075, ADR 083, ADR 107, ADR 108,
  ADR 109

## Context

Tauri uses the operating system web view. WebView2 and WKWebView support different media
formats. The native `<video>` element supplies audio playback and synchronization, but it
does not expose FFmpeg's raw source PTS.

`requestVideoFrameCallback` reports that the browser presented a frame. Its `mediaTime`
belongs to the browser media timeline. The browser can normalize or linearize the source
timeline. A callback can also be late or skipped.

QuipClip needs a defined mapping from a browser-presented frame to the source video PTS.
It must also support playback when ffprobe does not report `start_pts`.

## Decision

(Changed on 2026-10-28.) On a sequence of several clips, the table "What replaces the active
source" in ADR 052 gives the replacement for each rule here that names the active source.

Use the native `<video>` element when the web view can decode the source. Use an FFmpeg
proxy when the web view cannot decode it.

### Playback

Feed an HTML5 `<video>` element from `convertFileSrc()` over the Tauri asset protocol. The
element supplies audio and keeps sound and picture together.

The asset protocol is off by default. The application must set all of this:

- `app.security.assetProtocol.enable = true` in `tauri.conf.json`.
- A `media-src` entry in the CSP that permits `asset:` and `http://asset.localhost`.
- An empty static `scope`. The user opens an arbitrary file, so a static glob cannot cover
  it.

Rust extends the scope for each file the user opens, with
`asset_protocol_scope().allow_file(path)`, and for that file only. The application never
opens the scope to a directory.

(Found on 2026-09-23.) One exception exists, and the application does not cause it. The
window config sets `dragDropEnabled`, so Tauri takes native file drops. On each drop,
Tauri 2.11 itself adds every dropped file to the asset scope, and every dropped folder
recursively, before it sends the drop event to the page (`manager/window.rs`). The scope
API can add and forbid paths, but it cannot remove an added path. A forbid rule would also
block a file that the user opens from that folder later. The application therefore
accepts this grant. The asset protocol serves files only to this web view, and the CSP
loads no remote script. The grant lasts until the application exits.

(Changed on 2026-11-28.) ADR 075 replaces the handler of the asset protocol of Tauri with a
handler of the application. The URLs, the CSP, the configuration and the scope above do not
change. A single bounded range gets all of its bytes, up to 64 MiB. The handler of
Tauri sends at most 1000 KiB for each range. WKWebView fails an MP4 when it gets less than a
whole sample table.

(Changed on 2026-12-27.) An audio source has no frames, and it does not play in a media element (ADR
109). Its player plays the PCM of FFmpeg and reports steps of 10 ms in place of frames. The
calibration anchor is known.

### Decode check

The ffprobe result supplies the container, video codec, profile, pixel format, and bit
depth for a native-decode preflight. `canPlayType()` and the `video.error` event check the
decision at runtime.

(Added on 2026-09-23.) A third runtime signal covers a web view that plays the sound of a file
but decodes no picture and fires no error, as WebView2 does for HEVC without the codec
extension. When the element reports a width of 0 at `loadedmetadata` while the probe reports
a picture, the pane waits before it marks the source ready. A `resize` with a width, or a
presented frame, proves a picture. After 1.5 seconds, frame data with a width of 0 fails the
source. With no frame data, the pane waits again, and at 6 seconds it takes the ready path, as
it did before this check. The failure panel names what failed: the codec, a container that
the platform does not open, or a file that could not be read.

### PTS calibration

QuipClip calibrates each preview source when it loads:

1. Load the source at its beginning.
2. Disable edit actions during calibration.
3. Register `requestVideoFrameCallback` before a user can seek.
4. Use the first presented callback as the browser calibration anchor.
5. Associate its `mediaTime` with the source's `videoStartPts`.

For a later callback, infer the source PTS with this formula:

```text
videoStartPts + round((mediaTime - calibratedMediaTime) / videoTimeBase)
```

RVFC confirms the presented browser frame and its `mediaTime`. RVFC does not confirm the
raw source PTS. QuipClip infers the source PTS through the calibrated mapping.

V1 precise PTS editing supports a source only under these assumptions:

- The browser timeline and source PTS timeline have a continuous, linear, slope-one
  mapping.
- The first calibration callback represents the frame identified by `videoStartPts`.
- Separately editable presented frames have distinguishable presentation timestamps.

If distinct RVFC `mediaTime` values infer the same source PTS, QuipClip disables precise
editing for that source. It does not synthesize a frame ordinal. An increased
`presentedFrames` counter alone does not prove that the presentation timestamp changed.

(Changed on 2026-12-16.) This rule does not read two successive callbacks whose `mediaTime`
values are not more than 0.1 ms apart as distinct presentations (ADR 083). WebKit on macOS can
report one frame two times, 1e-7 seconds apart, after a seek that ends while the element plays.
Each callback still infers its own PTS.

Calibration has three states: `calibrating`, `ready`, and `unavailable`. Missing RVFC
support, missing `videoStartPts`, invalid timing metadata, an unsafe numeric conversion,
or indistinguishable timestamps makes calibration unavailable. Playback remains
available. Browser `currentTime` can drive an approximate clock, but it cannot create an
edit point.

(Changed on 2026-10-02.) The `seeked` rule of ADR 022 reads `currentTime` to decide whether
the last frame that a frame callback confirmed is still the frame on screen. When it is, that
frame becomes the presented frame again. The PTS of that frame still comes from its own
callback, so `currentTime` still creates no edit point.

QuipClip does not use `seekable.start(0)` as a source timestamp origin.

(Changed on 2026-10-02.) A decode error after the source decoded in part is a stall, not a
failure (ADR 039). The preview keeps the timeline live and loads a new element on the next seek
of the user. That element calibrates again from its own first frame, so the rules of this record
apply to it unchanged. An error before that point still shows the decode failure panel.

(Changed on 2026-09-24.) While calibration is `calibrating`, no action of the playback store
moves the element. A frame step, a ruler click, a seek to a stored PTS, Home, End and the
Go to In and Go to Out keys are deferred until the first frame callback takes the anchor
(ADR 022), and play does not seek. The anchor is therefore always the first frame after the
load. The store still records a seek that reached the element before the anchor, and the
anchor guard still refuses the anchor after it, as a defence.

A deferred navigation cannot wait for ever. While one waits, the preview counts the time
that the window is visible. When no frame arrives within 8 seconds of visible time, the
preview reports frame callbacks as unavailable, calibration becomes `unavailable` for that
attachment, and the deferred request runs on the approximate clock. With nothing deferred,
calibration waits for its first frame with no limit, so a slow first frame or the first
frame of playback can still take the anchor.

(Changed on 2026-11-25.) When that wait runs out, the store first replaces the element one
time (ADR 063). The new element is a new attachment, and it calibrates by the same rules. When
the wait runs out and the store permits no such reload, calibration becomes `unavailable`, as
before. Every other cause makes calibration `unavailable` at once, as before. While
calibration is `unavailable` because that wait ran out, and the conditions of ADR 063 hold,
the user can start the same reload from the status bar. A denial of a source still holds for
the session.

(Changed on 2026-11-19.) WKWebView, the web view of macOS, presents no frame of a paused
element that loaded only its metadata. It also presents no frame at position 0 when the first
frame of the source starts after 0. An MP4 that a recorder writes with B-frames can start with
an empty edit of one frame interval, so its first frame shows at 1/60 s. In both cases the
first frame callback comes only with a play. The status bar then said "Preparing the preview…"
until the user played, and a navigation before that play ran out its wait and made calibration
`unavailable`.

On macOS, the preview therefore primes the first frame of a native source when its metadata
loads. While calibration is `calibrating`, the store plays the element muted, at a quarter of
the normal rate. The priming is the one action of the store that moves the element while
calibration is `calibrating`, which the rule of 2026-09-24 above otherwise forbids. A play does
not seek, so the first presented frame is still the first frame after the load, as for a play
of the user. A navigation during the priming is deferred, but it does not pause the element,
and neither does a seek that fails, because a paused element would show no frame. The first
frame callback pauses the element, takes the anchor, and runs a deferred navigation, in that
order. The element then gets back its rate
and the mute state that the user chose. The priming is not a playback of the user: its `play`
event changes nothing, a deferred navigation stays deferred, and the play button stays at
Play. A play of the user during the priming continues it as the playback of the user. When the
priming moves the element further than the anchor tolerance of 1 second with no frame, it
stops, and calibration becomes `unavailable`, because the anchor guard would refuse the first
frame from there.

At a quarter of the rate, each frame stays on screen four times as long. A frame callback that
the main thread delays is then less likely to report the second frame as the first one. A play
of the user has the same risk at the normal rate. Windows does not prime.

(Changed on 2026-12-27.) An MP4 that was cut without a new encode can hide frames in front of its
first one. WebKit starts to play such a file at the next keyframe, and it can then send no frame
callback at all. So the import on macOS reads the media time of the first frame of such a file from
the file. This time is the anchor, and it needs no frame callback. The preview sends one seek of the
paused element in place of the priming play. ADR 107 gives the rules.

(Changed on 2026-12-27, ADR 108.) An MP4 with no edit list whose first frame starts behind 0 also starts
in this way. The priming play often got no frame callback there. The first paused seek behind a playback,
also behind the priming play, now waits for two animation frames. The page then requests the frame
callback again, and the seek starts. Before, the callback of this seek could be lost.

(Changed on 2026-11-28.) A measurement in the application on macOS looked at the first frame
callback of native sources. It used six MP4 files of one recorder. The files are H.264 at 60
frames per second, with B-frames, and their format start time is 0. The measurement made seven
loads:

- Some loads had the window visible.
- Two loads came while the window was hidden, for about 4 seconds and for about 11 seconds.
- One load was followed at once by frame steps.

These are the observations:

- In each load, the `mediaTime` of the first frame callback was exactly `videoStartPts`
  multiplied by `videoTimeBase`. It was 0 for five files. It was 1/60 s for the file whose
  `videoStartPts` is 256 in a time base of 1/15360, as the empty edit of the note of 2026-11-19
  describes.
- WKWebView sent frame callbacks while the window was hidden. In the hidden loads, the first
  frame callback had the `mediaTime` of the first frame.
- In the load with frame steps, the store took the anchor first. It then ran the deferred
  step, in the same frame.

The observations agree with the assumption that the first frame callback represents the frame
that `videoStartPts` identifies. They do not prove it, because a callback identifies only the
frame that the browser presents.

The anchor guard keeps its tolerance of 1 second. The formula maps each later callback relative
to the first frame callback. So a constant offset between the timeline of the web view and the
timeline of the probe cancels, when the first frame callback represents the first frame. A
check against `videoStartPts` multiplied by `videoTimeBase` would refuse a file with such an
offset, although its marks are correct. The measurement did not include files with a format
start time other than 0, MOV files, HEVC files, other frame rates, or Windows.

### Seeking and nominal navigation

To seek to a stored PTS, QuipClip applies the inverse calibrated mapping. It requests the
browser time and waits for RVFC. The callback identifies the browser-presented frame.
QuipClip then infers the displayed source PTS.

All browser-number and PTS conversions use the checked helpers from ADR 002. A failed
conversion disables precise seeking. Code must not update an inferred PTS optimistically
after it assigns `currentTime`.

V1 does not promise exact adjacent-frame stepping. The navigation buttons request a
nominal frame interval. They use valid `avg_frame_rate` first and valid `r_frame_rate`
second. They disable the hint when neither rate is valid. RVFC then reports the frame that
the browser presented. A future frame index, WebCodecs decoder, or native decoder can add
exact neighboring-frame navigation.

### Proxy timing

A proxy is a runtime cache. Its path and generation state do not enter the project file.
The proxy must preserve the source timeline mapping or provide an explicit mapping back
to source PTS. Proxy PTS values cannot silently replace source PTS values.

FFmpeg writes a proxy under the application data proxy directory. The cache key includes
the source path, size, modification time, and generation settings. A sidecar records the
same source revision and any source-to-proxy timing map. QuipClip rejects a proxy when the
sidecar or source revision does not match.

The cache needs a size limit and a clear-cache action. Proxy generation can use H.264,
YUV 4:2:0, AAC, fast-start metadata, and a bounded keyframe interval for browser
compatibility. It must not restore the obsolete CFR project-frame-grid conversion.

(Changed on 2026-10-17.) ADR 046 replaces the proxy file. A source that the web view cannot
open plays through a `MediaSource`. FFmpeg feeds it with fMP4 windows that it remuxes with
`-c copy` on demand. The windows keep the absolute source timestamps, and the page sets
`timestampOffset` so that media time 0 is `videoStartPts`. The calibration of such a source is
therefore known before its first frame. The store takes the anchor at media time 0 when the
metadata loads. A self-check compares the first frame callback with the first frame of the
window. The first-frame anchor of the section "PTS calibration" stays for every other source.
For FLV, the probe reports `r_frame_rate` as the average rate when the two lie within 2 %, so
the nominal step above uses that rate (ADR 046).

### Preview modes

Source preview plays the active source. Program preview plays the ordered segments and
seeks across excluded source ranges.

(Changed on 2026-11-27.) ADR 074 builds the Program preview as two actions on the one
element of the preview. Play Program plays the segments of the export one after another,
and Play Joins plays only the parts at each join. The preview pauses for a seek between
two parts.

## Consequences

- Most supported files play without a proxy build.
- Media without `start_pts` can play, but precise PTS editing stays unavailable.
- Browser presentation and inferred source PTS remain separate runtime concepts.
- Exact frame adjacency and final-frame boundary discovery remain future work. (Changed on
  2026-09-24: End and the drag trim read the last frame from the video duration in ticks
  that the probe gives (ADR 026, ADR 030). That duration is not a discovered boundary. When
  it ends early, they stop on an earlier frame.)
- Proxy generation must preserve or explicitly map source timing.
- The UI must identify approximate playback state and disable edit actions in that state.
