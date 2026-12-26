# 099. Give FLAC a block size when it reads the graph

- Status: Accepted
- Date: 2026-12-24
- Deciders: capric98
- Amends: ADR 014, ADR 023, ADR 040
- Amended by: ADR 102

## Context

An export without video to `flac` sometimes failed. FFmpeg 9.1 reported `[flac] invalid block size: N`. It
occurred when the In point of the first piece cut the first audio frame to fewer than 16 samples.

The **first frame** is the first audio frame that the encoder gets. The encoder gets its audio in one of two ways:

- **From the graph.** An export without video reads the audio from the graph of the same process. There, `atrim`
  cuts the audio at the In point (ADR 014). An export with video does so too when all of its audio is silence that
  the graph generates. An example is an audio stream that holds no packets (ADR 053).
- **From the pipe.** Each other export with video reads a WAV pipe from the audio process (ADR 043).

## Measurements

The measurements used FFmpeg 9.1 on macOS and generated sources. The statements about other versions come from the
source code of FFmpeg. No other version was run.

1. **The cause.** From version 9.0 on, the `ffmpeg` program gives an audio encoder the number of samples of its
   first frame as `frame_size` (`fftools/ffmpeg_enc.c`). It does so when the encoder needs frames of one size
   and the command does not set `frame_size`. Versions 6.1, 7.0, 7.1, 8.0 and 8.1 do not have this code. `flac`
   uses the value as the size of its blocks, and it refuses a value below 16 or above 65535. When it gets no
   value, it selects a size itself.
2. **The export code.** The export of QuipClip ran without video on a source with AAC at 48000 Hz. The piece had
   48000 samples.
   - With a first frame of 1, 8 or 15 samples, `flac` failed. With 16, 17, 100, 127, 128 or 1024 samples, the
     output had the right samples.
   - The first frame also decided the size of each later block. With a first frame of 16 samples, the output had
     250,961 bytes. With 1024 samples, it had 126,175 bytes.
   - A first frame above 65535 samples failed too. A source with TTA at 96000 Hz has frames of 100,310 samples.
     A source with WavPack at 192000 Hz had frames of 96,000 samples.
   - An In point is at a picture. So the part of the In points that failed depends on the two rates. This part was
     calculated for AAC with 1024 samples in a frame, and for eight usual frame rates from 23.976 to 60. The
     pictures and the audio started together. For `flac`, it was 0 % to 1.5 %. It was 0 % at 48000 Hz with 24, 25,
     30, 50 or 60 pictures in a second. At 44100 Hz, it was 1.2 % to 1.5 %.
3. **With video.** The export with video read the pipe, and it was right for each of the nine sizes of
   measurement 2. The WAV demuxer divides the pipe into frames of its own size. For 8000 Hz to 655350 Hz and 1 to
   16 channels, the first frame had 512 to 32,768 samples. It was shorter only when the whole audio was shorter.
   - With silence from the graph, the resampler that FFmpeg inserts decides the first frame. The shortest one
     had 27 samples, from 192000 Hz to 8000 Hz. From 96000 Hz to 8000 Hz, `wavpack` failed.
4. **Other encoders.** A script gave 14 sizes of the first frame, from 1 to 200,000 samples, to the audio encoders
   of this FFmpeg.
   - Only `flac` and `wavpack` refused a size as an invalid block size. `wavpack` accepts 128 to 150,000 samples.
     The export code gave the same failure for `wavpack`, with a first frame of 1 to 127 samples.
   - `aac`, `aac_at`, `libopus`, `libmp3lame` and `alac` gave the same packets for each size. The seeds use `aac`
     and `flac`. This FFmpeg does not have `libfdk_aac`. The source code of that encoder sets a size of its own.
   - `g722`, `aptx`, `aptx_hd` and `dfpwm` can take the size of their packets from the first frame, but they
     did not fail.
   - The PCM encoders take frames of each size.
   - `s302m` refused frames of 65,535 samples or more. Its limit applies to each frame, not only to the first one.
     This record does not change that.
