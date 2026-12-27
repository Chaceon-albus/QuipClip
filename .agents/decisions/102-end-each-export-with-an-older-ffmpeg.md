# 102. End each export with an older FFmpeg

- Status: Accepted
- Date: 2026-12-25
- Deciders: capric98
- Amends: ADR 014, ADR 016, ADR 043, ADR 055, ADR 096, ADR 098, ADR 099, ADR 100, ADR 101
- Amended by: ADR 105

## Context

Two kinds of exports never ended with some versions of FFmpeg. The progress stopped, no error came, and only the Stop
of the user ended the export. An export has no time limit on purpose, as `ffmpeg/export/process.rs` states.

- **Case 1.** A piece that is shorter than half an output frame has a planned count of 0 pictures (ADR 100). An export
  with such a piece could stop with versions 6.1 and 7.1.
- **Case 2.** The pixel format of a source changes, and its picture size stays. An export with a later piece behind
  the change could stop with version 7.1.

The user set these limits for the fix:

- An export without one of the two cases keeps its command and its graph.
- The results with versions 4.4 and 9.1 stay the same.

## Causes

The source code of FFmpeg shows both causes. The measurements below agree with it.

**Case 1: the filter `concat` waits for itself.** When the audio of a segment is shorter than its video, `concat`
writes silence up to the end of the video. Some versions keep this silence for the next request. The next segment can
then have no picture at all. The request for a picture finds the end of this segment, and `concat` writes the kept
silence in its place. It does not ask to run again. So the output for the pictures gets nothing, and FFmpeg waits.

The case needs all of these:

- A piece has two pictures or more. `concat` gives no duration to a video of one picture (ADR 085).
- The video of this piece is longer than its audio by half a sample or more. The count of the pictures is a rounded
  number. So about half of the pieces have a longer video when their length is not a whole number of output frames.
- The next piece has no picture.

The encoder and the audio process both have such a `concat` (ADR 043).

**Case 2: FFmpeg forgets which inputs have ended.** FFmpeg builds the filter graph again when a picture has another
size, pixel format, color range or color matrix. The `trim` of a piece ends its input at the Out point, and FFmpeg then
reads this input no more. Some versions do not tell this to the new graph. The new graph asks for a picture of the
ended input, and FFmpeg waits for it for ever. When FFmpeg reads an input to the end of its file, it tells the new
graph about this end.

FFmpeg reads some pictures of each input before it needs them. When another input has only a few pictures in front of
its Out point, it can end while FFmpeg makes the first piece. It can also have no picture there at all: the source can
start behind the Out point, or the seek can end in a gap of the source. A change in the input of the first piece then
has the same effect.

This table gives the versions. The author read the code at the end of each release branch.

| Fault  | Release branches with the fault | Without the fault                             |
| ------ | ------------------------------- | --------------------------------------------- |
| Case 1 | 5.1, 6.1, 7.1                   | 4.4, 5.0, 6.0, 7.0, 8.0, 8.1, 9.0, 9.1        |
| Case 2 | 7.0, 7.1, 8.0                   | 4.4, 5.0, 5.1, 6.0, 6.1, 8.1.4, 9.0.3 and 9.1 |

The first releases of the branches 5.1, 6.1 and 7.1 did not have the fault of case 1. The first releases of the
branches 8.1 and 9.0 still had the fault of case 2.

## Measurements

The measurements used FFmpeg 4.4.9, 6.1.7, 7.1.6 and 9.1 on macOS (Apple M6). "Before" is the code without this record,
and "after" is the code with it. Each comparison looks at the text of the commands and the graphs, at each decoded
picture with its time, and at each decoded sample.

1. **Case 1, random exports.** 118 random exports ran before and after with the four versions. 92 of them had a piece
   without a picture. 20 of these got other stand-ins.
   - Before, 17 of these 20 did not end with 6.1, and the same number with 7.1. After, all ended.
   - Where an export ended before, its pictures, their times and its samples were the same after, with each version.
   - The other 98 exports kept their commands, their graphs and their end.
2. **Case 1, other rates.** 146 exports had an output rate such as 30000/1001 or 2399999/100000, another sample rate
   than the source, or a source whose audio stream holds no packets. 20 of them had pieces of 0.5 ms to 13 ms and an
   output rate up to 1000 fps.
   - Before, 38 of them did not end with 6.1, and the same number with 7.1. After, all ended.
   - In one more export, all inputs ended with their files, and the second of three pieces had no picture. Before, 7.1
     failed in 37 of 40 runs with "Assertion best_input >= 0 failed". After, 40 of 40 runs ended well.
   - Where an export ended before, its pictures, their times and its samples were the same after.
   - With 4.4 and 9.1, each encoder kept its command and its graph. Only the graph of the audio process was another one.
     An export of silence has no such process there.
   - The source `color` rounded a rate such as 2399999/100000 to 24 with each version. The calculation of QuipClip gave
     the same number for 60 rates. In `fps`, only 4.4 rounded the rate.
   - The audio process of an export of silence has no input. 360 graphs of such a process with 2 to 84 pieces ran with
     6.1 and 7.1, and most of them ran on a busy computer. Each run ended, and both versions gave the same count of
     samples.
   - A script in front of 9.1 refused the encoder `pcm_f32le`, which an export of silence does not need. All 12 exports
     of silence ended, and their commands and their output stayed.
