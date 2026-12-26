# 100. Give each piece its planned pictures

- Status: Accepted
- Date: 2026-12-24
- Deciders: capric98
- Amends: ADR 014, ADR 016, ADR 043, ADR 053, ADR 069, ADR 096
- Amended by: ADR 101, ADR 102

## Context

An export counts its output frames before it starts. The count of a piece is its length multiplied by the output
rate, rounded to a full number (ADR 014). The audio process uses this count for the stand-in video of the piece
(ADR 043). The encoder did not use it. The number of frames that `fps` gave there was the number of the piece.

These two numbers can differ. A live stream stops, and the recording continues at another time. The pictures
behind the stop then lie between two frames of the output. A piece across the stop could get one frame more than
the count. The audio of each later piece then started one frame, 33 ms at 30 fps, in front of its video. Nothing
reported this, because the check of the frame count refused only a smaller number. ADR 043 names this risk, and it
says that no measured case showed a difference. Now there are such cases.

In this record, a point lies **on a picture** when it is the time of a picture. The marks of the application
normally lie on pictures. A **stop** is a time without pictures in a source.

## Measurements

The measurements used FFmpeg 9.1 on macOS (Apple M6, 16 GB) and generated sources. "Before" is the chain of ADR
096, and "after" is the chain of this record. The exports ran through the export code of QuipClip. Measurement 8
used three older versions too.

1. **The count.** 16 FLV files had three parts of pictures at 30 fps with two stops. The second and the third part
   started 0.2, 0.4, 0.6 or 0.8 of a picture beside the frames of the output. Four pieces for each file gave 64
   exports, with In and Out points on full parts of a second.
   - Before, 26 exports had one frame too many, 2 failed with `frameCountMismatch`, and 36 were right.
   - After, all 64 had the planned count.
2. **The cause.** `trim` drops the pictures at and behind the Out point. But it gives `fps` the time of the first
   of them as the end of the video, and `fps` repeats the last picture up to there. Then the time from the In point
   to that picture gives the number of frames, and not the length of the piece.
   - With the Out point 1 s inside a stop of 2 s, the piece had 30 frames too many. With a stop of 30 s, it had
     870 too many.
   - `setpts=PTS-STARTPTS` moved the first picture of the piece to frame 0. With an In point between two pictures,
     the whole video moved, and the piece could lose a frame at its end.
3. **The pictures and the sound.** Each picture carried its number, and each full second had its own tone. So the
   output told the place of each picture and of its sound. The expected picture of frame `n` is the last one whose
   rounded time is not behind `n`. Each number of ms is the place of the sound less the place of its pictures.
   - 64 exports had a piece across a stop and two more pieces. Before, 1 failed, 46 had the count, and 20 had the
     expected pictures. The sound of the second piece was at -33.3 ms to 0 ms. After, all 64 had the count and the
     expected pictures. The sound of the second piece was at 0.0 ms, and that of the other two at -13.3 ms to
     +13.3 ms. That range comes from the rounding to the output frames. Before, it was -26.7 ms to +26.7 ms.
   - 40 exports to 24, 25, 60, 29.97 and 23.976 fps read FLV, MKV, MP4 and MPEG-TS files. Before, 28 had the count.
     After, all 40 had the count and the expected pictures. The sound was at -4.8 ms to +23.5 ms.
   - 12 exports had more pieces than an export has inputs, so pieces shared inputs (ADR 055). Before, 6 had the
     count. After, all 12 had the count and the expected pictures.
   - 6 exports of a source without a stop had the count, the expected pictures and the sound at 0.0 ms after.
4. **The chain alone.** 168 random plans of one to three pieces read FLV, MKV, MP4 and MPEG-TS files with steady
   pictures, with stops, or with uneven times, at output rates of 10 to 60 fps. The new chain gave the expected
   pictures in all 168. In 95 plans, all points lay on pictures. The chain before was right in 94 of them, and the
   new chain gave the same pictures there.
   - Points beside a stop, inside a stop, on the first picture, on the last picture and at the end of the file gave
     the expected pictures in all four containers, with one exception. With the In point 1 s inside a stop, the
     piece had too few frames, before and after.
5. **The time and the memory.** The chain now reads some pictures in front of the In point (the **lead**). 12
   pieces of 1 s came from one source of 3840x2160 at 60 fps.
   - With a scale to 1920x1080, the graph took 3.8 s before. It took 4.1 s with a lead of 0.25 s, 4.6 s with 1 s and
     7.2 s with 5 s. Without a scale, each of them took 3.1 s.
   - The peak of the memory was 1160 MiB to 1277 MiB in all of these runs. With a conversion to 10 bits and a stop
     of 600 s, it was 302 MiB to 308 MiB before and 298 MiB to 304 MiB after.
