# 098. Keep the place of the audio when its format changes

- Status: Accepted
- Date: 2026-12-23
- Deciders: capric98
- Amends: ADR 014, ADR 016, ADR 023, ADR 043, ADR 046, ADR 048, ADR 050, ADR 053, ADR 055, ADR 058, ADR 061,
  ADR 066, ADR 068, ADR 069, ADR 096
- Amended by: ADR 101, ADR 102

## Context

The audio of a recording can change its format in the middle. The **format** is the sample rate, the channels
with their layout, and the sample format. Two examples: a streamer comes back with other settings, and a
broadcast changes between stereo and 5.1.

FFmpeg builds a filter graph for one format. When an audio frame with another format arrives, it builds the
whole graph again, and each filter starts at zero (ADR 056 measurement 4). The audio behind the change then
comes too late, and the piece gets too long. ADR 096 found this fault and left it open (measurement 13).
From version 8.0 on, FFmpeg does the same when only the data for a downmix change (measurement 17).

FLV has a second fault of this kind. The configurations of its AAC and its H.264 are tags of their own. They
stand at the start of the file and at each change (ADR 046). A reader that starts behind a change must know
the configuration in force there. An export gives all slices of one file the same head. When the reader knows
a change in the file, the export refuses the slices and uses the input seek. ADR 046 says that the input seek
"is correct". Behind a change, it is not.

## Measurements

The measurements used FFmpeg 9.1 on macOS (Apple M6, 16 GB) and generated sources. Each whole second of a
source has a short tone with a frequency of its own. So an output shows which second it plays, and where. An
output is **right** when it has the planned length and each tone is less than 3 ms from its place.

1. **The fault of today.** In seven sources, the audio changed at 12 s, with no gap. Three had AAC in MPEG-TS,
   from 48000 Hz stereo to 44100 Hz mono, to 44100 Hz stereo and to 48000 Hz mono. Two had AC-3 in MPEG-TS, from
   stereo to 5.1 and back. Two had AAC in FLV, from 48000 Hz stereo to 44100 Hz mono and to 44100 Hz stereo.
   - One piece of 14 s across the change gave 21.0 s, and 7 of its 14 tones were right.
   - Four pieces of 18 s together gave 37.0 s.
   - One piece on each side of the change, with an input for each, gave 26.0 s in place of 16.5 s. The input of
     the second piece starts 5 s in front of its In point (ADR 014), and the change was in these 5 s.
   - A change in front of the first In point does no harm, because FFmpeg wrote nothing before it. In 48 outputs
     of the files of measurement 12, the first piece started 1.4 s behind the change, with one frame in each
     packet. All 48 were right. When a later piece started at the start of the file, it lost up to three
     frames of its audio.
   - A change up to 32 ms behind the Out point also reached the graph.
   - A change much farther behind it can also reach the graph. The audio of five other sources stopped at 12 s
     and went on 90 s later in another format. When a piece ended behind 12 s, FFmpeg read on to the next audio.
     The first frame there rebuilt the graph before the piece ended. So 25 of 40 outputs were too long. That
     was also so in a recording whose audio went on for five frames behind its last picture. One of the five
     was an FLV. The metadata of the file gave it a length of 12.0 s, but its audio went on at 102 s.
   - One source changed from stereo to mono. A piece behind that change and a piece of a stereo source gave a
     mono output or a stereo one. The order of the two pieces decided it. Two pieces of one source, one on each
     side of the change, had the same fault.
   - The input seek of FFmpeg can land far in front of its point. In MKV, MP4 and FLV files with 10 s between
     two keyframes, it landed on the keyframe in front of the point. In MPEG-TS files, it landed at most 0.11 s
     in front of it. In an MKV and an MP4, AC-3 in 5.1 lasted from 7 s to 4.5 s in front of the point. It then
     reached the graph, and two pieces of 8 s together gave 16.0 s. But ffprobe, which reads only the audio,
     landed on the audio at its point.
2. **An FLV piece wholly behind the change.** The input seek and a slice with the head of the file start gave
   none of 5 tones right. The pitch was 8.8 % too high. A slice with the head in force at its start gave all 5.
   In MPEG-TS, such a piece is right today when each audio packet holds one frame (see measurement 12).
3. **The picture of such an FLV piece.** The video changed to another configuration with the same picture size.
   The input seek and the head of the file start gave no picture. With the head in force, the pictures were
   the same as in a file that has only the second part. When the picture size changed too, the input seek and
   the head of the file start gave damaged pictures. When only the range or the matrix of the colors changed,
   they gave whole pictures with wrong colors.
4. **One graph in front of the other.** From version 7.1 on, one FFmpeg process can feed one filter graph from
   another. A small graph for each input converts the audio to one format. A change then builds only that graph
   again. The main graph gets one format and keeps its time.
   - With a conversion alone, this form gave the samples of today for sources of one format. But when the audio
     of an input ended in front of an Out point, it failed. It wrote only the first piece and reported success,
     or it did not end, or it ended with an error. The main graph never learns that one of its inputs ended.
   - Two more frames behind the audio repair this (see the decision). With them, 7,256 of 7,256 outputs had the
     samples of today. They came from 167 sources of one format, with different codecs, sample formats, sample
     rates, layouts and containers. Each case gave four outputs. Three had 48000 Hz stereo, 48000 Hz mono and
     44100 Hz mono. The fourth had the rate of the source, without a name for the layout. Half of the outputs
     had the chain of the audio process, and half had the chain of an export without video. There was one input
     for each piece, one input for three pieces, or the cuts of ADR 096. In 2,272 of the outputs, a piece ended
     3 s behind the end of the audio. In 2,600 more, it ended within 1.5 ms of that end.
   - Between two graphs, FFmpeg removes all audio in front of zero. The clock of an MPEG-TS starts again at zero
     after 26.5 hours. When it does so in the first minute of a file, FFmpeg gives the audio in front of that
     point times below zero. In two such files, with AC-3 and with E-AC-3, 40 of 48 jobs lost this audio. Then
     the graph in front moved all times behind zero, and the main graph moved them back. All 48 jobs had the
     samples of today.
   - An export without video has no exact end. FLV and MKV round their timestamps to whole milliseconds. So the
     first of the two frames can start in front of an Out point, although the audio already fills the piece. In
     2,016 such outputs from 56 files, a piece ended within 1 ms of the end of the audio. 24 of them were one
     sample too long. When the graph in front removed this frame again, all 2,016 had the samples of today.
   - In 231 more outputs, the audio did not cover the piece. It ended near the start of the input or inside the
     piece. Or it started behind the piece, or it had the gap of 90 s of measurement 1. Each output had its
     planned length.
   - In 420 more outputs, the audio stopped near the Out point. It went on 8 s to 12.5 s later in another rate.
     With the rule for the open end, all 420 had their planned length. Today, 336 have it. Another form of the
     rule also counted the steps that are in no block. Then 4 outputs were too long, because the range held only
     a few packets of the later audio.
   - Six sets of pieces with each source of measurement 1 gave 42 outputs across a change. All 42 were right.
     Today, none of them is.
   - The complete command of the audio process of ADR 043 gave the same results, with one difference. In 14 of
     the 231 outputs, the stand-in video of the test was up to 14 ms longer than the pieces. So was the output.
     The chain of an export without video was right in 14 of 14 outputs across a change.
   - A change at a gap of 90 s that ADR 096 cuts gave 104.0 s, and all 14 tones were right. Today, it gives
     111.0 s and 7 right tones.
   - A change can come while the audio has another rate than the probe. The old graph in front then keeps the
     last samples of its resampler, and they are lost. In 12 pairs of rates, each such change lost about 16
     samples at the lower rate of the pair. That is 0.36 ms for 44100 Hz, and 2 ms for 8000 Hz. The audio behind
     comes earlier by the sum of these losses. In a piece with 79 changes between 48000 Hz and 44100 Hz, the
     last tones came 13.8 ms early. In a piece with 159 changes between 48000 Hz and 8000 Hz, no tone came more
     than 100 ms early. The main graph fills a gap of more than 0.1 s (ADR 014), and there it also filled the
     sum of the losses. Each piece had its length.
   - The audio process of 84 pieces from a file of 8.4 GB took 3.9 s to 4.0 s and 1504 MiB to 2164 MiB. Today it
     takes 4.2 s to 5.1 s and 1265 MiB to 2071 MiB. One piece of 1 hour with 40 short ones took 1133 MiB, and
     1122 MiB to 1124 MiB today.
5. **What ffprobe says about a frame.** It gives the sample format, the channels and the layout of each frame,
   but not its sample rate. The measurement read 350 files of one format, each from 12 places. All frames of a
   file had the channels and the layout of the stream, and one sample format. That sample format can differ from
   the one of the stream, as for MP2 in MPEG-TS. The five sources of measurement 1 whose channels change showed
   two layouts.
   - One audio packet of an MPEG-TS (PES) can hold several frames, but it has one timestamp. FFmpeg calculates
     the times of its other frames with the first rate of the stream. Behind a change from 48000 Hz to 44100 Hz,
     the calculated times hid the change from a rule that used all times. ffprobe gives these frames no byte
     position.
   - Only MPEG-TS and MPEG-PS gave such frames, in 1,886 files of 13 containers. The first frame of a read was
     never one of them, also in 1,536 reads that started inside 512 MPEG-TS files.
