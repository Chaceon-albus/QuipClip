# 103. Go on with the preview across a change of the picture size

- Status: Accepted
- Date: 2026-12-26
- Deciders: capric98
- Amends: ADR 046, ADR 101
- Amended by: ADR 106, ADR 107

## Context

A recording can change its picture size in the middle, for example after a reconnect. ADR 101 made the export right for
such a source. The preview was not right:

| Source                                 | macOS (WKWebView)                              | Chromium, as on Windows              |
| -------------------------------------- | ---------------------------------------------- | ------------------------------------ |
| MPEG-TS                                | It stops at the change with `MEDIA_ERR_DECODE` | It plays with the shape of the start |
| Matroska                               | It stops at the change with `MEDIA_ERR_DECODE` | Right: the element opens the file    |
| FLV with the change only in its frames | It stops at the change with `MEDIA_ERR_DECODE` | Not measured                         |
| MP4 or MOV in H.264                    | A seek to another size keeps the old picture   | Not part of this decision            |

For the first three, the reason is the same. One remux window is one MP4 with one header. FFmpeg writes this header from
the parameters at the start of the source. The new parameter sets come only in the keyframe behind the change. An FLV
with a new configuration tag does not have this fault, because its window ends there (ADR 046).

On macOS, the web view plays an MP4 itself. So there is no window that can get another header, and the element gives no
error. When FFmpeg copies a recording with a change into an MP4, the file has one of two forms:

- The copy of an FLV with configuration tags has one sample entry for each tag. Each entry states the first size, and
  only its parameter sets give the right one. The keyframes have no parameter sets.
- The copy of an MPEG-TS, or of an FLV that changes only in its frames, has one sample entry. Each keyframe has its
  parameter sets.

The limits for the repair were these:

- A source without a change keeps its commands and its bytes.
- Nothing reads a whole file when it opens.

## Decision

### A second header in a window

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
5. The size in the first header can belong to other parameter sets than the ones in it. In an FLV, FFmpeg takes the size
   from the first pictures of the window, and the sets from the configuration tag of the file. So the first answer of a
   window can have the size of the first header. The filter then asks one more time, for the sets of that header. With
   another size, the first header does not count any more. The keyframe gets its own header, and a later keyframe with
   the old sets gets a question. Without an answer, the first header stays, and rule 3 decides alone.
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

### An MP4 on macOS

**On macOS, an H.264 MP4 or MOV whose picture size or bit depth changes plays through windows.** The import looks for
the change (`src-tauri/src/ffmpeg/preview/mp4.rs`). So the page knows the answer before it chooses the path, and a
source keeps its element.

1. The check reads the `moov`, and in it the sample tables of the video stream that the probe chose. The tables name the
   keyframes. So nothing has to search the file for them.
2. The check reads the start of the first keyframe of each sample entry that a keyframe uses, and then the start of the
   last keyframe. It reads 8 KiB, and 64 KiB when the picture starts later. A keyframe without parameter sets gets the
   ones of its sample entry. The last keyframe shows a change when only the last part of the file has sets in its
   keyframes.
3. The check reads the other keyframes only when one of those keyframes has parameter sets of its own.
4. With one group of sequence parameter sets, there is no change, and no process starts. For each other group, FFmpeg
   gives the size and the bit depth, as it does for a window. The size that a sample entry states does not count.
5. Another size or another bit depth is a change. The result of the import then has `changesPicture`, and
   `choosePreviewPath` takes windows with the container `mp4`. The project file does not hold this answer. A project, a
   recovery and a file that is found again use the same import.
6. The import waits 2 s at most. The limit ends this wait and the process of FFmpeg. The thread of the check stops at
   its next step, so a read that hangs can keep it longer. Without an answer, the web view plays the file itself, as
   before. The log gets one line.

**Two kinds of files keep the native element, also with a change.** The web view shows them better alone:

- A file with a display matrix. The native element turns or mirrors the picture, and the windows do not.
- A file with pictures that have no audio beside them for a longer time. The buffer of WebKit has only what both tracks
  have, and the element shows nothing outside of it. One audio stream of these kinds is enough:
  - It starts more than 0.9 s behind the video.
  - It ends more than 5 s before the video.
  - It has a hole that is more than 5 s longer than the longest time between two pictures. The check compares the
    longest sample in the time tables of the two tracks. After a reconnect, a recording has the same hole in both
    tracks. No picture is lost there, so such a file goes through the windows.

  The first two come from the times of the probe. An audio stream without a known start or length counts as such a
  stream. Each MP4 and MOV of the tests had both times, also a fragmented one.

A window of an MP4 has the command of a Matroska window with two differences:

- `-map 0:<index>` takes the video stream of the probe, not the first one.
- `-bsf:v h264_mp4toannexb` puts the parameter sets of a sample entry into its keyframes. The filter of the headers
  finds them there.

