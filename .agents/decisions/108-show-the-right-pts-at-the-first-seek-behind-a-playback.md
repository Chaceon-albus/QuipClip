# 108. Show the right PTS at the first seek behind a playback

- Status: Accepted
- Date: 2026-12-27
- Deciders: capric98
- Amends: ADR 003, ADR 022, ADR 107

## Context

In this record, a native file is a file that the preview on macOS plays without a `MediaSource`. Most of these files
are MP4 and MOV files. The store takes the PTS for the marks from the frame callback of the web view (ADR 003). Two
faults were older than ADR 107.

**The first paused seek behind a playback.** Some actions pause the playback and seek (ADR 035). Examples are a frame
step, Go to In and a typed timecode. The first seek behind the load of an element belongs here too, because a muted
play shows the first picture. A click into a clip of another file is such a seek. After many of these seeks, the store
had the PTS of an older picture, or no PTS. With the PTS of an older picture, I and O marked a wrong picture, and no
message told the user. A click on the ruler during a playback keeps playing, so it does not have this fault.

**An MP4 with no edit list.** With B-pictures, its first picture can start behind 0. In about half of the loads, the
muted play brought no frame callback. After 8 s, the status bar showed that marking is unavailable.

## Measurements

All measurements are of 2026-12-27 on macOS 27.3.1, in a hidden WKWebView. Measurements 2 and 5 used the page code of
the application, with a test server in place of Tauri. Measurements 3 and 4 used a page with only a `<video>` element.

1. **The cause.** This comes from the public source of WebKit, and the measurements agree with it. The page requests
   each callback again. A request waits for the next new picture in the media process, and this process reports it one
   time. The callback of the last picture of a playback takes some time to come to the page. A picture of a seek that
   comes in this time finds no request. The page then makes its new request, but the picture is no new picture any
   more. A paused element has no later picture, so no callback comes for the picture on the screen. When the last
   callback of the playback comes behind the start of the seek, the store keeps this older PTS.
2. **How often it occurs.** Each seek came out of a running playback, or it was the first one behind the load.

   | Seek                                       | Wrong before | Wrong now |
   | ------------------------------------------ | ------------ | --------- |
   | Jump to a PTS out of a playback, 3 files   | 9 of 72      | 0 of 72   |
   | Frame step out of a playback, 3 files      | 11 of 72     | 0 of 72   |
   | First seek behind the load, 4 files        | 21 of 64     | 0 of 64   |
   | Click into a clip of another file, 4 pairs | 27 of 72     | 0 of 72   |

   In 18 of the 20 wrong seeks out of a playback, the store had the PTS of another picture. In the other 2, it had no
   PTS. In 20 of 40 more jumps with the old code, the store had an older PTS for some time behind the request. I and O
   could take it. With the new code, this was so in none of 40. A jump up to 80 ms behind a click on the ruler in a
   playback was wrong in 5 of 32 tests before. Now it is wrong in none of 32.

   FLV and MPEG-TS files play through a `MediaSource`. They had 0 wrong seeks of 168 with the old code. One WebM file,
   which is native, had 0 wrong seeks of 32 with each code. Fast steps and drags on a paused element had no wrong end.
   There were 112 tests of the old code and 60 of the new code.
3. **Ways to prevent it.** Each way started the seek out of a playback.

   | Way                                                              | Seeks with a wrong callback, or none |
   | ---------------------------------------------------------------- | ------------------------------------ |
   | As before                                                        | 64 of 218                            |
   | A new request, no wait                                           | 10 of 132                            |
   | One animation frame                                              | 5 of 44                              |
   | Two animation frames                                             | 3 of 214                             |
   | One animation frame and a new request                            | 1 of 31                              |
   | Two animation frames and a new request                           | 0 of 213                             |
   | 4 ms to 32 ms and a new request                                  | 0 of 126                             |
   | A seek to the next picture, and a new request, and then the seek | 0 of 169                             |

   The next times are medians. With two frames and a new request, the right callback came 41 ms to 48 ms behind the
   pause. Before, it came 19 ms to 25 ms behind it. In the preview, the store now has the right PTS 44 ms to 52 ms
   behind the pause.
4. **A lost callback does not come back.** A second seek to the same picture brought it in 3 of 52 tests. A seek to
   the next picture and back, with a new request, brought it in 58 of 58 tests.