6. **The rate from the timestamps.** The rule of the decision compared the times of the frames with their
   samples. In 424 files of one format with 21,525 blocks, it found no other rate. They include 68 copies of
   MPEG-TS files with up to 50 ms or up to 350 ms of audio in one packet. In each of 28 files with a change, it
   found the change.
   - Four files changed only their rate. For 222 Out points around each change, the rule got the frames in the
     range of an input. The frames came from one full read of the file. In 664 of these 888 cases, the change
     was behind the start of the input, and at most 32 ms behind the Out point. The list had it each time, also
     when only the stretches of 3 s or more counted. It refused each of 392 copies across the change. It also
     refused a copy that ended up to 0.8 s in front of the change. In 600 more cases, the probe had the rate of
     the second part. There, it refused a copy that started up to 0.8 s behind the change.
   - The 32 files of measurement 12 have 16 more pairs of rates. In 5,312 such cases, the list had each change,
     also when only the stretches of 3 s or more counted. An earlier form of the rule also ended a row at a step
     much shorter than its samples. With many frames in a packet, it saw no change in 4 of the 16 pairs. One of
     them was 16000 Hz to 48000 Hz.
   - For each of the 16 pairs, one more copy had up to 0.64 s of audio in a packet. ffprobe then read the range
     of an input, for 60 Out points around the change in each of the 48 files. The list had each of 1,488
     changes, and it refused each of 1,440 copies across the change.
   - Two other limits missed changes in these 16 copies. With 0.5 s for a gap, in place of 0.7 s, the list
     missed all 31 changes from 48000 Hz to 8000 Hz. With a range that ended 4 s behind the Out point, it missed
     3 changes from 8000 Hz to 48000 Hz. ffprobe ends a range at the first packet behind the end, also when a
     calculated time puts the packet there.
   - A copy near a change was also refused. With one frame in a packet, that was up to 1.0 s from the change.
     With many frames in a packet, it was up to 1.2 s. With 0.64 s in a packet, it was up to 1.9 s.
   - The last packets in front of a gap have no complete step. The last packets of a file have none either. 320
     copies lay there, in 20 files whose audio had another rate there than the probe. The rule refused each of
     them.
   - With timestamps in whole milliseconds, it found each change that had 1.2 s of audio behind it. In FLV files
     whose timestamps also went too fast behind the change, it missed some. From 96000 Hz to 88200 Hz, it missed
     those of 1 % or more. From 48000 Hz to 44100 Hz, it missed those of 3.5 % or more. A measurement of 9 s was
     then 13 s long, as today. In 24 FLAC files in MKV, a frame had 96 to 1,024 samples, and the rate changed
     between 44100 Hz and 48000 Hz. With 240 samples or fewer, a frame lasts 5.4 ms or less, and the rule missed
     5 of 10 changes. With more samples, it missed none of 14.
   - Made-up lists of frames had faults in their timestamps. For each of 14 kinds, 12 lists of one hour had
     about 86,000 blocks. No block was wrong for whole milliseconds, for a jitter of 3 ms, and for 1 % or 5 % of
     lost frames. At most 7 were wrong for a jitter of 6 ms, and 99 for 20 % of lost frames. A jitter of 12 ms
     gave 2.9 % and 3.6 % of wrong blocks, and 20 ms gave 14.3 % and 15.2 %. Lost frames with a jitter of 3 ms
     or 6 ms gave 6.5 % and 4.6 %.
   - Wrong blocks do not last. In none of these 168 lists did wrong blocks with one rate last 3 s together.
   - The rule missed 1 of 40 changes from 44100 Hz to 48000 Hz with 5 % of lost frames. It missed 2 of 40 from
     96000 Hz to 88200 Hz with a jitter of 6 ms. They had 4 s of audio behind them.
   - A part in another rate can be short. Made-up lists had such a part for 7 pairs of rates, each at 60 places.
     The rule found each part of 0.8 s or more with one frame in a packet. With 0.36 s of audio in a packet, the
     limit was 0.7 s, and with 0.64 s it was 1.4 s. For blocks that do not overlap, the limits were 1.8 s, 1.4 s
     and 2.6 s.
   - In real files, such a part lasted 0.8 s to 3 s. 8 pairs of rates gave 600 pieces across it. With one frame
     or many frames in a packet, the list had each part. With 0.64 s of audio in a packet, it had each part of
     1.5 s or more. It missed only shorter parts between 48000 Hz and 44100 Hz. Each piece whose part the list
     had got its planned length. Today, none does.
   - Such a part can lie between two gaps, or between two changes of the layout. Then only the steps inside the
     part can show its rate. In 7 files for each length, the list had each part of 1.0 s or more with one frame
     in a packet. With many frames in a packet, it had each part of 1.6 s or more. With 0.64 s in a packet, it
     had each part of 2.5 s or more. When it missed a part between two gaps, the output was 22 s to 23 s too
     long, as today. When it missed a part between two layouts, some tones came 0.1 s early.
7. **The start of an FLV slice.** ffprobe decoded the first 64 packets of slices behind 8 kinds of change. With
   the head in force, the times of the frames were within 0.1 % of their samples at the rate that ffprobe
   reports for the slice. With the head of the file start, a change of the rate gave a difference of 8 % or
   more. A change from stereo to mono alone gave no difference and no error. The sound was then in the left
   channel only.
8. **The scan of all tags.** A read of all tag headers of an FLV of 8.4 GB took 20.5 s on an external disk.
9. **A copy across a change.** The copied AAC declared one rate for all of its packets. For a piece of 14 s,
   FFmpeg then decoded 13.45 s or 15.70 s of sound. The pitch was wrong on one side of the change. A copy of
   AC-3 played right, but its file declared 2 channels for a part in 5.1.
10. **The length of the command.** The Windows budget of a command is 31,743 bytes (ADR 014). With graphs in
    front, the widest command is that of an export without video. It has the widest names of the fixture of ADR
    055, whose paths are ASCII, and 1,024 bytes of encoder options (ADR 040). Each graph costs up to 16 bytes.
    With 84 inputs, this command needs 32,085 bytes. With 83 inputs, it needs 31,724 bytes. Its inputs are FLV
    slices. An MPEG-TS input with the option of measurement 12 is 12 bytes shorter than such a slice, when its
    stream index has one digit. A slice makes an input up to 50 bytes longer than an input seek, for files of
    up to 10 TB. An input at the start of the file has no seek. A slice makes it up to 67 bytes longer.
11. **A layout without a plain name.** The audio of an MKV had four channels in the layout `ambisonic 1`. It
    ended inside the piece. A graph in front with `cl=4c`, the name of ADR 053 for four channels, failed. The
    same graph without `cl` gave the samples of today.
12. **Calculated times also damage the sound.** Sixteen pairs of rates from 8000 Hz to 96000 Hz gave 16 MPEG-TS
    files with one frame in each audio packet. A copy of each file had 16 to 33 frames in a packet, which last
    0.36 s to 0.45 s. Six sets of pieces around the change with each file gave 96 outputs of each kind. The
    test cannot read a tone at the change itself, so it left that one out.
    - With one frame in each packet, a graph in front gave 96 of 96 right outputs. Today, 32 are right.
    - With many frames in a packet, a graph in front gave 24 of 96. Today, 1 is right. The calculated times run
      faster or slower than the samples. So the main graph drops audio or adds silence.
    - An option of the input can remove the calculated times (see the decision). The decoder then counts the
      time from the samples. With this option and a graph in front, 96 of 96 were right for each kind. The
      chain of an export without video gave the same. So did the 16 files with up to 0.64 s in a packet.
    - In 48 more files, the second part lasted 45 s. 192 pieces started 18 s or more behind the change, so their
      whole read was behind it too. No list had a change, but each had blocks that do not fit. With the decision
      of this record, all 192 were right. Today, 66 are, and 64 of them have one frame in each packet.
    - Eight pairs also had one input for three pieces, a gap of 90 s that ADR 096 cuts, and a container start of
      1000 s. With the option and a graph in front, all 128 outputs were right.
    - Other codecs gave the same. AC-3 that changed between stereo and 5.1 at one rate gave 36 of 36 right
      outputs. Today, 12 are right. MP2 with a change of the layout, of the rate, or of both gave 48 of 48.
      Today, 16 are right.
    - The option kept the samples of 97 of 102 MPEG-TS files of one format. In the other 5, it moved the sound
      of some pieces by one sample.
    - The option must name one stream. FFmpeg ended with an assertion when the option was on two audio streams
      and the file came from a pipe. With the index of one stream, it did not. 32 outputs from 16 files with two
      audio streams then had the planned length.
13. **The layouts in a piece.** Behind a change of the rate, the reported time or length of a frame can be
    wrong. The frame then seems to lie outside a piece that holds it. The layout changed in 24 MPEG-TS files,
    and in 18 of them the rate changed too. They gave 102,624 pieces of 0.03 s to 3 s. The reported times of
    the frames missed a layout of the piece 3,638 times. The places of the decision missed none. For 1,017
    pieces they gave one layout too many, which was at most 0.6 s away.
14. **The end of the audio in front of a gap.** The read counts the last frames in front of a gap at the rate of
    the probe. In 120 files with 12 pairs of rates, the audio changed its rate, and a gap of 90 s followed
    later. The audio in front of the gap ended up to 0.53 s behind the end that the read gave. The option of
    measurement 12 puts it there. A cut of ADR 096 that started 0.25 s behind the end of the read then moved
    the sounds of 3 outputs. A cut that started 1 s behind it moved none. In 304 more outputs, the input had
    neither the option nor a graph in front. A gap of 3 s to 70 s lay in the middle of a piece or at its In
    point. The later start moved the cut, or it left too little of the gap for one. The samples stayed the same.
15. **One run of ffprobe for each range.** ffprobe can read several ranges in one run. But its answer does not
    say where one range ends and the next one starts. A seek can also land in front of the end of the range
    before. The measurement read 80 ranges of an MP4 of 8.4 GB, of an MPEG-TS of 950 MB and of an MKV of 920 MB.
    One run for all ranges took 0.2 s to 4.5 s. One run for each range, with 8 at the same time, took 1.0 s to
    4.3 s.

    The system had these files in its memory, so the times do not show how much the runs read. An FLV has no
    index for its audio, and a Matroska file with pictures usually has none either. So a seek in the audio reads
    such a file from its start. The next measurement had 8 ranges of 30 s:
    - One run for each range read 29.4 GB of an FLV of 8.4 GB, and 2.9 GB of an MKV of 0.7 GB.
    - One run from the start of the first range to the end of the last one read 6.9 GB and 0.7 GB.

    In other files of 0.7 GB, a run for 1 s of the audio read 1 MB to 17 MB, also near the end. They were MP4
    with and without fragments, MOV, MPEG-TS, MPEG-PS, AVI, WMV and NUT. The 17 MB came from the MP4 with
    fragments and without an index. There, each run reads the head of each fragment first. An input of the
    export does the same. For a piece of 7 s, the input of the pictures read 22 MB to 23 MB of these files, and
    the input of the audio read 16 MB to 17 MB. The run of ffprobe for this piece read 17 MB to 18 MB. So it
    adds a little less than a half.

    The decode of 10 minutes of audio took 0.1 s to 1.0 s in 7 codecs, and 2.5 s in TrueHD.
