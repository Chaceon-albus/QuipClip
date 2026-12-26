# 014. Cut segments with trim on raw source PTS, after a seeked input

- Status: Accepted
- Date: 2026-09-04
- Deciders: capric98
- Amended by: ADR 023, ADR 036, ADR 040, ADR 043, ADR 046, ADR 048, ADR 053, ADR 054, ADR 055,
  ADR 068, ADR 096, ADR 098, ADR 099, ADR 100, ADR 101, ADR 102

## Context

ADR 004 gives the semantic steps of the renderer. It deliberately does not select a `trim`
expression, and it does not select a position for the input `-ss`. It says that
implementation work must first define the timestamps that FFmpeg exposes after the selected
seek configuration.

This record supplies that definition, and it selects the command shape.

Two forces pull against each other. An export must cut at the exact frames that the user
selected. An export must also not decode four hours of a live stream to write five seconds
of output.

## Measurements

These measurements come from ffmpeg 9.0.1. They use six fixtures:

- A constant-frame-rate MP4. Its video starts at PTS 128000 (10.0 s, time base 1/12800).
  Its audio starts earlier.
- The same content as FLV, with time base 1/1000.
- The same content as MPEG-TS, with time base 1/90000.
- A variable-frame-rate MKV.
- An NTSC MP4, with time base 1/30000.
- A 10-minute FLV. It stands for a download from a content delivery network.

1. `-copyts` makes the filter graph observe the raw source PTS. Without `-copyts`, the
   first frame arrives as PTS 297. With `-copyts`, it arrives as PTS 128000. That is the
   value that ffprobe reports as `start_pts`.
2. The shift that occurs without `-copyts` is the container `start_time`, not the video
   stream `start_time`. The two values differed in every fixture. Each fixture had an audio
   stream that starts before the video stream, so the measurement does not establish whether
   any other condition also separates the two values. Treat any file as capable of a non-zero
   container start time.
3. The filter input link time base is equal to the video stream time base. The measured
   values were 1/12800, 1/15360, 1/1000, and 1/30000.
4. The audio filter input link time base is `1/sample_rate`. The measurement covers
   44100 Hz, 48000 Hz, and 32000 Hz.
5. `trim` is exactly half-open. FFmpeg documents `start_pts` as the first frame that it
   passes, and `end_pts` as the first frame that it drops.
6. `-accurate_seek` is enabled by default. FFmpeg added it in version 2.1. A run with
   `-noaccurate_seek` returned the key frame at PTS 140800. The default run returned the
   requested frame at PTS 148480.
7. The trailing `-ss 0` idiom has no effect. It is a workaround for versions before 2.1.
8. Input `-ss` is relative to the container `start_time`. It is not an absolute timestamp.
   A run with `-ss 11.6` on a file whose video starts at 10.0 s returned no frames.
9. Input seek alone is not frame-exact on MPEG-TS. A request for PTS 277200 returned
   PTS 313200. That is an error of ten frames. The seek landed only on key frames, and it
   landed after the target. Accurate seek can only discard the frames that it receives. It
   cannot recover the frames that the demuxer did not supply.
10. Input seek and `trim` together are exact on each container in the fixture list. This
    includes MPEG-TS. A seek that lands before the target lets `trim` cut correctly.
11. `trim` does not decode. It receives decoded frames and it drops some of them. The cost
    is in the decoding, and the seek controls the decoding. One cut took 5 s from the
    9-minute position of the 10-minute FLV. A full decode took 0.62 s. A seek took 0.09 s.
12. `out_time_us` is not correct when the command includes `-copyts`. One run reported 0
    at frame 979, and it reported 20.84 s at the end of a 60-second output. The `frame`
    field was correct.
13. `-filter_complex_script` does not exist in version 9.0.1. The replacement is
    `-/filter_complex`. FFmpeg added that syntax in version 7.1. No single spelling works on
    each version that a user can have.
    (Changed on 2026-10-28.) FFmpeg added `-/filter_complex` in version 7.0, not 7.1. Each build
    from 2.0 until its removal reads `-filter_complex_script`. So two spellings cover every
    supported build. ADR 055 uses the spelling that the installed `ffmpeg` reads.
14. Many inputs of one file do not cause a failure. Runs with 8, 32, and 64 segments gave
    exactly 200, 800, and 1600 frames. The largest run used 20 MB of memory.
15. Both graph shapes grow with the segment count, by roughly the same amount for each
    added segment. One input reaches further than one input for each segment, because it
    writes the source path once instead of once for each segment. That saving is outside the
    graph, in the argument list.
    The two graphs themselves changed places after measurement 17. The input rate pin adds
    one filter to every audio chain under one input for each segment. It adds exactly one
    filter in front of `asplit` under one input. One input therefore holds the larger graph
    for the first three segments. It holds the smaller graph from four segments upward,
    measured as 29804 bytes against 31266 bytes at the segment cap. No decision reads this number: the shape
    is chosen on the length of the whole command line, not on the size of the graph.
    (Changed on 2026-10-02.) After measurement 19 moved the pixel format out of the chains,
    the two graphs measure 28327 bytes against 29789 bytes at the segment cap. One input
    still holds the larger graph for the first three segments.
16. `setsar=1` changes the picture of a source that does not have square pixels. A 720x480
    source with a sample aspect ratio of 32:27 shows a display aspect ratio of 16:9. The
    filter `setsar=1` gives that source a display aspect ratio of 3:2, which is compressed
    horizontally. `setsar=sar` and no filter at all both keep 16:9.
17. An input seek changes the sample rate that the audio filter link reports. Without `-ss`,
    a 44100 Hz source presents its audio at 44100 Hz. With `-ss`, FFmpeg configures that
    input at the rate the graph negotiates for its output, which is 48000 Hz. The same
    `atrim=start_pts=441000` therefore reads as 10 seconds without the seek and as 9.1875
    seconds with it. The error grows with the position in the source, and it also shortens
    the segment. A 48000 Hz source shows nothing, because the two rates agree.
18. `-copyts` is global, not per input. One instance before the first input gives raw source
    PTS on every input. A command with two inputs and one `-copyts` reports PTS 128000 on
    both. The same command without it reports PTS 297.
19. (Added on 2026-10-02.) The position of the `format` filter in the graph text decides where
    FFmpeg converts a segment whose decoded pixel format differs from the others. FFmpeg
    merges the format lists of the links in the order of the filters in the graph text, and
    `concat` shares one format list across its video pads. FFmpeg does not document that order.
    - With one `format` behind `concat` and last in the text, the shared list took the format
      of the first segment. A segment of another format was converted to that format in front
      of `concat`, and the joined video was converted again behind it. The output changed. This
      happened only at the source resolution, with one input for each segment, and when the
      input of the first segment had no `-ss`.
    - With the same filter as the first chain of the text, `[vc]format=<pix>[v]`, each segment
      of another format is converted once, in front of `concat`.
    - With `format` at the end of each chain, as before, each segment is also converted once.

    The measurement used FFmpeg 9.0.2 and wrote video and audio framemd5 from the real input
    shape: one `-copyts`, the same seeks and both graph shapes, with and without `scale`. The
    fixtures were the six of this record, a 4:2:2 10-bit ProRes source, three stream copies
    that join a 4:2:2 part to a 4:2:0 part, a 10-bit part to an 8-bit part and an 8-bit part to
    a 10-bit part, and two generated inputs of different formats. In 68 runs, the graph with
    the format chain first matched the graph with `format` in each chain, for video and for
    audio. A later FFmpeg can change the order of the merge. This measurement must then be
    repeated. (Changed on 2026-12-23: each chain also has the format again, in front of `fps`, and
    `concat` is the second chain of the text. ADR 096 measurement 6 compares that graph.)

    A change of the pixel format inside one input is a different case. FFmpeg then rebuilds the
    graph and loses frames, in every position of `format`. This happens with one input on a
    joined source. The frame count check of ADR 016 then reports `frameCountMismatch`, so the
    export fails and no wrong cut is published.

20. (Added on 2026-10-02.) `asetpts=PTS-STARTPTS` moved the audio of a segment to its first
    sample, not to its In point. When the audio of the source starts after the In point, or has
    a gap there, the audio of the segment then played early by that gap, and `concat` padded
    silence at its end. FFmpeg 9.0.2 on macOS measured the offset of a tone burst against a
    white frame on the same frame. Sources were 30 fps with AAC at 44.1 kHz and 48 kHz, in MP4
    and MKV, normal, with audio 0.3 s late, with audio that ends 1 s early, and with a 0.5 s gap
    of packets, in both graph shapes and three output formats, in 480 runs:

    | Case | Before | After |
    | --- | --- | --- |
    | Audio 0.3 s late, a segment from 0 | −277 to −300 ms | 0.0 ms |
    | Audio late, a segment that starts inside the late part, not first | −43 to −67 ms | −0.1 to +0.2 ms |
    | A 0.5 s gap inside a segment | −500 ms after the gap | 0 to +0.9 ms |
    | 100 segments of the gap source | −310.6 ms | 0.0 ms |
    | Audio that ends early, and normal sources | 0 to −0.2 ms | 0 to −0.2 ms |

    Each audio chain now resets its timestamps to the In tick, `asetpts=PTS-<in>`, and fills a
    leading gap with silence, `aresample=<sourceRate>:first_pts=0`. On the six fixtures of this
    record, on stereo and 5.1 sources, and at 100 segments, the samples that leave the graph are
    identical to before, and the video frames too. On MPEG-TS, four runs differ only in the
    audio timestamps, by one tick, because they are now contiguous. Two other forms failed: one
    fill behind `concat` left late starts under 0.1 s unfilled in a later segment, and one fill
    on the input link changed the cut on MPEG-TS by 2 samples.