5. **Two repairs.** One was the filter `asetnsamples=n=4608:p=0` at the end of the graph. The other was the encoder
   option `-frame_size:a 4608`. For `flac` and `wavpack`, both gave files with the same number of bytes and with
   the same samples.
   - The filter did not repair an export with fewer than 16 samples in all. The option did.
   - The option also divided the frames of 100,310 samples.
   - When the command has the option two times, the last value applies.
   - The source code of FFmpeg 4.4, 5.1, 7.0, 8.0 and 9.1 has the option.
6. **The size.** 18.75 s of tones with noise gave these sizes in bytes:

   | Samples in a block | `flac`    | `wavpack` |
   | ------------------ | --------- | --------- |
   | 1024               | 3,392,183 | 4,554,645 |
   | 4096               | 3,133,673 | 4,502,443 |
   | 4608               | 3,124,407 | 4,500,539 |
   | 24,000             | 3,084,325 | 4,487,427 |

7. **The repaired export.** An export without video had two pieces, and its first frame had each size from 1 to 17
   samples. `flac` wrote MP4 for an MP4 preset, MP4 for a MOV preset, and Matroska. `wavpack` wrote Matroska.
   All 68 outputs had the planned number of samples and the samples of the source. The times of the packets had
   no gap.

## Decision

When the encoder is `flac` or `wavpack` and it reads the graph, the command has `-frame_size:a 4608` directly
behind `-c:a`. FFmpeg then divides the audio into frames of 4608 samples. Only the last one can be shorter.

- The command of each other encoder does not change. The command of an encoder that reads the pipe does not change
  either. (Changed on 2026-12-25, ADR 102.) An export whose audio is all silence can have two processes with
  some versions of FFmpeg. Its encoder reads the pipe, and it still has this option.
- The options of the preset come behind this option. So a `frame_size` in the audio options of the preset has
  priority. It is the choice of the user, and QuipClip does not check it. This changes the rule of ADR 040 for
  this one option.
- The test of a preset (ADR 041) keeps its command, which is the one of an encoder that reads the pipe. Its
  generated audio has the rate of the preset, so the first frame has 1024 samples.
- The graph does not change. The measurement of the loudness uses the same graph (ADR 061).
- The option does not depend on the version of FFmpeg.

The size is 4608 samples. Before version 9.0, `flac` selects this size itself at 44100 Hz and at 48000 Hz, at its
default compression level. The streamable subset of FLAC permits this size at each sample rate.

## Rejected alternatives

- **`asetnsamples` in the graph.** It does not repair an export with fewer than 16 samples (measurement 5). It also
  puts a rule of the encoder into the graph, which the measurement of the loudness shares.
- **The option for each export to `flac` or `wavpack`.** The pipe already gives frames of a permitted size, unless
  the whole audio is shorter than one frame (measurement 3). The option would change the blocks of each export
  that reads the pipe, and those exports are right.
- **The option for each encoder.** The other encoders select a size themselves or take each size.
- **The size that `flac` selects itself, for each rate and compression level.** QuipClip would then copy a table
  of FFmpeg. The difference is only the size of the file.
- **A larger size for `wavpack`.** The gain was 0.3 % (measurement 6).

## Consequences

- An export to `flac` or `wavpack` that reads the graph no longer depends on the size of its first frame. There is
  one exception: a preset can set `frame_size` itself. The value 0 gives the size of the first frame again, and a
  value outside of the limits of the encoder makes the export fail.
- The packets of such an export change. The samples do not change, because both encoders are lossless. With FFmpeg
  9.0 and later, the blocks are larger than the frames of AAC, so the file usually gets smaller. With an earlier
  version, `flac` had blocks of another size at other rates than 44100 Hz and 48000 Hz, and so had `wavpack`.
- The option adds 23 bytes to a command. The longest command does not get longer, because its encoder has a name
  of 64 characters (ADR 055).
- With FFmpeg 9.0 and later, an export that reads the pipe still fails when its whole audio has fewer than 16
  samples for `flac`, or fewer than 128 for `wavpack`. A preset that sets a permitted `frame_size` prevents this.
  Such an export is very short: at 8000 Hz, 128 samples last 16 ms. One picture at 120 pictures in a second has 67
  samples at 8000 Hz, so its export to `wavpack` fails.
- `g722`, `aptx`, `aptx_hd` and `dfpwm` in a preset still give packets whose size can depend on the In point.
- New tests cover the arguments. Other new tests run the export with a real `ffmpeg` and compare the samples.
