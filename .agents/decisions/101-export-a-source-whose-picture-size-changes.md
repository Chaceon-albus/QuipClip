# 101. Export a source whose picture size changes

- Status: Accepted
- Date: 2026-12-25
- Deciders: capric98
- Amends: ADR 014, ADR 046, ADR 053, ADR 055, ADR 096, ADR 098, ADR 100
- Amended by: ADR 102, ADR 103, ADR 104, ADR 105

## Context

The picture size of a recording can change in the middle, for example after a reconnect of a live stream.
FFmpeg then builds the whole filter graph again, and each filter starts at zero (ADR 096 measurement 13).

Before this record, three recordings of 8 s in one file, with 160x90, 320x180 and 160x90, gave these results:

- A piece across the change lost pictures. The export failed with `frameCountMismatch`.
- An export with one piece in front of the change and one behind it could fail with `ffmpegProcessFailed`. That was so
  also when no piece crossed the change.
- With a fixed size in the preset, a piece behind the change could have stretched pictures, with no error. The fit step
  had the numbers for the size at the start of the file (ADR 053).
- An FLV source had slices only when each slice decoded at the size of the probe (ADR 046). So a source with a
  piece behind the change kept the input seek. FFmpeg could then decode this piece with the configuration of the
  start of the file, and the pictures were damaged.

The user chose three rules:

- The export scales a part with another aspect ratio to fit, with black bars, as in ADR 053.
- With the preset value `source`, the output has the largest size in the marked parts.
- The scaler is Lanczos.

## Measurements

The measurements used FFmpeg 4.4.9, 6.1.7, 7.1.6 and 9.1 on macOS (Apple M6). In measurements 1 to 10, each test
picture held its number in the file, so a script could read which pictures an output had. The sources of measurements 1
to 7 had 720 pictures at 30 fps, in three parts of 8 s.

1. **The graph before this record.** 5 MPEG-TS sources gave 11 exports each, for a canvas of 480x270 and one of
   320x240. The exports had one to five pieces: in front of a change, behind it, across it, and at it. FFmpeg 9.1
   gave 27 of 55 right outputs for each canvas. One of the 5 sources had no change.
2. **`-reinit_filter 0`.** With this option of an input, FFmpeg keeps the graph. Each picture then arrives at the
   graph with its own size. The chains had `scale` and `pad` with `eval=frame`, and with expressions in place of
   numbers.
   - All 110 outputs were right with each of the four versions. That is the count of the pictures, their numbers, and
     their place in the canvas.
   - For the FLV sources, version 9.1 gave 55 of 55 with slices, for one canvas. With the input seek, it gave 51 of
     55. The 4 others had damaged pictures.
3. **The same pictures.** For 4 sources, a piece crossed both changes. A script compared each of its 480 pictures with
   an export of that part alone, from its own file, with the graph of ADR 053. All were equal, with each version. So
   FFmpeg also uses Lanczos for each size behind the first one.
4. **Without `eval=frame` on `scale`,** the pictures behind a change kept the shape of the first ones.
5. **A graph in front of the video.** This is the form of ADR 098. In 10 exports with version 9.1, 6 wrote a file
   that FFmpeg could not read, with exit code 0, and 4 did not end. The source without a change failed too.
6. **Other changes at one size.** The table gives the pictures of a piece of 300 pictures across the change. "Equal"
   compares the pictures as in measurement 3.

   | Change                             | Before, 4.4 and 6.1 | Before, 7.1 and 9.1 | With the option, each version |
   | ---------------------------------- | ------------------- | ------------------- | ----------------------------- |
   | 4:2:0 to 4:2:2                     | 181                 | 181                 | 300, equal                    |
   | 8 bits to 10 bits                  | 181                 | 181                 | 300, equal                    |
   | The color matrix, BT.601 to BT.709 | 300                 | 181                 | 300, equal                    |
   | Limited range to full range        | 300                 | 181                 | 300, see below                |
   | The SAR, 1:1 to 4:3                | 300                 | 300                 | 300, see measurement 7        |

   With the option, 7.1 and 9.1 converted the pictures in the full range to the range of the first pictures. 4.4
   and 6.1 did not convert them.