3. **Case 2, one change.** 12 MPEG-TS files of 16 s had one change at 8 s: five of the pixel format, and seven of the
   color range, the color matrix, or of more than one value. Each export had two pieces, one of them behind the change
   or across it. A second set had another output size.
   - Before, all 48 exports did not end with 7.1. After, all ended with the planned pictures.
   - A script compared the pictures of 7.1 with those of the other versions. The pieces lay in front of the change and
     behind it, and the output had the size of the source. For 7 of the 12 files, the pictures were those of 6.1. The
     other 5 had a change of the range or of the matrix. Their pictures behind the change were 4 to 7 levels away from
     those of 6.1 on average, and less than 0.2 levels away from those of 9.1.
   - One of the 7 files changes from no matrix to BT.709. Its pictures behind the change were 6 levels away from those
     of 9.1.
   - In 12 more exports, the first piece was behind the change, and the second one was near the start of the source.
     They ended before with 7.1. After, they had the option of this record, and their pictures were the same.
   - 4.4, 6.1 and 9.1 kept each command, graph and picture. An export that failed before failed after with the same
     code.
4. **Case 2, random exports.** 45 random exports used one or two of these files. They had 2 to 89 pieces.
   - Before, 19 of them did not end with 7.1. After, 18 of these ended with the planned pictures. The other one failed
     with `frameCountMismatch`, and it also failed with 4.4, 6.1 and 9.1.
   - Each export that ended before with 7.1 gave the same output after. Two of them got the option of this record, and
     the others kept their commands. Three exports that failed before with 7.1 ended after.
   - 4.4, 6.1 and 9.1 kept each command, graph and output.
5. **Case 2, shared inputs.** 14 more exports had 84 to 95 pieces, so several pieces read one input (ADR 055).
   - Before, 7 of them did not end with 7.1, and the other 7 failed. After, all ended with the planned pictures.
   - 4.4, 6.1 and 9.1 kept each command, graph and output.
6. **Case 2, other files.** 52 random exports used two more sets of files. The first set had H.264 and HEVC with
   B-frames, and half of its files had open groups of pictures. The second set had HEVC, VP9, AV1, ProRes, MPEG-2 and
   MPEG-4.
   - Before, 29 of them did not end with 7.1. After, 20 of these ended with the planned pictures. The other 9 failed
     with `frameCountMismatch`, and each of them also failed with 4.4, 6.1 and 9.1. Four exports that failed before
     with 7.1 ended after.
   - 4.4, 6.1 and 9.1 kept each command, graph and output.
7. **A turned source.** FFmpeg turns the pictures of a source with a rotation. With a change of the pixel format, 4.4,
   6.1 and 9.1 gave `frameCountMismatch` for a piece behind the change and for a piece across it. 7.1 did not end.
8. **The option without a need.** The exports had `-reinit_filter 0` and a `scale` in front of `format`. For
   each change of the pixel format, 4.4, 6.1 and 9.1 then gave the same pictures as without them. For a change of the
   range or the matrix, 9.1 gave other pictures in 2 of 14 exports.
9. **The probes of the faults.** The probe of case 1 gives its answer with versions 6.1 and 7.1 by a wait, and with 4.4
   and 9.1 by an end. It did this in each of 510 runs with each version, and most of them ran on a busy computer. The
   longest run that ended took 0.38 s. A simpler form of this probe did not find the fault with each version. For
   example, 6.1 and 7.1 ended without the `fps` filters.

   The probe of case 2 gives its answer with version 7.1 by a wait, and with the others by an end.
   - With a very slow first input, a change behind 15 pictures of the second input gave the wrong answer. A change
     behind 20 or more did not. The probe has 200 of them.
   - On a busy computer, 7.1 waited in each of 1040 runs. 4.4, 6.1 and 9.1 ended well in each of 2074 runs, after at
     most 0.15 s.
