# 075. Send the whole range that the preview asks for

- Status: Accepted
- Date: 2026-11-28
- Deciders: capric98
- Amends: ADR 003

## Context

The preview plays a native source over the asset protocol of Tauri (ADR 003). On 2026-11-28,
the preview on macOS refused a recording. The panel said that QuipClip cannot play the file. Its
hint told the user to convert the video to H.264 (8-bit, 4:2:0) MP4. The video was already that
stream.

These are the properties of the file:

- It is an MP4 of 11.2 GB that plays for 4 hours.
- The video is 1080p at 60 frames per second, H.264 High at level 4.2, `yuv420p`. The audio is
  AAC.
- The `moov` box comes first, and it is 32 MB. The file has no fragments.
- The video track has 864,955 frames. Its sample tables are `stts` 4.6 MB, `ctts` 6.2 MB,
  `stsc` 4.5 MB, `stsz` 3.5 MB and `co64` 5.4 MB.
- The timestamps of the frames are not regular, so `stts` has 576,638 entries. The stream has
  B-frames, so `ctts` has 769,067 entries. A chunk holds 1.3 frames on average, so `stsc` and
  `co64` also have many entries.

AVFoundation opened the file directly. The player item was ready to play after 0.16 s. So the
codecs and the file were not the cause.

The handler of Tauri 2.12 (`protocol/asset.rs`) sends at most 1000 KiB (`MAX_LEN`) for each
range. A test harness loaded the file in a WKWebView. Its handler for the scheme used the same
rules as the handler of Tauri, with a limit that the test set. These are the results:

| Source                       | Limit for each range | Result                                                     |
| ---------------------------- | -------------------- | ---------------------------------------------------------- |
| The recording                | 1000 KiB             | `error` with `MEDIA_ERR_SRC_NOT_SUPPORTED` after 98 ranges |
| The recording                | 64 MiB               | `loadeddata`, width 1920, duration 14416 s                 |
| The first 20 minutes, copied | 1000 KiB             | `loadeddata`. The largest table is 510 KB                  |

The error of the first row is the error that made the panel show.

The test also logged the ranges that WKWebView asked for:

- WKWebView asks for each sample table with one range that has a last byte, for example
  `bytes=692-4613795`.
- During play, and after a seek to 2 hours, it asked for ranges of at most 0.4 MB.
- It did not ask for an open-ended range.
- Each request had a `Range` header.

The tables of a usual file are much smaller than 1000 KiB. An estimate from the copy of 20
minutes is that a recording like this one has a table larger than the limit after about 40
minutes.

The `Downloads` folder was a symbolic link to an external drive, and the file name has `[` and
`]`. Neither was the cause. The scope of Tauri adds the canonical path of each file, and it
escapes the glob characters.

`codecHint` gave the hint. On Windows, it names the HEVC Video Extensions for an HEVC stream
that they can decode. It gives the conversion to H.264 to each other stream. So it also gave
the conversion to a stream that is already that H.264.

## Decision

### The handler

QuipClip registers its own handler for the `asset` scheme with
`register_asynchronous_uri_scheme_protocol`, in `src-tauri/src/asset_protocol.rs`. Tauri 2.12
registers its own handler for `asset` only when the application has no handler for that scheme
(`manager/webview.rs`). These parts do not change:

- `convertFileSrc` and the URLs that it makes.
- The CSP.
- The scope. The handler asks the asset scope of Tauri, so the grants of ADR 003 apply.
  `import_media` adds each file that the user opens. Tauri adds each file and folder that the
  user drops.

The handler uses the rules of the handler of Tauri, with these changes:

1. A single bounded range (`bytes=first-last` or `bytes=-suffix`) gets all of its bytes, up to
   64 MiB. A table holds 4 to 12 bytes for each sample or chunk. The largest table of this
   recording grows by 6.2 MB in 4 hours, so 64 MiB holds more than 40 hours of such a
   recording. In the worst case, a table holds 12 bytes for each frame. At 60 frames per
   second, that table reaches 64 MiB after about 25 hours.
2. An open-ended range (`bytes=N-`) gets at most 1000 KiB, as before. It asks for the remaining
   part of the file, and the handler keeps each response in memory.
3. Each part of a request with more than one range gets at most 1000 KiB, as before. So the
   number of parts cannot multiply the larger limit.
4. The handler sends no CORS headers. No page reads a source through CORS. A `<video>` element
   without `crossorigin` does not need these headers.
5. A HEAD request gets the length of the file and no body, also when it has a `Range` header.
6. When the file becomes shorter than a range, the response gives only the bytes that the file
   holds, and its headers state them. A single range with no byte left gets 416.
7. A `Range` header with no range spec gets 416. Tauri sends a 206 that holds only the closing
   boundary of a multipart body.
8. Each response with a body states `Content-Length`, also a multipart response. Each
   successful response states `Accept-Ranges: bytes`.

The parser of the `Range` header accepts and refuses the same headers as `http-range` 0.1, the
parser of Tauri, except for the header of item 7. A test compares the two parsers.

The handler reads the file on a blocking thread. It does not read on the thread that calls it,
which is the main thread on macOS.

A GET request with no `Range` header gets the whole file, as before. In the test, each request
of WKWebView had a `Range` header.

### The hint

A stream that is already 8-bit 4:2:0 H.264 gets no hint when ffprobe states one of these
profiles: Baseline, Constrained Baseline, Main, High, Progressive High or Constrained High.
Such a stream is what the conversion makes, so the conversion cannot help. The message still
names the stream.

Each other H.264 stream keeps the conversion. An example is `High 4:4:4 Predictive`, which x264
writes for a lossless 8-bit 4:2:0 stream. A stream with no stated profile also keeps the
conversion.

## Consequences

- The preview plays an MP4 whose sample tables are larger than 1000 KiB, up to 64 MiB for each
  table.
- A table larger than 64 MiB still fails. The panel then shows the message with no hint.
- A response to a bounded range can use up to 64 MiB of memory while it runs.
- The handler reads all of a range before it sends the first byte. It cannot stop a read when
  the web view cancels the request. So a large bounded range on a slow drive delays the
  response. The test measured one MP4 on macOS, and the ranges during play and seek were at
  most 0.4 MB. Nobody measured the hidden `<audio>` element, MOV or M4V files, or WebView2.
- On Windows, the response to an open-ended range does not change. A bounded range from
  WebView2 now gets all of its bytes, up to 64 MiB.
- The test harness copied the rules of the handler of Tauri. It did not run QuipClip.
- Before an upgrade of Tauri, make sure that Tauri still registers no handler of its own for a
  scheme that the application registers.
