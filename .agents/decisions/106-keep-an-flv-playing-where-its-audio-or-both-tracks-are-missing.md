# 106. Keep an FLV playing where its audio or both tracks are missing

- Status: Accepted
- Date: 2026-12-27
- Deciders: capric98
- Amends: ADR 046, ADR 103

## Context

A window of ADR 046 holds the video and the audio in one SourceBuffer. A browser plays such a buffer only where both
tracks have data. A recording can have video without audio: the audio starts late, ends early, or is absent for some
time. After a reconnect, both tracks can be absent for a long time.

The preview of such an FLV had these faults:

- The playback stopped in front of a long hole of the audio, although the video went on.
- A seek into a part without audio did not show its picture.
- A hole of the audio at the border of two windows made the playback jump over the video there.
- The playback stopped in front of a hole of more than 15 s in both tracks. The page jumps only over a hole of up to
  15 s (ADR 046).

This record changes only the preview.

## Measurements

All measurements are of 2026-12-27 with FFmpeg 9.1 on macOS. A hidden WKWebView ran the page code of the application,
with a test server in place of Tauri. The recordings had 30 pictures per second and AAC-LC at 48 kHz, unless the text
says something else. Each picture showed its number, and a script compared this number with the PTS that the page
gave.

1. **What FFmpeg does with a hole of the audio.** When the audio comes back within 10 s (`max_interleave_delta`),
   FFmpeg gives the last sample in front of the hole the length of the hole. Holes of 60 ms to 8 s in the middle of a
   window played through without a repair. A hole of 11 s left two parts of audio.
2. **What was wrong, and what is right now.** A "right" seek showed the picture that the test asked for.

   | Recording                                      | Before                               | Now                    |
   | ---------------------------------------------- | ------------------------------------ | ---------------------- |
   | No audio from 12.0 to 35.1 s                   | Stops at 11.98 s, 3 of 8 seeks right | Plays on, 8 of 8 right |
   | HE-AAC, no audio from 40.0 to 110.0 s          | Stops at 39.96 s, 2 of 5 seeks right | Plays on, 5 of 5 right |
   | No audio behind 30 s, video up to 150 s        | 0 of 6 seeks right                   | 6 of 6 right           |
   | The audio starts 2 s behind the video          | 0 of 10 seeks at the start right     | 10 of 10 right         |
   | No audio from 60.0 to 61.5 s, at the border    | Jumps over 45 pictures               | Shows each picture     |
   | No tracks from 62.0 to 87.1 s, inside a window | Stops at 62.00 s                     | Plays on               |
   | No tracks from 60.0 to 130.1 s, at the border  | Stops at 59.95 s                     | Plays on               |
   | Matroska, no tracks for 25 s and for 70 s      | Stops at 62.00 s                     | Plays on               |
   | MP4 in windows (ADR 103), no tracks for 25 s   | Stops at 62.00 s                     | Plays on               |

   A seek of the paused element into the holes of both tracks of the two FLV files did not end before. It now shows
   the first picture behind the hole. From behind the hole, it shows the last picture in front of it.

3. **A late start of the audio.** The recording whose audio starts 700 ms behind its video was right without silence.
4. **The silent frames.** The `aac` decoder of FFmpeg decoded them to samples of zero without an error. The test had
   AAC-LC with one and with two channels, frames of 960 samples, HE-AAC and HE-AAC v2. The AAC decoder of macOS also
   decoded them, but it refuses each stream with frames of 960 samples.
5. **Other recordings.** 14 recordings gave the same results as before in seeks, steps, playback and marks. They were
   FLV, MPEG-TS and Matroska files, and MP4 files with a change of the picture size.

## Decision

### Silence where the audio is missing

The writer of an FLV window puts silent AAC frames where the recording has video and no audio
(`src-tauri/src/flv/silence.rs`). The frames go to FFmpeg as tags of the FLV. The PCM process of the step cue gets the
same bytes, so the times of the two outputs agree.

- **The frame.** It is one AAC frame without spectral data: 4 bytes for one channel, 6 bytes for two. The writer takes
  the layout from the audio configuration in the head of the window. It makes silence for AAC-LC with one or two
  channels, and with 1024 or 960 samples in a frame. For HE-AAC, it makes a frame of the AAC-LC core. With every other
  codec or layout, the window stays as before.
- **The shortest hole.** A hole of up to 500 ms gets no silence (`LEAST_HOLE_MS`). Such a step can be a jump of the
  timestamps. The largest one in the recordings of ADR 079 is 61 ms. FFmpeg covers such a hole inside a window
  (measurement 1). There is one exception: a window that ends in front of a hole of both tracks. When the writer finds
  the next audio behind that hole, the silence goes up to the last picture over any length. A seek shows a picture
  only where the window has audio.
