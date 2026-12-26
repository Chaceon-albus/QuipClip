# 096. Cut a piece at its long audio gaps

- Status: Accepted
- Date: 2026-12-23
- Deciders: capric98
- Amends: ADR 014, ADR 016, ADR 036, ADR 043, ADR 046, ADR 048, ADR 049, ADR 050, ADR 053, ADR 054, ADR 055,
  ADR 091
- Amended by: ADR 097, ADR 098, ADR 100, ADR 101, ADR 102

## Context

The recording of a live stream can have a gap of minutes. The stream stopped, and the recording went on when
the stream came back. QuipClip refuses to export a segment across an audio gap of more than 60 seconds
(`audioGapTooLong`, ADR 014). It also refuses to recognize such a video (ADR 091).

The reason is memory. The fill of an audio chain makes the silence of a whole gap at once. FFmpeg holds that
silence until the next filter reads it (ADR 014 measurement 28). ADR 014 names a way out: to split a segment
at a long gap. The silence behind the last sample of a chain has no such cost. `apad` writes it one frame at a
time (ADR 014 measurement 23).

Two more steps of an export meet the same gap:

- The plan learns of a gap from a read of the decoded frames, and that read has 30 seconds. A long recording
  on a slow disk needs more. Then the read fails, the plan knows no gap, and the fill holds all of the
  silence.
- When the stream stopped, the video has a gap too. `fps` repeats the last picture through that gap.

## Measurements

The measurements used FFmpeg 9.1 on macOS (Apple M6, 16 GB) and generated sources. "Fill" is the chain of ADR
014, and "cuts" is the chain of this record. Each peak is the median of three runs, and so is each time in
measurements 3 and 4.

1. **The samples.** The chain with cuts gave the samples of the fill, byte for byte, in 655 of 655
   comparisons. 559 of them had at least one cut. The other 96 had no gap to cut, and both chains were the
   same there.
   - The AAC sources were FLV, MP4, Matroska and MPEG-TS, at 44100 Hz and 48000 Hz, in mono, stereo and 5.1.
     They had gaps of 1.3 s to 600 s.
   - The PCM and FLAC sources had rates of 8000 Hz to 352800 Hz, and 1 to 24 channels.
   - The pieces had up to five gaps, gaps 43 ms apart, and audio that starts late or ends early. In and Out
     points were also inside a gap. One input for each piece and one input for all pieces gave the same
     result.
   - In an export with no video, audio that overlaps itself makes its piece longer (ADR 043 measurement 5).
     The overlap was in front of the first cut, between two cuts, or behind the last cut. The samples were the
     same in 72 of 72 more comparisons.
   - Matroska keeps no name of the layout for PCM. So 12 more comparisons gave the decoder a layout, such as
     `binaural`, ambisonic, `downmix` or 22.2. The samples were the same in 11 of them. FFmpeg cannot convert
     `binaural` to stereo, so the last export failed with the fill and with the cuts.
2. **The memory of the audio process**, for one piece at 48000 Hz with one gap:

   | Form         | 61 s    | 600 s    | 3600 s  |
   | ------------ | ------- | -------- | ------- |
   | Stereo, fill | 88 MiB  | 535 MiB  | not run |
   | Stereo, cuts | 27 MiB  | 27 MiB   | 27 MiB  |
   | 5.1, fill    | 215 MiB | 1556 MiB | not run |
   | 5.1, cuts    | 31 MiB  | 31 MiB   | 31 MiB  |

3. **Many cuts in one piece.** One hour of stereo had 33, 101 or 257 gaps of 2 s, and the chain cut each gap.
   The process took 4.4 s with 33 cuts, 7.9 s with 101, and 33 s with 257. The fill took 2.8 s to 3.8 s. The
   peak was 27 MiB to 30 MiB in each form.