7. **The SAR behind a change.** In 6.1 and 7.1, the value `dar` of `scale` keeps the SAR of the first picture. That
   is so at one size, and also when the size changes. So a picture of 720x480 with a SAR of 4:3 was 720 wide in the
   output, and not 960. In 4.4 and 9.1, `dar` followed the change. The values `iw` and `ih` followed it in each version.
8. **A decode of the keyframes alone.** With `-skip_frame nokey`, ffprobe decodes only the keyframes, and it writes
   the format of each one.
   - 14 files had a change of the size, the SAR, the bit depth or the color range. They were MPEG-TS, FLV, MP4 and
     Matroska files with H.264 or HEVC. Some had open groups of pictures, interlaced pictures, a gap of 30 s, or an
     intra refresh in place of keyframes. Each of the four versions showed each change, with the right time.
   - ffprobe 4.4 gives a frame no `pts_time`. Each version gives `best_effort_timestamp`.
   - One process took 30 s for an hour of 1080p60 in an MPEG-TS of 2.9 GB. More threads did not help.
   - An MPEG-TS had B pictures, and a part of 2 s with one keyframe at 301 s. A read up to 301 s did not give this
     keyframe, and a read from 301 s did not give it either. The end of a read goes by the time at which a picture
     shows. A seek goes by the time at which it decodes, and that is earlier.
9. **The parameter sets.** An H.264 or HEVC stream describes its pictures in a sequence parameter set (SPS). The
   bitstream filter `filter_units` can keep only these units, and `framemd5` then writes one line for each packet
   that has one. FFmpeg copies the packets, and it decodes no picture. A first form of this record compared the
   checksums of the SPS units. That form cannot see each change:
   - A file can hold the first SPS only in its header, and the later ones in its packets.
   - A packet can hold several SPS units, and the picture selects one of them.
   - An FLV that FFmpeg copies from an MPEG-TS holds a later SPS only in its frames.
   - The header of an MP4 or of a Matroska file can hold two SPS units, and its packets none.
   - An SPS can come some frames before the keyframe that selects it.
10. **An Out point at a reconnect.** A file had a gap of 30 s in front of the change, and a piece ended where the
    gap starts. Its next picture is the first one of the other size. Before, the export had 59 of 60 pictures. With
    the option alone, it had 960, because `fps` fills the gap. A source with a gap and no change does the same.
    - ADR 100 is a separate change of the chain, which cuts behind `fps`. That chain with the option gave 33 of 33
      right outputs with each version. 6 of these exports had such a gap, and 8 had one input for several pieces.
11. **The code of this record.** The tests of `commands/export/tests/changed_size.rs` run whole exports.
    - The sources have 160x90, then 320x180, then 160x120. Each picture shows its number, and each second has a tone at
      a time of its own. The files are an MPEG-TS, an FLV with a configuration for each part, and copies of the MPEG-TS
      in Matroska, MP4 and FLV.
    - 6 exports of each file have pieces in one part, across one or two changes, and out of order. All 30 were right
      with each of the four versions: the count of the pictures, their content, and the black bars. Each tone was
      within 10 ms of its place.
12. **The time of the read.** The table gives the time of the read of this record, for files in memory. The files are
    copies of the MPEG-TS of measurement 8. Three runs read the long piece, and two runs read the short one. Other
    programs also used the computer.

    | File    | A piece of 3560 s | A piece of 10 s |
    | ------- | ----------------- | --------------- |
    | MPEG-TS | 6 s to 27 s       | 0.4 s to 0.6 s  |
    | MP4     | 6 s to 20 s       | 0.6 s to 0.9 s  |
    | FLV     | 0.4 s to 0.5 s    | 0.03 s          |