An MP4 without a change keeps the native element too. On Windows, the import does not look for a change.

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
5. **The header at each keyframe.** A script with its own reader of the parameter sets asked for windows each 3 s to 17
   s, in 36 recordings: FLV, MPEG-TS and Matroska, with H.264 and HEVC. At each keyframe, the last header stated and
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
10. **MP4 files with a change in WKWebView.** The first test had 16 files. Six are copies of an FLV or of an MPEG-TS.
    They have three or four parts of 10 s to 90 s, between 854x480 and 1920x1080. In one pair, the new sets have another
    number, and in one pair, they have 10 bits. The other ten start with 320x180 or an anamorphic picture. They change
    to 320x240, 180x320, 640x360, 320x192, 10 bits, and there and back. Two of them have 128 s.

    At 18 changes in these files, the test made 14 seeks to both sides, 34 single steps across the change, and a
    playback across it. It then opened a new element behind the change, and made two more seeks. Each picture was right,
    with its PTS and its shape. For the copy of an FLV with two sample entries, an In point and an Out point had the PTS
    of the file.

    A second test had eight files with changes between 1280x720, 1920x1080 and 854x480. It made the same seeks, steps
    and playbacks. Five of them have other forms: sample entries, sets in the keyframes, the audio track first, entries
    with their own size, and a MOV. One uses the sets of its sample entry first, and it has sets in the keyframes later.
    One has no video and no audio for 3 s at the change, and one has no audio for 3 s. Each picture had its PTS. In one
    file, 4 of 16 seeks to an exact PTS went to the picture in front of it. An MPEG-TS does the same, and so does the
    native element.

    Without the check, five of the files played in the native element. Each seek to another size than the first one
    failed: the old picture stayed, and the element gave no error.
11. **The header at each keyframe of an MP4.** The script of measurement 5 asked for windows of 28 files, one each 3 s
    or 15 s. In each of the 286 windows, the last header stated and held the size of the set in each keyframe.
12. **The time of the check.** ffprobe took 116 ms to 350 ms beside it in the same import.

    | File                                                          | File in memory   | File not in memory |
    | ------------------------------------------------------------- | ---------------- | ------------------ |
    | One size, 1 hour of 1080p60, 2.8 GB, no sets in the keyframes | 0.6 ms to 1.1 ms | 1.1 ms to 1.2 ms   |
    | One size, 1 hour, the same sets in each of 2040 keyframes     | 9 ms to 12 ms    | 0.67 s to 0.80 s   |
    | A short file with a change, two questions to FFmpeg           | 91 ms to 144 ms  | Not measured       |

    With other programs on the same disk, the hour with sets in each keyframe took 1.2 s to more than 2 s. It was not in
    memory. Above 2 s, there was no answer, and such a file keeps the native element.
13. **The start of an MP4 without a change.** The same page ran with the check and without it, one run at a time, in
    turns. A short file had 12 runs of each kind, and a file of 1 hour had 10. The table has the medians.

    | File   | Import without / with | From there to the first picture without / with | The check itself |
    | ------ | --------------------- | ---------------------------------------------- | ---------------- |
    | Short  | 145 ms / 148 ms       | 190 ms / 192 ms                                | 0.1 ms to 0.3 ms |
    | 1 hour | 193 ms / 192 ms       | 1398 ms / 1281 ms                              | 0.8 ms to 2.7 ms |

    Both files kept the native element and opened no window. The 1 hour file had starts between 1.0 s and 4.1 s, with
    the check and without it. The element reads that file from the external disk.
14. **Audio that starts late, in windows.** MP4 files with a change had the audio later than the first picture:

    | Audio behind the first picture         | Playback from the start | 10 seeks and 22 steps in the first 2 s |
    | -------------------------------------- | ----------------------- | -------------------------------------- |
    | 0.28 s, 0.68 s, 0.78 s, 0.88 s, 0.98 s | Right                   | Right                                  |
    | 1.08 s, 1.18 s, 1.48 s, 1.98 s         | No picture in 3 s       | At most 3 of the 10 seeks were right   |

    The native element was right for 0.98 s and for 1.98 s.
15. **A display matrix.** With a turn of 90 degrees, the native element showed 720x1280, and the windows showed
    1280x720. With a mirror, the native element showed the mirrored picture, and the windows did not. A mirror from top
    to bottom has the rotation 0 in ffprobe, so the check asks for the matrix and not for the rotation.
16. **An MP4 that was cut with `-ss` and `-c copy`.** It starts with a keyframe at -1.3 s, which an edit list hides. The
    next keyframe is at 0.7 s, and the size changes at picture 201. In the windows, the first 21 pictures do not show,
    and a seek to them goes to picture 21. Each later picture had its PTS, also in 34 steps and in a playback across the
    change. Some seeks went to the picture in front, as in measurement 10. In the native element, the store gave each
    picture the PTS of another one, 21 pictures earlier. Behind the change, the old picture stayed.