4. **Many pieces.** 256 pieces in 85 inputs had one gap each. Two sets of runs gave different peaks. With gaps
   of 1.2 s, the fill took 214 MiB to 357 MiB. With gaps of 3 s, the fill took 282 MiB to 510 MiB and about 18
   s. The cuts took 202 MiB to 239 MiB and 29 s to 38 s. With gaps of 10 s, the fill took 700 MiB to 963 MiB
   and about 20 s. The cuts took 174 MiB to 214 MiB and 37 s to 48 s.
5. **The pictures that `fps` repeats.** A repeated picture is a reference and takes about 0.6 KiB. But when
   the output needs a conversion of the pictures, FFmpeg puts the converter behind `fps`. `fps` gives all
   repeated pictures at once, and each converted picture then waits in the graph.
   - A conversion is necessary for a 10-bit preset with an 8-bit source, and for a 4:2:0 output with a 4:2:2
     source. It is also necessary for two sources of different matrix or range.
   - A 10-bit export with HEVC VideoToolbox at 1280x720 took 151 MiB with no gap. It took 1746 MiB with a gap
     of 20 s, and 2110 MiB with a gap of 40 s. So this fault is there today, also below 60 s.
6. **The pixel format in front of `fps`.** The graph of this record gave the pictures of the graph before in
   221 of 221 cases. Their times and their colour tags were also the same. The cases had 17 sources, 4 output
   formats, and 9 pairs of different sources, with and without the fit step. A decode of 11 complete exports
   gave the same pictures and the same audio for each of them.
   - The 10-bit export of measurement 5 took 152 MiB with no gap, and 210 MiB with a gap of 3600 s.
   - libx264 at 1920x1080 took 617 MiB with no gap, and 678 MiB with a gap of 3600 s.
   - `format` in front of `fps` alone did not help two sources of different matrix or range. The `concat` must
     also come second in the text of the graph.
7. **The recognition.** Each worker read 30 s of speech, 3600 s of zeros and 30 s of speech. The later speech
   had the right times. The memory did not grow: 341 MiB to 404 MiB for Fun-ASR-Nano, and 14 MiB to 15 MiB for
   the Apple worker. The Apple worker reported no progress for 28 s.
8. **The read of the gaps.** A recording of 3 hours had 8.4 GB and was on an external disk. The read took 20 s
   to 147 s for FLV, and 22 s to 231 s for MP4. The answer had 8.2 MiB. ffprobe writes a line for each frame
   while it reads. It writes nothing while it reads through a gap of the audio.
9. **The first audio.** The In point was inside a gap of 600 s, and the cache held nothing of the file. The
   audio process then gave its first output after at most 3.8 s.
10. **Gaps that stay in the fill.** One piece had gaps of 16 s that were not cut, and a cut gap of 61 s
    between each two of them. The process took 41 MiB with 2 gaps of 16 s, and 42 MiB with 20. So the fill
    holds one gap at a time. Another form has a fill for each part of the piece. It took 60 MiB with 2 such
    gaps, 96 MiB with 5, 152 MiB with 10, and 278 MiB with 20.
11. **The start of the next piece.** 151 exports had two pieces, and the audio of the first piece had a gap
    close to its end. In one of them, the second piece came one sample earlier than with the fill. The audio
    of the first piece was the same. The `concat` of the pieces rounds the end of each piece (ADR 085). Such
    differences add up. With 10 of these first pieces in a row, the next piece came 10 samples earlier.
12. **The start of the read.** The audio that the export decodes inside a piece was compared with the frames
    of ffprobe. There were 3390 pieces of 113 sources in Matroska, MP4, MPEG-TS and FLV. The comparison
    allowed 3 ms at each edge of a frame, because some containers round the timestamps. A read from the In
    point missed audio behind that point in 94 pieces, up to 58 ms above that allowance. These sources were
    Matroska files with Opus, Vorbis, AC-3, MP2 or MP3. A read from the point where the input of the export
    starts missed no audio. In 257 pieces, the export gave its input no seek. A read with no start gave the
    same number of frames there, and their edges were less than 1.5 ms apart.
