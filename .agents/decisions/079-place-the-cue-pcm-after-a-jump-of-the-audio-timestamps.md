# 079. Place the PCM of the step cue after a jump of the audio timestamps

- Status: Accepted
- Date: 2026-11-28
- Deciders: capric98
- Amends: ADR 046

## Context

The PCM cue of the frame step plays PCM that FFmpeg decodes for each window (ADR 046, ADR 062).
The filter `aresample=async=1:first_pts=<start>` puts sample 0 of the PCM at the start of the
window. After that, it adds silence or cuts samples only when the timestamps and the samples
differ by more than `min_hard_comp`, which is 0.1 s by default. A smaller difference stays for
the rest of the window.

A review on 2026-11-28 found that a live FLV recording can hold a jump of its audio timestamps
while its samples stay continuous. After such a jump, every later sample of the PCM window lies
at a time that the timestamps do not give, and a burst plays the wrong 50 ms. The preview plays
the audio of the same window by its timestamps, so the burst and the playback disagree.

## Measurements

1. A scan of the audio packet timestamps of FLV recordings of one user, AAC at 48 kHz. A jump is
   a packet whose distance to the packet before differs from one AAC frame by more than 2 ms. A
   difference is the timestamp of a packet less the time that the samples before it give,
   counted from the start of each 60 s window:

   | Recording | Length | Jumps, without the last packet | Median difference | Largest difference |
   | --- | --- | --- | --- | --- |
   | 2026-10-03, part | 7.7 min | none | 0.67 ms | 15 ms (last packet) |
   | 2026-11-14, part | 16 min | none | 0.67 ms | 12 ms (last packet) |
   | 2026-10-21, part | 22.7 min | +19.7 ms at 5.6 s, +60.7 ms at 1180.8 s | 0.33 ms | 61 ms |
   | 2026-09-29, part | 56 min | none | 0.67 ms | 0.67 ms |
   | 2026-10-26, part | 60 min | none | 0.33 ms | 22 ms (last packet) |
   | 2026-08-26, part | 1.97 h | none | 0.33 ms | 0.67 ms |
   | 2026-09-04 | 2.94 h | none | 0.67 ms | 2.67 ms |
   | 2026-11-28 | 3.40 h | +21.7 ms at 9899.3 s; +17.7, +19.7, +30.7 and +19.7 ms from 10341.7 to 10349.8 s | 0.67 ms | 88 ms |

   The last packet of a recording can jump, and the preview does not reach a frame after it. FLV
   timestamps are whole milliseconds. In the files with no jump, the largest difference was
   2.67 ms. On 2026-11-28 the user stepped near 9915 s of the last recording, after its jump of
   21.7 ms. Its four jumps near 10345 s add up to 88 ms inside one window, which is less than the
   default threshold, so the old filter never corrected them.

2. An FLV that FFmpeg made, with a tone that starts at 4 s of its samples and a jump of +40 ms of
   its audio timestamps at 3 s. With the default `min_hard_comp`, a window from 2 s put the tone
   40 ms before the place that the timestamps give. With `min_hard_comp` at 0.02, 0.005 or 0.002,
   it put the tone at that place.

## Decision

The PCM filter of the cue sets `min_hard_comp=0.005`:

```
aresample=48000,aresample=async=1:min_hard_comp=0.005:first_pts=<start>
```

The filter then adds silence or cuts samples when the timestamps and the samples differ by more
than 5 ms. That value is above the difference of a continuous stream in the scan, so the filter
changes no continuous stream that the scan found. It is below each jump in the scan.

The same filter serves the PCM of an FLV video window and the PCM windows of the audio lane, on
every container. After decoding, continuous MP4, Matroska and MPEG-TS audio differs from its
sample count by less than 1 ms, so the filter changes nothing there unless the timestamps jump.

## Consequences

- After a jump of more than 5 ms of the audio timestamps, a burst plays the samples that the
  timestamps put at its target. Before, it played samples up to 100 ms away.
- A difference of 5 ms or less stays, which is less than one frame at 60 fps.
- The margin over the largest difference of a continuous stream in the scan, 2.67 ms, is about
  2.3 ms. A recording whose clock puts one packet more than 5 ms late gets a short silence there,
  and a cut right after it. Some phone and screen recorders write audio durations from a clock
  with such jitter.
- At a jump, the PCM holds a short run of silence, or a cut, as the timestamps give. A burst that
  covers that point plays it.
- A Rust test makes an FLV with a jump of 40 ms and checks that the tone of the window moves by
  40 ms, within 2 ms.