17. **Audio that ends early or has a hole, in windows.** All files have a change of the size.

    | File                                               | In windows                                               |
    | -------------------------------------------------- | -------------------------------------------------------- |
    | 128 s, the audio ends at 16 s                      | Seeks from 17.8 s to 81 s show nothing, playback stops   |
    | 128 s, the audio ends at 48 s                      | Seeks from 48.8 s to 74.6 s show nothing                 |
    | 128 s, the audio ends 30 s before the video        | 1 of 71 seeks failed                                     |
    | 128 s, the audio ends 4.5 s, 6 s or 10 s before it | All 70 or 71 seeks were right                            |
    | 40 s, the audio ends 28 s before the video         | After one seek behind the end, each later seek fails     |
    | 128 s, no audio from 30 s to 110 s                 | 4 of 60 seeks failed                                     |
    | 128 s, no audio from 20 s to 42 s                  | 1 of 60 seeks failed                                     |
    | 128 s, a hole of 15 s in the audio, two files      | All 60 seeks were right                                  |
    | 128 s and 25 s more, a hole of 25 s in both tracks | Seeks, steps and playback on both sides of it were right |

    The sample in front of a hole has the hole in its length. FFmpeg starts the audio of each window with this sample,
    so the hole is covered at first. The page then removes the data more than 20 s behind the position, and this sample
    with it. At the failed seeks, the buffer started behind the hole. Behind the end of the audio, no sample covers the
    rest.

    The native element was tested with four of these files. It showed their pictures up to the change.

## Consequences

- On macOS, the preview of MPEG-TS, Matroska, FLV, and MP4 in H.264 plays, steps and seeks across a change of the size.
  In Chromium, an MPEG-TS has the right shape behind the change.
- A window that starts behind a change, or that plays across it, starts one more process. It takes about 50 ms. It
  starts two when the first answer has the size of the first header. This is so for an FLV window behind a change of
  only its frames, and for a change of only the bit depth. Such an FLV window starts one more when the size goes back.
- A source that keeps its size and its bit depth gets the same bytes from the same command. An MP4 of this kind keeps
  the native element.
- The import of an MP4 with a change takes about 0.1 s longer. The import of a long MP4 with parameter sets in each
  keyframe takes longer the first time: 0.8 s for the measured hour.

These limits stay:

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
- There was no test in WebView2, on a network share, or in the built application.

These limits are for MP4 on macOS:

- A file with a display matrix, or with a longer time without audio beside its pictures, still stops at a change. Some
  of these files were right in windows, such as one with a hole of 15 s.
- A file with one hole in both tracks and another hole only in the audio can still go through windows. Seeks into the
  second hole can then fail.
- Playback in windows stops in front of a hole of more than 15 s in both tracks (`GAP_LIMIT_SECONDS`, ADR 046). FLV and
  Matroska do the same. A playback from behind the hole is right. With a hole of 70 s, some seeks to the last pictures
  in front of it failed, also in Matroska. (Changed on 2026-12-27, ADR 106.) The playback now goes on when one window
  has pictures on both sides of the hole. In an FLV, it also goes on when the hole lies between two windows.
- In a file that was cut with `-ss` and `-c copy`, the pictures in front of the first keyframe at or after 0 do not
  show. The windows are still better for it. In the native element, each In and Out point of the measured file is 21
  pictures off. The pictures behind the change do not show there (measurement 16). (Changed on 2026-12-27, ADR 107.)
  In a cut file whose pictures do not change, the points of the native element are now right. There was no new
  measurement of a file with a change in the native element.
- HEVC in MP4 has no check, and it still stops at a change. `hevc_mp4toannexb` does not put the sets of a second sample
  entry into the keyframes.
- A fragmented MP4 does not name its samples in the tables of the `moov`. The check gives no answer, and the web view
  plays the file itself.
- A check of more than 2 s gives no answer. With parameter sets in each keyframe, a file that goes back to its first
  size before the end can need this time. By calculation from measurement 12, this starts at about 2.5 hours for a file
  that is not in memory. A busy disk or a slow share can reach the limit earlier. The busy disk of measurement 12 did at
  1 hour.
- With parameter sets in the keyframes, the check can read the start of each keyframe. This is 8 KiB or 64 KiB for each
  one. In a file of only small keyframes, it can be the whole video.
- The page keeps the first answer for a file as long as the file is a source of the session. So after a check without an
  answer, a second import of this file does not help. When the user opens a project, the sources are new, and so is the
  answer.
- A `moov` of more than 64 MiB, and a keyframe whose picture starts behind its first 64 KiB, give no answer.
- A change of only the sample aspect ratio is no change here. The file keeps the native element, as before.

## Rejected alternatives

- **`-tag:v avc3` for the windows.** WebKit stops at the change too, and it shows damaged pictures behind it.
- **The end of the window at the change**, as for an FLV with a new configuration tag (ADR 046). The next window of an
  MPEG-TS starts by time, 5 s in front of its target. So it starts in front of the change again.
- **A header for each new parameter set.** It breaks a change of only the sample aspect ratio on macOS.
- **A writer of the sample entry in QuipClip.** It saves about 50 ms at a change, and it needs a parser of the parameter
  sets of two codecs.
- **All H.264 MP4 files through windows.** Each usual MP4 would lose the native element and get new commands.
- **Another element after a failure of the native one.** The native element reports no error after a seek behind the
  change. It only gives no frame callback. A seek in front of the first picture of a good file gives none either.
- **The size in the sample entries.** In the copy of an FLV, each entry states the first size.