21. (Added on 2026-10-02.) A late first audio sample costs memory in three ways. FFmpeg 9.0.2
    on macOS exported MP4 sources with 30 fps H.264 and AAC audio that starts 60 s or 120 s after
    the video. The figures are the peak resident memory, in MiB:

    - The fill of measurement 20 holds all of its silence in memory before it writes any of it.
      An audio-only export of the chain took 28 MiB with no gap. With a gap of 60 s it took
      95 MiB on 48000 Hz stereo, 215 MiB on 48000 Hz 5.1, and 532 MiB on 96000 Hz 7.1. A gap of
      120 s on 48000 Hz 5.1 took 407 MiB. AAC decodes to 32-bit samples. A 16-bit source took
      about half.
    - `concat` also holds its padding in memory. It pads a segment whose audio ends early only
      when another segment follows it. A last or only segment that lies wholly before the first
      sample gets no audio at all. When it is the only segment, an export with video fails in
      FFmpeg. With the audio
      from a second input that gives only the audio (see the last item), a segment of 58.9 s
      that ends before the first sample, followed by a segment that reaches it, took 176 MiB on
      48000 Hz 5.1. A segment of 118.9 s took 277 MiB. The fills of segments that overlap add
      up, because each chain builds its fill before `concat` reads it.
    - The largest cost comes before the filters. FFmpeg configures the filter graph only when
      each input link of the graph has a first frame. Until the first audio frame arrives, it
      keeps each decoded video frame of the input in memory. A segment from 0 with audio 60 s
      late took 924 MiB at 640x360 and 2.6 GiB at 1280x720, against 66 MiB with no gap. The
      chain from before measurement 20 took 742 MiB at 640x360, so this cost is older than the
      fill. A segment that ends before the first sample has the same cost: [0, 10) and
      [62, 65) together took 787 MiB at 640x360, and the padded project of the item above took
      869 MiB with one input for each segment. A second input that gives only the audio of the
      source removes this cost. Then the segment from 0 took 255 MiB at 640x360 with 5.1 audio,
      and 226 MiB at 1280x720 with stereo audio. The rest was the fill.

22. (Added on 2026-10-02.) A second input of the source with the same seek, from which the graph
    reads only the audio, gives the same output as the input of the segment. FFmpeg 9.0.2 on
    macOS compared the framemd5 of every video and audio frame that leaves the graph, with the
    audio from the input of each segment and with the audio from second inputs. The sources had
    audio 3 s late in MP4, MKV and MPEG-TS, audio 12 s late in MP4 and MKV, and audio that ends
    at 20 s of 40 s in MP4 and MKV. Six plans included a segment from 0, a segment that ends
    before the first sample, three segments out of source order, an In point after the first
    sample, a segment after the last sample, and a segment that ends after the last sample with
    another segment behind it. All 72 runs with second inputs, in both shapes, were identical.
    In 36 more runs, on sources whose audio starts at most 0.3 s late and on the plans that the
    rule of the decision leaves alone, the command did not change.

    The second input decodes no video, because no filter reads its video stream. With libx264,
    the peak memory fell as follows, in new runs, and the time of the export did not change:

    | Case | One input | Second input |
    | --- | --- | --- |
    | Audio 60 s late, segment from 0, 640x360, 5.1 | 925 MiB | 256 MiB |
    | The same at 1280x720, stereo | 2675 MiB | 229 MiB |
    | Three segments, one input for each | 1121 MiB | 134 MiB |
    | Three segments, one input | 790 MiB | 177 MiB |
    | Keyframes 10 s apart, audio 25 s late, seek at 28 s | 332 MiB | 158 MiB |
    | Audio ends at 20 s, a segment at 60 s, one input for each | 2870 MiB | 186 MiB |
    | Audio ends at 20 s, [17, 22) then [23, 83), one input | 1609 MiB | 170 MiB |

    In the keyframe case the seek lies after the first audio sample, but FFmpeg reads from the
    keyframe at 20 s, before it. In the last case the audio of [17, 22) ends only at the end of
    the file, and `concat` holds the video that `split` gives [23, 83) until then. With one input
    for each segment, the same plan took 186 MiB without the second input. A source with no
    late audio used the same memory as before. Two hundred inputs, the most that the first shape
    can open, ran with about 50 of the 256 file descriptors of a macOS application to spare.

    The default analysis of ffprobe reads about 5 s of a file. In MKV and MPEG-TS sources
    whose audio starts later than that, it reports the start of the audio stream as 0 or as the
    start of the container. In one MPEG-TS source with audio 12 s late, it reported no sample
    rate either. An MP4 file has an index, so its probe reported each start correctly.

23. (Added on 2026-10-02.) When a segment lies wholly before the first audio sample, or wholly
    after the last one, `atrim` passes no sample. The chain of that segment then gives no audio.
    The fill of measurement 20 writes silence only in front of a sample. FFmpeg 9.0.2 on macOS ran the
    graph of this record on 40 s sources of 30 fps H.264 with AAC. The audio started 3 s or 30 s
    late, ended at 20 s, or had no packets for 0.5 s, in MP4, MKV and MPEG-TS. The plans held
    such a segment alone, behind a covered segment, and in front of one. Other plans held a
    segment that the audio ends inside, and three segments of each kind. The runs used the three
    shapes, the source rate and 48000 Hz, with video and without video. Each run compared the
    audio samples and the video frames that leave the graph: 444 comparisons.

    - Without a change, a lone segment outside the audio failed in 17 runs with "Could not open
      encoder before EOF". In 55 runs FFmpeg exited 0, and the graph gave no audio. An MP4
      export of such a segment then held no audio track. The frame count check passes that file.
      When the last segment was outside the audio, the audio track ended with the segment before
      it.
    - `apad=whole_len=<out - in>` behind the fill adds silence to the audio of the chain. The
      result has the length of the segment, in samples of the source rate. With it, every run
      exited 0, and every chain held the planned number of samples. The silence lay where the
      audio does not reach, within the 0.024 s of the AAC priming. The video frames did not
      change. Where the audio covered a part of the segment, the old samples were the start of
      the new samples. When the output changed 44100 Hz to 48000 Hz, the last 17 samples in front
      of the silence changed. There the resampler reads silence and not the end of the stream.
    - `apad` gives its silence no timestamp when it receives no frame. `concat` converts that
      missing value as a number, so these frames left `concat` at about −9.2 × 10^18. FFmpeg
      9.0.2 replaced the timestamps before the encoder, but FFmpeg does not document that
      behaviour. `asetpts=N` behind `apad` sets the timestamp of each frame to the number of
      samples in front of it. The timestamps that leave `concat` are then contiguous.
    - On sources whose audio covers every segment, `apad` and `asetpts=N` in every chain did not
      change the output. The framemd5 of the video and audio frames that leave the graph was
      identical in 441 runs. The runs used MP4, MKV, MPEG-TS and MOV, 32000 Hz to 48000 Hz, and
      mono, stereo and 5.1 audio. They used 1, 3 and 100 segments, all shapes, and three output
      formats. FFmpeg put its resampler behind `asetpts`, so `apad` counts samples at the source
      rate. The fill leaves a gap of 0.1 s or less inside a segment unfilled. In the last segment,
      `apad` now adds that time as silence at the end, as `concat` already did for every other
      segment. A gap of 0.064 s in an MKV gave 3064 samples of silence at the end, at 48000 Hz.
    - `apad` writes its silence one frame at a time. A last segment of 575 s after the end of
      48000 Hz 5.1 audio took 42 MiB, against 45 MiB for a source whose audio covers it. The
      padding of `concat` stays in memory. The same segment with another segment behind it took
      900 MiB, and a segment of 120 s took 226 MiB. With `apad` in every chain, the case of 575 s
      took 50 MiB.
    - An export without video, with `apad` in every chain, wrote each segment at its full
      length. There were 592 runs into `aac` in `.m4a`, and into `aac`, `libopus` and `flac` in
      `.mka`. The duration of each file minus the planned duration was −0.0007 s to +0.0233 s.