10. **The question about an input.** The question of this record has a quick read and a decode of each picture. A script
    compared the two with the log of FFmpeg, which names each new graph. It used 122 files with 14 pairs of a seek
    point and an Out point for each, which gives 1708 inputs. It ran with 7.1 and with 9.1.
    - The decode agreed with the log for each input. In 2 inputs, FFmpeg could decode no picture. The decode and the
      log also agreed for each new graph on whether the change is late (see question 3 below).
    - The quick read found a change in each input of its codecs with a new graph: 757 with 7.1, and 771 with 9.1. It
      also found one in 177 inputs with 7.1 and 185 with 9.1 where FFmpeg kept its graph. Most of them are H.264 inputs
      that start behind a change, so the container has another parameter set than their packets. Only the decode takes
      time there, and it gave the right answer. The quick read gave no answer for 50 inputs with each version, so only
      the decode could answer there.
    - For 10 minutes of H.264 with 1920x1080 pictures, the quick read took 0.2 s and the decode took 4 s.
11. **An input that ends in front of all pieces.** The source of the second piece started behind the Out point of this
    piece. The input of the first piece had a change. Before, each of these exports did not end with 7.1. After, each
    one ended, or it failed with `frameCountMismatch` as with 9.1.
12. **Many runs.** Four exports of measurement 3 ran 40 times each on a busy computer with 7.1. Each run ended.
13. **Cases from the review.** Each case ran before and after with the four versions.
    - The header of an MP4 had two parameter sets, and its packets had none. The pictures changed from one set to the
      other. Before, the export did not end with 7.1. After, it ended with the planned pictures.
    - The input of the second of three pieces started in a gap of its source, and the input of the first piece had a
      change. The result was the same as in the first case.
    - The pixel format of a VP9 source changed, and its size changed behind that. Before, the export did not end with
      7.1. After, it failed before the start. The other versions failed with `ffmpegProcessFailed`, as before.
    - The pixel format of an MPEG-TS changed, and its times started again there. Before, the export did not end with
      7.1. After, it ended with the planned pictures. The other versions failed with `frameCountMismatch`, as before.
    - The matrix of an MPEG-2 source changed, and its pictures got one row more behind that. Before, the export did not
      end with 7.1. After, it failed before the start. The other versions failed with `frameCountMismatch`, as before.
    - The pixel format of an H.264 source changed every 19 pictures up to the end of the file. The command of question
      3 wrote more than 1 MiB, most of it behind the Out point. Before, 2 of 2 exports did not end with 7.1. After, both
      ended with the planned pictures. With 6.1 and 9.1, they failed with `frameCountMismatch`, as before.
    - The matrix of three MPEG-2 sources changed at 10 s, in a part with one keyframe, and the piece ended in this
      part. Behind it, the size changed, or the pictures became interlaced. The last part had the format of the first
      one. With 7.1, 3 of 3 exports did not end before. They also did not end with a quick read of the keyframes,
      because it did not show the one with the other matrix. With the flag `low_delay`, the quick read showed it. But
      this flag also showed an unchanged picture at the Out point that the export loses, one picture in front of a
      change. 4 of 4 exports from that source did not end. With a decode of each picture, all exports from the four
      sources ended with the planned pictures. This decode took 0.5 s for 60 s of 1080p25.
    - The audio of two pieces was silence of 67 samples, and the encoder was `wavpack`. All versions gave the same
      output before and after.
    - The matrix of the first input changed. The second input had 150 pictures, and their size changed behind 75 of
      them. The export ended before with 7.1. After, it had the same command, and its pictures were the same.
    - The pixel format of a turned source changed in front of the first piece, and the second piece had 75 pictures.
      In a second export, the size of an MPEG-2 source changed there. Both ended with all versions, before and after.
    - Six pieces of silence had one piece without a picture, and the encoder was AAC at 44100 Hz. Before, the export did
      not end with 6.1 and 7.1. After, it ended. 4.4 and 9.1 kept its command, and each packet had the same time.
14. **The pictures that FFmpeg reads ahead.** The input of the first piece had a change, and two or six more inputs
    came behind it. They had seven codecs. A script counted the pictures of these inputs that 7.1 read before the
    change.
    - With 4 commands at a time, no input of 620 runs had more than 19.
    - With 24 or 48 commands at a time, the largest number in 2640 runs was 62. In 960 of these runs, the script also
      counted the runs above 19: there were 13.
    - 17 exports had such a first piece, and one other piece with 1 to 30 pictures. Before, 12 of them did not end with
      7.1, and the other 5 failed with `frameCountMismatch`. After, all ended with the planned pictures in each of 6
      runs. With 9.1, all failed with `frameCountMismatch` before and after.
