# 080. Let a preset turn on Adjust, and seed H.264 with FLAC in MKV

- Status: Accepted
- Date: 2026-11-29
- Deciders: capric98
- Amends: ADR 013, ADR 023, ADR 040, ADR 061
- Amended by: ADR 087

## Context

The user asked for a preset that writes H.264 video and FLAC audio. The FLAC audio must have a
sample rate of 48 kHz or more and a bit depth of 24 bits or more. For this preset, the export
dialog must turn on the Adjust switch of ADR 061 by default. That switch fills a gain that brings
the true peak to -1 dBTP or below.

Before this record, the Adjust switch was off at the start of each session and after each change
of the media (ADR 061). No preset could turn it on.

The user chose these points:

- The container is MKV.
- The preset keeps the sample rate of the source. QuipClip gets no setting for "48 kHz or more".
  A source below 48 kHz therefore gives an export below 48 kHz.
- The filled gain only lowers the level, as ADR 061 states. It does not raise quiet audio to
  -1 dBTP.
- When the user turns Adjust off, it stays off until the preset changes or the media changes.
  Then the default of the preset applies again.

## Measurements

These measurements used FFmpeg 9.1 (Homebrew `ffmpeg-full`) on macOS.

1. **Container.** FFmpeg wrote `libx264` with `flac` into MP4 and into MKV with no error. The
   `mov` muxer refuses `flac` (ADR 023).
2. **Bit depth.** Each audio chain of the export ends in `aformat=f=fltp` (ADR 023, ADR 053), and
   the audio process of ADR 043 writes 32-bit float PCM. `flac` takes `s16` and `s32`. From float,
   FFmpeg chose `s32`, and `flac` wrote `s32` as 24 bits. One test used a source of 44100 Hz in
   `s16` and a chain that this test wrote by hand. That chain resampled the audio to 48000 Hz and
   ended in `fltp`. The output had `sample_fmt=s32` and `bits_per_raw_sample=24`. A chain that
   ended in `s16` gave 16 bits. The chains of an export never end in `s16`. The seed of this
   record keeps the sample rate of the source, so its chain does not resample.
3. **Warning.** At `-loglevel level+warning`, `flac` wrote this warning for that `s32` input:
   "encoding as 24 bits-per-sample, more is considered experimental". The test of a preset (ADR
   041) runs at that level, and reports such a run as passed with warnings. With
   `-bits_per_raw_sample:a 24`, the output did not change (`s32`, 24 bits), and `flac` wrote no
   warning. With `-sample_fmt:a s32`, the warning stayed.
4. **Older FFmpeg.** The fftools sources of FFmpeg 6.1 and 7.0 define `bits_per_raw_sample` as an
   output option of each stream. The source of FFmpeg 4.4 defines it as one global option of the
   video encoder. This record did not run an FFmpeg earlier than 9.1.
5. **Export.** A test with real `ffmpeg` exports a source at 48000 Hz with the seed of this
   record, with video and without video. FFprobe reads `codec_name=flac`, `sample_fmt=s32`,
   `sample_rate=48000` and `bits_per_raw_sample=24` from each output.

A 32-bit float has a significand of 24 bits. A 24-bit FLAC therefore keeps the precision that the
chain carries for samples up to full scale. A FLAC of 32 bits needs `-strict experimental`. This
record does not use it.

## Decision

### The preset field

A preset has the field `adjustAudioGainByDefault`, a boolean. True means that the export setup
step turns its Adjust switch on for this preset.

- An absent key reads as false. A save always writes the key.
- Rust does not read the field. No command of an export or of a preset test changes with it. The
  request of an export carries the gain that the setup step filled (ADR 061), not this field.
- The fingerprint of a preset test (ADR 041) does not include the field.
- The preset editor shows a switch in the Audio group, after the Gain field. Its label is "Adjust
  by Default" ("默认打开调整"). A hint under it says that Adjust uses its own gain in place of the
  gain of the preset, as ADR 061 states.
- A new preset has false.

### Schema version 4

