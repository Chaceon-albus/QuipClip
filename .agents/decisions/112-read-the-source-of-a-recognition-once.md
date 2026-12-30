# 112. Read the source of a recognition once

- Status: Accepted
- Date: 2026-12-30
- Deciders: capric98
- Amends: ADR 050, ADR 055, ADR 056, ADR 085, ADR 097, ADR 111

## Context

A recognition of speech read its source two times. The check of the audio decoded the audio to find its gaps
(ADR 096), and then the audio process of FFmpeg decoded it again for the worker (ADR 085). The envelope of the same
source is a third read (ADR 056). On a network share, each read of a long recording takes minutes.

The audio lies between the pictures, so a read of the audio alone still reads most of the file. This table gives the
bytes that FFmpeg read from files of 126 MB, with video of 6 Mbit/s and AAC, in percent of the file:

| Container | Check of the audio | Recognition |
| --------- | ------------------ | ----------- |
| Matroska  | 100                | 100         |
| MP4       | 88                 | 88          |
| FLV       | 88                 | 88          |
| MPEG-TS   | 103                | 103         |

On 2026-12-30, the user decided these points:

- A recognition reads the source once. It stores the audio in the work directory that the job has already, and deletes
  it when the recognition ends.
- A later recognition of the same source reads the source again.
- The same read also gives the envelope.

### Measurements

FFmpeg 9.1 on macOS copied the audio stream with `-copyts`, `-c copy` and `-copyinkf`. ffprobe then compared each
decoded frame of the copy with the frame of the source: its time, its count of samples, its sample format, its
channels, its layout, and whether it has a position in the file.

1. A copy into the container of the source gave the same frames for the codecs in this table.

   | Source   | Container of the copy     | Codecs                                                      |
   | -------- | ------------------------- | ----------------------------------------------------------- |
   | MPEG-TS  | MPEG-TS                   | AAC (ADTS), MP2, MP3, AC-3, E-AC-3, DTS                     |
   | MP4, MOV | MOV, or MP4 for FLAC      | AAC, MP2, MP3, ALAC, FLAC, PCM                              |
   | Matroska | Matroska                  | AAC, MP2, MP3, AC-3, E-AC-3, DTS, ALAC, FLAC, Opus, Vorbis, PCM |
   | FLV      | FLV, from the tags (Rust) | AAC, also with a change of the configuration, and MP3       |

   The files included a late start of the audio, a start at 80,002.8 s, an edit list, gaps, a change of the format in
   MPEG-TS, a second audio stream, audio that ends inside a frame, and Matroska blocks with 8 frames each.
2. The copy read each source once. For 42 MB files with the same bit rates as above, FFmpeg read 90 % of the MP4 and
   100 % of the Matroska file. It read an MPEG-TS once, and 5 MB more, for a file of 43 MB and for one of 173 MB. The
   Rust reader of an FLV reads each byte once.
3. One packet of an MPEG-TS can hold many frames, and only the first one has a time of its own. FFmpeg calculates the
   others, and the check of the audio must know which ones (ADR 098). A normal copy gives each frame a time of its own.
   After a change from 48,000 Hz to 8,000 Hz, that copy gave 18 s of audio in place of 12 s. With
   `-fflags noparse+nofillin` and `-pes_payload_size 0`, FFmpeg copies whole packets, and the frames were the same.
   AAC in LATM and Opus gave errors with these options. FFmpeg then also reads 16 MB at the end of the file to find its
   length. `-skip_estimate_duration_from_pts 1` prevents that, and the copy has the same bytes.
4. In an MP4, the last frame of AC-3, E-AC-3, DTS and Opus had more samples in the copy, for example 1536 in place of
   1168. FFmpeg does not keep the length of the last packet.
5. The muxer of Matroska counts the times in milliseconds, and the one of MOV counts the times of audio in samples. A
   source with finer times had other times in the copy.
6. Another container gave other frames in some cases. Matroska lost the layout of PCM, and it gave a wrong result after
   a change of the format.
7. When the timestamps go back, as after a restart of a recorder, each muxer changed them. The error was 15 s in the
   test. FFmpeg writes a warning with the text "Non-monotonic DTS" or "Non-monotonous DTS" for each such packet.
   A packet with no time got a wrong time and no message. In the test with an MPEG-TS, that time was 0.15 s early. ALAC
   in Matroska blocks with 8 frames each and no default duration also has such packets. The bitstream filter `setts` in
   front of the copy can give them a time far in the past. FFmpeg then writes the warning. For the first packet it
   writes none, but the copy starts at that time.
8. A Matroska file that ends early gave the same frames. FFmpeg writes the error "File ended prematurely" for it.

## Decision

### The copy

The preparation of a recognition copies the audio stream of each video source into the work directory of the job, behind
the probe of the source. The copy holds the packets as they are. The check of the audio and the audio process then read
the copy. The work directory goes at the end of the job, as before (ADR 055), and the copy goes with it. An exit of the
application or a crash can leave the directory. Then the sweep of ADR 055 removes it after 24 hours.

| Source         | The copy                                                                               |
| -------------- | -------------------------------------------------------------------------------------- |
| FLV            | Rust reads the tags in order and writes each audio tag behind an FLV header            |
| MPEG-TS        | FFmpeg, into MPEG-TS, in whole packets                                                 |
| MP4, MOV       | FFmpeg, into MOV, or into MP4 for FLAC                                                 |
| Matroska, WebM | FFmpeg, into Matroska                                                                  |

- The copy of an FLV holds the bytes of each audio tag, and QuipClip does not look into them. So this copy has no list of
  codecs.