16. **The level of a mix.** An output can have fewer channels than the source, and FFmpeg then mixes them. When
    the result of the mix has a sample format of whole numbers, FFmpeg makes it quieter, so that the sum cannot
    clip. With `fltp`, it does not. A chain of today mixes to `fltp` when the output has the rate of the source.
    At another rate, it mixes to the sample format of the source.
    - 33 sources of one format had another sample format than `fltp`. With `fltp` in each graph in front, only
      324 of 528 outputs had the samples of today. A mono output of a stereo source was then 3.0 dB louder. One
      of a 5.1 source was up to 10.7 dB louder.
    - 84 outputs came from sources whose layout changed between mono, stereo and 5.1, at one rate. They had MP2,
      AC-3, AAC or SMPTE 302M, and the output had the rate of the source or another one. With the rule of the
      decision, each part had the level of an export of a file with this part alone. With the widest layout of
      the source in the graph in front, a part was up to 7.7 dB away from it.
    - In 10 more sources, only the sample format changed. An example is a change from 16 bits to 24 bits. They
      had SMPTE 302M or WavPack, in stereo or 5.1. The output had another rate than the source. 120 pieces lay
      on one side of the change. With `fltp` in the graph in front, 48 of them were louder than today, by up to
      10.7 dB. With the two formats of the source and `flt` behind them, all 120 had the samples of today. In 60
      pieces across the change, each part had the same level as in a piece on its side.
    - With `fltp` in place of `flt`, a change between `s16p` and `fltp` still gave 10.7 dB. When a format is in
      both filters, FFmpeg can convert to it in front of the first one. The mix is then in `fltp` again.
    - An encoder can take fewer channels than the source has. Of the tested encoders (ADR 006, ADR 023),
      `libmp3lame` takes only mono and stereo. In an export without video, the chains can name no layout. When
      no piece generates silence either, FFmpeg then mixes in each chain. It also did so in 30 exports whose
      rate or sample format it had to convert behind `concat`, for example from 96000 Hz.
    - 10 sources had another sample format, another layout or other data for a downmix from 12 s on. With the
      layout of the source in the graph in front, a piece beside the change could be louder in MP3 than today.
      AC-3 was up to 1.6 dB louder, DTS 5.0 dB, and audio in whole numbers 7.7 dB. With stereo there, all 60
      pieces had the MP3 packets of today. So had 708 of 708 outputs from 65 sources of one format with more
      than two channels. 384 of 384 outputs that joined two such sources with one layout had them too.
    - FFmpeg can also mix all parts together for `libmp3lame`, behind `concat`. It does so when the chains name
      a layout with more than two channels, as for two sources with different layouts. It also does so when they
      name none, but a piece generates silence in such a layout. That mix used the data of the first piece for
      all parts, and here it was in `fltp`. So a part in AC-3 5.1 behind a stereo part was 1.6 dB louder in MP3
      than alone. A 5.1 part in whole numbers at another rate was 7.7 dB louder than alone.
    - 688 such exports had sources of one format. They joined two sources with different layouts, or one source
      and silence. The graph in front had the layout that the chains name, or else the one of the source. One of
      the sources got it, or both. All 1,884 outputs had the bytes of today.
    - In one more export of this kind, the data of the first piece changed in the 5 s in front of its In point.
      Today, FFmpeg builds the main graph again there, and the mix uses the new data. With the graph in front,
      the mix kept the data from before the change. The first piece, in AC-3 5.1, was then 1.6 dB louder than
      today. A mono piece of another source behind it was 3.0 dB louder.
    - In other exports, a marked part had another layout than the probe reports. Most had a second source of one
      format too. Each chain named stereo, so FFmpeg mixed no part behind `concat`. In the first set, no part
      was in mono. All 1,384 parts were as loud as in an export of this part alone. Where FFmpeg mixes behind
      `concat` today, the level changed by up to 7.7 dB. In each other export, it stayed the same.
    - The second set had parts in mono too, and all its 426 parts were as loud as alone. But FFmpeg can select
      mono today for the whole output when one part is in mono (measurement 1). It did so in 12 of these 218
      exports. The output now has two channels. All channels together, a 5.1 part of another source was then 3.0
      dB louder than today.
    - In 90 more exports, no marked part had more than two channels, so the rule of each other encoder held. All
      162 parts were as loud as alone. 12 outputs were in stereo before and are now in mono, and 8 the other way
      round.
17. **The data for a downmix.** A frame can hold data that say how a downmix mixes its channels. In AC-3 and
    E-AC-3, these are the levels of the center and the surround channels. In DTS, they are a matrix. FFmpeg 9.1
    built the graph again when only the levels or only the matrix changed. The source code of 8.0, 8.1 and 9.0
    does so for the levels, but it does not compare the matrix. The code of 7.1 compares neither. In the
    library of FFmpeg 9.1, only the decoders of AC-3, E-AC-3 and DTS write such data.
    - In one source, AC-3 in 5.1 changed only these levels at 12 s. A piece of 14 s across the change gave 20.6
      s. With a graph in front, it gave 14.0 s, and each part had the level of an export of that part alone.
    - The encoder of FFmpeg writes no matrix into DTS. So a script wrote one into its frames, and in 3 sources
      only the matrix changed at 12 s. In 36 of 36 outputs, a piece of 22 s across the change gave 33.0 s. With
      a graph in front, all 36 had 22.0 s, and each part had the level of a piece on its side.
    - 45 sources in AC-3 and E-AC-3 without a change, from mono to 5.1, gave 2,520 outputs with a graph in
      front. 20 sources in DTS gave 1,120 more. All had the samples of today.