24. (Added on 2026-10-02.) The first packet of the audio stream gives the start that the probe of
    measurement 22 misses. FFmpeg and FFprobe 9.0.2 on macOS read sources of 120 s at 1280x720
    and 30 fps, H.264 at 20 Mb/s with AAC at 48 kHz stereo. The audio started at 0 s, 12 s and
    60 s, in MP4, MKV and MPEG-TS. One more MKV source of 630 s had its audio at 600 s. After the
    usual analysis of FFprobe, this command reads packets until it has one packet of the selected
    stream. It decodes none of those packets:

    ```
    ffprobe -v error -select_streams <audioStreamIndex> -show_entries packet=pts:stream=time_base \
      -read_intervals %+#1 -of json -i <source>
    ```

    | Source | Probe: start, length | First packet | Full analysis: start |
    | --- | --- | --- | --- |
    | MKV, audio at 0 s | 0, 120.021 s | −0.021 s | 0 |
    | MKV, audio at 60 s | 0, 120.010 s | 59.979 s | 60.000 s |
    | MPEG-TS, audio at 0 s | 1.400 s, 120.000 s | 1.400 s | 1.400 s |
    | MPEG-TS, audio at 60 s | 1.400 s, 120.000 s | 61.379 s | 61.379 s |
    | MP4, audio at 60 s | 59.979 s, 60.011 s | 59.979 s | 59.979 s |

    The full analysis is `-analyzeduration 200M -probesize 2G`. The sources with audio at 12 s
    gave the same pattern. When the probe reads no packet of a stream, FFmpeg gives that stream
    the start and the duration of the container. In the MKV source with audio at 60 s,
    `duration_ts` was therefore 120.010 s, which is the duration of the container. The `DURATION`
    tag held the end of the track. If that `duration_ts` stays a length after the start moves, the
    audio ends at 180 s in a file of 120 s. In the MPEG-TS sources with late audio, the probe also
    reported a sample rate of 0. The packet does not give the rate.

    The full analysis skips the priming of the encoder. In MKV, the first packet of AAC therefore
    comes 21 ms before the start that the full analysis reports. In each source that the probe read
    correctly, the first packet came at the reported start or before it.

    The table gives the time of each command. Each value is the median of 15 runs with the file in
    the page cache.

    | Source | Probe | First packet |
    | --- | --- | --- |
    | MP4, audio at 0 s | 48 ms | 53 ms |
    | MKV, audio at 0 s | 54 ms | 53 ms |
    | MPEG-TS, audio at 0 s | 61 ms | 60 ms |
    | MKV, audio at 60 s | 54 ms | 62 ms |
    | MPEG-TS, audio at 60 s | 61 ms | 74 ms |
    | MKV, audio at 600 s, 1.4 GB | 98 ms | 198 ms |

    Most of that time is the analysis that FFprobe does before it reads a packet, as in the probe.
    The full analysis also found the start. But it decodes, and it took 912 ms on the MPEG-TS
    source with audio at 60 s.

    The export of [0, 65 s) of the MKV source with audio at 60 s then used the start from the first
    packet. It took its audio from a second input. With libx264, the peak memory fell from 2042 MiB
    to 443 MiB, and the framemd5 of the video and the audio did not change. Without the first
    packet, an audio-only export of [0, 30 s) of the same source expected 30 s of audio. FFmpeg
    exited 0 with a file that had no audio stream. With the first packet, the plan refused that
    export with `sourceHasNoAudio`. This case came before the pad of measurement 23, and nobody ran
    it again after that change. From measurement 23, that export now writes 30 s of silence, and
    the plan expects 30 s and does not refuse it.

25. (Added on 2026-10-02.) The position of the first audio packet gives the sample rate that the
    probe misses. FFmpeg and FFprobe 9.0.2 on macOS read MPEG-TS sources of 120 s at 1280x720 and
    30 fps, H.264 at 20 Mb/s, with 48 kHz stereo audio that starts 12 s or 60 s late. The audio
    was AAC, MP2 or AC-3. One more source of 630 s had AAC at 600 s. One source was M2TS, with
    packets of 192 bytes and AAC at 60 s. One source was MPEG-PS, with MPEG-2 video and MP2 at
    60 s. For each of these sources, the probe reported a sample rate of 0. For MP2 in MPEG-TS, it
    also reported the codec as `mp3`. In the MPEG-PS source, the probe also reported the start of
    the container, 0.533 s, as the start of the audio, and the first packet came at 60.523 s.

    The command of measurement 24 also reads `pos` and the stream `id`. This command then starts
    its analysis at that byte, and it selects the stream by its id:

    ```
    ffprobe -v error -skip_initial_bytes <pos> -select_streams i:<id> \
      -show_entries stream=id,sample_rate -of json -i <source>
    ```

    It reported 48000 for each source, the same rate as an analysis of 200M. After the skip, the
    demuxer can give the streams other indices, so the id selects the stream. In MPEG-TS the id is
    the PID, and in MPEG-PS it is the stream id. A Matroska stream has no id, but its header holds
    the rate. The H.264 decoder writes errors to stderr after the skip, because the read starts
    between two keyframes. The rate does not change because of them.

    The time of each command, as the median of 9 runs with the file in the page cache:

    | Source | Probe | First packet | Rate from `pos` | Analysis to the first packet |
    | --- | --- | --- | --- | --- |
    | MPEG-TS, AAC at 12 s | 64 ms | 67 ms | 62 ms | 95 ms |
    | MPEG-TS, AAC at 60 s | 62 ms | 76 ms | 62 ms | 234 ms |
    | MPEG-TS, MP2 at 60 s | 62 ms | 76 ms | 62 ms | 237 ms |
    | MPEG-TS, AC-3 at 60 s | 63 ms | 77 ms | 63 ms | 242 ms |
    | M2TS, AAC at 60 s | 65 ms | 86 ms | 72 ms | 270 ms |
    | MPEG-TS, AAC at 600 s, 1.5 GB | 69 ms | 227 ms | 64 ms | 1877 ms |

    The last column is a probe with `-analyzeduration` set to the time of the first packet plus
    1 s. Its time grows with the gap. The read from `pos` takes the same time at any gap.

    With that rate, each of these sources exported with video and audio through a second input,
    and FFmpeg exited 0. The first sound of each output came where it comes when FFmpeg decodes the
    source alone. For AAC at 60 s in MPEG-TS, that is 59.987 s after the start of the video, and
    11.987 s for AAC at 12 s. A segment that starts 30 s before the audio at 600 s had its first
    sound at 29.987 s. MP2 and AC-3 gave 59.999 s. MPEG-TS has no field for the priming of the AAC
    encoder, so its sound starts 13 ms earlier than in the MKV source. An audio-only export of 80 s
    from the start of the video wrote 80.000 s against an expected 80.000 s. Before this change,
    the plan refused each of these exports with `sourceAudioRateUnknown`.

26. (Added on 2026-10-02.) An audio stream can hold no packets. FFmpeg 9.0.2 on macOS made such
    sources from 30 fps H.264 sources with AAC. A stream copy dropped every audio packet. The
    `matroska` muxer kept the empty track, and the `mp4` muxer dropped it. For an MKV source of
    120 s, the probe reported the start of the container, 0 s, as the start of the track. It
    reported a `duration_ts` of 120 s. The `DURATION` tag of the track was `00:00:00.000000000`. In
    MPEG-TS, the probe reported a sample rate of 0, as in measurement 25.

    The read of the first packet of measurement 24 exited 0, listed the stream and no packet, and
    wrote nothing to stderr. It took 0.05 s for a file of 30 MB and 0.09 s for a file of 600 MB,
    with the files in the page cache. The same answer can come from a stream that holds audio.
    FFprobe ends its read at a read error in the same way as at the end of the file, and it exits
    0 in both cases. An MKV source with audio from 60 s, truncated to 3 MB, gave exit 0 and no
    packet. It wrote `File ended prematurely` to stderr. Its `DURATION` tag still held the end of
    the track, `00:02:00.021000000`, because the muxer of FFmpeg writes the tags near the start of
    the file. An index that names no stream gave exit 0, no packet, an empty list of streams, and
    no stderr. The `nb_frames` of the audio track of an MP4 source counted its packets, 5626.

    The plan read the empty track as audio that covers the whole file. The graph waited for the
    first audio frame, which did not come before the end of the file. FFmpeg kept the decoded video
    until then. This chain generates the silence of the segment and reads no input:

    ```
    anullsrc=r=<sourceRate>:cl=<layout>,atrim=end_sample=<out - in>,
         aformat=f=fltp:r=<outputRate>[:cl=<layout>][a<i>]
    ```

    The table gives the peak memory of an MP4 export with libx264 and AAC, in MiB:

    | Source and segments | Read the track | Generate silence |
    | --- | --- | --- |
    | 640x360, stereo, [0, 5), one input for each segment | 1416 | 65 |
    | 640x360, stereo, [0, 5) then [60, 70), one input for each segment | 2169 | 75 |
    | The same, one input | 1418 | 65 |
    | 640x360, 5.1, the source rate and layout, [0, 5) | 1416 | 64 |
    | 1280x720, 600 s, [0, 5) then [590, 600), one input for each segment | not run | 189 |

    In each pair, the decoded video and the decoded audio of the two outputs were identical by MD5.
    The two shapes also gave identical outputs. Each audio track had the planned length and the
    rate and the layout of the preset, and its maximum volume was −91 dB. The measurement did not
    run the case at 1280x720 with the old chain, because that chain keeps the decoded video of the
    whole file.

    A preset of 24 fps on the 30 fps source, with [0, 1.1) then [60, 61.3), gave identical video.
    The audio of the old chain lasted 2.383 s, because `concat` padded the first segment to the
    length of its video, 26 frames. The new chain gave 2.400 s, the sum of the two segments. A
    source with audio gave 2.400 s too.