13. **The preview.** WKWebView of macOS 27.3 played a window of MPEG-TS in front of a change. At the change, it
    stopped with `MEDIA_ERR_DECODE`. That was so for each of 3 sources.
14. **The length of the command.** The Windows budget of ADR 055 is 31743 bytes. The widest encoder of 83 inputs needs
    31724 bytes, and the option adds about 24 bytes for each input. The widest numbers of an FLV slice have 20 digits.
    With the option on each input and such numbers, the encoder is over the budget. With files below 10 TB, the
    numbers have at most 13 digits, and the encoder needs 31609 bytes. These lengths are for paths in ASCII. A path of
    other letters can have three bytes for each character, but Windows counts characters.

15. **The colors behind a change at one size.** Three MPEG-TS files had pictures in 4:2:0 with 8 bits and no color
    range. At 24 s, the pictures changed to the full range, to 10 bits, or to both. The input seek of a piece lay in
    front of the change, and the piece lay behind it. A script exported the piece to five pixel formats, two of them
    in RGB. It compared the pictures with an export without the option.
    - In 7.1 and 9.1, 9 of 15 exports with the option had other pictures. In 4.4 and 6.1, 2 of 15 had other pictures.
    - With the option, FFmpeg chooses the formats between the filters for the first picture. It can then convert a
      later picture through the pixel format or the color range of the first one. In a file of the review, a picture
      with 256 levels of gray had 220 of them behind that. Without the option, FFmpeg builds the graph again at the
      change, and all 256 levels stay.
    - A step that names the format of the piece gave the right pictures in 7.1 and 9.1. But 7 of 15 exports then had
      other pictures in 4.4.
16. **A part with one keyframe (2026-12-26).** An MPEG-TS had 160x96, then 128x128 for 10 or 100 pictures, then 160x96.
    The middle part had one keyframe, and the codec was MPEG-1, MPEG-2 or MPEG-4. With FFmpeg 9.1, all 24 exports of
    this part failed before, and no file with wrong pictures came. With the new options of ffprobe, all 24 were right.
    21 other exports did not change. They had more keyframes in this part, or H.264.
    - A second test compared 86 reads of the three codecs with a decode of each picture. Some files had two fields for
      each picture, a damaged start, or few times. The keyframes alone gave the right formats in 65 reads. With
      `low_delay`, it was 74. With `low_delay` and all pictures but the B-frames, all 86 were right.
    - In 8 of the 86 reads, a change came one picture early. In these files, most packets had no time.
    - For 60 s of 1080i, the read took 0.8 s in place of 0.3 s.
17. **A crop on the left (2026-12-27).** A stream in H.264 and one in HEVC had 720x576 pixels. A filter wrote nine
    crops into copies of each, and six of these crops took 2 to 18 columns on the left. The streams and their copies
    were MPEG-TS, FLV, MP4 and Matroska files, 80 files in total. Each file gave one export of two pieces with 100
    pictures. A second set of 24 exports put a piece of a file of 352x288 between two such pieces. A script compared the
    100 pictures with the same columns and rows of the stream without a crop. It did not compare the 25 pictures of the
    other file. An export is right when its size and the 100 pictures are right.

    | FFmpeg                  | One source, right | Two sources, right |
    | ----------------------- | ----------------- | ------------------ |
    | 7.1.6 and 9.1, before   | 44 of 80          | 6 of 24            |
    | 7.1.6 and 9.1, after    | 80 of 80          | 24 of 24           |
    | 6.1.7, before and after | 32 of 80          | 0 of 24            |

    - With 6.1.7, all 2266 commands stayed the same. Each export got one `ffmpeg -version` more, which took 47 ms (the
      median of 10 runs). The right exports had no crop on the left. In the second set, the 6 exports with an FLV failed
      before and after.
    - One more export joined a source that shows 704x576, with a crop on the left, and one of 352x288. Its preset asked
      for the resolution of the source. With 6.1.7, an MPEG-TS, an MP4 and a Matroska file gave 712x576, as before. A
      first form of this change had the option with each version. These exports then failed with 6.1.7, because `concat`
      got 712 and 704 columns.
    - With 9.1, the option did not change the read of 464 test recordings and of 23 small files in 20 codecs.

