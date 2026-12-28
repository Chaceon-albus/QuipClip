# 070. Choose the audio stream of a source

- Status: Accepted
- Date: 2026-11-26
- Deciders: capric98
- Amends: ADR 010, ADR 019, ADR 024, ADR 046, ADR 056, ADR 061, ADR 062
- Amended by: ADR 072, ADR 109

## Context

A file can hold several audio streams. A recording program can write the microphone and the
sound of the desktop as two streams of one file.

QuipClip used one audio stream of each source, and the user could not choose it. The parts of
QuipClip did not all use the same stream:

- The probe keeps one audio stream, the **preferred** stream: the first one with the `default`
  disposition, or the first audio stream when none has it. It does not keep the others, and it
  reads no language and no title.
- The export and the loudness measurement (ADR 061) read the preferred stream by its absolute
  index (ADR 014). The audio envelope (ADR 056) does the same, except for an FLV, whose input
  holds the audio tags only and is mapped as `0:a:0`.
- The windows of a `MediaSource` source and the PCM windows of the cue map `0:a:0`, the first
  audio stream of their input (ADR 046, ADR 062). For a file that is not an FLV, that is a
  different audio stream from the preferred one when the stream with the `default` disposition
  is not the first. The page still decides between a copy and a transcode of that audio from
  the codec of the preferred stream.
- The native `<video>` element, and the hidden `<audio>` element of the cue, play the stream
  that the web view chooses (ADR 019). No code reads the `audioTracks` of an element. The
  repository records no test of which stream each web view plays.

The user asked for a way to choose the stream. A file with one audio stream must look and
behave as before.

## Decision

### The probe lists the audio streams

The probe keeps a list of all the audio streams of a file, in the order of the file. For each
one it keeps the absolute index, the codec, the sample rate, the channel count, the `default`
disposition, and the `language` and `title` tags when the stream has them. It reads those two
tags in each letter case, because some Matroska files have them in upper case. The preferred
stream stays as it is, by the same rule.

### The override and the effective stream

The user can set an **override** for a source: one of its audio streams. The **effective**
audio stream of a source is its override, or its preferred stream when it has no override.

- The override is state of the session, kept for the id of the source. The id of a source names
  one revision of a file (ADR 007), so a file that changed is a new source with no override. Two
  clips of one source have one override.
- The override is not an edit of the timeline, and Undo does not change it.
- (Added on 2026-12-27.) The PTS of an audio source are those of its preferred stream, also when it
  has an override (ADR 109).
- The override records the absolute index of the stream, and its codec, its sample rate and its
  channel count from the probe of the import.
- The persisted source of the project document gets the optional field `audioStreamIndex`
  (ADR 010). A document without it has no override. Version 1 still writes no project file.

The menu of a clip label gets a submenu, "Audio Track", only for a source with two or more
audio streams. It has one item for each stream, and a mark on the effective one. An item shows
the number of the stream among the audio streams, from 1, its title or its language when the
file gives one, its codec and its channel count. The menus of two clips of one source show and
set the same override. A source with one audio stream, or with none, has no such submenu, and
nothing else in the interface changes for it.

A source that is an FLV has no such submenu and no override, also when the probe lists two or
more audio streams. QuipClip reads one audio stream of an FLV (ADR 046), and each reader of an
FLV keeps its own mapping.

### The export and the loudness measurement

The source of a request carries the optional field `audioStream` when the source has an
override: the recorded index, codec, sample rate and channel count.

- After its own probe, the backend takes the audio stream with that index in place of the
  preferred one. It refuses the request with `audioStreamChanged` when the file has no audio
  stream with that index, when the codec, the sample rate or the channel count of that stream
  differs from the request, or when the file is now an FLV. This also holds after "Export
  anyway" (ADR 024), which removes only the check of the revision.
- Each later step uses the full probe of that stream, as it used the preferred one: the first
  packet, the gaps, the plan, the copy of the audio and its tags.
- A request that writes no audio carries the field too, and the backend does not check it.
- When the effective stream of each source that has audio holds no packets, an export with no
  video is refused with `sourceHasNoAudio`, as before (ADR 036). An export with video writes
  silence for such a stream, as before (ADR 053). The backend never takes another stream in its
  place.

The loudness measurement prepares as an export does, with the same field. The key of a kept
result includes the effective stream of each source.

The confirm step of the export records the effective streams with the other facts of the step
before it opens the save dialog. When they differ after the dialog closes, the step sends
nothing and returns to the setup step. A change of an override while the setup step is open
gives the step new facts: the summary, the Copy audio switch and the stream switches read the
effective streams, and a measurement that runs for the old streams ends with no result.

### The audio envelope

The request of an envelope names the effective stream, which the cache key on disk already
includes. An FLV keeps its own mapping.

A change of the effective stream of a source ends the envelope job of that source, removes the
envelope that the timeline shows for it, and makes the page refuse each later message of that
job. The entries on disk stay under their keys.

### The preview through a MediaSource, and the PCM cue

For a source that is not an FLV, the request of a window names the effective stream, and FFmpeg
maps it by its absolute index, not `0:a:0`. The page decides between a copy and a transcode of
the audio from the codec of that stream, with the checks of ADR 046. An FLV has one audio
stream for QuipClip, and its inputs keep the mapping `0:a:0`. The backend refuses a request
that reads audio of a source that is not an FLV and names no stream. It does not probe the file
again for each window. The revision of the source binds the index to the file (ADR 058).

