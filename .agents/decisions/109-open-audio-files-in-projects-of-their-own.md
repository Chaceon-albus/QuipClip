# 109. Open audio files in projects of their own

- Status: Accepted
- Date: 2026-12-27
- Deciders: capric98
- Amends: ADR 002, ADR 003, ADR 010, ADR 022, ADR 026, ADR 028, ADR 030, ADR 036, ADR 037, ADR 046,
  ADR 052, ADR 056, ADR 062, ADR 069, ADR 070, ADR 072, ADR 085, ADR 087, ADR 091, ADR 094

## Context

The import refuses a file that has no pictures. The user asked for the import of audio files, such as `.m4a`, and
chose this scope on 2026-12-27:

- A project can have only audio files.
- A project cannot have audio files and videos together for now.

An audio project needs the accuracy of a video project. An edit point is an integer PTS (ADR 002), and the export cuts
at that PTS (ADR 014). Only an export with Copy audio cuts at whole packets (ADR 048). But three parts of QuipClip need
pictures:

- The probe takes the times of a source from its video stream.
- The preview learns the PTS of the playhead from the callback of a presented frame (ADR 003).
- A step, a mark and a trim move by one video frame (ADR 022, ADR 028, ADR 030).

## Measurements

All measurements are of 2026-12-27 with FFmpeg 9.1 on macOS 27.3.1. The test files had a signal that shows its own
time. So a script could compare the content that played with the position that the test asked for. AVPlayer is the
media engine of WKWebView. A hidden WKWebView repeated some of its seeks. Headless Chrome replaced WebView2, which was
not measured.

1. **The media engines are not exact.** The table gives the error of the content after a seek, in files of 20 minutes.

   | Format                      | macOS         | Chrome                                          |
   | --------------------------- | ------------- | ----------------------------------------------- |
   | M4A from FFmpeg, WAV        | None          | None                                            |
   | MP3 with a constant bitrate | 13 ms         | 13 to 75 ms                                     |
   | MP3 with a variable bitrate | 0.1 to 15.2 s | 1.6 to 8.4 s                                    |
   | Raw AAC, FLAC, Opus         | 9 to 108 s    | Less than 24 ms, but some seeks took 1 s to 5 s |

   For M4A from an Apple encoder, the two engines played content that differed by about 48 ms.

2. **No frame callback.** No engine called `requestVideoFrameCallback` for a file with no pictures.
3. **PCM windows of FFmpeg are exact.** Each window had 20 s of PCM. FFmpeg decoded from 1 s in front of it, and
   `aresample` with `first_pts` cut the output at its start. A script compared the windows with a decode of the whole
   file, for AAC, HE-AAC, ALAC, MP3, PCM, FLAC, Opus, Vorbis, WMA and AC-3. The files were also in MP4, Matroska, WebM
   and MPEG-TS, and 6 of them had 20 minutes.
   - In a file with a time base of 1 ms (Matroska, WebM, WMA), some windows were up to 1 ms early or late.
   - In the other files, no window was early or late. The samples were equal in most files. HE-AAC differed by 0.4 % of
     the level. In two AAC files, some windows differed by up to 9 % of the level. The cause was the noise substitution
     of the encoder. A file with the same sound and without this substitution had no such difference.
   - Some files had timestamps that did not agree with their samples. `aresample` had a limit of 5 ms, as for the step
     cue (ADR 079). Behind a gap or an overlap of 40 ms, each sound was then within 0.4 ms of its timestamp. With the
     default limit of 100 ms, it was 40 ms from its timestamp up to the end of the window. With the limit of 5 ms, a
     gap of 4 ms and a slow drift moved a sound by up to 5 ms from its timestamp.
   - Without the 1 s in front, the first samples of AAC and MP3 differed by up to 7 % of the level.
   - The first samples came after 36 to 57 ms. In an MP3 of 5 hours with a variable bitrate, this time grew with the
     position. It was 30 ms at 1 minute and 140 ms near the end.
   - An MP3 and a raw AAC changed their sample rate and their channels in the middle. The windows were right when a
     separate filter graph converted the format (ADR 098). In this form, some windows of other files moved by 1 sample.
     With one graph, the window had silence behind the change, and then late audio up to its end.
   - An MPEG-TS with a change of its sample rate had many short silences behind the change. With the option of ADR 098
     against calculated times, the window was right.
   - No filter converted a stream of 9 channels that names no channel layout. The filters of an export did not do it
     either.
   - Some windows had no audio. They lay in a gap of 60 s, or behind the end of a short audio stream. With one graph,
     FFmpeg ended without an error and without samples. With two graphs, it failed, because the second graph got no
     frame. It did not fail when the first graph added one sample of silence at its end.
   - A track started 13 hours behind a window, and its sound was in that window. FFmpeg gives the graph the first frame
     behind the window, and `aresample` did not write so much silence in front of it. The window was right when a filter
     in front of `aresample` removed the audio from 0.1 s behind the window on.