15. **The place of the change.** Each picture of a turned source was a keyframe, and the pixel format changed at 8 s. So
    the number of pictures in front of the change was exact. The table gives the exports that ended well with 7.1, with
    the code before this record. The others did not end, or they failed with `frameCountMismatch`.

    | Input with the change | Pictures in front of the change | Pictures of the other input | Ended well |
    | --------------------- | ------------------------------- | --------------------------- | ---------- |
    | Of a later piece      | 1 to 10                         | Many                        | 120 of 120 |
    | Of a later piece      | 12 to 18                        | Many                        | 73 of 80   |
    | Of a later piece      | 20 to 50                        | Many                        | 0 of 80    |
    | Of the first piece    | 5                               | 2 to 50                     | 66 of 66   |
    | Of the first piece    | 25 or 100                       | 2 to 18                     | 0 of 96    |
    | Of the first piece    | 25 or 100                       | 20 to 50                    | 36 of 36   |

    - 168 of the 280 exports with a later piece ran on a busy computer.
    - **Other numbers of processors.** The table is from a computer with 12 cores. The option `-cpucount` gives FFmpeg
      another number, and this changes the number of its threads. The commands were the same, but for this option. The
      change was behind 20 to 100 pictures of the input of the first piece, and the other input had 1 to 19 pictures.
      - With the other input as the last one, 0 of 288 runs waited. With 8 or 12 processors, all 144 lost the pictures
        of that input. With 2 or 4 processors and 17 or 19 pictures in that input, 46 of 48 ended well.
      - With the change in the input of a later piece, behind 20 to 30 pictures, 0 of 168 runs ended. They had 2 to 24
        processors.
    - **A short input with another input behind it.** The short input had 11 codecs. The change was in the input of the
      first piece, or in the first 10 pictures of the input of the last piece. The runs had 2, 4 or 12 processors.
      - With 10 pictures or less in the short input, many runs waited, and most of the others lost pictures.
      - With 12 to 25 pictures and the 10 codecs that compress, 750 of 750 runs ended well.
      - With 12 to 19 pictures of raw video, 8 of 426 runs waited. FFmpeg decodes such pictures at once.
    - After, no export in the third row started. The exports in the fifth row ended as before. They get an error before
      the start only when the short input has less than 12 pictures and another input is behind it.
16. **Two changes, and an input with few pictures.** These exports are like the ones of measurement 15, on a computer
    with 12 cores and mostly no other work. "Few" is less than 20 pictures. "Late" is a change behind 25 or 100
    pictures.
    - **Two changes in the input of a later piece:** with less than 20 pictures in total in front of the last change, 60
      of 60 exports ended well. With 20 or more, 0 of 40 did.
    - **A late change in the input of the first piece, and an input with few pictures but no planned one:** 18 of 18
      exports ended well when no other input had a piece behind that input. With an input of many pictures behind it, 0
      of 36 ended.
    - **The same with a second input with few pictures behind the first one:** 42 of 50 exports ended well. The other 8
      waited. There, the first input had 1 or 5 pictures, and the second one had 19.
    - **A change in the first 20 pictures of a later piece, and an input with few pictures between the two pieces:**
      with 1 to 8 pictures in that input, 0 of 160 exports ended, also with one picture in front of the change. With
      12 to 19 pictures, 84 of 84 ended well with a change behind 1 to 16 pictures.
    - **The same with 1 or 4 decoder threads:** with 12 pictures in that input and a change behind 15 pictures, 1 of 6
      exports ended well. With the usual number of threads, 3 of 3 did. So these limits depend on the computer.
    - **An input that ends with its file:** the first piece had no planned picture, and it was at the end of the file.
      The input of a later piece had a late change. 8 of 8 exports ended well.
    - **A source whose times start again:** its input had 2 pictures in front of the first one that ends it, and more
      behind the new start. It was between two pieces of a source with a late change. Before, 7.1 wrote a file with
      wrong pictures. After, the export failed before the start. With 4.4, 6.1 and 9.1, it failed with
      `frameCountMismatch`.
    - **84 pieces of two sources:** 83 pieces had one input, and the input of the other piece had a late change. With
      pieces of the first input on both sides, 2 of 2 exports ended well, before and after. With all of them in front, 0
      of 2 ended before. After, 2 of 2 failed before the start. With 6.1 and 9.1, they failed with `frameCountMismatch`.
    - After, none of these exports waited.
17. **Short audio and another sample rate.** Silence of 7243 lengths went through conversions between random rates from
    8000 Hz to 192000 Hz. All four versions gave the same counts of samples. These are counts at the lower one of the
    two rates:
    - The longest silence that gave no sample had 23.2 samples.
    - With 24 to 32 samples, up to 5 samples were missing.
    - The calculation of QuipClip never gave more samples than FFmpeg. With 24 samples or more, it gave at most 3
      samples less.
    - 40 random exports had a piece with 76 to 152 samples in front of a piece without a picture. They ran with 6.1 and
      7.1. In 22 of them, the conversion gave no sample for the piece. These 22 ended before and after. Of the other 18,
      2 did not end before with each version. After, all ended.