## Decision

### The read of the pictures

An export with video reads how the pictures of each source change. This record calls it the **read of the
pictures**. It comes behind the reads of the audio gaps, because the file is then often in memory. For an FLV with
slices, it comes in front of them, because it can decide that the source keeps the input seek. A measurement of the
loudness, a recognition and Export Frame have no such read. (Changed on 2026-12-26, ADR 104: Export Frame reads the
pictures at its position, and the export dialog reads them for the size of the output. The read takes `pts` as the time
of a keyframe.)

A **picture format** is the coded width and height and the SAR of a picture. An unknown SAR counts as 1. The pixel
format and the colors do not belong to it, because an export must not keep its graph for them (measurement 15).
(Changed on 2026-12-26, ADR 105: the read also gives the pixel format, the range and the matrix. They decide only
whether a piece lies across a change of them.)

The read decodes the keyframes near the pieces with ffprobe (measurement 8). So QuipClip gets what the decoder of the
export will give, and it needs no parser of its own. The format of the pictures can change only at a keyframe.

(Changed on 2026-12-26.) The decoders of MPEG-1, MPEG-2 and MPEG-4 with B-frames hold one picture back, and they lose
it at another size. So the read missed a part with only one keyframe. For these three codecs, ffprobe now has the flag
`low_delay`, and the decoders then hold none back. A keyframe of MPEG-2 can also have an I-field and a P-field, and the
decoder needs both. So for these codecs, ffprobe skips only the B-frames (measurement 16).

(Changed on 2026-12-27.) A parameter set of H.264 or HEVC can crop the pictures on the left. The decoder can round this
crop down, because the rows of a picture start at aligned addresses. A picture then has some columns more than the
stream shows, such as 712 for 704. ffprobe gives that width. With the option `-flags unaligned`, it gives the width that
the stream shows. Since FFmpeg 7.1, the filter graph gets that width without an option, because `ffmpeg` then crops each
picture itself. So with these versions, the read gave another width than the graph. The export took a canvas of 712
columns and scaled the pictures up to it. The check of the start of an FLV slice also saw 712. It refused the slice, and
the export kept the input seek.

Now the read and the check have the option for H.264 and HEVC when the libavcodec of `ffmpeg` is 61.19 or later. This is
the one of FFmpeg 7.1. A build can have a version text of its own, but its libraries keep their numbers. The first
decode that needs the answer asks `ffmpeg -version`. This adds at most one run of it to a preparation. The run takes no
time from the limit of the read. With an earlier version, each command stays as it was, and the read and the graph then
both have the larger width (measurement 17). Each command also stays as it was when `ffmpeg -version` fails or does not
name its libavcodec. With a later version, the canvas can then still be too wide.

Export Frame does not ask for the version. Its read has the option with each version (ADR 104), and its check of a slice
does not have it. No command of the encoder has the option. FFmpeg 9.1 gave the same pictures with it and without it.

**The ranges.** Each input of the source has a range. It starts 12 s in front of the seek point of the input, and it
ends 12 s behind the last Out point. The read of the audio has the same 12 s (ADR 098). Ranges that overlap are one
range. The first keyframe of a range counts from the start of the range on.

**The first picture behind a piece.** FFmpeg decodes one picture behind an Out point or more before the chain ends.
After a reconnect, this picture can come much later. So when a range has no keyframe at or behind its last Out point,
a second run reads 1000 packets from that Out point on.

**The container.** The rules depend on it:

- An **MPEG-TS** has no header for an SPS, so its packets hold each one. The read divides a range into chunks of
  300 s, and 8 runs of ffprobe work at the same time. Each chunk reaches into the next one, for a keyframe at the limit
  of the two (measurement 8). It does so by 12 s, or by the time of 16 pictures at the rate of the probe when that is
  longer. A decoder of H.264 or HEVC holds back at most 16 pictures. A range with more than 10000 chunks fails the read.