4. **A player of this PCM is exact.** A test page played the PCM of FFmpeg with Web Audio and read the clock of the
   `AudioContext`. In both engines, the content and the position at a pause agreed with the PTS within 0.1 ms.
5. **The start and the end.** ffprobe gave no start for WAV and raw AAC, and the first packet of these files had the
   PTS 0. An MP3 started at 25.1 ms, and an M4A from an Apple encoder at 47.9 ms. The length that ffprobe gave for raw
   AAC was up to two times the real one. The end of the last packet (ADR 052) was up to 44 ms behind the last decoded
   sample. An encoder fills its last packet, and the decoder removes that part. In a WMA, the end of the last packet
   was 47 ms in front of the last sample. ffprobe can also decode the last seconds of a file. A script compared the end
   of this audio with a decode of the whole file, for 97 files.
   - With a time base of one sample or finer, the end was right, to one sample.
   - Matroska, WebM and WMA have timestamps in whole milliseconds. The end of the last frame alone was up to 1 ms
     wrong. An Opus file of 20 s in a WebM ended at 20.001 s. The end that agreed with the timestamps of all decoded
     frames was right when the sound ended at a whole millisecond. In the other files, it was less than 1 ms from the
     end of the sound.
6. **The delay of the output.** In Chrome, the clock of the `AudioContext` was 11 to 16 ms ahead of the output
   position from `getOutputTimestamp`. The sum of `baseLatency` and `outputLatency` was 13.3 ms. In WebKit, this sum
   was 3 ms, on a device whose buffer has 4096 frames (85 ms).
7. **The start of a piece in an export of only audio.** The graph of the export joined 40 pieces in front of a marker,
   for 7 pairs of sample rates. The marker was compared with the sum of the lengths of the pieces. With pieces of 5 ms,
   10 ms and 100 ms, the error was less than one output sample for each piece. At some pairs of rates, pieces of 1 ms
   lost all their samples, and pieces of 3 ms lost a part of them. A second test measured the length of one piece, for
   111 pairs of a source rate from 2000 Hz to 192000 Hz and an output rate from 8000 Hz to 192000 Hz. A piece with 64
   samples or more at both rates had an error of less than one output sample. Some pieces with fewer than 30 samples at
   one of the rates lost samples, or all of them. A third test measured 1108 pieces with fewer than 64 samples at one of
   the rates, for the same pairs. 923 of them had another length, and 712 of these lost all their samples. Then each
   piece got one second of silence behind it, the change of the rate, and a cut at the nearest output sample. With this,
   all 1108 pieces had the right length. A fourth test used rates from 1 Hz to 384000 Hz. 304 pieces with 64 samples or
   more at both rates had an error of less than one output sample. At rates of 128 Hz or less, one second of silence was
   too short for some pieces, and they lost all their samples. With 24 samples or more of silence at the lower one of
   the two rates, all short pieces had the right length.
