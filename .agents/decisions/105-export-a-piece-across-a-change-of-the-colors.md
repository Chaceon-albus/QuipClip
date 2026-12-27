# 105. Export a piece across a change of the colors

- Status: Accepted
- Date: 2026-12-26
- Deciders: capric98
- Amends: ADR 101, ADR 102

## Context

A recording can change its pixel format, its color range or its color matrix while its picture size stays. In this
record, these three values are the **colors** of a picture. FFmpeg 9.1 builds its filter graph again at such a change,
and the filter `fps` then loses the picture that it holds. The chain of ADR 100 cuts each piece at its count. So an
export of a piece across the change had too few pictures, and it failed with `frameCountMismatch`.

ADR 101 keeps the graph for a change of the size. It left the colors out, because the option that keeps the graph can
take levels away from a piece behind the change. The export of that piece was right without the option.

The user wants a small repair of the common case. Other cases can stay as they are.

## Measurements

All measurements are of 2026-12-26 with FFmpeg 9.1. The sources had two or three parts of 8 s at 25 fps with 128x72
pixels, sound, and pictures with moving colors. A script exported them with the code of QuipClip. It converted each
output and each source to RGB, each with its own tags, and it compared them in levels of 8 bits.

1. **Which pieces fail.** An export failed when the change was behind the In point of a piece, and at its Out point or
   in front of it. One picture made the difference on each side. A change exactly at the In point was right. A change
   exactly at the Out point failed, because the export decodes the first picture there.
2. **The colors with a graph that stays.** The test had H.264 in MPEG-TS, FLV, MP4 and Matroska, an output with 8 and
   with 10 bits, and these pieces: one across the change, one in front and one across, one across and one behind.

   | Change                             | Right before | Right now | Largest difference | Mean difference |
   | ---------------------------------- | ------------ | --------- | ------------------ | --------------- |
   | 8 to 10 bits, 10 to 8 bits         | 0 of 48      | 48 of 48  | 4.1                | 0.5             |
   | 4:2:0 to 4:2:2, 4:2:2 to 4:2:0     | 0 of 48      | 48 of 48  | 7.0                | 0.6             |
   | BT.601 to BT.709, BT.709 to BT.601 | 0 of 48      | 48 of 48  | 4.7                | 0.6             |
   | Limited to full range, 8 bits      | 0 of 24      | 24 of 24  | 3.6                | 0.7             |
   | Full to limited range, 10 bits     | 0 of 24      | 24 of 24  | 3.0                | 0.8             |
   | Full to limited range, 8 bits      | 0 of 24      | 0 of 24   | (fails as before)  |                 |
   | No names to BT.709                 | 0 of 24      | 0 of 24   | (fails as before)  |                 |
   | All of them at the same time       | 0 of 24      | 24 of 24  | 6.8                | 0.6             |

   A piece without a change had a largest difference of up to 6.9 and a mean difference of up to 0.5. The larger numbers
   come from pictures in 4:2:2. Two rows fail as before: from the full to the limited range in 8 bits because of
   measurement 4, and from no names to BT.709 because of measurement 5. With HEVC in three containers, 180 of 198
   exports were right, also from the full to the limited range in 8 bits. The other 18 go from no names to BT.709.

3. **Names in the scale step.** The step of ADR 102 has no name for the range or the matrix. The test compared it with a
   form with `out_range` and `out_color_matrix` in 78 exports. In 74, both had the same errors. The other 4 had 8 bits
   and a second piece behind the change. There the output had the colors of the part behind the change without the
   names, and those of the first part with them. One of the 4 is the change of measurement 4. In the other 3, the mean
   difference was at most 0.8 with each form. In 40 exports, the names changed only the tag, from `smpte170m` to
   `bt470bg`.
4. **From the full to the limited range in H.264 with 8 bits.** The decoder of FFmpeg keeps the pixel format `yuvj420p`,
   whose name means the full range, and it changes only the range. The scaler goes by the name. The pictures behind the
   change were 9 levels wrong on average, and 19 at most, with each form of the step.
5. **A part that names more than the one in front of it.** The test had sources whose first part names no matrix, or no
   range and no matrix. The second part names BT.709.
   - An export of 5 s to 7.8 s and of 10 s to 12 s was right without the option. The change was at 9 s, and the read
     found it at 7 s. With the option in the first input, the output named no matrix. The second input passed the change
     in front of its In point, and FFmpeg converted nothing there. The pictures of the second piece were 7.9 levels
     wrong on average, and 35 at most, and the export ended without an error.
   - The same happened with 8 s to 10 s and 10.4 s to 12 s, where the first piece lies across the change.
   - The decoder can hold pictures back to put them in their order. The last held pictures of a part without names get
     the names of the next part. With the option, the two pictures in front of the change were 8 to 10 levels wrong on
     average.