27. (Added on 2026-10-03. ADR 096 removed the prefix on 2026-12-23.) A silence prefix streams the
    silence in front of a late audio start.
    The fill of measurement 20 writes all of its silence at once and holds it in memory. The
    prefix generates the silence of a segment with `anullsrc`, one frame at a time, and joins it in
    front of the audio of the stream with a `concat` of its own:

    ```
    anullsrc=r=<sourceRate>:cl=mono,aresample,atrim=end_sample=<prefix>[q<i>];
    <cut of measurement 20>,asetpts=PTS-<in + prefix>[r<i>];
    [q<i>][r<i>]concat=n=2:v=0:a=1,asettb=1/<sourceRate>,aresample=<sourceRate>:first_pts=0,
         <end>,<aformat>[a<i>]
    ```

    The prefix ends 0.25 s before the first audio packet. The fill behind the `concat` writes the
    rest of the silence from the timestamp of the first decoded sample. The silence is mono, and a
    bare `aresample` converts it to the layout and the sample format that `concat` negotiates with
    the audio of the stream. So the prefix needs no layout name, and the audio of the stream is not
    converted for it.

    Two details of the form are necessary:

    - `concat` writes its timestamps in microseconds, and the fill reads a timestamp as samples by
      truncation. Without `asettb`, 9 of 21 In points on a 44.1 kHz source and 4 of 12 on an MPEG-TS
      source put the audio one sample early. `asettb=1/<sourceRate>` rounds the timestamps back to
      whole samples.
    - The fill must stay behind the `concat`. In front of it, on the audio of the stream, the fill
      can convert as freely as the prefix. Then, for a chain that keeps the layout of the source,
      `concat` took the mono layout of the prefix, and the samples changed.

    FFmpeg 9.0.2 on macOS compared the PCM that leaves the graph, with the fill alone and with the
    prefix. The samples were identical by MD5 in each of these cases:

    - 44.1 kHz stereo, In at 0.001, 0.002, 0.007, 4.747, 6.168, 10.001, 23.965, 33.255 and
      53.823 s, written as 48 kHz stereo
    - 44.1 kHz stereo written as 44.1 kHz mono, and in the one-input shape
    - MPEG-TS at 48 kHz, In at 126001, 1260000, 3229408 and 4000017 ticks of 1/90000
    - 48 kHz stereo, written as 48 kHz stereo
    - 6-channel PCM in MKV without a layout name, at its own layout
    - 5.1 AAC with 600 s in front of the first packet, at its own layout

    With the fill alone, the peak memory was 26 MiB to 1556 MiB. With the prefix, it was 26 MiB to
    29 MiB. The real commands of the renderer gave output identical to the commit before, on the 15
    sources of ADR 043. On a 44.1 kHz source with two prefixes and In points that are not whole
    milliseconds, the audio process gave PCM identical to the same command without the prefixes. A
    source of 630 s with 5.1 audio from 600 s, which the plan refused before, exported with a peak of
    30 MiB in the audio process and 50 MiB in the encoder. Its sound started at 599.994 s, after
    exact silence.

    The fill writes silence only for a gap of more than 0.1 s. When the start that the plan reads
    lay 0.2 s or 0.24 s after the true first sample, the gap behind the prefix was under 0.1 s, and
    the audio of the segment moved. The start that the plan reads is the first packet, or the start
    that the probe reports, and the first decoded sample lies at it or after it, by the priming of
    the encoder.

    `aresample` cannot convert mono to an ambisonic layout or to `binaural`. FFmpeg stops with
    "Output channel layout 'ambisonic 1' is not supported". A second review compared 248 more
    cases, from 8000 Hz to 192000 Hz, with negative In ticks and 200 random ones, and found the
    samples identical. It found layouts of a custom order and layouts without a name identical too.

    A prefix costs about 121 bytes of the command line. At the segment cap, on the longest Windows
    path, with every setting at its widest and 16 prefixes of twelve digits, the audio process of
    ADR 043 needs 31413 of the 31743 bytes that Windows allows.

28. (Added on 2026-10-03.) The fill holds the silence of a gap inside the audio stream in memory.
    A read of the decoded frames finds the gap before the plan. The fill of measurement 20 makes
    silence for each gap of more than 0.1 s, which is the default `min_hard_comp` of `aresample`.
    The prefix of measurement 27 streams only the silence in front of the first sample. FFmpeg
    9.0.2 on macOS cut AAC sources, 48000 Hz stereo, with gaps in the audio. The audio process of
    ADR 043 took this peak memory for one segment:

    | The gaps in the segment                                  | Peak    |
    | -------------------------------------------------------- | ------- |
    | None: the segment ends in a gap                          | 27 MiB  |
    | 306 gaps of 0.25 s in one hour, 76.5 s in total          | 27 MiB  |
    | 703 gaps of 0.36 s, one frame of audio between, 253 s    | 27 MiB  |
    | One gap of 40 s                                          | 56 MiB  |
    | Two gaps of 40 s, 10 s of audio between                  | 56 MiB  |
    | Two gaps of 40 s, 43 ms of audio between                 | 56 MiB  |
    | 50 s or 70 s in front of the first frame                 | 89 MiB  |
    | One gap of 80 s                                          | 88 MiB  |
    | One gap of 90 s                                          | 152 MiB |

    The peak follows the longest gap, not the sum of the gaps, and it grows in steps. `ashowinfo`
    behind the fill shows the cause. When the frame behind a gap arrives, the fill makes the silence
    of the whole gap and keeps it in memory. It passes the silence on in frames of 4096 samples, one
    frame each time the next filter asks. It reads no further frame until it has passed on all of
    the silence. So a chain holds the silence of one gap at a time. A second review measured a late
    start of 40 s with a gap of 40 s in one chain: it took the memory of one of them.

    The probe reports only where the stream starts. A read of the packets does not find every gap
    either. An MP4 or MOV file stores a gap as the length of the packet in front of it, here
    4321288 samples. The decoder gives that packet 1024 samples. So the export decodes the audio
    frames inside its segments before the plan, and reads their times and sample counts:

    ```
    ffprobe -v error -select_streams <index> -show_entries frame=pts_time,nb_samples
            -read_intervals <in>%<out>,... -of csv=p=0 -i <source>
    ```

    ffprobe decodes only the selected stream. A frame lasts its samples at the sample rate of the
    stream. In an MPEG-TS source whose analysis missed the audio, only the first frame of each PES
    packet has a time. A frame without a time follows the frame in front of it, as FFmpeg times
    it. An AC-3 frame carries side data, and ffprobe writes an empty field for it behind the two
    values.

    The read found the gap of a source with audio from 0 s to 10.005 s and from 100.011 s in each
    container:

    - Matroska: 10.0053 s to 100.011 s
    - MP4 and MOV: 10.0055 s to 100.011 s
    - MPEG-TS: 11.4265 s to 101.432 s, after the offset of 1.4 s that the muxer adds

    It found no gap of more than 0.1 s in 12 other sources, or in short samples of AC-3, E-AC-3,
    Opus, MP3, PCM, FLAC and ALAC audio. The read took 0.06 s to 0.18 s for each source, 1.6 s for
    one hour of stereo AAC, and 0.6 s for 10 minutes of 5.1 AAC. Its answer is about 3 MB for each
    hour of audio.

    With the bound, the plan refused the segment from 5 s to 105 s of that source. It refused it in
    Matroska, MP4, MOV and MPEG-TS, and in an export of the audio only. It accepted each case of the
    table whose longest gap is 60 s or less, and refused the others. The plan accepted the 15
    sources of ADR 043 and the 4 cases of measurement 27. The output of the 15 sources was
    identical to the output of the commit before.

## Decision

(Changed on 2026-10-28.) ADR 053 extends this record to pieces of several sources. In the
input-per-segment shape, each piece is one chain and one input. The limit of 100 segments counts
pieces. The preset value `source` for the frame rate means the highest rate among the sources.
The fit step of ADR 053 replaces `scale=<w>:<h>,setsar=1`, and it comes before `fps`. The
single-input shape opens one input for each source. The command-line budget must be measured
again (ADR 053).

(Changed on 2026-10-28.) The budget was measured again for several sources, against the Windows
limit of 31,743 bytes, with the widest settings and paths of 259 characters. The fit step adds
about 73 bytes to each chain. In the single-input shape, each source adds about 300 bytes for its
input, which is about the length of one chain. Each piece of an FLV source adds about 60 bytes for
its slice. One source with 100 pieces no longer fits: its encoder needs 31,882 bytes.

The limit now depends on the number of sources. An export of S sources joins at most 92 − S
pieces (`EXPORT_PIECE_BUDGET` and `max_export_pieces`). One source can have 91 pieces, two sources
90, and so on. Each source has at least one piece, so an export can have at most 46 sources. A
segment that crosses a junction counts one piece for each of its clips.

A test builds many plans for each source count S from 1 to 46, at 92 − S pieces. It checks that
every command fits in the shape that production chooses. The plans are these:

- The sources share the pieces in turn.
- With two sources or more, the first source has 1 to 93 − 2S pieces. The other sources have one
  piece each, or they share the rest of the 92 − S pieces.
- Each plan comes with and without an FLV input on the first source.
- Each plan comes with every piece reading an audio stream, and with no piece reading one. In the
  second case, the export is one process, and each chain generates its silence in the layout
  `7.1(wide-side)`. The second source has the layout `5.1.2(back)`.
- Each plan comes with video and without video.