8. **A very short file.** Eight encoders wrote a level of 1 to 480 samples, at 11 output rates from 2000 Hz to
   384000 Hz. Some encoders do not have some of these rates. FFmpeg then converted the audio again, behind the graph.
   When the audio had 20 samples or fewer at the lower one of the two rates, the file had no packets. With 25 samples or
   more, it had packets. Then each short file got silence behind the level, up to 9 ms and up to 64 samples. With this,
   each file had packets with the level. `libvorbis` refused 384000 Hz in both tests.

The measurements did not include a playback of hours, a change of the output device, or a sleep of the computer.

## Decision

### An audio source

A source is an **audio source** when its file has an audio stream and no pictures. A cover image (`attached_pic`) does
not count as pictures. The streams decide the kind, and the extension does not. So an MP4 or a Matroska file with only
audio is an audio source too. Each other source is a **video source**, and its rules do not change.

An FLV with no video stays refused, because its reader finds each place at a video keyframe (ADR 046). A file with no
audio and no pictures stays refused too.

Each file dialog that takes a video also takes these extensions: `m4a`, `mp3`, `wav`, `flac`, `aac`, `ogg`, `opus`,
`wma`, `mka`, `aiff` and `aif`. These dialogs are Open, Locate, and Re-import in the export dialog (ADR 072). A drop
takes the extensions too.

### The probe

The **time stream** of a source gives its times. For a video source, it is the video stream. For an audio source, it
is the preferred audio stream (ADR 070). The choice of another audio stream does not change the time stream, so each
mark keeps its place.

`MediaProbe` gets the field `audioOnly`, which only an audio source has. For an audio source:

- `videoStreamIndex`, `videoTimeBase`, `videoStartPts`, `videoDurationTicks`, `videoEndPts` and
  `approximateDurationSeconds` describe the time stream. The names stay, because the project file and the requests to
  the backend use them.
- The start is the one that ffprobe gives. For a stream that starts late in a Matroska or an MPEG-TS, ffprobe can give
  the start of the container (ADR 014). So when the first packet of the time stream has a later PTS, that PTS is the
  start. It is also the start when ffprobe gives none.
- The exact end is the end of the last sample that FFmpeg decodes (measurement 5). The import first reads the last
  packets, as for a video (ADR 052). When ffprobe gives no length, as for a WebM from a web page, the import reads the
  packets from the start of the file. Then ffprobe decodes the last 10 s in front of the end of the last packet.
- A container rounds a timestamp to its time base, so one timestamp alone does not give the end. But frames with no gap
  between them share one count of samples. The exact end must agree with the timestamp of each of these frames. The
  first whole tick that agrees is the exact end. When none agrees, the exact end is the last tick in front of the end.
- `videoDurationTicks` and `approximateDurationSeconds` are the length from the start to the exact end. The length from
  ffprobe can be wrong (measurement 5).
- When a read gives no start or no exact end, the import refuses the file. So the ruler, the player and the export know
  the end of each audio source.
- The video codec is empty, the size is 0 × 0, and the other facts of the pictures and the frame rates are absent. To
  know the kind of a source, code reads `audioOnly` and not these values.

### The step of 10 ms

A step of an audio source is 10 ms, counted from its start PTS. For the page, a step is a frame at a constant rate of
100 frames per second. The import on the page writes 100/1 into the two frame rates of the source. So the rules of the
frame grid (ADR 022, ADR 028) also hold for an audio source. They apply to the step keys, the jumps, the marks, the
trim, the typed time and the zoom limit. A mark has the PTS that is nearest to its step.

- **The step of a position.** The rule of ADR 028 gives the step that holds a position. Where 10 ms is not a whole
  number of ticks, the PTS of a step is rounded. That rule then has a margin of one tick, and at least 1 µs. So a seek
  to a mark shows the step of that mark.
- **The step on the screen.** A video needs no seek to a target that is on the screen (ADR 026). The player of an audio
  source can be behind the start of the step on the screen. This occurs at the Out of a segment. It also occurs during a
  playback, because the player reports a step only once for each animation frame. So these actions seek in each case:
  Home, End, Go to In, Go to Out, a click on the edge of a segment, a typed time, and a jump in time (ADR 037). One jump
  does not: a jump forward from the last step does nothing, so a held key does not play this step again and again. A
  step key and a jump count from the step on the screen.