18. **An input that ends with its file.** The first piece was at the end of its file, and the input of the second piece
    had a late change. This ran with 7.1, except where the text names other versions.
    - Before, 26 of 26 exports ended with an Out point at the end of the file. With one picture or more behind the Out
      point, 0 of 74 did.
    - 220 random exports had one to three pieces from such files, and one piece from a source with a change. Some
      of the other pieces had one picture behind their Out point. After, no export waited. 145 of the 147 exports that
      ended before had the same pictures after. The other 2 are the exception of short files under "Consequences".
    - 80 more random exports had one picture behind the Out point of half of the other pieces. After, no export waited.
      Of the 49 exports that ended before, 44 had the same pictures and the same options after. The other 5 had a short
      file as under "Consequences": 3 got the option, and 2 got an error.
    - 90 more random exports ran with 4.4, 6.1 and 9.1. After, no export waited. The 72 exports that ended before had
      the same pictures after.
    - The first piece was at the end of its file, and the input of the second piece had a late change. The third piece
      had one picture, and more pictures were behind its Out point. Before, 0 of 9 exports from a turned source ended.
      After, all 9 failed before the start. With 6.1 and 9.1, they failed with `frameCountMismatch`. With a source that
      is not turned, 3 of 3 failed before, and 3 of 3 ended well after.
    - An MP4 had an edit list that ends in front of its last picture. FFmpeg decoded 120 pictures, but the command also
      found the packet of the hidden one. In an AVI with B-frames, no packet had a presentation time. FFmpeg calculated
      times that were 2 pictures later than the decoding times of the packets.

## Decision

### Case 1: other lengths of the stand-ins

Each process has stand-ins for the other half of the export (ADR 043). Only they change, so each picture and each sample
of the output stays. An export has case 1 when it has a piece for which all of these are true:

- The piece has two planned pictures or more.
- The next piece has no planned picture.
- The video of the piece is longer than its audio by half a sample of the output or more. The code calculates the length
  of the video as `concat` does. A conversion of the sample rate can lose samples of a very short piece. The code
  calculates the loss too (measurement 17). An export near the limit also counts.

The source `color` makes the stand-in for the video, and it rounds a rate such as 2399999/100000. So this video can have
another length than the one of the encoder. The code calculates the rounded rate too, and it looks at each process with
the rate of its own video.

For an export of case 1, QuipClip asks the installed FFmpeg whether it has the fault of case 1. The question is a small
command with the form of an export of silence. It has three pieces, and the second one has no picture. An FFmpeg without
the fault ends. The rules of question 2 below apply to it too: the limit of 2 s, the meaning of each end, and the answer
that stays in memory.

- **The encoder** changes only with an FFmpeg that has the fault. The stand-in for the audio of the piece then ends
  together with its video. A last filter moves its times:
  `asettb=1/1000000,asetpts='max(PTS,<end>-round(NB_SAMPLES*1000000/<rate>))'`. `concat` then has no silence to write.
  When the conversion leaves no sample, there is no time to move, and `concat` writes the silence. This does not stop
  the export. FFmpeg first asks for the output with the earliest time. Here this is the audio, because its last time is
  in front of the piece (measurement 17).
- **The audio process** changes with each FFmpeg. The stand-in for the video of the next piece has one picture in place
  of none. `concat` gives no duration to one picture. So it writes the silence as before, and it has a picture to give.
  The audio for a recognition or a loudness measurement comes from this process too, without the question.

**An export of silence.** An export whose audio is all silence has one graph for both streams (ADR 043). Such a graph
has no stand-ins. With an FFmpeg that has the fault, an export of case 1 of this kind gets the two processes with their
stand-ins. Its encoder keeps the options of an encoder that reads the graph, so `flac` and `wavpack` keep their block
size (ADR 099). With another FFmpeg, it keeps its command and its graph.

The graph of one process has the exact rate. So the stand-ins for the video of an export of silence get an `fps` with
this rate when `color` rounds it. An export that reads the audio of a source keeps its stand-ins as they are.

### Case 2: keep the graph with an FFmpeg that has the fault

Three questions decide for each input of the encoder. The later ones are only necessary after a yes. (Changed on
2026-12-26, ADR 105: with FFmpeg 9.1, an input with a piece across a change of the colors also keeps its graph. That is
for another reason, and it needs none of these questions.)

1. **Can another input end in front of a change in this input?** The plan gives a yes when the last piece of the input
   comes behind the first piece of another input. For the input of the first piece, another input with few pictures can
   give the yes. So a command reads the first 100 pictures of each other input, after a yes to question 2. When they are
   not all in front of the last Out point of their input, the answer is a yes. An input without an answer counts as one
   with more pictures. The first picture that is not in front of this Out point ends the count, as it ends the input in
   the export. The times of a source can start again behind this picture. The command also tells whether there are 12
   pictures, and the action below uses this for each input. It keeps its graph with each input, because the filters of a
   new graph would start to count again.

   FFmpeg sets no limit for the pictures that it reads ahead, so the 100 are a judgement (measurement 14). An input
   starts 5 s in front of its In point, and these are 120 pictures at 24 fps. So with 24 fps or more, most inputs have
   more than 100. A source whose picture size changes needs no question, because its inputs already keep the graph
   (ADR 101).

   FFmpeg remembers the end of an input that ends with its file (measurement 18). So such an input does not count. It
   has no packet that is not in front of its last Out point. A command looks for such a packet and decodes nothing. It
   comes after a yes to question 3, because almost no input has a change. When all inputs in front of this input end
   with their files, this input is like the one of the first piece. An input with few pictures can then still give the
   yes.