18. **The audio beside a gap and at a joint.** The older FFmpeg in these measurements is only imitated: a script
    refuses the option against calculated times and runs FFmpeg 9.1 for each other command.
    - **A range that starts in a gap.** The audio had 48000 Hz and stereo in front of a gap of 5 s, 20 s or
      90 s. Behind it came the same format, 44100 Hz, or 44100 Hz and mono. One piece lay in front of the gap,
      and another one started 0 s to 13 s behind its end. The sources had AAC or MP2 in MPEG-TS, or AAC in FLV.
      With the gap of 90 s, the range of the second piece started in the gap. The first frame of the read was
      then one from in front of the gap. Without a graph in front for the unknown rate, 28 of 540 outputs were
      about 6 s too long. All 28 were in MPEG-TS, with this gap and a change of the rate alone. With it, all 540
      were right.
    - **What an older FFmpeg reads.** 600 jobs had one piece each and no graph in front. The In or the Out point
      was up to 0.05 s from the change. The new audio started 8 s or 0.045 s behind the end of the old one. Or
      it started 0.055 s or 0.3 s in front of that end. Of the outputs, 290 were wrong. In all of them, a frame
      in front of the change ended behind the In point. And no such frame started at or behind the Out point.
      The order of the file says what is in front. That was also so in 12 jobs with a right output. They had
      less than 1 ms of old audio. The rule of the decision refused these 302 jobs. Of the other 298, it refused
      42, and the rest gave right outputs. In these 42, only the rate changed, without a gap.
    - **Pieces beside a gap.** 414 jobs had a piece beside a gap of 8 s or 40 s. This piece was alone, or in
      front of another one, or behind it. Without the graphs, 121 outputs were wrong, and FFmpeg ended 14 jobs
      with an error. With them, all 414 were right. With the older FFmpeg, the rule refused 138 jobs, and 29 of
      them were right without the graphs. One of these was wrong in other runs, because FFmpeg reads its inputs
      in parallel. In 248 jobs, the output was right. FFmpeg ended 16 jobs with an error, and this count changes
      from run to run. In these, the change was in front of the first In point, and the job had a second input.
      The last 12 were wrong. Their last Out point was in the gap of 40 s, which went on behind the range.
    - **Audio between two gaps.** Six sources had 44100 Hz and later 48000 Hz, with a gap between the two. Short
      audio lay in that gap. It lasted 0.2 s or 0.6 s in one of the two rates, or 1.6 s in 32000 Hz. One source
      had two such parts. In one, the short audio lay directly behind the 44100 Hz. A piece started in the
      44100 Hz, in the gap or in the short audio. Of 150 jobs without the graphs, 72 were wrong. These outputs
      were 0.1 s to 10 s too long. With the older FFmpeg, the rule refused these 72 jobs, and 58 of the 78
      others. With the graphs, 148 were right. The last 2 were exports without video. They were 0.04 s too long,
      because the audio overlapped itself.
    - **The points in samples.** The format changed behind a gap of 2 s. In 66 jobs, a point lay up to 6 units
      of 1/90000 s from an edge of the last old frame. It was the In point at the end of this frame, or the Out
      point at its start. Without the graphs, 30 outputs were too long. In 15 of them, the piece held 1 to 3
      samples of old audio, and the output was longer by these samples. In the other 15, the last old frame
      started 1 sample or more in front of the Out point. The output was then 2.8 s too long. With the older
      FFmpeg, the rule refused these 30 jobs. It also refused the 18 others that ended at the start of this
      frame or in front of it.
    - **Short parts beside a gap.** In 72 jobs, a part of 0.1 s to 0.8 s in the other rate touched the audio
      beside a gap. A piece started or ended in it. Without the graphs, all 72 outputs were wrong. The rule
      refused 32 of these. In the other 40, the part lay in a block with the audio that it touched. It lasted up
      to 0.54 s in front of the gap, and up to 0.28 s behind it. The outputs were 0.04 s to 4 s too long.
    - **A seek in front of a change.** The audio had another layout from 11 s to 13.5 s. The first piece lay in
      front of it. The second piece started at each half second from 11 s to 34 s. There were 470 exports
      without video and measurements. An MKV, an MP4 and an MPEG-TS had 10 s between two keyframes, and another
      MKV and another MP4 had 1 s. Without the graphs, 206 outputs were wrong. With the older FFmpeg, the rule
      refused these 206 jobs, and 194 of the 264 others. When it did not count the 12 s in front of the point of
      a seek, 48 of the wrong ones ran.
    - **A clock that goes back.** The audio had 48000 Hz for 7 s. Then its clock went back to zero, and 4 s
      later the rate changed to 44100 Hz. In 20 jobs, the last piece ended in front of the end of the first 7 s.
      Without the graphs, these outputs were right, and the rule refused none. In 4 jobs, the piece ended behind
      it. These outputs were 6 s too long, and the rule refused all 4.
    - **Random pieces.** A script made 264 sources of 2 to 6 parts, with random lengths, rates, channels and
      gaps. Many parts were shorter than 1 s, and in 31 sources some parts overlapped. The sources had AAC, MP2
      or MP3, in MPEG-TS or FLV, with up to 0.64 s of audio in a packet. There were 2,640 jobs, with one or two
      random pieces each. With the graphs, 2,549 outputs were right. In the other 91, the list did not see a
      part of less than 1 s in another rate, in or beside a piece. With the older FFmpeg, the rule refused 1,061
      jobs, and 87 of them were right without the graphs. Of the others, 1,029 were right. The last 550 were
      wrong, or FFmpeg ended with an error, for a reason that the consequences name. Another 44 sources had AC-3
      or MP2 in MKV or MP4, with 440 jobs. With the graphs, 438 outputs were right. The other 2 had such a short
      part. With the older FFmpeg, the rule refused 175 jobs, and 20 of them were right without the graphs. Of
      the others, 204 were right.
    - **Old audio in another rate than the probe.** FFmpeg converts such audio to the rate of the probe, and its
      resampler holds some samples back. With each pair of 15 rates from 7350 Hz to 192000 Hz, it placed a frame
      15.1 to 16.9 samples of the lower rate earlier. For 8000 Hz, that is 2 ms. In 34 sources, the audio in
      front of the last change had another rate than the start of the file. The change lay behind a gap, at the
      end of this audio, or up to 61 ms in front of this end. In 1,466 measurements, a point lay near an edge of
      the last old frame or of the first new one. Without the graphs, 690 outputs were wrong. With the older
      FFmpeg, the rule refused these 690, and 46 of the 776 others.
    - **Timestamps that do not go at the rate.** In 19 sources, the audio in front of the change also had
      another rate than the probe. Its timestamps went up to 4 % too fast or too slowly, or one of 25 frames was
      lost. In two of the sources, each second was a recording of its own, and it ended behind the start of the
      next one. In 486 measurements, a point lay near an edge of the last old frame. Without the graphs, 208
      outputs were wrong. With the older FFmpeg, the rule refused these 208, and 102 of the 278 others. In 52 of
      these 102, the audio overlapped itself, and the piece ended near the start of the last old frame. In 15,
      frames were lost. In the last 35, the timestamps went too slowly, and the piece started up to 11 ms behind
      the old audio. In 6 more sources, the audio in front of the change had the rate of the probe. Its
      timestamps went up to 5 % too fast or up to 4 % too slowly. Of 102 outputs, 39 were wrong. The rule
      refused these 39, and 32 of the 63 others.
    - **Rates that are not usual.** In 5 sources, the old audio was FLAC at 40000 Hz, 46200 Hz or 47000 Hz. In 4
      more, it was AAC at 7350 Hz. In 3 more, it had a usual rate, and its timestamps went about 4.5 % too fast
      or too slowly. Of 234 measurements near an edge of the last old frame, 95 were wrong. With the older
      FFmpeg, the rule refused 94 of them, and 34 of the 139 others. The last one was 0.6 ms too long. Its rate
      was 46200 Hz, and its timestamps went 3 % too fast. With the nearest usual rate in place of the lowest
      one, 15 of the wrong ones ran.
    - **Audio that seems to fit.** In 10 sources, audio in the rate of the probe came first. The old audio
      followed it, in a rate near to that one, for example 7820 Hz behind 8000 Hz. Or its timestamps went about
      4.5 % too fast or too slowly, so that it seemed to have the rate of the probe. In 4 more sources, it had
      that rate. Of 272 measurements near an edge of the last old frame, 108 were wrong. With the older FFmpeg,
      the rule refused these 108, and 37 of the 164 others. With the rate of the probe for such audio, 14 of the
      wrong ones ran. They were up to 6 ms too long at an In point, and up to 4 s at an Out point.
    - **Lost frames shortly in front of a change.** In 18 sources, the old audio had the rate of the probe, and
      it lost 0.1 s to 0.64 s in its last 2 s. Audio with other channels followed behind a gap of 8 s. With the
      older FFmpeg, the rule refused the 18 measurements that started in the last old frame, and these were
      wrong. It also refused 111 of the 270 others. They started up to 30 ms behind the old audio at 48000 Hz,
      and up to 0.18 s behind it at 8000 Hz.
    - **Lost frames in front of a change of the rate alone.** In 5 sources, the old audio had another rate than
      the probe, and it lost one frame in each 1.2 s to 7.7 s. With the older FFmpeg, the rule refused the
      measurements of three of them. In the other two, a frame of 43 ms was lost in each 1.7 s, or one of 128 ms
      in each 3.2 s. These measurements ran, and their outputs were 4 s to 8 s too long.
    - **Random points near a change.** A script made 176 more sources of 3 to 5 parts, with random lengths,
      rates, channels, gaps and overlaps. In 4,847 measurements, a point lay up to 20 ms from an edge of the
      last frame in front of a change. Without the graphs, 2,676 outputs were wrong. The rule counted each of
      these when it used the real rate of each part. With the older FFmpeg and the rates of the list, it refused
      2,190 of them, and 710 of the 2,171 others. The other 486 ran. In 482 of these, the rate changed beside a
      part of less than about 4 s. In the last 4, the slice of an FLV held only 2 s of the old audio.
    - **MPEG audio.** Only the rate changed, behind a gap of 8 s. One piece started in the gap or in the first
      new frame. In MP2 and MP3, 19 of 36 outputs were 2 ms to 0.11 s too long. In AAC, AC-3, E-AC-3 and DTS,
      all 48 were right. When the piece ended in the gap, all outputs in MP2 and MP3 were right. The source code
      of 5.0, 6.1 and 7.0 sets the rate of the decoder behind the decode of a frame too.
    - **The first frame of another rate in MPEG audio.** With the graphs, this frame still has the old rate. So
      its samples last too long or too short. The audio behind it then has another place, up to the next gap of
      more than 0.1 s (ADR 014). It comes later when the rate rises, and earlier when it falls. In MP2, that was
      2 ms from 44100 Hz to 48000 Hz, and 12 ms between 32000 Hz and 48000 Hz. In MP3, it was 27 ms from
      22050 Hz to 44100 Hz, and 13 ms back. When the rate rose, an export without video was longer by this time.
      A measurement and an export with video kept their length.
    - **Whole milliseconds.** In 12 FLV files, a piece ended at the start of the last old frame. Of these
      outputs, 6 were wrong. When the piece ended 1 ms or 2 ms earlier, all 24 were right. In 120 other files,
      the audio had 44100 Hz, and its layout changed behind a gap of 1 s. These were MKV files with AC-3, MP2 or
      MP3, and FLV files with AAC or MP3. A piece started at one of the four whole milliseconds around the end
      of the last old frame. FFmpeg ended this frame up to 0.5 ms earlier or later than the list. Without the
      graphs, 213 of 480 measurements were too long, by up to 2.2 ms. With the older FFmpeg, the rule refused
      these 213, and 51 others. In 6 of the files, the place of this frame differed by up to 2 samples between
      two seeks.
    - **The time base of the audio.** In 30 MP4 files, one unit of the times of the pictures was 1/90000 s to
      1/30 s. One unit of the times of the audio was one sample. In 240 measurements, a point lay at one of the
      four ticks of the pictures around an edge of the last old frame. Without the graphs, 106 outputs were
      wrong. With the older FFmpeg, the rule refused these 106, and 40 others. In these 40, the piece ended less
      than 17 samples in front of this frame.

## Decision

### The list of the formats

The read of the audio gaps (ADR 096) decodes the audio that the export decodes. It now also asks for more facts
about each frame. These are its sample format, its channels, its layout and its byte position. From these,
QuipClip makes a second result, the **list of the formats**. It holds the changes of the format in each range
of the read. The list takes each frame that ffprobe reports for a range, also a frame in front of its start. A
frame without a timestamp starts where the frame in front of it ends, as for the gaps.

**A change of the sample format, the channels or the layout** shows at one frame. There, a value is not the
last known value in front of it. An unknown value makes no change.

**A change of the sample rate** shows only in the times, because ffprobe does not report the rate of a frame:

- A frame has a **time of its own** when ffprobe gives it a timestamp and a byte position. The timestamp of
  another frame is a calculated one (measurement 5).
- A **step** is the time from a frame with a time of its own to the next such frame. The frames of the step are
  the first of the two and those between them. The samples of the step are the samples of these frames.
- A step that lasts more than 0.7 s longer than its samples, at the rate of the probe, is a **gap**. MPEG-TS
  must have a timestamp at least each 0.7 s. So another rate alone does not make a gap. A step that goes back by
  more than 0.5 s is a **jump**.
- Steps that follow each other make a **row**. A gap or a jump ends the row in front of it, and belongs to no
  row. So does a step in which the sample format, the channels or the layout change, or at whose end they
  change. The end of a range or of a slice also ends a row. A step that is shorter than its samples does not end
  it. Behind a change to a higher rate, packets with many frames give such steps (measurement 6).
- The steps of a row make a **block** as soon as they last 1 s and are 3 or more. The next block starts in the
  middle of this one, behind the first half of its steps (rounded down). So a short part in another rate fills
  most of one block. When steps at the end of the row are in no block, they make a last block. It also takes
  steps in front of them, until it lasts 1 s and has 3 steps. A row that is too short for this is one block.
  Such a block counts when it lasts 0.25 s and has 4 or more steps.
- The **ratio** of a block is its time divided by the time of its samples at the rate of the probe. The ratio of
  a step is the same for the step. A block does **not fit** the rate of the probe when two things are true. Its
  ratio is more than 3 % away from 1, and the median ratio of its steps is more than 4 % away, to the same side.
- Blocks of one range that follow each other with one rate make a **stretch**. In one kind of stretch, all
  blocks fit the rate of the probe. In the other kind, none fits. The ratio of each block then differs from that
  of the first block by at most 3 % of the ratio of the first block. A stretch lasts as long as its steps
  together. A step that several blocks hold counts once, for the first of these blocks. A gap inside a stretch
  does not count.