- **The delay.** The audio of a recording can lie behind its video in the file, and the writer sees a tag only when it
  comes. So the silence stays 5 s behind the video (`AUDIO_LAG_MS`) until the audio comes back or the window ends.
  FFmpeg waits 10 s for a track before it writes the other one alone, so 5 s leave some room. When an audio frame lies
  farther behind its video, the silence stays as far behind as this frame. A step back of more than 10 s is a restart
  of the timestamps, and the window ends in front of it (ADR 046). Audio that comes behind the silence of its place is
  left out.
- **A hole of both tracks.** A step of more than 10 s between two pictures gets no silence (`VIDEO_STEP_LIMIT_MS`).
- **The borders.** The silence of a window goes up to the keyframe where the next window starts. When audio starts at
  most 500 ms behind that keyframe, or in front of it, the silence goes up to this audio. When a window starts without
  audio, the writer looks back in the file for the last audio. So the two windows measure one hole in the same way.
  Each look reads at most 5 s of the recording, or as much as the audio of the window lies behind its video. A window
  needs a look only when it has no audio within 500 ms of the border. The audio can be missing there, or it can lie in
  another place of the file than its video. One exception is a window that ends in front of a hole of both tracks. It
  always needs a look.
- **A new configuration.** A window with audio of the recording ends at an audio configuration that differs from the
  one in its head (ADR 046). The silence at such an end goes up to the last picture, or up to the next audio in the
  file when that is earlier. Silence alone does not end a window there.

### A hole of more than 15 s

ADR 046 has the limit of 15 s because the page sees only the buffered ranges. A browser can remove data on its own,
and the video between two ranges can exist while its audio is missing. A jump over such a part would skip pictures.

The page now keeps a list of the holes that the source has (`provenHoles` in `mse/controller.ts`). Two pictures in a
row prove a hole when no picture can lie between them:

- two pictures of one window
- the last picture of an FLV window, and the first picture of the window that starts at the keyframe tag where the
  first one ended

The page seeks over a hole of any length when the list has it, with the rules of ADR 046 for a shorter hole. The audio
can end earlier or start later than the pictures, so the page permits 1 s on each side. Without this proof, the limit
of 15 s stays. A fragment whose pictures the page cannot read proves nothing. When the timestamps of a recording start
again, one part can have pictures for a hole of another part. The page then drops the list, and it notes no new hole.

An FLV window names the place where the next window starts, which is a keyframe in most cases. When this place lies
behind the target of a seek, no window holds the target. The page then starts the next window at any distance, and the
hole shows. A window can end at the place where the page asked it to start, as when no keyframe lies behind that
place. The page then starts no next window. Otherwise, one seek would start the same window again and again.

## Rejected alternatives

- **A larger limit than 15 s.** The page would then skip pictures that exist, when their audio is missing or when the
  browser removed them.
- **Silence from FFmpeg.** Its filters need a decode and an encode of the audio. The windows copy the audio.
- **Two SourceBuffers.** The element also plays only where both of them have data, by the specification of Media
  Source Extensions.

## Consequences

- The preview of an FLV plays and seeks where its audio is missing. A window with no missing audio has the same bytes
  as before. This is true for audio that lies at most 5 s from its video in the file.
- A hole of any length in both tracks no longer stops the playback of an FLV whose timestamps rise. In a Matroska,
  MPEG-TS or MP4 window, the same is true when one window has the pictures on both sides of the hole.

These limits are known:

- MPEG-TS, Matroska and MP4 get no silence, because FFmpeg reads those files itself.
- More than two channels, AAC Main, the enhanced tags of FLV and other codecs get no silence. There is also none in
  front of an audio configuration that comes only later in the file.
- At the border of two windows, the playback still jumps over a hole of the audio of up to 500 ms. It also jumps over
  one of up to 1 s with not more than 500 ms on each side of the border.
- The audio can lie more than 5 s behind its video in the file. A window learns this delay from its audio frames, and
  it keeps the largest one. Before it knows the delay, it can lose the part of the audio above 5 s. This can occur at
  the start of the recording, where the audio comes back behind the start of a window, and where the delay grows. The
  silence of a window with no audio can also overlap the first audio of the next window, by up to 5 s. In a test, each
  picture at such a border was right. There was no test of the sound there.
- The audio can lie more than 500 ms behind its video in the file. When a hole of both tracks then follows inside a
  window, silence takes the place of the last audio in front of the hole.
- Video with less than one picture in 10 s and no audio gets no silence between its pictures.
- An MP4 in windows (ADR 103) with no tracks for 70 s still stops in front of the hole. No window has pictures on both
  sides of it. This fault is older than this record.
- A step back over a hole of both tracks can show a picture up to 24 pictures in front of the last one. This fault is
  older than this record.
- There was no test in Chromium, in WebView2, or in the built application.