6. **A graph that FFmpeg builds again.** When the pictures of a source change their size or their pixel format,
   FFmpeg builds the graph again in the middle of a piece. The files were MPEG-TS and FLV. They changed the size, or
   changed from 4:2:0 to 4:2:2 and back.
   - Before, each export with a change inside a piece failed.
   - A first form of the new chain cut with `trim=start_pts=0` behind `fps`. The first graph wrote the frames up to
     the change, and the second graph wrote the others. An export of a piece across a change to 4:2:2 and one more
     piece then had the planned count. But its second piece started one frame late. `concat` calculates the length
     of a piece from its number of frames and its last time, and that is right only for a piece that starts at 0.
   - After, with the `select` of this record, each export with a change inside a piece fails again. Each other
     export of these files has the same result as before.
   - The check does not find each such change. 13 or 84 short pieces of a source at 60 fps went to 24 fps, and the
     size changed at the In point of a piece or beside it. 7 of 8 exports passed, and the sound of the later pieces
     was 67 ms to 87 ms behind its pictures. With one size, it was at -16 ms to +3 ms. These results were equal before
     and after. The new graph gives no frame of a piece that is complete. `concat` then takes the length of that piece
     from its audio alone.
7. **Very short exports.** One picture of a source at 30 fps is a third of a frame at 10 fps, so the planned count
   was 0.
   - Before, an export of one such piece had one frame. An export of two such pieces failed in the audio process.
   - The new chain with a count of 0 wrote a file without a picture, and the check of the count accepted it.
   - After, both exports have one frame. In 27 graphs of such pieces, the chain gave the picture on screen at the In
     point each time. Without `eof_action=pass`, 11 of the 27 graphs gave no picture.
   - `eof_action=pass` in each piece is not safe. A source at 30 fps ended in the data of its last picture, and the
     output had 25 fps. The option repeated the picture in front of the lost one, and the count was right. FFmpeg
     ends with success after such a file. Without the option, the piece has one frame too few, as before.
8. **The frames that FFmpeg adds behind the graph.** FFmpeg can write a frame again or leave one out, so that each
   frame of the output has its own time. `-progress` gives the number of these frames as `dup_frames` and
   `drop_frames`, and `frame` counts what FFmpeg wrote. In an MP4, versions 4.4 and 6.1 fill each hole. Versions 7.1
   and 9.1 did not do this here.
   - Three pieces of 1.1 s at 30 fps went to 24 fps. Each piece has 26 frames. But the audio of a piece is longer
     than its video, so one frame of the output has no picture of its own. Versions 4.4 and 6.1 wrote 79 frames for a
     plan of 78, with `dup_frames=1`. This output is right.
   - A piece of 60 frames was across a change of the picture size, and a piece of 30 frames came after it. The graph
     gave 59 of the 90 frames. Versions 7.1 and 9.1 wrote 59. Versions 4.4 and 6.1 added 31, so `frame` was 90, as in
     the plan, but the pictures were wrong.
   - Versions 4.4 and 6.1 ran 727 random exports to MP4 with pieces of 1 to 30 pictures. FFmpeg dropped frames in 26
     of them, and `frame` was below the plan in each of the 26. The other 701 had the right pictures.
   - But FFmpeg can also drop one frame and repeat another one. With version 6.1, a source of 50 fps went to 30 fps.
     The export had 7 pieces of one picture, 7 pieces of 4 pictures and a piece of 1 s. The picture of one short piece
     was not in the output, but `frame` was the planned count.
   - The sum `frame + drop_frames - dup_frames` is not exact. In an export with a plan of 9 frames, one piece had no
     frame, and the graph gave 8. Version 6.1 wrote `frame=9`, `dup_frames=2` and `drop_frames=2`.
   - The 64 exports of measurement 1 and the 40 exports of measurement 3 ran again to MP4 with versions 4.4, 6.1 and
     7.1. All had the count and the expected pictures after. In the files of measurement 6 with three sizes or three
     pixel formats, each export with a change inside a piece failed.