13. **A change of the audio inside a piece.** The audio of an MPEG-TS file changed from mono to stereo behind
    a gap of 62 s, or from 48000 Hz to 44100 Hz. FFmpeg then built the graph again, and each filter started at
    zero (ADR 056 measurement 4). A piece of 65 s got 66 s of audio, with the fill and with the cut.
14. **Timestamps that go back.** Five stretches of 1 s of audio lay about 60 s apart. In the order of their
    timestamps, the process took 87 MiB. With the last stretch second in the file, it took 278 MiB. The fill
    and the cut gave the same samples, and the same peaks within 1 MiB.

## Decision

### The cut of a gap

A **cut** takes the middle of a gap out of the timeline, in front of the fill. The audio behind the gap gets
earlier timestamps, and 0.25 s of the gap stay on each side. The fill then makes a silence of about 0.5 s.
Behind the fill, the chain splits the audio in the middle of that silence, and a pad puts the silence of the
cut back. The pad streams it.

The **parts** of the piece are the stretches of the filled audio between two cuts. With `<m>` cuts, a piece
has the parts 0 to `<m>`, and this chain:

```
[<input>:<audioStreamIndex>]aformat=r=<sourceRate>,atrim=start_pts=<in>:end_pts=<out>,
     asetpts='PTS-<offset>',aresample=<sourceRate>:first_pts=0,asplit=<m + 1>[p<i>_0]...[p<i>_<m>];
[p<i>_<k>]atrim=start_sample=<s_k>:end_sample=<s_(k+1)>,
     apad=whole_len=<s_(k+1) - s_k + r_(k+1)>[q<i>_<k>];
[p<i>_<m>]atrim=start_sample=<s_m>,<end>[q<i>_<m>];
[q<i>_0]...[q<i>_<m>]concat=n=<m + 1>:v=0:a=1,asettb=1/<sourceRate>,asetpts=N,
     aformat=f=fltp:r=<outputRate>[:cl=<layout>][a<i>];
```

- `<i>` is the number of the piece, and `<input>` is the number of its input in the command. They can differ,
  because a process opens only the inputs that it reads. When the piece shares its input with other pieces,
  its label `[sa<i>]` takes the place of the input link and of the first `aformat`.
- Cut `k` takes out the ticks from `<a_k>` to `<b_k>`, on the timeline of `<in>` and `<out>`. QuipClip
  calculates them with exact fractions, also for a negative time:
  - `<a_k> = ceil(from * <sourceRate>) + floor(<sourceRate> / 4)`, where `from` is the end of the audio frame
    in front of the gap. For a gap that starts at the In point, `<in>` takes the place of `ceil(from *
    <sourceRate>)`.
  - `<b_k> = floor((t - 1/4) * <sourceRate>)`, where `t` is the start of the audio frame behind the gap.
  - (Added on 2026-12-23, ADR 098.) A source whose calculated timestamps the export removes needs more time in
    front of the cut. There, `<sourceRate>` takes the place of `floor(<sourceRate> / 4)` in `<a_k>`. So the cut
    leaves 1.25 s of the gap, by the times of the read. The silence that the fill makes can be longer or
    shorter, because the audio of such a source can end at another time.
- `<r_k>` is the length of cut `k`, which is `<b_k> - <a_k>`. `<s_k>` is the place of cut `k` behind the fill.
  That is `<a_k> - <in>` less the length of each earlier cut. `<s_0>` is 0, and part 0 has no `start_sample`.
- `<offset>` is `<in>` plus the length of each cut in front of the audio frame. The graph writes it as
  `if(gte(PTS,<b_k>),<later>,<earlier>)`. Each of the two sides is again such an expression, with half of the
  remaining cuts. A sum with one term for each cut is not possible. FFmpeg 9.1 refused such a sum from 100
  cuts on, because its tree is then too deep.
- `<end>` is the end that the chain of the piece has today, for the length `<out> - <in>` less all cuts and
  less `<s_m>`. In an export without video, that is the pad with no `atrim`. So audio that overlaps itself
  keeps its length (ADR 043 measurement 5).