5. **An MP4 with no edit list.** With the old code, the calibration failed in 15 of 32 loads of one file. Marking was
   then unavailable for all pictures. With the known anchor of ADR 107, the calibration was ready in all 134 loads of
   three files. In 23 of these loads, the first picture had no PTS, so marking was unavailable until the first seek.
   The first seek was right in all 134 loads. WebKit reported exactly the start of the first picture from the tables of
   the file.

## Decision

### The first seek behind a playback

On macOS, the first paused seek behind a playback of a native file waits. The store keeps it in the queue
(`queuedSeek`) and holds the seeks of this element, as for the hold of ADR 046. The page then does these steps:

1. It waits for two animation frames. In this time, the last callback of the playback comes. A hidden page has no
   animation frames, so the wait also ends after 100 ms.
2. It cancels the request for the frame callback and makes a new one.
3. It ends the hold, and the store starts the seek.

These rules apply:

- A playback is a play of the user, a play from the system, and the muted play at the load.
- During the wait, the marks get no PTS. The store keeps the PTS of the last callback. A seek that ends on the same
  picture can have no callback. As before, the marks then get this PTS only when the store finds that this picture
  holds the position of the element (`presentedFrameHoldsPosition`).
- A newer request replaces the seek that waits.
- A play of the user sends the seek that waits at once, and then it plays. The hold stays up to the end of the wait. A
  later seek in this time waits for this end too, and one more play of the user sends it at once.
- A play from the system does not send the seek that waits. The seek starts at the end of the wait, while the element
  plays.
- When the element plays at the end of the wait, the page makes no new request.
- A seek that keeps the playback running does not wait, and the second paused seek does not wait.
- The preview registers the wait with the store, only for a native file on macOS. Without it, the store works as
  before. This is so on Windows, and for each file that plays through a `MediaSource`.

### The first picture of an MP4 with no edit list

The rule of ADR 107 for the first picture now takes one more kind of file. This is an MP4 or MOV file with no edit
list whose first picture starts behind 0. Its media time is the start of this picture. The preview then starts it as a
cut MP4: the time is the known anchor, and one paused seek shows the picture.

## Rejected alternatives

- **A new request behind each pause.** It can drop the last callback of the playback. The PTS at the pause would then
  be one picture early.
- **A seek to the next picture first.** Behind the load, 4 of 32 first seeks stayed wrong with this way. In a video
  with a variable rate, the page also does not know a time that is surely in another picture.
- **A second try after a lost callback.** It shows another picture for a short time. The page also needs a test to find
  the PTS of an older picture. In a video with a variable rate, a long picture looks the same.
- **The known anchor for each MP4 and MOV file.** The tables give the time of the first picture of almost each file.
  But in files that start with an empty edit, 28 of 30 loads had no callback for the first picture. The muted play had
  one in 36 of 36 loads.
- **The wait also at the start with a known anchor.** 29 of 60 starts then had no callback, against 15 of 60 without
  the wait.

## Consequences

- In the tests on macOS, each frame step and each jump out of a playback of an MP4 gave the right PTS. So did the first
  seek behind the muted play at the load, and a click into a clip of another file.
- This first seek starts up to two animation frames later than before. The seek back at the stop of a segment playback
  waits too. A picture behind the Out can then stay on the screen for this time.
- In the tests of three MP4 files with no edit list and a known anchor, no load lost the marks for all pictures.

These limits are known:

- WebKit can still lose a callback. In a page with only a `<video>` element, this was 1 of 1290 paused seeks one after
  the other. The store then has no PTS until the next seek, and marking is not available in this time.
- The two frames are not a promise of WebKit. On a computer with much load, the last callback of the playback can come
  later.
- After the start of an MP4 with no edit list, the first picture can have no PTS until the next seek (measurement 5).
  ADR 107 gives this limit for a cut MP4.
- A start with a known anchor has no play, so its first seek does not wait for two frames. In 1 of 48 loads of cut MP4
  files, this seek kept the PTS of the first picture. ADR 107 gives this limit too.
- A fragmented MP4 follows the new rule only when its `moov` has samples. Without samples there, it keeps the muted
  play. With no edit list, marking can still be unavailable then. This was so in 2 of 12 loads of one file.
- The tests read the pictures from the element and not from the screen. There was no test on Windows or in the built
  application.
