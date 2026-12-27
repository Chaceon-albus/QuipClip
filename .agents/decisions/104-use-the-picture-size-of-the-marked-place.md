# 104. Use the picture size of the marked place

- Status: Accepted
- Date: 2026-12-26
- Deciders: capric98
- Amends: ADR 069, ADR 101

## Context

The picture size of a source can change in the middle (ADR 101). The probe reads only the size at the start of the file.
Two parts of QuipClip still used that size for each position:

- **Export Frame** (ADR 069). An image behind a change got the size at the start of the file. FFmpeg stretched the
  picture when the aspect ratio was another one.
- **The setup step of the export dialog.** With the preset value `source`, the summary showed the size at the start of
  the file. The export writes the largest size in the marked parts.

Export Frame could also fail for an FLV. Its slice check compares the first picture with the size of the probe (ADR
046). Behind a change that the reader did not know, the check refused the slice, and the command ended with
`flvInputUnavailable`.

## Measurements

The measurements used FFmpeg 9.1 on macOS (Apple M6). "Before" is the code without this record, and "after" is the code
with it. Other work ran on the computer at the same time, so the times are not exact.

1. **Images before and after.** 16 sources (FLV, MPEG-TS, Matroska, MP4) changed at 8 s to another size, another aspect
   ratio, another SAR, or a picture in portrait. 80 Export Frame commands ran. Before, 44 images were right, and 3
   commands from an FLV failed. After, 80 images were right.
2. **Sources without a change.** 44 of these images lay in front of the change, or their source had none. Each one had
   the same bytes before and after.
3. **One graph that follows the picture.** The chain `scale=w=iw*sar:h=ih:eval=frame` gave a wrong size in two cases. A
   read that started in front of the change kept the first size. When only the SAR changed, the graph kept the first
   SAR.
4. **Keyframes with open groups.** The read of ADR 101 decodes only the keyframes. For H.264 with open groups, ffprobe
   then gave the pictures of one part out of order. `best_effort_timestamp` was wrong for half of them, and `pts` was
   right for each one. So the read put a change too late, and images near the change had the wrong size. ffprobe 4.4
   gives no `pts` here.
   - **The order.** 56 encodes had 1, 2, 3 or 5 B-frames, with and without a pyramid, 1 or 4 reference pictures, and
     frames or fields. With x264 and a pyramid, the first keyframes of each part came from the latest one to the
     earliest one. Then the times went up. With x264 without a pyramid and with x265, all times went up.
   - **A recorder that starts its times again.** The times of a part go up there, and then they drop.
5. **The time of Export Frame.** The table has the median of 5 runs in 1080p, with a load of 6 to 13 on 12 cores. The
   first three sources have one hour. The last three rows are an FLV of 2.8 GB that changes from 320x180 to 1080p at 8
   s.

   | Source                              | Before             | After           |
   | ----------------------------------- | ------------------ | --------------- |
   | MP4                                 | 659 to 707 ms      | 681 to 692 ms   |
   | MPEG-TS                             | 711 to 770 ms      | 688 to 758 ms   |
   | FLV                                 | 784 to 804 ms      | 795 to 837 ms   |
   | MP4 of 3840x2160, a shorter file    | 828 to 858 ms      | 831 to 867 ms   |
   | Matroska of one minute              | 681 to 926 ms      | 779 to 919 ms   |
   | WebM with VP9 of one minute         | 990 to 1076 ms     | 1039 to 1090 ms |
   | MPEG-TS with MPEG-2 in 1080i        | 540 to 568 ms      | 707 to 743 ms   |
   | FLV, 4 s, in front of the change    | 547 ms             | 515 ms          |
   | FLV, 12 s, behind the change        | 668 ms, wrong size | 1405 ms         |
   | FLV, 60 s to 3500 s, behind it      | it failed          | 1755 to 2331 ms |

   For MPEG-2, the read decodes each picture that is no B-frame. With a read of 12 s behind the position, the image took
   270 ms to 340 ms more than before. With 1 s, it takes about 170 ms more.

6. **The time of the read of the output size**, with a load of 20 to 46 on 12 cores. The pieces came from the same hour
   of 1080p.

   | Pieces        | MP4          | MPEG-TS      | FLV          | FLV with the change |
   | ------------- | ------------ | ------------ | ------------ | ------------------- |
   | One of 30 s   | 1.2 to 1.8 s | 1.5 to 1.8 s | 0.4 to 1.0 s | 2.3 to 6.5 s        |
   | Three of 60 s | 2.5 s        | 2.3 to 2.6 s | 1.4 to 1.5 s | 12 to 13 s          |
   | One of 58 min | 19 to 26 s   | 14 to 15 s   | 5.9 to 6.4 s | 54 s to the limit   |

## Decision

### Export Frame