When one input for each piece does not fit, production takes the single-input shape. So the margin
of the limit is the shorter of the two shapes in the worst plan:

| Command | Worst plan | Bytes |
| --- | --- | --- |
| Encoder | 1 source, 91 pieces, FLV input, silence | 31,618 |
| Audio process (ADR 043) | 44 sources, 48 pieces in turn, FLV input | 30,491 |

The encoder has 125 bytes to spare. Plans without video are shorter. The command that production
chooses can be longer than these values, because production keeps one input for each piece while
that shape fits. The longest such encoder needs 31,741 bytes: an export without video of 36
sources whose FLV source has 6 of 56 pieces. The longest such audio process needs 31,736 bytes: 32
sources whose FLV source has 17 of 48 pieces. Both fit. (Changed on 2026-10-28: the gain of ADR
054 adds 23 bytes to the audio process and to an export without video, and nothing to a plan of
silence. Before it, the audio process needed 30,468 bytes, and the longest commands that
production chose were 31,736 and 31,733 bytes.)

For 1 to 10 sources, the largest count that fits is exactly 92 − S. From 11 sources on, one to
three more pieces fit, so the rule refuses a few exports that would fit. The rule is simple, and
the user can predict it. That is worth the few pieces.

A second test checks that one source with 92 pieces gives a plan that fits no shape. With silence,
its encoder needs 31,880 bytes, and 31,938 bytes with an FLV input. So the limit cannot go up
without a new measurement. A change that makes the command longer fails the first test, and then
the budget must go down. `choose_shape` never gets a plan that no shape fits.

(Changed on 2026-10-28.) ADR 055 ends the rule 92 − S. The graph is in a file, so only the
fixed arguments and the inputs use the budget. An export joins at most 256 pieces and at most
`MAX_EXPORT_INPUTS` (85) sources. A dated note of ADR 055 gives the measurement. (Changed on
2026-12-23: the limit is 83, ADR 098.)

### The boundary mechanism

The renderer cuts with `trim` and `atrim`. It gives the boundaries as integer ticks in
`start_pts` and `end_pts`.

The video boundaries are the stored source PTS values, without conversion. Measurements 1
and 3 make this correct. The audio boundaries are
`round(pts * videoTimeBase * sampleRate)`, computed as an exact rational value.

The renderer must not use the `start` and `end` options of `trim`. FFmpeg parses those
options into microseconds, and that truncation loses the precision that ADR 002 protects.

The audio chain applies `aformat` with the source sample rate before `atrim`. Measurement
17 gives the reason. An input seek makes FFmpeg present that input at the output rate. The
boundary ticks count the source rate. The cut therefore lands early, and the segment loses
length. The video frame count stays correct, so the frame comparison cannot report
this. Pinning the input link to the source rate restores the boundary.

(Changed on 2026-10-28.) ADR 053 replaces the rule of this paragraph with its fit step, which
keeps the display aspect ratio and pads with black.

The chain applies `scale` and `setsar=1` together, and only when the preset gives an
explicit resolution. A chain that keeps the source resolution applies neither filter.
Measurement 16 gives the reason. `setsar=1` on its own compresses a source that does not
have square pixels. The preview shows that source correctly. The export would therefore not
match what the user marked. Version 1 exports one source, so every chain already reports
the same sample aspect ratio, and `concat` has nothing to make equal.

The renderer must set `-copyts` once, before the first input. Measurement 18 shows the
option is global. One instance covers every input, and a second instance changes nothing
except the length of the command line, which measurement 15 counts.

### The seek

The renderer seeks each input to
`inPts * videoTimeBase - formatStartTime - SEEK_MARGIN_SECONDS`, and it clamps that value
at zero. It omits `-ss` when the result is zero.

`SEEK_MARGIN_SECONDS` is 5. The margin must be larger than one group of pictures, because
measurement 9 shows that a seek can land after the target.

The renderer must not emit a trailing `-ss 0`.

`formatStartTime` is necessary because of measurement 8. `probe.rs` must report it.

(Changed on 2026-10-17.) An FLV input does not use `-ss` (ADR 046). FFmpeg cannot seek in an
FLV without a keyframe index, so `-ss` reads the file from its start. The input opens
`concat:<head.flv>|subfile,,start,<X>,end,<size>,,:<path>`, where `X` is the byte offset of the
keyframe at or before In − `SEEK_MARGIN_SECONDS`. `-copyts` and the trim on raw PTS do not
change. ADR 046 lists the cases where an FLV input keeps `-ss`. The preview uses the same
`SEEK_MARGIN_SECONDS` as its first margin for the windows of MPEG-TS and MKV. FFmpeg runs in the
directory of `head.flv`, and the command names it by its file name. An FLV input is still longer
than a seeked input, so fewer segments keep one input each before the renderer opens one input.
ADR 046 gives the counts. The single input fits at the cap of 100 segments.

(Changed on 2026-12-25.) When the pictures of a source change their size, each of its inputs in the
encoder gets the option `-reinit_filter:<videoStreamIndex> 0` (ADR 101). FFmpeg then keeps the graph.

### The command

One process writes one output. The renderer opens one input for each segment.

(Changed on 2026-10-02.) The command below is the export of the video and the audio. ADR 036
gives the shapes of a video-only and of an audio-only export, the muxer of an audio-only export,
and the check of its output.

```
ffmpeg -nostdin -hide_banner -loglevel error -progress pipe:1 -nostats -y \
  -copyts \
  -ss <seek> -i <source>             (once for each segment) \
  -filter_complex "<graph>" \
  -map "[v]" -map "[a]" \
  -c:v <encoder> <quality> -c:a <encoder> [-movflags +faststart] \
  -f <mp4|mov|matroska> <temporary file in the destination directory>
```

Each segment has this chain:

```
[<i>:<videoStreamIndex>]trim=start_pts=<in>:end_pts=<out>,setpts=PTS-STARTPTS,
     fps=<rate>[,scale=<w>:<h>,setsar=1],format=yuv420p[v<i>];
[<i>:<audioStreamIndex>]aformat=sample_rates=<sourceRate>,
     atrim=start_pts=<in>:end_pts=<out>,asetpts=PTS-STARTPTS,
     aformat=sample_fmts=fltp:sample_rates=48000:channel_layouts=stereo[a<i>];
```

(Changed on 2026-12-24.) The video chain also starts at the In point, and it ends at the planned number of
frames. ADR 100 gives the chain. The chain above could give a segment more frames than the plan.

(Changed on 2026-10-02.) The audio chain starts at the In point (measurement 20):

```
[<i>:<audioStreamIndex>]aformat=r=<sourceRate>,
     atrim=start_pts=<in>:end_pts=<out>,asetpts=PTS-<in>,
     aresample=<sourceRate>:first_pts=0,aformat=f=fltp:r=<outputRate>[:cl=<layout>][a<i>];
```

`<in>` is the In point in ticks of the source sample rate, and a negative tick renders as
`PTS+<magnitude>`. `first_pts` makes swresample pad the time from the In point to the first
sample with silence, when that time is more than 1 ms, and fill a gap of more than 0.1 s inside
the segment. The fill names the source rate, so the conversion to the output rate stays in the
final `aformat`. The short option names `r`, `f` and `cl` need FFmpeg 4.3 or later, and keep the
command line within the budget. The widest plan now measures 31509 bytes at the cap, which leaves
234 bytes of the Windows budget free.

(Changed on 2026-10-02.) An audio chain that `concat` does not pad ends at the length of its
segment (measurement 23):

```
[<i>:<audioStreamIndex>]aformat=r=<sourceRate>,
     atrim=start_pts=<in>:end_pts=<out>,asetpts=PTS-<in>,
     aresample=<sourceRate>:first_pts=0,apad=whole_len=<out - in>,asetpts=N,
     aformat=f=fltp:r=<outputRate>[:cl=<layout>][a<i>];
```

`concat` pads the audio of a segment to its video when another segment follows it. So an export
with video adds `apad` and `asetpts=N` to the last audio chain only. An export without video
adds them to every audio chain. `<out - in>` is the length of the segment in ticks of the source
sample rate. A chain whose audio covers the segment without a gap already holds that number of
samples, so its output does not change. A segment that the audio does not reach, or the part of a segment after
the last sample, becomes silence. `asetpts=N` gives that silence its timestamps. The two filters
cost 26 bytes and the digits of the length. With the filters in the last chain only, and a length
of 12 digits, the widest plan measures 31547 bytes at the cap. Then 196 bytes of the Windows
budget stay free.
In every chain, the filters would cost up to 3800 bytes at the cap, and the budget does not have
them. The widest plan without video measures 21323 bytes at the cap.

(Changed on 2026-10-02.) Each audio chain of a stream that holds no packets generates the silence
of its segment and reads no input (measurement 26):

```
anullsrc=r=<sourceRate>:cl=<layout>,atrim=end_sample=<out - in>,
     aformat=f=fltp:r=<outputRate>[:cl=<layout>][a<i>];
```

`<out - in>` is the length that `apad` gives a chain that reads the stream, and the last
`aformat` is the same. The single-input shapes split only the video. The chain is shorter than a
chain that reads the stream, so the widest plan of the budget does not change.