- The read of an FLV stops at the size of the revision, so a recording can grow meanwhile (ADR 058).
- The plan keeps the facts of the video from the source. The facts of the container and of the audio come from a probe
  of the copy. This probe accepts an FLV with no video, which an import refuses (ADR 109).
- The copy of an FLV has no index, so it opens with no head and no slice (ADR 046). QuipClip makes it only when no input
  of the job needs a seek. The one piece of a recognition is the whole video (ADR 091), so it normally needs none.
- The later steps also write files into the work directory. A file of 1 MiB keeps their space while the copy runs, so a
  copy that fills the disk does not fail them.
- The job of the recognition holds the process of the copy. So a cancel and the exit of the application kill it.
- On macOS, a kill of a script that starts the real FFmpeg ends only the script (ADR 093). So a kill of the copy also
  writes the key `q` to the stdin of the script. An FFmpeg that the script runs in the foreground reads it and stops by
  itself. In a test, that took 0.12 s.
- An export, a measurement of the loudness and the other jobs make no copy.

### The read without a copy

When QuipClip cannot make a copy that it trusts, the recognition reads the source two times, as before. It never fails
because of the copy.

QuipClip starts no copy in these cases:

- An audio source (ADR 109). Its file is all audio, and its envelope comes from its own job.
- A container that is not in the table of measurement 1. The same is true for a codec, but not in an FLV.
- An MP4 or a Matroska file with finer times than its copy can hold (measurement 5).
- An audio stream with no packets or with no known sample rate.
- An FLV with an input that needs a seek.

In these cases, a copy that started ends. The log gets the reason, and QuipClip deletes the partial copy at once:

- An audio track of an MP4 with more than one sample entry. An FFmpeg before 9.1 was not tested with it.
- FFmpeg fails, or it writes an error other than "File ended prematurely". A full disk is such a case.
- FFmpeg reports that the timestamps go back, or a packet has no time (measurement 7). QuipClip stops the copy at the
  first such packet. When the first packet of all has no time, the probe of the copy finds it. The copy of an FLV keeps
  its timestamps as they are, so it goes on.
- A tag of an FLV is damaged. FFmpeg can go on in another way than the reader of QuipClip.
- The copy gets larger than 2 GiB, or it reaches a time limit.
- The probe of the copy shows another codec, sample rate, count of channels, layout, count of streams or start.

A stop of the user during the copy ends the job as canceled.

### The time limit

The check of the audio has 30 s, and 1 s more for each 10 MB of the file (ADR 096). The copy has the same time, but the
time starts again each time the copy gets further. So a slow share normally does not end a copy that works. All long reads
of one preparation still share 12 hours for the time above the first 30 s of each read (ADR 096). A copy that used all of
that time ends, and the two reads follow. Both limits also count the time before FFmpeg starts. The limit of the
preparation (ADR 050) does not count the time of the copy.

### The progress

The message `preparing` gets the field `step`, with `readingAudio` for the copy and `checkingAudio` for the check. The
dialog, the status bar and the subtitle window show "Reading the audio" with a percent, and then "Checking the audio".
The check of a copy reads a local file, so it is short, and the page can skip it. The rules of ADR 097 for the first and
the next messages hold for both steps together.

The percent of an FLV comes from the bytes. The percent of another file comes from the time that FFmpeg reports, against
the length of the video. A file with no known length gives no percent.

### The envelope

When the job has a copy, it also makes the envelope of the audio from it, while the recognition runs. It writes the
envelope into the cache of ADR 056, under the key of the source: the revision, the audio stream, and the start and the
time base of the video. So a later Show Waveform finds the envelope and decodes no audio.

- The envelope needs little work. The decode of 10 minutes of audio took 0.27 s (ADR 056).
- It is a job of its own, and it does not take the slot of ADR 056. The user can show the envelope of another source at
  the same time.
- QuipClip does not make it when the cache has it already, or when the source has another size or modification time than
  at its import. An FLV that a recorder still writes is such a source. Its length bounds the envelope, and the job knows
  only the length of the file now. Show Waveform makes the envelope of such a file, as before.
- The cache takes it only when the job of ADR 056 would write it. For example, an envelope whose times are not certain
  stays out.
- A failure of the envelope does not change the recognition. A stop or a failure of the recognition ends the envelope.
  When the recognition finishes first, QuipClip waits at most 10 seconds for the envelope, and then stops it.
- The timeline does not show the envelope by itself. For a video, it is off by default, as the user decided in ADR 056.

## Consequences

- A recognition of a video on a share reads the file once, and the envelope needs no other read. In the table above, two
  reads of about 88 % to 103 % become one.
- The copy needs disk space for the time of the recognition: about 170 MB for 3 hours of AAC at 128 kbit/s.
- In the cases without a copy that FFmpeg finds late, such as an error near the end of the file, the source is read
  three times: once for the copy that failed, and two times as before.
- A copy cannot show that the source changed while QuipClip read it. The two reads of before could not do so either.

## Accepted limits

- A read error in the middle of a file ends the copy, and the two reads follow. They can meet the same error.
- Before the copy, QuipClip reads the first packet of the audio (ADR 014). When the audio starts late in the file, this
  reads the file up to that place, for at most 30 s.
- FFmpeg tells how far it came only with the audio that it writes. So on a share that is slower than 10 MB/s, a very long
  part with no audio can end the copy at the time limit. The two reads follow.
- On macOS, a shell script can start the real FFmpeg in the background with `&`. That FFmpeg gets no `q`, also when the
  script waits for it. It can read the source and write the copy up to their end after a copy that ends early. A cancel of
  each other job leaves such a process too (ADR 093).
- An exit during a recognition can leave the copy on the disk for up to 24 hours, and then up to the next start of
  QuipClip or the next job.