- An **FLV with slices** (ADR 046) has most changes in its configuration tags. The reader of QuipClip walks the tag
  headers from the start of each slice. The walk ends at a keyframe that is more than 12 s behind the last Out point, so
  it also passes a gap. When two slices overlap, the walk of the later one starts where the other one ended. The
  pictures of the source have one format when both of these are true:
  - Each configuration holds one SPS, and it is the one at the start of the file.
  - Each SPS in front of a picture, in each frame, is that one too.

  Then there is no decode. Otherwise, the heads of the slices need a proof (see "The slices of an FLV"). ffprobe then
  decodes the keyframes of each slice up to that keyframe, through its head. A damaged tag ends the walk with no answer,
  so the same steps follow.
- **Another file**, such as an MP4 or a Matroska file, mostly has one SPS in its header and none in its packets. Then
  nothing changes. So ffprobe first gives the bytes of the header, and QuipClip counts the SPS units there. Then one
  run of FFmpeg for each range looks for an SPS in the packets of the first 30 s (measurement 9). When the header does
  not hold exactly one SPS, or when a packet holds one, ffprobe decodes the keyframes. An MP4 has chunks, as an MPEG-TS
  has. A Matroska file can have no index, and a seek then reads it from its start. So each of its ranges is one run.

There is no read in these cases, and the export runs as before:

- The source is an FLV without slices.
- The probe reports a rotation. FFmpeg then puts a `transpose` in front of the chain, and `transpose` cannot take
  another size.

**The limits.** The read has a limit of its own for each source: 30 s, and 1 s more for each started 10 MB of the file.
What it uses above the 30 s comes from the 12 hours that it shares with the reads of ADR 096 and ADR 098. The limit of
the preparation does not count its time. Each source thus adds at most 270 s, and a preparation ends after less than
19 hours. A Stop ends the read. (Changed on 2026-12-25, ADR 102.) Three more reads share the 12 hours. Each source
now adds at most 360 s, and a preparation ends after less than 21 hours.

When the read fails, its reason goes to the log, and the export runs as before. An FLV then keeps the input seek when
one of its slices has another size than the probe. The same is true when a source has more than 64 sizes, because the
chains can get two terms for a size. The read also fails when its runs of ffprobe
together give more than 10000 changes. Where two runs overlap, the changes count two times.

### What the read decides

The pictures of a source **change** in one of two cases:

- The read found two or more picture formats.
- It found one, and its size or its SAR is not that of the probe. Each piece then lies behind a change.

A source that does not change keeps its command and its graph byte for byte. FFmpeg 4.4 has one exception, for an FLV
(see "The slices of an FLV").

A change of the pixel format, the color range or the color matrix alone is no change here. Such an export stays as it
was, also when it fails (see "Consequences"). (Changed on 2026-12-25, ADR 102.) Some versions of FFmpeg never end such
an export when the input of a later piece passes the change. With these versions, the encoder then keeps its graph at a
change in this input. (Changed on 2026-12-26, ADR 105.) With FFmpeg 9.1, the encoder also keeps its graph in an input
with a piece across such a change.

### The chain

Each input of the encoder whose source changes gets `-reinit_filter:<index> 0`, where `<index>` is the index of the
video stream. The fit step of its chains is then:

```
scale=w='<w>':h='<h>':flags=lanczos+accurate_rnd+full_chroma_int:eval=frame,setsar=1,
pad=<W>:<H>:'2*floor((<W>-iw)/4)':'2*floor((<H>-ih)/4)':eval=frame
```

- `<w>` and `<h>` calculate the rule of ADR 053 from the size of each picture. They multiply whole numbers, and they
  divide once. A test compares them with the rule of the plan.
- The SAR is a number of the plan, and not a value of `scale` (measurement 7). When the sizes have different SARs, the
  expression chooses the SAR by the size of the picture. When one size has two SARs, the first one in the marked parts
  counts, for the fit and for the canvas.