- **A typed time.** It goes to the start of the step that holds the last tick with the typed timecode (ADR 028). So a
  typed time of 1.005 s goes to the step at 1.000 s, and no typed time goes behind the last step. The time 0 goes to the
  first step, and so does a relative time in front of the start. Without this rule, the time 0 would go to the second
  clip when the first one is shorter than half a millisecond.
- **The last step.** The last step of a source is the last frame of the grid (ADR 022). It starts in front of the exact
  end by more than the margin of ADR 028, and it can be shorter than 10 ms. A source that is not longer than the margin
  has step 0 only. The margin is 1 µs. Where 10 ms is not a whole number of ticks, for example at 22050 Hz, it is one
  tick, and at least 1 µs. There, a rest of one tick at the end is no step. It belongs to the step in front of it. So
  the playback and an Out at the end of a clip include it. When each sample has a tick, this rest has less than 0.15 ms
  at 7350 Hz or more.
- **No later step.** No position of a source has a step behind the last one. The end of the source belongs to the last
  step. A position directly in front of the end does too, where the margin of ADR 028 reaches over the end. In a
  sequence, the end of the last clip belongs to the last step of that clip.
- **The next clip.** A step key goes to the next clip only from the last step of a clip. From the first step of a clip,
  it goes back to the last step of the clip in front. A video keeps its own test, which has a tolerance of half a frame.
- **A long tick.** An MP3 in an AVI has a tick of about 26 ms, so most steps of 10 ms have no tick of their own there.
  When a tick is about 5 ms or longer and 10 ms is not a whole number of ticks, each tick is a step. The rate is then
  the number of ticks in one second.
- **Several clips.** The steps of each clip count from its own start. The length of an audio file is rarely a whole
  number of steps. So a sequence of several audio clips never has the common rate of ADR 052. It has these rules:
  - End goes to the last step of the last clip. A typed time behind the end and a jump over the end go there too.
  - The target time of a jump (ADR 037) decides the clip. It counts from the exact start of the first step, and not
    from its rounded PTS. Inside the clip of the first step, the jump is a whole number of steps. It stops at the first
    and at the last step of that clip. So a jump and the same jump back return to the first step, if neither stopped
    there. In another clip, the jump goes to the step that a click at the target time shows.
  - The search for the previous and the next edit point (ADR 037) compares the steps of the points with the step of the
    playhead.
  - A trim uses the steps of the clip that has the edge, and the edge stays in that clip (ADR 052).
  - The length of the sequence in ticks and the PTS of its end must each be in the range of a PTS (ADR 002). Otherwise,
    the sequence does not take the new clip. This can occur for files of some hours with unusual sample rates.
- **A trim.** The release of a drag writes the PTS of the step that holds the target, and it writes it at once (ADR
  030). The rule of the steps gives this PTS, and the player reports the same PTS for the step. So the trim waits for no
  report. The In can go to each step in front of the Out, and the Out to each step behind the In. An Out that is at the
  exact end of its source when the drag starts can stay there. For this target, the player goes to the last tick. No
  other Out can go there. (Added on 2026-12-28.) When the drag starts with the playhead on the last step, also during a
  seek to that step, a snap to this playhead leaves such an Out at the exact end too (ADR 030). Then the player goes to
  the last step. The conditions of ADR 030 for a stored boundary and for the distance use the PTS of this snap target.
  During a seek on a sequence of several audio clips, this PTS is the start of the step that holds the target of the
  seek. The preview of the trim shows the PTS that a release writes, and not the playhead (ADR 030). So it shows the
  exact end. It also stays at its place when a key moves the playhead during the drag.
- **The samples of a drag.** The store drops a scrub request at the time of the last request (ADR 022). For an audio
  source, it does this only when the last request was a scrub request too. When an exact seek ends, the display goes to
  the start of the step, which can be in front of the target. A playback can also go on from an exact seek and pause
  later. In both cases, the drag must show its target again. This repeat is a move of zero length, so it makes no sound.

