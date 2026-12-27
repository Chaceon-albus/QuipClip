# 103. Go on with the preview across a change of the picture size

- Status: Accepted
- Date: 2026-12-26
- Deciders: capric98
- Amends: ADR 046, ADR 101

## Context

A recording can change its picture size in the middle, for example after a reconnect. ADR 101 made the export right for
such a source. The preview was not right:

| Source                                 | macOS (WKWebView)                              | Chromium, as on Windows              |
| -------------------------------------- | ---------------------------------------------- | ------------------------------------ |
| MPEG-TS                                | It stops at the change with `MEDIA_ERR_DECODE` | It plays with the shape of the start |
| Matroska                               | It stops at the change with `MEDIA_ERR_DECODE` | Right: the element opens the file    |
| FLV with the change only in its frames | It stops at the change with `MEDIA_ERR_DECODE` | Not measured                         |

The reason is the same for each of them. One remux window is one MP4 with one header. FFmpeg writes this header from the
parameters at the start of the source. The new parameter sets come only in the keyframe behind the change. An FLV with a
new configuration tag does not have this fault, because its window ends there (ADR 046).

The limits for the repair were these:

- A source without a change keeps its commands and its bytes.
- Nothing reads a whole file when it opens.

## Decision

**Rust puts a second header into the window, in front of the keyframe where the picture size or the bit depth changes.**
`src-tauri/src/ffmpeg/preview/headers.rs` does this between the output of FFmpeg and the page.

1. The filter reads the boxes of the window. FFmpeg starts a fragment at each keyframe, so the filter looks at the first
   video sample of each fragment. It holds back the start of a keyframe until it sees the parameter sets, 64 KiB at
   most. Each other byte goes through at once.
2. A second FFmpeg process gets each sequence parameter set that the last header does not have. It also gets the other
   sets of the keyframe and the first 4 KiB of the picture. It writes a small MP4 for them.
3. When that MP4 states another size or another bit depth, the page gets the last `ftyp` and `moov` again. They have the
   sample entry and the size of the new MP4. The fragment follows them. Otherwise, the page gets nothing new.
4. The filter keeps the first header of the window. A keyframe whose sequence parameter sets are all in it needs no
   question. It gets that header again when the last header has another size or bit depth.
5. The size in the first header can belong to other parameter sets than the ones in it. In an FLV, FFmpeg takes the
   size from the first pictures of the window, and the sets from the configuration tag of the file. So the first
   answer of a window can have the size of the first header. The filter then asks one more time, for the sets of that
   header. With another size, the first header does not count any more. The keyframe gets its own header, and a later
   keyframe with the old sets gets a question. Without an answer, the first header stays, and rule 3 decides alone.
6. The question for the first header has the start of a picture that the filter makes. This picture names the picture
   parameter set of the header. A picture of the window can name a set that the header does not have, and FFmpeg then
   states no size.

A `SourceBuffer` takes a second header, and the page already had the code for it: `changeType` when the codec string is
another one, and the `resize` event for the new shape. `changeType` drops an unfinished box. So the second header is a
message of its own.

**The rules of the filter:**

- It never changes a byte that FFmpeg wrote. When something is not as expected, the output goes on as it came.
- A thread of its own starts the process of a header and serves its pipes. The window waits only for the output, for 5 s
  at most, and a slow start counts too. At the limit, the window ends the process and goes on without the header, with
  one line in the log. A process that does not end at once can hold the window for 5 s more.
- The process ends when its output is complete, at the limit, or with the window. This end does not wait for the pipes,
  because another process can hold them open.
- A keyframe of HEVC without a video parameter set takes the one of the last header.
- FFmpeg answers 32 questions at most for one window. The filter remembers the answer for the sets of each keyframe, so
  the same sets in a later keyframe start no process.
- The credit of the page counts the bytes of the header.
- Only the fMP4 of a remux with video goes through the filter. The PCM does not.

**A change of only the sample aspect ratio gets no header.** WebKit stops at such a header with `MEDIA_ERR_DECODE`. In
H.264, it plays on without the header. In HEVC, it stops in both cases.

QuipClip still has no parser of a sequence parameter set (ADR 101). Of a picture parameter set, it reads only the
number.

## Measurements

All of them are of 2026-12-26, with FFmpeg 9.1 and macOS 27.3. The page was the real `App` with its stores and its
MediaSource controller, and the windows came from the real Rust code. Each picture of a recording holds its number. So
the test compares three things: the number in the picture, the PTS that the store shows, and the PTS that ffprobe gives.
A square in the picture shows a stretch.