- These chains always have a fit step, also when all marked parts have one size. A picture that already has the size
  and the format of the output stays the same (measurement 3). The step also converts another pixel format.

The audio process and the graphs in front of it do not change.

### The canvas

The rule of ADR 053 stays: with the preset value `source`, the canvas is the display size with the largest area. The
sizes are now those of the marked parts. A source that changes gives each size that a piece of it holds, and the first
one wins a tie. Another source gives the size of the probe.

- A size outside of the marked parts does not count. So two pieces behind the change give an output in the size of
  that part, although the file starts with another one.
- When a source changes, the plan always has a canvas. Its sides are even, and its SAR is 1.

### The slices of an FLV

An export has two checks of its slices, and a scan of the configurations between them (ADR 046, ADR 098). The second
check no longer compares the size of the first picture with the probe. After the scan, the head holds the configuration
in force at the slice, so its size is right. Export Frame has no scan, and it makes its picture at the size of the
probe. So it still compares the size. (Changed on 2026-12-26, ADR 104: when the first check refuses the slice, Export
Frame walks the tags too. With a proof of the head, it takes a picture of each size.)

The first check still needs the size of the probe. Without the scan, the reader can know one change and not a later one.
The pictures can then decode with no error at the size of the known change. Two sizes can differ only in the rows that
the decoder removes, such as 160x96 and 160x82.

**The proof of the heads.** A decoder can use a wrong head with no error. In tests, 9.1 decoded pictures of 160x120
through the head of 160x90, and pictures of 160x96 through the head of 160x82. Each picture was damaged. So no decode
can prove a head. Before, such an export failed at the change of the size, and nobody saw a damaged picture. Now the
change is no longer an error, so the heads must be right.

Sometimes the read cannot prove that the format stays the same. The reader then walks all tags in front of the last
slice, from the start of the file. The walk passes each configuration. A stream can also change its parameter sets in
a frame, with no configuration. Each parameter set has a number, and a decoder keeps the last set of each number. It
also ties a PPS (picture parameter set) to the SPS that it has when the PPS comes. HEVC has a third kind, the VPS
(video parameter set), which an SPS selects.

A decoder of the whole file takes all sets up to a slice. A decoder that starts at the slice takes only those of the
last configuration and of the first keyframe. So one of these two must be a full group. A full group has a set for
each number in the file up to there, and it has each number once. Each VPS is in front of the SPS units, and each SPS
is in front of the PPS units. A slice has its proof in one of these cases:

- The last configuration is a full group, and each set in a frame behind it is one of its sets.
- The first keyframe of the slice has a full group in front of its picture.

Both decoders then have the same sets. When the reader does not know a frame or a configuration, the slices behind it
have no proof.

When each slice has this proof, QuipClip writes each wrong head again, and ffprobe decodes the keyframes. When this
gives no answer, the slices get their first heads again, and the export runs as before.

**What the decoder keeps.** The parameter sets do not fix each value of a decoder. The H.264 decoder of FFmpeg can
also keep a size or colors from an earlier part. Its source shows the conditions. The HEVC decoder keeps none of these
values.

- The colors. An SPS can name the color range, and it can name the primaries, the transfer characteristic and the
  matrix. The decoder keeps each value that a new SPS does not name. So a decoder of the whole file can have colors
  that a decoder from the slice does not have. The walk reads which values each SPS names. A slice has no proof when
  an earlier SPS names a value that an SPS of its group does not name.
- The size. The decoder starts with the size of its container. A later SPS can have a size that is not smaller, and
  that is the same after a round up to 16 pixels. The decoder then keeps the first size. So a slice that starts in a
  part of 640x360 loses 8 rows of a later part of 640x368. A decoder of the whole file shows them. The read of the
  pictures does the same as the export, so it cannot see this. It gives no answer for an H.264 FLV with two such sizes
  and a slice behind the start of the file. The size of the probe counts here too.