6. **One picture with two names.** A decoder that passes a change from the limited to the full range calls the pictures
   `yuv420p` with the full range. A decoder that starts behind the change calls them `yuvj420p` with the full range. The
   read of a long MPEG-TS has more than one decoder. So without a rule for the two names, a piece of 357 s behind the
   change got the option without a need.
7. **Exports that ended without an error before.** Of 300 random exports, 41 did. Each of these had the same commands
   and the same graphs as before. Now 296 end without an error. The colors of 201 were compared: 199 were right, and 2
   had the fault of measurement 8. The other 95 have a fit step, and only their pictures were counted. The 4 exports
   that fail failed before, and they have the change of measurement 4. The exports had one or two sources, one to five
   pieces, and one or two changes. The codec was H.264 or HEVC, and most pieces had a limit near a change.
8. **A piece behind a change from the full to the limited range in H.264 with 8 bits.** Such a piece does not lie across
   the change, and its export ends without an error. Its pictures were 9 levels wrong on average, and 18 at most, before
   this decision and after it. ffprobe shows the right names there, so the read does not find this case.
9. **A part that names less than the one in front of it.** The source changed from BT.709 to pictures that name no
   matrix, with H.264 and with HEVC in MPEG-TS. With a graph that stays, FFmpeg did not convert the pictures behind the
   change, and the output named BT.709 for them. They were 7.8 levels wrong on average, and 34 at most.
10. **Open groups of pictures.** With only the keyframes of such an H.264 source, the decoder can give the first
    pictures of a part from the latest one to the earliest one. The read finds the start of the part by the rule of ADR
    104. The test had groups of 1.2 s and of 2 s in four containers, and 13 pieces with a limit near the change. All 312
    exports ended without an error. 168 of them failed before, and their pictures were right. The other 144 had the same
    command as before.
11. **Images and the size in the export dialog.** 105 images near a change of the colors had the same bytes as without
    this decision, and FFmpeg ran one time for each. The read of the size gave the same answer for 84 exports. A second
    test had 186 images and 140 exports of sources whose size or names change, also in open groups of pictures. Each
    image and each size was the same too.
12. **No part names a range or a matrix.** In these sources, only the pixel format changes. The test had 448 exports
    with H.264 and HEVC, one or two inputs, and pieces in front of the change, across it and behind it. All had the
    right colors, also when the second input passed the change in front of its In point. 256 of them failed before.
13. **An export with another command and no need for it.** With a lower output rate, `fps` can drop each picture in
    front of the change. One example is a piece of 60 fps from 8.983333 s to 11 s at 24 fps, with a change at 9 s. Such
    an export was right before, and it gets the option now. Its pictures stay right.
14. **Names that the decoder does not show.** When a later part names no range and no matrix, the H.264 decoder of
    FFmpeg keeps the names of the part in front of it. ffprobe shows these names too, so condition 2 does not see such a
    part. FFmpeg already read the pictures behind such a change with the names of the first part before this decision,
    also in a piece behind the change. In the test, the first part named BT.709, and the pictures of the second part
    were BT.601. So these were 7.5 levels wrong on average.
    - A piece across the change ended without an error before when only the names change. When the pixel format changes
      there too, the piece failed. Now it ends, and FFmpeg reads its pictures in the same way.
    - The decoder of HEVC shows the missing names, so such an export stays as it is.
    - The names of the second part can also show in a first part without names. In a test, that part had 2 s at the
      start of the file, B-frames and another pixel format. In 3 exports, a second piece behind the change was 8 levels
      wrong on average. These exports failed before.

## Decision

An input of the encoder keeps its graph when all these are true:

1. The colors change inside one of its pieces: behind the In point, and at the Out point or in front of it (measurement
   1).
2. FFmpeg converts each part that the read shows. So no part has a pixel format whose name says another range than the
   picture (measurement 4). Also, two parts beside each other name the same of the two values, the range and the matrix
   (measurements 5 and 9). When one of them names a value and the other one does not, the export stays as it is.
3. The source has no display matrix. FFmpeg turns the pictures of such a source in front of the chain (ADR 102).
4. `ffmpeg -version` ends with success and says 9.1 or a point release of it, such as 9.1.2. A text of the builder can
   come behind it, as in `9.1-full_build-www.gyan.dev`. The measurements are of 9.1. A point release only repairs
   faults, so it counts as the same version.