2. **Does the installed FFmpeg have the fault?** QuipClip asks it, as ADR 098 does. One small command has two inputs of
   the source `color`. The first one never ends by itself, and `trim` ends it after one picture. The pictures of the
   second one then change their size. An FFmpeg without the fault ends. The probe has a limit of 2 s, and only an FFmpeg
   that does not end before it has the fault. An end with an error is a no, because a build can lack a part of the
   probe that the export does not need. The answer stays in memory for this binary.
3. **Does this FFmpeg build a new graph in this input?** Each command opens the input with the arguments of the export,
   so the decoder starts at the same packet. A quick read comes first:
   - **H.264:** a command compares the sequence parameter sets of all packets and the one of the container. It decodes
     nothing. No picture has another size or other colors without another parameter set. Versions before 7.0 do not
     show a new head inside an FLV or an MP4 here. This does no harm, because they do not have the fault. One packet can
     have two parameter sets, and all packets the same two. The container can also have one more than the packets. So
     when the packets agree, another command writes the sets of the container and of one packet. Two different sets
     count as a change.
   - **VP9 and AV1:** there is no quick read, because a picture between two keyframes can have another size.
   - **MPEG-1, MPEG-2 and MPEG-4:** there is no quick read. Their decoders hold one picture back, and they lose it when
     they start again, for example at another size. A decode of only the keyframes then loses another picture than the
     export (measurement 13).
   - **Other codecs:** a command decodes only the keyframes. An input from an MPEG-TS can start between two keyframes.
     Its decoder can have the parameters from the start of the file until the first keyframe. So another command
     decodes the pictures up to this keyframe.

   When the quick read finds no change, the answer is no.

   In all other cases, a command decodes each picture up to the last Out point of the input:
   - It shows the first 20 pictures of each graph. The first one is white, and the others are black. So each other white
     picture shows a new graph.
   - Each new graph starts to count again. So the command can decode pictures behind the Out point after a change
     there, and it can go on when the pictures change again and again. The answer needs only the lines up to the Out
     point.
   - The command also shows the size of the first picture of each graph. It does not end at the first change, because
     the size can change behind a change of the colors. It converts the pictures to 4:4:4 first, because a format with
     fewer color samples would round an odd size.
   - A change is late when the input has 20 pictures or more in front of the last change. The count goes through all
     graphs (measurement 16).
   - Each picture keeps its own time, in the time base of the source. The times of a source can start again at a change,
     and FFmpeg would then leave out a picture with the time of the one in front of it.

**The limits of the questions.** Question 3 and the two reads of question 1 each have one limit for all their commands
for a source. It is the limit of the read of the pictures (ADR 101), and the playing time of these inputs comes on top.
The playing time of an input goes from its first In point to its last Out point. The gaps between its pieces count too,
because FFmpeg decodes them. The decode needs this time, because a long source can have few bytes. The reads share the
12 hours of ADR 096. Each source thus adds at most 360 s, and a preparation ends after less than 21 hours.

No command starts after the user stops the export (ADR 050). Each command reads the stop flag in front of its start. The
start itself can wait up to 1 s for the start of another process (ADR 093). When the user stops the export in this time,
the command starts, and the runner ends it at once. This is the same for each probe of the application.

The answer to question 3 gives the action:

- **No new graph:** the input stays as it is.
- **A new graph for pictures of the same size:** the input gets the option `-reinit_filter:<index> 0`, as for a change
  of the size. Its chains get `scale=flags=lanczos+accurate_rnd+full_chroma_int` in front of `format`, when they have no
  fit step. Without this filter, FFmpeg adds a scaler of its own, and that one cannot take a picture in another format.
- **A new graph for a source with a display matrix, or for pictures of another size:** FFmpeg turns or mirrors the
  pictures of a source with a display matrix, and it does this for each angle. A graph that stays would turn or
  stretch the pictures in a wrong way. So the input does not get the option.
  - The export fails before it starts when it can wait without an end (measurements 15 and 16). The code of this
    error is `pictureFormatChangeUnsupported`, and its message gives the reason. An input that ended in front of the
    change gives nothing to the new graph, and FFmpeg waits for its end while another input has a piece behind it.
    That input can also have few pictures, because FFmpeg can still need them. An input that ends with its file does
    not count as one that ended.
  - The message tells the user to try an export for each segment, with segments that are inside one clip. An export
    with one input has no other input to wait for. With two turned sources and 7.1, 12 of 12 exports of one segment in
    front of the change or behind it ended well. The 8 exports of a segment across the change failed with
    `frameCountMismatch`, as with 6.1 and 9.1. The message names no other version of FFmpeg, because 6.1 and 9.1 lost
    pictures in these exports too (measurement 16).
  - **A late change, and another input that counts with all its pieces in front of this one:** that input ended before,
    so the export fails.
  - **An input with less than 12 pictures:** it can end before each change (measurement 15). The export fails when
    another input has a piece behind such an input. Without such a piece, FFmpeg ends by itself. The pictures of the
    short input can be lost, and QuipClip counts the pictures of the finished file as always.
  - In all other cases, the input stays as it is, and a line goes to the log. Such an export mostly ends well.