(Changed on 2026-10-02.) The plan refuses an export that writes audio when the parts of its
segments before the first sample of the source audio add up to more than 60 s (measurement 21).
The code is `audioGapTooLong`, and `MAX_LEADING_AUDIO_SILENCE_SECONDS` holds the bound. The sum
counts the fills and the padding of `concat` together, because FFmpeg holds both in memory, and
the chains of overlapping segments build theirs at the same time. With video, a segment that ends
at or before the first sample counts in full, so a cut at the first sample does not get around
the bound. An audio-only export writes nothing for such a segment, so it counts only the segments
that reach the sample. (Changed on 2026-10-02: an audio-only export now writes silence for such a
segment, with `apad`, which does not keep that silence in memory (measurement 23). The sum still
counts only the segments that reach the sample.) At the bound, the fill alone took 95 MiB on
48000 Hz stereo and 215 MiB on 48000 Hz 5.1. A video-only export reads no audio. The probe reports
only where the stream starts, so the bound does not apply to a gap inside the stream. (Changed on
2026-10-03: the export reads the gaps before the plan, and the bound counts them, measurement 28.)
This bound does not cover the decoded
video that waits for the first audio frame (measurement 21). A second input of the source removes
that wait; see "The graph shape". (Changed on 2026-10-03: ADR 043 writes the audio of an export
with video in a second process, where every chain that reads the stream ends in `apad`. So the sum
counts only the segments that reach the first sample, in every export, and no export waits for
the first audio frame with decoded video.)

(Changed on 2026-10-03.) A segment that reaches the first sample of the source audio, and starts at
least 1.25 s before it, gets a silence prefix (measurement 27). The prefix is the time from the In
point to the first sample, less 0.25 s, in whole samples of the source rate, rounded down. At most
16 segments of one export get a prefix: the segments with the longest silence first, and of two
equal silences the earlier segment first. A stream gets no prefix when its rate is above
192000 Hz, because the rounding of the timestamps of `concat` is exact only below about 333 kHz. A
stream also gets no prefix when its layout is ambisonic or `binaural`, because `aresample` cannot
convert the mono silence to these layouts. Every other layout took the prefix with identical
samples, layouts of a custom order and layouts without a name included. The bound of 60 s now
counts only the silence that the fills hold in memory: the silence of each segment less its
prefix. So a single segment no longer reaches the bound. (Changed on 2026-12-23: ADR 096 removes the
prefix. A cut of the silence before the first sample takes its place.)

(Changed on 2026-10-03.) Before the plan, the export reads the gaps inside the audio stream within
its segments (measurement 28). The bound of 60 s now also counts the longest gap of each segment
that has audio of the same segment behind it. The gap counts from the end of the frame in front of
it, or from the In point when that is later. One chain holds one silence at a time. So each segment
counts the longer of two silences: its silence in front of the first sample, less the prefix, and
its longest gap. The bound adds these counts over all segments. The silence after the last frame of
a segment counts nothing, because `apad` writes it.

A gap that holds the In point counts only when the stream has audio in front of the In point. That
is so when the first sample of the stream lies at or before the In point, or, when the probe
reports no start, when the read found a frame in front of the gap. Otherwise that gap is the
silence in front of the first sample, which counts less the prefix of the segment. The read runs
when the export writes audio from a stream that holds packets. A read that fails, or that takes
longer than the 30 s of the probe timeout, bounds no gap, as before. The constant of the bound is
now `MAX_HELD_AUDIO_SILENCE_SECONDS`. It was `MAX_LEADING_AUDIO_SILENCE_SECONDS`. (Changed on
2026-12-23, ADR 096: the plan first cuts each gap of at least 1.25 s that holds an In point. The start
of the stream that the probe reports counts only when the read found no frame. Each piece (ADR 053)
then counts only its longest gap of at least 1.25 s that has no cut. A piece without such a gap counts
nothing. When the sum is more than the bound, the plan cuts the pieces at their longest gaps. It
refuses the export when 256 more cuts are not enough. The read of each piece starts at the seek that an
input for this piece alone has. The read gets more time for a large file.) (Changed on 2026-12-23, ADR
098: the read has one range for each input. It starts 12 s in front of the seek of the input, but an FLV
slice needs no such time. It ends 12 s behind the last Out point of its pieces. The ranges that overlap
or touch join, and each joined range has a run of ffprobe of its own.)

(Changed on 2026-10-02.) The video chain no longer ends in `format=yuv420p`. One chain at the
start of the graph text sets the pixel format of the joined video, and `concat` writes `[vc]`:

```
[vc]format=yuv420p[v];
[<i>:<videoStreamIndex>]trim=start_pts=<in>:end_pts=<out>,setpts=PTS-STARTPTS,
     fps=<rate>[,scale=<w>:<h>,setsar=1][v<i>];
...
[v0][a0][v1][a1]...concat=n=<count>:v=1:a=1[vc][a]
```

A later unit makes the pixel format a field of the preset, such as `p010le`. A format in each
chain would then cost up to 19 bytes for each segment, and at the cap of 100 segments only 130
bytes were free. The format chain must stay first in the text (measurement 19). The widest
plan that the settings permit measures 30136 bytes at the cap, which leaves 1607 bytes of the
Windows budget free, and 105 segments fit. (Changed on 2026-10-02: the preset now names the
pixel format, and its encoder options can add 1024 bytes. The widest plan measures 31620 bytes
and leaves 123 bytes free, and 100 segments fit, ADR 040.) (Changed on 2026-12-23: each video chain
has the pixel format in front of `fps`, and `concat` follows the first chain, ADR 096.) (Added on
2026-12-23: when the format of the audio of a source can change, each input of that source gets a
small graph in front of this one. Its output takes the place of the audio link of the input, ADR
098.) (Changed on 2026-12-24: ADR 100 gives the video chain.)

The chains end in `concat`, in project array order. `scale` and `setsar=1` appear only when
the preset gives an explicit resolution, and the leading `aformat` pins the input link to the
source sample rate, as the decision text above requires.

Each chain names an absolute stream index. It must not use the short specifiers `[<i>:v]`
and `[<i>:a]`.

A short specifier selects the **first** stream of that type. The probe selects the stream
that carries the `default` disposition. The two rules disagree when a file holds more than
one audio stream and the default one is not the first one.

One file shows the disagreement. It holds an AC-3 stream at index 1, which does not carry
the default disposition. It holds an AAC stream at index 2, which does. The probe reports
stream 2. `[0:a]` binds stream 1. The export would then contain audio that the preview
never played, and nothing would report an error.

`MediaProbe.video_stream_index` already carries the video index. `AudioProbe.index` carries
the audio index for the same reason.

`-f` is necessary. The temporary file has no usable extension, so FFmpeg cannot select a
muxer from the name. `mkv` selects the muxer `matroska`.

### The graph shape

(Changed on 2026-10-28.) ADR 055 moves the graph into a file in the work directory of the export.
It also chooses the inputs from the pieces, not from the length of the command. This section
records the inline graph and the two shapes that came before.

Measurement 13 removes the filter-graph file, so the renderer writes the graph inline.
Windows limits a command line to 32767 bytes. The graph therefore competes with the
arguments for one budget.

Measurement 15 shows how each shape uses that budget. The graph grows by about 260 bytes for
each segment, in both shapes. One input for each segment adds the source path and its flags
again for each segment. One input adds the path once, and it adds a `split` chain and an
`asplit` chain, which cost more than the labels they replace.

The renderer selects between the two shapes:

- One input for each segment, when the computed command line is inside the platform budget.
- One input, one seek before the first segment, and `split` and `asplit`, when it is not.

The second shape does not remove the growth. It removes the repeated path only, so it
extends the reachable segment count by about half on a long path. Neither shape can spell an
export of more than about 125 segments on Windows.

`MAX_EXPORT_SEGMENTS` is therefore 100. That value stays inside the Windows budget for a
long path. It is also far above the number of segments a person marks by hand.

(Changed on 2026-10-02.) Every segment takes its audio from a second input of the source, with
the seek of the segment, when the plan writes video and audio and one of three conditions holds
(measurements 21 and 22):

- The first sample of the source audio comes more than 0.5 s after the start of the container.
- An input of a segment starts to read less than 0.5 s before the last sample of the audio, or
  after it. The input starts to read no later than its seek, or the start of the container when
  the seek is clamped.
- A segment that another segment follows in concat order ends less than 0.5 s before the last
  sample, or after it. Under one input, its audio ends only at the end of the file, and
  `concat` holds the video of the segments behind it until then.

The last two conditions apply only when the probe reports where the audio starts and how long
it is.

The graph then has its first audio frame at once, so FFmpeg does not keep the decoded video
until the audio arrives. The rule is one for the whole plan, because an input reads from the
keyframe at or before its seek. The plan does not know where that keyframe is, so a segment
whose seek lies after the first audio sample can still start to read before it. Under the first
shape, the second inputs follow the inputs of the segments, in segment order: input `n + i`
gives the audio of segment `i`. Under the second shape there is one second input, with the one
seek. When the second shape and its second input do not fit in the budget, a third shape drops
the second input and writes the command of the second shape as it was before. Then the graph
waits for the audio again. At the cap on the longest Windows path, with every setting at its
widest, the second input costs 288 bytes and misses the budget by 54 bytes (92 bytes since
measurement 23), so that plan uses
the third shape. A plan whose audio neither starts late nor ends before a segment does has no
second input and does not change. Below the threshold the wait stays: at 3840x2160 and 60 fps,
0.5 s of decoded video is about 370 MB with 8-bit samples, and about 750 MB with 10-bit samples.