This rate is a rule of the page, and not a fact of the file:

- The probe in the backend gives no rate. The page writes no rate into the project file.
- The timecode shows milliseconds, `HH:MM:SS.mmm` (ADR 028), and no frame number.
- The status bar and the export dialog show no frame rate for an audio source.

### One kind of source in a project

The clips of a sequence have audio sources or video sources, but not both. When the import would put a source of the
other kind into the sequence, it refuses that file with an error of its own. The other files of the request still
import. The test runs when the answer of the import comes, and it reads the clips of that moment. The page does not
keep the media of a refused file. So the streams that the user selected for the export stay. A sequence with no clip
accepts a file of either kind.

The open of a project refuses a document whose clips have sources of both kinds. The test is one more rule of the
sequence in step 7 of ADR 072, because only the new probes know the kinds.

The format of the project file does not change. An earlier version of QuipClip cannot import an audio file. So it
shows the sources of an audio project as files to locate (ADR 072), and it does not change the project file.

### The player

The preview plays an audio source with a player of its own, and not with a media element (measurement 1). FFmpeg
decodes the audio, the backend sends the PCM to the page, and the page plays it with Web Audio. The player has the
properties, the methods and the events of a media element that the playback store reads (`PlaybackMediaElement`). So
the store, the playback of the sequence and the transport controls work as for a video. These rules are its own:

- **Calibration.** The media time 0 of the player is the start PTS of the source. So the anchor of ADR 003 is known
  before a playback, as for the sources of ADR 046.
- **Presented frames.** In place of a frame callback, the player reports the start of the step that holds its
  position. It reports when it loads, after each seek, at each animation frame with a new step, and when it stops.
- **Position.** During a playback, the position is the one that leaves the output. The player reads the clock of the
  `AudioContext` and subtracts the latency that the web view reports (measurement 6). A pause keeps that position. The
  sound that is already on its way to the device still sounds, and the next playback starts behind it.
- **Seek.** A seek needs no picture, so it ends with no wait for data. A seek to a PTS goes to the exact time of that
  PTS, without the 3 µs of ADR 022. With them, a playback from an In would leave out the first sample. A step goes to
  the PTS of its step, and not to the middle of the step. So a playback from there has the whole step.
- **Wait.** A playback starts when the player has the PCM of the next 0.5 s. Less is enough when the Out or the end
  comes before that. When the PCM of the position is missing during a playback, the position stands still, and the
  preview shows its sign for buffering.
- **Out.** The player reads the Out of a segment playback (ADR 026) before it gives samples to Web Audio. It plays each
  sample in front of the Out, and no sample at or after it. When its position is at the Out, it tells the store. The
  store then makes the stop of ADR 026: it pauses the player, and the last step of the segment stays on the playhead.
  The store makes this stop once, and it completes the segment for Play Program (ADR 074). A report of the last step
  during the playback is no stop, because the rest of that step must still sound. A video stops at the first callback
  of its last frame.
- **End.** The end of the player is the exact end of the source. There, the player pauses and reports the end, as a
  media element does. An Out at the exact end takes this rule and not the rule before it.
- **Hidden window.** A hidden window gets no animation frames, so the player does not report each new step there. It
  still makes each other report, also the one when it stops. The playback goes on. The player still loads the next PCM
  window, tells the store about the Out, and reports the end.
- **Another audio track.** A change of the audio track replaces the player, as it replaces the element of a
  `MediaSource` source (ADR 070). The new player reads the index and the number of channels of the new stream, and no
  PCM of the old stream stays. It goes to the destination of a seek that runs, or else to the position of the playhead.
  The playback does not start again.
- **Failure.** When a window fails, the preview does what it does for a failed window of ADR 046. When a player
  already got PCM of the source, the preview stops with a notice, and the next seek loads the player again (ADR 039).
  The playhead then stays at the start of the step on the screen, and not at the position of the player. Otherwise, the
  preview shows the panel for a failure.

### The PCM windows of the player