**The graph and the command are those of ADR 102.** The input gets `-reinit_filter:<index> 0`. Each chain that reads it
gets `scale=flags=...` in front of `format=`. FFmpeg then converts each picture to the one range and the one matrix of
the output. So this decision adds no new text to a graph. Only `PlannedSegment::keeps_graph` has one more reason.

**The colors of the output** are mostly those that FFmpeg chose before: the ones of the first picture of the input.
There is one exception. In some exports with 8 bits, a second piece lies behind the change. The output can then have the
colors of that piece. FFmpeg converts the other pictures to them, and the tags are right.

**The read of the pictures** (ADR 101) now also asks ffprobe for the pixel format, the range and the matrix. One read
gives two lists: the parts with one picture format, and the parts with one kind of colors. `yuvj420p` with the full
range counts as `yuv420p` with the full range (measurement 6).

- Each list finds the starts of its parts alone, by the rule of ADR 104. So a change of the colors cannot move the start
  of a picture format.
- Each list has its own count of the changes. Too many changes of the format fail the read, as before. Too many changes
  of the colors only drop the colors, and the export then stays as it is.
- The canvas, the fit steps, Export Frame and the size in the export dialog (ADR 104) use only the list of the formats.
  So this decision does not change them (measurement 11).

**The heads of an FLV.** When conditions 1 and 2 are true, each input of the FLV gets the head that the walk proved from
the tags. This does not depend on the version of FFmpeg, because the first heads can be wrong at such a change with each
version.

**An export without a piece that meets condition 1** keeps its command and its graph byte for byte. That is also true
when the colors change outside of the pieces or between two pieces. FFmpeg starts one more time for its version only
when conditions 1 to 3 are true.

**An export with such a piece** mostly failed before. When it did not, it can get another command (measurement 13).

**Another version of FFmpeg** gets no option and no scale step from this decision. ADR 102 can still set both, when
FFmpeg would otherwise wait for ever. The heads of an FLV can differ from before.

## Rejected alternatives

- **The option for each source with a change of the colors.** A piece behind the change can lose levels (ADR 101
  measurement 15), and its export is right today.
- **Names of the range and the matrix in the scale step.** The pictures are not better, and more exports get another tag
  (measurement 3).
- **A question to the binary in place of the version.** It would need a source with two kinds of colors and a check of
  the pictures. The version needs about 20 lines.
- **A repair of the wrong name of measurement 4.** A step such as `setrange` or `format` sees the same wrong name. The
  change would need two graphs or two inputs for one piece.
- **The option for a change between a part without names and one with them.** Most pictures of the piece across the
  change would be right. But the pictures of another piece can get wrong colors without an error (measurement 5). A
  failure is better than that. A repair would need a second read that finds the true place of the change, or a rule for
  the other inputs. The user wants a small repair.
- **One list for the picture format and the colors.** A change of the colors then hid the start of a part of another
  size in open groups of pictures. A piece had a canvas of 128x72 in place of 160x90.

## Consequences

- With the four conditions, an export of a piece across a change of the colors has all its pictures, and the sound keeps
  its place.
- These exports still fail as before, mostly with `frameCountMismatch`:
  - A piece across a change from the full to the limited range in H.264 with 8 bits.
  - A source with a part that names the range or the matrix, beside a part that does not name it. This can also be a
    recording whose first part names nothing.
  - A source whose colors change more than 10,000 times near the pieces.
  - An export with another version of FFmpeg than 9.1 and its point releases. The next version needs a new measurement,
    and then a change of `is_9_1`.
  - A source with a display matrix, and a codec without a read of the pictures, such as MPEG-2 in an MP4.
  - An Out point in a gap of the source, when the colors change behind the gap. The read knows only the keyframes. So it
    cannot tell this case from an Out point with more pictures behind it.
- FFmpeg reads some pictures without names with the names of the part beside them, as before. Some exports that failed
  before now end with such pictures (measurement 14).
- The older fault of measurement 8 stays. One of the 300 random exports had it together with a piece across another
  change of the same source. That export failed before. Now it ends, and the piece of measurement 8 has wrong colors.
- FFmpeg can convert some pictures two times. When the first input of the export passes a change in front of its In
  point, FFmpeg builds the graph again and keeps the old colors of the output. Some pictures then go from BT.601 to
  BT.709 and back. With a test pattern that has sharp edges of full colors, the mean error was up to 3.9 levels, and
  single values were up to 156 levels wrong. An export of one piece on each side of the change had the same errors
  before this decision.
- A change of the transfer or the primaries has no conversion. HDR to SDR needs a tone map.