**The walks leave the table alone.** The head of a slice holds the last configuration that the table of the reader
knows in front of the slice. The first walk reads only the parts of the file near the pieces. So it can find a change
and miss the next one. In a test, it wrote its configurations into the table, and a later slice got a wrong head from
there. So both walks keep nothing, and an export without a change finds its heads by the rules of ADR 098 alone.

The first check now reads `best_effort_timestamp_time` in place of `pts_time`, because ffprobe 4.4 gives no other time
(measurement 8). Before, it refused each slice with that version, and the source kept the input seek. So with FFmpeg 4.4,
an FLV without a change can now have another command than before, with its slices.

### The limit of the inputs stays

`MAX_EXPORT_INPUTS` stays 83, although the option makes the command longer (measurement 14). A lower number would
change the inputs of exports without a change, and it would refuse exports of 81 to 83 sources. The check of the
length still refuses a command that is too long. With paths of at most 259 characters, that needs FLV files above
10 TB, and about as many inputs as the limit allows. Windows can also have longer paths. An export with 83 inputs then
has a lower limit for its paths when its source changes. For one usual preset, it is about 345 characters in place of
about 370.

On Windows, this check now counts characters (UTF-16 code units), as Windows does. Before, it counted the bytes in UTF-8.
So it could refuse a command with many paths in Chinese that Windows accepts, and the option would do that more often.

## Rejected alternatives

- **A graph in front of the video, as for the audio.** It failed (measurement 5), and it needs FFmpeg 7.1.
- **A cut of the piece at the change, with one input for each part.** Each part then needs an input, and the inputs
  have a limit. The parts also need whole frames of the output, or the video moves against the audio.
- **The option for each source, without a read.** It would change the command of each export. The plan would also not
  know the sizes, so it could not choose the canvas.
- **A comparison of the SPS units.** It is quicker: 4.4 s for the hour of 1080p60. But it cannot see each change
  (measurement 9).
- **Another size after the first check of a slice.** It would save the scan for a source with a known change. But the
  size can be the one of an earlier change.
- **The heads of the check of ADR 098, without a proof.** The check cannot see each wrong head. A rule for sizes with
  the same blocks of 16x16 pixels missed the pair 160x90 and 160x120.
- **A proof from the last set of each number.** A PPS can belong to an SPS that a later one replaced. The review made
  such a file, and 9.1 then decoded its pictures at a wrong size with no error.
- **A proof from the configurations alone.** An FLV that FFmpeg copies from an MPEG-TS has a change only in its
  keyframes. An export across this change would then still fail.
- **A parser of the SPS in place of the decode.** An SPS of HEVC has many parts in front of its colors. A picture also
  selects its SPS through another set. The decoder already knows the answer. So QuipClip reads only the numbers of the
  sets, and which colors an SPS of H.264 names.
- **A proof of the colors from the decoded pictures.** The read sees only the pictures near the pieces. The probe does
  not name each color. The review found three files that such a rule missed.
- **The option for a change of the pixel format or the colors.** An export across such a change would then succeed
  (measurement 6). But a piece behind the change can lose levels of its colors (measurement 15), and before, its
  export was right.
- **The numbers of the plan in the chain, chosen by the size of the picture.** A size that the read did not find would
  then get wrong numbers. The expressions are right for each size.
- **The size at the start of the file as the output size.** The user chose the largest size.

## Consequences

- An export gets each picture across a change of the size or the SAR, with each measured version of FFmpeg. The parts
  keep their place against the audio, because the count of the pictures is right.
- A piece across a change of only the pixel format or the colors can still fail, as before (measurement 6). This needs
  its own decision. (Changed on 2026-12-26: ADR 105 is this decision. With FFmpeg 9.1, most of these exports are right.)
- The size or the SAR can change near a piece. Its pictures can then go through the pixel format or the color range of
  the first picture of its input. So a piece in the full range or in 10 bits can lose levels when its input starts in
  a part with less (measurement 15). That depends on the pixel format of the output. The part with less can also lie
  in front of the piece alone.