- **No answer to question 3:** the input stays as it is, and the reason goes to the log. A command gives no answer when
  it fails, takes too long or writes 1 MiB or more, because QuipClip then has only the start of its output. The commands
  that decode pictures have one exception. The start of their output is an answer when each of the three streams has the
  lines up to the Out point. Without an answer, the option would be a guess. A wrong guess gives a file with stretched
  pictures.
- **No answer about the end of another input:** the export can end well without the option. So this end gives the option
  to an input that can have it, but it gives no error.

The steps of a preparation that have a limit now need at most 164 s for one source. The limit of the preparation stays
180 s (ADR 050).

## Rejected alternatives

- **An end for an export without progress.** An export has no time limit on purpose. A slow export would need a limit
  that is never too short. The user would also get an error in place of a file.
- **Remove a piece without a picture from the graph.** Its audio is part of the output.
- **Silence from `apad` up to the end of the video.** The first form of this record did this in the chains of the audio.
  But `apad` counts samples, and `concat` rounds times. With an output rate of 30000/1001, the output of 4.4 and 9.1
  got one sample more, and a picture moved.
- **The other stand-in of the encoder with each version.** An earlier form of this record did this without a question.
  But 4.4 rounds a rate such as 2399999/100000 in `fps`, and the later versions do not. The stand-in then ended 2
  microseconds behind the video, and a picture of a later piece moved by one frame.
- **Two processes for each export of silence of case 1.** The fifth form of this record did this without a question. But
  the pipe between the processes has no times, so FFmpeg calculates them from the count of the samples. `concat` rounds
  the start of each piece. With AAC at 44100 Hz, some packets then had other times with 4.4 and 9.1 (measurement 13).
- **One more picture for `concat` in the graph of one process, and a filter behind it that drops the picture.** The
  filter asks for the next picture at once, before `concat` wrote its silence. So 6.1 and 7.1 did not end.
- **A `concat` for each stream in the graph of one process.** Each one then has stand-ins that go to `nullsink`. But 7.1
  ended the graph when `nullsink` got its end, and the last 896 samples of the audio were lost.
- **Read the colors with ffprobe.** The first form of this record did this too. ffprobe cannot tell which change gives a
  new graph, because the versions of FFmpeg differ in this. It also missed a change when it read two pieces at once.
- **A decode of only the keyframes for H.264.** The second form of this record did this. In a source with open groups
  of pictures, the decoder then gives only some of the keyframes, and not in their order. So this form missed a change,
  and the export did not end.
- **A decode of each picture without a quick read.** It gives the right answer. But it decodes as many pictures as the
  export does, so each long export would start much later.
- **`-reinit_filter 0` for each source with a change of the colors.** The pictures can change with an FFmpeg that has
  no fault (measurement 8, and ADR 101 measurement 15).
- **The start of the source in place of the first picture of an input.** The third form of this record did this. It did
  not see a gap behind the seek point (measurement 13).
- **Only the first picture of each other input.** The fourth form of this record did this. But an input with a few
  pictures can also end in the first piece (measurement 14).
- **The option for the first input with each change.** It needs no number for the pictures that FFmpeg reads ahead. But
  the pictures behind the change can be other ones, also in an export that ends and is right without the option.
- **An error for each change that cannot have the option.** The sixth form of this record did this. But an export ends
  well when FFmpeg reads the change before it makes the first picture. This form refused two such exports, and their
  pictures were right with each version (measurement 13).
- **An error only for a late change.** The seventh form of this record did this. But an input with few pictures can end
  before each change, and the export then waited (measurement 16).
- **The exact limits of measurement 16 in the rule for an error.** Fewer exports would get an error on that computer.
  But the limits move with the number of decoder threads, so the same export could wait on another computer.
- **The option for an input when the time of question 3 is over.** The fourth form of this record did this when the
  quick read found a change. But the size of the pictures can change too, and the file then has stretched pictures.
- **The version number in place of the probe.** A build can have a version text of its own, such as a date. The fault
  also ended inside of a branch (8.1 and 9.0), so a list of numbers can be wrong.
- **An own process for each piece.** It needs a join of the parts behind them, and it changes each export.

## Consequences