- Two stretches of one range that follow each other are a change. A gap can lie between them.
- The gaps and the jumps divide the audio of a range into parts. The frames of a gap or a jump belong to the
  part in front of it. A part without a block has an **unknown rate** when the range has a gap or a jump. An
  example is a range that starts in a long gap. A seek there can give the last frame in front of the gap first
  (measurement 18).

A frame has a **place**, and that is its step. A calculated time does not say where in the step the frame lies.
In a gap or a jump, the place ends 0.7 s behind the start of the step. It ends with the samples of the step when
they last longer. The last frames of a range have no complete step, and their place ends in the same way.

A change has a place too. The place of a change of the rate starts with the last block of the first stretch. It
ends with the first block of the second one. The change can be in each of these two blocks. The place of each
other change is the start of its frame. When that frame has a calculated time, it is the place of the frame.

The list also says two things about its frames together:

- One of them has a calculated time, or none has.
- Which known sample formats they have.

The list compares the frames with each other, and not with the probe. So a stream whose channels or layout the
probe does not know shows no change for that reason. A read that holds only one format shows no change either,
also when it is not the format of the probe. This difference alone needs no graph in front (measurements 2 and
12).

The list must fit into memory, so it has the limit of the gaps (ADR 096). The read fails when the list holds
more than 1,000,000 stretches, places of a change at a frame, or places of a layout. Several changes in one step
can have one place. The read also fails when more than 1,000,000 steps wait for a block, because their times do
not go on. The same limit holds for the frames in front of the first timestamp. There, frames that follow each
other with one count of samples count once.

The other results of the read stay as they are: the gaps, the end and the longest frame (ADR 096, ADR 048).
They use each timestamp that ffprobe reports. They count only the frames that reach into a range of ADR 096.
Such a frame ends behind the start of the range, and it starts at or in front of the end of the range. The two
bounds are those of the request to ffprobe. There, the start is one microsecond earlier and the end is one
microsecond later, and then each is rounded to a whole microsecond.

Two details can change. A seek of ffprobe can land in front of its point, and a few frames in front of the range
then counted too. They no longer do. Also, ffprobe now seeks to another point. It can then give the first frame
of the range as a whole, and not a part of it as before. No cut depends on these details, and a decision about a
copy does so only through the longest frame.

### The ranges of the read

The read must see each change near a piece that can reach the graph. So each input of a source gets one range:

- An input starts at the point of its input seek, at the start of its FLV slice, or at the start of the file.
- The range starts 12 s in front of the point of the input seek. FFmpeg can start to decode at a keyframe in
  front of that point (measurement 1). A usual limit is 250 frames between two keyframes, and these last 10.4 s
  at 24 frames in a second. The rest is for the rule of the rate.
- When the 12 s reach the start of the container, the range has no start, as for an input without a seek.
- The export reads nothing in front of an FLV slice. So the range of such an input starts at the point of the
  input seek, as before. ffprobe reads the slice from its start, so the list starts there.
- The range ends 12 s behind the last Out point of the pieces of the input. For a change at the Out point, the
  rule needs the rest of the step that holds the change, and one block behind it. In an MPEG-TS, these last at
  most 2.8 s. But a calculated time can end the range earlier (measurement 6). Behind a change to a rate that is
  12 times higher, such a time can be 8.4 s behind the start of its step.
- Pieces that share an input (ADR 055) are in one range. So the range also covers the audio between them.
- In a Matroska file, all inputs together get one range. It goes from the earliest start to the latest end of
  their ranges. An FLV whose inputs open no slices gets one range in the same way. The read then goes through
  the file once, and it also decodes the audio between the inputs (measurement 15).

The ranges of a source that overlap or touch join, as before. The rules of the list speak of these joined
ranges. A joined range of an FLV takes the earliest slice of its inputs, with the head of that slice.

ffprobe reads each joined range in a run of its own. Before, only the slices of an FLV had such runs, and one
run read all ranges of another source (measurement 15). As for the slices, up to 8 runs work at the same time,
and all runs for one source share its limit. When one run fails, QuipClip also ends the other runs of the
source.

Since ADR 097, the preparation finds the FLV inputs of all sources before it reads the audio of the first one.
The ranges now come from the inputs of the export, and from the result of the checks of their slices. So the
preparation still knows all ranges, and the total of ADR 097, before the first read.

### What the list decides

A **marked part** is the time from the In point to the Out point of a piece. A frame belongs to it when a part
of the place of the frame lies inside (measurement 13). The list answers five questions:

- **The graphs in front** (see below). A source gets them in four cases:
  1. Its list holds a change.
  2. Its list holds audio with an unknown rate. That audio can have another rate than the audio on the other
     side of the gap (measurement 18).
  3. One of its inputs has an open end.
  4. Its codec is AC-3, E-AC-3 or DTS. The list does not show a change of the data for a downmix (measurement
     17).
- **The option against calculated times** (see below). A source gets it when its list holds two things. One is
  a block that does not fit the rate of the probe. The other is a frame with a calculated time.
- **The layout** of the source in the plan. The marked parts can hold another layout than the probe reports, or
  more than one. The plan then takes the widest layout in these parts. That is the one with the most channels.
  Of two with the same count, it is the one that comes first in the file, whatever the order of the pieces is.
  In each other case, the plan takes the layout of the probe, as before. A layout is the name and the count of
  channels together. A value that is not known makes no difference. The rules of ADR 053 then choose among the
  sources, as before.

  Each chain names a layout at its end when two sources have different layouts, as before (ADR 053). It now does
  so too when the marked parts of one source hold more than one layout, in one input or in two. That is also so
  when the export has only one source.

  An export without video with `libmp3lame` is an exception, because this encoder takes only mono and stereo. A
  marked part there can hold another layout than the probe of its source reports. When the chains would then end
  in more than two channels, each chain names `stereo`. FFmpeg then mixes each part alone, and not all parts
  together behind `concat` (measurement 16). The measurement of the loudness runs no encoder, so it has no such
  exception (ADR 061).
- **The copy** (ADR 048). A copied stream declares one format for all of its packets. That is the format of the
  probe, or for an FLV slice the format in its head. So the plan refuses the copy in four cases:
  1. A frame of the marked part has other channels or another layout than the probe reports.
  2. A block that does not fit the rate of the probe reaches into the marked part. The audio beside such a block
     counts too, up to the next block on each side, or to the end of the range. The last packets in front of a
     gap are an example, because they have no complete step.
  3. The place of a change reaches into the marked part.
  4. The head of the FLV slice has another audio configuration than the first one of the file. A head without
     an audio configuration refuses nothing.

  A value that the probe does not know refuses nothing. After a refusal, the plan encodes the audio, as for each
  other refusal, and the reason goes to the log. The switch of the setup step does not change, because only the
  read finds the change.
- **The refusal** of a job that an older FFmpeg cannot do (see below).

An input has an **open end** when both of these are true:

- In its joined range, the steps that start at or behind its last Out point last less than 1 s together. Only a
  step that a block holds counts, and it counts once. The list does not know the rate of another step.
- The audio can go on behind the range. That is so when the audio stream ends behind the range, by the start and
  the length that the probe reports. A stream without a length takes the start and the length of the container.
  When the container has no length either, the audio can go on. The audio of an FLV can always go on, because
  the length of an FLV comes from its metadata (measurement 1).

The audio can then go on much later in another format, and FFmpeg reads on until it finds it (measurement 1).
The read does not look for it, because it could have to read the rest of the file.

A read that failed gives no list and no open end. The job then runs as before, also for these three codecs.

### The graph in front

When a source gets the graphs in front, each input of that source gets one, in each process that filters its
audio:

```
[<n>:<audioStreamIndex>]aformat=f=<sampleFormats>:r=<sourceRate>:cl=<layout><oneFormat>,
     asettb=1/<sourceRate>,apad=pad_len=2:packet_size=1,
     asetpts='if(eq(S,1)*(isnan(PTS)+eq(PTS,PREV_INPTS+1)),<last>,PTS<shift>)',
     aselect='1-eq(samples_n,1)*lt(pts,<last>)'[n<n>]
```

- `<n>` is the number of the input in the command. The graph is the file `n<n>` in the work directory (ADR
  055). The command names it with `-/lavfi n<n>`, behind all inputs and in front of the main graph. `-/lavfi`
  is the short name of `-/filter_complex`.
- In the main graph, `[n<n>]` takes the place of `[<n>:<audioStreamIndex>]aformat=r=<sourceRate>,`. The rest of
  the main graph does not change, but for `<shift>`.
- `<sourceRate>` is the rate that the probe reports.
- `<layout>` is the layout that each chain names at its end. That is the layout of the preset, or the one of the
  plan when the layouts differ (ADR 053). When the chains name none, it is the layout of the source in the plan.
  When that layout is not known, or has no plain name (ADR 053), the graph has no `cl` (measurement 11). FFmpeg
  then converts each later frame to the layout of the first one.
- An export without video with `libmp3lame` is an exception here too, but the measurement of the loudness is
  not. The chains of such an export can end in more than two channels and name no layout. When no piece
  generates silence either, FFmpeg mixes in each chain today. There, `<layout>` is `stereo`, also when the
  layout of the source has no plain name. So the graph in front does this mix, with the data of each part
  (measurement 16).
- `<sampleFormats>` depends on the rate at which the chains of the plan end. The recognition converts to 16000
  Hz behind them, so that rate does not count.
  - When the chains end at the rate of the source, it is `fltp`, whatever the list names.
  - In each other case, it is each sample format that the list names. They stand in the order of their first
    frames, with `|` between them. When the list names none, it is `fltp`.
- `<oneFormat>` is `,aformat=f=flt` when `<sampleFormats>` names two or more formats. In each other case it is
  empty. The first filter then keeps the sample format of each frame, and the main graph still gets one format
  (measurement 16).
- So the graph in front mixes the channels, and it does so as a chain of today. Each part of a piece keeps the
  level that it has today in an export of this part alone. That export has the same file, and its output has the
  same rate and the same layout. A source of one format keeps its samples (measurement 16). Two things can
  change both. One is an encoder that takes fewer channels than the chains end in. The other is another layout
  at the end of the chains than before (see the consequences).