- The 0.25 s keep the place of the cut in the silence. The fill can run up to 0.1 s away from the timestamps
  of the audio. The rest covers up to 0.15 s of audio at the edge of the gap that the read of the gaps did not
  see.
- The `concat` of the parts gives times in microseconds. The `concat` of the pieces pads by the times that it
  gets, so `asettb` and `asetpts=N` number the samples again.
- A piece with no cut keeps the chain that it has today without a prefix, byte for byte. A piece that reads no
  stream has no cut. (Changed on 2026-12-23: ADR 098 can change the start and the end of such a chain.)

### Which gaps the plan cuts

A **long gap** of a piece is a stretch of at least 1.25 s with no audio. It starts behind an audio frame, or
at the In point. It ends at an audio frame of the same piece. So the silence at the end of a piece is no long
gap, and the pad streams it. At a sample rate below 4 Hz, a cut can have no length, or it can reach an edge of
the piece. The plan then does not count the gap as a long gap.

The plan takes the gaps from the read of the decoded frames (ADR 014 measurement 28). When that read failed or
found no audio frame, the plan uses the start of the stream that the probe reports.

1. The plan cuts each long gap that starts at an In point. A piece has at most one.
2. Each piece then counts its longest long gap with no cut, in whole nanoseconds, rounded down. A piece
   without such a gap counts 0. The sum adds the counts of all pieces. An exact sum can need a number of more
   than 64 bits, because the audio of each source can have its own sample rate.
3. While the sum is more than 60 s, the bound of ADR 014, the plan cuts the longest gap that is left. Of two
   equal gaps, it cuts the gap of the earlier piece, and in one piece the earlier gap.
4. Rule 3 makes at most 256 cuts in one export (`MAX_AUDIO_CUTS`). When the sum is then still more than 60 s,
   the plan refuses the export with `audioGapTooLong`.

So the plan never refuses an export that has at most 256 long gaps between two audio frames, counted over all
pieces. With more gaps, it can refuse an export for which 256 cuts or fewer at other gaps would be enough. The
rules do not look for the smallest number of cuts.

For the same answer of the read, the plan accepts each export that it accepted before. Rule 1 does the work of
the prefixes, and the sum of rule 2 is not more than the sum of ADR 014. But the read now also gives an answer
where it failed before. An export with more than 256 long gaps can then get a refusal that it did not get
before.

The sum does not count two short silences, because their memory stayed small (measurements 3 and 4). One is a
gap of less than 1.25 s, which counted before. The other is the 0.5 s that the fill makes for a gap with a
cut.

The plan takes the audio frames in the order of their timestamps, as before. The fill gets them in the order
of the file. When the timestamps go back inside a piece, the fill can thus hold more silence than the sum
(measurement 14).

### The silence prefix goes away

Rule 1 does the work of the silence prefix (ADR 014 measurement 27). So the prefix goes away, with its limit
of 16 segments and its exceptions: a rate above 192000 Hz, an ambisonic layout and `binaural`. The pad writes
the silence in the layout of the audio, so FFmpeg converts no mono silence.

### The read of the gaps has time for the whole file

- The read of a piece starts at the seek that ADR 014 gives an input for this piece alone. That is 5 s in
  front of the In point. When ADR 014 gives no seek for it, the read has no start, and ffprobe reads from the
  start of the file. Before, the read started at the In point, and it did not see some of the audio behind
  that point (measurement 12). The bound on the memory did not need that audio. But a cut moves timestamps, so
  the plan must know where the audio is.
  (Changed on 2026-12-23, ADR 098: the read has one range for each input. It starts 12 s in front of the seek of
  the input, but an FLV slice needs no such time. It ends 12 s behind the last Out point of its pieces. In a
  Matroska file, and in an FLV without slices, all inputs together have one range. The gaps still come only from
  the frames in the ranges of this record. Each joined range has a run of ffprobe of its own, for each
  container.)