The player gets its PCM in preview windows (ADR 046) of the video lane, with the new container value `audio`. A window
has 20 s, and its place is fixed. Window `k` has the time from `20 k` s to `20 (k + 1)` s behind the start PTS. One run
of FFmpeg makes one window:

- FFmpeg reads from 1 s in front of the window to 0.5 s behind it. `aresample` cuts the output at the start of the
  window. When the timestamps differ by more than 5 ms from the samples, it writes silence or removes samples, as for
  the step cue (ADR 079). A smaller difference stays (measurement 3).
- The samples are `f32le` at 48000 Hz. A stream of one channel stays mono, and each other stream becomes stereo. The
  request names the number of channels, because the conversion from mono to stereo lowers the level by 3 dB. When the
  probe does not know this number, the request names two channels. A mono stream then has this lower level.
- A separate filter graph converts the format when the installed FFmpeg can feed one graph from another (ADR 098).
  FFmpeg removes the audio in front of the time 0 between two graphs. So this graph moves all times, and behind it each
  window starts at 10 s.
- For an MPEG-TS, the window has the option of ADR 098 against calculated times. The request says that the source is an
  MPEG-TS.
- A window can have no audio, for example in a long gap, or where an audio track ends before the time stream. This is
  no failure, and the window is silence. So that FFmpeg does not fail there, the graph that converts the format adds one
  sample of silence at its end (measurement 3).
- FFmpeg also reads the first audio behind the window. The audio from 0.1 s behind the window on is removed before
  `aresample` places the samples. Otherwise, a track that starts hours later can sound in the window (measurement 3).
- When a playback goes over the join of two windows, the page blends the first 5 ms of the later window with the samples
  that the earlier one has behind its end. When the two are equal, the blend changes nothing. Otherwise, it makes the
  change at the join less sharp. It does not correct a difference of time.
- When FFmpeg completed a window and it has fewer samples, the rest of it is silence. In a window that still runs, the
  missing samples are not silence, and the player waits for them. The page drops all samples of a window that failed. It
  also drops those of a window that it canceled before the 5 ms behind the window came. It requests such a canceled
  window again when the player needs it.

The page acknowledges the bytes of a window when they arrive (ADR 046), as for the step cue. So the process of a window
does not wait for the playback. A window with one graph can be too long behind a change of the format (measurement 3).
The page drops all samples behind the 0.5 s that follow a window.

The player loads the window of its position, and then the next window when less than 10 s are ahead. When a paused
player rests at a position for 0.3 s, it loads the PCM that a start there needs. So a later play can often start at
once. The page keeps the window of the position, the one before it and the one after it.

### The step cue

A step and a scrub play the PCM cue of ADR 062, on macOS and on Windows. Its windows are those of a native source. A
new cue needs 50 ms of PCM behind its start. So a step in the last 50 ms of an audio track has no sound of its own. A
cue that a quick step or a held key extends can play a part of these 50 ms. An audio track can be longer than the time
stream. A cue near the end can then play sound from behind the end of the source.

### The preview

In place of the picture, the preview shows a sign for audio and the name of the file. It shows subtitles as on a video.
Export Frame (ADR 069) is not available.

### The export and the loudness measurement

An export of audio sources writes only audio (`audioOnly`, ADR 036), whatever stream the preset starts with (ADR 087).
The switches of the streams are locked, as for a source with no audio. The dialog shows no settings and no facts of
the video. The output is an `.m4a` or an `.mka` file, as before. The backend refuses a request that writes video from
an audio source. The loudness measurement (ADR 061) reads the same plan.

The resampler can lose the samples of a very short piece (measurement 7). In an export with video, the piece still gets
the length of its video. An export of only audio has no video, so each later piece would come early. So these exports
have one more rule, for a piece whose sample rate changes and that has fewer than 64 samples at its own rate or at the
output rate:

1. The piece gets silence behind it before the change of the rate. The silence has one second or more. It also has 64
   samples or more at the lower one of the two rates.
2. A cut behind the change gives the piece its length. This is the nearest number of whole output samples, and one
   sample or more.