v0.2.0 and v0.2.1 write schema version 3, and their `Preset` refuses an unknown key. So
`CURRENT_SCHEMA_VERSION` is 4. ADR 040 states this rule.

- A load of a version 1, version 2 or version 3 file gives false, and writes nothing. The next
  save writes version 4 at the next revision.
- The permissive reader of the FFmpeg path reads all four versions.
- v0.2.1 and each earlier release read a version 4 file as a later version, and they do not
  replace it (ADR 013).

### The Adjust switch

The store of the stream choice (ADR 036, ADR 061) keeps the default that the switch started from:
the id of the preset and its `adjustAudioGainByDefault`. This record calls that pair the basis.

- When the setup step shows a preset whose basis the store does not hold, the switch shows the
  default of that preset. The step then gives the basis to the store, and the store sets the
  switch to that default.
- The store gets a new basis for the first preset after a change of the media, for another
  preset, and for a changed default of the same preset.
- A turn of the switch by the user stays until the store gets a new basis. A later opening of the
  dialog with the same preset keeps the turn.
- The step compares the basis only while it shows the preset. A default that changes and then
  changes back while the dialog is closed therefore keeps the turn of the user.
- A change of the media turns the switch off and clears the basis, as ADR 061 states. The next
  preset then gives its default.
- A default that is on turns the copy of the audio off, as a turn of the switch to on does (ADR
  061).
- While the save panel is open, the switch does not change (ADR 061). The step gives no basis to
  the store then. The export uses the switch that the step showed when the user chose Export.

The rules of ADR 061 for a switch that is on do not change. The step measures the audio, fills
the gain, and the Export action waits for the measurement.

### The seed

The new seed `default-h264-flac-mkv` has the name "H.264 FLAC MKV". It comes after the AV1 seed
on every platform.

- The container is MKV.
- The video is the video of the H.264 seed: `libx264`, CRF 20, `yuv420p`, `preset slow`, and the
  `x264-params` of that seed.
- The audio is `flac` with no bitrate, at the sample rate and with the channels of the source, with
  a gain of 0.
- The audio has the option `bits_per_raw_sample 24` (measurement 3).
- `adjustAudioGainByDefault` is true.

Each other seed has `adjustAudioGainByDefault` false.

A missing settings file seeds this preset. The restore action of ADR 013 appends a seed that the
library does not hold. A user of an earlier release therefore gets this seed only from Restore.

## Rejected alternatives

- **A sample rate setting of "48 kHz or more".** The user chose not to add it.
- **MP4.** FFmpeg writes FLAC into MP4, but fewer players and editors read FLAC in MP4. The user
  chose MKV.
- **A filled gain that also raises the level.** ADR 061 rejected it, and the user kept that
  choice.
- **The option `sample_fmt s32`.** It sets the format that the chain already gives, and the
  warning stays (measurement 3).
- **No audio option.** The test of the seed would then read as passed with warnings.
- **A default that applies at each opening of the dialog.** A turn by the user would then not
  last. The user chose the rule above.

## Consequences

- A user who installs v0.2.1 or an earlier release after a save cannot read the settings file.
  The old release reports a later version and keeps the file.
- An export with the FLAC seed measures its audio first. It reads the sources twice, and the
  Export action waits for the measurement (ADR 061).
- With FFmpeg 6.0 or earlier, `-bits_per_raw_sample:a 24` can set the global value of the video
  encoder (measurement 4). This record did not test such a build.
- FLAC is lossless, so its encode does not raise the true peak. A lossy encode can raise it (ADR
  061 measurements 2 and 3). FFmpeg converts each float sample to `s32`, and `flac` keeps the top
  24 bits of each `s32` sample. A sample above full scale clips in the conversion to `s32` (ADR
  054), and the filled gain keeps each sample below full scale.
- New tests: the read of a version 3 file, the field in Rust and in the interface, the rule of the
  store for the basis, the golden commands of the seed for the export and for the preset test,
  and the test with real `ffmpeg` of measurement 5.