- Each range gets this start first. Then the ranges of a source that overlap or touch join, as before. So two
  pieces with at most 5 s between them give one range. For an FLV source that the export reads in slices, the
  read opens one slice for each joined range. It takes the earliest slice of the pieces in that range (ADR
  046).
- The read of a source has 30 s, as before, and 1 s more for each started 10 MB (10,000,000 bytes) of its
  file. A network of 100 Mbit/s carries about 12 MB in a second. So it can carry the file once in that time,
  while the limit of 12 hours below does not apply.
- For an FLV source that the export reads in slices, the size is the size that the slices use (ADR 058). The
  runs for the slices share the time, as before.
- The limit of the preparation (ADR 050) does not count the time of this read, because the read has its own
  limit. The other steps keep their time. When a blocked call holds the read past its own limit, the time
  counts again.
- All reads of one preparation share 12 hours above their 30 s. A read gets at most what is left of the 12
  hours. When a read ends, QuipClip takes off only the time that the read used above its 30 s. That is the
  time that passed, also when the runs for several slices work at the same time.
- An export has at most 85 sources (ADR 055). So a preparation ends after at most 17 hours. That is before the
  24 hours after which another QuipClip process removes its work directory. (Changed on 2026-12-23, ADR
  098: an export has at most 83 sources. The scan of an FLV source shares the 12 hours, and it has 30 s of its
  own. So a preparation ends after less than 18 hours.) (Changed on 2026-12-25, ADR 101: the read of the
  pictures shares them too. So a preparation ends after less than 19 hours.) (Changed on 2026-12-25, ADR 102:
  three more reads share them. So a preparation ends after less than 21 hours.)
- QuipClip takes the answer line by line while ffprobe writes it. It keeps only the results that the answer
  gives today: the gaps, the gaps joined across 2 ms, the end and the longest frame. So the answer has no size
  limit any more. These results grow with the number of gaps, so they have a limit. While the answer arrives,
  QuipClip joins each frame with the stretch of audio in front of it, across 2 ms. When one run of ffprobe
  gives more than 1,000,000 stretches, the read fails at once. That is also so when a later frame would join
  two of them. The read also fails when the joined answer of all runs for a source has more than 1,000,000
  gaps of this kind. (Changed on 2026-12-23: the read also keeps the list of the formats, ADR 098.)
- A Stop ends the read, as before.
- A read that fails still does not fail the job. The plan then knows only the start of the stream, and the
  fill holds the silence of each other gap. The reason goes to the log.

### Each picture is converted before `fps` repeats it

Each video chain converts its pictures to the pixel format of the output in front of `fps`. The repeated
pictures are then references to one converted picture. The `concat` of the pieces comes second in the text of
the graph:

```
sws_flags=<flags>;[vc]format=<pix>[v];
[v0][pa0][v1][pa1]...concat=n=<count>:v=1:a=1[vc][pa];
[<input>:<videoStreamIndex>]trim=start_pts=<in>:end_pts=<out>,setpts=PTS-STARTPTS[,<fit step>],
     format=<pix>,fps=<rate>[v<i>];
...
```

(Changed on 2026-12-24: ADR 100 changes the start of the chain, and it cuts the piece again behind `fps`. That
cut is a chain of its own, directly behind the `concat`. The places of `format` and of the `concat` stay.)

When a piece shares its input with other pieces, its label `[sv<i>]` takes the place of
`[<input>:<videoStreamIndex>]`, as before.

FFmpeg merges the formats of the links in the order of the text (ADR 014 measurement 19). With the `concat`
second, all pieces get one matrix and one range in front of `fps`. FFmpeg negotiates these two from version
7.0 on. The chain of the format stays the first chain. An export with video and no audio has the same order.
The graph of the audio process does not change its stand-in for the video.

FFmpeg can need one more conversion behind the graph. An option of the preset can ask for another range, such
as `-color_range:v pc`. An encoder can also refuse the pixel format or the range of the joined video, as
libx264 refuses `p010le`. That conversion stays behind `fps`, as before.

### The messages