9. **The end of a clip.** FLV, MKV, MP4 and MPEG-TS files at 30, 50, 59.94 and 60 fps went to 15, 20, 24, 25 or 30 fps.
   The first piece of each export had the last 1 to 12 pictures of the file.
   - FLV and MKV count in milliseconds, so they cannot hold the length of a picture at 60 fps. For the last picture,
     the probe of QuipClip takes 17 ms. FFmpeg takes 16 ms for FLV. Versions 4.4, 6.1 and 7.1 also do this for MKV.
   - Before, 9 lengths of a piece failed for FLV, because the two ends rounded to different numbers of frames. An
     example is the last 3 pictures at 60 fps in an output at 30 fps. A first form of the new chain also failed for the
     last picture alone. After, no export failed, with versions 4.4, 6.1, 7.1 and 9.1.
   - The same exports read FLV and MKV files that ended in the data of the last picture. Before, 110 of 264 passed,
     although a picture was missing. After, 122 passed. So the count finds only a part of such losses.
10. **The place of the cut in the text of the graph.** Two MKV files of 640x360 had one pixel format. The matrix of
    one was BT.709, and that of the other was SMPTE 170M. The export had 1 s of the first file, and then a piece of
    the second one across a stop of 40 s.
    - Before, the peak of the memory was 149 MiB. A first form of the new chain had the `select` and the last `trim`
      at the end of the chain of each piece. FFmpeg then converted the matrix between these two filters, so behind
      `fps`, and the peak was 580 MiB. With these two filters directly behind the `concat` in the text, it was 149
      MiB. With versions 4.4, 6.1 and 7.1, before and after differed by 2 MiB or less.
    - 192 exports read pairs of files with three matrices, two ranges and three pixel formats, some with a scale or
      another rate. The pictures and the color tags were the same before and after in all 192. With versions 4.4, 6.1
      and 7.1, they were the same in 64 of 64 exports each.

## Decision

### The chain of the video

```
sws_flags=<flags>;[vc]format=<pix>[v];
[v0][pa0][v1][pa1]...concat=n=<count>:v=1:a=1[vc][pa];
[f<i>]select='eq(pts,0)+gte(prev_selected_n,0)',trim=end_frame=<frames>[v<i>];
...
[<input>:<videoStreamIndex>]trim=start_pts=<in - lead>:end_pts=<out>,setpts=PTS-<in>[,<fit step>],
     format=<pix>,fps=<rate>[f<i>];
...
```

- The last `trim` cuts the piece at its planned count. So no piece has more frames than the plan, and its stand-in
  in the audio process has the same number.
- The `select` and the last `trim` of all pieces stand directly behind the `concat` in the text. FFmpeg merges the
  formats of the links in the order of the text, so it converts each picture in front of `fps` (ADR 096). At the end
  of the chain of the piece, they let FFmpeg convert each repeated picture (measurement 10).
- `setpts` subtracts the In point, as the audio chain does (ADR 014 measurement 20). A negative In point renders as
  `PTS+<magnitude>`.
- `<in - lead>` is 0.25 s in front of the In point, in ticks of the source, rounded up. Frame 0 then shows the last
  picture whose rounded time is not behind frame 0 (measurement 3), also when that picture starts in front of the In
  point. The input seek starts 5 s in front of the In point (ADR 014), so the input holds these pictures.
- `select` drops the frames in front of frame 0. It passes a later frame only when it passed frame 0. So a piece
  that does not start at frame 0 writes no frame, and the check of the count reports it.

The chain adds no frame at the end of a piece. When the pictures end too early for the last frame, the count is too
small, and the export fails as before.

### The plan

The count of each piece does not change. But when all pieces round to 0, the first piece gets one frame. An export
with video then has at least one picture.

The chain of two kinds of pieces has `fps=<rate>:eof_action=pass`, which rounds the end of the video up to a full
frame:

- A piece of one frame. The chain before also gave it a frame when it had a picture.
- A piece of a source with the time base 1/1000 that has a frame less when it is 1 ms shorter (measurement 9).

### The check

The check now compares the number of frames that the graph gave to the encoder. That is `frame - dup_frames` of the
last progress block. It refuses each number that is not the planned one, also a larger one. No piece can have more
frames than its own count. So an equal sum also means that each piece has its own count.

The check also refuses each export with a dropped frame (`drop_frames`). Such a frame is a planned picture that is
not in the file.

## Rejected alternatives

- **Repeat the last picture without a limit** (`tpad=stop=-1:stop_mode=clone`), and cut at the count. Each export
  would have its count, also when the read of the source lost many pictures at the end. FFmpeg can end with success
  after an error of its demuxer. The check exists to find this.
- **Calculate the count from the times of the pictures.** The plan would need a read of all pictures near each Out
  point. The audio of the piece would also get the wrong length: up to the next picture, and not up to the Out point.
- **No lead.** With an In point between two pictures, frame 0 would have no picture, and most of these exports would
  fail.