- `asettb` gives the times the unit of the plan. `aformat` keeps the unit of the container when it converts
  nothing.
- `apad` puts two frames of one sample each behind the last audio. `asetpts` gives the second one the time
  `<last>`. That is the largest Out point of the pieces of this input, in ticks of `<sourceRate>`, as the plan
  rounds it. So each `atrim` of the main graph gets a frame at or behind its end, and it ends.
- `asetpts` finds the second frame by its length of one sample and its time. The time is one tick behind the
  start of the frame in front of it. `isnan(PTS)` is for an input without any audio frame. Both frames then have
  no timestamp, and both get `<last>`.
- `aselect` removes each frame of one sample that starts in front of `<last>`. That is the first of the two
  frames, which could make an export without video one sample longer (measurement 4).
- `<shift>` is empty when each piece of the input starts at zero or behind it. A piece can also start in front
  of zero, and FFmpeg removes the audio there between two graphs (measurement 4). Then `<shift>` is
  `+<samples>`. `<samples>` is the count of samples from the earliest In point of the input to zero, as the
  plan rounds this point. `<last>` moves by the same count. The main graph moves the times back with
  `asetpts=PTS-<samples>,` directly behind `[n<n>]`.
- A frame of the source with only one sample loses this sample when it starts in front of `<last>`. It passes
  for the second frame when it also has no timestamp. That is also so when it starts one tick behind the start
  of the frame in front of it. That needs two frames of one sample in a row, or audio that overlaps itself.

A source without these graphs keeps the input part of its chains, byte for byte. The end of its chains depends
on the layouts of all sources in the plan, as before (ADR 053).

The process that filters the audio gets these graphs. That is the audio process of an export with video (ADR
043), and the one process of an export without video. It is also the measurement of the loudness (ADR 061) and
the recognition of speech (ADR 085). The encoder of an export with video reads no audio of a source, so it gets
none. An export that copies its audio filters none, so it gets none either. The waveform and the preview are
outside this change. They handle a change in their own way (ADR 056, ADR 046).

### The option against calculated times

When a source gets this option, each of its inputs has it in front of `-i`, in each process that filters its
audio:

```
-bsf:<audioStreamIndex> setts=ts='if(lt(POS,0),NOPTS,TS)'
```

`<audioStreamIndex>` is the index of the stream that the graph reads. The option of FFmpeg then names this
stream alone (measurement 12).

The packet filter `setts` gets each packet of the stream in front of the decoder. A packet without a byte
position has a calculated time, as in the list. The filter removes that time. The frame then starts where the
frame in front of it ends. A first frame without a time would start at 0, but no read had one (measurement 5).
For each other packet, the filter writes the decoding time to both timestamps. The two are equal for audio, so
these packets do not change. The seek and the start of the container stay as they are.

The option does not depend on the graphs in front. An example is a piece in AAC far behind a change. Its read
finds a block that does not fit and a calculated time, but no change and no open end. The source then gets the
option and no graph in front. A source gets no option when its list has no block that does not fit, or no
calculated time. The reason is that the option can move the sound by one sample (measurement 12).

The option moves the audio to its real place, but the gaps come from the calculated times. So the audio in front
of a gap can end behind the end that the read gives, by less than 0.7 s (measurement 14). In a source with the
option, a cut of ADR 096 thus starts 1 s behind that end, in place of 0.25 s. For a gap that starts at an In
point, it starts 1 s behind that point. When such a cut has no length, the gap is no long gap, as in ADR 096.

### FFmpeg before version 7.1

An older FFmpeg cannot feed one graph from another. When a command needs the graphs in front or the option
against calculated times, QuipClip asks the installed FFmpeg. It runs one small command, as it does for the
option of the graph file (ADR 055). The command has the option and a graph in front with all its filters, also
the second `aformat`. An exit that is not 0 means that FFmpeg cannot do it. QuipClip keeps a positive answer for
each FFmpeg binary, in the same way. An export that copies its audio does not ask this.

When FFmpeg cannot do it, the job fails with `audioFormatChangeUnsupported` in one case. That is a change that
FFmpeg reads after it wrote audio. The frames in front of the change, in the order of the file, show whether
that is so (measurement 18):

- **The input of the first piece.** FFmpeg wrote audio when one of these frames ends behind the In point of that
  piece. Each other change does no harm (measurement 1).
- **Each other input.** FFmpeg wrote the first piece before. So the change counts when it lies behind the start
  of the input, or when one of these frames ends behind that start. An input seek can land on a keyframe in
  front of its point (measurement 1). So such an input starts 12 s in front of this point here, as its range
  does. An FLV slice starts 1 ms behind its keyframe here, because the times of an FLV are whole milliseconds.
- **The end of an input.** FFmpeg reads an input up to the first frame that starts at or behind its last Out
  point. So the change counts only when none of these frames starts at or behind that point.

For a change of the rate, only the stretches of 3 s or more count here. The change is then between two of them
that follow each other. Two of them are no change when both fit the rate of the probe. They are also none when
neither fits, and the first blocks of the two have one rate. The 3 % are then those of the earlier block. So a
short false sign fails no job (measurement 6).

The second stretch can start a new row, for example behind a gap. The change is then at the first frame of that
stretch. In each other case, its place goes from the last block of the first stretch to the first block of the
second one.

Other audio can lie between the two stretches. It is a row without a block, for example a few packets between
two gaps, or it is a shorter stretch. The change can then be at each point from the start of that audio on. So
the place of the change starts there. That is the first frame of this audio when it starts a row. In each other
case, it is the last block of the first stretch.

For such a change, the first two rules above use the latest point of that place, and the third one uses the
earliest point. So the rules cover each point of the place. They can also refuse a job that none of these points
would make wrong. A change at a frame with a calculated time has the place of that frame, and the same is true
for it.

The end of a frame comes from its samples and their rate. FFmpeg uses the rate that the codec names, and the
list does not hold that rate. So it takes the later one of two ends. The first one uses the rate of the last
stretch. The second one uses the rate of the probe. The list knows the last stretch only up to the last block in
front of the frame. Without such a block, only the second end counts.

A stretch can hold two rates that are near to each other, for example 48000 Hz and later 46200 Hz. So the list
measures the rate twice: with all samples of the stretch and their time, and with its last block alone. The
lower one of the two is the measured rate.

The second end does not count when the audio surely has a higher rate than the probe. For this, the stretch must
not fit the rate of the probe, and it must have 3 s or more there. The row of the frame must also have a block.
When the stretch does not fit, but one of the last two is not so, a third end counts too. It is the end of the
place of the frame (measurement 18).

The timestamps can go a little faster or more slowly than the samples, for example behind lost frames. The end
of a frame must not come out too early here, and a lower rate gives a later end. So the rate of a stretch is the
lowest usual rate that is at most 5 % below the measured one. When there is none, it is the measured one. The
usual rates are 7.35, 8, 11.025, 12, 16, 22.05, 24, 32, 44.1, 48, 64, 88.2, 96, 176.4 and 192 kHz. When the
audio has one of these rates and its timestamps go at it, the rule gives that rate.

QuipClip compares these times in samples of the source, as the plan rounds an In or an Out point. The times of
ffprobe are in whole microseconds. So a frame that ends exactly at the In point can seem to end behind it
(measurement 18). For about 1 % of the times of 44100 Hz audio in an MPEG-TS, this rounding gives the sample
beside the right one.

Three facts of FFmpeg also move these points a little (measurement 18):

- The decoder of MP1, MP2 and MP3 gives the first frame of another rate the rate of the frame in front of it. So
  FFmpeg builds the graph again one frame later. For a change of the rate at the first frame of a row, this
  frame is then also in front of the change. It lasts as long as its samples at the old rate.
- FFmpeg converts audio in another rate to the rate of the probe. The resampler then places a frame 15 to 17
  samples earlier, in samples of the lower one of the two rates. Audio that fits the rate of the probe can have
  another rate too, for example 46200 Hz beside 48000 Hz. So each frame starts 17 of these samples earlier here.
  The end at the rate of the stretch comes 15 of them earlier. The end at the rate of the probe comes as it is,
  because FFmpeg then converts nothing.
- The times of an FLV and of a Matroska file are whole milliseconds, so they are less exact than the samples.
  FFmpeg then moves a frame to the end of the frame in front of it, by up to 0.5 ms to each side. How far
  depends on the first frame that it decodes, and the list does not know that frame. So for the last Out point,
  a frame starts 0.5 ms earlier here. For the In point of the first piece, it ends 0.5 ms later.

The last rule holds for each source in which one unit of the time base of the audio is longer than a sample.
The time there is a half of that unit, and a half of a sample for the rounding of FFmpeg. The pictures can have
another time base, for example in an MP4. That one does not count.

The read of a range can start shortly in front of such a change. So one more case counts. The first stretch of
3 s or more in a range does not fit the rate of the probe. In front of it, the range has a shorter stretch that
fits, or audio with an unknown rate. The file starts with the rate of the probe, so this audio probably has that
rate too. The change is then between this audio and the first stretch of 3 s or more. Other audio can lie
between these two as well.

The message says that the format of the audio changes in or near the marked parts, and that this needs FFmpeg
7.1 or later. The user can update FFmpeg, or export only the video. Settings can download a newer FFmpeg. The
message of a recognition speaks of the audio of the video, because its user marks no part (ADR 091). A wrong
output without a message is worse than a refusal.

In each other case the job runs without the graphs in front and without the option. It keeps the layout and the
cuts of the plan. The place of a cut only decides which filter makes a part of the silence, so the sound is the
same (measurement 14).

With an FFmpeg before version 7.1, such a job is right for a source in AC-3, E-AC-3 or DTS whose list holds no
change. This FFmpeg does not build the graph again when only the data for a downmix change (measurement 17). A
later FFmpeg can fail the small command too, when its build has no `setts`. A change of these data then still
gives a wrong output, as before.

The read of the gaps needs ffprobe 5.0 or later, as before. An older one has another name for the time of a
frame, so the read fails. Then the list is absent too, and the job runs as before.

### The heads of an FLV

- Each input of an FLV source gets the head of its own slice. It holds the configurations in force at the start
  of that slice, as the head of a window of the preview does (ADR 046). A configuration can also follow this
  start, in front of the first frame of its kind. The head takes that one too.