The image has the display size of its own picture. This is the coded size with the SAR of the picture and the rotation
of the source, by the rule of ADR 053.

**The read of the pictures.** Export Frame takes the read of an export (ADR 101) for one piece at its position. So it
also takes the first question of that read: can the format of this source change? In a file with a header, it can change
only for H.264 and HEVC. The header must then hold several parameter sets, or the packets near the position must hold
some. When it cannot change, there is no decode of the keyframes, and the image has the size of the probe.

Four things differ from an export, because each image has a command of its own:

- A source with a rotation gets the read too.
- The read of the pictures ends 1 s behind the position, and not 12 s. When a keyframe lies in front of that end, there
  is no second read behind the position. The other two reads do not get shorter. The question whether the packets hold
  parameter sets takes 30 s of packets. The walk of the tags of an FLV goes on to the next keyframe.
- Each size is the one that the stream shows. A parameter set can crop the pictures on the left. ffprobe can then give
  some columns too many, such as 712 for a stream of 704. With the option `-flags unaligned`, it gives 704. The filter
  graph of ffmpeg gets 704 without an option. The read of an export does not have this option, because this record does
  not change it. (Changed on 2026-12-27: the graph gets 704 since FFmpeg 7.1. When a successful `ffmpeg -version` names
  libavcodec 61.19 or later, the read of an export has the option too, see ADR 101.)
- An FLV slice that passed its first check needs no proof of its head. FFmpeg decodes the image with the same head, so
  the read shows the pictures that FFmpeg decodes.

The format in force is the one of the last part that starts at the PTS or in front of it. When there is no such part,
the first part counts, as at the start of a piece.

**The picture of a request.** The page sends the time of a frame that a frame callback confirmed (ADR 003). Chromium
gives that time in whole microseconds, and it can round it up or down. The tick of the time base can be shorter. The PTS
of the request can then differ from the PTS of the picture, by less than 1 µs. So the picture of a request is the one
whose PTS lies less than 1 µs from the PTS of the request, on both sides. The tolerance is the largest number of ticks
that is shorter than 1 µs:

- `trim` starts at the PTS of the request less the tolerance. Before this record, a request behind its picture gave the
  next picture.
- A part counts for the size when it starts at the PTS plus the tolerance or in front of it.

With a tick of 1 µs or longer, the tolerance is 0. The command then stays the same, and a part that starts one tick
behind the PTS does not count.

**The time of the read.** For an FLV, the read comes in front of FFmpeg. The tag headers near the position mostly show
that nothing changes, and then there is no decode. For each other file, the read runs beside FFmpeg. When FFmpeg fails,
the read stops.

**The second process.** FFmpeg runs the command of ADR 069 with the size of the probe. When the read then gives another
display size, FFmpeg runs one more time with that size. So a source without a change keeps its command and the bytes of
its image, when its tick is 1 µs or longer. It also does not wait for a read first. An FLV needs only one process,
because its size is known before.

**A read that fails.** For a file that is no FLV, the image keeps the size of the probe, and the reason goes to the log.
For an FLV, the walk of the tags near the position can fail, and so can the decode near a change or behind a scan. The
size of the probe is then in doubt, so the command fails with `flvInputUnavailable`.

**The slice of an FLV.** The first check does not change. When it refuses the slice, the reader walks the tag headers in
front of the slice. The walk must prove the head of the slice by the rules of ADR 101. After 60 s, QuipClip tells it to
stop. A walk that ends at that moment with a proof still counts.

- With a proof, QuipClip writes the head again. The second check then accepts a picture of each size.
- Without a proof, or after such a stop, the command fails with `flvInputUnavailable`, as before.

The walk reads the headers of the tags, the configurations and the parameter sets. FFmpeg never reads the whole file.

### The time of a keyframe

The read of the pictures takes `pts` as the time of a keyframe, and `best_effort_timestamp` only when there is no `pts`.

A part starts at its first keyframe. While the times go down from that keyframe on, the start goes down with them. It
stops at the first time that goes up, and it never goes down to a picture in front of the part. So the read finds the
start of a part with open groups. A recorder that starts its times again does not move a start (measurement 4).

An export uses the same read, so its parts get the right times too. A source with one format still gives one part, so
its export does not change.

### The size in the export dialog

The summary shows the size that the export writes. The answer comes from the export itself. The command
`read_output_size` runs the preparation of an export up to its plan, for the video alone and with no output path. It
gives the canvas of the plan. It gives no size when the plan has no canvas, and the row then keeps the size of the page.

An export goes on when the read of the pictures fails, and its plan then does not know the change. The preparation
records such a failure, and `read_output_size` then gives an error in place of an answer.

The dialog opens at once with the size that the page knows. The row changes only when the answer is another size. There
is no text for a read that runs or that fails.

The page starts the read only while all of these conditions are true:

- The setup step is open.
- The export writes video.
- The preset can export, and it has the resolution `source`.
- No export runs.