- **A `MediaSource` source.** A change of the effective stream replaces the preview element
  through the reload of ADR 039, with no stall, as a recalibration does (ADR 063). The new
  element gets a new MediaSource and new windows, and it goes back to the position of the
  playhead. The playback does not start again. While the reload runs, the preview is in the
  state of a recalibration: the actions that need a confirmed frame are off. The notice that
  the preview has no sound goes at the change, because it was about the stream before. A
  change while the preview is stalled, or while an element that is already retired gives way
  to its replacement, starts no reload of its own: the element that loads next reads the
  effective stream.
  - While a seek waits for its frame, the new element goes to the destination of that seek,
    not to the position that the playhead shows for it. The two can differ by less than one
    frame, and the destination names the frame.
  - When the preview shows the decode failure panel for the source, the change loads the
    preview again, with windows of the effective stream. A native source does not load again,
    because its element does not read the effective stream.
  - A playback that waits for the element of the next clip of the sequence does not start on
    the new element, after a reload and after a load from the failure panel. The seek to that
    clip stays.
- **A native source with a PCM cue (ADR 062).** A change of the effective stream replaces the
  cue, with its PCM and its windows. The element and its calibration do not change.

### The native preview

The native `<video>` element and the hidden `<audio>` element play the stream that the web view
chooses, as before. QuipClip does not control it and does not know it.

For a native source with two or more audio streams, the submenu therefore shows a note: the
playback of the preview can use a different audio track from the one that the export uses. The
note shows for each effective stream, also the preferred one. The step cue plays the effective
stream only where the PCM cue is active.

(Changed on 2026-11-26.) A save writes the override of a source as `audioStreamIndex`, and an
open reads it (ADR 072). An open refuses a file that has no audio stream with that index that
the user can choose.

(Changed on 2026-11-28.) A test in the application on macOS gave these results. The test used
two MP4 recordings of one recording program. The results hold for those two files. Other files
can give other results.

- For the file whose three audio tracks are in one alternate group (the `alternate_group`
  field of the MP4 track header), the `audioTracks` list of the element held the three tracks,
  in the order of the file. The track that the file enables was on.
- A change of `enabled` changed the track that played at once, also during playback. The user
  listened to that file and heard each chosen track.
- The file whose two audio tracks are each in their own group, with both tracks enabled, gave
  one entry in `audioTracks`. QuipClip cannot choose a track of such a file.
- The test did not include WebView2 on Windows.

So on macOS the native element now plays the effective stream when it can:

- The rule applies to a native source that is not an FLV and has two or more audio streams. It
  does not act on an element in a decode stall, in a decode failure, or during a recalibration
  (ADR 063). It acts on the new element when the recalibration ends.
- The element must list exactly as many audio tracks as the probe lists audio streams. The
  preview then turns on the track at the position of the effective stream among the audio
  streams of the probe. Only when that track reads back as on does the preview turn off the
  other tracks. A refused change thus leaves the track that played before.
- The preview applies the rule when it attaches an element, each time the element adds a
  track, and each time the effective stream changes.
- After each application, the preview records for the source the stream that it applied, and
  whether a final read-back shows only that track as on. A count that does not match, and a
  final read-back that shows another track as on, record that the preview cannot confirm the
  stream.
- A decode stall, a decode failure and a recalibration remove the record of the source. A
  switch to another clip keeps it.
- The note of the submenu shows for a native source unless the record names the current
  effective stream and confirms it. So the note shows for a source that the preview did not
  attach yet, for a choice of a stream that the preview did not apply yet, and for a file such
  as the one with two groups.
- On Windows nothing changes. The element plays the track that the web view chooses, and the
  note shows.

## Consequences

- For a file with one audio stream, the interface and each output stay the same.
- For a file whose audio stream with the `default` disposition is not its first audio stream,
  the preview through a MediaSource and the PCM cue now use the preferred stream, with no action
  of the user. Before, they used the first stream, with the codec decision of the preferred one.
  The sound of such a preview can change, appear or go.
- FFmpeg writes an MP4 header that is not valid for a window that copies an AC-3 stream with no
  packet in that window. The preview then shows the decode failure panel. This was so before
  for the first audio stream of a file. It is now so for the effective stream. A file whose
  preferred stream is such a stream, and is not its first audio stream, can thus lose a
  preview that it had.
- For a native source with several audio streams, the sound of the playback can differ from the
  sound of the export, the envelope and the PCM cue, as it could before. The note says so. A
  later record can set the audio track of the element, after a test of the two web views.
  (Changed on 2026-11-28.) On macOS the element now plays the effective stream when its tracks
  match the streams of the probe and a final read-back confirms the change ("The native
  preview"). On Windows, and for a file where the preview cannot confirm the stream, the sound
  can still differ, and the note shows.
- A stream with no packets and with no sample rate in the probe stops an export that writes
  audio with `sourceAudioRateUnknown`, before the rule of the silence applies. A preferred
  stream of that kind did so before. The user can now choose such a stream.
- An override that names the preferred stream is an override: the request carries it, and the
  backend checks it. The loudness measurement keeps one result for it and for no override,
  because the effective stream is the same.
- An override lasts for the session, until a version saves the project.
- A change of the override of a `MediaSource` source loads the preview again, so the preview
  shows a short wait and stops a playback.
- A trim whose edge the user released, and which waits for its frame, is not applied when that
  reload starts during the wait. This is the rule of a trim for each loss of the element.