- To find it, the reader reads on from the start of the slice, until it has a frame of each stream of the probe.
  It reads at most 64 tags. In the first 4 MiB of the file, it reads at most 4,096 tags, as the read of the file
  head does.
- For all slices of a source together, the reader reads no further tag after 10 s. That can happen on a slow
  share, when the audio is absent for a long time. The head of a slice then holds the configurations in force at
  its start, and those that the reader found up to there. The check below looks at it as at each other slice.
- The reader does this for all slices of the source first, in the order of their starts in the file. Each
  configuration that it passes goes into its table, because a later slice can need it. Then the reader makes all
  heads from one state of this table. So the order of the pieces does not count. A configuration that the
  preview finds in the meantime is in each head behind it, or in none.
- Inputs of one source share one file in the work directory when their heads hold the same configurations. That
  is the same kinds in the same order, with the same data. The time of a configuration does not count, because a
  recorder can write the same one again after a reconnect. The file is the head of the earliest of these slices.
- The head of the earliest slice of a source keeps the name `h<k>.flv`. `<k>` is the index of the source in the
  plan (ADR 055). Each other head of the export gets the next free number, from the number of sources on. So a
  source without a change keeps the slices and the command that it has today, byte for byte. A source that the
  check of ADR 046 refused has no slices today. It can get them now, by the rules below.
- The command names, for each input, the head of that input. The read of the audio gaps opens one slice for
  each group of ranges that join (ADR 096). It takes the earliest slice of the group, with the head of that
  slice.
- The export no longer refuses the slices of a file with a known change. The order of the streams in each head
  must be the order of the probe.

The reader knows a change only when some read passed its tag. So the export still decodes the start of each
slice with ffprobe (ADR 046). These rules of the check change:

1. The check compares the times of the audio frames with the sample rate that ffprobe reports for the slice. It
   does not use the rate of the file. It no longer compares the channels.
2. When the check refuses a slice, the reader scans tag headers. It scans the file in front of each slice that
   the export opens, from the last configurations that it knows there. The codec of a stream can have its
   configuration in a tag, as AAC and H.264 have. When the reader knows no such tag in front of the slice, the
   scan starts at the first frame of the file. The scan skips the parts that an earlier read passed (ADR 046).
   The reader then knows the configurations in force at each slice, and QuipClip writes the heads again.
3. The scan is complete only when no part in front of the last slice is left. A damaged tag, a failed read or
   the limit can stop it earlier. It takes no tag behind the last complete one of the revision, and it reads no
   byte behind the size of the revision (ADR 058).
4. After a complete scan, a second check looks at two kinds of slices. The first check did not accept them, or
   their head now holds other configurations. The second check asks for two things. The first picture must
   decode at the picture size of the probe. When the job reads the audio of the source, the slice must have an
   audio stream with the index of the probe. It needs no audio frame. So a harmless reason, such as a jitter, no
   longer costs the slices. (Changed on 2026-12-25, ADR 101: in an export, the picture can have each size here.)
5. The export keeps the input seek, as before, in three cases. The first check runs out of its time, the scan
   is not complete, or the second check does not accept a slice.

The scan can read the whole file. Each source has one limit for its scan, the same as for its read of the audio
gaps. That is 30 s, and 1 s more for each started 10 MB of the file. What the scan uses above the 30 s comes
from the 12 hours that it shares with those reads. The limit of the preparation does not count the time of the
scan (ADR 096). Both checks share one limit of 30 s, as the one check did, and this limit does not count the
scan. A Stop ends the scan. The reader keeps the configurations that the scan found in its table, also those of
a scan that stopped earlier. So a later export finds them there.

Export Frame (ADR 069) also takes the head in force at its slice, so a known change no longer fails it. It runs
no scan, because it does not read the whole file. When its check refuses the slice, it fails, as before.

### An export opens at most 83 inputs

`MAX_EXPORT_INPUTS` falls from 85 to 83, because the graphs in front need space in the command (measurement
10). So an export joins pieces of at most 83 sources, and pieces that need at most 83 runs (ADR 055). Up to 83
pieces get one input each.

A preparation then ends after less than 18 hours. The reads and the scans share 12 hours. Each source adds 240
s: 180 s for the steps, 30 s for the read and 30 s for the scan. That is still before the 24 hours after which
another QuipClip process removes its work directory. (Changed on 2026-12-25, ADR 101: the read of the pictures
shares the 12 hours, and each source adds 30 s more. A preparation then ends after less than 19 hours.)
(Changed on 2026-12-25, ADR 102: with three more reads, each source adds 90 s more. A preparation then ends after
less than 21 hours.)

## Rejected alternatives

- **A graph in front for each source.** An export without a change would then need FFmpeg 7.1, or it would have
  another command from that version on. Only version 9.1 was measured. A fault of another version would then
  reach each export, and not only those with a change.
- **A cut of the piece at the change, with one input for each part.** The place of a change of the rate is
  known to about 1 s only. A cut in the wrong place loses audio or doubles it.
- **The rate of each frame from `ashowinfo`.** This filter of FFmpeg reports it. But the gaps come from ffprobe
  (ADR 014 measurement 28, ADR 096). So this needs a second read of the audio, which doubles the time, or new
  measurements for each rule of the gaps.
- **`-reinit_filter 0`.** FFmpeg then keeps the graph, and the graph gets frames of a format that it was not
  built for.
- **A decoder of FFmpeg that reads the output of an encoder (`-dec`).** It also separates two graphs, but it
  needs more bytes for each input than the budget has.
- **One graph in front for all inputs.** A change in one input would build it again for all of them.
- **An endless `apad` in the graph in front.** FFmpeg 7.1 does not slow such a graph down, so its frames could
  fill the memory.
- **The widest layout in the graph in front.** FFmpeg then mixes a narrow part twice: to this layout, and from
  it to the layout of the output. That changes the level of the part (measurement 16).
- **The time `<last>` for each frame of one sample.** `aselect` is then not necessary. But a frame of the source
  with one sample then ends the piece, and all audio behind it is lost.
- **An exact end for an export without video.** `aselect` is then not necessary either. But the end also cuts
  audio that overlaps itself (ADR 043 measurement 5), so a source of one format would not keep its samples.
- **Stereo in each graph in front for `libmp3lame`.** FFmpeg can mix all parts together behind `concat`. A
  source of one format beside another one would then get another level than today, and another stereo
  separation.
- **The data for a downmix from ffprobe.** ffprobe 9.1 reports the levels of AC-3 and E-AC-3. It does not report
  the matrix of DTS, only that a frame has one. ffprobe 8.0 reports only that a frame has such data. And ffprobe
  5.0 and older refuse a request that names the side data of a frame. The read of each source would then fail.
  The codec says enough.
- **A second read in front of a gap.** When a range starts in a gap, one more read could find the rate in front
  of that gap. That is one more run of ffprobe for the range. The graph in front costs almost nothing.
- **A failed job for each unknown rate, with an older FFmpeg.** Many recordings have a gap, and their audio
  mostly goes on in the same format.
- **The exact end of the audio in front of a change, with an older FFmpeg.** The list could move each frame as
  FFmpeg does. But FFmpeg starts at another frame than the read of the list. So the place of one frame differed
  by up to 2 samples between two seeks (measurement 18).
- **The nearest usual rate for the audio in front of a change, with an older FFmpeg.** It is a guess. When it is
  too high, the end of this audio comes out too early, and a wrong job runs (measurement 18).
- **The rate of the probe for the audio in front of a change that fits it, with an older FFmpeg.** Audio in
  another rate can fit too, by up to 4 %. Then wrong jobs ran, as with the nearest usual rate (measurement 18).
- **One sample format in the graph in front.** For a source with two or more, a part can then be up to 10.7 dB
  louder than today (measurement 16).
- **A smaller limit for the gaps that the main graph fills.** It could also fill the samples that a change of
  the rate loses (measurement 4). But then a jitter of the timestamps would cut the audio in many places.
- **To run the job, look for "Reconfiguring" in the log of FFmpeg, and run it again.** The user would wait for
  two runs.
- **`-fflags +nofillin` for the read.** ffprobe then reports only the timestamps of the file. But the gaps need
  the calculated ones, and an AVI file then has no timestamp at all.
- **`-fflags +nofillin` for the inputs of a job.** It also removes the calculated times, with the same results.
  But the container then has no start time, so a seek can mean another place in the file.
- **A read of the first audio behind an open end.** It can have to read the rest of the file. The graph in front
  costs almost nothing.
- **A slice for a part with another picture size.** `concat` refuses pictures of two sizes, and FFmpeg builds
  the graph of the video again in the same way. The video then needs a graph in front too. That is separate
  work. (Changed on 2026-12-25: ADR 101 does it, with an option of the input in place of a graph in front.)
- **A scan of all tags before each export of an FLV.** The check needs one short read for each slice. The scan
  reads the file from the last known configuration to the last slice.

## Consequences

- An export, a measurement and a recognition keep the audio in place across a change of its format. An FLV
  piece behind a change gets the right audio, and the right picture when the picture size is the same. An
  MPEG-TS piece behind a change of the rate gets the right audio too.
- A piece whose audio changes needs FFmpeg 7.1 or later. Before, it ran with an older FFmpeg and gave a wrong
  output.