The encoder can need a sample rate that is not the output rate. For example, Opus has no 44100 Hz, and AAC has no rate
below 7350 Hz. FFmpeg then converts the joined audio again, and a very short file can lose all of its samples
(measurement 8). So the whole file of such an export has 9 ms or more, and 64 samples or more. A shorter file gets
silence behind its audio, and the check of the finished file (ADR 036) expects this length. At an output rate of 6400 Hz
or more, a segment of one step (10 ms) is long enough.

A marked place is a PTS in the time base of the time stream. So the export also refuses a source whose file changed to
the other kind after its import, also after "Export anyway" (ADR 024). The message tells the user to give the new file
another name. With the old name, the same size and the same time of the last change, it is the revision that the session
knows, and an import keeps the facts of the old file (ADR 052).

Copy audio keeps the rules of ADR 048. It takes AAC, MP3, AC-3 and Opus from an MP4, a MOV, a Matroska, an MPEG-TS or an
FLV file. So it is not available for a raw MP3 or AAC file, or for a WAV, a FLAC or an Ogg file.

### The recognition and the subtitles

A recognition of an audio source (ADR 085, ADR 091) and `export_piece_starts` use the plan of an export of only audio.
Such a plan has no stand-in video, so the rule for the start of each piece has two changes:

- The length of a piece is the length of its audio.
- The bound of a piece is one output sample plus 2.25 µs, also for a very short piece, because the export keeps its
  length.

This bound comes from measurement 7. It is for the resampler and the rounding. It is not for the extra audio that the
consequences name.

### The waveform

The waveform of an audio source (ADR 056) starts by itself, because no picture helps the user to find a place. When no
job runs, the page looks for the first clip whose audio source has no waveform, and it starts the job of that source.
It does not start the job of a source again after the user hid the waveform or canceled the job, or after the job
failed. The menu of the clip can still start it. A change of the audio track removes the waveform (ADR 070). The same
rule then starts the job for the new track.

The page keeps a choice of the user until QuipClip quits or the user starts the waveform from the menu. The choice also
holds for another audio track of the source. A failure holds only for the audio track that failed, and only until a
project opens or the user selects Clear Timeline. Then the page tries the file again. A Redo of a clear does not count.

When no clip uses the audio source of a job any more, for example after Clear Timeline, no menu can cancel the job. So
the page cancels it, and the next source has its turn. When an Undo brings the clip back, the waveform starts again.

The warning that the preview can stutter while a job reads the file (ADR 056) does not show for an audio source. The
player loads the audio some seconds before it plays it. A failure of the job still shows its notice.

### The texts

A text of the interface that applies to both kinds of source does not name a video. It says "file" for a source file and
"clip" for a place on the timeline. So the two forms of Save Subtitles (ADR 091, ADR 094) have new labels: "Edited
version" in place of "Edited video", and "Original file" in place of "Original video". The title of the export dialog
is "Export".

An audio source has texts of its own where the text for a video names a frame. These are the badges of the preview for a
boundary at the playhead, and the names of the two step buttons.

## Rejected alternatives

- **A media element for M4A and WAV.** The other formats still need the player of this record. Then QuipClip has two
  paths for one task. For M4A files from Apple encoders, the two engines also differ by 48 ms (measurement 1).
- **A copy of each file in a format that plays right.** A copy takes time and space before the first playback. A WAV
  of 5 hours has 3.5 GB.
- **One run of FFmpeg from the position to the end of the file.** It has no joins. But its filters hold the silence of
  a long gap in memory (ADR 096). Its process also waits while the playback is ahead or pauses. With an FFmpeg that
  cannot feed one graph from another, all audio behind a change of the format would be late.
- **The rate of 100 frames per second in the probe.** The backend and the project file would then have a rate that
  the file does not have.
- **A test of the kind in each reader of the frame rate.** More than ten places read the rate, and one of them makes
  the common rate of all clips. A place without the test would have no step.
- **New names for the fields of the time stream, or a new version of the project format.** An earlier version of
  QuipClip deletes an autosave whose format it does not know (ADR 089). With the present format, it asks for the
  files.