(Changed on 2026-10-03.) ADR 043 replaces the second input, its three conditions, the threshold of
0.5 s and the third shape. An export with video and with audio that its chains read from the stream
takes its audio from a second process. The graph of the encoder then has no audio input. Each of
the two processes chooses between the two shapes on its own.

A larger export needs the graph off the command line. That syntax exists as
`-/filter_complex <file>` in FFmpeg 7.1 and later. The capability probe already reads the
version. A later unit can select that form when the installed build offers it. It keeps the
inline form for an older build. This record does not require that work.

This satisfies the requirement in ADR 004 for a filter-graph file. The renderer never needs
one, because the segment cap keeps the command line inside the limit.

### Progress

The renderer reads progress from `frame`, and it compares that value with an expected
count. It must ignore `out_time_us`, because of measurement 12.

The expected count is
`sum of round((outPts - inPts) * videoTimeBase * outputFrameRate)`.

The renderer compares the final `frame` value with the expected count. A smaller value
means that the seek removed frames that the output needed. The renderer then reports the
error code `frameCountMismatch`. It must not write an incorrect cut without a report.

(Changed on 2026-12-24.) The renderer compares `frame - dup_frames`, the number of frames that the graph
gave to the encoder. It also refuses a larger value and each dropped frame. Each segment ends at its own
count (ADR 100). When every segment rounds to 0 frames, the first one gets one frame.

### Output timing

(Changed on 2026-10-28.) With several sources, `source` means the highest nominal rate among the
sources of the pieces (ADR 053).

Version 1 writes constant-frame-rate output. It applies `fps` to each segment, because
`concat` needs one frame rate and a variable-frame-rate source has none.

The plan holds the timing mode in an enumeration, and the graph builder selects the `fps`
filter through that enumeration. Version 1 has one value.

The preset value `source` means the constant frame rate that `avg_frame_rate` reports, and
then `r_frame_rate`. A later variable-frame-rate mode will need a different value, and the
settings schema version will increase.

(Changed on 2026-10-17.) For FLV, the probe reports `r_frame_rate` as the average rate when the
two lie within 2 % (ADR 046), so `source` takes that rate.

The expected frame count is optional on the interface. A variable-frame-rate mode cannot
predict a frame count.

### Other rules

The renderer writes a temporary file in the destination directory, and it renames that file
after a success.

The renderer decodes the original media. It must not decode a preview proxy.

(Added on 2026-10-02.) After the re-probe, an export that writes audio reads the first packet of
the selected audio stream with the command of measurement 24. The time of that packet becomes the
start of the audio only when the packet comes after the reported start. It also becomes the start
when the probe reports no start. The plan of a source that the probe reads correctly therefore
does not change.

When the start moves, the end of the stream stays where it was. That end is the reported start
plus the reported length. When that end is unknown or does not lie after the packet, the end is the
`DURATION` tag, if the tag lies after the packet. The length becomes that end less the new start.
The reported end comes first, because a muxer other than FFmpeg's can write the length of the track
in the tag (ADR 036). Read as an end, such a tag ends the audio too early. When the probe reports a
start, the end therefore never moves earlier than the end that the export used before this change.
When the probe reports no start, the export had no end before, and the tag can give one. (Changed
on 2026-10-02: since the pad of measurement 23, the plan reads the end only for the second input
of measurement 22. In the measured sources, a start that moves lies more than 5 s after the start
of the container, so the plan takes that input whatever the end. There, the choice of the end
does not change the plan.)

The read uses the runner, the deadline and the cancel flag of the probe of an export output
(ADR 036). When the read cannot start, fails, finds no packet, or does not finish in time, the plan
uses the values of the probe, and the export continues. A cancel ends the run.
(Changed on 2026-10-02: a read that finds no packet and reports no error can now mark a stream
without packets. See the paragraph on a stream without packets below.)

The start can be early by the priming of the encoder, which is 21 ms for AAC at 48 kHz. The read
does not correct a sample rate of 0. It does not run when the probe reports no sample rate, because
the plan then refuses the audio with `sourceAudioRateUnknown`. (Changed on 2026-10-02: the next
paragraph reads that rate. The export now reads the first packet of a stream without a rate too,
because the read of the rate starts at the position of that packet.)

(Added on 2026-10-02.) When the probe reports no sample rate, the export reads the rate again with
the command of measurement 25. That read needs the position of the first packet and the id of its
stream. It uses the runner, the deadline and the cancel flag of the read of the first packet. The
rate that it reports becomes the source rate of the plan. When the read cannot start, fails, finds
no positive rate, or does not finish in time, the rate stays unknown. The plan then refuses the
audio with `sourceAudioRateUnknown`, as before. A cancel ends the run. The export reads the first
packet of a stream without a rate only in MPEG-TS and MPEG-PS, the demuxers `mpegts` and `mpeg`.
In another container, the reads cannot give the rate, and the plan refuses the audio at once.

(Added on 2026-10-02.) The read of the first packet marks a stream without packets when all of
these conditions are true (measurement 26):

- The read lists the stream and lists no packet.
- The read writes nothing to stderr.
- The container records no audio for the stream. The container records audio when `nb_frames` is
  above 0, or when the `DURATION` tag lies after zero.

A read that lists no packet and writes to stderr counts as a read that failed. So does a read
that lists no stream. The plan then uses the values of the probe. When the container records
audio, the plan also uses the values of the probe.