- In an export, `audioGapTooLong` says that the marked segments have too many long gaps in the source audio.
  The user can remove or shorten some segments, or export only the video.
- In a recognition, it says that the audio of the video has too many long gaps.
- `export_piece_starts` (ADR 091) no longer gives this code. It does not read the gaps, so its plan has only
  the cuts of rule 1.

### What does not change

The planned length and the planned start of each piece, the expected duration and the expected frames do not
change. In the output, the start of a piece can move by one sample for each piece in front of it (measurement
11). The bound of ADR 085 for that start also adds up the rounding of all pieces in front. The measurement of
the loudness (ADR 061) and the recognition use the same chains. The rules for a copy of the audio (ADR 048)
keep their limits. They now see the audio in front of the In point too, as they did for the slices of an FLV
source. So a gap that holds the In point counts there as audio that starts late. A gap that starts less than
one frame behind the In point counts in the same way. A copy can have no packet in front of such a gap.

## Rejected alternatives

- **A fill for each part.** The chain would split the audio in front of the fills. The samples were the same.
  But the memory of all fills adds up (measurement 10). So a cut could raise the sum, and a recording with
  many gaps would need hundreds of cuts.
- **Silence from `anullsrc` between two parts**, as the prefix had it. FFmpeg cannot convert that silence to
  each layout, and the `concat` gets twice as many inputs.
- **A cut at each long gap.** Many cuts take time (measurement 3), also when the silence fits in memory.
- **A lower bound than 60 s.** For one gap at 48000 Hz, it saves up to about 60 MiB for stereo and 185 MiB for
  5.1 (measurement 2). A higher rate saves more. But a lower bound changes the graph of more exports that work
  today.
- **A cut at regular times, with no read of the gaps.** Each part then needs a fill of its own, and a cut can
  lie inside the audio. FLV rounds the timestamps to milliseconds. So such a cut can drop or repeat samples.
- **An end of the read after a time with no output.** ffprobe writes nothing while it reads through a gap. So
  a long gap would end the read.
- **More time for the whole preparation.** A step that has nothing to do with the read could then hold the
  queue for hours.
- **A failure of the job when the read of the gaps fails.** Exports that work today would then fail.

## Consequences

- An export and a recognition work across an audio gap of any length, when the read finds the gap. The output
  has silence for the time of the gap. When the video has the gap too, the output shows the last picture for
  that time.
- When the read fails, a long gap can still take much memory, as before.
- The rate, the format or the layout of the audio can change inside a piece. The audio behind the change then
  comes too late, and the piece gets too long (measurement 13). Each export of such a piece has this fault
  today. But the plan refused the piece when it also had a gap of more than 60 s. Now it accepts the piece.
  (Changed on 2026-12-23: ADR 098 repairs this.)
- The preparation of a long recording takes as long as the reads of its marked parts. The interface shows
  the progress of these reads (ADR 097). When the audio ends
  before an Out point, ffprobe reads to the end of the file (ADR 014). Each range that starts inside a gap
  reads that gap again. Before, the read ended after 30 s, and the export went on without the gaps.
- An ffprobe that hangs holds the queue for the whole limit of the read, which is about 17 minutes for a file
  of 10 GB. Then the preparation goes on, and the plan knows no gap of that source. A call of the system that
  does not return can also use the rest of the limit of the preparation, and then the export fails. In both
  cases, a Stop releases the queue within about 2 seconds. The blocked call can last longer (ADR 050).
- An export needs much less memory for a gap of the video when FFmpeg converted the repeated pictures before.
  Examples are a 10-bit preset with an 8-bit source, and a 4:2:0 output with a 4:2:2 source, each with no fit
  step. This is not so when FFmpeg must convert once more behind the graph.
- The Apple engine reports no progress while it reads a long silence.
- The measurements did not use Windows, another version of FFmpeg, or HEVC VideoToolbox at 1920x1080. The
  graph has no filter that the graphs before did not have. A later FFmpeg can change the order in which it
  merges the formats. Measurement 6 must then run again, as measurement 19 of ADR 014 must.