- **A lead of 5 s.** It also covers a longer stop in front of the In point. But the fit step scales each picture of
  the lead (measurement 5).
- **`trim=start_pts=0` in place of `select`.** Measurement 6 shows a wrong output that nothing reports.
- **`-fps_mode passthrough`, or `-vsync 0` before version 5.1.** FFmpeg then adds no frame, and `frame` alone is the
  count of the graph. But the command would need the option of its version, and the times of the frames would need a
  new measurement for each version.
- **Compare `frame` alone with the plan.** It fails right exports and accepts wrong ones (measurement 8).
- **Compare `frame + drop_frames - dup_frames` with the plan.** It accepts exports without a planned picture
  (measurement 8).

## Consequences

- When the In and Out points lie on pictures, an export gives the same pictures as before. Only a piece whose count
  was wrong before is different (measurement 4).
- When the In point lies between two pictures, the first frame of the piece is now the picture in front of the In
  point, or the next one when its time rounds to frame 0. Before, the piece started with the next picture, and its
  video moved. The Export Frame command (ADR 069) still takes the next picture.
- At an output rate below that of the source, or in a source with uneven times, a later picture can also round to
  frame 0. The first frame of the piece is then that picture. This is as before. The Export Frame command does not
  change the rate.
- An In point more than 0.25 s behind the last picture in front of it, and not near the next one, fails with
  `frameCountMismatch`. That is an In point inside a stop, or between two pictures of a source with fewer than 4
  pictures per second. Before, an export of such a slow source could pass, with moved video. The user can move the In
  point to a picture. (Added on 2026-12-25, ADR 102: with FFmpeg 6.1 and 7.1, such an export can also never end.)
- A piece across a change of the picture size or of the pixel format normally still fails. Short pieces beside such a
  change can still pass with moved sound (measurement 6). A fix must keep the main graph from seeing the change.
  (Changed on 2026-12-25, ADR 101.) When QuipClip finds a change of the picture size or of the sample aspect ratio in
  a source, FFmpeg keeps the graph for that source. The exports of measurement 6 ran again with both records, with
  versions 4.4, 6.1, 7.1 and 9.1. Those with a change of the size had the planned count, and the sound of their later
  pieces was at -16 ms to +4 ms, as with one size. Those with a change of the pixel format had the same results as
  with this record alone. 176 more exports read files that stopped two times, and went on with another size each time.
  Some pieces started or ended in a stop. With each version, all had the expected pictures, and the sound was at
  -13.3 ms to +13.3 ms. With this record alone and version 9.1, 160 of them failed, and the other 16 showed damaged
  pictures. The first two sentences stay true for each source in which QuipClip finds no such change. That includes a
  source that changes only its pixel format, a source whose change of the size QuipClip does not find, and the sources
  that ADR 101 does not read.
- A lost picture inside a piece is not found: the picture in front of it stays on screen. This is as before. With the
  lead, this is now also true for the picture at the In point. Before, a piece of one picture failed then.
- A piece shorter than half an output frame has audio but no picture when another piece has pictures.
- The sound of a piece can still be about half an output frame away from its pictures. `fps` moves each picture to the
  nearest frame, and the output moves the first frame of the piece to the nearest one too.
- Pieces with one output frame can add more to this. `concat` gives no duration to a video of one frame (ADR 085), so
  the next piece starts at the end of the audio. Three pieces of one picture at 60 fps and a piece of 1 s went to 30
  fps. The sound of the fourth piece was 50 ms in front of its pictures. This is as before.
- FFmpeg can also drop the picture of such a piece behind the graph. The export then fails. Before, an export to MP4
  with version 6.1 or older could pass without that picture (measurement 8).
- An export of a short piece at a large size scales up to 0.25 s more pictures. Pieces that share an input also hold
  about two more pictures each. 84 pieces of one picture at 960x540 with a conversion to 10 bits took 864 MiB, and
  608 MiB before. 28 pieces of 30 pictures at 1920x1080 took 2443 MiB, and 2508 MiB before.
- FFmpeg rounds the rate of the stand-in when its numerator or its denominator is more than 1,001,000, and `fps` does
  not. At the custom rate `60000029/1000000`, the stand-in has 60 fps, which is 8.7 ms after a piece of five hours.
  This is as before.
- These results come from the behaviour of FFmpeg that its documentation does not state: the end time that `trim`
  gives to `fps`, what a new graph does, and the order in which FFmpeg merges the formats. Measurements 1, 6, 7, 8, 9
  and 10 must run again for each new release of FFmpeg that QuipClip supports. Windows was not measured.