The plan does not read a stream without packets. With video, each audio chain generates the
silence of its segment, at the source rate, with the `aformat` of every other chain (see "The
command"). The plan opens no second input for the audio, and it does not bound the silence in
front of the first sample. (Changed on 2026-10-03: such a plan stays one process, ADR 043.) The plan refuses an audio-only export with `sourceHasNoAudio` (ADR
036), because that export would write only silence. When the export writes video, the plan still
refuses a stream without a sample rate with `sourceAudioRateUnknown`.

The silence takes the layout that the preset names. When the preset keeps the layout of the
source, the silence takes the layout that the probe reports. That name must have at most 32
bytes, and only letters, digits and `.()+-_`. Otherwise, for 1 to 8 channels, the silence takes
`<channels>c`, the default layout of that count. For other counts, and for an unknown count, it is
stereo. FFmpeg 4.3 to 5.0 have no default layout for most larger counts, and FFmpeg 9.0.2 refuses
`64c`.

The export reads the cancel flag again after the reads of the audio and before the plan. A cancel
that arrives at the end of the last read therefore ends the run as canceled. The plan does not
refuse the export first for what the read found.

(Added on 2026-10-23.) An export of one segment can copy the packets of the source audio in
place of the audio chain (ADR 048). Its audio has no `atrim`: an output `-ss` and `-to` cut it,
and it keeps whole packets. Such a plan holds no fill, so the bound of 60 s on the held silence
does not apply to it. The read of the gaps also gives the frames that decide whether the plan
copies.

## Consequences

- (Added on 2026-10-02.) The fill of measurement 20 holds the whole of a gap in memory before it
  writes it. (Changed on 2026-10-03: a silence prefix now streams the silence in front of a late
  start, measurement 27. A gap inside the stream still fills in memory.) A leading gap of 600 s
  on 48 kHz 5.1 audio took 1.6 GB, against 44 MB for 10 s. A segment that spans a long late start
  or a long drop of the audio therefore needs memory in proportion to the gap. (Changed on
  2026-10-02.) The plan refuses more than 60 s of silence in front of the first sample, summed
  over the segments (measurement 21). A gap inside the stream stays unbounded, because the probe
  does not report it. (Changed on 2026-10-03: the plan bounds the gaps that the export reads
  before it, measurement 28.) (Changed on 2026-12-23: a cut replaces the prefix, and the plan also
  cuts long gaps inside the stream, ADR 096.) The padding after the end of the stream
  stays unbounded too: this change does not bound it. (Changed on 2026-10-02.) `apad`
  (measurement 23) writes the padding of each chain that `concat` does not pad. It does not keep
  that padding in memory. The padding of `concat`, for a segment with another segment behind it,
  stays unbounded. It took 900 MiB for 575 s of 48000 Hz 5.1 audio after the end of the stream.
  `apad` in
  every chain removes this cost too, but the command line at the cap has no room for it. A later
  unit can add `apad` to every chain of a command that fits the budget. (Changed on 2026-10-03:
  the audio process of ADR 043 ends every chain in `apad` and a cut to its length, so `concat`
  pads only the rounding of a frame.)
- (Added on 2026-10-02.) Until the first audio frame of an input arrives, FFmpeg keeps each
  decoded video frame of that input in memory (measurement 21). A segment that starts long
  before the first sample therefore needs memory in proportion to that time and to the size of
  a frame: 2.6 GiB for 60 s at 1280x720. This cost is older than measurement 20.
  (Changed on 2026-10-02.) A second input for the audio now removes it (measurement 22). The
  wait stays in these cases:
  - the third shape of the budget;
  - an MKV or MPEG-TS source whose probe misses a late start of the audio, which then also
    takes the length of the audio from the container, so the end of the audio is wrong too
    (changed on 2026-10-02: the first packet now gives the start and keeps the end, measurement
    24, so this case stays only when that read fails);
  - a probe that reports no length of the audio, so the conditions at its end do not apply;
  - a seek into a gap inside the audio stream, which the probe does not report;
  - a wait shorter than 0.5 s.

  (Changed on 2026-10-03: ADR 043 removes the wait in each of these cases, because the graph of the
  encoder reads no audio input.)
- (Added on 2026-10-02.) An export that writes audio runs FFprobe twice before FFmpeg starts
  (measurement 24). The second run reads the file up to the first audio packet. On a slow disk or
  a share, a source whose audio starts late can make that read last up to the probe timeout of
  30 s. Preparation then lasts up to 60 s. A cancel stops the read. When the read fails, the plan
  uses the values of the probe. The two decisions that read the audio start then do not apply, as
  before this change. They are the bound of measurement 21 and the second input of measurement 22.
  (Changed on 2026-10-03: ADR 043 removes the second input, so only the bound reads the start.)
  Since the pad of measurement 23, the expected duration of an audio-only export (ADR 036) does not
  read the start. (Changed on 2026-10-02: a source whose probe reports no sample rate runs FFprobe
  three times, measurement 25, so its preparation lasts up to 90 s.)
- (Added on 2026-10-02.) For a stream without packets, the read of the first packet reads the
  file to its end. The measured reads took 0.09 s for 600 MB in the page cache. On a slow disk or
  a share, a large file can make the read reach the probe timeout of 30 s. The plan then reads
  the stream, and FFmpeg keeps the decoded video until the end of the file, as before measurement
  26. (Changed on 2026-10-03: the audio process of ADR 043 then reads the stream to its end, and
  the encoder keeps no video for it.)
- (Added on 2026-10-02.) A read error that no demuxer reports ends the read of the first packet
  as the end of the file does, with no stderr. When the container records no audio, the plan then
  takes a stream with audio for an empty stream. The export then writes silence for that stream.
  The muxer of FFmpeg writes a `DURATION` tag near the start of an MKV file. An MP4 file counts
  its packets. So this fault needs a file that has neither. Older versions of mkvmerge write
  `DURATION-eng` and `NUMBER_OF_FRAMES-eng`, and the check does not read these tags.
- (Added on 2026-10-02.) The read writes to stderr when a decoder reports an error during the
  analysis of the start of the file, for example on H.264 that starts at a frame that is not a
  keyframe. A stream without packets in such a file counts as a read that failed. The plan then
  reads the stream, and FFmpeg keeps the decoded video until the end of the file, as before
  measurement 26.
- (Added on 2026-10-02.) The preset can set a frame rate that differs from the source. Then the
  silence of a stream without packets follows the rule of a chain that reads audio. Each segment
  lasts its length in ticks. The old chain gave the length of its video to each segment that
  another segment follows. The two differ by less than one frame for each such segment
  (measurement 26).
- (Added on 2026-10-02.) An MPEG-TS source whose audio starts more than about 5 s late still has
  no sample rate in the probe (measurement 22). The plan refuses its audio with
  `sourceAudioRateUnknown`, and only a video-only export of it works. The export does not read the
  first packet of such a stream. (Changed on 2026-10-02: the export reads the rate from the
  position of the first packet, measurement 25. The plan refuses the audio only when that read
  fails, and in MPEG-PS too.)
- (Added on 2026-10-02.) When the probe misses a late start in MKV, the end of the audio stays at
  the end of the container, as before measurement 24. The `DURATION` tag of FFmpeg's muxer can give
  an earlier end, but the tag of another muxer can hold a length, so the export does not prefer
  the tag. (Changed on 2026-10-02: since measurement 23, this end decides only the second input
  for the audio, and such a late start takes that input anyway.)
- (Added on 2026-10-02.) Under one input, `split` can give a segment its video before the
  segments ahead of it in concat order have finished, and `concat` then holds that decoded
  video. This happens when the segments are out of source order or overlap, and it has nothing
  to do with the audio, so a second input does not help. On a 1280x720 source with libx264,
  [60, 70) then [0, 50) took 2078 MiB, against 156 MiB in source order. Only the second shape has this cost,
  and Windows uses it only when the first shape does not fit, at about 75 segments or more on a
  path of 106 characters. This cost is older than measurement 20. (Changed on 2026-10-28.)
  ADR 055 gives one input only to pieces in source order, so no piece waits. Pieces too far out
  of order fail with `piecesOutOfOrder`.
- (Added on 2026-10-02.) A last or only segment that lies wholly before the first audio sample
  gets no audio, because `concat` pads only a segment that another segment follows. When it is
  the only segment, an export with video fails in FFmpeg (measurement 21). (Changed on
  2026-10-02.) `apad` in the last audio chain now gives such a segment silence of its length
  (measurement 23). It does the same for a segment wholly after the last sample. Measurement 23
  also found that, without `apad`, FFmpeg can exit 0 and write a file with no audio track in this
  case.
- (Added on 2026-10-03.) A prefix ends 0.25 s before the first audio packet, and the fill holds
  that margin in memory. The fill writes silence only for a gap of more than 0.1 s. So the cut
  stays exact only while the first decoded sample lies at most 0.15 s before the start that the
  plan reads. In every measured source the first decoded sample came at that start or after it.
  A source that broke this rule would play the audio of the segment up to 0.1 s early. (Changed on
  2026-12-23: ADR 096 removes the prefix. Its cut stays exact while the first decoded sample lies at
  most 0.25 s before that start.)
- (Added on 2026-10-03.) The export decodes the audio of its segments once before it starts, to
  find the gaps (measurement 28). That adds about 1.6 s for each hour of stereo AAC in the
  segments. A slow disk adds more, because ffprobe reads the file through those parts. ffprobe
  ends the read of a segment at the first audio packet after its Out point. So when the audio ends
  before the Out point, the read continues to the end of the file. A read that takes longer than
  30 s bounds no gap. So does an answer that reaches the capture limit of 16 MiB, which is about
  five hours of audio. (Changed on 2026-12-23: the read gets more time for a large file, and its
  answer has no size limit, ADR 096.)
- (Added on 2026-10-03.) The bound adds the counts of all segments. So it can refuse an export
  whose segments write their gaps one after the other and fit in memory. A single gap of more than
  60 s refuses its segment: a gap of 90 s took 152 MiB. A later change can split a segment at a
  long gap instead. (Changed on 2026-12-23: ADR 096 does this.)
- (Added on 2026-10-03.) The bound assumes that a chain gets no frames while it waits for its turn
  in `concat`. That is true with one input for each segment. With one input (`SingleInput`), a
  waiting chain gets every frame through `asplit` and keeps its whole output, with or without
  gaps. A second review measured 146 MiB with gaps and 147 MiB without them, for a waiting segment
  of 124 s, against 37 MiB in source order. That cost is older than this change. The bullet on
  `split` under one input records the same cost for the video.
- (Added on 2026-10-02.) A source whose audio timestamps drift from the sample count builds up an
  error. When the error passes 0.1 s, swresample drops or fills at least 0.1 s at once, in the
  middle of a segment. Timestamps that ran 2% slow gave one drop of 0.1 s in 10 s. Before
  measurement 20, every sample passed. A gap or an overlap shorter than 0.1 s stays as it is.
- (Added on 2026-10-02.) `first_pts` fills a gap inside the stream by the behaviour of the code of
  swresample, which its documentation does not state. Measurement 20 must run again for each new
  release of FFmpeg that QuipClip supports.
- (Added on 2026-10-02.) Two results of measurement 23 come from the behaviour of the code of
  FFmpeg, which its documentation does not state:
  - FFmpeg puts its resampler behind `asetpts=N`, so `apad` counts samples at the source rate.
  - `asetpts=N` changes no timestamp of a covered chain, because the fill of measurement 20
    numbers its output from 0 without a gap.

  Measurement 23 must run again for each new release of FFmpeg that QuipClip supports.

- An export cuts at the frames that the user selected, on each container that was tested.
- An export of a short part of a long source does not decode the parts that it does not
  need.
- The renderer needs the container `start_time` and the selected audio stream index, so
  `MediaProbe` gets one new field and `AudioProbe` gets one.
- The renderer re-probes the source when an export starts. It does not read these two values
  from a project file, and ADR 010 therefore needs no new field.
- The renderer needs two graph shapes, and each shape needs its own tests.
- An export of more than 100 segments fails the preflight. The interface must say so before
  the user marks them, and not after.
- The frame count comparison sees a lost video frame. It cannot see an audio boundary that
  moved. An audio fault needs its own test against a source that is not 48000 Hz.
- A container that seeks worse than MPEG-TS can still remove frames. The frame count
  comparison finds that condition and reports it.
- `SEEK_MARGIN_SECONDS` needs a test against a real capture from a content delivery
  network.
- A variable-frame-rate output mode is an addition. It is not a change to the interface.
- The plan refuses a source whose audio stream reports no usable sample rate, with
  `sourceAudioRateUnknown`. The boundary formula above needs that rate, so a missing one cannot
  be planned around. Dropping the track instead would write a file with no sound and report a
  success.
- Version 1 exports one source, so a segment without audio cannot occur between segments
  with audio. The silence generation that ADR 004 requires belongs to the multi-source work.