- With an older FFmpeg, a job can still run and give a wrong output, as before (measurement 18):
  - A gap holds the last Out point and goes on behind the range, and the audio behind this gap has another
    format.
  - Only the rate changes, and the read has less than about 4 s of audio on one side of the change. The read of
    an FLV slice starts about 5 s in front of the In point. So there, a gap of 1 s or more in front of this
    point is enough. In MP1, MP2 and MP3, this can also occur when the layout changes too. FFmpeg then builds
    the graph again twice, and the second time is one frame later.
  - Only the rate changes, and the audio on one side of the change loses a frame every few seconds. When one
    frame lasts about 30 ms or more, the list can have no stretch of 3 s there.
  - Only the rate changes, less than about 1 s from a gap. The piece starts or ends in the short part between
    the two, or in the gap. The list can then put the change at the gap. A hole of less than 0.7 s beside the
    change can have the same effect.
  - A part lasts less than about 1.6 s, and it has another rate than the audio in front of it. The list can then
    put the last frame of this part in the wrong place. That matters for a piece that starts in this frame, or
    that ends up to 2 ms in front of it.
  - A packet holds several frames, and their rate is not that of the probe. Without the option, the sound can
    be up to 0.2 s from its place. The rule can also refuse a job that ends in the last such packet, although
    the output has the right length.
  - The timestamps of the audio in front of a change go about 5 % or more too fast. Or they go a little too
    fast, and the audio has a rate that is not usual. Or this audio overlaps itself in its last second, and it
    follows audio in a near rate. The output is then some milliseconds too long. When these timestamps go too
    slowly, or when frames are lost, a right job can be refused. Its first piece then starts some milliseconds
    behind this audio. When the frames are lost in its last 2 s, that can be up to about 0.2 s.
  - A point lies one sample from an edge of the last frame in front of a change. The time of ffprobe for this
    frame gives the sample beside the right one. This can also refuse a right job.
  - A change is in front of the first In point. A later piece near the start of the file can then lose up to
    three frames of its audio. In a job with two or more inputs, FFmpeg can also end with an error.
- The place of a change of the rate is known to two blocks only. So a copy that ends or starts within about 1 s
  of such a change is refused, and its audio is encoded. With many frames in a packet, that can be 2 s. With an
  older FFmpeg, such a change fails the job too, although it does no harm there. That is so when the two blocks
  are in one row. The change is then up to that time behind the last Out point or in front of the first In
  point.
- With the channel setting Source, the plan now takes the widest known layout in the marked parts of each
  source. When these parts give no known layout, it takes the layout of the probe. That is different from before
  when a marked part holds another layout than the probe of its source reports. The layout of the output can
  then be another one too:
  - The output can have more or fewer channels than before. Each piece can have another level or another stereo
    separation, also a piece of another source of one format. A mix can also leave out the sound of a channel,
    such as the low-frequency channel, although the count of channels stays the same.
  - The encoder can refuse the new layout, or the bitrate of the preset for it. The export then fails, although
    it worked before. For example, `libopus` refuses `5.1(side)`, and it refuses 320 kbps for mono. It also did
    so before for a source with this audio from its start.
  - A piece can start or end within 0.7 s of audio with another layout. It can then get the wider one of the
    two. The output can then have more channels than the audio of the piece.
  - The dialog of the export still shows the channels that the probes report.
- Audio that overlaps itself still makes an export without video longer by the overlap (ADR 043 measurement 5).
- Each source in AC-3, E-AC-3 or DTS gets the graphs in front. The samples are the same (measurement 17). A
  later FFmpeg can write data for a downmix for another codec too. QuipClip must then name that codec.
- An encoder can take fewer channels than the chains end in. `libmp3lame` takes only mono and stereo. `alac`,
  `aac_at` and `libfdk_aac` do not take `2.1` and `3.1`, and the first two do not take `7.1`. An encoder whose
  name the user typed can take fewer channels too, for example `mp2`. QuipClip has rules only for `libmp3lame`.
  With video, when a piece reads an audio stream, FFmpeg mixes in the process of the encoder, from the WAV of
  the audio process (ADR 043). Without video, it mixes in the main graph (measurement 16):
  - FFmpeg can mix all parts together behind `concat`. It then uses the data for a downmix of the first piece
    for all parts. So the order of the pieces can decide the level of a part, as before.
  - These data can change in the 5 s in front of the In point of the first piece. Before, that mix used the data
    at the In point. Now it uses the ones from before the change.
  - So when the audio of one source changes, the output of such an encoder can have more or fewer channels than
    before. Each piece can have another level or another stereo separation, also a piece of another source of
    one format. In the measured exports with `libmp3lame`, the level changed by up to 7.7 dB.
- When a change comes while the audio has another rate than the probe, the audio behind it comes a little
  earlier. That is 0.36 ms for 44100 Hz, and 2 ms for 8000 Hz. In a piece with many changes, these times add up,
  to about 0.1 s at most (measurement 4).
- A false sign gives a source the graphs in front, and the samples are the same. In an MPEG-TS it can also give
  the option against calculated times, which can move the sound of a piece by one sample. It can also refuse a
  copy. The audio is then encoded, with the gain of the preset. Timestamps with much jitter can give a false
  sign (measurement 6).
- With an older FFmpeg, a false sign that lasts can fail a job whose audio has one format. That needs a fault
  of the timestamps that goes on for 3 s or more, for example jitter together with lost frames.
- With an older FFmpeg, a job can also fail in nine cases that would give a right output:
  - An input starts in a gap, and the audio on its two sides has one rate that is not the rate of the probe. The
    read of the input has only a few packets in front of the gap, so their rate is unknown.
  - An input starts in a gap, and the audio behind it has another format. But the seek of FFmpeg lands behind
    the audio in front of the gap.
  - The first piece starts in a gap in front of a change, less than 0.7 s behind the last packet. The audio in
    front of the gap does not fit the rate of the probe, and the list is not sure of its rate. For example, this
    audio lasts less than 3.5 s. So the list is not sure of its end.
  - Other audio lies between two rates, and a piece starts or ends in it, beside it or in a gap next to it. The
    list does not know which of the two rates it has. This audio can also be the start of the new part. That
    is so when a hole of less than 0.7 s follows it, or when the new part overlaps the old one.
  - A later piece has an input seek, and the change lies up to 12 s in front of the point of this seek. FFmpeg
    can land behind the change, as it does in most MPEG-TS files. These 12 s count from the estimated end of the
    old audio. That end can be some hundredths of a second too late.
  - A later piece has an FLV slice that starts at the change. The old audio can end some milliseconds behind
    this point. The list also knows the place of a change of the rate to two blocks only.
  - The times of the audio are less exact than its samples, as in an FLV or a Matroska file. The first piece
    starts up to 0.5 ms behind the audio in front of a change. Or a piece ends up to 0.5 ms in front of the last
    frame of this audio. When FFmpeg converts this audio to the rate of the probe, the two edges are also known
    to 2 samples only.
  - A piece ends up to 17 samples in front of the last frame of the audio in front of a change. For 48000 Hz,
    that is 0.35 ms. The list does not know whether FFmpeg converts this audio to another rate.
  - The audio of a piece overlaps itself, and the piece ends in the last frame in front of a change. FFmpeg can
    then fill the piece before it reads the change.
- In MP1, MP2 and MP3, the first frame behind a change of the rate still gets the old rate. So the audio behind
  it is up to 27 ms from its place, up to the next gap. When the rate rises, an export without video is longer
  by this time (measurement 18).
- A source also gets the graphs in front when a range holds only a few packets on one side of a gap. The samples
  are the same (measurement 4).
- An FLV piece that ends less than 1 s in front of the last audio of its file gets the graph in front. The
  samples are the same (measurement 4).
- A change of the rate alone can stay unseen when the read holds less than about 1 s of audio in the other rate.
  With 0.64 s of audio in a packet, that is about 1.5 s. The ranges are longer than the pieces. So this happens
  only in a very short part, next to a gap, or near an end of the audio or of an FLV slice. It can also happen
  in a file with more than 0.7 s between two timestamps. Lost frames, much jitter, or timestamps that go more
  than 1 % too fast can hide a change too. So can frames of about 5 ms or less when the timestamps are whole
  milliseconds (measurement 6).
- A part in another rate can also lie between two gaps or two changes of the layout. The rule then needs three
  complete steps inside the part, or four when they last less than 1 s. With 0.64 s of audio in a packet, a part
  of up to 2.5 s can stay unseen. Then the output is wrong, as before (measurement 6).
- A change more than 12 s in front of the seek point stays unseen when FFmpeg starts to decode in front of it.
  That needs an MKV or MP4 file with more than 12 s between two keyframes.
- A Matroska file can hold several frames in one block, and the times of its other frames can be calculated ones
  too. No such file with a change of the rate was measured.
- The read decodes up to 24 s more audio for each input. An input that several pieces share is read from its
  start to its last Out point, as the export reads it. Before, the read left out the parts between the pieces.
- In a Matroska file, and in an FLV without slices, the read also decodes all audio between the inputs. For 3 h
  of audio, that is about 2 s to 19 s more, and 45 s for TrueHD. A change of the format there gives the source
  the graphs in front too.
- In an MP4 with fragments and without an index, each range costs one more read of all heads of the fragments.
  On a slow share, the read of many ranges takes longer than before (measurement 15).
- The pictures of an FLV piece behind a change of the picture size stay damaged, as before. Such a source keeps
  the input seek, so its audio behind a change can be wrong too. This is also so for the other sources that
  keep it. Their path holds `|`, their timestamps decrease, or their streams have another order. (Changed on
  2026-12-25, ADR 101: an FLV with a change of the picture size gets its slices, and its pictures are right.)
- When no read saw a change from stereo to mono alone, an FLV piece behind it has sound in the left channel
  only. That is as before (measurement 7). When no read saw a change of the colors alone, the pictures of an
  FLV piece behind it have wrong colors. That is as before too (measurement 3).
- The scan can add minutes to the preparation of a large FLV on a slow share. It runs only after a check that
  refused a slice. The interface shows no progress for it (ADR 097).
- An export that needs 84 or 85 inputs no longer works. That is an export with so many sources, or with so many
  pieces that overlap or run backwards. Each other export with more than 83 pieces still works, but it can have
  other inputs. 84 or 85 pieces now share inputs. With more pieces, fewer inputs are free to divide a run at a
  long gap (ADR 055). A piece can then have an input with another seek, and this can move its sound by some
  samples. One measured piece came 16 samples earlier.
- The graphs in front make a command up to 1,328 bytes longer. The option needs 45 bytes for each input, and
  more when the stream index has more than one digit. A source with a change can have longer names of its heads.
- An FLV whose slices the check refused before can now get slices, also when its audio has one format. An
  example is a file whose audio starts late. Each of its inputs is then up to 67 bytes longer (measurement 10).
- The guard of ADR 055 counts the bytes of the real paths. So an export with one of these longer commands, many
  inputs and long paths can now be refused, with `ffmpegSpawnFailed`. ADR 068 had the same effect.
- No other version of FFmpeg than 9.1 was measured, and Windows was not measured. The source code of FFmpeg 7.1
  and 8.0 handles the end of an input that comes from another graph in the same way.