1. **Short recordings in WKWebView.** They had 16 s with a change at 8 s, and they started with 320x180. One window held
   the whole recording:
   - MPEG-TS to three other sizes, to an anamorphic picture, and from 8 to 10 bits
   - Matroska to two sizes, and HEVC in MPEG-TS to two sizes
   - An FLV with the change only in its frames

   For each one, 14 seeks to both sides and 34 single steps across the change showed the right picture with its PTS. A
   playback across the change showed each picture with its PTS. An In point and an Out point behind the change had the
   PTS of the file. A new element behind the change started right.
2. **Long recordings.** They had 128 s with a change at 62 s: H.264 in MPEG-TS and in Matroska, and HEVC in MPEG-TS. The
   seeks opened windows that start behind the change, and all were right. A playback of 1101 pictures went across the
   change and across the start of the next window, and it lost none.
3. **An FLV of 150 s that changes only in its frames**, from 1280x720 to 854x480 and back. FFmpeg stated 854x480 in the
   header of a window behind the change, and the header held the set of 1280x720. Without rule 5, WebKit stopped at each
   such window with `MEDIA_ERR_DECODE`. With it, the seeks, the steps, the playback and a new element were right. They
   were also right when the new sets had another number, and when they had 10 bits.
4. **The start of a picture that the filter makes.** FFmpeg stated the right size for each of 32 kinds of parameter
   sets. They were H.264 and HEVC in five sizes, with 8 and 10 bits, with 4:2:0, 4:2:2 and 4:4:4, interlaced, and
   anamorphic. In H.264, they also had a crop, and five numbers from 0 to 31.
5. **The header at each keyframe.** A script with its own reader of the parameter sets asked for windows each 3 s to
   17 s, in 36 recordings: FLV, MPEG-TS and Matroska, with H.264 and HEVC. At each keyframe, the last header stated and
   held the size of the set in this keyframe.
6. **Back to the first size.** H.264 in MPEG-TS and in Matroska, and HEVC in MPEG-TS, went from 320x180 to 320x240 and
   back. The seeks, the steps and the playback were right.
7. **Chromium.** It is only a hint for WebView2. MPEG-TS to two sizes, HEVC, the FLV, the 10 bits and the long MPEG-TS
   were right there too. In a playback, the first picture behind the change shows for one callback in the shape of the
   old size, because `resize` comes after it.
8. **The bytes.** Without its second header, a window is byte for byte the output of FFmpeg, also when the output comes
   in pieces of 7 bytes. A source that keeps its size and its bit depth gets no byte more.
9. **The time.** An output of 2.7 GB is one hour of 1080p60. The filter took 55.1 ms for it, and the plain copy that it
   replaces took 54.3 ms. FFmpeg needs 40 ms to 57 ms for one header.

## Consequences

- On macOS, the preview of MPEG-TS, Matroska and FLV plays, steps and seeks across a change of the size. In Chromium, an
  MPEG-TS has the right shape behind the change.
- A window that starts behind a change, or that plays across it, starts one more process. It takes about 50 ms. It
  starts two when the first answer has the size of the first header. This is so for an FLV window behind a change of
  only its frames, and for a change of only the bit depth. Such an FLV window starts one more when the size goes back.
- A source that keeps its size and its bit depth gets the same bytes from the same command.

These limits stay:

- An MP4 plays in the native element, so this record does not change it. On macOS, it still stops at a change.
- A change of only the sample aspect ratio keeps the shape of the start in H.264. On macOS, it stops the preview in
  HEVC.
- A sequence parameter set can come only once, in one keyframe, and in no configuration of the container. A window that
  starts behind this keyframe never sees it.
- A sequence parameter set can differ from the header and state the same size and depth. It costs two processes for each
  window.
- A keyframe can hold several sequence parameter sets. FFmpeg decides from the first 4 KiB of the picture which one is
  right (ADR 101 measurement 9). The filter asks it only once for this group of sets. A later picture that selects
  another set of the group gets the same answer, or no question.
- The parameter sets and the first 4 KiB of the picture can end more than 64 KiB behind the start of the keyframe. The
  window gets no header there.
- When FFmpeg gives no header for a later size, the window keeps the last header, also behind a change back.
- There was no test in WebView2, and none in the built application.

## Rejected alternatives

- **`-tag:v avc3` for the windows.** WebKit stops at the change too, and it shows damaged pictures behind it.
- **The end of the window at the change**, as for an FLV with a new configuration tag (ADR 046). The next window of an
  MPEG-TS starts by time, 5 s in front of its target. So it starts in front of the change again.
- **A header for each new parameter set.** It breaks a change of only the sample aspect ratio on macOS.
- **A writer of the sample entry in QuipClip.** It saves about 50 ms at a change, and it needs a parser of the parameter
  sets of two codecs.
