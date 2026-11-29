# 076. Set the VideoToolbox seed to quality 60

- Status: Accepted
- Date: 2026-11-28
- Deciders: capric98
- Amends: ADR 040

## Context

ADR 040 seeds the macOS hardware preset `default-hevc-videotoolbox-mp4` with
`hevc_videotoolbox` and a quality scale (`-q:v`) of 80. The user reported two problems. The
preset made files with a much higher bitrate than the H.264 seed. The preset was also not much
faster than that seed.

The user also asked if an AV1 hardware encoder could replace HEVC on Apple silicon. It cannot:

- On an Apple M6 with macOS 27.2.1, `VTCopyVideoEncoderList` lists hardware encoders for H.264,
  HEVC, ProRes and JPEG. It lists no AV1 encoder.
- A request for a hardware `VTCompressionSession` for `av01` returns `-12908`
  (`kVTCouldNotFindVideoEncoderErr`).
- FFmpeg 9.1 has no `av1_videotoolbox` encoder. Its `av1_vulkan` encoder finds no Vulkan library
  on this Mac.
- Public sources list hardware AV1 decode from the M3 on. They list no hardware AV1 encode on a
  chip from the M3 to the M6.

The measurement used the first 60 seconds of one export of the user, 1080p at 60 frames per
second. QuipClip made that export with the H.264 seed, at 4.7 Mbit/s. These are the conditions
of the measurement:

- Each encode used the video graph of an export (`fps`, then `format` with the `lanczos`
  scaler) and the options of its seed.
- The encodes of `hevc_videotoolbox` differ only in the quality. The second `libsvtav1` encode
  differs from its seed only in the preset.
- The measurement wrote no audio.
- VMAF compared each encode with the same 60 seconds of the export. The VMAF filter read both
  inputs as `yuv420p10le`.
- The Mac was an Apple M6 with FFmpeg 9.1.

| Encode                             | Video bitrate | VMAF mean | VMAF 1% low | Wall time | CPU time |
| ---------------------------------- | ------------- | --------- | ----------- | --------- | -------- |
| `libx264` CRF 20 (H.264 seed)      | 4.58 Mbit/s   | 96.19     | 95.24       | 23.8 s    | 182 s    |
| `hevc_videotoolbox` `-q:v` 80      | 28.83 Mbit/s  | 97.70     | 97.15       | 10.3 s    | 15 s     |
| `hevc_videotoolbox` `-q:v` 70      | 14.87 Mbit/s  | 97.19     | 96.60       | 10.2 s    | 13 s     |
| `hevc_videotoolbox` `-q:v` 65      | 9.35 Mbit/s   | 96.37     | 95.70       | 10.2 s    | 14 s     |
| `hevc_videotoolbox` `-q:v` 60      | 6.44 Mbit/s   | 95.07     | 94.33       | 10.2 s    | 13 s     |
| `hevc_videotoolbox` `-q:v` 55      | 5.04 Mbit/s   | 94.06     | 93.27       | 10.2 s    | 13 s     |
| `hevc_videotoolbox` `-q:v` 50      | 2.94 Mbit/s   | 90.78     | 89.87       | 10.2 s    | 13 s     |
| `libsvtav1` CRF 38 preset 5 (seed) | 3.66 Mbit/s   | 95.21     | 93.96       | 42.8 s    | 437 s    |
| `libsvtav1` CRF 38 preset 7        | 3.81 Mbit/s   | 94.60     | 93.17       | 21.7 s    | 216 s    |

The results show these facts:

- At 80, the bitrate of the hardware encode was 6.3 times the bitrate of the H.264 seed. It was
  also 6 times the bitrate of the export that the encode read.
- From 70 to 50, each step of 5 decreased the bitrate by 22% to 42%.
- The hardware encode took 10.2 s to 10.3 s at each value. The time did not change with the
  quality, so the hardware encoder probably sets it, at about 350 frames per second.
- The hardware encode took 43% of the wall time and 8% of the CPU time of the H.264 seed. On this
  Mac, `libx264` with the `slow` preset encodes about 150 frames per second, so the difference in
  wall time is smaller than the difference in CPU time.
- The decode and the pixel format conversion alone took 1.5 s.

The source was an encode of `libx264` with the settings of the H.264 seed. A new encode with the
same encoder and the same settings can match the source more closely than an encode of another
encoder can. The VMAF of the H.264 seed in this table can thus be too high. The measurement used
one clip only.

## Decision

The VideoToolbox seed uses a quality scale of 60. The user chose 60 because its VMAF is near the
VMAF of the AV1 seed. Its bitrate is about 1.8 times the bitrate of the AV1 seed. The other
values of the seed do not change.

No other seed changes. The two NVENC seeds keep CQ 25.

## Consequences

- With the measured clip, the video at 60 is about 78% smaller than at 80. Its VMAF is 2.6
  lower.
- In this measurement, the hardware encode needs about twice the bitrate of the H.264 seed for
  the same VMAF. The hardware seed is for speed and low CPU use, not for the smallest file.
- A settings file that exists keeps the value 80 in its preset. A restore of the default presets
  replaces each seed by id (ADR 013), so the restore writes 60 into that preset. The restore also
  removes each other change that the user made to that preset.
- The golden commands of the seed in `settings/defaults.rs` and in
  `ffmpeg/capabilities/preset_test.rs` write `-q:v 60`.