- A piece whose Out point lies at the edge of a gap needs the chain of ADR 100 too (measurement 10).
- An export with video starts later, by the time of the read (measurement 12). When the file is not in memory, QuipClip
  reads it from the disk once more. The interface shows no progress for this read (ADR 097).
- The colors behind a change of the color matrix can be wrong. The output has one matrix in its tags, and FFmpeg does
  not convert the pictures.
- When one size has two SARs in the marked parts, all its pictures get the first of them. So the pictures with the other
  SAR have a wrong shape.
- These sources still behave as before:
  - An MP4 or a Matroska file with one SPS in its header, when a read of 30 s from each start of a range gives none.
  - An MP4 or a Matroska file in another codec than H.264 and HEVC.
  - An MP4 with one description of the pictures for each part outside of the stream (two sample entries).
  - A source with a rotation, and an FLV without slices.
  - An FLV with a damaged tag in front of the last slice.
  - An FLV whose slices do not have the proof of their heads. One example is a change that only a frame in front of
    the slice holds. Another one is a part whose parameter sets have other numbers than those in front of it, or
    another order.
  - An H.264 FLV with two sizes that the decoder can take for the same, such as 1920x1080 and 1920x1088. This applies
    when a slice starts behind the start of the file.
  - An H.264 FLV with an SPS that names a color value, when a later SPS at the start of a slice does not name it.
  - An FLV in a codec with a configuration, when that codec is not H.264 or HEVC. An example is AV1.
- The decoders of other codecs, such as VC-1, can also hold a picture back. The read can then miss a part with one
  keyframe in an MPEG-TS. There is no measurement of this.
- A part of an MPEG-TS can have a much lower rate than the probe reports. A keyframe there can decode more than 12 s
  before it shows. When it lies at the limit of two chunks, a change can stay unknown.
- A source can change only the rows or the columns that the decoder removes. An example is 160x96 behind 160x82. In an
  FLV, the read can see one of the two sizes alone, when the file starts with a third size. The pictures behind the
  change can then lose the rows.
  - When no read saw this change in an FLV, the pictures behind it have the size at the start of the file.
  - A decoder that starts behind this change can keep the old size. The review measured this with 9.1, for an MPEG-TS
    whose first and last parts had these sizes, with a part of 160x80 between them. The read of the pictures started in
    front of the middle part and gave 160x96. The input seek of the export went behind it, and the pictures lost 14
    rows. The export lost the same rows before. Now it can also put black bars in their place.
- The proof of a head trusts each parameter set that has a number. FFmpeg can refuse a damaged set and keep an earlier
  one. The pictures behind such a set can then have a wrong size.
- An FLV source with a known change now gets its slices. An export of a piece behind the change then reads less of the
  file, and the pictures are right.
- An export from an FLV with a change waits for the walk of all tags in front of its last slice. This took 0.2 s for one
  hour of 1080p60 with 2.8 GB in memory, and 35 s when the file was not in memory.
- The export dialog still shows the size at the start of the file. The output can have another size. (Changed on
  2026-12-26: ADR 104 changes this.)
- Export Frame gives a picture behind a change the display size of the probe. So it stretches a picture with another
  aspect ratio. This record does not change that. (Changed on 2026-12-26: ADR 104 changes this.)
- The preview does not change. On macOS, a window of an MPEG-TS stops at a change (measurement 13). A window of an FLV
  ends in front of the change (ADR 046), so the preview goes on there. (Changed on 2026-12-26, ADR 103: the preview of
  an MPEG-TS and of a Matroska file goes on too, and the one of most MP4 files in H.264.)
- (Added on 2026-12-27.) With an FFmpeg before 7.1, an export of a source with a crop on the left stays as before
  (measurement 17). It can show some columns that the stream hides. An export that joins an FLV with such a crop and
  another source can fail. No measurement covers version 7.0. Its source has no crop in `ffmpeg` itself, as the one of
  6.1.
- The measurements cover no other version of FFmpeg, and not Windows.