## Consequences

- The marks of an audio source lie on steps of 10 ms from its start. An Out at the end of a clip (ADR 052) can lie
  between two steps. The cut is exact at the PTS of the mark, except in an export with Copy audio (ADR 048).
- As for a video, no edit action writes an Out at the end of the last clip (ADR 052). So the last step of the last clip
  is not in a segment. It has about 10 ms or less. The one exception is an Out that was there before a Remove or a Move
  made this clip the last one.
- At the junction of two clips, the preview is silent until the next player has its PCM. The export has no such silence
  (ADR 052).
- Two clips of one file share the player. The rules of the scrub sound (ADR 022) compare times of that file, and not
  places in the sequence. So when a drag goes from one of these clips to the other, one sample can have the sound of
  the wrong direction. It has no sound when the two times are equal. This also occurs for a video.
- In a file with a time base of 1 ms, the preview and the export can differ by 1 ms. The exact end can be up to 1 ms
  from the end of the sound, when the sound does not end at a whole millisecond or when two whole milliseconds agree
  with the timestamps. An export can then have silence of up to 1 ms there, or lose this rest of the sound.
- The exact end counts each frame at the sample rate from the probe, because ffprobe does not give the rate of a
  frame. A file that was joined from two files can have another rate at its end. The exact end can then be wrong by
  about 0.1 s or less.
- Timestamps can disagree with the samples of a file. A sound of the preview can then be about 5 ms from its timestamp.
  In the export, a gap of more than 1 ms at the start of a piece becomes silence. Inside a piece, a gap leaves the
  sound behind it early. The export adds the missing silence only when the sound is more than 0.1 s early (ADR 014,
  ADR 091), as for a video.
- FFmpeg calculates the times of a raw AAC from its first sample rate only. When such a file was joined from two files
  with different rates, the times behind the join and the length of the source are wrong. With a higher second rate, the
  preview has a silence of about 6 ms each 70 ms there. With a lower second rate, it drops a part of the sound there.
  With half the rate, that is about half of the sound.
- On macOS, the latency that the web view reports can be less than the delay of the device (measurement 6). The sound
  then comes later than the playhead by the difference. This is one part of the error of a mark that the user sets by
  ear during a playback. The step of 10 ms and the time between two reports of the player are other parts.
- A read of the exact end that takes too long refuses the file. In a raw AAC, FFmpeg finds a time only when it reads the
  file from its start. So a long file of this kind on a slow share can be refused, and it can be opened from a local
  disk.
- FFmpeg cannot mix a stream of more than 8 channels that names no channel layout, for example of 9 channels. The
  preview of such an audio source shows the panel for a failure. An export fails too, as that of a video with this audio
  does today.
- An FFmpeg before version 7.1 cannot feed one graph from another. The preview is then wrong behind a change of the
  audio format, up to the end of that window. The export can refuse such a change (ADR 098).
- The resampler mixes the end of a very short piece with the silence behind it. So the sound can be quieter there.
- An export of only audio that is shorter than 9 ms, or that has fewer than 64 samples, has silence at its end.
- An export of only audio cuts each piece at whole samples of its audio track. When the sample rate changes, each piece
  also has a whole number of output samples. At a source rate or an output rate below 2560 Hz, these errors can add up
  to more than 0.1 s, and at some hertz one piece can have such an error. QuipClip then refuses the finished file.
- An export of only audio keeps two kinds of extra audio, which an export with video removes. The calculated start of a
  later piece is then early by the sum of the extra audio in the pieces before it. The error of a subtitle there also
  depends on the time of its cue, because the recognition of the whole file can have the same extra audio.
  - A file that was joined without a new encode can have audio that overlaps by less than 0.1 s (ADR 096).
  - In MP2 and MP3, the first frame behind a rise of the sample rate lasts too long. In an MP3, that was 27 ms from
    22050 Hz to 44100 Hz (ADR 098).
- A project with videos and audio files needs a later record. It must say what the preview and the export show for an
  audio clip.