- An export of the two cases ends with each measured version. Case 1 gives the same output with each. In case 2, the
  colors behind a change can differ between the versions, as before.
- With an FFmpeg that has the fault of case 2, an export with a later piece across the change of the colors now
  succeeds. With the other versions, it can still fail with `frameCountMismatch`, as before (ADR 101).
- With such an FFmpeg, the first export with two inputs or more in each run of the application starts 2 s later. Each
  export of this kind also reads its inputs once more. When an input has a change, FFmpeg decodes all its pictures up to
  the last Out point before the export starts. For VP9, AV1, MPEG-1, MPEG-2 and MPEG-4, it does this for each input
  that can meet the fault.
- With such an FFmpeg, the pictures behind the change go through the pixel format and the range of the first picture of
  their input. So a picture with 10 bits or in the full range can lose levels (ADR 101 measurement 15).
- With such an FFmpeg, an export with a change in the input of the first piece also gets the option when another input
  has less than 100 pictures. An input of a later piece also gets it when the change is in its first pictures, or when
  only the inputs of the last two rows of the next point are in front of it. Such exports did not always wait. Their
  pictures behind the change can now be other ones.
- With such an FFmpeg, some exports get an error although they could end well (measurement 16). The source must have a
  rotation or another size, and also one of these:
  - An input with less than 12 pictures, and a piece of another input behind it. The computer decides how such an
    export ends (measurement 15).
  - A late change in the input of a later piece, and only short inputs in front of it. From the place of the seek to the
    end of its file, each of these inputs must have less than 20 pictures. Some of them are behind its Out point. FFmpeg
    can then read the file to its end before `trim` ends the input. The computer decides this too.
  - A late change in the input of a later piece, and only inputs in front of it that end with their files. One of them
    must have a packet behind its Out point that gives no picture. An edit list at the end of an MP4 can hide such
    packets. An AVI with B-frames also counts as such an input, because its packets have no presentation times.
- **Case 2 can still occur with a rotation or another size when FFmpeg reads all pictures of an input ahead.** That
  input must have 12 pictures or more, or the change must be in the first 20 pictures of a later piece. The export then
  mostly ends well, so an error would be wrong (measurement 15). This is as before.
- **Case 2 can also still occur with a rotation or another size in an export of more than 83 pieces.** There, one input
  can have several pieces, and pieces of other inputs can be between them. QuipClip then does not always know whether
  another input ends before the change. When it does not know, it gives no error. This is as before.
- **Case 2 can still occur when FFmpeg reads more than 100 pictures ahead.** The input of the first piece must have a
  change, and FFmpeg must read another input to its end before that. No run came near this (measurement 14).
- An export of more than 83 pieces can get the option without a need. The plan does not know which input ends first when
  several pieces read one input.
- In case 1, the audio process can write an error line about two equal times ("non monotonically increasing dts"). The
  line is about the stand-in for the video, which goes to no file. The process ends with exit code 0, and its audio is
  right.
- With an FFmpeg that has the fault of case 1, the first export of case 1 in each run of the application starts 2 s
  later. Some exports of silence of case 1 also ended before. They now have two processes too, and their packets can
  have times that differ by one sample or by the rounding of the container.
- An export near the limit of case 1 can count as case 1 without a need. The audio of the piece must have less than 24
  samples, or it must be longer than the video by at most 3 samples. These are samples at the lower one of the two
  rates. The stand-ins then change, but no picture and no sample does.
- An FFmpeg that lacks a part of a probe counts as one without the fault. The export is then as before.
- On a very slow computer, a probe can pass its limit with an FFmpeg without the fault. The export then asks question
  3 without a need, and it can keep its graph. Or an export of case 1 gets the other stand-in of the encoder without a
  need, and an export of silence gets two processes. With 4.4 and a rate that `fps` rounds, a picture can then come one
  frame later.
- **A piece can still stop an export when the plan does not know that it has no picture.** An In point in a stop of the
  source has this effect (ADR 100). With 4.4 and 9.1, the export fails with `frameCountMismatch`. With 6.1 and 7.1, it
  does not end when the piece in front of it has a video that is longer than its audio. This is as before.
- **Case 2 can still occur when a question gets no answer.** One example is a read that takes too long. This is true for
  question 3, and for the count of the pictures of an input. With a display matrix or another size, it is also true for
  the question about the end of an input. This is as before.
- **Case 2 can still occur when only the rotation changes inside a stream.** FFmpeg then builds a new graph too. The
  rotation of an H.264 picture is not in a parameter set, so question 3 does not see it. No measurement had such a
  source. This is as before.
- QuipClip reads the display matrix of the stream. It does not see a rotation that only the pictures carry. When the
  colors of such a source change too, the kept graph can turn the pictures behind the change in a wrong way.
- Version 8.0 has the fault of case 2 in its code. No measurement used it, and none used Windows.