These rules keep the load low:

- One read counts at a time. A new read stops the one before.
- Other pieces, another source, another preset, or the close of the dialog make a read old. The page stops it and
  ignores its answer. Two presets with the resolution `source` have the same answer, so a change between them starts no
  read.
- The page keeps the last 50 answers, by the files with their revisions and the pieces. It does not read them again.
- A failed read is not tried again while the page follows the setup step. The page stops that at a close of the dialog,
  and also at a change to a fixed resolution or to an export without video. After that, it tries again.
- After "Export anyway" with a replaced file, the request has no revision of that file. The page forgets such an answer
  when it stops to follow the setup step. So the row can go back to the size of the page while the dialog closes.
- A read ends after 60 s.
- A page load and the exit stop the read. The exit does not wait for it, because it writes only into the cache
  directory.

**The start of an export.** `start_export` puts the run into the queue. It then sets the stop flag of the read, and it
waits for nothing. A read first takes its place, and then it looks at the queue. It does not start while a run holds the
slot. So in each order, one of the two rules stops the read.

## Rejected alternatives

- **One graph that follows the picture.** It gave wrong sizes (measurement 3), and it changes the command of each
  source.
- **A read of the format in front of FFmpeg.** Each image of a file that is no FLV would then wait 0.1 s to 0.4 s more.
- **A decode of the keyframes of each source.** VP9 has no option for its keyframes alone, so an image took more than
  three times as long.
- **The earliest keyframe as the start of a part.** A recorder that starts its times again then moved a change into the
  pieces in front of it, also in an export.
- **A tolerance of one tick around the PTS of the image.** A recorder can write the first new picture 1 ms behind the
  last old one, and that is one tick of an FLV. The last old picture would then get the new size.
- **The scan of ADR 098 for the slice.** It gives no proof, and FFmpeg can decode through a wrong head with no error
  (ADR 101).
- **A second copy of the rules in TypeScript.** The two copies could differ, and the page cannot read the pictures.
- **A text such as "checking" in the row.** Most sources do not change, so the text would appear and go for no reason.
- **A longer limit for the read of the dialog.** Only very long pieces behind a change need it. An export of such a
  piece runs for minutes, and the read would use the computer for that time.

## Consequences

- An image of Export Frame has the size and the shape of its own picture. In one source, two images can have two sizes.
- Export Frame works behind a change in an FLV when the tags prove the head. It then also takes the time of the walk and
  of the read.
- The dialog and the export agree on the size when the read ends before the user starts the export.
- When the read reaches 60 s, or when it fails, the dialog keeps the size at the start of the file. The export still
  writes the right size. This can occur with an hour or more in 1080p behind a change (measurement 6).
- A stopped read can overlap with the start of an export for about 0.1 s, because it looks at its stop flag at
  intervals.
- Export Frame can take a little longer than before, because ffprobe runs beside FFmpeg. For MPEG-2 in 1080i, it is
  about 170 ms (measurement 5).
- In a file that is no FLV, the read of the pictures asks for about 18 s. It can read more. A seek can land earlier.
  Without a keyframe there, a second read takes up to 1000 packets from the position on. In front of it, the question
  whether the packets hold parameter sets can take 30 s of packets. On a slow network share, all of this can take longer
  than FFmpeg, and the image then waits for it.
- These cases stay as before:
  - A copy in Matroska or MP4 has one aspect ratio in its header. FFmpeg takes it in place of the one of the pictures.
    So a change of only the SAR has no effect there, as in an export.
  - An H.264 FLV can have two sizes that the decoder takes for the same, such as 1920x1080 and 1920x1088 (ADR 101). An
    image shortly behind such a change can then have the first of them.
  - After "Export anyway" with a replaced file, the page still has the size of the file that it opened. When the new
    file has one size, the plan has no canvas, and the row shows the old size.
  - A keyframe that lies more than 17 s in front of the position is not found. The size is then the one of the next
    keyframe.
  - A slice whose head is wrong can pass the first check when its pictures have the size of the probe.
- A parameter set can crop the pictures on the left. An export and the dialog can then take a width that is some columns
  too large, such as 712 for 704, as before this record. An image has the right width. (Changed on 2026-12-27: when a
  successful `ffmpeg -version` names libavcodec 61.19 or later, the export and the dialog have the right width too, see
  ADR 101.)
- A part can have one keyframe, and then the times of the recorder start again behind the part before. This looks like
  open groups, so the start of that part goes down too far.
- The numbers of the reads come from the clock of the computer. When the clock goes back and the page then loads again,
  the dialog shows no answer until the clock reaches the old time.
- The read of the dialog leaves out the audio. An FLV whose slices fail only because of their audio can thus have
  another answer than the export. No measurement showed this.
- The measurements cover no other version of FFmpeg, and not Windows.
